use std::collections::BTreeMap;
use std::fmt::Write as _;

use aice_governance::escape_json_str;

use crate::economics::{CommandHonestBucket, ProjectSystemicEconomics, calc_pct};
use crate::gain_report::{
    FullGainReport, LanguageBucket, OperationBucket, ProjectDetailReport, ProjectGainSummary,
};
use crate::ledger::{CompactionResult, ResetResult};
use crate::problems_types::{ProblemCounts, ProblemSummary};
use crate::routing::RoutingStats;

pub fn gain_report_to_json(report: &FullGainReport) -> String {
    gain_report_to_json_with_problems(report, &report.problem_counts, &report.top_problems)
}

pub(crate) fn gain_report_to_json_with_problems(
    report: &FullGainReport,
    problem_counts: &ProblemCounts,
    top_problems: &[ProblemSummary],
) -> String {
    let mut out = String::from("{\n  \"telemetryPath\": ");
    escape_json_str(&report.telemetry_path.display().to_string(), &mut out);
    let _ = writeln!(out, ",\n  \"unique\": {},", report.unique);
    let _ = writeln!(out, "  \"totalOperations\": {},\n  \"readOperations\": {},\n  \"writeOperations\": {},", report.total_operations, report.read_operations, report.write_operations);
    let _ = writeln!(out, "  \"overheadOperations\": {},\n  \"overheadCalls\": {},\n  \"repeatReadCalls\": {},", report.overhead_operations, report.overhead_operations, report.repeat_read_calls);
    let _ = writeln!(out, "  \"nativeChars\": {},\n  \"aiceChars\": {},\n  \"savedChars\": {},\n  \"charSavingsPct\": {},", report.native_chars, report.aice_chars, report.saved_chars, fmt_num(report.char_savings_pct));
    let _ = writeln!(out, "  \"nativeCl100k\": {},\n  \"aiceCl100k\": {},\n  \"savedCl100k\": {},\n  \"cl100kSavingsPct\": {},", report.native_cl100k, report.aice_cl100k, report.saved_cl100k, fmt_num(report.cl100k_savings_pct));
    let _ = writeln!(out, "  \"nativeO200k\": {},\n  \"aiceO200k\": {},\n  \"savedO200k\": {},\n  \"o200kSavingsPct\": {},", report.native_o200k, report.aice_o200k, report.saved_o200k, fmt_num(report.o200k_savings_pct));
    let _ = writeln!(out, "  \"ruleBudgetCl100k\": {},\n  \"netAfterRuleBudgetCl100k\": {},\n  \"ruleBreakEvenMultiple\": {},\n  \"ruleBreakEvenReached\": {},", report.rule_budget_cl100k, report.net_after_rule_budget_cl100k, fmt_num(report.rule_break_even_multiple), report.rule_break_even_reached);
    let _ = writeln!(out, "  \"totalRealisticNativeCl100k\": {},\n  \"totalRealisticAiceCl100k\": {},\n  \"totalRealisticSavedCl100k\": {},\n  \"realisticSavedCl100kPct\": {},", report.total_realistic_native_cl100k, report.economics.realistic_aice_cl100k, report.total_realistic_saved_cl100k, fmt_num(report.realistic_saved_cl100k_pct));
    let _ = writeln!(out, "  \"totalPreservedTriviaTokens\": {},", report.total_preserved_trivia_tokens);
    write_econ_fields(&report.economics, "  ", &mut out);
    out.push_str(",\n  \"honestDistribution\": ");
    crate::economics_dist::write_honest_distribution(&report.economics.honest_distribution, "  ", &mut out);
    out.push_str(",\n  \"routingStats\": ");
    write_routing_stats(&report.routing_stats, "  ", &mut out);
    out.push_str(",\n  \"byCommand\": ");
    write_by_command(&report.economics.by_command, "  ", &mut out);
    out.push_str(",\n  \"byOperation\": ");
    write_by_operation(&report.by_operation, "  ", &mut out);
    out.push_str(",\n  \"byLanguage\": ");
    write_by_language(&report.by_language, "  ", &mut out);
    out.push_str(",\n  \"projects\": ");
    write_projects(&report.projects, "  ", &mut out);
    out.push_str(",\n  \"problemCounts\": ");
    crate::problems_json::write_problem_counts(problem_counts, &mut out);
    out.push_str(",\n  \"topProblems\": [");
    for (i, p) in top_problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        crate::problems_json::write_problem_summary(p, &mut out);
    }
    out.push_str("]\n}\n");
    out
}

pub fn project_detail_to_json(telemetry_path: &std::path::Path, unique: bool, detail: &ProjectDetailReport) -> String {
    let mut out = String::from("{\n  \"unique\": ");
    let _ = writeln!(out, "{unique},");
    out.push_str("  \"telemetryPath\": ");
    escape_json_str(&telemetry_path.display().to_string(), &mut out);
    out.push_str(",\n  \"routingStats\": ");
    write_routing_stats(&detail.summary.routing_stats, "  ", &mut out);
    out.push_str(",\n  \"project\": {\n    \"projectRoot\": ");
    escape_json_str(&detail.project_root, &mut out);
    out.push_str(",\n    \"projectName\": ");
    escape_json_str(&detail.project_name, &mut out);
    let _ = writeln!(out, ",\n    \"configStatus\": {{\n      \"enabled\": {}\n    }},", detail.enabled);
    out.push_str("    \"summary\": ");
    write_project_summary(&detail.summary, "    ", &mut out);
    out.push_str(",\n    \"byCommand\": ");
    write_by_command(&detail.summary.economics.by_command, "    ", &mut out);
    out.push_str(",\n    \"byOperation\": ");
    write_by_operation(&detail.by_operation, "    ", &mut out);
    out.push_str(",\n    \"problemCounts\": ");
    crate::problems_json::write_problem_counts(&detail.problem_counts, &mut out);
    out.push_str(",\n    \"topProblems\": [");
    for (i, p) in detail.top_problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        crate::problems_json::write_problem_summary(p, &mut out);
    }
    out.push_str("]\n  }\n}\n");
    out
}

pub fn compact_result_to_json(res: &CompactionResult) -> String {
    let mut out = String::from("{\n  \"telemetryPath\": ");
    escape_json_str(&res.telemetry_path.display().to_string(), &mut out);
    let _ = write!(
        out,
        ",\n  \"totalLines\": {},\n  \"keptRows\": {},\n  \"droppedEphemeral\": {},\n  \"droppedInvalid\": {}\n}}\n",
        res.total_lines, res.kept_rows, res.dropped_ephemeral, res.dropped_invalid
    );
    out
}

pub fn reset_result_to_json(res: &ResetResult) -> String {
    let mut out = String::from("{\n  \"telemetryPath\": ");
    escape_json_str(&res.telemetry_path.display().to_string(), &mut out);
    out.push_str(",\n  \"errorsPath\": ");
    escape_json_str(&res.errors_path.display().to_string(), &mut out);
    out.push_str(",\n  \"routingPath\": ");
    escape_json_str(&res.routing_path.display().to_string(), &mut out);
    let _ = write!(
        out,
        ",\n  \"removedGains\": {},\n  \"removedErrors\": {},\n  \"removedRouting\": {}\n}}\n",
        res.removed_gains, res.removed_errors, res.removed_routing
    );
    out
}

fn fmt_num(v: f64) -> String {
    if !v.is_finite() { "0".to_string() } else if v.fract() == 0.0 && v.abs() <= (i64::MAX as f64) { format!("{}", v as i64) } else { format!("{v}") }
}

fn write_u_map(map: &BTreeMap<String, usize>, out: &mut String) {
    out.push('{');
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 { out.push_str(", "); }
        escape_json_str(k, out);
        let _ = write!(out, ": {v}");
    }
    out.push('}');
}

pub(crate) fn write_routing_stats(r: &RoutingStats, indent: &str, out: &mut String) {
    let sub = format!("{indent}  ");
    out.push_str("{\n");
    let _ = writeln!(out, "{sub}\"directOps\": {},\n{sub}\"hookRoutedOps\": {},\n{sub}\"hookBlockedOps\": {},", r.direct_ops, r.hook_routed_ops, r.hook_blocked_ops);
    let _ = writeln!(out, "{sub}\"fallbackOps\": {},\n{sub}\"actionableFallbackOps\": {},\n{sub}\"expectedBypassOps\": {},\n{sub}\"totalFallbackOps\": {},", r.fallback_ops, r.fallback_ops, r.expected_bypass_ops, r.total_fallback_ops);
    let _ = writeln!(out, "{sub}\"directPct\": {},\n{sub}\"nonVoluntaryPct\": {},\n{sub}\"fallbackPct\": {},\n{sub}\"actionableFallbackPct\": {},", fmt_num(r.direct_pct), fmt_num(r.non_voluntary_pct), fmt_num(r.fallback_pct), fmt_num(r.fallback_pct));
    match r.routing_window_start_ms {
        Some(ts) => { let _ = writeln!(out, "{sub}\"routingWindowStartMs\": {ts},"); }
        None => { let _ = writeln!(out, "{sub}\"routingWindowStartMs\": null,"); }
    }
    let _ = write!(out, "{sub}\"fallbackReasons\": ");
    write_u_map(&r.fallback_reasons, out);
    let _ = write!(out, ",\n{sub}\"actionableFallbackReasons\": ");
    write_u_map(&r.actionable_fallback_reasons, out);
    let _ = write!(out, ",\n{sub}\"expectedBypassReasons\": ");
    write_u_map(&r.expected_bypass_reasons, out);
    let _ = write!(out, "\n{indent}}}");
}

fn write_econ_fields(e: &ProjectSystemicEconomics, indent: &str, out: &mut String) {
    let _ = writeln!(out, "{indent}\"wrapperTaxCl100k\": {},\n{indent}\"parallelSliceCalls\": {},\n{indent}\"sequentialPaginationTurns\": {},\n{indent}\"failedRetryTurns\": {},", e.wrapper_tax_cl100k, e.parallel_slice_calls, e.sequential_pagination_turns, e.failed_retry_turns);
    let _ = writeln!(out, "{indent}\"estimatedTurns\": {},\n{indent}\"mcpEstimatedTurns\": {},\n{indent}\"estimatedSessions\": {},\n{indent}\"mcpEstimatedSessions\": {},", e.estimated_turns, e.mcp_estimated_turns, e.estimated_sessions, e.mcp_estimated_sessions);
    let _ = writeln!(out, "{indent}\"grossRuleReplayCl100k\": {},\n{indent}\"ruleReplayTaxCl100k\": {},\n{indent}\"mcpSchemaBudgetCl100k\": {},\n{indent}\"mcpSchemaTaxCl100k\": {},", e.gross_rule_replay_cl100k, e.rule_replay_tax_cl100k, e.mcp_schema_budget_cl100k, e.mcp_schema_tax_cl100k);
    let _ = writeln!(out, "{indent}\"paginationReplayTaxCl100k\": {},\n{indent}\"paginationCostWeightedTaxCl100k\": {},\n{indent}\"wastedRetryOutputTokensCl100k\": {},\n{indent}\"failedRetryOutputPenalty4xCl100k\": {},", e.pagination_replay_tax_cl100k, e.pagination_cost_weighted_tax_cl100k, e.wasted_retry_output_tokens_cl100k, e.failed_retry_output_penalty_4x_cl100k);
    let _ = writeln!(out, "{indent}\"retryReplayTaxCl100k\": {},\n{indent}\"retryCostWeightedTaxCl100k\": {},\n{indent}\"measuredSystemicTaxCl100k\": {},\n{indent}\"modeledReplayTaxCl100k\": {},", e.retry_replay_tax_cl100k, e.retry_cost_weighted_tax_cl100k, e.measured_systemic_tax_cl100k, e.modeled_replay_tax_cl100k);
    let _ = writeln!(out, "{indent}\"totalSystemicTaxCl100k\": {},\n{indent}\"totalCostWeightedTaxCl100k\": {},\n{indent}\"netEndToEndSavedCl100k\": {},\n{indent}\"costWeightedNetDeltaCl100k\": {},", e.total_systemic_tax_cl100k, e.total_cost_weighted_tax_cl100k, e.net_end_to_end_saved_cl100k, e.cost_weighted_net_delta_cl100k);
    let _ = writeln!(out, "{indent}\"writeWireSavedCl100k\": {},\n{indent}\"costWeightedWriteDeltaCl100k\": {},\n{indent}\"spliceErrorRatePct\": {},", e.write_wire_saved_cl100k, e.cost_weighted_write_delta_cl100k, fmt_num(e.splice_error_rate_pct));
    let _ = writeln!(out, "{indent}\"singleFileReadCalls\": {},\n{indent}\"singleFileReadLossCalls\": {},\n{indent}\"singleFileReadLossPct\": {},\n{indent}\"truncatedCalls\": {},", e.single_file_read_calls, e.single_file_read_loss_calls, fmt_num(e.single_file_read_loss_pct), e.truncated_calls);
    let _ = write!(out, "{indent}\"endToEndVerdict\": ");
    escape_json_str(e.end_to_end_verdict, out);
    let _ = writeln!(out, ",\n{indent}\"eliminatedFollowupReadTurns\": {},\n{indent}\"partialCommitTurnsSaved\": {},\n{indent}\"inlineContextTurnsSaved\": {},", e.eliminated_followup_read_turns, e.partial_commit_turns_saved, e.inline_context_turns_saved);
    let _ = writeln!(out, "{indent}\"estimatedTurnsSaved\": {},\n{indent}\"singleCallTokenOverheadCl100k\": {},", e.estimated_turns_saved, e.single_call_token_overhead_cl100k);
    let _ = write!(out, "{indent}\"turnEfficiencyVerdict\": ");
    escape_json_str(e.turn_efficiency_verdict, out);
}

fn write_by_command(rows: &[CommandHonestBucket], indent: &str, out: &mut String) {
    out.push('[');
    for (i, r) in rows.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "\n{indent}  {{\n{indent}    \"command\": ");
        escape_json_str(r.command.as_str(), out);
        let _ = write!(
            out,
            ",\n{indent}    \"calls\": {},\n{indent}    \"winCalls\": {},\n{indent}    \"lossCalls\": {},\n{indent}    \"winPct\": {},\n{indent}    \"errorCalls\": {},\n{indent}    \"errPct\": {},\n{indent}    \"realisticNativeCl100k\": {},\n{indent}    \"aiceCl100k\": {},\n{indent}    \"netDeltaCl100k\": {},\n{indent}    \"deltaPct\": {},\n{indent}    \"rawNativeRefCl100k\": {}\n{indent}  }}",
            r.calls, r.win_calls, r.loss_calls, fmt_num(r.win_pct), r.error_calls, fmt_num(r.err_pct),
            r.realistic_native_cl100k, r.aice_cl100k, r.net_delta_cl100k, fmt_num(r.delta_pct), r.raw_native_ref_cl100k
        );
    }
    if !rows.is_empty() { out.push('\n'); out.push_str(indent); }
    out.push(']');
}

fn write_by_operation(rows: &[OperationBucket], indent: &str, out: &mut String) {
    out.push('[');
    for (i, r) in rows.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "\n{indent}  {{\n{indent}    \"operation\": ");
        escape_json_str(&r.operation, out);
        let _ = write!(out, ",\n{indent}    \"surface\": ");
        escape_json_str(&r.surface, out);
        let _ = write!(
            out,
            ",\n{indent}    \"calls\": {},\n{indent}    \"nativeChars\": {},\n{indent}    \"aiceChars\": {},\n{indent}    \"savedChars\": {},\n{indent}    \"nativeCl100k\": {},\n{indent}    \"aiceCl100k\": {},\n{indent}    \"savedCl100k\": {},\n{indent}    \"savingsPct\": {},\n{indent}    \"realisticNativeCl100k\": {},\n{indent}    \"realisticSavedCl100k\": {},\n{indent}    \"realisticSavingsPct\": {},\n{indent}    \"nativeO200k\": {},\n{indent}    \"aiceO200k\": {},\n{indent}    \"savedO200k\": {},\n{indent}    \"o200kSavingsPct\": {}\n{indent}  }}",
            r.calls, r.native_chars, r.aice_chars, r.saved_chars, r.native_cl100k, r.aice_cl100k,
            r.saved_cl100k, fmt_num(r.savings_pct), r.realistic_native_cl100k, r.realistic_saved_cl100k,
            fmt_num(r.realistic_savings_pct), r.native_o200k, r.aice_o200k, r.saved_o200k, fmt_num(r.o200k_savings_pct)
        );
    }
    if !rows.is_empty() { out.push('\n'); out.push_str(indent); }
    out.push(']');
}

fn write_by_language(rows: &[LanguageBucket], indent: &str, out: &mut String) {
    out.push('[');
    for (i, r) in rows.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "\n{indent}  {{\n{indent}    \"language\": ");
        escape_json_str(&r.language, out);
        let _ = write!(
            out,
            ",\n{indent}    \"calls\": {},\n{indent}    \"nativeCl100k\": {},\n{indent}    \"aiceCl100k\": {},\n{indent}    \"savedCl100k\": {},\n{indent}    \"savingsPct\": {},\n{indent}    \"realisticNativeCl100k\": {},\n{indent}    \"realisticSavedCl100k\": {},\n{indent}    \"realisticSavingsPct\": {},\n{indent}    \"nativeO200k\": {},\n{indent}    \"aiceO200k\": {},\n{indent}    \"savedO200k\": {}\n{indent}  }}",
            r.calls, r.native_cl100k, r.aice_cl100k, r.saved_cl100k, fmt_num(r.savings_pct),
            r.realistic_native_cl100k, r.realistic_saved_cl100k, fmt_num(r.realistic_savings_pct),
            r.native_o200k, r.aice_o200k, r.saved_o200k
        );
    }
    if !rows.is_empty() { out.push('\n'); out.push_str(indent); }
    out.push(']');
}

fn write_projects(rows: &[ProjectGainSummary], indent: &str, out: &mut String) {
    out.push('[');
    for (i, p) in rows.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "\n{indent}  ");
        write_project_summary(p, &format!("{indent}  "), out);
    }
    if !rows.is_empty() { out.push('\n'); out.push_str(indent); }
    out.push(']');
}

fn write_project_summary(p: &ProjectGainSummary, indent: &str, out: &mut String) {
    let sub = format!("{indent}  ");
    out.push_str("{\n");
    let _ = write!(out, "{sub}\"projectRoot\": ");
    escape_json_str(&p.project_root, out);
    let _ = write!(out, ",\n{sub}\"projectName\": ");
    escape_json_str(&p.project_name, out);
    let _ = writeln!(
        out,
        ",\n{sub}\"calls\": {},\n{sub}\"readCalls\": {},\n{sub}\"writeCalls\": {},\n{sub}\"overheadCalls\": {},\n{sub}\"repeatReadCalls\": {},\n{sub}\"nativeChars\": {},\n{sub}\"aiceChars\": {},\n{sub}\"savedChars\": {},\n{sub}\"nativeCl100k\": {},\n{sub}\"aiceCl100k\": {},\n{sub}\"savedCl100k\": {},\n{sub}\"savingsPct\": {},\n{sub}\"nativeO200k\": {},\n{sub}\"aiceO200k\": {},\n{sub}\"savedO200k\": {},\n{sub}\"o200kSavingsPct\": {},",
        p.calls, p.read_calls, p.write_calls, p.overhead_calls, p.repeat_read_calls,
        p.native_chars, p.aice_chars, p.saved_chars, p.native_cl100k, p.aice_cl100k, p.saved_cl100k,
        fmt_num(p.savings_pct), p.native_o200k, p.aice_o200k, p.saved_o200k, fmt_num(p.o200k_savings_pct)
    );
    write_econ_fields(&p.economics, &sub, out);
    let _ = write!(out, ",\n{sub}\"honestDistribution\": ");
    crate::economics_dist::write_honest_distribution(&p.economics.honest_distribution, &sub, out);
    let _ = write!(out, ",\n{sub}\"routingStats\": ");
    write_routing_stats(&p.routing_stats, &sub, out);
    let _ = write!(
        out,
        ",\n{sub}\"realisticNativeCl100k\": {},\n{sub}\"realisticAiceCl100k\": {},\n{sub}\"realisticSavedCl100k\": {},\n{sub}\"realisticSavingsPct\": {}\n{indent}}}",
        p.economics.realistic_native_cl100k, p.economics.realistic_aice_cl100k, p.economics.realistic_saved_cl100k,
        fmt_num(calc_pct(p.economics.realistic_saved_cl100k, p.economics.realistic_native_cl100k))
    );
}
