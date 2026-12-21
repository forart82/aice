"""5-arm provisioning, strict isolation hooks, rule cards, and MCP state guard."""
from __future__ import annotations

import fcntl
import json
import os
import re
import shlex
import shutil
import stat
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

from bpe_meter import ExactBpeMeter
from config import resolve_aice_bin

DEFAULT_MCP_LOCK_PATH = Path("/tmp/aice_bench_mcp_guard.lock")

# Canonical 2-tool AICE MCP schema JSON fallback (matches crates/aice-telemetry/src/economics_reconcile.rs)
AICE_MCP_SCHEMA_JSON = (
    r'[{"description":"Read/outline/search/find (2-4 <8KB or parallel SAME turn).",'
    r'"inputSchema":{"properties":{"glob":{"type":"string"},"lines":{"type":"string"},"path":{"type":"string"},"paths":{"type":"array"},"search":{"type":"string"},"symbol":{"type":"string"}},"required":[],"type":"object"},"name":"aice_read"},'
    r'{"description":"Edit/create/delete via === file === (2-4/call): <<<>>> hunks,:sym,:eof,:overwrite.",'
    r'"inputSchema":{"properties":{"code":{"type":"string"},"delete":{"type":"boolean"},"diff":{"type":"boolean"},"dryRun":{"type":"boolean"},"filePath":{"type":"string"},"symbol":{"type":"string"}},"required":[],"type":"object"},"name":"aice_splice"}]'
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

NATIVE_COACHED_RULES_MD = """## Workflow Guidelines
- Read needed files or targeted line ranges in parallel in one turn before editing; avoid redundant re-reads of the same file.
- Plan related multi-file edits upfront and apply minimal, surgical patches cleanly before running verification.
- Keep diffs tightly scoped, preserve all existing tests, add targeted edge-case tests, and ensure compiler and linter checks pass with zero warnings.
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
    routing_telemetry_path: Path | None = None
    telemetry_dir: Path | None = None
    isolated_home: Path | None = None
    pre_tool_use_script: Path | None = None
    aice_hook_bin: Path | None = None


ARM_GUARD_SCRIPT = r'''#!/usr/bin/env python3
"""PreToolUse isolation, RTK rewrite, and audit hook for AICE honest benchmarks."""
import json
import os
import re
import shlex
import shutil
import subprocess
import sys

ARM = os.environ.get("AICE_BENCH_ARM", "")
AUDIT_LOG = os.environ.get("AICE_BENCH_AUDIT_LOG", "")

AICE_CMD_RE = re.compile(
    r"(?:^|[;&|(\n]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*(?:[\w./-]+/)?aice(?:\s|$)"
)
RTK_CMD_RE = re.compile(
    r"(?:^|[;&|(\n]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*(?:[\w./-]+/)?rtk(?:\s|$)"
)
SHELL_BYPASS_BINS = frozenset({
    "cat", "head", "tail", "nl", "sed", "awk", "perl", "rg", "grep", "egrep", "fgrep", "find", "tree",
})
INLINE_FILE_IO_RE = re.compile(
    r"\b(?:open\s*\(|read_text|write_text|readFileSync|writeFileSync|Path\s*\()"
)
INLINE_SCRIPT_RE = re.compile(r"^\s*(?:python3?|node)\s+(?:-[ce]\b|-\s*<<|<<)")
ENV_PREFIX_RE = re.compile(r"^(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)+")
HEREDOC_START_RE = re.compile(r"<<-?\s*(?:'([^']+)'|\"([^\"]+)\"|\\?([A-Za-z_][A-Za-z0-9_]*))")
WRITE_REDIR_RE = re.compile(
    r"(?:^|[\s;&|()]|[0-9])(?:>>?|>\||&>)\s*(?![&\s=]|/dev/null\b|/tmp/|/var/tmp/)(?:'[^']+'|\"[^\"]+\"|[^\s;&|()<>]+)"
)


def _strip_heredoc_bodies(cmd: str) -> str:
    out: list[str] = []
    pending_delims: list[str] = []
    quote = ""
    for line in cmd.splitlines():
        if pending_delims and not quote:
            if line.strip() == pending_delims[0]:
                pending_delims.pop(0)
            continue
        out.append(line)
        esc = False
        i = 0
        n = len(line)
        while i < n:
            ch = line[i]
            if esc:
                esc = False
                i += 1
                continue
            if quote:
                if ch == "\\" and quote == '"':
                    esc = True
                elif ch == quote:
                    quote = ""
                i += 1
                continue
            if ch == "\\":
                esc = True
                i += 1
                continue
            if ch in ("'", '"'):
                quote = ch
                i += 1
                continue
            if ch == "<" and i + 1 < n and line[i + 1] == "<" and not (i + 2 < n and line[i + 2] == "<"):
                m = HEREDOC_START_RE.match(line, i)
                if m:
                    delim = m.group(1) or m.group(2) or m.group(3)
                    if delim:
                        pending_delims.append(delim)
                    i = m.end()
                    continue
            i += 1
    return "\n".join(out)


def _strip_quoted_text(seg: str) -> str:
    res: list[str] = []
    quote = ""
    esc = False
    for ch in seg:
        if esc:
            esc = False
            continue
        if quote:
            if ch == "\\" and quote == '"':
                esc = True
            elif ch == quote:
                quote = ""
            continue
        if ch == "\\":
            esc = True
            continue
        if ch in ("'", '"'):
            quote = ch
            res.append(" ")
            continue
        res.append(ch)
    return "".join(res)


def _split_shell_segments(line: str) -> list[str]:
    segs: list[str] = []
    cur: list[str] = []
    quote = ""
    esc = False
    i = 0
    n = len(line)
    while i < n:
        ch = line[i]
        if esc:
            cur.append(ch)
            esc = False
            i += 1
            continue
        if quote:
            cur.append(ch)
            if ch == "\\" and quote == '"':
                esc = True
            elif ch == quote:
                quote = ""
            i += 1
            continue
        if ch == "\\":
            esc = True
            cur.append(ch)
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            cur.append(ch)
            i += 1
            continue
        if ch in (";", "\n"):
            segs.append("".join(cur))
            cur = []
            i += 1
            continue
        if i + 1 < n and line[i : i + 2] in ("&&", "||"):
            segs.append("".join(cur))
            cur = []
            i += 2
            continue
        cur.append(ch)
        i += 1
    if cur:
        segs.append("".join(cur))
    return segs


def _extract_shell_c_payload(seg_no_env: str) -> str | None:
    try:
        toks = shlex.split(seg_no_env)
    except ValueError:
        return None
    if not toks:
        return None
    if toks[0].rsplit("/", 1)[-1] not in ("sh", "bash", "zsh", "dash"):
        return None
    for idx in range(1, len(toks)):
        t = toks[idx]
        if t == "-c" or (t.startswith("-") and not t.startswith("--") and "c" in t[1:]):
            if idx + 1 < len(toks):
                return toks[idx + 1]
            return None
    return None


def _is_shell_file_bypass(cmd: str, _depth: int = 0) -> bool:
    if not cmd or _depth > 4:
        return False
    stripped = _strip_heredoc_bodies(cmd)
    for seg in _split_shell_segments(stripped):
        seg_s = seg.strip()
        if not seg_s or AICE_CMD_RE.search(seg_s):
            continue
        seg_no_env = ENV_PREFIX_RE.sub("", seg_s).strip()
        inner_shell = _extract_shell_c_payload(seg_no_env)
        if inner_shell is not None and _is_shell_file_bypass(inner_shell, _depth + 1):
            return True
        script_haystack = cmd if "<<" in seg_no_env else seg_no_env
        if INLINE_SCRIPT_RE.match(seg_no_env) and INLINE_FILE_IO_RE.search(script_haystack):
            if "unittest" not in seg_no_env and "pytest" not in seg_no_env and "--test" not in seg_no_env:
                return True
        head_pipe = seg_s.split("|", 1)[0].strip()
        head_pipe = ENV_PREFIX_RE.sub("", head_pipe).strip()
        if head_pipe:
            tok = head_pipe.split()[0].rsplit("/", 1)[-1]
            if tok in SHELL_BYPASS_BINS:
                return True
        unquoted = _strip_quoted_text(seg_s)
        if re.search(r"(?:^|[;&|(\s])(?:sed\s+-i|perl\s+-[a-zA-Z]*i|tee\s+)", unquoted):
            return True
        if WRITE_REDIR_RE.search(unquoted):
            return True
    return False
COMPOUND_FIND_FLAGS = (" -o ", " -not ", " -exec ", " -prune ", " ! ")
NATIVE_FILE_TOOLS = frozenset({
    "view_file",
    "view_file_outline",
    "view_code_item",
    "read_file",
    "read_many_files",
    "replace",
    "replace_file_content",
    "multi_replace_file_content",
    "edit_file",
    "write_to_file",
    "write_file",
    "grep_search",
    "search_file_content",
    "find_by_name",
    "list_dir",
    "list_directory",
    "LS",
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


AICE_OBSERVER_SCRIPT = r'''#!/usr/bin/env python3
"""Production AICE PreToolUse observer delegating to pure-Rust `aice agents hook --hook=active` without overriding its routing."""
import json
import os
import re
import shlex
import subprocess
import sys

ARM = os.environ.get("AICE_BENCH_ARM", "")
AUDIT_LOG = os.environ.get("AICE_BENCH_AUDIT_LOG", "")
DEFAULT_AICE_BIN = "__DEFAULT_AICE_BIN__"
DEFAULT_AGENT_HOME = "__DEFAULT_AGENT_HOME__"
DEFAULT_ROUTING_LOG = "__DEFAULT_ROUTING_LOG__"

AICE_CMD_RE = re.compile(
    r"(?:^|[;&|(\n]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*(?:[\w./-]+/)?aice(?:\s|$)"
)
RTK_CMD_RE = re.compile(
    r"(?:^|[;&|(\n]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*(?:[\w./-]+/)?rtk(?:\s|$)"
)
SHELL_BYPASS_BINS = frozenset({
    "cat", "head", "tail", "nl", "sed", "awk", "perl", "rg", "grep", "egrep", "fgrep", "find", "tree",
})
INLINE_FILE_IO_RE = re.compile(
    r"\b(?:open\s*\(|read_text|write_text|readFileSync|writeFileSync|Path\s*\()"
)
INLINE_SCRIPT_RE = re.compile(r"^\s*(?:python3?|node)\s+(?:-[ce]\b|-\s*<<|<<)")
ENV_PREFIX_RE = re.compile(r"^(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)+")
HEREDOC_START_RE = re.compile(r"<<-?\s*(?:'([^']+)'|\"([^\"]+)\"|\\?([A-Za-z_][A-Za-z0-9_]*))")
WRITE_REDIR_RE = re.compile(
    r"(?:^|[\s;&|()]|[0-9])(?:>>?|>\||&>)\s*(?![&\s=]|/dev/null\b|/tmp/|/var/tmp/)(?:'[^']+'|\"[^\"]+\"|[^\s;&|()<>]+)"
)


def _strip_heredoc_bodies(cmd: str) -> str:
    out: list[str] = []
    pending_delims: list[str] = []
    quote = ""
    for line in cmd.splitlines():
        if pending_delims and not quote:
            if line.strip() == pending_delims[0]:
                pending_delims.pop(0)
            continue
        out.append(line)
        esc = False
        i = 0
        n = len(line)
        while i < n:
            ch = line[i]
            if esc:
                esc = False
                i += 1
                continue
            if quote:
                if ch == "\\" and quote == '"':
                    esc = True
                elif ch == quote:
                    quote = ""
                i += 1
                continue
            if ch == "\\":
                esc = True
                i += 1
                continue
            if ch in ("'", '"'):
                quote = ch
                i += 1
                continue
            if ch == "<" and i + 1 < n and line[i + 1] == "<" and not (i + 2 < n and line[i + 2] == "<"):
                m = HEREDOC_START_RE.match(line, i)
                if m:
                    delim = m.group(1) or m.group(2) or m.group(3)
                    if delim:
                        pending_delims.append(delim)
                    i = m.end()
                    continue
            i += 1
    return "\n".join(out)


def _strip_quoted_text(seg: str) -> str:
    res: list[str] = []
    quote = ""
    esc = False
    for ch in seg:
        if esc:
            esc = False
            continue
        if quote:
            if ch == "\\" and quote == '"':
                esc = True
            elif ch == quote:
                quote = ""
            continue
        if ch == "\\":
            esc = True
            continue
        if ch in ("'", '"'):
            quote = ch
            res.append(" ")
            continue
        res.append(ch)
    return "".join(res)


def _split_shell_segments(line: str) -> list[str]:
    segs: list[str] = []
    cur: list[str] = []
    quote = ""
    esc = False
    i = 0
    n = len(line)
    while i < n:
        ch = line[i]
        if esc:
            cur.append(ch)
            esc = False
            i += 1
            continue
        if quote:
            cur.append(ch)
            if ch == "\\" and quote == '"':
                esc = True
            elif ch == quote:
                quote = ""
            i += 1
            continue
        if ch == "\\":
            esc = True
            cur.append(ch)
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            cur.append(ch)
            i += 1
            continue
        if ch in (";", "\n"):
            segs.append("".join(cur))
            cur = []
            i += 1
            continue
        if i + 1 < n and line[i : i + 2] in ("&&", "||"):
            segs.append("".join(cur))
            cur = []
            i += 2
            continue
        cur.append(ch)
        i += 1
    if cur:
        segs.append("".join(cur))
    return segs


def _extract_shell_c_payload(seg_no_env: str) -> str | None:
    try:
        toks = shlex.split(seg_no_env)
    except ValueError:
        return None
    if not toks:
        return None
    if toks[0].rsplit("/", 1)[-1] not in ("sh", "bash", "zsh", "dash"):
        return None
    for idx in range(1, len(toks)):
        t = toks[idx]
        if t == "-c" or (t.startswith("-") and not t.startswith("--") and "c" in t[1:]):
            if idx + 1 < len(toks):
                return toks[idx + 1]
            return None
    return None


def _is_executed_shell_bypass(cmd: str, _depth: int = 0) -> bool:
    if not cmd or _depth > 4:
        return False
    stripped = _strip_heredoc_bodies(cmd)
    for seg in _split_shell_segments(stripped):
        seg_s = seg.strip()
        if not seg_s or AICE_CMD_RE.search(seg_s):
            continue
        seg_no_env = ENV_PREFIX_RE.sub("", seg_s).strip()
        inner_shell = _extract_shell_c_payload(seg_no_env)
        if inner_shell is not None and _is_executed_shell_bypass(inner_shell, _depth + 1):
            return True
        script_haystack = cmd if "<<" in seg_no_env else seg_no_env
        if INLINE_SCRIPT_RE.match(seg_no_env) and INLINE_FILE_IO_RE.search(script_haystack):
            if "unittest" not in seg_no_env and "pytest" not in seg_no_env and "--test" not in seg_no_env:
                return True
        head_pipe = seg_s.split("|", 1)[0].strip()
        head_pipe = ENV_PREFIX_RE.sub("", head_pipe).strip()
        if head_pipe:
            tok = head_pipe.split()[0].rsplit("/", 1)[-1]
            if tok in SHELL_BYPASS_BINS:
                return True
        unquoted = _strip_quoted_text(seg_s)
        if re.search(r"(?:^|[;&|(\s])(?:sed\s+-i|perl\s+-[a-zA-Z]*i|tee\s+)", unquoted):
            return True
        if WRITE_REDIR_RE.search(unquoted):
            return True
    return False


def log_event(record: dict) -> None:
    if not AUDIT_LOG:
        return
    try:
        with open(AUDIT_LOG, "a", encoding="utf-8") as f:
            f.write(json.dumps(record) + "\n")
    except Exception:
        pass


def _read_new_routing_event(routing_path: str, prev_size: int) -> dict | None:
    if not routing_path or not os.path.isfile(routing_path):
        return None
    try:
        cur_size = os.path.getsize(routing_path)
        if cur_size <= prev_size:
            return None
        with open(routing_path, "rb") as fh:
            fh.seek(prev_size)
            chunk = fh.read().decode("utf-8", errors="replace")
        for ln in reversed(chunk.splitlines()):
            s = ln.strip()
            if s.startswith("{"):
                return json.loads(s)
    except Exception:
        return None
    return None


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

    tc = data.get("toolCall", {}) if isinstance(data, dict) else {}
    name = str(tc.get("name", ""))
    args = tc.get("args", {}) or {}
    if not isinstance(args, dict):
        args = {}

    is_aice_mcp = (
        name in ("aice_read", "aice_splice")
        or (name == "call_mcp_tool" and str(args.get("ServerName", "")).strip('"').lower() == "aice")
    )
    cmd = str(args.get("CommandLine", "")) if name == "run_command" else ""
    is_aice_cli = bool(cmd and AICE_CMD_RE.search(cmd))
    is_rtk_cli = bool(cmd and RTK_CMD_RE.search(cmd))

    # Enforce ONLY cross-surface isolation between single-surface arms (`cli` vs `mcp`) and RTK exclusion.
    deny_reason = ""
    if is_rtk_cli:
        deny_reason = f"Benchmark isolation ({ARM}): RTK is disabled for this arm."
    elif ARM == "gemini_aice_mcp" and is_aice_cli:
        deny_reason = "Benchmark isolation (gemini_aice_mcp): use ONLY aice_read / aice_splice MCP tools, not aice CLI."
    elif ARM == "gemini_aice_cli" and is_aice_mcp:
        deny_reason = "Benchmark isolation (gemini_aice_cli): use ONLY aice CLI via run_command, not aice MCP."

    if deny_reason:
        log_event({
            "arm": ARM,
            "tool": name,
            "is_aice_mcp": is_aice_mcp,
            "is_aice_cli": is_aice_cli,
            "is_rtk_cli": is_rtk_cli,
            "is_shell_file_bypass": False,
            "rtk_rewritten": False,
            "hook_routed": False,
            "routing": "isolation_deny",
            "fallback_reason": "",
            "command": cmd[:400] if cmd else "",
            "rewritten_command": "",
            "mcp_tool": args.get("ToolName", name) if is_aice_mcp else "",
            "decision": "deny",
            "reason": deny_reason,
        })
        print(json.dumps({"decision": "deny", "reason": deny_reason}))
        return

    aice_bin_cmd = os.environ.get("AICE_HOOK_BIN") or DEFAULT_AICE_BIN
    agent_home = os.environ.get("AICE_AGENT_HOME") or DEFAULT_AGENT_HOME
    routing_path = os.environ.get("AICE_ROUTING_TELEMETRY_PATH") or DEFAULT_ROUTING_LOG
    prev_size = os.path.getsize(routing_path) if routing_path and os.path.isfile(routing_path) else 0

    child_env = dict(os.environ)
    if agent_home:
        child_env["AICE_AGENT_HOME"] = agent_home
    if routing_path:
        child_env["AICE_ROUTING_TELEMETRY_PATH"] = routing_path

    res = subprocess.run(
        [aice_bin_cmd, "agents", "hook", "--hook=active"],
        input=raw,
        capture_output=True,
        text=True,
        env=child_env,
        timeout=5,
    )
    out_txt = (res.stdout or "").strip() or '{"decision": "allow"}'
    try:
        resp = json.loads(out_txt)
    except Exception:
        resp = {"decision": "allow"}
        out_txt = '{"decision": "allow"}'

    decision = str(resp.get("decision", "allow"))
    reason = str(resp.get("reason", ""))
    rewritten_cmd = str((resp.get("overwrite") or {}).get("CommandLine") or "")
    hook_routed = bool(rewritten_cmd)
    rev = _read_new_routing_event(routing_path, prev_size)
    routing_kind = str(rev.get("routing", "")) if rev else ("hook_routed" if hook_routed else ("hook_blocked" if decision == "deny" else ""))
    fallback_reason = str(rev.get("reason", "")) if (rev and routing_kind == "fallback") else ""
    hook_blocked = bool(decision == "deny" and routing_kind == "hook_blocked")
    is_shell_file_bypass = bool(
        name == "run_command"
        and decision == "allow"
        and not is_rtk_cli
        and not hook_routed
        and routing_kind != "fallback"
        and _is_executed_shell_bypass(cmd)
    )

    log_event({
        "arm": ARM,
        "tool": name,
        "is_aice_mcp": is_aice_mcp,
        "is_aice_cli": is_aice_cli,
        "is_rtk_cli": is_rtk_cli,
        "is_shell_file_bypass": is_shell_file_bypass,
        "hook_blocked": hook_blocked,
        "rtk_rewritten": False,
        "hook_routed": hook_routed,
        "routing": routing_kind,
        "fallback_reason": fallback_reason,
        "command": cmd[:400] if cmd else "",
        "rewritten_command": rewritten_cmd[:400] if rewritten_cmd else "",
        "mcp_tool": args.get("ToolName", name) if is_aice_mcp else "",
        "decision": decision,
        "reason": reason,
    })
    sys.stdout.write(out_txt + "\n")


if __name__ == "__main__":
    main()
'''


def _is_tracked_in_head(workspace: Path, rel_path: str) -> bool:
    if not (workspace / ".git").exists():
        return False
    res = subprocess.run(
        ["git", "ls-files", "--error-unmatch", rel_path],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=10,
    )
    return res.returncode == 0


def _strip_aice_from_json_mcp(cfg_path: Path) -> None:
    if not cfg_path.is_file():
        return
    try:
        data = json.loads(cfg_path.read_text(encoding="utf-8"))
    except Exception:
        return
    if not isinstance(data, dict):
        return
    changed = False
    for key in ("mcpServers", "mcp"):
        m = data.get(key)
        if isinstance(m, dict) and "aice" in m:
            del m["aice"]
            changed = True
    if changed:
        mode = stat.S_IMODE(cfg_path.stat().st_mode)
        _atomic_write_bytes_with_mode(
            cfg_path,
            (json.dumps(data, indent=2) + "\n").encode("utf-8"),
            mode,
        )


def _is_aice_hook_cmd(cmd: str) -> bool:
    s = cmd.replace("\\", "/")
    if ".aice/hooks/pre_tool_use.py" in s:
        return True
    try:
        parts = shlex.split(s)
    except ValueError:
        parts = s.strip().split()
    if len(parts) < 3:
        return False
    base = parts[0].strip("'\"").rsplit("/", 1)[-1].lower()
    if base.endswith(".exe"):
        base = base[:-4]
    return base == "aice" and parts[1] == "agents" and parts[2] == "hook"


def _strip_aice_from_hooks_json(hooks_path: Path) -> None:
    if not hooks_path.is_file():
        return
    try:
        data = json.loads(hooks_path.read_text(encoding="utf-8"))
    except Exception:
        return
    if not isinstance(data, dict):
        return
    changed = False
    if "aice-guard" in data:
        del data["aice-guard"]
        changed = True
    for group_key in list(data.keys()):
        group = data.get(group_key)
        if not isinstance(group, dict):
            continue
        pre = group.get("PreToolUse")
        if not isinstance(pre, list):
            continue
        kept = []
        for entry in pre:
            cmds: list[str] = []
            if isinstance(entry, dict):
                if isinstance(entry.get("command"), str):
                    cmds.append(entry["command"])
                for h in (entry.get("hooks") or []):
                    if isinstance(h, dict) and isinstance(h.get("command"), str):
                        cmds.append(h["command"])
            if any(_is_aice_hook_cmd(c) for c in cmds):
                changed = True
            else:
                kept.append(entry)
        if len(kept) != len(pre):
            if kept:
                group["PreToolUse"] = kept
            else:
                group.pop("PreToolUse", None)
                if not group:
                    del data[group_key]
    if changed:
        mode = stat.S_IMODE(hooks_path.stat().st_mode)
        _atomic_write_bytes_with_mode(
            hooks_path,
            (json.dumps(data, indent=2) + "\n").encode("utf-8"),
            mode,
        )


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
    telemetry_dir = meta_dir / "telemetry"
    telemetry_dir.mkdir(parents=True, exist_ok=True)
    telemetry_path = telemetry_dir / "gains.jsonl"
    routing_telemetry_path = telemetry_dir / "routing.jsonl"
    errors_telemetry_path = telemetry_dir / "errors.jsonl"
    agents_dir = workspace / ".agents"
    agents_dir.mkdir(parents=True, exist_ok=True)

    guard_script = agents_dir / "bench_arm_guard.py"

    rtk_enabled = arm in ("gemini_rtk", "gemini_rtk_hook")
    aice_mcp_enabled = arm in ("gemini_aice_mcp", "gemini_aice_both")
    aice_enabled = arm in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both")

    isolated_home: Path | None = None
    pre_tool_use_script: Path | None = None
    aice_hook_bin: Path | None = None
    rule_text = ""

    if aice_enabled:
        aice_bin = aice_bin or resolve_aice_bin()
        aice_hook_bin = aice_bin
        isolated_home = meta_dir / "agent_home"
        (isolated_home / ".gemini").mkdir(parents=True, exist_ok=True)
        iso_env = dict(os.environ)
        iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
        iso_env["AICE_AGENT_HOME"] = str(isolated_home)
        iso_env["HOME"] = str(isolated_home)
        iso_env["AICE_TELEMETRY_DIR"] = str(telemetry_dir)
        iso_env["AICE_TELEMETRY_PATH"] = str(telemetry_path)
        iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(routing_telemetry_path)
        iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(errors_telemetry_path)

        subprocess.run(
            [str(aice_bin), "agents", "setup", "-a", "agy", "--hook=active"],
            cwd=workspace,
            env=iso_env,
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
        agy_hooks_json = isolated_home / ".gemini" / "config" / "hooks.json"
        if not agy_hooks_json.is_file() or "agents hook --hook=active" not in agy_hooks_json.read_text(encoding="utf-8"):
            raise RuntimeError(f"Expected native pure-Rust hook wired in {agy_hooks_json}")
        legacy_py_hook = isolated_home / ".aice" / "hooks" / "pre_tool_use.py"
        if legacy_py_hook.exists():
            raise RuntimeError(f"Unexpected legacy pre_tool_use.py created at {legacy_py_hook}")

        if aice_mcp_enabled:
            schema_dir = isolated_home / ".gemini" / "antigravity-cli" / "mcp" / "aice"
            subprocess.run(
                [str(aice_bin), "mcp", "--generate-schemas", str(schema_dir)],
                cwd=workspace,
                env=iso_env,
                capture_output=True,
                text=True,
                timeout=30,
                check=True,
            )
        else:
            _strip_aice_from_json_mcp(isolated_home / ".gemini" / "settings.json")
            _strip_aice_from_json_mcp(isolated_home / ".gemini" / "config" / "mcp_config.json")

        mode = {
            "gemini_aice_cli": "cli",
            "gemini_aice_mcp": "mcp",
            "gemini_aice_both": "both",
        }[arm]
        subprocess.run(
            [str(aice_bin), "enable", f"--mode={mode}"],
            cwd=workspace,
            env=iso_env,
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
        rule_text = (workspace / "AGENTS.md").read_text(encoding="utf-8")

        observer_code = (
            AICE_OBSERVER_SCRIPT
            .replace("__DEFAULT_AICE_BIN__", str(aice_bin))
            .replace("__DEFAULT_AGENT_HOME__", str(isolated_home))
            .replace("__DEFAULT_ROUTING_LOG__", str(routing_telemetry_path))
        )
        guard_script.write_text(observer_code, encoding="utf-8")
        guard_script.chmod(guard_script.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    else:
        guard_script.write_text(ARM_GUARD_SCRIPT, encoding="utf-8")
        guard_script.chmod(guard_script.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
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

    hooks = {
        "aice-guard": {"enabled": False},
        "view-file-guard": {"enabled": False},
        # Disable global host rtk-token-optimizer uniformly; for gemini_rtk,
        # bench-arm-guard executes rtk rewrite (handling rtk 0.43.0 exit code 3)
        # and records exact rewrite telemetry in arm_audit.jsonl.
        "rtk-token-optimizer": {"enabled": False},
        "bench-arm-guard": {
            "PreToolUse": [
                {
                    "matcher": ".*",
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

    excludes = [".agents/", "AGENTS.md", "aice.config.json"]
    if (workspace / "CLAUDE.md").exists() and not _is_tracked_in_head(workspace, "CLAUDE.md"):
        excludes.append("CLAUDE.md")
    _add_git_excludes(workspace, excludes)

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
        routing_telemetry_path=routing_telemetry_path,
        telemetry_dir=telemetry_dir,
        isolated_home=isolated_home,
        pre_tool_use_script=pre_tool_use_script,
        aice_hook_bin=aice_hook_bin,
    )


def _atomic_write_bytes_with_mode(path: Path, data: bytes, mode: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.aice_guard_tmp.{os.getpid()}.{time.time_ns()}")
    create_mode = mode if mode is not None else 0o600
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, create_mode)
        try:
            fh = os.fdopen(fd, "wb")
        except Exception:
            os.close(fd)
            raise
        with fh:
            fh.write(data)
        if mode is not None:
            os.chmod(tmp, mode)
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            tmp.unlink(missing_ok=True)


_AICE_MD_BLOCK_RE = re.compile(
    rb"^[ \t]*<!--\s*AICE:START\b.*?-->.*?<!--\s*AICE:END\b.*?-->[ \t]*(?:\r?\n)?",
    re.DOTALL | re.MULTILINE,
)


def _strip_aice_marker_blocks(raw: bytes) -> bytes:
    """Remove marker-bounded AICE blocks, preserving every other byte exactly."""
    return _AICE_MD_BLOCK_RE.sub(b"", raw)


def _snapshot_tree(root: Path) -> dict[str, tuple[str, bytes | None, int]]:
    """Recursive snapshot: rel-path -> (kind 'f'|'d', bytes|None, mode)."""
    out: dict[str, tuple[str, bytes | None, int]] = {}
    if not root.is_dir():
        return out
    out["."] = ("d", None, stat.S_IMODE(root.stat().st_mode))
    for dp, dns, fns in os.walk(root):
        for n in sorted(dns):
            q = Path(dp) / n
            out[str(q.relative_to(root))] = ("d", None, stat.S_IMODE(q.lstat().st_mode))
        for n in sorted(fns):
            q = Path(dp) / n
            if q.is_symlink() or not q.is_file():
                continue
            out[str(q.relative_to(root))] = ("f", q.read_bytes(), stat.S_IMODE(q.stat().st_mode))
    return out


class McpStateGuard:
    """Safely binds `aice` MCP server to `--bin` and toggles it per arm under an exclusive flock.

    Strictly snapshots host `~/.gemini/config/mcp_config.json` and `~/.gemini/antigravity-cli/mcp/aice/`
    before any mutation and restores them byte-for-byte (including file modes) in `__exit__`.
    """

    def __init__(
        self,
        lock_path: Path = DEFAULT_MCP_LOCK_PATH,
        aice_bin: Path | None = None,
        mcp_config_path: Path | None = None,
        mcp_schema_dir: Path | None = None,
        gemini_home: Path | None = None,
        isolate_global_rules: bool | None = None,
        require_sandbox: bool | None = None,
    ) -> None:
        self._lock_path = Path(lock_path)
        env_agent_home = os.environ.get("AICE_AGENT_HOME", "").strip()
        env_app_dir = os.environ.get("ANTIGRAVITY_APP_DATA_DIR", "").strip()
        if gemini_home is not None:
            self._gemini_home = Path(gemini_home)
        elif env_agent_home:
            self._gemini_home = Path(env_agent_home).expanduser() / ".gemini"
        elif env_app_dir:
            app_p = Path(env_app_dir).expanduser()
            if app_p.name in ("antigravity-cli", "antigravity") and app_p.parent.name == ".gemini":
                self._gemini_home = app_p.parent
            else:
                self._gemini_home = app_p / ".gemini"
        else:
            self._gemini_home = Path.home() / ".gemini"
        # Host-global AICE isolation (GEMINI.md block, rules/aice.md, settings.json,
        # mcp_config.json, config/hooks.json, antigravity-cli/mcp/aice/) is opt-in: benchmark
        # entrypoints pass isolate_global_rules=True; tests pass an isolated gemini_home. Bare
        # guards never touch the real host tree.
        self._isolate_global = (
            isolate_global_rules if isolate_global_rules is not None else (gemini_home is not None)
        )
        self._aice_bin: Path | None = Path(aice_bin).resolve() if aice_bin is not None else None
        self._mcp_config_path = (
            Path(mcp_config_path)
            if mcp_config_path is not None
            else (self._gemini_home / "config" / "mcp_config.json")
        )
        if mcp_schema_dir is not None:
            self._mcp_schema_dir = Path(mcp_schema_dir)
        elif gemini_home is None and not env_agent_home and env_app_dir:
            self._mcp_schema_dir = Path(env_app_dir).expanduser() / "mcp" / "aice"
        else:
            self._mcp_schema_dir = self._gemini_home / "antigravity-cli" / "mcp" / "aice"
        live_gemini = (Path.home() / ".gemini").resolve()

        def _in_live_gemini(p: Path) -> bool:
            r = p.resolve()
            return r == live_gemini or live_gemini in r.parents

        self._sandboxed = not _in_live_gemini(self._gemini_home)
        self._mutating_live_home = (
            (self._isolate_global and _in_live_gemini(self._gemini_home))
            or (
                self._aice_bin is not None
                and (_in_live_gemini(self._mcp_config_path) or _in_live_gemini(self._mcp_schema_dir))
            )
        )
        self._require_sandbox = (
            require_sandbox
            if require_sandbox is not None
            else (os.environ.get("AICE_BENCH_REQUIRE_SANDBOX", "").strip() == "1")
        )
        self.isolation_warning: str | None = None
        self._global_snapshot_taken = False
        self._g_files: dict[Path, tuple[bytes, int] | None] = {}
        self._g_schema_tree: dict[str, tuple[str, bytes | None, int]] = {}
        self._g_schema_existed = False
        self._lock_fh = None
        self._original_enabled: bool | None = None
        self._current_enabled: bool | None = None
        self._host_mutated: bool = False
        self._binary_configured: bool = False
        self._config_snapshot_taken: bool = False
        self._orig_mcp_config: tuple[bytes, int] | None = None
        self._orig_schema_dir_existed: bool = False
        self._orig_schema_files: dict[str, tuple[bytes, int]] = {}

    @property
    def _global_files(self) -> list[Path]:
        return [
            self._gemini_home / "GEMINI.md",
            self._gemini_home / "config" / "rules" / "aice.md",
            self._gemini_home / "settings.json",
            self._mcp_config_path,
            self._gemini_home / "antigravity" / "mcp_config.json",
            self._gemini_home / "config" / "hooks.json",
        ]

    def _subprocess_env(self) -> dict[str, str]:
        env = dict(os.environ)
        if self._sandboxed:
            if self._gemini_home.name == ".gemini":
                sb_home = str(self._gemini_home.parent)
                env["HOME"] = sb_home
                env["AICE_AGENT_HOME"] = sb_home
            if self._mcp_schema_dir.parent.name == "mcp":
                env["ANTIGRAVITY_APP_DATA_DIR"] = str(self._mcp_schema_dir.parent.parent)
        return env

    def _snapshot_global(self) -> None:
        self._g_files = {}
        for p in self._global_files:
            if p.is_file():
                self._g_files[p] = (p.read_bytes(), stat.S_IMODE(p.stat().st_mode))
            else:
                self._g_files[p] = None
        self._g_schema_existed = self._mcp_schema_dir.is_dir()
        self._g_schema_tree = _snapshot_tree(self._mcp_schema_dir)
        self._global_snapshot_taken = True

    def isolate_host_global_aice(self) -> None:
        """Strip every host-global AICE artifact so control/CLI arms see ZERO contamination."""
        if not self._isolate_global or not self._global_snapshot_taken:
            return
        md = self._gemini_home / "GEMINI.md"
        if md.is_file():
            raw = md.read_bytes()
            new = _strip_aice_marker_blocks(raw)
            if new != raw:
                _atomic_write_bytes_with_mode(md, new, stat.S_IMODE(md.stat().st_mode))
        rules = self._gemini_home / "config" / "rules" / "aice.md"
        if rules.is_file():
            rules.unlink()
        _strip_aice_from_json_mcp(self._gemini_home / "settings.json")
        _strip_aice_from_json_mcp(self._mcp_config_path)
        _strip_aice_from_json_mcp(self._gemini_home / "antigravity" / "mcp_config.json")
        _strip_aice_from_hooks_json(self._gemini_home / "config" / "hooks.json")

    def isolate_host_mcp_schema_dir(self) -> None:
        """Hide generated MCP schema files for arms where aice MCP must be absent."""
        if not self._isolate_global or not self._global_snapshot_taken:
            return
        if self._mcp_schema_dir.is_dir():
            shutil.rmtree(self._mcp_schema_dir)
            self._binary_configured = False

    def _restore_global(self) -> None:
        if not self._global_snapshot_taken:
            return
        first_err: Exception | None = None
        for p, snap in self._g_files.items():
            try:
                if snap is None:
                    if p.is_file() or p.is_symlink():
                        p.unlink()
                    continue
                raw, mode = snap
                if (
                    not p.is_file()
                    or p.read_bytes() != raw
                    or stat.S_IMODE(p.stat().st_mode) != mode
                ):
                    p.parent.mkdir(parents=True, exist_ok=True)
                    _atomic_write_bytes_with_mode(p, raw, mode)
            except Exception as exc:
                if first_err is None:
                    first_err = exc
        root = self._mcp_schema_dir
        try:
            if not self._g_schema_existed:
                if root.is_dir():
                    shutil.rmtree(root)
            else:
                cur = _snapshot_tree(root)
                if cur != self._g_schema_tree:
                    if root.is_dir():
                        shutil.rmtree(root)
                    root.mkdir(parents=True, exist_ok=True)
                    for rel, (kind, raw, mode) in sorted(self._g_schema_tree.items()):
                        if rel == ".":
                            continue
                        q = root / rel
                        if kind == "d":
                            q.mkdir(parents=True, exist_ok=True)
                        else:
                            q.parent.mkdir(parents=True, exist_ok=True)
                            _atomic_write_bytes_with_mode(q, raw or b"", mode)
                    for rel, (kind, _raw, mode) in sorted(self._g_schema_tree.items(), reverse=True):
                        if kind == "d":
                            os.chmod(root / rel if rel != "." else root, mode)
        except Exception as exc:
            if first_err is None:
                first_err = exc
        if first_err is not None:
            raise first_err

    def _query_aice_mcp_entry(self) -> tuple[bool, str]:
        res = subprocess.run(
            ["agy", "mcp", "list"],
            env=self._subprocess_env(),
            capture_output=True,
            text=True,
            timeout=15,
        )
        for line in res.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 3 and parts[0] == "aice":
                enabled = parts[2].lower() == "enabled"
                cmd_str = " ".join(parts[3:]).strip()
                return enabled, cmd_str
        return False, ""

    def _query_aice_enabled(self) -> bool:
        enabled, _ = self._query_aice_mcp_entry()
        return enabled

    def _apply_aice_mcp(self, enabled: bool) -> None:
        cmd = ["agy", "mcp", "enable" if enabled else "disable", "aice"]
        subprocess.run(
            cmd, env=self._subprocess_env(), capture_output=True, text=True, timeout=15, check=True
        )

    def _register_aice_mcp_binary(self, target_bin: Path) -> None:
        cmd = ["agy", "mcp", "add", "aice", str(target_bin), "mcp"]
        subprocess.run(
            cmd, env=self._subprocess_env(), capture_output=True, text=True, timeout=15, check=True
        )

    def _snapshot_host_files(self) -> None:
        if self._mcp_config_path.is_file():
            st = self._mcp_config_path.stat()
            self._orig_mcp_config = (self._mcp_config_path.read_bytes(), stat.S_IMODE(st.st_mode))
        else:
            self._orig_mcp_config = None

        self._orig_schema_dir_existed = self._mcp_schema_dir.is_dir()
        self._orig_schema_files = {}
        if self._orig_schema_dir_existed:
            for p in sorted(self._mcp_schema_dir.iterdir()):
                if p.is_file():
                    st = p.stat()
                    self._orig_schema_files[p.name] = (p.read_bytes(), stat.S_IMODE(st.st_mode))
        self._config_snapshot_taken = True

    def _restore_host_files(self) -> None:
        if not self._config_snapshot_taken:
            return
        if self._orig_mcp_config is not None:
            raw_bytes, mode = self._orig_mcp_config
            _atomic_write_bytes_with_mode(self._mcp_config_path, raw_bytes, mode)
        elif self._mcp_config_path.exists():
            self._mcp_config_path.unlink(missing_ok=True)

        if self._orig_schema_dir_existed:
            self._mcp_schema_dir.mkdir(parents=True, exist_ok=True)
            for p in list(self._mcp_schema_dir.iterdir()):
                if p.is_file() and p.name not in self._orig_schema_files:
                    p.unlink(missing_ok=True)
            for name, (raw_bytes, mode) in self._orig_schema_files.items():
                _atomic_write_bytes_with_mode(self._mcp_schema_dir / name, raw_bytes, mode)
        elif self._mcp_schema_dir.is_dir():
            for p in list(self._mcp_schema_dir.iterdir()):
                if p.is_file():
                    p.unlink(missing_ok=True)
            try:
                self._mcp_schema_dir.rmdir()
            except OSError:
                pass

    def _verify_target_binary_active(self) -> None:
        assert self._aice_bin is not None
        expected_cmd = f"{self._aice_bin} mcp"
        enabled, actual_cmd = self._query_aice_mcp_entry()
        if not enabled or actual_cmd != expected_cmd:
            raise RuntimeError(
                f"McpStateGuard fail-fast: agy MCP 'aice' mismatch (enabled={enabled}, "
                f"actual={actual_cmd!r}, expected={expected_cmd!r})"
            )

        live_tools = json.loads(query_live_mcp_schema_json(self._aice_bin))
        expected_props = {
            t["name"]: sorted(((t.get("inputSchema") or {}).get("properties") or {}).keys())
            for t in live_tools
        }
        for tool_name, exp_keys in expected_props.items():
            schema_file = self._mcp_schema_dir / f"{tool_name}.json"
            if not schema_file.is_file():
                raise RuntimeError(
                    f"McpStateGuard fail-fast: missing generated schema file {schema_file}"
                )
            disk_obj = json.loads(schema_file.read_text(encoding="utf-8"))
            params_obj = disk_obj.get("parameters") or disk_obj.get("inputSchema") or {}
            disk_keys = sorted((params_obj.get("properties") or {}).keys())
            if disk_keys != exp_keys:
                raise RuntimeError(
                    f"McpStateGuard fail-fast: schema mismatch for {tool_name} in {schema_file} "
                    f"(disk={disk_keys}, bin={exp_keys})"
                )

    def _configure_target_binary(self) -> None:
        assert self._aice_bin is not None
        if not self._aice_bin.is_file():
            raise FileNotFoundError(f"McpStateGuard target aice binary not found: {self._aice_bin}")
        self._host_mutated = True
        self._register_aice_mcp_binary(self._aice_bin)
        self._mcp_schema_dir.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            [str(self._aice_bin), "mcp", "--generate-schemas", str(self._mcp_schema_dir)],
            capture_output=True,
            text=True,
            timeout=15,
            check=True,
        )
        (self._mcp_schema_dir / "tools.json").unlink(missing_ok=True)

    def __enter__(self) -> "McpStateGuard":
        if self._require_sandbox and self._mutating_live_home:
            raise RuntimeError(
                "McpStateGuard isolation guard: refusing to mutate live ~/.gemini while "
                "AICE_BENCH_REQUIRE_SANDBOX=1; set AICE_AGENT_HOME or ANTIGRAVITY_APP_DATA_DIR."
            )
        self._lock_path.parent.mkdir(parents=True, exist_ok=True)
        fh = self._lock_path.open("a+", encoding="utf-8")
        try:
            try:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                print(
                    f"[McpStateGuard WARNING] Waiting on lock {self._lock_path} held by another benchmark/session.",
                    file=sys.stderr,
                )
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX)
            self._lock_fh = fh
            if self._mutating_live_home:
                self.isolation_warning = (
                    "[McpStateGuard WARNING] Mutating live ~/.gemini without AICE_AGENT_HOME / "
                    "ANTIGRAVITY_APP_DATA_DIR sandbox; concurrent sessions may see temporary changes. "
                    "All global files (incl. config/hooks.json) are snapshotted for atomic restore on exit."
                )
                print(self.isolation_warning, file=sys.stderr)
            self._original_enabled = self._query_aice_enabled()
            self._current_enabled = self._original_enabled
            if self._aice_bin is not None:
                self._snapshot_host_files()
            if self._isolate_global:
                self._snapshot_global()
                self.isolate_host_global_aice()
            return self
        except Exception:
            try:
                if self._config_snapshot_taken and not self._global_snapshot_taken:
                    self._restore_host_files()
                self._restore_global()
            finally:
                try:
                    fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
                finally:
                    fh.close()
                    self._lock_fh = None
            raise

    def set_aice_mcp(self, enabled: bool) -> None:
        if enabled and self._aice_bin is not None and not self._binary_configured:
            self._configure_target_binary()
            self._apply_aice_mcp(True)
            self._current_enabled = True
            self._verify_target_binary_active()
            self._binary_configured = True
            return
        if not enabled and self._isolate_global and self._global_snapshot_taken:
            self.isolate_host_global_aice()
            self.isolate_host_mcp_schema_dir()
        if not enabled and self._aice_bin is not None:
            # Strip `aice` from host mcp_config.json during CLI/native runs so agy never
            # spawns a stale host binary (e.g. ~/.local/bin/aice 0.9.59) for `server/discover`
            # probes that pollute AICE_TELEMETRY_ERRORS_PATH. `__exit__` restores exact bytes.
            if self._current_enabled:
                self._host_mutated = True
                self._apply_aice_mcp(False)
                self._current_enabled = False
            if self._mcp_config_path.is_file():
                before = self._mcp_config_path.read_bytes()
                _strip_aice_from_json_mcp(self._mcp_config_path)
                if self._mcp_config_path.read_bytes() != before:
                    self._host_mutated = True
                    self._binary_configured = False
            return
        if self._current_enabled == enabled:
            if enabled and self._aice_bin is not None:
                self._verify_target_binary_active()
            return
        self._host_mutated = True
        self._apply_aice_mcp(enabled)
        self._current_enabled = enabled
        if enabled and self._aice_bin is not None:
            self._verify_target_binary_active()

    def __exit__(self, exc_type, exc, tb) -> None:
        try:
            try:
                if self._aice_bin is not None and self._config_snapshot_taken and self._host_mutated:
                    self._restore_host_files()
                    self._current_enabled = self._original_enabled
                elif self._original_enabled is not None and self._current_enabled != self._original_enabled:
                    try:
                        self._apply_aice_mcp(self._original_enabled)
                    finally:
                        self._current_enabled = self._original_enabled
            finally:
                self._restore_global()
        finally:
            if self._lock_fh is not None:
                try:
                    fcntl.flock(self._lock_fh.fileno(), fcntl.LOCK_UN)
                finally:
                    self._lock_fh.close()
                    self._lock_fh = None
