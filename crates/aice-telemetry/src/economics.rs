use std::collections::{BTreeMap, HashMap};

pub use crate::economics_dist::{HonestDistributionStats, compute_honest_distribution};
use crate::economics_dist::compute_honest_distribution_refs;
pub use crate::economics_reconcile::CommandHonestBucket;
pub(crate) use crate::economics_reconcile::{
    RepeatReadTracker, calc_pct, compute_rule_break_even_metrics,
};
use crate::economics_reconcile::{
    HEALTHY_SPLICE_ERR_PCT_MAX, PARALLEL_SLICE_GAP_MS, classify_error_command, empty_cmd_bucket,
    finalize_cmd_bucket, mcp_schema_budget_cl100k, reconcile_failures, rule_overhead_budget_cl100k,
};
use crate::economics_rollup::{
    CACHED_TURN_REPLAY_CL100K, compute_partitioned_economics, compute_unified_verdict,
    count_turns_and_sessions, sanitize_error_wasted_tokens,
};
use crate::economics_turns::compute_turn_economics;
use crate::error_log::TelemetryErrorEvent;
use crate::record::{CanonicalTelemetryCommand, TelemetryEvent};

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSystemicEconomics {
    pub by_command: Vec<CommandHonestBucket>,
    pub wrapper_tax_cl100k: usize,
    pub parallel_slice_calls: usize,
    pub sequential_pagination_turns: usize,
    pub failed_retry_turns: usize,
    pub estimated_turns: usize,
    pub mcp_estimated_turns: usize,
    pub estimated_sessions: usize,
    pub mcp_estimated_sessions: usize,
    pub gross_rule_replay_cl100k: usize,
    pub rule_replay_tax_cl100k: usize,
    pub mcp_schema_budget_cl100k: usize,
    pub mcp_schema_tax_cl100k: usize,
    pub pagination_replay_tax_cl100k: usize,
    pub pagination_cost_weighted_tax_cl100k: usize,
    pub wasted_retry_output_tokens_cl100k: usize,
    pub failed_retry_output_penalty_4x_cl100k: usize,
    pub retry_replay_tax_cl100k: usize,
    pub retry_cost_weighted_tax_cl100k: usize,
    pub measured_systemic_tax_cl100k: usize,
    pub modeled_replay_tax_cl100k: usize,
    pub total_systemic_tax_cl100k: usize,
    pub total_cost_weighted_tax_cl100k: usize,
    pub net_end_to_end_saved_cl100k: isize,
    pub cost_weighted_net_delta_cl100k: isize,
    pub splice_error_rate_pct: f64,
    pub single_file_read_calls: usize,
    pub single_file_read_loss_calls: usize,
    pub single_file_read_loss_pct: f64,
    pub end_to_end_verdict: &'static str,
    pub realistic_native_cl100k: usize,
    pub realistic_aice_cl100k: usize,
    pub realistic_saved_cl100k: isize,
    pub write_wire_saved_cl100k: isize,
    pub cost_weighted_write_delta_cl100k: isize,
    pub eliminated_followup_read_turns: usize,
    pub partial_commit_turns_saved: usize,
    pub inline_context_turns_saved: usize,
    pub estimated_turns_saved: isize,
    pub single_call_token_overhead_cl100k: usize,
    pub truncated_calls: usize,
    pub turn_efficiency_verdict: &'static str,
    pub honest_distribution: HonestDistributionStats,
}

pub fn compute_project_systemic_economics(
    events: &[TelemetryEvent],
    errors: &[TelemetryErrorEvent],
) -> ProjectSystemicEconomics {
    compute_partitioned_economics(events, errors)
}

pub(crate) fn compute_single_project_economics(
    events: &[&TelemetryEvent],
    errors: &[&TelemetryErrorEvent],
) -> ProjectSystemicEconomics {
    let mut sorted: Vec<&TelemetryEvent> = events.to_vec();
    sorted.sort_by_key(|e| e.timestamp_ms);
    let mut sorted_errs: Vec<&TelemetryErrorEvent> = errors.to_vec();
    sorted_errs.sort_by_key(|e| e.timestamp_ms);

    let (failures, unmatched) = reconcile_failures(&sorted, &sorted_errs);
    let mut buckets: BTreeMap<CanonicalTelemetryCommand, CommandHonestBucket> =
        CanonicalTelemetryCommand::ALL
            .into_iter()
            .map(|c| (c, empty_cmd_bucket(c)))
            .collect();

    let (mut wrapper_tax, mut parallel_calls, mut seq_pag_turns, mut trunc_calls) = (0usize, 0usize, 0usize, 0usize);
    let (mut real_nat_sum, mut real_aice_sum, mut real_saved_sum) = (0usize, 0usize, 0isize);
    let (mut read_non_err_saved, mut write_wire_saved, mut write_non_err_cw_delta) = (0isize, 0isize, 0isize);
    let (mut single_reads, mut single_losses) = (0usize, 0usize);
    let mut last_read_by_file: HashMap<&str, (u64, bool)> = HashMap::new();
    let mut last_read_ts: Option<u64> = None;
    let mut last_write_ts: Option<u64> = None;
    let mut prev_wrap: Option<(u64, &str, bool)> = None;
    let (mut mcp_ts, mut all_ts) = (Vec::new(), Vec::new());

    for ev in &sorted {
        all_ts.push(ev.timestamp_ms);
        let ev_write = !ev.is_cli_error() && ev.is_write;
        let same_batch = matches!(
            prev_wrap,
            Some((pts, psurf, true))
                if ev_write && psurf == ev.surface.as_str() && ev.timestamp_ms >= pts && ev.timestamp_ms - pts < 50
        );
        if !same_batch {
            wrapper_tax += if ev.surface == "mcp" { 45 } else { 70 };
        }
        prev_wrap = Some((ev.timestamp_ms, ev.surface.as_str(), ev_write));
        if ev.surface == "mcp" {
            mcp_ts.push(ev.timestamp_ms);
        }
        if ev.is_truncated() {
            trunc_calls += 1;
        }

        let rnat = ev.realistic_native();
        let raice = ev.realistic_aice();
        let rsav = ev.realistic_saved();
        real_nat_sum += rnat;
        real_aice_sum += raice;
        real_saved_sum += rsav;

        let cmd = ev.classify_command();
        if let Some(b) = buckets.get_mut(&cmd) {
            b.calls += 1;
            b.realistic_native_cl100k += rnat;
            b.aice_cl100k += raice;
            b.raw_native_ref_cl100k += ev.native_cl100k;
            if ev.is_cli_error() {
                b.error_calls += 1;
            } else if rsav > 0 {
                b.win_calls += 1;
            } else if rsav < 0 {
                b.loss_calls += 1;
            }
        }
        if !ev.is_cli_error() {
            if ev.is_write {
                write_wire_saved += ev.wire_write_delta();
                write_non_err_cw_delta += ev.cost_weighted_write_delta();
                last_write_ts = Some(ev.timestamp_ms);
            } else {
                read_non_err_saved += rsav;
                if !ev.file_path.starts_with('<') && ev.multi_files.len() <= 1 {
                    single_reads += 1;
                    if ev.aice_cl100k > rnat {
                        single_losses += 1;
                    }
                }
                if ev.operation != "outline" {
                    let targets: Vec<&str> = if ev.file_path == "<multi-context>" {
                        ev.multi_files.iter().map(String::as_str).collect()
                    } else {
                        vec![ev.file_path.as_str()]
                    };
                    let concrete: Vec<&str> = targets
                        .into_iter()
                        .filter(|f| !f.is_empty() && (!f.starts_with('<') || *f == "<stdin>"))
                        .collect();
                    if !concrete.is_empty() {
                        let is_auto_outline = !ev.is_search_mode
                            && rnat == ev.native_cl100k
                            && ev.native_cl100k >= 300
                            && ev.aice_cl100k.saturating_mul(100) <= ev.native_cl100k.saturating_mul(40);
                        let is_targeted_slice = !ev.is_search_mode && rnat < ev.native_cl100k;
                        let same_turn = last_read_ts.is_some_and(|prev| {
                            ev.timestamp_ms >= prev && ev.timestamp_ms - prev < PARALLEL_SLICE_GAP_MS
                        });
                        let (mut par, mut pag) = (false, false);
                        for f in concrete {
                            if let Some(&(prev_ts, prev_outline)) = last_read_by_file.get(f)
                                && ev.timestamp_ms >= prev_ts
                            {
                                let d = ev.timestamp_ms - prev_ts;
                                if d < PARALLEL_SLICE_GAP_MS || same_turn {
                                    par = true;
                                } else if d <= 180_000
                                    && last_write_ts.is_none_or(|w| w < prev_ts)
                                    && !(prev_outline && is_targeted_slice)
                                {
                                    pag = true;
                                }
                            }
                            last_read_by_file.insert(f, (ev.timestamp_ms, is_auto_outline));
                        }
                        if same_turn && is_targeted_slice { par = true; }
                        if par { parallel_calls += 1; } else if pag { seq_pag_turns += 1; }
                        last_read_ts = Some(ev.timestamp_ms);
                    }
                }
            }
        }
    }

    for u in &unmatched {
        all_ts.push(u.timestamp_ms);
        wrapper_tax += if u.surface == "mcp" { 45 } else { 70 };
        if u.surface == "mcp" {
            mcp_ts.push(u.timestamp_ms);
        }
        let wi = sanitize_error_wasted_tokens(&u.operation, u.wasted_input_tokens);
        if let Some(b) = buckets.get_mut(&classify_error_command(u)) {
            b.calls += 1;
            b.error_calls += 1;
            if wi > 0 {
                b.aice_cl100k += wi;
                real_aice_sum += wi;
                real_saved_sum -= wi as isize;
            }
        }
    }

    let by_command: Vec<CommandHonestBucket> = CanonicalTelemetryCommand::ALL
        .into_iter()
        .map(|c| finalize_cmd_bucket(buckets.remove(&c).unwrap_or_else(|| empty_cmd_bucket(c))))
        .collect();
    let (est_turns, est_sessions) = count_turns_and_sessions(&mut all_ts);
    let (mcp_turns, mcp_sessions) = count_turns_and_sessions(&mut mcp_ts);
    let failed_turns = failures.len();
    // 1x actual measured error wasted input (zero fabricated 2x or magic fallback constants!)
    let wasted_retry_out: usize = failures
        .iter()
        .map(|f| match f.wasted_input {
            Some(w) if w > 0 => w,
            _ => f.aice_tokens,
        })
        .sum();
    let penalty_4x = wasted_retry_out.saturating_mul(4);
    let rule_budget = rule_overhead_budget_cl100k();
    let gross_rule = rule_budget.saturating_mul(est_turns);
    let rule_cached_turns = est_turns.saturating_sub(est_sessions);
    let rule_tax = rule_budget.saturating_mul(est_sessions)
        + ((rule_budget as f64 * rule_cached_turns as f64 * 0.1).round() as usize);
    let mcp_budget = mcp_schema_budget_cl100k();
    let mcp_cached_turns = mcp_turns.saturating_sub(mcp_sessions);
    let mcp_tax = mcp_budget.saturating_mul(mcp_sessions)
        + ((mcp_budget as f64 * mcp_cached_turns as f64 * 0.1).round() as usize);
    // Conservative 0.1x cached context replay rate (850 tok/turn) clearly separated from measured costs!
    let pag_tax = seq_pag_turns.saturating_mul(CACHED_TURN_REPLAY_CL100K);
    let pag_cw = pag_tax;
    let retry_replay_only = failed_turns.saturating_mul(CACHED_TURN_REPLAY_CL100K);
    let retry_tax = retry_replay_only.saturating_add(wasted_retry_out);
    let retry_cw = retry_replay_only.saturating_add(penalty_4x);
    let measured_tax = wrapper_tax + rule_tax + mcp_tax + wasted_retry_out;
    let modeled_tax = pag_tax + retry_replay_only;
    let total_tax = measured_tax + modeled_tax;
    let total_cw_tax = wrapper_tax + rule_tax + mcp_tax + pag_cw + retry_cw;
    let net_e2e = real_saved_sum - total_tax as isize;
    let cw_net = (read_non_err_saved + write_non_err_cw_delta) - total_cw_tax as isize;
    let splice_b = by_command.iter().find(|c| c.command == CanonicalTelemetryCommand::SpliceWrite);
    let splice_err_pct = splice_b.map(|b| b.err_pct).unwrap_or(0.0);
    let healthy_splice =
        splice_b.map(|b| b.calls).unwrap_or(0) == 0 || splice_err_pct <= HEALTHY_SPLICE_ERR_PCT_MAX;
    let honest_distribution = compute_honest_distribution_refs(events);
    let verdict = compute_unified_verdict(
        sorted.is_empty(), failed_turns, net_e2e, cw_net, healthy_splice, &honest_distribution,
    );
    let turn_econ = compute_turn_economics(&sorted, &failures, seq_pag_turns, healthy_splice);

    ProjectSystemicEconomics {
        by_command, wrapper_tax_cl100k: wrapper_tax, parallel_slice_calls: parallel_calls,
        sequential_pagination_turns: seq_pag_turns, failed_retry_turns: failed_turns,
        estimated_turns: est_turns, mcp_estimated_turns: mcp_turns,
        estimated_sessions: est_sessions, mcp_estimated_sessions: mcp_sessions,
        gross_rule_replay_cl100k: gross_rule, rule_replay_tax_cl100k: rule_tax,
        mcp_schema_budget_cl100k: mcp_budget, mcp_schema_tax_cl100k: mcp_tax,
        pagination_replay_tax_cl100k: pag_tax, pagination_cost_weighted_tax_cl100k: pag_cw,
        wasted_retry_output_tokens_cl100k: wasted_retry_out, failed_retry_output_penalty_4x_cl100k: penalty_4x,
        retry_replay_tax_cl100k: retry_tax, retry_cost_weighted_tax_cl100k: retry_cw,
        measured_systemic_tax_cl100k: measured_tax, modeled_replay_tax_cl100k: modeled_tax,
        total_systemic_tax_cl100k: total_tax, total_cost_weighted_tax_cl100k: total_cw_tax,
        net_end_to_end_saved_cl100k: net_e2e, cost_weighted_net_delta_cl100k: cw_net,
        splice_error_rate_pct: splice_err_pct, single_file_read_calls: single_reads,
        single_file_read_loss_calls: single_losses, single_file_read_loss_pct: calc_pct(single_losses as isize, single_reads),
        end_to_end_verdict: verdict, realistic_native_cl100k: real_nat_sum,
        realistic_aice_cl100k: real_aice_sum, realistic_saved_cl100k: real_saved_sum,
        write_wire_saved_cl100k: write_wire_saved, cost_weighted_write_delta_cl100k: write_non_err_cw_delta,
        eliminated_followup_read_turns: turn_econ.eliminated_followup_read_turns,
        partial_commit_turns_saved: turn_econ.partial_commit_turns_saved,
        inline_context_turns_saved: turn_econ.inline_context_turns_saved,
        estimated_turns_saved: turn_econ.estimated_turns_saved,
        single_call_token_overhead_cl100k: turn_econ.single_call_token_overhead_cl100k,
        truncated_calls: trunc_calls, turn_efficiency_verdict: turn_econ.turn_efficiency_verdict,
        honest_distribution,
    }
}
