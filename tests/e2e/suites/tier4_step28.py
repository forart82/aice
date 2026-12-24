"""Tier 4 Step 28 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers Step 28_01 real-world read anti-bloat, hook passthrough, CLI zero-spill cap,
enrichment wall-time budget, and path+search selector hygiene:
  T4-S28-01  Minimal 1-line framing on explicit :Lstart-Lend slices + <=120B non-L1 imports (Rule 04 & 06)
  T4-S28-02  Break-even <=80L shell slice passthrough vs >80L / whole-file rewrites & write denials (Rule 10)
  T4-S28-03  Agent-aware 9,600 B CLI zero-spill cap on single reads, explicit slices & find, with --full/--raw escape hatch (Rule 11)
  T4-S28-04  Hard <=200ms read enrichment wall-time budget prevents >5s cold CLI read stalls on 300-file repo
  T4-S28-05  Path+search selector hygiene strips trailing :Lstart-Lend cleanly on MCP aice_read & CLI search
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import unittest
from pathlib import Path
from typing import Any

from harness.adapter import AiceAdapter
from harness.assertions import assert_exit_code
from harness.reporting import e2e_case
from harness.sandbox import Sandbox

CLI_AGENT_CAP = 8_800


def _git(ws: Path, *args: str) -> None:
    env = os.environ.copy()
    for k, v in (
        ("GIT_AUTHOR_NAME", "S28 Dev"),
        ("GIT_AUTHOR_EMAIL", "s28@example.test"),
        ("GIT_COMMITTER_NAME", "S28 Dev"),
        ("GIT_COMMITTER_EMAIL", "s28@example.test"),
    ):
        env[k] = v
    subprocess.run(["git", *args], cwd=str(ws), env=env, check=True, capture_output=True, text=True)


def _mcp_calls(
    adapter: AiceAdapter, sb: Sandbox, calls: list[dict[str, Any]]
) -> list[dict[str, Any]]:
    reqs: list[dict[str, Any]] = [
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "e2e-s28", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
    ]
    for idx, call in enumerate(calls, start=1):
        reqs.append({"jsonrpc": "2.0", "id": idx, "method": "tools/call", "params": call})
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin)
    assert_exit_code(res, 0, f"mcp exit: {res.stderr}")
    by_id = {
        m["id"]: m
        for line in res.stdout.splitlines()
        if line.strip()
        for m in [json.loads(line)]
        if isinstance(m.get("id"), int)
    }
    return [by_id[i] for i in range(1, len(calls) + 1)]


def _mcp_text(resp: dict[str, Any]) -> str:
    return "".join(c.get("text", "") for c in resp.get("result", {}).get("content", []))


def _run_hook(adapter: AiceAdapter, sb: Sandbox, command: str) -> dict[str, Any]:
    payload = {
        "toolCall": {
            "name": "run_command",
            "args": {"CommandLine": command},
        }
    }
    res = adapter.run_raw(
        sb,
        ["agents", "hook", "--hook=active", "--agent=agy"],
        stdin=json.dumps(payload),
    )
    assert_exit_code(res, 0, f"hook exit for {command!r}: {res.stderr}")
    return json.loads(res.stdout)


class TestTier4Step28(unittest.TestCase):
    """Step 28_01 opaque-box E2E verification against compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-S28-01",
        tier=4,
        feature="F01",
        title="Explicit LineRange slices emit 1-line anchor + <=120B non-L1 imports while whole/Symbol/search keep 4Q",
        tags=("step28", "anti-bloat", "slice-framing"),
    )
    def test_s28_01_minimal_slice_framing_and_4q_preservation(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/tax.rs", "pub fn compute_tax(sub: i64) -> i64 {\n    sub * 20 / 100\n}\n")
            sb.seed_file("src/legacy.rs", "pub fn compute_invoice(sub: i64) -> i64 {\n    sub + 1\n}\n")
            sb.seed_file(
                "src/caller.rs",
                "use crate::service::compute_invoice;\npub fn run() -> i64 { compute_invoice(100) }\n",
            )

            def _svc(rev: int) -> str:
                lines = [f"use crate::submod_long_name_{i:02}::HelperType{i:02};" for i in range(15)]
                lines.append("use crate::tax::compute_tax;")
                lines.append("")
                lines.extend(f"// context line {i}" for i in range(10))
                lines.extend([
                    "pub fn compute_invoice(sub: i64) -> i64 {",
                    "    let tax = compute_tax(sub);",
                    f"    sub + tax + {rev}",
                    "}",
                ])
                return "\n".join(lines) + "\n"

            sb.seed_file("src/service.rs", _svc(1))
            _git(sb.ws, "init", "-q")
            _git(sb.ws, "config", "commit.gpgsign", "false")
            _git(sb.ws, "add", "-A")
            _git(sb.ws, "commit", "-q", "-m", "seed service")
            sb.seed_file("src/service.rs", _svc(2))
            _git(sb.ws, "add", "-A")
            _git(sb.ws, "commit", "-q", "-m", "rev2 service")
            sb.seed_file("src/service.rs", _svc(3))
            _git(sb.ws, "add", "-A")
            _git(sb.ws, "commit", "-q", "-m", "rev3 service")
            sb.seed_file("src/service.rs", _svc(4))  # dirty

            # 1. Non-L1 explicit slice (CLI & MCP): 1-line anchor, 0 4Q lines, <=120B imports
            cli_slice = self.adapter.read_file(sb, "src/service.rs:L20-L31")
            assert_exit_code(cli_slice, 0, "CLI non-L1 slice")
            [mcp_resp] = _mcp_calls(
                self.adapter,
                sb,
                [{"name": "aice_read", "arguments": {"path": "src/service.rs", "lines": "20-31"}}],
            )
            mcp_slice = _mcp_text(mcp_resp)

            for label, txt in (("CLI", cli_slice.stdout), ("MCP", mcp_slice)):
                first = txt.splitlines()[0]
                self.assertIn(
                    first,
                    (
                        "// file: src/service.rs [L20-L31] (rust)",
                        "// file: src/service.rs [L20-L31] (rust) [ir:read-only]",
                    ),
                    f"{label} unexpected first line: {first!r}\n{txt}",
                )
                for bad in ("// git", "// uses:", "// used-by:", "// also-in", "// slice: L", "// imports ("):
                    self.assertNotIn(bad, txt, f"{label} verbatim slice leaked {bad}:\n{txt}")

            # 2. L1 explicit slice: 0 4Q lines AND 0 import summary
            l1 = self.adapter.read_file(sb, "src/service.rs:L1-L20")
            assert_exit_code(l1, 0, "CLI L1 slice")
            for bad in ("// git", "// uses:", "// used-by:", "// also-in", "// imports ("):
                self.assertNotIn(bad, l1.stdout, f"L1 slice leaked {bad}:\n{l1.stdout}")

            # 3. Whole-file, :Symbol, and search retain full 4Q metadata
            whole = self.adapter.read_file(sb, "src/service.rs")
            assert_exit_code(whole, 0, "whole read")
            self.assertIn("// git:", whole.stdout)
            self.assertTrue("// uses:" in whole.stdout or "// used-by:" in whole.stdout, whole.stdout)

            sym = self.adapter.read_file(sb, "src/service.rs:compute_invoice")
            assert_exit_code(sym, 0, "symbol read")
            self.assertIn("// git", sym.stdout)
            self.assertIn("// imports (", sym.stdout)
            self.assertIn("// also-in", sym.stdout)

            srch = self.adapter.search(sb, "compute_invoice", ["src/service.rs"])
            assert_exit_code(srch, 0, "search")
            self.assertIn("// git", srch.stdout)
            self.assertIn("// also-in", srch.stdout)

    @e2e_case(
        case_id="T4-S28-02",
        tier=4,
        feature="F08",
        title="Hook passes through <=80L sed/head/tail slices cleanly while rewriting >80L, cat/grep, and denying writes",
        tags=("step28", "hooks", "passthrough"),
    )
    def test_s28_02_small_slice_hook_passthrough_vs_large_rewrite(self) -> None:
        with Sandbox() as sb:
            sb.seed_file("aice.config.json", '{"enabled":true,"mode":"cli"}\n')
            sb.seed_file(
                "src/app.rs",
                "".join(f"pub fn fn_{i}() -> usize {{ {i} }}\n" for i in range(1, 201)),
            )

            for small_cmd in (
                "sed -n '1,5p' src/app.rs",
                "sed -n '10,89p' src/app.rs",
                "head -n 80 src/app.rs",
                "tail -n 40 src/app.rs",
                "cat src/app.rs | head -n 40",
            ):
                out = _run_hook(self.adapter, sb, small_cmd)
                self.assertEqual(out.get("decision"), "allow", f"{small_cmd}: {out}")
                self.assertNotIn("overwrite", out, f"<=80L slice must passthrough: {small_cmd} -> {out}")

            for big_cmd, expect_ow in (
                ("sed -n '1,81p' src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L81"),
                ("head -n 81 src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L81"),
                ("tail -n 81 src/app.rs", "AICE_HOOK_ROUTED=1 aice read --full src/app.rs | tail -n 81"),
                ("cat src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs"),
                ("grep fn_100 src/app.rs", "AICE_HOOK_ROUTED=1 aice search fn_100 src/app.rs"),
            ):
                out = _run_hook(self.adapter, sb, big_cmd)
                self.assertEqual(out.get("decision"), "allow", f"{big_cmd}: {out}")
                self.assertEqual(
                    (out.get("overwrite") or {}).get("CommandLine"),
                    expect_ow,
                    f"expected rewrite for {big_cmd}: {out}",
                )

            # Executing rewritten `cat` on a >300L huge file must stay <= 8,800 B (no `--full` spill!)
            sb.seed_file(
                "src/huge.rs",
                "".join(
                    f"pub fn huge_fn_{i:03}(x: usize) -> usize {{ x.wrapping_add({i} * 17) }}\n"
                    for i in range(1, 501)
                ),
            )
            cat_huge = _run_hook(self.adapter, sb, "cat src/huge.rs")
            self.assertEqual(cat_huge.get("decision"), "allow", f"cat huge: {cat_huge}")
            cat_cmd = (cat_huge.get("overwrite") or {}).get("CommandLine", "")
            self.assertEqual(cat_cmd, "AICE_HOOK_ROUTED=1 aice read src/huge.rs", f"cat huge rewrite: {cat_huge}")
            self.assertNotIn("--full", cat_cmd)
            cat_exec = self.adapter.read_file(sb, "src/huge.rs", env_overrides={"AICE_HOOK_ROUTED": "1"})
            self.assertEqual(cat_exec.exit_code, 0, cat_exec.stderr)
            self.assertLessEqual(len(cat_exec.stdout_bytes), 8800, f"hook-routed cat huge spilled: {len(cat_exec.stdout_bytes)}B")

            deny = _run_hook(self.adapter, sb, "sed -i 's/1/2/' src/app.rs")
            self.assertEqual(deny.get("decision"), "deny", f"sed -i must deny: {deny}")

    @e2e_case(
        case_id="T4-S28-03",
        tier=4,
        feature="F13",
        title="Agent-aware 9,600 B CLI zero-spill cap on single reads, explicit slices & find, preserving --full/--raw",
        tags=("step28", "cli", "zero-spill"),
    )
    def test_s28_03_cli_agent_9600b_zero_spill_cap_and_escape_hatch(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            md_lines = ["# RFC-2801 Settlement Specification"]
            for i in range(2, 56):
                md_lines.append(
                    f"REQ-{i:02} — Settlement window {i} MUST validate idempotency digests across shard boundaries "
                    "before committing debit/credit entries; replay requests within the horizon MUST return the "
                    "canonical receipt digest without mutating account balances or watermarks."
                )
            md_text = "\n".join(md_lines) + "\n"
            self.assertGreaterEqual(len(md_text.encode("utf-8")), 13_000)
            sb.seed_file("docs/spec.md", md_text)

            for env_flag in (
                {"ANTIGRAVITY_AGENT": "1"},
                {"CLAUDE_CODE": "1", "ANTIGRAVITY_AGENT": None},
                {"CODEX_CI": "1", "ANTIGRAVITY_AGENT": None},
                {"AICE_CALLER_AGENT": "agy", "ANTIGRAVITY_AGENT": None},
            ):
                r_single = self.adapter.run_raw(sb, ["read", "docs/spec.md"], env_overrides=env_flag)
                assert_exit_code(r_single, 0, f"CLI single ({env_flag})")
                self.assertLessEqual(len(r_single.stdout_bytes), CLI_AGENT_CAP, f"single spilled: {len(r_single.stdout_bytes)}B")
                self.assertRegex(r_single.stdout, r"next: docs/spec\.md:L\d+-L\d+")

                r_slice = self.adapter.run_raw(sb, ["read", "docs/spec.md:L1-L55"], env_overrides=env_flag)
                assert_exit_code(r_slice, 0, f"CLI slice ({env_flag})")
                self.assertLessEqual(len(r_slice.stdout_bytes), CLI_AGENT_CAP, f"slice spilled: {len(r_slice.stdout_bytes)}B")
                self.assertRegex(r_slice.stdout, r"next: docs/spec\.md:L\d+-L55")

            # Explicit --full and --raw --full preserve full uncapped output; bare --raw still caps <= 8,800 B (Step 33_02)
            r_full = self.adapter.run_raw(sb, ["read", "--full", "docs/spec.md:L1-L55"], env_overrides={"ANTIGRAVITY_AGENT": "1"})
            assert_exit_code(r_full, 0, "CLI --full")
            self.assertGreater(len(r_full.stdout_bytes), CLI_AGENT_CAP)
            self.assertNotIn("capped at inline limit", r_full.stdout)

            r_raw = self.adapter.run_raw(sb, ["read", "--raw", "docs/spec.md:L1-L55"], env_overrides={"ANTIGRAVITY_AGENT": "1"})
            assert_exit_code(r_raw, 0, "CLI --raw")
            self.assertLessEqual(len(r_raw.stdout_bytes), CLI_AGENT_CAP, f"CLI --raw spilled: {len(r_raw.stdout_bytes)}B")
            self.assertRegex(r_raw.stdout, r"next: docs/spec\.md:L\d+-L55")

            r_raw_full = self.adapter.run_raw(sb, ["read", "--raw", "--full", "docs/spec.md:L1-L55"], env_overrides={"ANTIGRAVITY_AGENT": "1"})
            assert_exit_code(r_raw_full, 0, "CLI --raw --full")
            self.assertGreater(len(r_raw_full.stdout_bytes), CLI_AGENT_CAP)
            self.assertNotIn("capped at inline limit", r_raw_full.stdout)

            # Large tree CLI discovery caps <= 9,600 B by default, uncapped with --full
            for d in range(16):
                for f in range(22):
                    sb.seed_file(
                        f"services/domain_module_{d:02}/component_handler_impl_{f:02}.rs",
                        "pub fn handle() -> usize { 1 }\n",
                    )
            r_find = self.adapter.run_raw(sb, ["find", "."], env_overrides={"ANTIGRAVITY_AGENT": "1"})
            assert_exit_code(r_find, 0, "CLI find default")
            self.assertLessEqual(len(r_find.stdout_bytes), CLI_AGENT_CAP, f"CLI find spilled: {len(r_find.stdout_bytes)}B")
            self.assertIn("more entries", r_find.stdout)

            r_find_full = self.adapter.run_raw(sb, ["find", "--full", "."], env_overrides={"ANTIGRAVITY_AGENT": "1"})
            assert_exit_code(r_find_full, 0, "CLI find --full")
            self.assertGreater(len(r_find_full.stdout_bytes), CLI_AGENT_CAP)

    @e2e_case(
        case_id="T4-S28-04",
        tier=4,
        feature="F07",
        title="Hard <=200ms enrichment wall-time budget prevents >5s cold CLI read stalls on 300-file repo",
        tags=("step28", "latency", "enrichment-budget"),
    )
    def test_s28_04_enrichment_wall_budget_prevents_read_stalls(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            for i in range(300):
                body = [f"pub struct Worker{i} {{ id: usize }}", f"impl Worker{i} {{"]
                for j in range(6):
                    body.append(f"    pub fn step_{j}(&self, v: usize) -> usize {{ (self.id + v) * {j + 1} }}")
                body.append("}")
                sb.seed_file(f"src/pkg_{i // 25:02}/worker_{i:03}.rs", "\n".join(body) + "\n")
            _git(sb.ws, "init", "-q")
            _git(sb.ws, "config", "commit.gpgsign", "false")
            _git(sb.ws, "add", "-A")
            _git(sb.ws, "commit", "-q", "-m", "seed 300 files")

            r_slice = self.adapter.read_file(sb, "src/pkg_00/worker_000.rs:L1-L8")
            assert_exit_code(r_slice, 0, "cold 300-file slice read")
            self.assertIn("Worker0", r_slice.stdout)
            self.assertLess(r_slice.duration_ms, 1_500.0, f"slice read stalled: {r_slice.duration_ms}ms")

            r_whole = self.adapter.read_file(sb, "src/pkg_00/worker_000.rs")
            assert_exit_code(r_whole, 0, "cold 300-file whole read")
            self.assertIn("Worker0", r_whole.stdout)
            self.assertLess(r_whole.duration_ms, 2_500.0, f"whole read stalled: {r_whole.duration_ms}ms")

    @e2e_case(
        case_id="T4-S28-05",
        tier=4,
        feature="F13",
        title="Path+search selector hygiene strips trailing :Lstart-Lend on MCP aice_read and CLI search",
        tags=("step28", "mcp", "search", "selector-hygiene"),
    )
    def test_s28_05_path_plus_search_selector_hygiene(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            lines = [f"Line {i}: standard specification details." for i in range(1, 661)]
            lines[639] = "## Audit Target: s28_e2e_search_marker"
            sb.seed_file("SPEC.md", "\n".join(lines) + "\n")
            sb.seed_file("src/v1:10-20.rs", 'pub const K: &str = "s28_e2e_search_marker";\n')

            r1, r2, r3, r4, r_err = _mcp_calls(
                self.adapter,
                sb,
                [
                    {"name": "aice_read", "arguments": {"paths": ["SPEC.md:633-645"], "search": "s28_e2e_search_marker"}},
                    {"name": "aice_read", "arguments": {"path": "SPEC.md:L633-L645", "search": "s28_e2e_search_marker"}},
                    {"name": "aice_read", "arguments": {"path": "SPEC.md", "lines": "633-645", "search": "s28_e2e_search_marker"}},
                    {"name": "aice_read", "arguments": {"path": "src/v1:10-20.rs", "search": "s28_e2e_search_marker"}},
                    {"name": "aice_read", "arguments": {"paths": ["NO_SUCH.md:633-645"], "search": "s28_e2e_search_marker"}},
                ],
            )
            for idx, r in enumerate((r1, r2, r3, r4), start=1):
                self.assertFalse((r.get("result") or {}).get("isError"), f"r{idx} failed: {r}")
                self.assertIn("s28_e2e_search_marker", _mcp_text(r), f"r{idx} missing match")

            self.assertTrue((r_err.get("result") or {}).get("isError"), f"missing file must error: {r_err}")
            self.assertIn("Target path does not exist", _mcp_text(r_err))

            # CLI search also strips trailing :Lstart-Lend cleanly
            cli_s = self.adapter.search(sb, "s28_e2e_search_marker", ["SPEC.md:633-645"])
            assert_exit_code(cli_s, 0, f"CLI search with :633-645: {cli_s.stderr}")
            self.assertIn("s28_e2e_search_marker", cli_s.stdout)
