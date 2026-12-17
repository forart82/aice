use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_mcp_ranges_{tag}_{}_{}",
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

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.0)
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
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#
            )
            .unwrap();
            for r in reqs {
                writeln!(stdin, "{r}").unwrap();
            }
        }
        let out = child.wait_with_output().expect("wait aice mcp");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.trim_start().starts_with('{'))
            .map(|l| parse_json(l).expect("valid json"))
            .skip(1)
            .collect()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn resp_text(msg: &JsonValue) -> String {
    msg.as_object()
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

fn has_rpc_error(msg: &JsonValue) -> bool {
    msg.as_object().is_some_and(|o| o.contains_key("error"))
        || msg
            .as_object()
            .and_then(|o| o.get("result"))
            .and_then(JsonValue::as_object)
            .and_then(|r| r.get("isError"))
            .and_then(JsonValue::as_bool)
            == Some(true)
}

#[test]
fn mcp_read_supports_lines_string_array_start_end_and_ranges_objects() {
    let ws = TempWs::new("lines_ranges");
    let mut big = String::new();
    for i in 1..=150 {
        big.push_str(&format!("export function fn_{i}() {{ return {i}; }}\n"));
    }
    ws.write("src/big.js", &big);

    let msgs = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/big.js"],"lines":"10-14"}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/big.js"],"lines":[108,112]}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/big.js:L1-L3","src/big.js:L148-L150"]}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/big.js","lines":"20-22"}}}"#,
        // Pruned legacy keys MUST fail cleanly with -32602
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":[{"path":"src/big.js","start":1,"end":3}]}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/big.js","startLine":20,"endLine":22}}}"#,
    ]);

    assert_eq!(msgs.len(), 6);
    for (idx, m) in msgs.iter().enumerate().take(4) {
        assert!(!has_rpc_error(m), "msg[{idx}] errored: {}", m.to_compact_string());
    }
    assert!(has_rpc_error(&msgs[4]), "pruned 'ranges' key must fail -32602");
    assert!(has_rpc_error(&msgs[5]), "pruned 'startLine'/'endLine' keys must fail -32602");

    let t1 = resp_text(&msgs[0]);
    assert!(t1.contains("// slice: L10-L14") && t1.contains("fn_10") && !t1.contains("Auto-outlined"), "t1={t1}");

    let t2 = resp_text(&msgs[1]);
    assert!(t2.contains("// slice: L108-L112") && t2.contains("fn_108") && !t2.contains("Auto-outlined"), "t2={t2}");

    let t3 = resp_text(&msgs[2]);
    assert!(t3.contains("// slice: L1-L3") && t3.contains("fn_1") && t3.contains("// slice: L148-L150") && t3.contains("fn_150"), "t3={t3}");

    let t4 = resp_text(&msgs[3]);
    assert!(t4.contains("// slice: L20-L22") && t4.contains("fn_20") && !t4.contains("Auto-outlined"), "t4={t4}");
}

#[test]
fn mcp_read_supports_array_and_string_range_and_rejects_malformed_range() {
    let ws = TempWs::new("array_range");
    let mut big = String::new();
    for i in 1..=150 {
        big.push_str(&format!("export function item_{i}() {{ return {i}; }}\n"));
    }
    ws.write("src/scheduler.js", &big);

    let msgs = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js"],"lines":[10,14]}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js"],"lines":"20-22"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js:L30-L32"]}}}"#,
        // Adversarial: malformed array/boolean lines and pruned 'range' key MUST fail cleanly
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js"],"lines":[1,2,3]}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js"],"lines":true}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/scheduler.js"],"range":[10,14]}}}"#,
    ]);

    assert_eq!(msgs.len(), 6);
    for (idx, msg) in msgs.iter().enumerate().take(3) {
        assert!(!has_rpc_error(msg), "msg[{idx}] errored: {}", msg.to_compact_string());
    }
    assert!(resp_text(&msgs[0]).contains("// slice: L10-L14") && resp_text(&msgs[0]).contains("item_10"));
    assert!(resp_text(&msgs[1]).contains("// slice: L20-L22") && resp_text(&msgs[1]).contains("item_20"));
    assert!(resp_text(&msgs[2]).contains("// slice: L30-L32") && resp_text(&msgs[2]).contains("item_30"));
    assert!(has_rpc_error(&msgs[3]), "3-element lines array must fail");
    assert!(has_rpc_error(&msgs[4]), "boolean lines must fail");
    assert!(has_rpc_error(&msgs[5]), "pruned 'range' key must fail -32602");
}

#[test]
fn cli_find_accepts_pattern_flags_and_rejects_unknown_flags() {
    let ws = TempWs::new("find_pattern_flag");
    ws.write("pkg/store/store.go", "package store\n");
    ws.write("pkg/audit/audit.go", "package audit\n");
    ws.write("README.md", "# doc\n");

    for args in [
        &["find", "-p", "*.go"][..],
        &["find", "--pattern", "*.go"][..],
        &["find", "--pattern=*.go"][..],
        &["find", "-p", "*.go", "pkg"][..],
        &["find", "--name", "*.go"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(&ws.0)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .output()
            .expect("run aice find");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "args={args:?} stderr={stderr}");
        assert!(stdout.contains("store.go") && stdout.contains("audit.go"), "args={args:?} stdout={stdout}");
        assert!(!stdout.contains("README.md"), "args={args:?} should filter out README.md: {stdout}");
    }

    // Adversarial: unknown flag MUST still fail
    let bad = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["find", "--totally-bogus"])
        .current_dir(&ws.0)
        .env("AICE_TELEMETRY_SUPPRESS", "1")
        .output()
        .expect("run aice find bogus");
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown option"));
}
