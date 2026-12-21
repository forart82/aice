//! Step 29_02 TDD + Adversarial Tests (Real files, real tree-sitter, real `aice` binary — zero mocks):
//! 1. `:delete` docs/schema/MCP-error alignment + contract verification (with exact BPE <= 300).
//! 2. Splice Tier-9 explicit `:Lstart-Lend` scope filtering (no false ambiguity from out-of-scope code).
//! 3. Unclosed hunk leaking `===` emits crisp `Malformed hunk` BEFORE `SyntaxFirewall`.
//! 4. Single malformed header in multi-file batch partial-commits valid files (`PARTIAL 2/3`).
//! 5. Hook runtime never literalizes unexpanded shell variables (`$f`, `${FILE}`) or loops/xargs.
//! 6. Stale `instructions.md`, `install.sh` Rule 10 wording, & non-blocking `aice doctor` diagnostics.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    GLOBAL_GEMINI_RULES_MARKDOWN, JsonValue, MANDATORY_AGENT_RULES_CLI_MARKDOWN,
    MANDATORY_AGENT_RULES_MARKDOWN, MANDATORY_AGENT_RULES_MCP_MARKDOWN, parse_json,
};
use aice_pipeline::{build_tools_list_result, render_mcp_schema_files};

struct CliOut {
    exit_code: i32,
    emitted_output: String,
}

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Ws {
    base: PathBuf,
    repo: PathBuf,
    home: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("aice_s29_wh_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
        Self { base, repo, home }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.repo.join(rel)).unwrap()
    }

    fn stream(&self, code: &str) -> CliOut {
        self.stream_opts(code, false)
    }

    fn stream_opts(&self, code: &str, json: bool) -> CliOut {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.arg("splice");
        if json {
            cmd.arg("--json");
        }
        let mut child = cmd
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice splice");
        child.stdin.as_mut().unwrap().write_all(code.as_bytes()).unwrap();
        let out = child.wait_with_output().expect("wait aice splice");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let emitted_output = if stderr.is_empty() {
            stdout.into_owned()
        } else if stdout.is_empty() {
            stderr.into_owned()
        } else {
            format!("{stdout}\n{stderr}")
        };
        CliOut { exit_code: out.status.code().unwrap_or(-1), emitted_output }
    }

    fn run_hook(&self, cmd: &str) -> JsonValue {
        let mut cmd_json = String::new();
        aice_governance::escape_json_str(cmd, &mut cmd_json);
        let payload = format!(
            "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{cmd_json}}}}}}}"
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(["agents", "hook", "--hook=active", "--agent=agy"])
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hook");
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        let out = child.wait_with_output().expect("wait hook");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
        parse_json(String::from_utf8_lossy(&out.stdout).trim()).expect("valid hook json")
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().unwrap();
            writeln!(
                stdin,
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"s29","version":"1"}}}}}}"#
            )
            .unwrap();
            for r in reqs {
                writeln!(stdin, "{r}").unwrap();
            }
        }
        let out = child.wait_with_output().expect("wait mcp");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.trim_start().starts_with('{'))
            .map(|l| parse_json(l).expect("valid json"))
            .skip(1)
            .collect()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn agy_decision(v: &JsonValue) -> Option<&str> {
    v.as_object()?.get("decision")?.as_str()
}

fn agy_overwrite(v: &JsonValue) -> Option<&str> {
    v.as_object()?.get("overwrite")?.as_object()?.get("CommandLine")?.as_str()
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

// ───────────────────────────── Bug #1: :delete alignment ─────────────────────────────

#[test]
fn s29_bug1_delete_docs_rules_and_mcp_errors_match_engine_without_contradiction() {
    let ws = Ws::new("bug1_del");
    ws.write("src/a.rs", "pub fn drop_me() -> i32 { 1 }\npub fn keep() -> i32 { 2 }\n");

    // 1. MCP `delete` without `filePath` MUST NOT suggest invalid bare `=== file:delete ===`
    let msgs = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"delete":true}}}"#,
    ]);
    assert_eq!(msgs.len(), 1);
    let err_msg = msgs[0]
        .as_object()
        .and_then(|o| o.get("error"))
        .and_then(JsonValue::as_object)
        .and_then(|e| e.get("message"))
        .and_then(JsonValue::as_str)
        .expect("expected -32602 error");
    assert!(
        !err_msg.contains("'=== file:delete ==='"),
        "MCP error must not advertise bare === file:delete ===: {err_msg}"
    );
    assert!(
        err_msg.contains(":sym:delete") && err_msg.contains(":delete --force"),
        "MCP error must advertise both :sym:delete and :delete --force: {err_msg}"
    );

    // 2. instructions.md must align `:sym:delete` & `:delete --force`
    let rendered = render_mcp_schema_files();
    let inst = rendered
        .iter()
        .find(|(n, _)| *n == "instructions.md")
        .map(|(_, b)| b.as_str())
        .expect("instructions.md");
    assert!(
        inst.contains(":sym:delete") && inst.contains(":delete --force"),
        "instructions.md must clarify :sym:delete and :delete --force:\n{inst}"
    );

    // 3. Rule cards stay aligned with :sym:delete AND strictly <= 300 exact cl100k_base BPE
    for (name, card) in [
        ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
    ] {
        assert!(
            card.contains(":sym:delete"),
            "rule card `{name}` must say :sym:delete (not ambiguous /:delete):\n{card}"
        );
        let bpe = aice_telemetry::count_cl100k(card);
        assert!(bpe <= 300, "rule card `{name}` exceeds 300 BPE: {bpe}");
    }
    assert!(aice_telemetry::count_cl100k(MANDATORY_AGENT_RULES_MARKDOWN) <= 300);

    // 4. Engine contract: `:sym:delete` removes symbol; `:delete --force` truncates; bare `:delete` fails Exit 2
    let r_sym = ws.stream("=== src/a.rs:drop_me:delete ===\n");
    assert_eq!(r_sym.exit_code, 0, "{}", r_sym.emitted_output);
    assert!(!ws.read("src/a.rs").contains("drop_me") && ws.read("src/a.rs").contains("keep"));

    let r_bare = ws.stream("=== src/a.rs:delete ===\n");
    assert_eq!(r_bare.exit_code, 2, "bare :delete must still fail Exit 2");
    assert!(ws.read("src/a.rs").contains("keep"));

    let r_force = ws.stream("=== src/a.rs:delete --force ===\n");
    assert_eq!(r_force.exit_code, 0, "{}", r_force.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "");
}

// ───────────────────────────── Bug #2: Tier-9 :Lstart-Lend scope ─────────────────────────────

#[test]
fn s29_bug2_tier9_respects_explicit_line_range_scope_with_duplicates_elsewhere() {
    let ws = Ws::new("bug2_tier9_scope");
    // Construct an authentic 55-line TS file where L18-L35 contains `handlePrimary`
    // and L40-L55 contains duplicate IR lines (`ret result` + unbalanced/unmappable context).
    let ts_src = "\
// Header comment 1
// Header comment 2
// Header comment 3
// Header comment 4
export function prelude(items: number[]): number {
  let result = 0;
  for (const n of items) {
    result += n;
  }
  return result;
}

// Spacer 13
// Spacer 14
// Spacer 15
// Spacer 16
// Spacer 17
export function handlePrimary(items: number[]): number {
  let result = 10;
  for (const n of items) {
    if (n > 0) {
      result += n * 2;
    }
  }
  return result;
}
// Footer 27
// Footer 28
// Footer 29
// Footer 30
// Footer 31
// Footer 32
// Footer 33
// Footer 34
// Footer 35
export function handleSecondary(items: number[]): number {
  let result = 100;
  for (const n of items) {
    if (n > 0) {
      result += n * 3;
    }
  }
  return result;
}
export function handleTertiary(items: number[]): number {
  let result = 0;
  for (const n of items) {
    result += n;
  }
  return result;
}
";
    ws.write("src/file.ts", ts_src);

    // 1. Explicit `:L18-L35` scoped Tier-9 IR search (`ret result`) MUST edit ONLY L18-L35
    //    even though `return result;` appears 3 other times outside L18-L35!
    let rep = ws.stream(concat!(
        "=== src/file.ts:L18-L35 ===\n",
        "<<<\n",
        "  ret result\n",
        "===\n",
        "  return result + 42;\n",
        ">>>\n",
    ));
    assert_eq!(rep.exit_code, 0, "scoped Tier-9 failed: {}", rep.emitted_output);
    let after = ws.read("src/file.ts");
    assert_eq!(after.matches("return result + 42;").count(), 1, "must edit exactly 1 site:\n{after}");
    assert_eq!(after.matches("return result;").count(), 3, "out-of-scope duplicates must stay untouched:\n{after}");
    let primary_block = after.split("handleSecondary").next().unwrap();
    assert!(primary_block.contains("return result + 42;"), "edit landed in wrong function:\n{after}");

    // 2. Hard Case: out-of-scope duplicate has DIFFERENT brace depth (so `native_span` returns None -> `unmapped > 0`)
    //    Previously triggered false `Ambiguous hunk matched N locations ... (Tier-9)`!
    let ts_unmapped = "\
export function other1(xs: number[]): number {
  let sum = 0;
  for (const x of xs) { sum += x; } return sum;
}
// pad 5
// pad 6
// pad 7
// pad 8
// pad 9
// pad 10
// pad 11
// pad 12
// pad 13
// pad 14
// pad 15
// pad 16
// pad 17
export function target(xs: number[]): number {
  let sum = 1;
  for (const x of xs) {
    sum += x;
  }
  return sum;
}
// pad 25
// pad 26
// pad 27
// pad 28
// pad 29
// pad 30
// pad 31
// pad 32
// pad 33
// pad 34
// pad 35
export function other2(xs: number[]): number {
  let sum = 2;
  if (xs.length > 0) {
    for (const x of xs) { sum += x; } return sum;
  }
  return 0;
}
";
    ws.write("src/unmapped_dup.ts", ts_unmapped);
    let rep_unm = ws.stream(concat!(
        "=== src/unmapped_dup.ts:L18-L35 ===\n",
        "<<<\n",
        "  ret sum\n",
        "===\n",
        "  return sum * 10;\n",
        ">>>\n",
    ));
    assert_eq!(
        rep_unm.exit_code, 0,
        "out-of-scope unmapped Tier-9 hit caused false ambiguity: {}",
        rep_unm.emitted_output
    );
    let after_unm = ws.read("src/unmapped_dup.ts");
    assert!(after_unm.contains("return sum * 10;"), "{after_unm}");
    assert_eq!(after_unm.matches("return sum;").count(), 2, "out-of-scope occurrences untouched:\n{after_unm}");

    // 3. Hostile negative control: 2 identical IR matches BOTH INSIDE `L18-L35` MUST STILL fail Ambiguous!
    let ts_in_scope_ambig = "\
// pad 1
// pad 2
// pad 3
// pad 4
// pad 5
// pad 6
// pad 7
// pad 8
// pad 9
// pad 10
// pad 11
// pad 12
// pad 13
// pad 14
// pad 15
// pad 16
// pad 17
export function insideA(x: number): number {
  if (x < 0) {
    return x;
  }
  if (x > 10) {
    return x;
  }
  return 0;
}
";
    ws.write("src/in_scope_ambig.ts", ts_in_scope_ambig);
    let rep_amb = ws.stream("=== src/in_scope_ambig.ts:L18-L26 ===\n<<<\n    ret x\n===\n    return x + 1;\n>>>\n");
    assert_eq!(rep_amb.exit_code, 2, "in-scope ambiguous Tier-9 MUST reject: {}", rep_amb.emitted_output);
    assert!(rep_amb.emitted_output.contains("Ambiguous"), "{}", rep_amb.emitted_output);
    assert_eq!(ws.read("src/in_scope_ambig.ts"), ts_in_scope_ambig);

    // 4. Hostile negative control: broken syntax inside scoped Tier-9 MUST reject via SyntaxFirewall
    let snap = ws.read("src/file.ts");
    let rep_fw = ws.stream("=== src/file.ts:L18-L35 ===\n<<<\n  ret result + 42\n===\n  return (result + ;\n>>>\n");
    assert_eq!(rep_fw.exit_code, 2, "broken syntax in scoped Tier-9 must fail");
    assert!(rep_fw.emitted_output.contains("SyntaxFirewall"), "expected SyntaxFirewall: {}", rep_fw.emitted_output);
    assert_eq!(ws.read("src/file.ts"), snap);
}

// ───────────────────────────── Bug #3: Unclosed hunk leaking `===` ─────────────────────────────

#[test]
fn s29_bug3_unclosed_hunk_stray_equals_fails_as_malformed_hunk_before_firewall() {
    let ws = Ws::new("bug3_stray_eq");
    let ts_src = "\
export function alpha(): number {
  return 1;
}

export function beta(): number {
  return 2;
}
";
    ws.write("src/app.ts", ts_src);

    // 1. Exact `1f86c7a1` repro: missing `>>>` and `<<<` between two hunks -> stray `===` inside replacement!
    let stray_mid = concat!(
        "=== src/app.ts ===\n",
        "<<<\n",
        "export function alpha(): number {\n  return 1;\n}\n",
        "===\n",
        "export function alpha(): number {\n  return 10;\n}\n",
        "export function beta(): number {\n  return 2;\n}\n",
        "===\n",
        "export function beta(): number {\n  return 20;\n}\n",
        ">>>\n",
    );
    let rep1 = ws.stream(stray_mid);
    assert_eq!(rep1.exit_code, 2, "stray === must fail: {}", rep1.emitted_output);
    assert!(
        rep1.emitted_output.contains("Malformed hunk"),
        "must report Malformed hunk BEFORE SyntaxFirewall, got:\n{}",
        rep1.emitted_output
    );
    assert!(
        !rep1.emitted_output.contains("SyntaxFirewall"),
        "must NOT leak === into SyntaxFirewall, got:\n{}",
        rep1.emitted_output
    );
    assert!(rep1.emitted_output.contains(">>>"), "must include closing >>> hint:\n{}", rep1.emitted_output);
    assert_eq!(ws.read("src/app.ts"), ts_src, "disk file must stay byte-untouched");

    // 2. Stray `===` immediately before `>>>` in code file MUST also report Malformed hunk
    let stray_before_gt = concat!(
        "=== src/app.ts ===\n",
        "<<<\n",
        "  return 1;\n",
        "===\n",
        "  return 10;\n",
        "===\n",
        ">>>\n",
    );
    let rep2 = ws.stream(stray_before_gt);
    assert_eq!(rep2.exit_code, 2, "stray === before >>> must fail: {}", rep2.emitted_output);
    assert!(rep2.emitted_output.contains("Malformed hunk"), "{}", rep2.emitted_output);
    assert!(!rep2.emitted_output.contains("SyntaxFirewall"), "{}", rep2.emitted_output);
    assert_eq!(ws.read("src/app.ts"), ts_src);

    // 3. Positive control: legitimate Markdown Setext `===` underline inside hunk replacement STILL succeeds!
    ws.write("docs/guide.md", "Old Title\n---\n\nBody text.\n");
    let md_setext = concat!(
        "=== docs/guide.md ===\n",
        "<<<\n",
        "Old Title\n",
        "---\n",
        "===\n",
        "New Title\n",
        "===\n",
        ">>>\n",
    );
    let rep_md = ws.stream(md_setext);
    assert_eq!(rep_md.exit_code, 0, "Markdown Setext === must still succeed: {}", rep_md.emitted_output);
    assert!(ws.read("docs/guide.md").contains("New Title\n==="));
}

// ───────────────────────────── Bug #4: Malformed header partial commit ─────────────────────────────

#[test]
fn s29_bug4_malformed_header_partial_commits_valid_files_2_of_3() {
    let ws = Ws::new("bug4_partial_hdr");
    ws.write("static/style.css", "body { color: black; }\n");
    ws.write("src/a.rs", "pub fn a() -> i32 { 1 }\n");
    ws.write("src/b.rs", "pub fn b() -> i32 { 2 }\n");

    // 1. Malformed unclosed header FIRST + 2 valid files -> Exit 1, PARTIAL 2/3 written!
    let batch_start = concat!(
        "=== static/style.css:<<<\n",
        "body { color: red; }\n",
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 { 10 }\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 { 20 }\n",
    );
    let rep1 = ws.stream(batch_start);
    assert_eq!(rep1.exit_code, 1, "expected PARTIAL exit 1: {}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("PARTIAL 2/3 written"), "{}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("OK src/a.rs") && rep1.emitted_output.contains("OK src/b.rs"), "{}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("ERR static/style.css:"), "{}", rep1.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 { 10 }\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 { 20 }\n");
    assert_eq!(ws.read("static/style.css"), "body { color: black; }\n");

    // 2. Malformed header in MIDDLE -> body after malformed header MUST NOT leak into preceding `src/a.rs`!
    let batch_mid = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 { 11 }\n",
        "=== static/style.css:<<<\n",
        "body { color: green; }\n",
        "===\n",
        "body { color: blue; }\n",
        ">>>\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 { 21 }\n",
    );
    let rep2 = ws.stream_opts(batch_mid, true);
    assert_eq!(rep2.exit_code, 1, "expected PARTIAL exit 1: {}", rep2.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 { 11 }\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 { 21 }\n");
    assert_eq!(ws.read("static/style.css"), "body { color: black; }\n");
    assert!(rep2.emitted_output.contains("\"writtenFiles\"") && rep2.emitted_output.contains("\"failedFiles\""), "{}", rep2.emitted_output);

    // 3. Empty malformed header (`=== ===`) + legacy modifier header (`=== static/style.css --delete ===`) + 2 valid files -> PARTIAL 2/3!
    let batch_empty_hdr = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 { 12 }\n",
        "=== ===\n",
        "body { color: purple; }\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 { 22 }\n",
    );
    let rep3 = ws.stream(batch_empty_hdr);
    assert_eq!(rep3.exit_code, 1, "expected PARTIAL exit 1: {}", rep3.emitted_output);
    assert!(rep3.emitted_output.contains("PARTIAL 2/3 written"), "{}", rep3.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 { 12 }\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 { 22 }\n");

    let batch_legacy_hdr = concat!(
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 { 13 }\n",
        "=== static/style.css --delete ===\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 { 23 }\n",
    );
    let rep3b = ws.stream(batch_legacy_hdr);
    assert_eq!(rep3b.exit_code, 1, "expected PARTIAL exit 1 on legacy header: {}", rep3b.emitted_output);
    assert!(rep3b.emitted_output.contains("PARTIAL 2/3 written"), "{}", rep3b.emitted_output);
    assert_eq!(ws.read("src/a.rs"), "pub fn a() -> i32 { 13 }\n");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 { 23 }\n");

    // 4. Hostile: malformed header targeting SAME file as valid section MUST NOT half-commit that file!
    let a_snap = ws.read("src/a.rs");
    let same_file_bad = concat!(
        "=== src/a.rs:<<<\n",
        "broken\n",
        "=== src/a.rs:a ===\n",
        "pub fn a() -> i32 { 999 }\n",
        "=== src/b.rs:b ===\n",
        "pub fn b() -> i32 { 24 }\n",
    );
    let rep4 = ws.stream(same_file_bad);
    assert_eq!(rep4.exit_code, 1, "expected PARTIAL exit 1: {}", rep4.emitted_output);
    assert_eq!(ws.read("src/a.rs"), a_snap, "same-file malformed header must keep src/a.rs untouched");
    assert_eq!(ws.read("src/b.rs"), "pub fn b() -> i32 { 24 }\n");

    // 5a. Hostile: malformed header + syntax-broken valid file -> 0 written, Exit 2!
    let none_ok = concat!(
        "=== static/style.css:<<<\n",
        "body { color: pink; }\n",
        "=== src/a.rs:a ===\n",
        "pub fn a( -> {\n",
    );
    let rep5a = ws.stream(none_ok);
    assert_eq!(rep5a.exit_code, 2, "0/2 written must exit 2: {}", rep5a.emitted_output);
    assert_eq!(ws.read("src/a.rs"), a_snap);
    assert_eq!(ws.read("static/style.css"), "body { color: black; }\n");

    // 5b. Hostile: all-malformed batch (zero valid headers) -> non-zero exit, disk untouched
    let all_bad = "=== static/style.css:<<<\nbody { color: pink; }\n";
    let rep5b = ws.stream(all_bad);
    assert_ne!(rep5b.exit_code, 0, "all-malformed must fail: {}", rep5b.emitted_output);
    assert!(rep5b.emitted_output.contains("ERR static/style.css:1:1"), "{}", rep5b.emitted_output);
    assert_eq!(ws.read("static/style.css"), "body { color: black; }\n");
}

// ───────────────────────────── Bug #5: Hook `$f` / loop passthrough ─────────────────────────────

#[test]
fn s29_bug5_hook_never_literalizes_shell_variables_or_loops_while_preserving_guards() {
    let ws = Ws::new("bug5_hook_vars");
    let mut big = String::new();
    for i in 1..=160 {
        big.push_str(&format!("pub fn alpha_{i}() -> usize {{ {i} }}\n"));
    }
    ws.write("src/a.rs", &big);
    ws.write("src/b.rs", "pub fn beta() -> usize { 2 }\n");
    ws.write("list.txt", "src/a.rs\nsrc/b.rs\n");

    // 1. Shell loops, xargs, and unexpanded variables MUST pass through cleanly (NEVER literalize `'$f'`)
    let passthrough_cmds = [
        "for f in src/a.rs src/b.rs; do grep -n alpha_1 \"$f\"; done",
        "for f in src/a.rs src/b.rs; do\n  grep -n alpha_1 \"$f\"\ndone",
        "for f in src/a.rs src/b.rs; do echo \"$f\"; grep -n alpha_1 \"$f\"; done",
        "while read -r f; do cat \"$f\"; done < list.txt",
        "while read -r f; do\n  cat \"$f\"\ndone < list.txt",
        "find src -name '*.rs' | xargs grep alpha_1",
        "cat \"${FILE}\"",
        "cat \"$f\"",
        "sed -n '1,10p' \"$f\"",
        "sed -n '1,150p' \"$f\"",
        "head -n 150 \"$f\"",
        "cat \"$f\" | head -n 150",
        "grep \"$PAT\" src/a.rs",
        "cat $(echo src/a.rs)",
        "cat `echo src/a.rs`",
    ];
    for cmd in passthrough_cmds {
        let res = ws.run_hook(cmd);
        assert_eq!(agy_decision(&res), Some("allow"), "expected allow for `{cmd}`: {res:?}");
        assert_eq!(
            agy_overwrite(&res),
            None,
            "hook MUST NOT rewrite/literalize `{cmd}`, got: {:?}",
            agy_overwrite(&res)
        );
    }

    // 2. Positive controls: static literal paths (and regex end-of-line `$`) STILL rewrite!
    for (cmd, expected) in [
        ("cat src/a.rs", "AICE_HOOK_ROUTED=1 aice read --full src/a.rs"),
        ("grep alpha_1 src/a.rs", "AICE_HOOK_ROUTED=1 aice search alpha_1 src/a.rs"),
        ("grep 'alpha_1$' src/a.rs", "AICE_HOOK_ROUTED=1 aice search 'alpha_1$' src/a.rs"),
        ("sed -n '1,120p' src/a.rs", "AICE_HOOK_ROUTED=1 aice read src/a.rs:L1-L120"),
    ] {
        let res = ws.run_hook(cmd);
        assert_eq!(agy_decision(&res), Some("allow"), "for `{cmd}`");
        assert_eq!(agy_overwrite(&res), Some(expected), "static read must still rewrite `{cmd}`");
    }

    // 3. Hostile negative controls: governed shell WRITES inside loops/conditions MUST STILL BE DENIED!
    for bad_write in [
        "for f in src/a.rs; do\n  sed -i 's/1/2/' \"$f\"\ndone",
        "for f in src/*.rs; do sed -i \"s/1/2/\" \"$f\"; done",
        "for f in src/a.rs; do echo hacked > src/a.rs; done",
        "if true; then echo hi > src/a.rs; fi",
        "if true; then sed -i \"s/1/2/\" src/a.rs; fi",
        "if false; then echo ok; else sed -i \"s/1/2/\" src/a.rs; fi",
        "if false; then echo ok; elif sed -i \"s/1/2/\" src/a.rs; then echo ok; fi",
        "if sed -i \"s/1/2/\" src/a.rs; then echo ok; fi",
        "for f in src/*.rs; do (sed -i \"s/1/2/\" \"$f\"); done",
        "! sed -i \"s/1/2/\" src/a.rs",
        "echo hacked > \"${FILE}\"",
    ] {
        let res = ws.run_hook(bad_write);
        assert_eq!(
            agy_decision(&res),
            Some("deny"),
            "governed shell write MUST STILL BE DENIED for `{bad_write}`: {res:?}"
        );
    }

    // 4. Single-line read-only loops/conditions/negations MUST pass through cleanly (NOT rewritten!)
    for ro_ctrl in [
        "for f in src/*.rs; do grep \"foo\" \"$f\"; done",
        "if true; then cat src/a.rs; fi",
        "if true; then bash -c 'cat src/a.rs'; fi",
        "! cat src/a.rs",
    ] {
        let res = ws.run_hook(ro_ctrl);
        assert_eq!(agy_decision(&res), Some("allow"), "read-only control flow must allow `{ro_ctrl}`: {res:?}");
        assert_eq!(
            agy_overwrite(&res),
            None,
            "read-only control flow must NOT rewrite `{ro_ctrl}`, got: {:?}",
            agy_overwrite(&res)
        );
    }
}

// ───────────────────────────── Bug #6: Schemas, install.sh & Doctor diagnostics ─────────────────────────────

#[test]
fn s29_bug6_instructions_install_sh_and_doctor_external_rule_diagnostics() {
    // 1. instructions.md accurately states zero-config global opt-out default; schema stays 659B byte-exact
    let rendered = render_mcp_schema_files();
    let inst = rendered
        .iter()
        .find(|(n, _)| *n == "instructions.md")
        .map(|(_, b)| b.as_str())
        .expect("instructions.md");
    assert!(
        inst.contains("Active globally by default") && inst.contains("{\"enabled\": false}"),
        "stale Gate wording in instructions.md:\n{inst}"
    );
    assert!(
        !inst.contains("Enforced via `aice.config.json`"),
        "old opt-in Gate text still present:\n{inst}"
    );
    let tools_json = build_tools_list_result()
        .as_object()
        .unwrap()
        .get("tools")
        .unwrap()
        .to_compact_string();
    assert_eq!(tools_json, aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON);

    // 2. install.sh aligns with Rule 10 --hook=off default (does not tell user "Enable ... active hook")
    let install = fs::read_to_string(workspace_root().join("install.sh")).expect("read install.sh");
    assert!(
        !install.contains("Enable opt-in PreToolUse active hook:"),
        "install.sh must not imperatively instruct enabling active hook"
    );
    assert!(
        install.contains("--hook=off") && install.contains("Rule 10"),
        "install.sh must state Rule 10 --hook=off default"
    );

    // 3. `aice doctor --json` detects conflicting context-economics.md + dead view-file-guard (read-only, exit 0)
    let ws = Ws::new("bug6_doctor_ext");
    fs::create_dir_all(ws.home.join(".gemini/config/rules")).unwrap();
    fs::write(
        ws.home.join(".gemini/settings.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    fs::write(
        ws.home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    fs::write(ws.home.join(".gemini/GEMINI.md"), format!("{GLOBAL_GEMINI_RULES_MARKDOWN}\n")).unwrap();

    let run_doc = || -> JsonValue {
        let out = Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(["doctor", "--json"])
            .current_dir(&ws.repo)
            .env("HOME", &ws.home)
            .env("AICE_HOME", ws.home.join(".aice"))
            .env("AICE_AGENT_HOME", &ws.home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run doctor");
        assert_eq!(out.status.code(), Some(0), "doctor must remain non-blocking exit 0");
        parse_json(&String::from_utf8_lossy(&out.stdout)).expect("valid doctor json")
    };
    let get_agent_setup = |doc: &JsonValue| {
        doc.as_object()
            .unwrap()
            .get("checks")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find_map(|c| {
                let o = c.as_object()?;
                (o.get("id").and_then(JsonValue::as_str) == Some("agent_setup")).then(|| o.clone())
            })
            .unwrap()
    };

    // 3a. Clean home (benign context-economics with words like target/args/pdf + disabled view-file-guard) -> PASS
    fs::write(
        ws.home.join(".gemini/config/rules/context-economics.md"),
        "# Notes\nCheck target args and pdf files.\n```sh\nrg foo\nfd bar\nview_file baz\n```\n",
    )
    .unwrap();
    fs::write(
        ws.home.join(".gemini/config/hooks.json"),
        "{\"view-file-guard\":{\"enabled\":false,\"PreToolUse\":[{\"matcher\":\"view_file\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 vfg.py\"}]}]}}\n",
    )
    .unwrap();
    let clean_chk = get_agent_setup(&run_doc());
    let clean_sum = clean_chk.get("summary").and_then(JsonValue::as_str).unwrap_or("");
    assert!(!clean_sum.contains("context-economics.md"), "benign/fenced rule falsely warned: {clean_sum}");
    assert!(!clean_sum.contains("view-file-guard"), "disabled view-file-guard falsely warned: {clean_sum}");

    // 3b. Active conflicting context-economics.md (rg/fd/view_file) + active dead view-file-guard -> advisory WARN
    let ce_path = ws.home.join(".gemini/config/rules/context-economics.md");
    let hooks_path = ws.home.join(".gemini/config/hooks.json");
    let ce_body = "# Context Economics\nAlways search with `rg` and list with `fd`; inspect via `view_file`.\n";
    let hooks_body = r#"{
  "view-file-guard": {
    "PreToolUse": [
      {
        "matcher": "view_file",
        "hooks": [
          {"type": "command", "command": "python3 ~/.gemini/hooks/view-file-guard.py"}
        ]
      }
    ]
  }
}
"#;
    fs::write(&ce_path, ce_body).unwrap();
    fs::write(&hooks_path, hooks_body).unwrap();
    let doc = run_doc();
    // Strictly read-only: doctor must never mutate user files!
    assert_eq!(fs::read_to_string(&ce_path).unwrap(), ce_body);
    assert_eq!(fs::read_to_string(&hooks_path).unwrap(), hooks_body);

    let warn_chk = get_agent_setup(&doc);
    assert_eq!(warn_chk.get("status").and_then(JsonValue::as_str), Some("WARN"), "{warn_chk:?}");
    let warn_sum = warn_chk.get("summary").and_then(JsonValue::as_str).unwrap_or("");
    assert!(
        warn_sum.contains("context-economics.md")
            && warn_sum.contains("rg")
            && warn_sum.contains("fd")
            && warn_sum.contains("view_file"),
        "expected context-economics.md advisory warning: {warn_sum}"
    );
    assert!(
        warn_sum.contains("view-file-guard"),
        "expected dead view-file-guard advisory warning: {warn_sum}"
    );
}
