use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_write::{BatchWriteReport, execute_batch_write};
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_s19_bw_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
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

    fn run_op(&self, op: WriteOp) -> BatchWriteReport {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli))
            .expect("authorize");
        execute_batch_write(gov.state(), &op).expect("execute")
    }

    fn splice_stream(&self, stream: &str) -> BatchWriteReport {
        let mut op = empty_op();
        op.code = Some(stream.to_string());
        self.run_op(op)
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

#[test]
fn canonical_heredoc_modifiers_accepted_and_legacy_aliases_rejected_with_hints() {
    let ws = TempWs::new("heredoc_canon");
    ws.write(
        "src/lib.rs",
        "/// Doc on keep\npub fn keep() -> i32 {\n    1\n}\n\npub fn drop_me() -> i32 {\n    2\n}\n",
    );

    // Canonical modifiers: :delete, @replace-docs, :eof, :create, :overwrite, --force, @clone(...)
    let canon = ws.splice_stream(concat!(
        "=== src/lib.rs:keep @replace-docs ===\n",
        "pub fn keep() -> i32 {\n    10\n}\n",
        "=== src/lib.rs:drop_me :delete ===\n",
        "=== src/lib.rs:eof ===\n",
        "pub fn extra() -> i32 { 3 }\n",
        "=== src/fresh.rs:create ===\n",
        "pub fn fresh() -> i32 { 4 }\n",
        "=== src/fresh.rs:overwrite --force ===\n",
        "pub fn fresh() -> i32 { 5 }\n",
        "=== src/lib.rs:cloned @clone(keep) ===\n",
        "pub fn cloned() -> i32 { 10 }\n",
    ));
    assert_eq!(canon.exit_code, 0, "canonical modifiers failed: {}", canon.emitted_output);
    let lib_src = ws.read("src/lib.rs");
    assert!(!lib_src.contains("/// Doc on keep"), "@replace-docs failed: {lib_src}");
    assert!(!lib_src.contains("fn drop_me"), ":delete failed: {lib_src}");
    assert!(lib_src.contains("fn extra"), ":eof failed: {lib_src}");
    assert!(ws.read("src/fresh.rs").contains("5"));

    // All removed legacy aliases MUST fail with clear error naming canonical replacement
    let legacy_cases = [
        ("=== src/lib.rs:keep (delete) ===\n", ":delete"),
        ("=== src/lib.rs:keep -d ===\n", ":delete"),
        ("=== src/lib.rs:keep --delete ===\n", ":delete"),
        ("=== src/lib.rs:keep === --delete\n", ":delete"),
        ("=== src/fresh.rs (overwrite) ===\npub fn x() {}\n", ":overwrite"),
        ("=== src/fresh.rs --overwrite ===\npub fn x() {}\n", ":overwrite"),
        ("=== src/new_a.rs (create) ===\npub fn x() {}\n", ":create"),
        ("=== src/new_b.rs --create ===\npub fn x() {}\n", ":create"),
        ("=== src/fresh.rs:overwrite (force) ===\npub fn x() {}\n", "--force"),
        ("=== src/lib.rs:keep @strip-docs ===\npub fn keep() -> i32 { 1 }\n", "@replace-docs"),
        ("=== src/lib.rs:keep @drop-docs ===\npub fn keep() -> i32 { 1 }\n", "@replace-docs"),
        ("=== src/lib.rs (clone keep) ===\npub fn c() {}\n", "@clone"),
    ];
    for (stream, expected_hint) in legacy_cases {
        let rep = ws.splice_stream(stream);
        assert_eq!(
            rep.exit_code, 2,
            "legacy alias MUST be rejected: {stream:?}, got: {}",
            rep.emitted_output
        );
        assert!(
            rep.emitted_output.contains(expected_hint),
            "expected canonical hint '{expected_hint}' for {stream:?}, got: {}",
            rep.emitted_output
        );
    }

    // Adversarial: Markdown prose containing '=== Notes (delete) ===' is NOT a heredoc header
    let md = ws.splice_stream("=== docs/notes.md:create ===\n# Title\n=== Notes (delete) ===\nBody\n");
    assert_eq!(md.exit_code, 0, "markdown prose must not trigger legacy rejection: {}", md.emitted_output);
    assert!(ws.read("docs/notes.md").contains("=== Notes (delete) ==="));
}

#[test]
fn unified_intent_first_auto_create_and_unbypassable_guards() {
    let ws = TempWs::new("auto_create");

    // 1. Bare single-file write (no --create flag) creates a brand-new file cleanly
    let mut bare_new = empty_op();
    bare_new.path = Some("src/brand_new.rs".into());
    bare_new.code = Some("pub fn born() -> i32 { 42 }\n".into());
    let rep1 = ws.run_op(bare_new);
    assert_eq!(rep1.exit_code, 0, "bare new file auto-create failed: {}", rep1.emitted_output);
    assert_eq!(ws.read("src/brand_new.rs"), "pub fn born() -> i32 { 42 }\n");

    // 2. Missing file in hunk mode with valid empty-search create block auto-creates cleanly (single-file & :hunk)
    let mut hunk_new = empty_op();
    hunk_new.path = Some("src/hunk_created.rs".into());
    hunk_new.symbol = Some(":hunk".into());
    hunk_new.code = Some("<<<\n===\npub fn from_hunk() -> i32 { 7 }\n>>>\n".into());
    let rep2 = ws.run_op(hunk_new);
    assert_eq!(rep2.exit_code, 0, "empty-search hunk auto-create failed: {}", rep2.emitted_output);
    assert_eq!(ws.read("src/hunk_created.rs"), "pub fn from_hunk() -> i32 { 7 }\n");

    // 3. Adversarial negative gate: non-empty search hunk on missing file MUST fail (cannot patch nonexistent code)
    let mut bad_hunk = empty_op();
    bad_hunk.path = Some("src/missing_patch.rs".into());
    bad_hunk.code = Some("<<<\npub fn old() {}\n===\npub fn new() {}\n>>>\n".into());
    let rep3 = ws.run_op(bad_hunk);
    assert_eq!(rep3.exit_code, 2, "non-empty search hunk on missing file must fail");
    assert!(!ws.0.join("src/missing_patch.rs").exists());

    // 4. Adversarial negative gate: SyntaxFirewall MUST remain unbypassable on auto-create (bare & hunk)
    let mut broken_bare = empty_op();
    broken_bare.path = Some("src/broken_bare.rs".into());
    broken_bare.code = Some("pub fn broken( {\n".into());
    let rep4 = ws.run_op(broken_bare);
    assert_eq!(rep4.exit_code, 2, "SyntaxFirewall must block broken bare auto-create");
    assert!(!ws.0.join("src/broken_bare.rs").exists());

    let mut broken_hunk = empty_op();
    broken_hunk.path = Some("src/broken_hunk.rs".into());
    broken_hunk.code = Some("<<<\n===\npub fn broken( {\n>>>\n".into());
    let rep5 = ws.run_op(broken_hunk);
    assert_eq!(rep5.exit_code, 2, "SyntaxFirewall must block broken hunk auto-create");
    assert!(!ws.0.join("src/broken_hunk.rs").exists());

    // 5. Adversarial negative gate: existing file non-empty-wipe & bare-overwrite guards MUST remain unbypassable
    let mut wipe = empty_op();
    wipe.path = Some("src/brand_new.rs".into());
    wipe.code = Some("".into());
    assert_eq!(ws.run_op(wipe).exit_code, 2, "non-empty wipe guard must block empty overwrite");
    assert_eq!(ws.read("src/brand_new.rs"), "pub fn born() -> i32 { 42 }\n");

    let mut bare_ow = empty_op();
    bare_ow.path = Some("src/brand_new.rs".into());
    bare_ow.code = Some("pub fn clobber() {}\n".into());
    assert_eq!(ws.run_op(bare_ow).exit_code, 2, "bare overwrite without :overwrite/--force must stay blocked");
    assert_eq!(ws.read("src/brand_new.rs"), "pub fn born() -> i32 { 42 }\n");

    // 6. Auto-doc-preserve: replacing a documented symbol preserves doc comment unless new code supplies one
    ws.write("src/doc.rs", "/// Keep this doc.\npub fn alpha() -> i32 { 1 }\n");
    let mut doc_keep = empty_op();
    doc_keep.path = Some("src/doc.rs".into());
    doc_keep.symbol = Some("alpha".into());
    doc_keep.code = Some("pub fn alpha() -> i32 { 2 }".into());
    assert_eq!(ws.run_op(doc_keep).exit_code, 0);
    assert!(ws.read("src/doc.rs").contains("/// Keep this doc."), "doc comment must auto-preserve");

    let mut doc_repl = empty_op();
    doc_repl.path = Some("src/doc.rs".into());
    doc_repl.symbol = Some("alpha".into());
    doc_repl.code = Some("/// New doc.\npub fn alpha() -> i32 { 3 }".into());
    assert_eq!(ws.run_op(doc_repl).exit_code, 0);
    let after = ws.read("src/doc.rs");
    assert!(after.contains("/// New doc.") && !after.contains("/// Keep this doc."), "new doc should replace old: {after}");
}
