use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::env::{is_ephemeral_path, is_raw_or_canon_ephemeral};
use crate::problems::{CentralTelemetrySnapshot, GroupedProblem};
use crate::problems_filter_ext::{disambiguate_project_overviews, version_matches};
use crate::problems_query::{query_problems_without_projects, summarize_group};
use crate::problems_scope::{ProblemQueryOptions, StatsFilterExt};
use crate::problems_stats_json::{build_gain_report_filtered_ext, passes_time_filter};
use crate::problems_types::{
    CategoryCount, ProblemFilter, ProblemKind, ProblemOccurrence, ProblemStatus,
    ProjectDetailReport, ProjectOverview,
};
use crate::project_filter::{canonical_root_str, normalize_root};
use crate::project_rollup::canonical_repo_root;
use crate::routing::compute_routing_stats_refs;

pub fn list_projects(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> Vec<ProjectOverview> {
    list_projects_filtered(snapshot, hide_ephemeral, None, None, None)
}

pub fn list_projects_filtered(
    snapshot: &CentralTelemetrySnapshot,
    hide_ephemeral: bool,
    version: Option<&str>,
    window_ms: Option<u64>,
    since_ms: Option<u64>,
) -> Vec<ProjectOverview> {
    let ver_opt = version.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let has_scope = ver_opt.is_some() || window_ms.is_some() || since_ms.is_some();
    let owned_gain;
    let gain_all_holder;
    let gain_src = if has_scope {
        owned_gain = build_gain_report_filtered_ext(
            snapshot,
            &StatsFilterExt {
                hide_ephemeral,
                project: None,
                version: ver_opt.map(str::to_string),
                window_ms,
                since_ms,
            },
        );
        &owned_gain
    } else if hide_ephemeral {
        snapshot.gain_report_clean.as_ref()
    } else {
        gain_all_holder = snapshot.gain_report_all();
        gain_all_holder.as_ref()
    };

    let mut map: BTreeMap<String, ProjectOverview> = BTreeMap::new();
    for p in &gain_src.projects {
        if hide_ephemeral && is_ephemeral_path(Path::new(&p.project_root)) { continue; }
        let key = normalize_root(&p.project_root);
        map.entry(key.clone()).or_insert(ProjectOverview {
            project_root: key,
            project_name: p.project_name.clone(),
            open_problems: 0,
            regressed_problems: 0,
            solved_problems: 0,
            repeating_problems: 0,
            total_occurrences: 0,
            total_calls: p.calls,
            net_saved_tokens: p.economics.net_end_to_end_saved_cl100k,
            fallback_ops: p.routing_stats.fallback_ops,
        });
    }

    let mut ephem_memo: HashMap<&str, bool> = HashMap::new();
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let mut by_proj: BTreeMap<String, Vec<(&GroupedProblem, Vec<&ProblemOccurrence>)>> = BTreeMap::new();
    for g in snapshot.grouped.iter() {
        let mut grouped_occ: HashMap<&str, Vec<&ProblemOccurrence>> = HashMap::new();
        for o in &g.occurrences {
            if o.project_root.is_empty() { continue; }
            if !passes_time_filter(o.timestamp_ms, snapshot.now_ms, window_ms, since_ms) { continue; }
            if let Some(vf) = ver_opt && !version_matches(o.aice_version.as_deref(), vf) { continue; }
            if hide_ephemeral {
                let is_eph = *ephem_memo
                    .entry(o.project_root.as_str())
                    .or_insert_with(|| is_ephemeral_path(Path::new(&o.project_root)));
                if is_eph { continue; }
            }
            grouped_occ.entry(o.project_root.as_str()).or_default().push(o);
        }
        let mut merged_norm: BTreeMap<String, Vec<&ProblemOccurrence>> = BTreeMap::new();
        for (raw_r, list) in grouped_occ {
            let nr = if is_ephemeral_path(Path::new(raw_r)) {
                normalize_root(raw_r)
            } else {
                canonical_repo_root(raw_r, None, &mut repo_memo)
            };
            if hide_ephemeral && is_raw_or_canon_ephemeral(raw_r, &nr) { continue; }
            merged_norm.entry(nr).or_default().extend(list);
        }
        for (root, list) in merged_norm {
            by_proj.entry(root).or_default().push((g, list));
        }
    }

    for (root, entries) in by_proj {
        let pname = Path::new(&root)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| entries.first().and_then(|(_, l)| l.first()).map(|o| o.project_name.clone()))
            .unwrap_or_else(|| "root".to_string());
        let ov = map.entry(root.clone()).or_insert(ProjectOverview {
            project_root: root,
            project_name: pname,
            open_problems: 0,
            regressed_problems: 0,
            solved_problems: 0,
            repeating_problems: 0,
            total_occurrences: 0,
            total_calls: 0,
            net_saved_tokens: 0,
            fallback_ops: 0,
        });
        for (g, list) in entries {
            let sum = summarize_group(g, &list, snapshot.state.states.get(&g.fingerprint), snapshot.now_ms);
            if sum.status == ProblemStatus::Open { ov.open_problems += 1; } else { ov.solved_problems += 1; }
            if sum.regressed { ov.regressed_problems += 1; }
            if sum.occurrences >= 2 { ov.repeating_problems += 1; }
            ov.total_occurrences += sum.occurrences;
        }
    }

    let mut out: Vec<ProjectOverview> = map.values().cloned().collect();
    disambiguate_project_overviews(&mut out);
    out.sort_by(|a, b| {
        b.regressed_problems
            .cmp(&a.regressed_problems)
            .then_with(|| b.open_problems.cmp(&a.open_problems))
            .then_with(|| b.total_occurrences.cmp(&a.total_occurrences))
            .then_with(|| b.total_calls.cmp(&a.total_calls))
    });
    out
}

pub fn get_project_detail(snapshot: &CentralTelemetrySnapshot, root: &str) -> Option<ProjectDetailReport> {
    let target_is_ephem = !root.is_empty() && is_ephemeral_path(Path::new(root));
    get_project_detail_filtered(snapshot, root, !target_is_ephem, None, None, None)
}

pub fn get_project_detail_filtered(
    snapshot: &CentralTelemetrySnapshot,
    root: &str,
    hide_ephemeral: bool,
    version: Option<&str>,
    window_ms: Option<u64>,
    since_ms: Option<u64>,
) -> Option<ProjectDetailReport> {
    let ver_opt = version.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let target_canon = canonical_repo_root(root, None, &mut repo_memo);
    let target_is_ephem = !root.is_empty() && is_ephemeral_path(Path::new(&target_canon));
    let eff_hide = hide_ephemeral && !target_is_ephem;

    let mut projects = list_projects_filtered(snapshot, eff_hide, ver_opt, window_ms, since_ms);
    let find_ov = |list: &mut Vec<ProjectOverview>, memo: &mut HashMap<String, String>| -> Option<ProjectOverview> {
        let pos = list.iter().position(|p| {
            let c = canonical_repo_root(&p.project_root, None, memo);
            c == target_canon
                || canonical_root_str(&p.project_root) == canonical_root_str(root)
                || p.project_name.eq_ignore_ascii_case(root)
        })?;
        Some(list.swap_remove(pos))
    };
    let overview = match find_ov(&mut projects, &mut repo_memo) {
        Some(ov) => ov,
        None if eff_hide => {
            let mut all_p = list_projects_filtered(snapshot, false, ver_opt, window_ms, since_ms);
            find_ov(&mut all_p, &mut repo_memo)?
        }
        None => return None,
    };

    let resp = query_problems_without_projects(
        snapshot,
        &ProblemFilter {
            project: Some(overview.project_root.clone()),
            hide_ephemeral: eff_hide,
            window_ms,
            ..ProblemFilter::default()
        },
        &ProblemQueryOptions {
            version: ver_opt.map(str::to_string),
            since_ms,
            category: None,
        },
    );
    let mut causes: BTreeMap<(String, ProblemKind), CategoryCount> = BTreeMap::new();
    for p in &resp.problems {
        let e = causes.entry((p.category.clone(), p.kind)).or_insert(CategoryCount {
            category: p.category.clone(), kind: p.kind, problems: 0, occurrences: 0, wasted_tokens: 0,
        });
        e.problems += 1;
        e.occurrences += p.occurrences;
        e.wasted_tokens += p.wasted_tokens;
    }
    let mut top_causes: Vec<CategoryCount> = causes.into_values().collect();
    top_causes.sort_by(|a, b| b.occurrences.cmp(&a.occurrences).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)));

    let ov_canon = canonical_repo_root(&overview.project_root, None, &mut repo_memo);
    let mut matching_gains = Vec::new();
    for e in snapshot.gains_events.iter() {
        if !passes_time_filter(e.timestamp_ms, snapshot.now_ms, window_ms, since_ms) { continue; }
        if let Some(vf) = ver_opt && !version_matches(e.aice_version.as_deref(), vf) { continue; }
        if canonical_repo_root(&e.project_root, None, &mut repo_memo) == ov_canon {
            matching_gains.push(e);
        }
    }
    let mut matching_routing = Vec::new();
    for (idx, e) in snapshot.routing_events.iter().enumerate() {
        if !passes_time_filter(e.timestamp_ms, snapshot.now_ms, window_ms, since_ms) { continue; }
        let rv = snapshot.routing_versions.get(idx).and_then(|v| v.as_deref());
        if let Some(vf) = ver_opt && !version_matches(rv, vf) { continue; }
        if canonical_repo_root(&e.project_root, None, &mut repo_memo) == ov_canon {
            matching_routing.push(e);
        }
    }
    let routing = compute_routing_stats_refs(matching_gains.into_iter(), matching_routing.into_iter());
    let gain_filtered;
    let gain_all_holder;
    let gain_src = if ver_opt.is_some() || window_ms.is_some() || since_ms.is_some() {
        gain_filtered = build_gain_report_filtered_ext(
            snapshot,
            &StatsFilterExt {
                hide_ephemeral: eff_hide,
                project: Some(overview.project_root.clone()),
                version: ver_opt.map(str::to_string),
                window_ms,
                since_ms,
            },
        );
        &gain_filtered
    } else if !eff_hide {
        gain_all_holder = snapshot.gain_report_all();
        gain_all_holder.as_ref()
    } else {
        snapshot.gain_report_clean.as_ref()
    };
    let gain = gain_src
        .projects
        .iter()
        .find(|p| canonical_repo_root(&p.project_root, None, &mut repo_memo) == ov_canon)
        .cloned();
    Some(ProjectDetailReport { overview, problems: resp.problems, top_causes, routing, gain })
}
