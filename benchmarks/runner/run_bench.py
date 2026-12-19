#!/usr/bin/env python3
"""Main CLI runner for the AICE Honest Benchmark Suite."""
from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

RUNNER_DIR = Path(__file__).resolve().parent
if str(RUNNER_DIR) not in sys.path:
    sys.path.insert(0, str(RUNNER_DIR))

from arms import McpStateGuard, provision_arm_workspace
from bpe_meter import ExactBpeMeter
from config import (
    ALL_ARMS,
    BENCH_ROOT,
    PINNED_MODEL,
    REPO_ROOT,
    RESULTS_DIR,
    TIER_C_ARMS,
    collect_host_provenance,
    resolve_aice_bin,
    sha256_file,
    sha256_tree,
)
from gemini_driver import run_gemini_session
from oracle import collect_diff_metrics, run_oracle_with_quality
from parity import prepare_session_transcripts_dir, verify_post_hoc_parity
from report import generate_report
from validate import discover_cases, validate_all_cases


def _utc_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _missing_toolchains(required: list[str]) -> list[str]:
    return [t for t in required if not shutil.which(t)]


def load_resume_state(out_dir: Path, current_prov: dict) -> set[str]:
    """Validate matching binary/commit/model provenance and return completed run_ids for --resume."""
    prov_path = out_dir / "provenance.json"
    if prov_path.is_file():
        old_prov = json.loads(prov_path.read_text(encoding="utf-8"))
        for key in ("aice_binary_sha256", "git_commit", "model"):
            old_val = old_prov.get(key)
            cur_val = current_prov.get(key)
            if old_val and cur_val and old_val != cur_val:
                raise ValueError(
                    f"Cannot --resume in {out_dir}: provenance mismatch on '{key}' "
                    f"(existing={old_val}, current={cur_val}). Use a fresh --out directory."
                )
    completed: set[str] = set()
    raw_jsonl = out_dir / "raw_runs.jsonl"
    if raw_jsonl.is_file():
        for line in raw_jsonl.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                rec = json.loads(line)
                rid = rec.get("provenance", {}).get("run_id")
                if rid:
                    completed.add(str(rid))
            except Exception:
                continue
    return completed


def assert_clean_proof_gate(
    prov: dict,
    lock_path: Path | None = None,
) -> None:
    """Enforce single clean commit (`git_dirty == False`) and untouched HOLDOUT_LOCK.sha256."""
    if prov.get("git_dirty"):
        raise ValueError(
            "Clean proof gate FAILED: working tree has uncommitted changes (git_dirty == True). "
            "Commit cleanly before running an official proof."
        )
    lp = lock_path or (BENCH_ROOT / "HOLDOUT_LOCK.sha256")
    if lp.is_file():
        mismatches: list[str] = []
        for ln in lp.read_text(encoding="utf-8").splitlines():
            s = ln.strip()
            if not s or s.startswith("#"):
                continue
            parts = s.split(None, 1)
            if len(parts) != 2:
                continue
            expected_hash, rel_path = parts[0].strip(), parts[1].strip()
            target = REPO_ROOT / rel_path
            if not target.is_file():
                mismatches.append(f"MISSING:{rel_path}")
            else:
                actual = sha256_file(target)
                if actual != expected_hash:
                    mismatches.append(f"MODIFIED:{rel_path}")
        if mismatches:
            raise ValueError(
                f"Clean proof gate FAILED: HOLDOUT_LOCK.sha256 violation ({len(mismatches)} file(s)): "
                f"{mismatches[:5]}"
            )


def build_run_schedule(
    cases: list[tuple[Path, dict]],
    arm_filter: list[str] | None,
    repeats_override: int | None,
    all_controls: bool = False,
    interleave: bool = True,
) -> list[tuple[Path, dict, str, int, int]]:
    """Build deterministic execution schedule. When interleave=True, groups by repeat and rotates arm order."""
    case_specs: list[tuple[int, Path, dict, list[str], int]] = []
    for idx, (case_dir, manifest) in enumerate(cases):
        if manifest["tier"] == "A":
            arms = [a for a in manifest["arms"] if not arm_filter or a in arm_filter]
            reps = 1
        else:
            if arm_filter:
                arms = [a for a in TIER_C_ARMS if a in arm_filter]
            elif all_controls:
                arms = list(TIER_C_ARMS)
            else:
                arms = list(manifest["arms"])
            reps = repeats_override if repeats_override is not None else int(manifest["repeats"])
        case_specs.append((idx, case_dir, manifest, arms, reps))

    schedule: list[tuple[Path, dict, str, int, int]] = []
    if not interleave:
        for _, case_dir, manifest, arms, reps in case_specs:
            for arm in arms:
                for rep in range(1, reps + 1):
                    schedule.append((case_dir, manifest, arm, rep, reps))
        return schedule

    max_reps = max((s[4] for s in case_specs), default=0)
    for rep in range(1, max_reps + 1):
        for idx, case_dir, manifest, arms, reps in case_specs:
            if rep > reps or not arms:
                continue
            shift = (idx + rep - 1) % len(arms)
            rotated = arms[shift:] + arms[:shift]
            for arm in rotated:
                schedule.append((case_dir, manifest, arm, rep, reps))
    return schedule


def _empty_result(
    provenance_base: dict,
    case_id: str,
    tier: str,
    arm: str,
    repeat_idx: int,
    status: str,
    errors: list[str],
    model: str = PINNED_MODEL,
) -> dict:
    return {
        "schema_version": "1.0",
        "status": status,
        "provenance": {
            "run_id": f"{case_id}__{arm}__r{repeat_idx}",
            "timestamp_utc": _utc_now(),
            "case_id": case_id,
            "tier": tier,
            "arm": arm,
            "repeat_idx": repeat_idx,
            "model": model if tier == "C" else "deterministic",
            "git_commit": provenance_base["git_commit"],
            "git_dirty": provenance_base["git_dirty"],
            "aice_binary_sha256": provenance_base["aice_binary_sha256"],
            "rtk_version": provenance_base["rtk_version"],
            "agy_version": provenance_base["agy_version"],
            "fixture_sha256": "",
            "conversation_id": "",
        },
        "correctness": {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": 0,
            "tests_total": 0,
            "diff_scope_ok": False,
            "rollback_ok": False,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "changed_files": [],
            "errors": errors,
        },
        "turns_and_tools": {
            "llm_turns": 0,
            "tool_calls_total": 0,
            "tool_calls_failed": 0,
            "aice_tool_failed": 0,
            "aice_splice_calls": 0,
            "aice_splice_failed": 0,
            "aice_read_failed": 0,
            "native_tool_failed": 0,
            "shell_cmd_failed": 0,
            "retry_turns": 0,
            "aice_retry_turns": 0,
            "isolation_violations": 0,
            "by_tool": {},
        },
        "surface_usage": {
            "aice_mcp_calls": 0,
            "aice_mcp_by_tool": {},
            "aice_cli_calls": 0,
            "aice_cli_by_subcommand": {},
            "rtk_shell_calls": 0,
            "mcp_schema_reads": 0,
            "native_file_calls": 0,
            "native_shell_calls": 0,
            "aice_mcp_share_pct": 0.0,
            "aice_cli_share_pct": 0.0,
        },
        "provider_usage": {
            "uncached_input_tokens": 0,
            "cache_read_tokens": 0,
            "output_tokens": 0,
            "thinking_tokens": 0,
            "total_tokens": 0,
            "billable_quota_Q": 0.0,
            "rule_card_bpe_cl100k": 0,
            "mcp_schema_bpe_cl100k": 0,
        },
        "routingStats": {
            "directOps": 0,
            "hookRoutedOps": 0,
            "hookBlockedOps": 0,
            "fallbackOps": 0,
            "directPct": 0.0,
            "nonVoluntaryPct": 0.0,
            "fallbackPct": 0.0,
            "fallbackReasons": {},
        },
        "timing": {"wall_ms": 0.0, "oracle_ms": 0.0},
    }


def _setup_workspace(case_dir: Path, manifest: dict, workspace: Path) -> str:
    setup_script = case_dir / manifest["oracle"]["setup_script"]
    subprocess.run(
        ["python3", str(setup_script), str(workspace)],
        check=True,
        capture_output=True,
        text=True,
        timeout=120,
    )
    return sha256_tree(workspace)


def execute_case_run(
    case_dir: Path,
    manifest: dict,
    arm: str,
    repeat_idx: int,
    aice_bin: Path,
    bpe: ExactBpeMeter,
    provenance_base: dict,
    out_dir: Path,
    mcp_guard: McpStateGuard | None,
    model: str = PINNED_MODEL,
) -> dict:
    case_id = manifest["id"]
    tier = manifest["tier"]
    missing = _missing_toolchains(manifest.get("required_toolchains", []))
    if tier == "C":
        if not shutil.which("agy"):
            missing.append("agy")
        if arm in ("gemini_rtk", "gemini_rtk_hook") and not shutil.which("rtk"):
            missing.append("rtk")
    if missing:
        return _empty_result(
            provenance_base,
            case_id,
            tier,
            arm,
            repeat_idx,
            "SKIPPED_NO_TOOLCHAIN",
            [f"Missing required toolchains: {sorted(set(missing))}"],
        )

    run_id = f"{case_id}__{arm}__r{repeat_idx}"
    run_artifacts = out_dir / "artifacts" / run_id
    run_artifacts.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix=f"aice_bench_{case_id}_{arm}_") as td:
        workspace = Path(td) / "repo"
        fixture_hash = _setup_workspace(case_dir, manifest, workspace)

        if tier == "A":
            correctness, quality, oracle_ms = run_oracle_with_quality(case_dir, manifest, workspace, aice_bin)
            rec = _empty_result(
                provenance_base,
                case_id,
                tier,
                arm,
                repeat_idx,
                "PASS" if correctness["oracle_passed"] else "FAIL_ORACLE",
                correctness["errors"],
            )
            rec["provenance"]["fixture_sha256"] = fixture_hash
            rec["correctness"] = correctness
            rec["quality"] = quality
            rec["timing"] = {"wall_ms": oracle_ms, "oracle_ms": oracle_ms}
            return rec

        # Tier C live session
        arm_prov = provision_arm_workspace(workspace, run_artifacts, arm, bpe, aice_bin=aice_bin)
        if mcp_guard is not None:
            mcp_guard.set_aice_mcp(arm_prov.aice_mcp_enabled)

        prompt_text = (case_dir / "prompt.md").read_text(encoding="utf-8")
        stream_dump = run_artifacts / "stream.jsonl"
        parsed, wall_ms, timed_out = run_gemini_session(
            workspace=workspace,
            prompt_text=prompt_text,
            arm_prov=arm_prov,
            aice_bin=aice_bin,
            timeout_seconds=int(manifest.get("timeout_seconds", 300)),
            stream_dump_path=stream_dump,
            model=model,
        )

        # Save complete git diff (including newly created untracked files) + churn stats
        full_diff, diff_stats = collect_diff_metrics(workspace)
        (run_artifacts / "final.diff").write_text(full_diff, encoding="utf-8")

        correctness, quality, oracle_ms = run_oracle_with_quality(
            case_dir,
            manifest,
            workspace,
            aice_bin,
            diff_stats=diff_stats,
            quality_trace=parsed.get("quality_trace"),
        )

        parity_report: dict | None = None
        if arm in ("gemini_aice_cli", "gemini_aice_mcp", "gemini_aice_both"):
            stream_lines = stream_dump.read_text(encoding="utf-8").splitlines() if stream_dump.is_file() else []
            transcripts_dir = prepare_session_transcripts_dir(
                workspace=workspace,
                run_artifacts=run_artifacts,
                stream_lines=stream_lines,
                conversation_id=parsed.get("conversation_id", ""),
            )
            parity_report = verify_post_hoc_parity(
                workspace=workspace,
                aice_bin=aice_bin,
                telemetry_dir=arm_prov.telemetry_dir or arm_prov.telemetry_path.parent,
                transcripts_dir=transcripts_dir,
                parsed=parsed,
                isolated_home=arm_prov.isolated_home,
            )
            (run_artifacts / "parity.json").write_text(
                json.dumps(parity_report, indent=2) + "\n",
                encoding="utf-8",
            )

        if timed_out:
            final_status = "TIMEOUT"
        elif parsed["runner_status"] != "OK":
            final_status = "FAIL_RUNNER"
        elif parity_report is not None and not parity_report.get("parity_ok", False):
            correctness["errors"].append(f"Post-hoc parity mismatch: {parity_report.get('mismatches')}")
            final_status = "FAIL_RUNNER"
        elif correctness["oracle_passed"]:
            final_status = "PASS"
        else:
            final_status = "FAIL_ORACLE"

        return {
            "schema_version": "1.0",
            "status": final_status,
            "provenance": {
                "run_id": run_id,
                "timestamp_utc": _utc_now(),
                "case_id": case_id,
                "tier": tier,
                "arm": arm,
                "repeat_idx": repeat_idx,
                "model": model,
                "git_commit": provenance_base["git_commit"],
                "git_dirty": provenance_base["git_dirty"],
                "aice_binary_sha256": provenance_base["aice_binary_sha256"],
                "rtk_version": provenance_base["rtk_version"],
                "agy_version": provenance_base["agy_version"],
                "fixture_sha256": fixture_hash,
                "conversation_id": parsed["conversation_id"],
            },
            "correctness": correctness,
            "quality": quality,
            "turns_and_tools": parsed["turns_and_tools"],
            "surface_usage": parsed["surface_usage"],
            "provider_usage": parsed["provider_usage"],
            "routingStats": parsed["routingStats"],
            "parity": parity_report,
            "timing": {"wall_ms": wall_ms, "oracle_ms": oracle_ms},
        }


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="AICE Honest Benchmark Runner (Gemini Hydrogen Medium)")
    ap.add_argument("--validate", action="store_true", help="Validate all benchmark cases and exit")
    ap.add_argument("--tier", choices=["A", "C", "all"], default="A", help="Tier to execute")
    ap.add_argument("--case", action="append", default=[], help="Filter specific case ID(s)")
    ap.add_argument("--arm", action="append", choices=list(ALL_ARMS), default=[], help="Filter specific arm(s)")
    ap.add_argument("--repeats", type=int, default=None, help="Override repeat count per case/arm")
    ap.add_argument("--bin", dest="aice_bin", default=None, help="Path to compiled aice release binary")
    ap.add_argument("--out", default=None, help="Output directory for results")
    ap.add_argument("--resume", action="store_true", help="Resume an interrupted run in --out (verifies binary/commit/model match)")
    ap.add_argument("--model", default=PINNED_MODEL, help=f"Model ID for Tier C runs (default: {PINNED_MODEL})")
    ap.add_argument("--all-controls", action="store_true", help="Run all 7 Tier C arms (incl. gemini_native_coached & gemini_rtk_hook)")
    ap.add_argument("--no-interleave", action="store_true", help="Disable repeat-interleaved rotated arm scheduling")
    ap.add_argument("--require-clean-proof", action="store_true", help="Fail fast if git_dirty or HOLDOUT_LOCK.sha256 fails")
    ap.add_argument("--report-only", default=None, help="Regenerate REPORT.md from existing raw_runs.jsonl")
    args = ap.parse_args(argv)

    if args.report_only:
        jsonl_path = Path(args.report_only).resolve()
        prov_path = jsonl_path.parent / "provenance.json"
        prov = json.loads(prov_path.read_text(encoding="utf-8")) if prov_path.is_file() else {}
        out_md = jsonl_path.parent / "REPORT.md"
        generate_report(jsonl_path, prov, out_md)
        print(f"Generated {out_md}")
        return 0

    count, errs = validate_all_cases()
    if errs:
        print(f"VALIDATION FAILED ({len(errs)} error(s) across {count} case(s)):", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1
    print(f"Validation OK: {count} benchmark case(s) conform to PROTOCOL.md")
    if args.validate:
        return 0

    aice_bin = resolve_aice_bin(args.aice_bin)
    bpe = ExactBpeMeter(aice_bin)
    prov = collect_host_provenance(aice_bin)
    prov["model"] = args.model
    if args.require_clean_proof:
        try:
            assert_clean_proof_gate(prov)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2

    cases = discover_cases(tier=args.tier, case_filter=args.case or None)
    if not cases:
        print("No matching benchmark cases found.", file=sys.stderr)
        return 1

    if args.resume and not args.out:
        print("ERROR: --resume requires an explicit --out <dir>.", file=sys.stderr)
        return 2

    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_dir = Path(args.out).resolve() if args.out else (RESULTS_DIR / f"{stamp}_{prov['git_short']}")
    out_dir.mkdir(parents=True, exist_ok=True)
    completed_ids: set[str] = set()
    if args.resume:
        try:
            completed_ids = load_resume_state(out_dir, prov)
        except ValueError as exc:
            print(f"ERROR: {exc}", file=sys.stderr)
            return 2
        print(f"Resume enabled in {out_dir}: {len(completed_ids)} completed run(s) will be skipped.", flush=True)
    if not (out_dir / "provenance.json").is_file() or not args.resume:
        (out_dir / "provenance.json").write_text(json.dumps(prov, indent=2) + "\n", encoding="utf-8")
    raw_jsonl = out_dir / "raw_runs.jsonl"

    needs_mcp_guard = any(m["tier"] == "C" for _, m in cases)
    any_failed = False

    def _run_all(mcp_guard: McpStateGuard | None) -> None:
        nonlocal any_failed
        schedule = build_run_schedule(
            cases,
            arm_filter=args.arm or None,
            repeats_override=args.repeats,
            all_controls=args.all_controls,
            interleave=not args.no_interleave,
        )
        for case_dir, manifest, arm, rep, repeats in schedule:
            cid = manifest["id"]
            run_id = f"{cid}__{arm}__r{rep}"
            if run_id in completed_ids:
                print(f"[SKIP-RESUME] {run_id}", flush=True)
                continue
            print(f"[RUN] {cid} | arm={arm} | repeat={rep}/{repeats}", flush=True)
            rec = execute_case_run(
                case_dir=case_dir,
                manifest=manifest,
                arm=arm,
                repeat_idx=rep,
                aice_bin=aice_bin,
                bpe=bpe,
                provenance_base=prov,
                out_dir=out_dir,
                mcp_guard=mcp_guard,
                model=args.model,
            )
            with raw_jsonl.open("a", encoding="utf-8") as f:
                f.write(json.dumps(rec) + "\n")
            q = rec["provider_usage"]["billable_quota_Q"]
            think = rec["provider_usage"].get("thinking_tokens", 0)
            tt = rec["turns_and_tools"]
            t = tt["llm_turns"]
            su = rec["surface_usage"]
            ql = rec.get("quality") or {}
            print(
                f"  -> {rec['status']} | turns={t} | Q={q:.1f} | think={think} | "
                f"aice_err={tt.get('aice_tool_failed', 0)}(spl={tt.get('aice_splice_failed', 0)}) | "
                f"lint={ql.get('lint_ok')} 1st={ql.get('first_try_verify_ok')} | "
                f"mcp={su['aice_mcp_calls']} cli={su['aice_cli_calls']} rtk={su['rtk_shell_calls']} "
                f"nat_f={su['native_file_calls']} | wall={rec['timing']['wall_ms']:.0f}ms",
                flush=True,
            )
            if rec["status"] != "PASS" and rec["status"] != "SKIPPED_NO_TOOLCHAIN":
                any_failed = True

    if needs_mcp_guard:
        with McpStateGuard(aice_bin=aice_bin, isolate_global_rules=True) as guard:
            _run_all(guard)
    else:
        _run_all(None)

    report_md = out_dir / "REPORT.md"
    generate_report(raw_jsonl, prov, report_md)
    print(f"\nReport written to: {report_md}")
    return 1 if any_failed and args.tier == "A" else 0


if __name__ == "__main__":
    sys.exit(main())
