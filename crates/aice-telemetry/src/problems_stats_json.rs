use std::collections::BTreeMap;
use std::path::Path;

use crate::env::is_ephemeral_path;
use crate::error_log::TelemetryErrorEvent;
use crate::gain_json::{gain_report_to_json_with_problems, write_routing_stats};
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_from_slices};
use crate::problems::{CentralTelemetrySnapshot, available_versions, list_projects};
use crate::problems_filter_ext::{ProblemQueryExtra, StatsFilter, version_matches};
use crate::problems_json::{
    push_str_array, write_anomaly, write_category, write_problem_counts, write_project_overview,
};
use crate::problems_query::query_problems_without_projects;
use crate::problems_types::{CategoryCount, ProblemFilter, ProblemKind};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

fn passes_time_filter(ts_ms: u64, now_ms: u64, window_ms: Option<u64>, since_ms: Option<u64>) -> bool {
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
    let has_extra = filter.version.is_some() || filter.window_ms.is_some() || filter.since_ms.is_some();
    if !has_extra {
        return if filter.hide_ephemeral {
            (*snapshot.gain_report_clean).clone()
        } else {
            (*snapshot.gain_report_all()).clone()
        };
    }
    let ver_f = filter.version.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let filtered_gains: Vec<TelemetryEvent> = snapshot
        .gains_events
        .iter()
        .filter(|e| {
            !(filter.hide_ephemeral && !e.project_root.is_empty() && is_ephemeral_path(Path::new(&e.project_root)))
                && passes_time_filter(e.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(e.aice_version.as_deref(), v))
        })
        .cloned()
        .collect();
    let filtered_errs: Vec<TelemetryErrorEvent> = snapshot
        .errors_events
        .iter()
        .filter(|e| {
            !(filter.hide_ephemeral && !e.project_root.is_empty() && is_ephemeral_path(Path::new(&e.project_root)))
                && passes_time_filter(e.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(e.aice_version.as_deref(), v))
        })
        .cloned()
        .collect();
    let filtered_routing: Vec<RoutingEvent> = snapshot
        .routing_events
        .iter()
        .enumerate()
        .filter(|(idx, r)| {
            let rv = snapshot.routing_versions.get(*idx).and_then(|v| v.as_deref());
            !(filter.hide_ephemeral && !r.project_root.is_empty() && is_ephemeral_path(Path::new(&r.project_root)))
                && passes_time_filter(r.timestamp_ms, snapshot.now_ms, filter.window_ms, filter.since_ms)
                && ver_f.is_none_or(|v| version_matches(rv, v))
        })
        .map(|(_, r)| r.clone())
        .collect();

    let gains_path = snapshot.telemetry_dir.join("gains.jsonl");
    build_gain_report_from_slices(
        gains_path.clone(),
        &GainQuery {
            project: None,
            unique: false,
            telemetry_path: Some(gains_path),
            drop_ephemeral: filter.hide_ephemeral,
        },
        &filtered_gains,
        &filtered_errs,
        &filtered_routing,
    )
}

pub fn build_central_stats_json(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> String {
    build_central_stats_json_filtered(
        snapshot,
        &StatsFilter {
            hide_ephemeral,
            ..StatsFilter::default()
        },
    )
}

pub fn build_central_stats_json_filtered(
    snapshot: &CentralTelemetrySnapshot,
    filter: &StatsFilter,
) -> String {
    let p_filter = ProblemFilter {
        hide_ephemeral: filter.hide_ephemeral,
        window_ms: filter.window_ms,
        ..ProblemFilter::default()
    };
    let p_extra = ProblemQueryExtra {
        version: filter.version.clone(),
        since_ms: filter.since_ms,
    };
    let list = query_problems_without_projects(snapshot, &p_filter, &p_extra);
    let projects = list_projects(snapshot, filter.hide_ephemeral);
    let avail_versions = available_versions(snapshot);

    let mut cat_map: BTreeMap<(String, ProblemKind), CategoryCount> = BTreeMap::new();
    for p in &list.problems {
        let e = cat_map
            .entry((p.category.clone(), p.kind))
            .or_insert(CategoryCount {
                category: p.category.clone(),
                kind: p.kind,
                problems: 0,
                occurrences: 0,
                wasted_tokens: 0,
            });
        e.problems += 1;
        e.occurrences += p.occurrences;
        e.wasted_tokens += p.wasted_tokens;
    }
    let mut top_cats: Vec<CategoryCount> = cat_map.into_values().collect();
    top_cats.sort_by(|a, b| {
        b.occurrences
            .cmp(&a.occurrences)
            .then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens))
    });

    let has_extra = filter.version.is_some() || filter.window_ms.is_some() || filter.since_ms.is_some();
    let owned_gain;
    let active_gain: &FullGainReport = if has_extra {
        owned_gain = build_gain_report_filtered(snapshot, filter);
        &owned_gain
    } else if filter.hide_ephemeral {
        &snapshot.gain_report_clean
    } else {
        owned_gain = (*snapshot.gain_report_all()).clone();
        &owned_gain
    };

    let top_problems: Vec<_> = list.problems.iter().take(5).cloned().collect();
    let mut out = String::from("{\"globalGain\":");
    out.push_str(gain_report_to_json_with_problems(active_gain, &list.counts, &top_problems).trim());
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
    out.push_str(",\"availableVersions\":");
    push_str_array(&avail_versions, &mut out);
    out.push_str(",\"topCategories\":[");
    for (i, c) in top_cats.iter().take(12).enumerate() {
        if i > 0 { out.push(','); }
        write_category(c, &mut out);
    }
    out.push_str("],\"anomalies\":[");
    for (i, a) in snapshot
        .anomalies
        .iter()
        .filter(|a| !filter.hide_ephemeral || a.project_root.is_empty() || !is_ephemeral_path(Path::new(&a.project_root)))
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
