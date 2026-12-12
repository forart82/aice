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

# Canonical 2-tool AICE MCP schema JSON fallback (matches crates/aice-telemetry/src/economics_reconcile.rs)
AICE_MCP_SCHEMA_JSON = (
    r'[{"description":"Read files/symbols/:L, outline, search, or file list. Batch 2-4 targets (<8KB) in path/paths; for 5+, call parallel aice_read in the SAME turn.",'
    r'"inputSchema":{"properties":{"filesOnly":{"type":"boolean"},"full":{"type":"boolean"},"outline":{"type":"boolean"},"path":{"type":"string"},"paths":{"items":{"type":"string"},"type":"array"},"search":{"type":"string"}},"required":[],"type":"object"},"name":"aice_read"},'
    r'{"description":"Atomic create/edit/delete via === file === stream (batch 2-4 files/call; split 5+ across calls). Prefer minimal <<<\\nold\\n===\\nnew\\n>>> hunks; === file:sym ===, :eof, or :overwrite for full edits.",'
    r'"inputSchema":{"properties":{"code":{"type":"string"},"filePath":{"type":"string"},"force":{"type":"boolean"}},"required":[],"type":"object"},"name":"aice_splice"}]'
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

AICE_MCP_RULES_MD = r"""<!-- AICE:START v0.9.54 -->
## AICE MCP (v0.9.54) — MANDATORY
- HARD RULE (hook-enforced from Turn 1): Use ONLY MCP `aice_read` and `aice_splice` (`call_mcp_tool`, server `aice`) for ALL file reading, searching, listing, creating, and appending. NEVER call `read_file`/`edit_file`/`write_file`, `aice` CLI, or shell `cat`/`cat >`/`cat >>`/`head`/`tail`/`sed`/`awk`/`grep`/`rg`/`find`/`python3`/`node` file I/O — every violation is blocked and wastes a turn. Do NOT read `aice.config.json` or MCP `.json` schemas.
- Turn-1 Velocity: Call `{filesOnly:true}` + parallel `aice_read` on prompt-named files + initial test command together in Turn 1. Pass 2-3 files MAX (`<8.5KB`) per `aice_read({paths:[...], full:true})` call (issue parallel calls for 4+ files so nothing compacts to `:outline`); use `f:sym`/`f:L1-L250`/`{outline:true}`/`{search:"pat", paths:["dir"]}` on large files.
- `aice_splice` args: `{code:"=== f1 ===\n<<<\nold\n===\nnew\n>>>\n=== f2:eof ===\n...\n=== new_f:overwrite ===\n..."}` (batch 2-4 files/call; use `:eof` to append tests, `:overwrite` ONLY for brand-new files, NEVER `:overwrite` existing files). Pipeline independent `aice_splice` + `aice_read` calls in 1 turn.
<!-- AICE:END -->
"""

AICE_CLI_RULES_MD = r"""<!-- AICE:START v0.9.54 -->
## AICE CLI (v0.9.54) — MANDATORY
- HARD RULE (hook-enforced from Turn 1): Use ONLY `aice` CLI (`aice read`, `aice search`, `aice find`, `aice splice`, `aice verify`) for ALL file reading, searching, listing, creating, and appending. NEVER call `read_file`/`edit_file`/`write_file` or shell `cat`/`cat >`/`cat >>`/`head`/`tail`/`sed`/`awk`/`grep`/`rg`/`find`/`python3`/`node` file I/O — every violation is blocked and wastes a turn. Do NOT read `aice.config.json`.
- Turn-1 Velocity: Run `aice find` + initial `aice verify "<test>"` (and parallel `aice read --full` on known files) in Turn 1. Pass 2-3 files MAX (`<9KB`) per `aice read --full` call (issue parallel calls for 4+ files so nothing compacts); use `f:sym`/`f:L1-L250`/`--outline`/`aice search <pat> [dir]` on large files.
- Splice + Verify in 1 turn: batch 2-4 files/call in `aice splice --stdin << 'EOF' && aice verify "<cmd>"` (`=== f1 ===\n<<<\nold\n===\nnew\n>>>`). Use `=== f:eof ===` to append tests, `:overwrite` ONLY for brand-new files (NEVER `:overwrite` existing files). Wrap ALL builds/tests in `aice verify "<cmd>"` (never `> /tmp/log | grep`).
<!-- AICE:END -->
"""

NATIVE_COACHED_RULES_MD = """## Workflow Guidelines
- Read needed files or targeted line ranges in parallel in one turn before editing; avoid redundant re-reads of the same file.
- Plan related multi-file edits upfront and apply minimal, surgical patches cleanly before running verification.
- Keep diffs tightly scoped, preserve all existing tests, add targeted edge-case tests, and ensure compiler and linter checks pass with zero warnings.
"""

AICE_BOTH_RULES_MD = r"""<!-- AICE:START v0.9.54 -->
## AICE (v0.9.54)
- Gate: auto via `aice.config.json` (do NOT read it first); `aice disable`/`enable` if blocked.
- Prefer `aice` CLI (`read`/`search`/`find`/`splice`/`verify`) or MCP (`aice_read`/`aice_splice`); no native file tools/`sed`/`grep`/`cat`.
- Read: 2-4 targets (`<8KB`)/call (`aice_read({paths:["f1"], full:true})`, `aice read --full f1`, `aice find`); 5+ targets -> parallel `aice_read`/`aice read` (no `output.txt`).
- Splice: 2-4 files/call (`aice_splice({code:...})` or 1 `aice splice --stdin << 'EOF'`; split 5+); minimal `<<<\nold\n===\nnew\n>>>` hunks under `=== f ===`, or `=== f:sym/:eof/:overwrite ===`/`--delete` (NEVER wrap full replacements in `<<< >>>`).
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
SHELL_BYPASS_BINS = frozenset({
    "cat", "head", "tail", "nl", "sed", "awk", "perl", "rg", "grep", "egrep", "fgrep", "find", "tree",
})
INLINE_FILE_IO_RE = re.compile(
    r"\b(?:open\s*\(|read_text|write_text|readFileSync|writeFileSync|Path\s*\()"
)
INLINE_SCRIPT_RE = re.compile(r"^\s*(?:python3?|node)\s+(?:-[ce]\b|-\s*<<|<<)")
ENV_PREFIX_RE = re.compile(r"^(?:[A-Za-z_][A-Za-z0-9_]*=\S+\s+)+")


def _is_shell_file_bypass(cmd: str) -> bool:
    if not cmd or AICE_CMD_RE.search(cmd):
        return False
    first_line = cmd.splitlines()[0] if cmd else ""
    if INLINE_SCRIPT_RE.match(first_line) and INLINE_FILE_IO_RE.search(cmd):
        if "unittest" not in first_line and "pytest" not in first_line and "--test" not in first_line:
            return True
    # Check each chained segment's leading command (before any `|` pipe filter)
    for seg in re.split(r"&&|\|\||;|\n", first_line):
        head_pipe = seg.split("|", 1)[0].strip()
        head_pipe = ENV_PREFIX_RE.sub("", head_pipe).strip()
        if not head_pipe:
            continue
        tok = head_pipe.split()[0].rsplit("/", 1)[-1]
        if tok in SHELL_BYPASS_BINS:
            return True
    if re.search(r"(?:^|[;&|(\s])(?:sed\s+-i|perl\s+-[a-zA-Z]*i|tee\s+)", first_line):
        return True
    return False
COMPOUND_FIND_FLAGS = (" -o ", " -not ", " -exec ", " -prune ", " ! ")
NATIVE_FILE_TOOLS = frozenset({
    "view_file",
    "read_file",
    "replace_file_content",
    "multi_replace_file_content",
    "edit_file",
    "write_to_file",
    "write_file",
    "grep_search",
    "find_by_name",
    "list_dir",
    "sed_file",
})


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
    is_shell_file_bypass = bool(
        ARM in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both")
        and cmd
        and _is_shell_file_bypass(cmd)
    )
    p_arg = str(args.get("Path") or args.get("AbsolutePath") or args.get("path") or "")
    is_mcp_schema_read = (
        name in ("read_file", "view_file")
        and "/mcp/" in p_arg
        and (p_arg.endswith(".json") or p_arg.endswith("instructions.md"))
    )
    is_native_file = (name in NATIVE_FILE_TOOLS) and not is_mcp_schema_read

    if ARM in ("gemini_native", "gemini_native_coached"):
        if is_aice_mcp or is_aice_cli:
            decision, reason = "deny", f"Benchmark isolation ({ARM}): AICE is disabled for this arm."
        elif is_rtk_cli:
            decision, reason = "deny", f"Benchmark isolation ({ARM}): RTK is disabled for this arm."
    elif ARM in ("gemini_rtk", "gemini_rtk_hook"):
        if is_aice_mcp or is_aice_cli:
            decision, reason = "deny", f"Benchmark isolation ({ARM}): AICE is disabled for this arm."
    elif ARM == "gemini_aice_mcp":
        if is_aice_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_mcp): use ONLY aice_read / aice_splice MCP tools, not aice CLI."
        elif is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_mcp): RTK is disabled for this arm."
        elif is_native_file or is_shell_file_bypass:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_mcp): use aice_read / aice_splice instead of native/shell file tools."
    elif ARM == "gemini_aice_cli":
        if is_aice_mcp:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_cli): use ONLY aice CLI via run_command, not aice MCP."
        elif is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_cli): RTK is disabled for this arm."
        elif is_native_file or is_shell_file_bypass:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_cli): use aice CLI (aice read/search/find/splice/verify) instead of native or shell file I/O."
    elif ARM == "gemini_aice_both":
        if is_rtk_cli:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_both): RTK is disabled for this arm."
        elif is_native_file or is_shell_file_bypass:
            decision, reason = "deny", "Benchmark isolation (gemini_aice_both): use AICE MCP or CLI instead of native or shell file I/O."

    rtk_rewritten = False
    rewritten_cmd = ""
    if decision == "allow" and ARM in ("gemini_rtk", "gemini_rtk_hook") and name == "run_command" and cmd and not is_rtk_cli:
        rewritten_cmd = _rtk_rewrite_cmd(cmd)
        if rewritten_cmd:
            rtk_rewritten = True

    log_event({
        "arm": ARM,
        "tool": name,
        "is_aice_mcp": is_aice_mcp,
        "is_aice_cli": is_aice_cli,
        "is_rtk_cli": is_rtk_cli,
        "is_shell_file_bypass": is_shell_file_bypass,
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

    rtk_enabled = arm in ("gemini_rtk", "gemini_rtk_hook")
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
                    "matcher": "run_command|call_mcp_tool|aice_read|aice_splice|view_file|read_file|replace_file_content|multi_replace_file_content|edit_file|write_to_file|write_file|grep_search|find_by_name|list_dir|sed_file",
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
    elif arm == "gemini_rtk_hook":
        # Fair hook-only RTK control: ZERO rule-card tokens, transparent PreToolUse rewrite only.
        rule_text = ""
    elif arm == "gemini_native_coached":
        rule_text = NATIVE_COACHED_RULES_MD
        (workspace / "AGENTS.md").write_text(rule_text, encoding="utf-8")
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
