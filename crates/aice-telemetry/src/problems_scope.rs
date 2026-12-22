use std::path::Path;

use crate::env::std_env;
use crate::error_norm::compare_semver;
use crate::ledger_read::resolve_problems_state_path_with;
use crate::problems::{
    CentralTelemetryCache, get_problem_detail, load_central_problems_snapshot,
    normalize_gains_hint, query_problems_with_options,
};
use crate::problems_filter_ext::{BulkSolveResult, ProblemQueryExtra, StatsFilter};
use crate::problems_types::{
    ManualProblemInput, ProblemFilter, ProblemStatePatch, ProblemStatus, ProblemSummary,
};
use crate::record::TelemetryEvent;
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

pub(crate) fn build_legacy_mix_warning(events: &[TelemetryEvent]) -> (usize, usize, Option<String>) {
    let (mut legacy, mut modern) = (0usize, 0usize);
    for ev in events {
        if ev.aice_version.as_deref().is_none_or(|v| v.trim().is_empty()) {
            legacy += 1;
        } else {
            modern += 1;
        }
    }
    let warn = (legacy > 0 && modern > 0).then(|| {
        format!(
            "Blending {legacy} legacy pre-v0.9.60 rows with {modern} v0.9.60+ rows; filter by version or window for modern-only metrics."
        )
    });
    (legacy, modern, warn)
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn bulk_solve_scoped_impl(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, target_version: &str, scope: &BulkSolveScope,
    before_ts_ms: Option<u64>, resolution_note: Option<&str>,
) -> Result<BulkSolveResult, String> {
    let clean_ver = target_version.trim().trim_start_matches(['v', 'V']);
    if clean_ver.is_empty() { return Err("target_version cannot be empty".to_string()); }
    let snap = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    let list = query_problems_with_options(
        &snap,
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
    let (mut to_solve, mut solved_ids, mut skipped_active) = (Vec::new(), Vec::new(), 0usize);
    for p in list.problems {
        let has_current_or_newer_ver = p.versions_seen.iter().any(|v| {
            matches!(compare_semver(v, clean_ver), Some(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater))
        });
        let seen_at_or_after_rollout = eff_cutoff.is_some_and(|cut| p.last_seen_ms >= cut);
        let unversioned_recent_live = p.versions_seen.is_empty()
            && eff_cutoff.is_none()
            && p.last_seen_ms > 0
            && snap.now_ms.saturating_sub(p.last_seen_ms) < 86_400_000;
        if has_current_or_newer_ver || seen_at_or_after_rollout || unversioned_recent_live {
            skipped_active += 1;
        } else {
            to_solve.push((p.fingerprint, p.last_seen_ms));
            solved_ids.push(p.id);
        }
    }
    let solved_count = apply_bulk_solve_locked(&snap.state_path, &to_solve, clean_ver, resolution_note, current_epoch_ms())?;
    let _ = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    Ok(BulkSolveResult { solved_count, skipped_active_count: skipped_active, solved_ids })
}
