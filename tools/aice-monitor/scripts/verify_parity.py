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
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

COUNT_FIELDS = (
    "open",
    "regressed",
    "solved",
    "repeating",
    "errors",
    "silentPatterns",
    "manual",
    "occurrences7d",
)

HONEST_DIST_FIELDS = (
    "totalCalls",
    "medianDeltaCl100k",
    "p75DeltaCl100k",
    "losingCallsCount",
    "losingCallsPct",
    "neutralCallsCount",
    "slicedReadCalls",
    "slicedReadWinPct",
    "slicedReadLosingCalls",
    "slicedReadMedianOverheadCl100k",
    "writeCalls",
    "writeWinPct",
    "mcpCalls",
    "cliCalls",
    "top50OutlierSharePct",
)

HISTORY_COVERAGE_FIELDS = (
    "firstSeenMs",
    "lastSeenMs",
    "totalErrorRows",
    "totalGainRows",
    "totalRoutingRows",
    "realTranscriptsScanned",
    "ephemeralTranscriptsSkipped",
    "dbWorkspaceEntriesLoaded",
    "oldestScannedTranscriptMs",
)


def parse_semver(ver: str) -> tuple[int, int, int]:
    parts = str(ver).strip().lstrip("vV").split(".")
    nums = []
    for p in parts[:3]:
        digits = "".join(ch for ch in p if ch.isdigit())
        nums.append(int(digits) if digits else 0)
    while len(nums) < 3:
        nums.append(0)
    return (nums[0], nums[1], nums[2])


def next_patch_version(versions: list[str], fallback: str = "0.9.66") -> tuple[str, str]:
    best = parse_semver(fallback)
    for v in versions:
        cand = parse_semver(v)
        if cand > best:
            best = cand
    fixed_ver = f"{best[0]}.{best[1]}.{best[2]}"
    regressed_ver = f"{best[0]}.{best[1]}.{best[2] + 1}"
    return fixed_ver, regressed_ver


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
    with urllib.request.urlopen(req, timeout=15) as resp:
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


def run_cli_json(
    aice_bin: str,
    args: list[str],
    env: dict[str, str],
    cwd: str | None = None,
) -> dict[str, Any]:
    proc = subprocess.run(
        [aice_bin, *args],
        env=env,
        cwd=cwd,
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
    out: dict[str, int] = {}
    for key in COUNT_FIELDS:
        if key not in raw:
            raise AssertionError(f"{label}: missing counts.{key} (present={list(raw.keys())})")
        out[key] = int(raw[key])
    return out


def extract_project_count(obj: dict[str, Any]) -> int | None:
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


def pick_project_root(projects: list[dict[str, Any]]) -> str:
    """Pick an existing local project directory that has open problems."""
    for p in projects:
        root = str(p.get("projectRoot", ""))
        if root.endswith("/dev/aice") and int(p.get("openProblems", 0)) > 0 and os.path.isdir(root):
            return root
    for p in projects:
        root = str(p.get("projectRoot", ""))
        if int(p.get("openProblems", 0)) > 0 and os.path.isdir(root):
            return root
    raise AssertionError("no existing local project directory with openProblems > 0 found")


def find_raw_error_for_problem(errors_path: Path, project_root: str, detail: dict[str, Any]) -> dict[str, Any] | None:
    """Find an authentic raw errors.jsonl row matching the problem's recent occurrence."""
    occs = detail.get("recentOccurrences", [])
    if not occs:
        return None
    sample_msg = str(occs[0].get("message", "")).strip()
    if not sample_msg:
        return None
    needle = sample_msg[:60]
    with errors_path.open("r", encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError:
                continue
            if obj.get("projectRoot") == project_root and needle in str(obj.get("errorMessage", "")):
                return obj
    return None


def verify_global_and_project_parity(
    base_url: str,
    aice_bin: str,
    env: dict[str, str],
    project_root: str,
    phase: str,
) -> tuple[dict[str, int], dict[str, int], int | None]:
    web_problems = http_json(f"{base_url}/api/problems?hide_ephemeral=0&window=all&status=all&kind=all")
    web_stats = http_json(f"{base_url}/api/stats?hide_ephemeral=0")
    web_stats_default = http_json(f"{base_url}/api/stats")
    for proj in web_stats_default.get("projects", []):
        root = str(proj.get("projectRoot", ""))
        if root.startswith("/tmp/") or "/worktrees/" in root:
            raise AssertionError(
                f"default GET /api/stats ({phase}) leaked ephemeral projectRoot: {root}"
            )
    cli_gain = run_cli_json(aice_bin, ["gain", "--json"], env)

    wp = extract_counts(web_problems, f"GET /api/problems ({phase})")
    ws = extract_counts(web_stats, f"GET /api/stats ({phase})")
    cg = extract_counts(cli_gain, f"aice gain --json ({phase})")

    assert_equal_counts(f"web /api/problems ({phase})", wp, f"web /api/stats ({phase})", ws)
    assert_equal_counts(f"web /api/problems ({phase})", wp, f"cli gain --json ({phase})", cg)

    # Verify Step 28 honestDistribution 1:1 parity between CLI gain --json and Web /api/stats
    web_hd = web_stats.get("honestDistribution")
    cli_hd = cli_gain.get("honestDistribution")
    if not isinstance(web_hd, dict) or not isinstance(cli_hd, dict):
        raise AssertionError(f"missing honestDistribution ({phase}): web={type(web_hd)} cli={type(cli_hd)}")
    hd_diffs = {
        k: (web_hd.get(k), cli_hd.get(k))
        for k in HONEST_DIST_FIELDS
        if web_hd.get(k) != cli_hd.get(k)
    }
    if hd_diffs:
        raise AssertionError(f"honestDistribution parity mismatch ({phase}): {hd_diffs}")

    # Verify Step 28 historyCoverage & systemHealth parity across /api/problems and /api/stats
    wp_cov = web_problems.get("historyCoverage")
    ws_cov = web_stats.get("historyCoverage")
    if not isinstance(wp_cov, dict) or not isinstance(ws_cov, dict):
        raise AssertionError(f"missing historyCoverage ({phase}): problems={type(wp_cov)} stats={type(ws_cov)}")
    cov_diffs = {
        k: (wp_cov.get(k), ws_cov.get(k))
        for k in HISTORY_COVERAGE_FIELDS
        if wp_cov.get(k) != ws_cov.get(k)
    }
    if cov_diffs:
        raise AssertionError(f"historyCoverage mismatch ({phase}): {cov_diffs}")
    if not isinstance(web_problems.get("systemHealth"), dict) or not isinstance(web_stats.get("systemHealth"), dict):
        raise AssertionError(f"missing systemHealth ({phase})")

    wp_proj = extract_project_count(web_problems)
    ws_proj = extract_project_count(web_stats)
    cg_proj = extract_project_count(cli_gain)
    if wp_proj != ws_proj or wp_proj != cg_proj:
        raise AssertionError(
            f"project count mismatch ({phase}): /api/problems={wp_proj} /api/stats={ws_proj} cli_gain={cg_proj}"
        )

    encoded_root = urllib.parse.quote(project_root, safe="")
    web_proj_problems = http_json(
        f"{base_url}/api/problems?project={encoded_root}&hide_ephemeral=0&window=all&status=all&kind=all"
    )
    cli_analyze = run_cli_json(aice_bin, ["analyze", "--json"], env, cwd=project_root)

    wpp = extract_counts(web_proj_problems, f"GET /api/problems?project=... ({phase})")
    ca = extract_counts(cli_analyze, f"aice analyze --json ({phase})")
    assert_equal_counts(f"web project /api/problems ({phase})", wpp, f"cli analyze --json ({phase})", ca)

    return wp, wpp, wp_proj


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

        # Pick an existing local project root with open problems for `aice analyze --json`
        initial_problems = http_json(f"{base_url}/api/problems?hide_ephemeral=0&window=all&status=all&kind=all")
        project_root = pick_project_root(initial_problems.get("projects", []))
        print(f"[parity] target project for analyze parity: {project_root}")

        # Phase A: baseline parity BEFORE triage/reset
        global_a, proj_a, proj_count_a = verify_global_and_project_parity(
            base_url, aice_bin, env, project_root, "Phase A baseline"
        )
        print(f"[parity] Phase A PASS: global={global_a}, projects={proj_count_a}, project={proj_a}")

        # Pick an open error problem inside target project that we can also regress
        encoded_root = urllib.parse.quote(project_root, safe="")
        proj_list = http_json(
            f"{base_url}/api/problems?project={encoded_root}&hide_ephemeral=0&window=all&status=open&kind=error"
        )
        target_id = None
        target_item: dict[str, Any] | None = None
        target_raw_error: dict[str, Any] | None = None
        for item in proj_list.get("problems", []):
            det = http_json(f"{base_url}/api/problems/{item['id']}")
            raw = find_raw_error_for_problem(tmp_tel / "errors.jsonl", project_root, det)
            if raw is not None:
                target_id = item["id"]
                target_item = item
                target_raw_error = raw
                break
        if not target_id or target_item is None or target_raw_error is None:
            raise AssertionError(f"could not find open error problem with matching raw row in {project_root}")

        seen_vers = [str(health.get("version") or "0.9.66")] + [
            str(v) for v in target_item.get("versionsSeen", [])
        ]
        fixed_ver, regressed_ver = next_patch_version(seen_vers)

        # Phase B1: PATCH -> solved
        patched = http_json(
            f"{base_url}/api/problems/{target_id}",
            method="PATCH",
            payload={
                "status": "solved",
                "resolutionNote": "parity harness verification",
                "fixedInVersion": fixed_ver,
            },
        )
        assert patched.get("summary", {}).get("status") == "solved", f"PATCH did not mark solved: {patched}"

        global_b, proj_b, _ = verify_global_and_project_parity(
            base_url, aice_bin, env, project_root, "Phase B1 solved"
        )
        if global_b["solved"] != global_a["solved"] + 1 or global_b["open"] != global_a["open"] - 1:
            raise AssertionError(f"Phase B1 delta mismatch: before={global_a} after={global_b}")
        if proj_b["solved"] != proj_a["solved"] + 1 or proj_b["open"] != proj_a["open"] - 1:
            raise AssertionError(f"Phase B1 project delta mismatch: before={proj_a} after={proj_b}")
        print(f"[parity] Phase B1 PASS (PATCH solved {target_id} at v{fixed_ver}): global={global_b}, project={proj_b}")

        # Phase B2: regression -> auto-reopen
        regressed_row = dict(target_raw_error)
        regressed_row["timestamp"] = int(time.time() * 1000) + 60_000
        regressed_row["aiceVersion"] = regressed_ver
        with (tmp_tel / "errors.jsonl").open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(regressed_row) + "\n")

        reg_detail = http_json(f"{base_url}/api/problems/{target_id}")
        reg_summary = reg_detail.get("summary", {})
        if not reg_summary.get("regressed") or reg_summary.get("status") != "open":
            raise AssertionError(f"expected auto-reopen regression for {target_id}, got: {reg_summary}")

        global_r, proj_r, _ = verify_global_and_project_parity(
            base_url, aice_bin, env, project_root, "Phase B2 regressed"
        )
        if global_r["regressed"] != global_a["regressed"] + 1 or global_r["open"] != global_a["open"]:
            raise AssertionError(f"Phase B2 global regression mismatch: base={global_a} regressed={global_r}")
        if proj_r["regressed"] != proj_a["regressed"] + 1 or proj_r["open"] != proj_a["open"]:
            raise AssertionError(f"Phase B2 project regression mismatch: base={proj_a} regressed={proj_r}")
        print(f"[parity] Phase B2 PASS (auto-reopen {target_id} on v{regressed_ver}): global={global_r}, project={proj_r}")

        # Phase C: mark a problem solved and prove `aice gain --reset --yes` preserves problems_state.json byte-for-byte
        reset_target_id = None
        reset_target_fp = None
        for item in proj_list.get("problems", []):
            if item["id"] != target_id:
                reset_target_id = item["id"]
                reset_target_fp = item["fingerprint"]
                break
        if reset_target_id is None:
            reset_target_id = target_id
            reset_target_fp = reg_summary["fingerprint"]
        http_json(
            f"{base_url}/api/problems/{reset_target_id}",
            method="PATCH",
            payload={"status": "solved", "resolutionNote": "reset survival check", "fixedInVersion": fixed_ver},
        )

        state_path = tmp_tel / "problems_state.json"
        if not state_path.is_file():
            raise AssertionError(f"expected problems_state.json after PATCH at {state_path}")
        state_before_raw = state_path.read_text(encoding="utf-8")
        reset_proc = subprocess.run(
            [aice_bin, "gain", "--reset", "--yes"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=30,
        )
        if reset_proc.returncode != 0:
            raise AssertionError(f"aice gain --reset --yes failed ({reset_proc.returncode}): {reset_proc.stderr}")
        if not state_path.is_file():
            raise AssertionError("aice gain --reset --yes deleted problems_state.json!")
        state_after_raw = state_path.read_text(encoding="utf-8")
        if state_after_raw != state_before_raw:
            raise AssertionError("aice gain --reset --yes mutated problems_state.json!")
        state_after = json.loads(state_after_raw)
        entry = state_after.get("states", {}).get(reset_target_fp)
        if not isinstance(entry, dict) or entry.get("status") != "solved":
            raise AssertionError(
                f"aice gain --reset --yes did not preserve solved state for {reset_target_fp}: {entry}"
            )
        print(
            f"[parity] Phase C PASS (aice gain --reset --yes preserved problems_state.json byte-for-byte "
            f"and {reset_target_id} [{reset_target_fp}]=solved)"
        )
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
