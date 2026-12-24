//! Step 34_03 Red -> Green -> Refactor real-data & adversarial TDD suite:
//! 1. True POSIX hardlink preservation (`nlink >= 2`): exact inode, nlink, content,
//!    permission modes (`0755`, `0600`, `0444`, `0644`), BOM/CRLF, multi-hardlink batch,
//!    and zero `.aice.tmp.*` orphans.
//! 2. `nlink == 1` regular files & newly created files keep atomic `.tmp -> rename`.
//! 3. Hostile negative gates: SyntaxFirewall blocks broken hardlink splices (even `--force`),
//!    symlink escape fails closed leaving outside targets untouched, mixed valid + binary
//!    fails closed at governance leaving valid files untouched.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::execute_batch_write;
use aice_governance::{GovernanceError, OutputSurface, PipelineRequest, WriteOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn empty_op() -> WriteOp {
    WriteOp {
        path: None,
        symbol: None,
        code: None,
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create: false,
        overwrite: false,
        force: false,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: Vec::new(),
    }
}

struct TempWs {
    base: PathBuf,
    repo: PathBuf,
    outside: PathBuf,
}

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let raw = std::env::temp_dir().join(format!(
            "aice_s34_bw_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&raw);
        fs::create_dir_all(raw.join("repo/src")).unwrap();
        fs::create_dir_all(raw.join("outside")).unwrap();
        let base = fs::canonicalize(&raw).unwrap();
        let repo = base.join("repo");
        let outside = base.join("outside");
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { base, repo, outside }
    }

    fn write(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, body).unwrap();
        p
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.repo.join(rel)).unwrap()
    }

    fn splice_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        let mut op = empty_op();
        op.code = Some(stream.to_string());
        let gov = authorize(PipelineRequest::new(op, self.repo.clone(), OutputSurface::Cli))
            .expect("authorize stream");
        execute_batch_write(gov.state(), gov.op()).expect("execute_batch_write")
    }
}

#[cfg(unix)]
fn restore_writable_recursive(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                    restore_writable_recursive(&p);
                } else {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o644));
                }
            }
        }
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        #[cfg(unix)]
        restore_writable_recursive(&self.base);
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn assert_zero_tmp_orphans(dir: &Path) {
    let orphans: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".aice.tmp."))
        .collect();
    assert!(orphans.is_empty(), "found orphan .aice.tmp.* files in {}: {orphans:?}", dir.display());
}

#[cfg(unix)]
#[test]
fn s34_01_posix_hardlink_preserves_inode_nlink_content_modes_and_zero_orphans() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let ws = TempWs::new("hardlink_modes");
    for (idx, mode) in [0o644u32, 0o755, 0o600, 0o444].into_iter().enumerate() {
        let rel_a = format!("src/hl_a_{idx}.rs");
        let rel_b = format!("src/hl_b_{idx}.rs");
        let a = ws.write(&rel_a, "pub fn answer() -> i32 { 1 }\n");
        let b = ws.repo.join(&rel_b);
        fs::hard_link(&a, &b).expect("create POSIX hardlink");
        fs::set_permissions(&a, fs::Permissions::from_mode(mode)).unwrap();

        let before_a = fs::symlink_metadata(&a).unwrap();
        let before_b = fs::symlink_metadata(&b).unwrap();
        assert_eq!(before_a.ino(), before_b.ino());
        assert_eq!(before_a.dev(), before_b.dev());
        assert_eq!(before_a.nlink(), 2);

        let mut op = empty_op();
        op.path = Some(PathBuf::from(&rel_a));
        op.symbol = Some("answer".into());
        op.code = Some(format!("pub fn answer() -> i32 {{ {} }}", 100 + idx));
        let gov = authorize(PipelineRequest::new(op, ws.repo.clone(), OutputSurface::Cli))
            .expect("authorize hardlink");
        let rep = execute_batch_write(gov.state(), gov.op()).expect("commit hardlink");
        assert_eq!(rep.exit_code, 0, "mode={mode:o} out={}", rep.emitted_output);

        let after_a = fs::symlink_metadata(&a).unwrap();
        let after_b = fs::symlink_metadata(&b).unwrap();
        let expected_body = format!("pub fn answer() -> i32 {{ {} }}\n", 100 + idx);
        assert_eq!(after_a.dev(), before_a.dev(), "mode={mode:o} dev changed");
        assert_eq!(after_a.ino(), before_a.ino(), "mode={mode:o} inode broken on hl_a");
        assert_eq!(after_b.ino(), before_a.ino(), "mode={mode:o} inode broken on hl_b");
        assert_eq!(after_a.nlink(), 2, "mode={mode:o} nlink dropped on hl_a");
        assert_eq!(after_b.nlink(), 2, "mode={mode:o} nlink dropped on hl_b");
        assert_eq!(after_a.permissions().mode() & 0o777, mode, "mode={mode:o} not preserved on hl_a");
        assert_eq!(after_b.permissions().mode() & 0o777, mode, "mode={mode:o} not preserved on hl_b");
        assert_eq!(ws.read(&rel_a), expected_body);
        assert_eq!(ws.read(&rel_b), expected_body, "hl_b became stale!");
        assert_zero_tmp_orphans(&ws.repo.join("src"));
    }

    // 3-way hardlink + multi-path batch editing BOTH hardlinks in one splice + BOM/CRLF
    let h1 = ws.write("src/tri_1.rs", "\u{FEFF}pub fn a() -> i32 { 1 }\r\npub fn b() -> i32 { 2 }\r\n");
    let h2 = ws.repo.join("src/tri_2.rs");
    let h3 = ws.repo.join("src/tri_3.rs");
    fs::hard_link(&h1, &h2).unwrap();
    fs::hard_link(&h1, &h3).unwrap();
    let orig_ino = fs::symlink_metadata(&h1).unwrap().ino();
    assert_eq!(fs::symlink_metadata(&h1).unwrap().nlink(), 3);

    let batch_stream = concat!(
        "=== src/tri_1.rs:a ===\n",
        "pub fn a() -> i32 { 11 }\n",
        "=== src/tri_2.rs:b ===\n",
        "pub fn b() -> i32 { 22 }\n",
    );
    let rep = ws.splice_stream(batch_stream);
    assert_eq!(rep.exit_code, 0, "multi-hardlink batch failed: {}", rep.emitted_output);
    for (name, p) in [("tri_1", &h1), ("tri_2", &h2), ("tri_3", &h3)] {
        let m = fs::symlink_metadata(p).unwrap();
        assert_eq!(m.ino(), orig_ino, "{name} inode changed");
        assert_eq!(m.nlink(), 3, "{name} nlink changed");
        let text = fs::read_to_string(p).unwrap();
        assert!(text.starts_with('\u{FEFF}'), "{name} lost UTF-8 BOM");
        assert!(text.contains("pub fn a() -> i32 { 11 }\r\n"), "{name} missing a(): {text:?}");
        assert!(text.contains("pub fn b() -> i32 { 22 }\r\n"), "{name} missing b(): {text:?}");
        assert!(!text.replace("\r\n", "").contains('\n'), "{name} gained bare LF: {text:?}");
    }
    assert_zero_tmp_orphans(&ws.repo.join("src"));
}

#[cfg(unix)]
#[test]
fn s34_02_single_link_keeps_atomic_rename_and_preserves_modes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let ws = TempWs::new("single_atomic");
    for (idx, mode) in [0o644u32, 0o600, 0o444].into_iter().enumerate() {
        let rel = format!("src/single_{idx}.rs");
        let p = ws.write(&rel, "pub fn v() -> i32 { 1 }\n");
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        let before = fs::symlink_metadata(&p).unwrap();
        assert_eq!(before.nlink(), 1);

        let mut op = empty_op();
        op.path = Some(PathBuf::from(&rel));
        op.symbol = Some("v".into());
        op.code = Some("pub fn v() -> i32 { 9 }".into());
        let gov = authorize(PipelineRequest::new(op, ws.repo.clone(), OutputSurface::Cli)).unwrap();
        let rep = execute_batch_write(gov.state(), gov.op()).unwrap();
        assert_eq!(rep.exit_code, 0, "mode={mode:o} out={}", rep.emitted_output);

        let after = fs::symlink_metadata(&p).unwrap();
        assert_eq!(after.nlink(), 1);
        assert_ne!(after.ino(), before.ino(), "nlink == 1 must keep atomic tmp->rename (new inode)");
        assert_eq!(after.permissions().mode() & 0o777, mode);
        assert_eq!(ws.read(&rel), "pub fn v() -> i32 { 9 }\n");
        assert_zero_tmp_orphans(&ws.repo.join("src"));
    }

    // Newly created file commits cleanly with zero orphans
    let rep_new = ws.splice_stream("=== src/brand_new.rs:create ===\npub fn fresh() -> i32 { 7 }\n");
    assert_eq!(rep_new.exit_code, 0);
    assert_eq!(ws.read("src/brand_new.rs"), "pub fn fresh() -> i32 { 7 }\n");
    assert_zero_tmp_orphans(&ws.repo.join("src"));
}

#[cfg(unix)]
#[test]
fn s34_03_hardlink_firewall_symlink_escape_and_mixed_binary_fail_closed() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let ws = TempWs::new("hardlink_adversarial");
    let hl_a = ws.write("src/hl_a.rs", "pub fn ok() -> i32 { 1 }\n");
    let hl_b = ws.repo.join("src/hl_b.rs");
    fs::hard_link(&hl_a, &hl_b).unwrap();
    fs::set_permissions(&hl_a, fs::Permissions::from_mode(0o600)).unwrap();
    let orig_ino = fs::symlink_metadata(&hl_a).unwrap().ino();

    // 1. Broken syntax on hardlink (even with --force) -> exit 2, inode/nlink/content/mode untouched
    let mut bad_op = empty_op();
    bad_op.path = Some("src/hl_a.rs".into());
    bad_op.symbol = Some("ok".into());
    bad_op.code = Some("pub fn ok( -> i32 { let = ; }".into());
    bad_op.force = true;
    let gov = authorize(PipelineRequest::new(bad_op, ws.repo.clone(), OutputSurface::Cli)).unwrap();
    let rep = execute_batch_write(gov.state(), gov.op()).unwrap();
    assert_eq!(rep.exit_code, 2, "broken hardlink splice must exit 2: {}", rep.emitted_output);
    assert_eq!(fs::symlink_metadata(&hl_a).unwrap().ino(), orig_ino);
    assert_eq!(fs::symlink_metadata(&hl_b).unwrap().ino(), orig_ino);
    assert_eq!(fs::symlink_metadata(&hl_a).unwrap().nlink(), 2);
    assert_eq!(fs::symlink_metadata(&hl_a).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(ws.read("src/hl_a.rs"), "pub fn ok() -> i32 { 1 }\n");
    assert_eq!(ws.read("src/hl_b.rs"), "pub fn ok() -> i32 { 1 }\n");

    // 2. Symlink escape to outside hardlinked victim -> fails closed at governance, victim untouched
    let victim_a = ws.outside.join("victim_a.rs");
    let victim_b = ws.outside.join("victim_b.rs");
    fs::write(&victim_a, "pub const SECRET: &str = \"SAFE\";\n").unwrap();
    fs::hard_link(&victim_a, &victim_b).unwrap();
    std::os::unix::fs::symlink(&victim_a, ws.repo.join("src/escape.rs")).unwrap();
    let mut esc_op = empty_op();
    esc_op.path = Some("src/escape.rs".into());
    esc_op.overwrite = true;
    esc_op.code = Some("pub const SECRET: &str = \"PWNED\";\n".into());
    let esc_err = authorize(PipelineRequest::new(esc_op, ws.repo.clone(), OutputSurface::Cli))
        .expect_err("symlink escape must be rejected by governance");
    assert!(matches!(esc_err, GovernanceError::PathOutsideAllowedRoots(_)), "got {esc_err:?}");
    assert_eq!(fs::read_to_string(&victim_a).unwrap(), "pub const SECRET: &str = \"SAFE\";\n");
    assert_eq!(fs::read_to_string(&victim_b).unwrap(), "pub const SECRET: &str = \"SAFE\";\n");

    // 3. Mixed valid f1.rs + binary img.png fails closed at governance (0 written)
    ws.write("src/f1.rs", "pub fn f1() -> i32 { 1 }\n");
    fs::write(ws.repo.join("img.png"), [0x89, b'P', b'N', b'G', 0x00, 0x01]).unwrap();
    let mut mix_op = empty_op();
    mix_op.code = Some(
        "=== src/f1.rs:f1 ===\npub fn f1() -> i32 { 2 }\n=== img.png:overwrite ===\nnot a png\n"
            .into(),
    );
    let mix_err = authorize(PipelineRequest::new(mix_op, ws.repo.clone(), OutputSurface::Cli))
        .expect_err("mixed valid + binary must fail closed at governance");
    assert!(matches!(mix_err, GovernanceError::BinaryWriteForbidden(_)), "got {mix_err:?}");
    assert_eq!(ws.read("src/f1.rs"), "pub fn f1() -> i32 { 1 }\n");
    assert_zero_tmp_orphans(&ws.repo.join("src"));
}
