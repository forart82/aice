"""Tier 4 Step 22 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers the Step 22 "Philosophy-Pure Turn-First Recovery" behaviour changes end-to-end:
  T4-S22-01  read: `> 300L` auto-outline vs `<= 300L` full read (22_01 Prop #1)
  T4-S22-02  MCP read: unconditional 8,800 B zero-spill cap (CLI keeps explicit-slice exemption) + honest next: cursor
  T4-S22-03  Hybrid Git: `// git:` absent on 1-commit clean read, present on search (22_01 Prop #5)
  T4-S22-04  Tier-9 RAM-only IR-assisted `<<<` hunk splice success (22_03)
  T4-S22-05  Tier-9 ambiguous IR match rejected loudly, disk untouched (22_03)
  T4-S22-06  IR in `=== new` replacement rejected (native-only), disk untouched (22_03)
  T4-S22-07  `Store::delete` / `Buf::eof` symbol targets + `:delete` modifier collisions (22_04)
  T4-S22-08  Turn-First rule cards written by `aice enable` (22_05)
  T4-S22-09  `aice analyze` credits `$(aice ...)` / `do aice ...` subshell calls (22_06)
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

WINDOW_JS = (
    "'use strict';\n\nclass TumblingWindow {\n  constructor(sizeMs) {\n    this.sizeMs = sizeMs;\n"
    "    this.buckets = new Map();\n  }\n\n  flush(nowMs) {\n    const out = [];\n"
    "    for (const [start, rows] of this.buckets) {\n      if (start + this.sizeMs <= nowMs) {\n"
    "        out.push({ start, count: rows.length });\n      }\n    }\n    return out;\n  }\n}\n\n"
    "module.exports = { TumblingWindow };\n"
)

TOTAL_GO = "package agg\n\nfunc Total(xs []int) int {\n\tacc := 0\n\tfor _, x := range xs {\n\t\tacc += x\n\t}\n\treturn acc\n}\n"

AMBIG_JS = (
    "function a(rows) {\n  let total = 0;\n  for (const r of rows) { total += r; }\n  return total;\n}\n\n"
    "function b(rows) {\n  let total = 1;\n  for (const r of rows) { total *= r; }\n  return total;\n}\n"
)

STORE_RS = (
    "pub struct Store {\n    items: Vec<u32>,\n}\n\nimpl Store {\n    pub fn delete(&mut self, k: u32) {\n"
    "        self.items.retain(|x| *x != k);\n    }\n\n    pub fn len(&self) -> usize {\n"
    "        self.items.len()\n    }\n}\n\npub struct Buf {\n    pos: usize,\n    data: Vec<u8>,\n}\n\n"
    "impl Buf {\n    pub fn eof(&self) -> bool {\n        self.pos >= self.data.len()\n    }\n}\n"
)

COORD_PY = (
    "class Coordinator:\n    def __init__(self, shards):\n        self._shards = shards\n\n"
    "    def put(self, key, value):\n        self._shards[0][key] = value\n\n"
    "    def get(self, key):\n        return self._shards[0].get(key)\n\n"
    "    def delete(self, key):\n        self._shards[0].pop(key, None)\n"
)


def _no_aice_files(root: Path) -> bool:
    return not any(p.suffix == ".aice" for p in root.rglob("*") if p.is_file())


def _git(ws: Path, *args: str) -> None:
    env = os.environ.copy()
    for k, v in (("GIT_AUTHOR_NAME", "E2E Dev"), ("GIT_AUTHOR_EMAIL", "e2e@example.test"),
                 ("GIT_COMMITTER_NAME", "E2E Dev"), ("GIT_COMMITTER_EMAIL", "e2e@example.test")):
        env[k] = v
    subprocess.run(["git", *args], cwd=str(ws), env=env, check=True, capture_output=True, text=True)


def _mcp(adapter: AiceAdapter, sb: Sandbox, calls: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Drive a real `aice mcp` stdio session: initialize + N tools/call, return the call responses."""
    reqs: list[dict[str, Any]] = [
        {"jsonrpc": "2.0", "id": 0, "method": "initialize",
         "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "e2e-s22", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
    ]
    for i, c in enumerate(calls, start=1):
        reqs.append({"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": c})
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin)
    out = [json.loads(line) for line in res.stdout.splitlines() if line.strip()]
    by_id = {m.get("id"): m for m in out if "id" in m}
    return [by_id[i] for i in range(1, len(calls) + 1)]


def _mcp_text(resp: dict[str, Any]) -> str:
    return "".join(c.get("text", "") for c in resp.get("result", {}).get("content", []))


class TestTier4Step22(unittest.TestCase):
    """Step 22 end-to-end verification against the compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    # ------------------------------------------------- 22_01 + 22_02 read/cap/git ----

    @e2e_case(
        case_id="T4-S22-01",
        tier=4,
        feature="F07",
        title="read: <=300L delivers full file while >300L auto-outlines; selective <=0.85x IR omits [ir:read-only] on terse files",
        tags=("step22", "auto-outline", "ir-gate"),
    )
    def test_s22_01_auto_outline_300l_and_selective_ir_gate(self) -> None:
        def _rs_exact_lines(n: int) -> str:
            out: list[str] = []
            i = 0
            while len(out) + 6 <= n - 1:
                out.extend([
                    f"pub fn step_{i}(x: i64) -> i64 {{",
                    f"    let a = x * {i};",
                    f"    let b = a + {i};",
                    "    let c = b - 1;",
                    "    c",
                    "}",
                ])
                i += 1
            while len(out) < n:
                out.append(f"// pad line {len(out)}")
            return "\n".join(out) + "\n"

        with Sandbox() as sb:
            sb.seed_config("enabled")
            for n in (121, 300, 301):
                sb.seed_file(f"src/m{n}.rs", _rs_exact_lines(n))

            # 121L and 300L MUST be delivered in full (no Auto-outlined).
            for n in (121, 300):
                r = self.adapter.read_file(sb, f"src/m{n}.rs")
                assert_exit_code(r, 0, f"read {n}L")
                self.assertNotIn("Auto-outlined", r.stdout)
                last = (n - 1) // 6 - 1
                self.assertIn(f"step_{last}(", r.stdout)

            # 301L MUST auto-outline cleanly, while --full overrides it.
            r301 = self.adapter.read_file(sb, "src/m301.rs")
            assert_exit_code(r301, 0, "read 301L")
            self.assertIn("Auto-outlined src/m301.rs (301L)", r301.stdout)
            r301_full = self.adapter.read_file(sb, "src/m301.rs", full=True)
            assert_exit_code(r301_full, 0, "read 301L --full")
            self.assertNotIn("Auto-outlined", r301_full.stdout)
            self.assertIn("let c = b - 1;", r301_full.stdout)

            # Selective <= 0.85x IR emit gate: terse file stays 1.00x native with NO [ir:read-only];
            # verbose brace-heavy file emits [ir:read-only] IR.
            sb.seed_file("src/terse.rs", "use std::fs;\npub fn a() -> i32 { 1 }\npub fn b() -> i32 { 2 }\n")
            rt = self.adapter.read_file(sb, "src/terse.rs")
            assert_exit_code(rt, 0, "terse read")
            self.assertNotIn("[ir:read-only]", rt.stdout)
            self.assertIn("pub fn a() -> i32 { 1 }", rt.stdout)

            verbose = "".join(
                f"/// Handler {i}.\npub fn process_{i}(\n    seed: i64,\n) -> i64 {{\n"
                + "".join(
                    f"    let mut v{j}: i64 = seed.wrapping_mul({j}).wrapping_add(seed).rotate_left(3);\n"
                    f"    if v{j} > seed.wrapping_add({j}) {{\n"
                    f"        if v{j} < seed.wrapping_mul({j}) {{\n"
                    f"            if v{j} != seed.rotate_left({j}) {{\n"
                    f"                return v{j};\n"
                    "            }\n"
                    "        }\n"
                    "    }\n"
                    for j in range(1, 4)
                )
                + "    seed\n}\n\n"
                for i in range(4)
            )
            sb.seed_file("src/verbose.rs", verbose)
            rv = self.adapter.read_file(sb, "src/verbose.rs")
            assert_exit_code(rv, 0, "verbose read")
            self.assertIn("(rust) [ir:read-only]", rv.stdout)
            self.assertIn("ret v1", rv.stdout)
            self.assertTrue(_no_aice_files(sb.ws))

    @e2e_case(
        case_id="T4-S22-02",
        tier=4,
        feature="F13",
        title="MCP read: unconditional 8,800 B zero-spill cap + CLI explicit-slice exemption + honest next: cursor",
        tags=("step22", "step26", "mcp", "inline-cap"),
    )
    def test_s22_02_mcp_inline_cap_and_explicit_slice_exemption(self) -> None:
        big_lines = ["pub mod big_router {"]
        for i in range(40):
            big_lines.extend([
                f"    pub fn route_handler_{i}(req: &str, tenant: &str) -> String {{",
                "        let norm_req = req.trim();",
                "        let norm_tenant = tenant.trim();",
                f'        if norm_req.is_empty() {{ return format!("empty:{i}"); }}',
                "        let mut out = String::with_capacity(norm_req.len() + norm_tenant.len() + 16);",
                "        out.push_str(norm_tenant);",
                "        out.push_str(norm_req);",
                "        out",
                "    }",
            ])
        big_lines.append("}")
        big_src = "\n".join(big_lines) + "\n"

        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/big.rs", big_src)
            sb.seed_file("src/small.rs", "pub fn tiny() -> i32 {\n    7\n}\n")
            sb.seed_file("logs/big.txt", "".join(f"2026-12-18T00:00:{i%60:02d}Z INFO worker={i%8} line_{i}\n" for i in range(400)))

            resps = _mcp(self.adapter, sb, [
                {"name": "aice_read", "arguments": {"path": "src/big.rs", "lines": "1-260"}},
                {"name": "aice_read", "arguments": {"path": "src/big.rs:big_router"}},
                {"name": "aice_read", "arguments": {"paths": ["src/big.rs:L1-L260", "src/small.rs:L1-L3"]}},
                {"name": "aice_read", "arguments": {"paths": ["src/big.rs:L1-L150", "src/big.rs:L170-L362"]}},
                {"name": "aice_read", "arguments": {"path": "logs/big.txt"}},
            ])
            t_slice, t_sym, t_multi, t_pair, t_bare = (_mcp_text(r) for r in resps)
            # Step 26 invariant: ALL MCP reads (incl. single explicit :L1-L260 and :Symbol) MUST stay <= 8,800 B
            # with zero misleading `[aice-tip]` footer and an authentic disk-line `next:` continuation cursor.
            for label, txt in (("slice", t_slice), ("symbol", t_sym)):
                self.assertLessEqual(len(txt.encode("utf-8")), 8800, f"MCP {label} exceeded 8800B: {len(txt.encode('utf-8'))}B")
                self.assertNotIn("[aice-tip]", txt, f"unexpected [aice-tip] in MCP {label}:\n{txt}")
                m_cur = re.search(r"next: src/big\.rs:L(\d+)-L(\d+)", txt)
                self.assertIsNotNone(m_cur, f"expected continuation cursor in capped MCP {label}:\n{txt}")
                assert m_cur is not None
                cs, ce = int(m_cur.group(1)), int(m_cur.group(2))
                self.assertGreater(cs, 1)
                self.assertLessEqual(cs, ce)
                rr_cur = self.adapter.read_file(sb, f"src/big.rs:L{cs}-L{ce}")
                assert_exit_code(rr_cur, 0, f"cursor continuation read ({label})")
                self.assertIn(big_lines[cs - 1].strip(), rr_cur.stdout)

            # Step 28_01 invariant: default agent/non-TTY CLI caps at <= 9,600 B with exact next: cursor,
            # while explicit --full retains full uncapped output (> 8,800 B).
            cli_slice_cap = self.adapter.read_file(sb, "src/big.rs:L1-L260")
            assert_exit_code(cli_slice_cap, 0, "CLI explicit slice (agent-capped)")
            self.assertLessEqual(len(cli_slice_cap.stdout.encode("utf-8")), 9600, f"agent CLI explicit slice spilled: {len(cli_slice_cap.stdout)}B")
            self.assertRegex(cli_slice_cap.stdout, r"next: src/big\.rs:L(\d+)-L(\d+)")
            cli_sym_cap = self.adapter.read_file(sb, "src/big.rs:big_router")
            assert_exit_code(cli_sym_cap, 0, "CLI explicit symbol (agent-capped)")
            self.assertLessEqual(len(cli_sym_cap.stdout.encode("utf-8")), 9600, f"agent CLI explicit symbol spilled: {len(cli_sym_cap.stdout)}B")

            cli_slice = self.adapter.read_file(sb, "src/big.rs:L1-L260", full=True)
            assert_exit_code(cli_slice, 0, "CLI --full explicit slice")
            self.assertGreater(len(cli_slice.stdout.encode("utf-8")), 8800, f"CLI --full explicit slice capped: {len(cli_slice.stdout)}B")
            self.assertIn("route_handler_28(", cli_slice.stdout)
            cli_sym = self.adapter.read_file(sb, "src/big.rs:big_router", full=True)
            assert_exit_code(cli_sym, 0, "CLI --full explicit symbol")
            self.assertGreater(len(cli_sym.stdout.encode("utf-8")), 8800, f"CLI --full explicit symbol capped: {len(cli_sym.stdout)}B")

            # Negative gates: 2-file batch, non-adjacent multi-slice, and bare un-sliced >8.8KB MUST stay <= 8,800 B.
            self.assertLessEqual(len(t_multi.encode("utf-8")), 8800, f"multi batch exceeded 8800B: {len(t_multi)}B")
            self.assertLessEqual(len(t_pair.encode("utf-8")), 8800, f"multi-slice pair exceeded 8800B: {len(t_pair)}B")
            self.assertLessEqual(len(t_bare.encode("utf-8")), 8800, f"bare single file exceeded 8800B: {len(t_bare)}B")
            # Honest disk-line cursor: if `next: src/big.rs:Lx-Ly` is emitted, re-reading it succeeds.
            m = re.search(r"next: src/big\.rs:L(\d+)-L(\d+)", t_multi)
            self.assertIsNotNone(m, f"expected continuation cursor in capped multi-file read:\n{t_multi}")
            assert m is not None
            ns, ne = int(m.group(1)), int(m.group(2))
            self.assertGreater(ns, 1)
            self.assertLessEqual(ns, ne)
            rr = self.adapter.read_file(sb, f"src/big.rs:L{ns}-L{ne}")
            assert_exit_code(rr, 0, "cursor continuation read")
            self.assertIn(big_lines[ns - 1].strip(), rr.stdout)

    @e2e_case(
        case_id="T4-S22-03",
        tier=4,
        feature="F07",
        title="Hybrid Git (Rule 6 + F05): // git: absent on 1-commit clean read & search, present on dirty and >=2-commit read & search",
        tags=("step22", "git", "hybrid-git"),
    )
    def test_s22_03_hybrid_git_parity(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/quiet.rs", "pub fn quiet_rate(sub: i64) -> i64 {\n    sub * 7\n}\n")
            sb.seed_file("src/dirty.rs", "pub fn dirty_rate(sub: i64) -> i64 {\n    sub * 8\n}\n")
            sb.seed_file("src/hot.rs", "pub fn hot_rate(sub: i64) -> i64 {\n    sub * 9\n}\n")
            _git(sb.ws, "init", "-q")
            _git(sb.ws, "config", "commit.gpgsign", "false")
            _git(sb.ws, "add", "-A")
            _git(sb.ws, "commit", "-q", "-m", "initial import")

            # Bump hot.rs to 2 commits; leave quiet.rs at 1 clean commit; modify dirty.rs uncommitted.
            sb.seed_file("src/hot.rs", "pub fn hot_rate(sub: i64) -> i64 {\n    sub * 10\n}\n")
            _git(sb.ws, "add", "src/hot.rs")
            _git(sb.ws, "commit", "-q", "-m", "update hot rate")
            sb.seed_file("src/dirty.rs", "pub fn dirty_rate(sub: i64) -> i64 {\n    sub * 80\n}\n")

            # 1. 1-commit clean read AND search omit stale `// git:` (Step 31 F05 parity).
            rq = self.adapter.read_file(sb, "src/quiet.rs")
            assert_exit_code(rq, 0, "1-commit clean read")
            self.assertNotIn("// git", rq.stdout)

            sq = self.adapter.search(sb, "quiet_rate", ["src/quiet.rs"])
            assert_exit_code(sq, 0, "1-commit clean search")
            self.assertNotIn("// git:", sq.stdout)

            # 2. 1-commit dirty working-tree read emits `// git: dirty` and search emits `// git:`.
            rd = self.adapter.read_file(sb, "src/dirty.rs")
            assert_exit_code(rd, 0, "dirty read")
            self.assertIn("// git: dirty", rd.stdout)

            sd = self.adapter.search(sb, "dirty_rate", ["src/dirty.rs"])
            assert_exit_code(sd, 0, "dirty search")
            self.assertIn("// git:", sd.stdout)

            # 3. 2-commit high-churn read AND search emit `// git:`.
            rh = self.adapter.read_file(sb, "src/hot.rs")
            assert_exit_code(rh, 0, "2-commit hot read")
            self.assertIn("// git:", rh.stdout)

            sh = self.adapter.search(sb, "hot_rate", ["src/hot.rs"])
            assert_exit_code(sh, 0, "2-commit hot search")
            self.assertIn("// git:", sh.stdout)

            # 3b. Untracked file & staged-new file emit `// git: dirty`; clean `[id]` route is never glob-poisoned.
            sb.seed_file("routes/[id]/page.ts", "export function loadPage(id: string) { return id; }\n")
            sb.seed_file("routes/i/page.ts", "export function loadI() { return 'i'; }\n")
            _git(sb.ws, "add", "routes")
            _git(sb.ws, "commit", "-q", "-m", "add routes")
            sb.seed_file("routes/i/page.ts", "export function loadI() { return 'dirty'; }\n")
            sb.seed_file("src/untracked.rs", "pub fn brand_new() -> i32 { 1 }\n")
            sb.seed_file("src/staged_new.rs", "pub fn staged_only() -> i32 { 2 }\n")
            _git(sb.ws, "add", "src/staged_new.rs")
            r_br = self.adapter.read_file(sb, "routes/[id]/page.ts")
            assert_exit_code(r_br, 0, "clean [id] route")
            self.assertNotIn("// git", r_br.stdout)
            r_un = self.adapter.read_file(sb, "src/untracked.rs")
            assert_exit_code(r_un, 0, "untracked read")
            self.assertIn("// git: dirty", r_un.stdout)
            r_st = self.adapter.read_file(sb, "src/staged_new.rs")
            assert_exit_code(r_st, 0, "staged-new read")
            self.assertIn("// git: dirty", r_st.stdout)

        # 4. Non-git workspace: zero `// git:` lines on both read and search, exit 0.
        with Sandbox() as sb_ng:
            sb_ng.seed_config("enabled")
            sb_ng.seed_file("src/plain.rs", "pub fn ping() -> i32 { 7 }\n")
            r_ng = self.adapter.read_file(sb_ng, "src/plain.rs")
            assert_exit_code(r_ng, 0, "non-git read")
            self.assertNotIn("// git", r_ng.stdout)
            s_ng = self.adapter.search(sb_ng, "ping", ["src/plain.rs"])
            assert_exit_code(s_ng, 0, "non-git search")
            self.assertNotIn("// git", s_ng.stdout)

    # ------------------------------------------------------------------ 22_03 Tier-9 ----

    @e2e_case(
        case_id="T4-S22-04",
        tier=4,
        feature="F12",
        title="Tier-9 RAM-only IR-assisted <<< hunk splice resolves native span (JS ret, Go ::=/for)",
        tags=("step22", "tier9", "splice"),
    )
    def test_s22_04_tier9_ir_hunk_success(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/window.js", WINDOW_JS)
            sb.seed_file("agg/total.go", TOTAL_GO)
            # `<<<` search copied from the IR projection (`ret out`), replacement is native JS.
            r = self.adapter.splice_heredoc(
                sb, "=== src/window.js ===\n<<<\n    ret out\n===\n"
                "    return out.sort((a, b) => a.start - b.start);\n>>>\n")
            assert_exit_code(r, 0, "Tier-9 JS ret -> native return")
            self.assertEqual(sb.read_text("src/window.js"), WINDOW_JS.replace(
                "    return out;\n", "    return out.sort((a, b) => a.start - b.start);\n"))
            r = self.adapter.splice_heredoc(
                sb, "=== agg/total.go ===\n<<<\n  acc ::= 0\n  for x in xs:\n    acc += x\n  ret acc\n===\n"
                "\tacc := 0\n\tfor _, x := range xs {\n\t\tif x > 0 {\n\t\t\tacc += x\n\t\t}\n\t}\n\treturn acc\n>>>\n")
            assert_exit_code(r, 0, "Tier-9 Go multi-line IR block")
            self.assertEqual(sb.read_text("agg/total.go"), TOTAL_GO.replace(
                "\t\tacc += x\n", "\t\tif x > 0 {\n\t\t\tacc += x\n\t\t}\n"))
            self.assertTrue(_no_aice_files(sb.ws), "Tier-9 must stay RAM-only (no .aice on disk)")

    @e2e_case(
        case_id="T4-S22-05",
        tier=4,
        feature="F12",
        title="Tier-9 ambiguous IR match is rejected (exit 2) and never guesses; disk untouched",
        tags=("step22", "tier9", "adversarial"),
    )
    def test_s22_05_tier9_ambiguous_rejected(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/agg.js", AMBIG_JS)
            r = self.adapter.splice_heredoc(
                sb, "=== src/agg.js ===\n<<<\n  ret total\n===\n  return total + 0;\n>>>\n")
            assert_exit_code(r, 2, "ambiguous Tier-9 match")
            self.assertIn("Ambiguous", r.stdout + r.stderr)
            self.assertEqual(sb.read_text("src/agg.js"), AMBIG_JS)
            self.assertTrue(_no_aice_files(sb.ws))

    @e2e_case(
        case_id="T4-S22-06",
        tier=4,
        feature="F12",
        title="AICE IR in the === new replacement is hard-rejected (native-only) even after a Tier-9 match",
        tags=("step22", "tier9", "firewall", "adversarial"),
    )
    def test_s22_06_ir_in_replacement_rejected(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/window.js", WINDOW_JS)
            for new, needle in (("    res ::= out.reverse()\n    return res;\n", "'::=' binding"),
                                ("    ret out.reverse()\n", "'ret ' statement")):
                r = self.adapter.splice_heredoc(
                    sb, f"=== src/window.js ===\n<<<\n    ret out\n===\n{new}>>>\n")
                assert_exit_code(r, 2, f"IR replacement {needle}")
                combined = r.stdout + r.stderr
                self.assertIn("Native-only write rejected AICE IR", combined)
                self.assertIn(needle, combined)
                self.assertEqual(sb.read_text("src/window.js"), WINDOW_JS, "IR must never reach disk")
            # --force cannot bypass the native-only gate either.
            r = self.adapter.splice_heredoc(
                sb, "=== src/window.js ===\n<<<\n    ret out\n===\n    ret out.reverse()\n>>>\n", force=True)
            self.assertNotEqual(r.exit_code, 0, r.stdout + r.stderr)
            self.assertEqual(sb.read_text("src/window.js"), WINDOW_JS)
            self.assertTrue(_no_aice_files(sb.ws))

    # ------------------------------------------------------------- 22_04 symbols ----

    @e2e_case(
        case_id="T4-S22-07",
        tier=4,
        feature="F12",
        title="Store::delete / Buf::eof are symbol targets; attached :delete+body hits def delete; spaced :delete deletes",
        tags=("step22", "splice", "modifier-collision"),
    )
    def test_s22_07_double_colon_symbol_targets(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/store.rs", STORE_RS)
            r = self.adapter.splice_heredoc(
                sb,
                "=== src/store.rs:Store::delete ===\n"
                "    pub fn delete(&mut self, k: u32) {\n        self.items.retain(|x| *x != k && *x != 0);\n    }\n"
                "=== src/store.rs:Buf::eof ===\n"
                "    pub fn eof(&self) -> bool {\n        self.pos == self.data.len()\n    }\n")
            assert_exit_code(r, 0, "Store::delete + Buf::eof symbol splice")
            self.assertEqual(sb.read_text("src/store.rs"), STORE_RS
                             .replace("*x != k);", "*x != k && *x != 0);")
                             .replace("self.pos >= self.data.len()", "self.pos == self.data.len()"))
            # Space-separated `:delete` after a qualified symbol is still a real delete of that symbol.
            r = self.adapter.splice_heredoc(sb, "=== src/store.rs:Store::delete :delete ===\n")
            assert_exit_code(r, 0, "Store::delete :delete")
            after = sb.read_text("src/store.rs")
            self.assertNotIn("pub fn delete", after)
            self.assertIn("pub fn len", after)
            self.assertIn("pub fn eof", after)

            # HO19 r2: attached `:delete` + a code body + file defines `def delete` -> symbol splice.
            sb.seed_file("src/coordinator.py", COORD_PY)
            r = self.adapter.splice_heredoc(
                sb, "=== src/coordinator.py:delete ===\n    def delete(self, key):\n"
                "        for shard in self._shards:\n            shard.pop(key, None)\n")
            assert_exit_code(r, 0, "attached :delete with body -> def delete")
            self.assertEqual(sb.read_text("src/coordinator.py"), COORD_PY.replace(
                "        self._shards[0].pop(key, None)\n",
                "        for shard in self._shards:\n            shard.pop(key, None)\n"))
            # Hostile: attached `:delete` with a DELETE marker is still a delete command needing a target.
            before = sb.read_text("src/coordinator.py")
            r = self.adapter.splice_heredoc(sb, "=== src/coordinator.py:delete ===\nDELETE\n")
            assert_exit_code(r, 2, "attached :delete + DELETE marker without target")
            self.assertEqual(sb.read_text("src/coordinator.py"), before)
            # Hostile: a `::delete` target cannot escape the workspace.
            sb.seed_file("escape.py", "def delete():\n    pass\n", area="outside")
            r = self.adapter.splice_heredoc(
                sb, "=== ../outside/escape.py:Store::delete ===\ndef delete():\n    return 1\n")
            self.assertNotEqual(r.exit_code, 0, r.stdout + r.stderr)
            self.assertEqual(sb.read_text("escape.py", area="outside"), "def delete():\n    pass\n")

            # Audit B1: PascalCase Go `Overwrite` / `Delete` / `Eof` must splice the AST symbol, never wipe/duplicate.
            go_src = "package ops\n\n" + "".join(f"func H{i}() int {{ return {i} }}\n" for i in range(30)) + (
                "func Overwrite(x int) int {\n\treturn x + 1\n}\n"
                "func Delete(x int) int {\n\treturn x - 1\n}\n"
                "func Eof(x int) bool {\n\treturn x == 0\n}\n"
            )
            sb.seed_file("ops.go", go_src)
            r = self.adapter.splice_heredoc(
                sb,
                "=== ops.go:Overwrite ===\nfunc Overwrite(x int) int {\n\treturn x + 10\n}\n"
                "=== ops.go:Delete ===\nfunc Delete(x int) int {\n\treturn x - 10\n}\n"
                "=== ops.go:Eof ===\nfunc Eof(x int) bool {\n\treturn x <= 0\n}\n",
            )
            assert_exit_code(r, 0, "PascalCase Go Overwrite/Delete/Eof")
            go_after = sb.read_text("ops.go")
            self.assertIn("package ops", go_after)
            self.assertIn("H29()", go_after)
            self.assertIn("return x + 10", go_after)
            self.assertIn("return x - 10", go_after)
            self.assertEqual(go_after.count("func Eof("), 1)
            self.assertIn("return x <= 0", go_after)

    # ----------------------------------------------------------- 22_05 rule cards ----

    @e2e_case(
        case_id="T4-S22-08",
        tier=4,
        feature="F01",
        title="aice enable writes Turn-First rule card (parallel upfront reads, native splice, no [ir:read-only])",
        tags=("step22", "rules", "turn-first"),
    )
    def test_s22_08_turn_first_rule_cards(self) -> None:
        with Sandbox() as sb:
            r = self.adapter.enable(sb)
            assert_exit_code(r, 0, "aice enable")
            agents = sb.read_text("AGENTS.md")
            self.assertIn("Turn-First: read all targets in parallel upfront (no re-reads)", agents)
            self.assertIn("plan all edits upfront", agents)
            self.assertIn("Splice native code", agents)
            self.assertNotIn("[ir:read-only]", agents)
            # Audit B4: CLI --help and read --help report >300L (never stale >120L).
            h_top = self.adapter.help(sb)
            assert_exit_code(h_top, 0, "aice --help")
            self.assertIn(">300L", h_top.stdout)
            self.assertNotIn("120L", h_top.stdout)
            h_rd = self.adapter.help(sb, "read")
            assert_exit_code(h_rd, 0, "aice read --help")
            self.assertIn(">300L", h_rd.stdout)
            self.assertNotIn("120L", h_rd.stdout)

    # ------------------------------------------------------- 22_06 telemetry credit ----

    @e2e_case(
        case_id="T4-S22-09",
        tier=4,
        feature="F03",
        title="aice analyze credits $(aice find)/do aice read/backtick subshells; never quoted or arithmetic text",
        tags=("step22", "telemetry", "analyze"),
    )
    def test_s22_09_analyze_subshell_credit(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            proj = str(sb.ws)
            enc = re.sub(r"[/\\_.: ]", "-", proj)
            cmds = [
                'for f in $(aice find "*.rs" src | head -3); do aice read "$f"; done',  # find + read
                "X=`aice search needle src`",  # backtick -> search
                'if true; then aice status; fi',  # keyword-led -> status
                'echo "aice read not-a-call"',  # literal argument: no credit
                "echo '$(aice find x)'",  # single-quoted: no credit
                "echo $((1 + 2)) && ls",  # arithmetic, no aice
                "grep -rn foo src # $(aice find y)",  # comment: no credit
            ]
            lines = []
            for i, c in enumerate(cmds):
                lines.append(json.dumps({
                    "type": "assistant", "cwd": proj,
                    "message": {"id": f"msg_{i}", "role": "assistant", "content": [
                        {"type": "tool_use", "id": f"t{i}", "name": "Bash", "input": {"command": c}}]},
                }))
            sb.seed_file(f"claude_projects/{enc}/session-s22.jsonl", "\n".join(lines) + "\n", area="home")
            tdir = str(sb.path("claude_projects", area="home"))
            r = self.adapter.analyze(sb, transcripts_dir=tdir, json_mode=True)
            assert_exit_code(r, 0, "analyze --json")
            doc = r.stdout_json
            self.assertIsInstance(doc, dict, r.stdout)
            self.assertEqual(doc["sessionCount"], 1, doc)
            subs = doc["sessions"][0]["aiceSubcommands"]
            self.assertEqual(subs, {"aice find": 1, "aice read": 1, "aice search": 1, "aice status": 1}, subs)
            self.assertEqual(doc["transcriptSummary"]["aiceToolCalls"], 4, doc["transcriptSummary"])
            self.assertEqual(doc["routingStats"]["directOps"], 4, doc["routingStats"])


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
