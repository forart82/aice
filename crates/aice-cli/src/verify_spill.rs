//! Narrow audited overflow-spill boundary for `aice verify` Tier 3 logs.
//!
//! Writes strictly to `$TMPDIR/aice-verify-<uid>/last-fail.log` (falling back to
//! `std::env::temp_dir()`). Accepts no caller destination path so workspace files
//! can never be written through this module.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SPILL_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn resolve_spill_base_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("TMPDIR")
        && !v.is_empty()
    {
        return PathBuf::from(v);
    }
    std::env::temp_dir()
}

fn sanitize_tag(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    if clean.is_empty() { "user".to_string() } else { clean }
}

#[cfg(unix)]
fn current_uid_tag() -> (String, Option<u32>) {
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = fs::metadata("/proc/self") {
        let uid = meta.uid();
        return (uid.to_string(), Some(uid));
    }
    if let Ok(val) = std::env::var("UID")
        && let Ok(uid) = val.trim().parse::<u32>()
    {
        return (uid.to_string(), Some(uid));
    }
    if let Some(home) = std::env::var_os("HOME")
        && let Ok(meta) = fs::metadata(home)
    {
        let uid = meta.uid();
        return (uid.to_string(), Some(uid));
    }
    let fallback = std::env::var("USER").map(|u| sanitize_tag(&u)).unwrap_or_else(|_| "0".into());
    (fallback, None)
}

#[cfg(not(unix))]
fn current_uid_tag() -> (String, Option<u32>) {
    let tag = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .map(|u| sanitize_tag(&u))
        .unwrap_or_else(|_| "user".into());
    (tag, None)
}

fn ensure_private_spill_dir(dir: &Path, expected_uid: Option<u32>) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(format!("invalid spill directory: {}", dir.display()));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if let Some(uid) = expected_uid
                    && meta.uid() != uid
                {
                    return Err(format!("spill directory owned by another uid: {}", dir.display()));
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(dir)
                .map_err(|err| format!("mkdir {}: {err}", dir.display()))?;
        }
        Err(e) => return Err(format!("stat {}: {e}", dir.display())),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = expected_uid;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("chmod 0700 {}: {err}", dir.display()))?;
    }
    #[cfg(not(unix))]
    let _ = expected_uid;
    Ok(())
}

pub(crate) fn write_verify_spill_log(content: &str) -> Result<PathBuf, String> {
    let base = resolve_spill_base_dir();
    let (uid_tag, numeric_uid) = current_uid_tag();
    let dir = base.join(format!("aice-verify-{uid_tag}"));
    ensure_private_spill_dir(&dir, numeric_uid)?;

    let target = dir.join("last-fail.log");
    if let Ok(meta) = fs::symlink_metadata(&target)
        && meta.file_type().is_symlink()
    {
        return Err(format!("refusing symlink spill target: {}", target.display()));
    }

    let mut tmp_path = PathBuf::new();
    let mut file = None;
    for _ in 0..16 {
        let seq = SPILL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = dir.join(format!(".last-fail.{}.{seq}.tmp", std::process::id()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&cand) {
            Ok(f) => {
                tmp_path = cand;
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("create spill temp: {e}")),
        }
    }
    let mut f = file.ok_or_else(|| "spill temp collision".to_string())?;
    let write_res = f.write_all(content.as_bytes()).and_then(|()| f.flush());
    drop(f);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("write spill log: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("chmod 0600 spill log: {e}"));
        }
    }
    if let Err(e) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("rename spill log: {e}"));
    }
    Ok(target)
}
