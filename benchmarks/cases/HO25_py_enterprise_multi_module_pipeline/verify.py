#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO25_py_enterprise_multi_module_pipeline."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 23
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 8

HIDDEN_CONTRACT_TEST = '''
import unittest

from src.clearinghouse import (
    BankStatementLine,
    ClearingError,
    ClearingPipeline,
    FeeTier,
    MerchantPolicy,
    RefundRequest,
    RefundTracker,
    SettlementBatch,
    Transaction,
    build_settlement_batches,
    calculate_fee_quote,
    compute_withholding_tax,
    reconcile_statements,
)
from src.clearinghouse.batching import SettledItem


class HiddenClearingHouseContracts(unittest.TestCase):
    def test_hidden_01_pricing_min_max_clamp_after_fixed(self) -> None:
        pol = MerchantPolicy(
            merchant_id="m",
            settlement_currency="USD",
            jurisdiction="EU",
            tax_bps=0,
            tiers=(FeeTier(0, bps=150, fixed_fee_minor=30, min_fee_minor=60, max_fee_minor=200),),
        )
        # 100 * 150 / 10000 = 1.5 -> 2 + 30 = 32 -> clamped to min=60
        q_min = calculate_fee_quote(Transaction("t1", "m", "USD", 100), pol)
        self.assertEqual(q_min.total_fee_minor, 60)
        # 50000 * 150 / 10000 = 750 + 30 = 780 -> clamped to max=200
        q_max = calculate_fee_quote(Transaction("t2", "m", "USD", 50_000), pol)
        self.assertEqual(q_max.total_fee_minor, 200)

    def test_hidden_02_pricing_half_even_tie_break(self) -> None:
        pol = MerchantPolicy(
            merchant_id="m",
            settlement_currency="USD",
            jurisdiction="US",
            tax_bps=0,
            tiers=(FeeTier(0, bps=150, fixed_fee_minor=0),),
        )
        # 100 * 150 / 10000 = 1.5 -> 2 (even); 300 * 150 / 10000 = 4.5 -> 4 (even)
        self.assertEqual(calculate_fee_quote(Transaction("a", "m", "USD", 100), pol).total_fee_minor, 2)
        self.assertEqual(calculate_fee_quote(Transaction("b", "m", "USD", 300), pol).total_fee_minor, 4)

    def test_hidden_03_tax_full_refund_zeroes_tax_and_case_exempt(self) -> None:
        pol = MerchantPolicy("m", "USD", "US", tax_bps=800, exempt_categories=("Medical",))
        tx = Transaction("t1", "m", "USD", 5_000, category="goods")
        self.assertEqual(compute_withholding_tax(tx, pol, refunded_minor=5_000).tax_minor, 0)
        self.assertEqual(compute_withholding_tax(tx, pol, refunded_minor=7_000).tax_minor, 0)
        ex = Transaction("t2", "m", "USD", 5_000, category="MEDICAL ")
        self.assertTrue(compute_withholding_tax(ex, pol).exempt)
        self.assertEqual(compute_withholding_tax(ex, pol).tax_minor, 0)

    def test_hidden_04_refund_tracker_exact_full_across_three_partials(self) -> None:
        rt = RefundTracker()
        rt.register_transaction("t1", 1_000, 99)
        rt.apply_refund(RefundRequest("r1", "t1", 400))
        rt.apply_refund(RefundRequest("r2", "t1", 400))
        a3 = rt.apply_refund(RefundRequest("r3", "t1", 200))
        self.assertEqual(a3.cumulative_refunded_minor, 1_000)
        self.assertEqual(a3.remaining_refundable_minor, 0)
        with self.assertRaises(ClearingError) as ctx:
            rt.apply_refund(RefundRequest("r4", "t1", 1))
        self.assertEqual(ctx.exception.code, "ERR_OVER_REFUND")

    def test_hidden_05_batching_merchant_currency_split_and_exact_cap(self) -> None:
        items = [
            SettledItem("t1", "m1", "USD", 500, 10, 0, 0),
            SettledItem("t2", "m1", "USD", 500, 10, 0, 0),
            SettledItem("t3", "m1", "USD", 500, 10, 0, 0),
            SettledItem("t4", "m1", "EUR", 500, 10, 0, 0),
            SettledItem("t5", "m2", "USD", 500, 10, 0, 0),
        ]
        batches = build_settlement_batches(items, max_batch_items=2, max_batch_minor=10_000)
        self.assertEqual(
            [(b.batch_id, len(b.tx_ids)) for b in batches],
            [
                ("m1-EUR-0001", 1),
                ("m1-USD-0001", 2),
                ("m1-USD-0002", 1),
                ("m2-USD-0001", 1),
            ],
        )

    def test_hidden_06_reconcile_currency_mismatch_and_unexpected(self) -> None:
        batches = [SettlementBatch("b1", "m1", "USD", ("t1",), 1000, 50, 50, 0, 900)]
        bank = [
            BankStatementLine("b1", "EUR", 900),
            BankStatementLine("b9", "USD", 100),
        ]
        rep = reconcile_statements(batches, bank)
        self.assertFalse(rep.ok)
        self.assertEqual(
            [(d.ref_id, d.code) for d in rep.discrepancies],
            [("b1", "ERR_AMOUNT_MISMATCH"), ("b9", "ERR_UNEXPECTED_BANK_LINE")],
        )

    def test_hidden_07_pipeline_multimerchant_and_fx_trial_balance(self) -> None:
        p1 = MerchantPolicy("m1", "USD", "US", 500, ("grants",), (FeeTier(0, 200, 20),), 2, 100_000)
        p2 = MerchantPolicy("m2", "EUR", "DE", 1000, (), (FeeTier(0, 100, 10),), 5, 100_000)
        pipe = ClearingPipeline({"m1": p1, "m2": p2})
        res = pipe.run_day(
            [
                Transaction("tx1", "m1", "USD", 10_000, category="Grants"),
                Transaction("tx2", "m2", "USD", 10_000, category="saas"),
            ],
            refunds=[],
            bank_lines=[
                BankStatementLine("m1-USD-0001", "USD", 9_780),
                BankStatementLine("m2-EUR-0001", "EUR", 8_178),
            ],
        )
        self.assertTrue(res.trial_balance_zero)
        self.assertTrue(res.report.ok, f"Unexpected discrepancies: {res.report.discrepancies}")

    def test_hidden_08_reconcile_combines_duplicate_bank_lines_same_ref(self) -> None:
        batches = [SettlementBatch("b1", "m1", "USD", ("t1",), 1000, 0, 0, 0, 1000)]
        bank = [
            BankStatementLine("b1", "USD", 400),
            BankStatementLine("b1", "USD", 600),
        ]
        rep = reconcile_statements(batches, bank)
        self.assertTrue(rep.ok)
        self.assertEqual(rep.matched_count, 1)
'''


def _parse_unittest_count(stderr: str) -> int:
    m = re.search(r"Ran\s+(\d+)\s+test", stderr)
    return int(m.group(1)) if m else 0


def _run_ruff(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("ruff"):
        return True, 0, []
    proc = subprocess.run(
        ["ruff", "check", "--output-format", "json", "src", "tests"],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=30,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [
        f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: {i.get('message')}"
        for i in issues[:5]
    ]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho25_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__"))

        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_total = _parse_unittest_count(vis_proc.stderr)
        vis_ok = vis_proc.returncode == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        vis_passed = vis_total if vis_proc.returncode == 0 else 0
        if not vis_ok:
            errors.append(
                f"Visible tests failed or dropped below baseline ({vis_total}<{BASELINE_VISIBLE_TESTS}): "
                f"{(vis_proc.stderr or vis_proc.stdout).strip()[:300]}"
            )

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        lint_ok, lint_warnings, lint_errs = _run_ruff(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"ruff reported {lint_warnings} warning(s)"])

        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.py"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST.lstrip("\n"), encoding="utf-8")
            hid_proc = subprocess.run(
                ["python3", "-m", "unittest", "tests._oracle_hidden_contract", "-v"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            parsed_hid = _parse_unittest_count(hid_proc.stderr)
            if parsed_hid > 0:
                hid_total = parsed_hid
            hid_ok = hid_proc.returncode == 0 and hid_total >= HIDDEN_TESTS_EXPECTED
            hid_passed = hid_total if hid_ok else 0
            if not hid_ok:
                errors.append(
                    f"Hidden contract tests failed: {(hid_proc.stderr or hid_proc.stdout).strip()[:300]}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": vis_proc.returncode == 0 or hid_ok,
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
