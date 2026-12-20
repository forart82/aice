use std::fmt::Write as _;

use crate::economics::CommandHonestBucket;
use crate::gain_report::{FullGainReport, ProjectDetailReport};
use crate::routing::RoutingStats;

pub fn format_honest_command_table(rows: &[CommandHonestBucket]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "  {:<14} {:>6} {:>7} {:>7} {:>10} {:>10} {:>10}",
        "Command", "Calls", "Win%", "Err%", "Native", "AICE", "NetDelta"
    );
    let _ = writeln!(out, "  {}", "-".repeat(72));
    for r in rows {
        let sign = if r.net_delta_cl100k > 0 { "+" } else { "" };
        let _ = writeln!(
            out,
            "  {:<14} {:>6} {:>6.1}% {:>6.1}% {:>10} {:>10} {:>10}",
            r.command.as_str(),
            r.calls,
            r.win_pct,
            r.err_pct,
            r.realistic_native_cl100k,
            r.aice_cl100k,
            format!("{sign}{}", r.net_delta_cl100k),
        );
    }
    out
}

pub(crate) fn format_routing_summary_line(r: &RoutingStats) -> String {
    let mut line = format!(
        "Routing: direct={} ({:.1}%) | hook_routed={} | hook_blocked={} ({:.1}% non-voluntary) | fallback={} ({:.1}%)",
        r.direct_ops,
        r.direct_pct,
        r.hook_routed_ops,
        r.hook_blocked_ops,
        r.non_voluntary_pct,
        r.fallback_ops,
        r.fallback_pct
    );
    if !r.fallback_reasons.is_empty() {
        let reasons: Vec<String> = r
            .fallback_reasons
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        line.push_str(&format!(" [{}]", reasons.join(", ")));
    }
    line
}

pub fn format_global_gain_dashboard(report: &FullGainReport) -> String {
    format_global_gain_dashboard_with_options(report, false)
}

pub fn format_global_gain_dashboard_with_options(
    report: &FullGainReport,
    interactive: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== AICE Honest BPE Telemetry ({}) ===", report.telemetry_path.display());
    let _ = writeln!(
        out,
        "Operations: {} (read={}, write={}, overhead={}, repeatRead={})",
        report.total_operations,
        report.read_operations,
        report.write_operations,
        report.overhead_operations,
        report.repeat_read_calls
    );
    let _ = writeln!(
        out,
        "cl100k_base: native={} | aice={} | saved={} ({:.1}%)",
        report.native_cl100k, report.aice_cl100k, report.saved_cl100k, report.cl100k_savings_pct
    );
    let _ = writeln!(
        out,
        "o200k_base:  native={} | aice={} | saved={} ({:.1}%)",
        report.native_o200k, report.aice_o200k, report.saved_o200k, report.o200k_savings_pct
    );
    let _ = writeln!(
        out,
        "Systemic Net E2E: {} tokens | Cost-Weighted: {} | Verdict: {}",
        report.economics.net_end_to_end_saved_cl100k,
        report.economics.cost_weighted_net_delta_cl100k,
        report.economics.end_to_end_verdict
    );
    let _ = writeln!(
        out,
        "Turn Efficiency: estSaved={:+} turns (followup={}, inline={}, partial={}, pag=-{}, retry=-{}) | singleCallOverhead=+{}t | TurnVerdict: {}",
        report.economics.estimated_turns_saved,
        report.economics.eliminated_followup_read_turns,
        report.economics.inline_context_turns_saved,
        report.economics.partial_commit_turns_saved,
        report.economics.sequential_pagination_turns,
        report.economics.failed_retry_turns,
        report.economics.single_call_token_overhead_cl100k,
        report.economics.turn_efficiency_verdict
    );
    let _ = writeln!(out, "{}", format_routing_summary_line(&report.routing_stats));
    let pc = &report.problem_counts;
    let _ = writeln!(out, "Problems: open={} (regressed={}, repeating={}, silent={}, solved={})", pc.open, pc.regressed, pc.repeating, pc.silent_patterns, pc.solved);
    out.push_str(&format_honest_command_table(&report.economics.by_command));
    if interactive {
        if !report.projects.is_empty() {
            let _ = writeln!(out, "\nProjects ({}):", report.projects.len());
            for p in &report.projects {
                let _ = writeln!(
                    out,
                    "  - {} ({}): calls={}, netSaved={}, cwNet={}, direct={:.1}%, fallback={:.1}%, verdict={}",
                    p.project_name,
                    p.project_root,
                    p.calls,
                    p.economics.net_end_to_end_saved_cl100k,
                    p.economics.cost_weighted_net_delta_cl100k,
                    p.routing_stats.direct_pct,
                    p.routing_stats.fallback_pct,
                    p.economics.end_to_end_verdict
                );
            }
        }
        if !report.by_language.is_empty() {
            let _ = writeln!(out, "\nLanguages:");
            for l in report.by_language.iter().take(10) {
                let _ = writeln!(
                    out,
                    "  - {}: calls={}, saved={} ({:.1}%)",
                    l.language, l.calls, l.realistic_saved_cl100k, l.realistic_savings_pct
                );
            }
        }
    }
    out
}

pub fn format_project_gain_detail(detail: &ProjectDetailReport) -> String {
    format_project_gain_detail_with_options(detail, false)
}

pub fn format_project_gain_detail_with_options(
    detail: &ProjectDetailReport,
    interactive: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== AICE Project Telemetry: {} ({}) ===",
        detail.project_name, detail.project_root
    );
    let _ = writeln!(out, "Config: enabled={}", detail.enabled);
    let s = &detail.summary;
    let _ = writeln!(
        out,
        "Calls: {} (read={}, write={}, overhead={}, repeatRead={})",
        s.calls, s.read_calls, s.write_calls, s.overhead_calls, s.repeat_read_calls
    );
    let _ = writeln!(
        out,
        "cl100k_base: native={} | aice={} | saved={} ({:.1}%) | Verdict: {}",
        s.native_cl100k, s.aice_cl100k, s.saved_cl100k, s.savings_pct, s.economics.end_to_end_verdict
    );
    let _ = writeln!(
        out,
        "Turn Efficiency: estSaved={:+} turns | singleCallOverhead=+{}t | TurnVerdict: {}",
        s.economics.estimated_turns_saved,
        s.economics.single_call_token_overhead_cl100k,
        s.economics.turn_efficiency_verdict
    );
    let _ = writeln!(out, "{}", format_routing_summary_line(&s.routing_stats));
    let pc = &detail.problem_counts;
    let _ = writeln!(out, "Problems: open={} (regressed={}, repeating={}, silent={}, solved={})", pc.open, pc.regressed, pc.repeating, pc.silent_patterns, pc.solved);
    out.push_str(&format_honest_command_table(&s.economics.by_command));
    if interactive {
        if !detail.top_files.is_empty() {
            let _ = writeln!(out, "\nTop Files:");
            for f in detail.top_files.iter().take(10) {
                let _ = writeln!(
                    out,
                    "  - {} ({}): calls={}, saved={} ({:.1}%)",
                    f.file_path, f.language, f.calls, f.realistic_saved_cl100k, f.realistic_savings_pct
                );
            }
        }
        if !detail.recent_operations.is_empty() {
            let _ = writeln!(out, "\nRecent Operations ({}):", detail.recent_operations.len());
            for ev in detail.recent_operations.iter().take(10) {
                let _ = writeln!(
                    out,
                    "  - [{}] {} {} ({}) saved={} tokens",
                    ev.timestamp, ev.operation, ev.file_path, ev.surface, ev.realistic_saved()
                );
            }
        }
    }
    out
}
