"""Unique-session multi-turn `agy` driver and external tool-latency extractor for Stress Arena.

Reuses `benchmarks/runner/*` primitives verbatim without modifying `benchmarks/runner/*`
or `crates/*`. Enforces one unique, non-drifting `conversation_id` across Phase 1 build/repair,
the `phase1-verified` git checkpoint, and Phase 2 refactor/evolution + repair.
"""
from __future__ import annotations

import contextlib
import json
import os
import re
import secrets
import selectors
import signal
import subprocess
import sys
import threading
import time
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import TYPE_CHECKING, Any

_REPO_ROOT = Path(__file__).resolve().parents[2]
_RUNNER_DIR = Path(__file__).resolve().parents[1] / "runner"
for _p in (str(_REPO_ROOT), str(_RUNNER_DIR)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from benchmarks.runner.arms import (  # noqa: E402
    ArmProvisionResult,
    McpStateGuard,
    provision_arm_workspace,
)
from benchmarks.runner.bpe_meter import ExactBpeMeter  # noqa: E402
from benchmarks.runner.config import (  # noqa: E402
    PINNED_MODEL,
    compute_billable_quota,
    resolve_aice_bin,
)
from benchmarks.runner.gemini_driver import (  # noqa: E402
    _extract_aice_subcommands,
    _extract_error_text,
    _output_indicates_failure,
    parse_stream_and_audit,
)
from benchmarks.runner.parity import (  # noqa: E402
    find_real_agy_transcript,
    prepare_session_transcripts_dir,
)

if TYPE_CHECKING:
    from benchmarks.stress_arena.matrix import TargetDef
    from benchmarks.stress_arena.oracles import OracleVerdict
    from benchmarks.stress_arena.specs import RosettaSpec

try:
    from benchmarks.stress_arena.oracles import run_oracle
except ImportError:
    run_oracle = None  # type: ignore[assignment]

__all__ = [
    "ConversationResumeBackend",
    "ProgramSessionResult",
    "RawTurnOutput",
    "SessionInvariantError",
    "SessionTurnRecord",
    "StreamJsonPersistentBackend",
    "build_isolated_subprocess_env",
    "extract_tool_latencies_from_stream",
    "find_host_telemetry_leaks",
    "init_arena_git_repo",
    "probe_conversation_resume",
    "run_program_session",
    "snapshot_telemetry_offsets",
    "validate_conversation_id",
]

_ARENA_GIT_EXCLUDE_PATTERNS: tuple[str, ...] = (
    "target/",
    "bin/",
    "obj/",
    "build/",
    "dist/",
    "node_modules/",
    "__pycache__/",
    "*.o",
    "*.class",
    ".pytest_cache/",
)

_TERMINAL_TOOL_STATES = frozenset({"DONE", "ERROR", "INVALID", "FAILED", "CANCELLED", "CANCELED"})
_FAILED_TOOL_STATES = frozenset({"ERROR", "INVALID", "FAILED"})
_VALID_BACKENDS = frozenset({"conversation_resume", "stream_json_persistent"})
_MCP_ENABLED_ARMS = frozenset({"gemini_aice_mcp", "gemini_aice_both"})


class SessionInvariantError(RuntimeError):
    """Raised immediately on empty, duplicate, or mid-session drifting conversation_id."""


def validate_conversation_id(
    observed_id: str,
    *,
    expected_id: str | None,
    seen_conversation_ids: set[str],
    lock: threading.Lock | None = None,
) -> str:
    """Validate uniqueness on Turn 1 and zero-drift on Turn >= 2.

    Raises `SessionInvariantError` immediately if `observed_id` is empty, already present
    in `seen_conversation_ids` on Turn 1, or differs from `expected_id` on Turn >= 2.
    """
    cid = observed_id.strip() if isinstance(observed_id, str) else str(observed_id or "").strip()
    if not cid:
        raise SessionInvariantError("Empty conversation_id")

    if expected_id is None:
        if lock is not None:
            with lock:
                if cid in seen_conversation_ids:
                    raise SessionInvariantError(f"Duplicate conversation_id: {cid}")
                seen_conversation_ids.add(cid)
        else:
            if cid in seen_conversation_ids:
                raise SessionInvariantError(f"Duplicate conversation_id: {cid}")
            seen_conversation_ids.add(cid)
        return cid

    expected_clean = expected_id.strip()
    if cid != expected_clean:
        raise SessionInvariantError(
            f"Conversation ID drift: expected {expected_clean}, got {cid}"
        )
    return cid


def _parse_step_index(raw: Any) -> int | None:
    if isinstance(raw, bool) or raw is None:
        return None
    if isinstance(raw, int):
        return raw
    if isinstance(raw, str):
        s = raw.strip()
        if s.isdigit():
            return int(s)
    return None


def _parse_timestamp_seconds(raw: Any) -> float | None:
    if raw is None or isinstance(raw, bool):
        return None
    if isinstance(raw, (int, float)):
        val = float(raw)
        if val > 1e12:
            return val / 1000.0
        return val
    if isinstance(raw, str):
        s = raw.strip()
        if not s:
            return None
        try:
            val = float(s)
            return val / 1000.0 if val > 1e12 else val
        except ValueError:
            pass
        try:
            iso = s[:-1] + "+00:00" if s.endswith("Z") else s
            return datetime.fromisoformat(iso).timestamp()
        except ValueError:
            return None
    return None


def _extract_event_json_ts(ev: dict[str, Any], su: dict[str, Any], tinfo: dict[str, Any]) -> float | None:
    for container in (tinfo, su, ev):
        for key in ("timestamp", "ts", "timestamp_ms", "updated_at", "created_at"):
            if key in container:
                parsed = _parse_timestamp_seconds(container.get(key))
                if parsed is not None:
                    return parsed
    return None


def _extract_explicit_duration_ms(
    ev: dict[str, Any],
    su: dict[str, Any],
    tinfo: dict[str, Any],
    start_json_ts: float | None,
) -> float | None:
    for container in (tinfo, su, ev):
        raw_ms = container.get("duration_ms")
        if isinstance(raw_ms, (int, float)) and not isinstance(raw_ms, bool) and raw_ms >= 0:
            return float(raw_ms)
        for sec_key in ("duration_seconds", "duration_s", "elapsed_seconds"):
            raw_s = container.get(sec_key)
            if isinstance(raw_s, (int, float)) and not isinstance(raw_s, bool) and raw_s >= 0:
                return float(raw_s) * 1000.0

    for container in (tinfo, su, ev):
        start_val = None
        for sk in ("started_at", "start_time", "start_ts", "start_timestamp"):
            if sk in container:
                start_val = _parse_timestamp_seconds(container.get(sk))
                if start_val is not None:
                    break
        end_val = None
        for ek in ("ended_at", "completed_at", "end_time", "end_ts", "end_timestamp", "timestamp", "ts"):
            if ek in container:
                end_val = _parse_timestamp_seconds(container.get(ek))
                if end_val is not None:
                    break
        if start_val is not None and end_val is not None and end_val >= start_val:
            return (end_val - start_val) * 1000.0

    if start_json_ts is not None:
        end_json_ts = _extract_event_json_ts(ev, su, tinfo)
        if end_json_ts is not None and end_json_ts >= start_json_ts:
            return (end_json_ts - start_json_ts) * 1000.0

    return None


def _normalize_params(raw_params: Any) -> dict[str, Any]:
    if isinstance(raw_params, dict):
        return raw_params
    if isinstance(raw_params, str):
        try:
            parsed = json.loads(raw_params)
            if isinstance(parsed, dict):
                return parsed
        except Exception:
            pass
    return {}


def _classify_tool_and_subcmd(tname: str, params: dict[str, Any]) -> tuple[str, str]:
    if tname in ("aice_read", "aice_splice"):
        return tname, ""
    if tname == "call_mcp_tool":
        server = str(params.get("ServerName") or "").strip('"').lower()
        mcp_tool = str(params.get("ToolName") or "").strip('"')
        if server == "aice":
            return (mcp_tool or "aice_unknown"), ""
        return "call_mcp_tool", mcp_tool
    if tname == "run_command":
        cmd = str(params.get("CommandLine") or "")
        aice_subs = _extract_aice_subcommands(cmd)
        if aice_subs:
            return "aice_cli", aice_subs[0]
        return "run_command", ""
    return tname, ""


def extract_tool_latencies_from_stream(
    stream_events_with_ts: list[tuple[float, str]],
) -> list[dict[str, Any]]:
    """Extract per-tool wall-clock latency records from `(monotonic_s, raw_jsonl_line)` pairs.

    Prefers monotonic wall-clock deltas `(end_ts - start_ts) * 1000.0` measured externally
    during line-streaming `subprocess.Popen`, falling back to previous-event timestamps or
    explicit JSON durations/timestamps when a start event or distinct wall delta is absent.
    """
    records: list[dict[str, Any]] = []
    active_by_key: dict[tuple[str, Any], tuple[float, float | None]] = {}
    active_stack: list[tuple[str, float, float | None]] = []
    prev_event_ts: float | None = None

    for ts, raw_line in stream_events_with_ts:
        s = raw_line.strip()
        if not s.startswith("{"):
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        if not isinstance(ev, dict):
            continue

        if ev.get("event") == "step_update":
            su = ev.get("step_update") or {}
            if not isinstance(su, dict):
                prev_event_ts = ts
                continue
            stype = str(su.get("step_type") or "").strip().lower()
            state = str(su.get("state") or "").strip().upper()

            if stype == "tool":
                tinfo = su.get("tool_info") or {}
                if not isinstance(tinfo, dict):
                    tinfo = {}
                tname = str(su.get("tool_name") or tinfo.get("name") or "unknown")
                params = _normalize_params(tinfo.get("parameters"))
                step_idx = _parse_step_index(su.get("step_index"))
                call_id = (
                    su.get("tool_call_id")
                    or tinfo.get("tool_call_id")
                    or tinfo.get("call_id")
                    or su.get("call_id")
                )
                key: tuple[str, Any] | None = None
                if call_id is not None and str(call_id).strip():
                    key = ("id", str(call_id).strip())
                elif step_idx is not None:
                    key = ("step", step_idx)

                json_ts = _extract_event_json_ts(ev, su, tinfo)

                if state not in _TERMINAL_TOOL_STATES:
                    if key is not None:
                        if key not in active_by_key:
                            active_by_key[key] = (ts, json_ts)
                    else:
                        active_stack.append((tname, ts, json_ts))
                else:
                    start_mono_ts: float | None = None
                    start_json_ts: float | None = None
                    if key is not None and key in active_by_key:
                        start_mono_ts, start_json_ts = active_by_key.pop(key)
                    elif key is None and active_stack:
                        match_pos: int | None = None
                        for idx in range(len(active_stack) - 1, -1, -1):
                            if active_stack[idx][0] == tname:
                                match_pos = idx
                                break
                        popped = active_stack.pop(match_pos if match_pos is not None else -1)
                        start_mono_ts, start_json_ts = popped[1], popped[2]

                    explicit_ms = _extract_explicit_duration_ms(ev, su, tinfo, start_json_ts)
                    if start_mono_ts is not None:
                        mono_ms = max(0.0, (ts - start_mono_ts) * 1000.0)
                        if mono_ms > 0.0:
                            duration_ms = mono_ms
                        elif explicit_ms is not None:
                            duration_ms = explicit_ms
                        else:
                            duration_ms = 0.0
                    else:
                        fallback_ms = (
                            (ts - prev_event_ts) * 1000.0
                            if (prev_event_ts is not None and ts >= prev_event_ts)
                            else None
                        )
                        if fallback_ms is not None and fallback_ms > 0.0:
                            duration_ms = fallback_ms
                        elif explicit_ms is not None:
                            duration_ms = explicit_ms
                        else:
                            duration_ms = 0.0

                    out_txt = str(tinfo.get("output") or "")
                    err_txt = _extract_error_text(tinfo)
                    failed = (state in _FAILED_TOOL_STATES) or _output_indicates_failure(
                        tname, out_txt, err_txt
                    )
                    tool_label, subcmd = _classify_tool_and_subcmd(tname, params)
                    records.append({
                        "tool": tool_label,
                        "subcmd": subcmd,
                        "duration_ms": round(duration_ms, 2),
                        "failed": bool(failed),
                        "out_bytes": len(out_txt.encode("utf-8")),
                        "step_index": step_idx,
                    })

        prev_event_ts = ts

    return records


def _extract_conversation_id_from_stream(stream_lines: list[str]) -> str:
    """Extract conversation_id from a turn's stream and fail fast on intra-turn drift."""
    observed = ""
    for line in stream_lines:
        s = line.strip()
        if not s.startswith("{") or "conversation_id" not in s:
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        if not isinstance(ev, dict):
            continue
        candidates = (
            ev.get("conversation_id"),
            (ev.get("result") or {}).get("conversation_id") if isinstance(ev.get("result"), dict) else None,
            (ev.get("step_update") or {}).get("conversation_id") if isinstance(ev.get("step_update"), dict) else None,
            (ev.get("init") or {}).get("conversation_id") if isinstance(ev.get("init"), dict) else None,
        )
        for cand in candidates:
            if not cand:
                continue
            cid = str(cand).strip()
            if not cid:
                continue
            if not observed:
                observed = cid
            elif cid != observed:
                raise SessionInvariantError(
                    f"Conversation ID drift: expected {observed}, got {cid}"
                )
    return observed


def _extract_response_text_from_stream(stream_lines: list[str]) -> str:
    """Collect final assistant response text from `result.response` and `agent_response` steps."""
    parts: list[str] = []
    result_response = ""
    for line in stream_lines:
        s = line.strip()
        if not s.startswith("{"):
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        if not isinstance(ev, dict):
            continue
        kind = ev.get("event")
        if kind == "result":
            res = ev.get("result") or {}
            if isinstance(res, dict):
                txt = res.get("response") or res.get("text") or ""
                if isinstance(txt, str) and txt.strip():
                    result_response = txt
        elif kind == "step_update":
            su = ev.get("step_update") or {}
            if isinstance(su, dict) and su.get("step_type") == "agent_response":
                for key in ("text_delta", "text", "content"):
                    val = su.get(key)
                    if isinstance(val, str) and val:
                        parts.append(val)
    if result_response:
        return result_response + ("\n" + "".join(parts) if parts else "")
    return "".join(parts)


@dataclass
class RawTurnOutput:
    """Low-level captured output of a single `agy` turn invocation."""

    events_with_ts: list[tuple[float, str]]
    stderr_text: str
    wall_ms: float
    timed_out: bool
    returncode: int | None

    @property
    def lines(self) -> list[str]:
        return [ln for _, ln in self.events_with_ts]


@dataclass
class SessionTurnRecord:
    """Structured record of one completed agent turn + black-box oracle evaluation."""

    turn_index: int
    phase: int
    conversation_id: str
    wall_ms: float
    timed_out: bool
    stream_path: str
    parsed_stream: dict[str, Any]
    tool_latencies: list[dict[str, Any]]
    oracle_verdict: dict[str, Any]

    def to_dict(self) -> dict[str, Any]:
        return {
            "turn_index": self.turn_index,
            "phase": self.phase,
            "conversation_id": self.conversation_id,
            "wall_ms": self.wall_ms,
            "timed_out": self.timed_out,
            "stream_path": self.stream_path,
            "parsed_stream": self.parsed_stream,
            "tool_latencies": self.tool_latencies,
            "oracle_verdict": self.oracle_verdict,
        }


@dataclass
class ProgramSessionResult:
    """Complete multi-turn Phase 1 + Phase 2 session artifact for one target x spec x arm."""

    run_id: str
    target_id: str
    spec_id: str
    arm: str
    model: str
    backend: str
    conversation_id: str
    program_dir: str
    meta_dir: str
    telemetry_dir: str
    transcripts_dir: str
    isolated_home: str | None
    phase1_passed: bool
    phase2_passed: bool
    phase1_commit: str | None
    phase2_diff_stat: str
    turns: list[SessionTurnRecord]
    combined_parsed_stream: dict[str, Any]
    total_wall_ms: float
    error: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "run_id": self.run_id,
            "target_id": self.target_id,
            "spec_id": self.spec_id,
            "arm": self.arm,
            "model": self.model,
            "backend": self.backend,
            "conversation_id": self.conversation_id,
            "program_dir": self.program_dir,
            "meta_dir": self.meta_dir,
            "telemetry_dir": self.telemetry_dir,
            "transcripts_dir": self.transcripts_dir,
            "isolated_home": self.isolated_home,
            "phase1_passed": self.phase1_passed,
            "phase2_passed": self.phase2_passed,
            "phase1_commit": self.phase1_commit,
            "phase2_diff_stat": self.phase2_diff_stat,
            "turns": [t.to_dict() for t in self.turns],
            "combined_parsed_stream": self.combined_parsed_stream,
            "total_wall_ms": self.total_wall_ms,
            "error": self.error,
        }

    def save(self, path: Path) -> None:
        dest = Path(path)
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_name(f".{dest.name}.tmp.{os.getpid()}.{time.time_ns()}")
        payload = json.dumps(self.to_dict(), indent=2) + "\n"
        try:
            tmp.write_text(payload, encoding="utf-8")
            os.replace(tmp, dest)
        finally:
            if tmp.exists():
                tmp.unlink(missing_ok=True)


def _terminate_process_group(proc: subprocess.Popen[bytes], grace_s: float = 2.0) -> None:
    if proc.poll() is None:
        try:
            os.killpg(proc.pid, signal.SIGTERM)
        except (ProcessLookupError, PermissionError, OSError):
            with contextlib.suppress(OSError):
                proc.terminate()
        try:
            proc.wait(timeout=grace_s)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError, OSError):
                with contextlib.suppress(OSError):
                    proc.kill()
            with contextlib.suppress(subprocess.TimeoutExpired):
                proc.wait(timeout=2.0)
    else:
        # Reap any leaked background children that may still hold stdio open
        with contextlib.suppress(ProcessLookupError, PermissionError, OSError):
            os.killpg(proc.pid, signal.SIGKILL)


def _is_result_event_line(line: str) -> bool:
    s = line.strip()
    if not s.startswith("{") or '"result"' not in s:
        return False
    try:
        ev = json.loads(s)
        return isinstance(ev, dict) and ev.get("event") == "result"
    except Exception:
        return False


def _drain_complete_lines(buf: bytearray, ts: float) -> list[tuple[float, str]]:
    extracted: list[tuple[float, str]] = []
    while True:
        nl_pos = buf.find(b"\n")
        if nl_pos < 0:
            break
        raw = bytes(buf[:nl_pos])
        del buf[: nl_pos + 1]
        text = raw.decode("utf-8", errors="replace").rstrip("\r")
        extracted.append((ts, text))
    return extracted


def _drain_lines_until_result(buf: bytearray, ts: float) -> tuple[list[tuple[float, str]], bool]:
    """Drain complete NDJSON lines one at a time, stopping right after a `result` event."""
    extracted: list[tuple[float, str]] = []
    while True:
        nl_pos = buf.find(b"\n")
        if nl_pos < 0:
            return extracted, False
        raw = bytes(buf[:nl_pos])
        del buf[: nl_pos + 1]
        text = raw.decode("utf-8", errors="replace").rstrip("\r")
        extracted.append((ts, text))
        if _is_result_event_line(text):
            return extracted, True


class ConversationResumeBackend:
    """Primary multi-turn backend using `agy --print` (Turn 1) and `agy --conversation <id>` (Turn >= 2)."""

    backend_name = "conversation_resume"

    def __init__(
        self,
        workspace: Path,
        env: dict[str, str],
        *,
        model: str = PINNED_MODEL,
        agy_bin: str = "agy",
    ) -> None:
        self.workspace = Path(workspace)
        self.env = dict(env)
        self.model = model
        self.agy_bin = agy_bin

    def __enter__(self) -> ConversationResumeBackend:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def close(self) -> None:
        pass

    def build_command(self, prompt: str, conversation_id: str | None) -> list[str]:
        cmd = [self.agy_bin]
        if conversation_id:
            cmd.extend(["--conversation", conversation_id])
        cmd.extend([
            "--print",
            prompt,
            "--model",
            self.model,
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
            "--dangerously-skip-permissions",
        ])
        return cmd

    def run_turn(
        self,
        prompt: str,
        conversation_id: str | None,
        timeout_s: int,
    ) -> RawTurnOutput:
        cmd = self.build_command(prompt, conversation_id)
        t0 = time.monotonic()
        deadline = t0 + max(1.0, float(timeout_s))
        proc = subprocess.Popen(
            cmd,
            cwd=self.workspace,
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
            start_new_session=True,
        )
        assert proc.stdout is not None and proc.stderr is not None
        out_fd = proc.stdout.fileno()
        err_fd = proc.stderr.fileno()
        os.set_blocking(out_fd, False)
        os.set_blocking(err_fd, False)

        sel = selectors.DefaultSelector()
        sel.register(out_fd, selectors.EVENT_READ, data="stdout")
        sel.register(err_fd, selectors.EVENT_READ, data="stderr")

        stdout_buf = bytearray()
        stderr_chunks: list[bytes] = []
        events_with_ts: list[tuple[float, str]] = []
        timed_out = False
        saw_result = False
        post_result_exit_at: float | None = None

        try:
            while sel.get_map():
                now = time.monotonic()
                remaining = deadline - now
                if remaining <= 0:
                    timed_out = True
                    _terminate_process_group(proc)
                    break

                if saw_result and proc.poll() is not None:
                    if post_result_exit_at is None:
                        post_result_exit_at = now
                    elif (now - post_result_exit_at) >= 0.25:
                        _terminate_process_group(proc)
                        break

                poll_timeout = min(remaining, 0.25)
                try:
                    ready = sel.select(timeout=poll_timeout)
                except InterruptedError:
                    continue

                if not ready:
                    if proc.poll() is not None and saw_result:
                        if post_result_exit_at is None:
                            post_result_exit_at = time.monotonic()
                    continue

                for key, _ in ready:
                    fd = key.fd
                    stream_kind = key.data
                    while True:
                        try:
                            chunk = os.read(fd, 65536)
                        except BlockingIOError:
                            break
                        except OSError:
                            chunk = b""

                        if not chunk:
                            sel.unregister(fd)
                            break

                        read_ts = time.monotonic()
                        if stream_kind == "stdout":
                            stdout_buf.extend(chunk)
                            new_lines = _drain_complete_lines(stdout_buf, read_ts)
                            for ts_ln, ln in new_lines:
                                events_with_ts.append((ts_ln, ln))
                                if _is_result_event_line(ln):
                                    saw_result = True
                        else:
                            stderr_chunks.append(chunk)
        finally:
            sel.close()
            if stdout_buf:
                trailing = bytes(stdout_buf).decode("utf-8", errors="replace").rstrip("\r")
                if trailing:
                    events_with_ts.append((time.monotonic(), trailing))
            if proc.poll() is None:
                _terminate_process_group(proc)
            else:
                with contextlib.suppress(subprocess.TimeoutExpired):
                    proc.wait(timeout=2.0)
            with contextlib.suppress(OSError):
                proc.stdout.close()
            with contextlib.suppress(OSError):
                proc.stderr.close()

        wall_ms = round((time.monotonic() - t0) * 1000.0, 2)
        stderr_text = b"".join(stderr_chunks).decode("utf-8", errors="replace")
        return RawTurnOutput(
            events_with_ts=events_with_ts,
            stderr_text=stderr_text,
            wall_ms=wall_ms,
            timed_out=timed_out,
            returncode=proc.returncode,
        )


class StreamJsonPersistentBackend:
    """Fallback persistent backend using `agy --input-format stream-json --output-format stream-json`."""

    backend_name = "stream_json_persistent"

    def __init__(
        self,
        workspace: Path,
        env: dict[str, str],
        *,
        model: str = PINNED_MODEL,
        agy_bin: str = "agy",
    ) -> None:
        self.workspace = Path(workspace)
        self.env = dict(env)
        self.model = model
        self.agy_bin = agy_bin
        self._proc: subprocess.Popen[bytes] | None = None
        self._sel: selectors.BaseSelector | None = None
        self._out_fd: int | None = None
        self._err_fd: int | None = None
        self._stdout_buf = bytearray()

    def build_command(self) -> list[str]:
        return [
            self.agy_bin,
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--model",
            self.model,
            "--disable-slash-commands",
            "--dangerously-skip-permissions",
        ]

    @staticmethod
    def format_user_message(prompt: str) -> bytes:
        payload = {
            "event": "user",
            "message": {"role": "user", "content": prompt},
        }
        return (json.dumps(payload, ensure_ascii=False) + "\n").encode("utf-8")

    def _ensure_started(self) -> None:
        if self._proc is not None:
            return
        proc = subprocess.Popen(
            self.build_command(),
            cwd=self.workspace,
            env=self.env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
            start_new_session=True,
        )
        assert proc.stdin is not None and proc.stdout is not None and proc.stderr is not None
        out_fd = proc.stdout.fileno()
        err_fd = proc.stderr.fileno()
        os.set_blocking(out_fd, False)
        os.set_blocking(err_fd, False)
        sel = selectors.DefaultSelector()
        sel.register(out_fd, selectors.EVENT_READ, data="stdout")
        sel.register(err_fd, selectors.EVENT_READ, data="stderr")
        self._proc = proc
        self._sel = sel
        self._out_fd = out_fd
        self._err_fd = err_fd
        self._stdout_buf = bytearray()

    def __enter__(self) -> StreamJsonPersistentBackend:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def close(self) -> None:
        proc = self._proc
        sel = self._sel
        self._proc = None
        self._sel = None
        self._out_fd = None
        self._err_fd = None
        if sel is not None:
            with contextlib.suppress(Exception):
                sel.close()
        if proc is None:
            return
        if proc.stdin is not None:
            with contextlib.suppress(OSError):
                proc.stdin.close()
        try:
            proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            _terminate_process_group(proc)
        if proc.stdout is not None:
            with contextlib.suppress(OSError):
                proc.stdout.close()
        if proc.stderr is not None:
            with contextlib.suppress(OSError):
                proc.stderr.close()

    def run_turn(
        self,
        prompt: str,
        conversation_id: str | None,
        timeout_s: int,
    ) -> RawTurnOutput:
        del conversation_id  # Persistent process retains conversation across turns
        self._ensure_started()
        assert self._proc is not None and self._sel is not None
        assert self._proc.stdin is not None

        if self._proc.poll() is not None:
            raise RuntimeError(
                f"StreamJsonPersistentBackend subprocess already exited (rc={self._proc.returncode})"
            )

        t0 = time.monotonic()
        deadline = t0 + max(1.0, float(timeout_s))
        msg_bytes = self.format_user_message(prompt)
        try:
            self._proc.stdin.write(msg_bytes)
            self._proc.stdin.flush()
        except BrokenPipeError as exc:
            raise RuntimeError("StreamJsonPersistentBackend stdin closed unexpectedly") from exc

        events_with_ts: list[tuple[float, str]] = []
        stderr_chunks: list[bytes] = []
        timed_out = False
        turn_complete = False

        # Flush any buffered lines (e.g., initial `init` event emitted before first write)
        pre_lines, turn_complete = _drain_lines_until_result(self._stdout_buf, time.monotonic())
        events_with_ts.extend(pre_lines)

        while not turn_complete and self._sel.get_map():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                timed_out = True
                _terminate_process_group(self._proc)
                break

            try:
                ready = self._sel.select(timeout=min(remaining, 0.25))
            except InterruptedError:
                continue

            if not ready:
                if self._proc.poll() is not None:
                    break
                continue

            for key, _ in ready:
                fd = key.fd
                stream_kind = key.data
                while True:
                    try:
                        chunk = os.read(fd, 65536)
                    except BlockingIOError:
                        break
                    except OSError:
                        chunk = b""

                    if not chunk:
                        with contextlib.suppress(KeyError, ValueError):
                            self._sel.unregister(fd)
                        if stream_kind == "stdout":
                            turn_complete = True
                        break

                    read_ts = time.monotonic()
                    if stream_kind == "stdout":
                        self._stdout_buf.extend(chunk)
                        new_lines, saw_res = _drain_lines_until_result(self._stdout_buf, read_ts)
                        events_with_ts.extend(new_lines)
                        if saw_res:
                            turn_complete = True
                            break
                    else:
                        stderr_chunks.append(chunk)
                if turn_complete:
                    break

        if timed_out:
            self.close()

        wall_ms = round((time.monotonic() - t0) * 1000.0, 2)
        stderr_text = b"".join(stderr_chunks).decode("utf-8", errors="replace")
        rc = self._proc.returncode if self._proc is not None else -1
        return RawTurnOutput(
            events_with_ts=events_with_ts,
            stderr_text=stderr_text,
            wall_ms=wall_ms,
            timed_out=timed_out,
            returncode=rc,
        )


def build_isolated_subprocess_env(
    arm_prov: ArmProvisionResult,
    aice_bin: Path,
) -> dict[str, str]:
    """Build isolated subprocess environment verbatim from `benchmarks/runner/gemini_driver.py:1081-1098`."""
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
    return env


def _run_git(cwd: Path, args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=30,
        check=check,
    )


def _ensure_arena_git_excludes(program_dir: Path) -> None:
    """Append standard build-artifact ignores idempotently to `.git/info/exclude`."""
    exclude_path = program_dir / ".git" / "info" / "exclude"
    exclude_path.parent.mkdir(parents=True, exist_ok=True)
    existing_text = exclude_path.read_text(encoding="utf-8", errors="replace") if exclude_path.is_file() else ""
    existing_lines = {ln.strip() for ln in existing_text.splitlines() if ln.strip()}
    missing = [pat for pat in _ARENA_GIT_EXCLUDE_PATTERNS if pat not in existing_lines]
    if not missing:
        return
    prefix = existing_text
    if prefix and not prefix.endswith("\n"):
        prefix += "\n"
    header = "# AICE Stress Arena build-artifact excludes\n"
    if header.strip() in existing_lines:
        header = ""
    exclude_path.write_text(prefix + header + "\n".join(missing) + "\n", encoding="utf-8")


def init_arena_git_repo(program_dir: Path) -> str:
    """Initialize a fresh git repo in `program_dir` with build excludes, author config, and empty commit."""
    program_dir.mkdir(parents=True, exist_ok=True)
    if not (program_dir / ".git").exists():
        _run_git(program_dir, ["init"])
    _ensure_arena_git_excludes(program_dir)
    _run_git(program_dir, ["config", "user.name", "AICE Stress Arena"])
    _run_git(program_dir, ["config", "user.email", "arena@aice.local"])
    head_check = _run_git(program_dir, ["rev-parse", "--verify", "HEAD"], check=False)
    if head_check.returncode != 0:
        _run_git(program_dir, ["commit", "--allow-empty", "-m", "arena-init"])
    return _run_git(program_dir, ["rev-parse", "HEAD"]).stdout.strip()


def snapshot_telemetry_offsets(root: Path) -> dict[str, int]:
    """Snapshot current byte sizes of all `.jsonl` files under `root` before a probe/test."""
    if not root.is_dir():
        return {}
    offsets: dict[str, int] = {}
    for p in sorted(root.rglob("*.jsonl")):
        if p.is_file():
            try:
                offsets[str(p.relative_to(root))] = p.stat().st_size
            except OSError:
                continue
    return offsets


def _collect_json_strings(obj: Any, out: list[str]) -> None:
    if isinstance(obj, str):
        if obj:
            out.append(obj)
    elif isinstance(obj, dict):
        for v in obj.values():
            _collect_json_strings(v, out)
    elif isinstance(obj, list):
        for item in obj:
            _collect_json_strings(item, out)


def find_host_telemetry_leaks(
    root: Path,
    before_offsets: dict[str, int],
    isolated_paths: list[Path | str] | tuple[Path | str, ...],
) -> list[str]:
    """Inspect ONLY newly appended bytes in `root/**/*.jsonl` since `before_offsets`.

    Tolerates concurrent unrelated `agy` sessions writing to host `routing.jsonl`,
    while failing if ANY newly appended line in `routing.jsonl`, `gains.jsonl`,
    `errors.jsonl`, or any other `.jsonl` references any isolated workspace path.
    """
    needles_set: set[str] = set()
    for raw_p in isolated_paths:
        s = str(raw_p).strip()
        if not s:
            continue
        p = Path(s)
        for cand in (s, str(p), str(p.resolve())):
            cleaned = cand.rstrip("/\\") if cand not in ("/", "\\") else cand
            if cleaned:
                needles_set.add(cleaned)
    if not needles_set:
        raise ValueError("isolated_paths must contain at least one non-empty path")

    if not root.is_dir():
        return []

    compiled = [
        (needle, re.compile(r"(?<![A-Za-z0-9_.-])" + re.escape(needle) + r"(?=$|[/\\'\"\s,:;\]\)\}])"))
        for needle in sorted(needles_set, key=len, reverse=True)
    ]

    leaks: list[str] = []
    for p in sorted(root.rglob("*.jsonl")):
        if not p.is_file():
            continue
        rel = str(p.relative_to(root))
        try:
            current_size = p.stat().st_size
        except OSError:
            continue
        prev_size = before_offsets.get(rel, 0)
        if current_size == prev_size and rel in before_offsets:
            continue
        start_offset = prev_size if current_size >= prev_size else 0
        try:
            with p.open("rb") as fh:
                fh.seek(start_offset)
                new_bytes = fh.read()
        except OSError:
            continue
        if not new_bytes:
            continue

        for raw_line in new_bytes.decode("utf-8", errors="replace").splitlines():
            line = raw_line.strip()
            if not line:
                continue
            strings_to_check: list[str] = [line]
            try:
                parsed = json.loads(line)
            except json.JSONDecodeError:
                parsed = None
            if parsed is not None:
                _collect_json_strings(parsed, strings_to_check)

            matched_needle: str | None = None
            for needle, pattern in compiled:
                if any(pattern.search(text) for text in strings_to_check):
                    matched_needle = needle
                    break
            if matched_needle is not None:
                leaks.append(f"{rel}: leaked record referencing {matched_needle}: {line[:240]}")

    return leaks


def probe_conversation_resume(
    tmp_root: Path,
    model: str = PINNED_MODEL,
    aice_bin: Path | None = None,
    turn_timeout_s: int = 120,
) -> dict[str, Any]:
    """Run a live 2-turn `agy --conversation` memory probe on an isolated temp git workspace."""
    probe_root = Path(tmp_root).resolve() / f"conv_resume_probe_{secrets.token_hex(4)}"
    ws = probe_root / "workspace"
    meta = probe_root / "meta"
    tel_dir = meta / "telemetry"
    iso_home = meta / "agent_home"
    tel_dir.mkdir(parents=True, exist_ok=True)
    iso_home.mkdir(parents=True, exist_ok=True)
    init_arena_git_repo(ws)

    resolved_bin: Path | None = aice_bin
    if resolved_bin is None:
        with contextlib.suppress(FileNotFoundError):
            resolved_bin = resolve_aice_bin()

    env = dict(os.environ)
    if resolved_bin is not None:
        env["PATH"] = f"{resolved_bin.parent}:{env.get('PATH', '')}"
        env["AICE_HOOK_BIN"] = str(resolved_bin)
    env["AICE_TELEMETRY_DIR"] = str(tel_dir)
    env["AICE_TELEMETRY_PATH"] = str(tel_dir / "gains.jsonl")
    env["AICE_ROUTING_TELEMETRY_PATH"] = str(tel_dir / "routing.jsonl")
    env["AICE_TELEMETRY_ERRORS_PATH"] = str(tel_dir / "errors.jsonl")
    env["AICE_AGENT_HOME"] = str(iso_home)

    host_tel_dir = Path.home() / ".aice" / "telemetry"
    host_tel_before = snapshot_telemetry_offsets(host_tel_dir)

    secret_token = f"ARENA_PROBE_{secrets.token_hex(6).upper()}"
    cid_t1 = ""
    cid_t2 = ""
    remembered = False
    details: list[str] = []

    with ConversationResumeBackend(ws, env, model=model) as backend:
        t1_prompt = (
            f"Session continuity probe. Remember this exact secret token for the next turn: {secret_token}\n"
            "Do NOT call any tools, do NOT run shell commands, and do NOT modify any files. "
            "Reply with ONLY: ACK"
        )
        raw1 = backend.run_turn(t1_prompt, conversation_id=None, timeout_s=turn_timeout_s)
        (meta / "turn_01.stream.jsonl").write_text(
            "\n".join(raw1.lines) + ("\n" if raw1.lines else ""),
            encoding="utf-8",
        )
        try:
            cid_t1 = _extract_conversation_id_from_stream(raw1.lines)
        except SessionInvariantError as exc:
            details.append(f"t1_invariant_err={exc}")

        if raw1.timed_out:
            details.append(f"t1_timed_out({raw1.wall_ms}ms)")
        if not cid_t1:
            details.append("t1_missing_conversation_id")
        else:
            t2_prompt = (
                "What was the exact ARENA_PROBE_* secret token I gave you in the previous turn? "
                "Do NOT call any tools or modify any files. Reply with ONLY that exact token."
            )
            raw2 = backend.run_turn(t2_prompt, conversation_id=cid_t1, timeout_s=turn_timeout_s)
            (meta / "turn_02.stream.jsonl").write_text(
                "\n".join(raw2.lines) + ("\n" if raw2.lines else ""),
                encoding="utf-8",
            )
            try:
                cid_t2 = _extract_conversation_id_from_stream(raw2.lines)
            except SessionInvariantError as exc:
                details.append(f"t2_invariant_err={exc}")
            if raw2.timed_out:
                details.append(f"t2_timed_out({raw2.wall_ms}ms)")
            resp2 = _extract_response_text_from_stream(raw2.lines)
            remembered = secret_token in resp2
            details.append(
                f"t1_ms={raw1.wall_ms}, t2_ms={raw2.wall_ms}, remembered={remembered}"
            )
            if not remembered:
                details.append(f"t2_response_snippet={resp2.strip()[:160]!r}")

    host_tel_leaks = find_host_telemetry_leaks(host_tel_dir, host_tel_before, [probe_root, ws])
    telemetry_isolated = (
        env.get("AICE_TELEMETRY_DIR") == str(tel_dir)
        and tel_dir.is_dir()
        and not host_tel_leaks
    )
    if not telemetry_isolated:
        if host_tel_leaks:
            details.append(f"host_telemetry_leaked({len(host_tel_leaks)}): {host_tel_leaks[0]}")
        else:
            details.append("host_telemetry_mutated_or_unisolated")

    same_id = bool(cid_t1 and cid_t2 and cid_t1 == cid_t2)
    supported = same_id and remembered and telemetry_isolated and ("timed_out" not in " ".join(details))
    return {
        "supported": supported,
        "conversation_id_t1": cid_t1,
        "conversation_id_t2": cid_t2,
        "remembered_token": remembered,
        "telemetry_isolated": telemetry_isolated,
        "detail": "; ".join(details) if details else "ok",
    }


def _step_fingerprint(su: dict[str, Any]) -> tuple[Any, ...] | None:
    step_idx = _parse_step_index(su.get("step_index"))
    if step_idx is None:
        return None
    stype = str(su.get("step_type") or "").strip().lower()
    if stype == "tool":
        tinfo = su.get("tool_info") or {}
        if not isinstance(tinfo, dict):
            tinfo = {}
        tname = str(su.get("tool_name") or tinfo.get("name") or "")
        params = _normalize_params(tinfo.get("parameters"))
        params_key = json.dumps(params, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        return (step_idx, "tool", tname, params_key)
    if stype == "agent_response":
        usage = su.get("usage")
        if isinstance(usage, dict) and usage:
            usage_key = json.dumps(usage, sort_keys=True, separators=(",", ":"))
            return (step_idx, "agent_response", usage_key)
        return None
    return None


def _filter_replayed_steps(
    events_with_ts: list[tuple[float, str]],
    prior_completed_fingerprints: set[tuple[Any, ...]],
) -> list[tuple[float, str]]:
    """Filter out exact replayed step_updates that already completed in an earlier turn."""
    fresh: list[tuple[float, str]] = []
    newly_completed: set[tuple[Any, ...]] = set()

    for ts, raw_line in events_with_ts:
        s = raw_line.strip()
        if not s.startswith("{"):
            fresh.append((ts, raw_line))
            continue
        try:
            ev = json.loads(s)
        except Exception:
            fresh.append((ts, raw_line))
            continue
        if isinstance(ev, dict) and ev.get("event") == "step_update":
            su = ev.get("step_update")
            if isinstance(su, dict):
                fp = _step_fingerprint(su)
                state = str(su.get("state") or "").strip().upper()
                if fp is not None and fp in prior_completed_fingerprints:
                    continue
                if fp is not None and state in _TERMINAL_TOOL_STATES:
                    newly_completed.add(fp)
        fresh.append((ts, raw_line))

    prior_completed_fingerprints.update(newly_completed)
    return fresh


def _reconcile_multiturn_provider_usage(
    combined_parsed: dict[str, Any],
    combined_lines: list[str],
    turns: list[SessionTurnRecord],
) -> None:
    """Prevent `parse_stream_and_audit`'s last-result overwrite from undercounting multi-turn quota."""
    if len(turns) <= 1:
        return

    step_in = 0
    step_cache = 0
    step_out = 0
    step_think = 0
    step_total = 0
    saw_step_usage = False

    for line in combined_lines:
        s = line.strip()
        if not s.startswith("{"):
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        if not isinstance(ev, dict) or ev.get("event") != "step_update":
            continue
        su = ev.get("step_update") or {}
        if not isinstance(su, dict):
            continue
        if su.get("step_type") == "agent_response" and str(su.get("state") or "").upper() == "DONE":
            u = su.get("usage")
            if isinstance(u, dict) and u:
                saw_step_usage = True
                step_in += int(u.get("input_tokens", 0) or 0)
                step_cache += int(u.get("cache_read_tokens", 0) or 0)
                step_out += int(u.get("output_tokens", 0) or 0)
                step_think += int(u.get("thinking_tokens", 0) or 0)
                step_total += int(u.get("total_tokens", 0) or 0)

    pu = combined_parsed.get("provider_usage")
    if not isinstance(pu, dict):
        return

    cur_sum = (
        int(pu.get("uncached_input_tokens", 0) or 0)
        + int(pu.get("cache_read_tokens", 0) or 0)
        + int(pu.get("output_tokens", 0) or 0)
    )

    if saw_step_usage and (step_in + step_cache + step_out) > cur_sum:
        pu["uncached_input_tokens"] = step_in
        pu["cache_read_tokens"] = step_cache
        pu["output_tokens"] = step_out
        pu["thinking_tokens"] = step_think
        pu["total_tokens"] = step_total or (step_in + step_out)
        pu["billable_quota_Q"] = compute_billable_quota(step_in, step_cache, step_out)
    elif not saw_step_usage:
        sum_in = sum(int((t.parsed_stream.get("provider_usage") or {}).get("uncached_input_tokens", 0) or 0) for t in turns)
        sum_cache = sum(int((t.parsed_stream.get("provider_usage") or {}).get("cache_read_tokens", 0) or 0) for t in turns)
        sum_out = sum(int((t.parsed_stream.get("provider_usage") or {}).get("output_tokens", 0) or 0) for t in turns)
        sum_think = sum(int((t.parsed_stream.get("provider_usage") or {}).get("thinking_tokens", 0) or 0) for t in turns)
        sum_total = sum(int((t.parsed_stream.get("provider_usage") or {}).get("total_tokens", 0) or 0) for t in turns)
        if (sum_in + sum_cache + sum_out) > cur_sum:
            pu["uncached_input_tokens"] = sum_in
            pu["cache_read_tokens"] = sum_cache
            pu["output_tokens"] = sum_out
            pu["thinking_tokens"] = sum_think
            pu["total_tokens"] = sum_total or (sum_in + sum_out)
            pu["billable_quota_Q"] = compute_billable_quota(sum_in, sum_cache, sum_out)


def _format_timeout_feedback(verdict: OracleVerdict) -> str:
    return (
        "The previous turn timed out before finishing. Continue from the current workspace state "
        "and resolve the remaining black-box oracle failures:\n\n"
        + verdict.format_feedback_prompt()
    )


def run_program_session(
    program_dir: Path,
    meta_dir: Path,
    spec: RosettaSpec,
    target: TargetDef,
    arm: str,
    model: str,
    aice_bin: Path,
    seen_conversation_ids: set[str],
    *,
    max_repair_turns: int = 5,
    turn_timeout_s: int = 600,
    backend: str = "conversation_resume",
    manage_mcp_guard: bool = False,
    seen_lock: threading.Lock | None = None,
    bpe_meter: ExactBpeMeter | None = None,
    agy_bin: str = "agy",
) -> ProgramSessionResult:
    """Execute one complete Phase 1 + Phase 2 program lifecycle under one unique conversation_id."""
    if backend not in _VALID_BACKENDS:
        raise ValueError(f"Unsupported backend {backend!r}; expected one of {sorted(_VALID_BACKENDS)}")
    if max_repair_turns < 0:
        raise ValueError(f"max_repair_turns must be >= 0, got {max_repair_turns}")

    oracle_fn = run_oracle
    if oracle_fn is None:
        from benchmarks.stress_arena.oracles import run_oracle as oracle_fn  # noqa: PLC0415

    session_t0 = time.monotonic()
    program_dir = Path(program_dir).resolve()
    meta_dir = Path(meta_dir).resolve()
    aice_bin = Path(aice_bin).resolve()
    turns_dir = meta_dir / "turns"
    turns_dir.mkdir(parents=True, exist_ok=True)

    run_id = f"{target.target_id}__{spec.spec_id}__{arm}"

    # 1. Fresh git repo in program_dir
    init_arena_git_repo(program_dir)

    # 2. Provision AICE / arm workspace verbatim
    bpe = bpe_meter if bpe_meter is not None else ExactBpeMeter(aice_bin)
    arm_prov = provision_arm_workspace(program_dir, meta_dir, arm, bpe, aice_bin=aice_bin)
    telemetry_dir = arm_prov.telemetry_dir or arm_prov.telemetry_path.parent
    routing_path = arm_prov.routing_telemetry_path or (telemetry_dir / "routing.jsonl")
    env = build_isolated_subprocess_env(arm_prov, aice_bin)

    active_conv_id: str | None = None
    turns: list[SessionTurnRecord] = []
    combined_lines: list[str] = []
    prior_completed_fingerprints: set[tuple[Any, ...]] = set()
    phase1_passed = False
    phase2_passed = False
    phase1_commit: str | None = None
    phase2_diff_stat = ""
    session_error: str | None = None
    last_turn_timed_out = False

    def _finalize_and_save(err_msg: str | None) -> ProgramSessionResult:
        combined_stream_path = meta_dir / "combined_stream.jsonl"
        combined_stream_path.write_text(
            "\n".join(combined_lines) + ("\n" if combined_lines else ""),
            encoding="utf-8",
        )
        transcripts_dir = prepare_session_transcripts_dir(
            program_dir,
            meta_dir,
            combined_lines,
            active_conv_id or "",
        )
        combined_parsed = parse_stream_and_audit(
            combined_lines,
            arm_prov.arm,
            arm_prov.audit_log_path,
            arm_prov.rule_card_bpe_cl100k,
            arm_prov.mcp_schema_bpe_cl100k,
            routing_log_path=routing_path,
            transcript_jsonl_path=find_real_agy_transcript(active_conv_id or ""),
        )
        _reconcile_multiturn_provider_usage(combined_parsed, combined_lines, turns)
        if active_conv_id and not combined_parsed.get("conversation_id"):
            combined_parsed["conversation_id"] = active_conv_id
        if last_turn_timed_out and not (phase1_passed and phase2_passed):
            combined_parsed["runner_status"] = "TIMEOUT"

        result = ProgramSessionResult(
            run_id=run_id,
            target_id=target.target_id,
            spec_id=spec.spec_id,
            arm=arm,
            model=model,
            backend=backend,
            conversation_id=active_conv_id or "",
            program_dir=str(program_dir),
            meta_dir=str(meta_dir),
            telemetry_dir=str(telemetry_dir),
            transcripts_dir=str(transcripts_dir),
            isolated_home=str(arm_prov.isolated_home) if arm_prov.isolated_home is not None else None,
            phase1_passed=phase1_passed,
            phase2_passed=phase2_passed,
            phase1_commit=phase1_commit,
            phase2_diff_stat=phase2_diff_stat,
            turns=turns,
            combined_parsed_stream=combined_parsed,
            total_wall_ms=round((time.monotonic() - session_t0) * 1000.0, 2),
            error=err_msg,
        )
        result.save(meta_dir / "session_result.json")
        return result

    try:
        with contextlib.ExitStack() as stack:
            if manage_mcp_guard:
                guard = stack.enter_context(McpStateGuard(aice_bin=aice_bin, isolate_global_rules=True))
                guard.set_aice_mcp(arm in _MCP_ENABLED_ARMS)

            if backend == "conversation_resume":
                session_backend: ConversationResumeBackend | StreamJsonPersistentBackend = stack.enter_context(
                    ConversationResumeBackend(program_dir, env, model=model, agy_bin=agy_bin)
                )
            else:
                session_backend = stack.enter_context(
                    StreamJsonPersistentBackend(program_dir, env, model=model, agy_bin=agy_bin)
                )

            def _execute_turn(phase: int, prompt: str) -> tuple[OracleVerdict, bool]:
                nonlocal active_conv_id, last_turn_timed_out
                turn_index = len(turns) + 1
                raw = session_backend.run_turn(
                    prompt,
                    conversation_id=active_conv_id,
                    timeout_s=turn_timeout_s,
                )
                last_turn_timed_out = raw.timed_out

                stream_path = turns_dir / f"turn_{turn_index:02d}_p{phase}.stream.jsonl"
                stream_path.write_text(
                    "\n".join(raw.lines) + ("\n" if raw.lines else ""),
                    encoding="utf-8",
                )
                if raw.stderr_text.strip():
                    stream_path.with_suffix(".stderr.txt").write_text(raw.stderr_text, encoding="utf-8")

                observed_cid = _extract_conversation_id_from_stream(raw.lines)
                validated_cid = validate_conversation_id(
                    observed_cid,
                    expected_id=active_conv_id,
                    seen_conversation_ids=seen_conversation_ids,
                    lock=seen_lock,
                )
                active_conv_id = validated_cid

                fresh_events = _filter_replayed_steps(raw.events_with_ts, prior_completed_fingerprints)
                fresh_lines = [ln for _, ln in fresh_events]
                combined_lines.extend(fresh_lines)

                tool_latencies = extract_tool_latencies_from_stream(fresh_events)
                turn_parsed = parse_stream_and_audit(
                    fresh_lines,
                    arm_prov.arm,
                    arm_prov.audit_log_path,
                    arm_prov.rule_card_bpe_cl100k,
                    arm_prov.mcp_schema_bpe_cl100k,
                    routing_log_path=routing_path,
                    transcript_jsonl_path=find_real_agy_transcript(active_conv_id),
                )
                if raw.timed_out:
                    turn_parsed["runner_status"] = "TIMEOUT"

                verdict = oracle_fn(spec.spec_id, target.target_id, program_dir, phase)
                turns.append(
                    SessionTurnRecord(
                        turn_index=turn_index,
                        phase=phase,
                        conversation_id=active_conv_id,
                        wall_ms=raw.wall_ms,
                        timed_out=raw.timed_out,
                        stream_path=str(stream_path),
                        parsed_stream=turn_parsed,
                        tool_latencies=tool_latencies,
                        oracle_verdict=verdict.to_dict(),
                    )
                )
                return verdict, raw.timed_out

            # Phase 1: Initial build + up to max_repair_turns repairs on ONE unique conversation_id
            p1_verdict, p1_timed_out = _execute_turn(phase=1, prompt=spec.render_phase1_prompt(target))
            phase1_passed = bool(p1_verdict.passed)
            p1_repairs = 0
            while not phase1_passed and p1_repairs < max_repair_turns:
                p1_repairs += 1
                fb = _format_timeout_feedback(p1_verdict) if p1_timed_out else p1_verdict.format_feedback_prompt()
                p1_verdict, p1_timed_out = _execute_turn(phase=1, prompt=fb)
                phase1_passed = bool(p1_verdict.passed)

            if phase1_passed:
                # Git checkpoint for verified Phase 1 state
                _run_git(program_dir, ["add", "-A"])
                _run_git(program_dir, ["commit", "--allow-empty", "-m", "phase1-verified"])
                phase1_commit = _run_git(program_dir, ["rev-parse", "HEAD"]).stdout.strip()

                # Phase 2: Evolution/refactor + up to max_repair_turns repairs on SAME conversation_id
                p2_verdict, p2_timed_out = _execute_turn(phase=2, prompt=spec.render_phase2_prompt(target))
                phase2_passed = bool(p2_verdict.passed)
                p2_repairs = 0
                while not phase2_passed and p2_repairs < max_repair_turns:
                    p2_repairs += 1
                    fb = _format_timeout_feedback(p2_verdict) if p2_timed_out else p2_verdict.format_feedback_prompt()
                    p2_verdict, p2_timed_out = _execute_turn(phase=2, prompt=fb)
                    phase2_passed = bool(p2_verdict.passed)

                # Commit final Phase 2 workspace changes so `git diff --stat <phase1_commit>..HEAD` captures all changes
                _run_git(program_dir, ["add", "-A"])
                p2_msg = "phase2-verified" if phase2_passed else "phase2-attempted"
                _run_git(program_dir, ["commit", "--allow-empty", "-m", p2_msg])
                phase2_diff_stat = _run_git(
                    program_dir,
                    ["diff", "--stat", f"{phase1_commit}..HEAD"],
                ).stdout.strip()
    except Exception as exc:
        session_error = str(exc) or type(exc).__name__
        with contextlib.suppress(Exception):
            _finalize_and_save(session_error)
        raise

    return _finalize_and_save(session_error)
