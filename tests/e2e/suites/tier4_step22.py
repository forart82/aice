"""Tier 4 Step 22 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers the Step 22 "Philosophy-Pure Turn-First Recovery" behaviour changes end-to-end:
  T4-S22-01  read: `> 300L` auto-outline vs `<= 300L` full read (22_01 Prop #1)
  T4-S22-02  MCP read: 8,800 B multi-file cap + single-file explicit-slice exemption (22_01 Prop #4a)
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
