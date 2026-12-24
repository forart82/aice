use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use crate::error_norm::compare_semver;
use crate::problems_types::ProjectOverview;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemQueryExtra {
    pub version: Option<String>,
    pub since_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsFilter {
    pub hide_ephemeral: bool, pub version: Option<String>, pub window_ms: Option<u64>, pub since_ms: Option<u64>,
}

impl Default for StatsFilter {
    fn default() -> Self {
        Self { hide_ephemeral: true, version: None, window_ms: None, since_ms: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkSolveResult {
    pub solved_count: usize,
    pub skipped_active_count: usize,
    pub skipped_shared_cross_project_count: usize,
    pub solved_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkSolvePreview {
    pub target_version: String,
    pub eligible_count: usize,
    pub skipped_active_count: usize,
    pub skipped_shared_cross_project_count: usize,
    pub target_rollout_ms: Option<u64>,
}

fn strip_v(raw: &str) -> &str {
    raw.trim().trim_start_matches(['v', 'V'])
}

pub(crate) fn version_matches(ev_ver: Option<&str>, filter_ver: &str) -> bool {
    let f = filter_ver.trim();
    if f.is_empty() || f.eq_ignore_ascii_case("all") {
        return true;
    }
    if f.eq_ignore_ascii_case("unversioned")
        || f.eq_ignore_ascii_case("none")
        || f.eq_ignore_ascii_case("legacy")
    {
        return ev_ver.is_none_or(|v| v.trim().is_empty());
    }
    let clean_ev = ev_ver.map(strip_v).filter(|s| !s.is_empty());
    if let Some(target) = f.strip_prefix(">=") {
        let t = strip_v(target);
        return clean_ev.is_some_and(|v| {
            matches!(
                compare_semver(v, t),
                Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
            )
        });
    }
    if let Some(target) = f.strip_prefix("<=") {
        let t = strip_v(target);
        return match clean_ev {
            None => true,
            Some(v) => matches!(
                compare_semver(v, t),
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ),
        };
    }
    if let Some(target) = f.strip_prefix('>') {
        let t = strip_v(target);
        return clean_ev.is_some_and(|v| compare_semver(v, t) == Some(std::cmp::Ordering::Greater));
    }
    if let Some(target) = f.strip_prefix('<') {
        let t = strip_v(target);
        return match clean_ev {
            None => true,
            Some(v) => compare_semver(v, t) == Some(std::cmp::Ordering::Less),
        };
    }
    let target = strip_v(f);
    clean_ev.is_some_and(|v| v.eq_ignore_ascii_case(target))
}

pub(crate) fn sort_versions_desc(versions: impl IntoIterator<Item = String>) -> Vec<String> {
    let uniq: BTreeSet<String> = versions
        .into_iter()
        .map(|v| strip_v(&v).to_string())
        .filter(|v| !v.is_empty())
        .collect();
    let mut out: Vec<String> = uniq.into_iter().collect();
    out.sort_by(|a, b| {
        compare_semver(b, a)
            .unwrap_or_else(|| b.cmp(a))
            .then_with(|| b.cmp(a))
    });
    out
}

fn short_name_with_parents(root: &str, base: &str, depth: usize) -> String {
    let segs: Vec<&str> = root.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() <= 1 || depth == 0 {
        return base.to_string();
    }
    let take = (depth + 1).min(segs.len());
    let mut parts: Vec<&str> = segs[segs.len() - take..segs.len() - 1].to_vec();
    parts.push(base);
    parts.join("/")
}

/// Builds lockstep `(projects, project_names)` from a single `root -> base_name` map,
/// guaranteeing `projects[i]` ALWAYS matches `project_names[i]` and disambiguating
/// duplicate basenames (`dev/hollow-meridian` vs `games/hollow-meridian`).
pub(crate) fn disambiguate_project_labels(
    proj_map: &BTreeMap<String, String>,
) -> (Vec<String>, Vec<String>) {
    let mut base_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for name in proj_map.values() {
        *base_counts.entry(name.as_str()).or_insert(0) += 1;
    }

    let mut labels: Vec<(String, String)> = Vec::with_capacity(proj_map.len());
    for (root, base) in proj_map {
        let label = if base_counts.get(base.as_str()).copied().unwrap_or(0) > 1 {
            short_name_with_parents(root, base, 1)
        } else {
            base.clone()
        };
        labels.push((root.clone(), label));
    }

    // If depth-1 parent still collides (e.g. a/dev/foo vs b/dev/foo), expand colliding entries to depth 2.
    let mut label_counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, l) in &labels {
        *label_counts.entry(l.clone()).or_insert(0) += 1;
    }
    for (root, label) in &mut labels {
        if label_counts.get(label.as_str()).copied().unwrap_or(0) > 1
            && let Some(base) = proj_map.get(root)
        {
            *label = short_name_with_parents(root, base, 2);
        }
    }

    let projects = labels.iter().map(|(r, _)| r.clone()).collect();
    let names = labels.into_iter().map(|(_, n)| n).collect();
    (projects, names)
}

pub(crate) fn disambiguate_project_overviews(projects: &mut [ProjectOverview]) {
    let mut base_counts: BTreeMap<String, usize> = BTreeMap::new();
    for p in projects.iter() {
        let base = if p.project_name.is_empty() {
            Path::new(&p.project_root)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("root")
                .to_string()
        } else {
            p.project_name.clone()
        };
        *base_counts.entry(base).or_insert(0) += 1;
    }
    for p in projects.iter_mut() {
        if base_counts.get(&p.project_name).copied().unwrap_or(0) > 1 {
            p.project_name = short_name_with_parents(&p.project_root, &p.project_name, 1);
        }
    }
}

pub(crate) fn compute_session_anomalies(
    mut cands: Vec<(crate::problems_types::SessionAnomaly, u64)>,
) -> Vec<(crate::problems_types::SessionAnomaly, u64)> {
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
        .filter(|(i, (s, _))| {
            s.turns_per_file > 8.0
                || s.reads_per_file > 10.0
                || (eligible_top
                    && *i < top_n.max(1)
                    && (s.turns_per_file > 4.0 || s.reads_per_file > 6.0))
        })
        .map(|(_, item)| item)
        .collect()
}

pub(crate) fn sort_problem_summaries(
    items: &mut [crate::problems_types::ProblemSummary],
    sort: crate::problems_types::ProblemSort,
) {
    use crate::problems_types::{ProblemSort, ProblemStatus};
    items.sort_by(|a, b| match sort {
        ProblemSort::OpenFirst => (a.status != ProblemStatus::Open).cmp(&(b.status != ProblemStatus::Open))
            .then_with(|| b.regressed.cmp(&a.regressed))
            .then_with(|| b.occurrences.cmp(&a.occurrences))
            .then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens))
            .then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Recurrence => b.occurrences.cmp(&a.occurrences).then_with(|| b.regressed.cmp(&a.regressed)).then_with(|| b.wasted_tokens.cmp(&a.wasted_tokens)).then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Wasted => b.wasted_tokens.cmp(&a.wasted_tokens).then_with(|| b.occurrences.cmp(&a.occurrences)).then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms)),
        ProblemSort::Recent => b.last_seen_ms.cmp(&a.last_seen_ms).then_with(|| b.occurrences.cmp(&a.occurrences)),
    });
}

#[derive(Default)]
pub(crate) struct OccFilterMemo<'a> {
    pub(crate) canon: HashMap<&'a str, String>, pub(crate) ephem: HashMap<&'a str, bool>, pub(crate) proj_hit: HashMap<&'a str, bool>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn matches_occ_filter<'a>(
    o: &'a crate::problems_types::ProblemOccurrence,
    f: &crate::problems_types::ProblemFilter,
    extra: Option<&crate::problems_scope::ProblemQueryOptions>,
    proj_filter: Option<&str>,
    explicit_matcher: Option<&crate::project_filter::ExplicitPathMatcher>,
    disambig: Option<&str>,
    now_ms: u64,
    memo: &mut OccFilterMemo<'a>,
) -> bool {
    if f.hide_ephemeral && !o.project_root.is_empty() {
        let is_eph = *memo.ephem.entry(o.project_root.as_str())
            .or_insert_with(|| crate::env::is_ephemeral_path(Path::new(&o.project_root)));
        if is_eph { return false; }
    }
    if let Some(pf) = proj_filter {
        let hit = if let Some(em) = explicit_matcher {
            *memo.proj_hit.entry(o.project_root.as_str()).or_insert_with(|| em.matches(&o.project_root, &mut memo.canon))
        } else if let Some(d_canon) = disambig {
            *memo.proj_hit.entry(o.project_root.as_str())
                .or_insert_with(|| crate::project_filter::canonical_root_matches(&o.project_root, d_canon, &mut memo.canon))
        } else {
            crate::project_filter::matches_bare_name(&o.project_root, &o.project_name, pf)
        };
        if !hit { return false; }
    }
    if let Some(win) = f.window_ms && (o.timestamp_ms == 0 || now_ms.saturating_sub(o.timestamp_ms) > win) {
        return false;
    }
    if let Some(ex) = extra {
        if let Some(since) = ex.since_ms && o.timestamp_ms < since { return false; }
        if let Some(ref v) = ex.version && !version_matches(o.aice_version.as_deref(), v) { return false; }
    }
    if let Some(ref s) = f.surface && !s.is_empty() && !o.surface.eq_ignore_ascii_case(s) { return false; }
    if let Some(ref op) = f.operation && !op.is_empty() && !o.operation.eq_ignore_ascii_case(op) { return false; }
    if let Some(ref ag) = f.agent && !ag.is_empty() && !o.agent.eq_ignore_ascii_case(ag) { return false; }
    true
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn count_scoped_benign_errors<'a>(
    snap: &'a crate::problems::CentralTelemetrySnapshot, f: &crate::problems_types::ProblemFilter,
    opts: &crate::problems_scope::ProblemQueryOptions, proj_filter: Option<&str>,
    explicit_matcher: Option<&crate::project_filter::ExplicitPathMatcher>, disambig: Option<&str>,
    canon_memo: &mut std::collections::HashMap<&'a str, String>,
) -> usize {
    use crate::project_filter::{canonical_root_matches, matches_bare_name};
    let (mut repo_memo, mut count) = (std::collections::HashMap::new(), 0usize);
    for (err, meta) in snap.errors_events.iter().zip(snap.error_meta.iter()) {
        if !meta.benign { continue; }
        let canon = (!err.project_root.is_empty() && !err.project_root.starts_with('<'))
            .then(|| crate::project_rollup::canonical_repo_root(&err.project_root, None, &mut repo_memo));
        if f.hide_ephemeral && canon.as_deref().is_some_and(|c| crate::env::is_raw_or_canon_ephemeral(&err.project_root, c)) { continue; }
        if let Some(pf) = proj_filter {
            let cr = canon.as_deref().unwrap_or(&err.project_root);
            let hit = if let Some(em) = explicit_matcher { em.matches(&err.project_root, canon_memo) }
                else if let Some(dc) = disambig { cr == dc || canonical_root_matches(&err.project_root, dc, canon_memo) }
                else { matches_bare_name(cr, &err.project_name, pf) || matches_bare_name(&err.project_root, &err.project_name, pf) };
            if !hit { continue; }
        }
        if let Some(win) = f.window_ms && (err.timestamp_ms == 0 || snap.now_ms.saturating_sub(err.timestamp_ms) > win) { continue; }
        if let Some(since) = opts.since_ms && err.timestamp_ms < since { continue; }
        if let Some(ref v) = opts.version && !version_matches(err.aice_version.as_deref(), v) { continue; }
        if let Some(ref s) = f.surface && !s.is_empty() && !err.surface.eq_ignore_ascii_case(s) { continue; }
        if let Some(ref op) = f.operation && !op.is_empty() && !err.operation.eq_ignore_ascii_case(op) { continue; }
        if let Some(ref ag) = f.agent && !ag.is_empty() && !err.agent.eq_ignore_ascii_case(ag) { continue; }
        count += 1;
    }
    count
}
