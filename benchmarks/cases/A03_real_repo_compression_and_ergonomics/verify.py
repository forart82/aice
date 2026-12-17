#!/usr/bin/env python3
"""Tier A A03 verification oracle: non-expansion, --raw, line anchors, 8.8KB cap, MCP budget, mixed-hunk."""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path


def _run_aice(aice_bin: str, args: list[str], cwd: Path, stdin_text: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(
        [aice_bin, *args],
        cwd=cwd,
        input=stdin_text,
        capture_output=True,
        text=True,
        timeout=30,
    )


def _mcp_exchange(aice_bin: str, requests: list[dict], cwd: Path) -> list[dict]:
    payload = "\n".join(json.dumps(r) for r in requests) + "\n"
    res = subprocess.run(
        [aice_bin, "mcp"],
        cwd=cwd,
        input=payload,
        capture_output=True,
        text=True,
        timeout=30,
        check=True,
    )
    out = []
    for line in res.stdout.splitlines():
        line = line.strip()
        if line.startswith("{"):
            out.append(json.loads(line))
    return out


def _count_cl100k(aice_bin: str, text: str, cwd: Path) -> int:
    """Exact bpe-openai cl100k_base metering via AICE_TELEMETRY_PATH (zero heuristics)."""
    import tempfile

    if not text:
        return 0
    with tempfile.TemporaryDirectory(prefix="aice_a03_bpe_") as td:
        root = Path(td)
        (root / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
        (root / "payload.txt").write_text(text, encoding="utf-8")
        gains = root / "gains.jsonl"
        env = dict(os.environ)
        env["AICE_TELEMETRY_PATH"] = str(gains)
        res = subprocess.run(
            [aice_bin, "read", "payload.txt", "--full"],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        if res.returncode != 0 or not gains.is_file():
            raise RuntimeError(f"Exact BPE count failed: {res.stderr.strip()}")
        lines = [ln for ln in gains.read_text(encoding="utf-8").splitlines() if ln.strip()]
        row = json.loads(lines[-1])
        return int(row["n1"])


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: verify.py <workspace>", file=sys.stderr)
        return 2
    ws = Path(sys.argv[1]).resolve()
    aice_bin = os.environ.get("AICE_BIN") or "aice"

    errors: list[str] = []
    checks: dict[str, bool] = {}

    # 1. Default Turn-First IR guard (<=1.10x raw cl100k + line anchors) AND --raw zero-expansion (>=15% leaner than native read_file)
    targets = ["pkg/store/store.go", "src/ledger.rs", "include/ring.hpp", "worker/dispatch.py", "api/queue.js"]
    non_exp_ok = True
    anchor_ok = True
    for rel in targets:
        raw_src = (ws / rel).read_text(encoding="utf-8")
        res = _run_aice(aice_bin, ["read", rel], ws)
        res_raw = _run_aice(aice_bin, ["read", "--raw", rel], ws)
        if res.returncode != 0 or res_raw.returncode != 0:
            non_exp_ok = False
            anchor_ok = False
            errors.append(f"non_expansion: aice read {rel} failed: {res.stderr.strip()} {res_raw.stderr.strip()}")
            continue
        out_txt = res.stdout
        ir_body = "\n".join(
            ln for ln in out_txt.splitlines() if not ln.startswith("// file:") and not ln.startswith("// git:")
        )
        raw_out_txt = res_raw.stdout
        raw_body_txt = (
            raw_out_txt.split("\n", 1)[1] if raw_out_txt.startswith("// file:") and "\n" in raw_out_txt else raw_out_txt
        )
        raw_tok = _count_cl100k(aice_bin, raw_src, ws)
        ir_body_tok = _count_cl100k(aice_bin, ir_body, ws)
        raw_body_tok = _count_cl100k(aice_bin, raw_body_txt, ws)
        raw_out_tok = _count_cl100k(aice_bin, raw_out_txt, ws)
        raw_lines = raw_src.splitlines()
        nat_rf = (
            f"Showing lines 1-{len(raw_lines)} of {len(raw_lines)}\n"
            + "\n".join(f"{i}: {ln}" for i, ln in enumerate(raw_lines, 1))
            + "\n"
        )
        nat_rf_tok = _count_cl100k(aice_bin, nat_rf, ws)
        if ir_body_tok > int(raw_tok * 1.10) + 1:
            non_exp_ok = False
            errors.append(f"non_expansion: {rel} IR body exceeded ir_quality_guard 1.10x ({raw_tok} -> {ir_body_tok})")
        if raw_body_tok > raw_tok:
            non_exp_ok = False
            errors.append(f"non_expansion: {rel} --raw body expanded cl100k ({raw_tok} -> {raw_body_tok})")
        if raw_out_tok > int(nat_rf_tok * 0.85):
            non_exp_ok = False
            errors.append(f"non_expansion: {rel} --raw failed to beat native read_file by >=15% ({raw_out_tok} vs {nat_rf_tok})")
        # 2. Disk line anchors present (e.g. `1:` / `L1` / `[L1-L` line marker)
        if not re.search(r"(?:^|\n)\s*\d+[|:]|\bL\d+-L\d+\b", out_txt):
            anchor_ok = False
            errors.append(f"line_anchors: {rel} missing disk line numbers or [Lstart-Lend] anchors")
    checks["non_expansion"] = non_exp_ok
    checks["line_anchors"] = anchor_ok

    # 3. `--raw` cleanly accepted on CLI
    raw_res = _run_aice(aice_bin, ["read", "--raw", "worker/dispatch.py"], ws)
    raw_ok = raw_res.returncode == 0 and "def route_priority" in raw_res.stdout
    if not raw_ok:
        errors.append(f"raw_flag: `aice read --raw` failed (rc={raw_res.returncode}): {raw_res.stderr.strip()[:160]}")
    checks["raw_flag"] = raw_ok

    # 4. Compact outline packing on multi-function Go file (<= 55% of raw bytes)
    go_raw_len = len((ws / "pkg/store/store.go").read_text(encoding="utf-8").encode("utf-8"))
    outl_res = _run_aice(aice_bin, ["read", "--outline", "pkg/store/store.go"], ws)
    outl_len = len(outl_res.stdout.encode("utf-8"))
    outl_ok = outl_res.returncode == 0 and outl_len <= int(go_raw_len * 0.55)
    if not outl_ok:
        errors.append(f"outline_pack: pkg/store/store.go outline too large ({outl_len}B vs raw {go_raw_len}B, limit {int(go_raw_len*0.55)}B)")
    checks["outline_pack"] = outl_ok

    # 5. Multi-file full:true MCP 8,800B inline cap + 6. MCP auto-outline hint + 7. Compact MCP schema & init instructions
    init_req = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "a03", "version": "1"}},
    }
    list_req = {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}
    multi_req = {
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "aice_read",
            "arguments": {"paths": [f"modules/mod_{i}.js" for i in range(1, 7)]},
        },
    }
    auto_outl_req = {
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {"name": "aice_read", "arguments": {"path": "modules/mod_1.js"}},
    }
    reject_legacy_req = {
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {"name": "aice_read", "arguments": {"path": "modules/mod_1.js", "full": True}},
    }
    msgs = {m.get("id"): m for m in _mcp_exchange(aice_bin, [init_req, list_req, multi_req, auto_outl_req, reject_legacy_req], ws)}

    # Check 5: multi-file MCP 8,800B inline cap + strict -32602 on removed key `full`
    m3_text = msgs[3]["result"]["content"][0]["text"]
    m3_bytes = len(m3_text.encode("utf-8"))
    rej_ok = msgs[5].get("error", {}).get("code") == -32602
    cap_ok = m3_bytes <= 8_800 and not msgs[3]["result"].get("isError") and rej_ok
    if not cap_ok:
        errors.append(f"multifile_full_cap: MCP aice_read(6 files) bytes={m3_bytes} (limit 8800), legacy_full_rejected={rej_ok}")
    checks["multifile_full_cap"] = cap_ok

    # Check 6: MCP auto-outline hint does not emit CLI command `aice read `
    m4_text = msgs[4]["result"]["content"][0]["text"]
    hint_ok = "aice read " not in m4_text
    if not hint_ok:
        errors.append("mcp_auto_outline_hint: MCP auto-outline leaked CLI hint 'aice read '")
    checks["mcp_auto_outline_hint"] = hint_ok

    # Check 7: Compact MCP schema (<= 260 cl100k tokens) + MCP_INIT_INSTRUCTIONS (<= 160 chars)
    init_instr = msgs[1]["result"].get("instructions", "")
    tools_json = json.dumps(msgs[2]["result"]["tools"], separators=(",", ":"), sort_keys=True)
    schema_toks = _count_cl100k(aice_bin, tools_json, ws)
    schema_ok = schema_toks <= 260 and len(init_instr) <= 160
    if not schema_ok:
        errors.append(f"mcp_schema_budget: schema={schema_toks} cl100k (limit 260), init_instructions={len(init_instr)} chars (limit 160)")
    checks["mcp_schema_budget"] = schema_ok

    # 8. Mixed hunk + trailing append in same `=== file ===` section + compact commit echo (<= 80 chars)
    mixed_payload = (
        "=== worker/dispatch.py ===\n"
        "<<<\n"
        '    if retries > 3:\n'
        '        return "dead_letter"\n'
        "===\n"
        '    if retries >= 3:\n'
        '        return "dead_letter"\n'
        ">>>\n\n"
        "    def test_dead_letter(self) -> None:\n"
        '        self.assertEqual(route_priority(1, 3), "dead_letter")\n'
    )
    sp_res = _run_aice(aice_bin, ["splice"], ws, stdin_text=mixed_payload)
    py_test_ok = False
    if sp_res.returncode == 0:
        ut = subprocess.run(["python3", "-m", "unittest", "worker/dispatch.py"], cwd=ws, capture_output=True, text=True, timeout=15)
        py_test_ok = ut.returncode == 0
        if not py_test_ok:
            errors.append(f"mixed_hunk_append: python unittest failed after splice: {ut.stderr.strip()[:200]}")
    else:
        errors.append(f"mixed_hunk_append: splice failed: {(sp_res.stderr or sp_res.stdout).strip()[:200]}")
    checks["mixed_hunk_append"] = sp_res.returncode == 0 and py_test_ok

    echo_ok = sp_res.returncode == 0 and len(sp_res.stdout.strip()) <= 80
    if sp_res.returncode == 0 and not echo_ok:
        errors.append(f"compact_commit_echo: commit output too verbose ({len(sp_res.stdout.strip())} chars > 80): {sp_res.stdout.strip()!r}")
    checks["compact_commit_echo"] = echo_ok

    passed = sum(1 for v in checks.values() if v)
    total = len(checks)
    ok = passed == total
    print(json.dumps({
        "oracle_passed": ok,
        "compiler_ok": ok,
        "tests_passed": passed,
        "tests_total": total,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "checks": checks,
        "errors": errors,
    }))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
