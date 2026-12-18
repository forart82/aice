use std::fs;
use std::path::PathBuf;

use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

fn base_op() -> WriteOp {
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

struct Ws(PathBuf);

impl Ws {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aice_step23_{tag}_{}_{nanos}", std::process::id()));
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

    fn stream(&self, code: &str) -> aice_batch_write::BatchWriteReport {
        let op = WriteOp { code: Some(code.to_string()), ..base_op() };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli)).unwrap();
        execute_batch_write(gov.state(), &op).unwrap()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rule05_imports_splice_expands_idioms_before_firewall_and_rejects_broken_expansion() {
    let ws = Ws::new("imports_idiom");
    ws.write(
        ".aice-idioms.json",
        r#"{
  "idiomsEnabled": true,
  "idioms": {
    "$stdUse(modpath)": {
      "languages": ["rust"],
      "tier": "pinned",
      "template": "use std::{modpath};"
    },
    "$brokenUse(modpath)": {
      "languages": ["rust"],
      "tier": "pinned",
      "template": "use std::{{{modpath};"
    }
  }
}"#,
    );
    let init_ok = "use std::fmt;\n\npub fn answer() -> i32 { 42 }\n";
    let init_bad = "use std::io;\n\npub fn keep() -> i32 { 7 }\n";
    ws.write("src/ok.rs", init_ok);
    ws.write("src/bad.rs", init_bad);

    // 1. Valid $idiom(...) on :imports expands cleanly before apply_imports_splice & SyntaxFirewall
    let rep = ws.stream("=== src/ok.rs:imports ===\n$stdUse(collections::HashMap)\n");
    assert_eq!(rep.exit_code, 0, "valid :imports idiom must succeed: {}", rep.emitted_output);
    assert_eq!(
        ws.read("src/ok.rs"),
        "use std::collections::HashMap;\n\npub fn answer() -> i32 { 42 }\n"
    );

    // 2. Hostile negative: broken expanded syntax on :imports MUST be rejected by SyntaxFirewall
    let rep_bad = ws.stream("=== src/bad.rs:imports ===\n$brokenUse(fs)\n");
    assert_eq!(rep_bad.exit_code, 2, "broken expanded :imports must fail: {}", rep_bad.emitted_output);
    assert!(rep_bad.emitted_output.contains("SyntaxFirewall"), "{}", rep_bad.emitted_output);
    assert_eq!(ws.read("src/bad.rs"), init_bad, "disk file must stay byte-untouched");

    // 3. Partial commit (Exit 1): valid :imports idiom + broken :imports idiom in one batch
    ws.write("src/ok.rs", init_ok);
    let rep_part = ws.stream(
        "=== src/ok.rs:imports ===\n$stdUse(path::PathBuf)\n=== src/bad.rs:imports ===\n$brokenUse(fs)\n",
    );
    assert_eq!(rep_part.exit_code, 1, "partial commit expected: {}", rep_part.emitted_output);
    assert_eq!(ws.read("src/ok.rs"), "use std::path::PathBuf;\n\npub fn answer() -> i32 { 42 }\n");
    assert_eq!(ws.read("src/bad.rs"), init_bad, "broken file must stay byte-untouched on Exit 1");
}

#[test]
fn whole_file_delete_requires_force_and_preserves_safety_guards() {
    let ws = Ws::new("whole_delete");
    let php_src = "<?php\n\nfinal class OldStore {\n    public function run(): int { return 1; }\n}\n";
    ws.write("src/OldStore.php", php_src);

    // 1. Bare `:delete` without `--force` stays rejected with clear recovery hint
    let rep = ws.stream("=== src/OldStore.php:delete ===\n");
    assert_eq!(rep.exit_code, 2, "{}", rep.emitted_output);
    assert!(rep.emitted_output.contains("Cannot delete without a target"), "{}", rep.emitted_output);
    assert!(rep.emitted_output.contains(":delete --force"), "hint should mention :delete --force: {}", rep.emitted_output);
    assert_eq!(ws.read("src/OldStore.php"), php_src, "file must stay untouched without --force");

    // 2. Explicit `:delete --force` with non-empty body stays rejected (never silently wipes when payload present)
    let rep_body = ws.stream("=== src/OldStore.php:delete --force ===\n<?php echo 1;\n");
    assert_eq!(rep_body.exit_code, 2, "{}", rep_body.emitted_output);
    assert_eq!(ws.read("src/OldStore.php"), php_src);

    // 3. Explicit `:delete --force` on non-existent file stays rejected (never creates)
    let rep_missing = ws.stream("=== src/NoSuch.php:delete --force ===\n");
    assert_eq!(rep_missing.exit_code, 2, "{}", rep_missing.emitted_output);
    assert!(!ws.0.join("src/NoSuch.php").exists());

    // 4. Explicit `:delete --force` with empty body cleanly truncates existing file
    let rep_ok = ws.stream("=== src/OldStore.php:delete --force ===\n");
    assert_eq!(rep_ok.exit_code, 0, "explicit :delete --force should succeed: {}", rep_ok.emitted_output);
    assert_eq!(ws.read("src/OldStore.php"), "");
}

#[test]
fn rule03_imports_rejects_aice_ir_and_respects_idioms_disabled() {
    let ws = Ws::new("imports_ir_optout");
    ws.write(
        ".aice-idioms.json",
        r#"{"idioms": {"$stdUse(m)": {"languages": ["rust"], "tier": "pinned", "template": "use std::{m};"}}}"#,
    );
    ws.write("aice.config.json", "{\"enabled\": true, \"idiomsEnabled\": false}\n");
    let init = "use std::fmt;\n\npub fn f() {}\n";
    ws.write("src/lib.rs", init);

    // 1. idiomsEnabled: false must NOT expand $stdUse on :imports
    let rep_off = ws.stream("=== src/lib.rs:imports ===\n$stdUse(io)\n");
    assert_eq!(rep_off.exit_code, 2, "{}", rep_off.emitted_output);
    assert_eq!(ws.read("src/lib.rs"), init);

    // 2. AICE IR markers on :imports must be rejected by Rule 03 native-only gate
    let rep_ir = ws.stream("=== src/lib.rs:imports ===\nmodule rust\nuse std::io;\n");
    assert_eq!(rep_ir.exit_code, 2, "{}", rep_ir.emitted_output);
    assert!(rep_ir.emitted_output.to_ascii_lowercase().contains("native"), "{}", rep_ir.emitted_output);
    assert_eq!(ws.read("src/lib.rs"), init);
}

#[test]
fn large_php_file_line_delete_and_force_delete_succeed_without_php_only_none() {
    let ws = Ws::new("php_big_delete");
    let mut big_php = String::from("<?php\n\ndeclare(strict_types=1);\n\nfinal class IssueStore\n{\n");
    for i in 0..45 {
        big_php.push_str(&format!("    public function m{i}(int $v): int {{ return $v + {i}; }}\n"));
    }
    big_php.push_str("}\n");
    assert!(big_php.len() >= 2048);
    ws.write("src/IssueStore.php", &big_php);
    ws.write("src/WorkflowEngine.php", &big_php);

    let rep = ws.stream(
        "=== src/IssueStore.php:L1-L400:delete ===\n=== src/WorkflowEngine.php:delete --force ===\n",
    );
    assert_eq!(rep.exit_code, 0, "both large PHP deletes must pass firewall: {}", rep.emitted_output);
    assert_eq!(ws.read("src/IssueStore.php"), "");
    assert_eq!(ws.read("src/WorkflowEngine.php"), "");
}

#[test]
fn ambiguous_hunk_reports_capped_lines_and_enclosing_ast_symbols() {
    let ws = Ws::new("ambig_ast");
    let src = "\
pub fn alpha(v: &mut Vec<i32>) {
    v.push(1);
}
pub fn beta(v: &mut Vec<i32>) {
    v.push(1);
}
pub fn gamma(v: &mut Vec<i32>) {
    v.push(1);
}
pub fn delta(v: &mut Vec<i32>) {
    v.push(1);
}
pub fn epsilon(v: &mut Vec<i32>) {
    v.push(1);
}
pub fn zeta(v: &mut Vec<i32>) {
    v.push(1);
}
";
    ws.write("src/val.rs", src);

    let rep = ws.stream("=== src/val.rs ===\n<<<\n    v.push(1);\n===\n    v.push(2);\n>>>\n");
    assert_eq!(rep.exit_code, 2, "ambiguous hunk must fail: {}", rep.emitted_output);
    let out = &rep.emitted_output;
    assert!(out.contains("Ambiguous hunk matched 6 locations"), "{out}");
    assert!(out.contains("L2 (fn alpha)"), "expected L2 (fn alpha): {out}");
    assert!(out.contains("L5 (fn beta)"), "expected L5 (fn beta): {out}");
    assert!(out.contains("L14 (fn epsilon)"), "expected L14 (fn epsilon): {out}");
    assert!(out.contains("(+1 more)"), "expected capped +1 more: {out}");
    assert!(!out.contains("L17 (fn zeta)"), "must cap summary at 5 candidates: {out}");
    assert!(out.contains("src/val.rs:alpha") || out.contains("src/val.rs:<symbol>"), "expected symbol hint: {out}");
    assert_eq!(ws.read("src/val.rs"), src, "file must stay byte-untouched");
}

#[test]
fn overwrite_25l_guard_and_malformed_hunk_diagnostics_are_crisp_and_strict() {
    let ws = Ws::new("ow_malformed");
    let mut big = String::new();
    for i in 1..=30 {
        big.push_str(&format!("pub fn f{i}() -> i32 {{ {i} }}\n"));
    }
    ws.write("src/big.rs", &big);

    // 1. >25L overwrite without --force stays blocked and never suggests invalid MCP `force: true`
    let rep_ow = ws.stream("=== src/big.rs ===\npub fn only() -> i32 { 0 }\n");
    assert_eq!(rep_ow.exit_code, 2, "{}", rep_ow.emitted_output);
    assert!(!rep_ow.emitted_output.contains("force: true"), "must not suggest invalid MCP key: {}", rep_ow.emitted_output);
    assert!(rep_ow.emitted_output.contains(":overwrite --force"), "{}", rep_ow.emitted_output);
    assert!(rep_ow.emitted_output.contains("<<<"), "{}", rep_ow.emitted_output);
    assert_eq!(ws.read("src/big.rs"), big, "file must stay untouched");

    // 2. Malformed hunk missing closing '>>>' stays blocked with exact delimiter hint
    let rep_end = ws.stream("=== src/big.rs ===\n<<<\npub fn f1() -> i32 { 1 }\n===\npub fn f1() -> i32 { 9 }\n");
    assert_eq!(rep_end.exit_code, 2, "{}", rep_end.emitted_output);
    assert!(rep_end.emitted_output.contains("Malformed hunk: missing closing '>>>' marker"), "{}", rep_end.emitted_output);
    assert!(rep_end.emitted_output.contains("standalone '>>>'"), "{}", rep_end.emitted_output);
    assert_eq!(ws.read("src/big.rs"), big);

    // 3. Malformed hunk missing '===' stays blocked with exact separator hint
    let rep_eq = ws.stream("=== src/big.rs ===\n<<<\npub fn f1() -> i32 { 1 }\n>>>\n");
    assert_eq!(rep_eq.exit_code, 2, "{}", rep_eq.emitted_output);
    assert!(rep_eq.emitted_output.contains("Malformed hunk: missing '===' separator"), "{}", rep_eq.emitted_output);
    assert_eq!(ws.read("src/big.rs"), big);
}
