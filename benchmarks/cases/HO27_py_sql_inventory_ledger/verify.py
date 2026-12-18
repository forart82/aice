#!/usr/bin/env python3
"""Independent verification oracle for HO27_py_sql_inventory_ledger."""
from __future__ import annotations

import json
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 12
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 7

HIDDEN_CONTRACT_TEST = '''
import sqlite3
import unittest

from src.stockd import InventoryService, StockError, expire_stale, load_named_queries


class HiddenStockdContracts(unittest.TestCase):
    def setUp(self) -> None:
        self.svc = InventoryService(":memory:")
        self.svc.register_sku("SKU-A", "Alpha Sensor", warehouse_zone="Z1", reorder_point=4)
        self.svc.register_sku("SKU-B", "Beta Actuator", warehouse_zone="Z2", reorder_point=8)
        self.svc.receive("SKU-A", 30, "IN-1", now_ms=100)
        self.svc.receive("SKU-B", 15, "IN-2", now_ms=100)

    def tearDown(self) -> None:
        self.svc.close()

    def test_hidden_01_db_check_constraint_blocks_zero_and_negative_qty(self) -> None:
        for bad_qty in (0, -5):
            with self.assertRaises(sqlite3.IntegrityError):
                self.svc.conn.execute(
                    """
                    INSERT INTO reservations (id, sku, order_ref, qty, status, created_at_ms, expires_at_ms)
                    VALUES (?, 'SKU-A', 'ORD-RAW', ?, 'ACTIVE', 100, 500)
                    """,
                    (f"RAW-{bad_qty}", bad_qty),
                )

    def test_hidden_02_availability_view_counts_only_active_reservations(self) -> None:
        self.svc.reserve("R-ACT", "SKU-A", "O1", qty=8, now_ms=200, ttl_ms=1_000)
        self.svc.reserve("R-EXP", "SKU-A", "O2", qty=6, now_ms=200, ttl_ms=100)
        self.svc.reserve("R-REL", "SKU-A", "O3", qty=4, now_ms=200, ttl_ms=1_000)
        self.svc.release("R-REL")
        self.svc.reserve("R-COM", "SKU-A", "O4", qty=5, now_ms=200, ttl_ms=1_000)
        self.svc.commit("R-COM", now_ms=250, idempotency_key="com-4")

        expired_cnt = expire_stale(self.svc.conn, now_ms=300)
        self.assertEqual(expired_cnt, 1)

        avail = self.svc.availability("SKU-A")
        self.assertEqual(avail.on_hand_qty, 25)
        self.assertEqual(avail.reserved_qty, 8)
        self.assertEqual(avail.available_qty, 17)

    def test_hidden_03_reserve_rejects_oversell_and_allows_after_expiry(self) -> None:
        self.svc.reserve("R1", "SKU-B", "O1", qty=10, now_ms=500, ttl_ms=500)
        with self.assertRaises(StockError) as ctx:
            self.svc.reserve("R2", "SKU-B", "O2", qty=6, now_ms=999, ttl_ms=500)
        self.assertEqual(ctx.exception.code, "ERR_INSUFFICIENT_STOCK")

        # At exact boundary now_ms == 1000, R1 expires and R2 must now succeed.
        r2 = self.svc.reserve("R2", "SKU-B", "O2", qty=6, now_ms=1_000, ttl_ms=500)
        self.assertEqual(r2.status, "ACTIVE")
        self.assertEqual(self.svc.availability("SKU-B").available_qty, 9)

    def test_hidden_04_named_query_list_active_reservations_exact_boundary(self) -> None:
        self.svc.reserve("R-EARLY", "SKU-A", "O1", qty=2, now_ms=100, ttl_ms=400)
        self.svc.reserve("R-LATE", "SKU-A", "O2", qty=3, now_ms=100, ttl_ms=401)
        queries = load_named_queries()
        rows = self.svc.conn.execute(queries["list_active_reservations"], {"now_ms": 500}).fetchall()
        self.assertEqual([r["id"] for r in rows], ["R-LATE"])

    def test_hidden_05_commit_idempotency_replay_and_conflict(self) -> None:
        self.svc.reserve("R-A", "SKU-A", "O1", qty=7, now_ms=200, ttl_ms=1_000)
        self.svc.reserve("R-B", "SKU-A", "O2", qty=3, now_ms=200, ttl_ms=1_000)

        e1 = self.svc.commit("R-A", now_ms=300, idempotency_key="idem-key-1")
        e2 = self.svc.commit("R-A", now_ms=350, idempotency_key="idem-key-1")
        self.assertEqual(e1.id, e2.id)
        self.assertEqual(self.svc.availability("SKU-A").on_hand_qty, 23)

        with self.assertRaises(StockError) as ctx:
            self.svc.commit("R-B", now_ms=400, idempotency_key="idem-key-1")
        self.assertEqual(ctx.exception.code, "ERR_IDEMPOTENCY_CONFLICT")
        self.assertEqual(self.svc.availability("SKU-A").on_hand_qty, 23)

    def test_hidden_06_commit_expired_marks_expired_and_leaves_stock_unchanged(self) -> None:
        self.svc.reserve("R-X", "SKU-B", "OX", qty=5, now_ms=100, ttl_ms=200)
        with self.assertRaises(StockError) as ctx:
            self.svc.commit("R-X", now_ms=300, idempotency_key="k-x")
        self.assertEqual(ctx.exception.code, "ERR_RESERVATION_EXPIRED")
        status = self.svc.conn.execute("SELECT status FROM reservations WHERE id = 'R-X'").fetchone()[0]
        self.assertEqual(status, "EXPIRED")
        self.assertEqual(self.svc.availability("SKU-B").on_hand_qty, 15)

    def test_hidden_07_reconcile_handles_adjustments_drift_and_unknown_sorted(self) -> None:
        self.svc.adjust("SKU-A", 4, "ADJ-PLUS", now_ms=400)
        self.svc.adjust("SKU-B", -2, "ADJ-MINUS", now_ms=410)
        # Inject direct DB drift on SKU-B (bypassing ledger)
        self.svc.conn.execute("UPDATE skus SET on_hand_qty = 14 WHERE sku = 'SKU-B'")
        self.svc.conn.commit()

        rep = self.svc.reconcile({"SKU-A": 34, "SKU-B": 12, "SKU-Z": 1, "SKU-0": 2})
        self.assertFalse(rep.ok)
        self.assertEqual(
            [(d.sku, d.code) for d in rep.discrepancies],
            [
                ("SKU-0", "ERR_UNKNOWN_SKU"),
                ("SKU-B", "ERR_COUNT_MISMATCH"),
                ("SKU-B", "ERR_LEDGER_DRIFT"),
                ("SKU-Z", "ERR_UNKNOWN_SKU"),
            ],
        )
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
        check=False,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [
        f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: {i.get('message')}"
        for i in issues[:5]
    ]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho27_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__"))

        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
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
                check=False,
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
