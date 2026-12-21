use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::analyze_transcript_scan::discover_transcript_files;
use crate::env::{
    is_ephemeral_path, resolve_errors_path_with, resolve_gains_path_with, resolve_routing_path_with,
    std_env,
};
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_from_slices};
use crate::ledger_read::resolve_problems_state_path_with;
pub use crate::problems_cache::CentralTelemetryCache;
use crate::problems_cache::{
    DEFAULT_TRANSCRIPT_RESCAN_TTL, FileStamp, SnapshotKey, file_stamp, load_cached_errors,
    load_cached_gains, load_cached_routing, load_cached_state, load_transcripts_cached,
};
pub use crate::problems_projects::{get_project_detail, list_projects};
use crate::problems_query::build_grouped_problems;
pub use crate::problems_query::{get_problem_detail, get_problem_detail_paged, query_problems};
use crate::problems_types::{
    ConversationDbStatus, HistoryCoverage, ManualProblemInput, ProblemCounts, ProblemFilter,
    ProblemKind, ProblemOccurrence, ProblemStatePatch, ProblemSummary, SessionAnomaly,
    SystemHealthWarnings,
};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;
use crate::system_health::evaluate_system_health_with_events;
use crate::time_hash::current_epoch_ms;
use crate::triage_store::{
    ProblemsStateFile, apply_state_patch_locked, insert_manual_problem_locked,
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
    pub(crate) gains_events: Arc<Vec<TelemetryEvent>>,
    pub(crate) routing_events: Arc<Vec<RoutingEvent>>,
    pub(crate) gain_report: Arc<FullGainReport>,
    pub(crate) gain_report_clean: Arc<FullGainReport>,
    pub anomalies: Arc<Vec<SessionAnomaly>>,
}

impl CentralTelemetrySnapshot {
    pub fn gains_arc_ptr(&self) -> usize {
        Arc::as_ptr(&self.gains_events) as usize
    }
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
    let explicit_tr = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    let explicit_stamps: Vec<FileStamp> = if explicit_tr {
        discover_transcript_files(transcripts_dir).iter().filter_map(|p| file_stamp(p)).collect()
    } else {
        Vec::new()
    };
    let key = SnapshotKey {
        gains: file_stamp(&gains_path), errors: file_stamp(&errors_path),
        routing: file_stamp(&routing_path), state: file_stamp(&state_path),
        explicit_tr: explicit_stamps.clone(), transcripts_dir: transcripts_dir.map(Path::to_path_buf),
        include_default_tr: include_default_transcripts,
    };
    if let Some((ref old_key, at, ref snap)) = cache.last_snapshot
        && *old_key == key
        && (explicit_tr || !include_default_transcripts || at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL)
    {
        return snap.clone();
    }

    // Drop previous snapshot first so replaced Arcs release heap before allocating new reports.
    cache.last_snapshot = None;

    let (gains_events, gains_pats) = load_cached_gains(cache, &gains_path);
    let (errors_events, errors_pats) = load_cached_errors(cache, &errors_path);
    let (routing_events, routing_pats) = load_cached_routing(cache, &routing_path);
    let (state, state_corrupt) = load_cached_state(cache, &state_path);
    let tr = load_transcripts_cached(cache, transcripts_dir, include_default_transcripts, &explicit_stamps);

    let rkey = (key.gains.clone(), key.errors.clone(), key.routing.clone());
    let (gain_report, gain_report_clean) = match cache.gain_reports {
        Some((ref old_rk, ref all_r, ref clean_r)) if *old_rk == rkey => (Arc::clone(all_r), Arc::clone(clean_r)),
        _ => {
            cache.gain_reports = None;
            let all_r = Arc::new(build_gain_report_from_slices(
                gains_path.clone(),
                &GainQuery { project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: false },
                &gains_events, &errors_events, &routing_events,
            ));
            let clean_r = Arc::new(build_gain_report_from_slices(
                gains_path.clone(),
                &GainQuery { project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: true },
                &gains_events, &errors_events, &routing_events,
            ));
            cache.gain_reports = Some((rkey, Arc::clone(&all_r), Arc::clone(&clean_r)));
            (all_r, clean_r)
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

    let mut raw_non_manual = Vec::with_capacity(errors_pats.len() + gains_pats.len() + routing_pats.len() + tr.raw_events.len() + health_events.len());
    raw_non_manual.extend(errors_pats.iter().cloned());
    raw_non_manual.extend(gains_pats.iter().cloned());
    raw_non_manual.extend(routing_pats.iter().cloned());
    raw_non_manual.extend(tr.raw_events.iter().cloned());
    raw_non_manual.extend(health_events);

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
        real_transcripts_scanned: tr.real_scanned, ephemeral_transcripts_skipped: tr.ephemeral_skipped,
        db_workspace_entries_loaded: if explicit_tr { 0 } else { cache.db_workspaces.len() },
    };

    let grouped = Arc::new(build_grouped_problems(raw_non_manual, &state));
    let snap = CentralTelemetrySnapshot {
        telemetry_dir, state_path, state_corrupt, now_ms: current_epoch_ms(),
        history_coverage, system_health, grouped, state,
        gains_events, routing_events, gain_report, gain_report_clean, anomalies: tr.anomalies,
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
    let top = resp.problems.into_iter().take(5).collect();
    (resp.counts, top)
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
