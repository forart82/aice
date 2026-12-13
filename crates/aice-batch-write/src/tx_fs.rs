use std::collections::BTreeMap;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use crate::tx_lock::verify_all_staged_unchanged;
use crate::tx_rollback::{RollbackEntry, rollback_disk};
use crate::types::VirtualFile;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
pub(crate) fn is_case_alias_same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Some(na), Some(nb)) = (a.file_name(), b.file_name()) else {
        return false;
    };
    if !na.eq_ignore_ascii_case(nb) {
        return false;
    }
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    // Only merge genuine single-link case aliases (DrvFs/NTFS/APFS nlink == 1),
    // never distinct POSIX hardlinks (nlink >= 2) where atomic rename would unlink one entry.
    if ma.dev() != mb.dev() || ma.ino() != mb.ino() || ma.nlink() > 1 || mb.nlink() > 1 {
        return false;
    }
    match (a.parent(), b.parent()) {
        (Some(pa), Some(pb)) => match (fs::metadata(pa), fs::metadata(pb)) {
            (Ok(mpa), Ok(mpb)) => mpa.dev() == mpb.dev() && mpa.ino() == mpb.ino(),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(not(unix))]
pub(crate) fn is_case_alias_same_file(_a: &Path, _b: &Path) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn is_nonexistent_case_alias(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Some(na), Some(nb), Some(pa), Some(pb)) =
        (a.file_name(), b.file_name(), a.parent(), b.parent())
    else {
        return false;
    };
    if !na.eq_ignore_ascii_case(nb) {
        return false;
    }
    let (Ok(mpa), Ok(mpb)) = (fs::metadata(pa), fs::metadata(pb)) else {
        return false;
    };
    if mpa.dev() != mpb.dev() || mpa.ino() != mpb.ino() {
        return false;
    }
    dir_is_case_insensitive(pa)
}

#[cfg(not(unix))]
pub(crate) fn is_nonexistent_case_alias(_a: &Path, _b: &Path) -> bool {
    false
}

#[cfg(not(unix))]
pub(crate) fn dir_is_case_insensitive(_dir: &Path) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn dir_is_case_insensitive(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let flipped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else if c.is_ascii_uppercase() {
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect();
    if flipped == name {
        return false;
    }
    let Some(parent) = dir.parent() else { return false };
    let (Ok(m1), Ok(m2)) = (fs::metadata(dir), fs::metadata(parent.join(flipped))) else {
        return false;
    };
    m1.dev() == m2.dev() && m1.ino() == m2.ino()
}

pub(crate) fn sync_file_tolerant(f: &mut fs::File) -> std::io::Result<()> {
    f.flush()?;
    match f.sync_all() {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput) => Ok(()),
        Err(e) => Err(e),
    }
}

pub(crate) fn remove_temp_file_safe(path: &Path) {
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(path)
        && meta.permissions().readonly()
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o200);
        let _ = fs::set_permissions(path, perms);
    }
    let _ = fs::remove_file(path);
}

fn is_retryable_rename_err(err: &std::io::Error) -> bool {
    let base = matches!(err.kind(), ErrorKind::PermissionDenied | ErrorKind::WouldBlock);
    #[cfg(unix)]
    {
        base || matches!(err.raw_os_error(), Some(13 | 16 | 26))
    }
    #[cfg(not(unix))]
    {
        base
    }
}

pub(crate) fn rename_with_retry(
    tmp: &Path,
    target: &Path,
    orig_perms: Option<&Permissions>,
) -> std::io::Result<()> {
    const DELAYS_MS: [u64; 5] = [10, 20, 40, 80, 160];
    let mut attempt = 0usize;
    let mut relaxed_ro = false;
    loop {
        match fs::rename(tmp, target) {
            Ok(()) => return Ok(()),
            Err(err) if attempt < DELAYS_MS.len() && is_retryable_rename_err(&err) => {
                #[cfg(unix)]
                if err.kind() == ErrorKind::PermissionDenied
                    && let Ok(meta) = fs::metadata(target)
                    && meta.permissions().readonly()
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mut w = meta.permissions();
                    w.set_mode(w.mode() | 0o200);
                    if fs::set_permissions(target, w).is_ok() {
                        relaxed_ro = true;
                    }
                }
                thread::sleep(Duration::from_millis(DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(err) => {
                if relaxed_ro && let Some(perms) = orig_perms {
                    let _ = fs::set_permissions(target, perms.clone());
                }
                return Err(err);
            }
        }
    }
}

fn ensure_parent_dirs(parent: &Path, created_dirs: &mut Vec<PathBuf>) -> Result<(), String> {
    if parent.as_os_str().is_empty() || parent.exists() {
        return Ok(());
    }
    let mut missing = Vec::new();
    let mut cur = parent.to_path_buf();
    while !cur.exists() {
        missing.push(cur.clone());
        let Some(p) = cur.parent() else { break };
        if p.as_os_str().is_empty() {
            break;
        }
        cur = p.to_path_buf();
    }
    for dir in missing.into_iter().rev() {
        if !dir.exists() {
            match fs::create_dir(&dir) {
                Ok(()) => created_dirs.push(dir),
                Err(e) if e.kind() == ErrorKind::AlreadyExists && dir.is_dir() => {}
                Err(e) => return Err(format!("Failed creating directory {}: {e}", dir.display())),
            }
        }
    }
    Ok(())
}

fn open_unique_temp(parent: &Path, orig_perms: Option<&Permissions>) -> std::io::Result<(PathBuf, fs::File)> {
    for _ in 0..16 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = parent.join(format!(".aice.tmp.{}.{seq}", std::process::id()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(perms) = orig_perms {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            opts.mode((perms.mode() & 0o777) | 0o200);
        }
        match opts.open(&cand) {
            Ok(f) => return Ok((cand, f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(ErrorKind::AlreadyExists, "temp file collision"))
}

struct StagedFile {
    tmp: PathBuf,
    backup: RollbackEntry,
}

pub(crate) fn commit_vfs_atomically(vfs: &BTreeMap<PathBuf, VirtualFile>) -> Result<(), String> {
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    let mut temps: Vec<PathBuf> = Vec::new();
    let mut staged: Vec<StagedFile> = Vec::new();

    for vf in vfs.values().filter(|v| v.has_changed()) {
        let parent = vf
            .canonical
            .parent()
            .ok_or_else(|| format!("Invalid parent for {}", vf.canonical.display()))?;
        if let Err(e) = ensure_parent_dirs(parent, &mut created_dirs) {
            rollback_disk(Vec::new(), created_dirs, temps);
            return Err(e);
        }
        let orig_bytes = vf.original_disk.as_ref().map(|s| s.as_bytes().to_vec());
        let orig_perms = if vf.original_disk.is_some() {
            fs::metadata(&vf.canonical).ok().map(|m| m.permissions())
        } else {
            None
        };
        let (tmp, mut f) = match open_unique_temp(parent, orig_perms.as_ref()) {
            Ok(pair) => pair,
            Err(e) => {
                rollback_disk(Vec::new(), created_dirs, temps);
                return Err(format!("Failed creating temp file in {}: {e}", parent.display()));
            }
        };
        temps.push(tmp.clone());
        if let Err(e) = f
            .write_all(vf.current.as_bytes())
            .and_then(|_| sync_file_tolerant(&mut f))
        {
            drop(f);
            rollback_disk(Vec::new(), created_dirs, temps);
            return Err(format!("Failed writing temp file {}: {e}", tmp.display()));
        }
        drop(f);
        staged.push(StagedFile {
            tmp,
            backup: RollbackEntry { target: vf.canonical.clone(), orig_bytes, orig_perms },
        });
    }

    if let Err(e) = verify_all_staged_unchanged(vfs, staged.iter().map(|s| s.backup.target.as_path())) {
        rollback_disk(Vec::new(), created_dirs, temps);
        return Err(e);
    }

    let mut committed: Vec<RollbackEntry> = Vec::new();
    for item in staged {
        if let Err(e) = rename_with_retry(&item.tmp, &item.backup.target, item.backup.orig_perms.as_ref()) {
            let target_disp = item.backup.target.display().to_string();
            rollback_disk(committed, created_dirs, temps);
            return Err(format!("Failed committing {target_disp}: {e}"));
        }
        committed.push(item.backup);
    }
    for entry in &committed {
        if let Some(ref perms) = entry.orig_perms {
            let _ = fs::set_permissions(&entry.target, perms.clone());
        }
    }
    Ok(())
}
