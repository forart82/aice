use std::fmt::Write as _;

use aice_governance::escape_json_str;

use crate::error_log::is_legacy_truncated_error_message;
use crate::gain_json::write_routing_stats;
use crate::logs_json::write_ephemeral_excluded_json;
pub use crate::problems_stats_json::{
    build_central_stats_json, build_central_stats_json_filtered,
    build_central_stats_json_filtered_ext, build_gain_report_filtered,
    build_gain_report_filtered_ext,
};
use crate::problems_types::{
    CategoryCount, ProblemCounts, ProblemDetail, ProblemKind, ProblemOccurrence, ProblemSummary,
    ProblemsListResponse, ProjectDetailReport, ProjectOverview, SessionAnomaly, TurnReplayStep,
};

pub(crate) fn write_problem_counts(c: &ProblemCounts, out: &mut String) {
    let _ = write!(
        out,
        "{{\"open\":{},\"regressed\":{},\"solved\":{},\"repeating\":{},\"errors\":{},\"silentPatterns\":{},\"manual\":{},\"occurrences7d\":{},\"totalOccurrences\":{},\"errorOccurrences\":{},\"silentOccurrences\":{},\"manualOccurrences\":{},\"benignErrors\":{}}}",
        c.open, c.regressed, c.solved, c.repeating, c.errors, c.silent_patterns, c.manual,
        c.occurrences_7d, c.total_occurrences, c.error_occurrences, c.silent_occurrences,
        c.manual_occurrences, c.benign_errors
    );
}

pub(crate) fn push_str_array(items: &[String], out: &mut String) {
    out.push('[');
    for (i, s) in items.iter().enumerate() {
        if i > 0 { out.push(','); }
        escape_json_str(s, out);
    }
    out.push(']');
}

fn push_opt_str(val: Option<&str>, out: &mut String) {
    match val { Some(s) => escape_json_str(s, out), None => out.push_str("null") }
}

fn push_opt_u64(val: Option<u64>, out: &mut String) {
    match val { Some(v) => { let _ = write!(out, "{v}"); } None => out.push_str("null") }
}

pub(crate) fn write_problem_summary(s: &ProblemSummary, out: &mut String) {
    out.push_str("{\"id\":"); escape_json_str(&s.id, out);
    out.push_str(",\"fingerprint\":"); escape_json_str(&s.fingerprint, out);
    out.push_str(",\"title\":"); escape_json_str(&s.title, out);
    out.push_str(",\"category\":"); escape_json_str(&s.category, out);
    out.push_str(",\"kind\":"); escape_json_str(s.kind.as_str(), out);
    out.push_str(",\"status\":"); escape_json_str(s.status.as_str(), out);
    let _ = write!(
        out,
        ",\"regressed\":{},\"regressionCount\":{},\"occurrences\":{},\"extraTurnsEst\":{},\"wastedTokens\":{},\"firstSeenMs\":{},\"lastSeenMs\":{},\"projects\":",
        s.regressed, s.regression_count, s.occurrences, s.extra_turns_est, s.wasted_tokens, s.first_seen_ms, s.last_seen_ms
    );
    push_str_array(&s.projects, out);
    out.push_str(",\"projectNames\":");
    push_str_array(&s.project_names, out);
    out.push_str(",\"surfaces\":");
    push_str_array(&s.surfaces, out);
    out.push_str(",\"operations\":");
    push_str_array(&s.operations, out);
    out.push_str(",\"agents\":");
    push_str_array(&s.agents, out);
    out.push_str(",\"versionsSeen\":");
    push_str_array(&s.versions_seen, out);
    out.push_str(",\"solvedAtMs\":");
    push_opt_u64(s.solved_at_ms, out);
    out.push_str(",\"fixedInVersion\":");
    push_opt_str(s.fixed_in_version.as_deref(), out);
    out.push_str(",\"fixedCommit\":");
    push_opt_str(s.fixed_commit.as_deref(), out);
    out.push_str(",\"resolutionNote\":");
    push_opt_str(s.resolution_note.as_deref(), out);
    let t = &s.trend_7d;
    let _ = write!(out, ",\"trend7d\":[{},{},{},{},{},{},{}]}}", t[0], t[1], t[2], t[3], t[4], t[5], t[6]);
}

pub fn problem_summary_to_json(s: &ProblemSummary) -> String {
    let mut out = String::new();
    write_problem_summary(s, &mut out);
    out
}

pub(crate) fn write_project_overview(p: &ProjectOverview, out: &mut String) {
    out.push_str("{\"projectRoot\":");
    escape_json_str(&p.project_root, out);
    out.push_str(",\"projectName\":");
    escape_json_str(&p.project_name, out);
    let _ = write!(
        out,
        ",\"openProblems\":{},\"regressedProblems\":{},\"solvedProblems\":{},\"repeatingProblems\":{},\"totalOccurrences\":{},\"totalCalls\":{},\"netSavedTokens\":{},\"fallbackOps\":{}}}",
        p.open_problems, p.regressed_problems, p.solved_problems, p.repeating_problems, p.total_occurrences, p.total_calls, p.net_saved_tokens, p.fallback_ops
    );
}

pub fn projects_list_to_json(projects: &[ProjectOverview]) -> String {
    let mut out = String::from("{\"projects\":[");
    for (i, p) in projects.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_project_overview(p, &mut out);
    }
    out.push_str("]}");
    out
}

pub fn problems_list_to_json(r: &ProblemsListResponse) -> String {
    let mut out = String::from("{\"counts\":");
    write_problem_counts(&r.counts, &mut out);
    out.push_str(",\"projects\":[");
    for (i, p) in r.projects.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_project_overview(p, &mut out);
    }
    out.push_str("],\"facets\":{\"surfaces\":");
    push_str_array(&r.facets.surfaces, &mut out);
    out.push_str(",\"operations\":");
    push_str_array(&r.facets.operations, &mut out);
    out.push_str(",\"agents\":");
    push_str_array(&r.facets.agents, &mut out);
    out.push_str(",\"versions\":");
    push_str_array(&r.facets.versions, &mut out);
    out.push_str("},\"availableVersions\":");
    push_str_array(&r.facets.versions, &mut out);
    out.push_str(",\"problems\":[");
    for (i, p) in r.problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_problem_summary(p, &mut out);
    }
    out.push_str("],\"historyCoverage\":");
    crate::system_health::write_history_coverage_json(&r.history_coverage, &mut out);
    out.push_str(",\"systemHealth\":");
    crate::system_health::write_system_health_json(&r.system_health, &mut out);
    out.push_str(",\"ephemeralExcluded\":");
    write_ephemeral_excluded_json(&r.ephemeral_excluded, &mut out);
    out.push('}');
    out
}

fn write_replay_step(st: &TurnReplayStep, out: &mut String) {
    let _ = write!(out, "{{\"turn\":{},\"role\":", st.turn);
    escape_json_str(&st.role, out);
    out.push_str(",\"tool\":");
    escape_json_str(&st.tool, out);
    out.push_str(",\"summary\":");
    escape_json_str(&st.summary, out);
    let _ = write!(
        out,
        ",\"bytes\":{},\"inputTokens\":{},\"cacheReadTokens\":{},\"outputTokens\":{}}}",
        st.bytes, st.input_tokens, st.cache_read_tokens, st.output_tokens
    );
}

fn write_occurrence(o: &ProblemOccurrence, is_error_kind: bool, out: &mut String) {
    let _ = write!(out, "{{\"timestampMs\":{},\"projectRoot\":", o.timestamp_ms);
    escape_json_str(&o.project_root, out);
    out.push_str(",\"projectName\":");
    escape_json_str(&o.project_name, out);
    out.push_str(",\"filePath\":");
    escape_json_str(&o.file_path, out);
    out.push_str(",\"operation\":");
    escape_json_str(&o.operation, out);
    out.push_str(",\"surface\":");
    escape_json_str(&o.surface, out);
    out.push_str(",\"agent\":");
    escape_json_str(&o.agent, out);
    out.push_str(",\"aiceVersion\":");
    push_opt_str(o.aice_version.as_deref(), out);
    let _ = write!(out, ",\"wastedTokens\":{},\"extraTurns\":{},\"message\":", o.wasted_tokens, o.extra_turns);
    escape_json_str(&o.message, out);
    let legacy_trunc = is_error_kind && is_legacy_truncated_error_message(&o.message);
    let _ = write!(out, ",\"legacyTruncated\":{legacy_trunc},\"turnReplay\":[");
    for (i, st) in o.turn_replay.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_replay_step(st, out);
    }
    out.push_str("]}");
}

pub fn problem_detail_to_json(d: &ProblemDetail) -> String {
    let is_error_kind = d.summary.kind == ProblemKind::Error;
    let mut out = String::from("{\"summary\":");
    write_problem_summary(&d.summary, &mut out);
    out.push_str(",\"recentOccurrences\":[");
    for (i, o) in d.recent_occurrences.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_occurrence(o, is_error_kind, &mut out);
    }
    let _ = write!(
        out,
        "],\"totalOccurrences\":{},\"offset\":{},\"limit\":{},\"hasMore\":{},\"totalAffectedFiles\":{},\"affectedFiles\":[",
        d.total_occurrences, d.offset, d.limit, d.has_more, d.total_affected_files
    );
    for (i, f) in d.affected_files.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str("{\"file\":");
        escape_json_str(&f.file, &mut out);
        let _ = write!(out, ",\"count\":{}}}", f.count);
    }
    out.push_str("]}");
    out
}

pub(crate) fn write_category(c: &CategoryCount, out: &mut String) {
    out.push_str("{\"category\":");
    escape_json_str(&c.category, out);
    out.push_str(",\"kind\":");
    escape_json_str(c.kind.as_str(), out);
    let _ = write!(out, ",\"problems\":{},\"occurrences\":{},\"wastedTokens\":{}}}", c.problems, c.occurrences, c.wasted_tokens);
}

pub(crate) fn write_anomaly(a: &SessionAnomaly, out: &mut String) {
    out.push_str("{\"sessionId\":");
    escape_json_str(&a.session_id, out);
    out.push_str(",\"projectRoot\":");
    escape_json_str(&a.project_root, out);
    let _ = write!(
        out,
        ",\"turns\":{},\"filesTouched\":{},\"readCalls\":{},\"turnsPerFile\":{:.2},\"readsPerFile\":{:.2},\"maxConsecutiveReadStreak\":{},\"extraReadTurns\":{},\"timestampMs\":{},\"aiceVersion\":",
        a.turns, a.files_touched, a.read_calls, a.turns_per_file, a.reads_per_file, a.max_consecutive_read_streak, a.extra_read_turns, a.timestamp_ms
    );
    push_opt_str(a.aice_version.as_deref(), out);
    out.push('}');
}

pub fn central_project_detail_to_json(d: &ProjectDetailReport) -> String {
    let mut out = String::from("{\"overview\":");
    write_project_overview(&d.overview, &mut out);
    out.push_str(",\"problems\":[");
    for (i, p) in d.problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_problem_summary(p, &mut out);
    }
    out.push_str("],\"topCauses\":[");
    for (i, c) in d.top_causes.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_category(c, &mut out);
    }
    out.push_str("],\"routing\":");
    write_routing_stats(&d.routing, "", &mut out);
    out.push_str(",\"gain\":");
    match &d.gain {
        Some(g) => {
            let _ = write!(
                out,
                "{{\"calls\":{},\"readCalls\":{},\"writeCalls\":{},\"nativeCl100k\":{},\"aiceCl100k\":{},\"savedCl100k\":{},\"realisticNativeCl100k\":{},\"realisticAiceCl100k\":{},\"realisticSavedCl100k\":{},\"totalSystemicTaxCl100k\":{},\"netEndToEndTokens\":{},\"endToEndVerdict\":",
                g.calls, g.read_calls, g.write_calls, g.native_cl100k, g.aice_cl100k, g.saved_cl100k,
                g.economics.realistic_native_cl100k, g.economics.realistic_aice_cl100k, g.economics.realistic_saved_cl100k,
                g.economics.total_systemic_tax_cl100k, g.economics.net_end_to_end_saved_cl100k
            );
            escape_json_str(g.economics.end_to_end_verdict, &mut out);
            out.push('}');
        }
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

pub fn project_detail_to_json(d: &ProjectDetailReport) -> String {
    central_project_detail_to_json(d)
}
