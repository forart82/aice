#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO17_rust_enterprise_workspace_refactor."""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 53
HIDDEN_TESTS_EXPECTED = 14
MIN_NEW_TESTS = 2

HIDDEN_CONTRACT_TEST_RS = r'''
//! Independent anti-tamper hidden contract test suite for Meridian Ledger.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;

use ledger_cli_api::{ApiRequest, ApiRouter, JsonValue};
use ledger_engine::{
    ExternalStatementLine, FxConverter, LedgerService, MatchKind, PeriodCloseManager,
    FiscalPeriod, ReconcileRequest,
};
use ledger_model::{
    Account, AccountId, AccountType, Currency, DecisionOutcome, EntryId, EntryStatus,
    ExchangeRate, FeeStacking, JournalEntry, LedgerError, Money, PolicyAction, PolicyContext,
    PolicyRule, PostEntryCommand, PostOutcome, PostingLine, QueryScope, QuotaLimit,
    RateQuoteSource, TenantId, Timestamp,
};
use ledger_policy::{PolicyEvaluator, RuleBasedPolicyEvaluator};
use ledger_storage::{
    decode_wal_stream, encode_wal_record, InMemoryLedgerStore, LedgerStore,
};

fn seed_tenant_accounts(
    svc: &LedgerService<InMemoryLedgerStore, RuleBasedPolicyEvaluator>,
    tenant: &TenantId,
) {
    let defs = [
        ("1000:cash", "Operating Cash", AccountType::Asset, Currency::Usd),
        ("1000:cash:eur", "Euro Cash", AccountType::Asset, Currency::Eur),
        ("1010:bank:clearing", "Clearing", AccountType::Asset, Currency::Usd),
        ("2100:wires", "Wire Clearing", AccountType::Liability, Currency::Usd),
        ("3200:retained", "Retained Earnings", AccountType::Equity, Currency::Usd),
        ("4000:rev", "Revenue", AccountType::Revenue, Currency::Usd),
        ("4000:rev:eur", "Revenue EUR", AccountType::Revenue, Currency::Eur),
        ("4010:merchant", "Merchant Payable", AccountType::Liability, Currency::Eur),
        ("4020:platform", "Platform Fee", AccountType::Revenue, Currency::Eur),
        ("4030:tax", "Tax Reserve", AccountType::Liability, Currency::Eur),
        ("5000:exp", "Expenses", AccountType::Expense, Currency::Usd),
    ];
    for (id, name, kind, ccy) in defs {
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

fn balanced_cmd(
    tenant: &TenantId,
    dr: &str,
    cr: &str,
    minor: i64,
    ccy: Currency,
    posted_at: u64,
    effective_at: u64,
    reference: &str,
    idem: Option<&str>,
    dry_run: bool,
) -> PostEntryCommand {
    PostEntryCommand {
        tenant_id: tenant.clone(),
        posted_at: Timestamp::from_secs(posted_at),
        effective_at: Timestamp::from_secs(effective_at),
        reference: reference.to_string(),
        description: format!("test entry {reference}"),
        idempotency_key: idem.map(str::to_string),
        lines: vec![
            PostingLine::debit(AccountId::new(dr).unwrap(), Money::new(minor, ccy), ""),
            PostingLine::credit(AccountId::new(cr).unwrap(), Money::new(minor, ccy), ""),
        ],
        tags: BTreeMap::new(),
        dry_run,
    }
}

#[test]
fn hidden_ledger_store_trait_object_and_wal_replay_tenant_isolation() {
    let raw_store = InMemoryLedgerStore::new();
    let t_a = TenantId::new("tenant-a").unwrap();
    let t_b = TenantId::new("tenant-b").unwrap();
    let cash = AccountId::new("1000:cash").unwrap();
    let rev = AccountId::new("4000:rev").unwrap();

    for t in [&t_a, &t_b] {
        raw_store
            .create_account(Account::new(
                cash.clone(),
                t.clone(),
                "Cash",
                AccountType::Asset,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();
        raw_store
            .create_account(Account::new(
                rev.clone(),
                t.clone(),
                "Rev",
                AccountType::Revenue,
                Currency::Usd,
                Timestamp::from_secs(1),
            ))
            .unwrap();
    }

    let e_a = JournalEntry {
        id: EntryId::new("je-a-1"),
        sequence_no: 0,
        tenant_id: t_a.clone(),
        posted_at: Timestamp::from_secs(500),
        effective_at: Timestamp::from_secs(100),
        reference: "A1".into(),
        description: "a".into(),
        idempotency_key: Some("idem-shared".into()),
        lines: vec![
            PostingLine::debit(cash.clone(), Money::new(11_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(11_000, Currency::Usd), ""),
        ],
        status: EntryStatus::Posted,
        fee_minor: 0,
        applied_rules: Vec::new(),
        tags: BTreeMap::new(),
        payload_fingerprint: 111,
    };
    let e_b = JournalEntry {
        id: EntryId::new("je-b-1"),
        sequence_no: 0,
        tenant_id: t_b.clone(),
        posted_at: Timestamp::from_secs(200),
        effective_at: Timestamp::from_secs(200),
        reference: "B1".into(),
        description: "b".into(),
        idempotency_key: Some("idem-shared".into()),
        lines: vec![
            PostingLine::debit(cash.clone(), Money::new(22_000, Currency::Usd), ""),
            PostingLine::credit(rev.clone(), Money::new(22_000, Currency::Usd), ""),
        ],
        status: EntryStatus::Posted,
        fee_minor: 0,
        applied_rules: Vec::new(),
        tags: BTreeMap::new(),
        payload_fingerprint: 222,
    };
    raw_store.append_entry(e_a).unwrap();
    raw_store.append_entry(e_b).unwrap();

    // Exercise trait object directly with refactored signatures.
    let wal_records = raw_store.export_wal_records().unwrap();
    let mut wal_bytes = Vec::new();
    for rec in &wal_records {
        wal_bytes.extend_from_slice(&encode_wal_record(rec));
    }
    let decoded = decode_wal_stream(&wal_bytes, false).unwrap();
    let replayed = InMemoryLedgerStore::from_wal_records(&decoded.records).unwrap();

    let dyn_store: Box<dyn LedgerStore> = Box::new(replayed);
    let found_a = dyn_store
        .find_by_idempotency_key(&t_a, "idem-shared")
        .unwrap()
        .expect("tenant A key must survive WAL replay");
    let found_b = dyn_store
        .find_by_idempotency_key(&t_b, "idem-shared")
        .unwrap()
        .expect("tenant B key must survive WAL replay");
    assert_eq!(found_a.id.as_str(), "je-a-1");
    assert_eq!(found_b.id.as_str(), "je-b-1");

    let bal_a_eff = dyn_store
        .account_balance(
            &QueryScope::effective_as_of(t_a.clone(), Timestamp::from_secs(150)),
            &cash,
            Currency::Usd,
        )
        .unwrap();
    assert_eq!(bal_a_eff.minor(), 11_000);

    let bal_a_post = dyn_store
        .account_balance(
            &QueryScope::posted_as_of(t_a.clone(), Timestamp::from_secs(150)),
            &cash,
            Currency::Usd,
        )
        .unwrap();
    assert_eq!(bal_a_post.minor(), 0);

    let list_b = dyn_store
        .list_entries(&QueryScope::for_tenant(t_b), Some(&cash))
        .unwrap();
    assert_eq!(list_b.len(), 1);
    assert_eq!(list_b[0].id.as_str(), "je-b-1");
}

#[test]
fn hidden_concurrent_multi_tenant_posting_and_isolation() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = Arc::new(LedgerService::new(store, policy));

    let t1 = TenantId::new("north").unwrap();
    let t2 = TenantId::new("south").unwrap();
    seed_tenant_accounts(&svc, &t1);
    seed_tenant_accounts(&svc, &t2);

    thread::scope(|s| {
        for (tenant, base_amt) in [(&t1, 1_000_i64), (&t2, 3_000_i64)] {
            for worker in 0..2_u64 {
                let svc_ref = Arc::clone(&svc);
                let tenant_owned = tenant.clone();
                s.spawn(move || {
                    for i in 0..15_u64 {
                        let key = format!("w{worker}-k{i}");
                        let cmd = balanced_cmd(
                            &tenant_owned,
                            "1000:cash",
                            "4000:rev",
                            base_amt,
                            Currency::Usd,
                            1_000 + i,
                            1_000 + i,
                            &key,
                            Some(&key),
                            false,
                        );
                        let first = svc_ref.post_entry(&cmd).unwrap();
                        assert!(!first.is_deduplicated());
                        let dup = svc_ref.post_entry(&cmd).unwrap();
                        assert!(dup.is_deduplicated());
                    }
                });
            }
        }
    });

    let cash = AccountId::new("1000:cash").unwrap();
    let b1 = svc
        .account_balance(&QueryScope::for_tenant(t1), &cash, Currency::Usd)
        .unwrap();
    let b2 = svc
        .account_balance(&QueryScope::for_tenant(t2), &cash, Currency::Usd)
        .unwrap();
    assert_eq!(b1.minor(), 30 * 1_000);
    assert_eq!(b2.minor(), 30 * 3_000);
}

#[test]
fn hidden_effective_vs_posted_exact_inclusive_boundary_and_sort_order() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let t = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &t);

    // Entry 1: posted=300, effective=200
    svc.post_entry(&balanced_cmd(
        &t,
        "1000:cash",
        "4000:rev",
        100,
        Currency::Usd,
        300,
        200,
        "E1",
        None,
        false,
    ))
    .unwrap();
    // Entry 2: posted=100, effective=200 (same effective_at as E1, later sequence_no)
    svc.post_entry(&balanced_cmd(
        &t,
        "1000:cash",
        "4000:rev",
        200,
        Currency::Usd,
        100,
        200,
        "E2",
        None,
        false,
    ))
    .unwrap();
    // Entry 3: posted=200, effective=100 (earliest effective_at)
    svc.post_entry(&balanced_cmd(
        &t,
        "1000:cash",
        "4000:rev",
        400,
        Currency::Usd,
        200,
        100,
        "E3",
        None,
        false,
    ))
    .unwrap();

    // Effective cutoff inclusive at 200: sees E3 (eff 100), E1 (eff 200, seq 1), E2 (eff 200, seq 2).
    let eff = svc
        .list_entries(
            &QueryScope::effective_as_of(t.clone(), Timestamp::from_secs(200)),
            None,
        )
        .unwrap();
    let eff_refs: Vec<&str> = eff.iter().map(|e| e.reference.as_str()).collect();
    assert_eq!(eff_refs, vec!["E3", "E1", "E2"]);

    // Posted cutoff inclusive at 200: sees E2 (post 100), E3 (post 200), excludes E1 (post 300).
    let posted = svc
        .list_entries(
            &QueryScope::posted_as_of(t, Timestamp::from_secs(200)),
            None,
        )
        .unwrap();
    let posted_refs: Vec<&str> = posted.iter().map(|e| e.reference.as_str()).collect();
    assert_eq!(posted_refs, vec!["E2", "E3"]);
}

#[test]
fn hidden_policy_descending_priority_tiebreak_and_pending_approval() {
    let eval = RuleBasedPolicyEvaluator::new()
        .with_rule(PolicyRule {
            id: "z_allow".into(),
            description: "allow".into(),
            priority: 1,
            enabled: true,
            tenant_id: None,
            currency: None,
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::Allow,
        })
        .with_rule(PolicyRule {
            id: "b_approval".into(),
            description: "b".into(),
            priority: 50,
            enabled: true,
            tenant_id: None,
            currency: None,
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::RequireApproval {
                reason: "reason_b".into(),
            },
        })
        .with_rule(PolicyRule {
            id: "a_approval".into(),
            description: "a".into(),
            priority: 50,
            enabled: true,
            tenant_id: None,
            currency: None,
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::RequireApproval {
                reason: "reason_a".into(),
            },
        });

    let ctx = PolicyContext {
        tenant_id: TenantId::new("acme").unwrap(),
        primary_account_id: AccountId::new("1000:cash").unwrap(),
        currency: Currency::Usd,
        gross_minor: 5_000,
        effective_at: Timestamp::from_secs(100),
        tags: BTreeMap::new(),
        dry_run: false,
    };
    let verdict = eval.evaluate(&ctx).unwrap();
    assert_eq!(
        verdict.matched_rule_ids,
        vec!["a_approval", "b_approval", "z_allow"]
    );
    assert_eq!(
        verdict.outcome,
        DecisionOutcome::PendingApproval {
            reason: "reason_a".into()
        }
    );
}

#[test]
fn hidden_policy_additive_vs_exclusive_fee_stacking() {
    let base_eval = RuleBasedPolicyEvaluator::new()
        .with_rule(PolicyRule {
            id: "add_a".into(),
            description: "a".into(),
            priority: 30,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 25,
                flat_minor: 100,
                stacking: FeeStacking::Additive,
            },
        })
        .with_rule(PolicyRule {
            id: "add_b".into(),
            description: "b".into(),
            priority: 10,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 15,
                flat_minor: 50,
                stacking: FeeStacking::Additive,
            },
        });

    let ctx = PolicyContext {
        tenant_id: TenantId::new("acme").unwrap(),
        primary_account_id: AccountId::new("1000:cash").unwrap(),
        currency: Currency::Usd,
        gross_minor: 100_000,
        effective_at: Timestamp::from_secs(100),
        tags: BTreeMap::new(),
        dry_run: false,
    };
    // Additive: (250 + 100) + (150 + 50) = 550
    assert_eq!(base_eval.evaluate(&ctx).unwrap().fee_minor, 550);

    // Add two exclusive fees at priority 60 ("excl_b") and 60 ("excl_a") -> "excl_a" wins by id tie-break!
    let excl_eval = base_eval
        .with_rule(PolicyRule {
            id: "excl_b".into(),
            description: "eb".into(),
            priority: 60,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 5,
                flat_minor: 999,
                stacking: FeeStacking::Exclusive,
            },
        })
        .with_rule(PolicyRule {
            id: "excl_a".into(),
            description: "ea".into(),
            priority: 60,
            enabled: true,
            tenant_id: None,
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: None,
            action: PolicyAction::ApplyFee {
                bps: 10,
                flat_minor: 20,
                stacking: FeeStacking::Exclusive,
            },
        });
    // excl_a: 10 bps of 100_000 (=100) + 20 = 120
    assert_eq!(excl_eval.evaluate(&ctx).unwrap().fee_minor, 120);
}

#[test]
fn hidden_policy_rolling_quota_half_open_window_and_future_exclusion() {
    let t = TenantId::new("acme").unwrap();
    let acct = AccountId::new("2100:wires").unwrap();
    let eval = RuleBasedPolicyEvaluator::new()
        .with_rule(PolicyRule {
            id: "hold_review".into(),
            description: "review tagged".into(),
            priority: 40,
            enabled: true,
            tenant_id: Some(t.clone()),
            currency: Some(Currency::Usd),
            account_prefix: None,
            min_amount_minor: None,
            max_amount_minor: None,
            required_tag: Some(("hold".into(), "yes".into())),
            action: PolicyAction::RequireApproval {
                reason: "manual review".into(),
            },
        })
        .with_quota(QuotaLimit {
            id: "cap_100s".into(),
            tenant_id: t.clone(),
            account_id: acct.clone(),
            currency: Currency::Usd,
            max_minor: 1_000,
            window_secs: 100,
            enabled: true,
        });

    // 1. Approved 600 at t=1000
    let v1 = eval
        .evaluate(&PolicyContext {
            tenant_id: t.clone(),
            primary_account_id: acct.clone(),
            currency: Currency::Usd,
            gross_minor: 600,
            effective_at: Timestamp::from_secs(1_000),
            tags: BTreeMap::new(),
            dry_run: false,
        })
        .unwrap();
    assert!(v1.is_approved());

    // 2. PendingApproval at t=1010 must NOT consume quota
    let mut hold_tags = BTreeMap::new();
    hold_tags.insert("hold".into(), "yes".into());
    let v_pending = eval
        .evaluate(&PolicyContext {
            tenant_id: t.clone(),
            primary_account_id: acct.clone(),
            currency: Currency::Usd,
            gross_minor: 350,
            effective_at: Timestamp::from_secs(1_010),
            tags: hold_tags,
            dry_run: false,
        })
        .unwrap();
    assert!(v_pending.is_pending_approval());
    assert_eq!(
        eval.recorded_quota_usage(&t, &acct, Currency::Usd, Timestamp::from_secs(1_010), 100),
        600
    );

    // 3. At t=1099 (age=99 < 100): 600 is still active -> 500 would exceed 1000 -> Denied!
    let v_deny = eval
        .evaluate(&PolicyContext {
            tenant_id: t.clone(),
            primary_account_id: acct.clone(),
            currency: Currency::Usd,
            gross_minor: 500,
            effective_at: Timestamp::from_secs(1_099),
            tags: BTreeMap::new(),
            dry_run: false,
        })
        .unwrap();
    assert!(v_deny.is_denied());

    // 4. At exact boundary t=1100 (1100 - 1000 == 100, NOT < 100): t=1000 event expired! 900 succeeds!
    let v_boundary = eval
        .evaluate(&PolicyContext {
            tenant_id: t.clone(),
            primary_account_id: acct.clone(),
            currency: Currency::Usd,
            gross_minor: 900,
            effective_at: Timestamp::from_secs(1_100),
            tags: BTreeMap::new(),
            dry_run: false,
        })
        .unwrap();
    assert!(v_boundary.is_approved());
    assert_eq!(v_boundary.quota_used_minor, 0);

    // 5. Future event (t=1100) must NOT count in an earlier query at t=1050!
    assert_eq!(
        eval.recorded_quota_usage(&t, &acct, Currency::Usd, Timestamp::from_secs(1_050), 100),
        600
    );
}

#[test]
fn hidden_fx_bankers_rounding_negative_and_high_precision_i128() {
    let half = ExchangeRate::new(
        Currency::Usd,
        Currency::Eur,
        500_000,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::Ecb,
    )
    .unwrap();
    // Positive & negative half-to-even ties
    assert_eq!(
        FxConverter::convert_amount(Money::new(-5, Currency::Usd), &half)
            .unwrap()
            .minor(),
        -2
    );
    assert_eq!(
        FxConverter::convert_amount(Money::new(-7, Currency::Usd), &half)
            .unwrap()
            .minor(),
        -4
    );

    // Precision beyond f64 53-bit significand (2^53 + 3 = 9_007_199_254_740_995) at rate 1.000000
    // with slight rate 1_000_001 would lose precision in f64; test exact i128!
    let big: i64 = 9_007_199_254_740_995;
    let exact_one_plus = ExchangeRate::new(
        Currency::Usd,
        Currency::Eur,
        1_000_000,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::MarketFeed,
    )
    .unwrap();
    assert_eq!(
        FxConverter::convert_amount(Money::new(big, Currency::Usd), &exact_one_plus)
            .unwrap()
            .minor(),
        big
    );

    // Large value where f64 loses last digit: 1_000_000_000_000_003 * 1_000_000 / 1_000_000
    // Test rate 1_000_001 on 10_000_000_000_000_000 (1e16): exact = 10_000_010_000_000_000
    let big2: i64 = 10_000_000_000_000_000;
    let tiny_spread = ExchangeRate::new(
        Currency::Usd,
        Currency::Eur,
        1_000_001,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::MarketFeed,
    )
    .unwrap();
    assert_eq!(
        FxConverter::convert_amount(Money::new(big2, Currency::Usd), &tiny_spread)
            .unwrap()
            .minor(),
        10_000_010_000_000_000
    );

    // Overflow beyond i64::MAX must return ArithmeticOverflow
    let huge_rate = ExchangeRate::new(
        Currency::Usd,
        Currency::Jpy,
        5_000_000,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::MarketFeed,
    )
    .unwrap();
    assert!(matches!(
        FxConverter::convert_amount(Money::new(i64::MAX / 2, Currency::Usd), &huge_rate),
        Err(LedgerError::ArithmeticOverflow(_))
    ));
}

#[test]
fn hidden_fx_hamilton_split_conservation_prime_weights_and_negative_refunds() {
    // 100 across 7 equal weights: base=14 (sum=98), rem=2 each -> indices 0,1 get +1 => [15,15,14,14,14,14,14]
    let pos = FxConverter::allocate_converted_splits(
        Money::new(100, Currency::Eur),
        &[1, 1, 1, 1, 1, 1, 1],
    )
    .unwrap();
    assert_eq!(
        pos.iter().map(|m| m.minor()).collect::<Vec<_>>(),
        vec![15, 15, 14, 14, 14, 14, 14]
    );

    // Negative refund -100 across 7 equal weights => [-15, -15, -14, -14, -14, -14, -14]
    let neg = FxConverter::allocate_converted_splits(
        Money::new(-100, Currency::Eur),
        &[1, 1, 1, 1, 1, 1, 1],
    )
    .unwrap();
    assert_eq!(
        neg.iter().map(|m| m.minor()).collect::<Vec<_>>(),
        vec![-15, -15, -14, -14, -14, -14, -14]
    );

    // Uneven remainders: total=10, weights=[1, 2, 5] (sum=8):
    // exact = [10/8=1 r2, 20/8=2 r4, 50/8=6 r2] -> base sum = 9, residual = +1 -> index 1 has largest rem (4)!
    // => [1, 3, 6]
    let uneven =
        FxConverter::allocate_converted_splits(Money::new(10, Currency::Usd), &[1, 2, 5]).unwrap();
    assert_eq!(
        uneven.iter().map(|m| m.minor()).collect::<Vec<_>>(),
        vec![1, 3, 6]
    );

    // End-to-end FX split transfer into PostingEngine must post balanced entry without penny drop!
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let t = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &t);

    let rate = ExchangeRate::new(
        Currency::Usd,
        Currency::Eur,
        923_500,
        Timestamp::from_secs(0),
        None,
        RateQuoteSource::Ecb,
    )
    .unwrap();
    let out = svc
        .post_fx_split_transfer(
            &t,
            &AccountId::new("1000:cash:eur").unwrap(),
            &[
                (AccountId::new("4010:merchant").unwrap(), 1),
                (AccountId::new("4020:platform").unwrap(), 1),
                (AccountId::new("4030:tax").unwrap(), 1),
            ],
            Money::new(10_000, Currency::Usd),
            &rate,
            Timestamp::from_secs(500),
            Timestamp::from_secs(500),
            "FX-PAYOUT-1",
        )
        .unwrap();
    assert!(out.entry().validate_balanced().is_ok());
    let tb = svc.trial_balance(&QueryScope::for_tenant(t)).unwrap();
    assert!(tb.is_balanced);
}

#[test]
fn hidden_posting_idempotency_dedup_conflict_and_dry_run_non_mutation() {
    let t = TenantId::new("acme").unwrap();
    let cash = AccountId::new("1000:cash").unwrap();
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(
        RuleBasedPolicyEvaluator::new().with_quota(QuotaLimit {
            id: "cash_cap".into(),
            tenant_id: t.clone(),
            account_id: cash.clone(),
            currency: Currency::Usd,
            max_minor: 10_000,
            window_secs: 3_600,
            enabled: true,
        }),
    );
    let svc = LedgerService::new(store.clone(), policy.clone());
    seed_tenant_accounts(&svc, &t);

    // 1. Dry-run must NOT persist to store AND must NOT consume quota
    let dry_cmd = balanced_cmd(
        &t,
        "1000:cash",
        "4000:rev",
        8_000,
        Currency::Usd,
        1_000,
        1_000,
        "DRY-1",
        Some("k-dry"),
        true,
    );
    let dry_res = svc.post_entry(&dry_cmd).unwrap();
    assert!(dry_res.is_dry_run());
    assert_eq!(store.stats().unwrap().entry_count, 0);
    assert_eq!(
        policy.recorded_quota_usage(&t, &cash, Currency::Usd, Timestamp::from_secs(1_000), 3_600),
        0
    );

    // 2. Real post consumes 8_000 of 10_000 quota
    let real_cmd = PostEntryCommand {
        dry_run: false,
        idempotency_key: Some("k-real".into()),
        ..dry_cmd
    };
    let posted = svc.post_entry(&real_cmd).unwrap();
    assert!(matches!(posted, PostOutcome::Posted(_)));
    assert_eq!(store.stats().unwrap().entry_count, 1);

    // 3. Exact retry returns Deduplicated and does NOT double-charge quota (8000+8000 would exceed 10000!)
    let retry = svc.post_entry(&real_cmd).unwrap();
    assert!(retry.is_deduplicated());
    assert_eq!(retry.entry().id, posted.entry().id);
    assert_eq!(store.stats().unwrap().entry_count, 1);

    // 4. Different effective_at under same key must return IdempotencyConflict
    let diff_time = PostEntryCommand {
        effective_at: Timestamp::from_secs(2_000),
        ..real_cmd
    };
    assert!(matches!(
        svc.post_entry(&diff_time),
        Err(LedgerError::IdempotencyConflict { .. })
    ));
}

#[test]
fn hidden_reconcile_pass1_priority_and_deterministic_tiebreaking() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let t = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &t);

    let clearing = AccountId::new("1010:bank:clearing").unwrap();
    // Internal 1: $50, exact ref "REF-EXACT", effective=1000
    let int1 = svc
        .post_entry(&balanced_cmd(
            &t,
            "1010:bank:clearing",
            "4000:rev",
            5_000,
            Currency::Usd,
            1_000,
            1_000,
            "REF-EXACT",
            None,
            false,
        ))
        .unwrap()
        .into_entry();
    // Internal 2: $50, empty ref "", effective=1000
    let int2 = svc
        .post_entry(&balanced_cmd(
            &t,
            "1010:bank:clearing",
            "4000:rev",
            5_000,
            Currency::Usd,
            1_001,
            1_000,
            "",
            None,
            false,
        ))
        .unwrap()
        .into_entry();

    // External list puts empty-ref line FIRST and exact-ref line SECOND.
    // Pass 1 must pair ext-2 -> int1 FIRST, leaving int2 for ext-1 in Pass 2!
    let report = svc
        .reconcile(&ReconcileRequest {
            scope: QueryScope::for_tenant(t),
            clearing_account: clearing,
            max_date_skew_secs: 600,
            external_lines: vec![
                ExternalStatementLine {
                    external_id: "ext-1".into(),
                    reference: String::new(),
                    signed_minor: 5_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_000),
                },
                ExternalStatementLine {
                    external_id: "ext-2".into(),
                    reference: "REF-EXACT".into(),
                    signed_minor: 5_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_000),
                },
            ],
        })
        .unwrap();

    assert!(report.is_clean());
    assert_eq!(report.matched.len(), 2);
    // Ordered by external input index: ext-1 then ext-2
    assert_eq!(report.matched[0].external_id, "ext-1");
    assert_eq!(report.matched[0].entry_id, int2.id);
    assert_eq!(report.matched[0].kind, MatchKind::AmountAndWindow);
    assert_eq!(report.matched[1].external_id, "ext-2");
    assert_eq!(report.matched[1].entry_id, int1.id);
    assert_eq!(report.matched[1].kind, MatchKind::ExactReference);
}

#[test]
fn hidden_reconcile_multi_currency_signed_discrepancy_and_zero_skew() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let acme = TenantId::new("acme").unwrap();
    let other = TenantId::new("other").unwrap();
    seed_tenant_accounts(&svc, &acme);
    seed_tenant_accounts(&svc, &other);

    let clearing = AccountId::new("1010:bank:clearing").unwrap();
    // Other tenant's entry on same clearing account must NEVER appear in Acme's reconciliation!
    svc.post_entry(&balanced_cmd(
        &other,
        "1010:bank:clearing",
        "4000:rev",
        9_999,
        Currency::Usd,
        1_000,
        1_000,
        "OTHER-1",
        None,
        false,
    ))
    .unwrap();

    // Acme internal credit outflow on clearing: -3_000 USD (Credit 1010:bank:clearing)
    svc.post_entry(&balanced_cmd(
        &acme,
        "5000:exp",
        "1010:bank:clearing",
        3_000,
        Currency::Usd,
        1_000,
        1_000,
        "OUT-1",
        None,
        false,
    ))
    .unwrap();

    // Acme internal exact match at zero skew: +2_000 USD
    svc.post_entry(&balanced_cmd(
        &acme,
        "1010:bank:clearing",
        "4000:rev",
        2_000,
        Currency::Usd,
        1_000,
        1_000,
        "IN-EXACT",
        None,
        false,
    ))
    .unwrap();

    let report = svc
        .reconcile(&ReconcileRequest {
            scope: QueryScope::for_tenant(acme),
            clearing_account: clearing,
            max_date_skew_secs: 0,
            external_lines: vec![
                ExternalStatementLine {
                    external_id: "ext-match".into(),
                    reference: "IN-EXACT".into(),
                    signed_minor: 2_000,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_000),
                },
                ExternalStatementLine {
                    external_id: "ext-eur-unmatched".into(),
                    reference: "FX-9".into(),
                    signed_minor: -1_500,
                    currency: Currency::Eur,
                    value_date: Timestamp::from_secs(1_000),
                },
            ],
        })
        .unwrap();

    assert_eq!(report.matched.len(), 1);
    assert_eq!(report.unmatched_internal.len(), 1);
    assert_eq!(report.unmatched_external.len(), 1);
    // USD: ext_unmatched(0) - int_unmatched(-3000) = +3000
    assert_eq!(
        report.net_discrepancy_by_currency.get(&Currency::Usd),
        Some(&3_000)
    );
    // EUR: ext_unmatched(-1500) - int_unmatched(0) = -1500
    assert_eq!(
        report.net_discrepancy_by_currency.get(&Currency::Eur),
        Some(&-1_500)
    );
}

#[test]
fn hidden_reconcile_conflicting_non_empty_references_never_auto_match() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let t = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &t);

    let clearing = AccountId::new("1010:bank:clearing").unwrap();
    svc.post_entry(&balanced_cmd(
        &t,
        "1010:bank:clearing",
        "4000:rev",
        4_500,
        Currency::Usd,
        1_000,
        1_000,
        "INT-REF-1",
        None,
        false,
    ))
    .unwrap();
    svc.post_entry(&balanced_cmd(
        &t,
        "1010:bank:clearing",
        "4000:rev",
        6_500,
        Currency::Usd,
        1_000,
        1_000,
        "",
        None,
        false,
    ))
    .unwrap();

    let report = svc
        .reconcile(&ReconcileRequest {
            scope: QueryScope::for_tenant(t),
            clearing_account: clearing,
            max_date_skew_secs: 3_600,
            external_lines: vec![
                // Conflicting non-empty ref -> must stay unmatched
                ExternalStatementLine {
                    external_id: "ext-conflict".into(),
                    reference: "EXT-REF-999".into(),
                    signed_minor: 4_500,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_000),
                },
                // External has ref, internal has EMPTY ref -> allowed in Pass 2!
                ExternalStatementLine {
                    external_id: "ext-fallback".into(),
                    reference: "BANK-REF-7".into(),
                    signed_minor: 6_500,
                    currency: Currency::Usd,
                    value_date: Timestamp::from_secs(1_000),
                },
            ],
        })
        .unwrap();

    assert_eq!(report.matched.len(), 1);
    assert_eq!(report.matched[0].external_id, "ext-fallback");
    assert_eq!(report.matched[0].kind, MatchKind::AmountAndWindow);
    assert_eq!(report.unmatched_external.len(), 1);
    assert_eq!(report.unmatched_external[0].external_id, "ext-conflict");
}

#[test]
fn hidden_api_router_scope_endpoints_enforce_tenant_and_time_basis() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = Arc::new(LedgerService::new(store, policy));
    let acme = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &acme);

    let router = ApiRouter::new(svc);

    // Whitespace-only header must return 400
    let blank = router.handle(
        &ApiRequest::get("/v1/entries").with_header("x-tenant-id", "   "),
    );
    assert_eq!(blank.status, 400);

    // Post backdated entry via API with idempotency key
    let body = r#"{
        "posted_at": 8000,
        "effective_at": 2000,
        "reference": "API-BD",
        "idempotency_key": "api-k1",
        "lines": [
            {"account_id": "1000:cash", "side": "DR", "currency": "USD", "amount_minor": 15000},
            {"account_id": "4000:rev", "side": "CR", "currency": "USD", "amount_minor": 15000}
        ]
    }"#;
    let p1 = router.handle(&ApiRequest::post("/v1/entries", body).with_query("tenant_id", "acme"));
    assert_eq!(p1.status, 201);

    // Conflicting payload on same key -> HTTP 409
    let conflict_body = r#"{
        "posted_at": 8000,
        "effective_at": 2000,
        "reference": "API-BD",
        "idempotency_key": "api-k1",
        "lines": [
            {"account_id": "1000:cash", "side": "DR", "currency": "USD", "amount_minor": 99999},
            {"account_id": "4000:rev", "side": "CR", "currency": "USD", "amount_minor": 99999}
        ]
    }"#;
    let p2 = router.handle(
        &ApiRequest::post("/v1/entries", conflict_body).with_header("x-tenant-id", "acme"),
    );
    assert_eq!(p2.status, 409);

    // GET /v1/entries with time_basis=posted as_of=5000 -> count 0
    let r_posted = router.handle(
        &ApiRequest::get("/v1/entries")
            .with_header("x-tenant-id", "acme")
            .with_query("as_of", "5000")
            .with_query("time_basis", "posted"),
    );
    assert_eq!(r_posted.status, 200);
    assert_eq!(
        r_posted
            .parsed_body()
            .unwrap()
            .get("count")
            .and_then(JsonValue::as_i64),
        Some(0)
    );

    // GET /v1/trial-balance with time_basis=effective as_of=5000 -> balanced with rows
    let r_tb = router.handle(
        &ApiRequest::get("/v1/trial-balance")
            .with_header("x-tenant-id", "acme")
            .with_query("as_of", "5000")
            .with_query("time_basis", "effective"),
    );
    assert_eq!(r_tb.status, 200);
    let tb_json = r_tb.parsed_body().unwrap();
    assert_eq!(tb_json.get("balanced").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(
        tb_json
            .get("rows")
            .and_then(JsonValue::as_array)
            .map(<[JsonValue]>::len),
        Some(2)
    );
}

#[test]
fn hidden_trial_balance_and_period_close_with_backdated_effective_entries() {
    let store = Arc::new(InMemoryLedgerStore::new());
    let policy = Arc::new(RuleBasedPolicyEvaluator::new());
    let svc = LedgerService::new(store, policy);
    let t = TenantId::new("acme").unwrap();
    seed_tenant_accounts(&svc, &t);

    // Revenue effective in Q1 (t=1500) even though posted late in Q2 (t=3500)
    svc.post_entry(&balanced_cmd(
        &t,
        "1000:cash",
        "4000:rev",
        80_000,
        Currency::Usd,
        3_500,
        1_500,
        "LATE-Q1-REV",
        None,
        false,
    ))
    .unwrap();
    // Expense effective in Q1 (t=1800)
    svc.post_entry(&balanced_cmd(
        &t,
        "5000:exp",
        "1000:cash",
        25_000,
        Currency::Usd,
        1_800,
        1_800,
        "Q1-EXP",
        None,
        false,
    ))
    .unwrap();

    let q1_scope = QueryScope::effective_as_of(t.clone(), Timestamp::from_secs(2_000));
    let q1_entries = svc.list_entries(&q1_scope, None).unwrap();
    assert_eq!(q1_entries.len(), 2);

    let mut close_mgr = PeriodCloseManager::new();
    close_mgr
        .register_period(
            FiscalPeriod::open(
                "2025-Q1",
                t.clone(),
                "Q1",
                Timestamp::from_secs(1_000),
                Timestamp::from_secs(2_000),
            )
            .unwrap(),
        )
        .unwrap();

    let accounts = svc.list_accounts(&t).unwrap();
    let plan = close_mgr
        .build_closing_plan(
            &t,
            "2025-Q1",
            &AccountId::new("3200:retained").unwrap(),
            &accounts,
            &q1_entries,
            Timestamp::from_secs(3_600),
        )
        .unwrap();
    assert!(!plan.has_blockers());
    assert_eq!(plan.net_income_by_currency.get(&Currency::Usd), Some(&55_000));
    assert_eq!(plan.commands.len(), 1);
    svc.post_entry(&plan.commands[0]).unwrap();

    let final_tb = svc.trial_balance(&q1_scope).unwrap();
    assert!(final_tb.is_balanced);
}
'''


def _parse_cargo_test_counts(output: str) -> tuple[int, int]:
    passed = 0
    failed = 0
    for m in re.finditer(
        r"test result:\s+(?:ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;",
        output,
    ):
        passed += int(m.group(1))
        failed += int(m.group(2))
    return passed, failed


def _count_new_tests_via_git(workspace: Path) -> int:
    """Count net added #[test] attributes relative to initial fixture commit + untracked .rs files."""
    if not (workspace / ".git").exists():
        return 0
    root_proc = subprocess.run(
        ["git", "rev-list", "--max-parents=0", "HEAD"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=15,
    )
    base_rev = root_proc.stdout.strip().splitlines()[0] if root_proc.returncode == 0 and root_proc.stdout.strip() else "HEAD"

    diff_proc = subprocess.run(
        ["git", "diff", base_rev, "--", "*.rs"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=15,
    )
    added = 0
    removed = 0
    if diff_proc.returncode == 0:
        for line in diff_proc.stdout.splitlines():
            if line.startswith("+++") or line.startswith("---"):
                continue
            if line.startswith("+") and re.match(r"^\+\s*#\[test\]", line):
                added += 1
            elif line.startswith("-") and re.match(r"^-\s*#\[test\]", line):
                removed += 1

    untracked_proc = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "--", "*.rs"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=15,
    )
    if untracked_proc.returncode == 0:
        for rel in untracked_proc.stdout.splitlines():
            rel = rel.strip()
            if not rel:
                continue
            fpath = workspace / rel
            if fpath.is_file():
                for line in fpath.read_text(encoding="utf-8", errors="ignore").splitlines():
                    if re.match(r"^\s*#\[test\]", line):
                        added += 1

    return max(0, added - removed)


def _run_clippy(sandbox: Path, env: dict[str, str]) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        [
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--offline",
            "--message-format=json",
            "--",
            "-D",
            "warnings",
        ],
        cwd=sandbox,
        env=env,
        capture_output=True,
        text=True,
        timeout=180,
    )
    warnings = 0
    errs: list[str] = []
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if obj.get("reason") != "compiler-message":
            continue
        msg = obj.get("message") or {}
        level = msg.get("level", "")
        text = msg.get("message", "")
        if level in ("warning", "error"):
            if text.startswith("aborting due to") or text.startswith("could not compile"):
                continue
            if re.search(r"warnings? emitted$", text):
                continue
            warnings += 1
            if len(errs) < 6:
                code = (msg.get("code") or {}).get("code") or level
                errs.append(f"clippy:{code}: {text}")
    lint_ok = proc.returncode == 0 and warnings == 0
    if not lint_ok and warnings == 0:
        warnings = 1
        errs.append(f"clippy exited {proc.returncode}: {(proc.stderr or '').strip()[:240]}")
    return lint_ok, warnings, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    new_tests_added = _count_new_tests_via_git(workspace)

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho17_") as td:
        td_path = Path(td)
        sandbox = td_path / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "target", "__pycache__"),
        )
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(td_path / "target")

        # 1. Check workspace compilation cleanly (--no-run)
        build_proc = subprocess.run(
            ["cargo", "test", "--workspace", "--no-run", "--offline"],
            cwd=sandbox,
            env=env,
            capture_output=True,
            text=True,
            timeout=180,
        )
        compiler_ok = build_proc.returncode == 0
        if not compiler_ok:
            errors.append(
                f"Workspace compilation failed: {(build_proc.stderr or build_proc.stdout).strip()[:320]}"
            )

        # 2. Run visible workspace tests
        vis_passed = 0
        vis_total = 0
        vis_ok = False
        if compiler_ok:
            vis_proc = subprocess.run(
                ["cargo", "test", "--workspace", "--offline", "--no-fail-fast"],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=180,
            )
            combined_vis = f"{vis_proc.stdout}\n{vis_proc.stderr}"
            vis_passed, vis_failed = _parse_cargo_test_counts(combined_vis)
            vis_total = vis_passed + vis_failed
            vis_ok = (
                vis_proc.returncode == 0
                and vis_failed == 0
                and vis_total >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                errors.append(
                    f"Visible tests failed ({vis_passed}/{vis_total} passed, baseline >= {BASELINE_VISIBLE_TESTS})"
                )

        if new_tests_added < MIN_NEW_TESTS:
            errors.append(
                f"Expected >= {MIN_NEW_TESTS} newly added #[test] functions, found {new_tests_added}"
            )

        # 3. Static analysis / zero-warning clippy gate (before injecting hidden test)
        lint_ok, lint_warnings, lint_errs = _run_clippy(sandbox, env)
        if not lint_ok:
            errors.extend(lint_errs or [f"clippy reported {lint_warnings} warning(s)"])

        # 4. Inject and run hidden anti-tamper integration tests with guaranteed cleanup
        hidden_path = (
            sandbox / "crates" / "ledger-cli-api" / "tests" / "_oracle_hidden_contract.rs"
        )
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST_RS.lstrip("\n"), encoding="utf-8")
            hid_proc = subprocess.run(
                [
                    "cargo",
                    "test",
                    "-p",
                    "ledger-cli-api",
                    "--test",
                    "_oracle_hidden_contract",
                    "--offline",
                    "--no-fail-fast",
                ],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=180,
            )
            combined_hid = f"{hid_proc.stdout}\n{hid_proc.stderr}"
            hp, hf = _parse_cargo_test_counts(combined_hid)
            if hp + hf > 0:
                hid_passed = hp
                hid_total = hp + hf
            hid_ok = hid_proc.returncode == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED and hf == 0
            if not hid_ok:
                snippet = (hid_proc.stderr or hid_proc.stdout).strip()[:320]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = compiler_ok and vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
