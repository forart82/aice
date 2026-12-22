use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use aice_governance::escape_json_str;
use aice_telemetry::error_norm::{compare_semver, parse_semver};
use aice_telemetry::{
    BulkSolveScope, CentralTelemetrySnapshot, ProblemFilter, ProblemQueryOptions, ProblemStatus,
    ProblemSummary, load_telemetry_errors, load_telemetry_events, query_problems_with_options,
};

type RolloutCacheKey = (usize, usize, usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkSolvePreview {
    pub target_version: String,
    pub eligible_count: usize,
    pub skipped_active_count: usize,
    pub target_rollout_ms: Option<u64>,
}

#[derive(Debug, Default)]
pub struct RolloutTimelineCache {
    cached: Mutex<Option<(RolloutCacheKey, BTreeMap<String, u64>)>>,
}

impl RolloutTimelineCache {
    pub fn prime(&self, snap: &CentralTelemetrySnapshot, telemetry_dir: &Path) {
        let _ = self.get_or_build(snap, telemetry_dir);
    }

    pub fn first_seen_at_or_above(
        &self,
        snap: &CentralTelemetrySnapshot,
        telemetry_dir: &Path,
        target_ver: &str,
    ) -> Option<u64> {
        let map = self.get_or_build(snap, telemetry_dir);
        let clean = target_ver.trim().trim_start_matches(['v', 'V']);
        let mut min_ts: Option<u64> = None;
        for (ver, &ts) in &map {
            if matches!(
                compare_semver(ver, clean),
                Some(Ordering::Equal | Ordering::Greater)
            ) {
                min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
            }
        }
        min_ts
    }

    fn get_or_build(
        &self,
        snap: &CentralTelemetrySnapshot,
        telemetry_dir: &Path,
    ) -> BTreeMap<String, u64> {
        let key: RolloutCacheKey = (
            snap.gains_arc_ptr(),
            snap.history_coverage.total_gain_rows,
            snap.history_coverage.total_error_rows,
        );
        if let Ok(guard) = self.cached.lock()
            && let Some((old_key, ref map)) = *guard
            && old_key == key
        {
            return map.clone();
        }
        let built = build_first_seen_by_ver(telemetry_dir);
        if let Ok(mut guard) = self.cached.lock() {
            *guard = Some((key, built.clone()));
        }
        built
    }
}

fn clean_semver(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    parse_semver(trimmed).map(|_| trimmed.to_string())
}

fn build_first_seen_by_ver(telemetry_dir: &Path) -> BTreeMap<String, u64> {
    let mut first_seen: BTreeMap<String, u64> = BTreeMap::new();
    let gains_path = telemetry_dir.join("gains.jsonl");
    if gains_path.is_file() {
        for ev in load_telemetry_events(&gains_path, false) {
            if ev.timestamp_ms == 0 {
                continue;
            }
            if let Some(v) = ev.aice_version.as_deref().and_then(clean_semver) {
                first_seen
                    .entry(v)
                    .and_modify(|ts| *ts = (*ts).min(ev.timestamp_ms))
                    .or_insert(ev.timestamp_ms);
            }
        }
    }
    let mut err_seen: BTreeMap<String, u64> = BTreeMap::new();
    let errors_path = telemetry_dir.join("errors.jsonl");
    if errors_path.is_file() {
        for err in load_telemetry_errors(None, Some(&gains_path)) {
            if err.timestamp_ms == 0 {
                continue;
            }
            if let Some(v) = err.aice_version.as_deref().and_then(clean_semver) {
                err_seen
                    .entry(v)
                    .and_modify(|ts| *ts = (*ts).min(err.timestamp_ms))
                    .or_insert(err.timestamp_ms);
            }
        }
    }
    for (v, ts) in err_seen {
        first_seen.entry(v).or_insert(ts);
    }
    first_seen
}

/// Computes the exact scoped preview for `/api/problems`, reusing `resp_problems`
/// on the fast path whenever no row-narrowing filters are active.
pub fn preview_for_list_query(
    snap: &CentralTelemetrySnapshot,
    rollout_ms: Option<u64>,
    target_ver: &str,
    filter: &ProblemFilter,
    opts: &ProblemQueryOptions,
    resp_problems: &[ProblemSummary],
) -> BulkSolvePreview {
    let can_reuse = filter.status.is_none_or(|s| s == ProblemStatus::Open)
        && filter.kind.is_none()
        && filter.regressed.is_none()
        && filter.repeating.is_none()
        && filter.surface.is_none()
        && filter.operation.is_none()
        && filter.agent.is_none()
        && filter.query.is_none()
        && opts.version.is_none()
        && opts.category.is_none();
    if can_reuse {
        compute_bulk_solve_preview_from_slice(resp_problems, snap.now_ms, rollout_ms, target_ver)
    } else {
        let scope = BulkSolveScope {
            hide_ephemeral: filter.hide_ephemeral,
            project: filter.project.clone(),
            window_ms: filter.window_ms,
            since_ms: opts.since_ms,
        };
        compute_bulk_solve_preview(snap, rollout_ms, target_ver, &scope)
    }
}

/// Computes the exact scoped preview matching `bulk_solve_problems_before_version_scoped`.
pub fn compute_bulk_solve_preview(
    snap: &CentralTelemetrySnapshot,
    rollout_ms: Option<u64>,
    target_ver: &str,
    scope: &BulkSolveScope,
) -> BulkSolvePreview {
    let list = query_problems_with_options(
        snap,
        &ProblemFilter {
            project: scope.project.clone(),
            hide_ephemeral: scope.hide_ephemeral,
            window_ms: scope.window_ms,
            status: Some(ProblemStatus::Open),
            ..ProblemFilter::default()
        },
        &ProblemQueryOptions {
            since_ms: scope.since_ms,
            ..ProblemQueryOptions::default()
        },
    );
    compute_bulk_solve_preview_from_slice(&list.problems, snap.now_ms, rollout_ms, target_ver)
}

/// Fast-path preview when the caller already queried all open problems in `BulkSolveScope`.
pub fn compute_bulk_solve_preview_from_slice(
    problems: &[ProblemSummary],
    now_ms: u64,
    rollout_ms: Option<u64>,
    target_ver: &str,
) -> BulkSolvePreview {
    let clean_ver = target_ver.trim().trim_start_matches(['v', 'V']);
    let (mut eligible, mut skipped_active) = (0usize, 0usize);
    for p in problems {
        if p.status != ProblemStatus::Open {
            continue;
        }
        let has_current_or_newer_ver = p.versions_seen.iter().any(|v| {
            matches!(
                compare_semver(v, clean_ver),
                Some(Ordering::Equal | Ordering::Greater)
            )
        });
        let seen_at_or_after_rollout = rollout_ms.is_some_and(|cut| p.last_seen_ms >= cut);
        let unversioned_recent_live = p.versions_seen.is_empty()
            && rollout_ms.is_none()
            && p.last_seen_ms > 0
            && now_ms.saturating_sub(p.last_seen_ms) < 86_400_000;
        if has_current_or_newer_ver || seen_at_or_after_rollout || unversioned_recent_live {
            skipped_active += 1;
        } else {
            eligible += 1;
        }
    }
    BulkSolvePreview {
        target_version: clean_ver.to_string(),
        eligible_count: eligible,
        skipped_active_count: skipped_active,
        target_rollout_ms: rollout_ms,
    }
}

pub fn inject_bulk_solve_preview_json(raw: &str, preview: &BulkSolvePreview) -> String {
    let trimmed = raw.trim_end();
    let Some(prefix) = trimmed.strip_suffix('}') else {
        return raw.to_string();
    };
    let mut out = String::with_capacity(trimmed.len() + 128);
    out.push_str(prefix);
    out.push_str(",\"bulkSolvePreview\":{\"targetVersion\":");
    escape_json_str(&preview.target_version, &mut out);
    out.push_str(&format!(
        ",\"eligibleCount\":{},\"skippedActiveCount\":{},\"targetRolloutMs\":",
        preview.eligible_count, preview.skipped_active_count
    ));
    match preview.target_rollout_ms {
        Some(ts) => out.push_str(&ts.to_string()),
        None => out.push_str("null"),
    }
    out.push_str("}}");
    out
}
