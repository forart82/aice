use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use crate::env::resolve_gains_path_with;
use crate::env::{
    is_ephemeral_path, is_ephemeral_workspace_with, resolve_effective_project_root,
    resolve_errors_path_with, resolve_routing_path_with, std_env,
};
pub(crate) use crate::ledger_read::{
    empty_compaction, is_telemetry_suppressed, load_routing_events_for_ledger,
    resolve_problems_state_path_with, stream_jsonl_lines,
};
pub use crate::ledger_read::{
    CompactionResult, ResetResult, check_routing_ledger_health, load_routing_events,
    load_telemetry_events, resolve_gains_path, should_exclude_from_global_ledger_with,
    with_suppressed_telemetry,
};
use crate::record::TelemetryEvent;
pub use crate::record_codec::CompactTelemetryRecord;
use crate::routing::RoutingEvent;

static COMPACT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct FileLockGuard {
    file: File,
    locked: bool,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        if self.locked {
            let _ = self.file.unlock();
        }
    }
}

fn lock_open_file(file: &File) -> std::io::Result<bool> {
    loop {
        match file.lock() {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => return Ok(false),
            Err(e) => return Err(e),
        }
    }
}

pub(crate) fn is_sandbox_write_err(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
    ) || matches!(err.raw_os_error(), Some(1 | 13 | 30))
}

fn is_parent_readonly_or_unwritable(path: &Path) -> bool {
    if path.exists() && std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) { return true; }
    let mut anc = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).to_path_buf();
    while !anc.exists() && anc.pop() {}
    anc.exists() && std::fs::metadata(&anc).is_ok_and(|m| m.permissions().readonly())
}

fn acquire_ledger_lock(path: &Path) -> std::io::Result<FileLockGuard> {
    if is_parent_readonly_or_unwritable(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "telemetry ledger path is read-only"));
    }
    if let Some(parent) = path.parent() && !parent.as_os_str().is_empty() && !parent.is_dir() {
        std::fs::create_dir_all(parent)?;
    }
    let mut lock_os = path.as_os_str().to_os_string();
    lock_os.push(".lock");
    let file = OpenOptions::new().create(true).read(true).write(true).truncate(false).open(PathBuf::from(lock_os))?;
    let locked = lock_open_file(&file)?;
    Ok(FileLockGuard { file, locked })
}

fn unique_compact_tmp_path(path: &Path) -> PathBuf {
    let seq = COMPACT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{}.{seq}.tmp", std::process::id()));
    PathBuf::from(os)
}

pub(crate) fn append_jsonl_line_checked(path: &Path, mut json_line: String) -> std::io::Result<bool> {
    let _sidecar_lock = match acquire_ledger_lock(path) {
        Ok(g) => g,
        Err(e) if is_sandbox_write_err(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    json_line.push('\n');
    let mut file = match OpenOptions::new().create(true).append(true).open(path) {
        Ok(f) => f,
        Err(e) if is_sandbox_write_err(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    let locked = lock_open_file(&file)?;
    let write_res = file.write_all(json_line.as_bytes());
    if locked {
        let _ = file.unlock();
    }
    match write_res {
        Ok(()) => Ok(true),
        Err(e) if is_sandbox_write_err(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn append_jsonl_line(path: &Path, json_line: String) -> std::io::Result<()> {
    append_jsonl_line_checked(path, json_line).map(|_| ())
}

pub fn append_event(path: &Path, event: &TelemetryEvent) -> std::io::Result<()> {
    append_jsonl_line(path, event.to_compact_json_line())
}

pub fn append_routing_event(path: &Path, event: &RoutingEvent) -> std::io::Result<()> {
    append_jsonl_line(path, event.to_json_line())
}

pub fn record_hook_routing_event(event: &RoutingEvent) -> std::io::Result<()> {
    if is_telemetry_suppressed() {
        return Ok(());
    }
    let raw_p = (!event.project_root.is_empty()).then(|| Path::new(&event.project_root));
    let eff_buf = raw_p.map(resolve_effective_project_root);
    let eff_p = eff_buf.as_deref().or(raw_p);
    let tgt_p = (!event.target.is_empty()).then(|| Path::new(&event.target));
    if is_ephemeral_workspace_with(raw_p, eff_p, tgt_p, None, &std_env) {
        return Ok(());
    }
    let path = resolve_routing_path_with(None, &std_env);
    if let (Some(rp), Some(eff)) = (raw_p, eff_buf.as_deref())
        && eff != rp
    {
        let mut normalized = event.clone();
        normalized.project_root = eff.display().to_string();
        if let Some(name) = eff.file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()) {
            normalized.project_name = name.to_string();
        }
        return append_routing_event(&path, &normalized);
    }
    append_routing_event(&path, event)
}

pub(crate) fn write_atomic_locked(path: &Path, content: &str) -> std::io::Result<bool> {
    let _sidecar_lock = match acquire_ledger_lock(path) {
        Ok(g) => g,
        Err(e) if is_sandbox_write_err(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    match write_atomic_unlocked(path, content) {
        Ok(()) => Ok(true),
        Err(e) if is_sandbox_write_err(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn update_atomic_json_locked<R>(
    path: &Path,
    f: impl FnOnce(Option<&str>) -> std::io::Result<(String, R)>,
) -> std::io::Result<R> {
    let _sidecar_lock = acquire_ledger_lock(path)?;
    let existing = if path.is_file() {
        let mut s = String::new();
        File::open(path)?.read_to_string(&mut s)?;
        Some(s)
    } else {
        None
    };
    let (next_json, out) = f(existing.as_deref())?;
    write_atomic_unlocked(path, &next_json)?;
    Ok(out)
}

fn write_atomic_unlocked(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp_path = unique_compact_tmp_path(path);
    let mut file = File::create(&tmp_path)?;
    if let Err(e) = file.write_all(content.as_bytes()).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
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
    let source = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .or_else(|_| File::open(&path))?;
    let src_locked = lock_open_file(&source)?;
    let tmp_path = unique_compact_tmp_path(&path);
    let mut out = File::create(&tmp_path)?;
    let (mut total_lines, mut kept_rows, mut dropped_ephemeral, mut dropped_invalid) = (0, 0, 0, 0);
    let mut write_err: Option<std::io::Error> = None;

    let mut reader = BufReader::with_capacity(64 * 1024, source);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 { break; }
        let Ok(line) = std::str::from_utf8(&buf) else { total_lines += 1; dropped_invalid += 1; continue; };
        let trimmed = line.trim();
        if trimmed.is_empty() { continue; }
        total_lines += 1;
        match TelemetryEvent::from_json_line(trimmed) {
            Some(ev) if is_ephemeral_path(Path::new(&ev.project_root)) => dropped_ephemeral += 1,
            Some(ev) => {
                if let Err(e) = writeln!(out, "{}", ev.to_compact_json_line()) { write_err = Some(e); break; }
                kept_rows += 1;
            }
            None => dropped_invalid += 1,
        }
    }
    let source = reader.into_inner();
    if src_locked { let _ = source.unlock(); }
    drop(source);
    if let Some(e) = write_err { drop(out); let _ = std::fs::remove_file(&tmp_path); return Err(e); }
    out.flush()?;
    drop(out);
    if let Err(e) = std::fs::rename(&tmp_path, &path) { let _ = std::fs::remove_file(&tmp_path); return Err(e); }
    Ok(CompactionResult { telemetry_path: path, total_lines, kept_rows, dropped_ephemeral, dropped_invalid })
}

fn remove_if_exists(path: &Path) -> std::io::Result<bool> {
    if !path.exists() { return Ok(false); }
    let _sidecar_lock = acquire_ledger_lock(path)?;
    if path.exists() { std::fs::remove_file(path)?; Ok(true) } else { Ok(false) }
}

pub fn reset_telemetry_history(explicit_path: Option<&Path>) -> std::io::Result<ResetResult> {
    let telemetry_path = resolve_gains_path_with(explicit_path, &std_env);
    let errors_path = resolve_errors_path_with(explicit_path, &std_env);
    let routing_path = resolve_routing_path_with(explicit_path, &std_env);
    let (removed_gains, removed_errors, removed_routing) = (
        remove_if_exists(&telemetry_path)?, remove_if_exists(&errors_path)?, remove_if_exists(&routing_path)?,
    );
    let _preserved_state = resolve_problems_state_path_with(explicit_path, &std_env);
    Ok(ResetResult { telemetry_path, errors_path, routing_path, removed_gains, removed_errors, removed_routing })
}
