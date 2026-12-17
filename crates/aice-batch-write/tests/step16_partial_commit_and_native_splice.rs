use std::fs;
use std::path::{Path, PathBuf};

use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

fn base_op() -> WriteOp {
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
        in_place: true,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: Vec::new(),
    }
}

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "aice_step16_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn run_op(&self, op: WriteOp) -> aice_batch_write::BatchWriteReport {
        let gov = authorize(PipelineRequest::new(
            op.clone(),
            self.0.clone(),
            OutputSurface::Cli,
        ))
        .unwrap();
        execute_batch_write(gov.state(), &op).unwrap()
    }

    fn splice_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        let mut op = base_op();
        op.code = Some(stream.to_string());
        self.run_op(op)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn partial_commit_3_file_batch_exit_0_1_2_and_json_fields() {
    let ws = TempWs::new("partial3");
    ws.write("src/a.rs", "pub fn a() -> i32 {\n    1\n}\n");
    ws.write("src/b.rs", "pub fn b() -> i32 {\n    2\n}\n");
    ws.write("src/c.rs", "pub fn c() -> i32 {\n    3\n}\n");

    // 1. 3/3 valid -> exit 0, OK 3/3
    let all_ok = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 {\n    10\n}\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 {\n    20\n}\n",
        "=== src/c.rs:c ===\n",
        "pub fn c() -> i32 {\n    30\n}\n",
    );
    let rep0 = ws.splice_stream(all_ok);
    assert_eq!(rep0.exit_code, 0, "out={}", rep0.emitted_output);
    assert!(rep0.emitted_output.contains("OK 3/3"), "out={}", rep0.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 {\n    10\n}\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 {\n    20\n}\n");
    assert_eq!(ws.read("src/c.rs"), "pub fn c() -> i32 {\n    30\n}\n");

    // 2. 2 valid + 1 syntax-broken -> 2 written cleanly, broken file untouched, exit 1
    let c_before = ws.read("src/c.rs");
    let partial = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 {\n    100\n}\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 {\n    200\n}\n",
        "=== src/c.rs:c ===\n",
        "pub fn c() -> i32 {\n    let broken = (\n}\n",
    );
    let rep1 = ws.splice_stream(partial);
    assert_eq!(rep1.exit_code, 1, "expected partial exit 1, out={}", rep1.emitted_output);
    assert!(
        rep1.emitted_output.contains("PARTIAL 2/3 written"),
        "missing PARTIAL banner: {}",
        rep1.emitted_output
    );
    assert!(rep1.emitted_output.contains("OK src/a.rs"), "out={}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("OK src/b.rs"), "out={}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("ERR src/c.rs:"), "out={}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains('│'), "missing numbered context: {}", rep1.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 {\n    100\n}\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 {\n    200\n}\n");
    assert_eq!(ws.read("src/c.rs"), c_before, "broken file must remain untouched on disk");

    // 2b. Partial commit with --json emits writtenFiles + failedFiles
    let mut partial_json = base_op();
    partial_json.json = true;
    partial_json.code = Some(concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 {\n    101\n}\n",
        "=== src/c.rs:c ===\n",
        "pub fn c( -> {\n",
    ).into());
    let rep_j = ws.run_op(partial_json);
    assert_eq!(rep_j.exit_code, 1, "out={}", rep_j.emitted_output);
    assert!(rep_j.emitted_output.contains("\"writtenFiles\""), "json={}", rep_j.emitted_output);
    assert!(rep_j.emitted_output.contains("\"failedFiles\""), "json={}", rep_j.emitted_output);
    assert!(rep_j.emitted_output.contains("src/a.rs"), "json={}", rep_j.emitted_output);
    assert!(rep_j.emitted_output.contains("src/c.rs"), "json={}", rep_j.emitted_output);

    // 3. All 3 broken -> 0 written, all untouched, exit 2
    let a_before = ws.read("src/a.rs");
    let b_before = ws.read("src/b.rs");
    let all_bad = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a( -> {\n",
        "=== src/b.rs:b ===\n",
        "pub fn b( -> {\n",
        "=== src/c.rs:c ===\n",
        "pub fn c( -> {\n",
    );
    let rep2 = ws.splice_stream(all_bad);
    assert_eq!(rep2.exit_code, 2, "expected exit 2 on 0 written, out={}", rep2.emitted_output);
    assert!(rep2.emitted_output.contains("ERR src/a.rs:"), "out={}", rep2.emitted_output);
    assert!(rep2.emitted_output.contains("ERR src/b.rs:"), "out={}", rep2.emitted_output);
    assert!(rep2.emitted_output.contains("ERR src/c.rs:"), "out={}", rep2.emitted_output);
    assert_eq!(ws.read("src/a.rs"), a_before);
    assert_eq!(ws.read("src/b.rs"), b_before);
    assert_eq!(ws.read("src/c.rs"), c_before);
}

#[test]
fn complete_file_and_line_diagnostics_for_all_splice_error_modes() {
    let ws = TempWs::new("diag");
    ws.write(
        "src/sample.rs",
        "pub fn alpha(x: i32) -> i32 {\n    let y = x + 1;\n    y\n}\n",
    );

    // 1. Malformed hunk (missing ===)
    let r_mal = ws.splice_stream("=== src/sample.rs ===\n<<<\nlet y = x + 1;\n>>>\n");
    assert_eq!(r_mal.exit_code, 2);
    assert!(r_mal.emitted_output.contains("src/sample.rs"), "mal={}", r_mal.emitted_output);
    assert!(
        r_mal.emitted_output.contains("src/sample.rs:") || r_mal.emitted_output.contains("L1"),
        "mal={}",
        r_mal.emitted_output
    );

    // 2. Empty hunk search block (via direct apply_hunk_blocks)
    let empty_block = vec![aice_batch_write::hunk::HunkBlock {
        search: "\n\n".into(),
        replace: "\n\n".into(),
        hint_line: None,
    }];
    let ctx = aice_batch_write::hunk_match::EnclosingContext::full_file(None);
    let err_empty = aice_batch_write::hunk_match::apply_hunk_blocks(
        "pub fn alpha() {}\n",
        &empty_block,
        Path::new("src/sample.rs"),
        aice_lang_registry::LanguageId::Rust,
        "\n",
        1,
        &ctx,
    )
    .unwrap_err();
    assert!(err_empty.contains("src/sample.rs"), "empty={err_empty}");
    assert!(err_empty.contains("L1"), "empty={err_empty}");

    // 3. Missing AST symbol
    let r_sym = ws.splice_stream("=== src/sample.rs:does_not_exist ===\npub fn does_not_exist() {}\n");
    assert_eq!(r_sym.exit_code, 2);
    assert!(r_sym.emitted_output.contains("src/sample.rs"), "sym={}", r_sym.emitted_output);
    assert!(
        r_sym.emitted_output.contains("L1") || r_sym.emitted_output.contains("1│"),
        "sym={}",
        r_sym.emitted_output
    );

    // 4. Missing intra-block pattern
    let r_intra = ws.splice_stream("=== src/sample.rs:alpha@missing_block ===\n    let z = 0;\n");
    assert_eq!(r_intra.exit_code, 2);
    assert!(r_intra.emitted_output.contains("src/sample.rs"), "intra={}", r_intra.emitted_output);
    assert!(r_intra.emitted_output.contains("L1-L4"), "intra={}", r_intra.emitted_output);
    assert!(r_intra.emitted_output.contains('│'), "intra={}", r_intra.emitted_output);

    // 5. Out-of-bounds line range
    let r_oob = ws.splice_stream("=== src/sample.rs:L50-L60 ===\nlet z = 1;\n");
    assert_eq!(r_oob.exit_code, 2);
    assert!(r_oob.emitted_output.contains("src/sample.rs"), "oob={}", r_oob.emitted_output);
    assert!(r_oob.emitted_output.contains("L50-L60"), "oob={}", r_oob.emitted_output);
    assert!(r_oob.emitted_output.contains('│'), "oob={}", r_oob.emitted_output);
}

#[test]
fn broken_aice_file_splice_is_blocked_by_syntax_firewall() {
    let ws = TempWs::new("aice_fw");
    let valid_aice = "module demo\npub fn add(a: i32, b: i32) -> i32:\n  ret a + b\n";
    ws.write("spec.aice", valid_aice);

    let broken_aice = "module demo\npub fn add(a: i32, b: i32 -> i32:\n  ret (\n";
    let mut op = base_op();
    op.path = Some(PathBuf::from("spec.aice"));
    op.overwrite = true;
    op.code = Some(broken_aice.into());
    let rep = ws.run_op(op);
    assert_eq!(rep.exit_code, 2, "broken .aice must fail: {}", rep.emitted_output);
    assert!(
        rep.emitted_output.contains("SyntaxFirewall"),
        "expected SyntaxFirewall on broken .aice: {}",
        rep.emitted_output
    );
    assert!(rep.emitted_output.contains("spec.aice:"), "out={}", rep.emitted_output);
    assert_eq!(ws.read("spec.aice"), valid_aice, "broken .aice must stay untouched");
}

#[test]
fn native_only_rejects_full_aice_ir_and_auto_expands_active_idioms() {
    let ws = TempWs::new("native_idioms");
    ws.write(
        ".aice-idioms.json",
        r#"{
  "idiomsEnabled": true,
  "idioms": {
    "$authGuard(req, role)": {
      "languages": ["php"],
      "tier": "pinned",
      "template": "if (!$this->auth->isGranted({role}, {req})) {\n    throw $this->createAccessDeniedException();\n}"
    },
    "$rustCheck(val)": {
      "languages": ["rust"],
      "tier": "pinned",
      "template": "if {val} == 0 {\n    return Err(\"zero\");\n}"
    }
  }
}"#,
    );
    let init_rs = "pub fn check(n: i32) -> Result<i32, &'static str> {\n    Ok(n)\n}\n";
    ws.write("src/check.rs", init_rs);

    // 1. Full AICE IR (module / ::= / ret) rejected with crisp native-only guidance
    for (tag, payload) in [
        ("module", "module rust\npub fn check(n: i32) -> Result<i32, &'static str>:\n  ret Ok(n)\n"),
        ("walrus_mut", "pub fn check(n: i32) -> Result<i32, &'static str> {\n    x ::= n;\n    Ok(x)\n}\n"),
        ("ret_stmt", "pub fn check(n: i32) -> Result<i32, &'static str> {\n    ret Ok(n)\n}\n"),
    ] {
        let mut op = base_op();
        op.path = Some(PathBuf::from("src/check.rs"));
        op.symbol = Some("check".into());
        op.code = Some(payload.into());
        let rep = ws.run_op(op);
        assert_eq!(rep.exit_code, 2, "{tag} must be rejected: {}", rep.emitted_output);
        assert!(
            rep.emitted_output.to_ascii_lowercase().contains("native"),
            "{tag} must emit native-only guidance: {}",
            rep.emitted_output
        );
        assert_eq!(ws.read("src/check.rs"), init_rs, "{tag} must not corrupt disk");
    }

    // 2. Active $idiom(...) macro auto-expands cleanly before SyntaxFirewall (symbol + hunk + PHP $var preservation)
    let mut idiom_rs = base_op();
    idiom_rs.path = Some(PathBuf::from("src/check.rs"));
    idiom_rs.symbol = Some("check".into());
    idiom_rs.code = Some(
        "pub fn check(n: i32) -> Result<i32, &'static str> {\n    $rustCheck(n)\n    Ok(n + 1)\n}\n"
            .into(),
    );
    let rep_rs = ws.run_op(idiom_rs);
    assert_eq!(rep_rs.exit_code, 0, "idiom expand failed: {}", rep_rs.emitted_output);
    let rs_disk = ws.read("src/check.rs");
    assert!(rs_disk.contains("if n == 0 {"), "rs={rs_disk}");
    assert!(rs_disk.contains("return Err(\"zero\");"), "rs={rs_disk}");
    assert!(!rs_disk.contains("$rustCheck"), "unexpanded macro leaked: {rs_disk}");

    // 3. PHP splice with $authGuard expands macro while keeping PHP $order / $this untouched
    ws.write(
        "src/OrderController.php",
        "<?php\nclass OrderController {\n    public function show($req, $order) {\n        return $order;\n    }\n}\n",
    );
    let php_hunk = concat!(
        "=== src/OrderController.php ===\n",
        "<<<\n",
        "        return $order;\n",
        "===\n",
        "        $authGuard($req, 'ORDER_VIEW')\n",
        "        return $order;\n",
        ">>>\n",
    );
    let rep_php = ws.splice_stream(php_hunk);
    assert_eq!(rep_php.exit_code, 0, "php idiom expand failed: {}", rep_php.emitted_output);
    let php_disk = ws.read("src/OrderController.php");
    assert!(php_disk.contains("isGranted('ORDER_VIEW', $req)"), "php={php_disk}");
    assert!(php_disk.contains("return $order;"), "php={php_disk}");
    assert!(!php_disk.contains("$authGuard"), "php={php_disk}");
}

#[test]
fn adversarial_per_file_atomicity_os_failure_and_native_false_positive_guards() {
    let ws = TempWs::new("adv_partial");
    let a_init = "pub fn a1() -> i32 { 1 }\npub fn a2() -> i32 { 2 }\n";
    let b_init = "pub fn b1() -> i32 { 10 }\n";
    ws.write("src/a.rs", a_init);
    ws.write("src/b.rs", b_init);

    // 1. File A has edit #1 valid + edit #2 missing symbol -> File A 100% untouched; File B commits!
    let multi_edit = concat!(
        "=== src/a.rs:a1 ===\n",
        "pub fn a1() -> i32 { 99 }\n",
        "=== src/a.rs:missing_sym ===\n",
        "pub fn missing_sym() -> i32 { 0 }\n",
        "=== src/b.rs:b1 ===\n",
        "pub fn b1() -> i32 { 20 }\n",
    );
    let rep = ws.splice_stream(multi_edit);
    assert_eq!(rep.exit_code, 1, "out={}", rep.emitted_output);
    assert_eq!(rep.written_files, vec!["src/b.rs".to_string()]);
    assert_eq!(rep.failed_files.len(), 1);
    assert_eq!(rep.failed_files[0].path, "src/a.rs");
    assert_eq!(ws.read("src/a.rs"), a_init, "partial in-file edits must not leak to disk");
    assert_eq!(ws.read("src/b.rs"), "pub fn b1() -> i32 { 20 }\n");

    // 2. Hostile native Rust edge cases MUST NOT false-positive as AICE IR:
    //    `ret + 1` tail expression and multi-line `r#"...module / ::= / ret..."#` raw string!
    let tricky_rs = concat!(
        "=== src/b.rs:b1 ===\n",
        "pub fn b1() -> i32 {\n",
        "    let ret = 20;\n",
        "    let _doc = r#\"\n",
        "module fake\n",
        "x ::= 1\n",
        "ret 42\n",
        "\"#;\n",
        "    ret + 1\n",
        "}\n",
    );
    let rep_tricky = ws.splice_stream(tricky_rs);
    assert_eq!(rep_tricky.exit_code, 0, "false positive on valid Rust: {}", rep_tricky.emitted_output);
    assert!(ws.read("src/b.rs").contains("ret + 1"));

    // 3. AICE IR `ret ...` smuggled inside a `<<< === >>>` hunk MUST emit native-only guidance
    let b_before = ws.read("src/b.rs");
    let hunk_ir = "=== src/b.rs ===\n<<<\n    ret + 1\n===\n    ret 99\n>>>\n";
    let rep_hir = ws.splice_stream(hunk_ir);
    assert_eq!(rep_hir.exit_code, 2, "out={}", rep_hir.emitted_output);
    assert!(rep_hir.emitted_output.contains("Native-only"), "out={}", rep_hir.emitted_output);
    assert_eq!(ws.read("src/b.rs"), b_before);

    // 4. Per-file OS commit failure (read-only parent dir on Unix non-root) rolls back ONLY failed file
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let uid = fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(1000);
        if uid != 0 {
            ws.write("ro_sub/locked.rs", "pub fn locked() -> i32 { 1 }\n");
            let ro_dir = ws.0.join("ro_sub");
            fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o500)).unwrap();
            let os_partial = concat!(
                "=== src/a.rs:a1 ===\n",
                "pub fn a1() -> i32 { 77 }\n",
                "=== ro_sub/locked.rs:locked ===\n",
                "pub fn locked() -> i32 { 88 }\n",
            );
            let rep_os = ws.splice_stream(os_partial);
            fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(rep_os.exit_code, 1, "expected partial exit 1 on OS failure: {}", rep_os.emitted_output);
            assert_eq!(rep_os.written_files, vec!["src/a.rs".to_string()]);
            assert_eq!(rep_os.failed_files.len(), 1);
            assert_eq!(rep_os.failed_files[0].path, "ro_sub/locked.rs");
            assert!(ws.read("src/a.rs").contains("77"));
            assert!(ws.read("ro_sub/locked.rs").contains("1"));
            let has_tmp = fs::read_dir(&ro_dir)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains(".aice.tmp."));
            assert!(!has_tmp, "failed commit must leave zero .aice.tmp orphans");
        }
    }
}

#[test]
fn adversarial_idiom_opt_out_line_range_expand_and_tx_partial_purity() {
    // 1. Respects idiomsEnabled: false opt-out in aice.config.json even when .aice-idioms.json exists
    let ws = TempWs::new("idiom_optout");
    ws.write("aice.config.json", "{\"enabled\": true, \"idiomsEnabled\": false}\n");
    ws.write(
        ".aice-idioms.json",
        r#"{"idioms": {"$rustCheck(val)": {"languages": ["rust"], "template": "if {val} == 0 {\n    return Err(\"zero\");\n}"}}}"#,
    );
    let init = "pub fn check(n: i32) -> Result<i32, &'static str> {\n    Ok(n)\n}\n";
    ws.write("src/check.rs", init);

    let mut op = base_op();
    op.path = Some(PathBuf::from("src/check.rs"));
    op.symbol = Some("check".into());
    op.code = Some("pub fn check(n: i32) -> Result<i32, &'static str> {\n    $rustCheck(n)\n    Ok(n)\n}\n".into());
    let rep_off = ws.run_op(op.clone());
    assert_eq!(rep_off.exit_code, 2, "disabled idioms must NOT expand: {}", rep_off.emitted_output);
    assert_eq!(ws.read("src/check.rs"), init);

    // 2. Enabling idioms allows line-range splice expansion cleanly before SyntaxFirewall
    ws.write("aice.config.json", "{\"enabled\": true, \"idiomsEnabled\": true}\n");
    let mut lr_op = base_op();
    lr_op.path = Some(PathBuf::from("src/check.rs"));
    lr_op.symbol = Some("L2-L2".into());
    lr_op.code = Some("    $rustCheck(n)\n    Ok(n + 5)".into());
    let rep_lr = ws.run_op(lr_op);
    assert_eq!(rep_lr.exit_code, 0, "line-range idiom expand failed: {}", rep_lr.emitted_output);
    let after = ws.read("src/check.rs");
    assert!(after.contains("if n == 0 {") && after.contains("Ok(n + 5)"), "after={after}");

    // 3. Static purity guard: tx_partial.rs & tx_report.rs MUST remain 100% pure in-memory (zero disk writes/stdout)
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    for rel in ["src/tx_partial.rs", "src/tx_report.rs"] {
        let src = fs::read_to_string(crate_dir.join(rel)).expect("read pure module");
        for forbidden in [
            "std::fs", "fs::write", "OpenOptions", "File::create", "File::options",
            "fs::rename", "fs::remove_file", "fs::create_dir", "println!", "print!", "io::stdout",
        ] {
            assert!(!src.contains(forbidden), "Forbidden primitive '{forbidden}' in pure {rel}");
        }
    }
}

#[test]
fn redteam_markup_prose_no_false_positive_and_diff_partial_banner_tokens() {
    let ws = TempWs::new("rt_markup_diff");

    // 1. Valid HTML containing `module billing`, `class schedule:`, `type status:`, `model overview:`, `expr ::= term`
    let html = "<div>\n  module billing\n  class schedule:\n  type status:\n  model overview:\n  <pre>expr ::= term</pre>\n</div>\n";
    let mut op_html = base_op();
    op_html.create = true;
    op_html.path = Some(PathBuf::from("templates/page.html"));
    op_html.code = Some(html.into());
    let rep_html = ws.run_op(op_html);
    assert_eq!(rep_html.exit_code, 0, "valid HTML falsely rejected: {}", rep_html.emitted_output);
    assert_eq!(ws.read("templates/page.html"), html);

    // 2. Valid Twig containing `module overview`
    let twig = "<p>\n  module overview\n</p>\n";
    let mut op_twig = base_op();
    op_twig.create = true;
    op_twig.path = Some(PathBuf::from("templates/show.html.twig"));
    op_twig.code = Some(twig.into());
    let rep_twig = ws.run_op(op_twig);
    assert_eq!(rep_twig.exit_code, 0, "valid Twig falsely rejected: {}", rep_twig.emitted_output);
    assert_eq!(ws.read("templates/show.html.twig"), twig);

    // 3. Real AICE IR on HTML (`module html`) is still rejected as Native-only
    let mut op_ir_html = base_op();
    op_ir_html.overwrite = true;
    op_ir_html.path = Some(PathBuf::from("templates/page.html"));
    op_ir_html.code = Some("module html\ncomponent Card:\n  data \"x\"\n".into());
    let rep_ir = ws.run_op(op_ir_html);
    assert_eq!(rep_ir.exit_code, 2, "real HTML AICE IR must fail: {}", rep_ir.emitted_output);
    assert!(rep_ir.emitted_output.contains("Native-only"), "out={}", rep_ir.emitted_output);
    assert_eq!(ws.read("templates/page.html"), html);

    // 4. `--diff` partial commit sets `banner_needs_tokens = true` so Wave 3 never leaks placeholder
    ws.write("src/ok.rs", "pub fn ok() -> i32 { 1 }\n");
    ws.write("src/bad.rs", "pub fn bad() -> i32 { 2 }\n");
    let mut op_diff = base_op();
    op_diff.diff = true;
    op_diff.code = Some(concat!(
        "=== src/ok.rs:ok ===\n",
        "pub fn ok() -> i32 { 11 }\n",
        "=== src/bad.rs:bad ===\n",
        "pub fn bad( -> {\n",
    ).into());
    let rep_diff = ws.run_op(op_diff);
    assert_eq!(rep_diff.exit_code, 1, "out={}", rep_diff.emitted_output);
    assert!(rep_diff.banner_needs_tokens, "diff partial commit must set banner_needs_tokens = true");
    assert!(rep_diff.emitted_output.contains("PARTIAL 1/2 written"), "out={}", rep_diff.emitted_output);
    assert!(rep_diff.emitted_output.contains(aice_batch_write::TOKENS_SAVED_PLACEHOLDER));
    assert!(rep_diff.emitted_output.contains("+pub fn ok() -> i32 { 11 }"));
}
