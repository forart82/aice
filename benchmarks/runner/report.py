"""Deterministic Markdown report generator strictly from immutable raw_runs.jsonl."""
from __future__ import annotations

import json
import statistics
from collections import defaultdict
from pathlib import Path

from config import TIER_C_ARMS


def _med(vals: list[float | int]) -> float:
    return float(statistics.median(vals)) if vals else 0.0


def _pct_reduction(baseline: float, candidate: float) -> str:
    """Positive = candidate saved tokens/turns vs baseline; negative = candidate cost more."""
    if baseline <= 0:
        return "n/a"
    delta = ((baseline - candidate) / baseline) * 100.0
    return f"{delta:+.1f}%"


def _turn_delta(baseline: float, candidate: float) -> str:
    diff = candidate - baseline
    return f"{diff:+.1f}"


def generate_report(raw_jsonl: Path, provenance: dict, out_md: Path) -> str:
    rows: list[dict] = []
    if raw_jsonl.is_file():
        for ln in raw_jsonl.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                rows.append(json.loads(ln))

    lines: list[str] = [
        "# AICE Honest Benchmark Report",
        "",
        "> Auto-generated strictly from immutable `raw_runs.jsonl`. Signed deltas are never clamped; failed oracle runs are excluded from savings medians and reported in pass rates.",
        "",
        "## 1. Provenance",
        "",
        f"- **Model**: `{provenance.get('model', 'unknown')}`",
        f"- **AICE Git Commit**: `{provenance.get('git_commit', 'unknown')}` (dirty=`{provenance.get('git_dirty')}`)",
        f"- **AICE Version / Binary SHA-256**: `{provenance.get('aice_version', '')}` / `{provenance.get('aice_binary_sha256', '')[:16]}...`",
        f"- **RTK Version**: `{provenance.get('rtk_version', 'unknown')}`",
        f"- **AGY Version**: `{provenance.get('agy_version', 'unknown')}`",
        f"- **Host OS / Python**: `{provenance.get('os', '')}` / `{provenance.get('python_version', '')}`",
        "",
    ]

    tier_a = [r for r in rows if r["provenance"]["tier"] == "A"]
    tier_c = [r for r in rows if r["provenance"]["tier"] == "C"]

    if tier_a:
        lines.extend([
            "## 2. Tier A — Real-World Zero-Error & Integrity Gate",
            "",
            "| Case | Status | Compiler OK | Tests Passed | Silent Corruptions | Rollback OK | Passthrough | Wall (ms) |",
            "|---|---|---|---:|---:|---|---:|---:|",
        ])
        for r in tier_a:
            c = r["correctness"]
            lines.append(
                f"| `{r['provenance']['case_id']}` | **{r['status']}** | {c['compiler_ok']} | "
                f"{c['tests_passed']}/{c['tests_total']} | {c['silent_corruptions']} | "
                f"{c['rollback_ok']} | {c['passthrough_count']} | {r['timing']['oracle_ms']:.1f} |"
            )
        lines.append("")

    if tier_c:
        lines.extend([
            "## 3. Tier C — Live Real-World 5-Arm Gemini Comparison (`gemini-4-hydrogen-medium`)",
            "",
            "Quota formula: `Q(S) = 1.0 * uncached_in + 0.1 * cache_read + 4.0 * output` (medians across passing repeats).",
            "",
        ])

        by_case: dict[str, dict[str, list[dict]]] = defaultdict(lambda: defaultdict(list))
        for r in tier_c:
            by_case[r["provenance"]["case_id"]][r["provenance"]["arm"]].append(r)

        # Aggregate summary across all Tier C cases (sum of per-case medians where passing)
        lines.extend([
            "### Aggregate Summary Across All Tier C Cases",
            "",
            "| Arm | Pass | Sum Med Turns | Sum Med Quota `Q(S)` | ΔQ vs Native | ΔQ vs RTK | ΔTurns vs Native | Sum Med Output | Sum Med Think | AICE Err (Splice) | Retries (AICE) | Sum Med Wall (s) | Violations |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ])
        agg_q: dict[str, float] = {}
        agg_t: dict[str, float] = {}
        agg_out: dict[str, float] = {}
        agg_think: dict[str, float] = {}
        agg_wall: dict[str, float] = {}
        agg_pass: dict[str, tuple[int, int]] = {}
        agg_viol: dict[str, int] = {}
        agg_aice_err: dict[str, int] = {}
        agg_splice_fail: dict[str, int] = {}
        agg_retries: dict[str, int] = {}
        agg_aice_retries: dict[str, int] = {}
        for arm in TIER_C_ARMS:
            p_cnt, tot_cnt, v_cnt = 0, 0, 0
            ae_cnt, sf_cnt, rt_cnt, art_cnt = 0, 0, 0, 0
            q_sum, t_sum, o_sum, th_sum, w_sum = 0.0, 0.0, 0.0, 0.0, 0.0
            for case_id in sorted(by_case):
                runs = by_case[case_id].get(arm, [])
                tot_cnt += len(runs)
                v_cnt += sum(x["turns_and_tools"]["isolation_violations"] for x in runs)
                ae_cnt += sum(x["turns_and_tools"].get("aice_tool_failed", 0) for x in runs)
                sf_cnt += sum(x["turns_and_tools"].get("aice_splice_failed", 0) for x in runs)
                rt_cnt += sum(x["turns_and_tools"].get("retry_turns", 0) for x in runs)
                art_cnt += sum(x["turns_and_tools"].get("aice_retry_turns", 0) for x in runs)
                passing = [x for x in runs if x["status"] == "PASS"]
                p_cnt += len(passing)
                if passing:
                    q_sum += _med([x["provider_usage"]["billable_quota_Q"] for x in passing])
                    t_sum += _med([x["turns_and_tools"]["llm_turns"] for x in passing])
                    o_sum += _med([x["provider_usage"]["output_tokens"] for x in passing])
                    th_sum += _med([x["provider_usage"].get("thinking_tokens", 0) for x in passing])
                    w_sum += _med([x["timing"]["wall_ms"] for x in passing]) / 1000.0
            agg_pass[arm] = (p_cnt, tot_cnt)
            agg_viol[arm] = v_cnt
            agg_aice_err[arm] = ae_cnt
            agg_splice_fail[arm] = sf_cnt
            agg_retries[arm] = rt_cnt
            agg_aice_retries[arm] = art_cnt
            agg_q[arm], agg_t[arm], agg_out[arm], agg_think[arm], agg_wall[arm] = (
                q_sum, t_sum, o_sum, th_sum, w_sum
            )

        nat_agg_q = agg_q.get("gemini_native", 0.0)
        rtk_agg_q = agg_q.get("gemini_rtk", 0.0)
        nat_agg_t = agg_t.get("gemini_native", 0.0)
        for arm in TIER_C_ARMS:
            p_cnt, tot_cnt = agg_pass[arm]
            if tot_cnt == 0:
                continue
            dq_nat = "baseline" if arm == "gemini_native" else _pct_reduction(nat_agg_q, agg_q[arm])
            dq_rtk = "baseline" if arm == "gemini_rtk" else _pct_reduction(rtk_agg_q, agg_q[arm])
            dt_nat = "0.0" if arm == "gemini_native" else _turn_delta(nat_agg_t, agg_t[arm])
            lines.append(
                f"| `{arm}` | {p_cnt}/{tot_cnt} | {agg_t[arm]:.1f} | **{agg_q[arm]:,.1f}** | "
                f"{dq_nat} | {dq_rtk} | {dt_nat} | {agg_out[arm]:,.0f} | {agg_think[arm]:,.0f} | "
                f"{agg_aice_err[arm]} ({agg_splice_fail[arm]}) | {agg_retries[arm]} ({agg_aice_retries[arm]}) | "
                f"{agg_wall[arm]:.1f} | {agg_viol[arm]} |"
            )
        lines.append("")

        for case_id in sorted(by_case):
            arm_map = by_case[case_id]
            lines.extend([
                f"### Case `{case_id}`",
                "",
                "| Arm | Pass | Turns (med) | Tools (Fail) | AICE Err (Splice) | Uncached In | Cache Read | Output | Think | Total Tok | Quota `Q(S)` | ΔQ vs Native | ΔQ vs RTK | ΔTurns | Wall (s) |",
                "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
            ])

            med_q: dict[str, float] = {}
            med_t: dict[str, float] = {}
            for arm in TIER_C_ARMS:
                runs = arm_map.get(arm, [])
                passing = [x for x in runs if x["status"] == "PASS"]
                if passing:
                    med_q[arm] = _med([x["provider_usage"]["billable_quota_Q"] for x in passing])
                    med_t[arm] = _med([x["turns_and_tools"]["llm_turns"] for x in passing])

            nat_q = med_q.get("gemini_native", 0.0)
            rtk_q = med_q.get("gemini_rtk", 0.0)
            nat_t = med_t.get("gemini_native", 0.0)

            for arm in TIER_C_ARMS:
                runs = arm_map.get(arm, [])
                if not runs:
                    continue
                passing = [x for x in runs if x["status"] == "PASS"]
                pass_str = f"{len(passing)}/{len(runs)}"
                if not passing:
                    lines.append(
                        f"| `{arm}` | **{pass_str}** | — | — | — | — | — | — | — | — | — | — | — | — | — |"
                    )
                    continue
                t_med = med_t[arm]
                tc_med = _med([x["turns_and_tools"]["tool_calls_total"] for x in passing])
                tf_sum = sum(x["turns_and_tools"]["tool_calls_failed"] for x in passing)
                ae_sum = sum(x["turns_and_tools"].get("aice_tool_failed", 0) for x in passing)
                sf_sum = sum(x["turns_and_tools"].get("aice_splice_failed", 0) for x in passing)
                u_in = _med([x["provider_usage"]["uncached_input_tokens"] for x in passing])
                c_rd = _med([x["provider_usage"]["cache_read_tokens"] for x in passing])
                out_t = _med([x["provider_usage"]["output_tokens"] for x in passing])
                th_t = _med([x["provider_usage"].get("thinking_tokens", 0) for x in passing])
                tot_t = _med([x["provider_usage"].get("total_tokens", 0) for x in passing])
                q_val = med_q[arm]
                wall_s = _med([x["timing"]["wall_ms"] for x in passing]) / 1000.0
                dq_nat = "baseline" if arm == "gemini_native" else _pct_reduction(nat_q, q_val)
                dq_rtk = "baseline" if arm == "gemini_rtk" else _pct_reduction(rtk_q, q_val)
                dt_nat = "0.0" if arm == "gemini_native" else _turn_delta(nat_t, t_med)
                lines.append(
                    f"| `{arm}` | {pass_str} | {t_med:.1f} | {tc_med:.1f} ({tf_sum}) | "
                    f"{ae_sum} ({sf_sum}) | {u_in:,.0f} | {c_rd:,.0f} | {out_t:,.0f} | "
                    f"{th_t:,.0f} | {tot_t:,.0f} | **{q_val:,.1f}** | "
                    f"{dq_nat} | {dq_rtk} | {dt_nat} | {wall_s:.1f} |"
                )
            lines.append("")

        # Per-arm error, retry & surface summary table
        lines.extend([
            "## 4. Per-Arm Error, Retry & Telemetry Summary (All Tier C Runs)",
            "",
            "| Arm | Runs | Tool Calls | Total Fail | Shell Fail | Native Fail | AICE Fail | Splice Calls | Splice Fail | Read Fail | Retry Turns | AICE Retry Turns | Schema Reads | RTK Calls |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ])
        for arm in TIER_C_ARMS:
            arm_runs = [r for r in tier_c if r["provenance"]["arm"] == arm]
            if not arm_runs:
                continue
            lines.append(
                f"| `{arm}` | {len(arm_runs)} | "
                f"{sum(r['turns_and_tools']['tool_calls_total'] for r in arm_runs)} | "
                f"{sum(r['turns_and_tools']['tool_calls_failed'] for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('shell_cmd_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('native_tool_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_tool_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_splice_calls', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_splice_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_read_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('retry_turns', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_retry_turns', 0) for r in arm_runs)} | "
                f"{sum(r['surface_usage'].get('mcp_schema_reads', 0) for r in arm_runs)} | "
                f"{sum(r['surface_usage'].get('rtk_shell_calls', 0) for r in arm_runs)} |"
            )
        lines.append("")

        # Dedicated MCP vs CLI usage tracking table (especially for gemini_aice_both!)
        lines.extend([
            "## 5. AICE Surface Split Audit (MCP vs CLI Usage & Isolation)",
            "",
            "| Case | Arm | Repeat | Status | AICE MCP Calls | MCP Breakdown | AICE CLI Calls | CLI Breakdown | MCP / CLI Share | AICE Err (Splice) | Retries (AICE) | Think Tok | Schema Reads | RTK Calls | Native File | Violations |",
            "|---|---|---:|---|---:|---|---:|---|---|---:|---:|---:|---:|---:|---:|---:|",
        ])
        for r in tier_c:
            su = r["surface_usage"]
            tt = r["turns_and_tools"]
            pu = r["provider_usage"]
            mcp_bd = ", ".join(f"{k}:{v}" for k, v in su["aice_mcp_by_tool"].items()) or "—"
            cli_bd = ", ".join(f"{k}:{v}" for k, v in su["aice_cli_by_subcommand"].items()) or "—"
            share = (
                f"{su['aice_mcp_share_pct']:.1f}% / {su['aice_cli_share_pct']:.1f}%"
                if (su["aice_mcp_calls"] + su["aice_cli_calls"]) > 0
                else "—"
            )
            lines.append(
                f"| `{r['provenance']['case_id']}` | `{r['provenance']['arm']}` | "
                f"{r['provenance']['repeat_idx']} | {r['status']} | "
                f"{su['aice_mcp_calls']} | {mcp_bd} | {su['aice_cli_calls']} | {cli_bd} | "
                f"{share} | {tt.get('aice_tool_failed', 0)} ({tt.get('aice_splice_failed', 0)}) | "
                f"{tt.get('retry_turns', 0)} ({tt.get('aice_retry_turns', 0)}) | "
                f"{pu.get('thinking_tokens', 0):,} | "
                f"{su.get('mcp_schema_reads', 0)} | {su['rtk_shell_calls']} | {su['native_file_calls']} | "
                f"{tt['isolation_violations']} |"
            )
        lines.append("")

    report_text = "\n".join(lines) + "\n"
    out_md.write_text(report_text, encoding="utf-8")
    return report_text
