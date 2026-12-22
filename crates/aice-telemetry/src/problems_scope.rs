use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::env::{is_ephemeral_path, is_explicit_project_path_query, std_env};
use crate::error_norm::compare_semver;
use crate::ledger_read::resolve_problems_state_path_with;
use crate::problems::{
    CentralTelemetryCache, CentralTelemetrySnapshot, GroupedProblem, get_problem_detail,
    load_central_problems_snapshot, normalize_gains_hint,
};
use crate::problems_filter_ext::{
    BulkSolvePreview, BulkSolveResult, ProblemQueryExtra, StatsFilter,
};
use crate::problems_query::query_problems_without_projects;
use crate::problems_types::{
    ManualProblemInput, ProblemFilter, ProblemStatePatch, ProblemStatus, ProblemSummary,
};
use crate::project_filter::{
    ExplicitPathMatcher, canonical_root_matches, disambiguate_bare_project_filter,
    matches_bare_name,
};
use crate::time_hash::current_epoch_ms;
use crate::triage_store::{
    apply_bulk_solve_locked, apply_state_patch_locked, insert_manual_problem_locked,
};

/// Extended problem query options adding a dedicated `category` detector filter
/// while keeping `ProblemQueryExtra` 100% compile-compatible with existing callers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemQueryOptions {
    pub version: Option<String>,
    pub since_ms: Option<u64>,
    pub category: Option<String>,
}

impl From<&ProblemQueryExtra> for ProblemQueryOptions {
    fn from(e: &ProblemQueryExtra) -> Self {
        Self { version: e.version.clone(), since_ms: e.since_ms, category: None }
    }
}

/// Extended stats filter adding `project` scope while keeping `StatsFilter`
/// 100% compile-compatible with existing `tools/aice-monitor` callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsFilterExt {
    pub hide_ephemeral: bool,
    pub project: Option<String>,
    pub version: Option<String>,
    pub window_ms: Option<u64>,
    pub since_ms: Option<u64>,
}

impl Default for StatsFilterExt {
    fn default() -> Self {
        Self { hide_ephemeral: true, project: None, version: None, window_ms: None, since_ms: None }
    }
}

impl From<&StatsFilter> for StatsFilterExt {
    fn from(f: &StatsFilter) -> Self {
        Self {
            hide_ephemeral: f.hide_ephemeral,
            project: None,
            version: f.version.clone(),
            window_ms: f.window_ms,
            since_ms: f.since_ms,
        }
    }
}

/// Explicit scope for `bulk_solve_problems_before_version_scoped` so UI badge `(N)`
/// matches the EXACT set of problems archived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkSolveScope {
    pub hide_ephemeral: bool,
    pub project: Option<String>,
    pub window_ms: Option<u64>,
    pub since_ms: Option<u64>,
}

impl Default for BulkSolveScope {
    fn default() -> Self {
        Self { hide_ephemeral: true, project: None, window_ms: None, since_ms: None }
    }
}

pub(crate) fn build_legacy_mix_warning_counts(legacy: usize, modern: usize) -> Option<String> {
    (legacy > 0 && modern > 0).then(|| {
        format!(
            "Blending {legacy} legacy pre-v0.9.60 rows with {modern} v0.9.60+ rows; filter by version or window for modern-only metrics."
        )
    })
}

pub(crate) fn patch_problem_state_impl(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, id_or_fp: &str, patch: &ProblemStatePatch,
) -> Result<ProblemSummary, String> {
    let snap = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    let target = snap.grouped.iter().find(|g| g.id == id_or_fp || g.fingerprint == id_or_fp)
        .ok_or_else(|| format!("problem not found: {id_or_fp}"))?;
    let max_ts = target.occurrences.iter().map(|o| o.timestamp_ms).max().unwrap_or(0);
    let (fp, tid) = (target.fingerprint.clone(), target.id.clone());
    let _ = apply_state_patch_locked(&snap.state_path, &fp, patch, max_ts, current_epoch_ms())?;
    let refreshed = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    get_problem_detail(&refreshed, &tid).map(|d| d.summary).ok_or_else(|| format!("problem disappeared after update: {tid}"))
}

pub(crate) fn create_manual_problem_impl(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, input: &ManualProblemInput,
) -> Result<ProblemSummary, String> {
    let hint = normalize_gains_hint(telemetry_path_or_dir);
    let state_path = resolve_problems_state_path_with(hint.as_deref(), &std_env);
    let rec = insert_manual_problem_locked(&state_path, input)?;
    let refreshed = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    get_problem_detail(&refreshed, &rec.id).map(|d| d.summary).ok_or_else(|| format!("created manual problem not found: {}", rec.id))
}

struct BulkSolvePlan {
    to_solve: Vec<(String, u64)>,
    solved_ids: Vec<String>,
    skipped_active: usize,
    skipped_shared: usize,
    target_rollout_ms: Option<u64>,
}

fn evaluate_bulk_solve_candidates(
    snap: &CentralTelemetrySnapshot,
    clean_ver: &str,
    scope: &BulkSolveScope,
    before_ts_ms: Option<u64>,
) -> BulkSolvePlan {
    let list = query_problems_without_projects(
        snap,
        &ProblemFilter {
            project: scope.project.clone(), hide_ephemeral: scope.hide_ephemeral,
            window_ms: scope.window_ms, status: Some(ProblemStatus::Open), ..ProblemFilter::default()
        },
        &ProblemQueryOptions { since_ms: scope.since_ms, ..ProblemQueryOptions::default() },
    );
    let target_rollout_ms = snap.version_timeline.first_seen_at_or_above(clean_ver);
    let eff_cutoff = match (before_ts_ms, target_rollout_ms) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let grouped_by_fp: HashMap<&str, &GroupedProblem> =
        snap.grouped.iter().map(|g| (g.fingerprint.as_str(), g)).collect();
    let proj_filter = scope.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let explicit_matcher = proj_filter
        .filter(|pf| is_explicit_project_path_query(pf))
        .map(|pf| ExplicitPathMatcher::new(pf, &cwd));
    let disambig = proj_filter.and_then(|pf| {
        if explicit_matcher.is_some() { return None; }
        let iter = snap.grouped.iter().flat_map(|g| {
            g.occurrences.iter().map(|o| (o.project_root.as_str(), o.project_name.as_str(), o.timestamp_ms))
        });
        disambiguate_bare_project_filter(pf, &cwd, iter)
    });
    let mut ephem_memo: HashMap<&str, bool> = HashMap::new();
    let mut canon_memo: HashMap<&str, String> = HashMap::new();
    let mut proj_hit_memo: HashMap<&str, bool> = HashMap::new();
    let (mut to_solve, mut solved_ids, mut skipped_active, mut skipped_shared) = (Vec::new(), Vec::new(), 0usize, 0usize);

    for p in list.problems {
        let global_occs: Vec<_> = grouped_by_fp
            .get(p.fingerprint.as_str())
            .map(|g| {
                g.occurrences.iter().filter(|o| {
                    if !scope.hide_ephemeral || o.project_root.is_empty() { return true; }
                    !*ephem_memo
                        .entry(o.project_root.as_str())
                        .or_insert_with(|| is_ephemeral_path(Path::new(&o.project_root)))
                }).collect()
            })
            .unwrap_or_default();

        // Global unscoped active-issue guard across ALL projects & ALL time
        let global_last_seen_ms = global_occs.iter().map(|o| o.timestamp_ms).max().unwrap_or(p.last_seen_ms);
        let has_current_or_newer_ver = global_occs.iter().any(|o| {
            o.aice_version.as_deref().is_some_and(|v| {
                matches!(compare_semver(v, clean_ver), Some(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater))
            })
        });
        let seen_at_or_after_rollout = eff_cutoff.is_some_and(|cut| global_last_seen_ms >= cut);
        let unversioned_recent_live = eff_cutoff.is_none()
            && global_occs.iter().any(|o| {
                o.aice_version.as_deref().is_none_or(|v| v.trim().is_empty())
                    && o.timestamp_ms > 0
                    && snap.now_ms.saturating_sub(o.timestamp_ms) < 86_400_000
            });
        if has_current_or_newer_ver || seen_at_or_after_rollout || unversioned_recent_live {
            skipped_active += 1;
            continue;
        }

        // Cross-project guard: when filtered to one project, only archive fingerprints exclusive to that project
        if let Some(pf) = proj_filter {
            let shared_outside = global_occs.iter().any(|o| {
                if o.project_root.is_empty() { return true; }
                let hit = if let Some(ref em) = explicit_matcher {
                    *proj_hit_memo
                        .entry(o.project_root.as_str())
                        .or_insert_with(|| em.matches(&o.project_root, &mut canon_memo))
                } else if let Some(ref d_canon) = disambig {
                    *proj_hit_memo
                        .entry(o.project_root.as_str())
                        .or_insert_with(|| canonical_root_matches(&o.project_root, d_canon, &mut canon_memo))
                } else {
                    matches_bare_name(&o.project_root, &o.project_name, pf)
                };
                !hit
            });
            if shared_outside {
                skipped_shared += 1;
                continue;
            }
        }

        to_solve.push((p.fingerprint, global_last_seen_ms));
        solved_ids.push(p.id);
    }

    BulkSolvePlan { to_solve, solved_ids, skipped_active, skipped_shared, target_rollout_ms }
}

/// Computes the exact scoped bulk-solve preview using the identical global guard & cross-project
/// exclusivity logic as `bulk_solve_problems_before_version_scoped` (1:1 guaranteed parity).
pub fn preview_bulk_solve_scoped(
    snap: &CentralTelemetrySnapshot,
    target_version: &str,
    scope: &BulkSolveScope,
    before_ts_ms: Option<u64>,
) -> BulkSolvePreview {
    let clean_ver = target_version.trim().trim_start_matches(['v', 'V']);
    if clean_ver.is_empty() {
        return BulkSolvePreview::default();
    }
    let plan = evaluate_bulk_solve_candidates(snap, clean_ver, scope, before_ts_ms);
    BulkSolvePreview {
        target_version: clean_ver.to_string(),
        eligible_count: plan.to_solve.len(),
        skipped_active_count: plan.skipped_active,
        skipped_shared_cross_project_count: plan.skipped_shared,
        target_rollout_ms: plan.target_rollout_ms,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bulk_solve_scoped_impl(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, target_version: &str, scope: &BulkSolveScope,
    before_ts_ms: Option<u64>, resolution_note: Option<&str>,
) -> Result<BulkSolveResult, String> {
    let clean_ver = target_version.trim().trim_start_matches(['v', 'V']);
    if clean_ver.is_empty() { return Err("target_version cannot be empty".to_string()); }
    let snap = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    let plan = evaluate_bulk_solve_candidates(&snap, clean_ver, scope, before_ts_ms);
    let solved_count = apply_bulk_solve_locked(&snap.state_path, &plan.to_solve, clean_ver, resolution_note, current_epoch_ms())?;
    let _ = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    Ok(BulkSolveResult {
        solved_count,
        skipped_active_count: plan.skipped_active,
        skipped_shared_cross_project_count: plan.skipped_shared,
        solved_ids: plan.solved_ids,
    })
}
