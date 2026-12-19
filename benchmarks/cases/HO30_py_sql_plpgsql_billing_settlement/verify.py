#!/usr/bin/env python3
"""Independent verification oracle for HO30_py_sql_plpgsql_billing_settlement."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 8
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 6

HIDDEN_TEST_CODE = r'''from __future__ import annotations

import re
import sqlite3
import unittest
from pathlib import Path

from src.ledger import compute_fee_cents, get_available_credit, get_unsettled_invoices
from src.reconcile import reconcile_period
from src.settlement import settle_tenant

ROOT = Path(__file__).resolve().parent.parent


def _make_conn() -> sqlite3.Connection:
    conn = sqlite3.connect(":memory:")
    schema = (ROOT / "migrations" / "001_schema.sql").read_text(encoding="utf-8")
    conn.executescript(schema)
    return conn


class HiddenContractTests(unittest.TestCase):
    def test_hidden_01_plpgsql_dollar_quotes_and_logic(self) -> None:
        sql = (ROOT / "migrations" / "002_settlement_fn.sql").read_text(encoding="utf-8")
        # Outer $body$ delimiter must remain balanced and contain nested $$...$$
        self.assertEqual(sql.count("$body$"), 2, "Expected balanced $body$ delimiters")
        body_match = re.search(r"\$body\$(.*)\$body\$", sql, flags=re.S)
        self.assertIsNotNone(body_match)
        body = body_match.group(1)
        self.assertGreaterEqual(body.count("$$"), 2, "Expected nested $$...$$ inside $body$")
        self.assertEqual(body.count("$$") % 2, 0, "Nested $$ delimiters must be balanced")

        # Must filter open invoices
        self.assertRegex(body, r"status\s*=\s*'open'")
        # Must use bps rounding with 5000 and 10000
        self.assertIn("5000", body)
        self.assertIn("10000", body)
        self.assertNotRegex(body, r"/\s*100\b(?!00)")
        # Must add refunds back
        self.assertRegex(body, r"v_net\s*:=\s*v_gross\s*-\s*v_credit_applied\s*-\s*v_fee\s*\+\s*v_refunds")
        # Audit event tag must be settlement_posted
        self.assertIn("'settlement_posted'", body)
        self.assertNotIn("'settlement_draft'", body)

    def test_hidden_02_sql_named_params_preserved(self) -> None:
        sql = (ROOT / "sql" / "queries.sql").read_text(encoding="utf-8")
        for param in (":tenant_id", ":as_of", ":window_start", ":window_end", ":idempotency_key"):
            self.assertIn(param, sql, f"Named param {param} missing from sql/queries.sql")

    def test_hidden_03_fee_rounding_edge_cases(self) -> None:
        self.assertEqual(compute_fee_cents(1, 5000), 1)
        self.assertEqual(compute_fee_cents(1, 4999), 0)
        self.assertEqual(compute_fee_cents(999, 10000), 999)
        self.assertEqual(compute_fee_cents(12345, 333), 411)

    def test_hidden_04_multi_credit_fifo_redemption_and_expiry_boundary(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at) VALUES ('t2', 1000, 'open', '2026-03-01T00:00:00Z')"
        )
        conn.executemany(
            "INSERT INTO credits (tenant_id, amount_cents, redeemed_cents, expires_at) VALUES (?, ?, ?, ?)",
            [
                ("t2", 400, 0, "2026-03-01T00:00:00Z"),  # expired at boundary
                ("t2", 600, 200, "2026-03-05T00:00:00Z"),  # 400 avail
                ("t2", 900, 0, "2026-04-01T00:00:00Z"),  # 900 avail
            ],
        )
        self.assertEqual(get_available_credit(conn, "t2", "2026-03-01T00:00:00Z"), 1300)
        res = settle_tenant(conn, "t2", "2026-03-01T00:00:00Z", 0, "idem-fifo")
        self.assertEqual(res.credit_applied_cents, 1000)
        self.assertEqual(res.net_payout_cents, 0)
        self.assertEqual(get_available_credit(conn, "t2", "2026-03-01T00:00:00Z"), 300)
        # Re-query unsettled invoices: should be empty
        self.assertEqual(get_unsettled_invoices(conn, "t2", "2026-03-01T00:00:00Z"), [])

    def test_hidden_05_reconcile_variance_sign_direction(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at) VALUES ('t3', 2000, 'open', '2026-01-05T00:00:00Z')"
        )
        res = settle_tenant(conn, "t3", "2026-01-05T00:00:00Z", 0, "idem-var")
        # Tamper settlement net payout down by 150 -> ledger exceeds settlement => +150
        conn.execute("UPDATE settlements SET net_payout_cents = net_payout_cents - 150 WHERE id = ?", (res.id,))
        report = reconcile_period(conn, "2026-01-01T00:00:00Z", "2026-01-05T00:00:00Z")
        self.assertEqual(report.variance_cents, 150)

    def test_hidden_06_idempotent_replay_does_not_double_redeem_credit(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at) VALUES ('t4', 500, 'open', '2026-01-05T00:00:00Z')"
        )
        conn.execute(
            "INSERT INTO credits (tenant_id, amount_cents, redeemed_cents, expires_at) VALUES ('t4', 800, 0, '2026-02-01T00:00:00Z')"
        )
        first = settle_tenant(conn, "t4", "2026-01-05T00:00:00Z", 0, "idem-once")
        second = settle_tenant(conn, "t4", "2026-01-05T00:00:00Z", 0, "idem-once")
        self.assertEqual(first.id, second.id)
        self.assertEqual(get_available_credit(conn, "t4", "2026-01-05T00:00:00Z"), 300)
'''


def _parse_unittest_counts(output: str) -> tuple[int, int]:
    ran_m = re.search(r"Ran\s+(\d+)\s+tests?", output)
    total = int(ran_m.group(1)) if ran_m else 0
    if "OK" in output and "FAILED" not in output:
        return total, 0
    fail_m = re.search(r"failures=(\d+)", output)
    err_m = re.search(r"errors=(\d+)", output)
    failed = (int(fail_m.group(1)) if fail_m else 0) + (int(err_m.group(1)) if err_m else 0)
    return max(0, total - failed), failed


def verify(workspace: Path) -> dict[str, object]:
    errors: list[str] = []
    lint_warnings = 0
    with tempfile.TemporaryDirectory(prefix="ho30_verify_") as tmp:
        sandbox = Path(tmp) / "ws"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", "__pycache__", ".ruff_cache"))

        ruff_proc = subprocess.run(
            ["ruff", "check", "src", "tests"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        lint_ok = ruff_proc.returncode == 0
        if not lint_ok:
            lines = [ln for ln in ruff_proc.stdout.splitlines() if ln.strip()]
            lint_warnings = len(lines)
            errors.append(f"ruff check failed: {(ruff_proc.stdout or ruff_proc.stderr).strip()[:300]}")

        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-p", "test_*.py", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        vis_out = f"{vis_proc.stdout}\n{vis_proc.stderr}"
        vp, vf = _parse_unittest_counts(vis_out)
        vis_total = vp + vf
        vis_ok = vis_proc.returncode == 0 and vf == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        if not vis_ok:
            errors.append(f"Visible tests failed ({vp}/{vis_total}): {vis_out.strip()[-300:]}")

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        hidden_path = sandbox / "tests" / "_oracle_hidden_test.py"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_TEST_CODE, encoding="utf-8")
            hid_proc = subprocess.run(
                ["python3", "-m", "unittest", "tests._oracle_hidden_test", "-v"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
                check=False,
            )
            hid_out = f"{hid_proc.stdout}\n{hid_proc.stderr}"
            hp, hf = _parse_unittest_counts(hid_out)
            if hp + hf > 0:
                hid_total = hp + hf
            hid_passed = hp
            hid_ok = hid_proc.returncode == 0 and hf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
            if not hid_ok:
                errors.append(f"Hidden contract tests failed ({hp}/{hid_total}): {hid_out.strip()[-300:]}")
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": lint_ok,
        "tests_passed": vp + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vp,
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
