use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use aice_batch_write::execute_batch_write;
use aice_batch_write::hunk::{extract_hunk_blocks, strip_numbered_gutter_prefixes};
use aice_batch_write::hunk_match::{EnclosingContext, apply_hunk_blocks};
use aice_batch_write::json_manifest::{parse_batch_json_in_dir, parse_edits_json_in_dir};
use aice_batch_write::stream_parse::parse_heredoc_stream_in_dir;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};
use aice_lang_registry::LanguageId;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_m3b_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir ws");
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").expect("write config");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(p, content).expect("write fixture");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).expect("read fixture")
    }

    fn exists(&self, rel: &str) -> bool {
        self.0.join(rel).exists()
    }

    fn run_op(&self, op: WriteOp) -> aice_batch_write::BatchWriteReport {
        run_op_in(&self.0, op)
    }

    fn splice_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        splice_stream_in(&self.0, stream)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

fn run_op_in(root: &Path, op: WriteOp) -> aice_batch_write::BatchWriteReport {
    let gov = authorize(PipelineRequest::new(op.clone(), root.to_path_buf(), OutputSurface::Cli))
        .expect("authorize");
    execute_batch_write(gov.state(), &op).expect("execute_batch_write")
}

fn splice_stream_in(root: &Path, stream: &str) -> aice_batch_write::BatchWriteReport {
    let mut op = empty_op();
    op.code = Some(stream.to_string());
    run_op_in(root, op)
}

fn assert_no_lockfiles_or_tmp_in(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read_dir").flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            !name.ends_with(".lock") && !name.starts_with(".aice.tmp"),
            "unexpected workspace lock/temp artifact: {}",
            p.display()
        );
        if p.is_dir() {
            assert_no_lockfiles_or_tmp_in(&p);
        }
    }
}

#[test]
fn d1_concurrent_threads_no_lost_updates_no_deadlock_and_mkdir_race_safe() {
    let ws = TempWs::new("concurrent");
    let mut src = String::new();
    for i in 0..8 {
        src.push_str(&format!("pub fn f{i}() -> i32 {{\n    {i}\n}}\n"));
    }
    ws.write("src/shared.rs", &src);

    let root = Arc::new(ws.0.clone());
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for i in 0..8 {
        let r = Arc::clone(&root);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            let stream = format!(
                "=== src/shared.rs:f{i} ===\npub fn f{i}() -> i32 {{\n    {}\n}}\n",
                100 + i
            );
            splice_stream_in(&r, &stream)
        }));
    }
    for (i, h) in handles.into_iter().enumerate() {
        let rep = h.join().expect("thread join");
        assert_eq!(rep.exit_code, 0, "thread {i} failed: {}", rep.emitted_output);
    }
    let after = ws.read("src/shared.rs");
    for i in 0..8 {
        let expected = format!("    {}\n", 100 + i);
        assert!(after.contains(&expected), "lost update for f{i} in:\n{after}");
    }
    assert_no_lockfiles_or_tmp_in(&ws.0);

    // Cross-order multi-file concurrent batches must never deadlock
    ws.write("src/a.rs", "pub fn a() -> i32 { 1 }\n");
    ws.write("src/b.rs", "pub fn b() -> i32 { 2 }\n");
    let barrier2 = Arc::new(Barrier::new(2));
    let r1 = Arc::clone(&root);
    let b1 = Arc::clone(&barrier2);
    let t1 = thread::spawn(move || {
        b1.wait();
        for k in 0..4 {
            let s = format!(
                "=== src/a.rs:a ===\npub fn a() -> i32 {{ {} }}\n=== src/b.rs:b ===\npub fn b() -> i32 {{ {} }}\n",
                k + 10,
                k + 20
            );
            let rep = splice_stream_in(&r1, &s);
            assert_eq!(rep.exit_code, 0, "t1 iter {k} failed: {}", rep.emitted_output);
        }
    });
    let r2 = Arc::clone(&root);
    let b2 = Arc::clone(&barrier2);
    let t2 = thread::spawn(move || {
        b2.wait();
        for k in 0..4 {
            let s = format!(
                "=== src/b.rs:b ===\npub fn b() -> i32 {{ {} }}\n=== src/a.rs:a ===\npub fn a() -> i32 {{ {} }}\n",
                k + 30,
                k + 40
            );
            let rep = splice_stream_in(&r2, &s);
            assert_eq!(rep.exit_code, 0, "t2 iter {k} failed: {}", rep.emitted_output);
        }
    });
    t1.join().expect("t1");
    t2.join().expect("t2");

    // Concurrent ensure_parent_dirs creation race in the same new nested directory
    let barrier3 = Arc::new(Barrier::new(8));
    let mut dir_handles = Vec::new();
    for i in 0..8 {
        let r = Arc::clone(&root);
        let b = Arc::clone(&barrier3);
        dir_handles.push(thread::spawn(move || {
            b.wait();
            let stream = format!("=== deep/nested/dir/mod_{i}.rs ===\npub const V_{i}: i32 = {i};\n");
            splice_stream_in(&r, &stream)
        }));
    }
    for (i, h) in dir_handles.into_iter().enumerate() {
        let rep = h.join().expect("mkdir thread");
        assert_eq!(rep.exit_code, 0, "mkdir race thread {i} failed: {}", rep.emitted_output);
        assert!(ws.exists(&format!("deep/nested/dir/mod_{i}.rs")));
    }

    // Lock is released on error (SyntaxFirewall failure) so subsequent edit succeeds
    let bad = ws.splice_stream("=== src/a.rs:a ===\npub fn a() -> i32 { let broken = ;\n");
    assert_eq!(bad.exit_code, 2);
    let ok = ws.splice_stream("=== src/a.rs:a ===\npub fn a() -> i32 { 777 }\n");
    assert_eq!(ok.exit_code, 0, "lock leaked after error: {}", ok.emitted_output);
    assert_no_lockfiles_or_tmp_in(&ws.0);
}

#[test]
fn d2_tier2_inline_hunk_rejects_mid_identifier_and_enforces_firewall() {
    let ws = TempWs::new("tier2");
    ws.write("src/vars.rs", "pub fn calc() -> i32 {\n    let counter = 10;\n    counter\n}\n");

    // Hostile 1: mid-identifier match (`count` inside `counter`) MUST be rejected!
    let mid = ws.splice_stream("=== src/vars.rs ===\n<<<\ncount\n===\ntotal\n>>>\n");
    assert_eq!(mid.exit_code, 2, "Tier 2 must reject mid-identifier match");
    assert!(ws.read("src/vars.rs").contains("let counter = 10;"));

    // Hostile 2: `return 1` must NOT match mid-token inside `return 10;`
    ws.write("src/ret.ts", "export function f(): number {\n  return 10;\n}\n");
    let mid_num = ws.splice_stream("=== src/ret.ts ===\n<<<\nreturn 1\n===\nreturn 2\n>>>\n");
    assert_eq!(mid_num.exit_code, 2, "Tier 2 must not corrupt `return 10` via `return 1`");
    assert!(ws.read("src/ret.ts").contains("return 10;"));

    // Valid delimited match skips mid-identifier `counter` and matches standalone `count`
    ws.write("src/delim.rs", "pub fn calc() -> i32 {\n    let counter = 10;\n    let count = 1;\n    counter + count\n}\n");
    let ok_delim = ws.splice_stream("=== src/delim.rs ===\n<<<\n    let count = 1;\n===\n    let count = 2;\n>>>\n");
    assert_eq!(ok_delim.exit_code, 0, "err={}", ok_delim.emitted_output);
    assert!(ws.read("src/delim.rs").contains("let counter = 10;"));

    // Hostile 3: Tier 2 inline replacement producing broken syntax MUST fail SyntaxFirewall inside apply_hunk_blocks!
    let src = "export const msg = \"hello\";\n";
    let hunks = extract_hunk_blocks("<<<\n\"hello\"\n===\n\"unclosed\n>>>").unwrap();
    let ctx = EnclosingContext::full_file(Some(src));
    let res = apply_hunk_blocks(src, &hunks, Path::new("m.ts"), LanguageId::TypeScript, "\n", 1, &ctx);
    assert!(res.is_err(), "Tier 2 must enforce passes_firewall directly, got: {res:?}");
}

#[test]
fn d3_numeric_key_maps_not_stripped_as_colon_gutters() {
    let yaml_map = "routes:\n  200: OK\n  404: Not Found\n";
    assert_eq!(strip_numbered_gutter_prefixes(yaml_map), yaml_map);

    let top_yaml = "200: OK\n404: Not Found\n";
    assert_eq!(strip_numbered_gutter_prefixes(top_yaml), top_yaml);

    let seq_yaml = "1: \"val\"\n2: \"other\"\n";
    assert_eq!(strip_numbered_gutter_prefixes(seq_yaml), seq_yaml);

    let ts_map = "  1: handlerA,\n  2: handlerB,\n";
    assert_eq!(strip_numbered_gutter_prefixes(ts_map), ts_map);

    let seq_plain_yaml = "1: alpha\n2: beta\n";
    assert_eq!(strip_numbered_gutter_prefixes(seq_plain_yaml), seq_plain_yaml);

    // End-to-end splice on YAML & TS numeric-key maps
    let ws = TempWs::new("num_maps");
    ws.write("routes.yaml", "routes:\n  200: OK\n  404: Not Found\n");
    let r_yaml = ws.splice_stream(concat!(
        "=== routes.yaml ===\n",
        "<<<\n",
        "  200: OK\n",
        "  404: Not Found\n",
        "===\n",
        "  200: Created\n",
        "  404: Missing\n",
        ">>>\n",
    ));
    assert_eq!(r_yaml.exit_code, 0, "yaml numeric map splice failed: {}", r_yaml.emitted_output);
    let after_yaml = ws.read("routes.yaml");
    assert!(after_yaml.contains("  200: Created\n  404: Missing\n"), "after_yaml={after_yaml}");

    ws.write("codes.ts", "export const CODES = {\n  1: \"one\",\n  200: { ok: true },\n  404: handlerMissing,\n};\n");
    let r_ts = ws.splice_stream(concat!(
        "=== codes.ts ===\n",
        "<<<\n",
        "  1: \"one\",\n",
        "  200: { ok: true },\n",
        "  404: handlerMissing,\n",
        "===\n",
        "  1: \"uno\",\n",
        "  200: { ok: true, cached: false },\n",
        "  404: handlerNotFound,\n",
        ">>>\n",
    ));
    assert_eq!(r_ts.exit_code, 0, "ts numeric map splice failed: {}", r_ts.emitted_output);
    let after_ts = ws.read("codes.ts");
    assert!(after_ts.contains("  404: handlerNotFound,\n"), "after_ts={after_ts}");

    // Valid pipe & col-0 code colon gutters still work
    assert_eq!(strip_numbered_gutter_prefixes("10│   let x = 1;\n11│   return x;"), "  let x = 1;\n  return x;");
    assert_eq!(strip_numbered_gutter_prefixes("L5: const a = 1;\n6: const b = 2;"), "const a = 1;\nconst b = 2;");
    assert_eq!(strip_numbered_gutter_prefixes("6: return 1;"), "return 1;");
}

#[test]
fn d4_eof_and_overwrite_repeated_fences_handled_with_firewall_intact() {
    let ws = TempWs::new("ho09_ho19_fences");
    ws.write("src/app.ts", "export const base = 1;\n");

    // HO09 CLI r1: :eof with stray leading <<<\n>>> and <<<\n===\n>>> and trailing ===/>>>
    let r1 = ws.splice_stream("=== src/app.ts:eof ===\n<<<\n>>>\nexport const added1 = 10;\n");
    assert_eq!(r1.exit_code, 0, "eof <<< >>> failed: {}", r1.emitted_output);
    assert!(ws.read("src/app.ts").contains("export const added1 = 10;"));
    assert!(!ws.read("src/app.ts").contains("<<<") && !ws.read("src/app.ts").contains(">>>"));

    let r2 = ws.splice_stream("=== src/app.ts:eof ===\n<<<\n===\n>>>\nexport const added2 = 20;\n>>>\n");
    assert_eq!(r2.exit_code, 0, "eof <<< === >>> failed: {}", r2.emitted_output);
    assert!(ws.read("src/app.ts").contains("export const added2 = 20;"));

    let r3 = ws.splice_stream("=== src/app.ts:eof ===\n<<<\n>>>\n<<<\nexport const added3 = 30;\n===\n");
    assert_eq!(r3.exit_code, 0, "eof <<< >>> <<< failed: {}", r3.emitted_output);
    assert!(ws.read("src/app.ts").contains("export const added3 = 30;"));
    assert!(!ws.read("src/app.ts").contains("<<<") && !ws.read("src/app.ts").contains("==="));

    // Hostile: broken syntax after <<<\n>>> on :eof MUST fail SyntaxFirewall!
    let snap = ws.read("src/app.ts");
    let bad_eof = ws.splice_stream("=== src/app.ts:eof ===\n<<<\n>>>\nexport const bad = (\n");
    assert_eq!(bad_eof.exit_code, 2);
    assert!(bad_eof.emitted_output.contains("SyntaxFirewall"), "out={}", bad_eof.emitted_output);
    assert_eq!(ws.read("src/app.ts"), snap);

    // HO19 CLI r2: repeated <<<\n>>>\n<<< fence wrappers on :overwrite
    let ow1 = ws.splice_stream("=== src/ow1.ts:overwrite ===\n<<<\n>>>\n<<<\nexport const ow1 = 1;\n>>>\n");
    assert_eq!(ow1.exit_code, 0, "ow1 failed: {}", ow1.emitted_output);
    assert_eq!(ws.read("src/ow1.ts"), "export const ow1 = 1;\n");

    let ow2 = ws.splice_stream("=== src/ow2.ts:overwrite ===\n<<<\n>>>\n<<<\nexport const ow2 = 2;\n");
    assert_eq!(ow2.exit_code, 0, "ow2 failed: {}", ow2.emitted_output);
    assert_eq!(ws.read("src/ow2.ts"), "export const ow2 = 2;\n");

    let ow3 = ws.splice_stream("=== src/ow3.ts:overwrite ===\n<<<\nexport const ow3 = 3;\n>>>\n");
    assert_eq!(ow3.exit_code, 0, "ow3 failed: {}", ow3.emitted_output);
    assert_eq!(ws.read("src/ow3.ts"), "export const ow3 = 3;\n");

    // Hostile: broken syntax after repeated fences MUST still fail SyntaxFirewall!
    let bad_ow = ws.splice_stream("=== src/bad_ow.ts:overwrite ===\n<<<\n>>>\n<<<\nexport const bad = (\n>>>\n");
    assert_eq!(bad_ow.exit_code, 2);
    assert!(bad_ow.emitted_output.contains("SyntaxFirewall"), "out={}", bad_ow.emitted_output);
    assert!(!ws.exists("src/bad_ow.ts"));

    // Hostile: fence-only <<<\n>>>\n<<< MUST NOT wipe existing file
    let snap_ow1 = ws.read("src/ow1.ts");
    let fence_only = ws.splice_stream("=== src/ow1.ts:overwrite ===\n<<<\n>>>\n<<<\n");
    assert_eq!(fence_only.exit_code, 2);
    assert_eq!(ws.read("src/ow1.ts"), snap_ow1);
}

#[test]
fn d5_blank_edge_trim_symmetry_and_adapt_repl_indent_no_double_indent() {
    let ws = TempWs::new("d5_blank_indent");
    ws.write(
        "src/indent.rs",
        concat!(
            "pub fn f() -> i32 {\n",
            "    if true {\n",
            "        let a = 1;\n",
            "        let b = 2;\n",
            "        return a + b;\n",
            "    }\n",
            "    0\n",
            "}\n",
        ),
    );

    // 1. Symmetric blank padding on BOTH search and replace must NOT inject extra blank lines
    let sym = ws.splice_stream(concat!(
        "=== src/indent.rs ===\n",
        "<<<\n\n",
        "        let a = 1;\n",
        "        let b = 2;\n\n",
        "===\n\n",
        "        let a = 10;\n",
        "        let b = 20;\n\n",
        ">>>\n",
    ));
    assert_eq!(sym.exit_code, 0, "sym blank failed: {}", sym.emitted_output);
    let after1 = ws.read("src/indent.rs");
    assert!(
        after1.contains("    if true {\n        let a = 10;\n        let b = 20;\n        return a + b;\n"),
        "extra blank lines injected:\n{after1}"
    );

    // 2. Intentional blank line addition ONLY in replace preserves both leading and trailing blanks
    let add_blank = ws.splice_stream(concat!(
        "=== src/indent.rs ===\n",
        "<<<\n",
        "        let a = 10;\n",
        "        let b = 20;\n",
        "===\n\n",
        "        let a = 11;\n",
        "        let b = 21;\n\n",
        ">>>\n",
    ));
    assert_eq!(add_blank.exit_code, 0, "add blank failed: {}", add_blank.emitted_output);
    let after2 = ws.read("src/indent.rs");
    assert!(
        after2.contains("    if true {\n\n        let a = 11;\n        let b = 21;\n\n        return a + b;\n"),
        "intentional blank lines dropped asymmetrically:\n{after2}"
    );

    // 3. adapt_repl_indent: search at 4 spaces, scope at 8 spaces, repl ALREADY at 8 spaces -> NO double-indent!
    ws.write(
        "src/no_double.py",
        concat!(
            "def outer():\n",
            "    if True:\n",
            "        x = 1\n",
            "        y = 2\n",
            "        return x + y\n",
        ),
    );
    let r_already = ws.splice_stream(concat!(
        "=== src/no_double.py ===\n",
        "<<<\n",
        "    x = 1\n",
        "    y = 2\n",
        "===\n",
        "        if True:\n",
        "            x = 10\n",
        "        y = 20\n",
        ">>>\n",
    ));
    assert_eq!(r_already.exit_code, 0, "err={}", r_already.emitted_output);
    let py_after = ws.read("src/no_double.py");
    assert!(
        py_after.contains("        if True:\n            x = 10\n        y = 20\n"),
        "double-indented:\n{py_after}"
    );

    // 4. adapt_repl_indent: search at 4 spaces, scope at 8 spaces, repl at 4 spaces -> shifted by +4 to 8/12!
    let r_rel = ws.splice_stream(concat!(
        "=== src/no_double.py ===\n",
        "<<<\n",
        "    y = 20\n",
        "    return x + y\n",
        "===\n",
        "    if x > 0:\n",
        "        return x + y\n",
        "    return 0\n",
        ">>>\n",
    ));
    assert_eq!(r_rel.exit_code, 0, "err={}", r_rel.emitted_output);
    let py_after2 = ws.read("src/no_double.py");
    assert!(
        py_after2.contains("        if x > 0:\n            return x + y\n        return 0\n"),
        "relative delta failed:\n{py_after2}"
    );
}

#[test]
fn d6_small_file_no_silent_wipe_and_delete_advertising() {
    let ws = TempWs::new("d6_small_wipe");
    let small_orig = "pub fn keep_me() -> i32 {\n    42\n}\n";
    ws.write("src/small.rs", small_orig);

    // 1. Bare heredoc without :overwrite on existing <=25L file MUST NOT silently wipe it
    let bare = ws.splice_stream("=== src/small.rs ===\npub fn overwritten() -> i32 { 0 }\n");
    assert_eq!(bare.exit_code, 2, "bare heredoc must not silently wipe <=25L file");
    assert_eq!(ws.read("src/small.rs"), small_orig);
    assert!(
        bare.emitted_output.contains(":overwrite") && bare.emitted_output.contains("--delete"),
        "expected :overwrite and --delete hints, got: {}",
        bare.emitted_output
    );

    // 2. CLI single-file write without --overwrite / --force on <=25L file MUST NOT silently wipe it
    let mut cli_op = empty_op();
    cli_op.path = Some("src/small.rs".into());
    cli_op.code = Some("pub fn overwritten() -> i32 { 0 }\n".into());
    let cli_rep = ws.run_op(cli_op);
    assert_eq!(cli_rep.exit_code, 2, "CLI splice without --overwrite must not wipe <=25L file");
    assert_eq!(ws.read("src/small.rs"), small_orig);

    // 3. Empty or whitespace-only body without :overwrite --force MUST fail and advertise --delete / :delete
    let empty_heredoc = ws.splice_stream("=== src/small.rs ===\n");
    assert_eq!(empty_heredoc.exit_code, 2);
    assert_eq!(ws.read("src/small.rs"), small_orig);
    assert!(
        empty_heredoc.emitted_output.contains("--delete") && empty_heredoc.emitted_output.contains(":delete"),
        "expected --delete / :delete hints on empty wipe, got: {}",
        empty_heredoc.emitted_output
    );

    let ws_ow = ws.splice_stream("=== src/small.rs:overwrite ===\n   \n\n");
    assert_eq!(ws_ow.exit_code, 2, "whitespace-only :overwrite without --force must fail");
    assert_eq!(ws.read("src/small.rs"), small_orig);

    // 4. Symbolless --delete advertises --delete / :delete usage cleanly
    let sym_del = ws.splice_stream("=== src/small.rs --delete ===\n");
    assert_eq!(sym_del.exit_code, 2);
    assert!(
        sym_del.emitted_output.contains("--delete") && sym_del.emitted_output.contains(":delete"),
        "expected --delete/:delete usage hint, got: {}",
        sym_del.emitted_output
    );

    // 5. Explicit :overwrite on <=25L non-empty file STILL succeeds
    let ok_ow = ws.splice_stream("=== src/small.rs:overwrite ===\npub fn replaced() -> i32 { 99 }\n");
    assert_eq!(ok_ow.exit_code, 0, "explicit :overwrite failed: {}", ok_ow.emitted_output);
    assert_eq!(ws.read("src/small.rs"), "pub fn replaced() -> i32 { 99 }\n");
}

#[test]
fn shard3_f1_duplicate_targets_never_self_deadlock() {
    let ws = TempWs::new("s3_dup_lock");
    ws.write(
        "src/multi.rs",
        "pub fn f1() -> i32 { 1 }\npub fn f2() -> i32 { 2 }\n",
    );
    let stream = concat!(
        "=== src/multi.rs:f1 ===\n",
        "pub fn f1() -> i32 { 10 }\n",
        "=== src/multi.rs:f2 ===\n",
        "pub fn f2() -> i32 { 20 }\n",
        "=== src/new_multi.rs ===\n",
        "pub fn n1() -> i32 { 1 }\n",
        "=== src/new_multi.rs:eof ===\n",
        "pub fn n2() -> i32 { 2 }\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "multi-item same-file lock failed: {}", rep.emitted_output);
    assert!(ws.read("src/multi.rs").contains("10") && ws.read("src/multi.rs").contains("20"));
    assert!(ws.read("src/new_multi.rs").contains("n1") && ws.read("src/new_multi.rs").contains("n2"));
}

#[test]
fn shard3_f2_colon_and_hash_filenames_resolve_in_dir_and_splice() {
    let ws = TempWs::new("s3_colon_hash_name");
    ws.write("v1:config.rs", "pub fn cfg() -> i32 {\n    1\n}\n");
    ws.write("v1#draft.rs", "pub fn draft() -> i32 {\n    10\n}\n");

    let op = empty_op();
    let h1 = parse_heredoc_stream_in_dir("=== v1:config.rs ===\n<<<\n    1\n===\n    2\n>>>\n", &op, &ws.0)
        .expect("bare v1:config.rs heredoc");
    assert_eq!(h1[0].file_path, Path::new("v1:config.rs"));
    assert_eq!(h1[0].symbol.as_deref(), Some(":hunk"));

    let h2 = parse_heredoc_stream_in_dir("=== v1:config.rs:cfg ===\npub fn cfg() -> i32 { 3 }\n", &op, &ws.0)
        .expect("v1:config.rs:cfg heredoc");
    assert_eq!(h2[0].file_path, Path::new("v1:config.rs"));
    assert_eq!(h2[0].symbol.as_deref(), Some("cfg"));

    let h3 = parse_heredoc_stream_in_dir("=== v1#draft.rs:L1-L3 ===\npub fn draft() -> i32 { 20 }\n", &op, &ws.0)
        .expect("v1#draft.rs:L1-L3 heredoc");
    assert_eq!(h3[0].file_path, Path::new("v1#draft.rs"));
    assert_eq!(h3[0].symbol.as_deref(), Some("L1-L3"));

    let e1 = parse_edits_json_in_dir(
        r#"[{"filePath":"v1:config.rs:cfg","code":"pub fn cfg() -> i32 { 4 }"}]"#,
        &op,
        &ws.0,
    )
    .expect("edits json v1:config.rs:cfg");
    assert_eq!(e1[0].file_path, Path::new("v1:config.rs"));
    assert_eq!(e1[0].symbol.as_deref(), Some("cfg"));

    let b1 = parse_batch_json_in_dir(
        r#"[{"filePath":"v1#draft.rs","symbol":"draft","code":"pub fn draft() -> i32 { 30 }"}]"#,
        &op,
        &ws.0,
    )
    .expect("batch json v1#draft.rs");
    assert_eq!(b1[0].file_path, Path::new("v1#draft.rs"));
    assert_eq!(b1[0].symbol.as_deref(), Some("draft"));

    // End-to-end execute_batch_write via path + symbol on colon & hash filenames
    let mut op_c = empty_op();
    op_c.path = Some(PathBuf::from("v1:config.rs"));
    op_c.symbol = Some("cfg".into());
    op_c.code = Some("pub fn cfg() -> i32 { 42 }\n".into());
    let rep_c = ws.run_op(op_c);
    assert_eq!(rep_c.exit_code, 0, "colon filename splice failed: {}", rep_c.emitted_output);
    assert!(ws.read("v1:config.rs").contains("42"));

    let mut op_h = empty_op();
    op_h.path = Some(PathBuf::from("v1#draft.rs"));
    op_h.symbol = Some("draft".into());
    op_h.code = Some("pub fn draft() -> i32 { 99 }\n".into());
    let rep_h = ws.run_op(op_h);
    assert_eq!(rep_h.exit_code, 0, "hash filename splice failed: {}", rep_h.emitted_output);
    assert!(ws.read("v1#draft.rs").contains("99"));

    // End-to-end heredoc through authorize() + execute_batch_write() (single and parallel/batch)
    let rep_hd_single = ws.splice_stream("=== v1:config.rs ===\n<<<\n    42\n===\n    101\n>>>\n");
    assert_eq!(rep_hd_single.exit_code, 0, "heredoc v1:config.rs failed: {}", rep_hd_single.emitted_output);
    assert!(ws.read("v1:config.rs").contains("101"));

    let rep_hd_batch = ws.splice_stream(concat!(
        "=== v1:config.rs:cfg ===\npub fn cfg() -> i32 {\n    202\n}\n",
        "=== v1#draft.rs:draft ===\npub fn draft() -> i32 {\n    303\n}\n",
    ));
    assert_eq!(rep_hd_batch.exit_code, 0, "parallel heredoc v1:config.rs + v1#draft.rs failed: {}", rep_hd_batch.emitted_output);
    assert!(ws.read("v1:config.rs").contains("202"));
    assert!(ws.read("v1#draft.rs").contains("303"));

    // Parallel threads splicing colon-named file through authorize() + execute_batch_write()
    ws.write("v1:config.rs", "pub fn cfg() -> i32 { 1 }\npub fn aux() -> i32 { 2 }\n");
    let root = Arc::new(ws.0.clone());
    let b = Arc::new(Barrier::new(2));
    let (r1, b1) = (Arc::clone(&root), Arc::clone(&b));
    let t1 = thread::spawn(move || {
        b1.wait();
        splice_stream_in(&r1, "=== v1:config.rs:cfg ===\npub fn cfg() -> i32 { 501 }\n")
    });
    let (r2, b2) = (Arc::clone(&root), Arc::clone(&b));
    let t2 = thread::spawn(move || {
        b2.wait();
        splice_stream_in(&r2, "=== v1:config.rs:aux ===\npub fn aux() -> i32 { 502 }\n")
    });
    assert_eq!(t1.join().unwrap().exit_code, 0);
    assert_eq!(t2.join().unwrap().exit_code, 0);
    let final_colon = ws.read("v1:config.rs");
    assert!(final_colon.contains("501") && final_colon.contains("502"), "final_colon={final_colon}");
}

#[test]
fn ho24_hunk_followed_by_eof_preserves_legitimate_markdown_and_doctest_fences() {
    let ws = TempWs::new("ho24_hunk_eof");
    ws.write(
        "internal/triage/detector_test.go",
        concat!(
            "package triage\n\n",
            "import (\n",
            "\t\"testing\"\n",
            ")\n\n",
            "func TestDetectorBasic(t *testing.T) {\n",
            "\tif 1 != 1 { t.Fatal(\"bad\") }\n",
            "}\n",
        ),
    );
    ws.write("README.md", "# Title\n\nOld intro.\n");
    ws.write("docs/repl.txt", "Session 1\n");

    // 1. Clean hunk + `:eof` append on Go succeeds cleanly
    let stream_go = concat!(
        "=== internal/triage/detector_test.go ===\n",
        "<<<\n",
        "import (\n",
        "\t\"testing\"\n",
        "===\n",
        "import (\n",
        "\t\"sync\"\n",
        "\t\"testing\"\n",
        ">>>\n",
        ":eof\n",
        "func TestDetectorConcurrentRecordRace(t *testing.T) {\n",
        "\tvar wg sync.WaitGroup\n",
        "\twg.Wait()\n",
        "}\n",
    );
    let rep = ws.splice_stream(stream_go);
    assert_eq!(rep.exit_code, 0, "HO24 hunk + :eof failed: {}", rep.emitted_output);
    let after = ws.read("internal/triage/detector_test.go");
    assert!(after.contains("\t\"sync\"\n\t\"testing\""), "import not updated:\n{after}");
    assert!(
        after.contains("func TestDetectorConcurrentRecordRace(t *testing.T)"),
        "EOF test not appended:\n{after}"
    );
    assert!(!after.contains(":eof"), "directive leaked into file:\n{after}");

    // 2. Hunk + `:eof` on Markdown MUST preserve legitimate `===` heading underline verbatim
    let rep_md = ws.splice_stream(concat!(
        "=== README.md ===\n",
        "<<<\n",
        "Old intro.\n",
        "===\n",
        "New intro.\n",
        ">>>\n",
        ":eof\n",
        "Appendix\n",
        "===\n",
    ));
    assert_eq!(rep_md.exit_code, 0, "Markdown hunk + :eof failed: {}", rep_md.emitted_output);
    let md_after = ws.read("README.md");
    assert!(
        md_after.contains("New intro.") && md_after.contains("Appendix\n==="),
        "Markdown === underline was stripped:\n{md_after}"
    );

    // 3. Hunk + `:eof` with leading/trailing `>>>` doctest prompt lines MUST preserve `>>>` verbatim
    let rep_txt = ws.splice_stream(concat!(
        "=== docs/repl.txt ===\n",
        "<<<\n",
        "Session 1\n",
        "===\n",
        "Session 2\n",
        ">>>\n",
        ":eof\n",
        ">>>\n",
        "print(42)\n",
        ">>>\n",
    ));
    assert_eq!(rep_txt.exit_code, 0, "PlainText hunk + :eof with >>> failed: {}", rep_txt.emitted_output);
    let txt_after = ws.read("docs/repl.txt");
    assert!(
        txt_after.contains(">>>\nprint(42)\n>>>"),
        "Leading/trailing >>> doctest markers were stripped:\n{txt_after}"
    );

    // 4. Negative gate: stray `<<<\n===` after `:eof` in Go MUST NOT be silently stripped (SyntaxFirewall rejects)
    let snap = ws.read("internal/triage/detector_test.go");
    let bad_fences = ws.splice_stream(concat!(
        "=== internal/triage/detector_test.go ===\n",
        "<<<\n",
        "func TestDetectorBasic(t *testing.T) {\n",
        "===\n",
        "func TestDetectorBasic(t *testing.T) {\n",
        ">>>\n",
        ":eof\n",
        "<<<\n",
        "===\n",
        "func TestStrayFence(t *testing.T) {}\n",
    ));
    assert_eq!(bad_fences.exit_code, 2, "stray <<< / === after :eof on Go must NOT be silently stripped");
    assert_eq!(ws.read("internal/triage/detector_test.go"), snap);

    // 5. Negative gate: standalone empty-search `<<<\n===\n...` WITHOUT `:eof` MUST STILL fail!
    let bad_empty = ws.splice_stream(concat!(
        "=== internal/triage/detector_test.go ===\n",
        "<<<\n",
        "===\n",
        "func TestShouldFail(t *testing.T) {}\n",
        ">>>\n",
    ));
    assert_eq!(bad_empty.exit_code, 2, "standalone empty-search hunk must still fail");
    assert!(bad_empty.emitted_output.contains("empty search block"), "out={}", bad_empty.emitted_output);
    assert_eq!(ws.read("internal/triage/detector_test.go"), snap);

    // 6. Negative gate: second empty-search `<<<\n===\n...` after closed hunk WITHOUT `:eof` MUST STILL fail!
    let bad_second = ws.splice_stream(concat!(
        "=== internal/triage/detector_test.go ===\n",
        "<<<\n",
        "func TestDetectorBasic(t *testing.T) {\n",
        "===\n",
        "func TestDetectorBasic2(t *testing.T) {\n",
        ">>>\n",
        "<<<\n",
        "===\n",
        "func TestShouldFail(t *testing.T) {}\n",
        ">>>\n",
    ));
    assert_eq!(bad_second.exit_code, 2, "second empty-search hunk without :eof must still fail");
    assert!(bad_second.emitted_output.contains("empty search block"), "out={}", bad_second.emitted_output);
    assert_eq!(ws.read("internal/triage/detector_test.go"), snap);
}

#[test]
fn ho10_ho20_trailing_modifiers_after_closing_equals_parse_and_preserve_js_triple_eq() {
    let ws = TempWs::new("ho10_ho20_after_eq");
    ws.write("src/lib.rs", "pub fn base() -> i32 { 1 }\n");
    ws.write("tests/window_test.rs", "pub fn existing_test() {}\n");
    let big_js: String = (1..=30).map(|i| format!("export const K_{i} = {i};\n")).collect();
    ws.write("tests/foo.js", &big_js);

    // 1. Multi-file batch: src/lib.rs followed by `=== tests/window_test.rs ===:eof`
    //    and `=== tests/foo.js ===:overwrite` (with JS `a === b` inside!) and `=== src/new.rs ===:create`
    let stream = concat!(
        "=== src/lib.rs:base ===\n",
        "pub fn base() -> i32 { 2 }\n",
        "=== tests/window_test.rs ===:eof\n",
        "pub fn appended_window_test() {}\n",
        "=== tests/foo.js ===:overwrite\n",
        "export function eq(a, b) {\n",
        "  const x = a === b;\n",
        "  return x;\n",
        "}\n",
        "=== src/new.rs ===:create\n",
        "pub fn created_ok() -> bool { true }\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "trailing modifier batch failed: {}", rep.emitted_output);
    assert!(ws.read("src/lib.rs").contains("2"));
    let win = ws.read("tests/window_test.rs");
    assert!(
        win.contains("pub fn existing_test() {}") && win.contains("pub fn appended_window_test() {}"),
        "window_test.rs={win}"
    );
    let foo = ws.read("tests/foo.js");
    assert!(foo.contains("const x = a === b;"), "JS === comparison mangled:\n{foo}");
    assert_eq!(ws.read("src/new.rs"), "pub fn created_ok() -> bool { true }\n");
    assert!(!ws.read("src/lib.rs").contains("=== tests/window_test.rs ==="));

    // 2. `=== file ===--force` on >25L file and `=== file:sym ===:delete`
    ws.write("src/big.rs", &(1..=30).map(|i| format!("pub const B_{i}: i32 = {i};\n")).collect::<String>());
    let rep_force = ws.splice_stream("=== src/big.rs ===--force\npub fn wiped_with_force() {}\n");
    assert_eq!(rep_force.exit_code, 0, "===--force failed: {}", rep_force.emitted_output);
    assert_eq!(ws.read("src/big.rs"), "pub fn wiped_with_force() {}\n");

    ws.write("src/del.rs", "pub fn keep() {}\npub fn drop_me() {}\n");
    let rep_del = ws.splice_stream("=== src/del.rs:drop_me ===:delete\n");
    assert_eq!(rep_del.exit_code, 0, "===:delete failed: {}", rep_del.emitted_output);
    assert!(ws.read("src/del.rs").contains("keep") && !ws.read("src/del.rs").contains("drop_me"));

    // 3. Negative gate: JS code containing `a ===:eof` or `a === b` must NEVER parse as a header
    let rep_js = ws.splice_stream(
        "=== tests/foo.js:overwrite ===\nexport const s = \"a ===:eof\";\nexport const ok = (a, b) => a === b;\n",
    );
    assert_eq!(rep_js.exit_code, 0, "JS string ===:eof failed: {}", rep_js.emitted_output);
    assert!(ws.read("tests/foo.js").contains("a ===:eof") && ws.read("tests/foo.js").contains("a === b"));

    // 4. Negative gate: `=== src/new.rs ===:create` on ALREADY EXISTING file must fail
    let dup_create = ws.splice_stream("=== src/new.rs ===:create\npub fn dup() {}\n");
    assert_eq!(dup_create.exit_code, 2, ":create on existing file must fail");
    assert!(dup_create.emitted_output.contains("already exists"), "out={}", dup_create.emitted_output);
}

#[test]
fn shard3_f3_numeric_key_maps_with_calls_and_braces_not_stripped() {
    let call_map = "1: getUser(id),\n2: createItem(x),\n";
    assert_eq!(strip_numbered_gutter_prefixes(call_map), call_map);

    let call_no_comma = "1: fn(a, b)\n2: fn(c, d)\n";
    assert_eq!(strip_numbered_gutter_prefixes(call_no_comma), call_no_comma);

    let brace_map = "2: {\n3: \"a\",\n";
    assert_eq!(strip_numbered_gutter_prefixes(brace_map), brace_map);

    let bracket_map = "1: items [\n2: \"x\",\n";
    assert_eq!(strip_numbered_gutter_prefixes(bracket_map), bracket_map);

    let ws = TempWs::new("s3_call_map");
    ws.write(
        "handlers.ts",
        "export const HANDLERS = {\n1: getUser(id),\n2: createItem(x),\n};\n",
    );
    let rep = ws.splice_stream(concat!(
        "=== handlers.ts ===\n",
        "<<<\n",
        "1: getUser(id),\n",
        "2: createItem(x),\n",
        "===\n",
        "1: getUserById(id),\n",
        "2: createNewItem(x),\n",
        ">>>\n",
    ));
    assert_eq!(rep.exit_code, 0, "err={}", rep.emitted_output);
    let after = ws.read("handlers.ts");
    assert!(
        after.contains("1: getUserById(id),\n2: createNewItem(x),\n"),
        "numeric keys stripped:\n{after}"
    );
}

#[test]
fn shard3_f4_oversized_file_rejected_before_reading_into_ram() {
    let ws = TempWs::new("s3_2mib");
    let big_path = ws.0.join("huge.rs");
    fs::write(&big_path, "pub fn init() {}\n").expect("write small initial");

    let mut op = empty_op();
    op.path = Some(PathBuf::from("huge.rs"));
    op.symbol = Some("eof".into());
    op.code = Some("pub fn tail() {}\n".into());
    let gov = authorize(PipelineRequest::new(op.clone(), ws.0.clone(), OutputSurface::Cli))
        .expect("authorize while small");

    // Simulate concurrent growth to 64 MiB before load_vfs acquires lock and reads
    let f = fs::OpenOptions::new().write(true).open(&big_path).expect("open");
    f.set_len(64 * 1024 * 1024).expect("set_len 64 MiB");
    drop(f);

    let rep = execute_batch_write(gov.state(), &op).expect("execute_batch_write");
    assert_eq!(rep.exit_code, 2, "64 MiB file must be rejected by pre-read guard");
    assert!(
        rep.emitted_output.contains("exceeds 2 MiB text limit"),
        "expected 2 MiB size guard message, got: {}",
        rep.emitted_output
    );
}
