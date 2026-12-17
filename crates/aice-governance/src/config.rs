use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use crate::config_discovery::{
    AiceConfig, AiceMode, AiceSurfaceMode, IDIOMS_CONFIG_FILE, find_idioms_config_path,
    find_project_root, load_idioms_config_raw, strip_jsonc_comments,
    strip_jsonc_comments_checked,
};
use crate::config_discovery::{discover_config_checked, parse_jsonc_object_file};
pub use crate::config_report::{ConfigPatch, ProjectStatusReport};
use crate::json::JsonValue;
use crate::rules_sync::{RulesSyncStatus, sync_project_workspace_rules_with_opts};

pub fn load_config(project_root: &Path) -> AiceConfig {
    discover_config_checked(project_root).unwrap_or_default()
}

pub fn load_config_checked(project_root: &Path) -> Result<AiceConfig, String> {
    discover_config_checked(project_root)
}

pub(crate) fn read_link_target(path: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        std::fs::read_link(path).ok()
    } else {
        None
    }
}

pub(crate) fn write_file_atomic(file_path: &Path, content: &str) -> std::io::Result<()> {
    write_file_atomic_mode(file_path, content, None)
}

pub(crate) fn write_file_atomic_mode(
    file_path: &Path,
    content: &str,
    unix_mode: Option<u32>,
) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    let mut target = if file_path.is_absolute() { file_path.to_path_buf() } else { std::env::current_dir()?.join(file_path) };
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
        if let Ok(real) = std::fs::canonicalize(&target) {
            target = real;
        } else if let Ok(dst) = std::fs::read_link(&target) {
            target = if dst.is_absolute() { dst } else { target.parent().unwrap_or_else(|| Path::new(".")).join(dst) };
        }
    }
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let orig_perms = std::fs::metadata(&target).ok().map(|m| m.permissions());
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let (mut tmp_path, mut file) = (PathBuf::new(), None);
    for _ in 0..16 {
        let cand = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), TMP_SEQ.fetch_add(1, Ordering::Relaxed)));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            if let Some(m) = unix_mode {
                opts.mode((m & 0o777) | 0o200);
            } else if let Some(ref perms) = orig_perms {
                opts.mode((perms.mode() & 0o777) | 0o200);
            }
        }
        match opts.open(&cand) {
            Ok(f) => { tmp_path = cand; file = Some(f); break; }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let mut f = file.ok_or_else(|| std::io::Error::new(ErrorKind::AlreadyExists, "temp file collision"))?;
    let write_res = f.write_all(content.as_bytes()).and_then(|_| {
        f.flush()?;
        match f.sync_all() {
            Ok(()) => Ok(()),
            Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => Ok(()),
            Err(e) => Err(e),
        }
    });
    drop(f);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    if let Some(m) = unix_mode {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(m & 0o777))?;
    }
    #[cfg(not(unix))]
    let _ = unix_mode;
    let (delays_ms, mut attempt, mut relaxed_ro) = ([10u64, 20, 40, 80, 160], 0usize, false);
    loop {
        match std::fs::rename(&tmp_path, &target) {
            Ok(()) => break,
            Err(err) if attempt < delays_ms.len() && is_retryable_rename_err(&err) => {
                #[cfg(unix)]
                if err.kind() == ErrorKind::PermissionDenied
                    && let Ok(meta) = std::fs::metadata(&target)
                    && meta.permissions().readonly()
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mut w = meta.permissions();
                    w.set_mode(w.mode() | 0o200);
                    if std::fs::set_permissions(&target, w).is_ok() { relaxed_ro = true; }
                }
                std::thread::sleep(std::time::Duration::from_millis(delays_ms[attempt]));
                attempt += 1;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                if relaxed_ro && let Some(ref perms) = orig_perms { let _ = std::fs::set_permissions(&target, perms.clone()); }
                return Err(err);
            }
        }
    }
    if unix_mode.is_none()
        && let Some(perms) = orig_perms
    {
        let _ = std::fs::set_permissions(&target, perms);
    }
    Ok(())
}

fn is_retryable_rename_err(err: &std::io::Error) -> bool {
    let base = matches!(err.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::WouldBlock);
    #[cfg(unix)]
    { base || matches!(err.raw_os_error(), Some(13 | 16 | 26)) }
    #[cfg(not(unix))]
    { base }
}

pub(crate) fn remove_file_if_exists(path: &Path) -> std::io::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    std::fs::remove_file(path)?;
    Ok(true)
}

pub(crate) fn remove_dir_if_empty(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let is_empty = std::fs::read_dir(dir)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false);
    if is_empty {
        std::fs::remove_dir(dir).is_ok()
    } else {
        false
    }
}

pub fn save_config(project_root: &Path, patch: &ConfigPatch) -> Result<AiceConfig, String> {
    if !project_root.is_dir() {
        return Err(format!(
            "Target directory does not exist: {}",
            project_root.display()
        ));
    }
    let aice_json = project_root.join("aice.config.json");
    let aicerc = project_root.join(".aicerc");
    let config_path = if aice_json.is_file() {
        aice_json
    } else if aicerc.is_file() {
        aicerc
    } else {
        aice_json
    };
    let mut existing: BTreeMap<String, JsonValue> = if config_path.is_file() {
        parse_jsonc_object_file(&config_path, true)?
    } else {
        BTreeMap::new()
    };

    if let Some(enabled) = patch.enabled {
        existing.insert("enabled".to_string(), JsonValue::Bool(enabled));
    }
    if let Some(surface_mode) = patch.surface_mode {
        existing.insert("mode".to_string(), JsonValue::String(surface_mode.as_str().into()));
    }

    if patch.strip_legacy_keys {
        for (k, def) in [
            ("mode", JsonValue::String("side-by-side".into())),
            ("sourceDir", JsonValue::String("src".into())),
            ("outDir", JsonValue::String(".aice-build".into())),
            ("targetLanguage", JsonValue::String("typescript".into())),
            ("isolated", JsonValue::Bool(false)),
            ("watermark", JsonValue::Bool(true)),
        ] {
            if existing.get(k) == Some(&def) {
                existing.remove(k);
            }
        }
    }

    let serialized = format!("{}\n", JsonValue::Object(existing).to_pretty_string());
    write_file_atomic(&config_path, &serialized)
        .map_err(|e| format!("Failed to write {}: {e}", config_path.display()))?;
    discover_config_checked(project_root)
}

fn validate_target_dir(dir: &Path) -> Result<PathBuf, String> {
    if dir.as_os_str().is_empty() || dir.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(format!("Invalid target directory: {}", dir.display()));
    }
    let meta = std::fs::metadata(dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("Target directory does not exist: {}", dir.display())
        } else {
            format!("Cannot access target directory {}: {e}", dir.display())
        }
    })?;
    if !meta.is_dir() {
        return Err(format!("Target path is not a directory: {}", dir.display()));
    }
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return std::fs::canonicalize(dir)
            .map_err(|e| format!("Cannot resolve target directory {}: {e}", dir.display()));
    }
    Ok(dir.to_path_buf())
}

pub fn set_project_enabled(dir: &Path, enabled: bool, force: bool) -> Result<(ProjectStatusReport, RulesSyncStatus), String> {
    set_project_enabled_with_opts(dir, enabled, None, force, false)
}

pub fn set_project_enabled_with_mode(dir: &Path, enabled: bool, mode: Option<AiceSurfaceMode>, force: bool) -> Result<(ProjectStatusReport, RulesSyncStatus), String> {
    set_project_enabled_with_opts(dir, enabled, mode, force, false)
}

pub fn set_project_enabled_with_opts(
    dir: &Path,
    enabled: bool,
    mode: Option<AiceSurfaceMode>,
    force: bool,
    create_claude_md: bool,
) -> Result<(ProjectStatusReport, RulesSyncStatus), String> {
    let valid_dir = validate_target_dir(dir)?;
    let root = find_project_root(&valid_dir);
    let existing = load_config_checked(&root)?;
    let chosen_mode = mode.unwrap_or(existing.surface_mode);
    let cfg = save_config(&root, &ConfigPatch { enabled: Some(enabled), surface_mode: enabled.then_some(chosen_mode), strip_legacy_keys: true })?;
    let sync = sync_project_workspace_rules_with_opts(&root, enabled, cfg.surface_mode, force, create_claude_md);
    let rep = ProjectStatusReport::from_config(&root, &cfg);
    Ok((if enabled { rep.with_sync(&sync) } else { rep }, sync))
}

pub fn project_status(dir: &Path) -> Result<ProjectStatusReport, String> {
    let valid_dir = validate_target_dir(dir)?;
    let root = find_project_root(&valid_dir);
    let cfg = load_config_checked(&root)?;
    Ok(ProjectStatusReport::from_config(&root, &cfg))
}

pub fn write_mcp_schema_files(dir: &Path, files: &[(&str, &str)]) -> Result<(), String> {
    if dir.as_os_str().is_empty() || dir.as_os_str().as_encoded_bytes().contains(&0) {
        return Err("schema output directory cannot be empty".to_string());
    }
    if dir.exists() && !dir.is_dir() {
        return Err(format!("schema output path is not a directory: {}", dir.display()));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("aice_")
                && name.ends_with(".json")
                && !files.iter().any(|(keep, _)| *keep == name)
            {
                let _ = remove_file_if_exists(&path);
            }
        }
    }
    for (name, content) in files {
        let dest = dir.join(name);
        write_file_atomic(&dest, content)
            .map_err(|e| format!("Failed to write {}: {e}", dest.display()))?;
    }
    Ok(())
}
