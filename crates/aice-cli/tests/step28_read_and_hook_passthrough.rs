//! Step 28_01 CLI + MCP + hook passthrough real-data TDD tests:
//! - Small-slice `<= 80L` `sed -n`, `head -n`, `tail -n`, `cat | head -n` passthrough (`shell_read_passthrough`)
//!   vs `> 80L` slice rewrites and whole-file `cat`/`grep`/`rg` rewrites + governed write denials.
//! - MCP `aice_read` path+search selector hygiene (`SPEC.md:633-645` + `search`, `lines` + `search`).
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs {
    root: PathBuf,
    home: PathBuf,
}

impl TempWs {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "aice_s28_cli_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(root.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
        Self { root, home }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn run_hook(&self, cmd: &str) -> JsonValue {
        let mut cmd_json = String::new();
        aice_governance::escape_json_str(cmd, &mut cmd_json);
        let payload = format!(
            "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{cmd_json}}}}}}}"
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(["agents", "hook", "--hook=active", "--agent=agy"])
            .current_dir(&self.root)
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
            .current_dir(&self.root)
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
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"s28","version":"1"}}}}}}"#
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
        if let Some(p) = self.root.parent() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

fn agy_decision(v: &JsonValue) -> Option<&str> {
    v.as_object()?.get("decision")?.as_str()
}

fn agy_overwrite(v: &JsonValue) -> Option<&str> {
    v.as_object()?
        .get("overwrite")?
        .as_object()?
        .get("CommandLine")?
        .as_str()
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

fn is_mcp_err(msg: &JsonValue) -> bool {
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
fn s28_hook_small_slice_passthrough_le_80l_and_large_slice_rewrite_gt_80l() {
    let ws = TempWs::new("hook_passthrough");
    let mut lines = String::new();
    for i in 1..=200 {
        lines.push_str(&format!("pub fn f_{i}() -> usize {{ {i} }}\n"));
    }
    ws.write("src/app.rs", &lines);

    // 1. Bounded small slices <= 80 lines MUST pass through without rewriting
    for small_cmd in [
        "sed -n '1,5p' src/app.rs",
        "sed -n '3p' src/app.rs",
        "sed -n '10,89p' src/app.rs", // exact 80-line boundary: 89 - 10 + 1 = 80
        "head -n 5 src/app.rs",
        "head -n 80 src/app.rs",
        "head src/app.rs", // default 10 lines <= 80
        "tail -n 20 src/app.rs",
        "tail -n 80 src/app.rs",
        "cat src/app.rs | head -n 40",
    ] {
        let res = ws.run_hook(small_cmd);
        assert_eq!(agy_decision(&res), Some("allow"), "small slice must allow: {small_cmd}");
        assert_eq!(
            agy_overwrite(&res),
            None,
            "small slice (<=80L) must passthrough without rewrite: `{small_cmd}` -> {res:?}"
        );
    }

    // 2. Large slices > 80 lines AND whole-file cat/grep/rg MUST still rewrite!
    for (cmd, expected) in [
        ("sed -n '1,81p' src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L81"),
        ("sed -n '10,90p' src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L10-L90"),
        ("head -n 81 src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L81"),
        ("tail -n 81 src/app.rs", "AICE_HOOK_ROUTED=1 aice read --full src/app.rs | tail -n 81"),
        ("cat src/app.rs | head -n 90", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L90"),
        ("cat src/app.rs", "AICE_HOOK_ROUTED=1 aice read --full src/app.rs"),
        ("grep f_100 src/app.rs", "AICE_HOOK_ROUTED=1 aice search f_100 src/app.rs"),
    ] {
        let res = ws.run_hook(cmd);
        assert_eq!(agy_decision(&res), Some("allow"), "for {cmd}");
        assert_eq!(agy_overwrite(&res), Some(expected), "large/whole read must rewrite: {cmd}");
    }

    // 3. Negative gate: governed shell write MUST STILL BE DENIED
    let deny = ws.run_hook("sed -i 's/1/2/' src/app.rs");
    assert_eq!(agy_decision(&deny), Some("deny"), "sed -i must still deny");
}

#[test]
fn s28_mcp_read_path_with_line_range_and_search_succeeds_cleanly() {
    let ws = TempWs::new("mcp_path_search");
    let mut spec = String::new();
    for i in 1..=660 {
        if i == 640 {
            spec.push_str("## Audit Token: step28_mcp_search_ok\n");
        } else {
            spec.push_str(&format!("Paragraph {i}: baseline spec details.\n"));
        }
    }
    ws.write("SPEC.md", &spec);
    ws.write("src/v1:10-20.rs", "pub const KEY: &str = \"step28_mcp_search_ok\";\n");

    let msgs = ws.run_mcp(&[
        // Exact 4b0d06aa:s29 repro: paths with :633-645 + search
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["SPEC.md:633-645"],"search":"step28_mcp_search_ok"}}}"#,
        // Scalar path with :L633-L645 + search
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"SPEC.md:L633-L645","search":"step28_mcp_search_ok"}}}"#,
        // path + lines + search (must not shove L633-L645 into symbol filter!)
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"SPEC.md","lines":"633-645","search":"step28_mcp_search_ok"}}}"#,
        // paths object with lines + search
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":[{"path":"SPEC.md","lines":"633-645"}],"search":"step28_mcp_search_ok"}}}"#,
        // Literal colon filename on disk + search
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/v1:10-20.rs","search":"step28_mcp_search_ok"}}}"#,
        // Negative gate: truly nonexistent file + range + search MUST still error
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["NO_SUCH_FILE.md:633-645"],"search":"step28_mcp_search_ok"}}}"#,
    ]);

    assert_eq!(msgs.len(), 6);
    for (idx, msg) in msgs.iter().enumerate().take(5) {
        assert!(!is_mcp_err(msg), "msg[{idx}] unexpectedly errored: {}", msg.to_compact_string());
        let txt = resp_text(msg);
        assert!(txt.contains("step28_mcp_search_ok"), "msg[{idx}] missing match:\n{txt}");
    }
    assert!(is_mcp_err(&msgs[5]), "nonexistent path+range must still fail: {}", msgs[5].to_compact_string());
    assert!(resp_text(&msgs[5]).contains("Target path does not exist"), "msg[5]={}", resp_text(&msgs[5]));
}
