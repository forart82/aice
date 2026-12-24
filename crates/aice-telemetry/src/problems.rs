use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::analyze_transcript_scan::discover_transcript_files;
use crate::env::{
    is_ephemeral_path, resolve_errors_path_with, resolve_gains_path_with, resolve_routing_path_with,
    std_env,
};
use crate::error_log::TelemetryErrorEvent;
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_from_slices};
use crate::ledger_read::resolve_problems_state_path_with;
use crate::logs_index::{ErrorLogMeta, build_log_index};
use crate::logs_types::{EphemeralExcludedCounts, LogIndexEntry};
pub use crate::problems_cache::CentralTelemetryCache;
use crate::problems_cache::{
    DEFAULT_TRANSCRIPT_RESCAN_TTL, FileStamp, SnapshotKey, file_stamp, load_cached_errors,
    load_cached_gains, load_cached_routing, load_cached_state, load_transcripts_cached,
};
use crate::problems_dedup::merge_and_dedup_cross_source;
use crate::problems_filter_ext::{BulkSolveResult, sort_versions_desc};
pub use crate::problems_projects::{get_project_detail, get_project_detail_filtered, list_projects, list_projects_filtered};
use crate::problems_query::build_grouped_problems;
pub use crate::problems_query::{
    get_problem_detail, get_problem_detail_filtered, get_problem_detail_paged,
    get_problem_detail_with_options, get_problem_detail_with_search, query_problems,
    query_problems_filtered, query_problems_with_options,
};
pub use crate::problems_scope::preview_bulk_solve_scoped;
use crate::problems_scope::BulkSolveScope;
pub use crate::problems_shared::SharedTelemetryCache;
use crate::problems_types::{
    ConversationDbStatus, HistoryCoverage, ManualProblemInput, ProblemCounts, ProblemFilter,
    ProblemKind, ProblemOccurrence, ProblemStatePatch, ProblemSummary, SessionAnomaly,
    SystemHealthWarnings,
};
use crate::project_filter::normalize_root;
use crate::project_rollup::{ProjectEventIndex, build_project_event_index, canonical_repo_root};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;
use crate::system_health::evaluate_system_health_with_events;
use crate::time_hash::current_epoch_ms;
use crate::triage_store::ProblemsStateFile;
use crate::version_timeline::VersionTimeline;

#[derive(Debug, Clone)]
pub(crate) struct GroupedProblem {
    pub id: String, pub fingerprint: String, pub title: String,
    pub category: String, pub kind: ProblemKind, pub occurrences: Vec<ProblemOccurrence>,
}

#[derive(Debug, Clone)]
pub struct CentralTelemetrySnapshot {
    pub telemetry_dir: PathBuf, pub state_path: PathBuf, pub state_corrupt: bool, pub now_ms: u64,
    pub history_coverage: HistoryCoverage, pub system_health: SystemHealthWarnings,
    pub(crate) grouped: Arc<Vec<GroupedProblem>>, pub(crate) state: ProblemsStateFile,
    pub(crate) gains_path: PathBuf, pub(crate) gains_events: Arc<Vec<TelemetryEvent>>,
    pub(crate) errors_events: Arc<Vec<TelemetryErrorEvent>>,
    pub(crate) routing_events: Arc<Vec<RoutingEvent>>,
    pub(crate) routing_versions: Arc<Vec<Option<String>>>,
    pub(crate) gain_report_all_cell: Arc<OnceLock<Arc<FullGainReport>>>,
    pub(crate) gain_report_clean: Arc<FullGainReport>,
    pub(crate) project_events_cell: Arc<OnceLock<Arc<ProjectEventIndex>>>,
    pub(crate) version_timeline: VersionTimeline,
    pub(crate) log_index: Arc<Vec<LogIndexEntry>>,
    pub(crate) error_meta: Arc<Vec<ErrorLogMeta>>,
    pub(crate) ephemeral_excluded: EphemeralExcludedCounts,
    pub anomalies: Arc<Vec<SessionAnomaly>>,
}

impl CentralTelemetrySnapshot {
    pub fn gains_arc_ptr(&self) -> usize { Arc::as_ptr(&self.gains_events) as usize }

    pub(crate) fn project_event_index(&self) -> Arc<ProjectEventIndex> {
        Arc::clone(self.project_events_cell.get_or_init(|| Arc::new(build_project_event_index(&self.gains_events, &self.routing_events))))
    }

    pub(crate) fn gain_report_all(&self) -> Arc<FullGainReport> {
        Arc::clone(self.gain_report_all_cell.get_or_init(|| Arc::new(build_gain_report_from_slices(
            self.gains_path.clone(), &GainQuery { project: None, unique: false, telemetry_path: Some(self.gains_path.clone()), drop_ephemeral: false },
            &self.gains_events, &self.errors_events, &self.routing_events,
        ))))
    }
}

pub fn available_versions(snapshot: &CentralTelemetrySnapshot) -> Vec<String> {
    let mut set: HashSet<&str> = HashSet::new();
    for ev in snapshot.gains_events.iter() { if let Some(ref v) = ev.aice_version { set.insert(v.as_str()); } }
    for ev in snapshot.errors_events.iter() { if let Some(ref v) = ev.aice_version { set.insert(v.as_str()); } }
    for v in snapshot.routing_versions.iter().flatten() { set.insert(v.as_str()); }
    for g in snapshot.grouped.iter() { for o in &g.occurrences { if let Some(ref v) = o.aice_version { set.insert(v.as_str()); } } }
    sort_versions_desc(set.into_iter().map(str::to_string))
}

pub(crate) fn normalize_gains_hint(telemetry_path_or_dir: Option<&Path>) -> Option<PathBuf> {
    telemetry_path_or_dir.map(|p| {
        if p.is_dir() || (!p.exists() && p.extension().is_none_or(|e| e != "jsonl")) { p.join("gains.jsonl") } else { p.to_path_buf() }
    })
}

pub(crate) fn compute_snapshot_key(
    telemetry_path_or_dir: Option<&Path>, transcripts_dir: Option<&Path>, include_default_transcripts: bool,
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
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>, transcripts_dir: Option<&Path>,
) -> CentralTelemetrySnapshot {
    load_central_problems_snapshot_with_mode(cache, telemetry_path_or_dir, transcripts_dir, true)
}

pub(crate) fn load_central_problems_snapshot_with_mode(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, include_default_transcripts: bool,
) -> CentralTelemetrySnapshot {
    load_central_problems_snapshot_core(cache, telemetry_path_or_dir, transcripts_dir, include_default_transcripts, None)
}

pub(crate) fn load_central_problems_snapshot_core(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, include_default_transcripts: bool,
    force_tr_miss_budget: Option<usize>,
) -> CentralTelemetrySnapshot {
    let hint = normalize_gains_hint(telemetry_path_or_dir);
    let gains_path = resolve_gains_path_with(hint.as_deref(), &std_env);
    let errors_path = resolve_errors_path_with(hint.as_deref(), &std_env);
    let routing_path = resolve_routing_path_with(hint.as_deref(), &std_env);
    let state_path = resolve_problems_state_path_with(hint.as_deref(), &std_env);
    let (key, explicit_tr) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, include_default_transcripts);
    if force_tr_miss_budget.is_none()
        && let Some((ref old_key, at, ref snap)) = cache.last_snapshot
        && *old_key == key
        && (explicit_tr || !include_default_transcripts || at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL)
    {
        return snap.clone();
    }

    cache.last_snapshot = None;
    let telemetry_dir = gains_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let (gains_events, gains_pats) = load_cached_gains(cache, &gains_path);
    let (errors_events, errors_pats) = load_cached_errors(cache, &errors_path);
    let (routing_events, raw_routing_versions, raw_routing_pats) = load_cached_routing(cache, &routing_path);
    let (state, state_corrupt) = load_cached_state(cache, &state_path);
    let tr = load_transcripts_cached(cache, &telemetry_dir, transcripts_dir, include_default_transcripts, &key.explicit_tr, force_tr_miss_budget);

    // Build sorted (timestamp_ms, version) timeline from gains/errors so transcript & routing events inherit active version!
    let version_timeline = VersionTimeline::build(&gains_events, &errors_events);
    let routing_versions = Arc::new(version_timeline.apply_to_routing_versions(&routing_events, &raw_routing_versions));
    let mut routing_pats = (*raw_routing_pats).clone();
    version_timeline.apply_to_problem_events(&mut routing_pats);
    let mut tr_events = (*tr.raw_events).clone();
    version_timeline.apply_to_problem_events(&mut tr_events);
    let mut anomalies_vec = (*tr.anomalies).clone();
    version_timeline.apply_to_anomalies(&mut anomalies_vec);

    let rkey = (key.gains.clone(), key.errors.clone(), key.routing.clone());
    let (gain_report_all_cell, gain_report_clean, project_events_cell) = match cache.gain_reports {
        Some((ref old_rk, ref all_cell, ref clean_r, ref pe_cell)) if *old_rk == rkey => (Arc::clone(all_cell), Arc::clone(clean_r), Arc::clone(pe_cell)),
        _ => {
            cache.gain_reports = None;
            let all_cell = Arc::new(OnceLock::new());
            let clean_r = Arc::new(build_gain_report_from_slices(
                gains_path.clone(), &GainQuery { project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: true },
                &gains_events, &errors_events, &routing_events,
            ));
            let pe_cell = Arc::new(OnceLock::new());
            cache.gain_reports = Some((rkey, Arc::clone(&all_cell), Arc::clone(&clean_r), Arc::clone(&pe_cell)));
            (all_cell, clean_r, pe_cell)
        }
    };

    let include_host_health = !is_ephemeral_path(&telemetry_dir) && !explicit_tr && include_default_transcripts;
    let home_opt = include_host_health.then(|| std_env("HOME").map(PathBuf::from)).flatten();
    let mut obs_roots = BTreeSet::new();
    for p in &gain_report_clean.projects { obs_roots.insert(p.project_root.clone()); }
    for r in &tr.observed_roots { obs_roots.insert(r.clone()); }
    let obs_vec: Vec<String> = obs_roots.iter().cloned().collect();
    let db_stat = if include_host_health { cache.db_status.clone() } else { ConversationDbStatus { status: "ok".into(), ..Default::default() } };
    let (system_health, health_events) = evaluate_system_health_with_events(home_opt.as_deref(), &obs_vec, db_stat);

    let mut raw_non_manual = merge_and_dedup_cross_source(&errors_pats, &gains_pats, &routing_pats, &tr_events, health_events, &tr.cleared_splices, &errors_events);
    let mut known_roots: BTreeSet<String> = obs_roots;
    for ev in gains_events.iter() { if !ev.project_root.is_empty() { known_roots.insert(normalize_root(&ev.project_root)); } }
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    for ev in &mut raw_non_manual {
        if !ev.occurrence.project_root.is_empty() && !ev.occurrence.project_root.starts_with('<')
            && !is_ephemeral_path(Path::new(&ev.occurrence.project_root))
        {
            let rolled = canonical_repo_root(&ev.occurrence.project_root, Some(&known_roots), &mut repo_memo);
            if rolled != normalize_root(&ev.occurrence.project_root)
                && let Some(bn) = Path::new(&rolled).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty())
            {
                ev.occurrence.project_name = bn.to_string();
            }
            ev.occurrence.project_root = rolled;
        }
    }
    if !gains_events.is_empty() {
        let active_roots: HashSet<&str> = gain_report_clean.projects.iter().filter(|p| p.calls > 0).map(|p| p.project_root.as_str()).collect();
        raw_non_manual.retain(|ev| ev.category != "swarm_silent_native_bypass" || active_roots.contains(ev.occurrence.project_root.as_str()));
    }
    for a in &mut anomalies_vec {
        if !a.project_root.is_empty() && !is_ephemeral_path(Path::new(&a.project_root)) {
            a.project_root = canonical_repo_root(&a.project_root, Some(&known_roots), &mut repo_memo);
        }
    }
    let (mut first_ms, mut last_ms) = (u64::MAX, 0u64);
    let mut touch = |ts: u64| { if ts > 0 { first_ms = first_ms.min(ts); last_ms = last_ms.max(ts); } };
    for e in gains_events.iter() { touch(e.timestamp_ms); }
    for e in errors_events.iter() { touch(e.timestamp_ms); }
    for e in routing_events.iter() { touch(e.timestamp_ms); }
    for e in &raw_non_manual { touch(e.occurrence.timestamp_ms); }
    if first_ms == u64::MAX { first_ms = 0; }
    let grouped = Arc::new(build_grouped_problems(raw_non_manual, &state));
    let built_logs = build_log_index(&errors_events, &gains_events, &routing_events, &grouped, &known_roots, tr.ephemeral_skipped);
    let history_coverage = HistoryCoverage {
        first_seen_ms: first_ms, last_seen_ms: last_ms,
        total_error_rows: errors_events.len(), benign_errors_excluded: built_logs.benign_error_rows,
        total_gain_rows: gains_events.len(), total_routing_rows: routing_events.len(),
        real_transcripts_scanned: tr.real_scanned, total_real_transcripts_found: tr.total_real_found,
        transcripts_indexed: tr.real_scanned, transcripts_total_real: tr.total_real_found,
        transcripts_pending: tr.pending_backfill, backfill_complete: tr.pending_backfill == 0,
        transcript_index_mode: tr.index_mode, ephemeral_transcripts_skipped: tr.ephemeral_skipped,
        db_workspace_entries_loaded: if explicit_tr { 0 } else { cache.db_workspaces.len() },
        oldest_scanned_transcript_ms: tr.oldest_scanned_transcript_ms,
    };
    let snap = CentralTelemetrySnapshot {
        telemetry_dir, state_path, state_corrupt, now_ms: current_epoch_ms(),
        history_coverage, system_health, grouped, state, gains_path,
        gains_events, errors_events, routing_events, routing_versions,
        gain_report_all_cell, gain_report_clean, project_events_cell, version_timeline,
        log_index: Arc::new(built_logs.entries), error_meta: Arc::new(built_logs.error_meta),
        ephemeral_excluded: built_logs.ephemeral_excluded, anomalies: Arc::new(anomalies_vec),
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
    crate::problems_scope::patch_problem_state_impl(cache, telemetry_path_or_dir, transcripts_dir, id_or_fp, patch)
}

pub fn create_manual_problem(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, input: &ManualProblemInput,
) -> Result<ProblemSummary, String> {
    crate::problems_scope::create_manual_problem_impl(cache, telemetry_path_or_dir, transcripts_dir, input)
}

#[allow(clippy::too_many_arguments)]
pub fn bulk_solve_problems_before_version(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, target_version: &str, hide_ephemeral: bool,
    before_ts_ms: Option<u64>, resolution_note: Option<&str>,
) -> Result<BulkSolveResult, String> {
    let scope = BulkSolveScope { hide_ephemeral, ..BulkSolveScope::default() };
    bulk_solve_problems_before_version_scoped(cache, telemetry_path_or_dir, transcripts_dir, target_version, &scope, before_ts_ms, resolution_note)
}

#[allow(clippy::too_many_arguments)]
pub fn bulk_solve_problems_before_version_scoped(
    cache: &mut CentralTelemetryCache, telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>, target_version: &str, scope: &BulkSolveScope,
    before_ts_ms: Option<u64>, resolution_note: Option<&str>,
) -> Result<BulkSolveResult, String> {
    crate::problems_scope::bulk_solve_scoped_impl(cache, telemetry_path_or_dir, transcripts_dir, target_version, scope, before_ts_ms, resolution_note)
}
