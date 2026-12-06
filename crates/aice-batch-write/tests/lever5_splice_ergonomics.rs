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
    assert_eq!(bad.exit_code, 1, "broken syntax must fail: {}", bad.emitted_output);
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
    assert_eq!(bare.exit_code, 1, "bare overwrite >25L must fail without --force");
    assert_eq!(ws.read("src/big.js"), big);

    // Explicit `=== src/big.js:overwrite ===` succeeds without extra --force retry
    let explicit = ws.splice_stream("=== src/big.js:overwrite ===\nexport const ONLY = 1;\n");
    assert_eq!(explicit.exit_code, 0, "explicit :overwrite failed: {}", explicit.emitted_output);
    assert_eq!(ws.read("src/big.js"), "export const ONLY = 1;\n");
}
