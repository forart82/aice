use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_wsl_bw_{name}_{}_{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
    dir
}

fn empty_op() -> WriteOp {
    WriteOp {
        path: None,
        symbol: None,
        code: None,
        template: None,
        body: None,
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
        in_place: false,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: vec![],
    }
}

fn has_bare_lf(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().enumerate().any(|(i, &c)| c == b'\n' && (i == 0 || b[i - 1] != b'\r'))
}

#[test]
fn eof_append_and_overwrite_preserve_crlf_on_existing_files_without_corrupting_lf() {
    let ws = fresh_dir("crlf_splice");
    let crlf_path = ws.join("src/win.ts");
    let lf_path = ws.join("src/unix.ts");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(&crlf_path, "export function a(): number {\r\n  return 1;\r\n}\r\n").unwrap();
    fs::write(&lf_path, "export function a(): number {\n  return 1;\n}\n").unwrap();

    // 1. Multi-line :eof append onto CRLF file must keep 100% CRLF (zero bare LF)
    let mut op = empty_op();
    op.path = Some("src/win.ts".into());
    op.symbol = Some(":eof".into());
    op.code = Some("export function b(): number {\n  return 2;\n}\n".into());
    let gov = authorize(PipelineRequest::new(op, ws.clone(), OutputSurface::Cli)).expect("auth");
    let res = execute_batch_write(gov.state(), gov.op());
    assert!(res.is_ok(), "eof splice failed: {:?}", res.err());
    let after_eof = fs::read_to_string(&crlf_path).unwrap();
    assert!(after_eof.contains("\r\n"), "file must stay CRLF");
    assert!(!has_bare_lf(&after_eof), ":eof mixed bare LF into CRLF file:\n{after_eof:?}");

    // 2. :overwrite / * preserves explicit verbatim overwrite contract (batch_write_specs.rs:1457)
    //    while updating vf.eol so subsequent edits in the same batch match the new EOL.
    let mut op2 = empty_op();
    op2.path = Some("src/win.ts".into());
    op2.symbol = Some("*".into());
    op2.code = Some("export function c(): number {\r\n  return 3;\r\n}\r\n".into());
    op2.overwrite = true;
    op2.force = true;
    let gov2 = authorize(PipelineRequest::new(op2, ws.clone(), OutputSurface::Cli)).expect("auth");
    let res2 = execute_batch_write(gov2.state(), gov2.op());
    assert!(res2.is_ok(), "overwrite splice failed: {:?}", res2.err());
    let after_ow = fs::read_to_string(&crlf_path).unwrap();
    assert!(after_ow.contains("\r\n"), "explicit CRLF overwrite must keep CRLF:\n{after_ow:?}");
    assert!(!has_bare_lf(&after_ow), "explicit CRLF overwrite must not introduce LF:\n{after_ow:?}");

    // 3. Negative gate: existing LF file remains 100% LF (zero CR)
    let mut op3 = empty_op();
    op3.path = Some("src/unix.ts".into());
    op3.symbol = Some(":eof".into());
    op3.code = Some("export function d(): number {\n  return 4;\n}\n".into());
    let gov3 = authorize(PipelineRequest::new(op3, ws.clone(), OutputSurface::Cli)).expect("auth");
    let res3 = execute_batch_write(gov3.state(), gov3.op());
    assert!(res3.is_ok(), "lf splice failed: {:?}", res3.err());
    let after_lf = fs::read_to_string(&lf_path).unwrap();
    assert!(!after_lf.contains('\r'), "LF file must not gain CR:\n{after_lf:?}");

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn ext4_hardlink_is_not_falsely_aliased_and_overwrite_preserves_lf_and_bom() {
    let ws = fresh_dir("hardlink_and_bom");
    fs::create_dir_all(ws.join("src")).unwrap();

    // 1. Real POSIX hardlink (nlink == 2): both directory entries stay independently editable
    let upper = ws.join("src/App.ts");
    let lower = ws.join("src/app.ts");
    fs::write(
        &upper,
        "export function fnA(): number {\n  return 1;\n}\n\nexport function fnB(): number {\n  return 2;\n}\n",
    )
    .unwrap();
    fs::hard_link(&upper, &lower).expect("hardlink");

    let stream = concat!(
        "=== src/App.ts:fnA ===\n",
        "export function fnA(): number {\n  return 10;\n}\n",
        "=== src/app.ts:fnB ===\n",
        "export function fnB(): number {\n  return 20;\n}\n",
    );
    let mut op = empty_op();
    op.code = Some(stream.into());
    op.target_paths = vec!["src/App.ts".into(), "src/app.ts".into()];
    let gov = authorize(PipelineRequest::new(op, ws.clone(), OutputSurface::Cli)).expect("auth");
    let res = execute_batch_write(gov.state(), gov.op());
    assert!(res.is_ok(), "batch splice failed: {:?}", res.err());
    assert!(fs::read_to_string(&upper).unwrap().contains("return 10;"));
    assert!(fs::read_to_string(&lower).unwrap().contains("return 20;"), "lower entry must not be silently untouched");

    // 2. Surgical :eof onto existing LF + UTF-8 BOM file preserves LF and BOM
    let bom_lf = ws.join("src/bom.ts");
    fs::write(&bom_lf, "\u{FEFF}export const X = 1;\n").unwrap();
    let mut op2 = empty_op();
    op2.path = Some("src/bom.ts".into());
    op2.symbol = Some(":eof".into());
    op2.code = Some("export const Y = 3;\r\n".into());
    let gov2 = authorize(PipelineRequest::new(op2, ws.clone(), OutputSurface::Cli)).expect("auth");
    assert!(execute_batch_write(gov2.state(), gov2.op()).is_ok());
    let after_bom = fs::read_to_string(&bom_lf).unwrap();
    assert!(after_bom.starts_with('\u{FEFF}'), "UTF-8 BOM must be preserved on :eof");
    assert!(!after_bom.contains('\r'), "CRLF payload appended to LF file must normalize to LF: {after_bom:?}");

    // 3. :create CRLF file via JSON --batch + :eof in one batch keeps 100% CRLF (updates vf.eol on create)
    let batch_json = r#"[{"file":"src/new_win.ts","create":true,"code":"export const A = 1;\r\n"},{"file":"src/new_win.ts","symbol":":eof","code":"export const B = 2;\n"}]"#;
    let mut op3 = empty_op();
    op3.batch = Some(batch_json.into());
    op3.target_paths = vec!["src/new_win.ts".into()];
    let gov3 = authorize(PipelineRequest::new(op3, ws.clone(), OutputSurface::Cli)).expect("auth");
    assert!(execute_batch_write(gov3.state(), gov3.op()).is_ok());
    let created = fs::read_to_string(ws.join("src/new_win.ts")).unwrap();
    assert!(created.contains("\r\n") && !has_bare_lf(&created), "created CRLF + :eof mixed LF: {created:?}");

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn readonly_target_commits_cleanly_preserves_mode_and_leaves_zero_tmp_orphans() {
    let ws = fresh_dir("readonly_commit");
    let src_dir = ws.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let ro = src_dir.join("ro.ts");
    fs::write(&ro, "export function a(): number {\n  return 1;\n}\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o444)).unwrap();
    }

    let mut op = empty_op();
    op.path = Some("src/ro.ts".into());
    op.symbol = Some("a".into());
    op.code = Some("export function a(): number {\n  return 42;\n}\n".into());
    let gov = authorize(PipelineRequest::new(op, ws.clone(), OutputSurface::Cli)).expect("auth");
    let res = execute_batch_write(gov.state(), gov.op());
    assert!(res.is_ok(), "readonly splice failed: {:?}", res.err());
    assert!(fs::read_to_string(&ro).unwrap().contains("return 42;"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&ro).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o444, "readonly 0o444 mode must be preserved, got {:o}", mode);
    }

    let orphans: Vec<_> = fs::read_dir(&src_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".aice.tmp."))
        .collect();
    assert!(orphans.is_empty(), "left orphan temp files: {orphans:?}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&ro, fs::Permissions::from_mode(0o644));
    }
    let _ = fs::remove_dir_all(&ws);
}
