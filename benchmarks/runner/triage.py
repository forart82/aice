#!/usr/bin/env python3
"""Read-only deep trace-triage analyzer over AICE benchmark results directories."""
from __future__ import annotations

import argparse
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path

RUNNER_DIR = Path(__file__).resolve().parent
if str(RUNNER_DIR) not in sys.path:
    sys.path.insert(0, str(RUNNER_DIR))

from config import CLI_SPILL_BYTE_LIMIT, MCP_SPILL_BYTE_LIMIT, NATIVE_FILE_TOOLS, TIER_C_ARMS
from gemini_driver import _extract_aice_subcommands, _extract_error_text, _output_indicates_failure

SPILL_BYTE_LIMIT = MCP_SPILL_BYTE_LIMIT
UNCACHED_SPIKE_THRESHOLD = 4_000
CACHE_HIT_DROP_PCT = 75.0
PATH_TOKEN_RE = re.compile(r"([A-Za-z0-9_./-]+\.[A-Za-z0-9_]+)(?::[^\s'\"\\)]+)?")


def _med(vals: list[float]) -> float:
    return round(float(statistics.median(vals)), 2) if vals else 0.0


def _pct_saving(base: float, val: float) -> float:
    if base <= 0:
        return 0.0
    return round(((base - val) / base) * 100.0, 2)


def _extract_read_targets(tname: str, params: dict) -> tuple[list[str], bool]:
    """Return (normalized file paths targeted, is_outline)."""
    is_outline = False
    targets: list[str] = []
    if tname == "call_mcp_tool" and str(params.get("ServerName", "")).lower() == "aice":
        tool = str(params.get("ToolName", ""))
        args = params.get("Arguments") or {}
        if tool == "aice_read":
            is_outline = bool(args.get("outline")) or str(args.get("symbol", "")).lower() == "outline"
            raw_list = []
            if isinstance(args.get("paths"), list):
                raw_list.extend(str(x) for x in args["paths"])
            if args.get("path"):
                raw_list.extend(str(args["path"]).split())
            for item in raw_list:
                base = item.split(":")[0].strip()
                if base and "." in Path(base).name:
                    targets.append(base)
    elif tname == "run_command":
        cmd = str(params.get("CommandLine", ""))
        subs = _extract_aice_subcommands(cmd)
        if "read" in subs:
            is_outline = "--outline" in cmd
            for m in PATH_TOKEN_RE.finditer(cmd):
                targets.append(m.group(1))
    elif tname in ("read_file", "view_file"):
        p = str(params.get("Path") or params.get("AbsolutePath") or "")
        if p:
            targets.append(p)
    return sorted(set(targets)), is_outline


def _analyze_stream(run_id: str, arm: str, stream_path: Path) -> dict:
    turns: list[dict] = []
    aice_failures: list[dict] = []
    spills: list[dict] = []
    redundant_reads: list[dict] = []
    uncached_spikes: list[dict] = []
    arg_bytes_by_cat: dict[str, int] = defaultdict(int)
    tool_calls_by_cat: dict[str, int] = defaultdict(int)

    seen_full_reads: dict[str, int] = {}
    seen_any_reads: dict[str, list[tuple[int, bool]]] = defaultdict(list)
    cur_turn = 0

    if not stream_path.is_file():
        return {
            "turns": [],
            "aice_failures": [],
            "spills": [],
            "redundant_reads": [],
            "uncached_spikes": [],
            "arg_bytes_by_cat": {},
            "tool_calls_by_cat": {},
        }

    for raw in stream_path.read_text(encoding="utf-8", errors="replace").splitlines():
        s = raw.strip()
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

        if stype == "agent_response" and state == "DONE":
            cur_turn += 1
            u = su.get("usage") or {}
            in_t = int(u.get("input_tokens", 0) or 0)
            cache_t = int(u.get("cache_read_tokens", 0) or 0)
            out_t = int(u.get("output_tokens", 0) or 0)
            think_t = int(u.get("thinking_tokens", 0) or 0)
            denom = in_t + cache_t
            cache_hit_pct = round((cache_t / denom) * 100.0, 1) if denom > 0 else 0.0
            trec = {
                "turn": cur_turn,
                "uncached_in": in_t,
                "cache_read": cache_t,
                "cache_hit_pct": cache_hit_pct,
                "output": out_t,
                "thinking": think_t,
            }
            turns.append(trec)
            if cur_turn >= 2 and (in_t > UNCACHED_SPIKE_THRESHOLD or (denom > 10_000 and cache_hit_pct < CACHE_HIT_DROP_PCT)):
                uncached_spikes.append({"run_id": run_id, "arm": arm, **trec})

        elif stype == "tool" and state in ("DONE", "ERROR"):
            tinfo = su.get("tool_info") or {}
            tname = str(su.get("tool_name") or tinfo.get("name") or "unknown")
            params = tinfo.get("parameters") or {}
            out_txt = str(tinfo.get("output") or "")
            err_txt = _extract_error_text(tinfo)
            failed = (state == "ERROR") or _output_indicates_failure(tname, out_txt, err_txt)
            arg_bytes = len(json.dumps(params, ensure_ascii=False).encode("utf-8"))
            out_bytes = len(out_txt.encode("utf-8"))

            is_aice = False
            cat = tname
            if tname == "call_mcp_tool" and str(params.get("ServerName", "")).lower() == "aice":
                is_aice = True
                cat = str(params.get("ToolName") or "aice_mcp")
            elif tname in ("aice_read", "aice_splice"):
                is_aice = True
                cat = tname
            elif tname == "run_command":
                cmd = str(params.get("CommandLine") or "")
                subs = _extract_aice_subcommands(cmd)
                if subs:
                    is_aice = True
                    cat = f"aice_cli_{subs[0]}"
                else:
                    cat = "shell_cmd"
            elif tname in NATIVE_FILE_TOOLS:
                cat = f"native_{tname}"

            arg_bytes_by_cat[cat] += arg_bytes
            tool_calls_by_cat[cat] += 1

            if is_aice and failed:
                snippet = (err_txt or out_txt).strip().replace("\n", " ")[:220]
                aice_failures.append({
                    "run_id": run_id,
                    "arm": arm,
                    "turn": cur_turn,
                    "tool": cat,
                    "error": snippet,
                })

            has_output_txt = "output.txt" in out_txt
            hook_denied_cmd = failed and "denied by pre-tool hook" in err_txt.lower()
            is_aice_mcp_spill = cat in ("aice_read", "aice_splice", "aice_mcp") and (
                out_bytes > MCP_SPILL_BYTE_LIMIT or has_output_txt
            )
            is_aice_cli_spill = (not hook_denied_cmd) and cat.startswith("aice_cli_") and (
                out_bytes > CLI_SPILL_BYTE_LIMIT or has_output_txt
            )
            if out_bytes > SPILL_BYTE_LIMIT or has_output_txt:
                spills.append({
                    "run_id": run_id,
                    "arm": arm,
                    "turn": cur_turn,
                    "tool": cat,
                    "out_bytes": out_bytes,
                    "has_output_txt": has_output_txt,
                    "is_aice_mcp": is_aice_mcp_spill,
                    "is_aice_cli": is_aice_cli_spill,
                })

            targets, is_outline = _extract_read_targets(tname, params)
            for tgt in targets:
                prev = seen_any_reads[tgt]
                if is_outline and tgt in seen_full_reads:
                    redundant_reads.append({
                        "run_id": run_id,
                        "arm": arm,
                        "turn": cur_turn,
                        "kind": "post_read_outline",
                        "path": tgt,
                        "first_turn": seen_full_reads[tgt],
                    })
                elif prev and not is_outline and any(not was_out for _, was_out in prev):
                    redundant_reads.append({
                        "run_id": run_id,
                        "arm": arm,
                        "turn": cur_turn,
                        "kind": "duplicate_file_read",
                        "path": tgt,
                        "first_turn": prev[0][0],
                    })
                seen_any_reads[tgt].append((cur_turn, is_outline))
                if not is_outline and tgt not in seen_full_reads:
                    seen_full_reads[tgt] = cur_turn

    return {
        "turns": turns,
        "aice_failures": aice_failures,
        "spills": spills,
        "aice_mcp_spills": [x for x in spills if x.get("is_aice_mcp")],
        "aice_mcp_spills_count": sum(1 for x in spills if x.get("is_aice_mcp")),
        "aice_mcp_output_txt_spills_count": sum(
            1 for x in spills if x.get("is_aice_mcp") and x.get("has_output_txt")
        ),
        "aice_cli_spills": [x for x in spills if x.get("is_aice_cli")],
        "aice_cli_spills_count": sum(1 for x in spills if x.get("is_aice_cli")),
        "aice_cli_output_txt_spills_count": sum(
            1 for x in spills if x.get("is_aice_cli") and x.get("has_output_txt")
        ),
        "redundant_reads": redundant_reads,
        "uncached_spikes": uncached_spikes,
        "arg_bytes_by_cat": dict(arg_bytes_by_cat),
        "tool_calls_by_cat": dict(tool_calls_by_cat),
    }


def _analyze_gains(run_id: str, arm: str, gains_path: Path) -> list[dict]:
    expansions: list[dict] = []
    if not gains_path.is_file():
        return expansions
    for line in gains_path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            g = json.loads(line)
        except Exception:
            continue
        op = g.get("o", "")
        n1 = int(g.get("n1", 0) or 0)
        a1 = int(g.get("a1", 0) or 0)
        if op in ("context", "read") and n1 > 0 and a1 > n1:
            expansions.append({
                "run_id": run_id,
                "arm": arm,
                "file": g.get("f", ""),
                "mf": g.get("mf", []),
                "lang": g.get("l", ""),
                "raw_cl100k": n1,
                "aice_cl100k": a1,
                "delta_tok": a1 - n1,
                "pct": round(((n1 - a1) / n1) * 100.0, 2),
            })
    return expansions


def analyze_results_dir(results_dir: Path) -> dict:
    raw_path = results_dir / "raw_runs.jsonl"
    if not raw_path.is_file():
        raise FileNotFoundError(f"Missing {raw_path}")
    records = [json.loads(ln) for ln in raw_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
    tier_c = [r for r in records if r.get("provenance", {}).get("tier") == "C"]

    aice_failures: list[dict] = []
    ir_expansions: list[dict] = []
    spills: list[dict] = []
    redundant_reads: list[dict] = []
    uncached_spikes: list[dict] = []
    arm_arg_bytes: dict[str, dict[str, int]] = defaultdict(lambda: defaultdict(int))
    by_case_arm: dict[str, dict[str, list[dict]]] = defaultdict(lambda: defaultdict(list))

    for rec in tier_c:
        prov = rec["provenance"]
        run_id = prov["run_id"]
        arm = prov["arm"]
        cid = prov["case_id"]
        by_case_arm[cid][arm].append(rec)

        art_dir = results_dir / "artifacts" / run_id
        s_info = _analyze_stream(run_id, arm, art_dir / "stream.jsonl")
        aice_failures.extend(s_info["aice_failures"])
        spills.extend(s_info["spills"])
        redundant_reads.extend(s_info["redundant_reads"])
        uncached_spikes.extend(s_info["uncached_spikes"])
        for cat, b in s_info["arg_bytes_by_cat"].items():
            arm_arg_bytes[arm][cat] += b

        ir_expansions.extend(_analyze_gains(run_id, arm, art_dir / "aice_gains.jsonl"))

    # Per-case signed deltas vs Native & RTK
    case_breakdown: dict[str, dict] = {}
    arm_totals: dict[str, dict[str, float]] = defaultdict(lambda: defaultdict(float))
    for cid in sorted(by_case_arm.keys()):
        arms_map = by_case_arm[cid]
        nat_pass = [r for r in arms_map.get("gemini_native", []) if r["status"] == "PASS"]
        rtk_pass = [r for r in arms_map.get("gemini_rtk", []) if r["status"] == "PASS"]
        nat_q = _med([r["provider_usage"]["billable_quota_Q"] for r in nat_pass])
        rtk_q = _med([r["provider_usage"]["billable_quota_Q"] for r in rtk_pass])
        nat_t = _med([r["turns_and_tools"]["llm_turns"] for r in nat_pass])
        nat_th = _med([r["provider_usage"].get("thinking_tokens", 0) for r in nat_pass])

        c_out = {}
        for arm in TIER_C_ARMS:
            runs = arms_map.get(arm, [])
            if not runs:
                continue
            passing = [r for r in runs if r["status"] == "PASS"]
            med_q = _med([r["provider_usage"]["billable_quota_Q"] for r in passing])
            med_t = _med([r["turns_and_tools"]["llm_turns"] for r in passing])
            med_in = _med([r["provider_usage"]["uncached_input_tokens"] for r in passing])
            med_cr = _med([r["provider_usage"]["cache_read_tokens"] for r in passing])
            med_out = _med([r["provider_usage"]["output_tokens"] for r in passing])
            med_th = _med([r["provider_usage"].get("thinking_tokens", 0) for r in passing])
            aice_err = sum(r["turns_and_tools"].get("aice_tool_failed", 0) for r in runs)
            aice_ret = sum(r["turns_and_tools"].get("aice_retry_turns", 0) for r in runs)

            c_out[arm] = {
                "pass": f"{len(passing)}/{len(runs)}",
                "med_Q": med_q,
                "delta_Q_vs_native_pct": _pct_saving(nat_q, med_q),
                "delta_Q_vs_rtk_pct": _pct_saving(rtk_q, med_q),
                "med_turns": med_t,
                "delta_turns_vs_native": round(med_t - nat_t, 2),
                "med_uncached_in": med_in,
                "med_cache_read": med_cr,
                "med_output": med_out,
                "med_thinking": med_th,
                "delta_thinking_vs_native": round(med_th - nat_th, 1),
                "aice_err": aice_err,
                "aice_retry_turns": aice_ret,
            }
            arm_totals[arm]["sum_med_Q"] += med_q
            arm_totals[arm]["sum_med_turns"] += med_t
            arm_totals[arm]["sum_med_uncached_in"] += med_in
            arm_totals[arm]["sum_med_cache_read"] += med_cr
            arm_totals[arm]["sum_med_output"] += med_out
            arm_totals[arm]["sum_med_thinking"] += med_th
            arm_totals[arm]["aice_err"] += aice_err
            arm_totals[arm]["aice_retry_turns"] += aice_ret
        case_breakdown[cid] = c_out

    nat_sum_q = arm_totals.get("gemini_native", {}).get("sum_med_Q", 0.0)
    rtk_sum_q = arm_totals.get("gemini_rtk", {}).get("sum_med_Q", 0.0)
    nat_sum_th = arm_totals.get("gemini_native", {}).get("sum_med_thinking", 0.0)
    arm_summary: dict[str, dict] = {}
    for arm, tot in arm_totals.items():
        arm_summary[arm] = {
            **{k: round(v, 2) for k, v in tot.items()},
            "delta_Q_vs_native_pct": _pct_saving(nat_sum_q, tot["sum_med_Q"]),
            "delta_Q_vs_rtk_pct": _pct_saving(rtk_sum_q, tot["sum_med_Q"]),
            "delta_thinking_vs_native": round(tot["sum_med_thinking"] - nat_sum_th, 1),
            "arg_bytes_by_tool": dict(arm_arg_bytes[arm]),
            "aice_failures_count": sum(1 for x in aice_failures if x["arm"] == arm),
            "ir_expansions_count": sum(1 for x in ir_expansions if x["arm"] == arm),
            "spills_count": sum(1 for x in spills if x["arm"] == arm),
            "aice_mcp_spills": sum(1 for x in spills if x["arm"] == arm and x.get("is_aice_mcp")),
            "aice_mcp_output_txt_spills": sum(
                1 for x in spills if x["arm"] == arm and x.get("is_aice_mcp") and x.get("has_output_txt")
            ),
            "aice_cli_spills": sum(1 for x in spills if x["arm"] == arm and x.get("is_aice_cli")),
            "aice_cli_output_txt_spills": sum(
                1 for x in spills if x["arm"] == arm and x.get("is_aice_cli") and x.get("has_output_txt")
            ),
            "redundant_reads_count": sum(1 for x in redundant_reads if x["arm"] == arm),
            "uncached_spikes_count": sum(1 for x in uncached_spikes if x["arm"] == arm),
        }

    return {
        "results_dir": str(results_dir),
        "tier_c_runs": len(tier_c),
        "arm_summary": arm_summary,
        "case_breakdown": case_breakdown,
        "aice_failures": aice_failures,
        "ir_expansions": ir_expansions,
        "spills": spills,
        "aice_mcp_spills": [x for x in spills if x.get("is_aice_mcp")],
        "aice_mcp_spills_count": sum(1 for x in spills if x.get("is_aice_mcp")),
        "aice_mcp_output_txt_spills_count": sum(
            1 for x in spills if x.get("is_aice_mcp") and x.get("has_output_txt")
        ),
        "aice_cli_spills": [x for x in spills if x.get("is_aice_cli")],
        "aice_cli_spills_count": sum(1 for x in spills if x.get("is_aice_cli")),
        "aice_cli_output_txt_spills_count": sum(
            1 for x in spills if x.get("is_aice_cli") and x.get("has_output_txt")
        ),
        "redundant_reads": redundant_reads,
        "uncached_spikes": uncached_spikes,
    }


def _print_human(report: dict) -> None:
    print(f"=== DEEP TRACE TRIAGE: {report['results_dir']} ({report['tier_c_runs']} Tier C runs) ===\n")
    print("1. ARM SUMMARY (Sum of Per-Case Medians):")
    for arm in TIER_C_ARMS:
        s = report["arm_summary"].get(arm)
        if not s:
            continue
        print(
            f"  {arm:17s} | Q={s['sum_med_Q']:9.1f} (vsNat {s['delta_Q_vs_native_pct']:+6.2f}% | vsRTK {s['delta_Q_vs_rtk_pct']:+6.2f}%) "
            f"| T={s['sum_med_turns']:4.1f} | In={s['sum_med_uncached_in']:7.0f} | CR={s['sum_med_cache_read']:8.0f} "
            f"| Out={s['sum_med_output']:6.0f} | Thk={s['sum_med_thinking']:5.0f} ({s['delta_thinking_vs_native']:+.0f}) "
            f"| Err={int(s['aice_err'])} Exp={s['ir_expansions_count']} Spill={s['spills_count']} MCPSpill={s['aice_mcp_spills']} CLISpill={s['aice_cli_spills']} DupRd={s['redundant_reads_count']} UncSpk={s['uncached_spikes_count']}"
        )

    print("\n2. PER-CASE DELTA BREAKDOWN (ΔQ vs Native | Turns | Think Δ | AICE Err):")
    for cid, cmap in report["case_breakdown"].items():
        parts = []
        for arm in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both", "gemini_rtk"):
            c = cmap.get(arm)
            if c:
                short = arm.replace("gemini_", "")
                parts.append(f"{short}:{c['delta_Q_vs_native_pct']:+.1f}%(T{c['delta_turns_vs_native']:+.0f},Th{c['delta_thinking_vs_native']:+.0f},E{c['aice_err']})")
        print(f"  {cid:35s} | " + " | ".join(parts))

    print(f"\n3. AICE TOOL FAILURES ({len(report['aice_failures'])}):")
    for f in report["aice_failures"]:
        print(f"  - {f['run_id']} T{f['turn']} [{f['tool']}]: {f['error']}")

    print(f"\n4. IR TOKEN EXPANSIONS a1 > n1 ({len(report['ir_expansions'])}):")
    for e in sorted(report["ir_expansions"], key=lambda x: x["delta_tok"], reverse=True)[:15]:
        print(f"  - {e['run_id']} [{e['lang']}] {e['file']} ({e['raw_cl100k']} -> {e['aice_cl100k']}, +{e['delta_tok']} tok / {e['pct']:+.1f}%)")

    mcp_spills = report.get("aice_mcp_spills") or []
    cli_spills = report.get("aice_cli_spills") or []
    print(
        f"\n5. OUTPUT SPILLS >{SPILL_BYTE_LIMIT}B (CLI>{CLI_SPILL_BYTE_LIMIT}B) OR output.txt ({len(report['spills'])}, "
        f"aice_mcp_spills={len(mcp_spills)}, output_txt={report.get('aice_mcp_output_txt_spills_count', 0)}, "
        f"aice_cli_spills={len(cli_spills)}, cli_output_txt={report.get('aice_cli_output_txt_spills_count', 0)}):"
    )
    if mcp_spills:
        print(f"  [!] LOUD WARNING: {len(mcp_spills)} AICE MCP spill(s) detected!")
    if cli_spills:
        print(f"  [!] LOUD WARNING: {len(cli_spills)} AICE CLI spill(s) detected!")
    for sp in report["spills"][:15]:
        tag = (
            " [AICE_MCP_SPILL]"
            if sp.get("is_aice_mcp")
            else (" [AICE_CLI_SPILL]" if sp.get("is_aice_cli") else "")
        )
        print(f"  - {sp['run_id']} T{sp['turn']} [{sp['tool']}]{tag} {sp['out_bytes']}B output.txt={sp['has_output_txt']}")

    print(f"\n6. REDUNDANT READS / POST-READ OUTLINES ({len(report['redundant_reads'])}):")
    for rr in report["redundant_reads"][:15]:
        print(f"  - {rr['run_id']} T{rr['turn']} [{rr['kind']}] {rr['path']} (first T{rr['first_turn']})")

    print(f"\n7. UNCACHED INPUT SPIKES (Turn>=2, >{UNCACHED_SPIKE_THRESHOLD} or cache_hit<{CACHE_HIT_DROP_PCT}%): {len(report['uncached_spikes'])}")
    by_arm_spk: dict[str, list[dict]] = defaultdict(list)
    for sp in report["uncached_spikes"]:
        by_arm_spk[sp["arm"]].append(sp)
    for arm, items in sorted(by_arm_spk.items()):
        top = sorted(items, key=lambda x: x["uncached_in"], reverse=True)[:3]
        top_str = ", ".join(f"{x['run_id']}#T{x['turn']}:{x['uncached_in']}(hit={x['cache_hit_pct']}%)" for x in top)
        print(f"  - {arm}: {len(items)} spike(s) | top: {top_str}")

    print("\n8. TOOL ARGUMENT BYTES (4x Output-Token Driver):")
    for arm in TIER_C_ARMS:
        s = report["arm_summary"].get(arm)
        if not s:
            continue
        ab = s["arg_bytes_by_tool"]
        top_cats = sorted(ab.items(), key=lambda kv: kv[1], reverse=True)[:5]
        print(f"  - {arm:17s}: " + ", ".join(f"{k}={v}B" for k, v in top_cats))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Deep trace-triage analyzer for AICE benchmark runs.")
    ap.add_argument("results_dir", help="Path to benchmark results directory containing raw_runs.jsonl")
    ap.add_argument("--json", action="store_true", help="Emit machine-readable JSON")
    args = ap.parse_args(argv)
    rep = analyze_results_dir(Path(args.results_dir).resolve())
    if args.json:
        print(json.dumps(rep, indent=2))
    else:
        _print_human(rep)
    return 0


if __name__ == "__main__":
    sys.exit(main())
