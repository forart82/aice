use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_lever5_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn splice_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        let op = WriteOp {
            path: None,
            symbol: None,
            code: Some(stream.to_string()),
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
            target_paths: Vec::new(),
        };
        let gov = authorize(PipelineRequest::new(op, self.0.clone(), OutputSurface::Mcp)).unwrap();
        execute_batch_write(gov.state(), gov.op()).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mixed_hunk_and_trailing_append_in_same_section_succeeds_and_firewall_blocks_invalid() {
    let ws = TempWs::new("mixed_hunk");
    ws.write(
        "worker/dispatch.py",
        "def route(retries: int) -> str:\n    if retries > 3:\n        return 'dlq'\n    return 'ok'\n",
    );

    let stream = concat!(
        "=== worker/dispatch.py ===\n",
        "<<<\n",
        "    if retries > 3:\n",
        "===\n",
        "    if retries >= 3:\n",
        ">>>\n\n",
        "def is_terminal(status: str) -> bool:\n",
        "    return status == 'dlq'\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "err={}", rep.emitted_output);
    let after = ws.read("worker/dispatch.py");
    assert!(after.contains("if retries >= 3:"), "after={after}");
    assert!(after.contains("def is_terminal(status: str) -> bool:"), "after={after}");

    // Adversarial: broken syntax in trailing append MUST still be rejected by SyntaxFirewall
    let bad_stream = concat!(
        "=== worker/dispatch.py ===\n",
        "<<<\n",
        "    return 'ok'\n",
        "===\n",
        "    return 'ready'\n",
        ">>>\n\n",
        "def broken(:\n",
    );
    let bad = ws.splice_stream(bad_stream);
    assert_eq!(bad.exit_code, 2, "broken syntax must fail: {}", bad.emitted_output);
    assert_eq!(ws.read("worker/dispatch.py"), after, "disk must roll back cleanly");
}

#[test]
fn eof_with_hunk_markers_auto_routes_to_hunk_matcher_without_pasting_raw_markers() {
    let ws = TempWs::new("eof_hunk");
    ws.write(
        "src/lib.rs",
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t1() { assert_eq!(add(1, 2), 3); }\n}\n",
    );
    let stream = concat!(
        "=== src/lib.rs:eof ===\n",
        "<<<\n",
        "    #[test]\n",
        "    fn t1() { assert_eq!(add(1, 2), 3); }\n",
        "}\n",
        "===\n",
        "    #[test]\n",
        "    fn t1() { assert_eq!(add(1, 2), 3); }\n",
        "    #[test]\n",
        "    fn t2() { assert_eq!(add(2, 3), 5); }\n",
        "}\n",
        ">>>\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "err={}", rep.emitted_output);
    let after = ws.read("src/lib.rs");
    assert!(!after.contains("<<<"), "must not paste raw hunk marker: {after}");
    assert!(after.contains("fn t2()"), "after={after}");
}

#[test]
fn eof_strips_stray_trailing_equals_fence_on_code_files() {
    let ws = TempWs::new("eof_stray_eq");
    ws.write("api/test.js", "export function f() { return 1; }\n");
    let stream = "=== api/test.js:eof ===\nexport function g() { return 2; }\n===\n";
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "err={}", rep.emitted_output);
    let after = ws.read("api/test.js");
    assert!(after.contains("export function g()"), "after={after}");
    assert!(!after.contains("==="), "must not paste stray === fence: {after}");
}

#[test]
fn explicit_colon_overwrite_on_over_25_lines_succeeds_while_bare_still_requires_force() {
    let ws = TempWs::new("colon_overwrite");
    let big: String = (1..=35).map(|i| format!("export const K_{i} = {i};\n")).collect();
    ws.write("src/big.js", &big);

    // Bare `=== src/big.js ===` still protects against accidental overwrite
    let bare = ws.splice_stream("=== src/big.js ===\nexport const ONLY = 1;\n");
    assert_eq!(bare.exit_code, 2, "bare overwrite >25L must fail without --force");
    assert_eq!(ws.read("src/big.js"), big);

    // Explicit `=== src/big.js:overwrite ===` succeeds without extra --force retry
    let explicit = ws.splice_stream("=== src/big.js:overwrite ===\nexport const ONLY = 1;\n");
    assert_eq!(explicit.exit_code, 0, "explicit :overwrite failed: {}", explicit.emitted_output);
    assert_eq!(ws.read("src/big.js"), "export const ONLY = 1;\n");
}

#[test]
fn hunk_closed_with_equals_or_missing_gt_before_next_file_header_does_not_swallow_section() {
    let ws = TempWs::new("hunk_unclosed_next_file");
    ws.write("pkg/cache/cache.go", "package cache\n\nfunc Put(v int) int {\n\treturn v\n}\n");
    ws.write("pkg/audit/audit.go", "package audit\n\nfunc Log(v int) int {\n\treturn v\n}\n");

    // Exact Cycle 6 RW03 repro: LLM closed hunk with `===` instead of `>>>` before next file header
    let eq_stream = concat!(
        "=== pkg/cache/cache.go ===\n",
        "<<<\n",
        "func Put(v int) int {\n\treturn v\n}\n",
        "===\n",
        "func Put(v int) int {\n\treturn v + 1\n}\n",
        "===\n",
        "=== pkg/audit/audit.go ===\n",
        "<<<\n",
        "func Log(v int) int {\n\treturn v\n}\n",
        "===\n",
        "func Log(v int) int {\n\treturn v + 2\n}\n",
        ">>>\n",
    );
    let rep = ws.splice_stream(eq_stream);
    assert_eq!(rep.exit_code, 0, "eq closer before next file failed: {}", rep.emitted_output);
    assert!(ws.read("pkg/cache/cache.go").contains("return v + 1"));
    assert!(ws.read("pkg/audit/audit.go").contains("return v + 2"));

    // Variant: LLM omitted `>>>` completely right before next file header + `<<<`
    let omit_stream = concat!(
        "=== pkg/cache/cache.go ===\n",
        "<<<\n",
        "return v + 1\n",
        "===\n",
        "return v + 10\n",
        "=== pkg/audit/audit.go ===\n",
        "<<<\n",
        "return v + 2\n",
        "===\n",
        "return v + 20\n",
        ">>>\n",
    );
    let rep2 = ws.splice_stream(omit_stream);
    assert_eq!(rep2.exit_code, 0, "omitted >>> before next file failed: {}", rep2.emitted_output);
    assert!(ws.read("pkg/cache/cache.go").contains("return v + 10"));
    assert!(ws.read("pkg/audit/audit.go").contains("return v + 20"));

    // Adversarial 1: single-file unclosed hunk (no `===` closer, no next header) MUST still fail
    let bad_unclosed = "=== pkg/cache/cache.go ===\n<<<\nreturn v + 10\n===\nreturn v + 99\n";
    let bad = ws.splice_stream(bad_unclosed);
    assert_eq!(bad.exit_code, 2, "unclosed single hunk must still fail: {}", bad.emitted_output);

    // Adversarial 2: unclosed hunk smuggling out-of-workspace header MUST be rejected by governance
    let smuggle_op = WriteOp {
        path: None, symbol: None,
        code: Some("=== pkg/cache/cache.go ===\n<<<\nreturn v + 10\n===\nreturn v + 11\n=== /etc/shadow ===\n<<<\na\n===\nb\n>>>\n".into()),
        template: None, body: None, from_file: None, from_stdin: false, delete: None,
        insert_after: None, insert_before: None, edits: None, batch: None,
        create: false, overwrite: false, force: false, in_place: false,
        dry_run: true, diff: false, json: false, preserve_docs: true, target_paths: vec![],
    };
    assert!(
        authorize(PipelineRequest::new(smuggle_op, ws.0.clone(), OutputSurface::Mcp)).is_err(),
        "governance MUST catch smuggled /etc/shadow after unclosed hunk"
    );
}

#[test]
fn colon_overwrite_and_star_create_new_files_in_heredoc_while_firewall_still_blocks_broken_syntax() {
    let ws = TempWs::new("colon_overwrite_create");
    ws.write("src/existing.js", "export const a = 1;\n");

    // Exact HO02 repro: `=== test/deadLetter.test.js:overwrite ===` on a brand-new file
    let stream = concat!(
        "=== src/existing.js ===\n",
        "<<<\n",
        "export const a = 1;\n",
        "===\n",
        "export const a = 2;\n",
        ">>>\n",
        "=== test/deadLetter.test.js:overwrite ===\n",
        "export const created = true;\n",
        "=== test/star_new.js:* ===\n",
        "export const starCreated = 42;\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "heredoc :overwrite/:* new file failed: {}", rep.emitted_output);
    assert!(ws.read("src/existing.js").contains("export const a = 2;"));
    assert_eq!(ws.read("test/deadLetter.test.js"), "export const created = true;\n");
    assert_eq!(ws.read("test/star_new.js"), "export const starCreated = 42;\n");

    // Adversarial: broken syntax on new file via `:overwrite` MUST still be rejected by SyntaxFirewall
    let bad = ws.splice_stream("=== test/broken_new.js:overwrite ===\nexport const broken = (\n");
    assert_eq!(bad.exit_code, 2, "broken syntax on new :overwrite file must fail");
    assert!(!ws.0.join("test/broken_new.js").exists(), "rejected file must not exist on disk");
}

#[test]
fn spaced_colon_overwrite_and_trailing_overwrite_never_create_trailing_space_filenames() {
    let ws = TempWs::new("spaced_overwrite");

    // Exact Red-Team Bug #1 repro: space before `:overwrite` inside header + trailing `:overwrite` outside `===`
    let stream = concat!(
        "=== tests/cond.py :overwrite ===\n",
        "def ok():\n    return 1\n",
        "=== tests/trailing.py === :overwrite\n",
        "def ok2():\n    return 2\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "spaced/trailing :overwrite failed: {}", rep.emitted_output);
    assert!(ws.0.join("tests/cond.py").exists(), "tests/cond.py must exist cleanly");
    assert!(!ws.0.join("tests/cond.py ").exists(), "must NOT create trailing-space filename");
    assert!(ws.0.join("tests/trailing.py").exists(), "tests/trailing.py must exist cleanly");
    assert!(!ws.0.join("tests/trailing.py ").exists(), "must NOT create trailing-space filename");

    // Spaced `:eof` must also target exact path without trailing space
    let rep2 = ws.splice_stream("=== tests/cond.py :eof ===\ndef appended():\n    return 3\n");
    assert_eq!(rep2.exit_code, 0, "spaced :eof failed: {}", rep2.emitted_output);
    assert!(!ws.0.join("tests/cond.py ").exists(), "spaced :eof must NOT create trailing-space file");
    let after = ws.read("tests/cond.py");
    assert!(after.contains("def ok():") && after.contains("def appended():"), "after={after}");

    // Adversarial: syntax firewall still rejects invalid code on spaced `:overwrite`
    let bad = ws.splice_stream("=== tests/bad.py :overwrite ===\ndef broken(:\n");
    assert_eq!(bad.exit_code, 2, "broken syntax on spaced :overwrite must fail");
    assert!(!ws.0.join("tests/bad.py").exists() && !ws.0.join("tests/bad.py ").exists());
}

#[test]
fn body_line1_colon_overwrite_and_eof_hoist_without_leaking_into_file_and_keep_firewall() {
    let ws = TempWs::new("body_line1_directive");
    let big_existing: String = (1..=30).map(|i| format!("def f{i}():\n    return {i}\n")).collect();
    ws.write("tests/existing.py", &big_existing);

    // Exact HO08 Step 04 repro: LLM puts `:overwrite` alone on body line 1 right after `=== file ===`
    let stream = concat!(
        "=== tests/test_conditional_execution.py ===\n",
        ":overwrite\n",
        "\"\"\"Unit tests for conditional execution.\"\"\"\n",
        "def test_ok():\n",
        "    assert 1 + 1 == 2\n",
        "=== tests/existing.py ===\n",
        ":overwrite\n",
        "def replaced():\n",
        "    return 42\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "body-line-1 :overwrite failed: {}", rep.emitted_output);
    let created = ws.read("tests/test_conditional_execution.py");
    assert!(created.starts_with("\"\"\"Unit tests"), "leaked :overwrite into body: {created}");
    assert!(!created.contains(":overwrite"));
    assert_eq!(ws.read("tests/existing.py"), "def replaced():\n    return 42\n");

    // Body-line-1 `:eof` must append cleanly without leaking `:eof`
    let rep_eof = ws.splice_stream("=== tests/existing.py ===\n:eof\ndef appended():\n    return 99\n");
    assert_eq!(rep_eof.exit_code, 0, "body-line-1 :eof failed: {}", rep_eof.emitted_output);
    let after_eof = ws.read("tests/existing.py");
    assert!(after_eof.contains("def replaced():") && after_eof.contains("def appended():") && !after_eof.contains(":eof"), "after_eof={after_eof}");

    // Adversarial 1: SyntaxFirewall MUST still reject broken code after body-line-1 `:overwrite`
    let bad = ws.splice_stream("=== tests/broken_dir.py ===\n:overwrite\ndef broken(:\n");
    assert_eq!(bad.exit_code, 2, "broken syntax after body-line-1 :overwrite must fail");
    assert!(!ws.0.join("tests/broken_dir.py").exists());

    // Adversarial 2: standalone `:overwrite` with NO following code MUST NOT silently wipe an existing file
    let empty_dir = ws.splice_stream("=== tests/existing.py ===\n:overwrite\n");
    assert_eq!(empty_dir.exit_code, 2, "empty body after :overwrite must fail instead of wiping file");
    assert!(ws.read("tests/existing.py").contains("def replaced():"));
}

#[test]
fn ambiguous_hunk_error_includes_preceding_context_to_disambiguate() {
    let ws = TempWs::new("ambiguous_ctx");
    ws.write(
        "src/sink.rs",
        concat!(
            "pub trait EventSink { fn deliver(&self, ev: u32) -> u32; }\n",
            "impl<T: EventSink + ?Sized> EventSink for &T {\n",
            "    fn deliver(&self, ev: u32) -> u32 {\n",
            "        (**self).deliver(ev)\n",
            "    }\n",
            "}\n",
            "impl<T: EventSink + ?Sized> EventSink for Box<T> {\n",
            "    fn deliver(&self, ev: u32) -> u32 {\n",
            "        (**self).deliver(ev)\n",
            "    }\n",
            "}\n",
        ),
    );
    let stream = concat!(
        "=== src/sink.rs ===\n",
        "<<<\n",
        "    fn deliver(&self, ev: u32) -> u32 {\n",
        "        (**self).deliver(ev)\n",
        "    }\n",
        "===\n",
        "    fn deliver(&self, ev: u32) -> u32 {\n",
        "        (**self).deliver(ev + 1)\n",
        "    }\n",
        ">>>\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 2, "ambiguous hunk must fail");
    assert!(
        rep.emitted_output.contains("Ambiguous hunk matched 2 locations"),
        "expected ambiguity message, got: {}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("EventSink for &T") && rep.emitted_output.contains("EventSink for Box<T>"),
        "ambiguous preview must include preceding distinguishing impl lines, got:\n{}",
        rep.emitted_output
    );
}

#[test]
fn step07_stray_trailing_gt_fence_stripped_on_overwrite_and_eof_with_firewall_intact() {
    let ws = TempWs::new("s07_stray_gt");
    ws.write("src/app.js", "export const x = 1;\n");

    // 1. Stray trailing `>>>` on `:overwrite` new file (HO12/HO13 Claude bug)
    let stream = "=== tests/v2.test.js:overwrite ===\nconst a = 1;\nconsole.log(a);\n>>>\n";
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "stray >>> on :overwrite failed: {}", rep.emitted_output);
    let content = ws.read("tests/v2.test.js");
    assert!(content.contains("const a = 1;") && !content.contains(">>>"), "content={content}");

    // 2. Stray trailing `>>>` on `:eof` (HO08/HO15 bug)
    let rep2 = ws.splice_stream("=== src/app.js:eof ===\nexport const y = 2;\n>>>\n");
    assert_eq!(rep2.exit_code, 0, "stray >>> on :eof failed: {}", rep2.emitted_output);
    let app = ws.read("src/app.js");
    assert!(app.contains("export const y = 2;") && !app.contains(">>>"), "app={app}");

    // 3. Hostile falsification: genuine syntax error BEFORE stray `>>>` MUST still be rejected by SyntaxFirewall!
    let bad = ws.splice_stream("=== tests/bad.js:overwrite ===\nfunction broken( {\n>>>\n");
    assert_eq!(bad.exit_code, 2, "SyntaxFirewall must still reject broken syntax");
    assert!(bad.emitted_output.contains("SyntaxFirewall"), "out={}", bad.emitted_output);
    assert!(!ws.0.join("tests/bad.js").exists());
}

#[test]
fn step07_unclosed_hunk_before_next_hunk_recovers_while_eof_unclosed_still_fails() {
    let ws = TempWs::new("s07_unclosed_hunk");
    ws.write("src/math.rs", "pub fn a() -> i32 { 1 }\npub fn b() -> i32 { 2 }\n");

    // 1. Missing closing `>>>` before next `<<<` hunk recovers cleanly when final hunk is closed
    let stream = concat!(
        "=== src/math.rs ===\n",
        "<<<\n",
        "pub fn a() -> i32 { 1 }\n",
        "===\n",
        "pub fn a() -> i32 { 10 }\n",
        "<<<\n",
        "pub fn b() -> i32 { 2 }\n",
        "===\n",
        "pub fn b() -> i32 { 20 }\n",
        ">>>\n",
    );
    let rep = ws.splice_stream(stream);
    assert_eq!(rep.exit_code, 0, "unclosed hunk before next <<< failed: {}", rep.emitted_output);
    let body = ws.read("src/math.rs");
    assert!(body.contains("{ 10 }") && body.contains("{ 20 }"), "body={body}");

    // 2. Hostile falsification: broken syntax before next `<<<` MUST STILL fail SyntaxFirewall!
    let bad_syn = concat!(
        "=== src/math.rs ===\n",
        "<<<\n",
        "pub fn a() -> i32 { 10 }\n",
        "===\n",
        "pub fn a() -> i32 { let x =\n",
        "<<<\n",
        "pub fn b() -> i32 { 20 }\n",
        "===\n",
        "pub fn b() -> i32 { 30 }\n",
        ">>>\n",
    );
    let bad = ws.splice_stream(bad_syn);
    assert_eq!(bad.exit_code, 2, "broken syntax before next <<< must fail SyntaxFirewall");
    assert!(bad.emitted_output.contains("SyntaxFirewall"), "bad={}", bad.emitted_output);

    // 3. Hostile falsification: unclosed final hunk at EOF without `>>>` MUST still fail (truncation guard)
    let trunc_eof = "=== src/math.rs ===\n<<<\npub fn a() -> i32 { 10 }\n===\npub fn a() -> i32 { 99 }\n";
    let bad_eof = ws.splice_stream(trunc_eof);
    assert_eq!(bad_eof.exit_code, 2, "unclosed final hunk at EOF must still fail");
}

#[test]
fn step07_heredoc_eof_auto_creates_new_file_with_firewall() {
    let ws = TempWs::new("s07_eof_create");
    let rep = ws.splice_stream("=== tests/new_test.py:eof ===\ndef test_ok():\n    assert 1 == 1\n");
    assert_eq!(rep.exit_code, 0, "heredoc :eof new file failed: {}", rep.emitted_output);
    assert!(ws.read("tests/new_test.py").contains("def test_ok():"));

    // Hostile falsification: broken syntax on new `:eof` file MUST fail SyntaxFirewall
    let bad = ws.splice_stream("=== tests/bad_new.py:eof ===\ndef broken(:\n");
    assert_eq!(bad.exit_code, 2);
    assert!(!ws.0.join("tests/bad_new.py").exists());
}

#[test]
fn step07_c2_empty_search_hunk_creates_new_file_with_firewall() {
    let ws = TempWs::new("s07_c2_empty_hunk_create");
    // 1. Exact HO12 Claude MCP step 25 repro: creating a brand-new file with empty-search hunk <<< === body >>>
    let create_stream = concat!(
        "=== tests/test_audit_new.py ===\n",
        "<<<\n",
        "===\n",
        "def test_audit_chain():\n",
        "    assert 2 + 2 == 4\n",
        ">>>\n",
    );
    let ok = ws.splice_stream(create_stream);
    assert_eq!(ok.exit_code, 0, "empty-search hunk create failed: {}", ok.emitted_output);
    let written = ws.read("tests/test_audit_new.py");
    assert!(written.contains("def test_audit_chain():") && !written.contains(">>>"), "written={written}");

    // 2. Hostile falsification: broken Python syntax inside empty-search hunk create MUST fail SyntaxFirewall!
    let bad_syn = "=== tests/broken_new.py ===\n<<<\n===\ndef bad_fn(:\n    pass\n>>>\n";
    let rej_syn = ws.splice_stream(bad_syn);
    assert_eq!(rej_syn.exit_code, 2, "broken syntax in empty-search hunk create must fail");
    assert!(rej_syn.emitted_output.contains("SyntaxFirewall"), "out={}", rej_syn.emitted_output);
    assert!(!ws.0.join("tests/broken_new.py").exists());

    // 3. Hostile falsification: non-empty search hunk targeting nonexistent file MUST STILL fail!
    let missing = "=== tests/does_not_exist.py ===\n<<<\nold_line = 1\n===\nold_line = 2\n>>>\n";
    let rej_missing = ws.splice_stream(missing);
    assert_eq!(rej_missing.exit_code, 2, "non-empty search hunk on nonexistent file must fail");
    assert!(rej_missing.emitted_output.contains("Source file not found"), "out={}", rej_missing.emitted_output);
    assert!(!ws.0.join("tests/does_not_exist.py").exists());
}

#[test]
fn step07_c3_eof_empty_search_hunk_and_equals_closed_hunk_with_firewall() {
    let ws = TempWs::new("s07_c3_eof_and_eq");
    ws.write("src/app.go", "package app\n\nfunc A() int {\n\treturn 1\n}\n");

    // 1. Exact HO07/HO09 Cycle 2 repro: explicit `:eof` with empty-search hunk `<<<\n===\n<body>\n>>>`
    let eof_hunk = "=== src/app.go:eof ===\n<<<\n===\nfunc B() int {\n\treturn 2\n}\n>>>\n";
    let ok_eof = ws.splice_stream(eof_hunk);
    assert_eq!(ok_eof.exit_code, 0, "eof empty-search hunk failed: {}", ok_eof.emitted_output);
    let body = ws.read("src/app.go");
    assert!(body.contains("func B() int") && !body.contains(">>>"), "body={body}");

    // 2. Hostile falsification: broken syntax on `:eof` empty-search hunk MUST fail SyntaxFirewall!
    let bad_eof = "=== src/app.go:eof ===\n<<<\n===\nfunc Broken( {\n>>>\n";
    let rej_eof = ws.splice_stream(bad_eof);
    assert_eq!(rej_eof.exit_code, 2, "broken syntax on :eof empty-search hunk must fail");
    assert!(rej_eof.emitted_output.contains("SyntaxFirewall"), "out={}", rej_eof.emitted_output);

    // 3. Hostile falsification: empty-search hunk WITHOUT `:eof` on existing file MUST STILL fail!
    let bare_empty = "=== src/app.go ===\n<<<\n===\nfunc C() int { return 3 }\n>>>\n";
    let rej_bare = ws.splice_stream(bare_empty);
    assert_eq!(rej_bare.exit_code, 2, "bare empty-search hunk on existing file must still fail");
    assert!(rej_bare.emitted_output.contains("empty search block"), "out={}", rej_bare.emitted_output);

    // 4. Exact RW04 Cycle 2 MCP repro: LLM closes replacement block with `===` instead of `>>>`
    let eq_closed = concat!(
        "=== src/app.go ===\n",
        "<<<\n",
        "func A() int {\n",
        "\treturn 1\n",
        "}\n",
        ">>>\n",
        "===\n",
        "func A() int {\n",
        "\treturn 10\n",
        "}\n",
        "===\n",
        "<<<\n",
        "func B() int {\n",
        "\treturn 2\n",
        "}\n",
        ">>>\n",
        "===\n",
        "func B() int {\n",
        "\treturn 20\n",
        "}\n",
        "===\n",
    );
    let ok_eq = ws.splice_stream(eq_closed);
    assert_eq!(ok_eq.exit_code, 0, "=== closed hunk failed: {}", ok_eq.emitted_output);
    let body2 = ws.read("src/app.go");
    assert!(body2.contains("return 10") && body2.contains("return 20") && !body2.contains("==="), "body2={body2}");
}
