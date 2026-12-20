use std::collections::BTreeMap;
use std::fmt::Write as _;

use aice_governance::escape_json_str;

use crate::analyze::ProjectAnalyzeReport;
use crate::analyze_transcript::AnalyzedSessionSummary;
use crate::economics::calc_pct;
use crate::gain_format::format_routing_summary_line;
use crate::gain_json::write_routing_stats;

pub fn format_analyze_report(r: &ProjectAnalyzeReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== AICE Project Analyze: {} ({}) ===",
        r.project_name, r.project_root
    );
    let _ = writeln!(
        out,
        "Workspace: {} files, {} lines, {} bytes | Config: enabled={}",
        r.workspace_stats.file_count,
        r.workspace_stats.total_lines,
        r.workspace_stats.total_bytes,
        r.enabled
    );
    let _ = writeln!(
        out,
        "BPE Calls: {} (read={}, write={}) | cl100k saved={} ({:.1}%) | o200k saved={} ({:.1}%)",
        r.total_calls,
        r.read_calls,
        r.write_calls,
        r.saved_cl100k,
        r.cl100k_savings_pct,
        r.saved_o200k,
        r.o200k_savings_pct
    );
    let e = &r.end_to_end_economics;
    let _ = writeln!(
        out,
        "End-to-End: payloadSaved={} | tax={} | net={} | cwNet={} | verdict={} | estTurnsSaved={:+} | singleCallOverhead=+{}t | turnVerdict={}",
        e.realistic_payload_saved_tokens,
        e.total_systemic_tax_tokens,
        e.net_end_to_end_tokens,
        e.cost_weighted_net_tokens,
        e.verdict,
        e.estimated_turns_saved,
        e.single_call_token_overhead_cl100k,
        e.turn_efficiency_verdict
    );
    let max_streak = r.sessions.iter().map(|s| s.max_consecutive_read_streak).max().unwrap_or(0);
    let extra_reads: usize = r.sessions.iter().map(|s| s.extra_read_turns).sum();
    let _ = writeln!(
        out,
        "Sessions: {} | maxReadStreak={} | extraReadTurns={} | Telemetry errors: {} | Transcript errors: {}",
        r.sessions.len(),
        max_streak,
        extra_reads,
        r.telemetry_errors.len(),
        r.transcript_errors.len()
    );
    let pc = &r.problem_counts;
    let _ = writeln!(out, "Problems: open={} (regressed={}, repeating={}, silent={}, solved={})", pc.open, pc.regressed, pc.repeating, pc.silent_patterns, pc.solved);
    if !r.top_problems.is_empty() {
        let _ = writeln!(out, "Top Recurring Problems:");
        for p in r.top_problems.iter().take(5) {
            let tag = if p.regressed { "REGRESSED" } else { p.status.as_str() };
            let _ = writeln!(out, "  - [{}] {} ({}x, {}t wasted)", tag, p.title, p.occurrences, p.wasted_tokens);
        }
    }
    let _ = writeln!(out, "{}", format_routing_summary_line(&r.routing_stats));
    if !r.top_causes.is_empty() {
        let _ = writeln!(out, "Top Friction Causes:");
        for c in r.top_causes.iter().take(5) {
            let _ = writeln!(out, "  - {} ({}x): {}", c.cause, c.count, c.sample);
        }
    }
    out
}

fn write_str_usize_map(map: &BTreeMap<String, usize>, out: &mut String) {
    out.push('{');
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        escape_json_str(k, out);
        let _ = write!(out, ": {v}");
    }
    out.push('}');
}

pub(crate) fn write_sessions_json(sessions: &[AnalyzedSessionSummary], out: &mut String) {
    out.push('[');
    for (i, s) in sessions.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n    {\n      \"conversationId\": ");
        escape_json_str(&s.conversation_id, out);
        out.push_str(",\n      \"source\": ");
        escape_json_str(s.source, out);
        out.push_str(",\n      \"workspace\": ");
        escape_json_str(&s.workspace, out);
        let _ = writeln!(out, ",\n      \"totalSteps\": {},", s.total_steps);
        let _ = writeln!(out, "      \"turns\": {},", s.llm_turns);
        let _ = writeln!(out, "      \"llmTurns\": {},", s.llm_turns);
        let _ = writeln!(out, "      \"toolCalls\": {},", s.tool_calls_total);
        let _ = writeln!(out, "      \"toolCallsTotal\": {},", s.tool_calls_total);
        let _ = writeln!(out, "      \"readTurns\": {},", s.read_turns);
        let _ = writeln!(out, "      \"maxConsecutiveReadStreak\": {},", s.max_consecutive_read_streak);
        let _ = writeln!(out, "      \"extraReadTurns\": {},", s.extra_read_turns);
        let _ = writeln!(out, "      \"hookRoutedCalls\": {},", s.hook_routed_calls);
        out.push_str("      \"aiceSubcommands\": ");
        write_str_usize_map(&s.aice_subcommands, out);
        out.push_str(",\n      \"nativeFileBypasses\": ");
        write_str_usize_map(&s.native_file_bypasses, out);
        out.push_str(",\n      \"errors\": [");
        for (ei, err) in s.errors.iter().enumerate() {
            if ei > 0 {
                out.push(',');
            }
            out.push_str("{\"conversationId\": ");
            escape_json_str(&err.conversation_id, out);
            let _ = write!(out, ", \"step\": {}, \"snippet\": ", err.step);
            escape_json_str(&err.snippet, out);
            out.push_str(", \"cause\": ");
            escape_json_str(&err.cause, out);
            out.push('}');
        }
        out.push_str("]\n    }");
    }
    if !sessions.is_empty() {
        out.push_str("\n  ");
    }
    out.push(']');
}

pub fn analyze_report_to_json(r: &ProjectAnalyzeReport) -> String {
    let mut out = String::from("{\n  \"capturedAt\": ");
    escape_json_str(&r.captured_at, &mut out);
    out.push_str(",\n  \"projectRoot\": ");
    escape_json_str(&r.project_root, &mut out);
    out.push_str(",\n  \"projectName\": ");
    escape_json_str(&r.project_name, &mut out);
    let _ = writeln!(out, ",\n  \"configStatus\": {{\n    \"enabled\": {}\n  }},", r.enabled);
    let _ = writeln!(
        out,
        "  \"workspaceStats\": {{\n    \"exists\": {},\n    \"fileCount\": {},\n    \"totalLines\": {},\n    \"totalBytes\": {}\n  }},",
        r.workspace_stats.exists, r.workspace_stats.file_count, r.workspace_stats.total_lines, r.workspace_stats.total_bytes
    );
    let _ = writeln!(
        out,
        "  \"bpeSavings\": {{\n    \"totalCalls\": {},\n    \"readCalls\": {},\n    \"writeCalls\": {},\n    \"nativeCl100k\": {},\n    \"aiceCl100k\": {},\n    \"savedCl100k\": {},\n    \"cl100kSavingsPct\": {},\n    \"nativeO200k\": {},\n    \"aiceO200k\": {},\n    \"savedO200k\": {},\n    \"o200kSavingsPct\": {}\n  }},",
        r.total_calls, r.read_calls, r.write_calls, r.native_cl100k, r.aice_cl100k, r.saved_cl100k,
        calc_pct(r.saved_cl100k, r.native_cl100k), r.native_o200k, r.aice_o200k, r.saved_o200k,
        calc_pct(r.saved_o200k, r.native_o200k)
    );
    let e = &r.end_to_end_economics;
    let _ = writeln!(
        out,
        "  \"frictionAudit\": {{\n    \"totalErrors\": {},\n    \"telemetryErrorsCount\": {},\n    \"transcriptErrorsCount\": {}\n  }},",
        r.telemetry_errors.len() + r.transcript_errors.len(),
        r.telemetry_errors.len(),
        r.transcript_errors.len()
    );
    let _ = writeln!(out, "  \"sessionCount\": {},", r.sessions.len());
    let llm_turns: usize = r.sessions.iter().map(|s| s.llm_turns).sum();
    let tool_calls: usize = r.sessions.iter().map(|s| s.tool_calls_total).sum();
    let read_turns: usize = r.sessions.iter().map(|s| s.read_turns).sum();
    let max_streak: usize = r.sessions.iter().map(|s| s.max_consecutive_read_streak).max().unwrap_or(0);
    let extra_read_turns: usize = r.sessions.iter().map(|s| s.extra_read_turns).sum();
    let aice_calls: usize = r.sessions.iter().flat_map(|s| s.aice_subcommands.values()).sum();
    let bypass_calls: usize = r.sessions.iter().flat_map(|s| s.native_file_bypasses.values()).sum();
    let _ = writeln!(
        out,
        "  \"transcriptSummary\": {{\n    \"llmTurns\": {llm_turns},\n    \"toolCallsTotal\": {tool_calls},\n    \"readTurns\": {read_turns},\n    \"maxConsecutiveReadStreak\": {max_streak},\n    \"extraReadTurns\": {extra_read_turns},\n    \"aiceToolCalls\": {aice_calls},\n    \"nativeFileBypasses\": {bypass_calls}\n  }},",
    );
    out.push_str("  \"sessions\": ");
    write_sessions_json(&r.sessions, &mut out);
    out.push_str(",\n  \"routingStats\": ");
    write_routing_stats(&r.routing_stats, "  ", &mut out);
    out.push_str(",\n  \"endToEndEconomics\": {\n");
    let _ = writeln!(out, "    \"realisticPayloadSavedTokens\": {},", e.realistic_payload_saved_tokens);
    let _ = writeln!(out, "    \"totalSystemicTaxTokens\": {},", e.total_systemic_tax_tokens);
    let _ = writeln!(out, "    \"netEndToEndTokens\": {},", e.net_end_to_end_tokens);
    let _ = writeln!(out, "    \"costWeightedNetTokens\": {},", e.cost_weighted_net_tokens);
    let _ = writeln!(out, "    \"spliceErrorRatePct\": {},", e.splice_error_rate_pct);
    out.push_str("    \"verdict\": ");
    escape_json_str(e.verdict, &mut out);
    let _ = writeln!(out, ",\n    \"estimatedTurnsSaved\": {},", e.estimated_turns_saved);
    let _ = writeln!(out, "    \"singleCallTokenOverheadCl100k\": {},", e.single_call_token_overhead_cl100k);
    out.push_str("    \"turnEfficiencyVerdict\": ");
    escape_json_str(e.turn_efficiency_verdict, &mut out);
    out.push_str("\n  },\n  \"problemCounts\": ");
    crate::problems_json::write_problem_counts(&r.problem_counts, &mut out);
    out.push_str(",\n  \"topProblems\": [");
    for (i, p) in r.top_problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        crate::problems_json::write_problem_summary(p, &mut out);
    }
    out.push_str("]\n}\n");
    out
}
