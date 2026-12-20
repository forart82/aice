#!/usr/bin/env python3
"""Independent isolated-copy oracle for HO33_rust_dense_spec_and_slice_audit."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = (
    "t01_hold_partial_capture_and_void_releases_remainder",
    "t02_hold_over_capture_rejected_atomically",
    "t03_idempotency_replay_inclusive_window_and_conflict",
    "t04_round_half_even_positive_and_negative",
    "t05_fx_conversion_both_directions",
    "t06_tiered_fee_on_gross_before_reserve_withholding",
    "t07_reconcile_inclusive_tolerance_boundary",
    "t08_reconcile_includes_reversals_and_fee_floor",
)
BASELINE_VISIBLE_TESTS = len(BASELINE_TEST_NAMES)
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 6

HIDDEN_TESTS_RS = r"""
use clearing_engine::reconcile::{classify_discrepancy, rolling_balances, total_reversal_minor};
use clearing_engine::settlement::{allocate_pro_rata, verify_conservation};
use clearing_engine::{
    FX_SCALE, FeeTier, ReconcileStatus, SettlementConfig, compute_batch_net, convert_fx_minor,
    reconcile_batch, round_half_even_div,
};
use clearing_ledger::{AccountId, Currency, HoldStatus, Ledger, LedgerError, Money};

#[test]
fn h01_multi_partial_capture_rejects_second_over_capture_atomically() {
    let mut ledger = Ledger::default();
    let acct = AccountId(101);
    ledger.open_account(acct, Currency::Gbp).unwrap();
    ledger.deposit(acct, Money::new(50_000, Currency::Gbp), "d-101", 10, "init").unwrap();
    let hold = ledger.place_hold(acct, Money::new(10_000, Currency::Gbp), 11, "auth").unwrap();
    ledger.capture_hold(hold, Money::new(4_000, Currency::Gbp), 12, "cap1").unwrap();
    let err = ledger.capture_hold(hold, Money::new(6_001, Currency::Gbp), 13, "cap2").unwrap_err();
    assert!(matches!(err, LedgerError::HoldOverCapture { remaining: 6_000, requested: 6_001, .. }));
    assert_eq!(ledger.posted_balance(acct).unwrap(), 46_000);
    assert_eq!(ledger.held_balance(acct).unwrap(), 6_000);
    assert_eq!(ledger.hold(hold).unwrap().status, HoldStatus::PartiallyCaptured);
    assert_eq!(ledger.journal().len(), 3);
    ledger.capture_hold(hold, Money::new(6_000, Currency::Gbp), 14, "cap-exact").unwrap();
    assert_eq!(ledger.hold(hold).unwrap().status, HoldStatus::Captured);
    assert_eq!(ledger.held_balance(acct).unwrap(), 0);
}

#[test]
fn h02_idempotency_conflict_cross_op_and_post_expiry_reuse() {
    let mut ledger = Ledger::new(60);
    let acct = AccountId(102);
    ledger.open_account(acct, Currency::Usd).unwrap();
    let seq1 = ledger.deposit(acct, Money::new(5_000, Currency::Usd), "idem-x", 100, "d1").unwrap();
    // Same key at exact expiration (160) with matching payload must replay.
    assert_eq!(ledger.deposit(acct, Money::new(5_000, Currency::Usd), "idem-x", 160, "d1").unwrap(), seq1);
    // Same key inside window with opposite operation kind (reversal) must conflict.
    let err = ledger.post_reversal(acct, Money::new(5_000, Currency::Usd), "idem-x", 160, "r1").unwrap_err();
    assert!(matches!(err, LedgerError::IdempotencyConflict { .. }));
    // Strictly after window (161), key may be reused.
    let seq2 = ledger.post_reversal(acct, Money::new(2_000, Currency::Usd), "idem-x", 161, "r2").unwrap();
    assert_ne!(seq1, seq2);
    assert_eq!(ledger.posted_balance(acct).unwrap(), 3_000);
}

#[test]
fn h03_round_half_even_midpoints_and_pro_rata_conservation() {
    assert_eq!(round_half_even_div(1, 2).unwrap(), 0);
    assert_eq!(round_half_even_div(3, 2).unwrap(), 2);
    assert_eq!(round_half_even_div(-1, 2).unwrap(), 0);
    assert_eq!(round_half_even_div(-3, 2).unwrap(), -2);
    assert_eq!(round_half_even_div(15, 10).unwrap(), 2);
    assert_eq!(round_half_even_div(25, 10).unwrap(), 2);
    assert_eq!(round_half_even_div(-25, 10).unwrap(), -2);
    assert_eq!(round_half_even_div(-35, 10).unwrap(), -4);
    let shares = allocate_pro_rata(100, &[1, 1, 1]).unwrap();
    assert_eq!(shares.iter().sum::<i64>(), 100);
}

#[test]
fn h04_fx_quote_to_base_rounding_and_unit_identity() {
    // 1.500000 quote per base: 3 minor quote -> 2 minor base; 7 minor quote -> 4.666 -> 5 minor base.
    assert_eq!(convert_fx_minor(3, 1_500_000, false).unwrap(), 2);
    assert_eq!(convert_fx_minor(7, 1_500_000, false).unwrap(), 5);
    assert_eq!(convert_fx_minor(-7, 1_500_000, false).unwrap(), -5);
    // 0.800000 quote per base: 100 quote -> 125 base.
    assert_eq!(convert_fx_minor(100, 800_000, false).unwrap(), 125);
    assert_eq!(convert_fx_minor(100, 800_000, true).unwrap(), 80);
    assert_eq!(convert_fx_minor(0, FX_SCALE, false).unwrap(), 0);
}

#[test]
fn h05_settlement_waterfall_fx_gross_fee_reserve_conservation() {
    let cfg = SettlementConfig {
        settlement_currency: Currency::Usd,
        fee_tiers: vec![
            FeeTier { max_gross_minor: Some(9_999), rate_bps: 300 },
            FeeTier { max_gross_minor: None, rate_bps: 200 },
        ],
        minimum_fee_minor: 0,
        reserve_bps: 1_500,
        fx_rate_scaled: 1_250_000,
        base_to_quote: false,
    };
    // 12_500 quote -> 10_000 base gross -> 2% fee on gross = 200 (tier boundary!),
    // NOT 3% on post-reserve 8_500. Post-fee = 9_800 -> reserve 15% = 1_470 -> net = 8_330.
    let b = compute_batch_net(Money::new(12_500, Currency::Eur), &cfg).unwrap();
    assert_eq!(b.gross_converted_minor, 10_000);
    assert_eq!(b.fee_rate_bps, 200);
    assert_eq!(b.fee_minor, 200);
    assert_eq!(b.reserve_minor, 1_470);
    assert_eq!(b.net_payout_minor, 8_330);
    assert!(verify_conservation(&b));
}

#[test]
fn h06_reconcile_negative_boundary_tolerance_and_multiple_reversals() {
    assert_eq!(classify_discrepancy(-10, 10).unwrap(), ReconcileStatus::WithinTolerance);
    assert_eq!(classify_discrepancy(11, 10).unwrap(), ReconcileStatus::OutOfBalance);
    let mut ledger = Ledger::default();
    let acct = AccountId(106);
    ledger.open_account(acct, Currency::Usd).unwrap();
    ledger.deposit(acct, Money::new(20_000, Currency::Usd), "d1", 100, "dep").unwrap();
    let h = ledger.place_hold(acct, Money::new(5_000, Currency::Usd), 101, "auth").unwrap();
    ledger.capture_hold(h, Money::new(3_000, Currency::Usd), 102, "cap").unwrap();
    ledger.post_reversal(acct, Money::new(1_200, Currency::Usd), "r1", 103, "cb1").unwrap();
    ledger.post_reversal(acct, Money::new(800, Currency::Usd), "r2", 104, "cb2").unwrap();
    // Net posted delta: +20_000 - 3_000 - 1_200 - 800 = 15_000
    let rep = reconcile_batch(ledger.journal(), acct, Currency::Usd, 100, 104, 15_007, 7).unwrap();
    assert_eq!(rep.expected_delta_minor, 15_000);
    assert_eq!(rep.reversals_considered, 2);
    assert_eq!(rep.discrepancy_minor, -7);
    assert_eq!(rep.status, ReconcileStatus::WithinTolerance);
    let rolling = rolling_balances(ledger.journal(), acct, Currency::Usd, 0).unwrap();
    assert_eq!(rolling.last().unwrap().1, 15_000);
    let refs: Vec<_> = ledger.journal().iter().collect();
    assert_eq!(total_reversal_minor(&refs).unwrap(), 2_000);
}
"""


def _parse_test_names(output: str) -> set[str]:
    names: set[str] = set()
    for ln in output.splitlines():
        m = re.match(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED|ignored)\s*$", ln.strip())
        if m:
            names.add(m.group(1))
    return names


def verify(workspace: Path) -> dict[str, object]:
    errors: list[str] = []
    lint_warnings = 0
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = HIDDEN_TESTS_EXPECTED
    compiler_ok = False
    lint_ok = False
    vis_ok = False
    hid_ok = False
    new_tests_added = 0

    with tempfile.TemporaryDirectory(prefix="ho33_verify_") as tmp:
        sandbox = Path(tmp) / "ws"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", "target"))

        # Check visible baseline test names were not deleted from source
        contract_file = sandbox / "crates" / "clearing-engine" / "tests" / "contract_tests.rs"
        contract_src = contract_file.read_text(encoding="utf-8") if contract_file.is_file() else ""
        missing_baseline = [name for name in BASELINE_TEST_NAMES if f"fn {name}" not in contract_src]
        if missing_baseline:
            errors.append(f"Deleted/renamed baseline test(s): {missing_baseline}")

        # 1. Clippy with -D warnings
        clippy = subprocess.run(
            ["cargo", "clippy", "--workspace", "--all-targets", "--offline", "--", "-D", "warnings"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=180,
            check=False,
        )
        lint_ok = clippy.returncode == 0
        if not lint_ok:
            warn_lines = [ln for ln in clippy.stderr.splitlines() if "warning:" in ln or "error" in ln]
            lint_warnings = max(1, len(warn_lines))
            errors.append(f"clippy failed: {clippy.stderr.strip()[-400:]}")

        # 2. Visible tests
        test_proc = subprocess.run(
            ["cargo", "test", "--workspace", "--offline", "--", "--test-threads=1"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=180,
            check=False,
        )
        test_out = f"{test_proc.stdout}\n{test_proc.stderr}"
        compiler_ok = "error[E" not in test_out and "could not compile" not in test_out
        if compiler_ok:
            seen_ok = set()
            seen_fail = set()
            for ln in test_out.splitlines():
                m = re.match(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)\s*$", ln.strip())
                if m:
                    if m.group(2) == "ok":
                        seen_ok.add(m.group(1))
                    else:
                        seen_fail.add(m.group(1))
            vis_passed = len(seen_ok)
            vis_total = len(seen_ok) + len(seen_fail)
            new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
            vis_ok = (
                test_proc.returncode == 0
                and len(seen_fail) == 0
                and not missing_baseline
                and vis_total >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                errors.append(
                    f"Visible tests failed ({vis_passed}/{vis_total}): "
                    f"failed={sorted(seen_fail)[:8]}"
                )
        else:
            errors.append(f"cargo test compile failed: {test_out.strip()[-400:]}")

        # 3. Hidden anti-tamper tests
        hidden_file = sandbox / "crates" / "clearing-engine" / "tests" / "_oracle_hidden.rs"
        try:
            hidden_file.write_text(HIDDEN_TESTS_RS, encoding="utf-8")
            hproc = subprocess.run(
                ["cargo", "test", "-p", "clearing-engine", "--test", "_oracle_hidden", "--offline"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=180,
                check=False,
            )
            hout = f"{hproc.stdout}\n{hproc.stderr}"
            h_ok_names = set()
            h_fail_names = set()
            for ln in hout.splitlines():
                m = re.match(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)\s*$", ln.strip())
                if m:
                    if m.group(2) == "ok":
                        h_ok_names.add(m.group(1))
                    else:
                        h_fail_names.add(m.group(1))
            hid_passed = len(h_ok_names)
            hid_total = max(HIDDEN_TESTS_EXPECTED, len(h_ok_names) + len(h_fail_names))
            hid_ok = hproc.returncode == 0 and len(h_fail_names) == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
            if not hid_ok:
                errors.append(f"Hidden tests failed ({hid_passed}/{hid_total}): failed={sorted(h_fail_names)}")
        finally:
            hidden_file.unlink(missing_ok=True)

    if new_tests_added < MIN_NEW_TESTS:
        errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

    passed = compiler_ok and lint_ok and vis_ok and hid_ok and new_tests_added >= MIN_NEW_TESTS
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
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res.get("oracle_passed") else 1)
