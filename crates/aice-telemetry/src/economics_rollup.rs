use std::collections::{BTreeMap, HashMap};

use crate::economics::{
    HonestDistributionStats, ProjectSystemicEconomics, compute_single_project_economics,
};
use crate::economics_dist::compute_honest_distribution_refs;
use crate::economics_reconcile::{
    CommandHonestBucket, HEALTHY_SPLICE_ERR_PCT_MAX, PARALLEL_SLICE_GAP_MS, calc_pct,
    empty_cmd_bucket, finalize_cmd_bucket, mcp_schema_budget_cl100k,
};
use crate::error_log::TelemetryErrorEvent;
use crate::project_rollup::canonical_repo_root;
use crate::record::{CanonicalTelemetryCommand, TelemetryEvent};

pub(crate) const SESSION_GAP_MS: u64 = 1_800_000;
pub(crate) const CACHED_TURN_REPLAY_CL100K: usize = 850;
pub(crate) const MAX_PLAUSIBLE_READ_ERROR_WASTED: usize = 10_000;

/// Caps historical bogus read/context selector error `wasted_input_tokens` where old
/// `render_single.rs` billed the entire unread file on disk (`> 10_000` tok).
pub(crate) fn sanitize_error_wasted_tokens(operation: &str, raw: Option<usize>) -> usize {
    let Some(w) = raw else { return 0 };
    let op = operation.trim().to_ascii_lowercase();
    if matches!(op.as_str(), "read" | "context" | "outline") && w > MAX_PLAUSIBLE_READ_ERROR_WASTED {
        0
    } else {
        w
    }
}

pub(crate) fn count_turns_and_sessions(ts: &mut [u64]) -> (usize, usize) {
    if ts.is_empty() {
        return (0, 0);
    }
    ts.sort_unstable();
    let (mut turns, mut sessions) = (1usize, 1usize);
    for w in ts.windows(2) {
        let gap = w[1].saturating_sub(w[0]);
        if gap >= PARALLEL_SLICE_GAP_MS {
            turns += 1;
        }
        if gap >= SESSION_GAP_MS {
            sessions += 1;
        }
    }
    (turns, sessions)
}

pub(crate) fn compute_unified_verdict(
    is_empty: bool,
    failed_turns: usize,
    net_e2e: isize,
    cw_net: isize,
    healthy_splice: bool,
    dist: &HonestDistributionStats,
) -> &'static str {
    if is_empty && failed_turns == 0 {
        return "NEUTRAL";
    }
    let majority_losing = dist.total_calls > 0
        && (dist.losing_calls_pct >= 50.0 || dist.median_delta_cl100k < 0);
    if net_e2e > 0 && cw_net > 0 {
        if !healthy_splice {
            "NET-POSITIVE (HIGH SPLICE ERR)"
        } else if majority_losing {
            "OUTLIER-SKEWED (MAJORITY LOSING)"
        } else {
            "TOKEN-REDUCING"
        }
    } else if net_e2e == 0 && cw_net == 0 && failed_turns == 0 {
        "NEUTRAL"
    } else {
        "TOKEN-CONSUMING"
    }
}

pub(crate) fn compute_turn_verdict(
    is_empty: bool,
    failed_turns: usize,
    estimated_turns_saved: isize,
    healthy_splice: bool,
    single_call_overhead: usize,
) -> &'static str {
    if is_empty && failed_turns == 0 {
        "NEUTRAL"
    } else if estimated_turns_saved > 0 {
        if healthy_splice { "TURN-REDUCING" } else { "MIXED" }
    } else if estimated_turns_saved < 0 || failed_turns > 0 {
        "TURN-CONSUMING"
    } else if single_call_overhead > 0 {
        "TOKEN-OVERHEAD-NO-TURN-GAIN"
    } else {
        "NEUTRAL"
    }
}

pub(crate) fn compute_partitioned_economics(
    events: &[TelemetryEvent],
    errors: &[TelemetryErrorEvent],
) -> ProjectSystemicEconomics {
    let mut memo: HashMap<String, String> = HashMap::new();
    let mut by_proj: BTreeMap<String, (Vec<&TelemetryEvent>, Vec<&TelemetryErrorEvent>)> = BTreeMap::new();
    for ev in events {
        let key = if ev.project_root.is_empty() { "<unknown>".to_string() } else { canonical_repo_root(&ev.project_root, None, &mut memo) };
        by_proj.entry(key).or_default().0.push(ev);
    }
    for err in errors {
        let key = if err.project_root.is_empty() { "<unknown>".to_string() } else { canonical_repo_root(&err.project_root, None, &mut memo) };
        by_proj.entry(key).or_default().1.push(err);
    }
    let all_ev_refs: Vec<&TelemetryEvent> = events.iter().collect();
    if by_proj.len() <= 1 {
        let all_err_refs: Vec<&TelemetryErrorEvent> = errors.iter().collect();
        return compute_single_project_economics(&all_ev_refs, &all_err_refs);
    }
    let parts: Vec<ProjectSystemicEconomics> = by_proj
        .values()
        .map(|(pevs, perrs)| compute_single_project_economics(pevs, perrs))
        .collect();
    let refs: Vec<&ProjectSystemicEconomics> = parts.iter().collect();
    rollup_project_economics(&refs, &all_ev_refs)
}

/// Rolls up per-project `ProjectSystemicEconomics` into an exact additive global total so
/// `SUM(projects.*) == GLOBAL.*` holds to the exact token (`0` diff).
pub(crate) fn rollup_project_economics(
    parts: &[&ProjectSystemicEconomics],
    all_events: &[&TelemetryEvent],
) -> ProjectSystemicEconomics {
    let mut buckets: BTreeMap<CanonicalTelemetryCommand, CommandHonestBucket> =
        CanonicalTelemetryCommand::ALL
            .into_iter()
            .map(|c| (c, empty_cmd_bucket(c)))
            .collect();

    let (mut wrapper_tax, mut parallel_calls, mut seq_pag_turns, mut failed_turns) = (0, 0, 0, 0);
    let (mut est_turns, mut mcp_turns, mut est_sessions, mut mcp_sessions) = (0, 0, 0, 0);
    let (mut gross_rule, mut rule_tax, mut mcp_tax) = (0, 0, 0);
    let (mut pag_tax, mut pag_cw, mut wasted_retry, mut pen_4x, mut retry_tax, mut retry_cw) =
        (0, 0, 0, 0, 0, 0);
    let (mut measured_tax, mut modeled_tax, mut total_tax, mut total_cw_tax) = (0, 0, 0, 0);
    let (mut net_e2e, mut cw_net, mut real_saved, mut write_wire, mut cw_write) =
        (0isize, 0isize, 0isize, 0isize, 0isize);
    let (mut real_nat, mut real_aice, mut single_reads, mut single_losses, mut trunc_calls) =
        (0, 0, 0, 0, 0);
    let (mut elim_turns, mut partial_turns, mut inline_turns, mut single_ov) = (0, 0, 0, 0);
    let mut est_turns_saved = 0isize;

    for e in parts {
        for b in &e.by_command {
            if let Some(dst) = buckets.get_mut(&b.command) {
                dst.calls += b.calls;
                dst.win_calls += b.win_calls;
                dst.loss_calls += b.loss_calls;
                dst.error_calls += b.error_calls;
                dst.realistic_native_cl100k += b.realistic_native_cl100k;
                dst.aice_cl100k += b.aice_cl100k;
                dst.raw_native_ref_cl100k += b.raw_native_ref_cl100k;
            }
        }
        wrapper_tax += e.wrapper_tax_cl100k;
        parallel_calls += e.parallel_slice_calls;
        seq_pag_turns += e.sequential_pagination_turns;
        failed_turns += e.failed_retry_turns;
        est_turns += e.estimated_turns;
        mcp_turns += e.mcp_estimated_turns;
        est_sessions += e.estimated_sessions;
        mcp_sessions += e.mcp_estimated_sessions;
        gross_rule += e.gross_rule_replay_cl100k;
        rule_tax += e.rule_replay_tax_cl100k;
        mcp_tax += e.mcp_schema_tax_cl100k;
        pag_tax += e.pagination_replay_tax_cl100k;
        pag_cw += e.pagination_cost_weighted_tax_cl100k;
        wasted_retry += e.wasted_retry_output_tokens_cl100k;
        pen_4x += e.failed_retry_output_penalty_4x_cl100k;
        retry_tax += e.retry_replay_tax_cl100k;
        retry_cw += e.retry_cost_weighted_tax_cl100k;
        measured_tax += e.measured_systemic_tax_cl100k;
        modeled_tax += e.modeled_replay_tax_cl100k;
        total_tax += e.total_systemic_tax_cl100k;
        total_cw_tax += e.total_cost_weighted_tax_cl100k;
        net_e2e += e.net_end_to_end_saved_cl100k;
        cw_net += e.cost_weighted_net_delta_cl100k;
        real_nat += e.realistic_native_cl100k;
        real_aice += e.realistic_aice_cl100k;
        real_saved += e.realistic_saved_cl100k;
        write_wire += e.write_wire_saved_cl100k;
        cw_write += e.cost_weighted_write_delta_cl100k;
        single_reads += e.single_file_read_calls;
        single_losses += e.single_file_read_loss_calls;
        elim_turns += e.eliminated_followup_read_turns;
        partial_turns += e.partial_commit_turns_saved;
        inline_turns += e.inline_context_turns_saved;
        est_turns_saved += e.estimated_turns_saved;
        single_ov += e.single_call_token_overhead_cl100k;
        trunc_calls += e.truncated_calls;
    }

    let by_command: Vec<CommandHonestBucket> = CanonicalTelemetryCommand::ALL
        .into_iter()
        .map(|c| finalize_cmd_bucket(buckets.remove(&c).unwrap_or_else(|| empty_cmd_bucket(c))))
        .collect();
    let splice_b = by_command
        .iter()
        .find(|c| c.command == CanonicalTelemetryCommand::SpliceWrite);
    let splice_err_pct = splice_b.map(|b| b.err_pct).unwrap_or(0.0);
    let healthy_splice =
        splice_b.map(|b| b.calls).unwrap_or(0) == 0 || splice_err_pct <= HEALTHY_SPLICE_ERR_PCT_MAX;
    let honest_distribution = compute_honest_distribution_refs(all_events);
    let end_to_end_verdict = compute_unified_verdict(
        all_events.is_empty(),
        failed_turns,
        net_e2e,
        cw_net,
        healthy_splice,
        &honest_distribution,
    );
    let turn_efficiency_verdict = compute_turn_verdict(
        all_events.is_empty(),
        failed_turns,
        est_turns_saved,
        healthy_splice,
        single_ov,
    );

    ProjectSystemicEconomics {
        by_command,
        wrapper_tax_cl100k: wrapper_tax,
        parallel_slice_calls: parallel_calls,
        sequential_pagination_turns: seq_pag_turns,
        failed_retry_turns: failed_turns,
        estimated_turns: est_turns,
        mcp_estimated_turns: mcp_turns,
        estimated_sessions: est_sessions,
        mcp_estimated_sessions: mcp_sessions,
        gross_rule_replay_cl100k: gross_rule,
        rule_replay_tax_cl100k: rule_tax,
        mcp_schema_budget_cl100k: mcp_schema_budget_cl100k(),
        mcp_schema_tax_cl100k: mcp_tax,
        pagination_replay_tax_cl100k: pag_tax,
        pagination_cost_weighted_tax_cl100k: pag_cw,
        wasted_retry_output_tokens_cl100k: wasted_retry,
        failed_retry_output_penalty_4x_cl100k: pen_4x,
        retry_replay_tax_cl100k: retry_tax,
        retry_cost_weighted_tax_cl100k: retry_cw,
        measured_systemic_tax_cl100k: measured_tax,
        modeled_replay_tax_cl100k: modeled_tax,
        total_systemic_tax_cl100k: total_tax,
        total_cost_weighted_tax_cl100k: total_cw_tax,
        net_end_to_end_saved_cl100k: net_e2e,
        cost_weighted_net_delta_cl100k: cw_net,
        splice_error_rate_pct: splice_err_pct,
        single_file_read_calls: single_reads,
        single_file_read_loss_calls: single_losses,
        single_file_read_loss_pct: calc_pct(single_losses as isize, single_reads),
        end_to_end_verdict,
        realistic_native_cl100k: real_nat,
        realistic_aice_cl100k: real_aice,
        realistic_saved_cl100k: real_saved,
        write_wire_saved_cl100k: write_wire,
        cost_weighted_write_delta_cl100k: cw_write,
        eliminated_followup_read_turns: elim_turns,
        partial_commit_turns_saved: partial_turns,
        inline_context_turns_saved: inline_turns,
        estimated_turns_saved: est_turns_saved,
        single_call_token_overhead_cl100k: single_ov,
        truncated_calls: trunc_calls,
        turn_efficiency_verdict,
        honest_distribution,
    }
}
