use std::fs::{self, OpenOptions, Permissions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::tx_fs::{remove_temp_file_safe, rename_with_retry, sync_file_tolerant};

static RB_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct RollbackEntry {
    pub target: PathBuf,
    pub orig_bytes: Option<Vec<u8>>,
    pub orig_perms: Option<Permissions>,
}

fn try_atomic_restore(
    target: &Path,
    bytes: &[u8],
    orig_perms: &Option<Permissions>,
) -> std::io::Result<()> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = RB_SEQ.fetch_add(1, Ordering::Relaxed);
    let rb_tmp = parent.join(format!(".aice.tmp.rb.{}.{seq}", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(perms) = orig_perms {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            opts.mode((perms.mode() & 0o777) | 0o200);
        }
        let mut f = opts.open(&rb_tmp)?;
        f.write_all(bytes)?;
        sync_file_tolerant(&mut f)?;
        drop(f);
        rename_with_retry(&rb_tmp, target, orig_perms.as_ref())?;
        if let Some(perms) = orig_perms {
            let _ = fs::set_permissions(target, perms.clone());
        }
        Ok(())
    })();
    if res.is_err() {
        remove_temp_file_safe(&rb_tmp);
    }
    res
}

fn restore_backup_file(target: &Path, bytes: &[u8], orig_perms: Option<Permissions>) {
    if try_atomic_restore(target, bytes, &orig_perms).is_ok() {
        return;
    }
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(target) {
        use std::os::unix::fs::PermissionsExt;
        let mut writable = meta.permissions();
        if writable.readonly() {
            writable.set_mode(writable.mode() | 0o200);
            let _ = fs::set_permissions(target, writable);
        }
    }
    let _ = fs::write(target, bytes);
    if let Some(perms) = orig_perms {
        let _ = fs::set_permissions(target, perms);
    }
}

pub(crate) fn rollback_disk(
    backups: Vec<RollbackEntry>,
    created_dirs: Vec<PathBuf>,
    temps: Vec<PathBuf>,
) {
    for t in temps {
        remove_temp_file_safe(&t);
    }
    for entry in backups.into_iter().rev() {
        match entry.orig_bytes {
            Some(bytes) => restore_backup_file(&entry.target, &bytes, entry.orig_perms),
            None => {
                let _ = fs::remove_file(&entry.target);
            }
        }
    }
    for dir in created_dirs.into_iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}
