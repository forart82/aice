use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::env::is_ephemeral_path;
use crate::error_norm::problem_id_from_fingerprint;
use crate::patterns::RawProblemEvent;
use crate::problems::{CentralTelemetrySnapshot, GroupedProblem};
use crate::problems_projects::list_projects;
use crate::problems_types::{
    AffectedFileCount, ProblemCounts, ProblemDetail, ProblemFilter, ProblemKind,
    ProblemOccurrence, ProblemSort, ProblemStatus, ProblemSummary, ProblemsFacets,
    ProblemsListResponse, SessionAnomaly,
};
use crate::project_filter::{
    disambiguate_bare_project_filter, matches_project_with_disambiguated, normalize_root,
};
use crate::triage_store::{ProblemsStateFile, StoredProblemState, count_regression_events};

const DAY_MS: u64 = 86_400_000;
const SEVEN_DAYS_MS: u64 = 7 * DAY_MS;
const MAX_DETAIL_OCCURRENCES: usize = 50;
const MAX_PAGED_DETAIL_LIMIT: usize = 500;

pub(crate) fn compute_session_anomalies(mut cands: Vec<(SessionAnomaly, u64)>) -> Vec<(SessionAnomaly, u64)> {
    if cands.is_empty() { return Vec::new(); }
    cands.sort_by(|(a, _), (b, _)| {
        b.turns_per_file.partial_cmp(&a.turns_per_file).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.reads_per_file.partial_cmp(&a.reads_per_file).unwrap_or(std::cmp::Ordering::Equal))
    });
    let top_n = ((cands.len() as f64) * 0.05).ceil() as usize;
    let eligible_top = cands.len() >= 10;
    cands
        .into_iter()
        .enumerate()
        .filter(|(i, (s, _))| (eligible_top && *i < top_n.max(1)) || s.turns_per_file > 8.0 || s.reads_per_file > 10.0)
        .map(|(_, item)| item)
        .collect()
}

pub(crate) fn build_grouped_problems(
    raw: Vec<RawProblemEvent>,
    state: &ProblemsStateFile,
) -> Vec<GroupedProblem> {
    let mut map: BTreeMap<String, GroupedProblem> = BTreeMap::new();
    for ev in raw {
        let entry = map.entry(ev.fingerprint.clone()).or_insert_with(|| GroupedProblem {
            id: problem_id_from_fingerprint(&ev.fingerprint),
            fingerprint: ev.fingerprint,
            title: ev.title,
            category: ev.category,
            kind: ev.kind,
            occurrences: Vec::new(),
        });
        entry.occurrences.push(ev.occurrence);
    }
    for m in &state.manual {
        let entry = map.entry(m.fingerprint.clone()).or_insert_with(|| GroupedProblem {
            id: m.id.clone(), fingerprint: m.fingerprint.clone(), title: m.title.clone(),
            category: m.category.clone(), kind: ProblemKind::Manual, occurrences: Vec::new(),
        });
        entry.occurrences.push(ProblemOccurrence {
            timestamp_ms: m.created_at_ms, project_root: m.project_root.clone(),
            project_name: m.project_name.clone(), file_path: m.file_path.clone(),
            operation: m.operation.clone(), surface: m.surface.clone(),
            agent: "manual".to_string(), aice_version: Some(m.aice_version.clone()),
            wasted_tokens: 0, extra_turns: 0, message: m.description.clone(), turn_replay: Vec::new(),
        });
    }
    map.into_values().collect()
}

pub(crate) fn summarize_group(
    g: &GroupedProblem,
    occs: &[&ProblemOccurrence],
    stored: Option<&StoredProblemState>,
    now_ms: u64,
) -> ProblemSummary {
    let mut first_seen = u64::MAX;
    let mut last_seen = 0u64;
    let (mut extra_turns, mut wasted) = (0usize, 0usize);
    let (mut projects, mut proj_names, mut surfaces, mut ops, mut agents, mut versions) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut trend_7d = [0usize; 7];
    for o in occs {
        if o.timestamp_ms > 0 {
            first_seen = first_seen.min(o.timestamp_ms);
            last_seen = last_seen.max(o.timestamp_ms);
            if now_ms >= o.timestamp_ms && now_ms - o.timestamp_ms < SEVEN_DAYS_MS {
                let days_ago = ((now_ms - o.timestamp_ms) / DAY_MS).min(6) as usize;
                trend_7d[6 - days_ago] += 1;
            }
        }
        extra_turns = extra_turns.saturating_add(o.extra_turns);
        wasted = wasted.saturating_add(o.wasted_tokens);
        if !o.project_root.is_empty() { projects.insert(normalize_root(&o.project_root)); }
        if !o.project_name.is_empty() { proj_names.insert(o.project_name.clone()); }
        if !o.surface.is_empty() { surfaces.insert(o.surface.clone()); }
        if !o.operation.is_empty() { ops.insert(o.operation.clone()); }
        if !o.agent.is_empty() { agents.insert(o.agent.clone()); }
        if let Some(ref v) = o.aice_version { versions.insert(v.clone()); }
    }
    if first_seen == u64::MAX { first_seen = 0; }
    let (status, regressed, regression_count, solved_at_ms, fixed_in_version, fixed_commit, resolution_note) =
        match stored {
            Some(st) => {
                let reg_hits = count_regression_events(
                    st,
                    occs.iter().map(|o| (o.timestamp_ms, o.aice_version.as_deref())),
                );
                let is_reg = st.status == ProblemStatus::Solved && reg_hits > 0;
                let eff_status = if is_reg { ProblemStatus::Open } else { st.status };
                let eff_count = if is_reg { reg_hits.max(st.regression_count).max(1) } else { st.regression_count };
                (eff_status, is_reg, eff_count, st.solved_at_ms, st.fixed_in_version.clone(), st.fixed_commit.clone(), st.resolution_note.clone())
            }
            None => (ProblemStatus::Open, false, 0, None, None, None, None),
        };
    ProblemSummary {
        id: g.id.clone(),
        fingerprint: g.fingerprint.clone(),
        title: g.title.clone(),
        category: g.category.clone(),
        kind: g.kind,
        status,
        regressed,
        regression_count,
        occurrences: occs.len(),
        extra_turns_est: extra_turns,
        wasted_tokens: wasted,
        first_seen_ms: first_seen,
        last_seen_ms: last_seen,
        projects: projects.into_iter().collect(),
        project_names: proj_names.into_iter().collect(),
        surfaces: surfaces.into_iter().collect(),
        operations: ops.into_iter().collect(),
        agents: agents.into_iter().collect(),
        versions_seen: versions.into_iter().collect(),
        solved_at_ms,
        fixed_in_version,
        fixed_commit,
        resolution_note,
        trend_7d,
    }
}

fn matches_occ_filter(
    o: &ProblemOccurrence,
    f: &ProblemFilter,
    proj_filter: Option<&str>,
    cwd: &Path,
    disambig: Option<&str>,
    now_ms: u64,
) -> bool {
    if f.hide_ephemeral && !o.project_root.is_empty() && is_ephemeral_path(Path::new(&o.project_root)) {
        return false;
    }
    if let Some(pf) = proj_filter
        && !matches_project_with_disambiguated(&o.project_root, &o.project_name, pf, cwd, disambig)
    {
        return false;
    }
    if let Some(win) = f.window_ms
        && (o.timestamp_ms == 0 || now_ms.saturating_sub(o.timestamp_ms) > win)
    {
        return false;
    }
    if let Some(ref s) = f.surface && !s.is_empty() && !o.surface.eq_ignore_ascii_case(s) { return false; }
    if let Some(ref op) = f.operation && !op.is_empty() && !o.operation.eq_ignore_ascii_case(op) { return false; }
    if let Some(ref ag) = f.agent && !ag.is_empty() && !o.agent.eq_ignore_ascii_case(ag) { return false; }
    true
}

pub fn query_problems(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter) -> ProblemsListResponse {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let proj_filter = filter.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let disambig = proj_filter.and_then(|pf| {
        let iter = snapshot.grouped.iter().flat_map(|g| {
            g.occurrences.iter().map(|o| (o.project_root.as_str(), o.project_name.as_str(), o.timestamp_ms))
        });
        disambiguate_bare_project_filter(pf, &cwd, iter)
    });
    let q_lower = filter.query.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let mut all_facets = ProblemsFacets::default();
    let (mut sf, mut opf, mut agf) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut counts = ProblemCounts::default();
    let mut matched = Vec::new();

    for g in snapshot.grouped.iter() {
        let occs: Vec<&ProblemOccurrence> = g
            .occurrences
            .iter()
            .filter(|o| matches_occ_filter(o, filter, proj_filter, &cwd, disambig.as_deref(), snapshot.now_ms))
            .collect();
        if occs.is_empty() { continue; }
        let sum = summarize_group(g, &occs, snapshot.state.states.get(&g.fingerprint), snapshot.now_ms);
        for s in &sum.surfaces { sf.insert(s.clone()); }
        for o in &sum.operations { opf.insert(o.clone()); }
        for a in &sum.agents { agf.insert(a.clone()); }
        if sum.status == ProblemStatus::Open { counts.open += 1; } else { counts.solved += 1; }
        if sum.regressed { counts.regressed += 1; }
        if sum.occurrences >= 2 { counts.repeating += 1; }
        match sum.kind {
            ProblemKind::Error => counts.errors += 1,
            ProblemKind::SilentPattern => counts.silent_patterns += 1,
            ProblemKind::Manual => counts.manual += 1,
        }
        counts.occurrences_7d += sum.trend_7d.iter().sum::<usize>();
        if filter.status.is_some_and(|st| sum.status != st) { continue; }
        if filter.kind.is_some_and(|k| sum.kind != k) { continue; }
        if filter.regressed.is_some_and(|r| sum.regressed != r) { continue; }
        if filter.repeating.is_some_and(|rep| (sum.occurrences >= 2) != rep) { continue; }
        if let Some(ref q) = q_lower {
            let hit = sum.title.to_ascii_lowercase().contains(q)
                || sum.category.to_ascii_lowercase().contains(q)
                || sum.fingerprint.to_ascii_lowercase().contains(q)
                || occs.iter().any(|o| o.message.to_ascii_lowercase().contains(q) || o.file_path.to_ascii_lowercase().contains(q));
            if !hit { continue; }
        }
        matched.push(sum);
    }
    sort_summaries(&mut matched, filter.sort);
    all_facets.surfaces = sf.into_iter().collect();
    all_facets.operations = opf.into_iter().collect();
    all_facets.agents = agf.into_iter().collect();
    ProblemsListResponse {
        counts,
        projects: list_projects(snapshot, filter.hide_ephemeral),
        facets: all_facets,
        problems: matched,
        history_coverage: snapshot.history_coverage.clone(),
        system_health: snapshot.system_health.clone(),
    }
}

fn sort_summaries(items: &mut [ProblemSummary], sort: ProblemSort) {
    items.sort_by(|a, b| match sort {
        ProblemSort::OpenFirst => (a.status != ProblemStatus::Open)
            .cmp(&(b.status != ProblemStatus::Open))
            .then_with(|| b.regressed.cmp(&a.regressed))
            .then_with(|| b.occurrences.cmp(&a.occurrences))
            .then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens))
            .then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Recurrence => b.occurrences.cmp(&a.occurrences).then_with(|| b.regressed.cmp(&a.regressed)).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)).then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Wasted => b.wasted_tokens.cmp(&a.wasted_tokens).then_with(|| b.occurrences.cmp(&a.occurrences)).then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Recent => b.last_seen_ms.cmp(&a.last_seen_ms).then_with(|| b.occurrences.cmp(&a.occurrences)),
    });
}

pub fn get_problem_detail(snapshot: &CentralTelemetrySnapshot, id: &str) -> Option<ProblemDetail> {
    get_problem_detail_paged(snapshot, id, None, 0, MAX_DETAIL_OCCURRENCES)
}

pub fn get_problem_detail_paged(
    snapshot: &CentralTelemetrySnapshot,
    id: &str,
    filter: Option<&ProblemFilter>,
    offset: usize,
    limit: usize,
) -> Option<ProblemDetail> {
    let g = snapshot.grouped.iter().find(|x| x.id == id || x.fingerprint == id)?;
    let eff_limit = if limit == 0 { MAX_DETAIL_OCCURRENCES } else { limit.min(MAX_PAGED_DETAIL_LIMIT) };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let proj_filter = filter.and_then(|f| f.project.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let disambig = proj_filter.and_then(|pf| {
        let iter = snapshot.grouped.iter().flat_map(|gr| {
            gr.occurrences.iter().map(|o| (o.project_root.as_str(), o.project_name.as_str(), o.timestamp_ms))
        });
        disambiguate_bare_project_filter(pf, &cwd, iter)
    });
    let mut occs: Vec<&ProblemOccurrence> = g
        .occurrences
        .iter()
        .filter(|o| filter.is_none_or(|f| matches_occ_filter(o, f, proj_filter, &cwd, disambig.as_deref(), snapshot.now_ms)))
        .collect();
    occs.sort_by_key(|o| std::cmp::Reverse(o.timestamp_ms));
    let total_occurrences = occs.len();
    let mut files: BTreeMap<String, usize> = BTreeMap::new();
    for o in &occs { *files.entry(o.file_path.clone()).or_insert(0) += 1; }
    let mut affected_files: Vec<AffectedFileCount> =
        files.into_iter().map(|(file, count)| AffectedFileCount { file, count }).collect();
    affected_files.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.file.cmp(&b.file)));
    affected_files.truncate(25);
    let summary = summarize_group(g, &occs, snapshot.state.states.get(&g.fingerprint), snapshot.now_ms);
    let recent_occurrences: Vec<ProblemOccurrence> =
        occs.into_iter().skip(offset).take(eff_limit).cloned().collect();
    let has_more = offset.saturating_add(recent_occurrences.len()) < total_occurrences;
    Some(ProblemDetail {
        summary, recent_occurrences, total_occurrences, offset, limit: eff_limit, has_more, affected_files,
    })
}
