use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

pub use crate::env::resolve_gains_path_with;
use crate::env::{
    is_ephemeral_path, is_ephemeral_workspace_with, resolve_errors_path_with,
    resolve_routing_path_with, std_env,
};
use crate::ledger_lock::{acquire_ledger_lock, lock_open_file, unique_compact_tmp_path};
use crate::record::TelemetryEvent;
pub use crate::record_codec::CompactTelemetryRecord;
use crate::routing::{RoutingEvent, RoutingHealthSummary, compute_routing_stats};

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

pub fn is_telemetry_suppressed() -> bool {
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

pub fn should_exclude_from_global_ledger(project_root: &Path) -> bool {
    should_exclude_from_global_ledger_with(project_root, None, &std_env)
}

pub fn should_exclude_from_global_ledger_with(
    project_root: &Path,
    explicit_telemetry: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> bool {
    is_ephemeral_workspace_with(None, Some(project_root), None, explicit_telemetry, env_fn)
}

pub(crate) fn append_jsonl_line(path: &Path, mut json_line: String) -> std::io::Result<()> {
    let _sidecar_lock = acquire_ledger_lock(path)?;
    json_line.push('\n');
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let locked = lock_open_file(&file)?;
    let write_res = file.write_all(json_line.as_bytes());
    if locked {
        let _ = file.unlock();
    }
    write_res
}

pub fn append_record(record: &CompactTelemetryRecord) -> std::io::Result<PathBuf> {
    let path = resolve_gains_path();
    append_jsonl_line(&path, record.to_json_line())?;
    Ok(path)
}

pub fn append_event(path: &Path, event: &TelemetryEvent) -> std::io::Result<()> {
    append_jsonl_line(path, event.to_compact_json_line())
}

pub fn append_routing_event(path: &Path, event: &RoutingEvent) -> std::io::Result<()> {
    append_jsonl_line(path, event.to_json_line())
}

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

pub fn load_routing_events_for_ledger(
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
        let w = std::fs::metadata(&routing_path).is_ok_and(|m| !m.permissions().readonly());
        let evs = if r { load_routing_events(&routing_path, false) } else { Vec::new() };
        (r, w, evs)
    } else if routing_path.exists() {
        (false, false, Vec::new())
    } else {
        (parent_writable, parent_writable, Vec::new())
    };
    let gains_events = if gains_path.is_file() { load_telemetry_events(&gains_path, false) } else { Vec::new() };
    let event_count = routing_events.len();
    let stats = compute_routing_stats(&gains_events, &routing_events);
    RoutingHealthSummary { routing_path, exists, parent_writable, readable, writable, event_count, stats }
}

fn empty_compaction(telemetry_path: PathBuf) -> CompactionResult {
    CompactionResult { telemetry_path, total_lines: 0, kept_rows: 0, dropped_ephemeral: 0, dropped_invalid: 0 }
}

pub fn compact_telemetry_ledger(explicit_path: Option<&Path>) -> std::io::Result<CompactionResult> {
    let path = resolve_gains_path_with(explicit_path, &std_env);
    if !path.is_file() {
        return Ok(empty_compaction(path));
    }
    let _sidecar_lock = acquire_ledger_lock(&path)?;
    if !path.is_file() {
        return Ok(empty_compaction(path));
    }
    let source = OpenOptions::new().read(true).write(true).open(&path).or_else(|_| File::open(&path))?;
    let src_locked = lock_open_file(&source)?;
    let tmp_path = unique_compact_tmp_path(&path);
    let mut out = File::create(&tmp_path)?;
    let (mut total_lines, mut kept_rows, mut dropped_ephemeral, mut dropped_invalid) = (0, 0, 0, 0);
    let mut write_err: Option<std::io::Error> = None;

    let mut reader = BufReader::with_capacity(64 * 1024, source);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&buf) else {
            total_lines += 1;
            dropped_invalid += 1;
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        total_lines += 1;
        match TelemetryEvent::from_json_line(trimmed) {
            Some(ev) if is_ephemeral_path(Path::new(&ev.project_root)) => dropped_ephemeral += 1,
            Some(ev) => {
                if let Err(e) = writeln!(out, "{}", ev.to_compact_json_line()) {
                    write_err = Some(e);
                    break;
                }
                kept_rows += 1;
            }
            None => dropped_invalid += 1,
        }
    }
    let source = reader.into_inner();
    if src_locked {
        let _ = source.unlock();
    }
    drop(source);
    if let Some(e) = write_err {
        drop(out);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    out.flush()?;
    drop(out);
    if let Err(e) = std::fs::rename(&tmp_path, &path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(CompactionResult { telemetry_path: path, total_lines, kept_rows, dropped_ephemeral, dropped_invalid })
}

fn remove_if_exists(path: &Path) -> std::io::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let _sidecar_lock = acquire_ledger_lock(path)?;
    if path.exists() { std::fs::remove_file(path)?; Ok(true) } else { Ok(false) }
}

pub fn reset_telemetry_history(explicit_path: Option<&Path>) -> std::io::Result<ResetResult> {
    let telemetry_path = resolve_gains_path_with(explicit_path, &std_env);
    let errors_path = resolve_errors_path_with(explicit_path, &std_env);
    let routing_path = resolve_routing_path_with(explicit_path, &std_env);
    let removed_gains = remove_if_exists(&telemetry_path)?;
    let removed_errors = remove_if_exists(&errors_path)?;
    let removed_routing = remove_if_exists(&routing_path)?;
    Ok(ResetResult { telemetry_path, errors_path, routing_path, removed_gains, removed_errors, removed_routing })
}
