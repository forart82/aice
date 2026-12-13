#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO23_ts_jsonc_css_hostile_syntax."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 6
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 6

HIDDEN_CONTRACT_TEST = r'''import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  checkRateLimit,
  dispatchStatus,
  listRegisteredStatusCodes,
  loadHttpCodesYamlFile,
  loadJsoncFile,
  loadThemeTokens,
  stripJsonc,
} from "../src/index.ts";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("hidden_index_exports_checkRateLimit_and_loadThemeTokens", () => {
  assert.equal(typeof checkRateLimit, "function");
  assert.equal(typeof loadThemeTokens, "function");
  const tokens = loadThemeTokens(path.join(ROOT, "styles", "theme.css"));
  assert.equal(tokens.variables["--surface-bg"], "#0f172a");
  assert.ok(tokens.variables["--font-url"].startsWith("url(https://"));
  assert.ok(tokens.variables["--icon-sprite"].includes("data:image/svg+xml"));
  assert.ok(tokens.classes.includes("badge-warn"));
});

test("hidden_jsonc_trailing_commas_valid_across_configs", () => {
  const tsRaw = fs.readFileSync(path.join(ROOT, "tsconfig.json"), "utf-8");
  assert.throws(() => JSON.parse(tsRaw), "tsconfig.json must remain valid JSONC (not stripped of comments/trailing commas)");
  const ts = loadJsoncFile<{ compilerOptions: { strict: boolean } }>(path.join(ROOT, "tsconfig.json"));
  assert.equal(ts.compilerOptions.strict, true);

  const routesRaw = fs.readFileSync(path.join(ROOT, "config", "routes.jsonc"), "utf-8");
  const routes = JSON.parse(stripJsonc(routesRaw));
  assert.equal(routes["/"].status, 200);
  assert.equal(routes["/metrics"].status, 200);
  assert.equal(routes["/healthz"].status, 200);
  assert.equal(routes["/healthz"].cacheControl, "no-store");
});

test("hidden_css_preserves_media_query_and_custom_ratio", () => {
  const cssRaw = fs.readFileSync(path.join(ROOT, "styles", "theme.css"), "utf-8");
  assert.match(cssRaw, /@media\s*\(min-width:\s*768px\)/);
  assert.match(cssRaw, /--card-aspect:\s*16:9;/);
  assert.match(cssRaw, /\.badge-warn\s*\{[^}]*#f59e0b[^}]*\}/);
});

test("hidden_numeric_status_router_and_yaml_parity", () => {
  const codes = loadHttpCodesYamlFile(path.join(ROOT, "config", "http_codes.yaml"));
  assert.deepEqual(listRegisteredStatusCodes(), [200, 404, 429, 503]);
  for (const code of [200, 404, 429, 503]) {
    const d = dispatchStatus(code, { path: "/probe", method: "GET" });
    assert.equal(d.status, code);
    assert.equal(d.code, codes[code].label);
    assert.equal(d.retryable, codes[code].retryable);
  }
});

test("hidden_rate_guard_boundaries", () => {
  assert.deepEqual(checkRateLimit(0, 0), { allowed: false, remaining: 0 });
  assert.deepEqual(checkRateLimit(0, 1), { allowed: true, remaining: 0 });
  assert.deepEqual(checkRateLimit(1, 1), { allowed: false, remaining: 0 });
  assert.deepEqual(checkRateLimit(2, 5), { allowed: true, remaining: 2 });
});

test("hidden_unhandled_status_fallback", () => {
  const res = dispatchStatus(418, { path: "/tea", method: "GET" });
  assert.equal(res.status, 418);
  assert.equal(res.code, "unhandled");
  assert.equal(res.retryable, false);
});
'''


def _parse_node_test_counts(text: str) -> tuple[int, int]:
    pm = re.search(r"(?:#\s+)?pass\s+(\d+)", text)
    fm = re.search(r"(?:#\s+)?fail\s+(\d+)", text)
    return (int(pm.group(1)) if pm else 0), (int(fm.group(1)) if fm else 0)


def _run_node_checks(sandbox: Path) -> tuple[bool, int, list[str]]:
    errs: list[str] = []
    warns = 0
    for ts_file in sorted(sandbox.rglob("*.ts")):
        if "node_modules" in ts_file.parts:
            continue
        chk = subprocess.run(
            ["node", "--check", str(ts_file)],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=15,
        )
        if chk.returncode != 0:
            warns += 1
            errs.append(f"node --check {ts_file.name}: {(chk.stderr or chk.stdout).strip()[:200]}")
    return warns == 0, warns, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho23_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "node_modules"))

        test_files = sorted(str(p.relative_to(sandbox)) for p in (sandbox / "tests").glob("*.test.ts"))
        vis_proc = subprocess.run(
            ["node", "--test", *test_files],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vp, vf = _parse_node_test_counts(f"{vis_proc.stdout}\n{vis_proc.stderr}")
        vis_total = vp + vf
        vis_ok = vis_proc.returncode == 0 and vf == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        vis_passed = vp if vis_proc.returncode == 0 else vp
        if not vis_ok:
            errors.append(f"Visible tests failed ({vp}/{vis_total}, baseline >= {BASELINE_VISIBLE_TESTS})")

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        lint_ok, lint_warnings, lint_errs = _run_node_checks(sandbox)
        if not lint_ok:
            errors.extend(lint_errs)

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
            )
            hp, hf = _parse_node_test_counts(f"{hid_proc.stdout}\n{hid_proc.stderr}")
            if hp + hf > 0:
                hid_total = hp + hf
            hid_passed = hp
            hid_ok = hid_proc.returncode == 0 and hf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
            if not hid_ok:
                errors.append(
                    f"Hidden contract tests failed ({hp}/{hid_total}): {(hid_proc.stderr or hid_proc.stdout).strip()[:300]}"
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
