#!/usr/bin/env python3
"""Independent verification oracle for RW01: compiles, runs cargo test + injects hidden edge-case check."""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path


HIDDEN_EDGE_TEST = """
#[test]
fn __oracle_hidden_edge_cases() {
    use billing_core::invoice::{InvoiceRequest, LineItem, calculate_invoice_total};
    use billing_core::ledger::{LedgerEntry, LedgerKind, SettlementLedger};
    use billing_core::proration::{BillingPeriod, prorate_cents};

    assert_eq!(prorate_cents(5000, BillingPeriod::new(0, 10)), 0);
    assert_eq!(prorate_cents(5000, BillingPeriod::new(0, 0)), 0);
    assert_eq!(prorate_cents(100, BillingPeriod::new(2, 1)), 50);
    assert_eq!(prorate_cents(101, BillingPeriod::new(2, 1)), 51);
    assert_eq!(prorate_cents(1000, BillingPeriod::new(30, 45)), 1000);

    let inv = calculate_invoice_total(&InvoiceRequest {
        items: vec![LineItem { sku: "S".into(), unit_cents: 1_000, quantity: 1 }],
        percent_discount: 50,
        coupon_cents: 9_999,
        tax_bps: 1_000,
    });
    assert_eq!(inv.discounted_subtotal_cents, 0);
    assert_eq!(inv.tax_cents, 0);
    assert_eq!(inv.total_cents, 0);

    let mut l = SettlementLedger::new();
    l.record(LedgerEntry { reference: "c".into(), amount_cents: 4_000, kind: LedgerKind::Charge });
    l.record(LedgerEntry { reference: "r".into(), amount_cents: 1_250, kind: LedgerKind::Refund });
    assert_eq!(l.net_settled_cents(), 2_750);
}
"""


def verify(ws: Path) -> dict:
    errors: list[str] = []
    env = dict(os.environ)
    env["RUSTFLAGS"] = "-D warnings"

    # 1. Run workspace tests as written by the agent
    proc = subprocess.run(
        ["cargo", "test", "--workspace", "--offline"],
        cwd=ws,
        env=env,
        capture_output=True,
        text=True,
        timeout=180,
    )
    combined = proc.stdout + "\n" + proc.stderr
    passed_counts = [int(m) for m in re.findall(r"test result: ok\. (\d+) passed;", combined)]
    total_passed = sum(passed_counts)
    if proc.returncode != 0:
        errors.append(f"cargo test failed (rc={proc.returncode}): {combined[-400:]}")
        return {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": total_passed,
            "tests_total": max(total_passed, 5),
            "rollback_ok": True,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "errors": errors,
        }

    # Check agent added at least 1 new test beyond original 5
    if total_passed < 6:
        errors.append(f"Expected >= 6 passing tests (5 original + regression tests), got {total_passed}")

    # 2. Run hidden integration edge-case test without leaving artifacts behind
    hidden_test_file = ws / "crates" / "billing-core" / "tests" / "__oracle_hidden_edges.rs"
    hidden_test_file.parent.mkdir(parents=True, exist_ok=True)
    hidden_ok = False
    try:
        hidden_test_file.write_text(HIDDEN_EDGE_TEST, encoding="utf-8")
        hproc = subprocess.run(
            ["cargo", "test", "-p", "billing-core", "--test", "__oracle_hidden_edges", "--offline"],
            cwd=ws,
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        hidden_ok = hproc.returncode == 0
        if not hidden_ok:
            errors.append(f"Hidden edge-case oracle failed: {(hproc.stderr or hproc.stdout)[-350:]}")
    finally:
        if hidden_test_file.exists():
            hidden_test_file.unlink()
        try:
            hidden_test_file.parent.rmdir()
        except OSError:
            pass

    ok = (not errors) and hidden_ok
    return {
        "oracle_passed": ok,
        "compiler_ok": True,
        "tests_passed": total_passed + (1 if hidden_ok else 0),
        "tests_total": total_passed + 1,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
