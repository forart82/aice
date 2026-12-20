#!/usr/bin/env python3
"""Materializes the HO33 multi-crate Rust clearing ledger & dense RFC repository."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

WORKSPACE_CARGO = """\
[workspace]
resolver = "2"
members = [
    "crates/clearing-ledger",
    "crates/clearing-engine",
]

[workspace.package]
version = "0.4.0"
edition = "2021"
"""

LEDGER_CARGO = """\
[package]
name = "clearing-ledger"
version.workspace = true
edition.workspace = true
"""

ENGINE_CARGO = """\
[package]
name = "clearing-engine"
version.workspace = true
edition.workspace = true

[dependencies]
clearing-ledger = { path = "../clearing-ledger" }
"""

LEDGER_LIB = """\
//! Core double-entry clearing ledger types, holds, and idempotency tracking.

pub mod ledger;
pub mod types;

pub use ledger::{HoldRecord, IdempotencyRecord, Ledger};
pub use types::{
    AccountId, Currency, HoldId, HoldStatus, JournalEntry, LedgerError, Money, OperationKind,
    PostingDirection, SettlementBatchId,
};
"""

LEDGER_TYPES = """\
//! Shared domain identifiers, money representation, and error types.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HoldId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SettlementBatchId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Currency {
    Usd,
    Eur,
    Gbp,
    Jpy,
}

impl Currency {
    pub fn code(self) -> &'static str {
        match self {
            Currency::Usd => "USD",
            Currency::Eur => "EUR",
            Currency::Gbp => "GBP",
            Currency::Jpy => "JPY",
        }
    }

    pub fn minor_exponent(self) -> u32 {
        match self {
            Currency::Jpy => 0,
            Currency::Usd | Currency::Eur | Currency::Gbp => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Money {
    pub amount_minor: i64,
    pub currency: Currency,
}

impl Money {
    pub const fn new(amount_minor: i64, currency: Currency) -> Self {
        Self { amount_minor, currency }
    }

    pub const fn zero(currency: Currency) -> Self {
        Self { amount_minor: 0, currency }
    }

    pub fn is_positive(self) -> bool {
        self.amount_minor > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostingDirection {
    Debit,
    Credit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Deposit,
    HoldAuth,
    HoldCapture,
    HoldVoid,
    Refund,
    Chargeback,
    FeeAssessment,
    ReserveHoldback,
    ReserveRelease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldStatus {
    Open,
    PartiallyCaptured,
    Captured,
    Voided,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub seq: u64,
    pub account_id: AccountId,
    pub currency: Currency,
    pub direction: PostingDirection,
    pub amount_minor: i64,
    pub kind: OperationKind,
    pub timestamp_sec: u64,
    pub reference: String,
    pub is_reversal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerError {
    AccountNotFound(AccountId),
    CurrencyMismatch { expected: Currency, actual: Currency },
    InvalidAmount(i64),
    InsufficientFunds { account_id: AccountId, available: i64, requested: i64 },
    HoldNotFound(HoldId),
    HoldClosed { hold_id: HoldId, status: HoldStatus },
    HoldOverCapture { hold_id: HoldId, remaining: i64, requested: i64 },
    IdempotencyConflict { key: String },
    Overflow,
    InvalidFxRate(i64),
    InvalidBasisPoints(i64),
    InvalidWindow { start: u64, end: u64 },
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LedgerError::AccountNotFound(id) => write!(f, "account {} not found", id.0),
            LedgerError::CurrencyMismatch { expected, actual } => {
                write!(f, "currency mismatch: expected {}, got {}", expected.code(), actual.code())
            }
            LedgerError::InvalidAmount(amt) => write!(f, "invalid amount: {}", amt),
            LedgerError::InsufficientFunds { account_id, available, requested } => write!(
                f,
                "insufficient funds on account {}: available={}, requested={}",
                account_id.0, available, requested
            ),
            LedgerError::HoldNotFound(id) => write!(f, "hold {} not found", id.0),
            LedgerError::HoldClosed { hold_id, status } => {
                write!(f, "hold {} is closed ({:?})", hold_id.0, status)
            }
            LedgerError::HoldOverCapture { hold_id, remaining, requested } => write!(
                f,
                "over-capture on hold {}: remaining={}, requested={}",
                hold_id.0, remaining, requested
            ),
            LedgerError::IdempotencyConflict { key } => {
                write!(f, "idempotency key '{}' reused with conflicting payload", key)
            }
            LedgerError::Overflow => write!(f, "checked integer arithmetic overflow"),
            LedgerError::InvalidFxRate(rate) => write!(f, "invalid fx rate scaled value: {}", rate),
            LedgerError::InvalidBasisPoints(bps) => write!(f, "invalid basis points: {}", bps),
            LedgerError::InvalidWindow { start, end } => {
                write!(f, "invalid window: start={} > end={}", start, end)
            }
        }
    }
}

impl std::error::Error for LedgerError {}
"""

LEDGER_RS = """\
//! Double-entry clearing ledger with authorization holds and idempotency keys.

use std::collections::BTreeMap;

use crate::types::{
    AccountId, Currency, HoldId, HoldStatus, JournalEntry, LedgerError, Money, OperationKind,
    PostingDirection,
};

/// Default idempotency replay retention window (24 hours in seconds).
pub const DEFAULT_IDEMPOTENCY_WINDOW_SEC: u64 = 86_400;

/// Stored account state denominated in a single currency's minor units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountState {
    pub account_id: AccountId,
    pub currency: Currency,
    pub posted_minor: i64,
    pub held_minor: i64,
    pub sequence_count: u64,
}

impl AccountState {
    pub fn available_minor(&self) -> i64 {
        self.posted_minor.saturating_sub(self.held_minor)
    }
}

/// Active or terminal authorization hold placed against an account balance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldRecord {
    pub hold_id: HoldId,
    pub account_id: AccountId,
    pub currency: Currency,
    pub authorized_minor: i64,
    pub captured_minor: i64,
    pub remaining_minor: i64,
    pub status: HoldStatus,
    pub created_at_sec: u64,
    pub updated_at_sec: u64,
    pub reference: String,
}

/// Normalized fingerprint of an idempotent ledger request for conflict detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestFingerprint {
    pub account_id: AccountId,
    pub currency: Currency,
    pub signed_amount_minor: i64,
    pub kind: OperationKind,
}

/// Stored outcome for an idempotent mutation key within the replay window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub key: String,
    pub fingerprint: RequestFingerprint,
    pub journal_seq: u64,
    pub created_at_sec: u64,
    pub expires_at_sec: u64,
}

/// Deterministic in-memory clearing ledger maintaining balances, holds, and audit logs.
#[derive(Debug, Clone)]
pub struct Ledger {
    accounts: BTreeMap<AccountId, AccountState>,
    holds: BTreeMap<HoldId, HoldRecord>,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    journal: Vec<JournalEntry>,
    next_seq: u64,
    next_hold_id: u64,
    idempotency_window_sec: u64,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::new(DEFAULT_IDEMPOTENCY_WINDOW_SEC)
    }
}

impl Ledger {
    pub fn new(idempotency_window_sec: u64) -> Self {
        Self {
            accounts: BTreeMap::new(),
            holds: BTreeMap::new(),
            idempotency: BTreeMap::new(),
            journal: Vec::new(),
            next_seq: 1,
            next_hold_id: 1,
            idempotency_window_sec,
        }
    }

    pub fn idempotency_window_sec(&self) -> u64 { self.idempotency_window_sec }
    pub fn journal(&self) -> &[JournalEntry] { &self.journal }

    pub fn open_account(&mut self, account_id: AccountId, currency: Currency) -> Result<(), LedgerError> {
        self.accounts.entry(account_id).or_insert(AccountState {
            account_id, currency, posted_minor: 0, held_minor: 0, sequence_count: 0,
        });
        Ok(())
    }

    pub fn account(&self, account_id: AccountId) -> Result<&AccountState, LedgerError> {
        self.accounts.get(&account_id).ok_or(LedgerError::AccountNotFound(account_id))
    }

    pub fn hold(&self, hold_id: HoldId) -> Result<&HoldRecord, LedgerError> {
        self.holds.get(&hold_id).ok_or(LedgerError::HoldNotFound(hold_id))
    }

    pub fn posted_balance(&self, id: AccountId) -> Result<i64, LedgerError> { Ok(self.account(id)?.posted_minor) }
    pub fn available_balance(&self, id: AccountId) -> Result<i64, LedgerError> { Ok(self.account(id)?.available_minor()) }
    pub fn held_balance(&self, id: AccountId) -> Result<i64, LedgerError> { Ok(self.account(id)?.held_minor) }

    #[allow(clippy::too_many_arguments)]
    fn append_journal(
        &mut self, account_id: AccountId, currency: Currency, direction: PostingDirection,
        amount_minor: i64, kind: OperationKind, timestamp_sec: u64, reference: &str, is_reversal: bool,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.journal.push(JournalEntry {
            seq, account_id, currency, direction, amount_minor, kind,
            timestamp_sec, reference: reference.to_string(), is_reversal,
        });
        if let Some(acct) = self.accounts.get_mut(&account_id) {
            acct.sequence_count += 1;
        }
        seq
    }

    fn check_idempotency(&self, key: &str, fp: &RequestFingerprint, now_sec: u64) -> Result<Option<u64>, LedgerError> {
        let Some(rec) = self.idempotency.get(key) else { return Ok(None); };
        // BUG (RFC REQ-08/REQ-09): uses strict `<` instead of `<=` for inclusive boundary,
        // and fails to reject conflicting payload fingerprints on duplicate key replay.
        if now_sec < rec.expires_at_sec {
            let _ = fp;
            return Ok(Some(rec.journal_seq));
        }
        Ok(None)
    }

    fn record_idempotency(&mut self, key: &str, fingerprint: RequestFingerprint, journal_seq: u64, now_sec: u64) {
        let expires_at_sec = now_sec.saturating_add(self.idempotency_window_sec);
        self.idempotency.insert(key.to_string(), IdempotencyRecord {
            key: key.to_string(), fingerprint, journal_seq, created_at_sec: now_sec, expires_at_sec,
        });
    }

    fn ensure_currency(expected: Currency, actual: Currency) -> Result<(), LedgerError> {
        if expected != actual {
            return Err(LedgerError::CurrencyMismatch { expected, actual });
        }
        Ok(())
    }

    pub fn deposit(
        &mut self, account_id: AccountId, amount: Money, idempotency_key: &str, timestamp_sec: u64, reference: &str,
    ) -> Result<u64, LedgerError> {
        if !amount.is_positive() { return Err(LedgerError::InvalidAmount(amount.amount_minor)); }
        let fp = RequestFingerprint { account_id, currency: amount.currency, signed_amount_minor: amount.amount_minor, kind: OperationKind::Deposit };
        if let Some(existing) = self.check_idempotency(idempotency_key, &fp, timestamp_sec)? {
            return Ok(existing);
        }
        let acct = self.accounts.get_mut(&account_id).ok_or(LedgerError::AccountNotFound(account_id))?;
        Self::ensure_currency(acct.currency, amount.currency)?;
        acct.posted_minor = acct.posted_minor.checked_add(amount.amount_minor).ok_or(LedgerError::Overflow)?;
        let seq = self.append_journal(account_id, amount.currency, PostingDirection::Credit, amount.amount_minor, OperationKind::Deposit, timestamp_sec, reference, false);
        self.record_idempotency(idempotency_key, fp, seq, timestamp_sec);
        Ok(seq)
    }

    pub fn place_hold(
        &mut self, account_id: AccountId, amount: Money, timestamp_sec: u64, reference: &str,
    ) -> Result<HoldId, LedgerError> {
        if !amount.is_positive() { return Err(LedgerError::InvalidAmount(amount.amount_minor)); }
        let acct = self.accounts.get_mut(&account_id).ok_or(LedgerError::AccountNotFound(account_id))?;
        Self::ensure_currency(acct.currency, amount.currency)?;
        let available = acct.available_minor();
        if amount.amount_minor > available {
            return Err(LedgerError::InsufficientFunds { account_id, available, requested: amount.amount_minor });
        }
        acct.held_minor = acct.held_minor.checked_add(amount.amount_minor).ok_or(LedgerError::Overflow)?;
        let hold_id = HoldId(self.next_hold_id);
        self.next_hold_id += 1;
        self.holds.insert(hold_id, HoldRecord {
            hold_id, account_id, currency: amount.currency, authorized_minor: amount.amount_minor,
            captured_minor: 0, remaining_minor: amount.amount_minor, status: HoldStatus::Open,
            created_at_sec: timestamp_sec, updated_at_sec: timestamp_sec, reference: reference.to_string(),
        });
        self.append_journal(account_id, amount.currency, PostingDirection::Debit, 0, OperationKind::HoldAuth, timestamp_sec, reference, false);
        Ok(hold_id)
    }

    pub fn capture_hold(
        &mut self, hold_id: HoldId, capture_amount: Money, timestamp_sec: u64, reference: &str,
    ) -> Result<u64, LedgerError> {
        if !capture_amount.is_positive() { return Err(LedgerError::InvalidAmount(capture_amount.amount_minor)); }
        let hold = self.holds.get(&hold_id).cloned().ok_or(LedgerError::HoldNotFound(hold_id))?;
        if matches!(hold.status, HoldStatus::Captured | HoldStatus::Voided) {
            return Err(LedgerError::HoldClosed { hold_id, status: hold.status });
        }
        Self::ensure_currency(hold.currency, capture_amount.currency)?;
        // BUG (RFC REQ-04): missing over-capture guard against hold.remaining_minor.
        let acct = self.accounts.get_mut(&hold.account_id).ok_or(LedgerError::AccountNotFound(hold.account_id))?;
        acct.posted_minor = acct.posted_minor.checked_sub(capture_amount.amount_minor).ok_or(LedgerError::Overflow)?;
        acct.held_minor = acct.held_minor.saturating_sub(capture_amount.amount_minor);
        let new_captured = hold.captured_minor.checked_add(capture_amount.amount_minor).ok_or(LedgerError::Overflow)?;
        let new_remaining = hold.remaining_minor.saturating_sub(capture_amount.amount_minor);
        let new_status = if new_remaining == 0 { HoldStatus::Captured } else { HoldStatus::PartiallyCaptured };
        if let Some(slot) = self.holds.get_mut(&hold_id) {
            slot.captured_minor = new_captured;
            slot.remaining_minor = new_remaining;
            slot.status = new_status;
            slot.updated_at_sec = timestamp_sec;
        }
        Ok(self.append_journal(hold.account_id, hold.currency, PostingDirection::Debit, capture_amount.amount_minor, OperationKind::HoldCapture, timestamp_sec, reference, false))
    }

    pub fn void_hold(&mut self, hold_id: HoldId, timestamp_sec: u64, reference: &str) -> Result<i64, LedgerError> {
        let hold = self.holds.get(&hold_id).cloned().ok_or(LedgerError::HoldNotFound(hold_id))?;
        if matches!(hold.status, HoldStatus::Captured | HoldStatus::Voided) {
            return Err(LedgerError::HoldClosed { hold_id, status: hold.status });
        }
        let released = hold.remaining_minor;
        let acct = self.accounts.get_mut(&hold.account_id).ok_or(LedgerError::AccountNotFound(hold.account_id))?;
        acct.held_minor = acct.held_minor.saturating_sub(released);
        if let Some(slot) = self.holds.get_mut(&hold_id) {
            slot.remaining_minor = 0;
            slot.status = HoldStatus::Voided;
            slot.updated_at_sec = timestamp_sec;
        }
        self.append_journal(hold.account_id, hold.currency, PostingDirection::Credit, 0, OperationKind::HoldVoid, timestamp_sec, reference, false);
        Ok(released)
    }

    pub fn post_reversal(
        &mut self, account_id: AccountId, amount: Money, idempotency_key: &str, timestamp_sec: u64, reference: &str,
    ) -> Result<u64, LedgerError> {
        if !amount.is_positive() { return Err(LedgerError::InvalidAmount(amount.amount_minor)); }
        let fp = RequestFingerprint { account_id, currency: amount.currency, signed_amount_minor: -amount.amount_minor, kind: OperationKind::Chargeback };
        if let Some(existing) = self.check_idempotency(idempotency_key, &fp, timestamp_sec)? {
            return Ok(existing);
        }
        let acct = self.accounts.get_mut(&account_id).ok_or(LedgerError::AccountNotFound(account_id))?;
        Self::ensure_currency(acct.currency, amount.currency)?;
        acct.posted_minor = acct.posted_minor.checked_sub(amount.amount_minor).ok_or(LedgerError::Overflow)?;
        let seq = self.append_journal(account_id, amount.currency, PostingDirection::Debit, amount.amount_minor, OperationKind::Chargeback, timestamp_sec, reference, true);
        self.record_idempotency(idempotency_key, fp, seq, timestamp_sec);
        Ok(seq)
    }

    /// Returns total held balance across all active (open or partially captured) holds for an account.
    pub fn active_hold_sum(&self, account_id: AccountId) -> i64 {
        self.holds
            .values()
            .filter(|h| h.account_id == account_id && matches!(h.status, HoldStatus::Open | HoldStatus::PartiallyCaptured))
            .map(|h| h.remaining_minor)
            .sum()
    }

    /// Counts journal entries recorded for an account matching a specific operation kind.
    pub fn count_operations(&self, account_id: AccountId, kind: OperationKind) -> usize {
        self.journal.iter().filter(|e| e.account_id == account_id && e.kind == kind).count()
    }

    /// Returns an immutable snapshot of all active holds ordered by creation identifier.
    pub fn open_holds(&self, account_id: AccountId) -> Vec<&HoldRecord> {
        self.holds
            .values()
            .filter(|h| h.account_id == account_id && matches!(h.status, HoldStatus::Open | HoldStatus::PartiallyCaptured))
            .collect()
    }

    /// Verifies that the account's cached `held_minor` matches the sum of open hold remainders.
    pub fn verify_hold_invariant(&self, account_id: AccountId) -> Result<bool, LedgerError> {
        let acct = self.account(account_id)?;
        Ok(acct.held_minor == self.active_hold_sum(account_id))
    }
}
"""

ENGINE_LIB = """\
//! Settlement pricing, FX conversion, reserve withholding, and reconciliation.

pub mod reconcile;
pub mod settlement;

pub use reconcile::{ReconcileReport, ReconcileStatus, reconcile_batch};
pub use settlement::{
    FX_SCALE, FeeTier, SettlementBreakdown, SettlementConfig, apply_tiered_fee, compute_batch_net,
    convert_fx_minor, round_half_even_div,
};
"""

SETTLEMENT_RS = """\
//! Batch settlement engine: tiered fees, banker's rounding, FX, and reserve holdback.

use clearing_ledger::{Currency, LedgerError, Money};

/// Fixed-point denominator for FX rates (1.000_000 = 1,000,000).
pub const FX_SCALE: i64 = 1_000_000;

/// Basis-point denominator (100% = 10,000 bps).
pub const BPS_SCALE: i64 = 10_000;

/// Inclusive volume threshold and basis-point fee rate for tiered settlement pricing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeTier {
    /// Upper bound of gross volume (in minor units) for this tier; `None` means unbounded.
    pub max_gross_minor: Option<i64>,
    /// Fee rate in basis points (0..=10_000).
    pub rate_bps: i64,
}

/// Complete pricing and withholding configuration for one settlement batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementConfig {
    pub settlement_currency: Currency,
    pub fee_tiers: Vec<FeeTier>,
    pub minimum_fee_minor: i64,
    pub reserve_bps: i64,
    pub fx_rate_scaled: i64,
    pub base_to_quote: bool,
}

impl SettlementConfig {
    pub fn flat(currency: Currency, fee_bps: i64, reserve_bps: i64) -> Self {
        Self {
            settlement_currency: currency,
            fee_tiers: vec![FeeTier { max_gross_minor: None, rate_bps: fee_bps }],
            minimum_fee_minor: 0,
            reserve_bps,
            fx_rate_scaled: FX_SCALE,
            base_to_quote: true,
        }
    }

    pub fn validate(&self) -> Result<(), LedgerError> {
        if self.fx_rate_scaled <= 0 {
            return Err(LedgerError::InvalidFxRate(self.fx_rate_scaled));
        }
        if !(0..=BPS_SCALE).contains(&self.reserve_bps) {
            return Err(LedgerError::InvalidBasisPoints(self.reserve_bps));
        }
        for tier in &self.fee_tiers {
            if !(0..=BPS_SCALE).contains(&tier.rate_bps) {
                return Err(LedgerError::InvalidBasisPoints(tier.rate_bps));
            }
        }
        if self.minimum_fee_minor < 0 {
            return Err(LedgerError::InvalidAmount(self.minimum_fee_minor));
        }
        Ok(())
    }
}

/// Breakdown of one settled batch after FX conversion, fee deduction, and reserve holdback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettlementBreakdown {
    pub gross_source_minor: i64,
    pub gross_converted_minor: i64,
    pub fee_rate_bps: i64,
    pub fee_minor: i64,
    pub reserve_minor: i64,
    pub net_payout_minor: i64,
    pub currency: Currency,
}

/// Divides `numerator` by positive `denominator` using symmetric round-half-to-even.
///
/// Exact `.5` midpoints must round toward the nearest even integer for both positive
/// and negative numerators (e.g., `5 / 2 -> 2`, `7 / 2 -> 4`, `-5 / 2 -> -2`, `-7 / 2 -> -4`).
pub fn round_half_even_div(numerator: i128, denominator: i128) -> Result<i64, LedgerError> {
    if denominator <= 0 {
        return Err(LedgerError::InvalidAmount(denominator as i64));
    }
    // BUG (RFC REQ-14): truncates toward zero instead of banker's round-half-to-even.
    let q = numerator / denominator;
    i64::try_from(q).map_err(|_| LedgerError::Overflow)
}

/// Selects the effective fee rate in basis points for a batch gross volume.
pub fn select_fee_tier_bps(gross_minor: i64, tiers: &[FeeTier]) -> Result<i64, LedgerError> {
    if gross_minor < 0 {
        return Err(LedgerError::InvalidAmount(gross_minor));
    }
    if tiers.is_empty() {
        return Ok(0);
    }
    let mut fallback = tiers[tiers.len() - 1].rate_bps;
    for tier in tiers {
        if !(0..=BPS_SCALE).contains(&tier.rate_bps) {
            return Err(LedgerError::InvalidBasisPoints(tier.rate_bps));
        }
        match tier.max_gross_minor {
            Some(cap) if gross_minor <= cap => return Ok(tier.rate_bps),
            None => fallback = tier.rate_bps,
            _ => {}
        }
    }
    Ok(fallback)
}

/// Computes the settlement fee on `gross_minor` using tiered basis points and minimum floor.
pub fn apply_tiered_fee(
    gross_minor: i64,
    tiers: &[FeeTier],
    minimum_fee_minor: i64,
) -> Result<(i64, i64), LedgerError> {
    if gross_minor < 0 {
        return Err(LedgerError::InvalidAmount(gross_minor));
    }
    if minimum_fee_minor < 0 {
        return Err(LedgerError::InvalidAmount(minimum_fee_minor));
    }
    if gross_minor == 0 {
        return Ok((0, select_fee_tier_bps(0, tiers)?));
    }
    let bps = select_fee_tier_bps(gross_minor, tiers)?;
    let raw_fee = i128::from(gross_minor)
        .checked_mul(i128::from(bps))
        .ok_or(LedgerError::Overflow)?;
    let rounded = round_half_even_div(raw_fee, i128::from(BPS_SCALE))?;
    let fee = rounded.max(minimum_fee_minor).min(gross_minor);
    Ok((fee, bps))
}

/// Converts a minor-unit amount using a fixed-point FX rate scaled by `FX_SCALE`.
///
/// When `base_to_quote` is `true`, multiplies by `rate / FX_SCALE`.
/// When `base_to_quote` is `false`, divides by `rate / FX_SCALE` (i.e. `* FX_SCALE / rate`).
pub fn convert_fx_minor(
    amount_minor: i64,
    fx_rate_scaled: i64,
    base_to_quote: bool,
) -> Result<i64, LedgerError> {
    if fx_rate_scaled <= 0 {
        return Err(LedgerError::InvalidFxRate(fx_rate_scaled));
    }
    if fx_rate_scaled == FX_SCALE || amount_minor == 0 {
        return Ok(amount_minor);
    }
    // BUG (RFC REQ-17): always multiplies even when base_to_quote is false (quote -> base).
    let _ = base_to_quote;
    let num = i128::from(amount_minor)
        .checked_mul(i128::from(fx_rate_scaled))
        .ok_or(LedgerError::Overflow)?;
    round_half_even_div(num, i128::from(FX_SCALE))
}

/// Computes reserve holdback from post-fee net settled volume.
pub fn compute_reserve_holdback(post_fee_minor: i64, reserve_bps: i64) -> Result<i64, LedgerError> {
    if !(0..=BPS_SCALE).contains(&reserve_bps) {
        return Err(LedgerError::InvalidBasisPoints(reserve_bps));
    }
    if post_fee_minor <= 0 || reserve_bps == 0 {
        return Ok(0);
    }
    let num = i128::from(post_fee_minor)
        .checked_mul(i128::from(reserve_bps))
        .ok_or(LedgerError::Overflow)?;
    let reserve = round_half_even_div(num, i128::from(BPS_SCALE))?;
    Ok(reserve.min(post_fee_minor))
}

/// Evaluates the full settlement waterfall for a gross batch amount.
///
/// RFC ordering:
/// 1. Convert gross source amount to settlement currency via FX rate.
/// 2. Compute tiered settlement fee on gross converted volume.
/// 3. Subtract fee to obtain post-fee settled volume.
/// 4. Compute reserve withholding on post-fee settled volume.
/// 5. Net payout = gross converted - fee - reserve.
pub fn compute_batch_net(
    gross_source: Money,
    cfg: &SettlementConfig,
) -> Result<SettlementBreakdown, LedgerError> {
    cfg.validate()?;
    if gross_source.amount_minor < 0 {
        return Err(LedgerError::InvalidAmount(gross_source.amount_minor));
    }
    let gross_converted = convert_fx_minor(
        gross_source.amount_minor,
        cfg.fx_rate_scaled,
        cfg.base_to_quote,
    )?;

    // BUG (RFC REQ-18/REQ-19): computes reserve holdback BEFORE tiered fee,
    // and assesses the settlement fee on the reduced post-reserve amount.
    let reserve = compute_reserve_holdback(gross_converted, cfg.reserve_bps)?;
    let fee_basis = gross_converted.saturating_sub(reserve);
    let (fee, fee_rate_bps) = apply_tiered_fee(fee_basis, &cfg.fee_tiers, cfg.minimum_fee_minor)?;
    let net_payout = fee_basis.checked_sub(fee).ok_or(LedgerError::Overflow)?;

    Ok(SettlementBreakdown {
        gross_source_minor: gross_source.amount_minor,
        gross_converted_minor: gross_converted,
        fee_rate_bps,
        fee_minor: fee,
        reserve_minor: reserve,
        net_payout_minor: net_payout,
        currency: cfg.settlement_currency,
    })
}

/// Helper verifying that a breakdown satisfies exact conservation of minor units.
pub fn verify_conservation(b: &SettlementBreakdown) -> bool {
    match b.fee_minor.checked_add(b.reserve_minor).and_then(|x| x.checked_add(b.net_payout_minor)) {
        Some(total) => total == b.gross_converted_minor,
        None => false,
    }
}

/// Splits a settlement adjustment across merchant shares while preserving the total sum.
pub fn allocate_pro_rata(total_minor: i64, weights: &[i64]) -> Result<Vec<i64>, LedgerError> {
    if weights.is_empty() {
        return Ok(Vec::new());
    }
    let weight_sum: i128 = weights.iter().try_fold(0i128, |acc, &w| {
        if w < 0 {
            return Err(LedgerError::InvalidAmount(w));
        }
        acc.checked_add(i128::from(w)).ok_or(LedgerError::Overflow)
    })?;
    if weight_sum == 0 {
        return Err(LedgerError::InvalidAmount(0));
    }
    let mut allocs = Vec::with_capacity(weights.len());
    let mut assigned: i64 = 0;
    for (idx, &w) in weights.iter().enumerate() {
        if idx + 1 == weights.len() {
            allocs.push(total_minor.checked_sub(assigned).ok_or(LedgerError::Overflow)?);
        } else {
            let num = i128::from(total_minor)
                .checked_mul(i128::from(w))
                .ok_or(LedgerError::Overflow)?;
            let share = round_half_even_div(num, weight_sum)?;
            assigned = assigned.checked_add(share).ok_or(LedgerError::Overflow)?;
            allocs.push(share);
        }
    }
    Ok(allocs)
}

/// Computes blended effective fee rate in basis points for reporting dashboards.
pub fn effective_fee_bps(gross_minor: i64, fee_minor: i64) -> Result<i64, LedgerError> {
    if gross_minor <= 0 {
        return Ok(0);
    }
    let num = i128::from(fee_minor)
        .checked_mul(i128::from(BPS_SCALE))
        .ok_or(LedgerError::Overflow)?;
    round_half_even_div(num, i128::from(gross_minor))
}

/// Aggregates multiple batch breakdowns into a single consolidated currency summary.
///
/// Fails closed if any input breakdown uses a currency other than `expected_currency`.
pub fn summarize_settlement_batches(
    batches: &[SettlementBreakdown],
    expected_currency: Currency,
) -> Result<SettlementBreakdown, LedgerError> {
    let mut gross_src: i64 = 0;
    let mut gross_conv: i64 = 0;
    let mut fee_total: i64 = 0;
    let mut reserve_total: i64 = 0;
    let mut net_total: i64 = 0;
    for b in batches {
        if b.currency != expected_currency {
            return Err(LedgerError::CurrencyMismatch {
                expected: expected_currency,
                actual: b.currency,
            });
        }
        gross_src = gross_src.checked_add(b.gross_source_minor).ok_or(LedgerError::Overflow)?;
        gross_conv = gross_conv.checked_add(b.gross_converted_minor).ok_or(LedgerError::Overflow)?;
        fee_total = fee_total.checked_add(b.fee_minor).ok_or(LedgerError::Overflow)?;
        reserve_total = reserve_total.checked_add(b.reserve_minor).ok_or(LedgerError::Overflow)?;
        net_total = net_total.checked_add(b.net_payout_minor).ok_or(LedgerError::Overflow)?;
    }
    let blended_bps = effective_fee_bps(gross_conv, fee_total)?;
    Ok(SettlementBreakdown {
        gross_source_minor: gross_src,
        gross_converted_minor: gross_conv,
        fee_rate_bps: blended_bps,
        fee_minor: fee_total,
        reserve_minor: reserve_total,
        net_payout_minor: net_total,
        currency: expected_currency,
    })
}
"""

RECONCILE_RS = """\
//! Reconciliation windowing, tolerance checks, and reversal-aware delta verification.

use clearing_ledger::{
    AccountId, Currency, JournalEntry, LedgerError, OperationKind, PostingDirection,
};

/// Outcome classification comparing expected ledger delta to external bank statement delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileStatus {
    ExactMatch,
    WithinTolerance,
    OutOfBalance,
}

/// Detailed reconciliation report for one account, currency, and inclusive time window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub account_id: AccountId,
    pub currency: Currency,
    pub window_start_sec: u64,
    pub window_end_sec: u64,
    pub entries_considered: usize,
    pub reversals_considered: usize,
    pub gross_credits_minor: i64,
    pub gross_debits_minor: i64,
    pub expected_delta_minor: i64,
    pub external_delta_minor: i64,
    pub discrepancy_minor: i64,
    pub tolerance_minor: i64,
    pub status: ReconcileStatus,
}

impl ReconcileReport {
    pub fn is_balanced(&self) -> bool {
        matches!(self.status, ReconcileStatus::ExactMatch | ReconcileStatus::WithinTolerance)
    }
}

/// Filters journal entries belonging to `(account_id, currency)` inside `[start_sec, end_sec]`.
pub fn select_window_entries(
    entries: &[JournalEntry],
    account_id: AccountId,
    currency: Currency,
    start_sec: u64,
    end_sec: u64,
) -> Result<Vec<&JournalEntry>, LedgerError> {
    if start_sec > end_sec {
        return Err(LedgerError::InvalidWindow { start: start_sec, end: end_sec });
    }
    let selected = entries
        .iter()
        .filter(|e| {
            e.account_id == account_id
                && e.currency == currency
                && e.timestamp_sec >= start_sec
                && e.timestamp_sec <= end_sec
        })
        .collect();
    Ok(selected)
}

/// Determines whether a journal entry modifies posted balance (excluding auth/void memo rows).
pub fn affects_posted_balance(entry: &JournalEntry) -> bool {
    !matches!(entry.kind, OperationKind::HoldAuth | OperationKind::HoldVoid)
}

/// Sums gross credits, gross debits, signed net delta, and reversal count for selected entries.
pub fn summarize_entries(entries: &[&JournalEntry]) -> Result<(i64, i64, i64, usize), LedgerError> {
    let mut credits: i64 = 0;
    let mut debits: i64 = 0;
    let mut reversals: usize = 0;

    for entry in entries {
        if !affects_posted_balance(entry) {
            continue;
        }
        // BUG (RFC REQ-25): skips reversal/chargeback entries when computing expected net delta.
        if entry.is_reversal || entry.kind == OperationKind::Chargeback {
            continue;
        }
        match entry.direction {
            PostingDirection::Credit => {
                credits = credits.checked_add(entry.amount_minor).ok_or(LedgerError::Overflow)?;
            }
            PostingDirection::Debit => {
                debits = debits.checked_add(entry.amount_minor).ok_or(LedgerError::Overflow)?;
            }
        }
        if entry.is_reversal {
            reversals += 1;
        }
    }
    let net = credits.checked_sub(debits).ok_or(LedgerError::Overflow)?;
    Ok((credits, debits, net, reversals))
}

/// Classifies the absolute discrepancy against an inclusive tolerance threshold.
pub fn classify_discrepancy(discrepancy_minor: i64, tolerance_minor: i64) -> Result<ReconcileStatus, LedgerError> {
    if tolerance_minor < 0 {
        return Err(LedgerError::InvalidAmount(tolerance_minor));
    }
    let abs_diff = discrepancy_minor.checked_abs().ok_or(LedgerError::Overflow)?;
    if abs_diff == 0 {
        return Ok(ReconcileStatus::ExactMatch);
    }
    // BUG (RFC REQ-24): uses strict `<` instead of `<=` for inclusive tolerance boundary.
    if abs_diff < tolerance_minor {
        Ok(ReconcileStatus::WithinTolerance)
    } else {
        Ok(ReconcileStatus::OutOfBalance)
    }
}

/// Reconciles an account's journal entries inside `[window_start_sec, window_end_sec]`
/// against an external statement delta and inclusive tolerance band.
pub fn reconcile_batch(
    entries: &[JournalEntry],
    account_id: AccountId,
    currency: Currency,
    window_start_sec: u64,
    window_end_sec: u64,
    external_delta_minor: i64,
    tolerance_minor: i64,
) -> Result<ReconcileReport, LedgerError> {
    if tolerance_minor < 0 {
        return Err(LedgerError::InvalidAmount(tolerance_minor));
    }
    let window = select_window_entries(
        entries,
        account_id,
        currency,
        window_start_sec,
        window_end_sec,
    )?;
    let (credits, debits, expected_delta, reversals) = summarize_entries(&window)?;
    let discrepancy = expected_delta
        .checked_sub(external_delta_minor)
        .ok_or(LedgerError::Overflow)?;
    let status = classify_discrepancy(discrepancy, tolerance_minor)?;
    Ok(ReconcileReport {
        account_id,
        currency,
        window_start_sec,
        window_end_sec,
        entries_considered: window.len(),
        reversals_considered: reversals,
        gross_credits_minor: credits,
        gross_debits_minor: debits,
        expected_delta_minor: expected_delta,
        external_delta_minor,
        discrepancy_minor: discrepancy,
        tolerance_minor,
        status,
    })
}

/// Computes rolling posted balances across ordered entries starting from `opening_minor`.
pub fn rolling_balances(
    entries: &[JournalEntry],
    account_id: AccountId,
    currency: Currency,
    opening_minor: i64,
) -> Result<Vec<(u64, i64)>, LedgerError> {
    let mut running = opening_minor;
    let mut out = Vec::new();
    for entry in entries {
        if entry.account_id != account_id || entry.currency != currency {
            continue;
        }
        if !affects_posted_balance(entry) {
            continue;
        }
        match entry.direction {
            PostingDirection::Credit => {
                running = running.checked_add(entry.amount_minor).ok_or(LedgerError::Overflow)?;
            }
            PostingDirection::Debit => {
                running = running.checked_sub(entry.amount_minor).ok_or(LedgerError::Overflow)?;
            }
        }
        out.push((entry.seq, running));
    }
    Ok(out)
}

/// Checks whether a sorted list of journal sequence numbers has any missing gaps.
pub fn find_sequence_gaps(entries: &[JournalEntry]) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut prev: Option<u64> = None;
    for entry in entries {
        if let Some(p) = prev {
            if entry.seq > p + 1 {
                gaps.push((p + 1, entry.seq - 1));
            }
        }
        prev = Some(entry.seq);
    }
    gaps
}

/// Computes a deterministic FNV-1a digest over entries in the reconciliation window.
pub fn window_checksum(entries: &[&JournalEntry]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for entry in entries {
        for b in entry.seq.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        for b in entry.amount_minor.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        let tag = match entry.direction {
            PostingDirection::Credit => 1u64,
            PostingDirection::Debit => 2u64,
        };
        hash ^= tag;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        hash ^= u64::from(entry.is_reversal);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Aggregates total reversal volume for compliance dashboards.
pub fn total_reversal_minor(entries: &[&JournalEntry]) -> Result<i64, LedgerError> {
    let mut sum: i64 = 0;
    for entry in entries {
        if entry.is_reversal || entry.kind == OperationKind::Chargeback {
            sum = sum.checked_add(entry.amount_minor).ok_or(LedgerError::Overflow)?;
        }
    }
    Ok(sum)
}

/// Counts posted entries grouped by credit vs debit direction inside a slice.
///
/// Memo rows (`HoldAuth`, `HoldVoid`) are excluded to match `summarize_entries`.
pub fn count_posted_directions(entries: &[&JournalEntry]) -> (usize, usize) {
    let mut credits = 0usize;
    let mut debits = 0usize;
    for entry in entries {
        if !affects_posted_balance(entry) {
            continue;
        }
        match entry.direction {
            PostingDirection::Credit => credits += 1,
            PostingDirection::Debit => debits += 1,
        }
    }
    (credits, debits)
}

/// Returns the maximum absolute posting magnitude among posted entries in the slice.
pub fn max_posted_amount_minor(entries: &[&JournalEntry]) -> i64 {
    entries
        .iter()
        .filter(|e| affects_posted_balance(e))
        .map(|e| e.amount_minor.saturating_abs())
        .max()
        .unwrap_or(0)
}
"""

CONTRACT_TESTS = """\
use clearing_engine::{
    FX_SCALE, FeeTier, ReconcileStatus, SettlementConfig, apply_tiered_fee, compute_batch_net,
    convert_fx_minor, reconcile_batch, round_half_even_div,
};
use clearing_ledger::{AccountId, Currency, HoldStatus, Ledger, LedgerError, Money};

#[test]
fn t01_hold_partial_capture_and_void_releases_remainder() {
    let mut ledger = Ledger::default();
    let acct = AccountId(1);
    ledger.open_account(acct, Currency::Usd).unwrap();
    ledger.deposit(acct, Money::new(10_000, Currency::Usd), "dep-1", 100, "funding").unwrap();
    let hold = ledger.place_hold(acct, Money::new(6_000, Currency::Usd), 101, "auth-1").unwrap();
    assert_eq!(ledger.available_balance(acct).unwrap(), 4_000);
    ledger.capture_hold(hold, Money::new(2_500, Currency::Usd), 102, "cap-1").unwrap();
    assert_eq!(ledger.posted_balance(acct).unwrap(), 7_500);
    assert_eq!(ledger.held_balance(acct).unwrap(), 3_500);
    assert_eq!(ledger.hold(hold).unwrap().status, HoldStatus::PartiallyCaptured);
    let released = ledger.void_hold(hold, 103, "void-rem").unwrap();
    assert_eq!(released, 3_500);
    assert_eq!(ledger.available_balance(acct).unwrap(), 7_500);
}

#[test]
fn t02_hold_over_capture_rejected_atomically() {
    let mut ledger = Ledger::default();
    let acct = AccountId(2);
    ledger.open_account(acct, Currency::Usd).unwrap();
    ledger.deposit(acct, Money::new(20_000, Currency::Usd), "dep-2", 10, "funding").unwrap();
    let hold = ledger.place_hold(acct, Money::new(5_000, Currency::Usd), 11, "auth-2").unwrap();
    let err = ledger
        .capture_hold(hold, Money::new(5_001, Currency::Usd), 12, "over")
        .unwrap_err();
    assert!(matches!(err, LedgerError::HoldOverCapture { .. }), "got {err:?}");
    assert_eq!(ledger.posted_balance(acct).unwrap(), 20_000);
    assert_eq!(ledger.held_balance(acct).unwrap(), 5_000);
    assert_eq!(ledger.hold(hold).unwrap().remaining_minor, 5_000);
    assert_eq!(ledger.hold(hold).unwrap().status, HoldStatus::Open);
}

#[test]
fn t03_idempotency_replay_inclusive_window_and_conflict() {
    let mut ledger = Ledger::new(100);
    let acct = AccountId(3);
    ledger.open_account(acct, Currency::Eur).unwrap();
    let s1 = ledger.deposit(acct, Money::new(1_000, Currency::Eur), "k-1", 500, "first").unwrap();
    // Exact expiry boundary (500 + 100 == 600) is inclusive.
    let s2 = ledger.deposit(acct, Money::new(1_000, Currency::Eur), "k-1", 600, "retry").unwrap();
    assert_eq!(s1, s2);
    assert_eq!(ledger.posted_balance(acct).unwrap(), 1_000);
    // Same key with different amount must conflict inside window.
    let err = ledger
        .deposit(acct, Money::new(2_000, Currency::Eur), "k-1", 550, "conflict")
        .unwrap_err();
    assert!(matches!(err, LedgerError::IdempotencyConflict { .. }), "got {err:?}");
    assert_eq!(ledger.posted_balance(acct).unwrap(), 1_000);
}

#[test]
fn t04_round_half_even_positive_and_negative() {
    assert_eq!(round_half_even_div(5, 2).unwrap(), 2);
    assert_eq!(round_half_even_div(7, 2).unwrap(), 4);
    assert_eq!(round_half_even_div(-5, 2).unwrap(), -2);
    assert_eq!(round_half_even_div(-7, 2).unwrap(), -4);
    assert_eq!(round_half_even_div(9, 4).unwrap(), 2);
    assert_eq!(round_half_even_div(11, 4).unwrap(), 3);
}

#[test]
fn t05_fx_conversion_both_directions() {
    // 1.250000 rate: base->quote multiplies, quote->base divides.
    let rate = 1_250_000;
    assert_eq!(convert_fx_minor(10_000, rate, true).unwrap(), 12_500);
    assert_eq!(convert_fx_minor(12_500, rate, false).unwrap(), 10_000);
    assert_eq!(convert_fx_minor(10_000, FX_SCALE, false).unwrap(), 10_000);
}

#[test]
fn t06_tiered_fee_on_gross_before_reserve_withholding() {
    let cfg = SettlementConfig {
        settlement_currency: Currency::Usd,
        fee_tiers: vec![
            FeeTier { max_gross_minor: Some(50_000), rate_bps: 200 },
            FeeTier { max_gross_minor: None, rate_bps: 100 },
        ],
        minimum_fee_minor: 0,
        reserve_bps: 1_000,
        fx_rate_scaled: FX_SCALE,
        base_to_quote: true,
    };
    let b = compute_batch_net(Money::new(100_000, Currency::Usd), &cfg).unwrap();
    // Fee assessed on gross 100_000 (1% = 1_000), NOT post-reserve 90_000.
    assert_eq!(b.fee_minor, 1_000);
    // Reserve 10% assessed on post-fee 99_000 = 9_900.
    assert_eq!(b.reserve_minor, 9_900);
    assert_eq!(b.net_payout_minor, 89_100);
}

#[test]
fn t07_reconcile_inclusive_tolerance_boundary() {
    let mut ledger = Ledger::default();
    let acct = AccountId(7);
    ledger.open_account(acct, Currency::Usd).unwrap();
    ledger.deposit(acct, Money::new(5_000, Currency::Usd), "d-7", 1_000, "dep").unwrap();
    let rep = reconcile_batch(ledger.journal(), acct, Currency::Usd, 900, 1_100, 4_995, 5).unwrap();
    assert_eq!(rep.discrepancy_minor, 5);
    assert_eq!(rep.status, ReconcileStatus::WithinTolerance);
    assert!(rep.is_balanced());
}

#[test]
fn t08_reconcile_includes_reversals_and_fee_floor() {
    let mut ledger = Ledger::default();
    let acct = AccountId(8);
    ledger.open_account(acct, Currency::Usd).unwrap();
    ledger.deposit(acct, Money::new(10_000, Currency::Usd), "d-8", 2_000, "dep").unwrap();
    ledger.post_reversal(acct, Money::new(2_500, Currency::Usd), "r-8", 2_010, "cb").unwrap();
    let rep = reconcile_batch(ledger.journal(), acct, Currency::Usd, 1_900, 2_100, 7_500, 0).unwrap();
    assert_eq!(rep.expected_delta_minor, 7_500);
    assert_eq!(rep.reversals_considered, 1);
    assert_eq!(rep.status, ReconcileStatus::ExactMatch);
    let (fee, bps) = apply_tiered_fee(
        100,
        &[FeeTier { max_gross_minor: None, rate_bps: 100 }],
        25,
    )
    .unwrap();
    assert_eq!(bps, 100);
    assert_eq!(fee, 25);
}
"""

# ~45 lines, >= 16 KB of realistic dense single-line normative RFC paragraphs.
RFC_LINES = [
    "# RFC-042: Multi-Currency Clearing Ledger, Settlement Waterfall, and Reconciliation Protocol",
    "",
    "Status: Normative | Version: 2.4 | Owner: Clearing Infrastructure | Scope: `clearing-ledger`, `clearing-engine` | Precision: Signed 64-bit integer minor units (`i64`) with checked `i128` intermediates.",
    "",
    "## 1. Fundamental Monetary Representation & Double-Entry Accounting",
        "REQ-01 (Minor-Unit Representation): All monetary balances, holds, fees, reserves, adjustments, and reconciliation deltas across clearing-ledger and clearing-engine MUST be represented as exact signed integer minor units (for example cents for USD/EUR/GBP with exponent 2, whole yen for JPY with exponent 0) and floating-point arithmetic is strictly prohibited in settlement, rounding, FX conversion, or balance verification paths because binary representation error causes irreconcilable penny drift across multi-million-item clearing batches and triggers downstream regulatory audit exceptions during end-of-day Nostro/Vostro close cycles.",
    "REQ-02 (Checked Intermediate Arithmetic): Every addition, subtraction, multiplication, or scaling operation on monetary amounts MUST detect signed 64-bit overflow and return `LedgerError::Overflow` rather than silently wrapping or saturating in ways that alter economic value; intermediate products such as `amount_minor * rate_bps` and `amount_minor * fx_rate_scaled` MUST widen to `i128` prior to rounding back into `i64` with checked conversion so extreme institutional batch totals never corrupt principal, fee, or reserve balances.",
    "REQ-03 (Single-Currency Accounts): Each ledger account is bound at creation time to a single immutable `Currency`, and every deposit, authorization hold, capture, reversal, and reconciliation filter MUST validate currency equality and fail closed with `LedgerError::CurrencyMismatch` whenever an incoming instruction presents a mismatched currency code so cross-currency balances can never silently comingle in the same ledger bucket or distort multi-currency treasury exposure reports.",
    "REQ-04 (Authorization Hold Capture Bounds & Atomicity): When `capture_hold` is invoked for an open or partially captured hold, the requested `capture_amount.amount_minor` MUST be strictly positive and MUST NOT exceed `hold.remaining_minor`; any request where `capture_amount.amount_minor > hold.remaining_minor` MUST fail immediately with `LedgerError::HoldOverCapture { hold_id, remaining, requested }` BEFORE mutating `account.posted_minor`, `account.held_minor`, `hold.captured_minor`, `hold.remaining_minor`, `hold.status`, or appending any journal entry, guaranteeing strict atomic rollback semantics even under repeated partial captures.",
    "REQ-05 (Partial Capture Lifecycle): Valid partial captures reduce `hold.remaining_minor` and `account.held_minor` by exactly the captured minor units while deducting `account.posted_minor` by the same amount, transitioning the hold to `HoldStatus::PartiallyCaptured` if `remaining_minor > 0` or `HoldStatus::Captured` when `remaining_minor == 0`; subsequent capture or void calls on a `Captured` or `Voided` hold MUST return `LedgerError::HoldClosed` with the terminal status preserved verbatim for dispute diagnostics.",
    "REQ-06 (Hold Void Semantics): Voiding an `Open` or `PartiallyCaptured` hold releases exactly `hold.remaining_minor` back into `available_minor` by decrementing `account.held_minor`, sets `hold.remaining_minor = 0`, marks `hold.status = HoldStatus::Voided`, emits a zero-posting memo journal row (`OperationKind::HoldVoid`) that does not affect `posted_minor`, and returns the exact released amount without altering prior settled captures or invalidating previously posted journal sequence numbers.",
    "REQ-07 (Available Balance & Non-Negative Authorization): Authorization holds reserve funds against `available_minor = posted_minor - held_minor`; placing a new hold MUST reject requests exceeding `available_minor` with `LedgerError::InsufficientFunds` without creating a partial hold record or modifying sequence counters, ensuring merchant settlements cannot double-spend funds already committed to pending authorizations or produce negative spendable balances.",
    "## 2. Idempotency Keys, Replay Windows & Conflict Protection",
    "REQ-08 (Inclusive Replay Window Boundary): Every idempotent ledger mutation (`deposit`, `post_reversal`, and future mutating commands) records an `expires_at_sec = created_at_sec + idempotency_window_sec`; a replay arriving at timestamp `now_sec` is considered INSIDE the active replay window whenever `now_sec <= expires_at_sec` (inclusive equality boundary), meaning a retry delivered at the exact expiration second MUST still be deduplicated rather than executing a duplicate financial posting or issuing a second settlement receipt.",
    "REQ-09 (Payload Conflict Rejection): When an idempotency key matches an existing record whose replay window is still active (`now_sec <= expires_at_sec`), the ledger MUST compare the full normalized `RequestFingerprint` (`account_id`, `currency`, `signed_amount_minor`, `kind`) against the stored fingerprint; if ANY field differs, the call MUST fail with `LedgerError::IdempotencyConflict { key }` without mutating balances, holds, journal entries, or extending the expiry timestamp.",
    "REQ-10 (Exact Replay Return Value): When an idempotency key matches an active record AND the normalized `RequestFingerprint` is identical, the ledger MUST return `Ok(existing.journal_seq)` without appending a duplicate journal row, incrementing `sequence_count`, or altering `posted_minor`, thereby ensuring at-most-once economic execution across network retries, queue redeliveries, and active-active coordinator failovers.",
    "REQ-11 (Post-Expiry Key Reuse): Only when `now_sec > expires_at_sec` (strictly greater than the expiration boundary) is the prior idempotency record treated as expired, allowing a new request with the same key to execute normally and replace the stored record with the new fingerprint, sequence number, and updated `expires_at_sec` calculated from `now_sec`; callers requiring indefinite deduplication must configure a wider window explicitly.",
    "REQ-12 (Signed Amount Normalization for Reversals): Idempotency fingerprints distinguish debits and credits by storing `signed_amount_minor` alongside `OperationKind`; deposits store `+amount_minor` with `OperationKind::Deposit` while chargebacks/reversals store `-amount_minor` with `OperationKind::Chargeback` so reusing the same external key across opposite flow directions inside the replay window is deterministically caught as a conflict even when the unsigned magnitude matches.",
    "REQ-13 (Error Atomicity on Validation Failure): Non-positive amounts, unknown accounts, currency mismatches, and idempotency conflicts MUST return errors before inserting any idempotency entry, ensuring a malformed first attempt never poisons a valid retry carrying the same key after the caller corrects the defect or resolves a transient account provisioning race.",
    "## 3. Rounding Mode, Tiered Fee Schedules & FX Conversion",
    "REQ-14 (Symmetric Round-Half-to-Even): All integer division rounding inside `clearing-engine` (`round_half_even_div(numerator, denominator)` with `denominator > 0`) MUST implement IEEE 754 / banker's round-half-to-even symmetrically for both positive and negative numerators: remainders strictly less than half round toward zero, remainders strictly greater than half round away from zero, and exact half remainders (`2 * |rem| == denominator`) round toward the nearest even quotient (`5/2 -> 2`, `7/2 -> 4`, `-5/2 -> -2`, `-7/2 -> -4`, `15/10 -> 2`, `25/10 -> 2`, `-25/10 -> -2`, `-35/10 -> -4`).",
    "REQ-15 (Tiered Basis-Point Fee Selection): Fee schedules consist of ordered `FeeTier` thresholds evaluated against the batch gross converted volume in minor units; the first tier where `gross_minor <= max_gross_minor` applies, or the unbounded fallback tier (`max_gross_minor == None`) if no bounded tier matches; rates outside `0..=10_000` basis points or negative minimum fees MUST fail closed with `LedgerError::InvalidBasisPoints` or `LedgerError::InvalidAmount` before any payout instruction is materialized.",
    "REQ-16 (Minimum Fee Floor & Gross Cap): Once the rounded percentage fee is computed via `round_half_even_div(gross_minor * rate_bps, 10_000)`, zero-gross batches yield exactly zero fee, while positive-gross batches apply `fee = rounded_fee.max(minimum_fee_minor).min(gross_minor)` so small transactions honor the contractual floor without ever charging more than 100% of gross batch value or driving merchant net settlement negative solely from a fee floor.",
    "REQ-17 (Bidirectional FX Conversion): Fixed-point FX rates use `FX_SCALE = 1_000_000` representing the exact quote units per single base unit; `convert_fx_minor(amount_minor, fx_rate_scaled, base_to_quote)` MUST multiply `amount_minor * fx_rate_scaled / FX_SCALE` when `base_to_quote == true` (base to quote) and MUST divide `amount_minor * FX_SCALE / fx_rate_scaled` when `base_to_quote == false` (quote to base), rounding exact midpoints with `round_half_even_div` and rejecting non-positive rates with `LedgerError::InvalidFxRate`.",
    "REQ-18 (Settlement Fee Basis Before Reserve Withholding): In `compute_batch_net`, the tiered settlement fee MUST be evaluated and deducted on the **gross converted settled volume** BEFORE any rolling reserve holdback is calculated; subtracting reserve holdback prior to fee calculation under-prices high-risk merchants, selects the wrong fee tier at threshold boundaries, and violates network interchange pass-through disclosures.",
    "REQ-19 (Reserve Withholding & Net Conservation): After computing `fee_minor` on `gross_converted_minor`, the engine computes `post_fee_minor = gross_converted_minor - fee_minor`, calculates `reserve_minor = round_half_even_div(post_fee_minor * reserve_bps, 10_000)` clamped to `post_fee_minor`, and sets `net_payout_minor = post_fee_minor - reserve_minor`; every emitted `SettlementBreakdown` MUST satisfy exact conservation `fee_minor + reserve_minor + net_payout_minor == gross_converted_minor`.",
    "REQ-20 (Pro-Rata Allocation Sum Invariant): When `allocate_pro_rata` distributes adjustments or fees across merchant shares by non-negative integer weights, individual shares use `round_half_even_div` and the final non-empty slot absorbs the exact residual so the sum of returned allocations equals `total_minor` without creating or destroying minor units under any weight ratio.",
    "## 4. Settlement Cutoffs, Reserves & Auditability",
    "REQ-21 (Batch Cutoff Determinism): Settlement batch boundaries operate on half-open or closed UTC epoch seconds specified explicitly by the caller; `clearing-engine` MUST remain completely pure and deterministic with zero implicit calls to wall-clock time (`SystemTime::now`) so historical clearing batches replay identically during regulatory audits, restated close cycles, and dispute arbitration.",
    "REQ-22 (Reserve Release Accounting): Reserve holdbacks withhold liquidity temporarily from merchant payout batches without altering merchant gross sales reporting; downstream reconciliation compares gross credits, fee deductions, reserve holdbacks, and reversals separately rather than conflating reserve holdbacks with irreversible losses, refunds, or network chargebacks.",
    "REQ-23 (Invalid Configuration Rejection): `SettlementConfig::validate` MUST execute before any FX conversion or fee selection in `compute_batch_net`, rejecting zero or negative FX rates, out-of-range basis points for either `reserve_bps` or any `FeeTier`, negative minimum fees, or negative gross source amounts with typed `LedgerError` variants so invalid pricing configs never silently yield zero payouts.",
    "## 5. Reconciliation Windows, Tolerance Bands & Reversals",
    "REQ-24 (Inclusive Reconciliation Tolerance Boundary): When comparing `expected_delta_minor` against `external_delta_minor`, let `discrepancy_minor = expected_delta_minor - external_delta_minor` and `abs_diff = discrepancy_minor.abs()`; `abs_diff == 0` MUST classify as `ReconcileStatus::ExactMatch`, `0 < abs_diff <= tolerance_minor` (inclusive equality boundary) MUST classify as `ReconcileStatus::WithinTolerance`, and `abs_diff > tolerance_minor` MUST classify as `ReconcileStatus::OutOfBalance` for both positive and negative discrepancies.",
    "REQ-25 (Reversal & Chargeback Inclusion in Net Delta): When summarizing journal entries inside `[window_start_sec, window_end_sec]`, `summarize_entries` MUST include reversal and chargeback postings (`entry.is_reversal == true` or `entry.kind == OperationKind::Chargeback`) in `gross_credits_minor`/`gross_debits_minor` and `expected_delta_minor`, while also incrementing `reversals_considered` for each reversal entry so bank statements reflecting disputed debits reconcile accurately against posted ledger balances.",
    "REQ-26 (Memo Row Exclusion): Authorization holds (`OperationKind::HoldAuth`) and hold voids (`OperationKind::HoldVoid`) are memo-only entries that reserve or release available funds without changing `posted_minor`; both `summarize_entries` and `rolling_balances` MUST exclude them from posted delta calculations so authorization churn never triggers false reconciliation breaks or overstates gross turnover.",
    "REQ-27 (Inclusive Window Selection): `select_window_entries` filters journal entries matching `(account_id, currency)` with `window_start_sec <= timestamp_sec <= window_end_sec`; passing `window_start_sec > window_end_sec` MUST return `Err(LedgerError::InvalidWindow { start, end })` rather than silently returning an empty balanced report that hides missing ledger data.",
    "REQ-28 (Rolling Balance Continuity): For any account and currency, starting from the opening posted balance before the window and applying each posted credit (`+amount_minor`) and debit (`-amount_minor`) in ascending `seq` order MUST yield the exact final `posted_minor` recorded on the account, including every chargeback, refund, fee assessment, and reversal entry posted inside the replay horizon.",
    "REQ-29 (Sequence Gap Detection): Monotonically increasing journal sequence numbers (`next_seq` starting at 1) allow `find_sequence_gaps` to surface any missing range `(expected_start, expected_end)` indicative of dropped audit records or partial replay imports prior to certifying period close or generating merchant tax statements.",
    "REQ-30 (Deterministic Window Checksum): `window_checksum` computes a stable 64-bit FNV-1a digest over each selected entry's sequence number, minor-unit amount, direction tag, and reversal flag so reconciliation reports can be cryptographically compared across distributed clearing nodes without relying on platform-dependent hash randomization or endianness assumptions.",
    "## 6. Operational & Compliance Verification Requirements",
    "REQ-31 (Negative-Test Coverage): Verification suites MUST assert not only nominal happy-path flows (deposit, partial capture, void, standard settlement, exact match) but also boundary and adversarial cases: over-capture by 1 minor unit leaving state untouched, idempotency replay at exact `expires_at_sec`, conflicting amount/kind under active key, positive and negative `.5` rounding midpoints, quote-to-base FX conversion with non-unit rate, tiered fee calculated before reserve withholding, discrepancy equal to `tolerance_minor`, and chargeback/reversal deltas inside the reconciliation window.",
    "REQ-32 (Zero-Warning Static Analysis): Production and test targets across both workspace crates MUST compile cleanly under `cargo clippy --workspace --all-targets --offline -- -D warnings` with zero compiler warnings, zero dead code, and zero unused imports across both library crates and integration test binaries.",
    "REQ-33 (Public API Stability): Fixes MUST preserve every exported type, struct field, enum variant, error variant, and function signature across `clearing-ledger` and `clearing-engine` so downstream settlement orchestrators and hidden compliance tests link and execute without modification.",
]


def _write(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    _write(workspace / "Cargo.toml", WORKSPACE_CARGO)
    _write(workspace / "docs" / "RFC_SETTLEMENT.md", "\n".join(RFC_LINES) + "\n")
    _write(workspace / "crates" / "clearing-ledger" / "Cargo.toml", LEDGER_CARGO)
    _write(workspace / "crates" / "clearing-ledger" / "src" / "lib.rs", LEDGER_LIB)
    _write(workspace / "crates" / "clearing-ledger" / "src" / "types.rs", LEDGER_TYPES)
    _write(workspace / "crates" / "clearing-ledger" / "src" / "ledger.rs", LEDGER_RS)
    _write(workspace / "crates" / "clearing-engine" / "Cargo.toml", ENGINE_CARGO)
    _write(workspace / "crates" / "clearing-engine" / "src" / "lib.rs", ENGINE_LIB)
    _write(workspace / "crates" / "clearing-engine" / "src" / "settlement.rs", SETTLEMENT_RS)
    _write(workspace / "crates" / "clearing-engine" / "src" / "reconcile.rs", RECONCILE_RS)
    _write(workspace / "crates" / "clearing-engine" / "tests" / "contract_tests.rs", CONTRACT_TESTS)

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Bench Setup"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.invalid"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial clearing-rs workspace"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
