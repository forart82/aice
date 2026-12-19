"""Tier 4 Step 25 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers Step 25 global-MCP / global-rules behavior (all HOME dirs are isolated temp dirs):
  T4-S25-01  Zero-`aice.config.json` global MCP `aice_read` + `aice_splice` from neutral $HOME cwd via absolute paths
  T4-S25-02  `{"enabled": false}` fails closed across CLI, MCP and `agents hook --hook=active`
  T4-S25-03  System-root and path-traversal / symlink-escape denial under global MCP
  T4-S25-04  `agents setup` global MCP (0600) + idempotent marker-bounded GEMINI.md (<=300 BPE) + symmetric removal
  T4-S25-05  `aice doctor` OK with NO aice.config.json / AGENTS.md when global MCP + GEMINI.md healthy
  T4-S25-06  McpStateGuard byte-identical (SHA-256 + mode) host-global restoration on normal exit and exception
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any

from harness.adapter import AiceAdapter
from harness.assertions import assert_exit_code
from harness.config import ROOT_DIR
from harness.reporting import e2e_case
from harness.sandbox import Sandbox

RUNNER_DIR = ROOT_DIR / "benchmarks" / "runner"
if str(RUNNER_DIR) not in sys.path:
    sys.path.insert(0, str(RUNNER_DIR))

MARKER_RE = re.compile(r"<!--\s*AICE:START\b.*?-->.*?<!--\s*AICE:END\s*-->", re.S)
USER_MD = "## Global Output & Safety Rules\n\nalways be kind\n"


def _project(sb: Sandbox) -> Path:
    """Real project root: .git + Cargo.toml + src, and NO aice.config.json / AGENTS.md."""
    root = sb.ws
    (root / ".git").mkdir(exist_ok=True)
    (root / "src").mkdir(exist_ok=True)
    (root / "Cargo.toml").write_text('[package]\nname = "p"\nversion = "0.1.0"\n', encoding="utf-8")
    (root / "src" / "lib.rs").write_text("pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n", encoding="utf-8")
    return root


def _mcp_at(
    adapter: AiceAdapter, sb: Sandbox, cwd: Path, tool: str, arguments: dict[str, Any]
) -> dict[str, Any]:
    reqs = [
        {"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "e2e-s25", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}},
    ]
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin, cwd=cwd)
    for line in res.stdout.splitlines():
        if line.strip():
            msg = json.loads(line)
            if msg.get("id") == 1:
                return msg
    raise AssertionError(f"no tools/call response; stdout={res.stdout!r} stderr={res.stderr!r}")


def _is_denied(resp: dict[str, Any]) -> bool:
    if "error" in resp:
        return True
    result = resp.get("result") or {}
    return bool(result.get("isError"))


def _resp_text(resp: dict[str, Any]) -> str:
    return "".join(c.get("text", "") for c in (resp.get("result") or {}).get("content", []))


def _seed_global_aice(sb: Sandbox) -> None:
    gem = sb.home / ".gemini"
    (gem / "config").mkdir(parents=True, exist_ok=True)
    (gem / "GEMINI.md").write_text(USER_MD, encoding="utf-8")


def _sha_mode(p: Path) -> tuple[str, int]:
    return hashlib.sha256(p.read_bytes()).hexdigest(), stat.S_IMODE(p.stat().st_mode)


class TestTier4Step25(unittest.TestCase):
    """Step 25 end-to-end verification against the compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-S25-01",
        tier=4,
        feature="F13",
        title="Zero-config global MCP aice_read + aice_splice from neutral $HOME cwd via absolute paths",
    )
    def test_zero_config_global_mcp_from_home_cwd(self) -> None:
        with Sandbox() as sb:
            root = _project(sb)
            self.assertFalse((root / "aice.config.json").exists())
            target = root / "src" / "lib.rs"
            resp = _mcp_at(self.adapter, sb, sb.home, "aice_read", {"path": str(target)})
            self.assertFalse(_is_denied(resp), repr(resp))
            self.assertIn("add", _resp_text(resp))

            patch = f"=== {target} ===\n<<<\n    a + b\n===\n    a.wrapping_add(b)\n>>>\n"
            resp2 = _mcp_at(self.adapter, sb, sb.home, "aice_splice", {"code": patch})
            self.assertFalse(_is_denied(resp2), repr(resp2))
            self.assertIn("wrapping_add", target.read_text(encoding="utf-8"))

    @e2e_case(
        case_id="T4-S25-02",
        tier=4,
        feature="F13",
        title="aice.config.json enabled=false fails closed across CLI, MCP and active hook",
    )
    def test_opt_out_fails_closed_everywhere(self) -> None:
        with Sandbox() as sb:
            root = _project(sb)
            sb.seed_config({"enabled": False})
            target = root / "src" / "lib.rs"
            original = target.read_bytes()

            cli = self.adapter.run_raw(sb, ["read", str(target)], cwd=root)
            self.assertNotEqual(cli.exit_code, 0, cli.stdout)
            self.assertNotIn("a + b", cli.stdout)

            resp = _mcp_at(self.adapter, sb, sb.home, "aice_read", {"path": str(target)})
            self.assertTrue(_is_denied(resp), repr(resp))
            patch = f"=== {target} ===\n<<<\n    a + b\n===\n    0\n>>>\n"
            resp2 = _mcp_at(self.adapter, sb, sb.home, "aice_splice", {"code": patch})
            self.assertTrue(_is_denied(resp2), repr(resp2))
            self.assertEqual(target.read_bytes(), original)

            payload = {"tool_name": "run_command", "tool_input": {"CommandLine": "cat src/lib.rs", "Cwd": str(root)}}
            hook = self.adapter.run_raw(sb, ["agents", "hook", "--hook=active"], stdin=json.dumps(payload), cwd=root)
            assert_exit_code(hook, 0, "hook must exit 0 when disabled")
            decision = None
            if hook.stdout.strip():
                out = json.loads(hook.stdout)
                decision = out.get("decision") or (out.get("hookSpecificOutput") or {}).get("permissionDecision")
            self.assertNotIn(decision, ("deny", "block"), f"disabled AICE must not steer: {hook.stdout!r}")

    @e2e_case(
        case_id="T4-S25-03",
        tier=4,
        feature="F13",
        title="System roots and path traversal / symlink escape denied under global MCP",
    )
    def test_system_root_and_traversal_denied(self) -> None:
        with Sandbox() as sb:
            root = _project(sb)
            secret = sb.outside / "secret.txt"
            secret.write_text("TOP-SECRET-OUTSIDE\n", encoding="utf-8")
            os.symlink(secret, root / "src" / "escape.txt")
            probes = [
                "/",
                str(sb.home),
                "/tmp",
                "/etc",
                "/etc/passwd",
                str(root / "src" / ".." / ".." / "outside" / "secret.txt"),
                str(root / "src" / "escape.txt"),
            ]
            for p in probes:
                resp = _mcp_at(self.adapter, sb, sb.home, "aice_read", {"path": p})
                self.assertTrue(_is_denied(resp) or "TOP-SECRET-OUTSIDE" not in _resp_text(resp), (p, resp))
                self.assertNotIn("TOP-SECRET-OUTSIDE", json.dumps(resp), p)
                self.assertNotIn("root:x:0:0", json.dumps(resp), p)
            for p in ("/", "/etc", str(sb.home), "/tmp"):
                resp = _mcp_at(self.adapter, sb, sb.home, "aice_read", {"path": p})
                self.assertTrue(_is_denied(resp), (p, resp))
            patch = f"=== {root / 'src' / 'escape.txt'} ===\n<<<\nTOP-SECRET-OUTSIDE\n===\nPWNED\n>>>\n"
            resp = _mcp_at(self.adapter, sb, sb.home, "aice_splice", {"code": patch})
            self.assertTrue(_is_denied(resp), repr(resp))
            self.assertEqual(secret.read_text(encoding="utf-8"), "TOP-SECRET-OUTSIDE\n")

    @e2e_case(
        case_id="T4-S25-04",
        tier=4,
        feature="F14",
        title="agents setup global MCP 0600 + idempotent GEMINI.md block (<=300 BPE) + symmetric removal",
    )
    def test_agents_setup_remove_and_uninstall_symmetry(self) -> None:
        from bpe_meter import ExactBpeMeter  # noqa: PLC0415

        with Sandbox() as sb:
            _seed_global_aice(sb)
            md = sb.home / ".gemini" / "GEMINI.md"
            res = self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home)
            assert_exit_code(res, 0, f"agents setup: {res.stderr}")
            mcp_cfg = sb.home / ".gemini" / "config" / "mcp_config.json"
            self.assertTrue(mcp_cfg.is_file(), "global MCP config missing")
            self.assertIn("aice", json.loads(mcp_cfg.read_text())["mcpServers"])
            self.assertEqual(stat.S_IMODE(mcp_cfg.stat().st_mode), 0o600)

            text = md.read_text(encoding="utf-8")
            blocks = MARKER_RE.findall(text)
            self.assertEqual(len(blocks), 1, text)
            self.assertIn(USER_MD.strip(), text)
            self.assertNotIn("Gate: aice.config.json", text)
            tokens = ExactBpeMeter(self.adapter.aice_bin).count_both(blocks[0])[0]
            self.assertLessEqual(tokens, 300, f"global block is {tokens} cl100k tokens")

            first = _sha_mode(md)
            again = self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home)
            assert_exit_code(again, 0, "idempotent re-setup")
            self.assertEqual(_sha_mode(md), first, "second setup must be byte-identical")

            rm = self.adapter.run_raw(sb, ["agents", "remove"], cwd=sb.home)
            assert_exit_code(rm, 0, f"agents remove: {rm.stderr}")
            self.assertEqual(md.read_text(encoding="utf-8"), USER_MD)
            self.assertNotIn("AICE:", md.read_text(encoding="utf-8"))
            if mcp_cfg.is_file():
                self.assertNotIn("aice", json.loads(mcp_cfg.read_text()).get("mcpServers", {}))

            # uninstall.sh symmetric removal (isolated HOME; project scan limited to sandbox ws)
            self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home)
            env = sb.build_env({"AICE_PROJECTS_DIR": str(sb.ws), "AICE_AGENT_HOME": str(sb.home)})
            proc = subprocess.run(
                ["bash", str(ROOT_DIR / "uninstall.sh"), "--yes", "--keep-project-configs", "--keep-telemetry"],
                cwd=str(sb.ws), env=env, capture_output=True, text=True, timeout=60, check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(md.read_text(encoding="utf-8"), USER_MD)

    @e2e_case(
        case_id="T4-S25-05",
        tier=4,
        feature="F14",
        title="aice doctor OK with no aice.config.json / AGENTS.md when global MCP + GEMINI.md healthy",
    )
    def test_doctor_ok_with_global_setup_only(self) -> None:
        with Sandbox() as sb:
            root = _project(sb)
            _seed_global_aice(sb)
            assert_exit_code(self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home), 0, "setup")
            self.assertFalse((root / "aice.config.json").exists())
            self.assertFalse((root / "AGENTS.md").exists())
            res = self.adapter.run_raw(sb, ["doctor"], cwd=root)
            assert_exit_code(res, 0, f"doctor: {res.stdout}{res.stderr}")
            out = res.stdout + res.stderr
            self.assertNotIn("[FAIL]", out, out)
            self.assertIn("0 FAIL", out, out)
            jres = self.adapter.run_raw(sb, ["doctor", "--json"], cwd=root, expect_json=True)
            assert_exit_code(jres, 0, f"doctor --json: {jres.stdout}{jres.stderr}")
            self.assertIsInstance(jres.stdout_json, dict, jres.stdout)
            by_id = {c["id"]: c for c in jres.stdout_json.get("checks", [])}
            for cid in ("workspace_config", "agents_rules", "agent_setup"):
                self.assertIn(cid, by_id, sorted(by_id))
                self.assertEqual(by_id[cid]["status"], "PASS", by_id[cid])

    @e2e_case(
        case_id="T4-S25-06",
        tier=4,
        feature="F14",
        title="McpStateGuard byte-identical SHA-256 + mode restoration of host-global AICE files",
    )
    def test_mcp_state_guard_restores_host_global_byte_identical(self) -> None:
        import arms  # noqa: PLC0415

        class _Guard(arms.McpStateGuard):
            def _query_aice_enabled(self) -> bool:
                return True

            def _apply_aice_mcp(self, enabled: bool) -> None:
                pass

        for forced_exc in (False, True):
            with Sandbox() as sb, tempfile.TemporaryDirectory(prefix="s25_lock_") as ltd:
                g = sb.home / ".gemini"
                files = {
                    g / "GEMINI.md": (USER_MD + "<!-- AICE:START v1 -->\nx\n<!-- AICE:END -->\ntail\n", 0o640),
                    g / "config" / "rules" / "aice.md": ("rules\n", 0o600),
                    g / "settings.json": (json.dumps({"mcpServers": {"aice": {"command": "a"}, "o": {}}}), 0o644),
                    g / "config" / "mcp_config.json": (json.dumps({"mcpServers": {"aice": {"command": "a"}}}), 0o600),
                    g / "antigravity-cli" / "mcp" / "aice" / "aice_read.json": ("{}", 0o640),
                }
                for p, (body, mode) in files.items():
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text(body, encoding="utf-8")
                    p.chmod(mode)
                before = {p: _sha_mode(p) for p in files}
                try:
                    with _Guard(lock_path=Path(ltd) / "l.lock", gemini_home=g) as guard:
                        guard.set_aice_mcp(False)
                        self.assertNotIn("AICE:", (g / "GEMINI.md").read_text(encoding="utf-8"))
                        self.assertTrue((g / "GEMINI.md").read_text(encoding="utf-8").startswith(USER_MD))
                        self.assertFalse((g / "config" / "rules" / "aice.md").exists())
                        self.assertNotIn("aice", json.loads((g / "settings.json").read_text())["mcpServers"])
                        self.assertNotIn("aice", json.loads((g / "config" / "mcp_config.json").read_text())["mcpServers"])
                        self.assertFalse((g / "antigravity-cli" / "mcp" / "aice").exists())
                        if forced_exc:
                            raise RuntimeError("forced")
                except RuntimeError:
                    self.assertTrue(forced_exc)
                after = {p: _sha_mode(p) for p in files}
                self.assertEqual(after, before, f"forced_exc={forced_exc}")


if __name__ == "__main__":
    unittest.main()
