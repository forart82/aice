use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::analyze_transcript_db::{agy_db_roots, load_agy_db_workspaces_with_status};
use crate::env::std_env;
use crate::error_log::TelemetryErrorEvent;
use crate::gain_report::FullGainReport;
use crate::ledger::{load_routing_events, load_telemetry_events, stream_jsonl_lines};
use crate::patterns::{
    RawProblemEvent, detect_error_events, detect_gain_patterns, detect_routing_fallback_spikes,
};
use crate::patterns_transcript::CachedTranscriptPatterns;
use crate::problems::CentralTelemetrySnapshot;
use crate::problems_transcripts::load_and_parse_transcripts;
use crate::problems_types::{ConversationDbStatus, SessionAnomaly};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;
use crate::triage_store::{ProblemsStateFile, load_problems_state_lenient};

pub(crate) const DEFAULT_TRANSCRIPT_RESCAN_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp { pub path: PathBuf, pub mtime_ns: u128, pub byte_len: u64 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotKey {
    pub gains: Option<FileStamp>,
    pub errors: Option<FileStamp>,
    pub routing: Option<FileStamp>,
    pub state: Option<FileStamp>,
    pub explicit_tr: Vec<FileStamp>,
    pub transcripts_dir: Option<PathBuf>,
    pub include_default_tr: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct TranscriptCacheEntry {
    pub checked_at: Instant,
    pub explicit_mode: bool,
    pub dir: Option<PathBuf>,
    pub explicit_stamps: Vec<FileStamp>,
    pub raw_events: Arc<Vec<RawProblemEvent>>,
    pub anomalies: Arc<Vec<SessionAnomaly>>,
    pub observed_roots: Vec<String>,
    pub real_scanned: usize,
    pub ephemeral_skipped: usize,
}

pub(crate) type ReportsCacheKey = (Option<FileStamp>, Option<FileStamp>, Option<FileStamp>);
type CachedSource<T> = Option<(FileStamp, Arc<Vec<T>>, Arc<Vec<RawProblemEvent>>)>;

#[derive(Debug, Default)]
pub struct CentralTelemetryCache {
    gains: CachedSource<TelemetryEvent>,
    errors: CachedSource<TelemetryErrorEvent>,
    routing: CachedSource<RoutingEvent>,
    state: Option<(FileStamp, ProblemsStateFile, bool)>,
    db_stamps: Vec<FileStamp>,
    pub(crate) db_workspaces: BTreeMap<String, Vec<String>>,
    pub(crate) db_status: ConversationDbStatus,
    transcripts: BTreeMap<PathBuf, CachedTranscriptPatterns>,
    tr_cache: Option<TranscriptCacheEntry>,
    pub(crate) gain_reports: Option<(ReportsCacheKey, Arc<FullGainReport>, Arc<FullGainReport>)>,
    pub(crate) last_snapshot: Option<(SnapshotKey, Instant, CentralTelemetrySnapshot)>,
}

pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(FileStamp { path: path.to_path_buf(), mtime_ns, byte_len: meta.len() })
}

pub(crate) fn load_cached_gains(
    cache: &mut CentralTelemetryCache,
    path: &Path,
) -> (Arc<Vec<TelemetryEvent>>, Arc<Vec<RawProblemEvent>>) {
    let Some(stamp) = file_stamp(path) else {
        cache.gains = None;
        return (Arc::new(Vec::new()), Arc::new(Vec::new()));
    };
    if let Some((ref old, ref data, ref pats)) = cache.gains && *old == stamp {
        return (Arc::clone(data), Arc::clone(pats));
    }
    cache.gains = None;
    let data = Arc::new(load_telemetry_events(path, false));
    let pats = Arc::new(detect_gain_patterns(&data));
    cache.gains = Some((stamp, Arc::clone(&data), Arc::clone(&pats)));
    (data, pats)
}

pub(crate) fn load_cached_errors(
    cache: &mut CentralTelemetryCache,
    path: &Path,
) -> (Arc<Vec<TelemetryErrorEvent>>, Arc<Vec<RawProblemEvent>>) {
    let Some(stamp) = file_stamp(path) else {
        cache.errors = None;
        return (Arc::new(Vec::new()), Arc::new(Vec::new()));
    };
    if let Some((ref old, ref data, ref pats)) = cache.errors && *old == stamp {
        return (Arc::clone(data), Arc::clone(pats));
    }
    cache.errors = None;
    let mut vec = Vec::new();
    let _ = stream_jsonl_lines(path, |line| {
        if let Some(ev) = TelemetryErrorEvent::from_json_line(line) {
            vec.push(ev);
        }
    });
    let data = Arc::new(vec);
    let pats = Arc::new(detect_error_events(&data));
    cache.errors = Some((stamp, Arc::clone(&data), Arc::clone(&pats)));
    (data, pats)
}

pub(crate) fn load_cached_routing(
    cache: &mut CentralTelemetryCache,
    path: &Path,
) -> (Arc<Vec<RoutingEvent>>, Arc<Vec<RawProblemEvent>>) {
    let Some(stamp) = file_stamp(path) else {
        cache.routing = None;
        return (Arc::new(Vec::new()), Arc::new(Vec::new()));
    };
    if let Some((ref old, ref data, ref pats)) = cache.routing && *old == stamp {
        return (Arc::clone(data), Arc::clone(pats));
    }
    cache.routing = None;
    let data = Arc::new(load_routing_events(path, false));
    let pats = Arc::new(detect_routing_fallback_spikes(&data));
    cache.routing = Some((stamp, Arc::clone(&data), Arc::clone(&pats)));
    (data, pats)
}

pub(crate) fn load_cached_state(
    cache: &mut CentralTelemetryCache,
    path: &Path,
) -> (ProblemsStateFile, bool) {
    let Some(stamp) = file_stamp(path) else {
        cache.state = None;
        return (ProblemsStateFile::default(), false);
    };
    if let Some((ref old, ref st, corrupt)) = cache.state && *old == stamp {
        return (st.clone(), corrupt);
    }
    let (st, corrupt) = load_problems_state_lenient(path);
    cache.state = Some((stamp, st.clone(), corrupt));
    (st, corrupt)
}

fn refresh_db_workspaces(cache: &mut CentralTelemetryCache) {
    let roots = agy_db_roots();
    let mut stamps = Vec::new();
    for r in &roots {
        if let Some(s) = file_stamp(&r.join("conversation_summaries.db")) { stamps.push(s); }
        if let Some(s) = file_stamp(&r.join("conversation_summaries.db-wal")) { stamps.push(s); }
    }
    if stamps != cache.db_stamps || cache.db_status.status.is_empty() {
        let (ws, status) = load_agy_db_workspaces_with_status(&roots);
        cache.db_workspaces = ws;
        cache.db_status = status;
        cache.db_stamps = stamps;
    }
}

pub(crate) fn load_transcripts_cached(
    cache: &mut CentralTelemetryCache,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
    explicit_stamps: &[FileStamp],
) -> TranscriptCacheEntry {
    let explicit_mode = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    if !explicit_mode && !include_default_transcripts {
        return TranscriptCacheEntry {
            checked_at: Instant::now(), explicit_mode: false, dir: None, explicit_stamps: Vec::new(),
            raw_events: Arc::new(Vec::new()), anomalies: Arc::new(Vec::new()), observed_roots: Vec::new(),
            real_scanned: 0, ephemeral_skipped: 0,
        };
    }
    let dir_buf = transcripts_dir.map(Path::to_path_buf);
    if let Some(ref ex) = cache.tr_cache
        && ex.explicit_mode == explicit_mode
        && ex.dir == dir_buf
        && ((explicit_mode && ex.explicit_stamps == explicit_stamps)
            || (!explicit_mode && ex.checked_at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL))
    {
        return ex.clone();
    }
    if !explicit_mode {
        refresh_db_workspaces(cache);
    }
    let loaded = load_and_parse_transcripts(
        &mut cache.transcripts,
        transcripts_dir,
        &cache.db_workspaces,
        |p| file_stamp(p).map(|s| (s.mtime_ns, s.byte_len)),
    );
    let entry = TranscriptCacheEntry {
        checked_at: Instant::now(),
        explicit_mode,
        dir: dir_buf,
        explicit_stamps: explicit_stamps.to_vec(),
        raw_events: Arc::new(loaded.raw_events),
        anomalies: Arc::new(loaded.anomalies),
        observed_roots: loaded.observed_roots,
        real_scanned: loaded.real_scanned,
        ephemeral_skipped: loaded.ephemeral_skipped,
    };
    cache.tr_cache = Some(entry.clone());
    entry
}
