use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::env::is_ephemeral_path;
use crate::problems::{CentralTelemetrySnapshot, GroupedProblem};
use crate::problems_filter_ext::{ProblemQueryExtra, disambiguate_project_overviews};
use crate::problems_query::{query_problems_without_projects, summarize_group};
use crate::problems_types::{
    CategoryCount, ProblemFilter, ProblemKind, ProblemOccurrence, ProblemStatus,
    ProjectDetailReport, ProjectOverview,
};
use crate::project_filter::{canonical_root_matches, canonical_root_str, normalize_root};
use crate::routing::compute_routing_stats_refs;

pub fn list_projects(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> Vec<ProjectOverview> {
    let mut map: BTreeMap<String, ProjectOverview> = BTreeMap::new();
    let gain_src = if hide_ephemeral {
        snapshot.gain_report_clean.as_ref()
    } else {
        // Use gain_report_all only when hide_ephemeral == false
        return list_projects_with_gain(snapshot, snapshot.gain_report_all().as_ref(), hide_ephemeral);
    };
    list_projects_inner(snapshot, gain_src, hide_ephemeral, &mut map)
}

fn list_projects_with_gain(
    snapshot: &CentralTelemetrySnapshot,
    gain_src: &crate::gain_report::FullGainReport,
    hide_ephemeral: bool,
) -> Vec<ProjectOverview> {
    let mut map: BTreeMap<String, ProjectOverview> = BTreeMap::new();
    list_projects_inner(snapshot, gain_src, hide_ephemeral, &mut map)
}

fn list_projects_inner(
    snapshot: &CentralTelemetrySnapshot,
    gain_src: &crate::gain_report::FullGainReport,
    hide_ephemeral: bool,
    map: &mut BTreeMap<String, ProjectOverview>,
) -> Vec<ProjectOverview> {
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
    let mut norm_memo: HashMap<&str, String> = HashMap::new();
    let mut by_proj: BTreeMap<String, Vec<(&GroupedProblem, Vec<&ProblemOccurrence>)>> = BTreeMap::new();
    for g in snapshot.grouped.iter() {
        let mut grouped_occ: HashMap<&str, Vec<&ProblemOccurrence>> = HashMap::new();
        for o in &g.occurrences {
            if o.project_root.is_empty() { continue; }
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
            let nr = norm_memo
                .entry(raw_r)
                .or_insert_with(|| normalize_root(raw_r))
                .clone();
            merged_norm.entry(nr).or_default().extend(list);
        }
        for (root, list) in merged_norm {
            by_proj.entry(root).or_default().push((g, list));
        }
    }
    for (root, entries) in by_proj {
        let pname = entries
            .first()
            .and_then(|(_, l)| l.first())
            .map(|o| o.project_name.clone())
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
    });
    out
}

pub fn get_project_detail(snapshot: &CentralTelemetrySnapshot, root: &str) -> Option<ProjectDetailReport> {
    let target_canon = canonical_root_str(root);
    let target_is_ephem = !root.is_empty() && is_ephemeral_path(Path::new(root));
    let mut projects = list_projects(snapshot, !target_is_ephem);
    let find_ov = |list: &mut Vec<ProjectOverview>| -> Option<ProjectOverview> {
        let mut memo: HashMap<String, String> = HashMap::new();
        let pos = list.iter().position(|p| {
            let c = memo
                .entry(p.project_root.clone())
                .or_insert_with(|| canonical_root_str(&p.project_root));
            *c == target_canon || p.project_name.eq_ignore_ascii_case(root)
        })?;
        Some(list.swap_remove(pos))
    };
    let overview = match find_ov(&mut projects) {
        Some(ov) => ov,
        None if !target_is_ephem => {
            let mut all_p = list_projects(snapshot, false);
            find_ov(&mut all_p)?
        }
        None => return None,
    };

    let resp = query_problems_without_projects(
        snapshot,
        &ProblemFilter { project: Some(overview.project_root.clone()), hide_ephemeral: false, ..ProblemFilter::default() },
        &ProblemQueryExtra::default(),
    );
    let mut causes: BTreeMap<(String, ProblemKind), CategoryCount> = BTreeMap::new();
    for p in &resp.problems {
        let e = causes.entry((p.category.clone(), p.kind)).or_insert(CategoryCount {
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
    let mut top_causes: Vec<CategoryCount> = causes.into_values().collect();
    top_causes.sort_by(|a, b| b.occurrences.cmp(&a.occurrences).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)));

    let ov_canon = canonical_root_str(&overview.project_root);
    let mut canon_memo: HashMap<&str, String> = HashMap::new();
    let mut matching_gains = Vec::new();
    for e in snapshot.gains_events.iter() {
        if canonical_root_matches(&e.project_root, &ov_canon, &mut canon_memo) {
            matching_gains.push(e);
        }
    }
    let mut matching_routing = Vec::new();
    for e in snapshot.routing_events.iter() {
        if canonical_root_matches(&e.project_root, &ov_canon, &mut canon_memo) {
            matching_routing.push(e);
        }
    }
    let routing = compute_routing_stats_refs(matching_gains.into_iter(), matching_routing.into_iter());
    let gain_all_holder;
    let gain_src = if !target_is_ephem && !is_ephemeral_path(Path::new(&overview.project_root)) {
        snapshot.gain_report_clean.as_ref()
    } else {
        gain_all_holder = snapshot.gain_report_all();
        gain_all_holder.as_ref()
    };
    let gain = gain_src
        .projects
        .iter()
        .find(|p| canonical_root_matches(&p.project_root, &ov_canon, &mut canon_memo))
        .cloned();
    Some(ProjectDetailReport { overview, problems: resp.problems, top_causes, routing, gain })
}
