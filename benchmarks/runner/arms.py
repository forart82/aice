"""5-arm provisioning, strict isolation hooks, rule cards, and MCP state guard."""
from __future__ import annotations

import fcntl
import json
import os
import stat
import subprocess
from dataclasses import dataclass
from pathlib import Path

from bpe_meter import ExactBpeMeter

DEFAULT_MCP_LOCK_PATH = Path("/tmp/aice_bench_mcp_guard.lock")

# Canonical 2-tool AICE MCP schema JSON (matches crates/aice-telemetry/src/economics_reconcile.rs)
AICE_MCP_SCHEMA_JSON = (
    r'[{"description":"Read files, dirs, symbols, :L, search, or file list. '
    r'Batch 2-4 targets (<8KB/~200L) in path/paths; for 5+ targets, fan out parallel aice_read '
    r'calls in the SAME turn (never 1-by-1 across turns or one >10KB blob).",'
    r'"inputSchema":{"properties":{"compact":{"type":"boolean"},"contextLines":{"type":"number"},'
    r'"depth":{"type":"number"},"filesOnly":{"type":"boolean"},"full":{"type":"boolean"},'
    r'"includeCallers":{"type":"boolean"},"includeDeps":{"type":"boolean"},"json":{"type":"boolean"},'
    r'"maxTokens":{"type":"number"},"outline":{"type":"boolean"},'
    r'"path":{"description":"File/dir, f:sym, f:L1-L50, or space-separated list","type":"string"},'
    r'"paths":{"items":{"type":"string"},"type":"array"},"search":{"type":"string"},'
    r'"stats":{"type":"boolean"},"symbol":{"description":"Symbol, L1-L30, /pat/, outline","type":"string"},'
    r'"types":{"type":"boolean"}},"required":[],"type":"object"},"name":"aice_read"},'
    r'{"description":"Create, overwrite, or splice files/symbols/:imports/:eof/hunks. '
    r'Batch multi-file native edits in one === file:sym === code stream (no <<< >>> unless '
    r'<<<\\nold\\n===\\nnew\\n>>> partial hunk; === file --force === if >25L; auto SyntaxFirewall + rollback).",'
    r'"inputSchema":{"properties":{"code":{"description":"Native code, <<<\\nold\\n===\\nnew\\n>>> '
    r'hunk, or === file:sym === stream","type":"string"},"create":{"type":"boolean"},'
    r'"delete":{"type":"boolean"},"dryRun":{"type":"boolean"},'
    r'"edits":{"items":{"type":"object"},"type":"array"},'
    r'"filePath":{"description":"File or file:selector","type":"string"},'
    r'"force":{"type":"boolean"},"insertAfter":{"type":"string"},"insertBefore":{"type":"string"},'
    r'"overwrite":{"type":"boolean"},"preserveDocs":{"type":"boolean"},'
    r'"symbolSelector":{"description":"Symbol, L1-L25, imports, eof, :overwrite","type":"string"}},'
    r'"required":[],"type":"object"},"name":"aice_splice"}]'
)

RTK_RULES_MD = """---
trigger: always_on
description: RTK - Rust Token Killer CLI proxy rules
---

# RTK - Rust Token Killer (Google Antigravity)

**Usage**: Token-optimized CLI proxy for shell commands.

## Rule

Always prefix shell commands with `rtk` to minimize token consumption.

Examples:

```bash
rtk git status
rtk cargo test
rtk ls src/
rtk grep "pattern" src/
rtk find "*.rs" .
```
"""

AICE_MCP_RULES_MD = r"""<!-- AICE:START v0.9.53 -->
## AICE MCP-Only Mode (v0.9.53)
- Gate: Auto-enforced via `aice.config.json` (do NOT read it first).
### Batch Read & Splice (MCP ONLY)
- Use ONLY `aice_read` and `aice_splice` MCP tools (`call_mcp_tool` on server `aice`); do NOT run `aice` CLI via `run_command` and do NOT use `view_file`/`replace_file_content`/`sed`/`grep`/`cat`/`find`.
- MCP: `aice_read({paths:["f1:sym","f2"], search, filesOnly, outline})` (`full:true` only for 1-2 files `<8KB`) | `aice_splice({code:"=== f1:sym ===\n...\n=== f2:sym ===\n..."})` — call directly on Turn 1 (no schema reads); batch multi-file edits in 1 call.
- Batching: 2-4 targets (`<8KB`) per call (`f:sym1`, `f:sym2`, or `search`); for 5+ targets run parallel `aice_read` calls in 1 turn (no `output.txt` paging or `:L` walk loops).
- Splice: headers `=== f:sym ===`, `:imports`, `:eof`, `--delete`, `=== f --force ===` (`>25L`). Paste native code (NEVER wrap full replacements in `<<< >>>`); use `<<<\nold\n===\nnew\n>>>` only for partial hunks. IR != disk lines: never guess `:L` from IR (`outline:true` gives `[Lstart-Lend]`).
<!-- AICE:END -->
"""

AICE_CLI_RULES_MD = r"""<!-- AICE:START v0.9.53 -->
## AICE CLI-Only Mode (v0.9.53)
- Gate: Auto-enforced via `aice.config.json` (do NOT read it first).
### Batch Read & Splice (CLI ONLY)
- Use ONLY `aice` CLI commands via `run_command` (`aice read`, `aice search`, `aice find`, `aice splice`); do NOT use `view_file`/`replace_file_content`/`sed`/`grep`/`cat`/`find`.
- CLI: `aice read f1:sym f2` (`--full` only for 1-2 files `<8KB`), `'f:/a|b/'`, `aice search <pat> [dir]`, `aice find -d 2` | batch multi-file edits in 1 `aice splice --stdin << 'EOF'` (`=== f1:sym ===` ... `=== f2:sym ===`).
- Batching: 2-4 targets (`<8KB`) per call (`f:sym1 f:sym2` or `aice search <pat> f`); for 5+ targets run parallel `aice read` calls in 1 turn (no `output.txt` paging or `:L` walk loops).
- Splice: headers `=== f:sym ===`, `:imports`, `:eof`, `--delete`, `=== f --force ===` (`>25L`). Paste native code (NEVER wrap full replacements in `<<< >>>`); use `<<<\nold\n===\nnew\n>>>` only for partial hunks. IR != disk lines: never guess `:L` from IR (`--outline` gives `[Lstart-Lend]`).
<!-- AICE:END -->
"""

AICE_BOTH_RULES_MD = r"""<!-- AICE:START v0.9.53 -->
## AICE (v0.9.53)
- Gate: Auto-enforced via `aice.config.json` (do NOT read it first); if disabled/blocked, use native tools or `aice disable`/`aice enable`.
### Batch Read & Splice
- ONLY `aice_read`/`aice_splice` (MCP) or `aice read`/`search`/`find`/`splice` (CLI); no shell writes or `sed`/`grep`/`cat`/`find`. Prefer MCP if active.
- MCP: `aice_read({paths:["f1:sym","f2"], search, filesOnly, outline})` (`full:true` only for 1-2 files `<8KB`) | `aice_splice({code:"=== f1:sym ===\n...\n=== f2:sym ===\n..."})` — call directly on Turn 1 (no schema reads); batch multi-file edits in 1 call.
- CLI: `aice read f1:sym f2` (`--full` only for 1-2 files `<8KB`), `'f:/a|b/'`, `aice search <pat> [dir]`, `aice find -d 2` | batch multi-file edits in 1 `aice splice --stdin << 'EOF'` (`=== f1:sym ===` ... `=== f2:sym ===`).
- Batching: 2-4 targets (`<8KB`) per call (`f:sym1 f:sym2` or `aice search <pat> f`); for 5+ targets run parallel `aice_read`/`aice read` calls in 1 turn (no `output.txt` paging or `:L` walk loops).
- Splice: headers `=== f:sym ===`, `:imports`, `:eof`, `--delete`, `=== f --force ===` (`>25L`). Paste native code (NEVER wrap full replacements in `<<< >>>`); use `<<<\nold\n===\nnew\n>>>` only for partial hunks. IR != disk lines: never guess `:L` from IR (`--outline` gives `[Lstart-Lend]`).
- Briefs: "Use AICE (aice read / aice splice) for all file exploration and edits."
<!-- AICE:END -->
"""


@dataclass
class ArmProvisionResult:
    arm: str
    aice_mcp_enabled: bool
    rtk_hook_enabled: bool
    rule_card_bpe_cl100k: int
    mcp_schema_bpe_cl100k: int
    audit_log_path: Path
    telemetry_path: Path


ARM_GUARD_SCRIPT = r'''#!/usr/bin/env python3
"""PreToolUse isolation, RTK rewrite, and audit hook for AICE honest benchmarks."""
import json
import os
import re
import shutil
import subprocess
import sys

ARM = os.environ.get("AICE_BENCH_ARM", "")
AUDIT_LOG = os.environ.get("AICE_BENCH_AUDIT_LOG", "")

AICE_CMD_RE = re.compile(r"(?:^|[;&|(\n]\s*)(?:[\w./-]+/)?aice(?:\s|$)")
RTK_CMD_RE = re.compile(r"(?:^|[;&|(\n]\s*)(?:[\w./-]+/)?rtk(?:\s|$)")
COMPOUND_FIND_FLAGS = (" -o ", " -not ", " -exec ", " -prune ", " ! ")


def _rtk_rewrite_cmd(cmd: str) -> str:
    stripped = cmd.strip()
    if not stripped or stripped.startswith("rtk ") or stripped == "rtk":
        return ""
    if stripped.startswith("find ") or " find " in stripped:
        if any(flag in stripped for flag in COMPOUND_FIND_FLAGS):
            return ""
    rtk_bin = shutil.which("rtk") or "/home/forart/.local/bin/rtk"
    if not rtk_bin or not os.path.isfile(rtk_bin):
        return ""
    try:
        res = subprocess.run(
            [rtk_bin, "rewrite", stripped],
            capture_output=True,
            text=True,
            timeout=2,
        )
        # rtk 0.34+ / 0.43.0 exits 0 (auto-allow) or 3 (rewrite via hook)
        if res.returncode not in (0, 3):
            return ""
        rewritten = res.stdout.strip()
        if rewritten and rewritten != stripped:
            return rewritten
    except Exception:
        pass
    return ""


def log_event(record: dict) -> None:
    if not AUDIT_LOG:
        return
    try:
        with open(AUDIT_LOG, "a", encoding="utf-8") as f:
            f.write(json.dumps(record) + "\n")
    except Exception:
        pass


def main() -> None:
    raw = sys.stdin.read()
    if not raw.strip():
        print('{"decision": "allow"}')
        return
    try:
        data = json.loads(raw)
    except Exception:
        print('{"decision": "allow"}')
        return

    tc = data.get("toolCall", {})
    name = tc.get("name", "")
    args = tc.get("args", {}) or {}
    decision = "allow"
    reason = ""

    is_aice_mcp = (
        name in ("aice_read", "aice_splice")
        or (name == "call_mcp_tool" and str(args.get("ServerName", "")).lower() == "aice")
    )
    cmd = str(args.get("CommandLine", "")) if name == "run_command" else ""
    is_aice_cli = bool(cmd and AICE_CMD_RE.search(cmd))
    is_rtk_cli = bool(cmd and RTK_CMD_RE.search(cmd))

    if ARM == "gemini_native":
        if is_aice_mcp or is_aice_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_native): AICE is disabled for this arm."
        elif is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_native): RTK is disabled for this arm."
    elif ARM == "gemini_rtk":
        if is_aice_mcp or is_aice_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_rtk): AICE is disabled for this arm."
    elif ARM == "gemini_aice_mcp":
        if is_aice_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_mcp): use ONLY aice_read / aice_splice MCP tools, not aice CLI."
        elif is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_mcp): RTK is disabled for this arm."
    elif ARM == "gemini_aice_cli":
        if is_aice_mcp:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_cli): use ONLY aice CLI via run_command, not aice MCP."
        elif is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_cli): RTK is disabled for this arm."
    elif ARM == "gemini_aice_both":
        if is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_both): RTK is disabled for this arm."

    rtk_rewritten = False
    rewritten_cmd = ""
    if decision == "allow" and ARM == "gemini_rtk" and name == "run_command" and cmd and not is_rtk_cli:
        rewritten_cmd = _rtk_rewrite_cmd(cmd)
        if rewritten_cmd:
            rtk_rewritten = True

    log_event({
        "arm": ARM,
        "tool": name,
        "is_aice_mcp": is_aice_mcp,
        "is_aice_cli": is_aice_cli,
        "is_rtk_cli": is_rtk_cli,
        "rtk_rewritten": rtk_rewritten,
        "command": cmd[:400] if cmd else "",
        "rewritten_command": rewritten_cmd[:400] if rewritten_cmd else "",
        "mcp_tool": args.get("ToolName", name) if is_aice_mcp else "",
        "decision": decision,
        "reason": reason,
    })

    if decision == "deny":
        print(json.dumps({"decision": "deny", "reason": reason}))
    elif rtk_rewritten:
        print(json.dumps({
            "decision": "allow",
            "reason": "RTK token compression applied",
            "overwrite": {"CommandLine": rewritten_cmd},
        }))
    else:
        print('{"decision": "allow"}')


if __name__ == "__main__":
    main()
'''


def _add_git_excludes(workspace: Path, entries: list[str]) -> None:
    exclude = workspace / ".git" / "info" / "exclude"
    if not exclude.parent.is_dir():
        return
    existing = exclude.read_text(encoding="utf-8") if exclude.is_file() else ""
    lines = set(existing.splitlines())
    additions = [e for e in entries if e not in lines]
    if additions:
        sep = "\n" if existing and not existing.endswith("\n") else ""
        exclude.write_text(existing + sep + "\n".join(additions) + "\n", encoding="utf-8")


def query_live_mcp_schema_json(aice_bin: Path | None) -> str:
    """Query the exact live tools/list schema JSON from the compiled `aice mcp` binary."""
    if aice_bin is None or not aice_bin.is_file():
        return AICE_MCP_SCHEMA_JSON
    payload = (
        json.dumps({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}},
        })
        + "\n"
        + json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        + "\n"
    )
    res = subprocess.run(
        [str(aice_bin), "mcp"],
        input=payload,
        capture_output=True,
        text=True,
        timeout=15,
        check=True,
    )
    for line in res.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("id") == 2 and isinstance(msg.get("result"), dict):
            tools = msg["result"].get("tools", [])
            return json.dumps(tools, separators=(",", ":"), sort_keys=True)
    return AICE_MCP_SCHEMA_JSON


def provision_arm_workspace(
    workspace: Path,
    meta_dir: Path,
    arm: str,
    bpe: ExactBpeMeter,
    aice_bin: Path | None = None,
) -> ArmProvisionResult:
    meta_dir.mkdir(parents=True, exist_ok=True)
    audit_log = meta_dir / "arm_audit.jsonl"
    telemetry_path = meta_dir / "aice_gains.jsonl"
    agents_dir = workspace / ".agents"
    agents_dir.mkdir(parents=True, exist_ok=True)

    guard_script = agents_dir / "bench_arm_guard.py"
    guard_script.write_text(ARM_GUARD_SCRIPT, encoding="utf-8")
    guard_script.chmod(guard_script.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    rtk_enabled = arm == "gemini_rtk"
    aice_mcp_enabled = arm in ("gemini_aice_mcp", "gemini_aice_both")
    aice_enabled = arm in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both")

    hooks = {
        "view-file-guard": {"enabled": False},
        # Disable global host rtk-token-optimizer uniformly; for gemini_rtk,
        # bench-arm-guard executes rtk rewrite (handling rtk 0.43.0 exit code 3)
        # and records exact rewrite telemetry in arm_audit.jsonl.
        "rtk-token-optimizer": {"enabled": False},
        "bench-arm-guard": {
            "PreToolUse": [
                {
                    "matcher": "run_command|call_mcp_tool|aice_read|aice_splice",
                    "hooks": [
                        {
                            "type": "command",
                            "command": f"python3 {guard_script}",
                            "timeout": 5,
                        }
                    ],
                }
            ]
        },
    }
    (agents_dir / "hooks.json").write_text(json.dumps(hooks, indent=2) + "\n", encoding="utf-8")

    rule_text = ""
    if arm == "gemini_rtk":
        rules_dir = agents_dir / "rules"
        rules_dir.mkdir(parents=True, exist_ok=True)
        (rules_dir / "antigravity-rtk-rules.md").write_text(RTK_RULES_MD, encoding="utf-8")
        rule_text = RTK_RULES_MD
    elif aice_enabled:
        (workspace / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
        if arm == "gemini_aice_mcp":
            rule_text = AICE_MCP_RULES_MD
        elif arm == "gemini_aice_cli":
            rule_text = AICE_CLI_RULES_MD
        else:
            rule_text = AICE_BOTH_RULES_MD
        (workspace / "AGENTS.md").write_text(rule_text, encoding="utf-8")

    _add_git_excludes(workspace, [".agents/", "AGENTS.md", "aice.config.json"])

    rule_bpe = bpe.count_cl100k(rule_text) if rule_text else 0
    schema_json = query_live_mcp_schema_json(aice_bin) if aice_mcp_enabled else ""
    schema_bpe = bpe.count_cl100k(schema_json) if aice_mcp_enabled else 0
    return ArmProvisionResult(
        arm=arm,
        aice_mcp_enabled=aice_mcp_enabled,
        rtk_hook_enabled=rtk_enabled,
        rule_card_bpe_cl100k=rule_bpe,
        mcp_schema_bpe_cl100k=schema_bpe,
        audit_log_path=audit_log,
        telemetry_path=telemetry_path,
    )


class McpStateGuard:
    """Safely toggles `aice` MCP server per arm under an exclusive cross-process flock."""

    def __init__(self, lock_path: Path = DEFAULT_MCP_LOCK_PATH) -> None:
        self._lock_path = Path(lock_path)
        self._lock_fh = None
        self._original_enabled: bool | None = None
        self._current_enabled: bool | None = None

    def _query_aice_enabled(self) -> bool:
        res = subprocess.run(["agy", "mcp", "list"], capture_output=True, text=True, timeout=15)
        for line in res.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 3 and parts[0] == "aice":
                return parts[2].lower() == "enabled"
        return False

    def _apply_aice_mcp(self, enabled: bool) -> None:
        cmd = ["agy", "mcp", "enable" if enabled else "disable", "aice"]
        subprocess.run(cmd, capture_output=True, text=True, timeout=15, check=True)

    def __enter__(self) -> "McpStateGuard":
        self._lock_path.parent.mkdir(parents=True, exist_ok=True)
        fh = self._lock_path.open("a+", encoding="utf-8")
        try:
            fcntl.flock(fh.fileno(), fcntl.LOCK_EX)
            self._lock_fh = fh
            self._original_enabled = self._query_aice_enabled()
            self._current_enabled = self._original_enabled
            return self
        except Exception:
            try:
                fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
            finally:
                fh.close()
                self._lock_fh = None
            raise

    def set_aice_mcp(self, enabled: bool) -> None:
        if self._current_enabled == enabled:
            return
        self._apply_aice_mcp(enabled)
        self._current_enabled = enabled

    def __exit__(self, exc_type, exc, tb) -> None:
        try:
            if self._original_enabled is not None and self._current_enabled != self._original_enabled:
                try:
                    self._apply_aice_mcp(self._original_enabled)
                finally:
                    self._current_enabled = self._original_enabled
        finally:
            if self._lock_fh is not None:
                try:
                    fcntl.flock(self._lock_fh.fileno(), fcntl.LOCK_UN)
                finally:
                    self._lock_fh.close()
                    self._lock_fh = None
