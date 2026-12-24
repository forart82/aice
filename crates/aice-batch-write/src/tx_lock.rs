use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use aice_governance::Governed;

use crate::tx_commit::resolve_authorized;
use crate::tx_fs::dir_is_case_insensitive;
use crate::types::{BatchSpliceItem, VirtualFile};

pub(crate) const TX_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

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
    bytes.iter().fold(seed, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}

#[cfg(unix)]
fn current_uid() -> Result<u32, String> {
    use std::os::unix::fs::MetadataExt;
    static UID: OnceLock<Result<u32, String>> = OnceLock::new();
    UID.get_or_init(|| {
        if let Ok(meta) = fs::metadata("/proc/self") {
            return Ok(meta.uid());
        }
        let pid = std::process::id();
        for n in 0..32u32 {
            let probe = std::env::temp_dir().join(format!(".aice_uid_probe_{pid}_{n}"));
            match OpenOptions::new().write(true).create_new(true).open(&probe) {
                Ok(f) => {
                    let uid = f.metadata().map(|m| m.uid()).map_err(|e| e.to_string());
                    drop(f);
                    let _ = fs::remove_file(&probe);
                    return uid;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Failed probing process UID: {e}")),
            }
        }
        Err("Failed probing process UID: temp probe collision".into())
    })
    .clone()
}

#[cfg(unix)]
pub(crate) fn ensure_secure_lock_dir(dir: &Path, expected_uid: u32) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Err(ce) = fs::DirBuilder::new().mode(0o700).create(dir)
                && ce.kind() != ErrorKind::AlreadyExists
            {
                return Err(format!("Failed creating private lock dir {}: {ce}", dir.display()));
            }
        }
        Err(e) => return Err(format!("Failed statting lock dir {}: {e}", dir.display())),
        Ok(_) => {}
    }
    let meta = fs::symlink_metadata(dir).map_err(|e| format!("Failed verifying lock dir {}: {e}", dir.display()))?;
    if meta.file_type().is_symlink() { return Err(format!("Refusing symlink lock directory {}", dir.display())); }
    if !meta.file_type().is_dir() { return Err(format!("Refusing non-directory lock path {}", dir.display())); }
    if meta.uid() != expected_uid {
        return Err(format!("Refusing lock directory {} owned by uid {} (expected {})", dir.display(), meta.uid(), expected_uid));
    }
    let mode = meta.mode() & 0o777;
    if mode != 0o700 {
        return Err(format!("Refusing insecure lock directory {} with mode {:04o} (expected 0700)", dir.display(), mode));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn ensure_secure_lock_dir(dir: &Path, _expected_uid: u32) -> Result<(), String> {
    if !dir.exists() {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed creating lock dir {}: {e}", dir.display()))?;
    }
    Ok(())
}

fn resolve_private_lock_dir() -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        let uid = current_uid()?;
        let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(xdg) if !xdg.is_empty() && Path::new(&xdg).is_absolute() && Path::new(&xdg).is_dir() => {
                PathBuf::from(xdg).join("aice-locks")
            }
            _ => std::env::temp_dir().join(format!("aice-locks-{uid}")),
        };
        ensure_secure_lock_dir(&dir, uid)?;
        Ok(dir)
    }
    #[cfg(not(unix))]
    {
        let dir = std::env::temp_dir().join("aice-locks");
        ensure_secure_lock_dir(&dir, 0)?;
        Ok(dir)
    }
}

fn canonical_lock_key(path: &Path) -> String {
    let normalized = if path.parent().is_some_and(dir_is_case_insensitive)
        && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
    {
        parent.join(name.to_string_lossy().to_ascii_lowercase())
    } else {
        path.to_path_buf()
    };
    normalized.to_string_lossy().replace('\\', "/")
}

fn lockfile_name_for_key(key: &str) -> String {
    let h1 = fnv1a_64(0xcbf29ce484222325, key.as_bytes());
    let h2 = fnv1a_64(0x9e3779b97f4a7c15, key.as_bytes());
    format!("aice_tx_{h1:016x}_{h2:016x}.lock")
}

fn lockfile_name_for(canon_path: &Path) -> String {
    lockfile_name_for_key(&canonical_lock_key(canon_path))
}

fn open_verified_lockfile(lp: &Path) -> Result<File, String> {
    #[cfg(unix)]
    let uid = current_uid()?;
    #[cfg(unix)]
    if let Ok(meta) = fs::symlink_metadata(lp) {
        use std::os::unix::fs::MetadataExt;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.uid() != uid {
            return Err(format!("Refusing unsafe transaction lockfile {}", lp.display()));
        }
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    { std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600); }
    let file = opts.open(lp).map_err(|e| format!("Failed opening transaction lock {}: {e}", lp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(|e| format!("Failed statting lock {}: {e}", lp.display()))?;
        if !meta.file_type().is_file() || meta.uid() != uid {
            return Err(format!("Refusing unsafe transaction lockfile {}", lp.display()));
        }
    }
    Ok(file)
}

fn acquire_file_lock_bounded(file: &File, canon: &Path, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    let mut backoff_ms = 5u64;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    return Err(format!(
                        "Timed out after {}ms waiting for transaction lock on {}",
                        timeout.as_millis(), canon.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(backoff_ms).min(timeout.saturating_sub(elapsed)));
                backoff_ms = (backoff_ms * 2).min(50);
            }
            Err(TryLockError::Error(e)) => {
                return Err(format!("Failed acquiring transaction lock for {}: {e}", canon.display()));
            }
        }
    }
}

fn acquire_sorted_locks(
    lock_dir: &Path,
    targets: impl IntoIterator<Item = PathBuf>,
    timeout: Duration,
) -> Result<TxLockGuard, String> {
    let mut sorted: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for canon in targets {
        if let Some(ino_key) = crate::tx_hardlink::hardlink_inode_lock_key(&canon) {
            sorted.entry(lock_dir.join(lockfile_name_for_key(&ino_key))).or_insert_with(|| canon.clone());
        }
        sorted.entry(lock_dir.join(lockfile_name_for(&canon))).or_insert(canon);
    }
    let mut guard = TxLockGuard { locks: Vec::with_capacity(sorted.len()) };
    for (lp, canon) in sorted {
        let file = open_verified_lockfile(&lp)?;
        acquire_file_lock_bounded(&file, &canon, timeout)?;
        guard.locks.push(file);
    }
    Ok(guard)
}

pub(crate) fn acquire_tx_locks(governed: &Governed, items: &[BatchSpliceItem]) -> Result<TxLockGuard, String> {
    let lock_dir = resolve_private_lock_dir()?;
    let mut targets = Vec::with_capacity(items.len());
    for item in items {
        targets.push(resolve_authorized(governed, &item.file_path)?.canonical.clone());
    }
    acquire_sorted_locks(&lock_dir, targets, TX_LOCK_TIMEOUT)
}

pub(crate) fn verify_disk_unchanged(vf: &VirtualFile) -> Result<(), String> {
    match (&vf.original_disk, &vf.orig_meta) {
        (Some(orig_str), Some((orig_len, orig_mtime))) => {
            let meta = fs::metadata(&vf.canonical)
                .map_err(|e| format!("Concurrent external modification detected for \"{}\": {e}", vf.display))?;
            let disk_bytes = fs::read(&vf.canonical)
                .map_err(|e| format!("Concurrent external modification detected for \"{}\": {e}", vf.display))?;
            let cur_mtime: Option<SystemTime> = meta.modified().ok();
            if meta.len() != *orig_len || cur_mtime != *orig_mtime || disk_bytes.as_slice() != orig_str.as_bytes() {
                return Err(format!(
                    "Concurrent external modification detected for \"{}\": file changed on disk since transaction began; aborting to prevent lost update",
                    vf.display
                ));
            }
            Ok(())
        }
        (None, None) if fs::symlink_metadata(&vf.canonical).is_ok() => Err(format!(
            "Concurrent external modification detected for \"{}\": file was created on disk during transaction; aborting without overwriting",
            vf.display
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn tx_lock_private_dir_hardening_dedup_and_bounded_timeout() {
        let dir = std::env::temp_dir().join(format!("aice_txlock_h_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("target.rs");
        fs::write(&f, "pub fn a() -> i32 { 1 }\n").unwrap();
        let meta = fs::metadata(&f).unwrap();
        let vf = VirtualFile {
            canonical: f.clone(), display: "target.rs".into(), rel_label: "target.rs".into(),
            original_disk: Some("pub fn a() -> i32 { 1 }\n".into()), current: "pub fn a() -> i32 { 2 }\n".into(),
            existed_on_disk: true, orig_meta: Some((meta.len(), meta.modified().ok())), eol: "\n",
            replaced_baselines: vec![], native_write_inputs: vec![], aice_write_inputs: vec![], preserved_trivia: vec![],
        };
        assert!(verify_disk_unchanged(&vf).is_ok());
        fs::write(&f, "pub fn a() -> i32 { 9 }\n").unwrap();
        assert!(verify_disk_unchanged(&vf).is_err());

        let lock_dir = resolve_private_lock_dir().expect("private lock dir");
        assert!(lock_dir.file_name().unwrap().to_string_lossy().starts_with("aice-locks"));
        assert_eq!(acquire_sorted_locks(&lock_dir, [f.clone(), f.clone()], TX_LOCK_TIMEOUT).unwrap().locks.len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let uid = current_uid().unwrap();
            let world = dir.join("world_dir");
            fs::create_dir(&world).unwrap();
            fs::set_permissions(&world, fs::Permissions::from_mode(0o777)).unwrap();
            assert!(ensure_secure_lock_dir(&world, uid).unwrap_err().contains("0700"));
            let sym = dir.join("sym_dir");
            symlink(&world, &sym).unwrap();
            assert!(ensure_secure_lock_dir(&sym, uid).unwrap_err().contains("symlink"));
            let priv_d = dir.join("priv_ok");
            ensure_secure_lock_dir(&priv_d, uid).unwrap();
            assert_eq!(fs::metadata(&priv_d).unwrap().permissions().mode() & 0o777, 0o700);
            assert!(ensure_secure_lock_dir(&priv_d, uid.wrapping_add(1)).unwrap_err().contains("owned by uid"));
        }
        assert_eq!(TX_LOCK_TIMEOUT, Duration::from_secs(5));
        let bar = Arc::new(Barrier::new(2));
        let (b2, ld2, f2) = (Arc::clone(&bar), lock_dir.clone(), f.clone());
        let holder = std::thread::spawn(move || {
            let _h = acquire_sorted_locks(&ld2, [f2], TX_LOCK_TIMEOUT).unwrap();
            b2.wait();
            std::thread::sleep(Duration::from_millis(250));
        });
        bar.wait();
        let t0 = Instant::now();
        let err = acquire_sorted_locks(&lock_dir, [f.clone()], Duration::from_millis(120)).err().expect("timeout");
        assert!(err.contains("Timed out") && t0.elapsed() < Duration::from_secs(2), "err={err}");
        holder.join().unwrap();
        assert!(acquire_sorted_locks(&lock_dir, [f], Duration::from_millis(500)).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
