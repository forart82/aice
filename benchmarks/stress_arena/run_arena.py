#!/usr/bin/env python3
"""CLI orchestrator for the AICE Polyglot Stress Arena (Step 21_05).

Executable both as:
  - `python3 benchmarks/stress_arena/run_arena.py ...`
  - `python3 -m benchmarks.stress_arena.run_arena ...`

Coordinates toolchain preflight, sentinel-protected removable arena roots,
shared-arm single `McpStateGuard` worker pools, strict unique `conversation_id`
enforcement across runs and `--resume`, post-run analysis, and safe `--clean --yes`.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import shutil
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

_REPO_ROOT = Path(__file__).resolve().parents[2]
_RUNNER_DIR = Path(__file__).resolve().parents[1] / "runner"
for _path_entry in (str(_REPO_ROOT), str(_RUNNER_DIR)):
    if _path_entry not in sys.path:
        sys.path.insert(0, _path_entry)

from benchmarks.runner.arms import McpStateGuard  # noqa: E402
from benchmarks.runner.config import PINNED_MODEL, resolve_aice_bin  # noqa: E402
from benchmarks.stress_arena.analyzer import analyze_arena  # noqa: E402
from benchmarks.stress_arena.matrix import (  # noqa: E402
    DEFAULT_ARM,
    DEFAULT_ARENA_ROOT,
    SUPPORTED_ARMS,
    TargetDef,
    select_matrix_pairs,
    select_targets,
)
from benchmarks.stress_arena.preflight import (  # noqa: E402
    PreflightTargetStatus,
    clean_arena_root,
    ensure_arena_root,
    run_preflight,
)
from benchmarks.stress_arena.session_driver import (  # noqa: E402
    ProgramSessionResult,
    probe_conversation_resume,
    run_program_session,
)
from benchmarks.stress_arena.specs import RosettaSpec, get_spec  # noqa: E402

_MCP_ENABLED_ARMS = frozenset({"gemini_aice_mcp", "gemini_aice_both"})
_SUPPORTED_BACKENDS = ("conversation_resume", "stream_json_persistent")


def _parse_csv_arg(raw: str | None) -> list[str] | None:
    if raw is None:
        return None
    items = [part.strip() for part in raw.split(",") if part.strip()]
    return items


def _atomic_write_json(path: Path, payload: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.tmp.{os.getpid()}.{time.time_ns()}")
    data = json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
    try:
        tmp.write_text(data, encoding="utf-8")
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            tmp.unlink(missing_ok=True)


def _load_existing_arena_state(meta_root: Path) -> tuple[set[str], set[str]]:
    """Preload all existing conversation_ids and fully passed run_ids from `meta/*/session_result.json`."""
    seen_cids: set[str] = set()
    completed_run_ids: set[str] = set()
    if not meta_root.is_dir():
        return seen_cids, completed_run_ids

    for result_file in sorted(meta_root.glob("*/session_result.json")):
        try:
            data = json.loads(result_file.read_text(encoding="utf-8"))
        except Exception as exc:
            print(f"WARNING: ignoring unreadable session result {result_file}: {exc}", file=sys.stderr)
            continue
        if not isinstance(data, dict):
            continue

        top_cid = str(data.get("conversation_id") or "").strip()
        if top_cid:
            seen_cids.add(top_cid)
        combined = data.get("combined_parsed_stream")
        if isinstance(combined, dict):
            comb_cid = str(combined.get("conversation_id") or "").strip()
            if comb_cid:
                seen_cids.add(comb_cid)
        for turn in data.get("turns") or []:
            if not isinstance(turn, dict):
                continue
            tcid = str(turn.get("conversation_id") or "").strip()
            if tcid:
                seen_cids.add(tcid)
            t_parsed = turn.get("parsed_stream")
            if isinstance(t_parsed, dict):
                pcid = str(t_parsed.get("conversation_id") or "").strip()
                if pcid:
                    seen_cids.add(pcid)

        run_id = str(data.get("run_id") or result_file.parent.name).strip()
        raw_error = data.get("error")
        has_error = bool(raw_error.strip() if isinstance(raw_error, str) else raw_error)
        if (
            run_id
            and data.get("phase1_passed") is True
            and data.get("phase2_passed") is True
            and not has_error
        ):
            completed_run_ids.add(run_id)

    return seen_cids, completed_run_ids


def _merge_skipped_targets(
    existing_path: Path,
    current_preflight: list[PreflightTargetStatus],
    *,
    merge_existing: bool,
) -> list[dict[str, Any]]:
    """Build updated skipped_targets metadata, preserving prior entries on subset `--resume`."""
    merged_by_id: dict[str, dict[str, Any]] = {}
    if merge_existing and existing_path.is_file():
        try:
            loaded = json.loads(existing_path.read_text(encoding="utf-8"))
        except Exception as exc:
            print(f"WARNING: ignoring unreadable skipped_targets file {existing_path}: {exc}", file=sys.stderr)
            loaded = []
        if isinstance(loaded, dict) and isinstance(loaded.get("skipped_targets"), list):
            prior_items = loaded["skipped_targets"]
        elif isinstance(loaded, list):
            prior_items = loaded
        else:
            prior_items = []
        for entry in prior_items:
            if isinstance(entry, dict):
                tid = str(entry.get("target_id") or "").strip()
                if tid:
                    merged_by_id[tid] = dict(entry)

    for st in current_preflight:
        if st.available:
            merged_by_id.pop(st.target_id, None)
        else:
            merged_by_id[st.target_id] = st.to_dict()

    return sorted(
        merged_by_id.values(),
        key=lambda item: (int(item.get("wave", 99) or 99), str(item.get("target_id") or "")),
    )


def _format_dry_run_report(
    *,
    arena_root: Path,
    arm: str,
    model: str,
    backend: str,
    aice_bin_display: str,
    wave: str,
    workers: int,
    max_repair_turns: int,
    turn_timeout: int,
    resume: bool,
    preflight_results: list[PreflightTargetStatus],
    planned_pairs: list[tuple[TargetDef, str]],
    status_by_target: dict[str, PreflightTargetStatus],
    completed_run_ids: set[str],
) -> str:
    lines: list[str] = [
        "=== AICE Polyglot Stress Arena — Dry Run Plan ===",
        f"arena_root       : {arena_root}",
        f"arm              : {arm} (mcp={'enabled' if arm in _MCP_ENABLED_ARMS else 'disabled'})",
        f"model            : {model}",
        f"backend          : {backend}",
        f"aice_bin         : {aice_bin_display}",
        f"wave             : {wave}",
        f"workers          : {workers}",
        f"max_repair_turns : {max_repair_turns}",
        f"turn_timeout_s   : {turn_timeout}",
        f"resume           : {resume}",
        "",
        "Toolchain Availability:",
    ]

    for wave_num in (1, 2):
        wave_items = [st for st in preflight_results if st.wave == wave_num]
        if not wave_items:
            continue
        avail_count = sum(1 for st in wave_items if st.available)
        lines.append(f"  Wave {wave_num} ({avail_count}/{len(wave_items)} available):")
        for st in wave_items:
            if st.available:
                tools_str = ", ".join(f"{k}={v}" for k, v in sorted(st.resolved_tools.items()))
                lines.append(f"    [AVAILABLE] {st.target_id:<18} ({tools_str})")
            else:
                lines.append(f"    [SKIPPED]   {st.target_id:<18} {st.skip_reason}")

    runnable_pairs: list[tuple[TargetDef, str, str, bool]] = []
    skipped_pairs: list[tuple[TargetDef, str, str]] = []
    for target, spec_id in planned_pairs:
        st = status_by_target[target.target_id]
        run_id = f"{target.target_id}__{spec_id}__{arm}"
        if st.available:
            will_resume_skip = resume and (run_id in completed_run_ids)
            runnable_pairs.append((target, spec_id, run_id, will_resume_skip))
        else:
            skipped_pairs.append((target, spec_id, st.skip_reason or "toolchain unavailable"))

    lines.extend(["", f"Planned (target, spec) Pairs ({len(planned_pairs)} total):"])
    if not planned_pairs:
        lines.append("  (none)")
    else:
        for target, spec_id, run_id, will_resume_skip in runnable_pairs:
            tag = "RESUME-SKIP" if will_resume_skip else "RUN"
            lines.append(
                f"  [{tag:<11}] wave={target.wave} target={target.target_id:<18} "
                f"spec={spec_id:<15} run_id={run_id}"
            )
        for target, spec_id, reason in skipped_pairs:
            lines.append(
                f"  [{'SKIPPED':<11}] wave={target.wave} target={target.target_id:<18} "
                f"spec={spec_id:<15} reason={reason}"
            )

    avail_targets = sum(1 for st in preflight_results if st.available)
    lines.extend([
        "",
        (
            f"Summary: {avail_targets}/{len(preflight_results)} targets available | "
            f"{len(runnable_pairs)} runnable pairs | {len(skipped_pairs)} skipped pairs"
        ),
        "Dry run complete — zero disk mutations performed.",
    ])
    return "\n".join(lines)


def _print_summary_table(
    summary: dict[str, Any],
    *,
    worker_errors: dict[str, str] | None = None,
    resumed_skipped: list[str] | None = None,
) -> None:
    ms = summary["matrix_summary"]
    sessions = summary["sessions"]
    cid_audit = summary["conversation_id_audit"]
    worst = summary["worst_individual_targets"]
    skipped = summary["skipped_targets"]
    report_paths = summary["report_paths"]
    w_errs = worker_errors or {}
    r_skips = resumed_skipped or []

    print("")
    print("=== AICE Polyglot Stress Arena — Execution Summary ===")
    print(
        f"Sessions: {ms['total_sessions']} | "
        f"Ph1 pass: {ms['phase1_passed_count']}/{ms['total_sessions']} | "
        f"Ph2 pass: {ms['phase2_passed_count']}/{ms['total_sessions']} | "
        f"Both pass: {ms['both_phases_passed_count']}/{ms['total_sessions']} | "
        f"Parity pass: {ms['parity_passed_count']}/{ms['total_sessions']} | "
        f"ConvID integrity: {'PASS' if cid_audit['integrity_ok'] else 'FAIL'}"
    )
    if r_skips:
        print(f"Resumed (already passed, skipped): {', '.join(r_skips)}")

    header = (
        f"{'Run ID':<38} {'Ph1':<4} {'Ph2':<4} {'Parity':<8} {'ConvID':<6} "
        f"{'Err':>4} {'Spill':>5} {'Lat p50/p95/max (ms)':<22} {'Quota Q':>10}"
    )
    print("")
    print(header)
    print("-" * len(header))
    if not sessions:
        print("(no sessions analyzed)")
    else:
        for s in sessions:
            p1 = "PASS" if s["phase1_passed"] else "FAIL"
            p2 = "PASS" if s["phase2_passed"] else "FAIL"
            par_ok = bool(s["parity"].get("parity_ok", False))
            par_n = len(s["parity"].get("mismatches") or [])
            par_str = "PASS" if par_ok else f"FAIL({par_n})"
            cid_chk = s["conversation_id_check"]
            cid_ok = bool(cid_chk.get("unique_within_session")) and bool(cid_chk.get("global_unique"))
            cid_str = "OK" if cid_ok else "FAIL"
            lat = s["latency"]["all_aice_tools"]
            lat_str = f"{lat['p50_ms']:.1f}/{lat['p95_ms']:.1f}/{lat['max_ms']:.1f}"
            print(
                f"{s['run_id']:<38} {p1:<4} {p2:<4} {par_str:<8} {cid_str:<6} "
                f"{s['aice_errors_total']:>4} {s['triage']['spill_count']:>5} "
                f"{lat_str:<22} {s['billable_quota_Q']:>10.1f}"
            )
            if s.get("session_error"):
                print(f"  -> session_error: {s['session_error']}")
            if not par_ok and s["parity"].get("mismatches"):
                print(f"  -> parity_mismatches: {'; '.join(s['parity']['mismatches'][:3])}")

    if w_errs:
        print("")
        print("Worker Exceptions:")
        for rid, err in sorted(w_errs.items()):
            print(f"  - {rid}: {err}")

    if skipped:
        print("")
        print(f"Skipped Targets ({len(skipped)}):")
        for item in skipped:
            print(f"  - {item.get('target_id')} (Wave {item.get('wave')}): {item.get('skip_reason')}")

    # Expose worst individual targets explicitly so failures are never masked by averages
    worst_highlights: list[str] = []
    for key, label in (
        ("highest_aice_errors", "highest_aice_errors"),
        ("highest_parity_mismatches", "highest_parity_mismatches"),
        ("highest_latency_p95_ms", "highest_latency_p95_ms"),
        ("highest_billable_quota_Q", "highest_billable_quota_Q"),
    ):
        entry = worst.get(key)
        if isinstance(entry, dict) and entry.get("run_id"):
            worst_highlights.append(f"{label}={entry['run_id']}({entry.get('value')})")
    if worst_highlights:
        print("")
        print("Worst Individual Targets: " + " | ".join(worst_highlights))

    print("")
    print("Reports:")
    print(f"  summary_json          : {report_paths['summary_json']}")
    print(f"  bottleneck_heatmap_md : {report_paths['bottleneck_heatmap_md']}")
    print(f"  aice_bug_candidates_md: {report_paths['aice_bug_candidates_md']}")


def _evaluate_run_exit_code(
    summary: dict[str, Any],
    planned_available_run_ids: list[str],
    worker_errors: dict[str, str],
) -> int:
    """Return 0 iff every planned available session passed Ph1 + Ph2 + parity + unique conversation_id."""
    if worker_errors:
        return 1
    if not planned_available_run_ids:
        return 1
    if not summary.get("conversation_id_audit", {}).get("integrity_ok", False):
        return 1

    by_run_id = {str(s.get("run_id")): s for s in summary.get("sessions") or []}
    for rid in planned_available_run_ids:
        sess = by_run_id.get(rid)
        if not isinstance(sess, dict):
            return 1
        if not sess.get("phase1_passed"):
            return 1
        if not sess.get("phase2_passed"):
            return 1
        if not (sess.get("parity") or {}).get("parity_ok", False):
            return 1
        cid_chk = sess.get("conversation_id_check") or {}
        if not (cid_chk.get("unique_within_session") and cid_chk.get("global_unique")):
            return 1
        if sess.get("session_error"):
            return 1
    return 0


def _clear_stale_run_dirs(arena_root: Path, run_id: str) -> tuple[Path, Path]:
    """Ensure clean program_dir and meta_dir strictly inside `arena_root` for a fresh attempt."""
    programs_base = (arena_root / "programs").resolve()
    meta_base = (arena_root / "meta").resolve()
    program_dir = (programs_base / run_id).resolve()
    meta_dir = (meta_base / run_id).resolve()

    if program_dir.parent != programs_base or meta_dir.parent != meta_base:
        raise ValueError(f"Unsafe run_id path traversal rejected: {run_id!r}")

    if program_dir.exists():
        shutil.rmtree(program_dir)
    if meta_dir.exists():
        shutil.rmtree(meta_dir)
    program_dir.mkdir(parents=True, exist_ok=True)
    meta_dir.mkdir(parents=True, exist_ok=True)
    return program_dir, meta_dir


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="run_arena",
        description="AICE Polyglot Stress Arena CLI orchestrator (Step 21_05).",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Run preflight and print planned matrix without mutating disk or creating arena_root.",
    )
    parser.add_argument(
        "--arena-root",
        type=Path,
        default=DEFAULT_ARENA_ROOT,
        help=f"Removable arena root outside the repository (default: {DEFAULT_ARENA_ROOT}).",
    )
    parser.add_argument(
        "--targets",
        type=str,
        default=None,
        help="Comma-separated target IDs to run (overrides --wave selection).",
    )
    parser.add_argument(
        "--specs",
        type=str,
        default=None,
        help="Comma-separated spec IDs to run (e.g. ledger,polyglot_rules,issue_portal).",
    )
    parser.add_argument(
        "--wave",
        choices=("1", "2", "all"),
        default="1",
        help="Target wave to select when --targets is not provided (default: 1).",
    )
    parser.add_argument(
        "--arm",
        choices=SUPPORTED_ARMS,
        default=DEFAULT_ARM,
        help=f"AICE surface arm (default: {DEFAULT_ARM}).",
    )
    parser.add_argument(
        "--model",
        type=str,
        default=PINNED_MODEL,
        help=f"Model name passed to agy (default: {PINNED_MODEL}).",
    )
    parser.add_argument(
        "--max-repair-turns",
        type=int,
        default=5,
        help="Maximum repair turns per phase (default: 5).",
    )
    parser.add_argument(
        "--turn-timeout",
        type=int,
        default=600,
        help="Per-turn timeout in seconds (default: 600).",
    )
    parser.add_argument(
        "--workers",
        type=int,
        default=1,
        help="Parallel worker count sharing one --arm and single McpStateGuard (default: 1).",
    )
    parser.add_argument(
        "--resume",
        action="store_true",
        help="Skip pairs already passing Phase 1 & Phase 2 and preload all seen conversation_ids.",
    )
    parser.add_argument(
        "--analyze-only",
        action="store_true",
        help="Run analyze_arena on existing arena_root without invoking agents.",
    )
    parser.add_argument(
        "--clean",
        action="store_true",
        help="Safely remove sentinel-protected arena_root (requires --yes).",
    )
    parser.add_argument(
        "--yes",
        action="store_true",
        help="Explicit confirmation required together with --clean.",
    )
    parser.add_argument(
        "--backend",
        choices=_SUPPORTED_BACKENDS,
        default="conversation_resume",
        help="Multi-turn session backend (default: conversation_resume).",
    )
    parser.add_argument(
        "--probe-conversation",
        action="store_true",
        help="Run a live 2-turn agy --conversation continuity probe in a temp dir and print JSON.",
    )
    parser.add_argument(
        "--bin",
        dest="aice_bin",
        type=str,
        default=None,
        help="Explicit path to compiled aice binary (default: auto-resolved via resolve_aice_bin).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    exclusive_modes = [
        name
        for name, active in (
            ("--clean", args.clean),
            ("--analyze-only", args.analyze_only),
            ("--probe-conversation", args.probe_conversation),
            ("--dry-run", args.dry_run),
        )
        if active
    ]
    if len(exclusive_modes) > 1:
        print(
            f"ERROR: mutually exclusive mode flags cannot be combined: {', '.join(exclusive_modes)}",
            file=sys.stderr,
        )
        return 2

    if args.workers < 1:
        print(f"ERROR: --workers must be >= 1, got {args.workers}", file=sys.stderr)
        return 2
    if args.max_repair_turns < 0:
        print(f"ERROR: --max-repair-turns must be >= 0, got {args.max_repair_turns}", file=sys.stderr)
        return 2
    if args.turn_timeout <= 0:
        print(f"ERROR: --turn-timeout must be > 0, got {args.turn_timeout}", file=sys.stderr)
        return 2

    # 1. --clean (+ --yes)
    if args.clean:
        target_path = Path(args.arena_root).expanduser()
        try:
            clean_arena_root(target_path, yes=args.yes)
        except (ValueError, OSError) as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        print(f"Cleaned sentinel-protected arena root: {target_path.resolve()}")
        return 0

    # 2. --probe-conversation
    if args.probe_conversation:
        try:
            aice_bin = resolve_aice_bin(args.aice_bin)
        except FileNotFoundError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        with tempfile.TemporaryDirectory(prefix="aice_arena_probe_") as tmp_dir:
            probe_res = probe_conversation_resume(
                Path(tmp_dir),
                model=args.model,
                aice_bin=aice_bin,
                turn_timeout_s=args.turn_timeout,
            )
        print(json.dumps(probe_res, indent=2))
        return 0 if probe_res.get("supported") else 1

    # 3. --analyze-only
    if args.analyze_only:
        arena_root = Path(args.arena_root).expanduser().resolve()
        if not arena_root.is_dir():
            print(f"ERROR: arena_root does not exist or is not a directory: {arena_root}", file=sys.stderr)
            return 1
        try:
            aice_bin = resolve_aice_bin(args.aice_bin)
        except FileNotFoundError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 1
        summary = analyze_arena(arena_root, aice_bin)
        _print_summary_table(summary)
        return 0

    # 4. Target/spec selection & preflight (shared by --dry-run and live execution)
    target_ids = _parse_csv_arg(args.targets)
    spec_ids = _parse_csv_arg(args.specs)
    try:
        selected_targets = select_targets(wave=args.wave, target_ids=target_ids)
        planned_pairs = select_matrix_pairs(
            wave=args.wave,
            target_ids=target_ids,
            spec_ids=spec_ids,
        )
    except (KeyError, ValueError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    preflight_results = run_preflight(selected_targets)
    status_by_target = {st.target_id: st for st in preflight_results}
    skipped_targets = [st.to_dict() for st in preflight_results if not st.available]

    # 5. --dry-run (strictly read-only; zero disk mutations)
    if args.dry_run:
        try:
            aice_bin_display = str(resolve_aice_bin(args.aice_bin))
        except FileNotFoundError as exc:
            if args.aice_bin is not None:
                print(f"ERROR: {exc}", file=sys.stderr)
                return 1
            aice_bin_display = f"MISSING ({exc})"

        arena_path = Path(args.arena_root).expanduser()
        completed_run_ids: set[str] = set()
        if args.resume and (arena_path / "meta").is_dir():
            _, completed_run_ids = _load_existing_arena_state(arena_path / "meta")

        print(
            _format_dry_run_report(
                arena_root=arena_path,
                arm=args.arm,
                model=args.model,
                backend=args.backend,
                aice_bin_display=aice_bin_display,
                wave=args.wave,
                workers=args.workers,
                max_repair_turns=args.max_repair_turns,
                turn_timeout=args.turn_timeout,
                resume=args.resume,
                preflight_results=preflight_results,
                planned_pairs=planned_pairs,
                status_by_target=status_by_target,
                completed_run_ids=completed_run_ids,
            )
        )
        return 0

    # 6. Live execution flow
    try:
        aice_bin = resolve_aice_bin(args.aice_bin)
    except FileNotFoundError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    try:
        arena_root = ensure_arena_root(args.arena_root)
    except (ValueError, OSError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    meta_root = arena_root / "meta"
    skipped_targets_path = meta_root / "skipped_targets.json"
    skipped_targets = _merge_skipped_targets(
        skipped_targets_path,
        preflight_results,
        merge_existing=args.resume,
    )
    _atomic_write_json(skipped_targets_path, skipped_targets)

    # Preload all existing conversation_ids (and passed run_ids for --resume) BEFORE launching new sessions
    seen_conversation_ids, completed_run_ids = _load_existing_arena_state(meta_root)
    seen_lock = threading.Lock()

    runnable_pairs: list[tuple[TargetDef, str]] = [
        (target, spec_id)
        for target, spec_id in planned_pairs
        if status_by_target[target.target_id].available
    ]

    to_execute: list[tuple[TargetDef, RosettaSpec, str]] = []
    resumed_skipped: list[str] = []
    for target, spec_id in runnable_pairs:
        run_id = f"{target.target_id}__{spec_id}__{args.arm}"
        if args.resume and run_id in completed_run_ids:
            resumed_skipped.append(run_id)
            continue
        to_execute.append((target, get_spec(spec_id), run_id))

    worker_errors: dict[str, str] = {}
    worker_errors_lock = threading.Lock()

    def _run_one(target: TargetDef, spec: RosettaSpec, run_id: str) -> ProgramSessionResult:
        program_dir, meta_dir = _clear_stale_run_dirs(arena_root, run_id)
        return run_program_session(
            program_dir=program_dir,
            meta_dir=meta_dir,
            spec=spec,
            target=target,
            arm=args.arm,
            model=args.model,
            aice_bin=aice_bin,
            seen_conversation_ids=seen_conversation_ids,
            max_repair_turns=args.max_repair_turns,
            turn_timeout_s=args.turn_timeout,
            backend=args.backend,
            manage_mcp_guard=False,
            seen_lock=seen_lock,
        )

    if to_execute:
        # Single run-level McpStateGuard shared across all workers on the SAME --arm
        with McpStateGuard(aice_bin=aice_bin, isolate_global_rules=True) as guard:
            guard.set_aice_mcp(args.arm in _MCP_ENABLED_ARMS)
            if args.workers == 1:
                for target, spec, run_id in to_execute:
                    try:
                        _run_one(target, spec, run_id)
                    except Exception as exc:
                        worker_errors[run_id] = f"{type(exc).__name__}: {exc}"
            else:
                with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
                    future_to_rid = {
                        pool.submit(_run_one, target, spec, run_id): run_id
                        for target, spec, run_id in to_execute
                    }
                    for fut in concurrent.futures.as_completed(future_to_rid):
                        rid = future_to_rid[fut]
                        try:
                            fut.result()
                        except Exception as exc:
                            with worker_errors_lock:
                                worker_errors[rid] = f"{type(exc).__name__}: {exc}"

    summary = analyze_arena(arena_root, aice_bin, skipped_targets=skipped_targets)
    _print_summary_table(
        summary,
        worker_errors=worker_errors,
        resumed_skipped=resumed_skipped,
    )

    planned_available_run_ids = [
        f"{target.target_id}__{spec_id}__{args.arm}" for target, spec_id in runnable_pairs
    ]
    return _evaluate_run_exit_code(summary, planned_available_run_ids, worker_errors)


if __name__ == "__main__":
    raise SystemExit(main())
