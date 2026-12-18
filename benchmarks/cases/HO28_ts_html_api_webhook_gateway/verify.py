#!/usr/bin/env python3
"""Independent verification oracle for HO28_ts_html_api_webhook_gateway."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 12
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 7

HIDDEN_CONTRACT_TEST = r'''import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  AdminController,
  computeRetryDelayMs,
  escapeHtml,
  loadEndpointsConfig,
  matchEndpoint,
  planNextRetryMs,
  shouldRetryStatus,
  signPayload,
  TemplateRenderer,
  TemplateVariableError,
  verifySignature,
  WebhookController,
} from "../src/index.ts";
import type { DeliveryRecord } from "../src/index.ts";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const ENDPOINTS = loadEndpointsConfig(path.join(ROOT, "config", "endpoints.json"));
const RENDERER = new TemplateRenderer(path.join(ROOT, "templates"));
const WEBHOOK_CTRL = new WebhookController(RENDERER);
const ADMIN_CTRL = new AdminController(RENDERER);

test("hidden_01_hmac_uses_timestamp_dot_payload_format", () => {
  const secret = "whsec_live_987654";
  const ts = 1_710_000_123;
  const body = '{"event":"invoice.paid","amount":4200}';
  const expected = crypto.createHmac("sha256", secret).update(`${ts}.${body}`, "utf8").digest("hex");
  assert.equal(signPayload(secret, ts, body), expected);

  // Exact symmetric tolerance boundaries (past and future skew)
  assert.equal(verifySignature(secret, ts, body, expected, ts + 300, 300).valid, true);
  assert.equal(verifySignature(secret, ts, body, expected, ts - 300, 300).valid, true);
  assert.equal(verifySignature(secret, ts, body, expected, ts + 301, 300).reason, "expired_timestamp");
  assert.equal(verifySignature(secret, ts, body, expected, ts - 301, 300).reason, "expired_timestamp");
});

test("hidden_02_retry_policy_matrix_and_exponential_cap", () => {
  for (const code of [408, 429, 500, 502, 503, 504, 599]) {
    assert.equal(shouldRetryStatus(code), true, `status ${code} must be retryable`);
  }
  for (const code of [200, 204, 301, 400, 401, 403, 404, 422, 600]) {
    assert.equal(shouldRetryStatus(code), false, `status ${code} must not be retryable`);
  }
  assert.equal(computeRetryDelayMs(-2, 250, 5000), 0);
  assert.equal(computeRetryDelayMs(1, 250, 5000), 250);
  assert.equal(computeRetryDelayMs(2, 250, 5000), 500);
  assert.equal(computeRetryDelayMs(4, 250, 5000), 2000);
  assert.equal(computeRetryDelayMs(5, 250, 5000), 4000);
  assert.equal(computeRetryDelayMs(6, 250, 5000), 5000);
  assert.equal(planNextRetryMs(408, 2, 5, 250, 5000), 500);
  assert.equal(planNextRetryMs(422, 1, 5, 250, 5000), 0);
});

test("hidden_03_router_exact_segment_boundary_and_billing_config", () => {
  assert.equal(matchEndpoint("/hooks/order", ENDPOINTS)?.id, "order-events");
  assert.equal(matchEndpoint("/hooks/order/123", ENDPOINTS)?.id, "order-events");
  assert.equal(matchEndpoint("/hooks/orders-archive", ENDPOINTS)?.id, "orders-archive");
  assert.equal(matchEndpoint("/hooks/order-extra", ENDPOINTS), null);

  const billing = ENDPOINTS.find((e) => e.id === "billing-events");
  assert.ok(billing);
  assert.equal(billing.timeoutMs, 5000);
});

test("hidden_04_template_renderer_escapes_all_five_chars_and_throws_on_missing", () => {
  const escaped = escapeHtml(`A & B < C > D "E" 'F'`);
  assert.equal(escaped, "A &amp; B &lt; C &gt; D &quot;E&quot; &#39;F&#39;");
  assert.throws(
    () => RENDERER.render("admin_audit.html", { actor: "a", id: "1" }),
    (err: unknown) => err instanceof TemplateVariableError && err.variableName.length > 0,
  );
});

test("hidden_05_webhook_controller_escaping_and_summary_contract", () => {
  const rec: DeliveryRecord = {
    id: "del-99",
    endpointId: "billing-events",
    dispatchStatus: "retrying",
    attempts: 2,
    lastHttpStatus: 408,
    summary: `Err: <img src=x onerror="pwn()"> & 'bad'`,
    createdAtSec: 1_710_000_000,
  };
  const billing = ENDPOINTS.find((e) => e.id === "billing-events")!;
  const detail = WEBHOOK_CTRL.renderDetail(rec);
  assert.ok(detail.body.includes("Status: retrying"));
  assert.ok(!detail.body.includes("<img"));
  assert.ok(detail.body.includes("&lt;img"));

  const vm = JSON.parse(WEBHOOK_CTRL.jsonSummary(rec, billing).body);
  assert.equal(vm.dispatchStatus, "retrying");
  assert.equal("deliveryState" in vm, false);
  assert.equal(vm.nextRetryMs, 1000);
});

test("hidden_06_admin_controller_sibling_parity_and_header", () => {
  const rec: DeliveryRecord = {
    id: "del-77",
    endpointId: "order-events",
    dispatchStatus: "delivered",
    attempts: 1,
    lastHttpStatus: 200,
    summary: "OK",
    createdAtSec: 1_710_000_000,
  };
  const audit = ADMIN_CTRL.renderAudit("alice<admin>", rec, ENDPOINTS[0]);
  assert.equal(audit.headers["X-Dispatch-Status"], "delivered");
  assert.equal("X-Delivery-State" in audit.headers, false);
  assert.ok(audit.body.includes("alice&lt;admin&gt;"));
  assert.ok(audit.body.includes("<dd>delivered</dd>"));

  const rows = ADMIN_CTRL.exportNdjson([rec]).body.trim().split("\n").map((l) => JSON.parse(l));
  assert.equal(rows.length, 1);
  assert.equal(rows[0].dispatchStatus, "delivered");
  assert.equal("deliveryState" in rows[0], false);
});

test("hidden_07_zero_leftover_deliveryState_references", () => {
  const targets = [
    "src/types.ts",
    "src/controllers/webhook_controller.ts",
    "src/controllers/admin_controller.ts",
    "templates/delivery_detail.html",
    "templates/admin_audit.html",
  ];
  for (const rel of targets) {
    const content = fs.readFileSync(path.join(ROOT, rel), "utf8");
    assert.equal(content.includes("deliveryState"), false, `leftover deliveryState in ${rel}`);
    assert.equal(content.includes("X-Delivery-State"), false, `leftover X-Delivery-State in ${rel}`);
  }
});
'''


def _parse_node_test_counts(text: str) -> tuple[int, int]:
    pm = re.search(r"(?:#|ℹ)?\s*pass\s+(\d+)", text)
    fm = re.search(r"(?:#|ℹ)?\s*fail\s+(\d+)", text)
    return (int(pm.group(1)) if pm else 0), (int(fm.group(1)) if fm else 0)


def _run_syntax_checks(sandbox: Path) -> tuple[bool, int, list[str]]:
    errs: list[str] = []
    warns = 0

    for ts_file in sorted((sandbox / "src").rglob("*.ts")):
        rel = ts_file.relative_to(sandbox).as_posix()
        chk = subprocess.run(
            ["node", "-e", f"import('./{rel}').catch(e => {{ console.error(e.message); process.exit(1); }})"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        if chk.returncode != 0:
            warns += 1
            errs.append(f"ts-import {rel}: {(chk.stderr or chk.stdout).strip()[:200]}")

    for jf in sorted((sandbox / "config").rglob("*.json")):
        try:
            json.loads(jf.read_text(encoding="utf-8"))
        except Exception as exc:
            warns += 1
            errs.append(f"json {jf.name}: {exc}")

    return warns == 0, warns, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho28_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "node_modules"))

        lint_ok, lint_warnings, lint_errs = _run_syntax_checks(sandbox)
        if not lint_ok:
            errors.extend(lint_errs)

        test_files = sorted(str(p.relative_to(sandbox)) for p in (sandbox / "tests").glob("*.test.ts"))
        vis_proc = subprocess.run(
            ["node", "--test", *test_files],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        vp, vf = _parse_node_test_counts(f"{vis_proc.stdout}\n{vis_proc.stderr}")
        vis_total = vp + vf
        vis_ok = vis_proc.returncode == 0 and vf == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        vis_passed = vp
        if not vis_ok:
            errors.append(
                f"Visible tests failed ({vp}/{vis_total}, baseline >= {BASELINE_VISIBLE_TESTS}): "
                f"{(vis_proc.stderr or vis_proc.stdout).strip()[:300]}"
            )

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.test.ts"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
            hid_proc = subprocess.run(
                ["node", "--test", "tests/_oracle_hidden_contract.test.ts"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
                check=False,
            )
            hp, hf = _parse_node_test_counts(f"{hid_proc.stdout}\n{hid_proc.stderr}")
            if hp + hf > 0:
                hid_total = hp + hf
            hid_passed = hp
            hid_ok = hid_proc.returncode == 0 and hf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
            if not hid_ok:
                errors.append(
                    f"Hidden contract tests failed ({hp}/{hid_total}): "
                    f"{(hid_proc.stderr or hid_proc.stdout).strip()[:300]}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": lint_ok,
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
