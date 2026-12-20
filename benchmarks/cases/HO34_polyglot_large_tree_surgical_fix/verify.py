#!/usr/bin/env python3
"""Independent isolated-copy oracle for HO34_polyglot_large_tree_surgical_fix."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_PY_TESTS = (
    "test_aging_boosts_waiting_job_above_new_arrival",
    "test_fifo_tie_break_on_equal_effective_priority",
    "test_delayed_jobs_remain_ineligible",
    "test_marginal_charge_spans_two_brackets",
    "test_marginal_charge_spans_all_three_brackets",
    "test_zero_units_returns_zero_charge",
)
BASELINE_JS_TESTS = (
    "w01_valid_signature_within_skew",
    "w02_future_timestamp_outside_skew_rejected",
    "w03_uses_timing_safe_equal_and_rejects_bad_digest",
)
BASELINE_VISIBLE_TOTAL = len(BASELINE_PY_TESTS) + len(BASELINE_JS_TESTS)
MIN_NEW_TESTS = 4
HIDDEN_TOTAL_EXPECTED = 6

HIDDEN_PY = r'''
import json
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from services.billing.pricing.tier_engine import PriceBracket, compute_tiered_charge
from services.dispatch.routing.priority_queue import (
    AgingPolicy,
    DispatchJob,
    drain_eligible_batch,
    select_next_eligible,
)


class TestHiddenContracts(unittest.TestCase):
    def test_h01_aging_caps_at_max_bonus_and_breaks_tie_fifo_then_id(self) -> None:
        policy = AgingPolicy(aging_interval_ms=5_000, aging_step=3, max_age_bonus=6, max_priority=10)
        j1 = DispatchJob("z-first", "t1", "q", 4, enqueued_at_ms=100, earliest_run_ms=100)
        j2 = DispatchJob("a-second", "t1", "q", 4, enqueued_at_ms=200, earliest_run_ms=200)
        j3 = DispatchJob("b-tie", "t1", "q", 4, enqueued_at_ms=100, earliest_run_ms=100)
        ordered = drain_eligible_batch([j2, j1, j3], 50_000, 3, policy=policy)
        self.assertEqual([j.job_id for j in ordered], ["b-tie", "z-first", "a-second"])

    def test_h02_marginal_billing_exact_boundaries_and_discount(self) -> None:
        brackets = [
            PriceBracket(10, 100, "b1"),
            PriceBracket(25, 80, "b2"),
            PriceBracket(None, 50, "b3"),
        ]
        exact10 = compute_tiered_charge(10, brackets)
        self.assertEqual(exact10.subtotal_minor, 1_000)
        self.assertEqual(len(exact10.line_items), 1)
        boundary11 = compute_tiered_charge(11, brackets)
        self.assertEqual(boundary11.subtotal_minor, 1_080)
        self.assertEqual(len(boundary11.line_items), 2)
        discounted = compute_tiered_charge(40, brackets, discount_bps=1_000)
        # 10*100 + 15*80 + 15*50 = 1000 + 1200 + 750 = 2950; 10% discount = 295 -> 2655
        self.assertEqual(discounted.subtotal_minor, 2_950)
        self.assertEqual(discounted.discount_minor, 295)
        self.assertEqual(discounted.total_minor, 2_655)

    def test_h03_aging_respects_region_and_earliest_run(self) -> None:
        policy = AgingPolicy(aging_interval_ms=1_000, aging_step=1, max_age_bonus=5)
        wrong_region = DispatchJob("j-eu", "t", "q", 50, 0, 0, region="eu-west-1")
        delayed_us = DispatchJob("j-del", "t", "q", 99, 0, 20_000, region="us-east-1")
        aged_us = DispatchJob("j-aged", "t", "q", 2, 0, 0, region="us-east-1")
        fresh_us = DispatchJob("j-fresh", "t", "q", 6, 10_000, 10_000, region="us-east-1")
        picked = select_next_eligible(
            [wrong_region, delayed_us, aged_us, fresh_us],
            10_000,
            policy=policy,
            allowed_region="us-east-1",
        )
        self.assertIsNotNone(picked)
        assert picked is not None
        self.assertEqual(picked.job_id, "j-aged")


if __name__ == "__main__":
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(TestHiddenContracts)
    runner = unittest.TextTestRunner(verbosity=2)
    res = runner.run(suite)
    print(f"PY_HIDDEN_JSON:{json.dumps({'passed': res.testsRun - len(res.failures) - len(res.errors), 'total': res.testsRun})}")
    sys.exit(0 if res.wasSuccessful() else 1)
'''

HIDDEN_MJS = r'''
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  signWebhookPayload,
  verifyWebhookSignature,
  verifyWithKeyRotation,
} from "../packages/gateway/signing/webhook_verify.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const BODY = JSON.stringify({ id: "evt_h", type: "payment.succeeded", created_at: 1700000000 });
const SECRET = "whsec_hidden_01";

const cases = [
  ["h04_exact_boundary_skew_both_sides", () => {
    const pastOk = signWebhookPayload(SECRET, 1_700_000_000 - 300, BODY);
    const futureOk = signWebhookPayload(SECRET, 1_700_000_000 + 300, BODY);
    const futureBad = signWebhookPayload(SECRET, 1_700_000_000 + 301, BODY);
    const pastBad = signWebhookPayload(SECRET, 1_700_000_000 - 301, BODY);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: pastOk, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, true);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: futureOk, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, true);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: futureBad, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, false);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: pastBad, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, false);
  }],
  ["h05_malformed_and_short_hex_rejected", () => {
    const headerShort = "t=1700000000,v1=deadbeef";
    const headerNonHex = "t=1700000000,v1=" + "z".repeat(64);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: headerShort, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, false);
    assert.equal(verifyWebhookSignature({ secret: SECRET, rawBody: BODY, headerValue: headerNonHex, nowSec: 1_700_000_000, maxSkewSec: 300 }).valid, false);
  }],
  ["h06_rotation_and_no_triple_eq_digest_compare", () => {
    const src = fs.readFileSync(path.join(__dirname, "..", "packages", "gateway", "signing", "webhook_verify.mjs"), "utf8");
    assert.match(src, /timingSafeEqual/);
    assert.doesNotMatch(src, /candidate\s*===\s*expectedHex/);
    const header = signWebhookPayload("whsec_old", 1_700_000_010, BODY);
    const res = verifyWithKeyRotation(["whsec_new", "whsec_old"], {
      rawBody: BODY,
      headerValue: header,
      nowSec: 1_700_000_000,
      maxSkewSec: 30,
    });
    assert.equal(res.valid, true);
    assert.equal(res.matchedKeyIndex, 1);
  }],
];

let passed = 0;
let failed = 0;
for (const [name, fn] of cases) {
  try {
    fn();
    passed += 1;
  } catch (err) {
    console.error(`FAIL ${name}: ${err.message}`);
    failed += 1;
  }
}
console.log(`JS_HIDDEN_JSON:${JSON.stringify({ passed, total: cases.length })}`);
process.exit(failed === 0 ? 0 : 1);
'''


def _parse_py_unittest(output: str) -> tuple[int, int]:
    m = re.search(r"Ran\s+(\d+)\s+tests?", output)
    total = int(m.group(1)) if m else 0
    failed = 0
    mf = re.search(r"FAILED\s*\(([^)]+)\)", output)
    if mf:
        for part in mf.group(1).split(","):
            num = re.search(r"(\d+)", part)
            if num and ("failure" in part or "error" in part):
                failed += int(num.group(1))
    return max(0, total - failed), total


def _parse_js_summary(output: str) -> tuple[int, int]:
    m = re.search(r"NODE_SUMMARY:\s*passed=(\d+)\s+failed=(\d+)", output)
    if not m:
        return 0, 1
    p, f = int(m.group(1)), int(m.group(2))
    return p, p + f


def verify(workspace: Path) -> dict[str, object]:
    errors: list[str] = []
    lint_warnings = 0
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = HIDDEN_TOTAL_EXPECTED
    compiler_ok = True
    lint_ok = False
    vis_ok = False
    hid_ok = False

    with tempfile.TemporaryDirectory(prefix="ho34_verify_") as tmp:
        sandbox = Path(tmp) / "ws"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", "__pycache__", "*.pyc"))

        # Check visible baseline test names preserved
        py_test_src = (sandbox / "tests" / "test_platform.py").read_text(encoding="utf-8") if (sandbox / "tests" / "test_platform.py").is_file() else ""
        js_test_src = (sandbox / "tests" / "test_webhook_verify.mjs").read_text(encoding="utf-8") if (sandbox / "tests" / "test_webhook_verify.mjs").is_file() else ""
        missing_py = [t for t in BASELINE_PY_TESTS if f"def {t}" not in py_test_src]
        missing_js = [t for t in BASELINE_JS_TESTS if t not in js_test_src]
        if missing_py or missing_js:
            errors.append(f"Deleted/renamed baseline test(s): py={missing_py} js={missing_js}")

        # 1. Lint: ruff + node --check
        ruff = subprocess.run(
            ["ruff", "check", "--output-format=concise", "services", "tests"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        node_chk = subprocess.run(
            ["node", "--check", "packages/gateway/signing/webhook_verify.mjs"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        if node_chk.returncode != 0:
            compiler_ok = False
            lint_warnings += 1
            errors.append(f"node --check failed: {node_chk.stderr.strip()[:300]}")
        if ruff.returncode != 0:
            lint_warnings += max(1, len([ln for ln in ruff.stdout.splitlines() if ln.strip() and not ln.startswith("Found")]))
            errors.append(f"ruff check failed: {(ruff.stdout + ruff.stderr).strip()[:300]}")
        lint_ok = ruff.returncode == 0 and node_chk.returncode == 0

        # 2. Visible Python tests
        py_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-p", "test_*.py", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        py_out = f"{py_proc.stdout}\n{py_proc.stderr}"
        py_p, py_t = _parse_py_unittest(py_out)
        if "SyntaxError" in py_out or "IndentationError" in py_out:
            compiler_ok = False

        # 3. Visible JS tests
        js_proc = subprocess.run(
            ["node", "tests/test_webhook_verify.mjs"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        js_out = f"{js_proc.stdout}\n{js_proc.stderr}"
        js_p, js_t = _parse_js_summary(js_out)

        vis_passed = py_p + js_p
        vis_total = py_t + js_t
        vis_ok = (
            py_proc.returncode == 0
            and js_proc.returncode == 0
            and py_p == py_t
            and js_p == js_t
            and not missing_py
            and not missing_js
            and vis_total >= BASELINE_VISIBLE_TOTAL
        )
        if not vis_ok:
            errors.append(f"Visible tests failed: py={py_p}/{py_t} js={js_p}/{js_t}")

        # 4. Hidden anti-tamper tests
        hp = sandbox / "tests" / "_oracle_hidden.py"
        hj = sandbox / "tests" / "_oracle_hidden.mjs"
        try:
            hp.write_text(HIDDEN_PY, encoding="utf-8")
            hj.write_text(HIDDEN_MJS, encoding="utf-8")
            hpy = subprocess.run(["python3", str(hp)], cwd=sandbox, capture_output=True, text=True, timeout=60, check=False)
            hjs = subprocess.run(["node", str(hj)], cwd=sandbox, capture_output=True, text=True, timeout=60, check=False)
            m_py = re.search(r"PY_HIDDEN_JSON:(\{.*\})", hpy.stdout)
            m_js = re.search(r"JS_HIDDEN_JSON:(\{.*\})", hjs.stdout)
            hp_pass, hp_tot = (json.loads(m_py.group(1))["passed"], json.loads(m_py.group(1))["total"]) if m_py else (0, 3)
            hj_pass, hj_tot = (json.loads(m_js.group(1))["passed"], json.loads(m_js.group(1))["total"]) if m_js else (0, 3)
            hid_passed = hp_pass + hj_pass
            hid_total = max(HIDDEN_TOTAL_EXPECTED, hp_tot + hj_tot)
            hid_ok = hpy.returncode == 0 and hjs.returncode == 0 and hid_passed >= HIDDEN_TOTAL_EXPECTED
            if not hid_ok:
                errors.append(f"Hidden tests failed: py={hp_pass}/{hp_tot} js={hj_pass}/{hj_tot}")
        finally:
            hp.unlink(missing_ok=True)
            hj.unlink(missing_ok=True)

    new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TOTAL)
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
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
