use std::collections::BTreeMap;
use std::path::Path;

use crate::env::is_ephemeral_path;
use crate::problems::{CentralTelemetrySnapshot, GroupedProblem};
use crate::problems_query::{query_problems, summarize_group};
use crate::problems_types::{
    CategoryCount, ProblemFilter, ProblemKind, ProblemOccurrence, ProblemStatus,
    ProjectDetailReport, ProjectOverview,
};
use crate::project_filter::{canonical_root_str, normalize_root};
use crate::routing::compute_routing_stats;

pub fn list_projects(snapshot: &CentralTelemetrySnapshot, hide_ephemeral: bool) -> Vec<ProjectOverview> {
    let mut map: BTreeMap<String, ProjectOverview> = BTreeMap::new();
    for p in &snapshot.gain_report.projects {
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
    let mut by_proj: BTreeMap<String, Vec<(&GroupedProblem, Vec<&ProblemOccurrence>)>> = BTreeMap::new();
    for g in snapshot.grouped.iter() {
        let mut grouped_occ: BTreeMap<String, Vec<&ProblemOccurrence>> = BTreeMap::new();
        for o in &g.occurrences {
            if o.project_root.is_empty() || (hide_ephemeral && is_ephemeral_path(Path::new(&o.project_root))) {
                continue;
            }
            grouped_occ.entry(normalize_root(&o.project_root)).or_default().push(o);
        }
        for (root, list) in grouped_occ {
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
    let mut out: Vec<ProjectOverview> = map.into_values().collect();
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
    let projects = list_projects(snapshot, false);
    let overview = projects
        .into_iter()
        .find(|p| canonical_root_str(&p.project_root) == target_canon || p.project_name.eq_ignore_ascii_case(root))?;
    let resp = query_problems(
        snapshot,
        &ProblemFilter { project: Some(overview.project_root.clone()), hide_ephemeral: false, ..ProblemFilter::default() },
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
    let pevs: Vec<_> = snapshot.gains_events.iter().filter(|e| canonical_root_str(&e.project_root) == ov_canon).cloned().collect();
    let revs: Vec<_> = snapshot.routing_events.iter().filter(|e| canonical_root_str(&e.project_root) == ov_canon).cloned().collect();
    let routing = compute_routing_stats(&pevs, &revs);
    let gain = snapshot.gain_report.projects.iter().find(|p| canonical_root_str(&p.project_root) == ov_canon).cloned();
    Some(ProjectDetailReport { overview, problems: resp.problems, top_causes, routing, gain })
}
