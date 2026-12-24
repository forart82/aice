//! Rollback-safe locked in-place commit for POSIX hardlinks (`nlink >= 2`).
//! Preserves exact inode, `nlink`, and permissions without following symlinks.
use std::path::Path;

use crate::types::VirtualFile;

#[cfg(unix)]
use std::fs::{self, File, OpenOptions, Permissions};
#[cfg(unix)]
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(unix)]
use crate::tx_fs::sync_file_tolerant;

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64")))]
const O_NOFOLLOW_FLAG: i32 = 0o400_000;
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const O_NOFOLLOW_FLAG: i32 = 0o100_000;
#[cfg(target_os = "macos")]
const O_NOFOLLOW_FLAG: i32 = 0x0100;
#[cfg(all(
    unix,
    not(any(
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64", target_arch = "aarch64", target_arch = "arm")
        ),
        target_os = "macos"
    ))
))]
const O_NOFOLLOW_FLAG: i32 = 0;

#[cfg(unix)]
pub(crate) fn is_same_hardlink_inode(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    ma.file_type().is_file()
        && mb.file_type().is_file()
        && ma.nlink() >= 2
        && mb.nlink() >= 2
        && ma.dev() == mb.dev()
        && ma.ino() == mb.ino()
}

#[cfg(not(unix))]
pub(crate) fn is_same_hardlink_inode(_a: &Path, _b: &Path) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn hardlink_inode_lock_key(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.file_type().is_file() && meta.nlink() >= 2)
        .then(|| format!("inode:{}:{}", meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
pub(crate) fn hardlink_inode_lock_key(_path: &Path) -> Option<String> {
    None
}

#[cfg(unix)]
struct PermRestoreGuard<'a> {
    path: &'a Path,
    perms: Option<Permissions>,
}

#[cfg(unix)]
impl Drop for PermRestoreGuard<'_> {
    fn drop(&mut self) {
        if let Some(perms) = self.perms.take() {
            let _ = fs::set_permissions(self.path, perms);
        }
    }
}

#[cfg(unix)]
fn rewrite_fd_with_rollback(f: &mut File, new_bytes: &[u8], orig_bytes: &[u8]) -> std::io::Result<()> {
    let res = f
        .seek(SeekFrom::Start(0))
        .and_then(|_| f.set_len(0))
        .and_then(|_| f.write_all(new_bytes))
        .and_then(|_| sync_file_tolerant(f));
    if let Err(err) = res {
        let _ = f
            .seek(SeekFrom::Start(0))
            .and_then(|_| f.set_len(0))
            .and_then(|_| f.write_all(orig_bytes))
            .and_then(|_| sync_file_tolerant(f));
        return Err(err);
    }
    Ok(())
}

/// If `vf.canonical` is an existing regular non-symlink POSIX hardlink (`nlink >= 2`),
/// commits in place to preserve the shared inode, returning `Ok(true)`.
/// Returns `Ok(false)` for newly created or `nlink == 1` files so callers keep atomic rename.
#[cfg(unix)]
pub(crate) fn try_commit_hardlink_in_place(vf: &VirtualFile) -> Result<bool, String> {
    let Some(orig_disk) = vf.original_disk.as_deref() else {
        return Ok(false);
    };
    let pre = fs::symlink_metadata(&vf.canonical)
        .map_err(|e| format!("Failed statting {}: {e}", vf.rel_label))?;
    if pre.file_type().is_symlink() {
        return Err(format!("Refusing to commit through symlink \"{}\"", vf.rel_label));
    }
    if !pre.file_type().is_file() || pre.nlink() < 2 {
        return Ok(false);
    }

    let (orig_dev, orig_ino) = (pre.dev(), pre.ino());
    let orig_perms = pre.permissions();
    let needs_relax = (orig_perms.mode() & 0o200) == 0;
    let mut guard = PermRestoreGuard { path: &vf.canonical, perms: None };
    if needs_relax {
        let mut w = orig_perms.clone();
        w.set_mode(orig_perms.mode() | 0o200);
        fs::set_permissions(&vf.canonical, w)
            .map_err(|e| format!("Failed relaxing read-only hardlink {}: {e}", vf.rel_label))?;
        guard.perms = Some(orig_perms.clone());
    }

    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    if O_NOFOLLOW_FLAG != 0 {
        opts.custom_flags(O_NOFOLLOW_FLAG);
    }
    let mut f = opts
        .open(&vf.canonical)
        .map_err(|e| format!("Failed opening hardlink {}: {e}", vf.rel_label))?;
    let fd_meta = f
        .metadata()
        .map_err(|e| format!("Failed statting opened hardlink {}: {e}", vf.rel_label))?;
    if !fd_meta.file_type().is_file() || fd_meta.dev() != orig_dev || fd_meta.ino() != orig_ino {
        return Err(format!(
            "Refusing to commit hardlink \"{}\": target inode changed during open",
            vf.rel_label
        ));
    }

    let mut orig_bytes = Vec::with_capacity(orig_disk.len());
    f.read_to_end(&mut orig_bytes)
        .map_err(|e| format!("Failed reading hardlink {}: {e}", vf.rel_label))?;
    if orig_bytes.as_slice() != orig_disk.as_bytes() {
        return Err(format!(
            "Concurrent external modification detected for \"{}\": file changed on disk since transaction began; aborting to prevent lost update",
            vf.display
        ));
    }

    let write_res = rewrite_fd_with_rollback(&mut f, vf.current.as_bytes(), &orig_bytes);
    if needs_relax {
        let restore_res = f.set_permissions(orig_perms);
        if restore_res.is_ok() {
            guard.perms = None;
        }
        if let Err(we) = write_res {
            return Err(format!("Failed committing hardlink {}: {we}", vf.rel_label));
        }
        restore_res.map_err(|e| format!("Failed restoring permissions on {}: {e}", vf.rel_label))?;
    } else if let Err(we) = write_res {
        return Err(format!("Failed committing hardlink {}: {we}", vf.rel_label));
    }
    Ok(true)
}

#[cfg(not(unix))]
pub(crate) fn try_commit_hardlink_in_place(_vf: &VirtualFile) -> Result<bool, String> {
    Ok(false)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, symlink};

    use crate::tx_fs::commit_single_file_atomically;
    use crate::types::VirtualFile;

    #[test]
    fn commit_refuses_symlink_pointing_to_hardlinked_victim() {
        let dir = std::env::temp_dir().join(format!("aice_s34_sym_refuse_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let victim_a = dir.join("victim_a.rs");
        let victim_b = dir.join("victim_b.rs");
        let link = dir.join("link.rs");
        let orig = "pub fn safe() -> i32 { 1 }\n";
        fs::write(&victim_a, orig).unwrap();
        fs::hard_link(&victim_a, &victim_b).unwrap();
        symlink(&victim_a, &link).unwrap();
        let meta = fs::metadata(&link).unwrap();
        let orig_ino = fs::symlink_metadata(&victim_a).unwrap().ino();

        let vf = VirtualFile {
            canonical: link.clone(),
            display: "link.rs".into(),
            rel_label: "link.rs".into(),
            original_disk: Some(orig.into()),
            current: "pub fn pwned() -> i32 { 999 }\n".into(),
            existed_on_disk: true,
            orig_meta: Some((meta.len(), meta.modified().ok())),
            eol: "\n",
            replaced_baselines: Vec::new(),
            native_write_inputs: Vec::new(),
            aice_write_inputs: Vec::new(),
            preserved_trivia: Vec::new(),
        };
        let err = commit_single_file_atomically(&vf).expect_err("symlink commit must be rejected");
        assert!(err.contains("Refusing to commit through symlink"), "err={err}");
        assert_eq!(fs::read_to_string(&victim_a).unwrap(), orig);
        assert_eq!(fs::symlink_metadata(&victim_a).unwrap().ino(), orig_ino);
        assert_eq!(fs::symlink_metadata(&victim_a).unwrap().nlink(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
