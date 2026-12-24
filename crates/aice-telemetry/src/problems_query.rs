use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use crate::env::is_explicit_project_path_query;
use crate::error_norm::{category_slug, problem_id_from_fingerprint};
use crate::logs_types::ProblemDetailSearchOptions;
use crate::patterns::RawProblemEvent;
use crate::problems::{CentralTelemetrySnapshot, GroupedProblem};
pub(crate) use crate::problems_filter_ext::compute_session_anomalies;
use crate::problems_filter_ext::{
    OccFilterMemo, ProblemQueryExtra, count_scoped_benign_errors, disambiguate_project_labels,
    matches_occ_filter, sort_problem_summaries, sort_versions_desc,
};
use crate::problems_projects::list_projects_filtered;
use crate::problems_scope::ProblemQueryOptions;
use crate::problems_types::{
    AffectedFileCount, ProblemCounts, ProblemDetail, ProblemFilter, ProblemKind,
    ProblemOccurrence, ProblemStatus, ProblemSummary, ProblemsFacets, ProblemsListResponse,
};
use crate::project_filter::{ExplicitPathMatcher, disambiguate_bare_project_filter, normalize_root};
use crate::triage_store::{ProblemsStateFile, StoredProblemState, count_regression_events};

const DAY_MS: u64 = 86_400_000;
const SEVEN_DAYS_MS: u64 = 7 * DAY_MS;
const MAX_DETAIL_OCCURRENCES: usize = 50;
const MAX_PAGED_DETAIL_LIMIT: usize = 500;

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
    let mut proj_map: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_raw_roots: HashSet<&str> = HashSet::new();
    let (mut surfaces, mut ops, mut agents, mut versions) =
        (BTreeSet::<&str>::new(), BTreeSet::<&str>::new(), BTreeSet::<&str>::new(), BTreeSet::<&str>::new());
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
        if !o.project_root.is_empty() && seen_raw_roots.insert(o.project_root.as_str()) {
            let root_key = normalize_root(&o.project_root);
            proj_map.entry(root_key.clone()).or_insert_with(|| {
                if !o.project_name.is_empty() { o.project_name.clone() }
                else { Path::new(&root_key).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string() }
            });
        }
        if !o.surface.is_empty() { surfaces.insert(o.surface.as_str()); }
        if !o.operation.is_empty() { ops.insert(o.operation.as_str()); }
        if !o.agent.is_empty() { agents.insert(o.agent.as_str()); }
        if let Some(ref v) = o.aice_version { versions.insert(v.as_str()); }
    }
    if first_seen == u64::MAX { first_seen = 0; }
    let (projects, project_names) = disambiguate_project_labels(&proj_map);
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
        id: g.id.clone(), fingerprint: g.fingerprint.clone(), title: g.title.clone(),
        category: g.category.clone(), kind: g.kind, status, regressed, regression_count,
        occurrences: occs.len(), extra_turns_est: extra_turns, wasted_tokens: wasted,
        first_seen_ms: first_seen, last_seen_ms: last_seen, projects, project_names,
        surfaces: surfaces.into_iter().map(str::to_string).collect(), operations: ops.into_iter().map(str::to_string).collect(),
        agents: agents.into_iter().map(str::to_string).collect(), versions_seen: sort_versions_desc(versions.into_iter().map(str::to_string)),
        solved_at_ms, fixed_in_version, fixed_commit, resolution_note, trend_7d,
    }
}

pub fn query_problems(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter) -> ProblemsListResponse {
    query_problems_with_options(snapshot, filter, &ProblemQueryOptions::default())
}

pub fn query_problems_filtered(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter, extra: &ProblemQueryExtra) -> ProblemsListResponse {
    query_problems_with_options(snapshot, filter, &ProblemQueryOptions::from(extra))
}

pub fn query_problems_with_options(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter, opts: &ProblemQueryOptions) -> ProblemsListResponse {
    query_problems_inner(snapshot, filter, opts, true, true)
}

pub(crate) fn query_problems_without_projects(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter, opts: &ProblemQueryOptions) -> ProblemsListResponse {
    query_problems_inner(snapshot, filter, opts, false, true)
}

pub(crate) fn query_problems_for_project_detail(snapshot: &CentralTelemetrySnapshot, filter: &ProblemFilter, opts: &ProblemQueryOptions) -> Vec<ProblemSummary> {
    query_problems_inner(snapshot, filter, opts, false, false).problems
}

fn category_matches(cat: &str, filter_cat: &str) -> bool {
    let fc = filter_cat.trim();
    fc.is_empty() || fc.eq_ignore_ascii_case("all") || cat.eq_ignore_ascii_case(fc) || category_slug(cat) == category_slug(fc)
}

fn query_problems_inner(
    snapshot: &CentralTelemetrySnapshot,
    filter: &ProblemFilter,
    opts: &ProblemQueryOptions,
    include_projects: bool,
    include_meta: bool,
) -> ProblemsListResponse {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let proj_filter = filter.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let explicit_matcher = proj_filter
        .filter(|pf| is_explicit_project_path_query(pf))
        .map(|pf| ExplicitPathMatcher::new(pf, &cwd));
    let disambig = proj_filter.and_then(|pf| {
        if explicit_matcher.is_some() { return None; }
        let iter = snapshot.grouped.iter().flat_map(|g| {
            g.occurrences.iter().map(|o| (o.project_root.as_str(), o.project_name.as_str(), o.timestamp_ms))
        });
        disambiguate_bare_project_filter(pf, &cwd, iter)
    });
    let q_lower = filter.query.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let cat_filter = opts.category.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let (mut sf, mut opf, mut agf) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut counts = ProblemCounts::default();
    let mut matched = Vec::new();
    let mut occ_memo = OccFilterMemo::default();

    for g in snapshot.grouped.iter() {
        let occs: Vec<&ProblemOccurrence> = g
            .occurrences
            .iter()
            .filter(|o| matches_occ_filter(o, filter, Some(opts), proj_filter, explicit_matcher.as_ref(), disambig.as_deref(), snapshot.now_ms, &mut occ_memo))
            .collect();
        if occs.is_empty() { continue; }
        let sum = summarize_group(g, &occs, snapshot.state.states.get(&g.fingerprint), snapshot.now_ms);
        if include_meta {
            for s in &sum.surfaces { sf.insert(s.clone()); }
            for o in &sum.operations { opf.insert(o.clone()); }
            for a in &sum.agents { agf.insert(a.clone()); }
            if sum.status == ProblemStatus::Open { counts.open += 1; } else { counts.solved += 1; }
            if sum.regressed { counts.regressed += 1; }
            if sum.occurrences >= 2 { counts.repeating += 1; }
            match sum.kind {
                ProblemKind::Error => { counts.errors += 1; counts.error_occurrences += sum.occurrences; }
                ProblemKind::SilentPattern => { counts.silent_patterns += 1; counts.silent_occurrences += sum.occurrences; }
                ProblemKind::Manual => { counts.manual += 1; counts.manual_occurrences += sum.occurrences; }
            }
            counts.total_occurrences += sum.occurrences;
            counts.occurrences_7d += sum.trend_7d.iter().sum::<usize>();
        }
        if filter.status.is_some_and(|st| sum.status != st) { continue; }
        if filter.kind.is_some_and(|k| sum.kind != k) { continue; }
        if filter.regressed.is_some_and(|r| sum.regressed != r) { continue; }
        if filter.repeating.is_some_and(|rep| (sum.occurrences >= 2) != rep) { continue; }
        if let Some(cf) = cat_filter && !category_matches(&sum.category, cf) { continue; }
        if let Some(ref q) = q_lower {
            let hit = sum.title.to_ascii_lowercase().contains(q)
                || sum.category.to_ascii_lowercase().contains(q)
                || sum.fingerprint.to_ascii_lowercase().contains(q)
                || occs.iter().any(|o| o.message.to_ascii_lowercase().contains(q) || o.file_path.to_ascii_lowercase().contains(q));
            if !hit { continue; }
        }
        matched.push(sum);
    }
    sort_problem_summaries(&mut matched, filter.sort);
    let all_facets = ProblemsFacets {
        surfaces: sf.into_iter().collect(), operations: opf.into_iter().collect(), agents: agf.into_iter().collect(),
        versions: if include_meta { crate::problems::available_versions(snapshot) } else { Vec::new() },
    };
    let projects = if include_projects {
        list_projects_filtered(snapshot, filter.hide_ephemeral, opts.version.as_deref(), filter.window_ms, opts.since_ms)
    } else { Vec::new() };
    if include_meta {
        counts.benign_errors = count_scoped_benign_errors(snapshot, filter, opts, proj_filter, explicit_matcher.as_ref(), disambig.as_deref(), &mut occ_memo.canon);
    }
    ProblemsListResponse {
        counts, projects, facets: all_facets, problems: matched,
        history_coverage: snapshot.history_coverage.clone(), system_health: snapshot.system_health.clone(),
        ephemeral_excluded: snapshot.ephemeral_excluded.clone(),
    }
}

pub fn get_problem_detail(snapshot: &CentralTelemetrySnapshot, id: &str) -> Option<ProblemDetail> {
    get_problem_detail_with_options(snapshot, id, None, None, 0, MAX_DETAIL_OCCURRENCES)
}

pub fn get_problem_detail_paged(snapshot: &CentralTelemetrySnapshot, id: &str, filter: Option<&ProblemFilter>, offset: usize, limit: usize) -> Option<ProblemDetail> {
    get_problem_detail_with_options(snapshot, id, filter, None, offset, limit)
}

pub fn get_problem_detail_filtered(snapshot: &CentralTelemetrySnapshot, id: &str, filter: Option<&ProblemFilter>, extra: Option<&ProblemQueryExtra>, offset: usize, limit: usize) -> Option<ProblemDetail> {
    let opts = extra.map(ProblemQueryOptions::from);
    get_problem_detail_with_options(snapshot, id, filter, opts.as_ref(), offset, limit)
}

pub fn get_problem_detail_with_options(
    snapshot: &CentralTelemetrySnapshot, id: &str, filter: Option<&ProblemFilter>,
    opts: Option<&ProblemQueryOptions>, offset: usize, limit: usize,
) -> Option<ProblemDetail> {
    get_problem_detail_with_search(snapshot, id, filter, opts, &ProblemDetailSearchOptions::default(), offset, limit)
}

pub fn get_problem_detail_with_search(
    snapshot: &CentralTelemetrySnapshot, id: &str, filter: Option<&ProblemFilter>,
    opts: Option<&ProblemQueryOptions>, search: &ProblemDetailSearchOptions, offset: usize, limit: usize,
) -> Option<ProblemDetail> {
    let g = snapshot.grouped.iter().find(|x| x.id == id || x.fingerprint == id)?;
    let eff_limit = if limit == 0 { MAX_DETAIL_OCCURRENCES } else { limit.min(MAX_PAGED_DETAIL_LIMIT) };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let proj_filter = filter.and_then(|f| f.project.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let explicit_matcher = proj_filter.filter(|pf| is_explicit_project_path_query(pf)).map(|pf| ExplicitPathMatcher::new(pf, &cwd));
    let disambig = proj_filter.and_then(|pf| {
        if explicit_matcher.is_some() { return None; }
        let iter = snapshot.grouped.iter().flat_map(|gr| gr.occurrences.iter().map(|o| (o.project_root.as_str(), o.project_name.as_str(), o.timestamp_ms)));
        disambiguate_bare_project_filter(pf, &cwd, iter)
    });
    let mut occ_memo = OccFilterMemo::default();
    let default_f = ProblemFilter { hide_ephemeral: false, ..ProblemFilter::default() };
    let q_lower = search.query.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let mut occs: Vec<&ProblemOccurrence> = g.occurrences.iter().filter(|o| {
        let base_ok = match (filter, opts) {
            (Some(f), ex) => matches_occ_filter(o, f, ex, proj_filter, explicit_matcher.as_ref(), disambig.as_deref(), snapshot.now_ms, &mut occ_memo),
            (None, Some(ex)) => matches_occ_filter(o, &default_f, Some(ex), None, None, None, snapshot.now_ms, &mut occ_memo),
            (None, None) => true,
        };
        if !base_ok { return false; }
        q_lower.as_deref().is_none_or(|q| {
            o.message.to_ascii_lowercase().contains(q) || o.file_path.to_ascii_lowercase().contains(q)
                || o.project_root.to_ascii_lowercase().contains(q) || o.operation.to_ascii_lowercase().contains(q)
                || o.aice_version.as_deref().is_some_and(|v| v.to_ascii_lowercase().contains(q))
        })
    }).collect();
    if search.sort_oldest { occs.sort_by_key(|o| o.timestamp_ms); } else { occs.sort_by_key(|o| std::cmp::Reverse(o.timestamp_ms)); }
    let total_occurrences = occs.len();
    let mut files: BTreeMap<String, usize> = BTreeMap::new();
    for o in &occs { *files.entry(o.file_path.clone()).or_insert(0) += 1; }
    let mut affected_files: Vec<AffectedFileCount> = files.into_iter().map(|(file, count)| AffectedFileCount { file, count }).collect();
    affected_files.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.file.cmp(&b.file)));
    let total_affected_files = affected_files.len();
    let summary = summarize_group(g, &occs, snapshot.state.states.get(&g.fingerprint), snapshot.now_ms);
    let recent_occurrences: Vec<ProblemOccurrence> = occs.into_iter().skip(offset).take(eff_limit).cloned().collect();
    let has_more = offset.saturating_add(recent_occurrences.len()) < total_occurrences;
    Some(ProblemDetail { summary, recent_occurrences, total_occurrences, offset, limit: eff_limit, has_more, affected_files, total_affected_files })
}
