"""Drives headless `agy` on `gemini-4-hydrogen-medium` and parses exact metrics."""
from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import subprocess
import time
from pathlib import Path

from arms import ArmProvisionResult
from config import (
    CLI_SPILL_BYTE_LIMIT,
    MCP_SPILL_BYTE_LIMIT,
    NATIVE_FILE_TOOLS,
    PINNED_MODEL,
    compute_billable_quota,
)
from parity import find_real_agy_transcript

ENV_ASSIGN_PREFIX_RE = r"(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*"
AICE_CLI_SUBCMD_RE = re.compile(
    rf"(?:^|[;&|(\n]\s*)(?:(?:do|then|else)\s+)?{ENV_ASSIGN_PREFIX_RE}(?:[\w./-]+/)?aice\s+([a-zA-Z0-9_-]+)"
)
HOOK_ROUTED_CMD_RE = re.compile(
    r"(?:^|[;&|(\n]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|\S+)\s+)*AICE_HOOK_ROUTED=1\s+(?:[\w./-]+/)?aice\b"
)
MCP_IS_ERROR_RE = re.compile(r'"iserror"\s*:\s*true\b', re.I)
HEREDOC_OPEN_RE = re.compile(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?")
RTK_CLI_RE = re.compile(r"(?:^|[;&|(\n]\s*)(?:[\w./-]+/)?rtk(?:\s|$)")
VERIFY_CMD_RE = re.compile(
    r"\b(?:cargo\s+(?:test|check|clippy|build)|go\s+(?:test|vet|build)|"
    r"pytest|unittest|node\s+(?:--test|--check)|npm\s+(?:test|run\s+(?:test|lint|build|check))|"
    r"pnpm\s+(?:test|lint|build)|yarn\s+(?:test|lint|build)|vitest|jest|eslint|"
    r"php\s+(?:-l\b|\S+\.php\b)|phpunit|composer\s+test|"
    r"make(?:\s|$)|cmake|ctest|g\+\+|clang\+\+|ruff\s+check|mypy|tsc|"
    r"dotnet\s+(?:test|build)|mvn\s+(?:test|verify|compile)|gradle\s+(?:test|check|build)|rspec)\b"
)
VERIFY_OUTPUT_RE = re.compile(
    r"(?:\[aice verify:|PASS \(|test result:|Ran \d+ tests?|--- PASS:|--- FAIL:|ok\s+\S+\s+[\d.]+s)"
)
AICE_VERIFY_PASS_RE = re.compile(r"(?:^|[\r\n])(?:PASS \([^\r\n]+\):|All checks passed!)")
AICE_VERIFY_RAW_PASS_RE = re.compile(
    r"(?:^|[\r\n])(?:ok\s+\S+\s+\d+(?:\.\d+)?s|test result: ok\.|Ran \d+ tests? in )",
    re.M,
)
AICE_VERIFY_FAIL_RE = re.compile(
    r"(?:^|[\r\n])(?:\[aice verify: (?:exit=|timed out)|FAIL \(exit code \d+)"
)
SPLICE_OK_RE = re.compile(r"(?:^|[\r\n])OK\s+(?:\d+/\d+|\S+)\s*\(", re.M)
SPLICE_PARTIAL_RE = re.compile(
    r'(?:(?:^|[\r\n"]|\\n)PARTIAL\s+[1-9]\d*/\d+\s+written\b|"partialCommit"\s*:\s*true\b(?=[^\n]*"writtenFiles"\s*:\s*\[\s*"))'
)
SPLICE_DRY_RUN_OUT_RE = re.compile(
    r"(?:^|[\r\n])\[Dry Run\] (?:Successfully spliced |No changes(?:\r?\n|$)|OK |PARTIAL )"
)
MCP_RPC_ARG_ERR_RE = re.compile(
    r"(?:Unknown argument|Expected (?:string|boolean|non-negative integer)|-32602)"
)
CLI_PARSE_ERR_RE = re.compile(
    r"error:\s*(?:unknown option|unknown subcommand|missing value|unexpected argument)"
)
AICE_SPLICE_ERR_RE = re.compile(
    r"(?:❌\s*Error splicing|(?:^|[\r\n])ERR\s+\S+:\d+:\d+\s+-\s+|"
    r"SyntaxFirewall rejected|Hunk search block did not match|"
    r"Ambiguous hunk matched|Malformed hunk:|Source file not found:|"
    r"Refusing to truncate|Target file .* already exists)"
)
NATIVE_EDIT_TOOLS = frozenset({
    "edit_file",
    "write_file",
    "write_to_file",
    "replace",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
})


SIMPLE_FOR_LOOP_RE = re.compile(
    r"\bfor\s+([A-Za-z_][A-Za-z0-9_]*)\s+in\s+([^;\n]+?)\s*(?:;|\n)\s*do\b([\s\S]*?)\bdone\b"
)
QUOTED_LITERAL_RE = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:[^\'\\]|\\.)*\'')
HELP_OR_VERSION_FLAG_RE = re.compile(r"(?:^|\s)(?:--help|-h|--version|-V)(?=\s|$)")
DRY_RUN_FLAG_RE = re.compile(r"(?:^|\s)(?:--dry-run|--dryRun(?:=true)?)(?=\s|$)")
LOOPABLE_AICE_SUBCOMMANDS = frozenset({"read", "search", "find", "splice"})
TELEMETRY_AICE_SUBCOMMANDS = frozenset({"read", "search", "find", "splice", "verify"})


def _normalize_aice_subcommand(raw: str) -> str:
    sub = raw.lower()
    if sub in ("context", "ctx"):
        return "read"
    if sub == "grep":
        return "search"
    if sub == "tree":
        return "find"
    if sub == "write":
        return "splice"
    return sub


def _strip_heredocs(cmd: str) -> str:
    """Return shell command text with heredoc body lines removed for accurate command parsing."""
    if "<<" not in cmd:
        return cmd
    kept: list[str] = []
    pending_delims: list[str] = []
    for line in cmd.splitlines():
        if pending_delims:
            if line.strip() == pending_delims[0]:
                pending_delims.pop(0)
            continue
        kept.append(line)
        for m in HEREDOC_OPEN_RE.finditer(line):
            pending_delims.append(m.group(1))
    return "\n".join(kept)


def _extract_aice_subcommands(cmd: str) -> list[str]:
    found: list[str] = []
    for m in AICE_CLI_SUBCMD_RE.finditer(_strip_heredocs(cmd)):
        raw = m.group(1)
        if raw.startswith("-"):
            continue
        found.append(_normalize_aice_subcommand(raw))
    return found


def _segment_has_help_or_version_flag(segment: str) -> bool:
    unquoted = QUOTED_LITERAL_RE.sub(" ", segment)
    return bool(HELP_OR_VERSION_FLAG_RE.search(unquoted))


def _segment_has_dry_run_flag(segment: str) -> bool:
    unquoted = QUOTED_LITERAL_RE.sub(" ", segment)
    return bool(DRY_RUN_FLAG_RE.search(unquoted))


def _is_mcp_splice_dry_run(mcp_args: object, out_txt: str) -> bool:
    args_dict = mcp_args
    if isinstance(args_dict, str):
        try:
            args_dict = json.loads(args_dict)
        except Exception:
            args_dict = None
    if isinstance(args_dict, dict):
        return args_dict.get("dryRun") is True
    return bool(SPLICE_DRY_RUN_OUT_RE.search(out_txt))


def _extract_non_help_aice_subcommands(cmd_no_heredoc: str) -> list[str]:
    found: list[str] = []
    tokens = re.split(r"(&&|\|\||;|\n)", cmd_no_heredoc)
    prev_is_help_exit0 = False
    pending_op = ""
    for tok in tokens:
        stripped = tok.strip()
        if not stripped and "\n" not in tok:
            continue
        if stripped in ("&&", "||", ";") or "\n" in tok:
            pending_op = "\n" if "\n" in tok else stripped
            if pending_op in (";", "\n"):
                prev_is_help_exit0 = False
            elif pending_op == "&&" and prev_is_help_exit0:
                prev_is_help_exit0 = False
            continue
        if pending_op == "||" and prev_is_help_exit0:
            pending_op = ""
            continue
        pending_op = ""
        prev_is_help_exit0 = False
        seg = stripped
        seg_subs: list[str] = []
        for m in AICE_CLI_SUBCMD_RE.finditer(seg):
            raw = m.group(1)
            if raw.startswith("-"):
                prev_is_help_exit0 = True
                continue
            seg_subs.append(_normalize_aice_subcommand(raw))
        if prev_is_help_exit0:
            continue
        if not seg_subs:
            continue
        if _segment_has_help_or_version_flag(seg):
            prev_is_help_exit0 = True
            continue
        is_dry_run_seg = _segment_has_dry_run_flag(seg)
        found.extend(
            s for s in seg_subs
            if s in TELEMETRY_AICE_SUBCOMMANDS and not (is_dry_run_seg and s == "splice")
        )
    return found


def _extract_aice_telemetry_subcommands(cmd: str) -> list[str]:
    stripped = _strip_heredocs(cmd)
    found = _extract_non_help_aice_subcommands(stripped)
    for m in SIMPLE_FOR_LOOP_RE.finditer(stripped):
        items_raw = m.group(2).strip()
        if not items_raw or any(ch in items_raw for ch in "$`*?[()]{}"):
            continue
        try:
            items = shlex.split(items_raw)
        except ValueError:
            continue
        if len(items) < 2:
            continue
        body_subs = [
            s for s in _extract_non_help_aice_subcommands(m.group(3))
            if s in LOOPABLE_AICE_SUBCOMMANDS
        ]
        for s in body_subs:
            found.extend([s] * (len(items) - 1))
    return found


RTK_HOOK_NOTICE_RE = re.compile(
    r"(?:hook\s+(?:rewr|overwr|modif)|rewr(?:ote|itten)\s+.*CommandLine|RTK token compression)",
    re.I,
)
COMPOUND_FIND_FLAGS = (" -o ", " -not ", " -exec ", " -prune ", " ! ")


def _rtk_would_rewrite(cmd: str) -> bool:
    rtk_bin = shutil.which("rtk")
    stripped = cmd.strip()
    if not rtk_bin or not stripped:
        return False
    if stripped.startswith("find ") or " find " in stripped:
        if any(flag in stripped for flag in COMPOUND_FIND_FLAGS):
            return False
    try:
        res = subprocess.run(
            [rtk_bin, "rewrite", stripped], capture_output=True, text=True, timeout=2
        )
        rewritten = res.stdout.strip()
        # rtk 0.34+ / 0.43.0 exits 0 (auto-allow rewrite) or 3 (rewrite requiring hook/permission)
        return res.returncode in (0, 3) and bool(rewritten) and rewritten != stripped
    except Exception:
        return False


def _extract_error_text(tinfo: dict) -> str:
    err = tinfo.get("error")
    if isinstance(err, dict):
        return str(err.get("message") or err.get("error") or json.dumps(err))
    if err:
        return str(err)
    return ""


LINE_ERROR_START_RE = re.compile(r"(?i)^\s*(?:❌|error:)")
AICE_GENUINE_ERR_RE = re.compile(
    r"(?:❌\s*Error splicing|error:\s*(?:unknown option|unknown subcommand|missing value|"
    r"verify requires|aice verify failed to spawn|search requires|invalid integer|unexpected argument)|"
    r"SyntaxFirewall rejected|Hunk search block did not match|Ambiguous hunk matched|"
    r"Malformed hunk:|Source file not found:|Refusing to truncate|Target file .* already exists|"
    r"Benchmark isolation|AICE is disabled)"
)
AICE_CLI_FAIL_ONLY_ERR_RE = re.compile(
    r"^(?:ERR\s+\S+:\d+:\d+\s+-\s+|"
    r"File not found:\s+\S|"
    r"Symbol '[^'\r\n]+' not found in\s+\S|"
    r"Target (?:path|directory) does not exist:\s+\S|"
    r"Invalid line range L\d+-L\d+ for\s+\S)"
)
CMD_OUTPUT_HEADER_RE = re.compile(r"^Command exited with code -?\d+\.\s*(?:Command output:\s*)?", re.S)


def _is_agy_schema_rejection(failed: bool, out_txt: str, err_txt: str) -> bool:
    """True when `agy` rejected the run_command call schema BEFORE any shell/`aice` spawn.

    Spawned commands always carry the `Command exited with code N.` header in stdout and
    never have a host-level `invalid arguments:` error; real `aice` failures are never masked.
    """
    if not failed:
        return False
    if CMD_OUTPUT_HEADER_RE.match(out_txt or ""):
        return False
    if AICE_GENUINE_ERR_RE.search((out_txt or "") + "\n" + (err_txt or "")):
        return False
    return "invalid arguments:" in (err_txt or "").lower()


def _has_cli_fail_only_aice_err(out_txt: str, err_txt: str) -> bool:
    if err_txt and any(AICE_CLI_FAIL_ONLY_ERR_RE.match(ln) for ln in err_txt.splitlines()):
        return True
    body = CMD_OUTPUT_HEADER_RE.sub("", out_txt or "", count=1).lstrip("\r\n")
    if not body:
        return False
    return bool(AICE_CLI_FAIL_ONLY_ERR_RE.match(body.splitlines()[0]))


def _has_non_aice_chained_segment(cmd: str) -> bool:
    stripped = _strip_heredocs(cmd)
    segs = [s.strip() for s in re.split(r"&&|\|\||;|\n", stripped) if s.strip()]
    if len(segs) <= 1:
        return False
    return any(not AICE_CLI_SUBCMD_RE.match(s) for s in segs)


def _analyze_compound_non_aice_verify(
    cmd_no_heredoc: str,
    combined_err: str,
    failed: bool,
) -> tuple[bool, bool, str]:
    """Detect non-aice verify/test segments in compound CLI commands and preserve `&&` ordering.

    Returns `(has_non_aice_verify, aice_after_and_verify, prefix_before_verify)`.
    """
    tokens = re.split(r"(&&|\|\||;|\n)", cmd_no_heredoc)
    has_non_aice = False
    has_verify = False
    verify_token_idx: int | None = None
    seen_aice_before_verify = False
    for idx, tok in enumerate(tokens):
        stripped = tok.strip()
        if not stripped or stripped in ("&&", "||", ";"):
            continue
        if AICE_CLI_SUBCMD_RE.search(stripped):
            if not has_verify:
                seen_aice_before_verify = True
            continue
        has_non_aice = True
        if VERIFY_CMD_RE.search(stripped):
            has_verify = True
            verify_token_idx = idx
            break
    if (
        not has_verify
        and has_non_aice
        and failed
        and seen_aice_before_verify
        and VERIFY_OUTPUT_RE.search(combined_err)
    ):
        seen_aice = False
        for idx, tok in enumerate(tokens):
            stripped = tok.strip()
            if not stripped or stripped in ("&&", "||", ";"):
                continue
            if AICE_CLI_SUBCMD_RE.search(stripped):
                seen_aice = True
                continue
            if seen_aice:
                has_verify = True
                verify_token_idx = idx
                break
    if not has_verify or verify_token_idx is None:
        return False, False, ""
    pending_op = ""
    aice_after_and_verify = False
    for tok in tokens[verify_token_idx + 1 :]:
        stripped = tok.strip()
        if not stripped and "\n" not in tok:
            continue
        if stripped in ("&&", "||", ";") or "\n" in tok:
            pending_op = "\n" if "\n" in tok else stripped
            continue
        if pending_op == "&&" and AICE_CLI_SUBCMD_RE.search(stripped):
            aice_after_and_verify = True
            break
        pending_op = ""
    return True, aice_after_and_verify, "".join(tokens[:verify_token_idx])


def _calc_pct_rust_parity(num: int, denom: int) -> float:
    if denom <= 0:
        return 0.0
    return int((num / denom) * 1000.0 + 0.5) / 10.0


def _output_indicates_failure(tool_name: str, output_text: str, error_text: str = "") -> bool:
    if error_text.strip():
        return True
    if not output_text:
        return False
    lower = output_text.lower()
    if "benchmark isolation" in lower:
        return True
    if tool_name in ("call_mcp_tool", "aice_read", "aice_splice") and MCP_IS_ERROR_RE.search(lower):
        return True
    if "Command exited with code " in output_text:
        return "Command exited with code 0." not in output_text
    if LINE_ERROR_START_RE.match(output_text[:250]):
        return True
    return False


def _load_audit_records(audit_log_path: Path) -> list[dict]:
    records: list[dict] = []
    if not audit_log_path.is_file():
        return records
    for ln in audit_log_path.read_text(encoding="utf-8").splitlines():
        if not ln.strip():
            continue
        try:
            records.append(json.loads(ln))
        except Exception:
            pass
    return records


def _consume_audit_rtk_rewrite(audit_rtk_cmds: list[tuple[str, str]], cmd: str) -> bool:
    """Match a run_command step against audit-logged RTK hook rewrites (1-to-1)."""
    probe = cmd[:400]
    for idx, (orig, rewr) in enumerate(audit_rtk_cmds):
        if probe == orig or (rewr and probe == rewr):
            audit_rtk_cmds.pop(idx)
            return True
    return False


def _consume_audit_hook_routed(audit_hook_cmds: list[tuple[str, str]], cmd: str) -> str:
    probe = cmd[:400]
    for idx, (orig, rewr) in enumerate(audit_hook_cmds):
        if probe == orig or (rewr and probe == rewr):
            audit_hook_cmds.pop(idx)
            return rewr or orig
    return ""


def _consume_fallback_event(fallback_events: list[tuple[str, str]], tool_name: str) -> str | None:
    low = tool_name.lower()
    for idx, (t, reason) in enumerate(fallback_events):
        if t.lower() == low:
            fallback_events.pop(idx)
            return reason
    return None


def _consume_blocked_tool(blocked_tools: list[str], tool_name: str) -> bool:
    low = tool_name.lower()
    for idx, t in enumerate(blocked_tools):
        if t.lower() == low:
            blocked_tools.pop(idx)
            return True
    return False


def _unwrap_transcript_json_str(raw: str) -> tuple[str, bool]:
    s = raw.strip()
    if len(s) >= 2 and s.startswith('"') and s.endswith('"'):
        try:
            val = json.loads(s)
            if isinstance(val, str):
                return val.strip(), False
        except Exception:
            pass
    if s.startswith('"'):
        body = s[1:]
        is_trunc = False
        if body.endswith(">") and "<truncated " in body:
            idx = body.rfind("<truncated ")
            body = body[:idx].rstrip("\r\n")
            is_trunc = True
        elif body.endswith('"') and not body.endswith('\\"'):
            body = body[:-1]
        else:
            is_trunc = True
        unwrapped = (
            body.replace("\\\\", "\x00")
            .replace('\\"', '"')
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\t", "\t")
            .replace("\x00", "\\")
            .strip()
        )
        return unwrapped, is_trunc
    is_trunc = s.endswith("…") or (s.endswith(">") and "<truncated " in s)
    return s, is_trunc


def _load_transcript_run_commands(transcript_jsonl_path: Path | None) -> list[tuple[str, bool]]:
    cmds: list[tuple[str, bool]] = []
    if transcript_jsonl_path is None or not transcript_jsonl_path.is_file():
        return cmds
    for ln in transcript_jsonl_path.read_text(encoding="utf-8", errors="replace").splitlines():
        s = ln.strip()
        if not s.startswith("{"):
            continue
        try:
            rec = json.loads(s)
        except Exception:
            continue
        if rec.get("type") != "PLANNER_RESPONSE":
            continue
        for tc in rec.get("tool_calls") or []:
            if not isinstance(tc, dict) or tc.get("name") != "run_command":
                continue
            args = tc.get("args") or {}
            if not isinstance(args, dict):
                continue
            raw_cmd = args.get("CommandLine")
            if isinstance(raw_cmd, str) and raw_cmd.strip():
                cmds.append(_unwrap_transcript_json_str(raw_cmd))
    return cmds


def _resolve_truncated_command(
    transcript_cmds: list[tuple[str, bool]],
    cmd: str,
) -> tuple[str, bool, bool]:
    if not cmd.endswith("…") or len(cmd) <= 1:
        return cmd, False, (cmd.endswith(">") and "<truncated " in cmd)
    prefix = cmd[:-1]
    for idx, (tcmd, t_trunc) in enumerate(transcript_cmds):
        if len(tcmd) > len(prefix) and tcmd.startswith(prefix):
            transcript_cmds.pop(idx)
            return tcmd, True, t_trunc
    return cmd, False, True


def _is_strict_external_abs_path(token: str, ws_root: str) -> bool:
    if not token.startswith("/"):
        return False
    if any(ch in token for ch in ("$", "`", "*", "?", "\n", "\r")):
        return False
    if ".." in token.split("/"):
        return False
    if ws_root:
        ws = ws_root.rstrip("/")
        if token == ws or token.startswith(ws + "/"):
            return False
    return True


def _count_external_fallback_segments(cmd: str, ws_root: str) -> int:
    """Count shell file-read segments whose operands are ALL strictly external absolute paths.

    Zero-loophole rule: rejects relative paths, `..`, shell expansions (`$`, `` ` ``),
    globs, and any path under `ws_root`.
    """
    ext_cmds = {"cat", "head", "tail", "nl", "tee"}
    hits = 0
    for seg in re.split(r"(?:&&|\|\||[;|\n])", _strip_heredocs(cmd)):
        seg = seg.strip()
        if not seg:
            continue
        try:
            toks = shlex.split(seg)
        except ValueError:
            continue
        if not toks or toks[0] not in ext_cmds:
            continue
        operands: list[str] = []
        i = 1
        while i < len(toks):
            t = toks[i]
            if t in ("<<", "<<-"):
                i += 2
                continue
            if t in (">", ">>", ">|"):
                if i + 1 >= len(toks):
                    operands = []
                    break
                operands.append(toks[i + 1])
                i += 2
                continue
            if t.startswith("-"):
                i += 1
                continue
            operands.append(t)
            i += 1
        if operands and all(_is_strict_external_abs_path(op, ws_root) for op in operands):
            hits += 1
    return hits


def parse_stream_and_audit(
    stream_lines: list[str],
    arm: str,
    audit_log_path: Path,
    rule_bpe: int,
    schema_bpe: int,
    routing_log_path: Path | None = None,
    transcript_jsonl_path: Path | None = None,
) -> dict:
    conversation_id = ""
    status = "FAIL_RUNNER"
    llm_turns = 0
    tool_calls_total = 0
    tool_calls_failed = 0
    retry_turns = 0
    aice_retry_turns = 0
    aice_tool_failed = 0
    aice_dry_run_failed = 0
    host_tool_call_errors = 0
    aice_splice_calls = 0
    aice_splice_failed = 0
    aice_read_failed = 0
    aice_mcp_spills = 0
    aice_mcp_output_txt_spills = 0
    aice_cli_spills = 0
    aice_cli_output_txt_spills = 0
    native_tool_failed = 0
    shell_cmd_failed = 0
    by_tool: dict[str, int] = {}

    aice_mcp_calls = 0
    aice_mcp_by_tool: dict[str, int] = {}
    aice_cli_calls = 0
    aice_cli_by_subcommand: dict[str, int] = {}
    rtk_shell_calls = 0
    mcp_schema_reads = 0
    native_file_calls = 0
    fallback_file_calls = 0
    native_shell_calls = 0
    inferred_truncated_verifies = 0
    hook_blocked_extra_bypasses = 0
    external_fallback_extra_bypasses = 0
    hook_denied_aice_calls = 0
    stream_direct_ops = 0
    stream_hook_routed_ops = 0

    sum_in = 0
    sum_cache = 0
    sum_out = 0
    sum_think = 0
    sum_total = 0
    result_usage: dict | None = None

    audit_records = _load_audit_records(audit_log_path)
    routing_records = _load_audit_records(routing_log_path) if routing_log_path is not None else []
    fallback_ext_targets = [
        str(r.get("target") or "")
        for r in routing_records
        if r.get("routing") == "fallback" and r.get("reason") == "external_path" and r.get("target")
    ]
    has_shell_passthrough_fallback = any(
        r.get("routing") == "fallback" and r.get("reason") == "shell_read_passthrough"
        for r in routing_records
    )
    routing_ws_root = next(
        (str(r.get("projectRoot") or r.get("project_root") or "") for r in routing_records if r.get("projectRoot") or r.get("project_root")),
        "",
    )
    transcript_cmds = _load_transcript_run_commands(transcript_jsonl_path)
    audit_rtk_cmds: list[tuple[str, str]] = [
        (str(rec.get("command", "")), str(rec.get("rewritten_command", "")))
        for rec in audit_records
        if rec.get("tool") == "run_command" and rec.get("rtk_rewritten") is True
    ]
    audit_hook_cmds: list[tuple[str, str]] = [
        (str(rec.get("command", "")), str(rec.get("rewritten_command", "")))
        for rec in audit_records
        if rec.get("tool") == "run_command" and rec.get("hook_routed") is True
    ]
    fallback_queue: list[tuple[str, str]] = [
        (str(rec.get("tool", "")), str(rec.get("reason", "") or "unknown"))
        for rec in routing_records
        if rec.get("routing") == "fallback"
    ]
    if not fallback_queue:
        fallback_queue = [
            (str(rec.get("tool", "")), str(rec.get("fallback_reason", "") or "unknown"))
            for rec in audit_records
            if rec.get("routing") == "fallback"
        ]
    hook_blocked_queue: list[str] = [
        str(rec.get("tool", ""))
        for rec in routing_records
        if rec.get("routing") == "hook_blocked"
    ]
    if not hook_blocked_queue:
        hook_blocked_queue = [
            str(rec.get("tool", ""))
            for rec in audit_records
            if rec.get("decision") == "deny" and rec.get("routing") == "hook_blocked"
        ]

    last_step_failed = False
    last_aice_step_failed = False
    has_edited = False
    first_try_verify_ok: bool | None = None
    verify_cmds_total = 0
    verify_cmds_failed = 0
    syntax_firewall_blocks = 0

    for line in stream_lines:
        s = line.strip()
        if not s.startswith("{"):
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue

        if ev.get("conversation_id") and not conversation_id:
            conversation_id = str(ev["conversation_id"])

        kind = ev.get("event")
        if kind == "step_update":
            su = ev.get("step_update", {}) or {}
            if su.get("conversation_id") and not conversation_id:
                conversation_id = str(su["conversation_id"])
            state = su.get("state")
            stype = su.get("step_type")

            if stype == "agent_response" and state == "DONE":
                llm_turns += 1
                if last_step_failed:
                    retry_turns += 1
                    last_step_failed = False
                if last_aice_step_failed:
                    aice_retry_turns += 1
                    last_aice_step_failed = False
                u = su.get("usage") or {}
                sum_in += int(u.get("input_tokens", 0) or 0)
                sum_cache += int(u.get("cache_read_tokens", 0) or 0)
                sum_out += int(u.get("output_tokens", 0) or 0)
                sum_think += int(u.get("thinking_tokens", 0) or 0)
                sum_total += int(u.get("total_tokens", 0) or 0)

            elif stype == "tool" and state in ("DONE", "ERROR", "INVALID"):
                tinfo = su.get("tool_info") or {}
                tname = str(su.get("tool_name") or tinfo.get("name") or "unknown")
                params = tinfo.get("parameters") or {}
                out_txt = str(tinfo.get("output") or "")
                err_txt = _extract_error_text(tinfo)
                tool_calls_total += 1
                by_tool[tname] = by_tool.get(tname, 0) + 1

                failed = (state in ("ERROR", "INVALID")) or _output_indicates_failure(tname, out_txt, err_txt)
                if failed:
                    tool_calls_failed += 1
                    last_step_failed = True
                if "syntaxfirewall" in (out_txt + "\n" + err_txt).lower():
                    syntax_firewall_blocks += 1

                # Classify surface usage cleanly
                if tname in ("aice_read", "aice_splice"):
                    aice_mcp_calls += 1
                    aice_mcp_by_tool[tname] = aice_mcp_by_tool.get(tname, 0) + 1
                    out_bytes_mcp = len(out_txt.encode("utf-8"))
                    has_output_txt_mcp = "output.txt" in out_txt
                    if out_bytes_mcp > MCP_SPILL_BYTE_LIMIT or has_output_txt_mcp:
                        aice_mcp_spills += 1
                        if has_output_txt_mcp:
                            aice_mcp_output_txt_spills += 1
                    is_host_tool_error = failed and (
                        state == "INVALID" or err_txt.strip().lower().startswith("unknown tool:")
                    )
                    if is_host_tool_error:
                        host_tool_call_errors += 1
                        last_aice_step_failed = True
                    else:
                        is_partial_mcp_splice = False
                        is_dry_run_mcp_splice = False
                        if tname == "aice_splice":
                            aice_splice_calls += 1
                            is_dry_run_mcp_splice = _is_mcp_splice_dry_run(params, out_txt)
                            is_partial_mcp_splice = (not is_dry_run_mcp_splice) and bool(
                                SPLICE_PARTIAL_RE.search(out_txt + "\n" + err_txt)
                            )
                            if failed:
                                aice_splice_failed += 1
                                if is_dry_run_mcp_splice and not MCP_RPC_ARG_ERR_RE.search(out_txt + "\n" + err_txt):
                                    aice_dry_run_failed += 1
                                if is_partial_mcp_splice:
                                    has_edited = True
                            elif not is_dry_run_mcp_splice:
                                has_edited = True
                        elif failed:
                            aice_read_failed += 1
                        if failed:
                            aice_tool_failed += 1
                            last_aice_step_failed = True
                            if is_partial_mcp_splice:
                                # Partial commit (PARTIAL K/N written, K > 0) meters written files into gains.jsonl.
                                stream_direct_ops += 1
                        elif not is_dry_run_mcp_splice:
                            stream_direct_ops += 1
                elif tname == "call_mcp_tool" and str(params.get("ServerName", "")).strip('"').lower() == "aice":
                    mcp_tool = str(params.get("ToolName") or "aice_unknown").strip('"')
                    is_valid_aice_mcp = mcp_tool in ("aice_read", "aice_splice")
                    if is_valid_aice_mcp or mcp_tool.startswith("aice_"):
                        aice_mcp_calls += 1
                        aice_mcp_by_tool[mcp_tool] = aice_mcp_by_tool.get(mcp_tool, 0) + 1
                        out_bytes_mcp = len(out_txt.encode("utf-8"))
                        has_output_txt_mcp = "output.txt" in out_txt
                        if out_bytes_mcp > MCP_SPILL_BYTE_LIMIT or has_output_txt_mcp:
                            aice_mcp_spills += 1
                            if has_output_txt_mcp:
                                aice_mcp_output_txt_spills += 1
                    is_partial_mcp_splice = False
                    is_dry_run_mcp_splice = False
                    if mcp_tool == "aice_splice":
                        aice_splice_calls += 1
                        is_dry_run_mcp_splice = _is_mcp_splice_dry_run(params.get("Arguments"), out_txt)
                        is_partial_mcp_splice = (not is_dry_run_mcp_splice) and bool(
                            SPLICE_PARTIAL_RE.search(out_txt + "\n" + err_txt)
                        )
                        if failed:
                            aice_splice_failed += 1
                            if is_dry_run_mcp_splice and not MCP_RPC_ARG_ERR_RE.search(out_txt + "\n" + err_txt):
                                aice_dry_run_failed += 1
                            if is_partial_mcp_splice:
                                has_edited = True
                        elif not is_dry_run_mcp_splice:
                            has_edited = True
                    elif mcp_tool == "aice_read" and failed:
                        aice_read_failed += 1
                    if failed or not is_valid_aice_mcp:
                        aice_tool_failed += 1
                        last_aice_step_failed = True
                        if is_valid_aice_mcp and is_partial_mcp_splice:
                            stream_direct_ops += 1
                    elif not is_dry_run_mcp_splice:
                        stream_direct_ops += 1
                elif tname == "run_command":
                    raw_cmd = str(params.get("CommandLine") or "")
                    cmd, _, cmd_is_truncated = _resolve_truncated_command(transcript_cmds, raw_cmd)
                    hook_denied_cmd = failed and "denied by pre-tool hook" in err_txt.lower()
                    schema_rejected_cmd = _is_agy_schema_rejection(failed, out_txt, err_txt)
                    if hook_denied_cmd or schema_rejected_cmd:
                        # Hook/schema rejected the command before execution, so any `aice ...` inside it never ran.
                        if _extract_aice_subcommands(cmd) and hook_denied_cmd:
                            hook_denied_aice_calls += 1
                        aice_subs = []
                        telemetry_subs = []
                        hook_routed_rewr = ""
                    else:
                        aice_subs = _extract_aice_subcommands(cmd)
                        telemetry_subs = _extract_aice_telemetry_subcommands(cmd) if aice_subs else []
                        hook_routed_rewr = ""
                        if not aice_subs:
                            hook_routed_rewr = _consume_audit_hook_routed(audit_hook_cmds, raw_cmd)
                            if hook_routed_rewr:
                                aice_subs = _extract_aice_subcommands(hook_routed_rewr)
                                telemetry_subs = _extract_aice_telemetry_subcommands(hook_routed_rewr)
                    if aice_subs:
                        combined_pre = out_txt + "\n" + err_txt
                        splice_ok_in_out = bool(SPLICE_OK_RE.search(combined_pre))
                        splice_dry_run_in_out = bool(SPLICE_DRY_RUN_OUT_RE.search(combined_pre))
                        genuine_pre_err = bool(AICE_GENUINE_ERR_RE.search(combined_pre)) or (
                            "splice" in aice_subs and bool(AICE_SPLICE_ERR_RE.search(combined_pre))
                        )
                        if cmd_is_truncated and "splice" in aice_subs and (
                            splice_ok_in_out or splice_dry_run_in_out or genuine_pre_err
                        ):
                            existing_v = sum(1 for s in aice_subs if s == "verify")
                            inferred_v = len(AICE_VERIFY_PASS_RE.findall(out_txt)) + len(
                                AICE_VERIFY_FAIL_RE.findall(out_txt)
                            )
                            if inferred_v == 0 and not failed and AICE_VERIFY_RAW_PASS_RE.search(out_txt):
                                # `aice verify` only omits the `PASS (...)` banner for <=10-line raw pass-through;
                                # longer raw `cargo test` / `pytest` output without `PASS (` came from a direct shell test runner.
                                out_lines = [ln for ln in out_txt.splitlines() if ln.strip()]
                                splice_cut = 0
                                for li, ln in enumerate(out_lines):
                                    if (
                                        ln.startswith(("Command exited with code ", "Command output:", "❌ ", "ERR ", "Hint:", "💡"))
                                        or SPLICE_OK_RE.match("\n" + ln)
                                    ):
                                        splice_cut = li + 1
                                post_splice_lines = out_lines[splice_cut:]
                                if len(post_splice_lines) <= 12:
                                    inferred_v = 1
                            if inferred_v > existing_v:
                                delta_v = inferred_v - existing_v
                                aice_subs.extend(["verify"] * delta_v)
                                telemetry_subs.extend(["verify"] * delta_v)
                                inferred_truncated_verifies += delta_v
                        aice_cli_calls += 1
                        out_bytes_cli = len(out_txt.encode("utf-8"))
                        has_output_txt_cli = "output.txt" in out_txt
                        if out_bytes_cli > CLI_SPILL_BYTE_LIMIT or has_output_txt_cli:
                            aice_cli_spills += 1
                            if has_output_txt_cli:
                                aice_cli_output_txt_spills += 1
                        is_hook_routed_cmd = bool(
                            hook_routed_rewr
                            or HOOK_ROUTED_CMD_RE.search(cmd)
                            or _consume_audit_hook_routed(audit_hook_cmds, raw_cmd)
                        )
                        for sub in aice_subs:
                            aice_cli_by_subcommand[sub] = aice_cli_by_subcommand.get(sub, 0) + 1
                        effective_cmd = hook_routed_rewr or cmd
                        is_verify_only = all(sub == "verify" for sub in aice_subs)
                        non_hd = _strip_heredocs(effective_cmd)
                        has_aice_verify = "verify" in aice_subs
                        combined_err = out_txt + "\n" + err_txt
                        genuine_aice_err = (
                            bool(AICE_GENUINE_ERR_RE.search(combined_err))
                            or (failed and _has_cli_fail_only_aice_err(out_txt, err_txt))
                            or ("splice" in aice_subs and bool(AICE_SPLICE_ERR_RE.search(combined_err)))
                        )
                        splice_succeeded = (
                            "splice" in aice_subs
                            and not genuine_aice_err
                            and bool(SPLICE_OK_RE.search(combined_err))
                        )
                        has_non_aice_verify, aice_after_and_verify, prefix_before_verify = (
                            _analyze_compound_non_aice_verify(non_hd, combined_err, failed)
                        )
                        is_compound_verify = (
                            not is_verify_only
                            and (
                                has_aice_verify
                                or has_non_aice_verify
                                or (
                                    splice_succeeded
                                    and (failed or bool(VERIFY_OUTPUT_RE.search(combined_err)))
                                )
                            )
                        )
                        if is_verify_only:
                            if telemetry_subs:
                                verify_cmds_total += 1
                                if has_edited and first_try_verify_ok is None:
                                    first_try_verify_ok = not failed
                            if failed:
                                if genuine_aice_err:
                                    aice_tool_failed += 1
                                    last_aice_step_failed = True
                                else:
                                    verify_cmds_failed += 1
                                    shell_cmd_failed += 1
                                passed_v = min(len(telemetry_subs), len(AICE_VERIFY_PASS_RE.findall(out_txt)))
                                if passed_v > 0:
                                    if is_hook_routed_cmd:
                                        stream_hook_routed_ops += passed_v
                                    else:
                                        stream_direct_ops += passed_v
                            else:
                                if telemetry_subs:
                                    if is_hook_routed_cmd:
                                        stream_hook_routed_ops += len(telemetry_subs)
                                    else:
                                        stream_direct_ops += len(telemetry_subs)
                        else:
                            splice_errored = genuine_aice_err and bool(AICE_SPLICE_ERR_RE.search(combined_err))
                            is_dry_run_cli_splice = (
                                "splice" in aice_subs
                                and "splice" not in telemetry_subs
                                and _segment_has_dry_run_flag(non_hd)
                            )
                            partial_splice_hits = (
                                len(SPLICE_PARTIAL_RE.findall(combined_err)) if "splice" in telemetry_subs else 0
                            )
                            splice_partial = partial_splice_hits > 0
                            if "splice" in aice_subs:
                                aice_splice_calls += 1
                                if splice_errored or splice_partial or (failed and not is_compound_verify):
                                    aice_splice_failed += 1
                                    if is_dry_run_cli_splice and not CLI_PARSE_ERR_RE.search(combined_err):
                                        aice_dry_run_failed += 1
                                    if splice_partial:
                                        has_edited = True
                                elif (
                                    not is_dry_run_cli_splice
                                    and not (failed and aice_after_and_verify)
                                    and (not failed or (is_compound_verify and not genuine_aice_err))
                                ):
                                    has_edited = True
                            elif (failed or genuine_aice_err) and any(sub in ("read", "search", "find") for sub in aice_subs):
                                if genuine_aice_err or not is_compound_verify:
                                    aice_read_failed += 1
                            verify_ran = is_compound_verify and (
                                not (failed and genuine_aice_err)
                                or bool(VERIFY_OUTPUT_RE.search(combined_err))
                            )
                            if verify_ran:
                                verify_cmds_total += 1
                                if has_edited and first_try_verify_ok is None:
                                    first_try_verify_ok = not failed
                            has_or_fallback = "||" in non_hd
                            if genuine_aice_err or splice_partial:
                                aice_tool_failed += 1
                                last_aice_step_failed = True
                            elif failed:
                                if is_compound_verify:
                                    verify_cmds_failed += 1
                                    shell_cmd_failed += 1
                                else:
                                    aice_tool_failed += 1
                                    last_aice_step_failed = True

                            if not genuine_aice_err and not splice_partial and (not failed or is_compound_verify):
                                if failed and aice_after_and_verify:
                                    pre_subs = _extract_aice_telemetry_subcommands(prefix_before_verify)
                                    non_verify_ok = sum(1 for s in pre_subs if s != "verify")
                                else:
                                    non_verify_ok = sum(1 for s in telemetry_subs if s != "verify")
                            elif splice_partial:
                                # Partial commit (`PARTIAL K/N written`, K > 0, exit 1) meters written files into gains.jsonl.
                                non_verify_subs = [s for s in telemetry_subs if s != "verify"]
                                splice_sub_count = sum(1 for s in non_verify_subs if s == "splice")
                                metered_splices = min(
                                    splice_sub_count,
                                    partial_splice_hits + len(SPLICE_OK_RE.findall(combined_err)),
                                )
                                first_splice_idx = next(
                                    (idx for idx, s in enumerate(non_verify_subs) if s == "splice"),
                                    0,
                                )
                                preceding_reads = sum(
                                    1 for s in non_verify_subs[:first_splice_idx] if s != "splice"
                                )
                                non_verify_ok = min(len(non_verify_subs), preceding_reads + metered_splices)
                            elif (
                                genuine_aice_err
                                and not failed
                                and not splice_errored
                                and has_or_fallback
                            ):
                                non_verify_candidates = [s for s in telemetry_subs if s != "verify"]
                                if re.search(r"error:\s*(?:unknown option|missing value)", combined_err):
                                    non_verify_ok = max(0, len(non_verify_candidates) - 1)
                                else:
                                    non_verify_ok = len(non_verify_candidates)
                            else:
                                # Even when a splice in a compound command fails with a genuine AICE error
                                # (e.g. splice #1 succeeded `OK 6/6 (-68t)` then splice #2 failed `:delete`,
                                # or a failed splice is chained with `aice search` on the next line),
                                # any committed splice and any executed non-splice AICE op already emitted `gains.jsonl`.
                                non_verify_subs = [s for s in telemetry_subs if s != "verify"]
                                splice_sub_count = sum(1 for s in non_verify_subs if s == "splice")
                                committed_splices = (
                                    min(splice_sub_count, len(SPLICE_OK_RE.findall(combined_err)))
                                    if splice_sub_count > 0
                                    else 0
                                )
                                if splice_errored:
                                    if not failed:
                                        non_splice_ok = sum(1 for s in non_verify_subs if s != "splice")
                                    else:
                                        first_splice_idx = next(
                                            (idx for idx, s in enumerate(non_verify_subs) if s == "splice"),
                                            0,
                                        )
                                        non_splice_ok = sum(
                                            1 for s in non_verify_subs[:first_splice_idx] if s != "splice"
                                        )
                                else:
                                    non_splice_ok = 0
                                non_verify_ok = committed_splices + non_splice_ok
                            verify_total = sum(1 for s in telemetry_subs if s == "verify")
                            verify_ok = 0
                            if verify_total > 0:
                                if not failed and (
                                    not genuine_aice_err
                                    or bool(
                                        AICE_VERIFY_PASS_RE.search(out_txt)
                                        or AICE_VERIFY_RAW_PASS_RE.search(out_txt)
                                    )
                                ):
                                    verify_ok = verify_total
                                else:
                                    verify_ok = min(verify_total, len(AICE_VERIFY_PASS_RE.findall(out_txt)))
                            ok_subs = non_verify_ok + verify_ok
                            if ok_subs > 0:
                                if is_hook_routed_cmd:
                                    stream_hook_routed_ops += ok_subs
                                else:
                                    stream_direct_ops += ok_subs
                    else:
                        is_rtk_call = bool(RTK_CLI_RE.search(cmd))
                        if not is_rtk_call and arm in ("gemini_rtk", "gemini_rtk_hook"):
                            if _consume_audit_rtk_rewrite(audit_rtk_cmds, cmd):
                                is_rtk_call = True
                            elif RTK_HOOK_NOTICE_RE.search(out_txt[:400]):
                                is_rtk_call = True
                        if is_rtk_call:
                            rtk_shell_calls += 1
                        else:
                            native_shell_calls += 1
                        if failed:
                            shell_cmd_failed += 1
                            if "denied by pre-tool hook" in err_txt.lower():
                                # A single hook-blocked shell script may contain multiple `cat`/`tee`/etc. segments
                                # that `aice analyze` counts individually from the transcript even though 0 executed.
                                blocked_hits = len(
                                    re.findall(
                                        r"(?:^|[;&|\n]\s*)(?:cat|head|tail|nl|awk|sed|grep|rg|find|tee)(?:\s|$)",
                                        _strip_heredocs(cmd),
                                    )
                                )
                                if blocked_hits > 1:
                                    hook_blocked_extra_bypasses += blocked_hits - 1
                        if not hook_denied_cmd and (fallback_ext_targets or has_shell_passthrough_fallback):
                            has_ext_match = any(t in cmd for t in fallback_ext_targets)
                            is_passthrough_heredoc = has_shell_passthrough_fallback and bool(HEREDOC_OPEN_RE.search(cmd))
                            if has_ext_match or is_passthrough_heredoc:
                                ext_hits = _count_external_fallback_segments(cmd, routing_ws_root)
                                if ext_hits > 0:
                                    if has_ext_match:
                                        external_fallback_extra_bypasses += ext_hits
                                    elif ext_hits > 1:
                                        external_fallback_extra_bypasses += ext_hits - 1
                        if VERIFY_CMD_RE.search(cmd):
                            verify_cmds_total += 1
                            if failed:
                                verify_cmds_failed += 1
                            if has_edited and first_try_verify_ok is None:
                                first_try_verify_ok = not failed
                elif tname in NATIVE_FILE_TOOLS:
                    p_arg = str(params.get("Path") or params.get("AbsolutePath") or params.get("path") or "").strip('"')
                    if "/mcp/" in p_arg and (p_arg.endswith(".json") or p_arg.endswith("instructions.md")):
                        mcp_schema_reads += 1
                    elif _consume_fallback_event(fallback_queue, tname) is not None:
                        fallback_file_calls += 1
                    elif failed and _consume_blocked_tool(hook_blocked_queue, tname):
                        # Blocked pre-execution by native aice agents hook (`hook_blocked`): not an executed native bypass.
                        pass
                    else:
                        native_file_calls += 1
                        if tname in NATIVE_EDIT_TOOLS and not failed:
                            has_edited = True
                    if failed:
                        native_tool_failed += 1

        elif kind == "result":
            res = ev.get("result", {}) or {}
            if res.get("conversation_id"):
                conversation_id = str(res["conversation_id"])
            if str(res.get("status", "")).upper() == "SUCCESS":
                status = "OK"
            if isinstance(res.get("usage"), dict):
                result_usage = res["usage"]

    # Prefer final authoritative result.usage if present; fall back to step sums
    if result_usage:
        uncached_in = int(result_usage.get("input_tokens", sum_in) or 0)
        cache_read = int(result_usage.get("cache_read_tokens", sum_cache) or 0)
        output_tok = int(result_usage.get("output_tokens", sum_out) or 0)
        thinking_tok = int(result_usage.get("thinking_tokens", sum_think) or 0)
        total_tok = int(result_usage.get("total_tokens", sum_total) or 0)
    else:
        uncached_in, cache_read, output_tok, thinking_tok, total_tok = (
            sum_in, sum_cache, sum_out, sum_think, sum_total
        )

    # Check isolation violations & distinguish hook-blocked attempts from executed bypasses.
    hook_blocked_calls = sum(
        1 for rec in audit_records
        if rec.get("decision") == "deny" and rec.get("routing") == "hook_blocked"
    )
    shell_file_bypasses = sum(
        1 for rec in audit_records
        if rec.get("is_shell_file_bypass") is True
        and rec.get("routing") not in ("hook_blocked", "isolation_deny")
    )
    isolation_violations = sum(1 for rec in audit_records if rec.get("decision") == "deny")
    if arm in ("gemini_native", "gemini_native_coached") and (aice_mcp_calls > 0 or aice_cli_calls > 0 or rtk_shell_calls > 0):
        isolation_violations += 1
    elif arm in ("gemini_rtk", "gemini_rtk_hook") and (aice_mcp_calls > 0 or aice_cli_calls > 0):
        isolation_violations += 1
    elif arm == "gemini_aice_mcp" and (aice_cli_calls > 0 or rtk_shell_calls > 0 or native_file_calls > 0 or shell_file_bypasses > 0):
        isolation_violations += 1
    elif arm == "gemini_aice_cli" and (aice_mcp_calls > 0 or rtk_shell_calls > 0 or native_file_calls > 0 or shell_file_bypasses > 0):
        isolation_violations += 1
    elif arm == "gemini_aice_both" and (rtk_shell_calls > 0 or native_file_calls > 0 or shell_file_bypasses > 0):
        isolation_violations += 1

    total_aice = aice_mcp_calls + aice_cli_calls
    mcp_share = round((aice_mcp_calls / total_aice) * 100.0, 1) if total_aice > 0 else 0.0
    cli_share = round((aice_cli_calls / total_aice) * 100.0, 1) if total_aice > 0 else 0.0

    # Compute routingStats matching crates/aice-telemetry/src/routing.rs
    _EXPECTED_BYPASS_REASONS = frozenset({
        "disabled_project",
        "multimodal_or_binary",
        "external_path",
        "exempt_aice_file",
        "shell_read_passthrough",
        "no_target",
        "binary_file",
        "unsupported_extension",
        "non_file_command",
    })
    r_direct = sum(1 for r in routing_records if r.get("routing") == "direct")
    r_hook_routed = sum(1 for r in routing_records if r.get("routing") == "hook_routed")
    r_hook_blocked = sum(1 for r in routing_records if r.get("routing") == "hook_blocked")
    actionable_fallback_ops = 0
    expected_bypass_ops = 0
    fallback_reasons: dict[str, int] = {}
    actionable_fallback_reasons: dict[str, int] = {}
    expected_bypass_reasons: dict[str, int] = {}
    for r in routing_records:
        if r.get("routing") == "fallback":
            rk = str(r.get("reason") or "unknown").strip() or "unknown"
            fallback_reasons[rk] = fallback_reasons.get(rk, 0) + 1
            if rk.lower() in _EXPECTED_BYPASS_REASONS:
                expected_bypass_ops += 1
                expected_bypass_reasons[rk] = expected_bypass_reasons.get(rk, 0) + 1
            else:
                actionable_fallback_ops += 1
                actionable_fallback_reasons[rk] = actionable_fallback_reasons.get(rk, 0) + 1
    if not routing_records and audit_records:
        r_hook_routed = max(r_hook_routed, sum(1 for r in audit_records if r.get("hook_routed") is True))
        r_hook_blocked = max(r_hook_blocked, sum(1 for r in audit_records if r.get("routing") == "hook_blocked"))
        for r in audit_records:
            if r.get("routing") == "fallback":
                rk = str(r.get("fallback_reason") or "unknown").strip() or "unknown"
                fallback_reasons[rk] = fallback_reasons.get(rk, 0) + 1
                if rk.lower() in _EXPECTED_BYPASS_REASONS:
                    expected_bypass_ops += 1
                    expected_bypass_reasons[rk] = expected_bypass_reasons.get(rk, 0) + 1
                else:
                    actionable_fallback_ops += 1
                    actionable_fallback_reasons[rk] = actionable_fallback_reasons.get(rk, 0) + 1

    direct_ops = max(stream_direct_ops, r_direct)
    hook_routed_ops = max(stream_hook_routed_ops, r_hook_routed)
    hook_blocked_ops = max(r_hook_blocked, hook_blocked_calls)
    fallback_ops = actionable_fallback_ops
    total_fallback_ops = actionable_fallback_ops + expected_bypass_ops
    routing_total = direct_ops + hook_routed_ops + hook_blocked_ops + fallback_ops
    non_voluntary = hook_routed_ops + hook_blocked_ops
    routing_stats = {
        "directOps": direct_ops,
        "hookRoutedOps": hook_routed_ops,
        "hookBlockedOps": hook_blocked_ops,
        "fallbackOps": fallback_ops,
        "actionableFallbackOps": actionable_fallback_ops,
        "expectedBypassOps": expected_bypass_ops,
        "totalFallbackOps": total_fallback_ops,
        "directPct": _calc_pct_rust_parity(direct_ops, routing_total),
        "nonVoluntaryPct": _calc_pct_rust_parity(non_voluntary, routing_total),
        "fallbackPct": _calc_pct_rust_parity(fallback_ops, routing_total),
        "fallbackReasons": dict(sorted(fallback_reasons.items())),
        "actionableFallbackReasons": dict(sorted(actionable_fallback_reasons.items())),
        "expectedBypassReasons": dict(sorted(expected_bypass_reasons.items())),
    }

    return {
        "runner_status": status,
        "conversation_id": conversation_id,
        "turns_and_tools": {
            "llm_turns": llm_turns,
            "tool_calls_total": tool_calls_total,
            "tool_calls_failed": tool_calls_failed,
            "aice_tool_failed": aice_tool_failed,
            "aice_dry_run_failed": aice_dry_run_failed,
            "host_tool_call_errors": host_tool_call_errors,
            "aice_splice_calls": aice_splice_calls,
            "aice_splice_failed": aice_splice_failed,
            "aice_read_failed": aice_read_failed,
            "aice_mcp_spills": aice_mcp_spills,
            "aice_mcp_output_txt_spills": aice_mcp_output_txt_spills,
            "aice_cli_spills": aice_cli_spills,
            "aice_cli_output_txt_spills": aice_cli_output_txt_spills,
            "native_tool_failed": native_tool_failed,
            "shell_cmd_failed": shell_cmd_failed,
            "retry_turns": retry_turns,
            "aice_retry_turns": aice_retry_turns,
            "hook_blocked_calls": hook_blocked_calls,
            "shell_file_bypasses": shell_file_bypasses,
            "isolation_violations": isolation_violations,
            "by_tool": dict(sorted(by_tool.items())),
        },
        "surface_usage": {
            "aice_mcp_calls": aice_mcp_calls,
            "aice_mcp_by_tool": dict(sorted(aice_mcp_by_tool.items())),
            "aice_cli_calls": aice_cli_calls,
            "aice_cli_by_subcommand": dict(sorted(aice_cli_by_subcommand.items())),
            "rtk_shell_calls": rtk_shell_calls,
            "mcp_schema_reads": mcp_schema_reads,
            "native_file_calls": native_file_calls,
            "fallback_file_calls": fallback_file_calls,
            "native_shell_calls": native_shell_calls,
            "hook_blocked_calls": hook_blocked_calls,
            "shell_file_bypasses": shell_file_bypasses,
            "inferred_truncated_verifies": inferred_truncated_verifies,
            "hook_blocked_extra_bypasses": hook_blocked_extra_bypasses,
            "external_fallback_extra_bypasses": external_fallback_extra_bypasses,
            "hook_denied_aice_calls": hook_denied_aice_calls,
            "aice_mcp_share_pct": mcp_share,
            "aice_cli_share_pct": cli_share,
        },
        "routingStats": routing_stats,
        "provider_usage": {
            "uncached_input_tokens": uncached_in,
            "cache_read_tokens": cache_read,
            "output_tokens": output_tok,
            "thinking_tokens": thinking_tok,
            "total_tokens": total_tok,
            "billable_quota_Q": compute_billable_quota(uncached_in, cache_read, output_tok),
            "rule_card_bpe_cl100k": rule_bpe,
            "mcp_schema_bpe_cl100k": schema_bpe,
        },
        "quality_trace": {
            "first_try_verify_ok": first_try_verify_ok,
            "verify_cmds_total": verify_cmds_total,
            "verify_cmds_failed": verify_cmds_failed,
            "syntax_firewall_blocks": syntax_firewall_blocks,
        },
    }


def run_gemini_session(
    workspace: Path,
    prompt_text: str,
    arm_prov: ArmProvisionResult,
    aice_bin: Path,
    timeout_seconds: int,
    stream_dump_path: Path,
    model: str = PINNED_MODEL,
) -> tuple[dict, float, bool]:
    env = dict(os.environ)
    env["PATH"] = f"{aice_bin.parent}:{env.get('PATH', '')}"
    telemetry_dir = arm_prov.telemetry_dir or arm_prov.telemetry_path.parent
    routing_path = arm_prov.routing_telemetry_path or (telemetry_dir / "routing.jsonl")
    env["AICE_TELEMETRY_DIR"] = str(telemetry_dir)
    env["AICE_TELEMETRY_PATH"] = str(arm_prov.telemetry_path)
    env["AICE_ROUTING_TELEMETRY_PATH"] = str(routing_path)
    env["AICE_TELEMETRY_ERRORS_PATH"] = str(telemetry_dir / "errors.jsonl")
    if arm_prov.isolated_home is not None:
        env["AICE_AGENT_HOME"] = str(arm_prov.isolated_home)
    if arm_prov.aice_hook_bin is not None:
        env["AICE_HOOK_BIN"] = str(arm_prov.aice_hook_bin)
    elif arm_prov.isolated_home is not None:
        env["AICE_HOOK_BIN"] = str(aice_bin)
    if arm_prov.pre_tool_use_script is not None:
        env["AICE_PRE_TOOL_USE_SCRIPT"] = str(arm_prov.pre_tool_use_script)
    env["AICE_BENCH_ARM"] = arm_prov.arm
    env["AICE_BENCH_AUDIT_LOG"] = str(arm_prov.audit_log_path)

    cmd = [
        "agy",
        "--print",
        prompt_text,
        "--model",
        model,
        "--output-format",
        "stream-json",
        "--disable-slash-commands",
        "--dangerously-skip-permissions",
    ]

    t0 = time.monotonic()
    timed_out = False
    stdout_text = ""
    stderr_text = ""
    try:
        proc = subprocess.run(
            cmd,
            cwd=workspace,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout_seconds,
        )
        stdout_text = proc.stdout
        stderr_text = proc.stderr
    except subprocess.TimeoutExpired as exc:
        timed_out = True
        stdout_text = (exc.stdout or "") if isinstance(exc.stdout, str) else (exc.stdout or b"").decode("utf-8", "replace")
        stderr_text = (exc.stderr or "") if isinstance(exc.stderr, str) else (exc.stderr or b"").decode("utf-8", "replace")
    wall_ms = round((time.monotonic() - t0) * 1000.0, 2)

    stream_dump_path.write_text(stdout_text, encoding="utf-8")
    if stderr_text.strip():
        stream_dump_path.with_suffix(".stderr.txt").write_text(stderr_text, encoding="utf-8")

    stream_lines = stdout_text.splitlines()
    conv_id = ""
    for ln in stream_lines:
        s = ln.strip()
        if not s.startswith("{") or "conversation_id" not in s:
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        cid = ev.get("conversation_id") or (ev.get("result") or {}).get("conversation_id") or (ev.get("step_update") or {}).get("conversation_id")
        if cid:
            conv_id = str(cid)
            break

    parsed = parse_stream_and_audit(
        stream_lines,
        arm_prov.arm,
        arm_prov.audit_log_path,
        arm_prov.rule_card_bpe_cl100k,
        arm_prov.mcp_schema_bpe_cl100k,
        routing_log_path=routing_path,
        transcript_jsonl_path=find_real_agy_transcript(conv_id),
    )
    if timed_out:
        parsed["runner_status"] = "TIMEOUT"
    return parsed, wall_ms, timed_out
