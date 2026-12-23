//! Step 33_03: Red -> Green -> Refactor real-data & adversarial TDD suite
//! covering CLI `aice search` leading-dash quoted patterns, MCP `pattern`/`patch`
//! safe non-conflicting aliases, strict `-32602` negative gates, and `659B` schema lock.
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_pipeline::{build_tools_list_result, render_mcp_schema_files};
use aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Ws {
    base: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    tel: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "aice_s33_cli_mcp_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let home = base.join("home");
        let tel = base.join("tel");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&tel).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let repo = base.join("repo");
        let home = base.join("home");
        let tel = base.join("tel");
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { base, repo, home, tel }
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

    fn run_cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .output()
            .expect("run aice cli")
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().unwrap();
            for line in reqs {
                writeln!(stdin, "{line}").unwrap();
            }
        }
        let out = child.wait_with_output().expect("wait aice mcp");
        assert_eq!(
            out.status.code(),
            Some(0),
            "aice mcp exited non-zero: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| parse_json(l).unwrap_or_else(|e| panic!("invalid JSON line {l:?}: {e}")))
            .collect()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn rpc_err(frame: &JsonValue) -> Option<(i64, String)> {
    let err = frame.as_object()?.get("error")?.as_object()?;
    let code = err.get("code")?.as_i64()?;
    let msg = err.get("message")?.as_str()?.to_string();
    Some((code, msg))
}

fn resp_text(frame: &JsonValue) -> String {
    frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|a| a.first())
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string()
}

fn resp_is_tool_error(frame: &JsonValue) -> bool {
    frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
}

#[test]
fn s33_01_cli_search_leading_dash_quoted_patterns_and_negative_gates() {
    let ws = Ws::new("search_dash");
    ws.write(
        "crates/demo/src/lib.rs",
        concat!(
            "// usage: aice read --search <pat> crates/\n",
            "pub const FLAG_CHAIN: &str = \"--chain\";\n",
            "pub const OPT_VAL: &str = \"--opt-extra\";\n",
            "pub const NEG_NUM: &str = \"-42\";\n",
            "pub const ALPHA_DASH: &str = \"-alpha\";\n",
            "pub const BOGUS_LIT: &str = \"--bogus\";\n",
            "// - item bullet\n",
            "pub fn foo() -> i32 { 1 }\n",
        ),
    );

    // 1. Exact #4 #15/#18 repro: quoted leading-dash pattern with whitespace
    let r1 = ws.run_cli(&["search", "--search <pat>", "crates/"]);
    assert_eq!(
        r1.status.code(),
        Some(0),
        "whitespace leading-dash pattern must succeed, stderr={}",
        String::from_utf8_lossy(&r1.stderr)
    );
    let out1 = String::from_utf8_lossy(&r1.stdout);
    assert!(out1.contains("--search <pat>"), "out1={out1}");

    // 2. Leading-dash regex metachar patterns (|, (), [], .*, \s)
    for (pat, expect_hit) in [
        ("--chain|foo", "FLAG_CHAIN"),
        ("-(alpha|beta)", "ALPHA_DASH"),
        ("-[0-9]+", "NEG_NUM"),
        ("--opt.*", "OPT_VAL"),
        (r"-\s+item", "item bullet"),
    ] {
        let r = ws.run_cli(&["search", pat, "crates/"]);
        assert_eq!(
            r.status.code(),
            Some(0),
            "leading-dash regex '{pat}' must succeed, stderr={}",
            String::from_utf8_lossy(&r.stderr)
        );
        let out = String::from_utf8_lossy(&r.stdout);
        assert!(out.contains(expect_hit), "pat={pat} out={out}");
    }

    // 3. Valid flag before leading-dash quoted pattern
    let r_ic = ws.run_cli(&["search", "-i", "--SEARCH <PAT>", "crates/"]);
    assert_eq!(
        r_ic.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&r_ic.stderr)
    );
    assert!(String::from_utf8_lossy(&r_ic.stdout).contains("--search <pat>"));

    // 4. Explicit `--` separator still works for plain single-token leading-dash literals
    let r_dd = ws.run_cli(&["search", "--", "--bogus", "crates/"]);
    assert_eq!(
        r_dd.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&r_dd.stderr)
    );
    assert!(String::from_utf8_lossy(&r_dd.stdout).contains("BOGUS_LIT"));

    // 5. Hostile adversarial negative gates: single-token unknown flags (incl. --glob=*.rs / --include=*.ts) MUST STILL FAIL
    for bad_flag in [
        "--bogus",
        "--unknown-flag",
        "--search-only",
        "-z",
        "--foo=bar",
        "--glob=*.rs",
        "--include=*.ts",
        "--exclude-dir=target/*",
    ] {
        let r_bad = ws.run_cli(&["search", bad_flag, "crates/"]);
        assert_eq!(
            r_bad.status.code(),
            Some(1),
            "unknown flag '{bad_flag}' must fail, stdout={}",
            String::from_utf8_lossy(&r_bad.stdout)
        );
        let err = String::from_utf8_lossy(&r_bad.stderr);
        assert!(
            err.contains("unknown option")
                && err.contains(bad_flag)
                && err.contains("Use '--' before patterns starting with '-'"),
            "bad_flag={bad_flag} err={err}"
        );
    }

    // 5b. Multi-arg unknown `--glob=*.rs foo crates/` must fail as unknown option (never swallow `--glob=*.rs` as pattern)
    let r_glob_eq = ws.run_cli(&["search", "--glob=*.rs", "foo", "crates/"]);
    assert_eq!(r_glob_eq.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&r_glob_eq.stderr).contains("unknown option '--glob=*.rs'"));

    // 6. Missing value for recognized `--search` flag MUST fail
    let r_missing = ws.run_cli(&["search", "--search"]);
    assert_eq!(r_missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&r_missing.stderr).contains("missing value"));

    // 7. Leading-dash whitespace/regex arg AFTER pattern is already set MUST STILL FAIL
    for args in [
        &["search", "foo", "--bar baz", "crates/"][..],
        &["search", "-e", "foo", "--bar|baz", "crates/"][..],
    ] {
        let r_late = ws.run_cli(args);
        assert_eq!(
            r_late.status.code(),
            Some(1),
            "late unknown option {args:?} must fail, stdout={}",
            String::from_utf8_lossy(&r_late.stdout)
        );
        assert!(String::from_utf8_lossy(&r_late.stderr).contains("unknown option"));
    }
}

#[test]
fn s33_02_mcp_read_pattern_alias_and_strict_negative_gates() {
    let ws = Ws::new("mcp_read_pattern");
    ws.write("src/a.rs", "pub fn breathe_calm() -> i32 { 1 }\npub fn alpha() -> i32 { 2 }\n");
    ws.write("src/b.py", "def breathe_py():\n    return 3\n");

    let frames = ws.run_mcp(&[
        // 0: Exact #4 #23 repro: unambiguous alias "pattern" -> "search"
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"(?i)(breathe|alpha)"}}}"#,
        // 1: "pattern" combined with "paths" + "glob"
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"breathe","paths":["src/"],"glob":"*.rs"}}}"#,
        // 2: "pattern" + line-ranged path (strips line range like "search")
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"alpha","path":"src/a.rs:L1-L1"}}}"#,
        // 3: Conflict: BOTH "pattern" and "search" MUST fail -32602
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"alpha","search":"breathe"}}}"#,
        // 4: Conflict even when "search" is empty/null
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"alpha","search":null}}}"#,
        // 5: Wrong type for "pattern"
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":123}}}"#,
        // 6..9: Genuinely unknown/ambiguous keys MUST still fail -32602
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"command":"rg alpha"}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"file":"src/a.rs"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"query":"alpha"}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_read","arguments":{"bogus":true}}}"#,
        // 10: Legacy "mode" + "pattern" MUST still fail -32602 ("mode" is unknown)
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_read","arguments":{"mode":"search","pattern":"alpha"}}}"#,
        // 11: "pattern" inside paths[] object MUST still fail -32602
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":[{"path":"src/a.rs","pattern":"alpha"}]}}}"#,
    ]);
    assert_eq!(frames.len(), 12);

    // Positive controls (0..=2)
    for (idx, frame) in frames.iter().enumerate().take(3) {
        assert!(rpc_err(frame).is_none(), "frames[{idx}] unexpected RPC err: {frame:?}");
        assert!(!resp_is_tool_error(frame), "frames[{idx}] tool err: {frame:?}");
    }
    let t0 = resp_text(&frames[0]);
    assert!(t0.contains("breathe_calm") && t0.contains("alpha"), "t0={t0}");
    let t1 = resp_text(&frames[1]);
    assert!(t1.contains("breathe_calm") && !t1.contains("breathe_py"), "t1={t1}");
    let t2 = resp_text(&frames[2]);
    assert!(t2.contains("alpha"), "t2={t2}");

    // Negative gates (3..=11): ALL MUST fail -32602 with canonical 6 valid keys
    let valid_keys = "Valid keys: path, paths, search, glob, lines, symbol.";
    for (idx, frame) in frames.iter().enumerate().skip(3) {
        let (code, msg) = rpc_err(frame)
            .unwrap_or_else(|| panic!("frames[{idx}] must return -32602: {frame:?}"));
        assert_eq!(code, -32602, "frames[{idx}] code={code} msg={msg}");
        assert!(msg.contains(valid_keys), "frames[{idx}] missing valid keys: {msg}");
    }
    assert!(rpc_err(&frames[3]).unwrap().1.contains("cannot combine 'search' and 'pattern'"));
    assert!(rpc_err(&frames[4]).unwrap().1.contains("cannot combine 'search' and 'pattern'"));
    assert!(rpc_err(&frames[5]).unwrap().1.contains("Expected string for 'pattern'"));
    assert!(rpc_err(&frames[7]).unwrap().1.contains("use 'path'"));
    assert!(rpc_err(&frames[8]).unwrap().1.contains("use 'search'"));
    assert!(rpc_err(&frames[10]).unwrap().1.contains("\"mode\""));
}

#[test]
fn s33_03_mcp_splice_patch_alias_and_strict_negative_gates() {
    let ws = Ws::new("mcp_splice_patch");
    ws.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\npub fn beta() -> i32 { 2 }\n");

    let frames = ws.run_mcp(&[
        // 0: Exact #4 #24 repro: "patch" with === file:overwrite ===
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"patch":"=== src/created.rs:overwrite ===\npub fn from_patch() -> i32 { 7 }\n"}}}"#,
        // 1: "patch" with <<< === >>> hunk edit
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"patch":"=== src/a.rs ===\n<<<\npub fn alpha() -> i32 { 1 }\n===\npub fn alpha() -> i32 { 42 }\n>>>"}}}"#,
        // 2: "patch" with filePath + symbol
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"beta","patch":"pub fn beta() -> i32 { 99 }"}}}"#,
        // 3: Conflict: BOTH "code" and "patch" MUST fail -32602
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","code":"pub fn alpha() -> i32 { 0 }","patch":"pub fn alpha() -> i32 { 0 }"}}}"#,
        // 4: Conflict even when "code" is null
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":null,"patch":"=== src/a.rs:overwrite ===\n"}}}"#,
        // 5: Conflict "patch" + "delete": true
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","patch":"pub fn alpha() -> i32 { 0 }","delete":true}}}"#,
        // 6: Wrong type for "patch"
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_splice","arguments":{"patch":99}}}"#,
        // 7..10: Genuinely unknown keys MUST still fail -32602
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_splice","arguments":{"command":"sed"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_splice","arguments":{"file":"src/a.rs","code":"pub fn alpha() -> i32 { 0 }"}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_splice","arguments":{"content":"=== src/a.rs ===\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_splice","arguments":{"bogus":1}}}"#,
    ]);
    assert_eq!(frames.len(), 11);

    for (idx, frame) in frames.iter().enumerate().take(3) {
        assert!(rpc_err(frame).is_none(), "frames[{idx}] unexpected RPC err: {frame:?}");
        assert!(!resp_is_tool_error(frame), "frames[{idx}] tool err: {frame:?}");
    }
    assert_eq!(ws.read("src/created.rs"), "pub fn from_patch() -> i32 { 7 }\n");
    assert_eq!(ws.read("src/a.rs"), "pub fn alpha() -> i32 { 42 }\npub fn beta() -> i32 { 99 }\n");

    let valid_keys = "Valid keys: code, filePath, symbol, delete, dryRun, diff.";
    for (idx, frame) in frames.iter().enumerate().skip(3) {
        let (code, msg) = rpc_err(frame)
            .unwrap_or_else(|| panic!("frames[{idx}] must return -32602: {frame:?}"));
        assert_eq!(code, -32602, "frames[{idx}] code={code} msg={msg}");
        assert!(msg.contains(valid_keys), "frames[{idx}] missing valid keys: {msg}");
    }
    assert!(rpc_err(&frames[3]).unwrap().1.contains("cannot combine 'code' and 'patch'"));
    assert!(rpc_err(&frames[4]).unwrap().1.contains("cannot combine 'code' and 'patch'"));
    assert!(rpc_err(&frames[5]).unwrap().1.contains("cannot combine 'code' and 'delete'"));
    assert!(rpc_err(&frames[6]).unwrap().1.contains("Expected string for 'patch'"));
    assert!(rpc_err(&frames[8]).unwrap().1.contains("use 'filePath'"));
    assert!(rpc_err(&frames[9]).unwrap().1.contains("use 'code'"));
}

#[test]
fn s33_04_mcp_schema_659b_lock_and_init_instructions_clarity() {
    let ws = Ws::new("mcp_schema_lock");
    let frames = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ]);
    assert_eq!(frames.len(), 2);

    // 1. InitializeResult.instructions states exact keys for both tools
    let init_instr = frames[0]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("instructions")
        .and_then(JsonValue::as_str)
        .unwrap();
    for kw in ["path", "paths", "search", "glob", "lines", "symbol", "code", "filePath"] {
        assert!(init_instr.contains(kw), "initialize instructions missing '{kw}': {init_instr}");
    }

    // 2. tools/list stays byte-exact with CANONICAL_MCP_TOOLS_JSON (659B) and exact 6+6 properties
    let tools = frames[1]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("tools")
        .unwrap();
    let compact = tools.to_compact_string();
    assert_eq!(compact.len(), 659);
    assert_eq!(compact, CANONICAL_MCP_TOOLS_JSON);
    assert_eq!(
        build_tools_list_result()
            .as_object()
            .unwrap()
            .get("tools")
            .unwrap()
            .to_compact_string(),
        CANONICAL_MCP_TOOLS_JSON
    );

    // 3. Rendered instructions.md stays within < 1600B and <= 30L with clear key roles
    let rendered = render_mcp_schema_files();
    let inst = rendered
        .iter()
        .find(|(name, _)| *name == "instructions.md")
        .map(|(_, body)| body.as_str())
        .expect("instructions.md");
    assert!(inst.len() < 1600, "instructions.md len {} >= 1600", inst.len());
    assert!(inst.lines().count() <= 30, "instructions.md lines {} > 30", inst.lines().count());
    assert!(inst.contains("`search` (regex)") && inst.contains("`code` (hunks/content)"));
}

#[test]
fn s33_05_mcp_splice_patch_cross_root_workspace_adoption() {
    let ws_a = Ws::new("mcp_patch_root_a");
    let ws_b = Ws::new("mcp_patch_root_b");
    let ws_dis = Ws::new("mcp_patch_root_dis");
    fs::write(ws_dis.repo.join("aice.config.json"), "{\"enabled\":false}\n").unwrap();

    let target_b = ws_b.repo.join("src/adopted.rs");
    let target_b_str = target_b.display().to_string();
    let target_b2 = ws_b.repo.join("src/adopted_from_dis.rs");
    let target_b2_str = target_b2.display().to_string();
    let target_dis = ws_dis.repo.join("src/blocked.rs");
    let target_dis_str = target_dis.display().to_string();

    // 1. Launch MCP in enabled repo_a, splice absolute path in enabled repo_b via "patch"
    let req_b = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"patch\":\"=== {target_b_str}:overwrite ===\\npub fn adopted() -> i32 {{ 77 }}\\n\"}}}}}}"
    );
    let req_dis = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"patch\":\"=== {target_dis_str}:overwrite ===\\npub fn nope() -> i32 {{ 0 }}\\n\"}}}}}}"
    );
    let frames = ws_a.run_mcp(&[&req_b, &req_dis]);
    assert_eq!(frames.len(), 2);
    assert!(rpc_err(&frames[0]).is_none(), "unexpected rpc err: {:?}", frames[0]);
    assert!(!resp_is_tool_error(&frames[0]), "cross-root patch failed: {:?}", frames[0]);
    assert_eq!(fs::read_to_string(&target_b).unwrap(), "pub fn adopted() -> i32 { 77 }\n");
    // Hostile negative gate: disabled repo_dis must remain blocked and untouched
    assert!(resp_is_tool_error(&frames[1]), "disabled target repo must be blocked: {:?}", frames[1]);
    assert!(!target_dis.exists(), "disabled target file must not be written");

    // 2. Launch MCP in disabled repo_dis, splice absolute path in enabled repo_b via "patch"
    let req_b2 = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"patch\":\"=== {target_b2_str}:overwrite ===\\npub fn from_dis() -> i32 {{ 88 }}\\n\"}}}}}}"
    );
    let frames2 = ws_dis.run_mcp(&[&req_b2]);
    assert_eq!(frames2.len(), 1);
    assert!(rpc_err(&frames2[0]).is_none(), "unexpected rpc err: {:?}", frames2[0]);
    assert!(!resp_is_tool_error(&frames2[0]), "disabled-a -> enabled-b patch failed: {:?}", frames2[0]);
    assert_eq!(fs::read_to_string(&target_b2).unwrap(), "pub fn from_dis() -> i32 { 88 }\n");
}
