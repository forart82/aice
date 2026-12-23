use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use aice_governance::escape_json_str;

use crate::env::{is_ephemeral_path, is_explicit_project_path_query, is_raw_or_canon_ephemeral};
use crate::error_log::TelemetryErrorEvent;
use crate::gain_buckets::build_single_project_report_fast;
use crate::gain_json::{gain_report_to_json_with_problems, write_routing_stats};
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_from_refs};
use crate::logs_json::write_ephemeral_excluded_json;
use crate::problems::{CentralTelemetrySnapshot, available_versions};
use crate::problems_filter_ext::{StatsFilter, version_matches};
use crate::problems_json::{
    push_str_array, write_anomaly, write_category, write_problem_counts, write_project_overview,
};
use crate::problems_projects::list_projects_filtered;
use crate::problems_query::query_problems_without_projects;
use crate::problems_scope::{ProblemQueryOptions, StatsFilterExt, build_legacy_mix_warning_counts};
use crate::problems_types::{CategoryCount, ProblemFilter, ProblemKind};
use crate::project_filter::{ExplicitPathMatcher, matches_bare_name};
use crate::project_rollup::canonical_repo_root;
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

pub(crate) fn passes_time_filter(ts_ms: u64, now_ms: u64, window_ms: Option<u64>, since_ms: Option<u64>) -> bool {
    if let Some(win) = window_ms
        && (ts_ms == 0 || now_ms.saturating_sub(ts_ms) > win)
    {
        return false;
    }
    if let Some(since) = since_ms
        && ts_ms < since
    {
        return false;
    }
    true
}

pub fn build_gain_report_filtered(
    snapshot: &CentralTelemetrySnapshot,
    filter: &StatsFilter,
) -> FullGainReport {
    build_gain_report_filtered_ext(snapshot, &StatsFilterExt::from(filter))
}

pub fn build_gain_report_filtered_ext(
    snapshot: &CentralTelemetrySnapshot,
    filter: &StatsFilterExt,
) -> FullGainReport {
    let proj_opt = filter.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let ver_f = filter.version.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let has_extra = proj_opt.is_some() || ver_f.is_some() || filter.window_ms.is_some() || filter.since_ms.is_some();
    if !has_extra {
        return if filter.hide_ephemeral {
            (*snapshot.gain_report_clean).clone()
        } else {
            (*snapshot.gain_report_all()).clone()
        };
    }
    // Fast path: project-only explicit non-ephemeral filter reuses precomputed ProjectGainSummary!
    if ver_f.is_none() && filter.window_ms.is_none() && filter.since_ms.is_none() && filter.hide_ephemeral
        && let Some(pf) = proj_opt
        && is_explicit_project_path_query(pf)
        && !is_ephemeral_path(Path::new(pf))
    {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let em = ExplicitPathMatcher::new(pf, &cwd);
        let mut cm: HashMap<&str, String> = HashMap::new();
        let hits: Vec<_> = snapshot.gain_report_clean.projects.iter().filter(|p| em.matches(&p.project_root, &mut cm)).collect();
        if hits.len() == 1 {
            let known: BTreeSet<String> = snapshot.gain_report_clean.projects.iter().map(|p| p.project_root.clone()).collect();
            return build_single_project_report_fast(snapshot.telemetry_dir.join("gains.jsonl"), hits[0], &snapshot.gains_events, &known);
        }
    }
    let eff_hide_eph = filter.hide_ephemeral
        && proj_opt.is_none_or(|pf| is_explicit_project_path_query(pf) && !is_ephemeral_path(Path::new(pf)));
    let mut ephem_memo: HashMap<String, bool> = HashMap::new();
    let mut r_memo: HashMap<String, String> = HashMap::new();
    let mut is_eph = |r: &str| -> bool {
        if !eff_hide_eph || r.is_empty() { return false; }
        if let Some(&v) = ephem_memo.get(r) { return v; }
        let canon = canonical_repo_root(r, None, &mut r_memo);
        let v = is_raw_or_canon_ephemeral(r, &canon);
        ephem_memo.insert(r.to_string(), v);
        v
    };
    let filtered_gains: Vec<&TelemetryEvent> = snapshot
        .gains_events
        .iter()
        .filter(|e| {
            !is_eph(&e.project_root)
                && passes_time_filter(e.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(e.aice_version.as_deref(), v))
        })
        .collect();
    let filtered_errs: Vec<&TelemetryErrorEvent> = snapshot
        .errors_events
        .iter()
        .filter(|e| {
            !is_eph(&e.project_root)
                && passes_time_filter(e.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(e.aice_version.as_deref(), v))
        })
        .collect();
    let filtered_routing: Vec<&RoutingEvent> = snapshot
        .routing_events
        .iter()
        .enumerate()
        .filter(|(idx, r)| {
            let rv = snapshot.routing_versions.get(*idx).and_then(|v| v.as_deref());
            !is_eph(&r.project_root)
                && passes_time_filter(r.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(rv, v))
        })
        .map(|(_, r)| r)
        .collect();

    let gains_path = snapshot.telemetry_dir.join("gains.jsonl");
    build_gain_report_from_refs(
        gains_path.clone(),
        &GainQuery {
            project: proj_opt.map(str::to_string),
            unique: false,
            telemetry_path: Some(gains_path),
            drop_ephemeral: eff_hide_eph,
        },
        &filtered_gains,
        &filtered_errs,
        &filtered_routing,
        false,
    )
}

pub fn build_central_stats_json(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> String {
    build_central_stats_json_filtered_ext(
        snapshot,
        &StatsFilterExt { hide_ephemeral, ..StatsFilterExt::default() },
    )
}

pub fn build_central_stats_json_filtered(
    snapshot: &CentralTelemetrySnapshot,
    filter: &StatsFilter,
) -> String {
    build_central_stats_json_filtered_ext(snapshot, &StatsFilterExt::from(filter))
}

pub fn build_central_stats_json_filtered_ext(
    snapshot: &CentralTelemetrySnapshot,
    filter: &StatsFilterExt,
) -> String {
    let proj_opt = filter.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let ver_opt = filter.version.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let p_filter = ProblemFilter {
        project: proj_opt.map(str::to_string),
        hide_ephemeral: filter.hide_ephemeral,
        window_ms: filter.window_ms,
        ..ProblemFilter::default()
    };
    let p_opts = ProblemQueryOptions {
        version: ver_opt.map(str::to_string),
        since_ms: filter.since_ms,
        category: None,
    };
    let list = query_problems_without_projects(snapshot, &p_filter, &p_opts);
    let projects = list_projects_filtered(snapshot, filter.hide_ephemeral, ver_opt, filter.window_ms, filter.since_ms);
    let avail_versions = available_versions(snapshot);

    let mut cat_map: BTreeMap<(String, ProblemKind), CategoryCount> = BTreeMap::new();
    for p in &list.problems {
        let e = cat_map.entry((p.category.clone(), p.kind)).or_insert(CategoryCount {
            category: p.category.clone(), kind: p.kind, problems: 0, occurrences: 0, wasted_tokens: 0,
        });
        e.problems += 1;
        e.occurrences += p.occurrences;
        e.wasted_tokens += p.wasted_tokens;
    }
    let mut top_cats: Vec<CategoryCount> = cat_map.into_values().collect();
    top_cats.sort_by(|a, b| b.occurrences.cmp(&a.occurrences).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)));

    let has_extra = proj_opt.is_some() || ver_opt.is_some() || filter.window_ms.is_some() || filter.since_ms.is_some();
    let owned_gain;
    let active_gain: &FullGainReport = if has_extra {
        owned_gain = build_gain_report_filtered_ext(snapshot, filter);
        &owned_gain
    } else if filter.hide_ephemeral {
        &snapshot.gain_report_clean
    } else {
        owned_gain = (*snapshot.gain_report_all()).clone();
        &owned_gain
    };

    // Detect mixing of legacy pre-v0.9.60 unversioned rows with v0.9.60+ rows in active scope.
    let eff_hide_eph = filter.hide_ephemeral
        && proj_opt.is_none_or(|pf| is_explicit_project_path_query(pf) && !is_ephemeral_path(Path::new(pf)));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let explicit_matcher = proj_opt.filter(|pf| is_explicit_project_path_query(pf)).map(|pf| ExplicitPathMatcher::new(pf, &cwd));
    let mut ephem_memo: HashMap<&str, bool> = HashMap::new();
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let mut canon_memo: HashMap<&str, String> = HashMap::new();
    let mut hit_memo: HashMap<&str, bool> = HashMap::new();
    let pf_canon = proj_opt.map(|pf| canonical_repo_root(pf, None, &mut repo_memo));
    let (mut legacy_rows, mut modern_rows) = (0usize, 0usize);
    for e in snapshot.gains_events.iter() {
        if eff_hide_eph && !e.project_root.is_empty()
            && *ephem_memo.entry(e.project_root.as_str()).or_insert_with(|| is_ephemeral_path(Path::new(&e.project_root)))
        {
            continue;
        }
        if !passes_time_filter(e.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms) { continue; }
        if let Some(vf) = ver_opt && !version_matches(e.aice_version.as_deref(), vf) { continue; }
        if let Some(pf) = proj_opt {
            let hit = if let Some(ref em) = explicit_matcher {
                *hit_memo.entry(e.project_root.as_str()).or_insert_with(|| {
                    em.matches(&e.project_root, &mut canon_memo)
                        || pf_canon.as_deref() == Some(canonical_repo_root(&e.project_root, None, &mut repo_memo).as_str())
                })
            } else {
                let cr = canonical_repo_root(&e.project_root, None, &mut repo_memo);
                matches_bare_name(&cr, &e.project_name, pf)
            };
            if !hit { continue; }
        }
        if e.aice_version.as_deref().is_none_or(|v| v.trim().is_empty()) { legacy_rows += 1; } else { modern_rows += 1; }
    }
    let legacy_mix_warn = build_legacy_mix_warning_counts(legacy_rows, modern_rows);

    let top_problems: Vec<_> = list.problems.iter().take(5).cloned().collect();
    let mut out = String::from("{\"globalGain\":");
    out.push_str(gain_report_to_json_with_problems(active_gain, &list.counts, &top_problems).trim());
    out.push_str(",\"honestDistribution\":");
    crate::economics_dist::write_honest_distribution(&active_gain.economics.honest_distribution, "", &mut out);
    out.push_str(",\"historyCoverage\":");
    crate::system_health::write_history_coverage_json(&snapshot.history_coverage, &mut out);
    let _ = write!(out, ",\"legacyRowCount\":{legacy_rows},\"modernRowCount\":{modern_rows},\"legacyMixWarning\":");
    match legacy_mix_warn.as_deref() {
        Some(w) => escape_json_str(w, &mut out),
        None => out.push_str("null"),
    }
    out.push_str(",\"systemHealth\":");
    crate::system_health::write_system_health_json(&snapshot.system_health, &mut out);
    out.push_str(",\"routing\":");
    write_routing_stats(&active_gain.routing_stats, "", &mut out);
    out.push_str(",\"problemCounts\":");
    write_problem_counts(&list.counts, &mut out);
    let _ = write!(out, ",\"benignErrorsExcluded\":{},\"ephemeralExcluded\":", snapshot.history_coverage.benign_errors_excluded);
    write_ephemeral_excluded_json(&snapshot.ephemeral_excluded, &mut out);
    out.push_str(",\"availableVersions\":");
    push_str_array(&avail_versions, &mut out);
    let _ = write!(out, ",\"totalCategories\":{},\"topCategories\":[", top_cats.len());
    for (i, c) in top_cats.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_category(c, &mut out);
    }
    let mut matching_anomalies = Vec::new();
    for a in snapshot.anomalies.iter() {
        if eff_hide_eph && !a.project_root.is_empty()
            && *ephem_memo.entry(a.project_root.as_str()).or_insert_with(|| {
                let c = canonical_repo_root(&a.project_root, None, &mut repo_memo);
                is_raw_or_canon_ephemeral(&a.project_root, &c)
            })
        {
            continue;
        }
        if !passes_time_filter(a.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms) { continue; }
        if let Some(vf) = ver_opt && !version_matches(a.aice_version.as_deref(), vf) { continue; }
        if let Some(pf) = proj_opt {
            let hit = if let Some(ref em) = explicit_matcher {
                *hit_memo.entry(a.project_root.as_str()).or_insert_with(|| {
                    em.matches(&a.project_root, &mut canon_memo)
                        || pf_canon.as_deref() == Some(canonical_repo_root(&a.project_root, None, &mut repo_memo).as_str())
                })
            } else {
                let cr = canonical_repo_root(&a.project_root, None, &mut repo_memo);
                matches_bare_name(&cr, "", pf)
            };
            if !hit { continue; }
        }
        matching_anomalies.push(a);
    }
    let _ = write!(out, "],\"totalAnomalies\":{},\"anomalies\":[", matching_anomalies.len());
    for (i, a) in matching_anomalies.iter().enumerate() {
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
