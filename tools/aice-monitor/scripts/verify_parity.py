#!/usr/bin/env python3
"""CLI-vs-Web centralized telemetry parity verification harness.

Runs against an isolated temp copy of real telemetry files (errors.jsonl,
gains.jsonl, routing.jsonl) plus a realistic sample transcript.jsonl.
Never mutates live ~/.aice/telemetry/*.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any


def pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def http_json(url: str, method: str = "GET", payload: dict[str, Any] | None = None) -> dict[str, Any]:
    data = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.loads(resp.read().decode("utf-8"))


def wait_for_health(base_url: str, timeout_s: float = 10.0) -> dict[str, Any]:
    deadline = time.monotonic() + timeout_s
    last_err: Exception | None = None
    while time.monotonic() < deadline:
        try:
            body = http_json(f"{base_url}/api/health")
            if body.get("ok") is True:
                return body
        except Exception as exc:  # noqa: BLE001
            last_err = exc
        time.sleep(0.2)
    raise RuntimeError(f"aice-monitor did not become healthy at {base_url}: {last_err}")


def run_cli_json(aice_bin: str, args: list[str], env: dict[str, str]) -> dict[str, Any]:
    proc = subprocess.run(
        [aice_bin, *args],
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=60,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"CLI command failed ({proc.returncode}): {' '.join([aice_bin, *args])}\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return json.loads(proc.stdout)


def extract_counts(obj: dict[str, Any], label: str) -> dict[str, int]:
    """Extracts centralized problem counts from CLI or Web JSON."""
    raw = obj.get("counts") or obj.get("problemCounts") or obj.get("problems", {}).get("counts")
    if not isinstance(raw, dict):
        raise AssertionError(f"{label}: missing problem counts dict (keys={list(obj.keys())})")
    fields = ("open", "solved", "regressed", "repeating", "silentPatterns")
    out: dict[str, int] = {}
    for key in fields:
        if key not in raw:
            raise AssertionError(f"{label}: missing counts.{key} (present={list(raw.keys())})")
        out[key] = int(raw[key])
    return out


def extract_project_count(obj: dict[str, Any], label: str) -> int | None:
    projects = obj.get("projects")
    if isinstance(projects, list):
        return len(projects)
    return None


def assert_equal_counts(
    left_label: str,
    left: dict[str, int],
    right_label: str,
    right: dict[str, int],
) -> None:
    diffs = {k: (left[k], right[k]) for k in left if left[k] != right.get(k)}
    if diffs:
        raise AssertionError(f"Parity mismatch between {left_label} and {right_label}: {diffs}")


def seed_sample_transcript(transcripts_dir: Path) -> None:
    session_dir = transcripts_dir / "parity-sample-session" / ".system_generated" / "logs"
    session_dir.mkdir(parents=True, exist_ok=True)
    transcript = session_dir / "transcript.jsonl"
    lines = [
        {
            "role": "assistant",
            "tool_calls": [{"name": "aice_read", "args": {"path": "/home/forart/dev/aice/src/main.rs"}}],
            "usage": {"input_tokens": 2200, "cache_read_tokens": 1800, "output_tokens": 120},
        },
        {
            "role": "tool",
            "name": "aice_read",
            "content": "Output too large (14200 bytes), saved to: /tmp/parity_spill/output.txt",
        },
        {
            "role": "assistant",
            "tool_calls": [{"name": "read_file", "args": {"Path": "/tmp/parity_spill/output.txt"}}],
            "usage": {"input_tokens": 5200, "cache_read_tokens": 1100, "output_tokens": 140},
        },
    ]
    with transcript.open("w", encoding="utf-8") as fh:
        for item in lines:
            fh.write(json.dumps(item) + "\n")


def copy_telemetry_snapshot(src_dir: Path, dst_dir: Path) -> list[str]:
    copied: list[str] = []
    for name in ("errors.jsonl", "gains.jsonl", "routing.jsonl"):
        src = src_dir / name
        if src.is_file():
            shutil.copy2(src, dst_dir / name)
            copied.append(name)
    if not copied:
        raise RuntimeError(f"no telemetry files found in {src_dir}")
    return copied


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify 1:1 CLI vs Web centralized telemetry parity")
    parser.add_argument("--aice-bin", required=True, help="Path to compiled aice binary")
    parser.add_argument("--monitor-bin", required=True, help="Path to compiled aice-monitor binary")
    parser.add_argument(
        "--telemetry-dir",
        default=str(Path.home() / ".aice" / "telemetry"),
        help="Source telemetry directory to copy (never mutated)",
    )
    parser.add_argument("--transcripts-dir", default=None, help="Optional transcripts directory")
    parser.add_argument("--port", type=int, default=0, help="Port on 127.0.0.1 (0 = ephemeral)")
    parser.add_argument("--keep-temp", action="store_true", help="Keep isolated temp dir after run")
    args = parser.parse_args()

    aice_bin = str(Path(args.aice_bin).resolve())
    monitor_bin = str(Path(args.monitor_bin).resolve())
    src_tel = Path(args.telemetry_dir).resolve()
    port = args.port if args.port > 0 else pick_free_port()

    tmp_root = Path(tempfile.mkdtemp(prefix="aice-parity-"))
    tmp_tel = tmp_root / "telemetry"
    tmp_tr = tmp_root / "transcripts"
    tmp_tel.mkdir(parents=True, exist_ok=True)
    tmp_tr.mkdir(parents=True, exist_ok=True)

    monitor_proc: subprocess.Popen[str] | None = None
    try:
        copied = copy_telemetry_snapshot(src_tel, tmp_tel)
        if args.transcripts_dir:
            src_tr = Path(args.transcripts_dir).resolve()
            if src_tr.is_dir():
                shutil.copytree(src_tr, tmp_tr, dirs_exist_ok=True)
        seed_sample_transcript(tmp_tr)
        print(f"[parity] isolated telemetry copied: {copied} -> {tmp_tel}")

        env = os.environ.copy()
        env["AICE_TELEMETRY_DIR"] = str(tmp_tel)
        env["AICE_TRANSCRIPTS_DIR"] = str(tmp_tr)
        env["AICE_MONITOR_HOST"] = "127.0.0.1"
        env["AICE_MONITOR_PORT"] = str(port)

        monitor_proc = subprocess.Popen(
            [
                monitor_bin,
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
                "--telemetry-dir",
                str(tmp_tel),
                "--transcripts-dir",
                str(tmp_tr),
            ],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

        base_url = f"http://127.0.0.1:{port}"
        health = wait_for_health(base_url)
        print(f"[parity] monitor healthy: {health}")

        # Phase A: baseline parity BEFORE triage/reset
        web_problems_a = http_json(f"{base_url}/api/problems?hide_ephemeral=0&window=all&status=all&kind=all")
        web_stats_a = http_json(f"{base_url}/api/stats")
        cli_analyze_a = run_cli_json(aice_bin, ["analyze", "--json"], env)
        cli_gain_a = run_cli_json(aice_bin, ["gain", "--json"], env)

        wp_a = extract_counts(web_problems_a, "GET /api/problems (before)")
        ws_a = extract_counts(web_stats_a, "GET /api/stats (before)")
        ca_a = extract_counts(cli_analyze_a, "aice analyze --json (before)")
        cg_a = extract_counts(cli_gain_a, "aice gain --json (before)")

        assert_equal_counts("web /api/problems", wp_a, "web /api/stats", ws_a)
        assert_equal_counts("web /api/problems", wp_a, "cli analyze --json", ca_a)
        assert_equal_counts("web /api/problems", wp_a, "cli gain --json", cg_a)

        wp_proj = extract_project_count(web_problems_a, "web /api/problems")
        ws_proj = extract_project_count(web_stats_a, "web /api/stats")
        if wp_proj is not None and ws_proj is not None and wp_proj != ws_proj:
            raise AssertionError(f"project count mismatch: /api/problems={wp_proj} vs /api/stats={ws_proj}")
        print(f"[parity] Phase A PASS (before): {wp_a}, projects={wp_proj}")

        # Phase B: PATCH first open problem -> solved, verify parity
        open_items = [p for p in web_problems_a.get("problems", []) if p.get("status") == "open"]
        if not open_items:
            raise AssertionError("no open problems available in real telemetry snapshot for PATCH test")
        target_id = open_items[0]["id"]
        patched = http_json(
            f"{base_url}/api/problems/{target_id}",
            method="PATCH",
            payload={
                "status": "solved",
                "resolutionNote": "parity harness verification",
                "fixedInVersion": "0.9.60",
            },
        )
        assert patched.get("summary", {}).get("status") == "solved", f"PATCH did not mark solved: {patched}"

        web_problems_b = http_json(f"{base_url}/api/problems?hide_ephemeral=0&window=all&status=all&kind=all")
        web_stats_b = http_json(f"{base_url}/api/stats")
        cli_analyze_b = run_cli_json(aice_bin, ["analyze", "--json"], env)
        cli_gain_b = run_cli_json(aice_bin, ["gain", "--json"], env)

        wp_b = extract_counts(web_problems_b, "GET /api/problems (after PATCH)")
        ws_b = extract_counts(web_stats_b, "GET /api/stats (after PATCH)")
        ca_b = extract_counts(cli_analyze_b, "aice analyze --json (after PATCH)")
        cg_b = extract_counts(cli_gain_b, "aice gain --json (after PATCH)")

        assert_equal_counts("web /api/problems (B)", wp_b, "web /api/stats (B)", ws_b)
        assert_equal_counts("web /api/problems (B)", wp_b, "cli analyze --json (B)", ca_b)
        assert_equal_counts("web /api/problems (B)", wp_b, "cli gain --json (B)", cg_b)

        if wp_b["solved"] != wp_a["solved"] + 1 or wp_b["open"] != wp_a["open"] - 1:
            raise AssertionError(f"PATCH delta mismatch: before={wp_a} after={wp_b}")
        print(f"[parity] Phase B PASS (after PATCH {target_id}): {wp_b}")

        # Phase C: aice gain --reset must preserve problems_state.json
        state_path = tmp_tel / "problems_state.json"
        if not state_path.is_file():
            raise AssertionError(f"expected problems_state.json after PATCH at {state_path}")
        reset_proc = subprocess.run(
            [aice_bin, "gain", "--reset"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=30,
        )
        if reset_proc.returncode != 0:
            raise AssertionError(f"aice gain --reset failed ({reset_proc.returncode}): {reset_proc.stderr}")
        if not state_path.is_file():
            raise AssertionError("aice gain --reset deleted problems_state.json!")
        state_after = json.loads(state_path.read_text(encoding="utf-8"))
        if target_id not in json.dumps(state_after):
            raise AssertionError(f"aice gain --reset wiped solved problem {target_id} from problems_state.json")

        detail_after = http_json(f"{base_url}/api/problems/{target_id}")
        if detail_after.get("summary", {}).get("status") != "solved":
            raise AssertionError(f"problem {target_id} lost solved status after reset: {detail_after}")
        print(f"[parity] Phase C PASS (reset preserved problems_state.json and {target_id}=solved)")
        return 0
    finally:
        if monitor_proc is not None and monitor_proc.poll() is None:
            monitor_proc.terminate()
            try:
                monitor_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                monitor_proc.kill()
                monitor_proc.wait(timeout=5)
        if args.keep_temp:
            print(f"[parity] kept temp dir: {tmp_root}")
        else:
            shutil.rmtree(tmp_root, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (AssertionError, RuntimeError, urllib.error.URLError) as exc:
        print(f"[parity] FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
