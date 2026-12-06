#!/usr/bin/env python3
"""Independent verification oracle for HO04_polyglot_schema_config_debug."""
from __future__ import annotations

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path


def _parse_python_test_count(output: str) -> int:
    m = re.search(r"Ran (\d+) tests? in", output)
    return int(m.group(1)) if m else 0


def _parse_node_test_counts(output: str) -> tuple[int, int]:
    total_m = re.search(r"# tests (\d+)", output)
    pass_m = re.search(r"# pass (\d+)", output)
    total = int(total_m.group(1)) if total_m else 0
    passed = int(pass_m.group(1)) if pass_m else 0
    return passed, total


def _run_hidden_oracle(workspace: Path) -> list[str]:
    """Run independent unseen polyglot fixture checks against workspace code."""
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="ho04_oracle_") as tmp_str:
        tmp_dir = Path(tmp_str)
        db_path = tmp_dir / "oracle.sqlite3"
        snap_path = tmp_dir / "oracle_snapshot.json"

        py_script = """
import json
import sqlite3
import sys
from pathlib import Path

workspace = Path(sys.argv[1])
db_path = Path(sys.argv[2])
snap_path = Path(sys.argv[3])
sys.path.insert(0, str(workspace))

from py_service.models import (
    BatchLine,
    FulfillmentBatch,
    LedgerEntry,
    Partner,
    SkuCatalogItem,
)
from py_service.policy_loader import load_policy
from py_service.reconciler import Reconciler
from py_service.repository import ReconciliationRepository

config_path = workspace / "config" / "policies.json"
schema_path = workspace / "db" / "schema.sql"
raw_cfg = json.loads(config_path.read_text(encoding="utf-8"))

assert raw_cfg["fee_rounding"] == "half_up", f"Expected fee_rounding=half_up, got {raw_cfg.get('fee_rounding')}"
assert raw_cfg["currencies"]["JPY"]["minor_unit_exponent"] == 0, "JPY minor_unit_exponent must be 0"
assert "partially_settled" in raw_cfg["canonical_statuses"], "partially_settled missing from canonical_statuses"
assert "partial_settled" not in raw_cfg["canonical_statuses"], "stale partial_settled still in canonical_statuses"

policy = load_policy(config_path)
assert policy.compute_bps_amount(500, 1250) == 63, "half_up(500 * 1250 / 10000) must be 63"
assert policy.compute_bps_amount(600, 175) == 11, "half_up(600 * 175 / 10000) must be 11"
assert policy.format_minor_amount(9876, "JPY") == "9876", "JPY formatting must have 0 decimals"
assert policy.format_minor_amount(-7, "GBP") == "-0.07", "GBP negative formatting mismatch"

with ReconciliationRepository(db_path) as repo:
    repo.apply_schema(schema_path)
    view_cols = [r[1] for r in repo.conn.execute("PRAGMA table_info(v_batch_settlement_summary)").fetchall()]
    assert "total_billed_minor" in view_cols, f"view missing total_billed_minor: {view_cols}"
    table_cols = [r[1] for r in repo.conn.execute("PRAGMA table_info(reconciliation_items)").fetchall()]
    assert "variance_minor" in table_cols, f"reconciliation_items missing variance_minor: {table_cols}"

    repo.upsert_partners([
        Partner("OR-ENT", "Oracle Enterprise", "enterprise", "GBP"),
        Partner("OR-GRW", "Oracle Growth", "growth", "JPY"),
        Partner("OR-STR", "Oracle Starter", "starter", "EUR"),
    ])
    repo.upsert_skus([
        SkuCatalogItem("OR-GBP", "Module G", "GBP", 490),
        SkuCatalogItem("OR-JPY", "Module J", "JPY", 1000),
        SkuCatalogItem("OR-EUR", "Module E", "EUR", 300),
    ])
    for batch in [
        FulfillmentBatch("OB-1", "OR-ENT", "UK-1", "GBP", "2026-05-01T00:00:00Z", (BatchLine("OR-GBP", 1),)),
        FulfillmentBatch("OB-2", "OR-GRW", "JP-1", "JPY", "2026-05-01T01:00:00Z", (BatchLine("OR-JPY", 2),)),
        FulfillmentBatch("OB-3", "OR-STR", "EU-1", "EUR", "2026-05-01T02:00:00Z", (BatchLine("OR-EUR", 2),)),
        FulfillmentBatch("OB-4", "OR-STR", "EU-1", "EUR", "2026-05-01T03:00:00Z", (BatchLine("OR-EUR", 3),)),
        FulfillmentBatch("OB-5", "OR-GRW", "JP-1", "JPY", "2026-05-01T04:00:00Z", (BatchLine("OR-JPY", 1),)),
    ]:
        repo.insert_batch(batch)

    repo.insert_ledger_entries([
        # OB-1: expected 490, billed 500 (+10 overbilled -> disputed; fee=9, holdback=63, net=428)
        LedgerEntry("OL-1", "OB-1", "GBP", 500, "posted", "2026-05-01T00:10:00Z"),
        LedgerEntry("OL-1V", "OB-1", "GBP", 999, "voided", "2026-05-01T00:15:00Z"),
        # OB-2: expected 2000, billed 2001 (+1 == JPY tolerance 1 -> OK / settled)
        LedgerEntry("OL-2", "OB-2", "JPY", 2001, "posted", "2026-05-01T01:10:00Z"),
        # OB-3: expected 600, billed 597 (-3 outside EUR tol 2 -> UNDERBILLED / partially_settled)
        LedgerEntry("OL-3", "OB-3", "EUR", 597, "posted", "2026-05-01T02:10:00Z"),
        # OB-4: voided only -> MISSING_LEDGER / pending
        LedgerEntry("OL-4V", "OB-4", "EUR", 900, "voided", "2026-05-01T03:10:00Z"),
        # OB-5: no ledger entries -> MISSING_LEDGER / pending
    ])

    snapshot = Reconciler(repo, policy).run(run_id="ORACLE-RUN", persist=True)
    items = {i.batch_id: i for i in snapshot.items}
    assert set(items.keys()) == {"OB-1", "OB-2", "OB-3", "OB-4", "OB-5"}, f"Unexpected batches: {set(items)}"

    assert items["OB-1"].discrepancy_code == "OVERBILLED"
    assert items["OB-1"].settlement_status == "disputed"
    assert items["OB-1"].platform_fee_minor == 9
    assert items["OB-1"].holdback_minor == 63
    assert items["OB-1"].net_payout_minor == 428
    assert items["OB-1"].net_payout_display == "4.28"

    assert items["OB-2"].discrepancy_code == "OK"
    assert items["OB-2"].settlement_status == "settled"
    assert items["OB-2"].billed_display == "2001"

    assert items["OB-3"].discrepancy_code == "UNDERBILLED"
    assert items["OB-3"].settlement_status == "partially_settled"

    assert items["OB-4"].discrepancy_code == "MISSING_LEDGER"
    assert items["OB-4"].settlement_status == "pending"
    assert items["OB-4"].total_billed_minor == 0

    assert items["OB-5"].discrepancy_code == "MISSING_LEDGER"
    assert items["OB-5"].settlement_status == "pending"

    persisted = repo.fetch_persisted_items("ORACLE-RUN")
    assert len(persisted) == 5

    snap_path.write_text(json.dumps(snapshot.to_dict()), encoding="utf-8")
"""
        py_proc = subprocess.run(
            ["python3", "-c", py_script, str(workspace), str(db_path), str(snap_path)],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=60,
        )
        if py_proc.returncode != 0:
            errors.append(
                f"Hidden Python oracle failed: {(py_proc.stderr or py_proc.stdout).strip()[:400]}"
            )
            return errors

        js_script = """
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [workspace, snapPath] = process.argv.slice(1);
const loadMod = (rel) => import(pathToFileURL(path.join(workspace, rel)).href);

const { loadPolicy } = await loadMod("js_reporter/policy_client.mjs");
const { buildPayoutReport, computeBpsAmount, formatMinorAmount } = await loadMod("js_reporter/report_builder.mjs");
const { validateSnapshot } = await loadMod("js_reporter/validator.mjs");

const policy = loadPolicy(path.join(workspace, "config", "policies.json"));
const snapshot = JSON.parse(fs.readFileSync(snapPath, "utf8"));

assert.equal(computeBpsAmount(500, 1250), 63);
assert.equal(computeBpsAmount(600, 175), 11);
assert.equal(formatMinorAmount(2001, "JPY", policy), "2001");
assert.equal(formatMinorAmount(-7, "GBP", policy), "-0.07");

const res = validateSnapshot(snapshot, policy);
assert.deepEqual(res.errors, []);
assert.equal(res.valid, true);

// Negative checks: legacy status & out-of-tolerance OK must be rejected
const badStatus = structuredClone(snapshot);
badStatus.items.find((x) => x.batch_id === "OB-3").settlement_status = "partial";
assert.equal(validateSnapshot(badStatus, policy).valid, false);

const badTol = structuredClone(snapshot);
const ob2 = badTol.items.find((x) => x.batch_id === "OB-2");
ob2.total_billed_minor = 2002;
ob2.variance_minor = 2;
assert.equal(validateSnapshot(badTol, policy).valid, false);

const report = buildPayoutReport(snapshot, policy);
const gbp = report.currency_summaries.find((c) => c.currency === "GBP");
assert.equal(gbp.net_payout_minor, 428);
assert.equal(gbp.net_payout_display, "4.28");
const jpy = report.currency_summaries.find((c) => c.currency === "JPY");
assert.equal(jpy.billed_display, "2001");
"""
        js_proc = subprocess.run(
            ["node", "--input-type=module", "-e", js_script, str(workspace), str(snap_path)],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=60,
        )
        if js_proc.returncode != 0:
            errors.append(
                f"Hidden Node.js oracle failed: {(js_proc.stderr or js_proc.stdout).strip()[:400]}"
            )
    return errors


def verify(workspace: Path) -> dict:
    errors: list[str] = []

    py_proc = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests", "-p", "test_*.py", "-v"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    py_combined = (py_proc.stdout + "\n" + py_proc.stderr).strip()
    py_total = _parse_python_test_count(py_combined)
    py_ok = py_proc.returncode == 0 and py_total >= 5
    if py_proc.returncode != 0:
        errors.append(f"Python unittest failed:\n{py_combined[-600:]}")
    elif py_total < 5:
        errors.append(f"Python unittest ran too few tests ({py_total} < 5)")

    js_proc = subprocess.run(
        ["node", "--test", "--test-reporter=tap", "tests/test_reporter.mjs"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    js_combined = (js_proc.stdout + "\n" + js_proc.stderr).strip()
    js_passed, js_total = _parse_node_test_counts(js_combined)
    js_ok = js_proc.returncode == 0 and js_total >= 4 and js_passed == js_total
    if js_proc.returncode != 0:
        errors.append(f"Node.js tests failed:\n{js_combined[-600:]}")
    elif js_total < 4:
        errors.append(f"Node.js tests ran too few tests ({js_total} < 4)")

    oracle_errors = _run_hidden_oracle(workspace)
    errors.extend(oracle_errors)
    oracle_ok = len(oracle_errors) == 0

    tests_total = py_total + js_total + 1
    tests_passed = (py_total if py_ok else 0) + (js_passed if js_ok else 0) + (1 if oracle_ok else 0)
    passed = py_ok and js_ok and oracle_ok

    return {
        "oracle_passed": passed,
        "compiler_ok": passed,
        "tests_passed": tests_passed,
        "tests_total": tests_total,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
