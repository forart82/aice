use std::cell::Cell;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::env::{is_ephemeral_path, is_ephemeral_workspace_with, resolve_gains_path_with, resolve_routing_path_with, std_env};
use crate::record::TelemetryEvent;
use crate::routing::{
    RoutingEvent, RoutingHealthSummary, compute_routing_stats, parse_routing_line_with_version,
};

thread_local! {
    static SUPPRESSION_DEPTH: Cell<usize> = const { Cell::new(0) };
}

struct SuppressionGuard;
impl Drop for SuppressionGuard {
    fn drop(&mut self) {
        SUPPRESSION_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

pub fn with_suppressed_telemetry<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    SUPPRESSION_DEPTH.with(|d| d.set(d.get() + 1));
    let _guard = SuppressionGuard;
    f()
}

pub(crate) fn is_telemetry_suppressed() -> bool {
    SUPPRESSION_DEPTH.with(|d| d.get() > 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionResult {
    pub telemetry_path: PathBuf,
    pub total_lines: usize,
    pub kept_rows: usize,
    pub dropped_ephemeral: usize,
    pub dropped_invalid: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetResult {
    pub telemetry_path: PathBuf,
    pub errors_path: PathBuf,
    pub routing_path: PathBuf,
    pub removed_gains: bool,
    pub removed_errors: bool,
    pub removed_routing: bool,
}

pub fn resolve_gains_path() -> PathBuf {
    resolve_gains_path_with(None, &std_env)
}

pub(crate) fn resolve_problems_state_path_with(
    explicit: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(p) = env_fn("AICE_PROBLEMS_STATE_PATH") {
        return PathBuf::from(p);
    }
    let gains = resolve_gains_path_with(explicit, env_fn);
    gains
        .parent()
        .map(|d| d.join("problems_state.json"))
        .unwrap_or_else(|| PathBuf::from("problems_state.json"))
}

pub fn should_exclude_from_global_ledger_with(
    project_root: &Path,
    explicit_telemetry: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> bool {
    is_ephemeral_workspace_with(None, Some(project_root), None, explicit_telemetry, env_fn)
}

pub(crate) fn empty_compaction(telemetry_path: PathBuf) -> CompactionResult {
    CompactionResult {
        telemetry_path,
        total_lines: 0,
        kept_rows: 0,
        dropped_ephemeral: 0,
        dropped_invalid: 0,
    }
}

pub(crate) const DOCTOR_LEDGER_FAST_PATH_BYTES: u64 = 256 * 1024;
const DOCTOR_TAIL_SAMPLE_BYTES: u64 = 64 * 1024;

pub(crate) fn stream_jsonl_lines(path: &Path, mut on_line: impl FnMut(&str)) -> std::io::Result<()> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            on_line(trimmed);
        }
    }
    Ok(())
}

pub fn load_routing_events_with_versions(
    routing_path: &Path,
    drop_ephemeral: bool,
) -> Vec<(RoutingEvent, Option<String>)> {
    let mut events = Vec::new();
    let _ = stream_jsonl_lines(routing_path, |trimmed| {
        if let Some((ev, ver)) = parse_routing_line_with_version(trimmed)
            && !(drop_ephemeral
                && !ev.project_root.is_empty()
                && is_ephemeral_path(Path::new(&ev.project_root)))
        {
            events.push((ev, ver));
        }
    });
    events
}

pub fn load_telemetry_events(ledger_path: &Path, drop_ephemeral: bool) -> Vec<TelemetryEvent> {
    let mut events = Vec::new();
    let _ = stream_jsonl_lines(ledger_path, |trimmed| {
        if let Some(ev) = TelemetryEvent::from_json_line(trimmed)
            && !(drop_ephemeral && is_ephemeral_path(Path::new(&ev.project_root)))
        {
            events.push(ev);
        }
    });
    events
}

pub fn load_routing_events(routing_path: &Path, drop_ephemeral: bool) -> Vec<RoutingEvent> {
    let mut events = Vec::new();
    let _ = stream_jsonl_lines(routing_path, |trimmed| {
        if let Some(ev) = RoutingEvent::from_json_line(trimmed)
            && !(drop_ephemeral
                && !ev.project_root.is_empty()
                && is_ephemeral_path(Path::new(&ev.project_root)))
        {
            events.push(ev);
        }
    });
    events
}

pub(crate) fn load_routing_events_for_ledger(
    ledger_path: &Path,
    drop_ephemeral: bool,
) -> Vec<RoutingEvent> {
    let mut candidates = Vec::new();
    if let Some(env_r) = std_env("AICE_ROUTING_TELEMETRY_PATH") {
        candidates.push(PathBuf::from(env_r));
    }
    if let Some(parent) = ledger_path.parent() {
        candidates.push(parent.join("routing.jsonl"));
    }
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for cand in candidates {
        if seen.contains(&cand) || !cand.is_file() {
            continue;
        }
        seen.push(cand.clone());
        out.extend(load_routing_events(&cand, drop_ephemeral));
    }
    out
}

fn stream_tail_jsonl_lines(
    path: &Path,
    max_bytes: u64,
    mut on_line: impl FnMut(&str),
) -> std::io::Result<()> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let skipped_head = len > max_bytes;
    if skipped_head {
        file.seek(SeekFrom::Start(len - max_bytes))?;
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(4096);
    if skipped_head {
        let _ = reader.read_until(b'\n', &mut buf)?;
    }
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            on_line(trimmed);
        }
    }
    Ok(())
}

fn load_tail_telemetry_events(ledger_path: &Path, max_bytes: u64) -> Vec<TelemetryEvent> {
    let mut events = Vec::new();
    let _ = stream_tail_jsonl_lines(ledger_path, max_bytes, |trimmed| {
        if let Some(ev) = TelemetryEvent::from_json_line(trimmed) {
            events.push(ev);
        }
    });
    events
}

fn load_tail_routing_events(routing_path: &Path, max_bytes: u64) -> Vec<RoutingEvent> {
    let mut events = Vec::new();
    let _ = stream_tail_jsonl_lines(routing_path, max_bytes, |trimmed| {
        if let Some(ev) = RoutingEvent::from_json_line(trimmed) {
            events.push(ev);
        }
    });
    events
}

pub fn check_routing_ledger_health() -> RoutingHealthSummary {
    let gains_path = resolve_gains_path();
    let routing_path = resolve_routing_path_with(None, &std_env);
    let mut anc = routing_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    while !anc.exists() && anc.pop() {}
    let parent_writable = anc.is_dir()
        && std::fs::read_dir(&anc).is_ok()
        && std::fs::metadata(&anc).is_ok_and(|m| !m.permissions().readonly());
    let exists = routing_path.is_file();
    let (readable, writable, routing_events) = if exists {
        let r = File::open(&routing_path).is_ok();
        let meta = std::fs::metadata(&routing_path).ok();
        let w = meta.as_ref().is_some_and(|m| !m.permissions().readonly());
        let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
        let evs = if !r {
            Vec::new()
        } else if len <= DOCTOR_LEDGER_FAST_PATH_BYTES {
            load_routing_events(&routing_path, false)
        } else {
            load_tail_routing_events(&routing_path, DOCTOR_TAIL_SAMPLE_BYTES)
        };
        (r, w, evs)
    } else if routing_path.exists() {
        (false, false, Vec::new())
    } else {
        (parent_writable, parent_writable, Vec::new())
    };
    let gains_events = if gains_path.is_file() {
        match std::fs::metadata(&gains_path).map(|m| m.len()) {
            Ok(len) if len <= DOCTOR_LEDGER_FAST_PATH_BYTES => {
                load_telemetry_events(&gains_path, false)
            }
            Ok(_) => load_tail_telemetry_events(&gains_path, DOCTOR_TAIL_SAMPLE_BYTES),
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let event_count = routing_events.len();
    let stats = compute_routing_stats(&gains_events, &routing_events);
    RoutingHealthSummary {
        routing_path,
        exists,
        parent_writable,
        readable,
        writable,
        event_count,
        stats,
    }
}
