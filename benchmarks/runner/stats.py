"""Pure-Python statistical analysis, strictly paired aggregation, and 7-Claim Scorecard."""
from __future__ import annotations

import itertools
import math
import random
import statistics
from typing import Any


def med(vals: list[float | int]) -> float:
    return float(statistics.median(vals)) if vals else 0.0


def mean(vals: list[float | int]) -> float:
    return float(statistics.fmean(vals)) if vals else 0.0


def iqr(vals: list[float | int]) -> float:
    if len(vals) < 2:
        return 0.0
    s = sorted(float(v) for v in vals)
    n = len(s)
    mid = n // 2
    lower = s[:mid]
    upper = s[mid:] if n % 2 == 0 else s[mid + 1:]
    if not lower or not upper:
        return 0.0
    return float(statistics.median(upper) - statistics.median(lower))


def pct_reduction(baseline: float, candidate: float) -> float | None:
    """Positive = candidate saved cost vs baseline; negative = candidate cost more."""
    if baseline <= 0.0:
        return None
    return ((baseline - candidate) / baseline) * 100.0


def fmt_pct(val: float | None) -> str:
    return "n/a" if val is None else f"{val:+.1f}%"


def fmt_p(p: float | None) -> str:
    return "n/a" if p is None else f"{p:.4f}"


def fmt_cost_per_pass(val: float) -> str:
    return "∞" if math.isinf(val) else f"{val:,.1f}"


def _single_call_tokens(run: dict) -> float:
    pu = run.get("provider_usage") or {}
    tt = run.get("turns_and_tools") or {}
    raw_tok = pu.get("uncached_input_tokens")
    if raw_tok is None:
        raw_tok = pu.get("total_tokens")
    if raw_tok is None:
        raw_tok = pu.get("billable_quota_Q")
    tok = float(raw_tok) if raw_tok is not None else 0.0
    calls = int(tt.get("tool_calls_total") or tt.get("llm_turns") or 1)
    return tok / max(1, calls)


def format_metadata_overhead_disclosure(cases: list[dict[str, Any]]) -> str:
    if not cases:
        return "overhead_without_turn_gain=0"
    details = ", ".join(
        f"{c['case_id']}: +{c['delta_in_per_call']:.0f}t/call, ΔT={c['delta_turns']:+.1f}, ΔQ={fmt_pct(c['delta_q_pct'])}"
        for c in cases
    )
    return f"overhead_without_turn_gain={len(cases)} [{details}]"


def paired_permutation_p(
    deltas: list[float],
    seed: int = 42,
    max_exact: int = 16,
    mc_draws: int = 10_000,
) -> float | None:
    """Two-sided paired sign-flip permutation p-value on per-case signed deltas."""
    k = len(deltas)
    if k == 0:
        return None
    obs = abs(sum(deltas))
    if obs == 0.0:
        return 1.0
    if k <= max_exact:
        ge = 0
        total = 1 << k
        for signs in itertools.product((-1.0, 1.0), repeat=k):
            s = abs(sum(sg * d for sg, d in zip(signs, deltas)))
            if s + 1e-12 >= obs:
                ge += 1
        return ge / total
    rng = random.Random(seed)
    ge = 0
    for _ in range(mc_draws):
        s = abs(sum((d if rng.getrandbits(1) else -d) for d in deltas))
        if s + 1e-12 >= obs:
            ge += 1
    return (ge + 1) / (mc_draws + 1)


def summarize_arm_standalone(
    by_case: dict[str, dict[str, list[dict]]],
    arm: str,
) -> dict[str, Any]:
    """Compute standalone pass rate, cost/passing task, errors, and quality summary."""
    all_runs: list[dict] = []
    passing_runs: list[dict] = []
    cases_with_pass = 0
    total_cases = len(by_case)
    for cid in sorted(by_case):
        runs = by_case[cid].get(arm, [])
        all_runs.extend(runs)
        p_runs = [r for r in runs if r["status"] == "PASS"]
        passing_runs.extend(p_runs)
        if p_runs:
            cases_with_pass += 1

    total_q_all = sum(r["provider_usage"]["billable_quota_Q"] for r in all_runs)
    cost_per_pass = (total_q_all / len(passing_runs)) if passing_runs else math.inf

    lint_vals = [
        r.get("quality", {}).get("lint_ok")
        for r in all_runs
        if isinstance(r.get("quality"), dict) and r["quality"].get("lint_ok") is not None
    ]
    lint_warns = [
        int(r["quality"]["lint_warnings"])
        for r in all_runs
        if isinstance(r.get("quality"), dict) and r["quality"].get("lint_warnings") is not None
    ]
    first_try = [
        r["quality"]["first_try_verify_ok"]
        for r in all_runs
        if isinstance(r.get("quality"), dict) and r["quality"].get("first_try_verify_ok") is not None
    ]
    hidden_p = sum(int((r.get("quality") or {}).get("hidden_tests_passed", 0)) for r in all_runs)
    hidden_t = sum(int((r.get("quality") or {}).get("hidden_tests_total", 0)) for r in all_runs)
    churns = [
        int(r["quality"]["diff_churn_loc"])
        for r in passing_runs
        if isinstance(r.get("quality"), dict) and r["quality"].get("diff_churn_loc") is not None
    ]
    fw_blocks = sum(int((r.get("quality") or {}).get("syntax_firewall_blocks", 0)) for r in all_runs)

    return {
        "arm": arm,
        "runs_total": len(all_runs),
        "runs_passed": len(passing_runs),
        "pass_rate": (len(passing_runs) / len(all_runs)) if all_runs else 0.0,
        "cases_with_pass": cases_with_pass,
        "cases_total": total_cases,
        "cost_per_pass": cost_per_pass,
        "aice_errors": sum(r["turns_and_tools"].get("aice_tool_failed", 0) for r in all_runs),
        "host_errors": sum(r["turns_and_tools"].get("host_tool_call_errors", 0) for r in all_runs),
        "splice_errors": sum(r["turns_and_tools"].get("aice_splice_failed", 0) for r in all_runs),
        "retries": sum(r["turns_and_tools"].get("retry_turns", 0) for r in all_runs),
        "aice_retries": sum(r["turns_and_tools"].get("aice_retry_turns", 0) for r in all_runs),
        "violations": sum(r["turns_and_tools"].get("isolation_violations", 0) for r in all_runs),
        "silent_corruptions": sum(r["correctness"].get("silent_corruptions", 0) for r in all_runs),
        "lint_checked": len(lint_vals),
        "lint_clean_pct": (sum(1 for x in lint_vals if x) / len(lint_vals) * 100.0) if lint_vals else None,
        "lint_warnings_total": sum(lint_warns) if lint_warns else (0 if lint_vals else None),
        "first_try_checked": len(first_try),
        "first_try_pct": (sum(1 for x in first_try if x) / len(first_try) * 100.0) if first_try else None,
        "hidden_passed": hidden_p,
        "hidden_total": hidden_t,
        "med_diff_churn": med(churns) if churns else None,
        "syntax_firewall_blocks": fw_blocks,
    }


def paired_comparison(
    by_case: dict[str, dict[str, list[dict]]],
    baseline_arm: str,
    cand_arm: str,
) -> dict[str, Any]:
    """Strictly paired common-passing-case comparison (eliminates 0/N-case drop distortion)."""
    common_cases: list[str] = []
    q_deltas_med: list[float] = []
    q_deltas_mean: list[float] = []
    t_deltas_med: list[float] = []

    base_q_med = 0.0
    cand_q_med = 0.0
    base_q_mean = 0.0
    cand_q_mean = 0.0
    base_q_min = 0.0
    cand_q_min = 0.0
    cand_q_max = 0.0
    base_t_med = 0.0
    cand_t_med = 0.0
    cand_out_med = 0.0
    cand_think_med = 0.0
    cand_wall_med = 0.0

    wins_q = 0
    cases_saved_turns = 0
    cases_equal_turns = 0
    cases_extra_turns = 0
    worst_turn_delta = 0.0
    metadata_overhead_no_turn_gain_cases: list[dict[str, Any]] = []
    metadata_overhead_with_turn_gain_cases: list[dict[str, Any]] = []

    for cid in sorted(by_case):
        b_pass = [r for r in by_case[cid].get(baseline_arm, []) if r["status"] == "PASS"]
        c_pass = [r for r in by_case[cid].get(cand_arm, []) if r["status"] == "PASS"]
        if not b_pass or not c_pass:
            continue
        common_cases.append(cid)
        bq = [r["provider_usage"]["billable_quota_Q"] for r in b_pass]
        cq = [r["provider_usage"]["billable_quota_Q"] for r in c_pass]
        bt = [r["turns_and_tools"]["llm_turns"] for r in b_pass]
        ct = [r["turns_and_tools"]["llm_turns"] for r in c_pass]

        b_qm, c_qm = med(bq), med(cq)
        b_qn, c_qn = mean(bq), mean(cq)
        b_tm, c_tm = med(bt), med(ct)
        b_in_call = med([_single_call_tokens(r) for r in b_pass])
        c_in_call = med([_single_call_tokens(r) for r in c_pass])

        base_q_med += b_qm
        cand_q_med += c_qm
        base_q_mean += b_qn
        cand_q_mean += c_qn
        base_q_min += min(bq)
        cand_q_min += min(cq)
        cand_q_max += max(cq)
        base_t_med += b_tm
        cand_t_med += c_tm
        cand_out_med += med([r["provider_usage"]["output_tokens"] for r in c_pass])
        cand_think_med += med([r["provider_usage"].get("thinking_tokens", 0) for r in c_pass])
        cand_wall_med += med([r["timing"]["wall_ms"] for r in c_pass]) / 1000.0

        dq = b_qm - c_qm  # positive = candidate cheaper
        q_deltas_med.append(dq)
        q_deltas_mean.append(b_qn - c_qn)
        if dq > 0:
            wins_q += 1

        dt = c_tm - b_tm  # positive = candidate used MORE turns
        t_deltas_med.append(dt)
        if dt < 0:
            cases_saved_turns += 1
        elif dt == 0:
            cases_equal_turns += 1
        else:
            cases_extra_turns += 1
        worst_turn_delta = max(worst_turn_delta, dt)

        delta_in_call = c_in_call - b_in_call
        if delta_in_call > 0.0:
            entry = {
                "case_id": cid,
                "delta_turns": dt,
                "delta_in_per_call": round(delta_in_call, 1),
                "base_in_per_call": round(b_in_call, 1),
                "cand_in_per_call": round(c_in_call, 1),
                "delta_q_pct": pct_reduction(b_qm, c_qm),
            }
            if dt >= 0.0:
                metadata_overhead_no_turn_gain_cases.append(entry)
            else:
                metadata_overhead_with_turn_gain_cases.append(entry)

    return {
        "baseline_arm": baseline_arm,
        "cand_arm": cand_arm,
        "k_common": len(common_cases),
        "k_total": len(by_case),
        "common_cases": common_cases,
        "base_sum_med_q": base_q_med,
        "cand_sum_med_q": cand_q_med,
        "cand_sum_min_q": cand_q_min,
        "cand_sum_max_q": cand_q_max,
        "worst_vs_base_min_pct": pct_reduction(base_q_min, cand_q_max),
        "delta_med_q_pct": pct_reduction(base_q_med, cand_q_med),
        "delta_mean_q_pct": pct_reduction(base_q_mean, cand_q_mean),
        "p_q_med": paired_permutation_p(q_deltas_med),
        "p_q_mean": paired_permutation_p(q_deltas_mean),
        "wins_q": wins_q,
        "base_sum_med_turns": base_t_med,
        "cand_sum_med_turns": cand_t_med,
        "delta_med_turns": cand_t_med - base_t_med,
        "p_turns_med": paired_permutation_p(t_deltas_med),
        "cases_saved_turns": cases_saved_turns,
        "cases_equal_turns": cases_equal_turns,
        "cases_extra_turns": cases_extra_turns,
        "worst_case_turn_delta": worst_turn_delta,
        "metadata_overhead_no_turn_gain_cases": metadata_overhead_no_turn_gain_cases,
        "metadata_overhead_with_turn_gain_cases": metadata_overhead_with_turn_gain_cases,
        "cand_sum_med_out": cand_out_med,
        "cand_sum_med_think": cand_think_med,
        "cand_sum_med_wall_s": cand_wall_med,
    }


def evaluate_seven_claims(
    rows: list[dict],
    by_case: dict[str, dict[str, list[dict]]],
    cand_arm: str,
    baseline_arm: str = "gemini_native",
) -> list[tuple[str, str, str]]:
    """Auto-evaluate the Turn-First 7-Claim Honesty Scorecard (Tier-1 Turns/Reliability, Tier-2 Q(S))."""
    cand_sa = summarize_arm_standalone(by_case, cand_arm)
    base_sa = summarize_arm_standalone(by_case, baseline_arm)
    pair = paired_comparison(by_case, baseline_arm, cand_arm)
    overhead_note = format_metadata_overhead_disclosure(
        pair["metadata_overhead_no_turn_gain_cases"]
    )
    lc_c = "n/a" if cand_sa["lint_clean_pct"] is None else f"{cand_sa['lint_clean_pct']:.0f}%"
    lc_b = "n/a" if base_sa["lint_clean_pct"] is None else f"{base_sa['lint_clean_pct']:.0f}%"
    ft_c = "n/a" if cand_sa["first_try_pct"] is None else f"{cand_sa['first_try_pct']:.0f}%"
    ft_b = "n/a" if base_sa["first_try_pct"] is None else f"{base_sa['first_try_pct']:.0f}%"
    cpp_c = fmt_cost_per_pass(cand_sa["cost_per_pass"])
    cpp_b = fmt_cost_per_pass(base_sa["cost_per_pass"])

    # 1. Works / doesn't fail (Tier-1 Reliability)
    if (
        cand_sa["runs_total"] > 0
        and cand_sa["silent_corruptions"] == 0
        and cand_sa["violations"] == 0
        and cand_sa["pass_rate"] >= base_sa["pass_rate"]
        and cand_sa["pass_rate"] >= 0.95
    ):
        c1_status = "PROVEN"
    elif cand_sa["silent_corruptions"] == 0 and cand_sa["violations"] == 0 and cand_sa["pass_rate"] >= base_sa["pass_rate"]:
        c1_status = "MIXED"
    else:
        c1_status = "NOT PROVEN"
    c1_ev = (
        f"[Tier-1 Reliability] pass={cand_sa['runs_passed']}/{cand_sa['runs_total']} ({cand_sa['pass_rate']*100:.1f}% vs "
        f"{base_sa['pass_rate']*100:.1f}%), 1st-try={ft_c} vs {ft_b}, "
        f"corruptions={cand_sa['silent_corruptions']}, viol={cand_sa['violations']}"
    )

    # 2. Does not create extra turns (Tier-1 Turn Reduction)
    if pair["k_common"] > 0 and pair["cases_extra_turns"] == 0 and pair["delta_med_turns"] <= 0:
        c2_status = "PROVEN"
    elif pair["k_common"] > 0 and pair["delta_med_turns"] <= 0:
        c2_status = "MIXED"
    else:
        c2_status = "NOT PROVEN"
    c2_ev = (
        f"[Tier-1 Turn Reduction] ΔTurns={pair['delta_med_turns']:+.1f}, cases_with_extra_turns="
        f"{pair['cases_extra_turns']}/{pair['k_common']}, worst_case={pair['worst_case_turn_delta']:+.1f}T"
    )

    # 3. Does not create AICE errors (Tier-1 Reliability)
    total_aice_err = cand_sa["aice_errors"] + cand_sa["host_errors"]
    if cand_sa["runs_total"] > 0 and total_aice_err == 0 and cand_sa["aice_retries"] == 0:
        c3_status = "PROVEN"
    elif cand_sa["runs_total"] > 0 and total_aice_err <= max(1, int(cand_sa["runs_total"] * 0.05)):
        c3_status = "MIXED"
    else:
        c3_status = "NOT PROVEN"
    c3_ev = (
        f"[Tier-1 Reliability] aice_err={cand_sa['aice_errors']} (splice={cand_sa['splice_errors']}, host={cand_sa['host_errors']}), "
        f"aice_retries={cand_sa['aice_retries']}"
    )

    # 4. Saves tokens / billable quota (Tier-2 Billable Quota)
    dq = pair["delta_med_q_pct"]
    pq = pair["p_q_med"]
    if dq is not None and dq > 0 and pq is not None and pq < 0.05 and pair["k_common"] == pair["k_total"]:
        c4_status = "PROVEN"
    elif dq is not None and dq > 0:
        c4_status = "MIXED"
    else:
        c4_status = "NOT PROVEN"
    c4_ev = (
        f"[Tier-2 Billable Quota] ΔMed Q={fmt_pct(dq)} (mean={fmt_pct(pair['delta_mean_q_pct'])}, p={fmt_p(pq)}, "
        f"wins={pair['wins_q']}/{pair['k_common']}, K={pair['k_common']}/{pair['k_total']}), "
        f"Cost/Pass={cpp_c} vs {cpp_b}; {overhead_note}"
    )

    # 5. Saves turns (Tier-1 Turn Reduction)
    dt = pair["delta_med_turns"]
    pt = pair["p_turns_med"]
    if pair["k_common"] > 0 and dt < 0 and pt is not None and pt < 0.05:
        c5_status = "PROVEN"
    elif pair["k_common"] > 0 and dt < 0:
        c5_status = "MIXED"
    else:
        c5_status = "NOT PROVEN"
    c5_ev = (
        f"[Tier-1 Turn Reduction] ΔMed Turns={dt:+.1f} ({pair['cand_sum_med_turns']:.1f} vs {pair['base_sum_med_turns']:.1f}, "
        f"saved={pair['cases_saved_turns']}/{pair['k_common']}, p={fmt_p(pt)}); {overhead_note}"
    )

    # 6. Helps AI write better code (Tier-1 Reliability)
    better_signals = 0
    worse_signals = 0
    if cand_sa["pass_rate"] > base_sa["pass_rate"] + 0.001:
        better_signals += 1
    elif cand_sa["pass_rate"] < base_sa["pass_rate"] - 0.001:
        worse_signals += 1
    if cand_sa["lint_clean_pct"] is not None and base_sa["lint_clean_pct"] is not None:
        if cand_sa["lint_clean_pct"] > base_sa["lint_clean_pct"] + 0.5:
            better_signals += 1
        elif cand_sa["lint_clean_pct"] < base_sa["lint_clean_pct"] - 0.5:
            worse_signals += 1
    if cand_sa["first_try_pct"] is not None and base_sa["first_try_pct"] is not None:
        if cand_sa["first_try_pct"] > base_sa["first_try_pct"] + 1.0:
            better_signals += 1
        elif cand_sa["first_try_pct"] < base_sa["first_try_pct"] - 1.0:
            worse_signals += 1
    if better_signals >= 2 and worse_signals == 0:
        c6_status = "PROVEN"
    elif better_signals >= 1 and worse_signals == 0:
        c6_status = "MIXED"
    elif better_signals == 0 and worse_signals == 0:
        c6_status = "MIXED (PARITY)"
    else:
        c6_status = "NOT PROVEN"
    c6_ev = (
        f"[Tier-1 Reliability] pass={cand_sa['pass_rate']*100:.1f}% vs {base_sa['pass_rate']*100:.1f}%, "
        f"lint={lc_c} vs {lc_b}, 1st-try={ft_c} vs {ft_b}, fw_blocks={cand_sa['syntax_firewall_blocks']}"
    )

    # 7. Single-commit clean reproducibility (Tier-2 Provenance)
    commits = {r["provenance"].get("git_commit") for r in rows}
    bins = {r["provenance"].get("aice_binary_sha256") for r in rows}
    dirty_any = any(bool(r["provenance"].get("git_dirty", True)) for r in rows)
    if rows and len(commits) == 1 and len(bins) == 1 and not dirty_any:
        c7_status = "PROVEN"
    else:
        c7_status = "NOT PROVEN"
    c7_ev = f"[Tier-2 Provenance] commits={len(commits)}, binaries={len(bins)}, any_dirty={dirty_any}"

    # Tier-1 (Turn Reduction + Reliability) first, followed by Tier-2 (Billable Quota + Provenance)
    return [
        ("5. Saves LLM Turns", c5_status, c5_ev),
        ("2. No Extra Turns", c2_status, c2_ev),
        ("1. Works / Zero Corruptions", c1_status, c1_ev),
        ("3. Zero AICE Errors", c3_status, c3_ev),
        ("6. Better Code Quality", c6_status, c6_ev),
        ("4. Saves Billable Quota", c4_status, c4_ev),
        ("7. Single-Commit Clean Proof", c7_status, c7_ev),
    ]


def build_scorecard_summary(
    rows: list[dict],
    by_case: dict[str, dict[str, list[dict]]],
    cand_arm: str,
    baseline_arm: str = "gemini_native",
) -> dict[str, Any]:
    """Structured Turn-First scorecard separating Tier-1 Turns/Reliability and Tier-2 Billable Quota."""
    cand_sa = summarize_arm_standalone(by_case, cand_arm)
    base_sa = summarize_arm_standalone(by_case, baseline_arm)
    pair = paired_comparison(by_case, baseline_arm, cand_arm)
    claims = evaluate_seven_claims(rows, by_case, cand_arm, baseline_arm)
    return {
        "cand_arm": cand_arm,
        "baseline_arm": baseline_arm,
        "tier1_turn_reduction": {
            "delta_med_turns": pair["delta_med_turns"],
            "p_turns_med": pair["p_turns_med"],
            "cases_saved_turns": pair["cases_saved_turns"],
            "cases_equal_turns": pair["cases_equal_turns"],
            "cases_extra_turns": pair["cases_extra_turns"],
            "worst_case_turn_delta": pair["worst_case_turn_delta"],
            "k_common": pair["k_common"],
        },
        "tier1_reliability": {
            "pass_rate": cand_sa["pass_rate"],
            "baseline_pass_rate": base_sa["pass_rate"],
            "first_try_pct": cand_sa["first_try_pct"],
            "baseline_first_try_pct": base_sa["first_try_pct"],
            "aice_errors": cand_sa["aice_errors"] + cand_sa["host_errors"],
            "silent_corruptions": cand_sa["silent_corruptions"],
        },
        "tier2_billable_quota": {
            "delta_med_q_pct": pair["delta_med_q_pct"],
            "delta_mean_q_pct": pair["delta_mean_q_pct"],
            "p_q_med": pair["p_q_med"],
            "cost_per_pass": cand_sa["cost_per_pass"],
            "baseline_cost_per_pass": base_sa["cost_per_pass"],
            "wins_q": pair["wins_q"],
            "k_common": pair["k_common"],
        },
        "metadata_overhead_no_turn_gain_cases": pair["metadata_overhead_no_turn_gain_cases"],
        "metadata_overhead_with_turn_gain_cases": pair["metadata_overhead_with_turn_gain_cases"],
        "claims": claims,
    }
