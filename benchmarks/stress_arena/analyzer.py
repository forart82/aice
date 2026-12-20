#!/usr/bin/env python3
"""Post-session and cross-arena bottleneck, parity, latency, and bug-reproducer analyzer.

Reuses verbatim contracts from `benchmarks/runner/*` (`verify_post_hoc_parity`,
`_analyze_stream`, `compute_billable_quota`) with zero duplication and zero writes
to `~/.aice/telemetry/`.
"""
from __future__ import annotations

import argparse
import json
import math
import os
import re
import statistics
import subprocess
import sys
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from benchmarks.runner.config import compute_billable_quota, resolve_aice_bin  # noqa: E402
from benchmarks.runner.parity import verify_post_hoc_parity  # noqa: E402
from benchmarks.runner.triage import _analyze_stream  # noqa: E402

ERROR_CATEGORIES: tuple[str, ...] = (
    "syntax_firewall",
    "hunk_mismatch",
    "hunk_ambiguous",
    "malformed_hunk",
    "symbol_not_found",
    "plaintext_fallback",
    "hook_blocked",
    "parse_error",
    "other",
)

_CANONICAL_CATEGORY_SET = frozenset(ERROR_CATEGORIES)

_CATEGORY_SEVERITY: dict[str, int] = {
    "syntax_firewall": 100,
    "hunk_mismatch": 90,
    "hunk_ambiguous": 85,
    "malformed_hunk": 80,
    "symbol_not_found": 75,
    "parse_error": 70,
    "hook_blocked": 60,
    "plaintext_fallback": 55,
    "output_spill": 50,
    "other": 40,
}

_COMPOUND_EXTENSIONS: tuple[str, ...] = (
    ".blade.php",
    ".html.twig",
    ".d.ts",
)

_KNOWN_AICE_SUBCOMMANDS = frozenset({
    "read",
    "splice",
    "verify",
    "find",
    "doctor",
    "gain",
    "analyze",
    "enable",
    "disable",
    "init",
    "status",
    "agents",
    "mcp",
})

_NON_PATH_SENTINELS = frozenset({
    "",
    "<stdin>",
    "<cli-error>",
    "<unknown>",
    "<none>",
    "stdin",
    "none",
})

_FILE_PATH_RE = re.compile(
    r"(?:^|[\s'\"(\[])([A-Za-z0-9_./-]+\.(?:blade\.php|html\.twig|d\.ts|[A-Za-z0-9_]{1,12}))(?::[^\s'\"\\)\],]*)?",
)
_LINE_HINT_RES: tuple[re.Pattern[str], ...] = (
    re.compile(r"\bdisk\s+L(\d+)\b", re.IGNORECASE),
    re.compile(r":(\d+):\d+\b"),
    re.compile(r":L?(\d+)(?:-L?\d+)?\b"),
    re.compile(r"\bline\s+(\d+)\b", re.IGNORECASE),
    re.compile(r"\bL(\d+)\b"),
)
_SYMBOL_NOT_FOUND_RE = re.compile(
    r"\b(?:symbol|pattern|member|declaration)\s+['\"`]([^'\"`]+)['\"`]\s+not\s+found",
    re.IGNORECASE,
)
_SEARCH_LINE_RE = re.compile(r"^\s*search:\s*(.+)$", re.MULTILINE)
_GENERIC_ERR_PREFIX_RE = re.compile(
    r"^(?:❌\s*)?error\s+(?:splicing|reading|verifying|finding|writing|running)\b",
    re.IGNORECASE,
)
_INLINE_WRAPPER_PREFIX_RE = re.compile(
    r"^(?:❌\s*)?error\s+(?:splicing|reading|verifying|finding|writing|running)\s+[^:\n]+:\s*",
    re.IGNORECASE,
)
_INLINE_CONTEXT_TAIL_RE = re.compile(
    r"\s+(?:context around\b|closest disk context\b|hunk payload around\b|first mismatch\b|file:\s|\d+│).*$",
    re.IGNORECASE,
)
_PREVIEW_LINE_RE = re.compile(r"^(?:p?\d+│|context around\b|closest disk context\b|hunk payload around\b|file:\s)", re.IGNORECASE)

_UUID_RE = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", re.IGNORECASE)
_HEX_HASH_RE = re.compile(r"\b[0-9a-f]{16,64}\b", re.IGNORECASE)
_TMP_PATH_RE = re.compile(r"(?:/private)?(?:/var)?/tmp/[^\s:'\",)}\]]+")
_ARENA_PATH_RE = re.compile(r"/home/[^\s:'\",)}\]]+/aice-stress-arena/[^\s:'\",)}\]]+")
_HOME_PATH_RE = re.compile(r"/home/[^\s:'\",)}\]]+")
_REL_FILE_RE = re.compile(
    r"\b[A-Za-z0-9_./-]+\.(?:blade\.php|html\.twig|d\.ts|[A-Za-z0-9_]{1,12})\b",
)
_HUNK_IDX_RE = re.compile(r"\bhunk\s*#\d+/\d+", re.IGNORECASE)
_AMBIG_COUNT_RE = re.compile(r"\bmatched\s+\d+\s+locations\b", re.IGNORECASE)
_QUOTED_SYMBOL_RE = re.compile(
    r"\b(symbol|pattern|member|declaration)\s+['\"`][^'\"`]+['\"`]\s+not\s+found\b",
    re.IGNORECASE,
)
_LINE_COL_RE = re.compile(r":\d+:\d+")
_LINE_ONLY_RE = re.compile(r":L?\d+(?:-L?\d+)?\b")
_WORD_LINE_NUM_RE = re.compile(r"\b(line|col|column)\s+\d+(?::\d+)?\b", re.IGNORECASE)
_DISK_LINE_RE = re.compile(r"\bL\d+(?:-L\d+)?\b")
_EPOCH_TS_RE = re.compile(r"\b\d{10,13}\b")
_WHITESPACE_RE = re.compile(r"\s+")


# ---------------------------------------------------------------------------
# 1. Latency statistics
# ---------------------------------------------------------------------------


def _percentile_r7(sorted_vals: list[float], pct: float) -> float:
    """Compute percentile using R-7 linear interpolation over sorted finite values.

    For `n` sorted values `xs` and percentile `p` in `[0, 100]`:
      `pos = (p / 100.0) * (n - 1)`
      `lo = floor(pos)`, `hi = ceil(pos)`
      `result = xs[lo] + (pos - lo) * (xs[hi] - xs[lo])`
    """
    n = len(sorted_vals)
    if n == 0:
        return 0.0
    if n == 1:
        return sorted_vals[0]
    pos = (pct / 100.0) * (n - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    if lo == hi:
        return sorted_vals[lo]
    frac = pos - lo
    return sorted_vals[lo] + frac * (sorted_vals[hi] - sorted_vals[lo])


def compute_latency_stats(latencies_ms: list[float]) -> dict[str, Any]:
    """Compute latency summary stats (`count`, `p50_ms`, `p95_ms`, `max_ms`, `mean_ms`).

    Percentiles use exact R-7 linear interpolation (`pos = (p / 100) * (n - 1)`).
    Non-finite values (`NaN`/`Inf`) and `None` entries are ignored; empty input
    returns all zeros.
    """
    cleaned: list[float] = []
    for v in latencies_ms or []:
        if v is None or isinstance(v, bool):
            continue
        try:
            fv = float(v)
        except (TypeError, ValueError):
            continue
        if math.isfinite(fv):
            cleaned.append(fv)

    if not cleaned:
        return {
            "count": 0,
            "p50_ms": 0.0,
            "p95_ms": 0.0,
            "max_ms": 0.0,
            "mean_ms": 0.0,
        }

    cleaned.sort()
    return {
        "count": len(cleaned),
        "p50_ms": round(_percentile_r7(cleaned, 50.0), 2),
        "p95_ms": round(_percentile_r7(cleaned, 95.0), 2),
        "max_ms": round(cleaned[-1], 2),
        "mean_ms": round(sum(cleaned) / len(cleaned), 2),
    }


# ---------------------------------------------------------------------------
# 2. Canonical error classification
# ---------------------------------------------------------------------------


def _is_benign_error_message(error_text: str) -> bool:
    """Mirror `crates/aice-telemetry/src/error_log.rs::is_benign_non_error_message`."""
    lower = error_text.strip().lower()
    return (
        not lower
        or lower in ("ok", "none", "benign")
        or lower.startswith("benign:")
        or lower.startswith("benign ")
        or lower.startswith("[benign]")
    )


def _extract_error_message(err: dict[str, Any]) -> str:
    for key in ("errorMessage", "error_message", "error", "message", "detail", "stderr", "output"):
        val = err.get(key)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return ""


def classify_error_record(err: dict[str, Any]) -> str:
    """Classify an `errors.jsonl` record or stream triage failure dict into canonical buckets.

    Canonical buckets:
      - `"syntax_firewall"`
      - `"hunk_mismatch"`
      - `"hunk_ambiguous"`
      - `"malformed_hunk"`
      - `"symbol_not_found"`
      - `"plaintext_fallback"`
      - `"hook_blocked"`
      - `"parse_error"`
      - `"other"`
    """
    if not isinstance(err, dict):
        return "other"

    # Fast-path explicit canonical tag in code/kind/category/reason/routing
    for key in ("category", "code", "kind", "reason", "routing"):
        raw = str(err.get(key) or "").strip().lower().replace("-", "_").replace(" ", "_")
        if raw in _CANONICAL_CATEGORY_SET and raw != "other":
            return raw

    parts: list[str] = []
    for key in (
        "errorMessage",
        "error_message",
        "error",
        "message",
        "code",
        "kind",
        "reason",
        "routing",
        "cause",
        "detail",
        "stderr",
        "output",
    ):
        val = err.get(key)
        if val is not None and str(val).strip():
            parts.append(str(val).strip())

    text = "\n".join(parts)
    lower = text.lower()
    if not lower:
        return "other"

    # 1. SyntaxFirewall rejections
    if (
        "syntaxfirewall" in lower
        or "syntax firewall" in lower
        or "syntax_firewall" in lower
        or "firewall rejected" in lower
        or "firewall_block" in lower
    ):
        return "syntax_firewall"

    # 2. Hook-blocked native tool attempts
    routing_val = str(err.get("routing") or "").strip().lower()
    decision_val = str(err.get("decision") or "").strip().lower()
    if (
        routing_val == "hook_blocked"
        or "hook_blocked" in lower
        or "hook blocked" in lower
        or "blocked by aice" in lower
        or "denied by hook" in lower
        or "native_file_tool_blocked" in lower
        or (decision_val == "deny" and "hook" in lower)
    ):
        return "hook_blocked"

    # 3. Ambiguous hunk match
    if (
        "hunk_ambiguous" in lower
        or "ambiguous hunk" in lower
        or "ambiguous match" in lower
        or re.search(r"\bmatched\s+\d+\s+locations\b", lower)
        or ("ambiguous" in lower and any(tok in lower for tok in ("hunk", "location", "match", "splice")))
    ):
        return "hunk_ambiguous"

    # 4. Malformed hunk / stream header / empty hunk
    if (
        "malformed_hunk" in lower
        or "malformed hunk" in lower
        or "empty hunk" in lower
        or "missing '===' separator" in lower
        or "missing ===" in lower
        or "missing '>>>'" in lower
        or "missing >>>" in lower
        or "unclosed hunk" in lower
        or "unterminated hunk" in lower
        or "invalid hunk" in lower
        or "malformed splice" in lower
        or ("malformed" in lower and any(tok in lower for tok in ("hunk", "header", "splice", "fence")))
    ):
        return "malformed_hunk"

    # 5. Hunk search mismatch
    if (
        "hunk_mismatch" in lower
        or "hunk mismatch" in lower
        or "hunk search block did not match" in lower
        or "search block did not match" in lower
        or "did not match target scope" in lower
        or "hunk not found" in lower
        or "search block not found" in lower
        or "first mismatch (disk" in lower
        or "could not find hunk" in lower
        or "failed to match hunk" in lower
        or ("mismatch" in lower and any(tok in lower for tok in ("hunk", "search", "scope", "splice")))
        or ("no match" in lower and any(tok in lower for tok in ("hunk", "search", "splice")))
    ):
        return "hunk_mismatch"

    # 6. Symbol / pattern selector not found
    if (
        "symbol_not_found" in lower
        or "symbol not found" in lower
        or _SYMBOL_NOT_FOUND_RE.search(text)
        or ("not found" in lower and any(tok in lower for tok in ("symbol", "selector", "declaration", "function", "method", "class")))
    ):
        return "symbol_not_found"

    # 7. PlainText / unsupported extension fallback
    if (
        "plaintext_fallback" in lower
        or "plaintext fallback" in lower
        or "plain text fallback" in lower
        or "plain_text" in lower
        or "plaintext" in lower
        or "unsupported_extension" in lower
        or "unsupported_language" in lower
        or "unsupported file extension" in lower
        or "unsupported extension" in lower
        or "unsupported language" in lower
        or "unsupported target" in lower
    ):
        return "plaintext_fallback"

    # 8. Generic parse / syntax errors (non-SyntaxFirewall)
    if (
        "parse_error" in lower
        or "parse error" in lower
        or "failed to parse" in lower
        or "cannot parse" in lower
        or "unable to parse" in lower
        or "invalid json" in lower
        or "invalid yaml" in lower
        or "invalid toml" in lower
        or "malformed json" in lower
        or "malformed yaml" in lower
        or "unexpected token" in lower
        or "unexpected eof" in lower
        or "syntax error" in lower
        or "unterminated string" in lower
        or "unclosed delimiter" in lower
        or "tree-sitter" in lower
    ):
        return "parse_error"

    return "other"


# ---------------------------------------------------------------------------
# 3. Repair-turn attribution
# ---------------------------------------------------------------------------


def _turn_aice_error_signals(turn: dict[str, Any] | None) -> list[str]:
    """Return list of active AICE-failure signal names on a single turn record."""
    if not isinstance(turn, dict):
        return []
    parsed = turn.get("parsed_stream") or {}
    tt = parsed.get("turns_and_tools") or {}
    qt = parsed.get("quality_trace") or {}

    def _get_int(field: str, *containers: dict[str, Any]) -> int:
        for c in containers:
            if isinstance(c, dict) and field in c and c[field] is not None:
                try:
                    return int(c[field])
                except (TypeError, ValueError):
                    pass
        return 0

    signals: list[str] = []
    if _get_int("aice_splice_failed", tt, parsed, turn) > 0:
        signals.append("aice_splice_failed")
    if _get_int("aice_read_failed", tt, parsed, turn) > 0:
        signals.append("aice_read_failed")
    if _get_int("aice_tool_failed", tt, parsed, turn) > 0:
        signals.append("aice_tool_failed")
    if _get_int("syntax_firewall_blocks", qt, tt, parsed, turn) > 0:
        signals.append("syntax_firewall_blocks")
    return signals


def attribute_repair_turns(turns: list[dict[str, Any]]) -> dict[str, Any]:
    """Identify repair turns across Phase 1 & Phase 2 and attribute AICE-caused repairs.

    A repair turn is any turn after the initial turn of Phase 1 (after turn 1 of phase 1)
    or any turn after the first turn of Phase 2. A repair turn is attributed as
    `aice_caused` if its immediately preceding turn (in the same phase) OR the turn
    itself recorded `aice_splice_failed > 0`, `aice_read_failed > 0`,
    `aice_tool_failed > 0`, or `syntax_firewall_blocks > 0`.
    """
    turn_list = [t for t in (turns or []) if isinstance(t, dict)]
    total_turns = len(turn_list)
    phase1_turns = 0
    phase2_turns = 0
    total_repair_turns = 0
    phase1_repair_turns = 0
    phase2_repair_turns = 0
    aice_caused_repair_turns = 0
    repair_turn_details: list[dict[str, Any]] = []

    seen_in_phase: dict[int, int] = defaultdict(int)
    prev_turn_by_phase: dict[int, dict[str, Any]] = {}

    for idx, turn in enumerate(turn_list):
        phase = int(turn.get("phase", 1) or 1)
        turn_index = int(turn.get("turn_index", idx + 1) or (idx + 1))

        if phase == 1:
            phase1_turns += 1
        elif phase == 2:
            phase2_turns += 1

        is_repair = seen_in_phase[phase] >= 1
        if is_repair:
            total_repair_turns += 1
            if phase == 1:
                phase1_repair_turns += 1
            elif phase == 2:
                phase2_repair_turns += 1

            prev_turn = prev_turn_by_phase.get(phase)
            prev_signals = _turn_aice_error_signals(prev_turn)
            curr_signals = _turn_aice_error_signals(turn)
            combined_signals = sorted(set(prev_signals) | set(curr_signals))
            if combined_signals:
                aice_caused_repair_turns += 1
                attribution = "aice_caused"
            else:
                attribution = "logic_or_build"

            repair_turn_details.append({
                "turn_index": turn_index,
                "phase": phase,
                "attribution": attribution,
                "prev_turn_signals": prev_signals,
                "current_turn_signals": curr_signals,
                "trigger_signals": combined_signals,
            })

        seen_in_phase[phase] += 1
        prev_turn_by_phase[phase] = turn

    logic_or_build_repair_turns = total_repair_turns - aice_caused_repair_turns
    return {
        "total_turns": total_turns,
        "phase1_turns": phase1_turns,
        "phase2_turns": phase2_turns,
        "total_repair_turns": total_repair_turns,
        "phase1_repair_turns": phase1_repair_turns,
        "phase2_repair_turns": phase2_repair_turns,
        "aice_caused_repair_turns": aice_caused_repair_turns,
        "logic_or_build_repair_turns": logic_or_build_repair_turns,
        "repair_turn_details": repair_turn_details,
    }


# ---------------------------------------------------------------------------
# 4. Bug-candidate extraction & normalization
# ---------------------------------------------------------------------------


def _clean_target_path(raw: str) -> str:
    s = (raw or "").strip().strip("'\"`")
    if not s or s.lower() in _NON_PATH_SENTINELS:
        return ""
    # Strip trailing :symbol or :L1-L2 selector while preserving Windows drive letters if any
    if ":" in s:
        head, tail = s.split(":", 1)
        if head and "." in Path(head).name:
            s = head
        elif len(head) == 1 and ":" in tail:
            sub_head, _ = tail.split(":", 1)
            s = f"{head}:{sub_head}"
    return s.strip()


def _extract_file_path_from_text(text: str) -> str:
    if not text:
        return ""
    m = _FILE_PATH_RE.search(text)
    if not m:
        return ""
    cand = m.group(1).strip()
    if cand.lower() in _NON_PATH_SENTINELS:
        return ""
    return cand


def _extract_extension(file_path: str, fallback_text: str = "") -> str:
    cleaned = _clean_target_path(file_path)
    if not cleaned and fallback_text:
        cleaned = _extract_file_path_from_text(fallback_text)
    if not cleaned:
        return "unknown"
    lower = cleaned.lower()
    for comp in _COMPOUND_EXTENSIONS:
        if lower.endswith(comp):
            return comp
    suffix = Path(lower).suffix
    return suffix if suffix else "unknown"


def _extract_line_hint(text: str) -> int | None:
    for rx in _LINE_HINT_RES:
        m = rx.search(text or "")
        if m:
            try:
                ln = int(m.group(1))
                if ln > 0:
                    return ln
            except ValueError:
                pass
    return None


def _read_source_snippet(
    program_dir: Path | None,
    file_path: str,
    line_hint: int | None = None,
    max_lines: int = 16,
    max_chars: int = 800,
) -> str:
    if program_dir is None or not file_path:
        return ""
    cleaned = _clean_target_path(file_path)
    if not cleaned:
        return ""
    try:
        base_dir = Path(program_dir).resolve()
        if not base_dir.is_dir():
            return ""
        raw_p = Path(cleaned)
        cand = raw_p.resolve() if raw_p.is_absolute() else (base_dir / raw_p).resolve()
        # Confine snippet reads strictly inside program_dir
        try:
            cand.relative_to(base_dir)
        except ValueError:
            # Also try matching by basename / suffix inside program_dir if path carried another prefix
            if not raw_p.is_absolute():
                return ""
            rel_cand = (base_dir / raw_p.name).resolve()
            try:
                rel_cand.relative_to(base_dir)
            except ValueError:
                return ""
            cand = rel_cand
        if not cand.is_file() or cand.stat().st_size > 2 * 1024 * 1024:
            return ""
        lines = cand.read_text(encoding="utf-8", errors="replace").splitlines()
        if not lines:
            return ""
        if line_hint is not None and 1 <= line_hint <= len(lines):
            start = max(0, line_hint - 6)
            end = min(len(lines), start + max_lines)
        else:
            start = 0
            end = min(len(lines), max_lines)
        rendered = "\n".join(f"{i + 1}│ {lines[i]}" for i in range(start, end))
        if len(rendered) > max_chars:
            rendered = rendered[:max_chars].rstrip() + "\n..."
        return rendered
    except Exception:
        return ""


def normalize_error_signature(text: str) -> str:
    """Normalize an error string into a stable deduplication signature.

    Strips temp/home/arena paths, line & column numbers, hunk indices, UUIDs,
    hex hashes, and quoted symbol names so repeated occurrences of the same
    underlying AICE bug collapse into one candidate entry (across both multiline
    `errors.jsonl` records and single-line flattened `_analyze_stream` snippets).
    """
    if not text:
        return "empty_error"

    lines = [ln.strip() for ln in text.replace("\r\n", "\n").splitlines() if ln.strip()]
    chosen = ""
    # Prefer the first explicit ERR line (skips generic '❌ Error splicing foo.rs:' header)
    for ln in lines:
        if ln.startswith("ERR ") or ln.startswith("Error:"):
            chosen = ln
            break
    if not chosen:
        for ln in lines:
            if _GENERIC_ERR_PREFIX_RE.match(ln):
                stripped = _INLINE_WRAPPER_PREFIX_RE.sub("", ln).strip()
                if stripped:
                    chosen = stripped
                    break
                continue
            if _PREVIEW_LINE_RE.match(ln):
                continue
            chosen = ln
            break
    if not chosen and lines:
        chosen = _INLINE_WRAPPER_PREFIX_RE.sub("", lines[0]).strip() or lines[0]

    # Strip flattened context/preview tails produced by single-line stream triage snippets
    chosen = _INLINE_CONTEXT_TAIL_RE.sub("", chosen).strip()

    sig = chosen
    sig = _TMP_PATH_RE.sub("<TMP_PATH>", sig)
    sig = _ARENA_PATH_RE.sub("<ARENA_PATH>", sig)
    sig = _HOME_PATH_RE.sub("<HOME_PATH>", sig)
    sig = _UUID_RE.sub("<UUID>", sig)
    sig = _HEX_HASH_RE.sub("<HEX>", sig)
    sig = _QUOTED_SYMBOL_RE.sub(r"\1 '<SYM>' not found", sig)
    sig = _HUNK_IDX_RE.sub("hunk #<N>/<N>", sig)
    sig = _AMBIG_COUNT_RE.sub("matched <N> locations", sig)
    sig = _WORD_LINE_NUM_RE.sub(r"\1 <N>", sig)
    sig = _LINE_COL_RE.sub(":<LINE>:<COL>", sig)
    sig = _LINE_ONLY_RE.sub(":<LINE>", sig)
    sig = _DISK_LINE_RE.sub("L<N>", sig)
    sig = _REL_FILE_RE.sub("<FILE>", sig)
    sig = _EPOCH_TS_RE.sub("<TS>", sig)
    sig = _WHITESPACE_RE.sub(" ", sig).strip().lower()
    return sig[:180] if sig else "unknown_error"


def _build_command_or_selector(
    operation: str,
    raw_file_path: str,
    error_text: str,
    rec: dict[str, Any],
) -> str:
    explicit_cmd = str(rec.get("command") or rec.get("cmd") or "").strip()
    if explicit_cmd:
        return explicit_cmd[:240]

    selector = str(rec.get("selector") or rec.get("symbol") or "").strip()
    hunk = str(rec.get("hunk") or "").strip()
    op = (operation or "aice").strip()
    target = (raw_file_path or "").strip()

    if not selector:
        sym_m = _SYMBOL_NOT_FOUND_RE.search(error_text or "")
        if sym_m:
            selector = sym_m.group(1)

    if target and selector and f":{selector}" not in target:
        target_part = f"{target}:{selector}"
    else:
        target_part = target or selector

    base = f"aice {op} {target_part}".strip() if op and not op.startswith("aice") else f"{op} {target_part}".strip()
    if hunk:
        first_hunk = hunk.replace("\n", " ").strip()[:120]
        return f"{base} | hunk: {first_hunk}"

    search_m = _SEARCH_LINE_RE.search(error_text or "")
    if search_m:
        return f"{base} | search: {search_m.group(1).strip()[:120]}"
    return base[:240]


def _load_jsonl(path: Path) -> tuple[list[dict[str, Any]], int]:
    rows: list[dict[str, Any]] = []
    malformed = 0
    if not path.is_file():
        return rows, malformed
    for raw in path.read_text(encoding="utf-8", errors="replace").splitlines():
        s = raw.strip()
        if not s:
            continue
        try:
            obj = json.loads(s)
        except Exception:
            malformed += 1
            continue
        if isinstance(obj, dict):
            rows.append(obj)
        else:
            malformed += 1
    return rows, malformed


_SOURCE_ORDER: dict[str, int] = {
    "errors.jsonl": 0,
    "combined_stream.jsonl": 1,
    "stream_spill": 2,
}


def _normalize_candidate_source(src: str) -> str:
    s = str(src or "").strip()
    if s == "errors_jsonl":
        return "errors.jsonl"
    if s == "stream_aice_failure":
        return "combined_stream.jsonl"
    return s


def _sort_candidate_sources(sources: set[str] | list[str]) -> list[str]:
    cleaned = {_normalize_candidate_source(s) for s in sources if str(s or "").strip()}
    return sorted(cleaned, key=lambda s: (_SOURCE_ORDER.get(s, 99), s))


def extract_bug_candidates(
    run_id: str,
    target_id: str,
    spec_id: str,
    arm: str,
    errors_jsonl: Path,
    triage_data: dict[str, Any],
    program_dir: Path | None = None,
) -> list[dict[str, Any]]:
    """Extract normalized, reproducer-ready AICE bug candidates for one session.

    Combines:
      - `errors.jsonl` telemetry error rows (skipping benign non-errors)
      - `triage_data.get("aice_failures", [])` from `_analyze_stream` (`combined_stream.jsonl`),
        merged with matching unmatched `errors.jsonl` entries in the same `run_id` to prevent
        cross-source double-counting
      - `triage_data.get("spills", [])` from `_analyze_stream` (`>8.8 KB` or `output.txt`)
    """
    candidates: list[dict[str, Any]] = []
    unmatched_err_by_key: dict[tuple[str, str, str], list[int]] = {}
    err_path = Path(errors_jsonl)
    prog_path = Path(program_dir) if program_dir is not None else None
    triage = triage_data if isinstance(triage_data, dict) else {}

    # 1. Raw telemetry errors.jsonl records
    err_rows, _ = _load_jsonl(err_path)
    for rec in err_rows:
        msg = _extract_error_message(rec)
        if _is_benign_error_message(msg):
            continue
        raw_fp = str(
            rec.get("filePath")
            or rec.get("file_path")
            or rec.get("path")
            or rec.get("target")
            or ""
        ).strip()
        clean_fp = _clean_target_path(raw_fp) or _extract_file_path_from_text(msg)
        file_ext = _extract_extension(clean_fp, msg)
        operation = str(rec.get("operation") or rec.get("op") or rec.get("tool") or "unknown").strip()
        surface = str(rec.get("surface") or "cli").strip()
        category = classify_error_record(rec)
        sig = normalize_error_signature(msg)
        cmd_sel = _build_command_or_selector(operation, raw_fp or clean_fp, msg, rec)
        snippet = _read_source_snippet(prog_path, clean_fp, _extract_line_hint(msg))

        cand_idx = len(candidates)
        candidates.append({
            "run_id": run_id,
            "target_id": target_id,
            "spec_id": spec_id,
            "arm": arm,
            "source": "errors.jsonl",
            "sources": ["errors.jsonl"],
            "category": category,
            "file_ext": file_ext,
            "file_path": clean_fp,
            "operation": operation,
            "surface": surface,
            "normalized_signature": sig,
            "command_or_selector": cmd_sel,
            "error": msg[:600],
            "file_snippet": snippet,
        })
        unmatched_err_by_key.setdefault((category, file_ext, sig), []).append(cand_idx)

    # 2. Stream AICE tool failures from _analyze_stream (`combined_stream.jsonl`)
    for fail in triage.get("aice_failures") or []:
        if not isinstance(fail, dict):
            continue
        msg = _extract_error_message(fail)
        if _is_benign_error_message(msg):
            continue
        tool = str(fail.get("tool") or "aice_unknown").strip()
        if tool.startswith("aice_cli_"):
            operation = tool.removeprefix("aice_cli_")
            surface = "cli"
        elif tool in ("aice_read", "aice_splice", "aice_mcp"):
            operation = tool.removeprefix("aice_")
            surface = "mcp"
        else:
            operation = tool
            surface = "cli"
        raw_fp = str(fail.get("file_path") or fail.get("path") or "").strip()
        clean_fp = _clean_target_path(raw_fp) or _extract_file_path_from_text(msg)
        file_ext = _extract_extension(clean_fp, msg)
        category = classify_error_record(fail)
        sig = normalize_error_signature(msg)
        cmd_sel = _build_command_or_selector(operation, raw_fp or clean_fp, msg, fail)
        snippet = _read_source_snippet(prog_path, clean_fp, _extract_line_hint(msg))
        trimmed_msg = msg[:600]

        key = (category, file_ext, sig)
        unmatched = unmatched_err_by_key.get(key)
        if not unmatched and file_ext == "unknown":
            # triage.py aice_failures omits file_path; match same (category, sig) in this run_id
            for (u_cat, _u_ext, u_sig), u_indices in unmatched_err_by_key.items():
                if u_cat == category and u_sig == sig and u_indices:
                    unmatched = u_indices
                    break
        if unmatched:
            # Pair with an unmatched errors.jsonl record in the same run_id rather than double-counting
            chosen_pos = 0
            for pos, cand_idx in enumerate(unmatched):
                if candidates[cand_idx]["error"].strip() == trimmed_msg.strip():
                    chosen_pos = pos
                    break
            else:
                if clean_fp:
                    for pos, cand_idx in enumerate(unmatched):
                        if candidates[cand_idx]["file_path"] == clean_fp:
                            chosen_pos = pos
                            break
            matched_idx = unmatched.pop(chosen_pos)
            existing = candidates[matched_idx]
            merged_sources = _sort_candidate_sources(
                list(existing.get("sources") or [existing.get("source") or ""]) + ["combined_stream.jsonl"]
            )
            existing["sources"] = merged_sources
            existing["source"] = "+".join(merged_sources)
            if cmd_sel and len(cmd_sel) > len(str(existing.get("command_or_selector") or "")):
                existing["command_or_selector"] = cmd_sel
            if trimmed_msg and len(trimmed_msg) > len(str(existing.get("error") or "")):
                existing["error"] = trimmed_msg
            if snippet and not existing.get("file_snippet"):
                existing["file_snippet"] = snippet
            if clean_fp and not existing.get("file_path"):
                existing["file_path"] = clean_fp
            continue

        candidates.append({
            "run_id": run_id,
            "target_id": target_id,
            "spec_id": spec_id,
            "arm": arm,
            "source": "combined_stream.jsonl",
            "sources": ["combined_stream.jsonl"],
            "category": category,
            "file_ext": file_ext,
            "file_path": clean_fp,
            "operation": operation,
            "surface": surface,
            "normalized_signature": sig,
            "command_or_selector": cmd_sel,
            "error": trimmed_msg,
            "file_snippet": snippet,
        })

    # 3. Oversized output spills (>8.8 KB or output.txt) from _analyze_stream
    for sp in triage.get("spills") or []:
        if not isinstance(sp, dict):
            continue
        tool = str(sp.get("tool") or "unknown").strip()
        turn = int(sp.get("turn", 0) or 0)
        out_bytes = int(sp.get("out_bytes", 0) or 0)
        has_out_txt = bool(sp.get("has_output_txt", False))
        surface = "mcp" if tool in ("aice_read", "aice_splice", "aice_mcp") else "cli"
        err_desc = (
            f"Tool output spill on `{tool}` (turn {turn}): {out_bytes} bytes "
            f"(has_output_txt={has_out_txt})"
        )
        candidates.append({
            "run_id": run_id,
            "target_id": target_id,
            "spec_id": spec_id,
            "arm": arm,
            "source": "stream_spill",
            "sources": ["stream_spill"],
            "category": "output_spill",
            "file_ext": "unknown",
            "file_path": "",
            "operation": tool,
            "surface": surface,
            "normalized_signature": f"output_spill:{tool.lower()}:output_txt={str(has_out_txt).lower()}",
            "command_or_selector": f"{tool} (turn {turn}, {out_bytes}B)",
            "error": err_desc,
            "file_snippet": "",
        })

    return candidates


# ---------------------------------------------------------------------------
# 5. Isolated telemetry mining & per-session analysis
# ---------------------------------------------------------------------------


def _isolated_aice_env(
    aice_bin: Path,
    telemetry_dir: Path,
    isolated_home: Path | None,
) -> dict[str, str]:
    env = dict(os.environ)
    env["PATH"] = f"{aice_bin.parent}:{env.get('PATH', '')}"
    env["AICE_TELEMETRY_DIR"] = str(telemetry_dir)
    env["AICE_TELEMETRY_PATH"] = str(telemetry_dir / "gains.jsonl")
    env["AICE_ROUTING_TELEMETRY_PATH"] = str(telemetry_dir / "routing.jsonl")
    env["AICE_TELEMETRY_ERRORS_PATH"] = str(telemetry_dir / "errors.jsonl")
    if isolated_home is not None:
        env["AICE_AGENT_HOME"] = str(isolated_home)
    return env


def _run_json_cmd(cmd: list[str], cwd: Path, env: dict[str, str]) -> tuple[int, dict[str, Any], str]:
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
        )
    except Exception as exc:
        return -1, {}, str(exc)[:300]
    data: dict[str, Any] = {}
    if proc.stdout.strip():
        try:
            parsed = json.loads(proc.stdout)
            if isinstance(parsed, dict):
                data = parsed
        except Exception:
            data = {}
    err_out = (proc.stderr or proc.stdout).strip()[:300]
    return proc.returncode, data, err_out


def _mine_errors_jsonl(errors_path: Path) -> dict[str, Any]:
    rows, malformed = _load_jsonl(errors_path)
    by_category: Counter[str] = Counter()
    by_extension: Counter[str] = Counter()
    by_operation: Counter[str] = Counter()
    by_surface: Counter[str] = Counter()
    wasted_tokens = 0
    non_benign = 0

    for rec in rows:
        msg = _extract_error_message(rec)
        if _is_benign_error_message(msg):
            continue
        non_benign += 1
        cat = classify_error_record(rec)
        raw_fp = str(rec.get("filePath") or rec.get("file_path") or rec.get("path") or "").strip()
        ext = _extract_extension(raw_fp, msg)
        op = str(rec.get("operation") or rec.get("op") or "unknown").strip() or "unknown"
        surf = str(rec.get("surface") or "cli").strip() or "cli"
        by_category[cat] += 1
        by_extension[ext] += 1
        by_operation[op] += 1
        by_surface[surf] += 1
        try:
            wasted_tokens += int(rec.get("wastedInputTokens") or rec.get("wasted_input_tokens") or 0)
        except (TypeError, ValueError):
            pass

    return {
        "total_records": len(rows),
        "non_benign_count": non_benign,
        "malformed_lines": malformed,
        "wasted_input_tokens": wasted_tokens,
        "by_category": dict(sorted(by_category.items())),
        "by_extension": dict(sorted(by_extension.items())),
        "by_operation": dict(sorted(by_operation.items())),
        "by_surface": dict(sorted(by_surface.items())),
    }


def _mine_routing_jsonl(routing_path: Path) -> dict[str, Any]:
    rows, malformed = _load_jsonl(routing_path)
    by_routing: Counter[str] = Counter()
    fallback_reasons: Counter[str] = Counter()
    by_tool: Counter[str] = Counter()
    by_surface: Counter[str] = Counter()
    fallback_by_extension: Counter[str] = Counter()

    for rec in rows:
        routing = str(rec.get("routing") or "").strip()
        if not routing:
            continue
        by_routing[routing] += 1
        tool = str(rec.get("tool") or "").strip()
        if tool:
            by_tool[tool] += 1
        surf = str(rec.get("surface") or "hook").strip()
        if surf:
            by_surface[surf] += 1
        if routing == "fallback":
            reason = str(rec.get("reason") or rec.get("fallback_reason") or "unknown").strip() or "unknown"
            fallback_reasons[reason] += 1
            ext = _extract_extension(str(rec.get("target") or ""), reason)
            fallback_by_extension[ext] += 1

    return {
        "total_records": len(rows),
        "malformed_lines": malformed,
        "by_routing": dict(sorted(by_routing.items())),
        "fallback_reasons": dict(sorted(fallback_reasons.items())),
        "fallback_by_extension": dict(sorted(fallback_by_extension.items())),
        "by_tool": dict(sorted(by_tool.items())),
        "by_surface": dict(sorted(by_surface.items())),
    }


def _int_field(rec: dict[str, Any], *keys: str) -> int:
    for k in keys:
        if k in rec and rec[k] is not None:
            try:
                return int(rec[k])
            except (TypeError, ValueError):
                pass
    return 0


def _str_field(rec: dict[str, Any], *keys: str, default: str = "") -> str:
    for k in keys:
        val = rec.get(k)
        if isinstance(val, str) and val:
            return val
    return default


def _mine_gains_jsonl(gains_path: Path) -> dict[str, Any]:
    rows, malformed = _load_jsonl(gains_path)
    native_cl100k = 0
    aice_cl100k = 0
    native_o200k = 0
    aice_o200k = 0
    non_error_ops = 0
    cli_error_rows = 0
    metered_with_native = 0
    ir_expansion_count = 0
    read_ir_expansion_count = 0
    max_expansion_pct = 0.0
    ir_expansion_samples: list[dict[str, Any]] = []

    by_extension: dict[str, dict[str, Any]] = defaultdict(
        lambda: {"ops": 0, "native_cl100k": 0, "aice_cl100k": 0, "ir_expansion_count": 0}
    )
    by_operation: dict[str, dict[str, Any]] = defaultdict(
        lambda: {"ops": 0, "native_cl100k": 0, "aice_cl100k": 0, "ir_expansion_count": 0}
    )

    for rec in rows:
        fp = _str_field(rec, "f", "filePath")
        op = _str_field(rec, "o", "operation", default="unknown")
        lang = _str_field(rec, "l", "language")
        n1 = _int_field(rec, "n1", "nativeCl100k")
        a1 = _int_field(rec, "a1", "aiceCl100k")
        n2 = _int_field(rec, "n2", "nativeO200k")
        a2 = _int_field(rec, "a2", "aiceO200k")

        native_cl100k += n1
        aice_cl100k += a1
        native_o200k += n2
        aice_o200k += a2

        is_cli_error = fp == "<cli-error>" or op == "error"
        if is_cli_error:
            cli_error_rows += 1
            continue

        non_error_ops += 1
        ext = _extract_extension(fp)
        b_ext = by_extension[ext]
        b_ext["ops"] += 1
        b_ext["native_cl100k"] += n1
        b_ext["aice_cl100k"] += a1

        b_op = by_operation[op]
        b_op["ops"] += 1
        b_op["native_cl100k"] += n1
        b_op["aice_cl100k"] += a1

        if n1 > 0:
            metered_with_native += 1
            if a1 > n1:
                ir_expansion_count += 1
                if op in ("read", "context"):
                    read_ir_expansion_count += 1
                b_ext["ir_expansion_count"] += 1
                b_op["ir_expansion_count"] += 1
                exp_pct = round(((a1 - n1) / n1) * 100.0, 2)
                if exp_pct > max_expansion_pct:
                    max_expansion_pct = exp_pct
                if len(ir_expansion_samples) < 25:
                    ir_expansion_samples.append({
                        "file": fp,
                        "ext": ext,
                        "operation": op,
                        "language": lang,
                        "native_cl100k": n1,
                        "aice_cl100k": a1,
                        "delta_tokens": a1 - n1,
                        "expansion_pct": exp_pct,
                    })

    saved_cl100k = native_cl100k - aice_cl100k
    saved_o200k = native_o200k - aice_o200k
    savings_pct = round((saved_cl100k / native_cl100k) * 100.0, 2) if native_cl100k > 0 else 0.0
    o200k_savings_pct = round((saved_o200k / native_o200k) * 100.0, 2) if native_o200k > 0 else 0.0
    ir_expansion_rate_pct = (
        round((ir_expansion_count / metered_with_native) * 100.0, 2)
        if metered_with_native > 0
        else 0.0
    )

    ext_summary: dict[str, dict[str, Any]] = {}
    for ext, st in sorted(by_extension.items()):
        n1_e = st["native_cl100k"]
        a1_e = st["aice_cl100k"]
        ext_summary[ext] = {
            **st,
            "saved_cl100k": n1_e - a1_e,
            "savings_pct": round(((n1_e - a1_e) / n1_e) * 100.0, 2) if n1_e > 0 else 0.0,
        }

    op_summary: dict[str, dict[str, Any]] = {}
    for op, st in sorted(by_operation.items()):
        n1_o = st["native_cl100k"]
        a1_o = st["aice_cl100k"]
        op_summary[op] = {
            **st,
            "saved_cl100k": n1_o - a1_o,
            "savings_pct": round(((n1_o - a1_o) / n1_o) * 100.0, 2) if n1_o > 0 else 0.0,
        }

    return {
        "total_records": len(rows),
        "non_error_ops": non_error_ops,
        "cli_error_rows": cli_error_rows,
        "malformed_lines": malformed,
        "native_cl100k": native_cl100k,
        "aice_cl100k": aice_cl100k,
        "saved_cl100k": saved_cl100k,
        "token_savings_pct": savings_pct,
        "native_o200k": native_o200k,
        "aice_o200k": aice_o200k,
        "saved_o200k": saved_o200k,
        "o200k_savings_pct": o200k_savings_pct,
        "metered_with_native": metered_with_native,
        "ir_expansion_count": ir_expansion_count,
        "read_ir_expansion_count": read_ir_expansion_count,
        "ir_expansion_rate_pct": ir_expansion_rate_pct,
        "max_expansion_pct": max_expansion_pct,
        "ir_expansion_samples": ir_expansion_samples,
        "by_extension": ext_summary,
        "by_operation": op_summary,
    }


def _classify_latency_tool(entry: dict[str, Any]) -> tuple[bool, str]:
    raw_tool = str(entry.get("tool") or "").strip()
    subcmd = str(entry.get("subcmd") or "").strip()
    low_tool = raw_tool.lower()
    low_sub = subcmd.lower()

    if low_tool.startswith("aice"):
        if low_tool in ("aice_read", "aice_splice") or (low_tool.startswith("aice_") and not low_sub):
            return True, low_tool
        if low_sub:
            if low_sub.startswith("aice"):
                return True, low_sub
            if low_tool == "aice_cli":
                return True, f"aice_cli_{low_sub}"
            if low_tool == "aice":
                return True, f"aice_{low_sub}"
            return True, low_tool if low_sub in low_tool else f"{low_tool}_{low_sub}"
        return True, low_tool

    if low_tool == "call_mcp_tool" and low_sub.startswith("aice"):
        return True, low_sub

    if low_tool == "run_command" and (low_sub in _KNOWN_AICE_SUBCOMMANDS or low_sub.startswith("aice")):
        key = low_sub if low_sub.startswith("aice") else f"aice_cli_{low_sub}"
        return True, key

    if low_sub:
        return False, f"{low_tool}:{low_sub}" if low_tool else low_sub
    return False, low_tool or "unknown"


def _compute_session_latencies(turns: list[dict[str, Any]]) -> tuple[dict[str, Any], list[float], dict[str, list[float]]]:
    aice_samples: list[float] = []
    all_samples: list[float] = []
    by_tool_samples: dict[str, list[float]] = defaultdict(list)
    aice_by_tool_samples: dict[str, list[float]] = defaultdict(list)
    slowest_aice: dict[str, Any] | None = None

    for idx, turn in enumerate(turns or []):
        if not isinstance(turn, dict):
            continue
        t_idx = int(turn.get("turn_index", idx + 1) or (idx + 1))
        phase = int(turn.get("phase", 1) or 1)
        for item in turn.get("tool_latencies") or []:
            if not isinstance(item, dict):
                continue
            dur_raw = item.get("duration_ms")
            if dur_raw is None or isinstance(dur_raw, bool):
                continue
            try:
                dur = float(dur_raw)
            except (TypeError, ValueError):
                continue
            if not math.isfinite(dur):
                continue

            is_aice, tool_key = _classify_latency_tool(item)
            all_samples.append(dur)
            by_tool_samples[tool_key].append(dur)
            if is_aice:
                aice_samples.append(dur)
                aice_by_tool_samples[tool_key].append(dur)
                if slowest_aice is None or dur > slowest_aice["duration_ms"]:
                    slowest_aice = {
                        "tool": tool_key,
                        "raw_tool": str(item.get("tool") or ""),
                        "subcmd": str(item.get("subcmd") or ""),
                        "duration_ms": round(dur, 2),
                        "failed": bool(item.get("failed", False)),
                        "out_bytes": int(item.get("out_bytes", 0) or 0),
                        "turn_index": t_idx,
                        "phase": phase,
                        "step_index": item.get("step_index"),
                    }

    latency_report = {
        "all_aice_tools": compute_latency_stats(aice_samples),
        "all_tools": compute_latency_stats(all_samples),
        "by_tool": {k: compute_latency_stats(v) for k, v in sorted(by_tool_samples.items())},
        "aice_by_tool": {k: compute_latency_stats(v) for k, v in sorted(aice_by_tool_samples.items())},
        "slowest_aice_call": slowest_aice,
    }
    return latency_report, aice_samples, dict(aice_by_tool_samples)


def _extract_provider_usage(combined_parsed: dict[str, Any], turns: list[dict[str, Any]]) -> dict[str, Any]:
    pu = combined_parsed.get("provider_usage") if isinstance(combined_parsed, dict) else None
    if isinstance(pu, dict) and any(
        int(pu.get(k, 0) or 0) > 0
        for k in ("uncached_input_tokens", "cache_read_tokens", "output_tokens", "total_tokens")
    ):
        uncached_in = int(pu.get("uncached_input_tokens", 0) or 0)
        cache_read = int(pu.get("cache_read_tokens", 0) or 0)
        output_tok = int(pu.get("output_tokens", 0) or 0)
        thinking_tok = int(pu.get("thinking_tokens", 0) or 0)
        total_tok = int(pu.get("total_tokens", 0) or 0)
    else:
        uncached_in = 0
        cache_read = 0
        output_tok = 0
        thinking_tok = 0
        total_tok = 0
        for t in turns or []:
            if not isinstance(t, dict):
                continue
            tpu = (t.get("parsed_stream") or {}).get("provider_usage") or {}
            uncached_in += int(tpu.get("uncached_input_tokens", 0) or 0)
            cache_read += int(tpu.get("cache_read_tokens", 0) or 0)
            output_tok += int(tpu.get("output_tokens", 0) or 0)
            thinking_tok += int(tpu.get("thinking_tokens", 0) or 0)
            total_tok += int(tpu.get("total_tokens", 0) or 0)

    billable_q = compute_billable_quota(uncached_in, cache_read, output_tok)
    return {
        "uncached_input_tokens": uncached_in,
        "cache_read_tokens": cache_read,
        "output_tokens": output_tok,
        "thinking_tokens": thinking_tok,
        "total_tokens": total_tok,
        "billable_quota_Q": billable_q,
    }


def _check_session_conversation_id(session_result: dict[str, Any]) -> dict[str, Any]:
    top_cid = str(session_result.get("conversation_id") or "").strip()
    combined_cid = str((session_result.get("combined_parsed_stream") or {}).get("conversation_id") or "").strip()
    observed: set[str] = set()
    if top_cid:
        observed.add(top_cid)
    if combined_cid:
        observed.add(combined_cid)

    turn_cids: list[str] = []
    for t in session_result.get("turns") or []:
        if not isinstance(t, dict):
            continue
        tcid = str(t.get("conversation_id") or "").strip()
        if not tcid:
            tcid = str((t.get("parsed_stream") or {}).get("conversation_id") or "").strip()
        if tcid:
            turn_cids.append(tcid)
            observed.add(tcid)

    effective_cid = top_cid or combined_cid or (turn_cids[0] if turn_cids else "")
    missing = not bool(effective_cid)
    drifted = len(observed) > 1
    return {
        "conversation_id": effective_cid,
        "missing": missing,
        "drifted": drifted,
        "unique_within_session": (not missing) and (not drifted),
        "observed_conversation_ids": sorted(observed),
    }


def _summarize_phase_oracles(turns: list[dict[str, Any]]) -> dict[str, Any]:
    last_by_phase: dict[int, dict[str, Any]] = {}
    for t in turns or []:
        if not isinstance(t, dict):
            continue
        ov = t.get("oracle_verdict")
        if isinstance(ov, dict) and ov:
            ph = int(ov.get("phase", t.get("phase", 1)) or 1)
            last_by_phase[ph] = {
                "passed": bool(ov.get("passed", False)),
                "passed_checks": int(ov.get("passed_checks", 0) or 0),
                "total_checks": int(ov.get("total_checks", 0) or 0),
                "failure_count": len(ov.get("failures") or []),
                "build_ok": bool(ov.get("build_ok", False)),
                "wall_ms": float(ov.get("wall_ms", 0.0) or 0.0),
            }
    return {
        "phase1": last_by_phase.get(1),
        "phase2": last_by_phase.get(2),
    }


def analyze_session(session_result: dict[str, Any], aice_bin: Path) -> dict[str, Any]:
    """Run complete post-session analysis for one Polyglot Stress Arena session.

    Executes isolated `aice doctor/gain/analyze --json`, calls verbatim
    `verify_post_hoc_parity`, `_analyze_stream`, and `compute_billable_quota`,
    mines `errors.jsonl`/`routing.jsonl`/`gains.jsonl`, computes per-tool latency
    stats, attributes repair turns, and extracts bug candidates.
    """
    bin_path = Path(aice_bin)
    run_id = str(session_result.get("run_id") or "")
    target_id = str(session_result.get("target_id") or "")
    spec_id = str(session_result.get("spec_id") or "")
    arm = str(session_result.get("arm") or "")
    model = str(session_result.get("model") or "")
    backend = str(session_result.get("backend") or "")

    program_dir = Path(session_result["program_dir"])
    meta_dir = Path(session_result["meta_dir"])
    telemetry_dir = Path(session_result["telemetry_dir"])
    transcripts_dir = Path(session_result["transcripts_dir"])
    iso_raw = session_result.get("isolated_home")
    isolated_home = Path(iso_raw) if iso_raw else None

    turns = list(session_result.get("turns") or [])
    combined_parsed = session_result.get("combined_parsed_stream") or {}
    combined_stream_path = meta_dir / "combined_stream.jsonl"

    # 1. Isolated CLI JSON audits (zero writes to ~/.aice/telemetry/)
    env = _isolated_aice_env(bin_path, telemetry_dir, isolated_home)
    cmd_cwd = program_dir if program_dir.is_dir() else (meta_dir if meta_dir.is_dir() else Path.cwd())

    doc_rc, doc_json, doc_err = _run_json_cmd([str(bin_path), "doctor", "--json"], cmd_cwd, env)
    gain_rc, gain_json, gain_err = _run_json_cmd(
        [str(bin_path), "gain", "--json", "-p", str(program_dir)],
        cmd_cwd,
        env,
    )
    an_rc, an_json, an_err = _run_json_cmd(
        [
            str(bin_path),
            "analyze",
            "--json",
            "--transcripts-dir",
            str(transcripts_dir),
            "-p",
            str(program_dir),
        ],
        cmd_cwd,
        env,
    )

    cli_audits = {
        "doctor": {
            "returncode": doc_rc,
            "ok": doc_rc == 0 and bool(doc_json),
            "status": doc_json.get("status"),
            "summary": doc_json.get("summary") or {},
            "routing_ledger": doc_json.get("routingLedger") or {},
            "error": "" if doc_rc == 0 else doc_err,
        },
        "gain": {
            "returncode": gain_rc,
            "ok": gain_rc == 0 and bool(gain_json),
            "routing_stats": gain_json.get("routingStats") or {},
            "project_summary": ((gain_json.get("project") or {}).get("summary") or {}),
            "error": "" if gain_rc == 0 else gain_err,
        },
        "analyze": {
            "returncode": an_rc,
            "ok": an_rc == 0 and bool(an_json),
            "session_count": int(an_json.get("sessionCount", 0) or 0),
            "bpe_savings": an_json.get("bpeSavings") or {},
            "friction_audit": an_json.get("frictionAudit") or {},
            "transcript_summary": an_json.get("transcriptSummary") or {},
            "end_to_end_economics": an_json.get("endToEndEconomics") or {},
            "error": "" if an_rc == 0 else an_err,
        },
    }

    # 2. Verbatim 1:1 post-hoc parity audit
    if program_dir.is_dir():
        parity = verify_post_hoc_parity(
            program_dir,
            bin_path,
            telemetry_dir,
            transcripts_dir,
            combined_parsed,
            isolated_home=isolated_home,
        )
    else:
        parity = {
            "parity_ok": False,
            "mismatches": [f"program_dir missing: {program_dir}"],
            "doctor_status": doc_json.get("status"),
            "doctor_summary": doc_json.get("summary"),
            "gain_routing_stats": gain_json.get("routingStats") or {},
            "analyze_session_count": 0,
            "analyze_transcript_summary": {},
            "analyze_routing_stats": {},
            "analyze_telemetry_errors": 0,
            "unlogged_bypasses": 0,
        }

    # 3. Verbatim stream triage via _analyze_stream
    triage_raw = _analyze_stream(run_id, arm, combined_stream_path)
    spills = list(triage_raw.get("spills") or [])
    redundant_reads = list(triage_raw.get("redundant_reads") or [])
    duplicate_reads = [r for r in redundant_reads if r.get("kind") == "duplicate_file_read"]
    post_read_outlines = [r for r in redundant_reads if r.get("kind") == "post_read_outline"]
    uncached_spikes = list(triage_raw.get("uncached_spikes") or [])
    stream_aice_failures = list(triage_raw.get("aice_failures") or [])

    triage_summary = {
        "spill_count": len(spills),
        "output_txt_spill_count": sum(1 for s in spills if s.get("has_output_txt")),
        "aice_mcp_spills": sum(
            1 for s in spills if s.get("is_aice_mcp") or s.get("tool") in ("aice_read", "aice_splice", "aice_mcp")
        ),
        "aice_mcp_output_txt_spills": sum(
            1
            for s in spills
            if (s.get("is_aice_mcp") or s.get("tool") in ("aice_read", "aice_splice", "aice_mcp"))
            and s.get("has_output_txt")
        ),
        "max_spill_bytes": max((int(s.get("out_bytes", 0) or 0) for s in spills), default=0),
        "duplicate_read_count": len(duplicate_reads),
        "post_read_outline_count": len(post_read_outlines),
        "uncached_spike_count": len(uncached_spikes),
        "stream_aice_failure_count": len(stream_aice_failures),
        "spills": spills,
        "redundant_reads": redundant_reads,
        "uncached_spikes": uncached_spikes,
        "aice_failures": stream_aice_failures,
        "arg_bytes_by_cat": triage_raw.get("arg_bytes_by_cat") or {},
        "tool_calls_by_cat": triage_raw.get("tool_calls_by_cat") or {},
    }

    # 4. Raw telemetry JSONL mining
    errors_path = telemetry_dir / "errors.jsonl"
    routing_path = telemetry_dir / "routing.jsonl"
    gains_path = telemetry_dir / "gains.jsonl"

    errors_mined = _mine_errors_jsonl(errors_path)
    routing_mined = _mine_routing_jsonl(routing_path)
    gains_mined = _mine_gains_jsonl(gains_path)

    # Resolve authoritative routingStats + fallback_pct
    gain_rs = parity.get("gain_routing_stats") or gain_json.get("routingStats") or {}
    stream_rs = combined_parsed.get("routingStats") or {}
    gain_rs_total = sum(
        int(gain_rs.get(k, 0) or 0)
        for k in ("directOps", "hookRoutedOps", "hookBlockedOps", "fallbackOps")
    )
    stream_rs_total = sum(
        int(stream_rs.get(k, 0) or 0)
        for k in ("directOps", "hookRoutedOps", "hookBlockedOps", "fallbackOps")
    )
    if gain_rs_total > 0:
        eff_rs = gain_rs
    elif stream_rs_total > 0:
        eff_rs = stream_rs
    else:
        raw_r = routing_mined["by_routing"]
        d_ops = max(int(raw_r.get("direct", 0)), int(gains_mined["non_error_ops"]))
        hr_ops = int(raw_r.get("hook_routed", 0))
        hb_ops = int(raw_r.get("hook_blocked", 0))
        fb_ops = int(raw_r.get("fallback", 0))
        tot_ops = d_ops + hr_ops + hb_ops + fb_ops
        eff_rs = {
            "directOps": d_ops,
            "hookRoutedOps": hr_ops,
            "hookBlockedOps": hb_ops,
            "fallbackOps": fb_ops,
            "directPct": round((d_ops / tot_ops) * 100.0, 1) if tot_ops > 0 else 0.0,
            "nonVoluntaryPct": round(((hr_ops + hb_ops) / tot_ops) * 100.0, 1) if tot_ops > 0 else 0.0,
            "fallbackPct": round((fb_ops / tot_ops) * 100.0, 1) if tot_ops > 0 else 0.0,
            "fallbackReasons": dict(routing_mined["fallback_reasons"]),
        }

    fallback_ops = int(eff_rs.get("fallbackOps", 0) or 0)
    fallback_pct = round(float(eff_rs.get("fallbackPct", 0.0) or 0.0), 2)
    fallback_reasons = dict(eff_rs.get("fallbackReasons") or routing_mined["fallback_reasons"] or {})

    # 5. Latency stats from turns[*]["tool_latencies"]
    latency_report, _, _ = _compute_session_latencies(turns)

    # 6. Repair-turn attribution & bug candidate extraction
    repair_attribution = attribute_repair_turns(turns)
    bug_candidates = extract_bug_candidates(
        run_id=run_id,
        target_id=target_id,
        spec_id=spec_id,
        arm=arm,
        errors_jsonl=errors_path,
        triage_data=triage_raw,
        program_dir=program_dir if program_dir.is_dir() else None,
    )

    # 7. Quota Q, isolation violations, and conversation_id integrity
    usage = _extract_provider_usage(combined_parsed, turns)
    tt = combined_parsed.get("turns_and_tools") or {}
    su = combined_parsed.get("surface_usage") or {}
    qt = combined_parsed.get("quality_trace") or {}

    isolation_violations = int(tt.get("isolation_violations", 0) or 0)
    unlogged_bypasses = int(parity.get("unlogged_bypasses", 0) or 0)
    aice_tool_failed = int(tt.get("aice_tool_failed", 0) or 0)
    syntax_firewall_blocks = int(qt.get("syntax_firewall_blocks", 0) or 0)
    effective_aice_errors = max(
        int(errors_mined["non_benign_count"]),
        len(stream_aice_failures),
        aice_tool_failed,
    )

    conv_check = _check_session_conversation_id(session_result)
    phase1_passed = bool(session_result.get("phase1_passed", False))
    phase2_passed = bool(session_result.get("phase2_passed", False))

    return {
        "run_id": run_id,
        "target_id": target_id,
        "spec_id": spec_id,
        "arm": arm,
        "model": model,
        "backend": backend,
        "conversation_id": conv_check["conversation_id"],
        "conversation_id_check": conv_check,
        "program_dir": str(program_dir),
        "meta_dir": str(meta_dir),
        "telemetry_dir": str(telemetry_dir),
        "transcripts_dir": str(transcripts_dir),
        "phase1_passed": phase1_passed,
        "phase2_passed": phase2_passed,
        "both_phases_passed": phase1_passed and phase2_passed,
        "phase1_commit": session_result.get("phase1_commit"),
        "phase2_diff_stat": str(session_result.get("phase2_diff_stat") or ""),
        "oracle_summary": _summarize_phase_oracles(turns),
        "total_wall_ms": round(float(session_result.get("total_wall_ms", 0.0) or 0.0), 2),
        "session_error": session_result.get("error"),
        "provider_usage": usage,
        "billable_quota_Q": usage["billable_quota_Q"],
        "isolation": {
            "isolation_violations": isolation_violations,
            "unlogged_bypasses": unlogged_bypasses,
            "hook_blocked_calls": int(tt.get("hook_blocked_calls", 0) or 0),
            "native_file_calls": int(su.get("native_file_calls", 0) or 0),
            "shell_file_bypasses": int(su.get("shell_file_bypasses", 0) or 0),
        },
        "aice_errors_total": effective_aice_errors,
        "aice_tool_failed_stream": aice_tool_failed,
        "syntax_firewall_blocks": syntax_firewall_blocks,
        "cli_audits": cli_audits,
        "parity": parity,
        "triage": triage_summary,
        "errors_telemetry": errors_mined,
        "routing": {
            "routing_stats": eff_rs,
            "fallback_ops": fallback_ops,
            "fallback_pct": fallback_pct,
            "fallback_reasons": fallback_reasons,
            "raw_ledger": routing_mined,
        },
        "gains": gains_mined,
        "latency": latency_report,
        "repair_attribution": repair_attribution,
        "bug_candidates": bug_candidates,
    }


# ---------------------------------------------------------------------------
# 6. Cross-arena aggregation, deduplication & report rendering
# ---------------------------------------------------------------------------


def _deduplicate_bug_candidates(candidates: list[dict[str, Any]]) -> list[dict[str, Any]]:
    grouped: dict[tuple[str, str, str], dict[str, Any]] = {}
    for cand in candidates:
        cat = str(cand.get("category") or "other")
        ext = str(cand.get("file_ext") or "unknown")
        sig = str(cand.get("normalized_signature") or "unknown_error")
        key = (cat, ext, sig)
        bucket = grouped.get(key)
        if bucket is None:
            bucket = {
                "category": cat,
                "file_ext": ext,
                "normalized_signature": sig,
                "run_source_counts": {},
                "affected_targets": set(),
                "affected_runs": set(),
                "sources": set(),
                "example_command_or_selector": "",
                "example_error": "",
                "file_snippet": "",
                "example_occurrences": [],
            }
            grouped[key] = bucket

        cand_srcs: set[str] = set()
        raw_sources = cand.get("sources")
        if isinstance(raw_sources, list) and raw_sources:
            for s in raw_sources:
                ns = _normalize_candidate_source(str(s))
                if ns:
                    cand_srcs.add(ns)
        elif cand.get("source"):
            for part in str(cand["source"]).split("+"):
                ns = _normalize_candidate_source(part)
                if ns:
                    cand_srcs.add(ns)

        rid = str(cand.get("run_id") or "")
        rc = bucket["run_source_counts"].setdefault(
            rid,
            {"both": 0, "errors_only": 0, "stream_only": 0, "other": 0},
        )
        if "errors.jsonl" in cand_srcs and "combined_stream.jsonl" in cand_srcs:
            rc["both"] += 1
        elif "errors.jsonl" in cand_srcs:
            rc["errors_only"] += 1
        elif "combined_stream.jsonl" in cand_srcs:
            rc["stream_only"] += 1
        else:
            rc["other"] += 1

        if cand.get("target_id"):
            bucket["affected_targets"].add(str(cand["target_id"]))
        if rid:
            bucket["affected_runs"].add(rid)
        for src in cand_srcs:
            bucket["sources"].add(src)

        cmd = str(cand.get("command_or_selector") or "").strip()
        err = str(cand.get("error") or "").strip()
        snip = str(cand.get("file_snippet") or "").strip()

        if cmd and (not bucket["example_command_or_selector"] or len(cmd) > len(bucket["example_command_or_selector"])):
            bucket["example_command_or_selector"] = cmd
        if err and (not bucket["example_error"] or len(err) > len(bucket["example_error"])):
            bucket["example_error"] = err
        if snip and (not bucket["file_snippet"] or len(snip) > len(bucket["file_snippet"])):
            bucket["file_snippet"] = snip

        if len(bucket["example_occurrences"]) < 5:
            occ_source = "+".join(_sort_candidate_sources(cand_srcs)) if cand_srcs else str(cand.get("source") or "")
            occ = {
                "run_id": rid,
                "target_id": str(cand.get("target_id") or ""),
                "source": occ_source,
                "file_path": str(cand.get("file_path") or ""),
                "command_or_selector": cmd,
                "error": err[:300],
            }
            if occ not in bucket["example_occurrences"]:
                bucket["example_occurrences"].append(occ)

    deduped: list[dict[str, Any]] = []
    for bucket in grouped.values():
        total_count = sum(
            rc["both"] + max(rc["errors_only"], rc["stream_only"]) + rc["other"]
            for rc in bucket["run_source_counts"].values()
        )
        deduped.append({
            "category": bucket["category"],
            "file_ext": bucket["file_ext"],
            "normalized_signature": bucket["normalized_signature"],
            "count": total_count,
            "affected_targets": sorted(bucket["affected_targets"]),
            "affected_runs": sorted(bucket["affected_runs"]),
            "sources": _sort_candidate_sources(bucket["sources"]),
            "example_command_or_selector": bucket["example_command_or_selector"],
            "example_error": bucket["example_error"],
            "file_snippet": bucket["file_snippet"],
            "example_occurrences": bucket["example_occurrences"],
        })

    deduped.sort(
        key=lambda item: (
            -item["count"],
            -_CATEGORY_SEVERITY.get(item["category"], 0),
            item["file_ext"],
            item["normalized_signature"],
        )
    )
    return deduped


def _session_severity_key(s: dict[str, Any]) -> tuple[Any, ...]:
    """Rank sessions from worst bottleneck/failure to cleanest."""
    return (
        0 if not s["both_phases_passed"] else 1,
        0 if not (s["parity"].get("parity_ok", False)) else 1,
        0 if s["isolation"]["isolation_violations"] > 0 else 1,
        -int(s["aice_errors_total"]),
        -len(s["parity"].get("mismatches") or []),
        -int(s["repair_attribution"]["aice_caused_repair_turns"]),
        -int(s["triage"].get("aice_mcp_spills", 0)),
        -int(s["triage"]["spill_count"]),
        -int(s["gains"]["ir_expansion_count"]),
        -float(s["routing"]["fallback_pct"]),
        -float(s["latency"]["all_aice_tools"]["p95_ms"]),
        -float(s["billable_quota_Q"]),
        str(s["run_id"]),
    )


def _pick_worst(
    sessions: list[dict[str, Any]],
    extractor: Any,
    *,
    minimize: bool = False,
    detail_fn: Any = None,
) -> dict[str, Any] | None:
    if not sessions:
        return None
    scored: list[tuple[float, str, dict[str, Any]]] = []
    for s in sessions:
        val = float(extractor(s))
        scored.append((val, str(s["run_id"]), s))
    if minimize:
        scored.sort(key=lambda item: (item[0], item[1]))
    else:
        scored.sort(key=lambda item: (-item[0], item[1]))
    best_val, _, best_s = scored[0]
    out: dict[str, Any] = {
        "run_id": best_s["run_id"],
        "target_id": best_s["target_id"],
        "spec_id": best_s["spec_id"],
        "arm": best_s["arm"],
        "value": round(best_val, 2),
        "phase1_passed": best_s["phase1_passed"],
        "phase2_passed": best_s["phase2_passed"],
    }
    if detail_fn is not None:
        out["detail"] = detail_fn(best_s)
    return out


def _compute_worst_individual_targets(sessions: list[dict[str, Any]]) -> dict[str, Any]:
    return {
        "highest_aice_errors": _pick_worst(
            sessions,
            lambda s: s["aice_errors_total"],
            detail_fn=lambda s: f"telemetry={s['errors_telemetry']['non_benign_count']}, stream={s['triage']['stream_aice_failure_count']}, fw_blocks={s['syntax_firewall_blocks']}",
        ),
        "highest_parity_mismatches": _pick_worst(
            sessions,
            lambda s: len(s["parity"].get("mismatches") or []),
            detail_fn=lambda s: "; ".join((s["parity"].get("mismatches") or [])[:2]) or "none",
        ),
        "highest_fallback_pct": _pick_worst(
            sessions,
            lambda s: s["routing"]["fallback_pct"],
            detail_fn=lambda s: f"fallback_ops={s['routing']['fallback_ops']}, reasons={s['routing']['fallback_reasons']}",
        ),
        "highest_aice_mcp_spills": _pick_worst(
            sessions,
            lambda s: s["triage"].get("aice_mcp_spills", 0),
            detail_fn=lambda s: f"output_txt={s['triage'].get('aice_mcp_output_txt_spills', 0)}, max_bytes={s['triage']['max_spill_bytes']}",
        ),
        "highest_spills": _pick_worst(
            sessions,
            lambda s: s["triage"]["spill_count"],
            detail_fn=lambda s: f"output_txt={s['triage']['output_txt_spill_count']}, max_bytes={s['triage']['max_spill_bytes']}",
        ),
        "worst_token_savings_or_expansion": _pick_worst(
            sessions,
            lambda s: s["gains"]["token_savings_pct"],
            minimize=True,
            detail_fn=lambda s: f"ir_expansions={s['gains']['ir_expansion_count']}, saved_cl100k={s['gains']['saved_cl100k']}/{s['gains']['native_cl100k']}",
        ),
        "highest_ir_expansion_count": _pick_worst(
            sessions,
            lambda s: s["gains"]["ir_expansion_count"],
            detail_fn=lambda s: f"rate={s['gains']['ir_expansion_rate_pct']}%, max_exp={s['gains']['max_expansion_pct']}%",
        ),
        "highest_latency_p95_ms": _pick_worst(
            sessions,
            lambda s: s["latency"]["all_aice_tools"]["p95_ms"],
            detail_fn=lambda s: f"p50={s['latency']['all_aice_tools']['p50_ms']}ms, max={s['latency']['all_aice_tools']['max_ms']}ms, n={s['latency']['all_aice_tools']['count']}",
        ),
        "highest_latency_max_ms": _pick_worst(
            sessions,
            lambda s: s["latency"]["all_aice_tools"]["max_ms"],
            detail_fn=lambda s: (
                f"tool={s['latency']['slowest_aice_call']['tool']}"
                if s["latency"].get("slowest_aice_call")
                else "n/a"
            ),
        ),
        "highest_aice_caused_repair_turns": _pick_worst(
            sessions,
            lambda s: s["repair_attribution"]["aice_caused_repair_turns"],
            detail_fn=lambda s: f"aice_repairs={s['repair_attribution']['aice_caused_repair_turns']}/{s['repair_attribution']['total_repair_turns']}",
        ),
        "highest_billable_quota_Q": _pick_worst(
            sessions,
            lambda s: s["billable_quota_Q"],
            detail_fn=lambda s: f"in={s['provider_usage']['uncached_input_tokens']}, cache={s['provider_usage']['cache_read_tokens']}, out={s['provider_usage']['output_tokens']}",
        ),
        "highest_isolation_violations": _pick_worst(
            sessions,
            lambda s: s["isolation"]["isolation_violations"],
            detail_fn=lambda s: f"unlogged_bypasses={s['isolation']['unlogged_bypasses']}, hook_blocked={s['isolation']['hook_blocked_calls']}",
        ),
        "failed_oracle_sessions": [
            {
                "run_id": s["run_id"],
                "target_id": s["target_id"],
                "spec_id": s["spec_id"],
                "arm": s["arm"],
                "phase1_passed": s["phase1_passed"],
                "phase2_passed": s["phase2_passed"],
                "session_error": s["session_error"],
            }
            for s in sessions
            if not s["both_phases_passed"]
        ],
        "failed_parity_sessions": [
            {
                "run_id": s["run_id"],
                "target_id": s["target_id"],
                "mismatches": list(s["parity"].get("mismatches") or []),
            }
            for s in sessions
            if not s["parity"].get("parity_ok", False)
        ],
    }


def _md_escape(text: str) -> str:
    return (text or "").replace("|", "\\|").replace("\n", " ")


def _render_bottleneck_heatmap_md(summary: dict[str, Any]) -> str:
    ms = summary["matrix_summary"]
    cid_audit = summary["conversation_id_audit"]
    worst = summary["worst_individual_targets"]
    ranked_sessions = summary["_ranked_sessions"]
    skipped = summary["skipped_targets"]
    err_tax = summary["error_taxonomy"]

    lines: list[str] = [
        "# AICE Polyglot Stress Arena — Bottleneck Heatmap",
        "",
        f"> Generated at `{summary['generated_at']}` from `{summary['arena_root']}`. "
        f"Ranked worst-first so individual target failures, parity mismatches, spills, "
        f"latency outliers, and IR expansions are never masked behind averages.",
        "",
        "## Matrix Denominator Summary",
        "",
        f"- **Sessions analyzed**: `{ms['total_sessions']}` | "
        f"**Phase 1 pass**: `{ms['phase1_passed_count']}/{ms['total_sessions']}` | "
        f"**Phase 2 pass**: `{ms['phase2_passed_count']}/{ms['total_sessions']}` | "
        f"**Both phases pass**: `{ms['both_phases_passed_count']}/{ms['total_sessions']}`",
        f"- **1:1 Parity gate**: `{ms['parity_passed_count']}/{ms['total_sessions']}` passed "
        f"(`{ms['total_parity_mismatches']}` total mismatches)",
        f"- **AICE errors**: `{ms['total_aice_errors']}` effective "
        f"(telemetry=`{ms['total_telemetry_errors']}`, stream=`{ms['total_stream_aice_failures']}`, "
        f"SyntaxFirewall blocks=`{ms['total_syntax_firewall_blocks']}`)",
        f"- **Spills & redundant reads**: `{ms['total_spills']}` spills "
        f"(`{ms['total_output_txt_spills']}` `output.txt`, "
        f"`aice_mcp_spills={ms['total_aice_mcp_spills']}`, "
        f"`aice_mcp_output_txt_spills={ms['total_aice_mcp_output_txt_spills']}`), "
        f"`{ms['total_duplicate_reads']}` duplicate reads, "
        f"`{ms['total_post_read_outlines']}` post-read outlines, "
        f"`{ms['total_uncached_spikes']}` uncached spikes",
        f"- **Token compression (signed cl100k)**: `{ms['overall_token_savings_pct']:+.2f}%` "
        f"(`native={ms['total_native_cl100k']}`, `aice={ms['total_aice_cl100k']}`, "
        f"`ir_expansions={ms['total_ir_expansions']}`)",
        f"- **Repair turns**: `{ms['total_aice_caused_repair_turns']}` AICE-caused / "
        f"`{ms['total_repair_turns']}` total repair turns "
        f"(`{ms['total_logic_or_build_repair_turns']}` logic/build)",
        f"- **Overall AICE tool latency (external IPC+CPU)**: "
        f"`p50={ms['overall_aice_latency']['p50_ms']:.2f}ms`, "
        f"`p95={ms['overall_aice_latency']['p95_ms']:.2f}ms`, "
        f"`max={ms['overall_aice_latency']['max_ms']:.2f}ms` "
        f"(`n={ms['overall_aice_latency']['count']}`)",
        f"- **Billable Quota Q**: total=`{ms['total_billable_quota_Q']:,.2f}`, "
        f"median=`{ms['median_billable_quota_Q']:,.2f}` | "
        f"**Isolation violations**: `{ms['total_isolation_violations']}` "
        f"(unlogged bypasses=`{ms['total_unlogged_bypasses']}`)",
        f"- **Conversation ID uniqueness**: `{'PASS' if cid_audit['integrity_ok'] else 'FAIL'}` "
        f"(duplicates=`{len(cid_audit['duplicates'])}`, missing=`{len(cid_audit['missing'])}`, "
        f"drifted=`{len(cid_audit['drifted'])}`)",
        "",
    ]

    if not cid_audit["integrity_ok"]:
        lines.extend([
            "> [!CAUTION]",
            f"> **Conversation ID integrity failure detected!** "
            f"Duplicates: `{cid_audit['duplicates']}` | Missing: `{cid_audit['missing']}` | Drifted: `{cid_audit['drifted']}`",
            "",
        ])

    if ms["total_aice_mcp_spills"] > 0:
        lines.extend([
            "> [!CAUTION]",
            f"> **AICE MCP output spill detected!** "
            f"`aice_mcp_spills={ms['total_aice_mcp_spills']}` (`output.txt={ms['total_aice_mcp_output_txt_spills']}`)",
            "",
        ])

    lines.extend([
        "## Ranked Bottleneck Matrix (Worst Individual Targets First)",
        "",
        "| Rank | Target | Spec | Arm | Ph1 | Ph2 | AICE Errors | Parity Mismatches | Fallback % | Spills | Token Savings % (Expansions) | Latency p50/p95/max (ms) | AICE Repairs / Total | Quota Q | Isolation |",
        "|---:|---|---|---|---|---|---:|---:|---:|---:|---:|---|---:|---:|---:|",
    ])

    if not ranked_sessions:
        lines.append("| — | *(no sessions analyzed)* | — | — | — | — | 0 | 0 | 0.0% | 0 | 0.0% (0) | 0/0/0 | 0/0 | 0.0 | 0 |")
    else:
        for idx, s in enumerate(ranked_sessions, start=1):
            p1 = "PASS" if s["phase1_passed"] else "**FAIL**"
            p2 = "PASS" if s["phase2_passed"] else "**FAIL**"
            par_n = len(s["parity"].get("mismatches") or [])
            par_str = f"**{par_n}**" if par_n > 0 or not s["parity"].get("parity_ok", False) else "0"
            lat = s["latency"]["all_aice_tools"]
            lat_str = f"{lat['p50_ms']:.1f} / {lat['p95_ms']:.1f} / {lat['max_ms']:.1f}"
            rep = s["repair_attribution"]
            rep_str = f"{rep['aice_caused_repair_turns']} / {rep['total_repair_turns']}"
            sav_str = f"{s['gains']['token_savings_pct']:+.1f}% ({s['gains']['ir_expansion_count']})"
            iso_n = s["isolation"]["isolation_violations"]
            iso_str = f"**{iso_n}**" if iso_n > 0 else "0"
            lines.append(
                f"| {idx} | `{_md_escape(s['target_id'])}` | `{_md_escape(s['spec_id'])}` | "
                f"`{_md_escape(s['arm'])}` | {p1} | {p2} | {s['aice_errors_total']} | {par_str} | "
                f"{s['routing']['fallback_pct']:.1f}% | {s['triage']['spill_count']} | {sav_str} | "
                f"{lat_str} | {rep_str} | {s['billable_quota_Q']:,.1f} | {iso_str} |"
            )

    lines.extend(["", "## Worst Individual Targets", ""])
    axis_labels = [
        ("highest_aice_errors", "Highest AICE Error Count", ""),
        ("highest_parity_mismatches", "Most Parity Mismatches", ""),
        ("highest_fallback_pct", "Highest Fallback %", "%"),
        ("highest_aice_mcp_spills", "Most AICE MCP Output Spills (`aice_mcp_spills`)", ""),
        ("highest_spills", "Most Output Spills (>8.8 KB / output.txt)", ""),
        ("worst_token_savings_or_expansion", "Worst Token Savings / Expansion %", "%"),
        ("highest_ir_expansion_count", "Most IR Expansion Events (aice > native)", ""),
        ("highest_latency_p95_ms", "Highest AICE Tool Latency p95", " ms"),
        ("highest_latency_max_ms", "Highest AICE Tool Latency Max", " ms"),
        ("highest_aice_caused_repair_turns", "Most AICE-Caused Repair Turns", ""),
        ("highest_billable_quota_Q", "Highest Billable Quota Q", ""),
        ("highest_isolation_violations", "Most Isolation Violations", ""),
    ]
    zero_clean_axes = {
        "highest_aice_errors",
        "highest_parity_mismatches",
        "highest_fallback_pct",
        "highest_aice_mcp_spills",
        "highest_spills",
        "highest_ir_expansion_count",
        "highest_aice_caused_repair_turns",
        "highest_isolation_violations",
    }
    for key, label, unit in axis_labels:
        entry = worst.get(key)
        if not entry:
            lines.append(f"- **{label}**: *(no sessions)*")
        elif key in zero_clean_axes and float(entry["value"]) == 0.0:
            lines.append(f"- **{label}**: none (`0{unit}` across `{ms['total_sessions']}` sessions)")
        else:
            lines.append(
                f"- **{label}**: `{entry['run_id']}` (`{entry['target_id']}` / `{entry['spec_id']}`) "
                f"= `{entry['value']}{unit}` (Ph1={entry['phase1_passed']}, Ph2={entry['phase2_passed']}; "
                f"{entry.get('detail', '')})"
            )

    failed_oracles = worst.get("failed_oracle_sessions") or []
    failed_parity = worst.get("failed_parity_sessions") or []
    lines.append(
        f"- **Failed Oracle Sessions ({len(failed_oracles)}/{ms['total_sessions']})**: "
        + (
            ", ".join(
                f"`{f['run_id']}` (Ph1={f['phase1_passed']}, Ph2={f['phase2_passed']})"
                for f in failed_oracles
            )
            if failed_oracles
            else "none"
        )
    )
    lines.append(
        f"- **Failed Parity Sessions ({len(failed_parity)}/{ms['total_sessions']})**: "
        + (
            ", ".join(f"`{f['run_id']}` ({len(f['mismatches'])} mismatches)" for f in failed_parity)
            if failed_parity
            else "none"
        )
    )

    lines.extend(["", "## Error Taxonomy & Fallback Reasons", ""])
    if err_tax["by_category"] or err_tax["by_extension"] or err_tax["fallback_reasons"]:
        lines.append("### By Error Category")
        lines.append("")
        lines.append("| Category | Count |")
        lines.append("|---|---:|")
        for k, v in sorted(err_tax["by_category"].items(), key=lambda kv: (-kv[1], kv[0])):
            lines.append(f"| `{_md_escape(k)}` | {v} |")
        if not err_tax["by_category"]:
            lines.append("| *(none)* | 0 |")

        lines.extend(["", "### By File Extension", "", "| Extension | Errors |", "|---|---:|"])
        for k, v in sorted(err_tax["by_extension"].items(), key=lambda kv: (-kv[1], kv[0])):
            lines.append(f"| `{_md_escape(k)}` | {v} |")
        if not err_tax["by_extension"]:
            lines.append("| *(none)* | 0 |")

        lines.extend(["", "### Fallback Reasons", "", "| Reason | Count |", "|---|---:|"])
        for k, v in sorted(err_tax["fallback_reasons"].items(), key=lambda kv: (-kv[1], kv[0])):
            lines.append(f"| `{_md_escape(k)}` | {v} |")
        if not err_tax["fallback_reasons"]:
            lines.append("| *(none)* | 0 |")
    else:
        lines.append("- No telemetry errors or fallback events recorded in this arena run.")

    lines.extend(["", "## Skipped Targets", ""])
    if skipped:
        lines.append("| Target | Wave | Skip Reason |")
        lines.append("|---|---|---|")
        for sk in skipped:
            tid = _md_escape(str(sk.get("target_id") or sk.get("id") or "unknown"))
            wave = _md_escape(str(sk.get("wave") or "2"))
            reason = _md_escape(str(sk.get("reason") or sk.get("skip_reason") or "toolchain unavailable"))
            lines.append(f"| `{tid}` | {wave} | {reason} |")
    else:
        lines.append("- None recorded in `skipped_targets`.")

    skipped_names = [str(sk.get("target_id") or sk.get("id") or "unknown") for sk in skipped]
    lines.extend([
        "",
        "## Disproof & Limitations",
        "",
        "1. **External IPC + CPU Latency Boundary**: Per-tool `p50`/`p95`/`max` latencies are measured externally "
        "from line-streaming `stream.jsonl` step timestamps (`subprocess.Popen` + host scheduling + AICE execution), "
        "not internal Rust profiler instrumentation (`crates/*` kept 100% untouched).",
        f"2. **Parity, Oracle & Session Failures**: `{len(failed_oracles)}/{ms['total_sessions']}` sessions failed "
        f"Phase 1 or Phase 2 black-box oracles; `{len(failed_parity)}/{ms['total_sessions']}` sessions failed 1:1 "
        f"post-hoc parity (`{ms['total_parity_mismatches']}` total mismatches); "
        f"`{ms['total_isolation_violations']}` isolation violations; "
        f"`{len(cid_audit['duplicates'])}` duplicate `conversation_id` collisions. "
        "Passing aggregate numbers MUST NOT be used to dismiss any failing individual target above.",
        f"3. **Skipped / Unproven Targets**: `{len(skipped)}` targets were skipped "
        + (f"(`{', '.join(skipped_names)}`)" if skipped_names else "(none passed in `skipped_targets`)")
        + "; untested Wave 2 / unavailable host toolchains remain unproven by this run.",
        "4. **Deduplication & Attribution Limits**: Bug candidates group by `(category, file_ext, normalized_signature)`, "
        "so distinct root causes sharing identical error wording may merge into one candidate card (sample occurrences "
        "are preserved in `aice_bug_candidates.md`). Repair-turn attribution marks a repair turn as AICE-caused when "
        "either the preceding turn or the repair turn itself hit an AICE failure signal, which is conservative against "
        "under-counting AICE friction.",
        "",
    ])
    return "\n".join(lines)


def _render_bug_candidates_md(summary: dict[str, Any]) -> str:
    deduped = summary["deduplicated_bug_candidates"]
    total_sessions = summary["matrix_summary"]["total_sessions"]

    lines: list[str] = [
        "# AICE Polyglot Stress Arena — Deduplicated Bug Candidates",
        "",
        f"> Generated at `{summary['generated_at']}` across `{total_sessions}` analyzed sessions. "
        f"Deduplicated by `(category, file_ext, normalized_signature)` and ranked by occurrence count and severity. "
        f"Each card preserves concrete failing commands/selectors, error text, and disk source snippets "
        f"for direct conversion into Rust regression tests.",
        "",
    ]

    if not deduped:
        lines.extend([
            f"**0 concrete bug candidates extracted across `{total_sessions}` analyzed sessions.**",
            "",
            "## Disproof & Limitations",
            "",
            "- Zero candidates only reflects observed errors and spills in the analyzed sessions; "
            "it does not prove absence of bugs in untested languages, skipped Wave 2 targets, or deeper AST edge cases.",
            "",
        ])
        return "\n".join(lines)

    lines.extend([
        "## Ranked Candidate Index",
        "",
        "| Rank | Category | Ext | Count | Affected Targets | Signature |",
        "|---:|---|---|---:|---|---|",
    ])
    for idx, c in enumerate(deduped, start=1):
        targets_str = ", ".join(f"`{t}`" for t in c["affected_targets"]) or "—"
        lines.append(
            f"| {idx} | `{_md_escape(c['category'])}` | `{_md_escape(c['file_ext'])}` | "
            f"{c['count']} | {targets_str} | `{_md_escape(c['normalized_signature'][:100])}` |"
        )

    lines.extend(["", "## Reproducer Details", ""])
    for idx, c in enumerate(deduped, start=1):
        targets_str = ", ".join(f"`{t}`" for t in c["affected_targets"]) or "unknown"
        runs_str = ", ".join(f"`{r}`" for r in c["affected_runs"]) or "unknown"
        sources_str = ", ".join(f"`{s}`" for s in c["sources"]) or "unknown"
        lines.extend([
            f"### {idx}. `[{c['category']}]` on `{c['file_ext']}` ({c['count']}x)",
            "",
            f"- **Affected targets**: {targets_str}",
            f"- **Affected runs**: {runs_str}",
            f"- **Sources**: {sources_str}",
            f"- **Normalized signature**: `{c['normalized_signature']}`",
            f"- **Example command / selector / hunk**: `{c['example_command_or_selector'] or '(unavailable)'}`",
            "",
            "**Example error output:**",
            "```text",
            c["example_error"] or "(no error text captured)",
            "```",
            "",
        ])
        if c["file_snippet"]:
            lines.extend([
                "**Source snippet:**",
                "```text",
                c["file_snippet"],
                "```",
                "",
            ])
        else:
            lines.append("- **Source snippet**: *(unavailable — file missing or not referenced)*")
            lines.append("")

        extra_occs = c.get("example_occurrences") or []
        if len(extra_occs) > 1:
            lines.append("**Sample occurrences:**")
            for occ in extra_occs:
                lines.append(
                    f"- `{occ['run_id']}` (`{occ['source']}`, `{occ['file_path'] or 'n/a'}`): "
                    f"`{occ['command_or_selector']}`"
                )
            lines.append("")

    lines.extend([
        "## Disproof & Limitations",
        "",
        "- Candidates are grouped by `(category, file_ext, normalized_signature)`. Distinct underlying "
        "parser/hunk bugs that emit identical first-line error wording may cluster into a single entry; "
        "inspect `Sample occurrences` above before collapsing into a single Rust regression test.",
        "",
    ])
    return "\n".join(lines)


def analyze_arena(
    arena_root: Path,
    aice_bin: Path,
    *,
    skipped_targets: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Scan an arena root, analyze all sessions, check global invariants, and write reports.

    Writes 3 report files under `<arena_root>/reports/`:
      1. `summary.json`
      2. `bottleneck_heatmap.md`
      3. `aice_bug_candidates.md`
    """
    root = Path(arena_root)
    bin_path = Path(aice_bin)
    meta_root = root / "meta"
    reports_dir = root / "reports"
    reports_dir.mkdir(parents=True, exist_ok=True)

    resolved_skipped: list[dict[str, Any]] = []
    if skipped_targets is not None:
        resolved_skipped = list(skipped_targets)
    else:
        for fallback_file in (meta_root / "skipped_targets.json", root / "preflight.json"):
            if fallback_file.is_file():
                try:
                    loaded = json.loads(fallback_file.read_text(encoding="utf-8"))
                    if isinstance(loaded, list):
                        resolved_skipped = loaded
                        break
                    if isinstance(loaded, dict) and isinstance(loaded.get("skipped_targets"), list):
                        resolved_skipped = loaded["skipped_targets"]
                        break
                except Exception:
                    pass

    result_files = sorted(meta_root.glob("*/session_result.json")) if meta_root.is_dir() else []

    sessions: list[dict[str, Any]] = []
    all_candidates: list[dict[str, Any]] = []
    all_aice_latencies: list[float] = []
    all_aice_by_tool: dict[str, list[float]] = defaultdict(list)

    err_by_cat: Counter[str] = Counter()
    err_by_ext: Counter[str] = Counter()
    err_by_op: Counter[str] = Counter()
    err_by_surf: Counter[str] = Counter()
    fb_reasons_total: Counter[str] = Counter()

    cid_to_runs: dict[str, list[str]] = defaultdict(list)
    cid_missing: list[str] = []
    cid_drifted: list[dict[str, Any]] = []

    for rf in result_files:
        raw_session = json.loads(rf.read_text(encoding="utf-8"))
        analyzed = analyze_session(raw_session, bin_path)
        sessions.append(analyzed)
        all_candidates.extend(analyzed["bug_candidates"])

        # Collect raw latency samples across turns for exact global percentiles
        _, s_aice_lats, s_by_tool = _compute_session_latencies(raw_session.get("turns") or [])
        all_aice_latencies.extend(s_aice_lats)
        for tk, vals in s_by_tool.items():
            all_aice_by_tool[tk].extend(vals)

        # Aggregate error taxonomy & fallback reasons
        for k, v in analyzed["errors_telemetry"]["by_category"].items():
            err_by_cat[k] += int(v)
        for k, v in analyzed["errors_telemetry"]["by_extension"].items():
            err_by_ext[k] += int(v)
        for k, v in analyzed["errors_telemetry"]["by_operation"].items():
            err_by_op[k] += int(v)
        for k, v in analyzed["errors_telemetry"]["by_surface"].items():
            err_by_surf[k] += int(v)
        for k, v in analyzed["routing"]["fallback_reasons"].items():
            fb_reasons_total[k] += int(v)

        # Track global conversation_id uniqueness
        cid_info = analyzed["conversation_id_check"]
        cid = cid_info["conversation_id"]
        if cid_info["missing"]:
            cid_missing.append(analyzed["run_id"])
        else:
            cid_to_runs[cid].append(analyzed["run_id"])
        if cid_info["drifted"]:
            cid_drifted.append({
                "run_id": analyzed["run_id"],
                "observed_conversation_ids": cid_info["observed_conversation_ids"],
            })

    conversation_id_duplicates: list[dict[str, Any]] = [
        {
            "conversation_id": cid,
            "run_ids": sorted(runs),
            "count": len(runs),
        }
        for cid, runs in sorted(cid_to_runs.items())
        if len(runs) > 1
    ]

    for s in sessions:
        cid = s["conversation_id_check"]["conversation_id"]
        s["conversation_id_check"]["global_unique"] = bool(cid) and len(cid_to_runs.get(cid, [])) == 1

    conversation_id_audit = {
        "integrity_ok": (
            not conversation_id_duplicates
            and not cid_missing
            and not cid_drifted
        ),
        "unique_conversation_ids": len(cid_to_runs),
        "duplicates": conversation_id_duplicates,
        "missing": sorted(cid_missing),
        "drifted": cid_drifted,
    }

    sessions.sort(key=lambda s: str(s["run_id"]))
    ranked_sessions = sorted(sessions, key=_session_severity_key)

    total_native_cl100k = sum(int(s["gains"]["native_cl100k"]) for s in sessions)
    total_aice_cl100k = sum(int(s["gains"]["aice_cl100k"]) for s in sessions)
    overall_savings_pct = (
        round(((total_native_cl100k - total_aice_cl100k) / total_native_cl100k) * 100.0, 2)
        if total_native_cl100k > 0
        else 0.0
    )
    quotas = [float(s["billable_quota_Q"]) for s in sessions]

    matrix_summary = {
        "total_sessions": len(sessions),
        "phase1_passed_count": sum(1 for s in sessions if s["phase1_passed"]),
        "phase2_passed_count": sum(1 for s in sessions if s["phase2_passed"]),
        "both_phases_passed_count": sum(1 for s in sessions if s["both_phases_passed"]),
        "parity_passed_count": sum(1 for s in sessions if s["parity"].get("parity_ok", False)),
        "parity_failed_count": sum(1 for s in sessions if not s["parity"].get("parity_ok", False)),
        "total_parity_mismatches": sum(len(s["parity"].get("mismatches") or []) for s in sessions),
        "total_aice_errors": sum(int(s["aice_errors_total"]) for s in sessions),
        "total_telemetry_errors": sum(int(s["errors_telemetry"]["non_benign_count"]) for s in sessions),
        "total_stream_aice_failures": sum(int(s["triage"]["stream_aice_failure_count"]) for s in sessions),
        "total_syntax_firewall_blocks": sum(int(s["syntax_firewall_blocks"]) for s in sessions),
        "total_spills": sum(int(s["triage"]["spill_count"]) for s in sessions),
        "total_output_txt_spills": sum(int(s["triage"]["output_txt_spill_count"]) for s in sessions),
        "total_aice_mcp_spills": sum(int(s["triage"].get("aice_mcp_spills", 0)) for s in sessions),
        "total_aice_mcp_output_txt_spills": sum(
            int(s["triage"].get("aice_mcp_output_txt_spills", 0)) for s in sessions
        ),
        "total_duplicate_reads": sum(int(s["triage"]["duplicate_read_count"]) for s in sessions),
        "total_post_read_outlines": sum(int(s["triage"]["post_read_outline_count"]) for s in sessions),
        "total_uncached_spikes": sum(int(s["triage"]["uncached_spike_count"]) for s in sessions),
        "total_ir_expansions": sum(int(s["gains"]["ir_expansion_count"]) for s in sessions),
        "total_native_cl100k": total_native_cl100k,
        "total_aice_cl100k": total_aice_cl100k,
        "overall_token_savings_pct": overall_savings_pct,
        "total_repair_turns": sum(int(s["repair_attribution"]["total_repair_turns"]) for s in sessions),
        "total_aice_caused_repair_turns": sum(int(s["repair_attribution"]["aice_caused_repair_turns"]) for s in sessions),
        "total_logic_or_build_repair_turns": sum(int(s["repair_attribution"]["logic_or_build_repair_turns"]) for s in sessions),
        "total_isolation_violations": sum(int(s["isolation"]["isolation_violations"]) for s in sessions),
        "total_unlogged_bypasses": sum(int(s["isolation"]["unlogged_bypasses"]) for s in sessions),
        "total_billable_quota_Q": round(sum(quotas), 2),
        "median_billable_quota_Q": round(float(statistics.median(quotas)), 2) if quotas else 0.0,
        "overall_aice_latency": compute_latency_stats(all_aice_latencies),
        "overall_latency_by_tool": {
            k: compute_latency_stats(v) for k, v in sorted(all_aice_by_tool.items())
        },
    }

    worst_targets = _compute_worst_individual_targets(sessions)
    deduplicated_candidates = _deduplicate_bug_candidates(all_candidates)

    summary_json_path = reports_dir / "summary.json"
    heatmap_md_path = reports_dir / "bottleneck_heatmap.md"
    candidates_md_path = reports_dir / "aice_bug_candidates.md"

    generated_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    summary: dict[str, Any] = {
        "arena_root": str(root),
        "aice_bin": str(bin_path),
        "generated_at": generated_at,
        "matrix_summary": matrix_summary,
        "conversation_id_duplicates": conversation_id_duplicates,
        "conversation_id_audit": conversation_id_audit,
        "worst_individual_targets": worst_targets,
        "error_taxonomy": {
            "by_category": dict(sorted(err_by_cat.items())),
            "by_extension": dict(sorted(err_by_ext.items())),
            "by_operation": dict(sorted(err_by_op.items())),
            "by_surface": dict(sorted(err_by_surf.items())),
            "fallback_reasons": dict(sorted(fb_reasons_total.items())),
        },
        "skipped_targets": resolved_skipped,
        "deduplicated_bug_candidates": deduplicated_candidates,
        "ranked_run_ids": [s["run_id"] for s in ranked_sessions],
        "sessions": sessions,
        "report_paths": {
            "summary_json": str(summary_json_path),
            "bottleneck_heatmap_md": str(heatmap_md_path),
            "aice_bug_candidates_md": str(candidates_md_path),
        },
    }

    render_ctx = {**summary, "_ranked_sessions": ranked_sessions}
    heatmap_md = _render_bottleneck_heatmap_md(render_ctx)
    candidates_md = _render_bug_candidates_md(summary)

    summary_json_path.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    heatmap_md_path.write_text(heatmap_md, encoding="utf-8")
    candidates_md_path.write_text(candidates_md, encoding="utf-8")

    return summary


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Analyze an AICE Polyglot Stress Arena root directory.")
    parser.add_argument("arena_root", type=Path, help="Path to <arena_root> containing meta/*/session_result.json")
    parser.add_argument("--bin", dest="aice_bin", type=str, default=None, help="Explicit path to aice binary")
    args = parser.parse_args(argv)

    aice_bin = resolve_aice_bin(args.aice_bin)
    summary = analyze_arena(args.arena_root, aice_bin)
    ms = summary["matrix_summary"]
    print(
        f"Analyzed {ms['total_sessions']} sessions "
        f"(both_passed={ms['both_phases_passed_count']}, parity_ok={ms['parity_passed_count']}, "
        f"bug_candidates={len(summary['deduplicated_bug_candidates'])}, "
        f"cid_duplicates={len(summary['conversation_id_duplicates'])})"
    )
    print(f"Reports written to {args.arena_root / 'reports'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
