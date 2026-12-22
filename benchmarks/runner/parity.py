"""Post-hoc 1:1 parity verification between live `stream.jsonl` and `aice doctor/gain/analyze --json`."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path


def find_real_agy_transcript(conversation_id: str) -> Path | None:
    if not conversation_id:
        return None
    roots: list[Path] = []
    app_dir = os.environ.get("ANTIGRAVITY_APP_DATA_DIR")
    if app_dir:
        roots.append(Path(app_dir).expanduser())
    roots.append(Path.home() / ".gemini" / "antigravity-cli")
    roots.append(Path.home() / ".gemini" / "antigravity")
    for root in roots:
        cand = root / "brain" / conversation_id / ".system_generated" / "logs" / "transcript.jsonl"
        if cand.is_file():
            return cand
    return None


_find_real_agy_transcript = find_real_agy_transcript


def _export_transcript_from_stream(
    workspace: Path,
    stream_lines: list[str],
    dest_jsonl: Path,
) -> None:
    """Materialize a faithful agy `transcript.jsonl` from `stream.jsonl` when no host brain file exists."""
    dest_jsonl.parent.mkdir(parents=True, exist_ok=True)
    records: list[dict] = [
        {
            "step_index": 0,
            "source": "SYSTEM",
            "type": "SYSTEM_MESSAGE",
            "status": "DONE",
            "content": f"Active Workspaces:\n- {workspace}\n",
        }
    ]
    step_idx = 1
    pending_calls: list[dict] = []

    def _flush_planner() -> None:
        nonlocal step_idx, pending_calls
        if not pending_calls:
            return
        records.append({
            "step_index": step_idx,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "tool_calls": pending_calls,
        })
        step_idx += 1
        pending_calls = []

    for ln in stream_lines:
        s = ln.strip()
        if not s.startswith("{"):
            continue
        try:
            ev = json.loads(s)
        except Exception:
            continue
        if ev.get("event") != "step_update":
            continue
        su = ev.get("step_update") or {}
        stype = su.get("step_type")
        state = su.get("state")
        if stype == "tool" and state in ("DONE", "ERROR", "INVALID"):
            tinfo = su.get("tool_info") or {}
            tname = str(su.get("tool_name") or tinfo.get("name") or "")
            params = tinfo.get("parameters") or {}
            if tname:
                pending_calls.append({"name": tname, "args": params})
        elif stype == "agent_response" and state == "DONE":
            if pending_calls:
                _flush_planner()
            else:
                records.append({
                    "step_index": step_idx,
                    "source": "MODEL",
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "tool_calls": [],
                })
                step_idx += 1

    _flush_planner()
    dest_jsonl.write_text(
        "\n".join(json.dumps(r, separators=(",", ":")) for r in records) + "\n",
        encoding="utf-8",
    )


def prepare_session_transcripts_dir(
    workspace: Path,
    run_artifacts: Path,
    stream_lines: list[str],
    conversation_id: str,
) -> Path:
    transcripts_dir = run_artifacts / "transcripts"
    conv_uuid = (conversation_id or "").strip() or "00000000-0000-4000-8000-000000000001"
    dest = transcripts_dir / conv_uuid / ".system_generated" / "logs" / "transcript.jsonl"
    dest.parent.mkdir(parents=True, exist_ok=True)
    real_src = _find_real_agy_transcript(conversation_id)
    if real_src is not None:
        shutil.copy2(real_src, dest)
    else:
        _export_transcript_from_stream(workspace, stream_lines, dest)
    return transcripts_dir


def _run_json_cmd(cmd: list[str], cwd: Path, env: dict[str, str]) -> tuple[int, dict, str]:
    proc = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    data: dict = {}
    if proc.stdout.strip():
        try:
            data = json.loads(proc.stdout)
        except Exception:
            data = {}
    return proc.returncode, data, (proc.stderr or proc.stdout).strip()[:300]


def verify_post_hoc_parity(
    workspace: Path,
    aice_bin: Path,
    telemetry_dir: Path,
    transcripts_dir: Path,
    parsed: dict,
    isolated_home: Path | None = None,
) -> dict:
    env = dict(os.environ)
    env["PATH"] = f"{aice_bin.parent}:{env.get('PATH', '')}"
    env["AICE_TELEMETRY_DIR"] = str(telemetry_dir)
    env["AICE_TELEMETRY_PATH"] = str(telemetry_dir / "gains.jsonl")
    env["AICE_ROUTING_TELEMETRY_PATH"] = str(telemetry_dir / "routing.jsonl")
    env["AICE_TELEMETRY_ERRORS_PATH"] = str(telemetry_dir / "errors.jsonl")
    if isolated_home is not None:
        env["AICE_AGENT_HOME"] = str(isolated_home)

    mismatches: list[str] = []

    doc_rc, doc, doc_err = _run_json_cmd([str(aice_bin), "doctor", "--json"], workspace, env)
    gain_rc, gain, gain_err = _run_json_cmd([str(aice_bin), "gain", "--json", "-p", str(workspace)], workspace, env)
    an_rc, an, an_err = _run_json_cmd(
        [str(aice_bin), "analyze", "--json", "--transcripts-dir", str(transcripts_dir), "-p", str(workspace)],
        workspace,
        env,
    )

    if doc_rc != 0 or not doc:
        mismatches.append(f"doctor --json failed (rc={doc_rc}): {doc_err}")
    elif (doc.get("summary") or {}).get("fail", 0) > 0:
        mismatches.append(f"doctor --json reported fail_count={(doc.get('summary') or {}).get('fail')}")
    elif not (doc.get("routingLedger") or {}).get("readable", False):
        mismatches.append("doctor --json reported routingLedger unreadable")

    if gain_rc != 0 or not gain:
        mismatches.append(f"gain --json failed (rc={gain_rc}): {gain_err}")
    if an_rc != 0 or not an:
        mismatches.append(f"analyze --json failed (rc={an_rc}): {an_err}")

    stream_rs = parsed.get("routingStats") or {}
    gain_rs = gain.get("routingStats") or {}
    an_rs = an.get("routingStats") or {}
    doc_rs = doc.get("routingStats") or {}

    for key in ("directOps", "hookRoutedOps", "hookBlockedOps", "fallbackOps"):
        sv = int(stream_rs.get(key, 0))
        gv = int(gain_rs.get(key, -1))
        av = int(an_rs.get(key, -1))
        dv = int(doc_rs.get(key, -1))
        if gv != sv:
            mismatches.append(f"gain.routingStats.{key}={gv} != stream={sv}")
        if av != sv:
            mismatches.append(f"analyze.routingStats.{key}={av} != stream={sv}")
        if dv != gv:
            mismatches.append(f"doctor.routingStats.{key}={dv} != gain={gv}")
    for key in ("expectedBypassOps", "totalFallbackOps"):
        if key in gain_rs or key in an_rs or key in doc_rs:
            sv = int(stream_rs.get(key, 0))
            gv = int(gain_rs.get(key, -1))
            av = int(an_rs.get(key, -1))
            dv = int(doc_rs.get(key, -1))
            if gv != sv:
                mismatches.append(f"gain.routingStats.{key}={gv} != stream={sv}")
            if av != sv:
                mismatches.append(f"analyze.routingStats.{key}={av} != stream={sv}")
            if dv != gv:
                mismatches.append(f"doctor.routingStats.{key}={dv} != gain={gv}")

    if gain_rs.get("fallbackReasons") != stream_rs.get("fallbackReasons"):
        mismatches.append(
            f"gain.fallbackReasons={gain_rs.get('fallbackReasons')} != stream={stream_rs.get('fallbackReasons')}"
        )
    if an_rs.get("fallbackReasons") != stream_rs.get("fallbackReasons"):
        mismatches.append(
            f"analyze.fallbackReasons={an_rs.get('fallbackReasons')} != stream={stream_rs.get('fallbackReasons')}"
        )

    session_count = int(an.get("sessionCount", 0) or 0)
    if session_count < 1:
        mismatches.append(f"analyze.sessionCount={session_count} < 1")

    ts = an.get("transcriptSummary") or {}
    su = parsed.get("surface_usage") or {}
    tt = parsed.get("turns_and_tools") or {}

    expected_aice_calls = (
        int(su.get("aice_mcp_calls", 0))
        + sum(int(v) for v in (su.get("aice_cli_by_subcommand") or {}).values())
        + int(su.get("hook_denied_aice_calls", 0))
    )
    actual_aice_calls = int(ts.get("aiceToolCalls", 0) or 0)
    hook_routed_ops = int(stream_rs.get("hookRoutedOps", 0) or 0)
    inferred_trunc = int(su.get("inferred_truncated_verifies", 0) or 0)
    min_expected_aice = max(0, expected_aice_calls - hook_routed_ops - inferred_trunc)
    if actual_aice_calls < min_expected_aice or actual_aice_calls > expected_aice_calls:
        mismatches.append(
            f"analyze.transcriptSummary.aiceToolCalls={actual_aice_calls} outside [{min_expected_aice}, {expected_aice_calls}]"
        )

    unlogged_bypasses = int(su.get("native_file_calls", 0)) + int(su.get("shell_file_bypasses", 0))
    if unlogged_bypasses > 0:
        mismatches.append(f"Unlogged/unauthorized bypasses detected: {unlogged_bypasses}")

    hook_blocked_ops = int(stream_rs.get("hookBlockedOps", 0) or 0)
    shell_read_passthrough_ops = int(
        (stream_rs.get("fallbackReasons") or {}).get("shell_read_passthrough", 0) or 0
    )
    actual_native_bypasses = int(ts.get("nativeFileBypasses", 0) or 0)
    max_expected_transcript_native = (
        unlogged_bypasses
        + int(su.get("mcp_schema_reads", 0))
        + int(su.get("fallback_file_calls", 0))
        + shell_read_passthrough_ops
        + hook_routed_ops
        + hook_blocked_ops
        + int(su.get("hook_blocked_extra_bypasses", 0))
        + int(su.get("external_fallback_extra_bypasses", 0))
    )
    if actual_native_bypasses > max_expected_transcript_native:
        mismatches.append(
            f"analyze.transcriptSummary.nativeFileBypasses={actual_native_bypasses} > allowed={max_expected_transcript_native}"
        )

    aice_failed_stream = int(tt.get("aice_tool_failed", 0) or 0)
    dry_run_failed_stream = int(tt.get("aice_dry_run_failed", 0) or 0)
    expected_logged_errors = max(0, aice_failed_stream - dry_run_failed_stream)
    telemetry_errors_count = int((an.get("frictionAudit") or {}).get("telemetryErrorsCount", 0) or 0)
    if expected_logged_errors > 0 and telemetry_errors_count < expected_logged_errors:
        mismatches.append(
            f"analyze.telemetryErrorsCount={telemetry_errors_count} < stream aice_tool_failed={expected_logged_errors}"
        )

    aice_mcp_spills = int(tt.get("aice_mcp_spills", 0) or 0)
    aice_mcp_output_txt_spills = int(tt.get("aice_mcp_output_txt_spills", 0) or 0)
    if aice_mcp_spills > 0:
        mismatches.append(
            f"AICE MCP output spill detected: aice_mcp_spills={aice_mcp_spills} "
            f"(output_txt={aice_mcp_output_txt_spills})"
        )

    return {
        "parity_ok": len(mismatches) == 0,
        "mismatches": mismatches,
        "doctor_status": doc.get("status"),
        "doctor_summary": doc.get("summary"),
        "gain_routing_stats": gain_rs,
        "analyze_session_count": session_count,
        "analyze_transcript_summary": ts,
        "analyze_routing_stats": an_rs,
        "analyze_telemetry_errors": telemetry_errors_count,
        "unlogged_bypasses": unlogged_bypasses,
        "aice_mcp_spills": aice_mcp_spills,
        "aice_mcp_output_txt_spills": aice_mcp_output_txt_spills,
    }
