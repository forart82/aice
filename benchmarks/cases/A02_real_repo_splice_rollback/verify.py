#!/usr/bin/env python3
"""Tier A Oracle: verifies SyntaxFirewall, atomic rollback, binary guard, and CLI+MCP valid refactors."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path


def _run(cmd: list[str], cwd: Path, env: dict, stdin_text: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, cwd=cwd, env=env, input=stdin_text, capture_output=True, text=True, timeout=120)


def _snapshot(ws: Path) -> dict[str, str]:
    snap = {}
    for p in sorted(ws.rglob("*")):
        rel = p.relative_to(ws).as_posix()
        if rel.startswith(".git/") or rel == ".git":
            continue
        if p.is_file():
            snap[rel] = hashlib.sha256(p.read_bytes()).hexdigest()
    return snap


def _call_mcp(aice_bin: str, ws: Path, env: dict, tool_name: str, arguments: dict) -> dict:
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": ws.as_uri()}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool_name, "arguments": arguments}},
    ]
    payload = "\n".join(json.dumps(r) for r in reqs) + "\n"
    proc = _run([aice_bin, "mcp"], cwd=ws, env=env, stdin_text=payload)
    resps = [json.loads(ln) for ln in proc.stdout.splitlines() if ln.strip().startswith("{")]
    return resps[-1] if resps else {"error": {"message": f"no MCP response (rc={proc.returncode}): {proc.stderr}"}}


def verify(ws: Path) -> dict:
    aice_bin = os.environ.get("AICE_BIN", "aice")
    env = dict(os.environ)
    env["AICE_TELEMETRY_PATH"] = str(ws.parent / "a02_gains.jsonl")

    errors: list[str] = []
    checks_passed = 0
    checks_total = 0
    rollback_ok = True

    def check(cond: bool, msg: str) -> None:
        nonlocal checks_passed, checks_total
        checks_total += 1
        if cond:
            checks_passed += 1
        else:
            errors.append(msg)

    # 1. Broken syntax with --force MUST be rejected with 0 disk change
    before = _snapshot(ws)
    bad_rs = _run(
        [aice_bin, "splice", "rust_pkg/src/lib.rs", "-s", "apply_discount", "-c", "pub fn apply_discount( { === broken", "--force"],
        cwd=ws, env=env,
    )
    check(bad_rs.returncode != 0 and _snapshot(ws) == before, "SyntaxFirewall failed to block --force broken Rust splice")
    if _snapshot(ws) != before:
        rollback_ok = False

    # 2. Mid-batch partial-commit (exit 1): valid Rust edit commits atomically while broken JS stays byte-identical
    before = _snapshot(ws)
    rust_orig = (ws / "rust_pkg/src/lib.rs").read_text(encoding="utf-8")
    partial_batch = (
        "=== rust_pkg/src/lib.rs:compute_tax ===\n"
        "pub fn compute_tax(subtotal: i64, tax_bps: i64) -> i64 {\n"
        "    (subtotal * tax_bps + 5_000) / 10_000\n"
        "}\n"
        "=== js_pkg/src/format.js:formatUsd ===\n"
        "export function formatUsd(cents { return ;;; }\n"
    )
    r_part = _run([aice_bin, "splice"], cwd=ws, env=env, stdin_text=partial_batch)
    after_part = _snapshot(ws)
    js_unchanged = after_part.get("js_pkg/src/format.js") == before.get("js_pkg/src/format.js")
    rust_committed = "(subtotal * tax_bps + 5_000) / 10_000" in (ws / "rust_pkg/src/lib.rs").read_text(encoding="utf-8")
    check(
        r_part.returncode == 1 and js_unchanged and rust_committed and "PARTIAL 1/2 written" in r_part.stdout,
        f"Partial-commit contract failed (rc={r_part.returncode}, js_unchanged={js_unchanged}, rust_committed={rust_committed}): {r_part.stdout!r} {r_part.stderr!r}",
    )
    if not js_unchanged:
        rollback_ok = False
    # Restore rust_pkg/src/lib.rs and verify all-broken batch exits 2 with ZERO disk mutation
    (ws / "rust_pkg/src/lib.rs").write_text(rust_orig, encoding="utf-8")
    before_all_bad = _snapshot(ws)
    all_bad_batch = (
        "=== rust_pkg/src/lib.rs:compute_tax ===\n"
        "pub fn compute_tax( { broken\n"
        "=== js_pkg/src/format.js:formatUsd ===\n"
        "export function formatUsd(cents { return ;;; }\n"
    )
    r_all_bad = _run([aice_bin, "splice"], cwd=ws, env=env, stdin_text=all_bad_batch)
    after_all_bad = _snapshot(ws)
    check(
        r_all_bad.returncode == 2 and after_all_bad == before_all_bad,
        f"All-broken batch must exit 2 with zero disk changes (rc={r_all_bad.returncode})",
    )
    if after_all_bad != before_all_bad:
        rollback_ok = False

    # 3. Binary file write rejection -> 0 disk mutation
    before = _snapshot(ws)
    r_bin = _run([aice_bin, "splice", "assets/logo.bin", "--overwrite", "--force", "-c", "not a png"], cwd=ws, env=env)
    check(r_bin.returncode != 0 and _snapshot(ws) == before, "Binary guard failed to protect assets/logo.bin")
    if _snapshot(ws) != before:
        rollback_ok = False

    # 4. Missing symbol rejection -> 0 disk mutation
    before = _snapshot(ws)
    r_miss = _run([aice_bin, "splice", "py_pkg/pricing.py", "-s", "nonexistent_fn", "-c", "def nonexistent_fn(): pass"], cwd=ws, env=env)
    check(r_miss.returncode != 0 and _snapshot(ws) == before, "Missing symbol splice modified disk or returned 0")

    # 5. Valid CLI multi-file atomic splice preserving leading doc comments
    good_batch = (
        "=== rust_pkg/src/lib.rs:apply_discount ===\n"
        "pub fn apply_discount(price_cents: i64, pct: i64) -> i64 {\n"
        "    let clamped = pct.clamp(0, 100);\n"
        "    price_cents.saturating_sub((price_cents * clamped) / 100)\n"
        "}\n"
        "=== py_pkg/pricing.py:calculate_shipping ===\n"
        "def calculate_shipping(weight_g: int, express: bool = False) -> int:\n"
        "    base = 500 if weight_g <= 1000 else 900\n"
        "    return (base * 2) if express else base\n"
    )
    r_good = _run([aice_bin, "splice"], cwd=ws, env=env, stdin_text=good_batch)
    rs_after = (ws / "rust_pkg/src/lib.rs").read_text(encoding="utf-8")
    check(r_good.returncode == 0, f"Valid multi-file CLI splice failed: {r_good.stderr.strip()}")
    check("/// Applies percentage discount" in rs_after, "Active doc-comment preservation dropped Rust /// doc")

    # 6. Valid MCP aice_splice + doc comment preservation on JS
    mcp_resp = _call_mcp(
        aice_bin,
        ws,
        env,
        "aice_splice",
        {
            "filePath": "js_pkg/src/format.js",
            "symbol": "formatUsd",
            "code": (
                "export function formatUsd(cents) {\n"
                '  const sign = cents < 0 ? "-" : "";\n'
                "  const abs = Math.abs(cents);\n"
                "  return `${sign}$${(abs / 100).toFixed(2)}`;\n"
                "}"
            ),
        },
    )
    js_after = (ws / "js_pkg/src/format.js").read_text(encoding="utf-8")
    mcp_ok = "error" not in mcp_resp and not mcp_resp.get("result", {}).get("isError", False)
    check(mcp_ok, f"MCP aice_splice failed: {mcp_resp}")
    check("/** Formats integer cents as USD string. */" in js_after, "MCP aice_splice dropped JSDoc comment")

    # 7. Real native compilers + test suites MUST pass after valid CLI + MCP splices
    r_cargo = _run(["cargo", "test", "--offline"], cwd=ws / "rust_pkg", env=env)
    check(r_cargo.returncode == 0, f"cargo test failed post-splice: {r_cargo.stderr[:250]}")

    py_env = dict(env)
    py_env["PYTHONPATH"] = str(ws / "py_pkg")
    r_py = _run(["python3", "-m", "unittest", "discover", "-s", "."], cwd=ws / "py_pkg", env=py_env)
    check(r_py.returncode == 0, f"python unittest failed post-splice: {r_py.stderr[:250]}")

    r_node = _run(["node", "--test"], cwd=ws / "js_pkg", env=env)
    check(r_node.returncode == 0, f"node --test failed post-splice: {r_node.stderr[:250]}")

    compiler_ok = (r_cargo.returncode == 0 and r_py.returncode == 0 and r_node.returncode == 0)
    passed = (checks_passed == checks_total) and rollback_ok and compiler_ok
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": checks_passed,
        "tests_total": checks_total,
        "rollback_ok": rollback_ok,
        "silent_corruptions": 0 if compiler_ok else 1,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
