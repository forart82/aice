use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_wsl_mcp_{name}_{}_{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

fn aice_bin() -> &'static str {
    env!("CARGO_BIN_EXE_aice")
}

fn run_mcp_ndjson(cwd: &Path, lines: &[&str]) -> (i32, Vec<JsonValue>, String) {
    let mut input = lines.join("\n");
    input.push('\n');
    let aice_home = cwd.join(".aice_home");
    let _ = fs::create_dir_all(&aice_home);
    let mut child = Command::new(aice_bin())
        .arg("mcp")
        .current_dir(cwd)
        .env("AICE_HOME", &aice_home)
        .env("HOME", cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aice mcp");
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait aice mcp");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let mut frames = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if !t.is_empty() {
            frames.push(parse_json(t).unwrap_or_else(|e| panic!("invalid NDJSON frame: {e}\n{t}")));
        }
    }
    (out.status.code().unwrap_or(-1), frames, stderr)
}

#[test]
fn hebar_claude_config_dir_non_login_spawn_and_nonzero_error_exit() {
    let root = fresh_dir("hebar_claude_cfg");
    let home = root.join("home");
    let custom_cfg = root.join("custom_claude_cfg");
    let ws = root.join("repo");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&custom_cfg).unwrap();
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
    fs::write(
        custom_cfg.join("settings.json"),
        "{\"permissions\":{\"allow\":[\"Read\"]},\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();

    // 1. Setup with CLAUDE_CONFIG_DIR must wire $CLAUDE_CONFIG_DIR/.claude.json, heal settings.json, ignore $HOME/.claude.json
    let out = Command::new(aice_bin())
        .args(["agents", "setup", "-a", "claude", "--json"])
        .current_dir(&ws)
        .env("HOME", &home)
        .env("AICE_HOME", root.join("aice_home"))
        .env("CLAUDE_CONFIG_DIR", &custom_cfg)
        .output()
        .expect("run agents setup");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(!home.join(".claude.json").exists(), "HOME/.claude.json must not be touched when CLAUDE_CONFIG_DIR is set");
    assert!(custom_cfg.join(".claude.json").is_file(), "CLAUDE_CONFIG_DIR/.claude.json must exist");

    let settings_after = fs::read_to_string(custom_cfg.join("settings.json")).unwrap();
    assert!(!settings_after.contains("mcpServers"), "legacy mcpServers must be healed from settings.json");
    assert!(settings_after.contains("permissions"));

    // 2. HEBAR non-login WSL test: extract exact configured command and spawn it with stripped PATH=/usr/bin:/bin
    let claude_json = parse_json(&fs::read_to_string(custom_cfg.join(".claude.json")).unwrap()).unwrap();
    let cmd = claude_json
        .as_object()
        .and_then(|o| o.get("mcpServers"))
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("aice"))
        .and_then(|v| v.as_object())
        .and_then(|a| a.get("command"))
        .and_then(|v| v.as_str())
        .expect("configured command");
    assert!(Path::new(cmd).is_absolute(), "command must be absolute for WSL non-login PATH, got {cmd}");

    let mut child = Command::new(cmd)
        .arg("mcp")
        .current_dir(&ws)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("AICE_HOME", root.join("aice_home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn configured MCP command with stripped non-login PATH");
    child.stdin.as_mut().unwrap().write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    drop(child.stdin.take());
    let mcp_out = child.wait_with_output().unwrap();
    assert_eq!(mcp_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&mcp_out.stdout).contains("\"id\":1"));

    // 3. Negative gate: malformed .claude.json must exit non-zero (1), never silent 0
    fs::write(custom_cfg.join(".claude.json"), "{ invalid json").unwrap();
    let bad = Command::new(aice_bin())
        .args(["agents", "setup", "-a", "claude", "--json"])
        .current_dir(&ws)
        .env("HOME", &home)
        .env("AICE_HOME", root.join("aice_home"))
        .env("CLAUDE_CONFIG_DIR", &custom_cfg)
        .output()
        .expect("run agents setup on corrupt json");
    assert_eq!(bad.status.code(), Some(1), "corrupt .claude.json must exit 1");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mcp_initialize_negotiates_protocol_version_and_emits_instructions() {
    let ws = fresh_dir("mcp_init_neg");
    fs::write(ws.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();

    let (code, frames, stderr) = run_mcp_ndjson(
        &ws,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/roots/list_changed"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(frames.len(), 2, "only initialize + ping should emit responses, got: {frames:?}");

    let init_res = frames[0].as_object().unwrap().get("result").unwrap().as_object().unwrap();
    assert_eq!(
        init_res.get("protocolVersion").and_then(JsonValue::as_str),
        Some("2025-03-26"),
        "server should negotiate client's supported MCP protocolVersion"
    );
    let instructions = init_res.get("instructions").and_then(JsonValue::as_str).unwrap_or("");
    assert!(
        instructions.contains("aice_read") && instructions.contains("aice_splice"),
        "InitializeResult.instructions must guide Claude CLI on aice_read/aice_splice, got: {instructions:?}"
    );

    // Unknown protocolVersion returns latest supported (2025-11-25) per MCP spec; missing defaults to 2024-11-05
    let (code2, frames2, _) = run_mcp_ndjson(
        &ws,
        &[r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#],
    );
    assert_eq!(code2, 0);
    let pv2 = frames2[0]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("protocolVersion")
        .and_then(JsonValue::as_str);
    assert_eq!(pv2, Some("2025-11-25"));

    let (code3, frames3, _) = run_mcp_ndjson(
        &ws,
        &[r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#],
    );
    assert_eq!(code3, 0);
    let pv3 = frames3[0]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("protocolVersion")
        .and_then(JsonValue::as_str);
    assert_eq!(pv3, Some("2024-11-05"));

    // Verify WSL UNC translation helper directly
    assert_eq!(
        aice_cli::mcp_schemas::translate_wsl_windows_path(r"\\wsl.localhost\Ubuntu-24.04\home\alice\repo"),
        "/home/alice/repo"
    );
    assert_eq!(
        aice_cli::mcp_schemas::translate_wsl_windows_path("wsl$/Ubuntu/home/alice/repo"),
        "/home/alice/repo"
    );

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn mcp_launched_in_subdirectory_discovers_parent_repo_config_and_enforces_disabled_gate() {
    let repo = fresh_dir("subdir_root");
    let pkg_web = repo.join("packages/web");
    let pkg_shared = repo.join("packages/shared");
    fs::create_dir_all(&pkg_web).unwrap();
    fs::create_dir_all(&pkg_shared).unwrap();
    fs::write(pkg_shared.join("util.ts"), "export function sum(a: number, b: number): number { return a + b; }\n").unwrap();

    // Case 1: Parent has enabled=true -> launching MCP in packages/web can read ../shared/util.ts
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
    let (code, frames, stderr) = run_mcp_ndjson(
        &pkg_web,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["../shared/util.ts"]}}}"#,
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let call_res = frames[1].as_object().unwrap().get("result").and_then(JsonValue::as_object);
    assert!(call_res.is_some(), "expected successful tool call result, got: {:?}", frames[1]);
    let is_err = call_res.unwrap().get("isError").and_then(JsonValue::as_bool).unwrap_or(false);
    assert!(!is_err, "sibling read under parent project root must succeed, got: {:?}", frames[1]);

    // Case 2 (Negative Gate): Parent has enabled=false -> launching MCP in packages/web MUST block!
    fs::write(repo.join("aice.config.json"), "{\"enabled\":false}\n").unwrap();
    let (code2, frames2, _) = run_mcp_ndjson(
        &pkg_web,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["../shared/util.ts"]}}}"#,
        ],
    );
    assert_eq!(code2, 0);
    let blocked = frames2[1]
        .as_object()
        .unwrap()
        .get("result")
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
        || frames2[1].as_object().unwrap().contains_key("error");
    assert!(blocked, "parent enabled=false must block MCP calls from subdirectory, got: {:?}", frames2[1]);

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn hebar_aice_analyze_json_reports_claude_transcript_summary_and_agent_home_isolation() {
    let root = fresh_dir("hebar_analyze_claude");
    let home = root.join("home");
    let claude_cfg = root.join("claude_cfg");
    let isolated_agent_home = root.join("isolated_agent_home");
    let proj = root.join("demo_proj");
    let tr_dir = claude_cfg.join("projects/-home-alice-demo_proj");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&isolated_agent_home).unwrap();
    fs::create_dir_all(&proj).unwrap();
    fs::create_dir_all(&tr_dir).unwrap();
    fs::write(proj.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();

    // 1. AICE_AGENT_HOME must take precedence over ambient CLAUDE_CONFIG_DIR
    let setup = Command::new(aice_bin())
        .args(["agents", "setup", "-a", "claude", "--json"])
        .current_dir(&proj)
        .env("HOME", &home)
        .env("AICE_AGENT_HOME", &isolated_agent_home)
        .env("CLAUDE_CONFIG_DIR", &claude_cfg)
        .env("AICE_HOME", root.join("aice_home"))
        .output()
        .expect("agents setup with AICE_AGENT_HOME");
    assert_eq!(setup.status.code(), Some(0));
    assert!(isolated_agent_home.join(".claude.json").is_file());
    assert!(!claude_cfg.join(".claude.json").exists(), "ambient CLAUDE_CONFIG_DIR must not override AICE_AGENT_HOME");

    // 2. aice analyze --json parses real Claude Code JSONL from CLAUDE_CONFIG_DIR/projects and exposes transcriptSummary
    let p = proj.display().to_string();
    fs::write(
        tr_dir.join("sess.jsonl"),
        format!(
            "{{\"type\":\"assistant\",\"cwd\":\"{p}\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"name\":\"mcp__aice__aice_read\",\"input\":{{}}}},{{\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{{}}}}]}}}}\n\
             {{\"type\":\"user\",\"cwd\":\"{p}\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"is_error\":true,\"content\":\"Symbol not found: foo\"}}]}}}}\n"
        ),
    )
    .unwrap();
    let analyze = Command::new(aice_bin())
        .args(["analyze", "--json"])
        .current_dir(&proj)
        .env("HOME", &home)
        .env("CLAUDE_CONFIG_DIR", &claude_cfg)
        .env("AICE_HOME", root.join("aice_home"))
        .output()
        .expect("run aice analyze --json");
    assert_eq!(analyze.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&analyze.stderr));
    let parsed = parse_json(&String::from_utf8_lossy(&analyze.stdout)).expect("valid analyze json");
    let ts = parsed.as_object().unwrap().get("transcriptSummary").unwrap().as_object().unwrap();
    assert_eq!(ts.get("llmTurns").and_then(JsonValue::as_f64), Some(1.0));
    assert_eq!(ts.get("toolCallsTotal").and_then(JsonValue::as_f64), Some(2.0));
    assert_eq!(ts.get("aiceToolCalls").and_then(JsonValue::as_f64), Some(1.0));
    assert_eq!(ts.get("nativeFileBypasses").and_then(JsonValue::as_f64), Some(1.0));

    let _ = fs::remove_dir_all(&root);
}
