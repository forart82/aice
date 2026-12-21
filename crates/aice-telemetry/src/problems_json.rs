use std::collections::BTreeMap;
use std::fmt::Write as _;

use aice_governance::escape_json_str;

use crate::env::is_ephemeral_path;
use crate::gain_json::{gain_report_to_json, write_routing_stats};
use crate::problems::{CentralTelemetrySnapshot, list_projects, query_problems};
use crate::problems_types::{
    CategoryCount, ProblemCounts, ProblemDetail, ProblemFilter, ProblemKind, ProblemOccurrence,
    ProblemSummary, ProblemsListResponse, ProjectDetailReport, ProjectOverview, SessionAnomaly,
    TurnReplayStep,
};

pub(crate) fn write_problem_counts(c: &ProblemCounts, out: &mut String) {
    let _ = write!(
        out,
        "{{\"open\":{},\"regressed\":{},\"solved\":{},\"repeating\":{},\"errors\":{},\"silentPatterns\":{},\"manual\":{},\"occurrences7d\":{}}}",
        c.open, c.regressed, c.solved, c.repeating, c.errors, c.silent_patterns, c.manual, c.occurrences_7d
    );
}

fn push_str_array(items: &[String], out: &mut String) {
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

fn write_project_overview(p: &ProjectOverview, out: &mut String) {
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
    out.push_str("},\"problems\":[");
    for (i, p) in r.problems.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_problem_summary(p, &mut out);
    }
    out.push_str("],\"historyCoverage\":");
    crate::system_health::write_history_coverage_json(&r.history_coverage, &mut out);
    out.push_str(",\"systemHealth\":");
    crate::system_health::write_system_health_json(&r.system_health, &mut out);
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

fn write_occurrence(o: &ProblemOccurrence, out: &mut String) {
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
    out.push_str(",\"turnReplay\":[");
    for (i, st) in o.turn_replay.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_replay_step(st, out);
    }
    out.push_str("]}");
}

pub fn problem_detail_to_json(d: &ProblemDetail) -> String {
    let mut out = String::from("{\"summary\":");
    write_problem_summary(&d.summary, &mut out);
    out.push_str(",\"recentOccurrences\":[");
    for (i, o) in d.recent_occurrences.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_occurrence(o, &mut out);
    }
    let _ = write!(
        out,
        "],\"totalOccurrences\":{},\"offset\":{},\"limit\":{},\"hasMore\":{},\"affectedFiles\":[",
        d.total_occurrences, d.offset, d.limit, d.has_more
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

fn write_category(c: &CategoryCount, out: &mut String) {
    out.push_str("{\"category\":");
    escape_json_str(&c.category, out);
    out.push_str(",\"kind\":");
    escape_json_str(c.kind.as_str(), out);
    let _ = write!(out, ",\"problems\":{},\"occurrences\":{},\"wastedTokens\":{}}}", c.problems, c.occurrences, c.wasted_tokens);
}

fn write_anomaly(a: &SessionAnomaly, out: &mut String) {
    out.push_str("{\"sessionId\":");
    escape_json_str(&a.session_id, out);
    out.push_str(",\"projectRoot\":");
    escape_json_str(&a.project_root, out);
    let _ = write!(
        out,
        ",\"turns\":{},\"filesTouched\":{},\"readCalls\":{},\"turnsPerFile\":{:.2},\"readsPerFile\":{:.2},\"maxConsecutiveReadStreak\":{},\"extraReadTurns\":{}}}",
        a.turns, a.files_touched, a.read_calls, a.turns_per_file, a.reads_per_file, a.max_consecutive_read_streak, a.extra_read_turns
    );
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
                "{{\"calls\":{},\"readCalls\":{},\"writeCalls\":{},\"nativeCl100k\":{},\"aiceCl100k\":{},\"savedCl100k\":{},\"netEndToEndTokens\":{}}}",
                g.calls, g.read_calls, g.write_calls, g.native_cl100k, g.aice_cl100k, g.saved_cl100k, g.economics.net_end_to_end_saved_cl100k
            );
        }
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

pub fn project_detail_to_json(d: &ProjectDetailReport) -> String {
    central_project_detail_to_json(d)
}

pub fn build_central_stats_json(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> String {
    let list = query_problems(snapshot, &ProblemFilter { hide_ephemeral, ..ProblemFilter::default() });
    let projects = list_projects(snapshot, hide_ephemeral);
    let mut cat_map: BTreeMap<(String, ProblemKind), CategoryCount> = BTreeMap::new();
    for p in &list.problems {
        let e = cat_map.entry((p.category.clone(), p.kind)).or_insert(CategoryCount { category: p.category.clone(), kind: p.kind, problems: 0, occurrences: 0, wasted_tokens: 0 });
        e.problems += 1;
        e.occurrences += p.occurrences;
        e.wasted_tokens += p.wasted_tokens;
    }
    let mut top_cats: Vec<CategoryCount> = cat_map.into_values().collect();
    top_cats.sort_by(|a, b| b.occurrences.cmp(&a.occurrences).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)));
    let active_gain = if hide_ephemeral { &snapshot.gain_report_clean } else { &snapshot.gain_report };
    let mut out = String::from("{\"globalGain\":");
    out.push_str(gain_report_to_json(active_gain).trim());
    out.push_str(",\"honestDistribution\":");
    crate::economics_dist::write_honest_distribution(&active_gain.economics.honest_distribution, "", &mut out);
    out.push_str(",\"historyCoverage\":");
    crate::system_health::write_history_coverage_json(&snapshot.history_coverage, &mut out);
    out.push_str(",\"systemHealth\":");
    crate::system_health::write_system_health_json(&snapshot.system_health, &mut out);
    out.push_str(",\"routing\":");
    write_routing_stats(&active_gain.routing_stats, "", &mut out);
    out.push_str(",\"problemCounts\":");
    write_problem_counts(&list.counts, &mut out);
    out.push_str(",\"topCategories\":[");
    for (i, c) in top_cats.iter().take(12).enumerate() {
        if i > 0 { out.push(','); }
        write_category(c, &mut out);
    }
    out.push_str("],\"anomalies\":[");
    for (i, a) in snapshot
        .anomalies
        .iter()
        .filter(|a| !hide_ephemeral || a.project_root.is_empty() || !is_ephemeral_path(std::path::Path::new(&a.project_root)))
        .take(20)
        .enumerate()
    {
        if i > 0 { out.push(','); }
        write_anomaly(a, &mut out);
    }
    out.push_str("],\"projects\":[");
    for (i, p) in projects.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_project_overview(p, &mut out);
    }
    out.push_str("]}");
    out
}
