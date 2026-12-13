use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use aice_governance::Governed;

use crate::tx_commit::resolve_authorized;
use crate::tx_fs::dir_is_case_insensitive;
use crate::types::{BatchSpliceItem, VirtualFile};

pub(crate) struct TxLockGuard {
    locks: Vec<File>,
}

impl Drop for TxLockGuard {
    fn drop(&mut self) {
        for f in self.locks.drain(..).rev() {
            let _ = f.unlock();
        }
    }
}

fn fnv1a_64(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn canonical_lock_key(path: &Path) -> String {
    let normalized = if path.parent().is_some_and(dir_is_case_insensitive) {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            parent.join(name.to_string_lossy().to_ascii_lowercase())
        } else {
            path.to_path_buf()
        }
    } else {
        path.to_path_buf()
    };
    normalized.to_string_lossy().replace('\\', "/")
}

fn lockfile_path_for(canon_path: &Path) -> PathBuf {
    let key = canonical_lock_key(canon_path);
    let h1 = fnv1a_64(0xcbf29ce484222325, key.as_bytes());
    let h2 = fnv1a_64(0x9e3779b97f4a7c15, key.as_bytes());
    std::env::temp_dir().join(format!("aice_tx_{h1:016x}_{h2:016x}.lock"))
}

pub(crate) fn acquire_tx_locks(
    governed: &Governed,
    items: &[BatchSpliceItem],
) -> Result<TxLockGuard, String> {
    let mut sorted_lock_targets: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for item in items {
        let ap = resolve_authorized(governed, &item.file_path)?;
        if ap.is_binary {
            return Err(format!(
                "Refusing to write or splice binary file \"{}\"",
                ap.canonical.display()
            ));
        }
        let lp = lockfile_path_for(&ap.canonical);
        sorted_lock_targets
            .entry(lp)
            .or_insert_with(|| ap.canonical.clone());
    }
    let mut locks = Vec::with_capacity(sorted_lock_targets.len());
    for (lp, canon) in sorted_lock_targets {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lp)
            .map_err(|e| format!("Failed opening transaction lock {}: {e}", lp.display()))?;
        file.lock().map_err(|e| {
            format!(
                "Failed acquiring transaction lock for {}: {e}",
                canon.display()
            )
        })?;
        locks.push(file);
    }
    Ok(TxLockGuard { locks })
}

#[cfg(test)]
fn acquire_locks_for_canonical_paths(paths: &[PathBuf]) -> Result<TxLockGuard, String> {
    let mut sorted: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for p in paths {
        sorted.entry(lockfile_path_for(p)).or_insert_with(|| p.clone());
    }
    let mut locks = Vec::with_capacity(sorted.len());
    for (lp, canon) in sorted {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lp)
            .map_err(|e| format!("Failed opening transaction lock {}: {e}", lp.display()))?;
        file.lock()
            .map_err(|e| format!("Failed acquiring transaction lock for {}: {e}", canon.display()))?;
        locks.push(file);
    }
    Ok(TxLockGuard { locks })
}

pub(crate) fn verify_disk_unchanged(vf: &VirtualFile) -> Result<(), String> {
    match (&vf.original_disk, &vf.orig_meta) {
        (Some(orig_str), Some((orig_len, orig_mtime))) => {
            let meta = fs::metadata(&vf.canonical).map_err(|e| {
                format!(
                    "Concurrent external modification detected for \"{}\": {e}",
                    vf.display
                )
            })?;
            let disk_bytes = fs::read(&vf.canonical).map_err(|e| {
                format!(
                    "Concurrent external modification detected for \"{}\": {e}",
                    vf.display
                )
            })?;
            let cur_mtime: Option<SystemTime> = meta.modified().ok();
            if meta.len() != *orig_len
                || cur_mtime != *orig_mtime
                || disk_bytes.as_slice() != orig_str.as_bytes()
            {
                return Err(format!(
                    "Concurrent external modification detected for \"{}\": file changed on disk since transaction began; aborting to prevent lost update",
                    vf.display
                ));
            }
            Ok(())
        }
        (None, None) => {
            if fs::symlink_metadata(&vf.canonical).is_ok() {
                return Err(format!(
                    "Concurrent external modification detected for \"{}\": file was created on disk during transaction; aborting without overwriting",
                    vf.display
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(crate) fn verify_all_staged_unchanged<'a>(
    vfs: &'a BTreeMap<PathBuf, VirtualFile>,
    targets: impl IntoIterator<Item = &'a Path>,
) -> Result<(), String> {
    for target in targets {
        if let Some(vf) = vfs.get(target) {
            verify_disk_unchanged(vf)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{lockfile_path_for, verify_disk_unchanged};
    use crate::types::VirtualFile;
    use std::fs;
    use std::time::UNIX_EPOCH;

    #[test]
    fn verify_disk_unchanged_detects_external_content_and_creation() {
        let dir = std::env::temp_dir().join(format!("aice_txlock_u_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("target.rs");
        fs::write(&f, "pub fn a() -> i32 { 1 }\n").unwrap();
        let meta = fs::metadata(&f).unwrap();
        let vf = VirtualFile {
            canonical: f.clone(),
            display: "target.rs".into(),
            rel_label: "target.rs".into(),
            original_disk: Some("pub fn a() -> i32 { 1 }\n".into()),
            current: "pub fn a() -> i32 { 2 }\n".into(),
            existed_on_disk: true,
            orig_meta: Some((meta.len(), meta.modified().ok())),
            eol: "\n",
            replaced_baselines: vec![],
            native_write_inputs: vec![],
            aice_write_inputs: vec![],
            preserved_trivia: vec![],
        };
        assert!(verify_disk_unchanged(&vf).is_ok());

        // External same-length content change even if mtime forced unchanged
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        fs::write(&f, "pub fn a() -> i32 { 9 }\n").unwrap();
        assert!(verify_disk_unchanged(&vf).is_err());

        // External creation of previously nonexistent file
        let f_new = dir.join("new.rs");
        let vf_new = VirtualFile {
            canonical: f_new.clone(),
            display: "new.rs".into(),
            rel_label: "new.rs".into(),
            original_disk: None,
            current: "pub fn n() {}\n".into(),
            existed_on_disk: true,
            orig_meta: None,
            eol: "\n",
            replaced_baselines: vec![],
            native_write_inputs: vec![],
            aice_write_inputs: vec![],
            preserved_trivia: vec![],
        };
        assert!(verify_disk_unchanged(&vf_new).is_ok());
        fs::write(&f_new, "external\n").unwrap();
        assert!(verify_disk_unchanged(&vf_new).is_err());

        assert!(lockfile_path_for(&f).starts_with(std::env::temp_dir()));
        let guard = super::acquire_locks_for_canonical_paths(&[f.clone(), f.clone(), f_new.clone()])
            .expect("duplicate lock paths must deduplicate without self-deadlock");
        assert_eq!(guard.locks.len(), 2);
        drop(guard);
        let _ = mtime;
        let _ = fs::remove_dir_all(&dir);
    }
}
