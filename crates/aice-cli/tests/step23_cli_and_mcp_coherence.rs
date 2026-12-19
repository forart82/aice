//! Step 23_02 RED->GREEN tests:
//! 1. Rule 02: explicit `--manifest` rejection with piped heredoc / `aice_splice` remediation hint.
//! 2. MCP `server/discover` optional probe returns JSON-RPC `-32601` without polluting `errors.jsonl`,
//!    while preserving 2-tool `659B` canonical schema and strict `-32602` on unknown tool args.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_cli::cmd_write::parse_write_args_with_stdin;
use aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON;
use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s23_cli_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn aice_bin() -> &'static str {
    env!("CARGO_BIN_EXE_aice")
}

fn run_mcp(cwd: &Path, requests: &[&str], env_vars: &[(&str, &str)]) -> (i32, Vec<JsonValue>) {
    let mut cmd = Command::new(aice_bin());
    cmd.arg("mcp")
        .current_dir(cwd)
        .env("HOME", cwd.join(".aice_test_home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env_vars {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn aice mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in requests {
            writeln!(stdin, "{req}").unwrap();
        }
    }
    let out = child.wait_with_output().expect("wait aice mcp");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let frames: Vec<JsonValue> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| parse_json(l).expect("valid jsonrpc frame"))
        .collect();
    (out.status.code().unwrap_or(-1), frames)
}

#[test]
fn s23_splice_rejects_manifest_with_remediation_hint() {
    let cwd = Path::new(".");
    for argv in [&["--manifest", "plan.json"][..], &["--manifest=plan.json"][..]] {
        let err = parse_write_args_with_stdin(&svec(argv), cwd, || Ok(String::new())).unwrap_err();
        let msg = format!("{err:?}");
        assert!(msg.contains("--manifest"), "must name --manifest: {msg}");
        assert!(
            msg.contains("<<<") && msg.contains("===") && msg.contains(">>>"),
            "must direct user to piped heredoc `<<< old === new >>>`: {msg}"
        );
        assert!(
            msg.contains("aice_splice"),
            "must mention MCP `aice_splice`: {msg}"
        );
    }
}

#[test]
fn s23_mcp_server_discover_is_silent_in_error_log_while_preserving_surface_lock() {
    let dir = TempDir::new("discover");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/a.rs", "pub fn ok() -> i32 { 1 }\n");

    let tel_path = dir.path().join("tel/gains.jsonl");
    let err_path = dir.path().join("tel/errors.jsonl");
    let tel_str = tel_path.to_string_lossy().into_owned();

    // 1. `server/discover` probe alone -> JSON-RPC -32601 response, ZERO errors.jsonl noise.
    let (code, frames) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"server/discover"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(code, 0);
    assert_eq!(frames.len(), 2);
    let err_code = frames[0]
        .as_object()
        .and_then(|o| o.get("error"))
        .and_then(JsonValue::as_object)
        .and_then(|e| e.get("code"))
        .and_then(JsonValue::as_i64);
    assert_eq!(err_code, Some(-32601), "server/discover must still reply -32601: {:?}", frames[0]);
    assert!(
        !err_path.exists() || fs::read_to_string(&err_path).unwrap_or_default().trim().is_empty(),
        "server/discover MUST NOT pollute errors.jsonl"
    );

    // 2. Canonical 2-tool 659B surface lock unchanged
    assert_eq!(CANONICAL_MCP_TOOLS_JSON.len(), 659);
    let tools = frames[1]
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("tools"))
        .expect("tools array");
    assert_eq!(tools.to_compact_string().len(), 659);

    // 3. Negative gate: genuine unknown method & unknown tool arg STILL return -32601/-32602 AND log to errors.jsonl
    let (code2, frames2) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":3,"method":"bogus/method"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/a.rs"],"unknown_key":1}}}"#,
        ],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(code2, 0);
    assert_eq!(frames2.len(), 2);
    let c3 = frames2[0].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object).and_then(|e| e.get("code")).and_then(JsonValue::as_i64);
    let c4 = frames2[1].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object).and_then(|e| e.get("code")).and_then(JsonValue::as_i64);
    assert_eq!(c3, Some(-32601));
    assert_eq!(c4, Some(-32602));
    let errs = fs::read_to_string(&err_path).expect("genuine errors must log to errors.jsonl");
    assert!(errs.contains("bogus/method"), "genuine unknown method must log: {errs}");
    assert!(!errs.contains("server/discover"), "server/discover must never appear in errors.jsonl: {errs}");
}

#[test]
fn s23_mcp_unknown_arg_hints_for_raw_and_nested_wrapper_keys() {
    let dir = TempDir::new("mcp_hints");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/a.rs", "pub fn ok() -> i32 { 1 }\n");

    let (code, frames) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.rs","raw":true}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"ServerName":"aice","ToolName":"aice_splice","filePath":"src/a.rs"}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0);
    assert_eq!(frames.len(), 2);

    let err1 = frames[0].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object).unwrap();
    assert_eq!(err1.get("code").and_then(JsonValue::as_i64), Some(-32602));
    let msg1 = err1.get("message").and_then(JsonValue::as_str).unwrap();
    assert!(
        msg1.contains("omit \"raw\""),
        "aice_read raw=true hint must direct to omit \"raw\": {msg1}"
    );

    let err2 = frames[1].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object).unwrap();
    assert_eq!(err2.get("code").and_then(JsonValue::as_i64), Some(-32602));
    let msg2 = err2.get("message").and_then(JsonValue::as_str).unwrap();
    assert!(
        msg2.contains("do NOT wrap in ServerName/ToolName/Arguments")
            && msg2.contains("{\"code\":\"=path\\n...\"}"),
        "aice_splice nested ServerName/ToolName hint missing: {msg2}"
    );
    assert_eq!(CANONICAL_MCP_TOOLS_JSON.len(), 659);
}

#[test]
fn s23_mcp_splice_missing_target_and_bare_delete_emit_mcp_accurate_errors() {
    let dir = TempDir::new("mcp_splice_ux");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/a.rs", "pub fn keep() -> i32 { 1 }\n");

    let (code, frames) = run_mcp(
        dir.path(),
        &[
            // 1. Missing filePath & non-heredoc code: must emit MCP-accurate -32602 without leaking CLI flags
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":"<<<\nold\n===\nnew\n>>>"}}}"#,
            // 2. Bare delete: true without symbol/selector: must reject -32602 with MCP-accurate hint & preserve disk
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","delete":true}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0);
    assert_eq!(frames.len(), 2);

    let err1 = frames[0].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object)
        .expect("missing filePath + non-heredoc code must return -32602 JSON-RPC error");
    assert_eq!(err1.get("code").and_then(JsonValue::as_i64), Some(-32602));
    let msg1 = err1.get("message").and_then(JsonValue::as_str).unwrap();
    assert!(msg1.contains("\"filePath\"") && msg1.contains("=== <file> ==="), "unexpected msg1: {msg1}");
    for leaked in ["--batch", "--edits", "--code"] {
        assert!(!msg1.contains(leaked), "MCP error leaked CLI flag {leaked}: {msg1}");
    }

    let err2 = frames[1].as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object)
        .expect("bare delete:true without symbol must return -32602 JSON-RPC error");
    assert_eq!(err2.get("code").and_then(JsonValue::as_i64), Some(-32602));
    let msg2 = err2.get("message").and_then(JsonValue::as_str).unwrap();
    assert!(
        msg2.contains("\"delete\": true") && msg2.contains("\"symbol\"") && msg2.contains(":Lstart-Lend") && msg2.contains(":delete --force ==="),
        "unexpected msg2: {msg2}"
    );
    assert_eq!(fs::read_to_string(dir.path().join("src/a.rs")).unwrap(), "pub fn keep() -> i32 { 1 }\n");

    // 3. Positive control: whole-file truncate via heredoc `:delete --force` still succeeds cleanly
    let (code3, frames3) = run_mcp(
        dir.path(),
        &[r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":"=== src/a.rs:delete --force ===\n"}}}"#],
        &[],
    );
    assert_eq!(code3, 0);
    assert!(frames3[0].as_object().and_then(|o| o.get("error")).is_none(), "unexpected error: {:?}", frames3[0]);
    assert_eq!(fs::read_to_string(dir.path().join("src/a.rs")).unwrap(), "");
    assert_eq!(CANONICAL_MCP_TOOLS_JSON.len(), 659);
}
