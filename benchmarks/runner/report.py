"""Deterministic Markdown report generator strictly from immutable raw_runs.jsonl."""
from __future__ import annotations

import json
import math
from collections import defaultdict
from pathlib import Path

from config import TIER_C_ARMS
from stats import (
    evaluate_seven_claims,
    fmt_p,
    fmt_pct,
    format_metadata_overhead_disclosure,
    iqr,
    med,
    paired_comparison,
    pct_reduction,
    summarize_arm_standalone,
)


def _turn_delta(baseline: float, candidate: float) -> str:
    return f"{candidate - baseline:+.1f}"


def _fmt_cost_per_pass(val: float) -> str:
    return "∞ (0 pass)" if math.isinf(val) else f"{val:,.1f}"


def _fmt_opt_pct(val: float | None) -> str:
    return "n/a" if val is None else f"{val:.1f}%"


def generate_report(raw_jsonl: Path, provenance: dict, out_md: Path) -> str:
    rows: list[dict] = []
    if raw_jsonl.is_file():
        for ln in raw_jsonl.read_text(encoding="utf-8").splitlines():
            if ln.strip():
                rows.append(json.loads(ln))

    commits = sorted({str(r["provenance"].get("git_commit", "")) for r in rows if r.get("provenance")})
    bins = sorted({str(r["provenance"].get("aice_binary_sha256", "")) for r in rows if r.get("provenance")})
    any_dirty = any(bool(r["provenance"].get("git_dirty", False)) for r in rows if r.get("provenance"))
    model_name = str(provenance.get("model") or (rows[0]["provenance"].get("model", "unknown") if rows else "unknown"))

    lines: list[str] = [
        "# AICE Honest Benchmark Report",
        "",
        "> Auto-generated strictly from immutable `raw_runs.jsonl`. Signed deltas are never clamped; aggregate comparisons pair strictly on common-passing cases (`K_common / K_total`) while `Cost/Pass` penalizes all failed/timed-out runs.",
        "",
        "## 1. Provenance",
        "",
        f"- **Model**: `{model_name}`",
        f"- **AICE Git Commit**: `{provenance.get('git_commit', 'unknown')}` (dirty=`{provenance.get('git_dirty')}`; rows_commits=`{len(commits)}`, any_row_dirty=`{any_dirty}`)",
        f"- **AICE Version / Binary SHA-256**: `{provenance.get('aice_version', '')}` / `{provenance.get('aice_binary_sha256', '')[:16]}...` (unique_binaries=`{len(bins)}`)",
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
        present_arms = [a for a in TIER_C_ARMS if any(r["provenance"]["arm"] == a for r in tier_c)]
        for r in tier_c:
            a = r["provenance"]["arm"]
            if a not in present_arms:
                present_arms.append(a)

        lines.extend([
            f"## 3. Tier C — Live Real-World Multi-Arm Comparison (`{model_name}`)",
            "",
            "Quota formula: `Q(S) = 1.0 * uncached_in + 0.1 * cache_read + 4.0 * output`.",
            "",
        ])

        by_case: dict[str, dict[str, list[dict]]] = defaultdict(lambda: defaultdict(list))
        for r in tier_c:
            by_case[r["provenance"]["case_id"]][r["provenance"]["arm"]].append(r)

        has_native = "gemini_native" in present_arms
        has_coached = "gemini_native_coached" in present_arms
        has_rtk = "gemini_rtk" in present_arms
        has_rtk_hook = "gemini_rtk_hook" in present_arms

        # 3.0 Automated 7-Claim Honesty Scorecard (Turn-First)
        if has_native:
            aice_arms = [a for a in ("gemini_aice_cli", "gemini_aice_mcp", "gemini_aice_both") if a in present_arms]
            if aice_arms:
                lines.extend([
                    "### 3.0 Automated 7-Claim Honesty Scorecard (Turn-First, vs `gemini_native`)",
                    "",
                    "> **Tier-1 (Primary):** Turn Reduction (`ΔTurns`, `0` extra-turn cases) + Reliability (`Pass Rate`, `1st-try verify`, `0` AICE errors). **Tier-2 (Secondary):** Billable Quota (`Q(S)`, `Cost/Pass`) + Provenance, with explicit disclosure of any case where richer metadata increased single-call tokens without reducing turns.",
                    "",
                    "| Arm | Claim | Verdict | Observed Evidence |",
                    "|---|---|---|---|",
                ])
                disclosures: list[str] = []
                for a in aice_arms:
                    for claim, verdict, evidence in evaluate_seven_claims(tier_c, by_case, a, "gemini_native"):
                        lines.append(f"| `{a}` | {claim} | **{verdict}** | {evidence} |")
                    p_arm = paired_comparison(by_case, "gemini_native", a)
                    no_gain = p_arm["metadata_overhead_no_turn_gain_cases"]
                    if no_gain:
                        disclosures.append(
                            f"- `{a}` single-call metadata overhead without turn reduction: "
                            f"{format_metadata_overhead_disclosure(no_gain)}"
                        )
                lines.append("")
                if disclosures:
                    lines.append("**Honest Single-Call Metadata Overhead Disclosures (No Turn Reduction):**")
                    lines.extend(disclosures)
                    lines.append("")

        # 3.1 Strictly Paired Aggregate Summary (Fixes 0/N-case drop distortion!)
        lines.extend([
            "### 3.1 Paired Aggregate Summary Across Tier C Cases",
            "",
            "> Every `ΔMed Q` and `ΔTurns` vs a baseline is computed strictly over the **common-passing cases (`Paired K`)** where BOTH arms passed `>= 1` repeat; `Cost/Pass` divides total quota across **all** runs (including failures/timeouts) by passing runs.",
            "",
        ])
        hdr = [
            "Arm", "Pass", "Paired K", "Sum Med `Q(S)`", "ΔMed Q vs Nat (p)",
        ]
        if has_coached:
            hdr.append("ΔMed Q vs Coach (p)")
        if has_rtk:
            hdr.append("ΔMed Q vs RTK")
        if has_rtk_hook:
            hdr.append("ΔMed Q vs RTK-Hook (p)")
        hdr.extend([
            "ΔMean Q vs Nat", "`[SumMin..SumMax]`", "Cost/Pass",
            "Sum Med Turns (ΔT, p)", "AICE Err (Spl/Host)", "Retries (AICE)", "Wall (s)", "Viol",
        ])
        lines.append("| " + " | ".join(hdr) + " |")
        lines.append("|" + "|".join(["---"] + ["---:"] * (len(hdr) - 1)) + "|")

        for arm in present_arms:
            sa = summarize_arm_standalone(by_case, arm)
            ref_arm = "gemini_native" if has_native else present_arms[0]
            p_nat = paired_comparison(by_case, ref_arm, arm)
            p_self = paired_comparison(by_case, arm, arm)
            q_disp = p_nat["cand_sum_med_q"] if has_native else p_self["cand_sum_med_q"]
            q_min = p_nat["cand_sum_min_q"] if has_native else p_self["cand_sum_min_q"]
            q_max = p_nat["cand_sum_max_q"] if has_native else p_self["cand_sum_max_q"]
            t_disp = p_nat["cand_sum_med_turns"] if has_native else p_self["cand_sum_med_turns"]
            w_disp = p_nat["cand_sum_med_wall_s"] if has_native else p_self["cand_sum_med_wall_s"]

            dq_nat_str = (
                "baseline"
                if arm == "gemini_native"
                else f"{fmt_pct(p_nat['delta_med_q_pct'])} (p={fmt_p(p_nat['p_q_med'])})"
            )
            dt_nat_str = (
                f"{t_disp:.1f} (base)"
                if arm == "gemini_native"
                else f"{t_disp:.1f} ({p_nat['delta_med_turns']:+.1f}, p={fmt_p(p_nat['p_turns_med'])})"
            )

            row_cells = [
                f"`{arm}`",
                f"{sa['runs_passed']}/{sa['runs_total']}",
                f"{p_nat['k_common']}/{p_nat['k_total']}",
                f"**{q_disp:,.1f}**",
                dq_nat_str,
            ]
            if has_coached:
                if arm == "gemini_native_coached":
                    row_cells.append("baseline")
                else:
                    pc = paired_comparison(by_case, "gemini_native_coached", arm)
                    row_cells.append(f"{fmt_pct(pc['delta_med_q_pct'])} (p={fmt_p(pc['p_q_med'])})")
            if has_rtk:
                if arm == "gemini_rtk":
                    row_cells.append("baseline")
                else:
                    pr = paired_comparison(by_case, "gemini_rtk", arm)
                    row_cells.append(fmt_pct(pr["delta_med_q_pct"]))
            if has_rtk_hook:
                if arm == "gemini_rtk_hook":
                    row_cells.append("baseline")
                else:
                    ph = paired_comparison(by_case, "gemini_rtk_hook", arm)
                    row_cells.append(f"{fmt_pct(ph['delta_med_q_pct'])} (p={fmt_p(ph['p_q_med'])})")

            row_cells.extend([
                "baseline" if arm == "gemini_native" else fmt_pct(p_nat["delta_mean_q_pct"]),
                f"`[{q_min:,.0f}..{q_max:,.0f}]`",
                _fmt_cost_per_pass(sa["cost_per_pass"]),
                dt_nat_str,
                f"{sa['aice_errors']} ({sa['splice_errors']}/{sa['host_errors']})",
                f"{sa['retries']} ({sa['aice_retries']})",
                f"{w_disp:.1f}",
                str(sa["violations"]),
            ])
            lines.append("| " + " | ".join(row_cells) + " |")
        lines.append("")

        # 3.2 Code Quality & Reliability Comparison
        lines.extend([
            "### 3.2 Code Quality & Reliability Comparison",
            "",
            "| Arm | Pass Rate | Hidden Tests | Lint Clean % | Lint Warns | 1st-Try Verify % | Med Diff Churn (LOC) | SyntaxFirewall Blocks | Silent Corruptions |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
        ])
        for arm in present_arms:
            sa = summarize_arm_standalone(by_case, arm)
            hid_str = f"{sa['hidden_passed']}/{sa['hidden_total']}" if sa["hidden_total"] > 0 else "n/a"
            lw_str = "n/a" if sa["lint_warnings_total"] is None else str(sa["lint_warnings_total"])
            ch_str = "n/a" if sa["med_diff_churn"] is None else f"{sa['med_diff_churn']:.0f}"
            lines.append(
                f"| `{arm}` | {sa['runs_passed']}/{sa['runs_total']} ({sa['pass_rate']*100:.1f}%) | "
                f"{hid_str} | {_fmt_opt_pct(sa['lint_clean_pct'])} | {lw_str} | "
                f"{_fmt_opt_pct(sa['first_try_pct'])} | {ch_str} | "
                f"{sa['syntax_firewall_blocks']} | {sa['silent_corruptions']} |"
            )
        lines.append("")

        # 3.3 Per-case tables
        for case_id in sorted(by_case):
            arm_map = by_case[case_id]
            lines.extend([
                f"### Case `{case_id}`",
                "",
                "| Arm | Pass | Turns (med) | Tools (Fail) | AICE Err (Spl/Host) | Uncached In | Cache Read | Output | Think | Quota `Q(S)` (IQR) | `[Min..Max]` | ΔQ vs Nat | ΔQ vs RTK | ΔTurns | Lint | 1st-Try | Wall (s) |",
                "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|",
            ])

            med_q: dict[str, float] = {}
            med_t: dict[str, float] = {}
            for arm in present_arms:
                passing = [x for x in arm_map.get(arm, []) if x["status"] == "PASS"]
                if passing:
                    med_q[arm] = med([x["provider_usage"]["billable_quota_Q"] for x in passing])
                    med_t[arm] = med([x["turns_and_tools"]["llm_turns"] for x in passing])

            nat_q = med_q.get("gemini_native", 0.0)
            rtk_q = med_q.get("gemini_rtk_hook", med_q.get("gemini_rtk", 0.0))
            nat_t = med_t.get("gemini_native", 0.0)

            for arm in present_arms:
                runs = arm_map.get(arm, [])
                if not runs:
                    continue
                passing = [x for x in runs if x["status"] == "PASS"]
                pass_str = f"{len(passing)}/{len(runs)}"
                if not passing:
                    lines.append(
                        f"| `{arm}` | **{pass_str}** | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — |"
                    )
                    continue
                qs = [x["provider_usage"]["billable_quota_Q"] for x in passing]
                t_med = med_t[arm]
                tc_med = med([x["turns_and_tools"]["tool_calls_total"] for x in passing])
                tf_sum = sum(x["turns_and_tools"]["tool_calls_failed"] for x in passing)
                ae_sum = sum(x["turns_and_tools"].get("aice_tool_failed", 0) for x in passing)
                sf_sum = sum(x["turns_and_tools"].get("aice_splice_failed", 0) for x in passing)
                he_sum = sum(x["turns_and_tools"].get("host_tool_call_errors", 0) for x in passing)
                u_in = med([x["provider_usage"]["uncached_input_tokens"] for x in passing])
                c_rd = med([x["provider_usage"]["cache_read_tokens"] for x in passing])
                out_t = med([x["provider_usage"]["output_tokens"] for x in passing])
                th_t = med([x["provider_usage"].get("thinking_tokens", 0) for x in passing])
                q_val = med_q[arm]
                q_iqr = iqr(qs)
                wall_s = med([x["timing"]["wall_ms"] for x in passing]) / 1000.0
                dq_nat = "baseline" if arm == "gemini_native" else fmt_pct(pct_reduction(nat_q, q_val))
                dq_rtk = "baseline" if arm in ("gemini_rtk_hook", "gemini_rtk") and rtk_q == q_val else fmt_pct(pct_reduction(rtk_q, q_val))
                dt_nat = "0.0" if arm == "gemini_native" else _turn_delta(nat_t, t_med)

                l_vals = [x.get("quality", {}).get("lint_ok") for x in passing if isinstance(x.get("quality"), dict) and x["quality"].get("lint_ok") is not None]
                l_str = f"{sum(1 for v in l_vals if v)}/{len(l_vals)}" if l_vals else "n/a"
                f_vals = [x.get("quality", {}).get("first_try_verify_ok") for x in passing if isinstance(x.get("quality"), dict) and x["quality"].get("first_try_verify_ok") is not None]
                f_str = f"{sum(1 for v in f_vals if v)}/{len(f_vals)}" if f_vals else "n/a"

                lines.append(
                    f"| `{arm}` | {pass_str} | {t_med:.1f} | {tc_med:.1f} ({tf_sum}) | "
                    f"{ae_sum} ({sf_sum}/{he_sum}) | {u_in:,.0f} | {c_rd:,.0f} | {out_t:,.0f} | {th_t:,.0f} | "
                    f"**{q_val:,.1f}** ({q_iqr:,.0f}) | `[{min(qs):,.0f}..{max(qs):,.0f}]` | "
                    f"{dq_nat} | {dq_rtk} | {dt_nat} | {l_str} | {f_str} | {wall_s:.1f} |"
                )
            lines.append("")

        # 4. Per-arm error, retry & telemetry summary
        lines.extend([
            "## 4. Per-Arm Error, Retry & Telemetry Summary (All Tier C Runs)",
            "",
            "| Arm | Runs | Tool Calls | Total Fail | Shell Fail | Native Fail | AICE Fail | Host Tool Err | Splice Calls | Splice Fail | Read Fail | Retry Turns | AICE Retry Turns | Schema Reads | RTK Calls |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ])
        for arm in present_arms:
            arm_runs = [r for r in tier_c if r["provenance"]["arm"] == arm]
            lines.append(
                f"| `{arm}` | {len(arm_runs)} | "
                f"{sum(r['turns_and_tools']['tool_calls_total'] for r in arm_runs)} | "
                f"{sum(r['turns_and_tools']['tool_calls_failed'] for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('shell_cmd_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('native_tool_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_tool_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('host_tool_call_errors', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_splice_calls', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_splice_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_read_failed', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('retry_turns', 0) for r in arm_runs)} | "
                f"{sum(r['turns_and_tools'].get('aice_retry_turns', 0) for r in arm_runs)} | "
                f"{sum(r['surface_usage'].get('mcp_schema_reads', 0) for r in arm_runs)} | "
                f"{sum(r['surface_usage'].get('rtk_shell_calls', 0) for r in arm_runs)} |"
            )
        lines.append("")

        # 5. Surface split audit
        total_mcp_spills = sum(int(r["turns_and_tools"].get("aice_mcp_spills", 0) or 0) for r in tier_c)
        total_mcp_out_txt = sum(
            int(r["turns_and_tools"].get("aice_mcp_output_txt_spills", 0) or 0) for r in tier_c
        )
        lines.extend([
            "## 5. AICE Surface Split Audit (MCP vs CLI Usage & Isolation)",
            "",
        ])
        if total_mcp_spills > 0:
            lines.extend([
                "> [!WARNING]",
                f"> **AICE MCP Output Spill Alert:** `aice_mcp_spills={total_mcp_spills}` (`output.txt={total_mcp_out_txt}`) detected across Tier C runs. Inspect individual rows below.",
                "",
            ])
        lines.extend([
            "| Case | Arm | Repeat | Status | AICE MCP Calls | MCP Breakdown | AICE CLI Calls | CLI Breakdown | MCP / CLI Share | AICE Err (Spl/Host) | MCP Spills (`output.txt`) | Retries (AICE) | Think Tok | Schema Reads | RTK Calls | Native File | Violations |",
            "|---|---|---:|---|---:|---|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|",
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
            ms_n = int(tt.get("aice_mcp_spills", 0) or 0)
            ms_ot = int(tt.get("aice_mcp_output_txt_spills", 0) or 0)
            ms_str = f"**{ms_n}** ({ms_ot})" if ms_n > 0 else f"0 ({ms_ot})"
            lines.append(
                f"| `{r['provenance']['case_id']}` | `{r['provenance']['arm']}` | "
                f"{r['provenance']['repeat_idx']} | {r['status']} | "
                f"{su['aice_mcp_calls']} | {mcp_bd} | {su['aice_cli_calls']} | {cli_bd} | "
                f"{share} | {tt.get('aice_tool_failed', 0)} ({tt.get('aice_splice_failed', 0)}/{tt.get('host_tool_call_errors', 0)}) | "
                f"{ms_str} | {tt.get('retry_turns', 0)} ({tt.get('aice_retry_turns', 0)}) | "
                f"{pu.get('thinking_tokens', 0):,} | "
                f"{su.get('mcp_schema_reads', 0)} | {su['rtk_shell_calls']} | {su['native_file_calls']} | "
                f"{tt['isolation_violations']} |"
            )
        lines.append("")

        # 6. Routing & Fallback Telemetry Summary
        aice_routed_rows = [
            r for r in tier_c
            if r["provenance"]["arm"] in ("gemini_aice_cli", "gemini_aice_mcp", "gemini_aice_both")
            and isinstance(r.get("routingStats"), dict)
        ]
        if aice_routed_rows:
            lines.extend([
                "## 6. AICE Routing, Fallback & Post-Hoc Parity Summary",
                "",
                "| Arm | Runs | Direct Ops | Hook-Routed Ops | Hook-Blocked Ops | Fallback Ops | Direct % | Fallback % | Parity OK |",
                "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
            ])
            for arm in [a for a in ("gemini_aice_cli", "gemini_aice_mcp", "gemini_aice_both") if any(r["provenance"]["arm"] == a for r in aice_routed_rows)]:
                ar = [r for r in aice_routed_rows if r["provenance"]["arm"] == arm]
                d_ops = sum(int(r["routingStats"].get("directOps", 0)) for r in ar)
                hr_ops = sum(int(r["routingStats"].get("hookRoutedOps", 0)) for r in ar)
                hb_ops = sum(int(r["routingStats"].get("hookBlockedOps", 0)) for r in ar)
                fb_ops = sum(int(r["routingStats"].get("fallbackOps", 0)) for r in ar)
                tot = d_ops + hr_ops + hb_ops + fb_ops
                d_pct = (d_ops / tot * 100.0) if tot > 0 else 0.0
                fb_pct = (fb_ops / tot * 100.0) if tot > 0 else 0.0
                par_rows = [r.get("parity") for r in ar if isinstance(r.get("parity"), dict)]
                par_str = f"{sum(1 for p in par_rows if p.get('parity_ok'))}/{len(par_rows)}" if par_rows else "n/a"
                lines.append(
                    f"| `{arm}` | {len(ar)} | {d_ops} | {hr_ops} | {hb_ops} | {fb_ops} | {d_pct:.1f}% | {fb_pct:.1f}% | {par_str} |"
                )
            lines.append("")

    report_text = "\n".join(lines) + "\n"
    out_md.write_text(report_text, encoding="utf-8")
    return report_text
