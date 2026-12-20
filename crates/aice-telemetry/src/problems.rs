use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::analyze_transcript_db::{agy_db_roots, load_agy_db_workspaces};
use crate::analyze_transcript_scan::discover_transcript_files;
use crate::env::{resolve_errors_path_with, resolve_gains_path_with, resolve_routing_path_with, std_env};
use crate::error_log::TelemetryErrorEvent;
use crate::gain_report::{FullGainReport, GainQuery, build_gain_report_core};
use crate::ledger::{load_routing_events, load_telemetry_events, stream_jsonl_lines};
use crate::ledger_read::resolve_problems_state_path_with;
use crate::patterns::{
    RawProblemEvent, detect_error_events, detect_gain_patterns, detect_routing_fallback_spikes,
};
use crate::patterns_transcript::{CachedTranscriptPatterns, parse_transcript_patterns};
pub use crate::problems_projects::{get_project_detail, list_projects};
use crate::problems_query::{build_grouped_problems, compute_session_anomalies};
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
const DEFAULT_TRANSCRIPT_RESCAN_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp { path: PathBuf, mtime_ns: u128, byte_len: u64 }

#[derive(Debug, Clone, PartialEq, Eq)]
struct DataStamps {
    gains: Option<FileStamp>, errors: Option<FileStamp>, routing: Option<FileStamp>,
    explicit_tr: Vec<FileStamp>, transcripts_dir: Option<PathBuf>, include_default_tr: bool,
}

#[derive(Debug, Clone)]
struct BaseCache {
    stamps: DataStamps, tr_checked_at: Instant, raw_non_manual: Vec<RawProblemEvent>,
    gains_events: Arc<Vec<TelemetryEvent>>, routing_events: Arc<Vec<RoutingEvent>>,
    gain_report: Arc<FullGainReport>, gain_report_clean: Arc<FullGainReport>, anomalies: Arc<Vec<SessionAnomaly>>,
}

#[derive(Debug, Default)]
pub struct CentralTelemetryCache {
    gains: Option<(FileStamp, Arc<Vec<TelemetryEvent>>)>, errors: Option<(FileStamp, Vec<TelemetryErrorEvent>)>,
    routing: Option<(FileStamp, Arc<Vec<RoutingEvent>>)>, state: Option<(FileStamp, ProblemsStateFile, bool)>,
    db_stamps: Vec<FileStamp>, db_workspaces: BTreeMap<String, Vec<String>>,
    transcripts: BTreeMap<PathBuf, CachedTranscriptPatterns>,
    tr_cache: Option<(Instant, Vec<RawProblemEvent>, Arc<Vec<SessionAnomaly>>)>,
    base: Option<BaseCache>, last_snapshot: Option<(DataStamps, Option<FileStamp>, CentralTelemetrySnapshot)>,
}

#[derive(Debug, Clone)]
pub(crate) struct GroupedProblem {
    pub id: String, pub fingerprint: String, pub title: String,
    pub category: String, pub kind: ProblemKind, pub occurrences: Vec<ProblemOccurrence>,
}

#[derive(Debug, Clone)]
pub struct CentralTelemetrySnapshot {
    pub telemetry_dir: PathBuf, pub state_path: PathBuf, pub state_corrupt: bool, pub now_ms: u64,
    pub(crate) grouped: Arc<Vec<GroupedProblem>>, pub(crate) state: ProblemsStateFile,
    pub(crate) gains_events: Arc<Vec<TelemetryEvent>>, pub(crate) routing_events: Arc<Vec<RoutingEvent>>,
    pub(crate) gain_report: Arc<FullGainReport>, pub(crate) gain_report_clean: Arc<FullGainReport>, pub anomalies: Arc<Vec<SessionAnomaly>>,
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

fn load_cached_gains(cache: &mut CentralTelemetryCache, path: &Path) -> Arc<Vec<TelemetryEvent>> {
    let Some(stamp) = file_stamp(path) else { cache.gains = None; return Arc::new(Vec::new()); };
    if let Some((ref old, ref data)) = cache.gains && *old == stamp { return Arc::clone(data); }
    let data = Arc::new(load_telemetry_events(path, false));
    cache.gains = Some((stamp, Arc::clone(&data)));
    data
}

fn load_cached_routing(cache: &mut CentralTelemetryCache, path: &Path) -> Arc<Vec<RoutingEvent>> {
    let Some(stamp) = file_stamp(path) else { cache.routing = None; return Arc::new(Vec::new()); };
    if let Some((ref old, ref data)) = cache.routing && *old == stamp { return Arc::clone(data); }
    let data = Arc::new(load_routing_events(path, false));
    cache.routing = Some((stamp, Arc::clone(&data)));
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
    let stamps: Vec<FileStamp> = roots.iter().filter_map(|r| file_stamp(&r.join("conversation_summaries.db"))).collect();
    if stamps != cache.db_stamps {
        cache.db_workspaces = load_agy_db_workspaces(&roots);
        cache.db_stamps = stamps;
    }
}

fn load_transcript_patterns_cached(
    cache: &mut CentralTelemetryCache,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
) -> (Vec<RawProblemEvent>, Arc<Vec<SessionAnomaly>>) {
    let explicit_mode = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    if !explicit_mode && !include_default_transcripts {
        return (Vec::new(), Arc::new(Vec::new()));
    }
    if !explicit_mode && let Some((at, ref evs, ref ans)) = cache.tr_cache && at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL {
        return (evs.clone(), Arc::clone(ans));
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
    let flagged = compute_session_anomalies(candidates);
    let mut anomalies = Vec::with_capacity(flagged.len());
    for (a, last_ts_ms) in flagged {
        let name = Path::new(&a.project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
        raw_events.push(RawProblemEvent {
            fingerprint: "pat:session_anomaly".to_string(),
            title: "Outlier session anomaly (top 5% turns/reads per file)".to_string(),
            category: "session_anomaly".to_string(),
            kind: ProblemKind::SilentPattern,
            occurrence: ProblemOccurrence {
                timestamp_ms: last_ts_ms, project_root: a.project_root.clone(), project_name: name,
                file_path: a.session_id.clone(), operation: "session".to_string(), surface: "transcript".to_string(),
                agent: "transcript".to_string(), aice_version: None, wasted_tokens: a.extra_read_turns * 200,
                extra_turns: a.extra_read_turns,
                message: format!("Session {} used {:.1} turns/file ({} turns, {} files, {:.1} reads/file)", a.session_id, a.turns_per_file, a.turns, a.files_touched, a.reads_per_file),
                turn_replay: Vec::new(),
            },
        });
        anomalies.push(a);
    }
    let ans = Arc::new(anomalies);
    if !explicit_mode {
        cache.tr_cache = Some((Instant::now(), raw_events.clone(), Arc::clone(&ans)));
    }
    (raw_events, ans)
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
    let explicit_tr_files = if explicit_tr { discover_transcript_files(transcripts_dir) } else { Vec::new() };
    let explicit_stamps: Vec<FileStamp> = explicit_tr_files.iter().filter_map(|p| file_stamp(p)).collect();
    let data_stamps = DataStamps {
        gains: file_stamp(&gains_path), errors: file_stamp(&errors_path), routing: file_stamp(&routing_path),
        explicit_tr: explicit_stamps, transcripts_dir: transcripts_dir.map(Path::to_path_buf), include_default_tr: include_default_transcripts,
    };
    let state_stamp = file_stamp(&state_path);
    let can_reuse_base = cache.base.as_ref().is_some_and(|b| {
        b.stamps == data_stamps && (explicit_tr || !include_default_transcripts || b.tr_checked_at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL)
    });
    if can_reuse_base && let Some((ref ds, ref ss, ref snap)) = cache.last_snapshot && *ds == data_stamps && *ss == state_stamp {
        return snap.clone();
    }
    let (state, state_corrupt) = load_cached_state(cache, &state_path);
    let base = if can_reuse_base {
        cache.base.as_ref().unwrap().clone()
    } else {
        let gains_events = load_cached_gains(cache, &gains_path);
        let errors = load_cached_errors(cache, &errors_path);
        let routing_events = load_cached_routing(cache, &routing_path);
        let (tr_events, anomalies) = load_transcript_patterns_cached(cache, transcripts_dir, include_default_transcripts);
        let mut raw_non_manual = Vec::new();
        raw_non_manual.extend(detect_error_events(&errors));
        raw_non_manual.extend(detect_gain_patterns(&gains_events));
        raw_non_manual.extend(detect_routing_fallback_spikes(&routing_events));
        raw_non_manual.extend(tr_events);
        let gain_report = Arc::new(build_gain_report_core(&GainQuery {
            project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: false,
        }));
        let gain_report_clean = Arc::new(build_gain_report_core(&GainQuery {
            project: None, unique: false, telemetry_path: Some(gains_path.clone()), drop_ephemeral: true,
        }));
        let b = BaseCache { stamps: data_stamps.clone(), tr_checked_at: Instant::now(), raw_non_manual, gains_events, routing_events, gain_report, gain_report_clean, anomalies };
        cache.base = Some(b.clone());
        b
    };
    let telemetry_dir = gains_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let grouped = Arc::new(build_grouped_problems(base.raw_non_manual, &state));
    let snap = CentralTelemetrySnapshot {
        telemetry_dir, state_path, state_corrupt, now_ms: current_epoch_ms(), grouped, state,
        gains_events: base.gains_events, routing_events: base.routing_events, gain_report: base.gain_report, gain_report_clean: base.gain_report_clean, anomalies: base.anomalies,
    };
    cache.last_snapshot = Some((data_stamps, state_stamp, snap.clone()));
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
