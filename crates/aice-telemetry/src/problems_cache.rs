use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::analyze_transcript_db::{agy_db_roots, load_agy_db_workspaces_with_status};
use crate::env::{is_ephemeral_path, std_env};
use crate::error_log::TelemetryErrorEvent;
use crate::gain_report::FullGainReport;
use crate::ledger::{load_telemetry_events, stream_jsonl_lines};
use crate::ledger_read::load_routing_events_with_versions;
use crate::patterns::{
    RawProblemEvent, detect_error_events, detect_gain_patterns, detect_routing_fallback_spikes,
};
use crate::patterns_transcript::CachedTranscriptPatterns;
use crate::problems::CentralTelemetrySnapshot;
use crate::project_rollup::ProjectEventIndex;
use crate::problems_transcripts::{
    SYNC_STARTUP_MISS_BUDGET, load_and_parse_transcripts_budgeted,
};
use crate::problems_types::{ConversationDbStatus, SessionAnomaly};
use crate::record::TelemetryEvent;
use crate::routing::{RoutingEvent, parse_routing_line_with_version};
use crate::transcript_index::{
    TRANSCRIPT_INDEX_FILENAME, load_transcript_index, save_transcript_index,
};
use crate::triage_store::{ProblemsStateFile, load_problems_state_lenient};

pub(crate) const DEFAULT_TRANSCRIPT_RESCAN_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp { pub path: PathBuf, pub mtime_ns: u128, pub byte_len: u64, pub head_fp: [u8; 64] }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotKey {
    pub gains: Option<FileStamp>, pub errors: Option<FileStamp>,
    pub routing: Option<FileStamp>, pub state: Option<FileStamp>,
    pub explicit_tr: Vec<FileStamp>, pub transcripts_dir: Option<PathBuf>,
    pub include_default_tr: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct TranscriptCacheEntry {
    pub checked_at: Instant, pub explicit_mode: bool, pub dir: Option<PathBuf>,
    pub explicit_stamps: Vec<FileStamp>, pub raw_events: Arc<Vec<RawProblemEvent>>,
    pub anomalies: Arc<Vec<SessionAnomaly>>, pub cleared_splices: Arc<Vec<(u64, String, String)>>,
    pub observed_roots: Vec<String>,
    pub real_scanned: usize, pub total_real_found: usize, pub pending_backfill: usize,
    pub ephemeral_skipped: usize, pub oldest_scanned_transcript_ms: u64, pub index_mode: String,
}

pub(crate) type ReportsCacheKey = (Option<FileStamp>, Option<FileStamp>, Option<FileStamp>);
pub(crate) type LazyGainReport = Arc<OnceLock<Arc<FullGainReport>>>;
pub(crate) type LazyProjectIndex = Arc<OnceLock<Arc<ProjectEventIndex>>>;
pub(crate) type CachedGainReports = (ReportsCacheKey, LazyGainReport, Arc<FullGainReport>, LazyProjectIndex);
pub(crate) type LoadedRouting = (Arc<Vec<RoutingEvent>>, Arc<Vec<Option<String>>>, Arc<Vec<RawProblemEvent>>);
type CachedSource<T> = Option<(FileStamp, Arc<Vec<T>>, Arc<Vec<RawProblemEvent>>)>;
type CachedRouting = Option<(FileStamp, Arc<Vec<RoutingEvent>>, Arc<Vec<Option<String>>>, Arc<Vec<RawProblemEvent>>)>;

#[derive(Debug, Default)]
pub struct CentralTelemetryCache {
    gains: CachedSource<TelemetryEvent>,
    errors: CachedSource<TelemetryErrorEvent>,
    routing: CachedRouting,
    state: Option<(FileStamp, ProblemsStateFile, bool)>,
    db_stamps: Vec<FileStamp>,
    pub(crate) db_workspaces: BTreeMap<String, Vec<String>>,
    pub(crate) db_status: ConversationDbStatus,
    pub(crate) transcripts: BTreeMap<PathBuf, CachedTranscriptPatterns>,
    pub(crate) transcript_index_loaded: bool,
    pub(crate) tr_cache: Option<TranscriptCacheEntry>,
    pub(crate) gain_reports: Option<CachedGainReports>,
    pub(crate) last_snapshot: Option<(SnapshotKey, Instant, CentralTelemetrySnapshot)>,
}

pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let mut head_fp = [0u8; 64];
    if meta.len() > 0 && let Ok(mut f) = File::open(path) { let _ = f.read(&mut head_fp); }
    Some(FileStamp { path: path.to_path_buf(), mtime_ns, byte_len: meta.len(), head_fp })
}

fn can_tail_append(old: &FileStamp, cur: &FileStamp) -> bool {
    if old.byte_len == 0 || cur.byte_len <= old.byte_len || old.head_fp != cur.head_fp { return false; }
    let Ok(mut f) = File::open(&cur.path) else { return false };
    if f.seek(SeekFrom::Start(old.byte_len - 1)).is_err() { return false; }
    let mut b = [0u8; 1];
    f.read_exact(&mut b).is_ok() && b[0] == b'\n'
}

fn stream_tail_from(path: &Path, offset: u64, mut on_line: impl FnMut(&str)) -> std::io::Result<()> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 { break; }
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        let trimmed = line.trim();
        if !trimmed.is_empty() { on_line(trimmed); }
    }
    Ok(())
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
    let data_vec = if let Some((old, old_data, _)) = cache.gains.take() && can_tail_append(&old, &stamp) {
        let mut vec = Arc::try_unwrap(old_data).unwrap_or_else(|a| (*a).clone());
        let _ = stream_tail_from(path, old.byte_len, |line| { if let Some(ev) = TelemetryEvent::from_json_line(line) { vec.push(ev); } });
        vec
    } else {
        load_telemetry_events(path, false)
    };
    let data = Arc::new(data_vec);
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
    let data_vec = if let Some((old, old_data, _)) = cache.errors.take() && can_tail_append(&old, &stamp) {
        let mut vec = Arc::try_unwrap(old_data).unwrap_or_else(|a| (*a).clone());
        let _ = stream_tail_from(path, old.byte_len, |line| { if let Some(ev) = TelemetryErrorEvent::from_json_line(line) { vec.push(ev); } });
        vec
    } else {
        let mut vec = Vec::new();
        let _ = stream_jsonl_lines(path, |line| { if let Some(ev) = TelemetryErrorEvent::from_json_line(line) { vec.push(ev); } });
        vec
    };
    let data = Arc::new(data_vec);
    let pats = Arc::new(detect_error_events(&data));
    cache.errors = Some((stamp, Arc::clone(&data), Arc::clone(&pats)));
    (data, pats)
}

pub(crate) fn load_cached_routing(
    cache: &mut CentralTelemetryCache,
    path: &Path,
) -> LoadedRouting {
    let Some(stamp) = file_stamp(path) else {
        cache.routing = None;
        return (Arc::new(Vec::new()), Arc::new(Vec::new()), Arc::new(Vec::new()));
    };
    if let Some((ref old, ref data, ref vers, ref pats)) = cache.routing && *old == stamp {
        return (Arc::clone(data), Arc::clone(vers), Arc::clone(pats));
    }
    let (data_vec, ver_vec) = if let Some((old, old_data, old_vers, _)) = cache.routing.take()
        && can_tail_append(&old, &stamp)
    {
        let mut dv = Arc::try_unwrap(old_data).unwrap_or_else(|a| (*a).clone());
        let mut vv = Arc::try_unwrap(old_vers).unwrap_or_else(|a| (*a).clone());
        let _ = stream_tail_from(path, old.byte_len, |line| {
            if let Some((ev, ver)) = parse_routing_line_with_version(line) {
                dv.push(ev);
                vv.push(ver);
            }
        });
        (dv, vv)
    } else {
        let pairs = load_routing_events_with_versions(path, false);
        let mut dv = Vec::with_capacity(pairs.len());
        let mut vv = Vec::with_capacity(pairs.len());
        for (e, v) in pairs {
            dv.push(e);
            vv.push(v);
        }
        (dv, vv)
    };
    let data = Arc::new(data_vec);
    let vers = Arc::new(ver_vec);
    let pats = Arc::new(detect_routing_fallback_spikes(&data, &vers));
    cache.routing = Some((stamp, Arc::clone(&data), Arc::clone(&vers), Arc::clone(&pats)));
    (data, vers, pats)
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
    telemetry_dir: &Path,
    transcripts_dir: Option<&Path>,
    include_default_transcripts: bool,
    explicit_stamps: &[FileStamp],
    miss_budget: Option<usize>,
) -> TranscriptCacheEntry {
    let explicit_mode = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    if !explicit_mode && !include_default_transcripts {
        return TranscriptCacheEntry {
            checked_at: Instant::now(), explicit_mode: false, dir: None, explicit_stamps: Vec::new(),
            raw_events: Arc::new(Vec::new()), anomalies: Arc::new(Vec::new()),
            cleared_splices: Arc::new(Vec::new()), observed_roots: Vec::new(),
            real_scanned: 0, total_real_found: 0, pending_backfill: 0, ephemeral_skipped: 0,
            oldest_scanned_transcript_ms: 0, index_mode: "disabled".into(),
        };
    }
    let dir_buf = transcripts_dir.map(Path::to_path_buf);
    if miss_budget.is_none()
        && let Some(ref ex) = cache.tr_cache
        && ex.explicit_mode == explicit_mode
        && ex.dir == dir_buf
        && ((explicit_mode && ex.explicit_stamps == explicit_stamps)
            || (!explicit_mode && ex.checked_at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL))
    {
        return ex.clone();
    }
    let persist_index = !explicit_mode && !is_ephemeral_path(telemetry_dir);
    let idx_path = telemetry_dir.join(TRANSCRIPT_INDEX_FILENAME);
    if !explicit_mode {
        refresh_db_workspaces(cache);
        if persist_index && !cache.transcript_index_loaded {
            cache.transcripts = load_transcript_index(&idx_path);
            cache.transcript_index_loaded = true;
        }
    }
    let loaded = load_and_parse_transcripts_budgeted(
        &mut cache.transcripts,
        transcripts_dir,
        None,
        &cache.db_workspaces,
        miss_budget.unwrap_or(SYNC_STARTUP_MISS_BUDGET),
        |p| file_stamp(p).map(|s| (s.mtime_ns, s.byte_len)),
    );
    if persist_index && loaded.index_dirty {
        let _ = save_transcript_index(&idx_path, &cache.transcripts);
    }
    let entry = TranscriptCacheEntry {
        checked_at: Instant::now(), explicit_mode, dir: dir_buf,
        explicit_stamps: explicit_stamps.to_vec(),
        raw_events: Arc::new(loaded.raw_events), anomalies: Arc::new(loaded.anomalies),
        cleared_splices: Arc::new(loaded.cleared_splices),
        observed_roots: loaded.observed_roots, real_scanned: loaded.real_scanned,
        total_real_found: loaded.total_real_found, pending_backfill: loaded.pending_backfill,
        ephemeral_skipped: loaded.ephemeral_skipped,
        oldest_scanned_transcript_ms: loaded.oldest_scanned_transcript_ms,
        index_mode: loaded.index_mode,
    };
    cache.tr_cache = Some(entry.clone());
    entry
}
