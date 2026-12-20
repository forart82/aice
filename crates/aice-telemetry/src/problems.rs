use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::analyze_transcript_db::{agy_db_roots, load_agy_db_workspaces};
use crate::analyze_transcript_scan::discover_transcript_files;
use crate::env::{resolve_errors_path_with, resolve_gains_path_with, resolve_routing_path_with, std_env};
use crate::error_log::TelemetryErrorEvent;
use crate::gain_report::{FullGainReport, GainQuery};
use crate::ledger::{load_routing_events, load_telemetry_events, stream_jsonl_lines};
use crate::ledger_read::resolve_problems_state_path_with;
use crate::patterns::{
    RawProblemEvent, detect_error_events, detect_gain_patterns, detect_routing_fallback_spikes,
};
use crate::patterns_transcript::{CachedTranscriptPatterns, parse_transcript_patterns};
use crate::problems_query::{build_grouped_problems, compute_session_anomalies};
pub use crate::problems_projects::{get_project_detail, list_projects};
pub use crate::problems_query::{get_problem_detail, query_problems};
use crate::problems_types::{
    ManualProblemInput, ProblemCounts, ProblemFilter, ProblemKind, ProblemOccurrence,
    ProblemStatePatch, ProblemSummary, SessionAnomaly,
};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;
use crate::time_hash::current_epoch_ms;
use crate::triage_store::{
    ProblemsStateFile, apply_state_patch_locked, insert_manual_problem_locked,
    load_problems_state_lenient,
};

const MAX_DEFAULT_LIVE_TRANSCRIPTS: usize = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    mtime_ns: u128,
    byte_len: u64,
}

#[derive(Debug, Default)]
pub struct CentralTelemetryCache {
    gains: Option<(FileStamp, Vec<TelemetryEvent>)>,
    errors: Option<(FileStamp, Vec<TelemetryErrorEvent>)>,
    routing: Option<(FileStamp, Vec<RoutingEvent>)>,
    state: Option<(FileStamp, ProblemsStateFile, bool)>,
    db_stamps: Vec<FileStamp>,
    db_workspaces: BTreeMap<String, Vec<String>>,
    transcripts: BTreeMap<PathBuf, CachedTranscriptPatterns>,
}

#[derive(Debug, Clone)]
pub(crate) struct GroupedProblem {
    pub id: String,
    pub fingerprint: String,
    pub title: String,
    pub category: String,
    pub kind: ProblemKind,
    pub occurrences: Vec<ProblemOccurrence>,
}

#[derive(Debug, Clone)]
pub struct CentralTelemetrySnapshot {
    pub telemetry_dir: PathBuf,
    pub state_path: PathBuf,
    pub state_corrupt: bool,
    pub now_ms: u64,
    pub(crate) grouped: Vec<GroupedProblem>,
    pub(crate) state: ProblemsStateFile,
    pub(crate) gains_events: Vec<TelemetryEvent>,
    pub(crate) routing_events: Vec<RoutingEvent>,
    pub(crate) gain_report: FullGainReport,
    pub anomalies: Vec<SessionAnomaly>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    Some(FileStamp { path: path.to_path_buf(), mtime_ns, byte_len: meta.len() })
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

fn load_cached_errors(cache: &mut CentralTelemetryCache, path: &Path) -> Vec<TelemetryErrorEvent> {
    let Some(stamp) = file_stamp(path) else { cache.errors = None; return Vec::new(); };
    if let Some((ref old, ref data)) = cache.errors && *old == stamp { return data.clone(); }
    let mut data = Vec::new();
    let _ = stream_jsonl_lines(path, |line| {
        if let Some(ev) = TelemetryErrorEvent::from_json_line(line) { data.push(ev); }
    });
    cache.errors = Some((stamp, data.clone()));
    data
}

fn load_cached_gains(cache: &mut CentralTelemetryCache, path: &Path) -> Vec<TelemetryEvent> {
    let Some(stamp) = file_stamp(path) else { cache.gains = None; return Vec::new(); };
    if let Some((ref old, ref data)) = cache.gains && *old == stamp { return data.clone(); }
    let data = load_telemetry_events(path, false);
    cache.gains = Some((stamp, data.clone()));
    data
}

fn load_cached_routing(cache: &mut CentralTelemetryCache, path: &Path) -> Vec<RoutingEvent> {
    let Some(stamp) = file_stamp(path) else { cache.routing = None; return Vec::new(); };
    if let Some((ref old, ref data)) = cache.routing && *old == stamp { return data.clone(); }
    let data = load_routing_events(path, false);
    cache.routing = Some((stamp, data.clone()));
    data
}

fn load_cached_state(cache: &mut CentralTelemetryCache, path: &Path) -> (ProblemsStateFile, bool) {
    let Some(stamp) = file_stamp(path) else { cache.state = None; return (ProblemsStateFile::default(), false); };
    if let Some((ref old, ref st, corrupt)) = cache.state && *old == stamp { return (st.clone(), corrupt); }
    let (st, corrupt) = load_problems_state_lenient(path);
    cache.state = Some((stamp, st.clone(), corrupt));
    (st, corrupt)
}

fn refresh_db_workspaces(cache: &mut CentralTelemetryCache) {
    let roots = agy_db_roots();
    let stamps: Vec<FileStamp> = roots
        .iter()
        .filter_map(|r| file_stamp(&r.join("conversation_summaries.db")))
        .collect();
    if stamps != cache.db_stamps {
        cache.db_workspaces = load_agy_db_workspaces(&roots);
        cache.db_stamps = stamps;
    }
}

fn load_transcript_patterns_cached(
    cache: &mut CentralTelemetryCache,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
) -> (Vec<RawProblemEvent>, Vec<SessionAnomaly>) {
    let explicit_mode = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    if !explicit_mode && !include_default_transcripts {
        return (Vec::new(), Vec::new());
    }
    let mut files = discover_transcript_files(transcripts_dir);
    if !explicit_mode && files.len() > MAX_DEFAULT_LIVE_TRANSCRIPTS { files.truncate(MAX_DEFAULT_LIVE_TRANSCRIPTS); }
    if files.iter().any(|p| p.to_string_lossy().contains(".system_generated")) { refresh_db_workspaces(cache); }
    let (mut keep, mut raw_events, mut candidates) = (BTreeMap::new(), Vec::new(), Vec::new());
    for path in files {
        let Some(st) = file_stamp(&path) else { continue };
        let parsed = match cache.transcripts.get(&path) {
            Some(ex) if ex.mtime_ns == st.mtime_ns && ex.byte_len == st.byte_len => ex.clone(),
            _ => match parse_transcript_patterns(&path, st.mtime_ns, st.byte_len, &cache.db_workspaces) {
                Some(p) => p, None => continue,
            },
        };
        raw_events.extend(parsed.events.iter().cloned());
        if let Some(ref c) = parsed.anomaly_candidate { candidates.push(c.clone()); }
        keep.insert(path, parsed);
    }
    cache.transcripts = keep;
    let anomalies = compute_session_anomalies(candidates);
    for a in &anomalies {
        let name = Path::new(&a.project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
        raw_events.push(RawProblemEvent {
            fingerprint: "pat:session_anomaly".to_string(),
            title: "Outlier session anomaly (top 5% turns/reads per file)".to_string(),
            category: "session_anomaly".to_string(),
            kind: ProblemKind::SilentPattern,
            occurrence: ProblemOccurrence {
                timestamp_ms: current_epoch_ms(), project_root: a.project_root.clone(), project_name: name,
                file_path: a.session_id.clone(), operation: "session".to_string(), surface: "transcript".to_string(),
                agent: "transcript".to_string(), aice_version: None, wasted_tokens: a.extra_read_turns * 200,
                extra_turns: a.extra_read_turns,
                message: format!("Session {} used {:.1} turns/file ({} turns, {} files, {:.1} reads/file)", a.session_id, a.turns_per_file, a.turns, a.files_touched, a.reads_per_file),
                turn_replay: Vec::new(),
            },
        });
    }
    (raw_events, anomalies)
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
    let telemetry_dir = gains_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let gains_events = load_cached_gains(cache, &gains_path);
    let errors = load_cached_errors(cache, &errors_path);
    let routing_events = load_cached_routing(cache, &routing_path);
    let (state, state_corrupt) = load_cached_state(cache, &state_path);
    let (tr_events, anomalies) = load_transcript_patterns_cached(cache, transcripts_dir, include_default_transcripts);
    let mut raw = Vec::new();
    raw.extend(detect_error_events(&errors));
    raw.extend(detect_gain_patterns(&gains_events));
    raw.extend(detect_routing_fallback_spikes(&routing_events));
    raw.extend(tr_events);
    let grouped = build_grouped_problems(raw, &state);
    let gain_report = load_gain_report_base(&GainQuery {
        project: None, unique: false, telemetry_path: Some(gains_path), drop_ephemeral: false,
    });
    CentralTelemetrySnapshot { telemetry_dir, state_path, state_corrupt, now_ms: current_epoch_ms(), grouped, state, gains_events, routing_events, gain_report, anomalies }
}

pub(crate) fn summarize_problems_for_cli(
    telemetry_path: Option<&Path>,
    transcripts_dir: Option<&Path>,
    project: Option<&str>,
    hide_ephemeral: bool,
    include_default_transcripts: bool,
) -> (ProblemCounts, Vec<ProblemSummary>) {
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot_with_mode(&mut cache, telemetry_path, transcripts_dir, include_default_transcripts);
    let resp = query_problems(&snap, &ProblemFilter { project: project.map(str::to_string), hide_ephemeral, ..ProblemFilter::default() });
    let top = resp.problems.into_iter().take(5).collect();
    (resp.counts, top)
}

pub(crate) fn load_gain_report_base(query: &GainQuery) -> FullGainReport {
    crate::gain_report::build_gain_report_core(query)
}

pub fn patch_problem_state(
    cache: &mut CentralTelemetryCache,
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
    id_or_fp: &str,
    patch: &ProblemStatePatch,
) -> Result<ProblemSummary, String> {
    let snap = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    let target = snap
        .grouped
        .iter()
        .find(|g| g.id == id_or_fp || g.fingerprint == id_or_fp)
        .ok_or_else(|| format!("problem not found: {id_or_fp}"))?;
    let max_ts = target.occurrences.iter().map(|o| o.timestamp_ms).max().unwrap_or(0);
    let fp = target.fingerprint.clone();
    let tid = target.id.clone();
    let _ = apply_state_patch_locked(&snap.state_path, &fp, patch, max_ts, current_epoch_ms())?;
    let refreshed = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    get_problem_detail(&refreshed, &tid)
        .map(|d| d.summary)
        .ok_or_else(|| format!("problem disappeared after update: {tid}"))
}

pub fn create_manual_problem(
    cache: &mut CentralTelemetryCache,
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
    input: &ManualProblemInput,
) -> Result<ProblemSummary, String> {
    let hint = normalize_gains_hint(telemetry_path_or_dir);
    let state_path = resolve_problems_state_path_with(hint.as_deref(), &std_env);
    let rec = insert_manual_problem_locked(&state_path, input)?;
    let refreshed = load_central_problems_snapshot(cache, telemetry_path_or_dir, transcripts_dir);
    get_problem_detail(&refreshed, &rec.id)
        .map(|d| d.summary)
        .ok_or_else(|| format!("created manual problem not found: {}", rec.id))
}
