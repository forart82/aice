use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::analyze_transcript_scan::discover_transcript_files;
use crate::env::{
    is_ephemeral_path, resolve_errors_path_with, resolve_gains_path_with, resolve_routing_path_with,
    std_env,
};
use crate::error_log::TelemetryErrorEvent;
use crate::error_norm::compare_semver;
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_from_slices};
use crate::ledger_read::resolve_problems_state_path_with;
pub use crate::problems_cache::CentralTelemetryCache;
use crate::problems_cache::{
    DEFAULT_TRANSCRIPT_RESCAN_TTL, FileStamp, SnapshotKey, file_stamp, load_cached_errors,
    load_cached_gains, load_cached_routing, load_cached_state, load_transcripts_cached,
};
use crate::problems_dedup::merge_and_dedup_cross_source;
use crate::problems_filter_ext::{BulkSolveResult, sort_versions_desc};
pub use crate::problems_projects::{get_project_detail, list_projects};
use crate::problems_query::build_grouped_problems;
pub use crate::problems_query::{
    get_problem_detail, get_problem_detail_filtered, get_problem_detail_paged, query_problems,
    query_problems_filtered,
};
pub use crate::problems_shared::SharedTelemetryCache;
use crate::problems_types::{
    ConversationDbStatus, HistoryCoverage, ManualProblemInput, ProblemCounts, ProblemFilter,
    ProblemKind, ProblemOccurrence, ProblemStatePatch, ProblemStatus, ProblemSummary,
    SessionAnomaly, SystemHealthWarnings,
};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;
use crate::system_health::evaluate_system_health_with_events;
use crate::time_hash::current_epoch_ms;
use crate::triage_store::{
    ProblemsStateFile, apply_bulk_solve_locked, apply_state_patch_locked,
    insert_manual_problem_locked,
};

#[derive(Debug, Clone)]
pub(crate) struct GroupedProblem {
    pub id: String, pub fingerprint: String, pub title: String,
    pub category: String, pub kind: ProblemKind, pub occurrences: Vec<ProblemOccurrence>,
}

#[derive(Debug, Clone)]
pub struct CentralTelemetrySnapshot {
    pub telemetry_dir: PathBuf,
    pub state_path: PathBuf,
    pub state_corrupt: bool,
    pub now_ms: u64,
    pub history_coverage: HistoryCoverage,
    pub system_health: SystemHealthWarnings,
    pub(crate) grouped: Arc<Vec<GroupedProblem>>,
    pub(crate) state: ProblemsStateFile,
    pub(crate) gains_path: PathBuf,
    pub(crate) gains_events: Arc<Vec<TelemetryEvent>>,
    pub(crate) errors_events: Arc<Vec<TelemetryErrorEvent>>,
    pub(crate) routing_events: Arc<Vec<RoutingEvent>>,
    pub(crate) routing_versions: Arc<Vec<Option<String>>>,
    pub(crate) gain_report_all_cell: Arc<OnceLock<Arc<FullGainReport>>>,
    pub(crate) gain_report_clean: Arc<FullGainReport>,
    pub anomalies: Arc<Vec<SessionAnomaly>>,
}

impl CentralTelemetrySnapshot {
    pub fn gains_arc_ptr(&self) -> usize {
        Arc::as_ptr(&self.gains_events) as usize
    }

    pub(crate) fn gain_report_all(&self) -> Arc<FullGainReport> {
        Arc::clone(self.gain_report_all_cell.get_or_init(|| {
            Arc::new(build_gain_report_from_slices(
                self.gains_path.clone(),
                &GainQuery {
                    project: None,
                    unique: false,
                    telemetry_path: Some(self.gains_path.clone()),
                    drop_ephemeral: false,
                },
                &self.gains_events,
                &self.errors_events,
                &self.routing_events,
            ))
        }))
    }
}

pub fn available_versions(snapshot: &CentralTelemetrySnapshot) -> Vec<String> {
    let mut set = BTreeSet::new();
    for ev in snapshot.gains_events.iter() {
        if let Some(ref v) = ev.aice_version { set.insert(v.clone()); }
    }
    for ev in snapshot.errors_events.iter() {
        if let Some(ref v) = ev.aice_version { set.insert(v.clone()); }
    }
    for v in snapshot.routing_versions.iter().flatten() {
        set.insert(v.clone());
    }
    for g in snapshot.grouped.iter() {
        for o in &g.occurrences {
            if let Some(ref v) = o.aice_version { set.insert(v.clone()); }
        }
    }
    sort_versions_desc(set)
}

pub(crate) fn normalize_gains_hint(telemetry_path_or_dir: Option<&Path>) -> Option<PathBuf> {
    telemetry_path_or_dir.map(|p| {
        if p.is_dir() || (!p.exists() && p.extension().is_none_or(|e| e != "jsonl")) {
            p.join("gains.jsonl")
        } else {
            p.to_path_buf()
        }
    })
}

pub(crate) fn compute_snapshot_key(
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
) -> (SnapshotKey, bool) {
    let hint = normalize_gains_hint(telemetry_path_or_dir);
    let gains_path = resolve_gains_path_with(hint.as_deref(), &std_env);
    let errors_path = resolve_errors_path_with(hint.as_deref(), &std_env);
    let routing_path = resolve_routing_path_with(hint.as_deref(), &std_env);
    let state_path = resolve_problems_state_path_with(hint.as_deref(), &std_env);
    let explicit_tr = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    let explicit_stamps: Vec<FileStamp> = if explicit_tr {
        discover_transcript_files(transcripts_dir).iter().filter_map(|p| file_stamp(p)).collect()
    } else {
        Vec::new()
    };
    let key = SnapshotKey {
        gains: file_stamp(&gains_path), errors: file_stamp(&errors_path),
        routing: file_stamp(&routing_path), state: file_stamp(&state_path),
        explicit_tr: explicit_stamps, transcripts_dir: transcripts_dir.map(Path::to_path_buf),
        include_default_tr: include_default_transcripts,
    };
    (key, explicit_tr)
}

pub fn load_central_problems_snapshot(
    cache: &mut CentralTelemetryCache,
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
) -> CentralTelemetrySnapshot {
    load_central_problems_snapshot_with_mode(cache, telemetry_path_or_dir, transcripts_dir, true)
}

pub(crate) fn load_central_problems_snapshot_with_mode(
    cache: &mut CentralTelemetryCache,
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
) -> CentralTelemetrySnapshot {
    let hint = normalize_gains_hint(telemetry_path_or_dir);
    let gains_path = resolve_gains_path_with(hint.as_deref(), &std_env);
    let errors_path = resolve_errors_path_with(hint.as_deref(), &std_env);
    let routing_path = resolve_routing_path_with(hint.as_deref(), &std_env);
    let state_path = resolve_problems_state_path_with(hint.as_deref(), &std_env);
    let (key, explicit_tr) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, include_default_transcripts);
    if let Some((ref old_key, at, ref snap)) = cache.last_snapshot
        && *old_key == key
        && (explicit_tr || !include_default_transcripts || at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL)
    {
        return snap.clone();
    }

    cache.last_snapshot = None;
    let (gains_events, gains_pats) = load_cached_gains(cache, &gains_path);
    let (errors_events, errors_pats) = load_cached_errors(cache, &errors_path);
    let (routing_events, routing_versions, routing_pats) = load_cached_routing(cache, &routing_path);
    let (state, state_corrupt) = load_cached_state(cache, &state_path);
    let tr = load_transcripts_cached(cache, transcripts_dir, include_default_transcripts, &key.explicit_tr);

    let rkey = (key.gains.clone(), key.errors.clone(), key.routing.clone());
    let (gain_report_all_cell, gain_report_clean) = match cache.gain_reports {
        Some((ref old_rk, ref all_cell, ref clean_r)) if *old_rk == rkey => {
            (Arc::clone(all_cell), Arc::clone(clean_r))
        }
        _ => {
            cache.gain_reports = None;
            let all_cell = Arc::new(OnceLock::new());
            let clean_r = Arc::new(build_gain_report_from_slices(
                gains_path.clone(),
                &GainQuery { project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: true },
                &gains_events, &errors_events, &routing_events,
            ));
            cache.gain_reports = Some((rkey, Arc::clone(&all_cell), Arc::clone(&clean_r)));
            (all_cell, clean_r)
        }
    };

    let telemetry_dir = gains_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let include_host_health = !is_ephemeral_path(&telemetry_dir) && !explicit_tr && include_default_transcripts;
    let home_opt = include_host_health.then(|| std_env("HOME").map(PathBuf::from)).flatten();
    let mut obs_roots = BTreeSet::new();
    for p in &gain_report_clean.projects { obs_roots.insert(p.project_root.clone()); }
    for r in &tr.observed_roots { obs_roots.insert(r.clone()); }
    let obs_vec: Vec<String> = obs_roots.into_iter().collect();
    let db_stat = if include_host_health { cache.db_status.clone() } else { ConversationDbStatus { status: "ok".into(), ..Default::default() } };
    let (system_health, health_events) = evaluate_system_health_with_events(home_opt.as_deref(), &obs_vec, db_stat);

    let raw_non_manual = merge_and_dedup_cross_source(&errors_pats, &gains_pats, &routing_pats, &tr.raw_events, health_events);

    let (mut first_ms, mut last_ms) = (u64::MAX, 0u64);
    let mut touch = |ts: u64| { if ts > 0 { first_ms = first_ms.min(ts); last_ms = last_ms.max(ts); } };
    for e in gains_events.iter() { touch(e.timestamp_ms); }
    for e in errors_events.iter() { touch(e.timestamp_ms); }
    for e in routing_events.iter() { touch(e.timestamp_ms); }
    for e in &raw_non_manual { touch(e.occurrence.timestamp_ms); }
    if first_ms == u64::MAX { first_ms = 0; }
    let history_coverage = HistoryCoverage {
        first_seen_ms: first_ms, last_seen_ms: last_ms,
        total_error_rows: errors_events.len(), total_gain_rows: gains_events.len(), total_routing_rows: routing_events.len(),
        real_transcripts_scanned: tr.real_scanned, total_real_transcripts_found: tr.total_real_found,
        ephemeral_transcripts_skipped: tr.ephemeral_skipped,
        db_workspace_entries_loaded: if explicit_tr { 0 } else { cache.db_workspaces.len() },
    };

    let grouped = Arc::new(build_grouped_problems(raw_non_manual, &state));
    let snap = CentralTelemetrySnapshot {
        telemetry_dir, state_path, state_corrupt, now_ms: current_epoch_ms(),
        history_coverage, system_health, grouped, state, gains_path,
        gains_events, errors_events, routing_events, routing_versions,
        gain_report_all_cell, gain_report_clean, anomalies: tr.anomalies,
    };
    cache.last_snapshot = Some((key, Instant::now(), snap.clone()));
    snap
}

pub(crate) fn summarize_problems_for_cli(
    telemetry_path: Option<&Path>, transcripts_dir: Option<&Path>, project: Option<&str>,
    hide_ephemeral: bool, include_default_transcripts: bool,
) -> (ProblemCounts, Vec<ProblemSummary>) {
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot_with_mode(&mut cache, telemetry_path, transcripts_dir, include_default_transcripts);
    let resp = query_problems(&snap, &ProblemFilter { project: project.map(str::to_string), hide_ephemeral, ..ProblemFilter::default() });
    (resp.counts, resp.problems.into_iter().take(5).collect())
}

pub fn patch_problem_state(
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

pub fn create_manual_problem(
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
pub fn bulk_solve_problems_before_version(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, target_version: &str, hide_ephemeral: bool,
    before_ts_ms: Option<u64>, resolution_note: Option<&str>,
) -> Result<BulkSolveResult, String> {
    let clean_ver = target_version.trim().trim_start_matches(['v', 'V']);
    if clean_ver.is_empty() { return Err("target_version cannot be empty".to_string()); }
    let snap = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral, status: Some(ProblemStatus::Open), ..ProblemFilter::default() });
    let (mut to_solve, mut solved_ids, mut skipped_active) = (Vec::new(), Vec::new(), 0usize);
    for p in list.problems {
        let has_current_or_newer_ver = p.versions_seen.iter().any(|v| {
            matches!(compare_semver(v, clean_ver), Some(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater))
        });
        let active_after_cutoff = before_ts_ms.is_some_and(|cut| p.last_seen_ms >= cut);
        if has_current_or_newer_ver || active_after_cutoff {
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
