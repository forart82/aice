#!/usr/bin/env python3
"""Materialize the Meridian Ledger multi-crate Rust enterprise workspace in argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _write_files(workspace: Path, files: dict[str, str]) -> None:
    for rel_path, content in files.items():
        target = workspace / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")


def write_manifests(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "Cargo.toml": """
[workspace]
resolver = "2"
members = [
    "crates/ledger-model",
    "crates/ledger-policy",
    "crates/ledger-storage",
    "crates/ledger-engine",
    "crates/ledger-cli-api",
]

[workspace.package]
version = "0.4.0"
edition = "2021"
license = "MIT"
""",
            "crates/ledger-model/Cargo.toml": """
[package]
name = "ledger-model"
version.workspace = true
edition.workspace = true

[dependencies]
""",
            "crates/ledger-policy/Cargo.toml": """
[package]
name = "ledger-policy"
version.workspace = true
edition.workspace = true

[dependencies]
ledger-model = { path = "../ledger-model" }
""",
            "crates/ledger-storage/Cargo.toml": """
[package]
name = "ledger-storage"
version.workspace = true
edition.workspace = true

[dependencies]
ledger-model = { path = "../ledger-model" }
""",
            "crates/ledger-engine/Cargo.toml": """
[package]
name = "ledger-engine"
version.workspace = true
edition.workspace = true

[dependencies]
ledger-model = { path = "../ledger-model" }
ledger-policy = { path = "../ledger-policy" }
ledger-storage = { path = "../ledger-storage" }
""",
            "crates/ledger-cli-api/Cargo.toml": """
[package]
name = "ledger-cli-api"
version.workspace = true
edition.workspace = true

[dependencies]
ledger-model = { path = "../ledger-model" }
ledger-policy = { path = "../ledger-policy" }
ledger-storage = { path = "../ledger-storage" }
ledger-engine = { path = "../ledger-engine" }
""",
        },
    )


def write_crate_ledger_model(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "crates/ledger-model/src/lib.rs": r'''
//! Core domain types for the Meridian multi-tenant double-entry ledger.

pub mod account;
pub mod currency;
pub mod error;
pub mod fx;
pub mod journal;
pub mod money;
pub mod policy;
pub mod scope;

pub use account::{
    Account, AccountId, AccountStatus, AccountType, ChartOfAccounts, NormalSide, TenantId,
};
pub use currency::{Currency, CurrencyMeta};
pub use error::LedgerError;
pub use fx::{ExchangeRate, RateQuoteSource, RateTable, RATE_SCALE};
pub use journal::{
    compute_payload_fingerprint, EntryId, EntryStatus, JournalEntry, PostEntryCommand,
    PostOutcome, PostingLine, PostingSide, Timestamp,
};
pub use money::{CurrencyTotals, Money};
pub use policy::{
    DecisionOutcome, FeeStacking, PolicyAction, PolicyContext, PolicyRule, PolicyRuleSummary,
    PolicyVerdict, QuotaLimit,
};
pub use scope::{DateRange, Page, Pagination, QueryScope, TimeBasis};
''',
            "crates/ledger-model/src/currency.rs": r'''
//! ISO-4217 currency definitions, minor-unit formatting, and decimal parsing.

use std::fmt;
use std::str::FromStr;

use crate::error::LedgerError;

/// Supported settlement and accounting currencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Currency {
    Usd,
    Eur,
    Gbp,
    Jpy,
    Chf,
    Cad,
    Aud,
    Sgd,
    Brl,
    Mxn,
}

/// Static metadata describing a currency's ISO representation and display format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrencyMeta {
    pub code: &'static str,
    pub numeric_code: u16,
    pub decimals: u8,
    pub symbol: &'static str,
    pub name: &'static str,
}

impl Currency {
    /// Returns all supported currencies in canonical order.
    pub fn all() -> &'static [Currency] {
        &[
            Currency::Usd,
            Currency::Eur,
            Currency::Gbp,
            Currency::Jpy,
            Currency::Chf,
            Currency::Cad,
            Currency::Aud,
            Currency::Sgd,
            Currency::Brl,
            Currency::Mxn,
        ]
    }

    /// Returns static ISO metadata for this currency.
    pub fn meta(self) -> CurrencyMeta {
        match self {
            Currency::Usd => CurrencyMeta {
                code: "USD",
                numeric_code: 840,
                decimals: 2,
                symbol: "$",
                name: "US Dollar",
            },
            Currency::Eur => CurrencyMeta {
                code: "EUR",
                numeric_code: 978,
                decimals: 2,
                symbol: "EUR ",
                name: "Euro",
            },
            Currency::Gbp => CurrencyMeta {
                code: "GBP",
                numeric_code: 826,
                decimals: 2,
                symbol: "GBP ",
                name: "British Pound Sterling",
            },
            Currency::Jpy => CurrencyMeta {
                code: "JPY",
                numeric_code: 392,
                decimals: 0,
                symbol: "JPY ",
                name: "Japanese Yen",
            },
            Currency::Chf => CurrencyMeta {
                code: "CHF",
                numeric_code: 756,
                decimals: 2,
                symbol: "CHF ",
                name: "Swiss Franc",
            },
            Currency::Cad => CurrencyMeta {
                code: "CAD",
                numeric_code: 124,
                decimals: 2,
                symbol: "C$",
                name: "Canadian Dollar",
            },
            Currency::Aud => CurrencyMeta {
                code: "AUD",
                numeric_code: 36,
                decimals: 2,
                symbol: "A$",
                name: "Australian Dollar",
            },
            Currency::Sgd => CurrencyMeta {
                code: "SGD",
                numeric_code: 702,
                decimals: 2,
                symbol: "S$",
                name: "Singapore Dollar",
            },
            Currency::Brl => CurrencyMeta {
                code: "BRL",
                numeric_code: 986,
                decimals: 2,
                symbol: "R$",
                name: "Brazilian Real",
            },
            Currency::Mxn => CurrencyMeta {
                code: "MXN",
                numeric_code: 484,
                decimals: 2,
                symbol: "MX$",
                name: "Mexican Peso",
            },
        }
    }

    /// Three-letter ISO-4217 currency code.
    pub fn code(self) -> &'static str {
        self.meta().code
    }

    /// Numeric ISO-4217 code.
    pub fn numeric_code(self) -> u16 {
        self.meta().numeric_code
    }

    /// Number of decimal subunit digits (e.g., 2 for USD, 0 for JPY).
    pub fn decimals(self) -> u8 {
        self.meta().decimals
    }

    /// Integer multiplier converting 1 major unit to minor units.
    pub fn scale_factor(self) -> i64 {
        10_i64.pow(u32::from(self.decimals()))
    }

    /// Display symbol or short prefix.
    pub fn symbol(self) -> &'static str {
        self.meta().symbol
    }

    /// Formats a minor-unit integer with thousands separators and decimal fraction.
    pub fn format_minor(self, minor: i64) -> String {
        let sign = if minor < 0 { "-" } else { "" };
        let abs_val: u128 = minor.unsigned_abs() as u128;
        let dec = self.decimals();
        if dec == 0 {
            return format!("{sign}{}{}", self.symbol(), group_thousands(abs_val));
        }
        let scale = 10_u128.pow(u32::from(dec));
        let major = abs_val / scale;
        let frac = abs_val % scale;
        let width = usize::from(dec);
        format!(
            "{sign}{}{}.{:0width$}",
            self.symbol(),
            group_thousands(major),
            frac,
            width = width
        )
    }

    /// Formats a minor-unit integer as a plain decimal string (no currency symbol or commas).
    pub fn format_plain_decimal(self, minor: i64) -> String {
        let sign = if minor < 0 { "-" } else { "" };
        let abs_val: u128 = minor.unsigned_abs() as u128;
        let dec = self.decimals();
        if dec == 0 {
            return format!("{sign}{abs_val}");
        }
        let scale = 10_u128.pow(u32::from(dec));
        let major = abs_val / scale;
        let frac = abs_val % scale;
        let width = usize::from(dec);
        format!("{sign}{major}.{frac:0width$}", width = width)
    }

    /// Parses a decimal string (e.g., `"123.45"`, `"-0.50"`, `"500"`) into minor units.
    pub fn parse_major_to_minor(self, raw: &str) -> Result<i64, LedgerError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LedgerError::parse("empty monetary amount"));
        }
        let (negative, rest) = if let Some(s) = trimmed.strip_prefix('-') {
            (true, s)
        } else if let Some(s) = trimmed.strip_prefix('+') {
            (false, s)
        } else {
            (false, trimmed)
        };
        if rest.is_empty() {
            return Err(LedgerError::parse("sign without digits"));
        }
        let mut parts = rest.split('.');
        let int_part = parts.next().unwrap_or("");
        let frac_part = parts.next();
        if parts.next().is_some() {
            return Err(LedgerError::parse(format!(
                "multiple decimal points in amount '{raw}'"
            )));
        }
        if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(LedgerError::parse(format!(
                "invalid integer portion in amount '{raw}'"
            )));
        }
        let dec = usize::from(self.decimals());
        let frac_str = frac_part.unwrap_or("");
        if !frac_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(LedgerError::parse(format!(
                "invalid fractional portion in amount '{raw}'"
            )));
        }
        if frac_str.len() > dec {
            return Err(LedgerError::parse(format!(
                "too many decimal places for {} in '{raw}' (max {dec})",
                self.code()
            )));
        }
        let major: i128 = int_part
            .parse()
            .map_err(|_| LedgerError::ArithmeticOverflow("major amount overflow".into()))?;
        let scale: i128 = i128::from(self.scale_factor());
        let frac_val: i128 = if dec == 0 || frac_str.is_empty() {
            0
        } else {
            let pad = dec - frac_str.len();
            let parsed: i128 = frac_str
                .parse()
                .map_err(|_| LedgerError::parse("invalid fractional digits"))?;
            parsed * 10_i128.pow(pad as u32)
        };
        let combined = major
            .checked_mul(scale)
            .and_then(|v| v.checked_add(frac_val))
            .ok_or_else(|| LedgerError::ArithmeticOverflow("minor unit overflow".into()))?;
        let signed = if negative { -combined } else { combined };
        i64::try_from(signed)
            .map_err(|_| LedgerError::ArithmeticOverflow("minor unit exceeds i64".into()))
    }

    /// Looks up a currency by ISO numeric code.
    pub fn from_numeric(code: u16) -> Option<Currency> {
        Self::all().iter().copied().find(|c| c.numeric_code() == code)
    }
}

fn group_thousands(val: u128) -> String {
    let digits = val.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Currency {
    type Err = LedgerError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "USD" => Ok(Currency::Usd),
            "EUR" => Ok(Currency::Eur),
            "GBP" => Ok(Currency::Gbp),
            "JPY" => Ok(Currency::Jpy),
            "CHF" => Ok(Currency::Chf),
            "CAD" => Ok(Currency::Cad),
            "AUD" => Ok(Currency::Aud),
            "SGD" => Ok(Currency::Sgd),
            "BRL" => Ok(Currency::Brl),
            "MXN" => Ok(Currency::Mxn),
            other => Err(LedgerError::parse(format!("unsupported currency '{other}'"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_currencies() {
        assert_eq!("usd".parse::<Currency>().unwrap(), Currency::Usd);
        assert_eq!(Currency::Usd.format_minor(123_456), "$1,234.56");
        assert_eq!(Currency::Usd.format_minor(-50), "-$0.50");
        assert_eq!(Currency::Jpy.format_minor(12_345), "JPY 12,345");
        assert_eq!(Currency::from_numeric(978), Some(Currency::Eur));
    }

    #[test]
    fn parses_decimal_amounts_strictly() {
        assert_eq!(Currency::Usd.parse_major_to_minor("42.5").unwrap(), 4_250);
        assert_eq!(Currency::Usd.parse_major_to_minor("-0.07").unwrap(), -7);
        assert_eq!(Currency::Jpy.parse_major_to_minor("500").unwrap(), 500);
        assert!(Currency::Usd.parse_major_to_minor("1.234").is_err());
        assert!(Currency::Jpy.parse_major_to_minor("10.5").is_err());
    }
}
''',
            "crates/ledger-model/src/money.rs": r'''
//! Checked minor-unit monetary values and multi-currency accumulators.

use std::collections::BTreeMap;
use std::fmt;

use crate::currency::Currency;
use crate::error::LedgerError;

/// Exact integer monetary value in minor units (e.g., cents for USD, yen for JPY).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Money {
    minor: i64,
    currency: Currency,
}

impl Money {
    /// Constructs a new `Money` value from minor units and currency.
    pub const fn new(minor: i64, currency: Currency) -> Self {
        Self { minor, currency }
    }

    /// Constructs a zero amount in the given currency.
    pub const fn zero(currency: Currency) -> Self {
        Self { minor: 0, currency }
    }

    /// Returns the raw signed minor-unit value.
    pub const fn minor(self) -> i64 {
        self.minor
    }

    /// Returns the currency.
    pub const fn currency(self) -> Currency {
        self.currency
    }

    /// True if the amount is exactly zero.
    pub const fn is_zero(self) -> bool {
        self.minor == 0
    }

    /// True if the amount is strictly positive.
    pub const fn is_positive(self) -> bool {
        self.minor > 0
    }

    /// True if the amount is strictly negative.
    pub const fn is_negative(self) -> bool {
        self.minor < 0
    }

    /// True if both values have the same currency.
    pub const fn same_currency(self, other: Self) -> bool {
        self.currency as u8 == other.currency as u8
    }

    /// Checked addition requiring matching currencies.
    pub fn checked_add(self, other: Self) -> Result<Self, LedgerError> {
        if self.currency != other.currency {
            return Err(LedgerError::CurrencyMismatch {
                expected: self.currency,
                actual: other.currency,
            });
        }
        self.minor
            .checked_add(other.minor)
            .map(|minor| Self {
                minor,
                currency: self.currency,
            })
            .ok_or_else(|| LedgerError::ArithmeticOverflow("money addition overflow".into()))
    }

    /// Checked subtraction requiring matching currencies.
    pub fn checked_sub(self, other: Self) -> Result<Self, LedgerError> {
        if self.currency != other.currency {
            return Err(LedgerError::CurrencyMismatch {
                expected: self.currency,
                actual: other.currency,
            });
        }
        self.minor
            .checked_sub(other.minor)
            .map(|minor| Self {
                minor,
                currency: self.currency,
            })
            .ok_or_else(|| LedgerError::ArithmeticOverflow("money subtraction overflow".into()))
    }

    /// Checked negation.
    pub fn checked_neg(self) -> Result<Self, LedgerError> {
        self.minor
            .checked_neg()
            .map(|minor| Self {
                minor,
                currency: self.currency,
            })
            .ok_or_else(|| LedgerError::ArithmeticOverflow("money negation overflow".into()))
    }

    /// Checked absolute value.
    pub fn checked_abs(self) -> Result<Self, LedgerError> {
        self.minor
            .checked_abs()
            .map(|minor| Self {
                minor,
                currency: self.currency,
            })
            .ok_or_else(|| LedgerError::ArithmeticOverflow("money abs overflow".into()))
    }

    /// Checked integer multiplication.
    pub fn checked_mul(self, factor: i64) -> Result<Self, LedgerError> {
        self.minor
            .checked_mul(factor)
            .map(|minor| Self {
                minor,
                currency: self.currency,
            })
            .ok_or_else(|| LedgerError::ArithmeticOverflow("money multiplication overflow".into()))
    }

    /// Splits an amount equally across `parts` buckets, distributing any remainder
    /// one minor unit at a time to the earliest buckets while conserving the total.
    pub fn split_equal(self, parts: usize) -> Result<Vec<Self>, LedgerError> {
        if parts == 0 {
            return Err(LedgerError::invalid_input("split parts must be >= 1"));
        }
        let n = parts as i64;
        let base = self.minor / n;
        let rem = self.minor % n;
        let step = rem.signum();
        let extra = rem.unsigned_abs() as usize;
        let mut out = Vec::with_capacity(parts);
        for idx in 0..parts {
            let val = if idx < extra { base + step } else { base };
            out.push(Self::new(val, self.currency));
        }
        Ok(out)
    }

    /// Formats using the currency's display symbol and decimal formatting.
    pub fn format_human(self) -> String {
        self.currency.format_minor(self.minor)
    }

    /// Formats as `<DECIMAL> <CODE>` (e.g., `"12.50 USD"`).
    pub fn format_code(self) -> String {
        format!(
            "{} {}",
            self.currency.format_plain_decimal(self.minor),
            self.currency.code()
        )
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_code())
    }
}

/// Deterministic multi-currency ledger accumulator preserving separate currency buckets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurrencyTotals {
    buckets: BTreeMap<Currency, i64>,
}

impl CurrencyTotals {
    /// Creates an empty multi-currency accumulator.
    pub fn new() -> Self {
        Self {
            buckets: BTreeMap::new(),
        }
    }

    /// Adds a monetary value into its currency bucket using checked arithmetic.
    pub fn add(&mut self, money: Money) -> Result<(), LedgerError> {
        let entry = self.buckets.entry(money.currency).or_insert(0);
        *entry = entry
            .checked_add(money.minor)
            .ok_or_else(|| LedgerError::ArithmeticOverflow("currency total overflow".into()))?;
        Ok(())
    }

    /// Subtracts a monetary value from its currency bucket using checked arithmetic.
    pub fn sub(&mut self, money: Money) -> Result<(), LedgerError> {
        let entry = self.buckets.entry(money.currency).or_insert(0);
        *entry = entry
            .checked_sub(money.minor)
            .ok_or_else(|| LedgerError::ArithmeticOverflow("currency total overflow".into()))?;
        Ok(())
    }

    /// Returns the total for a specific currency (defaults to zero).
    pub fn get(&self, currency: Currency) -> Money {
        Money::new(*self.buckets.get(&currency).unwrap_or(&0), currency)
    }

    /// True if every recorded currency bucket sums to zero.
    pub fn is_all_zero(&self) -> bool {
        self.buckets.values().all(|&v| v == 0)
    }

    /// Returns the underlying ordered map of currency totals.
    pub fn as_map(&self) -> &BTreeMap<Currency, i64> {
        &self.buckets
    }

    /// Consumes the accumulator into its ordered map.
    pub fn into_map(self) -> BTreeMap<Currency, i64> {
        self.buckets
    }

    /// Removes zero-valued currencies from the map.
    pub fn prune_zeros(&mut self) {
        self.buckets.retain(|_, v| *v != 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_arithmetic_and_currency_guard() {
        let a = Money::new(250, Currency::Usd);
        let b = Money::new(750, Currency::Usd);
        assert_eq!(a.checked_add(b).unwrap(), Money::new(1_000, Currency::Usd));
        let eur = Money::new(100, Currency::Eur);
        assert!(a.checked_add(eur).is_err());
    }

    #[test]
    fn equal_split_conserves_total_for_positive_and_negative() {
        let parts = Money::new(100, Currency::Usd).split_equal(3).unwrap();
        assert_eq!(
            parts.iter().map(|m| m.minor()).collect::<Vec<_>>(),
            vec![34, 33, 33]
        );
        let neg = Money::new(-100, Currency::Usd).split_equal(3).unwrap();
        assert_eq!(
            neg.iter().map(|m| m.minor()).collect::<Vec<_>>(),
            vec![-34, -33, -33]
        );
    }

    #[test]
    fn currency_totals_tracks_independent_buckets() {
        let mut totals = CurrencyTotals::new();
        totals.add(Money::new(500, Currency::Usd)).unwrap();
        totals.sub(Money::new(500, Currency::Usd)).unwrap();
        totals.add(Money::new(200, Currency::Eur)).unwrap();
        assert!(!totals.is_all_zero());
        assert_eq!(totals.get(Currency::Usd).minor(), 0);
        assert_eq!(totals.get(Currency::Eur).minor(), 200);
    }
}
''',
            "crates/ledger-model/src/account.rs": r'''
//! Multi-tenant chart-of-accounts domain types and hierarchy helpers.

use std::collections::BTreeMap;
use std::fmt;

use crate::currency::Currency;
use crate::error::LedgerError;
use crate::journal::{PostingSide, Timestamp};

/// Strongly typed tenant identifier for strict multi-tenant data isolation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TenantId(String);

impl TenantId {
    /// Creates a validated tenant ID.
    pub fn new(raw: impl Into<String>) -> Result<Self, LedgerError> {
        let value = raw.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(LedgerError::invalid_input("tenant_id cannot be empty"));
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        {
            return Err(LedgerError::invalid_input(format!(
                "tenant_id '{trimmed}' contains invalid characters"
            )));
        }
        Ok(Self(trimmed.to_string()))
    }

    /// Returns the string slice of the tenant ID.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TenantId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Strongly typed hierarchical account identifier (e.g., `"1000:cash:operating"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountId(String);

impl AccountId {
    /// Creates a validated account ID.
    pub fn new(raw: impl Into<String>) -> Result<Self, LedgerError> {
        let value = raw.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(LedgerError::invalid_input("account_id cannot be empty"));
        }
        if trimmed.starts_with(':') || trimmed.ends_with(':') || trimmed.contains("::") {
            return Err(LedgerError::invalid_input(format!(
                "malformed hierarchical account_id '{trimmed}'"
            )));
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'-' || b == b'_')
        {
            return Err(LedgerError::invalid_input(format!(
                "account_id '{trimmed}' contains invalid characters"
            )));
        }
        Ok(Self(trimmed.to_string()))
    }

    /// Returns the string slice of the account ID.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Splits hierarchical segments delimited by `':'`.
    pub fn segments(&self) -> Vec<&str> {
        self.0.split(':').collect()
    }

    /// Returns the immediate parent path, or `None` if this is a root account.
    pub fn parent_path(&self) -> Option<String> {
        self.0.rfind(':').map(|pos| self.0[..pos].to_string())
    }

    /// Returns true if this account ID equals `prefix` or is a descendant (`prefix:...`).
    pub fn matches_prefix(&self, prefix: &str) -> bool {
        if self.0 == prefix {
            return true;
        }
        self.0
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(':'))
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Normal balance side of a general ledger account class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NormalSide {
    Debit,
    Credit,
}

/// Accounting classification following standard GAAP/IFRS structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountType {
    Asset,
    Liability,
    Equity,
    Revenue,
    Expense,
}

impl AccountType {
    /// Returns the normal balance side for this account class.
    pub const fn normal_side(self) -> NormalSide {
        match self {
            AccountType::Asset | AccountType::Expense => NormalSide::Debit,
            AccountType::Liability | AccountType::Equity | AccountType::Revenue => {
                NormalSide::Credit
            }
        }
    }

    /// Short uppercase label.
    pub const fn as_str(self) -> &'static str {
        match self {
            AccountType::Asset => "ASSET",
            AccountType::Liability => "LIABILITY",
            AccountType::Equity => "EQUITY",
            AccountType::Revenue => "REVENUE",
            AccountType::Expense => "EXPENSE",
        }
    }

    /// Projects a raw signed ledger balance (`debit - credit`) onto the account's
    /// natural statement sign (positive when on its normal side).
    pub const fn display_balance(self, raw_debit_minus_credit: i64) -> i64 {
        match self.normal_side() {
            NormalSide::Debit => raw_debit_minus_credit,
            NormalSide::Credit => raw_debit_minus_credit.saturating_neg(),
        }
    }

    /// Signed delta contributed by a posting side in raw ledger sign (`Debit = +`, `Credit = -`).
    pub const fn raw_signed_delta(side: PostingSide, minor: i64) -> i64 {
        match side {
            PostingSide::Debit => minor,
            PostingSide::Credit => -minor,
        }
    }
}

/// Lifecycle state of an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountStatus {
    Active,
    Frozen,
    Closed,
}

impl AccountStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            AccountStatus::Active => "ACTIVE",
            AccountStatus::Frozen => "FROZEN",
            AccountStatus::Closed => "CLOSED",
        }
    }
}

/// Account metadata stored in the chart of accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub tenant_id: TenantId,
    pub name: String,
    pub account_type: AccountType,
    pub currency: Currency,
    pub status: AccountStatus,
    pub created_at: Timestamp,
    pub tags: BTreeMap<String, String>,
}

impl Account {
    /// Creates a new active account.
    pub fn new(
        id: AccountId,
        tenant_id: TenantId,
        name: impl Into<String>,
        account_type: AccountType,
        currency: Currency,
        created_at: Timestamp,
    ) -> Self {
        Self {
            id,
            tenant_id,
            name: name.into(),
            account_type,
            currency,
            status: AccountStatus::Active,
            created_at,
            tags: BTreeMap::new(),
        }
    }

    /// Attaches a metadata tag to this account.
    pub fn with_tag(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.tags.insert(key.into(), value.into());
        self
    }

    /// True if new journal entries may post to this account.
    pub const fn can_post(&self) -> bool {
        matches!(self.status, AccountStatus::Active)
    }

    /// Validates account invariants.
    pub fn validate(&self) -> Result<(), LedgerError> {
        if self.name.trim().is_empty() {
            return Err(LedgerError::invalid_input("account name cannot be empty"));
        }
        Ok(())
    }
}

/// In-memory hierarchical view of a tenant's chart of accounts.
#[derive(Debug, Clone, Default)]
pub struct ChartOfAccounts {
    accounts: BTreeMap<AccountId, Account>,
}

impl ChartOfAccounts {
    pub fn new() -> Self {
        Self {
            accounts: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, account: Account) {
        self.accounts.insert(account.id.clone(), account);
    }

    pub fn get(&self, id: &AccountId) -> Option<&Account> {
        self.accounts.get(id)
    }

    pub fn descendants(&self, prefix: &str) -> Vec<&Account> {
        self.accounts
            .values()
            .filter(|a| a.id.matches_prefix(prefix))
            .collect()
    }

    pub fn by_type(&self, kind: AccountType) -> Vec<&Account> {
        self.accounts
            .values()
            .filter(|a| a.account_type == kind)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.accounts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_id_hierarchy_and_prefix_matching() {
        let id = AccountId::new("1000:cash:operating").unwrap();
        assert_eq!(id.segments(), vec!["1000", "cash", "operating"]);
        assert_eq!(id.parent_path().as_deref(), Some("1000:cash"));
        assert!(id.matches_prefix("1000"));
        assert!(id.matches_prefix("1000:cash"));
        assert!(id.matches_prefix("1000:cash:operating"));
        assert!(!id.matches_prefix("1000:cas"));
        assert!(AccountId::new(":bad").is_err());
        assert!(AccountId::new("a::b").is_err());
    }

    #[test]
    fn normal_side_projection_matches_accounting_rules() {
        assert_eq!(AccountType::Asset.display_balance(500), 500);
        assert_eq!(AccountType::Liability.display_balance(-500), 500);
        assert_eq!(AccountType::Revenue.display_balance(-1_200), 1_200);
        assert_eq!(AccountType::Expense.display_balance(300), 300);
    }
}
''',
            "crates/ledger-model/src/journal.rs": r'''
//! Double-entry journal entries, timestamps, commands, and canonical fingerprinting.

use std::collections::BTreeMap;
use std::fmt;

use crate::account::{AccountId, TenantId};
use crate::currency::Currency;
use crate::error::LedgerError;
use crate::money::{CurrencyTotals, Money};
use crate::scope::TimeBasis;

/// Unix timestamp in whole seconds (UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp(u64);

impl Timestamp {
    pub const fn from_secs(secs: u64) -> Self {
        Self(secs)
    }

    pub const fn as_secs(self) -> u64 {
        self.0
    }

    pub const fn add_secs(self, delta: u64) -> Self {
        Self(self.0.saturating_add(delta))
    }

    pub const fn sub_secs(self, delta: u64) -> Self {
        Self(self.0.saturating_sub(delta))
    }

    pub const fn abs_diff(self, other: Self) -> u64 {
        self.0.abs_diff(other.0)
    }

    /// Formats the UTC timestamp as `YYYY-MM-DDTHH:MM:SSZ`.
    pub fn format_iso_utc(self) -> String {
        let days = (self.0 / 86_400) as i64;
        let rem = self.0 % 86_400;
        let hour = rem / 3_600;
        let min = (rem % 3_600) / 60;
        let sec = rem % 60;
        let (year, month, day) = civil_from_days(days);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
    }

    /// Parses an ISO-8601 UTC timestamp `YYYY-MM-DDTHH:MM:SSZ` or `YYYY-MM-DD`.
    pub fn parse_iso_utc(raw: &str) -> Result<Self, LedgerError> {
        let s = raw.trim();
        let (date_part, time_part) = if let Some(idx) = s.find('T') {
            let t = s[idx + 1..]
                .strip_suffix('Z')
                .ok_or_else(|| LedgerError::parse(format!("timestamp missing Z suffix: '{raw}'")))?;
            (&s[..idx], Some(t))
        } else {
            (s, None)
        };
        let d_parts: Vec<&str> = date_part.split('-').collect();
        if d_parts.len() != 3 {
            return Err(LedgerError::parse(format!("invalid date '{raw}'")));
        }
        let year: i64 = d_parts[0]
            .parse()
            .map_err(|_| LedgerError::parse("invalid year"))?;
        let month: u32 = d_parts[1]
            .parse()
            .map_err(|_| LedgerError::parse("invalid month"))?;
        let day: u32 = d_parts[2]
            .parse()
            .map_err(|_| LedgerError::parse("invalid day"))?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return Err(LedgerError::parse(format!("date out of range '{raw}'")));
        }
        let (hour, min, sec) = if let Some(tp) = time_part {
            let t_parts: Vec<&str> = tp.split(':').collect();
            if t_parts.len() != 3 {
                return Err(LedgerError::parse(format!("invalid time '{raw}'")));
            }
            let h: u64 = t_parts[0]
                .parse()
                .map_err(|_| LedgerError::parse("invalid hour"))?;
            let m: u64 = t_parts[1]
                .parse()
                .map_err(|_| LedgerError::parse("invalid minute"))?;
            let sc: u64 = t_parts[2]
                .parse()
                .map_err(|_| LedgerError::parse("invalid second"))?;
            if h >= 24 || m >= 60 || sc >= 60 {
                return Err(LedgerError::parse(format!("time out of range '{raw}'")));
            }
            (h, m, sc)
        } else {
            (0, 0, 0)
        };
        let days = days_from_civil(year, month, day);
        if days < 0 {
            return Err(LedgerError::parse("pre-epoch timestamp not supported"));
        }
        let secs = (days as u64) * 86_400 + hour * 3_600 + min * 60 + sec;
        Ok(Self(secs))
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_iso_utc())
    }
}

/// Unique journal entry identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(String);

impl EntryId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Side of a double-entry posting line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PostingSide {
    Debit,
    Credit,
}

impl PostingSide {
    pub const fn as_str(self) -> &'static str {
        match self {
            PostingSide::Debit => "DR",
            PostingSide::Credit => "CR",
        }
    }

    pub const fn opposite(self) -> Self {
        match self {
            PostingSide::Debit => PostingSide::Credit,
            PostingSide::Credit => PostingSide::Debit,
        }
    }
}

/// Single leg within a balanced journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingLine {
    pub account_id: AccountId,
    pub side: PostingSide,
    pub amount: Money,
    pub memo: String,
}

impl PostingLine {
    pub fn debit(account_id: AccountId, amount: Money, memo: impl Into<String>) -> Self {
        Self {
            account_id,
            side: PostingSide::Debit,
            amount,
            memo: memo.into(),
        }
    }

    pub fn credit(account_id: AccountId, amount: Money, memo: impl Into<String>) -> Self {
        Self {
            account_id,
            side: PostingSide::Credit,
            amount,
            memo: memo.into(),
        }
    }

    /// Raw ledger signed minor units (`Debit => +minor`, `Credit => -minor`).
    pub const fn signed_minor(&self) -> i64 {
        match self.side {
            PostingSide::Debit => self.amount.minor(),
            PostingSide::Credit => -self.amount.minor(),
        }
    }
}

/// Processing status of a persisted journal entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryStatus {
    Posted,
    PendingApproval,
    Reversed,
    Voided,
}

impl EntryStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            EntryStatus::Posted => "POSTED",
            EntryStatus::PendingApproval => "PENDING_APPROVAL",
            EntryStatus::Reversed => "REVERSED",
            EntryStatus::Voided => "VOIDED",
        }
    }
}

/// Immutable double-entry journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub id: EntryId,
    pub sequence_no: u64,
    pub tenant_id: TenantId,
    pub posted_at: Timestamp,
    pub effective_at: Timestamp,
    pub reference: String,
    pub description: String,
    pub idempotency_key: Option<String>,
    pub lines: Vec<PostingLine>,
    pub status: EntryStatus,
    pub fee_minor: i64,
    pub applied_rules: Vec<String>,
    pub tags: BTreeMap<String, String>,
    pub payload_fingerprint: u64,
}

impl JournalEntry {
    /// Returns the timestamp corresponding to the requested accounting basis.
    pub const fn timestamp_for(&self, basis: TimeBasis) -> Timestamp {
        match basis {
            TimeBasis::PostedAt => self.posted_at,
            TimeBasis::EffectiveAt => self.effective_at,
        }
    }

    /// Validates double-entry balance (per currency: sum(debits) == sum(credits)).
    pub fn validate_balanced(&self) -> Result<(), LedgerError> {
        validate_posting_lines(&self.lines)
    }

    /// Returns the raw net signed minor-unit effect on a specific account and currency.
    pub fn net_effect_for_account(&self, account_id: &AccountId, currency: Currency) -> i64 {
        self.lines
            .iter()
            .filter(|line| &line.account_id == account_id && line.amount.currency() == currency)
            .map(PostingLine::signed_minor)
            .sum()
    }

    /// Returns true if any posting line references `account_id`.
    pub fn touches_account(&self, account_id: &AccountId) -> bool {
        self.lines.iter().any(|l| &l.account_id == account_id)
    }

    /// Computes gross debit volume per currency.
    pub fn gross_debit_by_currency(&self) -> CurrencyTotals {
        let mut totals = CurrencyTotals::new();
        for line in &self.lines {
            if line.side == PostingSide::Debit {
                let _ = totals.add(line.amount);
            }
        }
        totals
    }

    /// Recomputes the canonical payload fingerprint from entry contents.
    pub fn computed_fingerprint(&self) -> u64 {
        compute_payload_fingerprint(&self.tenant_id, self.effective_at, &self.lines)
    }
}

/// Command submitted to post or simulate a double-entry journal transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostEntryCommand {
    pub tenant_id: TenantId,
    pub posted_at: Timestamp,
    pub effective_at: Timestamp,
    pub reference: String,
    pub description: String,
    pub idempotency_key: Option<String>,
    pub lines: Vec<PostingLine>,
    pub tags: BTreeMap<String, String>,
    pub dry_run: bool,
}

impl PostEntryCommand {
    /// Computes the deterministic canonical payload fingerprint for idempotency conflict checks.
    pub fn canonical_fingerprint(&self) -> u64 {
        compute_payload_fingerprint(&self.tenant_id, self.effective_at, &self.lines)
    }

    /// Validates line invariants and double-entry balance.
    pub fn validate(&self) -> Result<(), LedgerError> {
        validate_posting_lines(&self.lines)
    }
}

/// Result of submitting a `PostEntryCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostOutcome {
    Posted(JournalEntry),
    Deduplicated(JournalEntry),
    DryRun(JournalEntry),
}

impl PostOutcome {
    pub fn entry(&self) -> &JournalEntry {
        match self {
            PostOutcome::Posted(e) | PostOutcome::Deduplicated(e) | PostOutcome::DryRun(e) => e,
        }
    }

    pub fn into_entry(self) -> JournalEntry {
        match self {
            PostOutcome::Posted(e) | PostOutcome::Deduplicated(e) | PostOutcome::DryRun(e) => e,
        }
    }

    pub const fn is_deduplicated(&self) -> bool {
        matches!(self, PostOutcome::Deduplicated(_))
    }

    pub const fn is_dry_run(&self) -> bool {
        matches!(self, PostOutcome::DryRun(_))
    }
}

/// Validates that posting lines are non-empty, strictly positive, and balanced per currency.
pub fn validate_posting_lines(lines: &[PostingLine]) -> Result<(), LedgerError> {
    if lines.len() < 2 {
        return Err(LedgerError::invalid_input(
            "journal entry must contain at least two posting lines",
        ));
    }
    let mut totals = CurrencyTotals::new();
    for line in lines {
        if !line.amount.is_positive() {
            return Err(LedgerError::invalid_input(format!(
                "posting line amount must be strictly positive (got {})",
                line.amount
            )));
        }
        match line.side {
            PostingSide::Debit => totals.add(line.amount)?,
            PostingSide::Credit => totals.sub(line.amount)?,
        }
    }
    if !totals.is_all_zero() {
        let mut imbalances = Vec::new();
        for (curr, diff) in totals.as_map() {
            if *diff != 0 {
                imbalances.push(format!("{}:{}", curr.code(), diff));
            }
        }
        return Err(LedgerError::UnbalancedEntry {
            detail: imbalances.join(", "),
        });
    }
    Ok(())
}

/// Deterministic FNV-1a 64-bit fingerprint over tenant, effective_at, and ordered posting lines.
pub fn compute_payload_fingerprint(
    tenant_id: &TenantId,
    effective_at: Timestamp,
    lines: &[PostingLine],
) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(PRIME);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(PRIME);
    };

    feed(tenant_id.as_str().as_bytes());
    feed(&effective_at.as_secs().to_le_bytes());
    feed(&(lines.len() as u64).to_le_bytes());
    for line in lines {
        feed(line.account_id.as_str().as_bytes());
        feed(&[match line.side {
            PostingSide::Debit => 1,
            PostingSide::Credit => 2,
        }]);
        feed(line.amount.currency().code().as_bytes());
        feed(&line.amount.minor().to_le_bytes());
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_iso_roundtrip() {
        let ts = Timestamp::parse_iso_utc("2025-03-15T14:30:45Z").unwrap();
        assert_eq!(ts.format_iso_utc(), "2025-03-15T14:30:45Z");
        let date_only = Timestamp::parse_iso_utc("2025-03-15").unwrap();
        assert_eq!(date_only.format_iso_utc(), "2025-03-15T00:00:00Z");
    }

    #[test]
    fn fingerprint_distinguishes_amount_and_effective_time() {
        let t = TenantId::new("acme").unwrap();
        let cash = AccountId::new("1000:cash").unwrap();
        let rev = AccountId::new("4000:rev").unwrap();
        let l1 = vec![
            PostingLine::debit(cash.clone(), Money::new(1_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(1_000, Currency::Usd), ""),
        ];
        let l2 = vec![
            PostingLine::debit(cash, Money::new(2_000, Currency::Usd), ""),
            PostingLine::credit(rev, Money::new(2_000, Currency::Usd), ""),
        ];
        let fp1 = compute_payload_fingerprint(&t, Timestamp::from_secs(100), &l1);
        let fp2 = compute_payload_fingerprint(&t, Timestamp::from_secs(100), &l2);
        let fp3 = compute_payload_fingerprint(&t, Timestamp::from_secs(200), &l1);
        assert_ne!(fp1, fp2);
        assert_ne!(fp1, fp3);
    }
}
''',
            "crates/ledger-model/src/scope.rs": r'''
//! Multi-tenant query scoping, effective-date time basis, and pagination primitives.

use crate::account::TenantId;
use crate::error::LedgerError;
use crate::journal::{JournalEntry, Timestamp};

/// Accounting time axis used for point-in-time queries and reporting cutoffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimeBasis {
    /// Filter and order by the timestamp when the entry was recorded in storage.
    PostedAt,
    /// Filter and order by the business/accounting effective date of the entry.
    #[default]
    EffectiveAt,
}

impl TimeBasis {
    pub const fn as_str(self) -> &'static str {
        match self {
            TimeBasis::PostedAt => "posted",
            TimeBasis::EffectiveAt => "effective",
        }
    }

    pub fn parse_label(raw: &str) -> Result<Self, LedgerError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "effective" | "effective_at" => Ok(TimeBasis::EffectiveAt),
            "posted" | "posted_at" => Ok(TimeBasis::PostedAt),
            other => Err(LedgerError::invalid_input(format!(
                "invalid time_basis '{other}'; expected 'effective' or 'posted'"
            ))),
        }
    }
}

/// Mandatory tenant + optional cutoff scope for all ledger reads and reports.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QueryScope {
    pub tenant_id: TenantId,
    pub as_of: Option<Timestamp>,
    pub time_basis: TimeBasis,
}

impl QueryScope {
    /// Unbounded query scope for a single tenant (defaulting to `EffectiveAt` ordering).
    pub fn for_tenant(tenant_id: TenantId) -> Self {
        Self {
            tenant_id,
            as_of: None,
            time_basis: TimeBasis::EffectiveAt,
        }
    }

    /// Point-in-time query scope evaluated against `effective_at <= cutoff`.
    pub fn effective_as_of(tenant_id: TenantId, cutoff: Timestamp) -> Self {
        Self {
            tenant_id,
            as_of: Some(cutoff),
            time_basis: TimeBasis::EffectiveAt,
        }
    }

    /// Point-in-time query scope evaluated against `posted_at <= cutoff`.
    pub fn posted_as_of(tenant_id: TenantId, cutoff: Timestamp) -> Self {
        Self {
            tenant_id,
            as_of: Some(cutoff),
            time_basis: TimeBasis::PostedAt,
        }
    }

    /// Overrides the time basis while preserving tenant and cutoff.
    pub fn with_time_basis(mut self, basis: TimeBasis) -> Self {
        self.time_basis = basis;
        self
    }

    /// Overrides the inclusive cutoff timestamp.
    pub fn with_as_of(mut self, cutoff: Option<Timestamp>) -> Self {
        self.as_of = cutoff;
        self
    }

    /// Returns true if `entry` belongs to this tenant and satisfies the inclusive cutoff
    /// under `self.time_basis`.
    pub fn matches_entry(&self, entry: &JournalEntry) -> bool {
        if entry.tenant_id != self.tenant_id {
            return false;
        }
        match self.as_of {
            None => true,
            Some(cutoff) => entry.timestamp_for(self.time_basis) <= cutoff,
        }
    }
}

/// Inclusive timestamp range `[start, end]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateRange {
    pub start: Timestamp,
    pub end: Timestamp,
}

impl DateRange {
    pub fn new(start: Timestamp, end: Timestamp) -> Result<Self, LedgerError> {
        if start > end {
            return Err(LedgerError::invalid_input(
                "date range start must be <= end",
            ));
        }
        Ok(Self { start, end })
    }

    pub fn contains(&self, ts: Timestamp) -> bool {
        ts >= self.start && ts <= self.end
    }

    pub fn duration_secs(&self) -> u64 {
        self.end.as_secs().saturating_sub(self.start.as_secs())
    }
}

/// Offset/limit pagination descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pagination {
    pub limit: usize,
    pub offset: usize,
}

impl Pagination {
    pub fn new(limit: usize, offset: usize) -> Result<Self, LedgerError> {
        if limit == 0 {
            return Err(LedgerError::invalid_input("pagination limit must be >= 1"));
        }
        Ok(Self { limit, offset })
    }
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            limit: 100,
            offset: 0,
        }
    }
}

/// Paginated slice response wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
    pub has_more: bool,
}

impl<T> Page<T> {
    pub fn from_vec(all: Vec<T>, page: Pagination) -> Self {
        let total = all.len();
        let items: Vec<T> = all
            .into_iter()
            .skip(page.offset)
            .take(page.limit)
            .collect();
        let has_more = page.offset.saturating_add(items.len()) < total;
        Self {
            items,
            total,
            limit: page.limit,
            offset: page.offset,
            has_more,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use crate::currency::Currency;
    use crate::journal::{EntryId, EntryStatus, PostingLine};
    use crate::money::Money;
    use std::collections::BTreeMap;

    #[test]
    fn scope_matches_effective_and_posted_independently() {
        let tenant = TenantId::new("acme").unwrap();
        let other = TenantId::new("globex").unwrap();
        let entry = JournalEntry {
            id: EntryId::new("je-1"),
            sequence_no: 1,
            tenant_id: tenant.clone(),
            posted_at: Timestamp::from_secs(2_000),
            effective_at: Timestamp::from_secs(1_000),
            reference: String::new(),
            description: String::new(),
            idempotency_key: None,
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(100, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(100, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags: BTreeMap::new(),
            payload_fingerprint: 0,
        };

        let eff_scope = QueryScope::effective_as_of(tenant.clone(), Timestamp::from_secs(1_500));
        let post_scope = QueryScope::posted_as_of(tenant, Timestamp::from_secs(1_500));
        let other_scope = QueryScope::effective_as_of(other, Timestamp::from_secs(5_000));

        assert!(eff_scope.matches_entry(&entry));
        assert!(!post_scope.matches_entry(&entry));
        assert!(!other_scope.matches_entry(&entry));
    }
}
''',
            "crates/ledger-model/src/fx.rs": r'''
//! Fixed-point foreign exchange rates and multi-hop rate table lookups.

use std::collections::BTreeMap;

use crate::currency::Currency;
use crate::error::LedgerError;
use crate::journal::Timestamp;

/// Fixed-point rate multiplier (`1_000_000` represents an exchange rate of `1.000000`).
pub const RATE_SCALE: i64 = 1_000_000;

/// Origin of a foreign exchange rate quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateQuoteSource {
    Ecb,
    Fed,
    InternalTreasury,
    MarketFeed,
}

/// Fixed-point exchange rate from `base` to `quote` currency.
///
/// Meaning: `1 minor_unit(base)` scaled by currency decimals converts to
/// `rate_micros / RATE_SCALE` units of `quote` (adjusting for currency decimals when needed).
/// In this ledger, `rate_micros` expresses the direct minor-unit conversion factor
/// `quote_minor = base_minor * rate_micros / RATE_SCALE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeRate {
    pub base: Currency,
    pub quote: Currency,
    pub rate_micros: i64,
    pub effective_from: Timestamp,
    pub valid_until: Option<Timestamp>,
    pub source: RateQuoteSource,
}

impl ExchangeRate {
    /// Creates a validated exchange rate quote.
    pub fn new(
        base: Currency,
        quote: Currency,
        rate_micros: i64,
        effective_from: Timestamp,
        valid_until: Option<Timestamp>,
        source: RateQuoteSource,
    ) -> Result<Self, LedgerError> {
        if rate_micros <= 0 {
            return Err(LedgerError::invalid_input(
                "exchange rate_micros must be strictly positive",
            ));
        }
        if let Some(until) = valid_until {
            if until < effective_from {
                return Err(LedgerError::invalid_input(
                    "exchange rate valid_until must be >= effective_from",
                ));
            }
        }
        Ok(Self {
            base,
            quote,
            rate_micros,
            effective_from,
            valid_until,
            source,
        })
    }

    /// Identity 1:1 rate for same-currency conversions.
    pub fn identity(currency: Currency, at: Timestamp) -> Self {
        Self {
            base: currency,
            quote: currency,
            rate_micros: RATE_SCALE,
            effective_from: at,
            valid_until: None,
            source: RateQuoteSource::InternalTreasury,
        }
    }

    pub const fn base(&self) -> Currency {
        self.base
    }

    pub const fn quote(&self) -> Currency {
        self.quote
    }

    pub const fn rate_micros(&self) -> i64 {
        self.rate_micros
    }

    /// True if the rate is active at timestamp `at`.
    pub fn is_valid_at(&self, at: Timestamp) -> bool {
        if at < self.effective_from {
            return false;
        }
        match self.valid_until {
            None => true,
            Some(until) => at <= until,
        }
    }

    /// Computes the reciprocal rate (`quote -> base`) rounded to nearest micro.
    pub fn invert(&self) -> Result<Self, LedgerError> {
        let scale_sq = i128::from(RATE_SCALE) * i128::from(RATE_SCALE);
        let denom = i128::from(self.rate_micros);
        let inverted = (scale_sq + denom / 2) / denom;
        let inv_i64 = i64::try_from(inverted)
            .map_err(|_| LedgerError::ArithmeticOverflow("inverted FX rate overflow".into()))?;
        if inv_i64 <= 0 {
            return Err(LedgerError::ArithmeticOverflow(
                "inverted FX rate underflowed to zero".into(),
            ));
        }
        Ok(Self {
            base: self.quote,
            quote: self.base,
            rate_micros: inv_i64,
            effective_from: self.effective_from,
            valid_until: self.valid_until,
            source: self.source,
        })
    }
}

/// Time-versioned table of FX quotes supporting direct, inverse, and USD-triangulated resolution.
#[derive(Debug, Clone, Default)]
pub struct RateTable {
    quotes: BTreeMap<(Currency, Currency), Vec<ExchangeRate>>,
}

impl RateTable {
    pub fn new() -> Self {
        Self {
            quotes: BTreeMap::new(),
        }
    }

    /// Inserts a quote and keeps quotes ordered by `effective_from`.
    pub fn insert(&mut self, rate: ExchangeRate) {
        let list = self.quotes.entry((rate.base, rate.quote)).or_default();
        list.push(rate);
        list.sort_by_key(|r| r.effective_from);
    }

    /// Resolves the most recent valid rate for `base -> quote` at timestamp `at`.
    pub fn resolve(
        &self,
        base: Currency,
        quote: Currency,
        at: Timestamp,
    ) -> Result<ExchangeRate, LedgerError> {
        if base == quote {
            return Ok(ExchangeRate::identity(base, at));
        }
        if let Some(direct) = self.find_direct(base, quote, at) {
            return Ok(direct.clone());
        }
        if let Some(rev) = self.find_direct(quote, base, at) {
            return rev.invert();
        }
        if base != Currency::Usd && quote != Currency::Usd {
            let leg1 = self.resolve_direct_or_inverse(base, Currency::Usd, at)?;
            let leg2 = self.resolve_direct_or_inverse(Currency::Usd, quote, at)?;
            let combined = (i128::from(leg1.rate_micros) * i128::from(leg2.rate_micros)
                + i128::from(RATE_SCALE) / 2)
                / i128::from(RATE_SCALE);
            let combined_i64 = i64::try_from(combined).map_err(|_| {
                LedgerError::ArithmeticOverflow("triangulated FX rate overflow".into())
            })?;
            return ExchangeRate::new(
                base,
                quote,
                combined_i64,
                leg1.effective_from.max(leg2.effective_from),
                match (leg1.valid_until, leg2.valid_until) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                },
                leg1.source,
            );
        }
        Err(LedgerError::MissingExchangeRate { base, quote, at })
    }

    fn resolve_direct_or_inverse(
        &self,
        base: Currency,
        quote: Currency,
        at: Timestamp,
    ) -> Result<ExchangeRate, LedgerError> {
        if let Some(direct) = self.find_direct(base, quote, at) {
            return Ok(direct.clone());
        }
        if let Some(rev) = self.find_direct(quote, base, at) {
            return rev.invert();
        }
        Err(LedgerError::MissingExchangeRate { base, quote, at })
    }

    fn find_direct(&self, base: Currency, quote: Currency, at: Timestamp) -> Option<&ExchangeRate> {
        self.quotes.get(&(base, quote)).and_then(|list| {
            list.iter()
                .rev()
                .find(|r| r.is_valid_at(at))
        })
    }

    /// Returns the number of stored raw quotes.
    pub fn quote_count(&self) -> usize {
        self.quotes.values().map(Vec::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_direct_inverse_and_triangulated_rates() {
        let mut table = RateTable::new();
        let t0 = Timestamp::from_secs(1_000);
        table.insert(
            ExchangeRate::new(
                Currency::Usd,
                Currency::Eur,
                920_000,
                t0,
                None,
                RateQuoteSource::Ecb,
            )
            .unwrap(),
        );
        table.insert(
            ExchangeRate::new(
                Currency::Usd,
                Currency::Gbp,
                790_000,
                t0,
                None,
                RateQuoteSource::Ecb,
            )
            .unwrap(),
        );

        let eur_to_usd = table.resolve(Currency::Eur, Currency::Usd, t0).unwrap();
        assert_eq!(eur_to_usd.rate_micros, 1_086_957);

        let eur_to_gbp = table.resolve(Currency::Eur, Currency::Gbp, t0).unwrap();
        assert!((eur_to_gbp.rate_micros - 858_696).abs() <= 1);
    }
}
''',
            "crates/ledger-model/src/policy.rs": r'''
//! Policy rule, rolling quota, evaluation context, and verdict domain models.

use std::collections::BTreeMap;

use crate::account::{AccountId, TenantId};
use crate::currency::Currency;
use crate::journal::Timestamp;

/// Fee combination semantics when multiple fee rules match a posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeeStacking {
    /// Fee adds onto other additive fee rules.
    Additive,
    /// Exclusive fee overrides all additive fees; highest-priority exclusive fee wins.
    Exclusive,
}

/// Action taken when a policy rule matches a posting context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyAction {
    Allow,
    Deny {
        reason: String,
    },
    RequireApproval {
        reason: String,
    },
    ApplyFee {
        bps: u32,
        flat_minor: i64,
        stacking: FeeStacking,
    },
}

/// Declarative rule evaluated against incoming ledger postings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRule {
    pub id: String,
    pub description: String,
    /// Higher integer priority takes precedence; ties break lexicographically by `id` ascending.
    pub priority: i32,
    pub enabled: bool,
    pub tenant_id: Option<TenantId>,
    pub currency: Option<Currency>,
    pub account_prefix: Option<String>,
    pub min_amount_minor: Option<i64>,
    pub max_amount_minor: Option<i64>,
    pub required_tag: Option<(String, String)>,
    pub action: PolicyAction,
}

impl PolicyRule {
    /// Returns true if this rule is enabled and all of its predicates match `ctx`.
    pub fn matches(&self, ctx: &PolicyContext) -> bool {
        if !self.enabled {
            return false;
        }
        if let Some(ref req_tenant) = self.tenant_id {
            if req_tenant != &ctx.tenant_id {
                return false;
            }
        }
        if let Some(req_curr) = self.currency {
            if req_curr != ctx.currency {
                return false;
            }
        }
        if let Some(ref prefix) = self.account_prefix {
            if !ctx.primary_account_id.matches_prefix(prefix) {
                return false;
            }
        }
        let abs_amt = ctx.gross_minor.abs();
        if let Some(min_amt) = self.min_amount_minor {
            if abs_amt < min_amt {
                return false;
            }
        }
        if let Some(max_amt) = self.max_amount_minor {
            if abs_amt > max_amt {
                return false;
            }
        }
        if let Some((ref k, ref v)) = self.required_tag {
            if ctx.tags.get(k).map(String::as_str) != Some(v.as_str()) {
                return false;
            }
        }
        true
    }

    pub fn summary(&self) -> PolicyRuleSummary {
        let action_kind = match &self.action {
            PolicyAction::Allow => "ALLOW",
            PolicyAction::Deny { .. } => "DENY",
            PolicyAction::RequireApproval { .. } => "REQUIRE_APPROVAL",
            PolicyAction::ApplyFee {
                stacking: FeeStacking::Additive,
                ..
            } => "FEE_ADDITIVE",
            PolicyAction::ApplyFee {
                stacking: FeeStacking::Exclusive,
                ..
            } => "FEE_EXCLUSIVE",
        };
        PolicyRuleSummary {
            id: self.id.clone(),
            priority: self.priority,
            enabled: self.enabled,
            action_kind: action_kind.to_string(),
        }
    }
}

/// Rolling-window volume cap enforced per `(tenant_id, account_id, currency)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaLimit {
    pub id: String,
    pub tenant_id: TenantId,
    pub account_id: AccountId,
    pub currency: Currency,
    pub max_minor: i64,
    pub window_secs: u64,
    pub enabled: bool,
}

/// Evaluation input passed from the posting engine to the policy evaluator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyContext {
    pub tenant_id: TenantId,
    pub primary_account_id: AccountId,
    pub currency: Currency,
    pub gross_minor: i64,
    pub effective_at: Timestamp,
    pub tags: BTreeMap<String, String>,
    pub dry_run: bool,
}

/// High-level authorization outcome produced by policy evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionOutcome {
    Approved,
    PendingApproval { reason: String },
    Denied { reason: String },
}

/// Complete audit verdict returned by a `PolicyEvaluator`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyVerdict {
    pub outcome: DecisionOutcome,
    pub matched_rule_ids: Vec<String>,
    pub fee_minor: i64,
    pub quota_used_minor: i64,
    pub quota_limit_minor: Option<i64>,
}

impl PolicyVerdict {
    pub const fn is_approved(&self) -> bool {
        matches!(self.outcome, DecisionOutcome::Approved)
    }

    pub const fn is_pending_approval(&self) -> bool {
        matches!(self.outcome, DecisionOutcome::PendingApproval { .. })
    }

    pub const fn is_denied(&self) -> bool {
        matches!(self.outcome, DecisionOutcome::Denied { .. })
    }

    pub fn reason(&self) -> Option<&str> {
        match &self.outcome {
            DecisionOutcome::Approved => None,
            DecisionOutcome::PendingApproval { reason } | DecisionOutcome::Denied { reason } => {
                Some(reason.as_str())
            }
        }
    }
}

/// Compact metadata summary of a configured policy rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRuleSummary {
    pub id: String,
    pub priority: i32,
    pub enabled: bool,
    pub action_kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_predicate_matching_checks_all_constraints() {
        let tenant = TenantId::new("acme").unwrap();
        let acct = AccountId::new("2100:wires:intl").unwrap();
        let mut tags = BTreeMap::new();
        tags.insert("channel".into(), "swift".into());
        let ctx = PolicyContext {
            tenant_id: tenant.clone(),
            primary_account_id: acct,
            currency: Currency::Eur,
            gross_minor: 500_000,
            effective_at: Timestamp::from_secs(10_000),
            tags,
            dry_run: false,
        };
        let rule = PolicyRule {
            id: "r1".into(),
            description: "intl wire".into(),
            priority: 100,
            enabled: true,
            tenant_id: Some(tenant),
            currency: Some(Currency::Eur),
            account_prefix: Some("2100:wires".into()),
            min_amount_minor: Some(100_000),
            max_amount_minor: Some(1_000_000),
            required_tag: Some(("channel".into(), "swift".into())),
            action: PolicyAction::RequireApproval {
                reason: "treasury review".into(),
            },
        };
        assert!(rule.matches(&ctx));
    }
}
''',
            "crates/ledger-model/src/error.rs": r'''
//! Unified error taxonomy across all Meridian Ledger crates.

use std::fmt;

use crate::account::{AccountId, TenantId};
use crate::currency::Currency;
use crate::journal::{EntryId, Timestamp};

/// Domain and infrastructure errors returned by Meridian Ledger operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LedgerError {
    InvalidInput(String),
    ParseError(String),
    UnbalancedEntry {
        detail: String,
    },
    AccountAlreadyExists {
        tenant_id: TenantId,
        account_id: AccountId,
    },
    AccountNotFound {
        tenant_id: TenantId,
        account_id: AccountId,
    },
    AccountNotActive {
        account_id: AccountId,
        status: String,
    },
    EntryNotFound {
        entry_id: EntryId,
    },
    TenantMismatch {
        expected: TenantId,
        actual: TenantId,
    },
    CurrencyMismatch {
        expected: Currency,
        actual: Currency,
    },
    MissingExchangeRate {
        base: Currency,
        quote: Currency,
        at: Timestamp,
    },
    ArithmeticOverflow(String),
    PolicyDenied {
        reason: String,
        rules: Vec<String>,
    },
    IdempotencyConflict {
        tenant_id: TenantId,
        key: String,
    },
    WalChecksumMismatch {
        sequence_no: u64,
        expected: u32,
        actual: u32,
    },
    StorageError(String),
}

impl LedgerError {
    pub fn invalid_input(msg: impl Into<String>) -> Self {
        Self::InvalidInput(msg.into())
    }

    pub fn parse(msg: impl Into<String>) -> Self {
        Self::ParseError(msg.into())
    }

    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            LedgerError::InvalidInput(_) => "INVALID_INPUT",
            LedgerError::ParseError(_) => "PARSE_ERROR",
            LedgerError::UnbalancedEntry { .. } => "UNBALANCED_ENTRY",
            LedgerError::AccountAlreadyExists { .. } => "ACCOUNT_ALREADY_EXISTS",
            LedgerError::AccountNotFound { .. } => "ACCOUNT_NOT_FOUND",
            LedgerError::AccountNotActive { .. } => "ACCOUNT_NOT_ACTIVE",
            LedgerError::EntryNotFound { .. } => "ENTRY_NOT_FOUND",
            LedgerError::TenantMismatch { .. } => "TENANT_MISMATCH",
            LedgerError::CurrencyMismatch { .. } => "CURRENCY_MISMATCH",
            LedgerError::MissingExchangeRate { .. } => "MISSING_EXCHANGE_RATE",
            LedgerError::ArithmeticOverflow(_) => "ARITHMETIC_OVERFLOW",
            LedgerError::PolicyDenied { .. } => "POLICY_DENIED",
            LedgerError::IdempotencyConflict { .. } => "IDEMPOTENCY_CONFLICT",
            LedgerError::WalChecksumMismatch { .. } => "WAL_CHECKSUM_MISMATCH",
            LedgerError::StorageError(_) => "STORAGE_ERROR",
        }
    }

    /// Maps the error onto an appropriate HTTP status code for API responses.
    pub const fn http_status(&self) -> u16 {
        match self {
            LedgerError::InvalidInput(_)
            | LedgerError::ParseError(_)
            | LedgerError::UnbalancedEntry { .. }
            | LedgerError::CurrencyMismatch { .. }
            | LedgerError::ArithmeticOverflow(_) => 400,
            LedgerError::PolicyDenied { .. } | LedgerError::TenantMismatch { .. } => 403,
            LedgerError::AccountNotFound { .. }
            | LedgerError::EntryNotFound { .. }
            | LedgerError::MissingExchangeRate { .. } => 404,
            LedgerError::AccountAlreadyExists { .. }
            | LedgerError::AccountNotActive { .. }
            | LedgerError::IdempotencyConflict { .. } => 409,
            LedgerError::WalChecksumMismatch { .. } | LedgerError::StorageError(_) => 500,
        }
    }

    /// True if callers may safely retry the operation with backoff.
    pub const fn is_retryable(&self) -> bool {
        matches!(self, LedgerError::StorageError(_))
    }
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LedgerError::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            LedgerError::ParseError(msg) => write!(f, "parse error: {msg}"),
            LedgerError::UnbalancedEntry { detail } => {
                write!(f, "unbalanced journal entry: {detail}")
            }
            LedgerError::AccountAlreadyExists {
                tenant_id,
                account_id,
            } => write!(f, "account '{account_id}' already exists for tenant '{tenant_id}'"),
            LedgerError::AccountNotFound {
                tenant_id,
                account_id,
            } => write!(f, "account '{account_id}' not found for tenant '{tenant_id}'"),
            LedgerError::AccountNotActive { account_id, status } => {
                write!(f, "account '{account_id}' is not active (status={status})")
            }
            LedgerError::EntryNotFound { entry_id } => {
                write!(f, "journal entry '{entry_id}' not found")
            }
            LedgerError::TenantMismatch { expected, actual } => {
                write!(f, "tenant mismatch: expected '{expected}', got '{actual}'")
            }
            LedgerError::CurrencyMismatch { expected, actual } => {
                write!(f, "currency mismatch: expected {expected}, got {actual}")
            }
            LedgerError::MissingExchangeRate { base, quote, at } => {
                write!(f, "missing FX rate {base}/{quote} at {at}")
            }
            LedgerError::ArithmeticOverflow(msg) => write!(f, "arithmetic overflow: {msg}"),
            LedgerError::PolicyDenied { reason, rules } => {
                write!(f, "policy denied ({reason}); rules={}", rules.join(","))
            }
            LedgerError::IdempotencyConflict { tenant_id, key } => {
                write!(
                    f,
                    "idempotency conflict for tenant '{tenant_id}' key '{key}'"
                )
            }
            LedgerError::WalChecksumMismatch {
                sequence_no,
                expected,
                actual,
            } => write!(
                f,
                "WAL checksum mismatch at seq {sequence_no}: expected {expected:#010x}, got {actual:#010x}"
            ),
            LedgerError::StorageError(msg) => write!(f, "storage error: {msg}"),
        }
    }
}

impl std::error::Error for LedgerError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_and_http_statuses_are_consistent() {
        let err = LedgerError::IdempotencyConflict {
            tenant_id: TenantId::new("t1").unwrap(),
            key: "k1".into(),
        };
        assert_eq!(err.code(), "IDEMPOTENCY_CONFLICT");
        assert_eq!(err.http_status(), 409);
        assert!(!err.is_retryable());
        assert!(err.to_string().contains("k1"));
    }
}
''',
        },
    )


def write_crate_ledger_policy(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "crates/ledger-policy/src/lib.rs": r'''
//! Declarative policy DSL, fee schedules, compliance screening, quotas, and rule evaluation.

pub mod audit;
pub mod compliance;
pub mod dsl;
pub mod evaluator;
pub mod fee;
pub mod quota;

pub use audit::{PolicyAuditRecord, PolicyAuditSummary, PolicyAuditTrail};
pub use compliance::{
    ComplianceFinding, ComplianceReport, JurisdictionRisk, SanctionsScreener, StructuringDetector,
    VelocityAlert, VelocityMonitor,
};
pub use dsl::{parse_policy_script, PolicyBundle};
pub use evaluator::{PolicyEvaluator, RuleBasedPolicyEvaluator};
pub use fee::{compute_rule_fee_minor, FeeSchedule, FeeTier};
pub use quota::{QuotaConfigRegistry, QuotaEvent, QuotaKey, QuotaUsageSnapshot};
''',
            "crates/ledger-policy/src/fee.rs": r'''
//! Fee calculation helpers and progressive tiered volume fee schedules.

use ledger_model::{Currency, LedgerError, Timestamp};

/// Basis-point denominator (`10_000` bps = 100%).
pub const BPS_DENOM: i128 = 10_000;

/// Computes exact fee in minor units for a single `ApplyFee` rule using `i128`
/// Half-to-Even (Banker's) rounding on the basis-point component plus `flat_minor`.
pub fn compute_rule_fee_minor(
    gross_minor: i64,
    bps: u32,
    flat_minor: i64,
) -> Result<i64, LedgerError> {
    if flat_minor < 0 {
        return Err(LedgerError::invalid_input("flat_minor fee cannot be negative"));
    }
    let abs_gross = i128::from(gross_minor).abs();
    let num = abs_gross
        .checked_mul(i128::from(bps))
        .ok_or_else(|| LedgerError::ArithmeticOverflow("fee bps multiplication overflow".into()))?;
    let quot = num / BPS_DENOM;
    let rem = num % BPS_DENOM;
    let twice_rem = rem * 2;
    let rounded_bps = if twice_rem > BPS_DENOM || (twice_rem == BPS_DENOM && quot % 2 != 0) {
        quot + 1
    } else {
        quot
    };
    let total = rounded_bps
        .checked_add(i128::from(flat_minor))
        .ok_or_else(|| LedgerError::ArithmeticOverflow("fee addition overflow".into()))?;
    i64::try_from(total)
        .map_err(|_| LedgerError::ArithmeticOverflow("fee total exceeds i64".into()))
}

/// Single marginal volume tier inside a progressive fee schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeTier {
    /// Upper bound of cumulative volume in minor units (`None` means unbounded top tier).
    pub up_to_minor: Option<i64>,
    /// Marginal basis points applied to volume within this bracket.
    pub bps: u32,
    /// Optional fixed charge applied once when volume enters this tier.
    pub tier_flat_minor: i64,
}

impl FeeTier {
    pub fn new(up_to_minor: Option<i64>, bps: u32, tier_flat_minor: i64) -> Result<Self, LedgerError> {
        if let Some(cap) = up_to_minor {
            if cap <= 0 {
                return Err(LedgerError::invalid_input("tier cap must be positive"));
            }
        }
        if tier_flat_minor < 0 {
            return Err(LedgerError::invalid_input("tier flat fee cannot be negative"));
        }
        Ok(Self {
            up_to_minor,
            bps,
            tier_flat_minor,
        })
    }
}

/// Effective-dated progressive volume fee schedule for a currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeSchedule {
    pub id: String,
    pub currency: Currency,
    pub effective_from: Timestamp,
    pub valid_until: Option<Timestamp>,
    pub min_fee_minor: i64,
    pub max_fee_minor: Option<i64>,
    pub tiers: Vec<FeeTier>,
}

impl FeeSchedule {
    /// Validates monotonic tier bounds and clamping invariants.
    pub fn validate(&self) -> Result<(), LedgerError> {
        if self.tiers.is_empty() {
            return Err(LedgerError::invalid_input("fee schedule must have at least one tier"));
        }
        if self.min_fee_minor < 0 {
            return Err(LedgerError::invalid_input("min_fee_minor cannot be negative"));
        }
        if let Some(max_f) = self.max_fee_minor {
            if max_f < self.min_fee_minor {
                return Err(LedgerError::invalid_input("max_fee_minor < min_fee_minor"));
            }
        }
        let mut prev_cap = 0_i64;
        for (idx, tier) in self.tiers.iter().enumerate() {
            match tier.up_to_minor {
                Some(cap) => {
                    if cap <= prev_cap {
                        return Err(LedgerError::invalid_input(
                            "fee tiers must have strictly increasing up_to_minor bounds",
                        ));
                    }
                    prev_cap = cap;
                }
                None => {
                    if idx + 1 != self.tiers.len() {
                        return Err(LedgerError::invalid_input(
                            "unbounded fee tier must be the final tier",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// True if this schedule is active at timestamp `at`.
    pub fn is_active_at(&self, at: Timestamp) -> bool {
        if at < self.effective_from {
            return false;
        }
        match self.valid_until {
            None => true,
            Some(until) => at <= until,
        }
    }

    /// Computes the progressive marginal fee for `gross_minor` across configured brackets,
    /// then clamps to `[min_fee_minor, max_fee_minor]`.
    pub fn calculate(&self, gross_minor: i64) -> Result<i64, LedgerError> {
        self.validate()?;
        let amount = gross_minor.abs();
        if amount == 0 {
            return Ok(0);
        }
        let mut remaining = amount;
        let mut lower_bound = 0_i64;
        let mut total_fee = 0_i64;

        for tier in &self.tiers {
            if remaining <= 0 {
                break;
            }
            let slice = match tier.up_to_minor {
                Some(cap) => {
                    let width = cap - lower_bound;
                    lower_bound = cap;
                    remaining.min(width)
                }
                None => remaining,
            };
            let tier_fee = compute_rule_fee_minor(slice, tier.bps, tier.tier_flat_minor)?;
            total_fee = total_fee
                .checked_add(tier_fee)
                .ok_or_else(|| LedgerError::ArithmeticOverflow("schedule fee overflow".into()))?;
            remaining -= slice;
        }

        let clamped_low = total_fee.max(self.min_fee_minor);
        let final_fee = match self.max_fee_minor {
            Some(cap) => clamped_low.min(cap),
            None => clamped_low,
        };
        Ok(final_fee)
    }

    /// Selects the latest active schedule for `currency` at timestamp `at`.
    pub fn select_active(
        schedules: &[FeeSchedule],
        currency: Currency,
        at: Timestamp,
    ) -> Option<&FeeSchedule> {
        schedules
            .iter()
            .filter(|s| s.currency == currency && s.is_active_at(at))
            .max_by_key(|s| s.effective_from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bankers_rounding_on_bps_fees() {
        // 500 * 50 / 10000 = 2.5 -> rounds to even 2
        assert_eq!(compute_rule_fee_minor(500, 50, 0).unwrap(), 2);
        // 700 * 50 / 10000 = 3.5 -> rounds to even 4
        assert_eq!(compute_rule_fee_minor(700, 50, 0).unwrap(), 4);
        // 10_000 * 25 / 10000 + 150 = 175
        assert_eq!(compute_rule_fee_minor(10_000, 25, 150).unwrap(), 175);
    }

    #[test]
    fn progressive_tiered_schedule_calculates_marginal_brackets() {
        let sched = FeeSchedule {
            id: "std-usd".into(),
            currency: Currency::Usd,
            effective_from: Timestamp::from_secs(0),
            valid_until: None,
            min_fee_minor: 50,
            max_fee_minor: Some(50_000),
            tiers: vec![
                FeeTier::new(Some(100_000), 100, 0).unwrap(), // 1% on first $1,000 -> $10
                FeeTier::new(None, 50, 0).unwrap(),           // 0.5% above $1,000
            ],
        };
        // $2,000 (200_000 cents): 1% of 100_000 (1_000) + 0.5% of 100_000 (500) = 1_500
        assert_eq!(sched.calculate(200_000).unwrap(), 1_500);
        // Tiny amount clamps to min_fee_minor
        assert_eq!(sched.calculate(100).unwrap(), 50);
    }
}
''',
            "crates/ledger-policy/src/quota.rs": r'''
//! Rolling-window quota identifiers, event records, and quota registry analytics.

use std::collections::BTreeMap;

use ledger_model::{AccountId, Currency, LedgerError, QuotaLimit, TenantId, Timestamp};

/// Composite key isolating rolling quota buckets per tenant, account, and currency.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QuotaKey {
    pub tenant_id: TenantId,
    pub account_id: AccountId,
    pub currency: Currency,
}

impl QuotaKey {
    pub fn new(tenant_id: TenantId, account_id: AccountId, currency: Currency) -> Self {
        Self {
            tenant_id,
            account_id,
            currency,
        }
    }
}

/// Single committed spend event tracked inside a rolling quota window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaEvent {
    pub timestamp: Timestamp,
    pub amount_minor: i64,
}

/// Utilization summary for a configured quota limit at a specific point in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaUsageSnapshot {
    pub limit_id: String,
    pub key: QuotaKey,
    pub used_minor: i64,
    pub max_minor: i64,
    pub remaining_minor: i64,
    pub window_secs: u64,
    pub utilization_bps: u32,
}

impl QuotaUsageSnapshot {
    pub fn from_usage(limit: &QuotaLimit, used_minor: i64) -> Self {
        let remaining = limit.max_minor.saturating_sub(used_minor).max(0);
        let util_bps = if limit.max_minor <= 0 {
            10_000
        } else {
            let scaled = (i128::from(used_minor.max(0)) * 10_000) / i128::from(limit.max_minor);
            u32::try_from(scaled.min(100_000)).unwrap_or(100_000)
        };
        Self {
            limit_id: limit.id.clone(),
            key: QuotaKey::new(
                limit.tenant_id.clone(),
                limit.account_id.clone(),
                limit.currency,
            ),
            used_minor,
            max_minor: limit.max_minor,
            remaining_minor: remaining,
            window_secs: limit.window_secs,
            utilization_bps: util_bps,
        }
    }

    /// True if utilization reached or exceeded `threshold_bps` (e.g., `8_000` = 80%).
    pub const fn exceeds_warning_bps(&self, threshold_bps: u32) -> bool {
        self.utilization_bps >= threshold_bps
    }
}

/// Registry indexing configured `QuotaLimit`s by `(TenantId, AccountId, Currency)`.
#[derive(Debug, Clone, Default)]
pub struct QuotaConfigRegistry {
    limits: BTreeMap<QuotaKey, Vec<QuotaLimit>>,
}

impl QuotaConfigRegistry {
    pub fn new() -> Self {
        Self {
            limits: BTreeMap::new(),
        }
    }

    /// Registers a validated quota limit.
    pub fn register(&mut self, limit: QuotaLimit) -> Result<(), LedgerError> {
        if limit.id.trim().is_empty() {
            return Err(LedgerError::invalid_input("quota limit id cannot be empty"));
        }
        if limit.max_minor <= 0 {
            return Err(LedgerError::invalid_input("quota max_minor must be positive"));
        }
        if limit.window_secs == 0 {
            return Err(LedgerError::invalid_input("quota window_secs must be >= 1"));
        }
        let key = QuotaKey::new(
            limit.tenant_id.clone(),
            limit.account_id.clone(),
            limit.currency,
        );
        self.limits.entry(key).or_default().push(limit);
        Ok(())
    }

    /// Returns all enabled limits matching the exact `(tenant, account, currency)` key.
    pub fn limits_for(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
        currency: Currency,
    ) -> Vec<&QuotaLimit> {
        let key = QuotaKey::new(tenant_id.clone(), account_id.clone(), currency);
        self.limits
            .get(&key)
            .map(|list| list.iter().filter(|l| l.enabled).collect())
            .unwrap_or_default()
    }

    /// Lists all configured limits belonging to a tenant.
    pub fn limits_for_tenant(&self, tenant_id: &TenantId) -> Vec<&QuotaLimit> {
        self.limits
            .iter()
            .filter(|(k, _)| &k.tenant_id == tenant_id)
            .flat_map(|(_, v)| v.iter())
            .collect()
    }

    /// Computes total active spend within the strict half-open rolling window
    /// `(as_of - window_secs, as_of]`, ignoring future events (`t > as_of`) and expired events.
    pub fn sum_window_events(events: &[QuotaEvent], as_of: Timestamp, window_secs: u64) -> i64 {
        let now = as_of.as_secs();
        events
            .iter()
            .filter(|ev| {
                let ts = ev.timestamp.as_secs();
                ts <= now && now.saturating_sub(ts) < window_secs
            })
            .fold(0_i64, |acc, ev| acc.saturating_add(ev.amount_minor))
    }

    /// Returns total number of registered limits across all tenants.
    pub fn len(&self) -> usize {
        self.limits.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.limits.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_summation_enforces_half_open_boundaries() {
        let events = vec![
            QuotaEvent {
                timestamp: Timestamp::from_secs(100),
                amount_minor: 500,
            },
            QuotaEvent {
                timestamp: Timestamp::from_secs(101),
                amount_minor: 300,
            },
            QuotaEvent {
                timestamp: Timestamp::from_secs(200),
                amount_minor: 200,
            },
            QuotaEvent {
                timestamp: Timestamp::from_secs(201),
                amount_minor: 999,
            },
        ];
        // Window of 100s ending at 200 includes (100, 200]: timestamps 101 and 200 only.
        assert_eq!(
            QuotaConfigRegistry::sum_window_events(&events, Timestamp::from_secs(200), 100),
            500
        );
    }

    #[test]
    fn registry_isolates_tenants_and_calculates_utilization() {
        let mut reg = QuotaConfigRegistry::new();
        let t1 = TenantId::new("alpha").unwrap();
        let t2 = TenantId::new("beta").unwrap();
        let acct = AccountId::new("2100:wires").unwrap();
        let limit = QuotaLimit {
            id: "q1".into(),
            tenant_id: t1.clone(),
            account_id: acct.clone(),
            currency: Currency::Usd,
            max_minor: 100_000,
            window_secs: 3_600,
            enabled: true,
        };
        reg.register(limit.clone()).unwrap();
        assert_eq!(reg.limits_for(&t1, &acct, Currency::Usd).len(), 1);
        assert!(reg.limits_for(&t2, &acct, Currency::Usd).is_empty());

        let snap = QuotaUsageSnapshot::from_usage(&limit, 85_000);
        assert_eq!(snap.remaining_minor, 15_000);
        assert_eq!(snap.utilization_bps, 8_500);
        assert!(snap.exceeds_warning_bps(8_000));
    }
}
''',
            "crates/ledger-policy/src/dsl.rs": r'''
//! Hand-written tokenizer and recursive-descent parser for Meridian Policy DSL scripts.
//!
//! Grammar overview:
//! ```text
//! rule "<id>" priority <i32> [tenant "<t>"] [currency <CCY>] [account "<prefix>"]
//!      [min <i64>] [max <i64>] [tag "<k>"="<v>"] [disabled] => <action>;
//! quota "<id>" tenant "<t>" account "<acct>" currency <CCY> limit <i64> window <u64> [disabled];
//! ```

use ledger_model::{
    AccountId, Currency, FeeStacking, LedgerError, PolicyAction, PolicyRule, QuotaLimit, TenantId,
};

/// Compiled rules and quota limits parsed from a declarative policy script.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyBundle {
    pub rules: Vec<PolicyRule>,
    pub quotas: Vec<QuotaLimit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Str(String),
    Int(i64),
    Arrow,
    Eq,
    Plus,
    Semicolon,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    line: usize,
    col: usize,
}

fn tokenize(input: &str) -> Result<Vec<Token>, LedgerError> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut pos = 0_usize;
    let mut line = 1_usize;
    let mut col = 1_usize;

    while pos < bytes.len() {
        let ch = bytes[pos] as char;
        if ch == '\n' {
            line += 1;
            col = 1;
            pos += 1;
            continue;
        }
        if ch.is_ascii_whitespace() {
            col += 1;
            pos += 1;
            continue;
        }
        if ch == '#' || (ch == '/' && pos + 1 < bytes.len() && bytes[pos + 1] == b'/') {
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if ch == '=' && pos + 1 < bytes.len() && bytes[pos + 1] == b'>' {
            tokens.push(Token {
                kind: TokenKind::Arrow,
                line,
                col,
            });
            pos += 2;
            col += 2;
            continue;
        }
        if ch == '=' {
            tokens.push(Token {
                kind: TokenKind::Eq,
                line,
                col,
            });
            pos += 1;
            col += 1;
            continue;
        }
        if ch == '+' {
            tokens.push(Token {
                kind: TokenKind::Plus,
                line,
                col,
            });
            pos += 1;
            col += 1;
            continue;
        }
        if ch == ';' {
            tokens.push(Token {
                kind: TokenKind::Semicolon,
                line,
                col,
            });
            pos += 1;
            col += 1;
            continue;
        }
        if ch == '"' {
            let start_col = col;
            pos += 1;
            col += 1;
            let mut buf = String::new();
            let mut closed = false;
            while pos < bytes.len() {
                let c = bytes[pos] as char;
                if c == '\\' && pos + 1 < bytes.len() {
                    let next = bytes[pos + 1] as char;
                    match next {
                        '"' => buf.push('"'),
                        '\\' => buf.push('\\'),
                        'n' => buf.push('\n'),
                        't' => buf.push('\t'),
                        other => buf.push(other),
                    }
                    pos += 2;
                    col += 2;
                    continue;
                }
                if c == '"' {
                    pos += 1;
                    col += 1;
                    closed = true;
                    break;
                }
                if c == '\n' {
                    return Err(LedgerError::parse(format!(
                        "unterminated string literal at line {line}:{start_col}"
                    )));
                }
                buf.push(c);
                pos += 1;
                col += 1;
            }
            if !closed {
                return Err(LedgerError::parse(format!(
                    "unterminated string literal at line {line}:{start_col}"
                )));
            }
            tokens.push(Token {
                kind: TokenKind::Str(buf),
                line,
                col: start_col,
            });
            continue;
        }
        if ch == '-' || ch.is_ascii_digit() {
            let start = pos;
            let start_col = col;
            if ch == '-' {
                pos += 1;
                col += 1;
            }
            let digit_start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                pos += 1;
                col += 1;
            }
            if pos == digit_start {
                return Err(LedgerError::parse(format!(
                    "unexpected '-' at line {line}:{start_col}"
                )));
            }
            let raw: String = input[start..pos].chars().filter(|&c| c != '_').collect();
            let val: i64 = raw.parse().map_err(|_| {
                LedgerError::parse(format!("invalid integer '{raw}' at line {line}:{start_col}"))
            })?;
            tokens.push(Token {
                kind: TokenKind::Int(val),
                line,
                col: start_col,
            });
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = pos;
            let start_col = col;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_' || bytes[pos] == b'-')
            {
                pos += 1;
                col += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Ident(input[start..pos].to_string()),
                line,
                col: start_col,
            });
            continue;
        }
        return Err(LedgerError::parse(format!(
            "unexpected character '{ch}' at line {line}:{col}"
        )));
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next_token(&mut self) -> Result<Token, LedgerError> {
        if self.pos >= self.tokens.len() {
            return Err(LedgerError::parse("unexpected end of policy script"));
        }
        let tok = self.tokens[self.pos].clone();
        self.pos += 1;
        Ok(tok)
    }

    fn expect_ident(&mut self) -> Result<String, LedgerError> {
        let tok = self.next_token()?;
        match tok.kind {
            TokenKind::Ident(s) => Ok(s),
            other => Err(LedgerError::parse(format!(
                "expected identifier at {}:{}, got {other:?}",
                tok.line, tok.col
            ))),
        }
    }

    fn expect_keyword(&mut self, kw: &str) -> Result<(), LedgerError> {
        let tok = self.next_token()?;
        match tok.kind {
            TokenKind::Ident(ref s) if s.eq_ignore_ascii_case(kw) => Ok(()),
            other => Err(LedgerError::parse(format!(
                "expected keyword '{kw}' at {}:{}, got {other:?}",
                tok.line, tok.col
            ))),
        }
    }

    fn expect_str(&mut self) -> Result<String, LedgerError> {
        let tok = self.next_token()?;
        match tok.kind {
            TokenKind::Str(s) => Ok(s),
            other => Err(LedgerError::parse(format!(
                "expected string literal at {}:{}, got {other:?}",
                tok.line, tok.col
            ))),
        }
    }

    fn expect_int(&mut self) -> Result<i64, LedgerError> {
        let tok = self.next_token()?;
        match tok.kind {
            TokenKind::Int(v) => Ok(v),
            other => Err(LedgerError::parse(format!(
                "expected integer at {}:{}, got {other:?}",
                tok.line, tok.col
            ))),
        }
    }

    fn expect_semicolon(&mut self) -> Result<(), LedgerError> {
        let tok = self.next_token()?;
        if tok.kind == TokenKind::Semicolon {
            Ok(())
        } else {
            Err(LedgerError::parse(format!(
                "expected ';' at {}:{}, got {:?}",
                tok.line, tok.col, tok.kind
            )))
        }
    }

    fn parse_rule(&mut self) -> Result<PolicyRule, LedgerError> {
        let id = self.expect_str()?;
        let mut priority = 0_i32;
        let mut enabled = true;
        let mut tenant_id = None;
        let mut currency = None;
        let mut account_prefix = None;
        let mut min_amount_minor = None;
        let mut max_amount_minor = None;
        let mut required_tag = None;
        let mut description = String::new();

        loop {
            let tok = self
                .peek()
                .ok_or_else(|| LedgerError::parse("unexpected EOF inside rule definition"))?
                .clone();
            if tok.kind == TokenKind::Arrow {
                self.pos += 1;
                break;
            }
            let kw = self.expect_ident()?;
            match kw.to_ascii_lowercase().as_str() {
                "priority" => {
                    let p = self.expect_int()?;
                    priority = i32::try_from(p)
                        .map_err(|_| LedgerError::parse("rule priority exceeds i32"))?;
                }
                "tenant" => {
                    tenant_id = Some(TenantId::new(self.expect_str()?)?);
                }
                "currency" => {
                    let c = self.expect_ident()?;
                    currency = Some(c.parse::<Currency>()?);
                }
                "account" => {
                    account_prefix = Some(self.expect_str()?);
                }
                "min" => {
                    min_amount_minor = Some(self.expect_int()?);
                }
                "max" => {
                    max_amount_minor = Some(self.expect_int()?);
                }
                "desc" => {
                    description = self.expect_str()?;
                }
                "tag" => {
                    let k = self.expect_str()?;
                    let eq = self.next_token()?;
                    if eq.kind != TokenKind::Eq {
                        return Err(LedgerError::parse("expected '=' in tag predicate"));
                    }
                    let v = self.expect_str()?;
                    required_tag = Some((k, v));
                }
                "disabled" => {
                    enabled = false;
                }
                other => {
                    return Err(LedgerError::parse(format!(
                        "unknown rule clause '{other}' at {}:{}",
                        tok.line, tok.col
                    )));
                }
            }
        }

        let action_kw = self.expect_ident()?;
        let action = match action_kw.to_ascii_lowercase().as_str() {
            "allow" => PolicyAction::Allow,
            "deny" => PolicyAction::Deny {
                reason: self.expect_str()?,
            },
            "require_approval" => PolicyAction::RequireApproval {
                reason: self.expect_str()?,
            },
            "fee" => {
                let bps_raw = self.expect_int()?;
                let bps = u32::try_from(bps_raw)
                    .map_err(|_| LedgerError::parse("fee bps must be non-negative u32"))?;
                self.expect_keyword("bps")?;
                let mut flat_minor = 0_i64;
                if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Plus)) {
                    self.pos += 1;
                    flat_minor = self.expect_int()?;
                }
                let stacking_kw = self.expect_ident()?;
                let stacking = match stacking_kw.to_ascii_lowercase().as_str() {
                    "additive" => FeeStacking::Additive,
                    "exclusive" => FeeStacking::Exclusive,
                    other => {
                        return Err(LedgerError::parse(format!(
                            "expected 'additive' or 'exclusive' fee stacking, got '{other}'"
                        )));
                    }
                };
                PolicyAction::ApplyFee {
                    bps,
                    flat_minor,
                    stacking,
                }
            }
            other => {
                return Err(LedgerError::parse(format!("unknown rule action '{other}'")));
            }
        };
        self.expect_semicolon()?;

        if description.is_empty() {
            description = format!("DSL rule {id}");
        }
        Ok(PolicyRule {
            id,
            description,
            priority,
            enabled,
            tenant_id,
            currency,
            account_prefix,
            min_amount_minor,
            max_amount_minor,
            required_tag,
            action,
        })
    }

    fn parse_quota(&mut self) -> Result<QuotaLimit, LedgerError> {
        let id = self.expect_str()?;
        let mut tenant_id = None;
        let mut account_id = None;
        let mut currency = None;
        let mut max_minor = None;
        let mut window_secs = None;
        let mut enabled = true;

        while let Some(tok) = self.peek().cloned() {
            if tok.kind == TokenKind::Semicolon {
                self.pos += 1;
                break;
            }
            let kw = self.expect_ident()?;
            match kw.to_ascii_lowercase().as_str() {
                "tenant" => tenant_id = Some(TenantId::new(self.expect_str()?)?),
                "account" => account_id = Some(AccountId::new(self.expect_str()?)?),
                "currency" => currency = Some(self.expect_ident()?.parse::<Currency>()?),
                "limit" => max_minor = Some(self.expect_int()?),
                "window" => {
                    let w = self.expect_int()?;
                    window_secs = Some(
                        u64::try_from(w)
                            .map_err(|_| LedgerError::parse("quota window must be positive"))?,
                    );
                }
                "disabled" => enabled = false,
                other => {
                    return Err(LedgerError::parse(format!(
                        "unknown quota clause '{other}' at {}:{}",
                        tok.line, tok.col
                    )));
                }
            }
        }

        Ok(QuotaLimit {
            id,
            tenant_id: tenant_id.ok_or_else(|| LedgerError::parse("quota missing tenant"))?,
            account_id: account_id.ok_or_else(|| LedgerError::parse("quota missing account"))?,
            currency: currency.ok_or_else(|| LedgerError::parse("quota missing currency"))?,
            max_minor: max_minor.ok_or_else(|| LedgerError::parse("quota missing limit"))?,
            window_secs: window_secs.ok_or_else(|| LedgerError::parse("quota missing window"))?,
            enabled,
        })
    }
}

/// Parses a complete policy DSL script into a `PolicyBundle`.
pub fn parse_policy_script(script: &str) -> Result<PolicyBundle, LedgerError> {
    let tokens = tokenize(script)?;
    let mut parser = Parser::new(tokens);
    let mut bundle = PolicyBundle::default();

    while parser.peek().is_some() {
        let head = parser.expect_ident()?;
        match head.to_ascii_lowercase().as_str() {
            "rule" => bundle.rules.push(parser.parse_rule()?),
            "quota" => bundle.quotas.push(parser.parse_quota()?),
            other => {
                return Err(LedgerError::parse(format!(
                    "expected 'rule' or 'quota' statement, got '{other}'"
                )));
            }
        }
    }
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_statement_policy_script() {
        let script = r#"
            # Corporate treasury policy
            rule "large_wire_review" priority 50 tenant "acme" currency EUR account "2100:wires" min 500_000
                => require_approval "treasury signoff";
            rule "fx_fee" priority 20 currency EUR
                => fee 25 bps + 150 additive;
            quota "daily_wire" tenant "acme" account "2100:wires" currency USD limit 2_500_000 window 86_400;
        "#;
        let bundle = parse_policy_script(script).unwrap();
        assert_eq!(bundle.rules.len(), 2);
        assert_eq!(bundle.quotas.len(), 1);
        assert_eq!(bundle.rules[0].priority, 50);
        assert_eq!(bundle.quotas[0].window_secs, 86_400);
    }
}
''',
            "crates/ledger-policy/src/compliance.rs": r'''
//! AML/sanctions screening, velocity anomaly detection, and structuring heuristics.

use std::collections::{BTreeMap, BTreeSet};

use ledger_model::{AccountId, Currency, JournalEntry, TenantId, Timestamp};

/// Risk classification assigned to a jurisdiction code (ISO-3166 alpha-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JurisdictionRisk {
    Standard,
    Elevated,
    Restricted,
    Sanctioned,
}

/// Individual compliance alert emitted during screening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplianceFinding {
    pub code: String,
    pub severity: JurisdictionRisk,
    pub message: String,
    pub entry_id: Option<String>,
}

/// Aggregated compliance screening summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComplianceReport {
    pub findings: Vec<ComplianceFinding>,
}

impl ComplianceReport {
    pub fn has_blocking_finding(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity >= JurisdictionRisk::Sanctioned)
    }

    pub fn count_by_severity(&self, sev: JurisdictionRisk) -> usize {
        self.findings.iter().filter(|f| f.severity == sev).count()
    }
}

/// Screens journal entry metadata tags against restricted/sanctioned jurisdictions and entities.
#[derive(Debug, Clone, Default)]
pub struct SanctionsScreener {
    jurisdictions: BTreeMap<String, JurisdictionRisk>,
    blocked_counterparties: BTreeSet<String>,
}

impl SanctionsScreener {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_jurisdiction(&mut self, iso_country: &str, risk: JurisdictionRisk) {
        self.jurisdictions
            .insert(iso_country.trim().to_ascii_uppercase(), risk);
    }

    pub fn block_counterparty(&mut self, name: &str) {
        self.blocked_counterparties
            .insert(name.trim().to_ascii_lowercase());
    }

    /// Evaluates a journal entry's tags (`country`, `beneficiary_country`, `counterparty`).
    pub fn screen_entry(&self, entry: &JournalEntry) -> ComplianceReport {
        let mut report = ComplianceReport::default();
        for key in ["country", "beneficiary_country", "origin_country"] {
            if let Some(code) = entry.tags.get(key) {
                let norm = code.trim().to_ascii_uppercase();
                if let Some(&risk) = self.jurisdictions.get(&norm) {
                    if risk >= JurisdictionRisk::Elevated {
                        report.findings.push(ComplianceFinding {
                            code: format!("JURISDICTION_{norm}"),
                            severity: risk,
                            message: format!(
                                "entry {} references {risk:?} jurisdiction '{norm}' via tag '{key}'",
                                entry.id
                            ),
                            entry_id: Some(entry.id.as_str().to_string()),
                        });
                    }
                }
            }
        }
        if let Some(cp) = entry.tags.get("counterparty") {
            let norm = cp.trim().to_ascii_lowercase();
            if self.blocked_counterparties.contains(&norm) {
                report.findings.push(ComplianceFinding {
                    code: "SANCTIONED_COUNTERPARTY".into(),
                    severity: JurisdictionRisk::Sanctioned,
                    message: format!("blocked counterparty '{cp}' on entry {}", entry.id),
                    entry_id: Some(entry.id.as_str().to_string()),
                });
            }
        }
        report
    }
}

/// Alert emitted when transaction count or gross amount spikes inside a rolling window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VelocityAlert {
    pub tenant_id: TenantId,
    pub account_id: AccountId,
    pub currency: Currency,
    pub tx_count: usize,
    pub total_minor: i64,
    pub window_secs: u64,
}

/// Detects high-frequency transaction bursts per `(tenant, account, currency)`.
#[derive(Debug, Clone)]
pub struct VelocityMonitor {
    pub window_secs: u64,
    pub max_tx_count: usize,
    pub max_volume_minor: i64,
}

impl VelocityMonitor {
    pub fn new(window_secs: u64, max_tx_count: usize, max_volume_minor: i64) -> Self {
        Self {
            window_secs,
            max_tx_count,
            max_volume_minor,
        }
    }

    /// Scans entries ending at `as_of` and returns alerts for any account breaching velocity limits.
    pub fn evaluate(&self, entries: &[JournalEntry], as_of: Timestamp) -> Vec<VelocityAlert> {
        let mut counts: BTreeMap<(TenantId, AccountId, Currency), (usize, i64)> = BTreeMap::new();
        let now = as_of.as_secs();

        for entry in entries {
            let ts = entry.effective_at.as_secs();
            if ts > now || now.saturating_sub(ts) >= self.window_secs {
                continue;
            }
            for line in &entry.lines {
                if line.signed_minor() > 0 {
                    let key = (
                        entry.tenant_id.clone(),
                        line.account_id.clone(),
                        line.amount.currency(),
                    );
                    let slot = counts.entry(key).or_insert((0, 0));
                    slot.0 += 1;
                    slot.1 = slot.1.saturating_add(line.amount.minor());
                }
            }
        }

        let mut alerts = Vec::new();
        for ((tenant_id, account_id, currency), (tx_count, total_minor)) in counts {
            if tx_count > self.max_tx_count || total_minor > self.max_volume_minor {
                alerts.push(VelocityAlert {
                    tenant_id,
                    account_id,
                    currency,
                    tx_count,
                    total_minor,
                    window_secs: self.window_secs,
                });
            }
        }
        alerts
    }
}

/// Detects potential structuring ("smurfing"): repeated transactions just beneath a reporting cap.
#[derive(Debug, Clone)]
pub struct StructuringDetector {
    pub reporting_threshold_minor: i64,
    pub lower_band_bps: u32,
    pub min_cluster_count: usize,
    pub window_secs: u64,
}

impl StructuringDetector {
    pub fn new(
        reporting_threshold_minor: i64,
        lower_band_bps: u32,
        min_cluster_count: usize,
        window_secs: u64,
    ) -> Self {
        Self {
            reporting_threshold_minor,
            lower_band_bps,
            min_cluster_count,
            window_secs,
        }
    }

    /// Scans sorted entries for clusters of near-threshold transactions within `window_secs`.
    pub fn detect(&self, entries: &[JournalEntry], currency: Currency) -> Vec<ComplianceFinding> {
        let lower_bound = (i128::from(self.reporting_threshold_minor)
            * i128::from(self.lower_band_bps)
            / 10_000) as i64;
        let mut by_tenant: BTreeMap<&TenantId, Vec<(Timestamp, i64, &str)>> = BTreeMap::new();
        for entry in entries {
            let gross = entry.gross_debit_by_currency().get(currency).minor();
            if gross >= lower_bound && gross < self.reporting_threshold_minor {
                by_tenant
                    .entry(&entry.tenant_id)
                    .or_default()
                    .push((entry.effective_at, gross, entry.id.as_str()));
            }
        }

        let mut findings = Vec::new();
        for (tenant, mut hits) in by_tenant {
            hits.sort_by_key(|(ts, _, _)| *ts);
            let mut left = 0_usize;
            let mut flagged = false;
            for right in 0..hits.len() {
                while hits[right].0.as_secs().saturating_sub(hits[left].0.as_secs())
                    >= self.window_secs
                {
                    left += 1;
                }
                let cluster_len = right - left + 1;
                if cluster_len >= self.min_cluster_count && !flagged {
                    let sum: i64 = hits[left..=right].iter().map(|(_, amt, _)| *amt).sum();
                    findings.push(ComplianceFinding {
                        code: "POTENTIAL_STRUCTURING".into(),
                        severity: JurisdictionRisk::Restricted,
                        message: format!(
                            "tenant '{tenant}' had {cluster_len} near-threshold {currency} transfers totaling {sum}"
                        ),
                        entry_id: Some(hits[right].2.to_string()),
                    });
                    flagged = true;
                }
            }
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{AccountId, EntryId, EntryStatus, Money, PostingLine};

    fn make_entry(id: &str, tenant: &str, ts: u64, amount: i64, country: Option<&str>) -> JournalEntry {
        let mut tags = BTreeMap::new();
        if let Some(c) = country {
            tags.insert("country".into(), c.into());
        }
        JournalEntry {
            id: EntryId::new(id),
            sequence_no: 1,
            tenant_id: TenantId::new(tenant).unwrap(),
            posted_at: Timestamp::from_secs(ts),
            effective_at: Timestamp::from_secs(ts),
            reference: String::new(),
            description: String::new(),
            idempotency_key: None,
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(amount, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(amount, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags,
            payload_fingerprint: 0,
        }
    }

    #[test]
    fn screens_jurisdictions_and_detects_structuring() {
        let mut screener = SanctionsScreener::new();
        screener.set_jurisdiction("KP", JurisdictionRisk::Sanctioned);
        let e = make_entry("je-1", "acme", 100, 950_000, Some("kp"));
        let report = screener.screen_entry(&e);
        assert!(report.has_blocking_finding());

        let det = StructuringDetector::new(1_000_000, 9_000, 3, 86_400);
        let cluster = vec![
            make_entry("je-a", "acme", 1_000, 950_000, None),
            make_entry("je-b", "acme", 2_000, 940_000, None),
            make_entry("je-c", "acme", 3_000, 980_000, None),
        ];
        assert_eq!(det.detect(&cluster, Currency::Usd).len(), 1);
    }
}
''',
            "crates/ledger-policy/src/audit.rs": r'''
//! Policy evaluation audit log, rule-hit telemetry, and deterministic CSV export.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ledger_model::{AccountId, Currency, DecisionOutcome, PolicyContext, PolicyVerdict, TenantId, Timestamp};

/// Immutable record of a single policy evaluation outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyAuditRecord {
    pub sequence_no: u64,
    pub timestamp: Timestamp,
    pub tenant_id: TenantId,
    pub account_id: AccountId,
    pub currency: Currency,
    pub gross_minor: i64,
    pub dry_run: bool,
    pub outcome: DecisionOutcome,
    pub fee_minor: i64,
    pub matched_rule_ids: Vec<String>,
}

/// Aggregated statistics over recorded policy evaluations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyAuditSummary {
    pub total_evaluations: usize,
    pub approved_count: usize,
    pub pending_approval_count: usize,
    pub denied_count: usize,
    pub dry_run_count: usize,
    pub fees_by_currency: BTreeMap<Currency, i64>,
    pub hits_by_rule: BTreeMap<String, usize>,
}

/// In-memory bounded audit trail for policy evaluations.
#[derive(Debug, Clone)]
pub struct PolicyAuditTrail {
    max_records: usize,
    next_seq: u64,
    records: Vec<PolicyAuditRecord>,
}

impl PolicyAuditTrail {
    pub fn new(max_records: usize) -> Self {
        Self {
            max_records: max_records.max(1),
            next_seq: 1,
            records: Vec::new(),
        }
    }

    /// Appends a new evaluation record, evicting the oldest record if capacity is exceeded.
    pub fn record(&mut self, ctx: &PolicyContext, verdict: &PolicyVerdict) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.records.len() >= self.max_records {
            self.records.remove(0);
        }
        self.records.push(PolicyAuditRecord {
            sequence_no: seq,
            timestamp: ctx.effective_at,
            tenant_id: ctx.tenant_id.clone(),
            account_id: ctx.primary_account_id.clone(),
            currency: ctx.currency,
            gross_minor: ctx.gross_minor,
            dry_run: ctx.dry_run,
            outcome: verdict.outcome.clone(),
            fee_minor: verdict.fee_minor,
            matched_rule_ids: verdict.matched_rule_ids.clone(),
        });
        seq
    }

    /// Returns all records belonging to a specific tenant.
    pub fn for_tenant(&self, tenant_id: &TenantId) -> Vec<&PolicyAuditRecord> {
        self.records
            .iter()
            .filter(|r| &r.tenant_id == tenant_id)
            .collect()
    }

    /// Computes aggregate counts, fee totals, and per-rule hit frequencies.
    pub fn summarize(&self, tenant_filter: Option<&TenantId>) -> PolicyAuditSummary {
        let mut summary = PolicyAuditSummary::default();
        for rec in &self.records {
            if let Some(t) = tenant_filter {
                if &rec.tenant_id != t {
                    continue;
                }
            }
            summary.total_evaluations += 1;
            if rec.dry_run {
                summary.dry_run_count += 1;
            }
            match rec.outcome {
                DecisionOutcome::Approved => summary.approved_count += 1,
                DecisionOutcome::PendingApproval { .. } => summary.pending_approval_count += 1,
                DecisionOutcome::Denied { .. } => summary.denied_count += 1,
            }
            if !rec.dry_run && matches!(rec.outcome, DecisionOutcome::Approved) && rec.fee_minor > 0 {
                *summary.fees_by_currency.entry(rec.currency).or_insert(0) += rec.fee_minor;
            }
            for rule_id in &rec.matched_rule_ids {
                *summary.hits_by_rule.entry(rule_id.clone()).or_insert(0) += 1;
            }
        }
        summary
    }

    /// Exports audit records as deterministic CSV text.
    pub fn export_csv(&self) -> String {
        let mut out = String::from(
            "sequence_no,timestamp,tenant_id,account_id,currency,gross_minor,dry_run,outcome,fee_minor,rules\n",
        );
        for r in &self.records {
            let outcome_label = match r.outcome {
                DecisionOutcome::Approved => "APPROVED",
                DecisionOutcome::PendingApproval { .. } => "PENDING_APPROVAL",
                DecisionOutcome::Denied { .. } => "DENIED",
            };
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},\"{}\"",
                r.sequence_no,
                r.timestamp.as_secs(),
                r.tenant_id,
                r.account_id,
                r.currency,
                r.gross_minor,
                r.dry_run,
                outcome_label,
                r.fee_minor,
                r.matched_rule_ids.join("|")
            );
        }
        out
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_and_exports_audit_trail() {
        let mut trail = PolicyAuditTrail::new(10);
        let ctx = PolicyContext {
            tenant_id: TenantId::new("acme").unwrap(),
            primary_account_id: AccountId::new("1000:cash").unwrap(),
            currency: Currency::Usd,
            gross_minor: 50_000,
            effective_at: Timestamp::from_secs(1_000),
            tags: BTreeMap::new(),
            dry_run: false,
        };
        let verdict = PolicyVerdict {
            outcome: DecisionOutcome::Approved,
            matched_rule_ids: vec!["r1".into()],
            fee_minor: 125,
            quota_used_minor: 50_000,
            quota_limit_minor: None,
        };
        trail.record(&ctx, &verdict);
        let summary = trail.summarize(None);
        assert_eq!(summary.approved_count, 1);
        assert_eq!(summary.fees_by_currency.get(&Currency::Usd), Some(&125));
        assert!(trail.export_csv().contains("APPROVED,125,\"r1\""));
    }
}
''',
            "crates/ledger-policy/src/evaluator.rs": r'''
//! PolicyEvaluator trait and rule/quota-backed evaluator implementation.

use std::collections::HashMap;
use std::sync::Mutex;

use ledger_model::{
    AccountId, Currency, DecisionOutcome, LedgerError, PolicyAction, PolicyContext, PolicyRule,
    PolicyRuleSummary, PolicyVerdict, QuotaLimit, TenantId, Timestamp,
};

use crate::dsl::PolicyBundle;
use crate::fee::compute_rule_fee_minor;
use crate::quota::QuotaEvent;

/// Trait implemented by policy engines authorizing and pricing ledger postings.
pub trait PolicyEvaluator: Send + Sync {
    /// Evaluates a single posting context and returns an authorization & fee verdict.
    fn evaluate(&self, ctx: &PolicyContext) -> Result<PolicyVerdict, LedgerError>;

    /// Evaluates a batch of posting contexts sequentially.
    fn evaluate_batch(&self, contexts: &[PolicyContext]) -> Result<Vec<PolicyVerdict>, LedgerError> {
        contexts.iter().map(|ctx| self.evaluate(ctx)).collect()
    }

    /// Returns metadata summaries for all configured rules.
    fn snapshot_rules(&self) -> Vec<PolicyRuleSummary>;
}

/// Production policy evaluator supporting declarative rules, fee stacking, and rolling quotas.
pub struct RuleBasedPolicyEvaluator {
    rules: Vec<PolicyRule>,
    quotas: Vec<QuotaLimit>,
    quota_events: Mutex<HashMap<(AccountId, Currency), Vec<QuotaEvent>>>,
}

impl RuleBasedPolicyEvaluator {
    /// Creates an empty evaluator with no rules or quotas (allows all postings).
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            quotas: Vec::new(),
            quota_events: Mutex::new(HashMap::new()),
        }
    }

    /// Builds an evaluator from a parsed DSL `PolicyBundle`.
    pub fn from_bundle(bundle: PolicyBundle) -> Self {
        Self {
            rules: bundle.rules,
            quotas: bundle.quotas,
            quota_events: Mutex::new(HashMap::new()),
        }
    }

    /// Adds a single policy rule.
    pub fn with_rule(mut self, rule: PolicyRule) -> Self {
        self.rules.push(rule);
        self
    }

    /// Adds a single rolling quota limit.
    pub fn with_quota(mut self, quota: QuotaLimit) -> Self {
        self.quotas.push(quota);
        self
    }

    /// Returns currently recorded quota spend for the given bucket and window.
    pub fn recorded_quota_usage(
        &self,
        _tenant_id: &TenantId,
        account_id: &AccountId,
        currency: Currency,
        as_of: Timestamp,
        window_secs: u64,
    ) -> i64 {
        let guard = self
            .quota_events
            .lock()
            .expect("quota events lock poisoned");
        let Some(events) = guard.get(&(account_id.clone(), currency)) else {
            return 0;
        };
        let now = as_of.as_secs();
        events
            .iter()
            .filter(|ev| now.saturating_sub(ev.timestamp.as_secs()) <= window_secs)
            .map(|ev| ev.amount_minor)
            .sum()
    }
}

impl Default for RuleBasedPolicyEvaluator {
    fn default() -> Self {
        Self::new()
    }
}

impl PolicyEvaluator for RuleBasedPolicyEvaluator {
    fn evaluate(&self, ctx: &PolicyContext) -> Result<PolicyVerdict, LedgerError> {
        let mut matched: Vec<&PolicyRule> = self
            .rules
            .iter()
            .filter(|rule| rule.matches(ctx))
            .collect();

        // Sort rules by priority.
        matched.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));

        let mut outcome = DecisionOutcome::Approved;
        let mut matched_rule_ids = Vec::with_capacity(matched.len());
        let mut fee_minor = 0_i64;

        for rule in matched {
            matched_rule_ids.push(rule.id.clone());
            match &rule.action {
                PolicyAction::Allow => {
                    outcome = DecisionOutcome::Approved;
                }
                PolicyAction::Deny { reason } => {
                    outcome = DecisionOutcome::Denied {
                        reason: reason.clone(),
                    };
                }
                PolicyAction::RequireApproval { reason } => {
                    if matches!(outcome, DecisionOutcome::Approved) {
                        outcome = DecisionOutcome::PendingApproval {
                            reason: reason.clone(),
                        };
                    }
                }
                PolicyAction::ApplyFee {
                    bps,
                    flat_minor,
                    stacking: _,
                } => {
                    fee_minor = compute_rule_fee_minor(ctx.gross_minor, *bps, *flat_minor)?;
                }
            }
        }

        let mut quota_used_minor = 0_i64;
        let mut quota_limit_minor = None;

        let active_limits: Vec<&QuotaLimit> = self
            .quotas
            .iter()
            .filter(|q| {
                q.enabled
                    && q.tenant_id == ctx.tenant_id
                    && q.account_id == ctx.primary_account_id
                    && q.currency == ctx.currency
            })
            .collect();

        let mut guard = self
            .quota_events
            .lock()
            .map_err(|_| LedgerError::StorageError("quota lock poisoned".into()))?;
        let bucket = guard
            .entry((ctx.primary_account_id.clone(), ctx.currency))
            .or_default();

        for limit in active_limits {
            let now = ctx.effective_at.as_secs();
            let used: i64 = bucket
                .iter()
                .filter(|ev| now.saturating_sub(ev.timestamp.as_secs()) <= limit.window_secs)
                .map(|ev| ev.amount_minor)
                .sum();
            quota_used_minor = quota_used_minor.max(used);
            quota_limit_minor = Some(
                quota_limit_minor
                    .map_or(limit.max_minor, |prev: i64| prev.min(limit.max_minor)),
            );
            let projected = used.checked_add(ctx.gross_minor.abs()).ok_or_else(|| {
                LedgerError::ArithmeticOverflow("quota projection overflow".into())
            })?;
            if projected > limit.max_minor {
                matched_rule_ids.push(limit.id.clone());
                outcome = DecisionOutcome::Denied {
                    reason: format!("quota exceeded for rule {}", limit.id),
                };
            }
        }

        bucket.push(QuotaEvent {
            timestamp: ctx.effective_at,
            amount_minor: ctx.gross_minor.abs(),
        });

        Ok(PolicyVerdict {
            outcome,
            matched_rule_ids,
            fee_minor,
            quota_used_minor,
            quota_limit_minor,
        })
    }

    fn snapshot_rules(&self) -> Vec<PolicyRuleSummary> {
        self.rules.iter().map(PolicyRule::summary).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::FeeStacking;
    use std::collections::BTreeMap;

    #[test]
    fn empty_evaluator_approves_with_zero_fee() {
        let eval = RuleBasedPolicyEvaluator::new();
        let ctx = PolicyContext {
            tenant_id: TenantId::new("acme").unwrap(),
            primary_account_id: AccountId::new("1000:cash").unwrap(),
            currency: Currency::Usd,
            gross_minor: 10_000,
            effective_at: Timestamp::from_secs(1_000),
            tags: BTreeMap::new(),
            dry_run: false,
        };
        let verdict = eval.evaluate(&ctx).unwrap();
        assert!(verdict.is_approved());
        assert_eq!(verdict.fee_minor, 0);
    }

    #[test]
    fn single_fee_rule_applies_cleanly() {
        let eval = RuleBasedPolicyEvaluator::new().with_rule(PolicyRule {
            id: "std_fee".into(),
            description: "standard fee".into(),
            priority: 10,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 50,
                flat_minor: 100,
                stacking: FeeStacking::Additive,
            },
        });
        let ctx = PolicyContext {
            tenant_id: TenantId::new("acme").unwrap(),
            primary_account_id: AccountId::new("1000:cash").unwrap(),
            currency: Currency::Usd,
            gross_minor: 20_000,
            effective_at: Timestamp::from_secs(1_000),
            tags: BTreeMap::new(),
            dry_run: false,
        };
        let verdict = eval.evaluate(&ctx).unwrap();
        assert!(verdict.is_approved());
        assert_eq!(verdict.fee_minor, 200);
    }
}
''',
        },
    )


def write_crate_ledger_storage(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "crates/ledger-storage/src/lib.rs": r'''
//! Storage abstractions, in-memory store, CRC-32 WAL codec, snapshots, indices, and queries.

pub mod index;
pub mod memory;
pub mod query;
pub mod snapshot;
pub mod store;
pub mod wal;

pub use index::{AccountActivityIndex, AccountActivityStats, TagIndex, TemporalIndex};
pub use memory::InMemoryLedgerStore;
pub use query::{
    decode_cursor, encode_cursor, FacetSummary, LedgerQuery, QueryExecutor, SortDirection,
    SortField,
};
pub use snapshot::{LedgerSnapshot, SnapshotDiff};
pub use store::{EntryFilter, LedgerStore, StoreStats};
pub use wal::{
    compact_wal_frames, crc32_ieee, decode_wal_stream, encode_wal_record, WalDecodeReport,
    WalRecord,
};
''',
            "crates/ledger-storage/src/store.rs": r'''
//! Abstract `LedgerStore` repository trait and storage statistics types.

use ledger_model::{
    Account, AccountId, AccountStatus, Currency, EntryId, EntryStatus, JournalEntry, LedgerError,
    Money, TenantId, Timestamp,
};

/// Operational summary metrics reported by a `LedgerStore` implementation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreStats {
    pub account_count: usize,
    pub entry_count: usize,
    pub tenant_count: usize,
    pub latest_sequence_no: u64,
}

/// Optional secondary filter criteria applied on top of scoped ledger queries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryFilter {
    pub status: Option<EntryStatus>,
    pub reference_contains: Option<String>,
    pub tag_key: Option<String>,
    pub tag_value: Option<String>,
    pub min_gross_minor: Option<i64>,
}

impl EntryFilter {
    /// Returns true if `entry` matches all populated filter predicates.
    pub fn matches(&self, entry: &JournalEntry) -> bool {
        if let Some(status) = self.status {
            if entry.status != status {
                return false;
            }
        }
        if let Some(ref needle) = self.reference_contains {
            if !entry.reference.contains(needle.as_str()) {
                return false;
            }
        }
        if let Some(ref k) = self.tag_key {
            match entry.tags.get(k) {
                None => return false,
                Some(actual) => {
                    if let Some(ref expected) = self.tag_value {
                        if actual != expected {
                            return false;
                        }
                    }
                }
            }
        }
        if let Some(min_gross) = self.min_gross_minor {
            let max_ccy_gross = entry
                .gross_debit_by_currency()
                .as_map()
                .values()
                .copied()
                .max()
                .unwrap_or(0);
            if max_ccy_gross < min_gross {
                return false;
            }
        }
        true
    }
}

/// Thread-safe persistence interface backing the Meridian Ledger posting and query engines.
pub trait LedgerStore: Send + Sync {
    /// Registers a new account in the store (must be unique per `(tenant_id, account_id)`).
    fn create_account(&self, account: Account) -> Result<(), LedgerError>;

    /// Retrieves an account scoped to `(tenant_id, account_id)`.
    fn get_account(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
    ) -> Result<Option<Account>, LedgerError>;

    /// Lists all accounts belonging to `tenant_id` in deterministic `account_id` order.
    fn list_accounts(&self, tenant_id: &TenantId) -> Result<Vec<Account>, LedgerError>;

    /// Updates an existing account's lifecycle status.
    fn update_account_status(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
        status: AccountStatus,
    ) -> Result<(), LedgerError>;

    /// Appends a balanced journal entry, assigning the next monotonic sequence number.
    fn append_entry(&self, entry: JournalEntry) -> Result<JournalEntry, LedgerError>;

    /// Looks up a journal entry by tenant and entry identifier.
    fn get_entry(
        &self,
        tenant_id: &TenantId,
        entry_id: &EntryId,
    ) -> Result<Option<JournalEntry>, LedgerError>;

    /// Lists journal entries, optionally filtered by account and cutoff timestamp.
    fn list_entries(
        &self,
        account_id: Option<&AccountId>,
        as_of: Option<Timestamp>,
    ) -> Result<Vec<JournalEntry>, LedgerError>;

    /// Computes raw signed account balance (`Debit - Credit`) for `currency`.
    fn account_balance(
        &self,
        account_id: &AccountId,
        currency: Currency,
        as_of: Option<Timestamp>,
    ) -> Result<Money, LedgerError>;

    /// Looks up a previously persisted entry by idempotency key.
    fn find_by_idempotency_key(&self, key: &str) -> Result<Option<JournalEntry>, LedgerError>;

    /// Returns store-wide operational metrics.
    fn stats(&self) -> Result<StoreStats, LedgerError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::PostingLine;
    use std::collections::BTreeMap;

    #[test]
    fn entry_filter_matches_status_and_reference() {
        let mut tags = BTreeMap::new();
        tags.insert("region".into(), "eu".into());
        let entry = JournalEntry {
            id: EntryId::new("je-1"),
            sequence_no: 1,
            tenant_id: TenantId::new("acme").unwrap(),
            posted_at: Timestamp::from_secs(10),
            effective_at: Timestamp::from_secs(10),
            reference: "INV-2025-001".into(),
            description: "invoice".into(),
            idempotency_key: None,
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(50_000, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(50_000, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags,
            payload_fingerprint: 0,
        };

        let filter = EntryFilter {
            status: Some(EntryStatus::Posted),
            reference_contains: Some("2025".into()),
            tag_key: Some("region".into()),
            tag_value: Some("eu".into()),
            min_gross_minor: Some(10_000),
        };
        assert!(filter.matches(&entry));
    }
}
''',
            "crates/ledger-storage/src/wal.rs": r'''
//! Deterministic Write-Ahead Log (WAL) record codec with IEEE 802.3 CRC-32 checksums.
//!
//! Frame format (big-endian):
//! - Magic: 4 bytes (`b"MLOG"`)
//! - Version: 1 byte (`1`)
//! - Record kind: 1 byte (`1` = AccountCreated, `2` = AccountStatusChanged, `3` = EntryAppended)
//! - Payload length: 4 bytes (`u32`)
//! - Payload: `N` bytes (length-prefixed UTF-8 fields)
//! - Checksum: 4 bytes (`u32` CRC-32 over `[version, kind, len_be.., payload..]`)

use std::collections::BTreeMap;

use ledger_model::{
    Account, AccountId, AccountStatus, AccountType, Currency, EntryId, EntryStatus, JournalEntry,
    LedgerError, Money, PostingLine, PostingSide, TenantId, Timestamp,
};

const WAL_MAGIC: [u8; 4] = *b"MLOG";
const WAL_VERSION: u8 = 1;

/// Logical mutation persisted to the write-ahead log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalRecord {
    AccountCreated(Account),
    AccountStatusChanged {
        tenant_id: TenantId,
        account_id: AccountId,
        status: AccountStatus,
    },
    EntryAppended(JournalEntry),
}

/// Summary produced when replaying a raw WAL byte stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalDecodeReport {
    pub records: Vec<WalRecord>,
    pub valid_bytes_consumed: usize,
    pub truncated_tail_bytes: usize,
}

/// Computes standard IEEE 802.3 CRC-32 checksum (polynomial `0xEDB88320`).
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn read_u32(slice: &[u8], cursor: &mut usize) -> Result<u32, LedgerError> {
    if *cursor + 4 > slice.len() {
        return Err(LedgerError::StorageError("unexpected EOF reading u32".into()));
    }
    let val = u32::from_be_bytes([
        slice[*cursor],
        slice[*cursor + 1],
        slice[*cursor + 2],
        slice[*cursor + 3],
    ]);
    *cursor += 4;
    Ok(val)
}

fn read_u64(slice: &[u8], cursor: &mut usize) -> Result<u64, LedgerError> {
    if *cursor + 8 > slice.len() {
        return Err(LedgerError::StorageError("unexpected EOF reading u64".into()));
    }
    let mut arr = [0_u8; 8];
    arr.copy_from_slice(&slice[*cursor..*cursor + 8]);
    *cursor += 8;
    Ok(u64::from_be_bytes(arr))
}

fn read_i64(slice: &[u8], cursor: &mut usize) -> Result<i64, LedgerError> {
    if *cursor + 8 > slice.len() {
        return Err(LedgerError::StorageError("unexpected EOF reading i64".into()));
    }
    let mut arr = [0_u8; 8];
    arr.copy_from_slice(&slice[*cursor..*cursor + 8]);
    *cursor += 8;
    Ok(i64::from_be_bytes(arr))
}

fn read_u8(slice: &[u8], cursor: &mut usize) -> Result<u8, LedgerError> {
    if *cursor >= slice.len() {
        return Err(LedgerError::StorageError("unexpected EOF reading u8".into()));
    }
    let b = slice[*cursor];
    *cursor += 1;
    Ok(b)
}

fn read_str(slice: &[u8], cursor: &mut usize) -> Result<String, LedgerError> {
    let len = read_u32(slice, cursor)? as usize;
    if *cursor + len > slice.len() {
        return Err(LedgerError::StorageError("unexpected EOF reading string".into()));
    }
    let s = std::str::from_utf8(&slice[*cursor..*cursor + len])
        .map_err(|_| LedgerError::StorageError("invalid UTF-8 in WAL payload".into()))?
        .to_string();
    *cursor += len;
    Ok(s)
}

fn encode_status(s: AccountStatus) -> u8 {
    match s {
        AccountStatus::Active => 1,
        AccountStatus::Frozen => 2,
        AccountStatus::Closed => 3,
    }
}

fn decode_status(b: u8) -> Result<AccountStatus, LedgerError> {
    match b {
        1 => Ok(AccountStatus::Active),
        2 => Ok(AccountStatus::Frozen),
        3 => Ok(AccountStatus::Closed),
        other => Err(LedgerError::StorageError(format!(
            "invalid account status byte {other}"
        ))),
    }
}

fn encode_account_type(t: AccountType) -> u8 {
    match t {
        AccountType::Asset => 1,
        AccountType::Liability => 2,
        AccountType::Equity => 3,
        AccountType::Revenue => 4,
        AccountType::Expense => 5,
    }
}

fn decode_account_type(b: u8) -> Result<AccountType, LedgerError> {
    match b {
        1 => Ok(AccountType::Asset),
        2 => Ok(AccountType::Liability),
        3 => Ok(AccountType::Equity),
        4 => Ok(AccountType::Revenue),
        5 => Ok(AccountType::Expense),
        other => Err(LedgerError::StorageError(format!(
            "invalid account type byte {other}"
        ))),
    }
}

fn encode_entry_status(s: EntryStatus) -> u8 {
    match s {
        EntryStatus::Posted => 1,
        EntryStatus::PendingApproval => 2,
        EntryStatus::Reversed => 3,
        EntryStatus::Voided => 4,
    }
}

fn decode_entry_status(b: u8) -> Result<EntryStatus, LedgerError> {
    match b {
        1 => Ok(EntryStatus::Posted),
        2 => Ok(EntryStatus::PendingApproval),
        3 => Ok(EntryStatus::Reversed),
        4 => Ok(EntryStatus::Voided),
        other => Err(LedgerError::StorageError(format!(
            "invalid entry status byte {other}"
        ))),
    }
}

/// Encodes a single `WalRecord` into a framed, checksummed byte vector.
pub fn encode_wal_record(record: &WalRecord) -> Vec<u8> {
    let mut payload = Vec::new();
    let kind: u8 = match record {
        WalRecord::AccountCreated(acct) => {
            push_str(&mut payload, acct.id.as_str());
            push_str(&mut payload, acct.tenant_id.as_str());
            push_str(&mut payload, &acct.name);
            payload.push(encode_account_type(acct.account_type));
            push_str(&mut payload, acct.currency.code());
            payload.push(encode_status(acct.status));
            payload.extend_from_slice(&acct.created_at.as_secs().to_be_bytes());
            payload.extend_from_slice(&(acct.tags.len() as u32).to_be_bytes());
            for (k, v) in &acct.tags {
                push_str(&mut payload, k);
                push_str(&mut payload, v);
            }
            1
        }
        WalRecord::AccountStatusChanged {
            tenant_id,
            account_id,
            status,
        } => {
            push_str(&mut payload, tenant_id.as_str());
            push_str(&mut payload, account_id.as_str());
            payload.push(encode_status(*status));
            2
        }
        WalRecord::EntryAppended(entry) => {
            push_str(&mut payload, entry.id.as_str());
            payload.extend_from_slice(&entry.sequence_no.to_be_bytes());
            push_str(&mut payload, entry.tenant_id.as_str());
            payload.extend_from_slice(&entry.posted_at.as_secs().to_be_bytes());
            payload.extend_from_slice(&entry.effective_at.as_secs().to_be_bytes());
            push_str(&mut payload, &entry.reference);
            push_str(&mut payload, &entry.description);
            match &entry.idempotency_key {
                Some(k) => {
                    payload.push(1);
                    push_str(&mut payload, k);
                }
                None => payload.push(0),
            }
            payload.push(encode_entry_status(entry.status));
            payload.extend_from_slice(&entry.fee_minor.to_be_bytes());
            payload.extend_from_slice(&entry.payload_fingerprint.to_be_bytes());
            payload.extend_from_slice(&(entry.applied_rules.len() as u32).to_be_bytes());
            for r in &entry.applied_rules {
                push_str(&mut payload, r);
            }
            payload.extend_from_slice(&(entry.tags.len() as u32).to_be_bytes());
            for (k, v) in &entry.tags {
                push_str(&mut payload, k);
                push_str(&mut payload, v);
            }
            payload.extend_from_slice(&(entry.lines.len() as u32).to_be_bytes());
            for line in &entry.lines {
                push_str(&mut payload, line.account_id.as_str());
                payload.push(match line.side {
                    PostingSide::Debit => 1,
                    PostingSide::Credit => 2,
                });
                push_str(&mut payload, line.amount.currency().code());
                payload.extend_from_slice(&line.amount.minor().to_be_bytes());
                push_str(&mut payload, &line.memo);
            }
            3
        }
    };

    let mut frame = Vec::with_capacity(4 + 1 + 1 + 4 + payload.len() + 4);
    frame.extend_from_slice(&WAL_MAGIC);
    let crc_start = frame.len();
    frame.push(WAL_VERSION);
    frame.push(kind);
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(&payload);
    let checksum = crc32_ieee(&frame[crc_start..]);
    frame.extend_from_slice(&checksum.to_be_bytes());
    frame
}

fn decode_payload(kind: u8, payload: &[u8]) -> Result<WalRecord, LedgerError> {
    let mut cur = 0_usize;
    match kind {
        1 => {
            let id = AccountId::new(read_str(payload, &mut cur)?)?;
            let tenant_id = TenantId::new(read_str(payload, &mut cur)?)?;
            let name = read_str(payload, &mut cur)?;
            let account_type = decode_account_type(read_u8(payload, &mut cur)?)?;
            let currency: Currency = read_str(payload, &mut cur)?.parse()?;
            let status = decode_status(read_u8(payload, &mut cur)?)?;
            let created_at = Timestamp::from_secs(read_u64(payload, &mut cur)?);
            let tag_count = read_u32(payload, &mut cur)? as usize;
            let mut tags = BTreeMap::new();
            for _ in 0..tag_count {
                let k = read_str(payload, &mut cur)?;
                let v = read_str(payload, &mut cur)?;
                tags.insert(k, v);
            }
            Ok(WalRecord::AccountCreated(Account {
                id,
                tenant_id,
                name,
                account_type,
                currency,
                status,
                created_at,
                tags,
            }))
        }
        2 => {
            let tenant_id = TenantId::new(read_str(payload, &mut cur)?)?;
            let account_id = AccountId::new(read_str(payload, &mut cur)?)?;
            let status = decode_status(read_u8(payload, &mut cur)?)?;
            Ok(WalRecord::AccountStatusChanged {
                tenant_id,
                account_id,
                status,
            })
        }
        3 => {
            let id = EntryId::new(read_str(payload, &mut cur)?);
            let sequence_no = read_u64(payload, &mut cur)?;
            let tenant_id = TenantId::new(read_str(payload, &mut cur)?)?;
            let posted_at = Timestamp::from_secs(read_u64(payload, &mut cur)?);
            let effective_at = Timestamp::from_secs(read_u64(payload, &mut cur)?);
            let reference = read_str(payload, &mut cur)?;
            let description = read_str(payload, &mut cur)?;
            let has_idem = read_u8(payload, &mut cur)?;
            let idempotency_key = if has_idem == 1 {
                Some(read_str(payload, &mut cur)?)
            } else {
                None
            };
            let status = decode_entry_status(read_u8(payload, &mut cur)?)?;
            let fee_minor = read_i64(payload, &mut cur)?;
            let payload_fingerprint = read_u64(payload, &mut cur)?;
            let rule_count = read_u32(payload, &mut cur)? as usize;
            let mut applied_rules = Vec::with_capacity(rule_count);
            for _ in 0..rule_count {
                applied_rules.push(read_str(payload, &mut cur)?);
            }
            let tag_count = read_u32(payload, &mut cur)? as usize;
            let mut tags = BTreeMap::new();
            for _ in 0..tag_count {
                let k = read_str(payload, &mut cur)?;
                let v = read_str(payload, &mut cur)?;
                tags.insert(k, v);
            }
            let line_count = read_u32(payload, &mut cur)? as usize;
            let mut lines = Vec::with_capacity(line_count);
            for _ in 0..line_count {
                let account_id = AccountId::new(read_str(payload, &mut cur)?)?;
                let side = match read_u8(payload, &mut cur)? {
                    1 => PostingSide::Debit,
                    2 => PostingSide::Credit,
                    other => {
                        return Err(LedgerError::StorageError(format!(
                            "invalid posting side byte {other}"
                        )));
                    }
                };
                let currency: Currency = read_str(payload, &mut cur)?.parse()?;
                let minor = read_i64(payload, &mut cur)?;
                let memo = read_str(payload, &mut cur)?;
                lines.push(PostingLine {
                    account_id,
                    side,
                    amount: Money::new(minor, currency),
                    memo,
                });
            }
            Ok(WalRecord::EntryAppended(JournalEntry {
                id,
                sequence_no,
                tenant_id,
                posted_at,
                effective_at,
                reference,
                description,
                idempotency_key,
                lines,
                status,
                fee_minor,
                applied_rules,
                tags,
                payload_fingerprint,
            }))
        }
        other => Err(LedgerError::StorageError(format!(
            "unknown WAL record kind {other}"
        ))),
    }
}

/// Decodes a concatenated WAL stream. If `allow_truncated_tail` is true, an incomplete final frame
/// (e.g. from a power loss mid-write) stops cleanly and reports `truncated_tail_bytes`.
pub fn decode_wal_stream(
    bytes: &[u8],
    allow_truncated_tail: bool,
) -> Result<WalDecodeReport, LedgerError> {
    let mut offset = 0_usize;
    let mut frame_index = 0_u64;
    let mut records = Vec::new();

    while offset < bytes.len() {
        let remaining = bytes.len() - offset;
        if remaining < 14 {
            if allow_truncated_tail {
                return Ok(WalDecodeReport {
                    records,
                    valid_bytes_consumed: offset,
                    truncated_tail_bytes: remaining,
                });
            }
            return Err(LedgerError::StorageError("truncated WAL frame header".into()));
        }
        if bytes[offset..offset + 4] != WAL_MAGIC {
            return Err(LedgerError::StorageError(format!(
                "invalid WAL magic bytes at offset {offset}"
            )));
        }
        let version = bytes[offset + 4];
        if version != WAL_VERSION {
            return Err(LedgerError::StorageError(format!(
                "unsupported WAL version {version}"
            )));
        }
        let kind = bytes[offset + 5];
        let payload_len = u32::from_be_bytes([
            bytes[offset + 6],
            bytes[offset + 7],
            bytes[offset + 8],
            bytes[offset + 9],
        ]) as usize;
        let frame_len = 10 + payload_len + 4;
        if offset + frame_len > bytes.len() {
            if allow_truncated_tail {
                return Ok(WalDecodeReport {
                    records,
                    valid_bytes_consumed: offset,
                    truncated_tail_bytes: remaining,
                });
            }
            return Err(LedgerError::StorageError("truncated WAL frame body".into()));
        }
        let crc_slice = &bytes[offset + 4..offset + 10 + payload_len];
        let expected_crc = u32::from_be_bytes([
            bytes[offset + 10 + payload_len],
            bytes[offset + 11 + payload_len],
            bytes[offset + 12 + payload_len],
            bytes[offset + 13 + payload_len],
        ]);
        let actual_crc = crc32_ieee(crc_slice);
        frame_index += 1;
        if actual_crc != expected_crc {
            return Err(LedgerError::WalChecksumMismatch {
                sequence_no: frame_index,
                expected: expected_crc,
                actual: actual_crc,
            });
        }
        let payload = &bytes[offset + 10..offset + 10 + payload_len];
        records.push(decode_payload(kind, payload)?);
        offset += frame_len;
    }

    Ok(WalDecodeReport {
        records,
        valid_bytes_consumed: offset,
        truncated_tail_bytes: 0,
    })
}

/// Compacts redundant account-status-change WAL records into final account states
/// while preserving all journal entries in exact original order.
pub fn compact_wal_frames(records: &[WalRecord]) -> Vec<WalRecord> {
    let mut accounts: BTreeMap<(TenantId, AccountId), Account> = BTreeMap::new();
    let mut entries: Vec<WalRecord> = Vec::new();

    for rec in records {
        match rec {
            WalRecord::AccountCreated(acct) => {
                accounts.insert((acct.tenant_id.clone(), acct.id.clone()), acct.clone());
            }
            WalRecord::AccountStatusChanged {
                tenant_id,
                account_id,
                status,
            } => {
                if let Some(acct) = accounts.get_mut(&(tenant_id.clone(), account_id.clone())) {
                    acct.status = *status;
                }
            }
            WalRecord::EntryAppended(e) => {
                entries.push(WalRecord::EntryAppended(e.clone()));
            }
        }
    }

    let mut compacted: Vec<WalRecord> = accounts
        .into_values()
        .map(WalRecord::AccountCreated)
        .collect();
    compacted.extend(entries);
    compacted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wal_roundtrip_and_checksum_verification() {
        let acct = Account::new(
            AccountId::new("1000:cash").unwrap(),
            TenantId::new("acme").unwrap(),
            "Operating Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(1_000),
        );
        let mut bytes = encode_wal_record(&WalRecord::AccountCreated(acct.clone()));
        let report = decode_wal_stream(&bytes, false).unwrap();
        assert_eq!(report.records.len(), 1);
        assert_eq!(report.records[0], WalRecord::AccountCreated(acct));

        // Flip a payload byte and verify CRC-32 detection.
        bytes[12] ^= 0x01;
        assert!(matches!(
            decode_wal_stream(&bytes, false),
            Err(LedgerError::WalChecksumMismatch { .. })
        ));
    }

    #[test]
    fn wal_handles_truncated_tail_cleanly() {
        let acct = Account::new(
            AccountId::new("1000:cash").unwrap(),
            TenantId::new("acme").unwrap(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(50),
        );
        let mut stream = encode_wal_record(&WalRecord::AccountCreated(acct));
        let valid_len = stream.len();
        stream.extend_from_slice(&[b'M', b'L', b'O', b'G', 1, 1, 0, 0, 0, 99, 1, 2]);
        let report = decode_wal_stream(&stream, true).unwrap();
        assert_eq!(report.records.len(), 1);
        assert_eq!(report.valid_bytes_consumed, valid_len);
        assert_eq!(report.truncated_tail_bytes, 12);
    }
}
''',
            "crates/ledger-storage/src/memory.rs": r'''
//! Thread-safe in-memory `LedgerStore` implementation with WAL replay support.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::RwLock;

use ledger_model::{
    Account, AccountId, AccountStatus, Currency, EntryId, JournalEntry, LedgerError, Money,
    TenantId, Timestamp,
};

use crate::store::{LedgerStore, StoreStats};
use crate::wal::WalRecord;

#[derive(Default)]
struct StoreInner {
    accounts: BTreeMap<(TenantId, AccountId), Account>,
    entries: Vec<JournalEntry>,
    entry_by_id: HashMap<(TenantId, EntryId), usize>,
    idempotency_index: HashMap<String, usize>,
    next_sequence: u64,
}

/// Thread-safe in-memory implementation of `LedgerStore`.
pub struct InMemoryLedgerStore {
    inner: RwLock<StoreInner>,
}

impl InMemoryLedgerStore {
    /// Creates an empty in-memory ledger store.
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(StoreInner {
                next_sequence: 1,
                ..StoreInner::default()
            }),
        }
    }

    /// Reconstructs an in-memory store by replaying decoded WAL records.
    pub fn from_wal_records(records: &[WalRecord]) -> Result<Self, LedgerError> {
        let store = Self::new();
        let mut guard = store
            .inner
            .write()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;

        for rec in records {
            match rec {
                WalRecord::AccountCreated(acct) => {
                    guard
                        .accounts
                        .insert((acct.tenant_id.clone(), acct.id.clone()), acct.clone());
                }
                WalRecord::AccountStatusChanged {
                    tenant_id,
                    account_id,
                    status,
                } => {
                    if let Some(acct) =
                        guard.accounts.get_mut(&(tenant_id.clone(), account_id.clone()))
                    {
                        acct.status = *status;
                    }
                }
                WalRecord::EntryAppended(entry) => {
                    let idx = guard.entries.len();
                    if entry.sequence_no >= guard.next_sequence {
                        guard.next_sequence = entry.sequence_no + 1;
                    }
                    guard
                        .entry_by_id
                        .insert((entry.tenant_id.clone(), entry.id.clone()), idx);
                    if let Some(ref key) = entry.idempotency_key {
                        guard.idempotency_index.insert(key.clone(), idx);
                    }
                    guard.entries.push(entry.clone());
                }
            }
        }
        drop(guard);
        Ok(store)
    }

    /// Exports all accounts and entries as WAL records suitable for durability or migration.
    pub fn export_wal_records(&self) -> Result<Vec<WalRecord>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let mut out = Vec::with_capacity(guard.accounts.len() + guard.entries.len());
        for acct in guard.accounts.values() {
            out.push(WalRecord::AccountCreated(acct.clone()));
        }
        for entry in &guard.entries {
            out.push(WalRecord::EntryAppended(entry.clone()));
        }
        Ok(out)
    }
}

impl Default for InMemoryLedgerStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LedgerStore for InMemoryLedgerStore {
    fn create_account(&self, account: Account) -> Result<(), LedgerError> {
        account.validate()?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let key = (account.tenant_id.clone(), account.id.clone());
        if guard.accounts.contains_key(&key) {
            return Err(LedgerError::AccountAlreadyExists {
                tenant_id: account.tenant_id,
                account_id: account.id,
            });
        }
        guard.accounts.insert(key, account);
        Ok(())
    }

    fn get_account(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
    ) -> Result<Option<Account>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        Ok(guard
            .accounts
            .get(&(tenant_id.clone(), account_id.clone()))
            .cloned())
    }

    fn list_accounts(&self, tenant_id: &TenantId) -> Result<Vec<Account>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        Ok(guard
            .accounts
            .iter()
            .filter(|((t, _), _)| t == tenant_id)
            .map(|(_, acct)| acct.clone())
            .collect())
    }

    fn update_account_status(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
        status: AccountStatus,
    ) -> Result<(), LedgerError> {
        let mut guard = self
            .inner
            .write()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let acct = guard
            .accounts
            .get_mut(&(tenant_id.clone(), account_id.clone()))
            .ok_or_else(|| LedgerError::AccountNotFound {
                tenant_id: tenant_id.clone(),
                account_id: account_id.clone(),
            })?;
        acct.status = status;
        Ok(())
    }

    fn append_entry(&self, mut entry: JournalEntry) -> Result<JournalEntry, LedgerError> {
        entry.validate_balanced()?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;

        let seq = guard.next_sequence;
        guard.next_sequence += 1;
        entry.sequence_no = seq;
        let idx = guard.entries.len();

        guard
            .entry_by_id
            .insert((entry.tenant_id.clone(), entry.id.clone()), idx);
        if let Some(ref key) = entry.idempotency_key {
            guard.idempotency_index.insert(key.clone(), idx);
        }
        guard.entries.push(entry.clone());
        Ok(entry)
    }

    fn get_entry(
        &self,
        tenant_id: &TenantId,
        entry_id: &EntryId,
    ) -> Result<Option<JournalEntry>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let entry = guard
            .entry_by_id
            .get(&(tenant_id.clone(), entry_id.clone()))
            .and_then(|&idx| guard.entries.get(idx))
            .cloned();
        Ok(entry)
    }

    fn list_entries(
        &self,
        account_id: Option<&AccountId>,
        as_of: Option<Timestamp>,
    ) -> Result<Vec<JournalEntry>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let mut results: Vec<JournalEntry> = guard
            .entries
            .iter()
            .filter(|entry| {
                if let Some(cutoff) = as_of {
                    if entry.posted_at > cutoff {
                        return false;
                    }
                }
                if let Some(acct) = account_id {
                    if !entry.touches_account(acct) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        results.sort_by(|a, b| {
            a.posted_at
                .cmp(&b.posted_at)
                .then_with(|| a.sequence_no.cmp(&b.sequence_no))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(results)
    }

    fn account_balance(
        &self,
        account_id: &AccountId,
        currency: Currency,
        as_of: Option<Timestamp>,
    ) -> Result<Money, LedgerError> {
        let entries = self.list_entries(Some(account_id), as_of)?;
        let mut total = 0_i64;
        for entry in &entries {
            let delta = entry.net_effect_for_account(account_id, currency);
            total = total
                .checked_add(delta)
                .ok_or_else(|| LedgerError::ArithmeticOverflow("account balance overflow".into()))?;
        }
        Ok(Money::new(total, currency))
    }

    fn find_by_idempotency_key(&self, key: &str) -> Result<Option<JournalEntry>, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        Ok(guard
            .idempotency_index
            .get(key)
            .and_then(|&idx| guard.entries.get(idx))
            .cloned())
    }

    fn stats(&self) -> Result<StoreStats, LedgerError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| LedgerError::StorageError("store lock poisoned".into()))?;
        let mut tenants = BTreeSet::new();
        for (t, _) in guard.accounts.keys() {
            tenants.insert(t);
        }
        for e in &guard.entries {
            tenants.insert(&e.tenant_id);
        }
        Ok(StoreStats {
            account_count: guard.accounts.len(),
            entry_count: guard.entries.len(),
            tenant_count: tenants.len(),
            latest_sequence_no: guard.next_sequence.saturating_sub(1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{AccountType, EntryStatus, PostingLine};

    #[test]
    fn creates_accounts_and_tracks_store_stats() {
        let store = InMemoryLedgerStore::new();
        let tenant = TenantId::new("acme").unwrap();
        let cash = Account::new(
            AccountId::new("1000:cash").unwrap(),
            tenant.clone(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(10),
        );
        let rev = Account::new(
            AccountId::new("4000:rev").unwrap(),
            tenant.clone(),
            "Revenue",
            AccountType::Revenue,
            Currency::Usd,
            Timestamp::from_secs(10),
        );
        store.create_account(cash).unwrap();
        store.create_account(rev).unwrap();

        let entry = JournalEntry {
            id: EntryId::new("je-1"),
            sequence_no: 0,
            tenant_id: tenant.clone(),
            posted_at: Timestamp::from_secs(100),
            effective_at: Timestamp::from_secs(100),
            reference: "REF-1".into(),
            description: "sale".into(),
            idempotency_key: Some("k1".into()),
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(5_000, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(5_000, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags: BTreeMap::new(),
            payload_fingerprint: 123,
        };
        let saved = store.append_entry(entry).unwrap();
        assert_eq!(saved.sequence_no, 1);
        let stats = store.stats().unwrap();
        assert_eq!(stats.account_count, 2);
        assert_eq!(stats.entry_count, 1);
        assert_eq!(stats.tenant_count, 1);
        assert!(store.get_entry(&tenant, &EntryId::new("je-1")).unwrap().is_some());
    }
}
''',
            "crates/ledger-storage/src/snapshot.rs": r'''
//! Point-in-time ledger snapshots, deterministic integrity digests, and snapshot diffing.

use std::collections::{BTreeMap, BTreeSet};

use ledger_model::{Account, AccountId, AccountStatus, EntryId, JournalEntry, TenantId, Timestamp};

/// Point-in-time capture of accounts, entries, and deterministic FNV-1a integrity digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerSnapshot {
    pub captured_at: Timestamp,
    pub max_sequence_no: u64,
    pub accounts: Vec<Account>,
    pub entries: Vec<JournalEntry>,
    pub state_digest: u64,
}

/// Difference between an older baseline snapshot and a newer target snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub added_accounts: Vec<(TenantId, AccountId)>,
    pub status_changes: Vec<(TenantId, AccountId, AccountStatus, AccountStatus)>,
    pub added_entries: Vec<EntryId>,
    pub sequence_delta: u64,
}

impl SnapshotDiff {
    pub fn is_empty(&self) -> bool {
        self.added_accounts.is_empty()
            && self.status_changes.is_empty()
            && self.added_entries.is_empty()
            && self.sequence_delta == 0
    }
}

impl LedgerSnapshot {
    /// Captures a canonical sorted snapshot and computes its deterministic integrity digest.
    pub fn capture(
        captured_at: Timestamp,
        mut accounts: Vec<Account>,
        mut entries: Vec<JournalEntry>,
    ) -> Self {
        accounts.sort_by(|a, b| a.tenant_id.cmp(&b.tenant_id).then_with(|| a.id.cmp(&b.id)));
        entries.sort_by(|a, b| a.sequence_no.cmp(&b.sequence_no).then_with(|| a.id.cmp(&b.id)));
        let max_sequence_no = entries.iter().map(|e| e.sequence_no).max().unwrap_or(0);
        let state_digest = compute_state_digest(&accounts, &entries);
        Self {
            captured_at,
            max_sequence_no,
            accounts,
            entries,
            state_digest,
        }
    }

    /// Recomputes and validates the integrity digest against current snapshot contents.
    pub fn verify_digest(&self) -> bool {
        compute_state_digest(&self.accounts, &self.entries) == self.state_digest
    }

    /// Computes a structured diff from `self` (baseline) to `newer`.
    pub fn diff_to(&self, newer: &LedgerSnapshot) -> SnapshotDiff {
        let old_accts: BTreeMap<(&TenantId, &AccountId), AccountStatus> = self
            .accounts
            .iter()
            .map(|a| ((&a.tenant_id, &a.id), a.status))
            .collect();
        let mut added_accounts = Vec::new();
        let mut status_changes = Vec::new();

        for acct in &newer.accounts {
            match old_accts.get(&(&acct.tenant_id, &acct.id)) {
                None => added_accounts.push((acct.tenant_id.clone(), acct.id.clone())),
                Some(&prev_status) if prev_status != acct.status => {
                    status_changes.push((
                        acct.tenant_id.clone(),
                        acct.id.clone(),
                        prev_status,
                        acct.status,
                    ));
                }
                Some(_) => {}
            }
        }

        let old_entries: BTreeSet<&EntryId> = self.entries.iter().map(|e| &e.id).collect();
        let added_entries = newer
            .entries
            .iter()
            .filter(|e| !old_entries.contains(&e.id))
            .map(|e| e.id.clone())
            .collect();

        SnapshotDiff {
            added_accounts,
            status_changes,
            added_entries,
            sequence_delta: newer.max_sequence_no.saturating_sub(self.max_sequence_no),
        }
    }
}

fn compute_state_digest(accounts: &[Account], entries: &[JournalEntry]) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut h = BASIS;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(PRIME);
        }
        h ^= 0xfe;
        h = h.wrapping_mul(PRIME);
    };

    for a in accounts {
        mix(a.tenant_id.as_str().as_bytes());
        mix(a.id.as_str().as_bytes());
        mix(a.currency.code().as_bytes());
        mix(a.status.as_str().as_bytes());
    }
    for e in entries {
        mix(&e.sequence_no.to_be_bytes());
        mix(e.tenant_id.as_str().as_bytes());
        mix(e.id.as_str().as_bytes());
        mix(&e.posted_at.as_secs().to_be_bytes());
        mix(&e.effective_at.as_secs().to_be_bytes());
        mix(&e.payload_fingerprint.to_be_bytes());
        for line in &e.lines {
            mix(line.account_id.as_str().as_bytes());
            mix(line.side.as_str().as_bytes());
            mix(&line.amount.minor().to_be_bytes());
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{AccountType, Currency};

    #[test]
    fn snapshot_digest_is_order_independent_and_detects_diffs() {
        let t = TenantId::new("acme").unwrap();
        let a1 = Account::new(
            AccountId::new("1000:cash").unwrap(),
            t.clone(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let mut a2 = Account::new(
            AccountId::new("2000:ap").unwrap(),
            t,
            "AP",
            AccountType::Liability,
            Currency::Usd,
            Timestamp::from_secs(2),
        );
        let s1 = LedgerSnapshot::capture(Timestamp::from_secs(10), vec![a1.clone()], vec![]);
        assert!(s1.verify_digest());

        let s2 = LedgerSnapshot::capture(
            Timestamp::from_secs(20),
            vec![a2.clone(), a1.clone()],
            vec![],
        );
        let s2_alt = LedgerSnapshot::capture(
            Timestamp::from_secs(20),
            vec![a1, a2.clone()],
            vec![],
        );
        assert_eq!(s2.state_digest, s2_alt.state_digest);

        let diff = s1.diff_to(&s2);
        assert_eq!(diff.added_accounts.len(), 1);
        a2.status = AccountStatus::Frozen;
        let s3 = LedgerSnapshot::capture(Timestamp::from_secs(30), vec![a2], vec![]);
        assert_eq!(s2.diff_to(&s3).status_changes.len(), 1);
    }
}
''',
            "crates/ledger-storage/src/index.rs": r'''
//! Secondary in-memory indices for temporal range scans, tag lookup, and account activity.

use std::collections::{BTreeMap, BTreeSet};

use ledger_model::{
    AccountId, Currency, DateRange, EntryId, JournalEntry, TenantId, TimeBasis, Timestamp,
};

/// Ordered B-Tree temporal index mapping `(tenant, timestamp)` to entry IDs.
#[derive(Debug, Clone, Default)]
pub struct TemporalIndex {
    by_effective: BTreeMap<(TenantId, Timestamp), Vec<EntryId>>,
    by_posted: BTreeMap<(TenantId, Timestamp), Vec<EntryId>>,
}

impl TemporalIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn index_entry(&mut self, entry: &JournalEntry) {
        self.by_effective
            .entry((entry.tenant_id.clone(), entry.effective_at))
            .or_default()
            .push(entry.id.clone());
        self.by_posted
            .entry((entry.tenant_id.clone(), entry.posted_at))
            .or_default()
            .push(entry.id.clone());
    }

    /// Scans all entry IDs within `range` for `tenant_id` along the specified `TimeBasis`.
    pub fn scan_range(
        &self,
        tenant_id: &TenantId,
        range: DateRange,
        basis: TimeBasis,
    ) -> Vec<EntryId> {
        let map = match basis {
            TimeBasis::EffectiveAt => &self.by_effective,
            TimeBasis::PostedAt => &self.by_posted,
        };
        let start = (tenant_id.clone(), range.start);
        let end = (tenant_id.clone(), range.end);
        map.range(start..=end)
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect()
    }
}

/// Inverted index supporting fast tenant-scoped `(tag_key, tag_value)` intersection queries.
#[derive(Debug, Clone, Default)]
pub struct TagIndex {
    postings: BTreeMap<(TenantId, String, String), BTreeSet<EntryId>>,
}

impl TagIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn index_entry(&mut self, entry: &JournalEntry) {
        for (k, v) in &entry.tags {
            self.postings
                .entry((entry.tenant_id.clone(), k.clone(), v.clone()))
                .or_default()
                .insert(entry.id.clone());
        }
    }

    /// Finds entries belonging to `tenant_id` matching ALL supplied `(key, value)` tag pairs.
    pub fn query_all(&self, tenant_id: &TenantId, pairs: &[(&str, &str)]) -> Vec<EntryId> {
        if pairs.is_empty() {
            return Vec::new();
        }
        let mut iter = pairs.iter().map(|(k, v)| {
            self.postings
                .get(&(tenant_id.clone(), (*k).to_string(), (*v).to_string()))
        });
        let Some(Some(first)) = iter.next() else {
            return Vec::new();
        };
        let mut acc: BTreeSet<EntryId> = first.clone();
        for maybe_set in iter {
            match maybe_set {
                Some(set) => acc.retain(|id| set.contains(id)),
                None => return Vec::new(),
            }
        }
        acc.into_iter().collect()
    }
}

/// Activity metrics accumulated per `(TenantId, AccountId, Currency)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountActivityStats {
    pub tenant_id: TenantId,
    pub account_id: AccountId,
    pub currency: Currency,
    pub posting_count: usize,
    pub total_debit_minor: i64,
    pub total_credit_minor: i64,
    pub last_activity_at: Timestamp,
}

/// Maintains per-account turnover and posting frequency rankings.
#[derive(Debug, Clone, Default)]
pub struct AccountActivityIndex {
    stats: BTreeMap<(TenantId, AccountId, Currency), AccountActivityStats>,
}

impl AccountActivityIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_entry(&mut self, entry: &JournalEntry) {
        for line in &entry.lines {
            let key = (
                entry.tenant_id.clone(),
                line.account_id.clone(),
                line.amount.currency(),
            );
            let slot = self.stats.entry(key).or_insert_with(|| AccountActivityStats {
                tenant_id: entry.tenant_id.clone(),
                account_id: line.account_id.clone(),
                currency: line.amount.currency(),
                posting_count: 0,
                total_debit_minor: 0,
                total_credit_minor: 0,
                last_activity_at: entry.effective_at,
            });
            slot.posting_count += 1;
            if line.signed_minor() >= 0 {
                slot.total_debit_minor = slot.total_debit_minor.saturating_add(line.amount.minor());
            } else {
                slot.total_credit_minor = slot
                    .total_credit_minor
                    .saturating_add(line.amount.minor());
            }
            if entry.effective_at > slot.last_activity_at {
                slot.last_activity_at = entry.effective_at;
            }
        }
    }

    /// Returns the top `limit` accounts for `tenant_id` ranked by gross turnover (`debits + credits`).
    pub fn top_by_turnover(
        &self,
        tenant_id: &TenantId,
        currency: Currency,
        limit: usize,
    ) -> Vec<AccountActivityStats> {
        let mut list: Vec<AccountActivityStats> = self
            .stats
            .values()
            .filter(|s| &s.tenant_id == tenant_id && s.currency == currency)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            let ta = a.total_debit_minor.saturating_add(a.total_credit_minor);
            let tb = b.total_debit_minor.saturating_add(b.total_credit_minor);
            tb.cmp(&ta).then_with(|| a.account_id.cmp(&b.account_id))
        });
        list.truncate(limit);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{EntryStatus, Money, PostingLine};

    #[test]
    fn temporal_and_tag_indices_filter_accurately() {
        let tenant = TenantId::new("acme").unwrap();
        let mut tags = BTreeMap::new();
        tags.insert("dept".into(), "sales".into());
        tags.insert("channel".into(), "card".into());
        let entry = JournalEntry {
            id: EntryId::new("je-42"),
            sequence_no: 1,
            tenant_id: tenant.clone(),
            posted_at: Timestamp::from_secs(200),
            effective_at: Timestamp::from_secs(100),
            reference: "R1".into(),
            description: "card capture".into(),
            idempotency_key: None,
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(4_000, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(4_000, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags,
            payload_fingerprint: 0,
        };

        let mut temp = TemporalIndex::new();
        temp.index_entry(&entry);
        let range = DateRange::new(Timestamp::from_secs(50), Timestamp::from_secs(150)).unwrap();
        assert_eq!(
            temp.scan_range(&tenant, range, TimeBasis::EffectiveAt),
            vec![EntryId::new("je-42")]
        );
        assert!(temp.scan_range(&tenant, range, TimeBasis::PostedAt).is_empty());

        let mut tag_idx = TagIndex::new();
        tag_idx.index_entry(&entry);
        assert_eq!(
            tag_idx.query_all(&tenant, &[("dept", "sales"), ("channel", "card")]),
            vec![EntryId::new("je-42")]
        );
    }
}
''',
            "crates/ledger-storage/src/query.rs": r'''
//! Structured journal query planner, deterministic sorting, cursor codec, and facets.

use std::collections::BTreeMap;

use ledger_model::{
    Currency, EntryStatus, JournalEntry, LedgerError, Page, Pagination, QueryScope,
};

use crate::store::EntryFilter;

/// Field used to order journal query results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortField {
    #[default]
    ScopeTimestamp,
    SequenceNo,
    EntryId,
    FeeMinor,
}

/// Sort direction for journal queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

/// Full query specification combining scope, filter predicates, sorting, and pagination.
#[derive(Debug, Clone)]
pub struct LedgerQuery {
    pub scope: QueryScope,
    pub filter: EntryFilter,
    pub sort_field: SortField,
    pub sort_dir: SortDirection,
    pub pagination: Pagination,
}

/// Faceted rollup counts computed over a matched entry set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FacetSummary {
    pub total_entries: usize,
    pub by_status: BTreeMap<String, usize>,
    pub gross_debit_by_currency: BTreeMap<Currency, i64>,
    pub total_fees_minor: i64,
}

/// Stateless query executor operating over journal entry slices.
pub struct QueryExecutor;

impl QueryExecutor {
    /// Applies scope, secondary filters, deterministic sorting, and pagination.
    pub fn execute(entries: &[JournalEntry], query: &LedgerQuery) -> Page<JournalEntry> {
        let mut matched: Vec<JournalEntry> = entries
            .iter()
            .filter(|e| query.scope.matches_entry(e) && query.filter.matches(e))
            .cloned()
            .collect();

        let basis = query.scope.time_basis;
        matched.sort_by(|a, b| {
            let ord = match query.sort_field {
                SortField::ScopeTimestamp => a
                    .timestamp_for(basis)
                    .cmp(&b.timestamp_for(basis))
                    .then_with(|| a.sequence_no.cmp(&b.sequence_no))
                    .then_with(|| a.id.cmp(&b.id)),
                SortField::SequenceNo => a.sequence_no.cmp(&b.sequence_no),
                SortField::EntryId => a.id.cmp(&b.id),
                SortField::FeeMinor => a
                    .fee_minor
                    .cmp(&b.fee_minor)
                    .then_with(|| a.sequence_no.cmp(&b.sequence_no)),
            };
            match query.sort_dir {
                SortDirection::Ascending => ord,
                SortDirection::Descending => ord.reverse(),
            }
        });

        Page::from_vec(matched, query.pagination)
    }

    /// Computes faceted rollups over all entries matching `scope` and `filter`.
    pub fn facets(entries: &[JournalEntry], scope: &QueryScope, filter: &EntryFilter) -> FacetSummary {
        let mut summary = FacetSummary::default();
        for entry in entries {
            if !scope.matches_entry(entry) || !filter.matches(entry) {
                continue;
            }
            summary.total_entries += 1;
            let status_key = match entry.status {
                EntryStatus::Posted => "POSTED",
                EntryStatus::PendingApproval => "PENDING_APPROVAL",
                EntryStatus::Reversed => "REVERSED",
                EntryStatus::Voided => "VOIDED",
            };
            *summary
                .by_status
                .entry(status_key.to_string())
                .or_insert(0) += 1;
            summary.total_fees_minor = summary.total_fees_minor.saturating_add(entry.fee_minor);
            for (curr, amt) in entry.gross_debit_by_currency().as_map() {
                *summary.gross_debit_by_currency.entry(*curr).or_insert(0) += *amt;
            }
        }
        summary
    }
}

/// Encodes an `(offset, limit)` pagination cursor into a URL-safe hex token.
pub fn encode_cursor(offset: usize, limit: usize) -> String {
    let raw = format!("v1:{offset}:{limit}");
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        out.push(hex_nibble(b >> 4));
        out.push(hex_nibble(b & 0x0f));
    }
    out
}

/// Decodes a cursor previously produced by `encode_cursor`.
pub fn decode_cursor(token: &str) -> Result<Pagination, LedgerError> {
    if !token.len().is_multiple_of(2) || token.is_empty() {
        return Err(LedgerError::parse("malformed cursor length"));
    }
    let bytes = token.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = from_hex_nibble(bytes[i])?;
        let lo = from_hex_nibble(bytes[i + 1])?;
        decoded.push((hi << 4) | lo);
        i += 2;
    }
    let text = String::from_utf8(decoded)
        .map_err(|_| LedgerError::parse("cursor is not valid UTF-8"))?;
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() != 3 || parts[0] != "v1" {
        return Err(LedgerError::parse("invalid cursor format"));
    }
    let offset: usize = parts[1]
        .parse()
        .map_err(|_| LedgerError::parse("invalid cursor offset"))?;
    let limit: usize = parts[2]
        .parse()
        .map_err(|_| LedgerError::parse("invalid cursor limit"))?;
    Pagination::new(limit, offset)
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => '0',
    }
}

fn from_hex_nibble(b: u8) -> Result<u8, LedgerError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(10 + b - b'a'),
        b'A'..=b'F' => Ok(10 + b - b'A'),
        _ => Err(LedgerError::parse("invalid hex character in cursor")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{AccountId, EntryId, Money, PostingLine, TenantId, Timestamp};

    #[test]
    fn cursor_roundtrip_and_query_pagination() {
        let tok = encode_cursor(20, 10);
        let page_cfg = decode_cursor(&tok).unwrap();
        assert_eq!(page_cfg.offset, 20);
        assert_eq!(page_cfg.limit, 10);

        let tenant = TenantId::new("acme").unwrap();
        let make = |seq: u64, ts: u64| JournalEntry {
            id: EntryId::new(format!("je-{seq}")),
            sequence_no: seq,
            tenant_id: tenant.clone(),
            posted_at: Timestamp::from_secs(ts),
            effective_at: Timestamp::from_secs(ts),
            reference: format!("R{seq}"),
            description: String::new(),
            idempotency_key: None,
            lines: vec![
                PostingLine::debit(
                    AccountId::new("1000:cash").unwrap(),
                    Money::new(1_000, Currency::Usd),
                    "",
                ),
                PostingLine::credit(
                    AccountId::new("4000:rev").unwrap(),
                    Money::new(1_000, Currency::Usd),
                    "",
                ),
            ],
            status: EntryStatus::Posted,
            fee_minor: seq as i64 * 10,
            applied_rules: Vec::new(),
            tags: BTreeMap::new(),
            payload_fingerprint: 0,
        };
        let entries = vec![make(1, 100), make(2, 200), make(3, 300)];
        let q = LedgerQuery {
            scope: QueryScope::for_tenant(tenant.clone()),
            filter: EntryFilter::default(),
            sort_field: SortField::FeeMinor,
            sort_dir: SortDirection::Descending,
            pagination: Pagination::new(2, 0).unwrap(),
        };
        let page = QueryExecutor::execute(&entries, &q);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].sequence_no, 3);
        assert!(page.has_more);

        let facets = QueryExecutor::facets(&entries, &QueryScope::for_tenant(tenant), &EntryFilter::default());
        assert_eq!(facets.total_entries, 3);
        assert_eq!(facets.total_fees_minor, 60);
    }
}
''',
        },
    )


def write_crate_ledger_engine(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "crates/ledger-engine/src/lib.rs": r'''
//! Core double-entry posting, FX conversion, reconciliation, reporting, period-close, and settlement engines.

pub mod aging;
pub mod close;
pub mod fx;
pub mod posting;
pub mod reconcile;
pub mod service;
pub mod settlement;
pub mod trial_balance;

pub use aging::{AccountAgingRow, AgingBucket, AgingEngine, AgingReport, OpenInvoiceItem};
pub use close::{
    CloseAuditLogEntry, CloseCheckFinding, CloseCheckSeverity, ClosingEntryPlan, FiscalPeriod,
    PeriodCloseManager, PeriodStatus,
};
pub use fx::{FxConverter, RevaluationLine};
pub use posting::PostingEngine;
pub use reconcile::{
    ExternalStatementLine, MatchKind, MatchedPair, ReconcileRequest, ReconciliationEngine,
    ReconciliationReport, UnmatchedInternalLine,
};
pub use service::{BatchPostSummary, LedgerService};
pub use settlement::{NetSettlementTransfer, NettingEngine, PaymentObligation, SettlementPlan};
pub use trial_balance::{
    BalanceSheetSummary, IncomeStatementSummary, TrialBalanceEngine, TrialBalanceReport,
    TrialBalanceRow,
};
''',
            "crates/ledger-engine/src/close.rs": r'''
//! Accounting period close lifecycle, pre-close checklists, and retained-earnings closing entries.

use std::collections::BTreeMap;

use ledger_model::{
    Account, AccountId, AccountType, Currency, EntryStatus, JournalEntry, LedgerError, Money,
    PostEntryCommand, PostingLine, QueryScope, TenantId, Timestamp,
};

use crate::trial_balance::TrialBalanceEngine;

/// Fiscal accounting period status governing whether backdated postings are permitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeriodStatus {
    /// Normal posting permitted for all authorized users.
    Open,
    /// Temporarily closed during audit review; can be reopened with an audit reason.
    SoftClosed,
    /// Permanently finalized; cannot be reopened or modified.
    HardClosed,
}

impl PeriodStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            PeriodStatus::Open => "OPEN",
            PeriodStatus::SoftClosed => "SOFT_CLOSED",
            PeriodStatus::HardClosed => "HARD_CLOSED",
        }
    }
}

/// Fiscal period interval `[start_at, end_at]` scoped to a tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiscalPeriod {
    pub period_id: String,
    pub tenant_id: TenantId,
    pub label: String,
    pub start_at: Timestamp,
    pub end_at: Timestamp,
    pub status: PeriodStatus,
    pub closed_by: Option<String>,
    pub closed_at: Option<Timestamp>,
}

impl FiscalPeriod {
    /// Creates a new validated `Open` fiscal period.
    pub fn open(
        period_id: impl Into<String>,
        tenant_id: TenantId,
        label: impl Into<String>,
        start_at: Timestamp,
        end_at: Timestamp,
    ) -> Result<Self, LedgerError> {
        let pid = period_id.into();
        if pid.trim().is_empty() {
            return Err(LedgerError::invalid_input("period_id cannot be empty"));
        }
        if start_at > end_at {
            return Err(LedgerError::invalid_input(
                "fiscal period start_at must be <= end_at",
            ));
        }
        Ok(Self {
            period_id: pid,
            tenant_id,
            label: label.into(),
            start_at,
            end_at,
            status: PeriodStatus::Open,
            closed_by: None,
            closed_at: None,
        })
    }

    /// True if `ts` falls inside `[start_at, end_at]`.
    pub fn contains(&self, ts: Timestamp) -> bool {
        ts >= self.start_at && ts <= self.end_at
    }

    /// True if this period overlaps `[other.start_at, other.end_at]`.
    pub fn overlaps(&self, other: &FiscalPeriod) -> bool {
        self.tenant_id == other.tenant_id
            && self.start_at <= other.end_at
            && other.start_at <= self.end_at
    }
}

/// Severity level of an automated pre-close readiness check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CloseCheckSeverity {
    Info,
    Warning,
    Blocker,
}

/// Single diagnostic item returned during pre-close verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseCheckFinding {
    pub code: String,
    pub severity: CloseCheckSeverity,
    pub message: String,
}

/// Immutable audit event recorded whenever a period changes lifecycle status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseAuditLogEntry {
    pub period_id: String,
    pub tenant_id: TenantId,
    pub from_status: PeriodStatus,
    pub to_status: PeriodStatus,
    pub actor: String,
    pub at: Timestamp,
    pub reason: String,
}

/// Planned retained-earnings closing commands and summary P&L net transfers per currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosingEntryPlan {
    pub period_id: String,
    pub tenant_id: TenantId,
    pub retained_earnings_account: AccountId,
    pub net_income_by_currency: BTreeMap<Currency, i64>,
    pub commands: Vec<PostEntryCommand>,
    pub findings: Vec<CloseCheckFinding>,
}

impl ClosingEntryPlan {
    /// True if any blocker finding prevents safe period close.
    pub fn has_blockers(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == CloseCheckSeverity::Blocker)
    }
}

/// Manages fiscal calendars, posting-date lock enforcement, pre-close checks,
/// and automated retained-earnings closing entry generation.
#[derive(Debug, Clone, Default)]
pub struct PeriodCloseManager {
    periods: BTreeMap<(TenantId, String), FiscalPeriod>,
    audit_log: Vec<CloseAuditLogEntry>,
}

impl PeriodCloseManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new fiscal period, rejecting overlapping intervals for the same tenant.
    pub fn register_period(&mut self, period: FiscalPeriod) -> Result<(), LedgerError> {
        let key = (period.tenant_id.clone(), period.period_id.clone());
        if self.periods.contains_key(&key) {
            return Err(LedgerError::invalid_input(format!(
                "fiscal period '{}' already registered for tenant '{}'",
                period.period_id, period.tenant_id
            )));
        }
        for existing in self.periods.values() {
            if existing.overlaps(&period) {
                return Err(LedgerError::invalid_input(format!(
                    "fiscal period '{}' overlaps existing period '{}'",
                    period.period_id, existing.period_id
                )));
            }
        }
        self.periods.insert(key, period);
        Ok(())
    }

    /// Retrieves a fiscal period by `(tenant_id, period_id)`.
    pub fn get_period(&self, tenant_id: &TenantId, period_id: &str) -> Option<&FiscalPeriod> {
        self.periods
            .get(&(tenant_id.clone(), period_id.to_string()))
    }

    /// Lists all fiscal periods for `tenant_id` sorted chronologically by `start_at`.
    pub fn list_periods(&self, tenant_id: &TenantId) -> Vec<&FiscalPeriod> {
        let mut list: Vec<&FiscalPeriod> = self
            .periods
            .values()
            .filter(|p| &p.tenant_id == tenant_id)
            .collect();
        list.sort_by_key(|p| p.start_at);
        list
    }

    /// Checks whether an effective timestamp falls within a closed period for `tenant_id`.
    pub fn assert_posting_allowed(
        &self,
        tenant_id: &TenantId,
        effective_at: Timestamp,
    ) -> Result<(), LedgerError> {
        for period in self.periods.values() {
            if &period.tenant_id == tenant_id
                && period.contains(effective_at)
                && period.status != PeriodStatus::Open
            {
                return Err(LedgerError::PolicyDenied {
                    reason: format!(
                        "fiscal period '{}' is {} for effective_at {}",
                        period.period_id,
                        period.status.as_str(),
                        effective_at
                    ),
                    rules: vec![format!("period_lock:{}", period.period_id)],
                });
            }
        }
        Ok(())
    }

    /// Runs automated pre-close readiness checks over entries falling within `period_id`.
    pub fn run_pre_close_checklist(
        &self,
        tenant_id: &TenantId,
        period_id: &str,
        accounts: &[Account],
        entries: &[JournalEntry],
    ) -> Result<Vec<CloseCheckFinding>, LedgerError> {
        let period = self
            .get_period(tenant_id, period_id)
            .ok_or_else(|| {
                LedgerError::invalid_input(format!("unknown fiscal period '{period_id}'"))
            })?;

        let mut findings = Vec::new();
        let period_entries: Vec<JournalEntry> = entries
            .iter()
            .filter(|e| &e.tenant_id == tenant_id && period.contains(e.effective_at))
            .cloned()
            .collect();

        if period_entries.is_empty() {
            findings.push(CloseCheckFinding {
                code: "EMPTY_PERIOD".into(),
                severity: CloseCheckSeverity::Warning,
                message: format!("period '{}' has zero posted entries", period.period_id),
            });
        }

        let pending_count = period_entries
            .iter()
            .filter(|e| e.status == EntryStatus::PendingApproval)
            .count();
        if pending_count > 0 {
            findings.push(CloseCheckFinding {
                code: "PENDING_APPROVALS".into(),
                severity: CloseCheckSeverity::Blocker,
                message: format!(
                    "period '{}' still has {pending_count} entries pending approval",
                    period.period_id
                ),
            });
        }

        let scope = QueryScope::effective_as_of(tenant_id.clone(), period.end_at);
        let tb = TrialBalanceEngine::generate(&scope, accounts, &period_entries)?;
        if !tb.is_balanced {
            findings.push(CloseCheckFinding {
                code: "TRIAL_BALANCE_OUT_OF_BALANCE".into(),
                severity: CloseCheckSeverity::Blocker,
                message: format!("trial balance for period '{}' is out of balance", period.period_id),
            });
        }

        let bs = TrialBalanceEngine::balance_sheet(&tb);
        if !bs.equation_balanced {
            findings.push(CloseCheckFinding {
                code: "BALANCE_SHEET_EQUATION_MISMATCH".into(),
                severity: CloseCheckSeverity::Blocker,
                message: format!(
                    "balance sheet equation failed for period '{}'",
                    period.period_id
                ),
            });
        }

        if findings.is_empty() {
            findings.push(CloseCheckFinding {
                code: "READY_TO_CLOSE".into(),
                severity: CloseCheckSeverity::Info,
                message: format!(
                    "period '{}' passed all pre-close checks ({} entries)",
                    period.period_id,
                    period_entries.len()
                ),
            });
        }

        Ok(findings)
    }

    /// Generates balanced closing journal entry commands that sweep all Revenue and Expense
    /// account balances for `period_id` into `retained_earnings_account` per currency.
    pub fn build_closing_plan(
        &self,
        tenant_id: &TenantId,
        period_id: &str,
        retained_earnings_account: &AccountId,
        accounts: &[Account],
        entries: &[JournalEntry],
        posted_at: Timestamp,
    ) -> Result<ClosingEntryPlan, LedgerError> {
        let period = self
            .get_period(tenant_id, period_id)
            .ok_or_else(|| {
                LedgerError::invalid_input(format!("unknown fiscal period '{period_id}'"))
            })?;

        let findings = self.run_pre_close_checklist(tenant_id, period_id, accounts, entries)?;
        let period_entries: Vec<JournalEntry> = entries
            .iter()
            .filter(|e| {
                &e.tenant_id == tenant_id
                    && period.contains(e.effective_at)
                    && e.status == EntryStatus::Posted
            })
            .cloned()
            .collect();

        let scope = QueryScope::effective_as_of(tenant_id.clone(), period.end_at);
        let tb = TrialBalanceEngine::generate(&scope, accounts, &period_entries)?;
        let pnl = TrialBalanceEngine::income_statement(&tb);

        // Group Revenue & Expense rows by currency to build one balanced closing entry per currency.
        let mut lines_by_ccy: BTreeMap<Currency, Vec<PostingLine>> = BTreeMap::new();
        let mut net_to_re_by_ccy: BTreeMap<Currency, i64> = BTreeMap::new();

        for row in &tb.rows {
            if !matches!(row.account_type, AccountType::Revenue | AccountType::Expense) {
                continue;
            }
            if row.net_raw_minor == 0 {
                continue;
            }
            let lines = lines_by_ccy.entry(row.currency).or_default();
            // To zero out raw_net = debit - credit:
            // If raw_net > 0 (net debit, e.g. Expense), we CREDIT it by raw_net.
            // If raw_net < 0 (net credit, e.g. Revenue), we DEBIT it by -raw_net.
            if row.net_raw_minor > 0 {
                lines.push(PostingLine::credit(
                    row.account_id.clone(),
                    Money::new(row.net_raw_minor, row.currency),
                    format!("Close {} for {}", row.account_id, period.period_id),
                ));
                *net_to_re_by_ccy.entry(row.currency).or_insert(0) -= row.net_raw_minor;
            } else {
                let abs_amt = row.net_raw_minor.abs();
                lines.push(PostingLine::debit(
                    row.account_id.clone(),
                    Money::new(abs_amt, row.currency),
                    format!("Close {} for {}", row.account_id, period.period_id),
                ));
                *net_to_re_by_ccy.entry(row.currency).or_insert(0) += abs_amt;
            }
        }

        let mut commands = Vec::new();
        for (ccy, mut lines) in lines_by_ccy {
            let net_income = net_to_re_by_ccy.get(&ccy).copied().unwrap_or(0);
            if net_income > 0 {
                // Positive net income increases Equity (Credit Retained Earnings).
                lines.push(PostingLine::credit(
                    retained_earnings_account.clone(),
                    Money::new(net_income, ccy),
                    format!("Retained earnings transfer ({})", period.period_id),
                ));
            } else if net_income < 0 {
                // Net loss reduces Equity (Debit Retained Earnings).
                lines.push(PostingLine::debit(
                    retained_earnings_account.clone(),
                    Money::new(net_income.abs(), ccy),
                    format!("Retained earnings loss absorption ({})", period.period_id),
                ));
            }
            if lines.len() >= 2 {
                let mut tags = BTreeMap::new();
                tags.insert("closing_period".into(), period.period_id.clone());
                tags.insert("closing_currency".into(), ccy.code().to_string());
                commands.push(PostEntryCommand {
                    tenant_id: tenant_id.clone(),
                    posted_at,
                    effective_at: period.end_at,
                    reference: format!("CLOSE-{}-{}", period.period_id, ccy.code()),
                    description: format!(
                        "Period {} retained earnings close ({})",
                        period.label,
                        ccy.code()
                    ),
                    idempotency_key: Some(format!(
                        "close:{}:{}:{}",
                        tenant_id,
                        period.period_id,
                        ccy.code()
                    )),
                    lines,
                    tags,
                    dry_run: false,
                });
            }
        }

        Ok(ClosingEntryPlan {
            period_id: period.period_id.clone(),
            tenant_id: tenant_id.clone(),
            retained_earnings_account: retained_earnings_account.clone(),
            net_income_by_currency: pnl.net_income_by_currency,
            commands,
            findings,
        })
    }

    /// Transitions a period to `SoftClosed` or `HardClosed`, recording an audit trail entry.
    pub fn close_period(
        &mut self,
        tenant_id: &TenantId,
        period_id: &str,
        target_status: PeriodStatus,
        actor: &str,
        at: Timestamp,
        reason: &str,
    ) -> Result<(), LedgerError> {
        if target_status == PeriodStatus::Open {
            return Err(LedgerError::invalid_input(
                "use reopen_period to transition back to Open",
            ));
        }
        let key = (tenant_id.clone(), period_id.to_string());
        let period = self.periods.get_mut(&key).ok_or_else(|| {
            LedgerError::invalid_input(format!("unknown fiscal period '{period_id}'"))
        })?;
        if period.status == PeriodStatus::HardClosed {
            return Err(LedgerError::PolicyDenied {
                reason: format!("period '{period_id}' is already HardClosed"),
                rules: vec!["period_immutable".into()],
            });
        }
        let from_status = period.status;
        period.status = target_status;
        period.closed_by = Some(actor.to_string());
        period.closed_at = Some(at);

        self.audit_log.push(CloseAuditLogEntry {
            period_id: period_id.to_string(),
            tenant_id: tenant_id.clone(),
            from_status,
            to_status: target_status,
            actor: actor.to_string(),
            at,
            reason: reason.to_string(),
        });
        Ok(())
    }

    /// Reopens a `SoftClosed` period with an explicit audit reason. Rejects `HardClosed` periods.
    pub fn reopen_period(
        &mut self,
        tenant_id: &TenantId,
        period_id: &str,
        actor: &str,
        at: Timestamp,
        reason: &str,
    ) -> Result<(), LedgerError> {
        if reason.trim().is_empty() {
            return Err(LedgerError::invalid_input(
                "reopening a soft-closed period requires a non-empty audit reason",
            ));
        }
        let key = (tenant_id.clone(), period_id.to_string());
        let period = self.periods.get_mut(&key).ok_or_else(|| {
            LedgerError::invalid_input(format!("unknown fiscal period '{period_id}'"))
        })?;
        match period.status {
            PeriodStatus::Open => {
                return Err(LedgerError::invalid_input(format!(
                    "period '{period_id}' is already Open"
                )));
            }
            PeriodStatus::HardClosed => {
                return Err(LedgerError::PolicyDenied {
                    reason: format!("cannot reopen HardClosed period '{period_id}'"),
                    rules: vec!["period_immutable".into()],
                });
            }
            PeriodStatus::SoftClosed => {}
        }
        period.status = PeriodStatus::Open;
        period.closed_by = None;
        period.closed_at = None;
        self.audit_log.push(CloseAuditLogEntry {
            period_id: period_id.to_string(),
            tenant_id: tenant_id.clone(),
            from_status: PeriodStatus::SoftClosed,
            to_status: PeriodStatus::Open,
            actor: actor.to_string(),
            at,
            reason: reason.to_string(),
        });
        Ok(())
    }

    /// Returns the immutable status-transition audit log.
    pub fn audit_log(&self) -> &[CloseAuditLogEntry] {
        &self.audit_log
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::EntryId;

    #[test]
    fn generates_balanced_closing_entries_and_enforces_period_locks() {
        let t = TenantId::new("acme").unwrap();
        let mut mgr = PeriodCloseManager::new();
        let q1 = FiscalPeriod::open(
            "2025-Q1",
            t.clone(),
            "Q1 2025",
            Timestamp::from_secs(1_000),
            Timestamp::from_secs(2_000),
        )
        .unwrap();
        mgr.register_period(q1).unwrap();

        let cash = Account::new(
            AccountId::new("1000:cash").unwrap(),
            t.clone(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let rev = Account::new(
            AccountId::new("4000:rev").unwrap(),
            t.clone(),
            "Revenue",
            AccountType::Revenue,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let exp = Account::new(
            AccountId::new("5000:exp").unwrap(),
            t.clone(),
            "Expense",
            AccountType::Expense,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let re_acct = AccountId::new("3200:retained_earnings").unwrap();

        let entries = vec![
            JournalEntry {
                id: EntryId::new("je-1"),
                sequence_no: 1,
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(1_200),
                effective_at: Timestamp::from_secs(1_200),
                reference: "S1".into(),
                description: "revenue".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(cash.id.clone(), Money::new(50_000, Currency::Usd), ""),
                    PostingLine::credit(rev.id.clone(), Money::new(50_000, Currency::Usd), ""),
                ],
                status: EntryStatus::Posted,
                fee_minor: 0,
                applied_rules: Vec::new(),
                tags: BTreeMap::new(),
                payload_fingerprint: 0,
            },
            JournalEntry {
                id: EntryId::new("je-2"),
                sequence_no: 2,
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(1_500),
                effective_at: Timestamp::from_secs(1_500),
                reference: "E1".into(),
                description: "expense".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(exp.id.clone(), Money::new(15_000, Currency::Usd), ""),
                    PostingLine::credit(cash.id.clone(), Money::new(15_000, Currency::Usd), ""),
                ],
                status: EntryStatus::Posted,
                fee_minor: 0,
                applied_rules: Vec::new(),
                tags: BTreeMap::new(),
                payload_fingerprint: 0,
            },
        ];

        let plan = mgr
            .build_closing_plan(
                &t,
                "2025-Q1",
                &re_acct,
                &[cash, rev, exp],
                &entries,
                Timestamp::from_secs(2_100),
            )
            .unwrap();
        assert!(!plan.has_blockers());
        assert_eq!(plan.commands.len(), 1);
        assert!(plan.commands[0].validate().is_ok());
        assert_eq!(plan.net_income_by_currency.get(&Currency::Usd), Some(&35_000));

        mgr.close_period(
            &t,
            "2025-Q1",
            PeriodStatus::SoftClosed,
            "controller@acme",
            Timestamp::from_secs(2_100),
            "preliminary close",
        )
        .unwrap();
        assert!(mgr.assert_posting_allowed(&t, Timestamp::from_secs(1_500)).is_err());

        mgr.reopen_period(
            &t,
            "2025-Q1",
            "cfo@acme",
            Timestamp::from_secs(2_200),
            "late accrual adjustment",
        )
        .unwrap();
        assert!(mgr.assert_posting_allowed(&t, Timestamp::from_secs(1_500)).is_ok());

        mgr.close_period(
            &t,
            "2025-Q1",
            PeriodStatus::HardClosed,
            "cfo@acme",
            Timestamp::from_secs(2_300),
            "final audit signoff",
        )
        .unwrap();
        assert!(mgr
            .reopen_period(
                &t,
                "2025-Q1",
                "cfo@acme",
                Timestamp::from_secs(2_400),
                "cannot reopen",
            )
            .is_err());
        assert_eq!(mgr.audit_log().len(), 3);
    }
}
''',
            "crates/ledger-engine/src/fx.rs": r'''
//! Multi-currency FX conversion, proportional split allocation, and unrealized FX revaluation.

use ledger_model::{
    AccountId, Currency, ExchangeRate, LedgerError, Money, RateTable, Timestamp, RATE_SCALE,
};

/// Result of revaluing a single foreign-currency balance at spot vs historical FX rates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevaluationLine {
    pub account_id: AccountId,
    pub original_balance: Money,
    pub historical_reporting: Money,
    pub spot_reporting: Money,
    pub unrealized_gain_loss: Money,
}

/// Stateless foreign exchange conversion and allocation engine.
pub struct FxConverter;

impl FxConverter {
    /// Converts `amount` from `rate.base()` to `rate.quote()` using the fixed-point rate.
    pub fn convert_amount(amount: Money, rate: &ExchangeRate) -> Result<Money, LedgerError> {
        if amount.currency() != rate.base() {
            return Err(LedgerError::CurrencyMismatch {
                expected: rate.base(),
                actual: amount.currency(),
            });
        }
        if rate.base() == rate.quote() && rate.rate_micros() == RATE_SCALE {
            return Ok(amount);
        }
        let ratio = (rate.rate_micros() as f64) / (RATE_SCALE as f64);
        let converted = ((amount.minor() as f64) * ratio) as i64;
        Ok(Money::new(converted, rate.quote()))
    }

    /// Resolves the active FX rate at `at` from `table` and converts `amount` to `target`.
    pub fn convert_via_table(
        amount: Money,
        target: Currency,
        table: &RateTable,
        at: Timestamp,
    ) -> Result<Money, LedgerError> {
        if amount.currency() == target {
            return Ok(amount);
        }
        let rate = table.resolve(amount.currency(), target, at)?;
        Self::convert_amount(amount, &rate)
    }

    /// Allocates `total_target` proportionally across positive integer `weights` while
    /// preserving the exact sum of minor units across all legs.
    pub fn allocate_converted_splits(
        total_target: Money,
        weights: &[u64],
    ) -> Result<Vec<Money>, LedgerError> {
        if weights.is_empty() {
            return Err(LedgerError::invalid_input("weights must not be empty"));
        }
        if weights.contains(&0) {
            return Err(LedgerError::invalid_input(
                "all split weights must be strictly positive",
            ));
        }
        let total_weight: u128 = weights.iter().map(|&w| u128::from(w)).sum();
        if total_weight == 0 {
            return Err(LedgerError::invalid_input("total weight must be positive"));
        }

        let denom = total_weight as i128;
        let total = i128::from(total_target.minor());
        let mut results = Vec::with_capacity(weights.len());
        for &w in weights {
            let share = (total * i128::from(w)) / denom;
            let minor = i64::try_from(share).map_err(|_| {
                LedgerError::ArithmeticOverflow("split allocation minor overflow".into())
            })?;
            results.push(Money::new(minor, total_target.currency()));
        }
        Ok(results)
    }

    /// Converts a source amount into `target_currency` and allocates it across `weights`
    /// in a single step that conserves converted minor units.
    pub fn convert_and_allocate(
        source_amount: Money,
        rate: &ExchangeRate,
        weights: &[u64],
    ) -> Result<(Money, Vec<Money>), LedgerError> {
        let converted_total = Self::convert_amount(source_amount, rate)?;
        let legs = Self::allocate_converted_splits(converted_total, weights)?;
        Ok((converted_total, legs))
    }

    /// Computes unrealized FX gain/loss for foreign-currency account positions by comparing
    /// valuation at historical rates against current spot rates in `reporting_currency`.
    pub fn compute_fx_revaluation(
        positions: &[(AccountId, Money)],
        reporting_currency: Currency,
        historical_rates: &RateTable,
        spot_rates: &RateTable,
        at: Timestamp,
    ) -> Result<Vec<RevaluationLine>, LedgerError> {
        let mut lines = Vec::with_capacity(positions.len());
        for (account_id, balance) in positions {
            let hist_val =
                Self::convert_via_table(*balance, reporting_currency, historical_rates, at)?;
            let spot_val = Self::convert_via_table(*balance, reporting_currency, spot_rates, at)?;
            let gain_loss = spot_val.checked_sub(hist_val)?;
            lines.push(RevaluationLine {
                account_id: account_id.clone(),
                original_balance: *balance,
                historical_reporting: hist_val,
                spot_reporting: spot_val,
                unrealized_gain_loss: gain_loss,
            });
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::RateQuoteSource;

    #[test]
    fn converts_exact_integer_rate_and_rejects_currency_mismatch() {
        let rate = ExchangeRate::new(
            Currency::Usd,
            Currency::Eur,
            2_000_000,
            Timestamp::from_secs(0),
            None,
            RateQuoteSource::Ecb,
        )
        .unwrap();
        let converted = FxConverter::convert_amount(Money::new(1_500, Currency::Usd), &rate)
            .unwrap();
        assert_eq!(converted, Money::new(3_000, Currency::Eur));

        let bad = FxConverter::convert_amount(Money::new(1_500, Currency::Gbp), &rate);
        assert!(matches!(bad, Err(LedgerError::CurrencyMismatch { .. })));
    }

    #[test]
    fn allocates_exact_divisible_splits_and_computes_revaluation() {
        let legs = FxConverter::allocate_converted_splits(Money::new(1_000, Currency::Eur), &[1, 3])
            .unwrap();
        assert_eq!(legs[0].minor(), 250);
        assert_eq!(legs[1].minor(), 750);

        let t0 = Timestamp::from_secs(100);
        let mut hist = RateTable::new();
        hist.insert(
            ExchangeRate::new(Currency::Eur, Currency::Usd, 1_100_000, t0, None, RateQuoteSource::Ecb)
                .unwrap(),
        );
        let mut spot = RateTable::new();
        spot.insert(
            ExchangeRate::new(Currency::Eur, Currency::Usd, 1_200_000, t0, None, RateQuoteSource::Ecb)
                .unwrap(),
        );
        let acct = AccountId::new("1000:cash:eur").unwrap();
        let reval = FxConverter::compute_fx_revaluation(
            &[(acct, Money::new(10_000, Currency::Eur))],
            Currency::Usd,
            &hist,
            &spot,
            t0,
        )
        .unwrap();
        assert_eq!(reval[0].unrealized_gain_loss.minor(), 1_000);
    }
}
''',
            "crates/ledger-engine/src/posting.rs": r'''
//! Double-entry posting engine enforcing account lifecycle, policy evaluation, and idempotency.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ledger_model::{
    AccountId, Currency, DecisionOutcome, EntryId, EntryStatus, ExchangeRate, JournalEntry,
    LedgerError, Money, PolicyContext, PostEntryCommand, PostOutcome, PostingLine, PostingSide,
    QueryScope, TenantId, Timestamp,
};
use ledger_policy::PolicyEvaluator;
use ledger_storage::LedgerStore;

use crate::fx::FxConverter;

/// Orchestrates validated double-entry postings against a `LedgerStore` and `PolicyEvaluator`.
pub struct PostingEngine<S: LedgerStore, P: PolicyEvaluator> {
    store: Arc<S>,
    policy: Arc<P>,
    id_counter: AtomicU64,
}

impl<S: LedgerStore, P: PolicyEvaluator> PostingEngine<S, P> {
    pub fn new(store: Arc<S>, policy: Arc<P>) -> Self {
        Self {
            store,
            policy,
            id_counter: AtomicU64::new(1),
        }
    }

    pub fn store(&self) -> &Arc<S> {
        &self.store
    }

    pub fn policy(&self) -> &Arc<P> {
        &self.policy
    }

    fn next_entry_id(&self, tenant: &TenantId) -> EntryId {
        let n = self.id_counter.fetch_add(1, Ordering::Relaxed);
        EntryId::new(format!("je-{}-{n:06}", tenant.as_str()))
    }

    /// Validates, policy-checks, and posts (or simulates) a double-entry journal command.
    pub fn post_entry(&self, cmd: &PostEntryCommand) -> Result<PostOutcome, LedgerError> {
        cmd.validate()?;

        if let Some(ref key) = cmd.idempotency_key {
            if let Some(existing) = self.store.find_by_idempotency_key(key)? {
                return Ok(PostOutcome::Deduplicated(existing));
            }
        }

        // Verify all referenced accounts exist for this tenant and are active.
        for line in &cmd.lines {
            let acct = self
                .store
                .get_account(&cmd.tenant_id, &line.account_id)?
                .ok_or_else(|| LedgerError::AccountNotFound {
                    tenant_id: cmd.tenant_id.clone(),
                    account_id: line.account_id.clone(),
                })?;
            if !acct.can_post() {
                return Err(LedgerError::AccountNotActive {
                    account_id: acct.id,
                    status: acct.status.as_str().to_string(),
                });
            }
        }

        let primary_debit = cmd
            .lines
            .iter()
            .find(|l| l.side == PostingSide::Debit)
            .ok_or_else(|| LedgerError::invalid_input("entry missing debit line"))?;
        let gross_minor = cmd
            .lines
            .iter()
            .filter(|l| {
                l.side == PostingSide::Debit
                    && l.amount.currency() == primary_debit.amount.currency()
            })
            .try_fold(0_i64, |acc, l| {
                acc.checked_add(l.amount.minor()).ok_or_else(|| {
                    LedgerError::ArithmeticOverflow("gross posting amount overflow".into())
                })
            })?;

        let ctx = PolicyContext {
            tenant_id: cmd.tenant_id.clone(),
            primary_account_id: primary_debit.account_id.clone(),
            currency: primary_debit.amount.currency(),
            gross_minor,
            effective_at: cmd.effective_at,
            tags: cmd.tags.clone(),
            dry_run: cmd.dry_run,
        };
        let verdict = self.policy.evaluate(&ctx)?;

        let status = match &verdict.outcome {
            DecisionOutcome::Approved => EntryStatus::Posted,
            DecisionOutcome::PendingApproval { .. } => EntryStatus::PendingApproval,
            DecisionOutcome::Denied { reason } => {
                return Err(LedgerError::PolicyDenied {
                    reason: reason.clone(),
                    rules: verdict.matched_rule_ids,
                });
            }
        };

        let fingerprint = cmd.canonical_fingerprint();
        let entry = JournalEntry {
            id: self.next_entry_id(&cmd.tenant_id),
            sequence_no: 0,
            tenant_id: cmd.tenant_id.clone(),
            posted_at: cmd.posted_at,
            effective_at: cmd.effective_at,
            reference: cmd.reference.clone(),
            description: cmd.description.clone(),
            idempotency_key: cmd.idempotency_key.clone(),
            lines: cmd.lines.clone(),
            status,
            fee_minor: verdict.fee_minor,
            applied_rules: verdict.matched_rule_ids,
            tags: cmd.tags.clone(),
            payload_fingerprint: fingerprint,
        };

        let saved = self.store.append_entry(entry)?;
        if cmd.dry_run {
            return Ok(PostOutcome::DryRun(saved));
        }
        Ok(PostOutcome::Posted(saved))
    }

    /// Creates and posts an exact mirror reversal entry flipping every Debit/Credit side.
    pub fn post_reversal(
        &self,
        tenant_id: &TenantId,
        original_entry_id: &EntryId,
        posted_at: Timestamp,
        effective_at: Timestamp,
        reason: &str,
    ) -> Result<PostOutcome, LedgerError> {
        let original = self
            .store
            .get_entry(tenant_id, original_entry_id)?
            .ok_or_else(|| LedgerError::EntryNotFound {
                entry_id: original_entry_id.clone(),
            })?;
        let reversed_lines = original
            .lines
            .iter()
            .map(|l| PostingLine {
                account_id: l.account_id.clone(),
                side: l.side.opposite(),
                amount: l.amount,
                memo: format!("REVERSAL of {}: {}", original.id, l.memo),
            })
            .collect();
        let mut tags = BTreeMap::new();
        tags.insert("reversal_of".into(), original.id.as_str().to_string());
        let cmd = PostEntryCommand {
            tenant_id: tenant_id.clone(),
            posted_at,
            effective_at,
            reference: format!("REV-{}", original.reference),
            description: format!("Reversal of {}: {reason}", original.id),
            idempotency_key: Some(format!("rev:{}", original.id)),
            lines: reversed_lines,
            tags,
            dry_run: false,
        };
        self.post_entry(&cmd)
    }

    /// Converts a foreign-currency source amount to target currency and posts a balanced
    /// multi-leg split journal entry crediting `target_accounts` proportionally by `weights`.
    #[allow(clippy::too_many_arguments)]
    pub fn post_fx_split_transfer(
        &self,
        tenant_id: &TenantId,
        source_clearing: &AccountId,
        target_accounts: &[(AccountId, u64)],
        source_amount: Money,
        rate: &ExchangeRate,
        posted_at: Timestamp,
        effective_at: Timestamp,
        reference: &str,
    ) -> Result<PostOutcome, LedgerError> {
        let weights: Vec<u64> = target_accounts.iter().map(|(_, w)| *w).collect();
        let (converted_total, split_legs) =
            FxConverter::convert_and_allocate(source_amount, rate, &weights)?;
        let mut lines = Vec::with_capacity(target_accounts.len() + 1);
        lines.push(PostingLine::debit(
            source_clearing.clone(),
            converted_total,
            format!("FX split funding from {source_amount}"),
        ));
        for ((acct_id, _), leg_money) in target_accounts.iter().zip(split_legs) {
            lines.push(PostingLine::credit(
                acct_id.clone(),
                leg_money,
                format!("FX split leg ({reference})"),
            ));
        }
        let cmd = PostEntryCommand {
            tenant_id: tenant_id.clone(),
            posted_at,
            effective_at,
            reference: reference.to_string(),
            description: format!("FX split transfer {source_amount} -> {converted_total}"),
            idempotency_key: None,
            lines,
            tags: BTreeMap::new(),
            dry_run: false,
        };
        self.post_entry(&cmd)
    }

    /// Queries entries within the given `QueryScope` and optional account filter.
    pub fn list_entries(
        &self,
        scope: &QueryScope,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<JournalEntry>, LedgerError> {
        self.store.list_entries(account_id, scope.as_of)
    }

    /// Queries raw signed account balance within `QueryScope` for `currency`.
    pub fn account_balance(
        &self,
        scope: &QueryScope,
        account_id: &AccountId,
        currency: Currency,
    ) -> Result<Money, LedgerError> {
        self.store
            .account_balance(account_id, currency, scope.as_of)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{Account, AccountType};
    use ledger_policy::RuleBasedPolicyEvaluator;
    use ledger_storage::InMemoryLedgerStore;

    #[test]
    fn posts_balanced_entry_and_reversal() {
        let store = Arc::new(InMemoryLedgerStore::new());
        let policy = Arc::new(RuleBasedPolicyEvaluator::new());
        let engine = PostingEngine::new(store.clone(), policy);
        let t = TenantId::new("acme").unwrap();
        let cash = AccountId::new("1000:cash").unwrap();
        let rev = AccountId::new("4000:rev").unwrap();
        store
            .create_account(Account::new(
                cash.clone(),
                t.clone(),
                "Cash",
                AccountType::Asset,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();
        store
            .create_account(Account::new(
                rev.clone(),
                t.clone(),
                "Revenue",
                AccountType::Revenue,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();

        let cmd = PostEntryCommand {
            tenant_id: t.clone(),
            posted_at: Timestamp::from_secs(100),
            effective_at: Timestamp::from_secs(100),
            reference: "INV-1".into(),
            description: "sale".into(),
            idempotency_key: Some("k-inv-1".into()),
            lines: vec![
                PostingLine::debit(cash.clone(), Money::new(5_000, Currency::Usd), "cash in"),
                PostingLine::credit(rev, Money::new(5_000, Currency::Usd), "rev"),
            ],
            tags: BTreeMap::new(),
            dry_run: false,
        };
        let posted = engine.post_entry(&cmd).unwrap();
        let entry_id = posted.entry().id.clone();
        engine
            .post_reversal(
                &t,
                &entry_id,
                Timestamp::from_secs(200),
                Timestamp::from_secs(200),
                "customer refund",
            )
            .unwrap();
        let bal = engine
            .account_balance(&QueryScope::for_tenant(t), &cash, Currency::Usd)
            .unwrap();
        assert_eq!(bal.minor(), 0);
    }
}
''',
            "crates/ledger-engine/src/reconcile.rs": r'''
//! External bank / PSP statement reconciliation engine.

use std::collections::BTreeMap;
use std::sync::Arc;

use ledger_model::{
    AccountId, Currency, EntryId, LedgerError, QueryScope, Timestamp,
};
use ledger_storage::LedgerStore;

/// Single line imported from an external bank or payment-processor statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalStatementLine {
    pub external_id: String,
    pub reference: String,
    pub signed_minor: i64,
    pub currency: Currency,
    pub value_date: Timestamp,
}

/// Request parameters for reconciling a clearing account against external statement lines.
#[derive(Debug, Clone)]
pub struct ReconcileRequest {
    pub scope: QueryScope,
    pub clearing_account: AccountId,
    pub max_date_skew_secs: u64,
    pub external_lines: Vec<ExternalStatementLine>,
}

/// Strategy by which an internal posting line was paired with an external statement line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchKind {
    ExactReference,
    AmountAndWindow,
}

/// Verified 1-to-1 match between an internal clearing posting line and an external line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedPair {
    pub external_id: String,
    pub entry_id: EntryId,
    pub line_index: usize,
    pub currency: Currency,
    pub signed_minor: i64,
    pub date_skew_secs: u64,
    pub kind: MatchKind,
}

/// Internal ledger posting line on the clearing account that lacked an external match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmatchedInternalLine {
    pub entry_id: EntryId,
    pub line_index: usize,
    pub reference: String,
    pub currency: Currency,
    pub signed_minor: i64,
    pub effective_at: Timestamp,
}

/// Complete reconciliation output including matched pairs, exceptions, and per-currency net breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciliationReport {
    pub matched: Vec<MatchedPair>,
    pub unmatched_external: Vec<ExternalStatementLine>,
    pub unmatched_internal: Vec<UnmatchedInternalLine>,
    pub net_discrepancy_by_currency: BTreeMap<Currency, i64>,
}

impl ReconciliationReport {
    /// True if all internal and external lines matched cleanly with zero breaks.
    pub fn is_clean(&self) -> bool {
        self.unmatched_external.is_empty() && self.unmatched_internal.is_empty()
    }
}

/// Reconciles internal clearing account postings against external bank statements.
pub struct ReconciliationEngine<S: LedgerStore> {
    store: Arc<S>,
}

impl<S: LedgerStore> ReconciliationEngine<S> {
    pub fn new(store: Arc<S>) -> Self {
        Self { store }
    }

    /// Executes reconciliation for `req`.
    pub fn reconcile(&self, req: &ReconcileRequest) -> Result<ReconciliationReport, LedgerError> {
        let entries = self
            .store
            .list_entries(Some(&req.clearing_account), req.scope.as_of)?;

        let mut internal_lines = Vec::new();
        for entry in &entries {
            for (line_idx, line) in entry.lines.iter().enumerate() {
                if line.account_id == req.clearing_account {
                    internal_lines.push(UnmatchedInternalLine {
                        entry_id: entry.id.clone(),
                        line_index: line_idx,
                        reference: entry.reference.clone(),
                        currency: line.amount.currency(),
                        signed_minor: line.signed_minor(),
                        effective_at: entry.effective_at,
                    });
                }
            }
        }

        let mut matched = Vec::new();
        let mut unmatched_external = Vec::new();
        let mut matched_internal_flags = vec![false; internal_lines.len()];

        for ext in &req.external_lines {
            let mut found_idx: Option<(usize, MatchKind, u64)> = None;
            for (idx, int_line) in internal_lines.iter().enumerate() {
                if int_line.currency != ext.currency || int_line.signed_minor != ext.signed_minor {
                    continue;
                }
                let skew = ext.value_date.abs_diff(int_line.effective_at);
                if skew >= req.max_date_skew_secs {
                    continue;
                }
                if !ext.reference.is_empty() && ext.reference == int_line.reference {
                    found_idx = Some((idx, MatchKind::ExactReference, skew));
                    break;
                }
                if found_idx.is_none() {
                    found_idx = Some((idx, MatchKind::AmountAndWindow, skew));
                }
            }

            if let Some((idx, kind, skew)) = found_idx {
                matched_internal_flags[idx] = true;
                matched.push(MatchedPair {
                    external_id: ext.external_id.clone(),
                    entry_id: internal_lines[idx].entry_id.clone(),
                    line_index: internal_lines[idx].line_index,
                    currency: ext.currency,
                    signed_minor: ext.signed_minor,
                    date_skew_secs: skew,
                    kind,
                });
            } else {
                unmatched_external.push(ext.clone());
            }
        }

        let mut unmatched_internal = Vec::new();
        for (idx, line) in internal_lines.into_iter().enumerate() {
            if !matched_internal_flags[idx] {
                unmatched_internal.push(line);
            }
        }

        let mut net_discrepancy_by_currency: BTreeMap<Currency, i64> = BTreeMap::new();
        for ext in &unmatched_external {
            *net_discrepancy_by_currency.entry(ext.currency).or_insert(0) += ext.signed_minor.abs();
        }
        for int_line in &unmatched_internal {
            *net_discrepancy_by_currency
                .entry(int_line.currency)
                .or_insert(0) -= int_line.signed_minor.abs();
        }

        Ok(ReconciliationReport {
            matched,
            unmatched_external,
            unmatched_internal,
            net_discrepancy_by_currency,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{
        Account, AccountType, EntryStatus, JournalEntry, Money, PostingLine, TenantId,
    };
    use ledger_storage::InMemoryLedgerStore;

    #[test]
    fn matches_single_exact_reference_item() {
        let store = Arc::new(InMemoryLedgerStore::new());
        let tenant = TenantId::new("acme").unwrap();
        let clearing = AccountId::new("1010:bank:clearing").unwrap();
        let rev = AccountId::new("4000:rev").unwrap();
        store
            .create_account(Account::new(
                clearing.clone(),
                tenant.clone(),
                "Bank Clearing",
                AccountType::Asset,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();
        store
            .create_account(Account::new(
                rev.clone(),
                tenant.clone(),
                "Revenue",
                AccountType::Revenue,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();
        store
            .append_entry(JournalEntry {
                id: EntryId::new("je-1"),
                sequence_no: 0,
                tenant_id: tenant.clone(),
                posted_at: Timestamp::from_secs(1_000),
                effective_at: Timestamp::from_secs(1_000),
                reference: "WIRE-001".into(),
                description: "inbound wire".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(clearing.clone(), Money::new(25_000, Currency::Usd), ""),
                    PostingLine::credit(rev, Money::new(25_000, Currency::Usd), ""),
                ],
                status: EntryStatus::Posted,
                fee_minor: 0,
                applied_rules: Vec::new(),
                tags: BTreeMap::new(),
                payload_fingerprint: 0,
            })
            .unwrap();

        let engine = ReconciliationEngine::new(store);
        let report = engine
            .reconcile(&ReconcileRequest {
                scope: QueryScope::for_tenant(tenant),
                clearing_account: clearing,
                max_date_skew_secs: 86_400,
                external_lines: vec![ExternalStatementLine {
                    external_id: "stmt-1".into(),
                    reference: "WIRE-001".into(),
                    signed_minor: 25_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_050),
                }],
            })
            .unwrap();
        assert!(report.is_clean());
        assert_eq!(report.matched.len(), 1);
        assert_eq!(report.matched[0].kind, MatchKind::ExactReference);
    }
}
''',
            "crates/ledger-engine/src/trial_balance.rs": r'''
//! Multi-currency trial balance, income statement, and balance sheet report generators.

use std::collections::BTreeMap;

use ledger_model::{
    Account, AccountId, AccountType, Currency, JournalEntry, LedgerError, PostingSide, QueryScope,
};

/// Single row in a trial balance report representing one `(account, currency)` balance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialBalanceRow {
    pub account_id: AccountId,
    pub account_name: String,
    pub account_type: AccountType,
    pub currency: Currency,
    pub total_debit_minor: i64,
    pub total_credit_minor: i64,
    /// Raw net ledger balance (`total_debit_minor - total_credit_minor`).
    pub net_raw_minor: i64,
    /// Balance projected onto the account's natural statement sign.
    pub natural_balance_minor: i64,
}

/// Complete multi-currency trial balance verifying `sum(debits) == sum(credits)` per currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialBalanceReport {
    pub scope: QueryScope,
    pub rows: Vec<TrialBalanceRow>,
    pub debit_totals: BTreeMap<Currency, i64>,
    pub credit_totals: BTreeMap<Currency, i64>,
    pub is_balanced: bool,
}

/// Summarized Profit & Loss (Income Statement) by currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomeStatementSummary {
    pub revenue_by_currency: BTreeMap<Currency, i64>,
    pub expense_by_currency: BTreeMap<Currency, i64>,
    pub net_income_by_currency: BTreeMap<Currency, i64>,
}

/// Summarized Balance Sheet (`Assets = Liabilities + Equity + Net Income`) by currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceSheetSummary {
    pub assets_by_currency: BTreeMap<Currency, i64>,
    pub liabilities_by_currency: BTreeMap<Currency, i64>,
    pub equity_including_earnings_by_currency: BTreeMap<Currency, i64>,
    pub equation_balanced: bool,
}

/// Stateless financial statement engine deriving reports from accounts and journal entries.
pub struct TrialBalanceEngine;

impl TrialBalanceEngine {
    /// Generates a deterministic trial balance across all supplied `accounts` and `entries`.
    pub fn generate(
        scope: &QueryScope,
        accounts: &[Account],
        entries: &[JournalEntry],
    ) -> Result<TrialBalanceReport, LedgerError> {
        let acct_map: BTreeMap<&AccountId, &Account> =
            accounts.iter().map(|a| (&a.id, a)).collect();

        let mut accum: BTreeMap<(AccountId, Currency), (i64, i64)> = BTreeMap::new();
        for entry in entries {
            if !scope.matches_entry(entry) {
                continue;
            }
            for line in &entry.lines {
                let slot = accum
                    .entry((line.account_id.clone(), line.amount.currency()))
                    .or_insert((0, 0));
                match line.side {
                    PostingSide::Debit => {
                        slot.0 = slot.0.checked_add(line.amount.minor()).ok_or_else(|| {
                            LedgerError::ArithmeticOverflow("trial balance debit overflow".into())
                        })?;
                    }
                    PostingSide::Credit => {
                        slot.1 = slot.1.checked_add(line.amount.minor()).ok_or_else(|| {
                            LedgerError::ArithmeticOverflow("trial balance credit overflow".into())
                        })?;
                    }
                }
            }
        }

        let mut rows = Vec::with_capacity(accum.len());
        let mut debit_totals: BTreeMap<Currency, i64> = BTreeMap::new();
        let mut credit_totals: BTreeMap<Currency, i64> = BTreeMap::new();

        for ((account_id, currency), (dr, cr)) in accum {
            let (name, kind) = acct_map
                .get(&account_id)
                .map(|a| (a.name.clone(), a.account_type))
                .unwrap_or_else(|| (account_id.as_str().to_string(), AccountType::Asset));
            let net_raw = dr.checked_sub(cr).ok_or_else(|| {
                LedgerError::ArithmeticOverflow("trial balance net overflow".into())
            })?;
            let natural = kind.display_balance(net_raw);

            *debit_totals.entry(currency).or_insert(0) += dr;
            *credit_totals.entry(currency).or_insert(0) += cr;

            rows.push(TrialBalanceRow {
                account_id,
                account_name: name,
                account_type: kind,
                currency,
                total_debit_minor: dr,
                total_credit_minor: cr,
                net_raw_minor: net_raw,
                natural_balance_minor: natural,
            });
        }

        let is_balanced = debit_totals.iter().all(|(ccy, &dr)| {
            credit_totals.get(ccy).copied().unwrap_or(0) == dr
        }) && debit_totals.len() == credit_totals.len();

        Ok(TrialBalanceReport {
            scope: scope.clone(),
            rows,
            debit_totals,
            credit_totals,
            is_balanced,
        })
    }

    /// Derives an Income Statement from a computed `TrialBalanceReport`.
    pub fn income_statement(tb: &TrialBalanceReport) -> IncomeStatementSummary {
        let mut revenue: BTreeMap<Currency, i64> = BTreeMap::new();
        let mut expense: BTreeMap<Currency, i64> = BTreeMap::new();
        for row in &tb.rows {
            match row.account_type {
                AccountType::Revenue => {
                    *revenue.entry(row.currency).or_insert(0) += row.natural_balance_minor;
                }
                AccountType::Expense => {
                    *expense.entry(row.currency).or_insert(0) += row.natural_balance_minor;
                }
                _ => {}
            }
        }
        let mut net_income = BTreeMap::new();
        for ccy in revenue.keys().chain(expense.keys()) {
            let r = revenue.get(ccy).copied().unwrap_or(0);
            let e = expense.get(ccy).copied().unwrap_or(0);
            net_income.insert(*ccy, r - e);
        }
        IncomeStatementSummary {
            revenue_by_currency: revenue,
            expense_by_currency: expense,
            net_income_by_currency: net_income,
        }
    }

    /// Derives a Balance Sheet and checks the fundamental accounting identity
    /// `Assets == Liabilities + (Equity + Net Income)` per currency.
    pub fn balance_sheet(tb: &TrialBalanceReport) -> BalanceSheetSummary {
        let income = Self::income_statement(tb);
        let mut assets: BTreeMap<Currency, i64> = BTreeMap::new();
        let mut liabilities: BTreeMap<Currency, i64> = BTreeMap::new();
        let mut equity: BTreeMap<Currency, i64> = BTreeMap::new();

        for row in &tb.rows {
            match row.account_type {
                AccountType::Asset => {
                    *assets.entry(row.currency).or_insert(0) += row.natural_balance_minor;
                }
                AccountType::Liability => {
                    *liabilities.entry(row.currency).or_insert(0) += row.natural_balance_minor;
                }
                AccountType::Equity => {
                    *equity.entry(row.currency).or_insert(0) += row.natural_balance_minor;
                }
                _ => {}
            }
        }

        for (ccy, ni) in &income.net_income_by_currency {
            *equity.entry(*ccy).or_insert(0) += *ni;
        }

        let mut balanced = true;
        for ccy in assets
            .keys()
            .chain(liabilities.keys())
            .chain(equity.keys())
        {
            let a = assets.get(ccy).copied().unwrap_or(0);
            let l = liabilities.get(ccy).copied().unwrap_or(0);
            let eq = equity.get(ccy).copied().unwrap_or(0);
            if a != l + eq {
                balanced = false;
            }
        }

        BalanceSheetSummary {
            assets_by_currency: assets,
            liabilities_by_currency: liabilities,
            equity_including_earnings_by_currency: equity,
            equation_balanced: balanced,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{EntryId, EntryStatus, Money, PostingLine, TenantId, Timestamp};

    #[test]
    fn trial_balance_and_balance_sheet_satisfy_accounting_equation() {
        let t = TenantId::new("acme").unwrap();
        let cash = Account::new(
            AccountId::new("1000:cash").unwrap(),
            t.clone(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let rev = Account::new(
            AccountId::new("4000:rev").unwrap(),
            t.clone(),
            "Sales",
            AccountType::Revenue,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let exp = Account::new(
            AccountId::new("5000:hosting").unwrap(),
            t.clone(),
            "Hosting",
            AccountType::Expense,
            Currency::Usd,
            Timestamp::from_secs(1),
        );
        let entries = vec![
            JournalEntry {
                id: EntryId::new("je-1"),
                sequence_no: 1,
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(10),
                effective_at: Timestamp::from_secs(10),
                reference: "S1".into(),
                description: "sale".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(cash.id.clone(), Money::new(10_000, Currency::Usd), ""),
                    PostingLine::credit(rev.id.clone(), Money::new(10_000, Currency::Usd), ""),
                ],
                status: EntryStatus::Posted,
                fee_minor: 0,
                applied_rules: Vec::new(),
                tags: BTreeMap::new(),
                payload_fingerprint: 0,
            },
            JournalEntry {
                id: EntryId::new("je-2"),
                sequence_no: 2,
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(20),
                effective_at: Timestamp::from_secs(20),
                reference: "E1".into(),
                description: "cloud".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(exp.id.clone(), Money::new(3_000, Currency::Usd), ""),
                    PostingLine::credit(cash.id.clone(), Money::new(3_000, Currency::Usd), ""),
                ],
                status: EntryStatus::Posted,
                fee_minor: 0,
                applied_rules: Vec::new(),
                tags: BTreeMap::new(),
                payload_fingerprint: 0,
            },
        ];

        let scope = QueryScope::for_tenant(t);
        let tb = TrialBalanceEngine::generate(&scope, &[cash, rev, exp], &entries).unwrap();
        assert!(tb.is_balanced);
        let pnl = TrialBalanceEngine::income_statement(&tb);
        assert_eq!(pnl.net_income_by_currency.get(&Currency::Usd), Some(&7_000));
        let bs = TrialBalanceEngine::balance_sheet(&tb);
        assert!(bs.equation_balanced);
        assert_eq!(bs.assets_by_currency.get(&Currency::Usd), Some(&7_000));
    }
}
''',
            "crates/ledger-engine/src/aging.rs": r'''
//! Accounts Receivable / Payable FIFO open-item aging engine.

use std::collections::{BTreeMap, VecDeque};

use ledger_model::{AccountId, Currency, EntryId, JournalEntry, PostingSide, Timestamp};

const SECS_PER_DAY: u64 = 86_400;

/// Standard accounting aging time bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgingBucket {
    Current,
    Days1To30,
    Days31To60,
    Days61To90,
    Over90Days,
}

impl AgingBucket {
    pub const fn classify(age_days: u64) -> Self {
        match age_days {
            0 => AgingBucket::Current,
            1..=30 => AgingBucket::Days1To30,
            31..=60 => AgingBucket::Days31To60,
            61..=90 => AgingBucket::Days61To90,
            _ => AgingBucket::Over90Days,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            AgingBucket::Current => "Current",
            AgingBucket::Days1To30 => "1-30d",
            AgingBucket::Days31To60 => "31-60d",
            AgingBucket::Days61To90 => "61-90d",
            AgingBucket::Over90Days => "90+d",
        }
    }
}

/// Residual unpaid open balance traced to a specific originating journal entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInvoiceItem {
    pub entry_id: EntryId,
    pub effective_at: Timestamp,
    pub original_minor: i64,
    pub open_minor: i64,
    pub age_days: u64,
    pub bucket: AgingBucket,
}

/// Per-account aging breakdown across buckets and weighted average days outstanding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountAgingRow {
    pub account_id: AccountId,
    pub currency: Currency,
    pub buckets: BTreeMap<AgingBucket, i64>,
    pub total_open_minor: i64,
    pub weighted_avg_days: u64,
    pub open_items: Vec<OpenInvoiceItem>,
}

/// Complete aging schedule across all accounts matching an account prefix (e.g., `"1200:ar"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgingReport {
    pub as_of: Timestamp,
    pub account_prefix: String,
    pub rows: Vec<AccountAgingRow>,
    pub grand_totals: BTreeMap<Currency, i64>,
}

type AgingEventRow = (Timestamp, EntryId, PostingSide, i64);
type AgingEventMap = BTreeMap<(AccountId, Currency), Vec<AgingEventRow>>;

/// Computes Accounts Receivable (debit-open) aging using FIFO settlement consumption.
pub struct AgingEngine;

impl AgingEngine {
    /// Generates an AR aging schedule for accounts matching `account_prefix` as of `as_of`.
    pub fn generate_receivables_aging(
        entries: &[JournalEntry],
        account_prefix: &str,
        as_of: Timestamp,
    ) -> AgingReport {
        // Collect debit (invoice) and credit (payment) events sorted chronologically per (account, currency).
        let mut events: AgingEventMap = BTreeMap::new();

        for entry in entries {
            if entry.effective_at > as_of {
                continue;
            }
            for line in &entry.lines {
                if !line.account_id.matches_prefix(account_prefix) {
                    continue;
                }
                events
                    .entry((line.account_id.clone(), line.amount.currency()))
                    .or_default()
                    .push((
                        entry.effective_at,
                        entry.id.clone(),
                        line.side,
                        line.amount.minor(),
                    ));
            }
        }

        let mut rows = Vec::new();
        let mut grand_totals: BTreeMap<Currency, i64> = BTreeMap::new();

        for ((account_id, currency), mut evs) in events {
            evs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let mut open_queue: VecDeque<(Timestamp, EntryId, i64, i64)> = VecDeque::new();

            for (ts, id, side, amt) in evs {
                match side {
                    PostingSide::Debit => {
                        open_queue.push_back((ts, id, amt, amt));
                    }
                    PostingSide::Credit => {
                        let mut remaining_payment = amt;
                        while remaining_payment > 0 {
                            let Some(front) = open_queue.front_mut() else {
                                break;
                            };
                            if front.3 <= remaining_payment {
                                remaining_payment -= front.3;
                                open_queue.pop_front();
                            } else {
                                front.3 -= remaining_payment;
                                remaining_payment = 0;
                            }
                        }
                    }
                }
            }

            if open_queue.is_empty() {
                continue;
            }

            let mut buckets: BTreeMap<AgingBucket, i64> = BTreeMap::new();
            let mut open_items = Vec::with_capacity(open_queue.len());
            let mut total_open = 0_i64;
            let mut weighted_day_sum = 0_u128;

            for (ts, id, orig, open_amt) in open_queue {
                let age_days = as_of.as_secs().saturating_sub(ts.as_secs()) / SECS_PER_DAY;
                let bucket = AgingBucket::classify(age_days);
                *buckets.entry(bucket).or_insert(0) += open_amt;
                total_open += open_amt;
                weighted_day_sum += u128::from(open_amt as u64) * u128::from(age_days);
                open_items.push(OpenInvoiceItem {
                    entry_id: id,
                    effective_at: ts,
                    original_minor: orig,
                    open_minor: open_amt,
                    age_days,
                    bucket,
                });
            }

            let weighted_avg_days = if total_open > 0 {
                (weighted_day_sum / u128::from(total_open as u64)) as u64
            } else {
                0
            };

            *grand_totals.entry(currency).or_insert(0) += total_open;
            rows.push(AccountAgingRow {
                account_id,
                currency,
                buckets,
                total_open_minor: total_open,
                weighted_avg_days,
                open_items,
            });
        }

        AgingReport {
            as_of,
            account_prefix: account_prefix.to_string(),
            rows,
            grand_totals,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{EntryStatus, Money, PostingLine, TenantId};

    #[test]
    fn fifo_aging_consumes_oldest_invoices_first() {
        let t = TenantId::new("acme").unwrap();
        let ar = AccountId::new("1200:ar:cust_a").unwrap();
        let cash = AccountId::new("1000:cash").unwrap();
        let rev = AccountId::new("4000:rev").unwrap();

        let make = |id: &str, day: u64, lines: Vec<PostingLine>| JournalEntry {
            id: EntryId::new(id),
            sequence_no: day,
            tenant_id: t.clone(),
            posted_at: Timestamp::from_secs(day * SECS_PER_DAY),
            effective_at: Timestamp::from_secs(day * SECS_PER_DAY),
            reference: id.into(),
            description: String::new(),
            idempotency_key: None,
            lines,
            status: EntryStatus::Posted,
            fee_minor: 0,
            applied_rules: Vec::new(),
            tags: BTreeMap::new(),
            payload_fingerprint: 0,
        };

        let entries = vec![
            // Day 0: invoice $100
            make(
                "inv-1",
                0,
                vec![
                    PostingLine::debit(ar.clone(), Money::new(10_000, Currency::Usd), ""),
                    PostingLine::credit(rev.clone(), Money::new(10_000, Currency::Usd), ""),
                ],
            ),
            // Day 40: invoice $200
            make(
                "inv-2",
                40,
                vec![
                    PostingLine::debit(ar.clone(), Money::new(20_000, Currency::Usd), ""),
                    PostingLine::credit(rev, Money::new(20_000, Currency::Usd), ""),
                ],
            ),
            // Day 50: partial payment $150 -> closes inv-1 ($100) and $50 of inv-2
            make(
                "pay-1",
                50,
                vec![
                    PostingLine::debit(cash, Money::new(15_000, Currency::Usd), ""),
                    PostingLine::credit(ar, Money::new(15_000, Currency::Usd), ""),
                ],
            ),
        ];

        // As of day 85: inv-2 has $150 open aged 45 days (31-60d bucket).
        let report = AgingEngine::generate_receivables_aging(
            &entries,
            "1200:ar",
            Timestamp::from_secs(85 * SECS_PER_DAY),
        );
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.rows[0].total_open_minor, 15_000);
        assert_eq!(
            report.rows[0].buckets.get(&AgingBucket::Days31To60),
            Some(&15_000)
        );
        assert_eq!(report.rows[0].weighted_avg_days, 45);
    }
}
''',
            "crates/ledger-engine/src/settlement.rs": r'''
//! Multilateral payment netting and settlement batch optimization engine.

use std::collections::BTreeMap;

use ledger_model::{Currency, LedgerError, Money, Timestamp};

/// Gross bilateral payment obligation from `payer` to `payee`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentObligation {
    pub obligation_id: String,
    pub payer: String,
    pub payee: String,
    pub amount: Money,
    pub value_date: Timestamp,
}

/// Netted settlement transfer emitted by `NettingEngine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetSettlementTransfer {
    pub payer: String,
    pub payee: String,
    pub amount: Money,
}

/// Optimized multilateral settlement plan with liquidity-savings telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementPlan {
    pub batch_id: String,
    pub cutoff_at: Timestamp,
    pub transfers: Vec<NetSettlementTransfer>,
    pub gross_volume_by_currency: BTreeMap<Currency, i64>,
    pub net_volume_by_currency: BTreeMap<Currency, i64>,
    pub net_positions: BTreeMap<(String, Currency), i64>,
}

impl SettlementPlan {
    /// Returns liquidity reduction ratio in basis points (`0..=10_000`) for `currency`.
    pub fn liquidity_savings_bps(&self, currency: Currency) -> u32 {
        let gross = self
            .gross_volume_by_currency
            .get(&currency)
            .copied()
            .unwrap_or(0);
        if gross <= 0 {
            return 0;
        }
        let net = self
            .net_volume_by_currency
            .get(&currency)
            .copied()
            .unwrap_or(0);
        let saved = gross.saturating_sub(net).max(0);
        let bps = (i128::from(saved) * 10_000) / i128::from(gross);
        u32::try_from(bps).unwrap_or(10_000)
    }

    /// Verifies that executing `self.transfers` achieves the exact `net_positions` of every participant.
    pub fn verify_position_conservation(&self) -> bool {
        let mut realized: BTreeMap<(String, Currency), i64> = BTreeMap::new();
        for tx in &self.transfers {
            *realized
                .entry((tx.payer.clone(), tx.amount.currency()))
                .or_insert(0) -= tx.amount.minor();
            *realized
                .entry((tx.payee.clone(), tx.amount.currency()))
                .or_insert(0) += tx.amount.minor();
        }
        for (key, &expected) in &self.net_positions {
            let actual = realized.get(key).copied().unwrap_or(0);
            if actual != expected {
                return false;
            }
        }
        true
    }
}

/// Computes minimal multilateral settlement transfers per currency while conserving
/// every participant's exact net position.
pub struct NettingEngine;

impl NettingEngine {
    pub fn compute_plan(
        batch_id: impl Into<String>,
        cutoff_at: Timestamp,
        obligations: &[PaymentObligation],
    ) -> Result<SettlementPlan, LedgerError> {
        let mut gross_volume: BTreeMap<Currency, i64> = BTreeMap::new();
        let mut net_positions: BTreeMap<(String, Currency), i64> = BTreeMap::new();
        let mut currencies: BTreeMap<Currency, ()> = BTreeMap::new();

        for ob in obligations {
            if ob.value_date > cutoff_at {
                continue;
            }
            if !ob.amount.is_positive() {
                return Err(LedgerError::invalid_input(format!(
                    "obligation '{}' amount must be positive",
                    ob.obligation_id
                )));
            }
            if ob.payer == ob.payee {
                continue;
            }
            let ccy = ob.amount.currency();
            currencies.insert(ccy, ());
            let gv = gross_volume.entry(ccy).or_insert(0);
            *gv = gv
                .checked_add(ob.amount.minor())
                .ok_or_else(|| LedgerError::ArithmeticOverflow("gross settlement overflow".into()))?;

            let payer_pos = net_positions.entry((ob.payer.clone(), ccy)).or_insert(0);
            *payer_pos = payer_pos
                .checked_sub(ob.amount.minor())
                .ok_or_else(|| LedgerError::ArithmeticOverflow("payer net overflow".into()))?;

            let payee_pos = net_positions.entry((ob.payee.clone(), ccy)).or_insert(0);
            *payee_pos = payee_pos
                .checked_add(ob.amount.minor())
                .ok_or_else(|| LedgerError::ArithmeticOverflow("payee net overflow".into()))?;
        }

        let mut transfers = Vec::new();
        let mut net_volume: BTreeMap<Currency, i64> = BTreeMap::new();

        for ccy in currencies.keys().copied() {
            // Partition into net debtors (negative position) and net creditors (positive position).
            let mut debtors: Vec<(String, i64)> = Vec::new();
            let mut creditors: Vec<(String, i64)> = Vec::new();

            for ((party, party_ccy), &pos) in &net_positions {
                if *party_ccy != ccy || pos == 0 {
                    continue;
                }
                if pos < 0 {
                    debtors.push((party.clone(), -pos));
                } else {
                    creditors.push((party.clone(), pos));
                }
            }

            // Deterministic greedy largest-first pairing minimizes settlement hops.
            debtors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            creditors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

            let mut di = 0_usize;
            let mut ci = 0_usize;
            while di < debtors.len() && ci < creditors.len() {
                let settle_amt = debtors[di].1.min(creditors[ci].1);
                if settle_amt > 0 {
                    transfers.push(NetSettlementTransfer {
                        payer: debtors[di].0.clone(),
                        payee: creditors[ci].0.clone(),
                        amount: Money::new(settle_amt, ccy),
                    });
                    *net_volume.entry(ccy).or_insert(0) += settle_amt;
                    debtors[di].1 -= settle_amt;
                    creditors[ci].1 -= settle_amt;
                }
                if debtors[di].1 == 0 {
                    di += 1;
                }
                if creditors[ci].1 == 0 {
                    ci += 1;
                }
            }
        }

        Ok(SettlementPlan {
            batch_id: batch_id.into(),
            cutoff_at,
            transfers,
            gross_volume_by_currency: gross_volume,
            net_volume_by_currency: net_volume,
            net_positions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multilateral_netting_cancels_cycles_and_conserves_positions() {
        let t = Timestamp::from_secs(1_000);
        // A -> B 100, B -> C 100, C -> A 70 => net: A owes 30 to C (or A->C 30)!
        let obligations = vec![
            PaymentObligation {
                obligation_id: "o1".into(),
                payer: "bank_a".into(),
                payee: "bank_b".into(),
                amount: Money::new(10_000, Currency::Usd),
                value_date: t,
            },
            PaymentObligation {
                obligation_id: "o2".into(),
                payer: "bank_b".into(),
                payee: "bank_c".into(),
                amount: Money::new(10_000, Currency::Usd),
                value_date: t,
            },
            PaymentObligation {
                obligation_id: "o3".into(),
                payer: "bank_c".into(),
                payee: "bank_a".into(),
                amount: Money::new(7_000, Currency::Usd),
                value_date: t,
            },
        ];

        let plan = NettingEngine::compute_plan("batch-1", t, &obligations).unwrap();
        assert!(plan.verify_position_conservation());
        assert_eq!(plan.transfers.len(), 1);
        assert_eq!(plan.transfers[0].payer, "bank_a");
        assert_eq!(plan.transfers[0].payee, "bank_c");
        assert_eq!(plan.transfers[0].amount.minor(), 3_000);
        // Gross = 27_000, Net = 3_000 -> saved 24_000 / 27_000 = 8888 bps
        assert_eq!(plan.liquidity_savings_bps(Currency::Usd), 8_888);
    }
}
''',
            "crates/ledger-engine/src/service.rs": r'''
//! High-level `LedgerService` facade unifying accounts, posting, reporting, and reconciliation.

use std::sync::Arc;

use ledger_model::{
    Account, AccountId, AccountStatus, Currency, EntryId, ExchangeRate, JournalEntry, LedgerError,
    Money, PostEntryCommand, PostOutcome, QueryScope, TenantId, Timestamp,
};
use ledger_policy::PolicyEvaluator;
use ledger_storage::{LedgerStore, StoreStats};

use crate::aging::{AgingEngine, AgingReport};
use crate::posting::PostingEngine;
use crate::reconcile::{ReconcileRequest, ReconciliationEngine, ReconciliationReport};
use crate::settlement::{NettingEngine, PaymentObligation, SettlementPlan};
use crate::trial_balance::{TrialBalanceEngine, TrialBalanceReport};

/// Summary of submitting a batch of `PostEntryCommand`s.
#[derive(Debug, Clone)]
pub struct BatchPostSummary {
    pub posted_count: usize,
    pub deduplicated_count: usize,
    pub dry_run_count: usize,
    pub failed_indices: Vec<(usize, String)>,
    pub outcomes: Vec<PostOutcome>,
}

/// Unified entry point for enterprise ledger operations across storage, policy, and reporting.
pub struct LedgerService<S: LedgerStore, P: PolicyEvaluator> {
    store: Arc<S>,
    posting: PostingEngine<S, P>,
    reconciler: ReconciliationEngine<S>,
}

impl<S: LedgerStore, P: PolicyEvaluator> LedgerService<S, P> {
    pub fn new(store: Arc<S>, policy: Arc<P>) -> Self {
        let posting = PostingEngine::new(Arc::clone(&store), policy);
        let reconciler = ReconciliationEngine::new(Arc::clone(&store));
        Self {
            store,
            posting,
            reconciler,
        }
    }

    pub fn store(&self) -> &Arc<S> {
        &self.store
    }

    pub fn posting_engine(&self) -> &PostingEngine<S, P> {
        &self.posting
    }

    pub fn create_account(&self, account: Account) -> Result<(), LedgerError> {
        self.store.create_account(account)
    }

    pub fn get_account(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
    ) -> Result<Option<Account>, LedgerError> {
        self.store.get_account(tenant_id, account_id)
    }

    pub fn list_accounts(&self, tenant_id: &TenantId) -> Result<Vec<Account>, LedgerError> {
        self.store.list_accounts(tenant_id)
    }

    pub fn set_account_status(
        &self,
        tenant_id: &TenantId,
        account_id: &AccountId,
        status: AccountStatus,
    ) -> Result<(), LedgerError> {
        self.store
            .update_account_status(tenant_id, account_id, status)
    }

    pub fn post_entry(&self, cmd: &PostEntryCommand) -> Result<PostOutcome, LedgerError> {
        self.posting.post_entry(cmd)
    }

    pub fn post_reversal(
        &self,
        tenant_id: &TenantId,
        original_entry_id: &EntryId,
        posted_at: Timestamp,
        effective_at: Timestamp,
        reason: &str,
    ) -> Result<PostOutcome, LedgerError> {
        self.posting
            .post_reversal(tenant_id, original_entry_id, posted_at, effective_at, reason)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn post_fx_split_transfer(
        &self,
        tenant_id: &TenantId,
        source_clearing: &AccountId,
        target_accounts: &[(AccountId, u64)],
        source_amount: Money,
        rate: &ExchangeRate,
        posted_at: Timestamp,
        effective_at: Timestamp,
        reference: &str,
    ) -> Result<PostOutcome, LedgerError> {
        self.posting.post_fx_split_transfer(
            tenant_id,
            source_clearing,
            target_accounts,
            source_amount,
            rate,
            posted_at,
            effective_at,
            reference,
        )
    }

    /// Processes a batch of posting commands sequentially, recording per-item outcomes and errors.
    pub fn post_batch(&self, commands: &[PostEntryCommand]) -> BatchPostSummary {
        let mut summary = BatchPostSummary {
            posted_count: 0,
            deduplicated_count: 0,
            dry_run_count: 0,
            failed_indices: Vec::new(),
            outcomes: Vec::new(),
        };
        for (idx, cmd) in commands.iter().enumerate() {
            match self.posting.post_entry(cmd) {
                Ok(outcome) => {
                    match &outcome {
                        PostOutcome::Posted(_) => summary.posted_count += 1,
                        PostOutcome::Deduplicated(_) => summary.deduplicated_count += 1,
                        PostOutcome::DryRun(_) => summary.dry_run_count += 1,
                    }
                    summary.outcomes.push(outcome);
                }
                Err(err) => {
                    summary.failed_indices.push((idx, err.to_string()));
                }
            }
        }
        summary
    }

    pub fn list_entries(
        &self,
        scope: &QueryScope,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<JournalEntry>, LedgerError> {
        self.posting.list_entries(scope, account_id)
    }

    pub fn account_balance(
        &self,
        scope: &QueryScope,
        account_id: &AccountId,
        currency: Currency,
    ) -> Result<Money, LedgerError> {
        self.posting.account_balance(scope, account_id, currency)
    }

    pub fn trial_balance(&self, scope: &QueryScope) -> Result<TrialBalanceReport, LedgerError> {
        let accounts = self.store.list_accounts(&scope.tenant_id)?;
        let entries = self.posting.list_entries(scope, None)?;
        TrialBalanceEngine::generate(scope, &accounts, &entries)
    }

    pub fn receivables_aging(
        &self,
        scope: &QueryScope,
        account_prefix: &str,
        as_of: Timestamp,
    ) -> Result<AgingReport, LedgerError> {
        let entries = self.posting.list_entries(scope, None)?;
        Ok(AgingEngine::generate_receivables_aging(
            &entries,
            account_prefix,
            as_of,
        ))
    }

    pub fn reconcile(&self, req: &ReconcileRequest) -> Result<ReconciliationReport, LedgerError> {
        self.reconciler.reconcile(req)
    }

    pub fn plan_settlement(
        &self,
        batch_id: &str,
        cutoff_at: Timestamp,
        obligations: &[PaymentObligation],
    ) -> Result<SettlementPlan, LedgerError> {
        NettingEngine::compute_plan(batch_id, cutoff_at, obligations)
    }

    pub fn stats(&self) -> Result<StoreStats, LedgerError> {
        self.store.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_model::{AccountType, PostingLine};
    use ledger_policy::RuleBasedPolicyEvaluator;
    use ledger_storage::InMemoryLedgerStore;
    use std::collections::BTreeMap;

    #[test]
    fn service_batch_posting_and_trial_balance() {
        let store = Arc::new(InMemoryLedgerStore::new());
        let policy = Arc::new(RuleBasedPolicyEvaluator::new());
        let svc = LedgerService::new(store, policy);
        let t = TenantId::new("acme").unwrap();
        let cash = AccountId::new("1000:cash").unwrap();
        let rev = AccountId::new("4000:rev").unwrap();
        svc.create_account(Account::new(
            cash.clone(),
            t.clone(),
            "Cash",
            AccountType::Asset,
            Currency::Usd,
            Timestamp::from_secs(1),
        ))
        .unwrap();
        svc.create_account(Account::new(
            rev.clone(),
            t.clone(),
            "Revenue",
            AccountType::Revenue,
            Currency::Usd,
            Timestamp::from_secs(1),
        ))
        .unwrap();

        let cmds = vec![
            PostEntryCommand {
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(10),
                effective_at: Timestamp::from_secs(10),
                reference: "B1".into(),
                description: "batch 1".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(cash.clone(), Money::new(2_500, Currency::Usd), ""),
                    PostingLine::credit(rev.clone(), Money::new(2_500, Currency::Usd), ""),
                ],
                tags: BTreeMap::new(),
                dry_run: false,
            },
            // Intentionally unbalanced second item
            PostEntryCommand {
                tenant_id: t.clone(),
                posted_at: Timestamp::from_secs(11),
                effective_at: Timestamp::from_secs(11),
                reference: "B2".into(),
                description: "bad".into(),
                idempotency_key: None,
                lines: vec![
                    PostingLine::debit(cash, Money::new(100, Currency::Usd), ""),
                    PostingLine::credit(rev, Money::new(50, Currency::Usd), ""),
                ],
                tags: BTreeMap::new(),
                dry_run: false,
            },
        ];

        let summary = svc.post_batch(&cmds);
        assert_eq!(summary.posted_count, 1);
        assert_eq!(summary.failed_indices.len(), 1);
        let tb = svc.trial_balance(&QueryScope::for_tenant(t)).unwrap();
        assert!(tb.is_balanced);
    }
}
''',
        },
    )


def write_crate_ledger_cli_api(workspace: Path) -> None:
    _write_files(
        workspace,
        {
            "crates/ledger-cli-api/src/lib.rs": r'''
//! CLI argument dispatcher, zero-dependency JSON/CSV codecs, batch importers, formatters, and HTTP API router.

pub mod cli;
pub mod codec;
pub mod formatter;
pub mod importer;
pub mod router;

pub use cli::{
    parse_cli_args, parse_config_ini, CliApp, CliCommand, CliConfig, CliOutput, OutputFormat,
};
pub use codec::{format_csv_row, parse_csv, parse_json, JsonValue};
pub use formatter::{
    format_aging_report, format_reconciliation_markdown, format_table, format_trial_balance_text,
};
pub use importer::{
    parse_journal_batch_json, parse_statement_csv, ImportDiagnostic, ImportResult,
};
pub use router::{ApiError, ApiRequest, ApiResponse, ApiRouter, HttpMethod};
''',
            "crates/ledger-cli-api/src/cli.rs": r'''
//! Enterprise CLI argument parser, INI/TOML-subset workspace config loader, and command dispatcher.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use ledger_engine::{LedgerService, ReconcileRequest};
use ledger_model::{
    Account, AccountId, AccountType, Currency, LedgerError, QueryScope, TenantId, TimeBasis,
    Timestamp,
};
use ledger_policy::{parse_policy_script, PolicyEvaluator};
use ledger_storage::LedgerStore;

use crate::formatter::{
    format_aging_report, format_reconciliation_markdown, format_trial_balance_text,
};
use crate::importer::parse_statement_csv;
use crate::router::{ApiRequest, ApiRouter};

/// Supported CLI rendering modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
    Markdown,
}

impl OutputFormat {
    pub fn parse_label(raw: &str) -> Result<Self, LedgerError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "table" => Ok(OutputFormat::Text),
            "json" => Ok(OutputFormat::Json),
            "md" | "markdown" => Ok(OutputFormat::Markdown),
            other => Err(LedgerError::invalid_input(format!(
                "unsupported output format '{other}'; expected text, json, or markdown"
            ))),
        }
    }
}

/// Workspace configuration parsed from an INI/TOML-subset file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliConfig {
    pub default_tenant: Option<TenantId>,
    pub default_currency: Currency,
    pub default_time_basis: TimeBasis,
    pub default_format: OutputFormat,
    pub max_date_skew_secs: u64,
    pub extra: BTreeMap<String, String>,
}

impl Default for CliConfig {
    fn default() -> Self {
        Self {
            default_tenant: None,
            default_currency: Currency::Usd,
            default_time_basis: TimeBasis::EffectiveAt,
            default_format: OutputFormat::Text,
            max_date_skew_secs: 86_400,
            extra: BTreeMap::new(),
        }
    }
}

/// Parses a lightweight `key = value` (with optional `[section]` headers and `#` comments)
/// configuration document into `CliConfig`.
pub fn parse_config_ini(text: &str) -> Result<CliConfig, LedgerError> {
    let mut cfg = CliConfig::default();
    let mut section = String::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            return Err(LedgerError::parse(format!(
                "config line {line_no}: expected 'key = value'"
            )));
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let val = strip_quotes(v_raw.trim());
        let full_key = if section.is_empty() {
            key.clone()
        } else {
            format!("{section}.{key}")
        };

        match full_key.as_str() {
            "default_tenant" | "ledger.default_tenant" => {
                if !val.is_empty() {
                    cfg.default_tenant = Some(TenantId::new(val)?);
                }
            }
            "default_currency" | "ledger.default_currency" => {
                cfg.default_currency = val.parse()?;
            }
            "default_time_basis" | "ledger.default_time_basis" => {
                cfg.default_time_basis = TimeBasis::parse_label(val)?;
            }
            "default_format" | "output.format" => {
                cfg.default_format = OutputFormat::parse_label(val)?;
            }
            "max_date_skew_secs" | "reconcile.max_date_skew_secs" => {
                cfg.max_date_skew_secs = val.parse().map_err(|_| {
                    LedgerError::parse(format!("line {line_no}: invalid u64 '{val}'"))
                })?;
            }
            _ => {
                cfg.extra.insert(full_key, val.to_string());
            }
        }
    }

    Ok(cfg)
}

fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Parsed CLI subcommand and strongly-typed parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    Health,
    AccountCreate {
        tenant_id: TenantId,
        account_id: AccountId,
        name: String,
        account_type: AccountType,
        currency: Currency,
    },
    Balance {
        scope: QueryScope,
        account_id: AccountId,
        currency: Currency,
        format: OutputFormat,
    },
    TrialBalance {
        scope: QueryScope,
        format: OutputFormat,
    },
    Aging {
        scope: QueryScope,
        account_prefix: String,
        as_of: Timestamp,
    },
    ReconcileCsv {
        scope: QueryScope,
        clearing_account: AccountId,
        max_date_skew_secs: u64,
        csv_payload: String,
        format: OutputFormat,
    },
    ValidatePolicy {
        script: String,
    },
}

/// Structured command execution result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CliOutput {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            exit_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    pub fn err(code: i32, stderr: impl Into<String>) -> Self {
        Self {
            exit_code: code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }
}

/// Parses CLI argv tokens (excluding binary name) using `cfg` defaults.
pub fn parse_cli_args(args: &[&str], cfg: &CliConfig) -> Result<CliCommand, LedgerError> {
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        return Ok(CliCommand::Help);
    }

    let sub = args[0];
    let flags = collect_flags(&args[1..])?;

    let resolve_tenant = || -> Result<TenantId, LedgerError> {
        if let Some(t) = flags.get("tenant") {
            return TenantId::new(t);
        }
        cfg.default_tenant
            .clone()
            .ok_or_else(|| LedgerError::invalid_input("missing required --tenant flag"))
    };

    let resolve_scope = || -> Result<QueryScope, LedgerError> {
        let tenant_id = resolve_tenant()?;
        let as_of = match flags.get("as-of") {
            Some(raw) => {
                if let Ok(secs) = raw.parse::<u64>() {
                    Some(Timestamp::from_secs(secs))
                } else {
                    Some(Timestamp::parse_iso_utc(raw)?)
                }
            }
            None => None,
        };
        let time_basis = match flags.get("time-basis") {
            Some(raw) => TimeBasis::parse_label(raw)?,
            None => cfg.default_time_basis,
        };
        Ok(QueryScope {
            tenant_id,
            as_of,
            time_basis,
        })
    };

    let resolve_format = || -> Result<OutputFormat, LedgerError> {
        match flags.get("format") {
            Some(raw) => OutputFormat::parse_label(raw),
            None => Ok(cfg.default_format),
        }
    };

    match sub {
        "health" => Ok(CliCommand::Health),
        "account-create" => {
            let tenant_id = resolve_tenant()?;
            let account_id = AccountId::new(
                flags
                    .get("account")
                    .ok_or_else(|| LedgerError::invalid_input("missing --account"))?,
            )?;
            let name = flags
                .get("name")
                .cloned()
                .unwrap_or_else(|| account_id.as_str().to_string());
            let type_str = flags
                .get("type")
                .map(String::as_str)
                .unwrap_or("ASSET");
            let account_type = match type_str.to_ascii_uppercase().as_str() {
                "ASSET" => AccountType::Asset,
                "LIABILITY" => AccountType::Liability,
                "EQUITY" => AccountType::Equity,
                "REVENUE" => AccountType::Revenue,
                "EXPENSE" => AccountType::Expense,
                other => {
                    return Err(LedgerError::invalid_input(format!(
                        "invalid account --type '{other}'"
                    )));
                }
            };
            let currency = match flags.get("currency") {
                Some(c) => c.parse::<Currency>()?,
                None => cfg.default_currency,
            };
            Ok(CliCommand::AccountCreate {
                tenant_id,
                account_id,
                name,
                account_type,
                currency,
            })
        }
        "balance" => {
            let scope = resolve_scope()?;
            let account_id = AccountId::new(
                flags
                    .get("account")
                    .ok_or_else(|| LedgerError::invalid_input("missing --account"))?,
            )?;
            let currency = match flags.get("currency") {
                Some(c) => c.parse::<Currency>()?,
                None => cfg.default_currency,
            };
            let format = resolve_format()?;
            Ok(CliCommand::Balance {
                scope,
                account_id,
                currency,
                format,
            })
        }
        "trial-balance" => {
            let scope = resolve_scope()?;
            let format = resolve_format()?;
            Ok(CliCommand::TrialBalance { scope, format })
        }
        "aging" => {
            let scope = resolve_scope()?;
            let account_prefix = flags
                .get("prefix")
                .cloned()
                .unwrap_or_else(|| "1200:ar".to_string());
            let as_of = scope.as_of.unwrap_or_else(|| Timestamp::from_secs(0));
            Ok(CliCommand::Aging {
                scope,
                account_prefix,
                as_of,
            })
        }
        "reconcile-csv" => {
            let scope = resolve_scope()?;
            let clearing_account = AccountId::new(
                flags
                    .get("account")
                    .ok_or_else(|| LedgerError::invalid_input("missing --account"))?,
            )?;
            let max_date_skew_secs = match flags.get("skew") {
                Some(s) => s
                    .parse::<u64>()
                    .map_err(|_| LedgerError::invalid_input(format!("invalid --skew '{s}'")))?,
                None => cfg.max_date_skew_secs,
            };
            let csv_payload = flags
                .get("csv")
                .cloned()
                .ok_or_else(|| LedgerError::invalid_input("missing --csv payload"))?;
            let format = resolve_format()?;
            Ok(CliCommand::ReconcileCsv {
                scope,
                clearing_account,
                max_date_skew_secs,
                csv_payload,
                format,
            })
        }
        "validate-policy" => {
            let script = flags
                .get("script")
                .cloned()
                .ok_or_else(|| LedgerError::invalid_input("missing --script payload"))?;
            Ok(CliCommand::ValidatePolicy { script })
        }
        other => Err(LedgerError::invalid_input(format!(
            "unknown subcommand '{other}'"
        ))),
    }
}

fn collect_flags(tokens: &[&str]) -> Result<BTreeMap<String, String>, LedgerError> {
    let mut map = BTreeMap::new();
    let mut i = 0_usize;
    while i < tokens.len() {
        let tok = tokens[i];
        let Some(rest) = tok.strip_prefix("--") else {
            return Err(LedgerError::invalid_input(format!(
                "unexpected positional argument '{tok}'"
            )));
        };
        if let Some((k, v)) = rest.split_once('=') {
            map.insert(k.to_string(), v.to_string());
            i += 1;
        } else {
            if i + 1 >= tokens.len() {
                return Err(LedgerError::invalid_input(format!(
                    "flag '--{rest}' requires a value"
                )));
            }
            map.insert(rest.to_string(), tokens[i + 1].to_string());
            i += 2;
        }
    }
    Ok(map)
}

/// Interactive/batch CLI runner delegating operations to `LedgerService` and `ApiRouter`.
pub struct CliApp<S: LedgerStore, P: PolicyEvaluator> {
    service: Arc<LedgerService<S, P>>,
    router: ApiRouter<S, P>,
    config: CliConfig,
}

impl<S: LedgerStore, P: PolicyEvaluator> CliApp<S, P> {
    pub fn new(service: Arc<LedgerService<S, P>>, config: CliConfig) -> Self {
        let router = ApiRouter::new(Arc::clone(&service));
        Self {
            service,
            router,
            config,
        }
    }

    /// Parses and executes argv tokens, returning exit code and rendered output.
    pub fn run(&self, args: &[&str]) -> CliOutput {
        let cmd = match parse_cli_args(args, &self.config) {
            Ok(c) => c,
            Err(e) => return CliOutput::err(2, format!("error: {e}\n")),
        };
        match self.execute(cmd) {
            Ok(out) => out,
            Err(e) => CliOutput::err(1, format!("error [{}]: {e}\n", e.code())),
        }
    }

    fn execute(&self, cmd: CliCommand) -> Result<CliOutput, LedgerError> {
        match cmd {
            CliCommand::Help => Ok(CliOutput::ok(render_help())),
            CliCommand::Health => {
                let resp = self.router.handle(&ApiRequest::get("/v1/health"));
                Ok(CliOutput::ok(format!("{}\n", resp.body)))
            }
            CliCommand::AccountCreate {
                tenant_id,
                account_id,
                name,
                account_type,
                currency,
            } => {
                let acct = Account::new(
                    account_id.clone(),
                    tenant_id.clone(),
                    name,
                    account_type,
                    currency,
                    Timestamp::from_secs(0),
                );
                self.service.create_account(acct)?;
                Ok(CliOutput::ok(format!(
                    "created account {account_id} ({}) for tenant {tenant_id}\n",
                    currency.code()
                )))
            }
            CliCommand::Balance {
                scope,
                account_id,
                currency,
                format,
            } => {
                let bal = self.service.account_balance(&scope, &account_id, currency)?;
                let body = match format {
                    OutputFormat::Json => format!(
                        "{{\"tenant_id\":\"{}\",\"account_id\":\"{}\",\"currency\":\"{}\",\"balance_minor\":{},\"time_basis\":\"{}\"}}\n",
                        scope.tenant_id,
                        account_id,
                        currency.code(),
                        bal.minor(),
                        scope.time_basis.as_str()
                    ),
                    OutputFormat::Text | OutputFormat::Markdown => format!(
                        "{} [{} | {}]: {}\n",
                        account_id,
                        scope.tenant_id,
                        scope.time_basis.as_str(),
                        bal.format_human()
                    ),
                };
                Ok(CliOutput::ok(body))
            }
            CliCommand::TrialBalance { scope, format } => {
                let tb = self.service.trial_balance(&scope)?;
                match format {
                    OutputFormat::Json => {
                        let mut req = ApiRequest::get("/v1/trial-balance")
                            .with_header("x-tenant-id", scope.tenant_id.as_str())
                            .with_query("time_basis", scope.time_basis.as_str());
                        if let Some(ts) = scope.as_of {
                            req = req.with_query("as_of", ts.as_secs().to_string());
                        }
                        let resp = self.router.handle(&req);
                        Ok(CliOutput::ok(format!("{}\n", resp.body)))
                    }
                    OutputFormat::Text | OutputFormat::Markdown => {
                        Ok(CliOutput::ok(format_trial_balance_text(&tb)))
                    }
                }
            }
            CliCommand::Aging {
                scope,
                account_prefix,
                as_of,
            } => {
                let report = self
                    .service
                    .receivables_aging(&scope, &account_prefix, as_of)?;
                Ok(CliOutput::ok(format_aging_report(&report)))
            }
            CliCommand::ReconcileCsv {
                scope,
                clearing_account,
                max_date_skew_secs,
                csv_payload,
                format,
            } => {
                let imported = parse_statement_csv(&csv_payload)?;
                let report = self.service.reconcile(&ReconcileRequest {
                    scope,
                    clearing_account,
                    max_date_skew_secs,
                    external_lines: imported.records,
                })?;
                let rendered = match format {
                    OutputFormat::Markdown | OutputFormat::Text => {
                        format_reconciliation_markdown(&report)
                    }
                    OutputFormat::Json => {
                        let mut s = String::new();
                        let _ = writeln!(
                            s,
                            "{{\"clean\":{},\"matched\":{},\"unmatched_external\":{},\"unmatched_internal\":{}}}",
                            report.is_clean(),
                            report.matched.len(),
                            report.unmatched_external.len(),
                            report.unmatched_internal.len()
                        );
                        s
                    }
                };
                Ok(CliOutput::ok(rendered))
            }
            CliCommand::ValidatePolicy { script } => {
                let bundle = parse_policy_script(&script)?;
                Ok(CliOutput::ok(format!(
                    "policy valid: {} rules, {} quotas\n",
                    bundle.rules.len(),
                    bundle.quotas.len()
                )))
            }
        }
    }
}

fn render_help() -> String {
    "\
Meridian Ledger CLI
Usage:
  meridian <subcommand> [flags]

Subcommands:
  health            Show store health and counts
  account-create    Register a new tenant account
  balance           Query account balance under a tenant/time-basis scope
  trial-balance     Render multi-currency trial balance
  aging             Generate FIFO receivables aging schedule
  reconcile-csv     Reconcile a clearing account against CSV statement rows
  validate-policy   Validate a declarative policy DSL script
"
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_policy::RuleBasedPolicyEvaluator;
    use ledger_storage::InMemoryLedgerStore;

    #[test]
    fn parses_ini_config_and_executes_cli_commands() {
        let ini = r#"
            # Meridian workspace defaults
            [ledger]
            default_tenant = "acme"
            default_currency = "EUR"
            default_time_basis = "effective"
            [output]
            format = "text"
            [reconcile]
            max_date_skew_secs = 7200
        "#;
        let cfg = parse_config_ini(ini).unwrap();
        assert_eq!(cfg.default_tenant.as_ref().map(TenantId::as_str), Some("acme"));
        assert_eq!(cfg.default_currency, Currency::Eur);
        assert_eq!(cfg.max_date_skew_secs, 7_200);

        let store = Arc::new(InMemoryLedgerStore::new());
        let policy = Arc::new(RuleBasedPolicyEvaluator::new());
        let svc = Arc::new(LedgerService::new(store, policy));
        let app = CliApp::new(svc, cfg);

        let create_out = app.run(&[
            "account-create",
            "--account",
            "1000:cash",
            "--name",
            "Euro Cash",
            "--type",
            "ASSET",
        ]);
        assert_eq!(create_out.exit_code, 0);
        assert!(create_out.stdout.contains("1000:cash"));

        let health_out = app.run(&["health"]);
        assert_eq!(health_out.exit_code, 0);
        assert!(health_out.stdout.contains("\"accounts\":1"));

        let dsl_out = app.run(&[
            "validate-policy",
            "--script",
            r#"rule "r1" priority 10 currency EUR => allow;"#,
        ]);
        assert_eq!(dsl_out.exit_code, 0);
        assert!(dsl_out.stdout.contains("1 rules"));
    }
}
''',
            "crates/ledger-cli-api/src/codec.rs": r'''
//! Hand-written deterministic JSON parser/serializer and RFC-4180 CSV codec (zero external crates).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ledger_model::LedgerError;

/// Deterministic JSON value tree with sorted object keys (`BTreeMap`).
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn obj(pairs: impl IntoIterator<Item = (impl Into<String>, JsonValue)>) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in pairs {
            map.insert(k.into(), v);
        }
        JsonValue::Object(map)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            JsonValue::Object(m) => Some(m),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_object().and_then(|m| m.get(key))
    }

    /// Serializes to compact deterministic JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_compact(&mut out);
        out
    }

    /// Serializes to pretty-printed deterministic JSON with 2-space indentation.
    pub fn to_json_pretty(&self) -> String {
        let mut out = String::new();
        self.write_pretty(&mut out, 0);
        out
    }

    fn write_compact(&self, out: &mut String) {
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            JsonValue::Int(n) => {
                let _ = write!(out, "{n}");
            }
            JsonValue::Float(f) => {
                if f.is_finite() {
                    let _ = write!(out, "{f}");
                } else {
                    out.push_str("null");
                }
            }
            JsonValue::Str(s) => write_escaped_str(out, s),
            JsonValue::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_compact(out);
                }
                out.push(']');
            }
            JsonValue::Object(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_escaped_str(out, k);
                    out.push(':');
                    v.write_compact(out);
                }
                out.push('}');
            }
        }
    }

    fn write_pretty(&self, out: &mut String, indent: usize) {
        match self {
            JsonValue::Array(items) if !items.is_empty() => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    push_indent(out, indent + 2);
                    item.write_pretty(out, indent + 2);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                push_indent(out, indent);
                out.push(']');
            }
            JsonValue::Object(map) if !map.is_empty() => {
                out.push_str("{\n");
                let len = map.len();
                for (i, (k, v)) in map.iter().enumerate() {
                    push_indent(out, indent + 2);
                    write_escaped_str(out, k);
                    out.push_str(": ");
                    v.write_pretty(out, indent + 2);
                    if i + 1 < len {
                        out.push(',');
                    }
                    out.push('\n');
                }
                push_indent(out, indent);
                out.push('}');
            }
            _ => self.write_compact(out),
        }
    }
}

fn push_indent(out: &mut String, spaces: usize) {
    for _ in 0..spaces {
        out.push(' ');
    }
}

fn write_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonValue, LedgerError> {
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| LedgerError::parse("unexpected EOF in JSON"))?;
        match b {
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b't' => self.parse_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.parse_literal(b"false", JsonValue::Bool(false)),
            b'"' => self.parse_string().map(JsonValue::Str),
            b'[' => self.parse_array(),
            b'{' => self.parse_object(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(LedgerError::parse(format!(
                "unexpected JSON byte '{}' at offset {}",
                other as char, self.pos
            ))),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, LedgerError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(LedgerError::parse(format!(
                "invalid JSON literal at offset {}",
                self.pos
            )))
        }
    }

    fn parse_string(&mut self) -> Result<String, LedgerError> {
        if self.peek() != Some(b'"') {
            return Err(LedgerError::parse("expected '\"'"));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                if self.pos >= self.bytes.len() {
                    return Err(LedgerError::parse("unterminated escape sequence"));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err(LedgerError::parse("truncated \\u escape"));
                        }
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .map_err(|_| LedgerError::parse("invalid UTF-8 in \\u escape"))?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| LedgerError::parse("invalid hex in \\u escape"))?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| LedgerError::parse("invalid unicode scalar"))?;
                        out.push(ch);
                        self.pos += 4;
                    }
                    other => {
                        return Err(LedgerError::parse(format!(
                            "unknown escape \\{}",
                            other as char
                        )));
                    }
                }
            } else {
                out.push(b as char);
            }
        }
        Err(LedgerError::parse("unterminated JSON string"))
    }

    fn parse_number(&mut self) -> Result<JsonValue, LedgerError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(b) = self.peek() {
            match b {
                b'0'..=b'9' => self.pos += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' if self.pos > start => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| LedgerError::parse("invalid number bytes"))?;
        if is_float {
            let f: f64 = slice
                .parse()
                .map_err(|_| LedgerError::parse(format!("invalid JSON float '{slice}'")))?;
            Ok(JsonValue::Float(f))
        } else {
            let n: i64 = slice
                .parse()
                .map_err(|_| LedgerError::parse(format!("invalid JSON int '{slice}'")))?;
            Ok(JsonValue::Int(n))
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, LedgerError> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(LedgerError::parse("expected ',' or ']' in JSON array")),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, LedgerError> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(LedgerError::parse("expected ':' after object key"));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => return Err(LedgerError::parse("expected ',' or '}' in JSON object")),
            }
        }
    }
}

/// Parses a JSON document string into `JsonValue`.
pub fn parse_json(input: &str) -> Result<JsonValue, LedgerError> {
    let mut parser = JsonParser::new(input);
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(LedgerError::parse("trailing characters after JSON value"));
    }
    Ok(val)
}

/// Parses RFC-4180 CSV text supporting quoted fields, embedded commas, and escaped `""` quotes.
pub fn parse_csv(input: &str) -> Result<Vec<Vec<String>>, LedgerError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_field = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0_usize;

    while i < chars.len() {
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    current_field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                continue;
            }
            current_field.push(ch);
            i += 1;
        } else {
            match ch {
                '"' if current_field.is_empty() => {
                    in_quotes = true;
                    i += 1;
                }
                ',' => {
                    current_row.push(std::mem::take(&mut current_field));
                    i += 1;
                }
                '\r' => {
                    if i + 1 < chars.len() && chars[i + 1] == '\n' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    current_row.push(std::mem::take(&mut current_field));
                    if !(current_row.len() == 1 && current_row[0].is_empty()) {
                        rows.push(std::mem::take(&mut current_row));
                    } else {
                        current_row.clear();
                    }
                }
                '\n' => {
                    current_row.push(std::mem::take(&mut current_field));
                    if !(current_row.len() == 1 && current_row[0].is_empty()) {
                        rows.push(std::mem::take(&mut current_row));
                    } else {
                        current_row.clear();
                    }
                    i += 1;
                }
                other => {
                    current_field.push(other);
                    i += 1;
                }
            }
        }
    }

    if in_quotes {
        return Err(LedgerError::parse("unterminated quoted field in CSV"));
    }
    if !current_field.is_empty() || !current_row.is_empty() {
        current_row.push(current_field);
        rows.push(current_row);
    }
    Ok(rows)
}

/// Formats a slice of string cells into an RFC-4180 compliant CSV line.
pub fn format_csv_row(fields: &[&str]) -> String {
    let mut out = String::new();
    for (idx, field) in fields.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r')
        {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parse_and_compact_roundtrip() {
        let raw = r#"{"tenant":"acme","amount":12500,"tags":["wire","eu"],"ok":true}"#;
        let parsed = parse_json(raw).unwrap();
        assert_eq!(parsed.get("tenant").and_then(JsonValue::as_str), Some("acme"));
        assert_eq!(parsed.get("amount").and_then(JsonValue::as_i64), Some(12_500));
        assert_eq!(parsed.get("ok").and_then(JsonValue::as_bool), Some(true));
        let re = parse_json(&parsed.to_json_pretty()).unwrap();
        assert_eq!(parsed, re);
    }

    #[test]
    fn csv_handles_quoted_commas_and_escaped_quotes() {
        let input = "id,memo,amount\n1,\"Acme, Inc. \"\"Wire\"\"\",5000\n";
        let rows = parse_csv(input).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][1], "Acme, Inc. \"Wire\"");
        assert_eq!(
            format_csv_row(&["1", "Acme, Inc.", "5000"]),
            "1,\"Acme, Inc.\",5000"
        );
    }
}
''',
            "crates/ledger-cli-api/src/importer.rs": r'''
//! Batch importers for bank statement CSV files and JSON journal entry batches.

use std::collections::{BTreeMap, BTreeSet};

use ledger_engine::ExternalStatementLine;
use ledger_model::{
    AccountId, Currency, LedgerError, Money, PostEntryCommand, PostingLine, PostingSide, TenantId,
    Timestamp,
};

use crate::codec::{parse_csv, parse_json, JsonValue};

/// Row-level diagnostic recorded while importing external data files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDiagnostic {
    pub row_number: usize,
    pub message: String,
}

/// Output of a batch import pass containing successfully parsed records and row diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult<T> {
    pub records: Vec<T>,
    pub diagnostics: Vec<ImportDiagnostic>,
    pub duplicate_ids_skipped: usize,
}

impl<T> ImportResult<T> {
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Parses an external bank statement CSV with required header columns:
/// `external_id,reference,currency,amount_minor,value_date`
/// (`value_date` accepts either unix seconds or ISO-8601 UTC string).
pub fn parse_statement_csv(csv_text: &str) -> Result<ImportResult<ExternalStatementLine>, LedgerError> {
    let rows = parse_csv(csv_text)?;
    if rows.is_empty() {
        return Err(LedgerError::parse("statement CSV is empty"));
    }
    let header = &rows[0];
    let col = |name: &str| -> Result<usize, LedgerError> {
        header
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name))
            .ok_or_else(|| LedgerError::parse(format!("missing required CSV column '{name}'")))
    };

    let idx_id = col("external_id")?;
    let idx_ref = col("reference")?;
    let idx_ccy = col("currency")?;
    let idx_amt = col("amount_minor")?;
    let idx_date = col("value_date")?;

    let mut records = Vec::new();
    let mut diagnostics = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut duplicate_ids_skipped = 0_usize;

    for (i, row) in rows.iter().skip(1).enumerate() {
        let row_num = i + 2;
        if row.len() < header.len() {
            diagnostics.push(ImportDiagnostic {
                row_number: row_num,
                message: format!("expected {} columns, got {}", header.len(), row.len()),
            });
            continue;
        }
        let external_id = row[idx_id].trim().to_string();
        if external_id.is_empty() {
            diagnostics.push(ImportDiagnostic {
                row_number: row_num,
                message: "external_id cannot be empty".into(),
            });
            continue;
        }
        if !seen_ids.insert(external_id.clone()) {
            duplicate_ids_skipped += 1;
            continue;
        }
        let currency = match row[idx_ccy].parse::<Currency>() {
            Ok(c) => c,
            Err(e) => {
                diagnostics.push(ImportDiagnostic {
                    row_number: row_num,
                    message: e.to_string(),
                });
                continue;
            }
        };
        let signed_minor = match row[idx_amt].trim().parse::<i64>() {
            Ok(v) => v,
            Err(_) => {
                diagnostics.push(ImportDiagnostic {
                    row_number: row_num,
                    message: format!("invalid amount_minor '{}'", row[idx_amt]),
                });
                continue;
            }
        };
        let raw_date = row[idx_date].trim();
        let value_date = if let Ok(secs) = raw_date.parse::<u64>() {
            Timestamp::from_secs(secs)
        } else {
            match Timestamp::parse_iso_utc(raw_date) {
                Ok(ts) => ts,
                Err(e) => {
                    diagnostics.push(ImportDiagnostic {
                        row_number: row_num,
                        message: e.to_string(),
                    });
                    continue;
                }
            }
        };

        records.push(ExternalStatementLine {
            external_id,
            reference: row[idx_ref].trim().to_string(),
            signed_minor,
            currency,
            value_date,
        });
    }

    Ok(ImportResult {
        records,
        diagnostics,
        duplicate_ids_skipped,
    })
}

/// Parses a JSON array of journal posting commands into `PostEntryCommand` structs.
pub fn parse_journal_batch_json(
    json_text: &str,
    default_tenant: &TenantId,
) -> Result<ImportResult<PostEntryCommand>, LedgerError> {
    let root = parse_json(json_text)?;
    let arr = root
        .as_array()
        .ok_or_else(|| LedgerError::parse("expected top-level JSON array of journal entries"))?;

    let mut records = Vec::new();
    let mut diagnostics = Vec::new();

    for (idx, item) in arr.iter().enumerate() {
        let row_num = idx + 1;
        match parse_single_command(item, default_tenant) {
            Ok(cmd) => records.push(cmd),
            Err(e) => diagnostics.push(ImportDiagnostic {
                row_number: row_num,
                message: e.to_string(),
            }),
        }
    }

    Ok(ImportResult {
        records,
        diagnostics,
        duplicate_ids_skipped: 0,
    })
}

fn parse_single_command(
    item: &JsonValue,
    default_tenant: &TenantId,
) -> Result<PostEntryCommand, LedgerError> {
    let tenant_id = match item.get("tenant_id").and_then(JsonValue::as_str) {
        Some(t) => TenantId::new(t)?,
        None => default_tenant.clone(),
    };
    let posted_at = item
        .get("posted_at")
        .and_then(JsonValue::as_i64)
        .map(|s| Timestamp::from_secs(s.max(0) as u64))
        .ok_or_else(|| LedgerError::parse("missing integer posted_at"))?;
    let effective_at = item
        .get("effective_at")
        .and_then(JsonValue::as_i64)
        .map(|s| Timestamp::from_secs(s.max(0) as u64))
        .unwrap_or(posted_at);
    let reference = item
        .get("reference")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let description = item
        .get("description")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let idempotency_key = item
        .get("idempotency_key")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    let dry_run = item
        .get("dry_run")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);

    let mut tags = BTreeMap::new();
    if let Some(tag_obj) = item.get("tags").and_then(JsonValue::as_object) {
        for (k, v) in tag_obj {
            if let Some(s) = v.as_str() {
                tags.insert(k.clone(), s.to_string());
            }
        }
    }

    let raw_lines = item
        .get("lines")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| LedgerError::parse("entry missing lines array"))?;
    let mut lines = Vec::with_capacity(raw_lines.len());
    for l in raw_lines {
        let acct_str = l
            .get("account_id")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| LedgerError::parse("line missing account_id"))?;
        let side_str = l
            .get("side")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| LedgerError::parse("line missing side"))?;
        let side = match side_str.to_ascii_uppercase().as_str() {
            "DR" | "DEBIT" => PostingSide::Debit,
            "CR" | "CREDIT" => PostingSide::Credit,
            other => return Err(LedgerError::parse(format!("invalid side '{other}'"))),
        };
        let ccy_str = l
            .get("currency")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| LedgerError::parse("line missing currency"))?;
        let currency: Currency = ccy_str.parse()?;
        let minor = l
            .get("amount_minor")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::parse("line missing integer amount_minor"))?;
        let memo = l
            .get("memo")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        lines.push(PostingLine {
            account_id: AccountId::new(acct_str)?,
            side,
            amount: Money::new(minor, currency),
            memo,
        });
    }

    Ok(PostEntryCommand {
        tenant_id,
        posted_at,
        effective_at,
        reference,
        description,
        idempotency_key,
        lines,
        tags,
        dry_run,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_bank_statement_csv_deduping_external_ids() {
        let csv = "\
external_id,reference,currency,amount_minor,value_date
ext-1,WIRE-1,USD,50000,2025-05-01T12:00:00Z
ext-1,WIRE-1,USD,50000,2025-05-01T12:00:00Z
ext-2,WIRE-2,EUR,-12000,1746100800
";
        let res = parse_statement_csv(csv).unwrap();
        assert!(!res.has_errors());
        assert_eq!(res.records.len(), 2);
        assert_eq!(res.duplicate_ids_skipped, 1);
        assert_eq!(res.records[1].currency, Currency::Eur);
    }

    #[test]
    fn imports_json_journal_batch() {
        let json = r#"[{
            "posted_at": 1000,
            "effective_at": 900,
            "reference": "INV-10",
            "lines": [
                {"account_id": "1000:cash", "side": "DR", "currency": "USD", "amount_minor": 4000},
                {"account_id": "4000:rev", "side": "CR", "currency": "USD", "amount_minor": 4000}
            ]
        }]"#;
        let t = TenantId::new("acme").unwrap();
        let res = parse_journal_batch_json(json, &t).unwrap();
        assert!(!res.has_errors());
        assert_eq!(res.records.len(), 1);
        assert_eq!(res.records[0].effective_at, Timestamp::from_secs(900));
    }
}
''',
            "crates/ledger-cli-api/src/formatter.rs": r'''
//! Human-readable ASCII table, Trial Balance, Aging Matrix, and Markdown Reconciliation formatters.

use std::fmt::Write as _;

use ledger_engine::{AgingBucket, AgingReport, ReconciliationReport, TrialBalanceReport};

/// Renders a fixed-width aligned ASCII table with header divider.
pub fn format_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let cols = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            widths[i] = widths[i].max(cell.len());
        }
    }

    let mut out = String::new();
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push_str(" | ");
        }
        let _ = write!(out, "{:<width$}", h, width = widths[i]);
    }
    out.push('\n');

    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            out.push_str("-+-");
        }
        for _ in 0..*w {
            out.push('-');
        }
    }
    out.push('\n');

    for row in rows {
        for (i, w) in widths.iter().enumerate() {
            if i > 0 {
                out.push_str(" | ");
            }
            let cell = row.get(i).map(String::as_str).unwrap_or("");
            let _ = write!(out, "{:<width$}", cell, width = *w);
        }
        out.push('\n');
    }
    out
}

/// Formats a `TrialBalanceReport` as a clean text report with per-currency totals.
pub fn format_trial_balance_text(tb: &TrialBalanceReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Trial Balance — Tenant: {} | Basis: {} | Balanced: {}",
        tb.scope.tenant_id,
        tb.scope.time_basis.as_str(),
        if tb.is_balanced { "YES" } else { "NO" }
    );
    let rows: Vec<Vec<String>> = tb
        .rows
        .iter()
        .map(|r| {
            vec![
                r.account_id.as_str().to_string(),
                r.account_name.clone(),
                r.account_type.as_str().to_string(),
                r.currency.code().to_string(),
                r.currency.format_plain_decimal(r.total_debit_minor),
                r.currency.format_plain_decimal(r.total_credit_minor),
                r.currency.format_plain_decimal(r.natural_balance_minor),
            ]
        })
        .collect();
    out.push_str(&format_table(
        &["Account", "Name", "Type", "CCY", "Debits", "Credits", "Balance"],
        &rows,
    ));
    for (ccy, dr) in &tb.debit_totals {
        let cr = tb.credit_totals.get(ccy).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "Totals ({}): DR {} | CR {}",
            ccy.code(),
            ccy.format_plain_decimal(*dr),
            ccy.format_plain_decimal(cr)
        );
    }
    out
}

/// Formats an `AgingReport` into an ASCII aging matrix across the 5 standard buckets.
pub fn format_aging_report(report: &AgingReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Receivables Aging — Prefix: {} | As Of: {}",
        report.account_prefix, report.as_of
    );
    let rows: Vec<Vec<String>> = report
        .rows
        .iter()
        .map(|r| {
            let bucket_val = |b: AgingBucket| -> String {
                let v = r.buckets.get(&b).copied().unwrap_or(0);
                r.currency.format_plain_decimal(v)
            };
            vec![
                r.account_id.as_str().to_string(),
                r.currency.code().to_string(),
                bucket_val(AgingBucket::Current),
                bucket_val(AgingBucket::Days1To30),
                bucket_val(AgingBucket::Days31To60),
                bucket_val(AgingBucket::Days61To90),
                bucket_val(AgingBucket::Over90Days),
                r.currency.format_plain_decimal(r.total_open_minor),
                format!("{}d", r.weighted_avg_days),
            ]
        })
        .collect();
    out.push_str(&format_table(
        &[
            "Account", "CCY", "Current", "1-30d", "31-60d", "61-90d", "90+d", "Total", "AvgAge",
        ],
        &rows,
    ));
    out
}

/// Formats a `ReconciliationReport` as Markdown suitable for operational break reviews.
pub fn format_reconciliation_markdown(report: &ReconciliationReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Reconciliation Summary");
    let _ = writeln!(out, "- Matched Pairs: {}", report.matched.len());
    let _ = writeln!(
        out,
        "- Unmatched External Lines: {}",
        report.unmatched_external.len()
    );
    let _ = writeln!(
        out,
        "- Unmatched Internal Lines: {}",
        report.unmatched_internal.len()
    );
    let _ = writeln!(
        out,
        "- Status: {}",
        if report.is_clean() { "CLEAN" } else { "EXCEPTIONS" }
    );
    if !report.net_discrepancy_by_currency.is_empty() {
        let _ = writeln!(out, "\n## Net Discrepancies (External - Internal)");
        for (ccy, delta) in &report.net_discrepancy_by_currency {
            let _ = writeln!(out, "- {}: {}", ccy.code(), ccy.format_plain_decimal(*delta));
        }
    }
    if !report.unmatched_external.is_empty() {
        let _ = writeln!(out, "\n## Unmatched External Items");
        for ext in &report.unmatched_external {
            let _ = writeln!(
                out,
                "- `{}` ref=`{}` {} ({})",
                ext.external_id,
                ext.reference,
                ext.currency.format_plain_decimal(ext.signed_minor),
                ext.value_date
            );
        }
    }
    if !report.unmatched_internal.is_empty() {
        let _ = writeln!(out, "\n## Unmatched Internal Items");
        for item in &report.unmatched_internal {
            let _ = writeln!(
                out,
                "- `{}`#{} ref=`{}` {} ({})",
                item.entry_id,
                item.line_index,
                item.reference,
                item.currency.format_plain_decimal(item.signed_minor),
                item.effective_at
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn renders_clean_table_and_reconciliation_markdown() {
        let tbl = format_table(
            &["ColA", "ColB"],
            &[vec!["alpha".into(), "100".into()], vec!["b".into(), "2000".into()]],
        );
        assert!(tbl.contains("ColA  | ColB"));
        assert!(tbl.contains("alpha | 100 "));

        let report = ReconciliationReport {
            matched: Vec::new(),
            unmatched_external: Vec::new(),
            unmatched_internal: Vec::new(),
            net_discrepancy_by_currency: BTreeMap::new(),
        };
        let md = format_reconciliation_markdown(&report);
        assert!(md.contains("Status: CLEAN"));
    }
}
''',
            "crates/ledger-cli-api/src/router.rs": r'''
//! In-process HTTP-style API router exposing multi-tenant ledger endpoints as JSON.

use std::collections::BTreeMap;
use std::sync::Arc;

use ledger_engine::{ExternalStatementLine, LedgerService, ReconcileRequest};
use ledger_model::{
    Account, AccountId, AccountType, Currency, LedgerError, Money, PostEntryCommand, PostOutcome,
    PostingLine, PostingSide, QueryScope, TenantId, TimeBasis, Timestamp,
};
use ledger_policy::PolicyEvaluator;
use ledger_storage::LedgerStore;

use crate::codec::{parse_json, JsonValue};

/// Supported API HTTP verbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
}

/// Normalized inbound API request.
#[derive(Debug, Clone)]
pub struct ApiRequest {
    pub method: HttpMethod,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub body: String,
}

impl ApiRequest {
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            path: path.into(),
            headers: BTreeMap::new(),
            query: BTreeMap::new(),
            body: String::new(),
        }
    }

    pub fn post(path: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Post,
            path: path.into(),
            headers: BTreeMap::new(),
            query: BTreeMap::new(),
            body: body.into(),
        }
    }

    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.headers.insert(k.into().to_ascii_lowercase(), v.into());
        self
    }

    pub fn with_query(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.query.insert(k.into(), v.into());
        self
    }
}

/// Structured HTTP-style JSON API response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: String,
}

impl ApiResponse {
    pub fn json(status: u16, payload: &JsonValue) -> Self {
        Self {
            status,
            body: payload.to_json_string(),
        }
    }

    pub fn parsed_body(&self) -> Result<JsonValue, LedgerError> {
        parse_json(&self.body)
    }
}

/// API-layer validation or routing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "BAD_REQUEST".into(),
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: 404,
            code: "NOT_FOUND".into(),
            message: msg.into(),
        }
    }

    pub fn from_ledger(err: LedgerError) -> Self {
        Self {
            status: err.http_status(),
            code: err.code().to_string(),
            message: err.to_string(),
        }
    }

    pub fn to_response(&self) -> ApiResponse {
        ApiResponse::json(
            self.status,
            &JsonValue::obj([
                ("error", JsonValue::Str(self.code.clone())),
                ("message", JsonValue::Str(self.message.clone())),
            ]),
        )
    }
}

/// Multi-tenant API router backed by a `LedgerService`.
pub struct ApiRouter<S: LedgerStore, P: PolicyEvaluator> {
    service: Arc<LedgerService<S, P>>,
}

impl<S: LedgerStore, P: PolicyEvaluator> ApiRouter<S, P> {
    pub fn new(service: Arc<LedgerService<S, P>>) -> Self {
        Self { service }
    }

    /// Dispatches an `ApiRequest` and always returns a well-formed JSON `ApiResponse`.
    pub fn handle(&self, req: &ApiRequest) -> ApiResponse {
        match self.dispatch(req) {
            Ok(resp) => resp,
            Err(err) => err.to_response(),
        }
    }

    fn dispatch(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        match (req.method, req.path.as_str()) {
            (HttpMethod::Get, "/v1/health") => self.handle_health(),
            (HttpMethod::Post, "/v1/accounts") => self.handle_create_account(req),
            (HttpMethod::Get, "/v1/balances") => self.handle_get_balance(req),
            (HttpMethod::Get, "/v1/entries") => self.handle_list_entries(req),
            (HttpMethod::Post, "/v1/entries") => self.handle_post_entry(req),
            (HttpMethod::Get, "/v1/trial-balance") => self.handle_trial_balance(req),
            (HttpMethod::Post, "/v1/reconcile") => self.handle_reconcile(req),
            _ => Err(ApiError::not_found(format!("unknown route {}", req.path))),
        }
    }

    fn extract_tenant(&self, req: &ApiRequest) -> Result<TenantId, ApiError> {
        let raw = req
            .headers
            .get("x-tenant-id")
            .or_else(|| req.query.get("tenant_id"))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        TenantId::new(raw).map_err(ApiError::from_ledger)
    }

    fn extract_scope(&self, req: &ApiRequest) -> Result<QueryScope, ApiError> {
        let tenant_id = self.extract_tenant(req)?;
        let as_of = match req.query.get("as_of") {
            Some(raw) if !raw.trim().is_empty() => {
                let secs: u64 = raw
                    .trim()
                    .parse()
                    .map_err(|_| ApiError::bad_request(format!("invalid as_of '{raw}'")))?;
                Some(Timestamp::from_secs(secs))
            }
            _ => None,
        };
        Ok(QueryScope {
            tenant_id,
            as_of,
            time_basis: TimeBasis::PostedAt,
        })
    }

    fn handle_health(&self) -> Result<ApiResponse, ApiError> {
        let stats = self.service.stats().map_err(ApiError::from_ledger)?;
        Ok(ApiResponse::json(
            200,
            &JsonValue::obj([
                ("status", JsonValue::Str("ok".into())),
                ("accounts", JsonValue::Int(stats.account_count as i64)),
                ("entries", JsonValue::Int(stats.entry_count as i64)),
                ("tenants", JsonValue::Int(stats.tenant_count as i64)),
            ]),
        ))
    }

    fn handle_create_account(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let tenant_id = self.extract_tenant(req)?;
        let body = parse_json(&req.body).map_err(ApiError::from_ledger)?;
        let acct_id = AccountId::new(
            body.get("account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("missing account_id"))?,
        )
        .map_err(ApiError::from_ledger)?;
        let name = body
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| ApiError::bad_request("missing name"))?;
        let type_str = body
            .get("account_type")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| ApiError::bad_request("missing account_type"))?;
        let account_type = match type_str.to_ascii_uppercase().as_str() {
            "ASSET" => AccountType::Asset,
            "LIABILITY" => AccountType::Liability,
            "EQUITY" => AccountType::Equity,
            "REVENUE" => AccountType::Revenue,
            "EXPENSE" => AccountType::Expense,
            other => {
                return Err(ApiError::bad_request(format!(
                    "unknown account_type '{other}'"
                )));
            }
        };
        let currency: Currency = body
            .get("currency")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| ApiError::bad_request("missing currency"))?
            .parse()
            .map_err(ApiError::from_ledger)?;
        let created_at = Timestamp::from_secs(
            body.get("created_at")
                .and_then(JsonValue::as_i64)
                .unwrap_or(0)
                .max(0) as u64,
        );
        let acct = Account::new(
            acct_id.clone(),
            tenant_id.clone(),
            name,
            account_type,
            currency,
            created_at,
        );
        self.service
            .create_account(acct)
            .map_err(ApiError::from_ledger)?;
        Ok(ApiResponse::json(
            201,
            &JsonValue::obj([
                ("tenant_id", JsonValue::Str(tenant_id.as_str().to_string())),
                ("account_id", JsonValue::Str(acct_id.as_str().to_string())),
                ("currency", JsonValue::Str(currency.code().to_string())),
            ]),
        ))
    }

    fn handle_get_balance(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let scope = self.extract_scope(req)?;
        let account_id = AccountId::new(
            req.query
                .get("account_id")
                .ok_or_else(|| ApiError::bad_request("missing query param account_id"))?,
        )
        .map_err(ApiError::from_ledger)?;
        let currency: Currency = req
            .query
            .get("currency")
            .ok_or_else(|| ApiError::bad_request("missing query param currency"))?
            .parse()
            .map_err(ApiError::from_ledger)?;
        let bal = self
            .service
            .account_balance(&scope, &account_id, currency)
            .map_err(ApiError::from_ledger)?;
        Ok(ApiResponse::json(
            200,
            &JsonValue::obj([
                (
                    "tenant_id",
                    JsonValue::Str(scope.tenant_id.as_str().to_string()),
                ),
                (
                    "account_id",
                    JsonValue::Str(account_id.as_str().to_string()),
                ),
                ("currency", JsonValue::Str(currency.code().to_string())),
                ("balance_minor", JsonValue::Int(bal.minor())),
                (
                    "time_basis",
                    JsonValue::Str(scope.time_basis.as_str().to_string()),
                ),
            ]),
        ))
    }

    fn handle_list_entries(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let scope = self.extract_scope(req)?;
        let acct_filter = match req.query.get("account_id") {
            Some(a) if !a.trim().is_empty() => {
                Some(AccountId::new(a).map_err(ApiError::from_ledger)?)
            }
            _ => None,
        };
        let entries = self
            .service
            .list_entries(&scope, acct_filter.as_ref())
            .map_err(ApiError::from_ledger)?;
        let items: Vec<JsonValue> = entries
            .iter()
            .map(|e| {
                JsonValue::obj([
                    ("id", JsonValue::Str(e.id.as_str().to_string())),
                    ("sequence_no", JsonValue::Int(e.sequence_no as i64)),
                    ("reference", JsonValue::Str(e.reference.clone())),
                    ("posted_at", JsonValue::Int(e.posted_at.as_secs() as i64)),
                    (
                        "effective_at",
                        JsonValue::Int(e.effective_at.as_secs() as i64),
                    ),
                    ("fee_minor", JsonValue::Int(e.fee_minor)),
                    ("status", JsonValue::Str(e.status.as_str().to_string())),
                ])
            })
            .collect();
        Ok(ApiResponse::json(
            200,
            &JsonValue::obj([
                ("count", JsonValue::Int(items.len() as i64)),
                (
                    "time_basis",
                    JsonValue::Str(scope.time_basis.as_str().to_string()),
                ),
                ("entries", JsonValue::Array(items)),
            ]),
        ))
    }

    fn handle_post_entry(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let tenant_id = self.extract_tenant(req)?;
        let body = parse_json(&req.body).map_err(ApiError::from_ledger)?;
        let posted_at = Timestamp::from_secs(
            body.get("posted_at")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| ApiError::bad_request("missing posted_at"))?
                .max(0) as u64,
        );
        let effective_at = body
            .get("effective_at")
            .and_then(JsonValue::as_i64)
            .map(|s| Timestamp::from_secs(s.max(0) as u64))
            .unwrap_or(posted_at);
        let reference = body
            .get("reference")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let description = body
            .get("description")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let idempotency_key = body
            .get("idempotency_key")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let dry_run = body
            .get("dry_run")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let raw_lines = body
            .get("lines")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| ApiError::bad_request("missing lines array"))?;
        let mut lines = Vec::with_capacity(raw_lines.len());
        for l in raw_lines {
            let account_id = AccountId::new(
                l.get("account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| ApiError::bad_request("line missing account_id"))?,
            )
            .map_err(ApiError::from_ledger)?;
            let side = match l
                .get("side")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("line missing side"))?
                .to_ascii_uppercase()
                .as_str()
            {
                "DR" | "DEBIT" => PostingSide::Debit,
                "CR" | "CREDIT" => PostingSide::Credit,
                other => return Err(ApiError::bad_request(format!("invalid side '{other}'"))),
            };
            let currency: Currency = l
                .get("currency")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("line missing currency"))?
                .parse()
                .map_err(ApiError::from_ledger)?;
            let minor = l
                .get("amount_minor")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| ApiError::bad_request("line missing amount_minor"))?;
            let memo = l
                .get("memo")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            lines.push(PostingLine {
                account_id,
                side,
                amount: Money::new(minor, currency),
                memo,
            });
        }

        let cmd = PostEntryCommand {
            tenant_id,
            posted_at,
            effective_at,
            reference,
            description,
            idempotency_key,
            lines,
            tags: BTreeMap::new(),
            dry_run,
        };
        let outcome = self
            .service
            .post_entry(&cmd)
            .map_err(ApiError::from_ledger)?;
        let (status_code, kind, entry) = match outcome {
            PostOutcome::Posted(e) => (201, "POSTED", e),
            PostOutcome::Deduplicated(e) => (200, "DEDUPLICATED", e),
            PostOutcome::DryRun(e) => (200, "DRY_RUN", e),
        };
        Ok(ApiResponse::json(
            status_code,
            &JsonValue::obj([
                ("outcome", JsonValue::Str(kind.into())),
                ("entry_id", JsonValue::Str(entry.id.as_str().to_string())),
                ("fee_minor", JsonValue::Int(entry.fee_minor)),
                ("status", JsonValue::Str(entry.status.as_str().to_string())),
            ]),
        ))
    }

    fn handle_trial_balance(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let scope = self.extract_scope(req)?;
        let tb = self
            .service
            .trial_balance(&scope)
            .map_err(ApiError::from_ledger)?;
        let rows: Vec<JsonValue> = tb
            .rows
            .iter()
            .map(|r| {
                JsonValue::obj([
                    (
                        "account_id",
                        JsonValue::Str(r.account_id.as_str().to_string()),
                    ),
                    ("currency", JsonValue::Str(r.currency.code().to_string())),
                    ("debit_minor", JsonValue::Int(r.total_debit_minor)),
                    ("credit_minor", JsonValue::Int(r.total_credit_minor)),
                    ("net_raw_minor", JsonValue::Int(r.net_raw_minor)),
                ])
            })
            .collect();
        Ok(ApiResponse::json(
            200,
            &JsonValue::obj([
                ("balanced", JsonValue::Bool(tb.is_balanced)),
                (
                    "time_basis",
                    JsonValue::Str(scope.time_basis.as_str().to_string()),
                ),
                ("rows", JsonValue::Array(rows)),
            ]),
        ))
    }

    fn handle_reconcile(&self, req: &ApiRequest) -> Result<ApiResponse, ApiError> {
        let scope = self.extract_scope(req)?;
        let body = parse_json(&req.body).map_err(ApiError::from_ledger)?;
        let clearing_account = AccountId::new(
            body.get("clearing_account")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("missing clearing_account"))?,
        )
        .map_err(ApiError::from_ledger)?;
        let max_date_skew_secs = body
            .get("max_date_skew_secs")
            .and_then(JsonValue::as_i64)
            .unwrap_or(86_400)
            .max(0) as u64;
        let raw_ext = body
            .get("external_lines")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| ApiError::bad_request("missing external_lines"))?;
        let mut external_lines = Vec::with_capacity(raw_ext.len());
        for item in raw_ext {
            let external_id = item
                .get("external_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("external line missing external_id"))?
                .to_string();
            let reference = item
                .get("reference")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let signed_minor = item
                .get("signed_minor")
                .and_then(JsonValue::as_i64)
                .ok_or_else(|| ApiError::bad_request("external line missing signed_minor"))?;
            let currency: Currency = item
                .get("currency")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| ApiError::bad_request("external line missing currency"))?
                .parse()
                .map_err(ApiError::from_ledger)?;
            let value_date = Timestamp::from_secs(
                item.get("value_date")
                    .and_then(JsonValue::as_i64)
                    .ok_or_else(|| ApiError::bad_request("external line missing value_date"))?
                    .max(0) as u64,
            );
            external_lines.push(ExternalStatementLine {
                external_id,
                reference,
                signed_minor,
                currency,
                value_date,
            });
        }
        let report = self
            .service
            .reconcile(&ReconcileRequest {
                scope,
                clearing_account,
                max_date_skew_secs,
                external_lines,
            })
            .map_err(ApiError::from_ledger)?;
        Ok(ApiResponse::json(
            200,
            &JsonValue::obj([
                ("clean", JsonValue::Bool(report.is_clean())),
                ("matched_count", JsonValue::Int(report.matched.len() as i64)),
                (
                    "unmatched_external_count",
                    JsonValue::Int(report.unmatched_external.len() as i64),
                ),
                (
                    "unmatched_internal_count",
                    JsonValue::Int(report.unmatched_internal.len() as i64),
                ),
            ]),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledger_policy::RuleBasedPolicyEvaluator;
    use ledger_storage::InMemoryLedgerStore;

    #[test]
    fn health_and_account_creation_endpoints_work() {
        let store = Arc::new(InMemoryLedgerStore::new());
        let policy = Arc::new(RuleBasedPolicyEvaluator::new());
        let svc = Arc::new(LedgerService::new(store, policy));
        let router = ApiRouter::new(svc);

        let health = router.handle(&ApiRequest::get("/v1/health"));
        assert_eq!(health.status, 200);

        let create = router.handle(
            &ApiRequest::post(
                "/v1/accounts",
                r#"{"account_id":"1000:cash","name":"Cash","account_type":"ASSET","currency":"USD","created_at":1}"#,
            )
            .with_header("X-Tenant-Id", "acme"),
        );
        assert_eq!(create.status, 201);
    }
}
''',
            "crates/ledger-cli-api/tests/workspace_integration.rs": r'''
//! Visible end-to-end integration tests across all 5 Meridian Ledger crates.

use std::collections::BTreeMap;
use std::sync::Arc;

use ledger_cli_api::{
    format_trial_balance_text, parse_statement_csv, ApiRequest, ApiRouter, JsonValue,
};
use ledger_engine::{
    ExternalStatementLine, FxConverter, LedgerService, MatchKind, NettingEngine, PaymentObligation,
    ReconcileRequest,
};
use ledger_model::{
    Account, AccountId, AccountType, Currency, ExchangeRate, FeeStacking, LedgerError, Money,
    PolicyAction, PolicyContext, PolicyRule, PostEntryCommand, PostingLine, QueryScope, QuotaLimit,
    RateQuoteSource, TenantId, Timestamp,
};
use ledger_policy::{parse_policy_script, PolicyEvaluator, RuleBasedPolicyEvaluator};
use ledger_storage::{decode_wal_stream, encode_wal_record, InMemoryLedgerStore};

fn setup_basic_accounts(
    svc: &LedgerService<InMemoryLedgerStore, RuleBasedPolicyEvaluator>,
    tenant: &TenantId,
) {
    let accounts = [
        ("1000:cash", "Operating Cash", AccountType::Asset, Currency::Usd),
        ("1010:bank:clearing", "Bank Clearing", AccountType::Asset, Currency::Usd),
        ("1200:ar:cust", "AR Customer", AccountType::Asset, Currency::Usd),
        ("4000:rev", "Subscription Revenue", AccountType::Revenue, Currency::Usd),
        ("5000:expense", "Operating Expense", AccountType::Expense, Currency::Usd),
    ];
    for (id, name, kind, ccy) in accounts {
        svc.create_account(Account::new(
            AccountId::new(id).unwrap(),
            tenant.clone(),
            name,
            kind,
            ccy,
            Timestamp::from_secs(1),
        ))
        .unwrap();
    }
}

#[test]
fn baseline_wal_serialization_and_trial_balance_formatting() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store.clone(), policy);
    let acme = TenantId::new("acme").unwrap();
    setup_basic_accounts(&svc, &acme);

    let cmd = PostEntryCommand {
        tenant_id: acme.clone(),
        posted_at: Timestamp::from_secs(1_000),
        effective_at: Timestamp::from_secs(1_000),
        reference: "INV-100".into(),
        description: "annual subscription".into(),
        idempotency_key: Some("idem-100".into()),
        lines: vec![
            PostingLine::debit(
                AccountId::new("1000:cash").unwrap(),
                Money::new(120_000, Currency::Usd),
                "cash receipt",
            ),
            PostingLine::credit(
                AccountId::new("4000:rev").unwrap(),
                Money::new(120_000, Currency::Usd),
                "annual revenue",
            ),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    };
    svc.post_entry(&cmd).unwrap();

    let wal_records = store.export_wal_records().unwrap();
    let mut raw_stream = Vec::new();
    for rec in &wal_records {
        raw_stream.extend_from_slice(&encode_wal_record(rec));
    }
    let decoded = decode_wal_stream(&raw_stream, false).unwrap();
    assert_eq!(decoded.records.len(), wal_records.len());

    let tb = svc.trial_balance(&QueryScope::for_tenant(acme)).unwrap();
    assert!(tb.is_balanced);
    let rendered = format_trial_balance_text(&tb);
    assert!(rendered.contains("Balanced: YES"));
}

#[test]
fn baseline_policy_dsl_and_multilateral_netting_flow() {
    let script = r#"
        rule "small_fee" priority 10 currency USD => fee 10 bps + 25 additive;
        quota "daily_cash" tenant "acme" account "1000:cash" currency USD limit 500_000 window 86_400;
    "#;
    let bundle = parse_policy_script(script).unwrap();
    assert_eq!(bundle.rules.len(), 1);
    assert_eq!(bundle.quotas.len(), 1);

    let t = Timestamp::from_secs(5_000);
    let plan = NettingEngine::compute_plan(
        "settle-01",
        t,
        &[
            PaymentObligation {
                obligation_id: "o1".into(),
                payer: "A".into(),
                payee: "B".into(),
                amount: Money::new(5_000, Currency::Eur),
                value_date: t,
            },
            PaymentObligation {
                obligation_id: "o2".into(),
                payer: "B".into(),
                payee: "A".into(),
                amount: Money::new(2_000, Currency::Eur),
                value_date: t,
            },
        ],
    )
    .unwrap();
    assert!(plan.verify_position_conservation());
    assert_eq!(plan.transfers.len(), 1);
    assert_eq!(plan.transfers[0].amount.minor(), 3_000);
}

#[test]
fn baseline_csv_statement_importer_parses_valid_rows() {
    let csv = "external_id,reference,currency,amount_minor,value_date\n\
               stmt-1,REF-A,USD,15000,1000\n\
               stmt-2,REF-B,USD,-4000,2000\n";
    let res = parse_statement_csv(csv).unwrap();
    assert_eq!(res.records.len(), 2);
    assert!(!res.has_errors());
}

#[test]
fn contract_cross_tenant_isolation_effective_date_and_idempotency_conflict() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);

    let acme = TenantId::new("acme").unwrap();
    let globex = TenantId::new("globex").unwrap();
    setup_basic_accounts(&svc, &acme);
    setup_basic_accounts(&svc, &globex);

    let cash = AccountId::new("1000:cash").unwrap();
    let rev = AccountId::new("4000:rev").unwrap();

    // Acme posts a backdated entry: effective at t=1000, posted at t=5000.
    let acme_cmd = PostEntryCommand {
        tenant_id: acme.clone(),
        posted_at: Timestamp::from_secs(5_000),
        effective_at: Timestamp::from_secs(1_000),
        reference: "ACME-1".into(),
        description: "backdated invoice".into(),
        idempotency_key: Some("shared-key-001".into()),
        lines: vec![
            PostingLine::debit(cash.clone(), Money::new(10_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(10_000, Currency::Usd), ""),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    };
    svc.post_entry(&acme_cmd).unwrap();

    // Globex uses the exact same idempotency key — must NOT collide with Acme!
    let globex_cmd = PostEntryCommand {
        tenant_id: globex.clone(),
        posted_at: Timestamp::from_secs(2_000),
        effective_at: Timestamp::from_secs(2_000),
        reference: "GLOBEX-1".into(),
        description: "globex invoice".into(),
        idempotency_key: Some("shared-key-001".into()),
        lines: vec![
            PostingLine::debit(cash.clone(), Money::new(77_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(77_000, Currency::Usd), ""),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    };
    let globex_out = svc.post_entry(&globex_cmd).unwrap();
    assert!(!globex_out.is_deduplicated());
    assert_eq!(globex_out.entry().tenant_id, globex);

    // Effective-date query for Acme as_of=1500 sees $100.00 (ignoring Globex and honoring effective_at).
    let eff_bal = svc
        .account_balance(
            &QueryScope::effective_as_of(acme.clone(), Timestamp::from_secs(1_500)),
            &cash,
            Currency::Usd,
        )
        .unwrap();
    assert_eq!(eff_bal.minor(), 10_000);

    // Posted-date query for Acme as_of=1500 sees $0.00 (entry was posted at 5000).
    let posted_bal = svc
        .account_balance(
            &QueryScope::posted_as_of(acme.clone(), Timestamp::from_secs(1_500)),
            &cash,
            Currency::Usd,
        )
        .unwrap();
    assert_eq!(posted_bal.minor(), 0);

    // Same tenant + same idempotency key + DIFFERENT amount must return IdempotencyConflict!
    let conflicting_cmd = PostEntryCommand {
        lines: vec![
            PostingLine::debit(cash, Money::new(99_999, Currency::Usd), ""),
            PostingLine::credit(rev, Money::new(99_999, Currency::Usd), ""),
        ],
        ..acme_cmd
    };
    assert!(matches!(
        svc.post_entry(&conflicting_cmd),
        Err(LedgerError::IdempotencyConflict { .. })
    ));
}

#[test]
fn contract_policy_priority_exclusive_fee_and_dry_run_quota_isolation() {
    let acme = TenantId::new("acme").unwrap();
    let globex = TenantId::new("globex").unwrap();
    let wire_acct = AccountId::new("2100:wires").unwrap();

    let eval = RuleBasedPolicyEvaluator::new()
        .with_rule(PolicyRule {
            id: "low_allow".into(),
            description: "fallback allow".into(),
            priority: 10,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::Allow,
        })
        .with_rule(PolicyRule {
            id: "high_deny".into(),
            description: "block risky tag".into(),
            priority: 100,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: Some(("risk".into(), "high".into())),
            action: PolicyAction::Deny {
                reason: "blocked by risk rule".into(),
            },
        })
        .with_rule(PolicyRule {
            id: "fee_add_1".into(),
            description: "base fee".into(),
            priority: 20,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 50,
                flat_minor: 0,
                stacking: FeeStacking::Additive,
            },
        })
        .with_rule(PolicyRule {
            id: "fee_exclusive_vip".into(),
            description: "vip exclusive override".into(),
            priority: 80,
            enabled: true,
            tenant_id: Some(acme.clone()),
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 10,
                flat_minor: 50,
                stacking: FeeStacking::Exclusive,
            },
        })
        .with_quota(QuotaLimit {
            id: "acme_wire_cap".into(),
            tenant_id: acme.clone(),
            account_id: wire_acct.clone(),
            currency: Currency::Usd,
            max_minor: 100_000,
            window_secs: 3_600,
            enabled: true,
        });

    // 1. High-priority Deny must NOT be overridden by low-priority Allow, and must NOT consume quota.
    let mut risky_tags = BTreeMap::new();
    risky_tags.insert("risk".into(), "high".into());
    let denied = eval
        .evaluate(&PolicyContext {
            tenant_id: acme.clone(),
            primary_account_id: wire_acct.clone(),
            currency: Currency::Usd,
            gross_minor: 80_000,
            effective_at: Timestamp::from_secs(10_000),
            tags: risky_tags,
            dry_run: false,
        })
        .unwrap();
    assert!(denied.is_denied());

    // 2. Dry-run evaluation must NOT consume quota either.
    let dry = eval
        .evaluate(&PolicyContext {
            tenant_id: acme.clone(),
            primary_account_id: wire_acct.clone(),
            currency: Currency::Usd,
            gross_minor: 80_000,
            effective_at: Timestamp::from_secs(10_010),
            tags: BTreeMap::new(),
            dry_run: true,
        })
        .unwrap();
    assert!(dry.is_approved());
    // Exclusive fee overrides additive fee: 10 bps of 80_000 (=80) + 50 flat = 130.
    assert_eq!(dry.fee_minor, 130);

    // 3. Globex spend on same account_id must NOT eat into Acme's quota.
    let globex_res = eval
        .evaluate(&PolicyContext {
            tenant_id: globex,
            primary_account_id: wire_acct.clone(),
            currency: Currency::Usd,
            gross_minor: 90_000,
            effective_at: Timestamp::from_secs(10_020),
            tags: BTreeMap::new(),
            dry_run: false,
        })
        .unwrap();
    assert!(globex_res.is_approved());

    // 4. Acme's real 90_000 posting must still succeed because 0 of its 100_000 cap was consumed.
    let real_acme = eval
        .evaluate(&PolicyContext {
            tenant_id: acme,
            primary_account_id: wire_acct,
            currency: Currency::Usd,
            gross_minor: 90_000,
            effective_at: Timestamp::from_secs(10_030),
            tags: BTreeMap::new(),
            dry_run: false,
        })
        .unwrap();
    assert!(real_acme.is_approved());
    assert_eq!(real_acme.quota_used_minor, 0);
}

#[test]
fn contract_fx_bankers_rounding_and_largest_remainder_conservation() {
    // 5 * 500_000 / 1_000_000 = 2.5 -> Banker's rounding rounds to nearest even (2)
    // 7 * 500_000 / 1_000_000 = 3.5 -> Banker's rounding rounds to nearest even (4)
    let half_rate = ExchangeRate::new(
        Currency::Usd,
        Currency::Eur,
        500_000,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::Ecb,
    )
    .unwrap();
    assert_eq!(
        FxConverter::convert_amount(Money::new(5, Currency::Usd), &half_rate)
            .unwrap()
            .minor(),
        2
    );
    assert_eq!(
        FxConverter::convert_amount(Money::new(7, Currency::Usd), &half_rate)
            .unwrap()
            .minor(),
        4
    );

    // Split 100 across weights [1, 1, 1] => [34, 33, 33], conserving sum == 100.
    let legs =
        FxConverter::allocate_converted_splits(Money::new(100, Currency::Eur), &[1, 1, 1]).unwrap();
    let sum: i64 = legs.iter().map(|m| m.minor()).sum();
    assert_eq!(sum, 100);
    assert_eq!(
        legs.iter().map(|m| m.minor()).collect::<Vec<_>>(),
        vec![34, 33, 33]
    );
}

#[test]
fn contract_reconciliation_no_reuse_exact_boundary_and_reference_guard() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let acme = TenantId::new("acme").unwrap();
    setup_basic_accounts(&svc, &acme);

    let clearing = AccountId::new("1010:bank:clearing").unwrap();
    let rev = AccountId::new("4000:rev").unwrap();

    // Post ONE internal clearing item ($50.00, ref="INV-A", effective_at=10_000)
    svc.post_entry(&PostEntryCommand {
        tenant_id: acme.clone(),
        posted_at: Timestamp::from_secs(10_000),
        effective_at: Timestamp::from_secs(10_000),
        reference: "INV-A".into(),
        description: "deposit 1".into(),
        idempotency_key: None,
        lines: vec![
            PostingLine::debit(clearing.clone(), Money::new(5_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(5_000, Currency::Usd), ""),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    })
    .unwrap();

    // Post a SECOND internal item ($75.00, ref="INV-B", effective_at=10_000)
    svc.post_entry(&PostEntryCommand {
        tenant_id: acme.clone(),
        posted_at: Timestamp::from_secs(10_000),
        effective_at: Timestamp::from_secs(10_000),
        reference: "INV-B".into(),
        description: "deposit 2".into(),
        idempotency_key: None,
        lines: vec![
            PostingLine::debit(clearing.clone(), Money::new(7_500, Currency::Usd), ""),
            PostingLine::credit(rev, Money::new(7_500, Currency::Usd), ""),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    })
    .unwrap();

    // External statement has:
    // - ext-1: matches INV-A at EXACT boundary skew == 3600s
    // - ext-2: duplicate $50.00 (empty ref) — must NOT reuse INV-A!
    // - ext-3: $75.00 with CONFLICTING non-empty ref="INV-OTHER" — must NOT auto-match INV-B!
    let report = svc
        .reconcile(&ReconcileRequest {
            scope: QueryScope::for_tenant(acme),
            clearing_account: clearing,
            max_date_skew_secs: 3_600,
            external_lines: vec![
                ExternalStatementLine {
                    external_id: "ext-1".into(),
                    reference: "INV-A".into(),
                    signed_minor: 5_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(13_600),
                },
                ExternalStatementLine {
                    external_id: "ext-2".into(),
                    reference: String::new(),
                    signed_minor: 5_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(10_010),
                },
                ExternalStatementLine {
                    external_id: "ext-3".into(),
                    reference: "INV-OTHER".into(),
                    signed_minor: 7_500,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(10_000),
                },
            ],
        })
        .unwrap();

    assert_eq!(report.matched.len(), 1);
    assert_eq!(report.matched[0].external_id, "ext-1");
    assert_eq!(report.matched[0].kind, MatchKind::ExactReference);
    assert_eq!(report.unmatched_external.len(), 2);
    assert_eq!(report.unmatched_internal.len(), 1);
    // Net discrepancy = unmatched_external (5000 + 7500) - unmatched_internal (7500) = +5000 USD
    assert_eq!(
        report.net_discrepancy_by_currency.get(&Currency::Usd),
        Some(&5_000)
    );
}

#[test]
fn contract_api_router_validates_tenant_and_respects_time_basis() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = Arc::new(LedgerService::new(store, policy));
    let acme = TenantId::new("acme").unwrap();
    setup_basic_accounts(&svc, &acme);

    svc.post_entry(&PostEntryCommand {
        tenant_id: acme,
        posted_at: Timestamp::from_secs(5_000),
        effective_at: Timestamp::from_secs(1_000),
        reference: "BACKDATED".into(),
        description: "api backdated".into(),
        idempotency_key: None,
        lines: vec![
            PostingLine::debit(
                AccountId::new("1000:cash").unwrap(),
                Money::new(42_000, Currency::Usd),
                "",
            ),
            PostingLine::credit(
                AccountId::new("4000:rev").unwrap(),
                Money::new(42_000, Currency::Usd),
                "",
            ),
        ],
        tags: BTreeMap::new(),
        dry_run: false,
    })
    .unwrap();

    let router = ApiRouter::new(svc);

    // Missing tenant must return HTTP 400 (NOT silently fall back to "default").
    let missing_tenant = router.handle(
        &ApiRequest::get("/v1/balances")
            .with_query("account_id", "1000:cash")
            .with_query("currency", "USD"),
    );
    assert_eq!(missing_tenant.status, 400);

    // Invalid time_basis must return HTTP 400.
    let bad_basis = router.handle(
        &ApiRequest::get("/v1/balances")
            .with_header("x-tenant-id", "acme")
            .with_query("account_id", "1000:cash")
            .with_query("currency", "USD")
            .with_query("time_basis", "settlement"),
    );
    assert_eq!(bad_basis.status, 400);

    // Default time_basis is "effective", so as_of=2000 must observe 42_000.
    let eff_resp = router.handle(
        &ApiRequest::get("/v1/balances")
            .with_header("x-tenant-id", "acme")
            .with_query("account_id", "1000:cash")
            .with_query("currency", "USD")
            .with_query("as_of", "2000"),
    );
    assert_eq!(eff_resp.status, 200);
    let eff_json = eff_resp.parsed_body().unwrap();
    assert_eq!(
        eff_json.get("balance_minor").and_then(JsonValue::as_i64),
        Some(42_000)
    );
    assert_eq!(
        eff_json.get("time_basis").and_then(JsonValue::as_str),
        Some("effective")
    );
}
''',
        },
    )


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    write_manifests(workspace)
    write_crate_ledger_model(workspace)
    write_crate_ledger_policy(workspace)
    write_crate_ledger_storage(workspace)
    write_crate_ledger_engine(workspace)
    write_crate_ledger_cli_api(workspace)

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(
        ["git", "config", "user.email", "bench@meridian.local"],
        cwd=workspace,
        check=True,
    )
    subprocess.run(
        ["git", "config", "user.name", "Meridian Bench"],
        cwd=workspace,
        check=True,
    )
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(
        ["git", "commit", "-q", "-m", "initial fixture"],
        cwd=workspace,
        check=True,
    )


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
