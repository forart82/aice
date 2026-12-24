//! Step 34 Phase 3 Cross-Crate End-to-End Integration Suite (`34_01` + `34_02` + `34_03` + `34_04`).
//! Executes strictly against the real compiled `aice` binary with real temporary workspaces,
//! real MCP JSON-RPC stdio sessions, real PreToolUse hook payloads, POSIX hardlinks, and
//! isolated `HOME` / `AICE_TELEMETRY_DIR` (zero mocks, zero host `~/.aice/telemetry` mutation).
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    GLOBAL_GEMINI_RULES_MARKDOWN, JsonValue, estimate_markdown_tokens, parse_json,
};
use aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON;
use aice_telemetry::{
    CentralTelemetryCache, ProblemFilter, count_cl100k, get_project_detail,
    get_project_detail_filtered, load_central_problems_snapshot, query_problems,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct E2eWs {
    base: PathBuf,
    repo: PathBuf,
    outside: PathBuf,
    home: PathBuf,
    tel: PathBuf,
}

impl E2eWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let raw = std::env::temp_dir().join(format!("aice_s34_e2e_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&raw);
        for sub in ["repo", "outside", "home", "tel"] {
            fs::create_dir_all(raw.join(sub)).unwrap();
        }
        let base = fs::canonicalize(&raw).unwrap();
        let (repo, outside, home, tel) =
            (base.join("repo"), base.join("outside"), base.join("home"), base.join("tel"));
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { base, repo, outside, home, tel }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn write_bytes(&self, rel: &str, body: &[u8]) {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.repo.join(rel)).unwrap()
    }

    fn run_cli(&self, args: &[&str], stdin_data: Option<&str>, extra_env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env("AICE_AGENT", "antigravity")
            .env_remove("AICE_NO_TELEMETRY")
            .env_remove("AICE_DISABLE_TELEMETRY")
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .env_remove("AICE_HOOK_ROUTED")
            .env_remove("CI")
            .env_remove("GITHUB_ACTIONS");
        for &(k, v) in extra_env {
            cmd.env(k, v);
        }
        if let Some(input) = stdin_data {
            let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
            drop(child.stdin.take());
            child.wait_with_output().unwrap()
        } else {
            cmd.output().unwrap()
        }
    }

    fn run_hook(&self, payload: &str) -> JsonValue {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(["agents", "hook", "--hook=active"])
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_HOOK_DISABLED")
            .env_remove("AICE_CALLER_TOOLS")
            .env_remove("ANTIGRAVITY_AGENT_NAME")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("AICE_AGENT_ROLE")
            .env_remove("CLAUDE_AGENT_NAME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("AICE_CONVERSATION_DB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "hook failed: {}", String::from_utf8_lossy(&out.stderr));
        parse_json(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
    }

    fn run_mcp(&self, reqs: &[String]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_NO_TELEMETRY")
            .env_remove("AICE_DISABLE_TELEMETRY")
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .env_remove("CI")
            .env_remove("GITHUB_ACTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let stdin = child.stdin.as_mut().unwrap();
            writeln!(
                stdin,
                "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2024-11-05\"}}}}"
            )
            .unwrap();
            for line in reqs {
                writeln!(stdin, "{line}").unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "aice mcp failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| parse_json(l).unwrap_or_else(|e| panic!("invalid MCP JSON {l:?}: {e}")))
            .collect()
    }
}

impl Drop for E2eWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn json_str_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn mcp_text(frame: &JsonValue) -> String {
    frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|arr| arr.first())
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string()
}

fn mcp_rpc_err(frame: &JsonValue) -> Option<(i64, String)> {
    let e = frame.as_object()?.get("error")?.as_object()?;
    let code = e.get("code")?.as_i64()?;
    let msg = e.get("message")?.as_str()?.to_string();
    Some((code, msg))
}

fn mcp_is_tool_err(frame: &JsonValue) -> bool {
    frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
}

#[test]
fn step34_e2e_r07_hardlinks_and_exit_0_1_2_contract() {
    let ws = E2eWs::new("r07_hl_exit");
    ws.write("src/ok.rs", "pub fn ok() -> i32 { 1 }\n");
    ws.write("src/part_a.rs", "pub fn pa() -> i32 { 10 }\n");
    ws.write("src/part_b.rs", "pub fn pb() -> i32 { 20 }\n");
    ws.write_bytes("assets/icon.png", b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR");
    ws.write_bytes("src/nul.txt", b"hello\x00binary");
    fs::write(ws.outside.join("secret.rs"), "pub fn secret() -> i32 { 99 }\n").unwrap();

    // 1. POSIX hardlink preservation across 0644 / 0755 / 0444 modes + broken syntax rollback
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        for mode in [0o644u32, 0o755, 0o444] {
            let a_rel = format!("src/hl_{mode:o}_a.rs");
            let b_rel = format!("src/hl_{mode:o}_b.rs");
            let a_abs = ws.repo.join(&a_rel);
            let b_abs = ws.repo.join(&b_rel);
            ws.write(&a_rel, "pub fn linked() -> i32 { 1 }\n");
            fs::hard_link(&a_abs, &b_abs).unwrap();
            fs::set_permissions(&a_abs, fs::Permissions::from_mode(mode)).unwrap();
            let before = fs::symlink_metadata(&a_abs).unwrap();
            assert_eq!(before.nlink(), 2);

            let patch = format!("=== {a_rel} ===\n<<<\npub fn linked() -> i32 {{ 1 }}\n===\npub fn linked() -> i32 {{ 7 }}\n>>>\n");
            let r = ws.run_cli(&["splice"], Some(&patch), &[]);
            assert_eq!(r.status.code(), Some(0), "mode {mode:o} splice failed: {}", String::from_utf8_lossy(&r.stderr));
            let ma = fs::symlink_metadata(&a_abs).unwrap();
            let mb = fs::symlink_metadata(&b_abs).unwrap();
            assert_eq!((ma.dev(), ma.ino(), ma.nlink(), ma.mode() & 0o777), (before.dev(), before.ino(), 2, mode));
            assert_eq!((mb.dev(), mb.ino(), mb.nlink(), mb.mode() & 0o777), (before.dev(), before.ino(), 2, mode));
            assert_eq!(ws.read(&a_rel), "pub fn linked() -> i32 { 7 }\n");
            assert_eq!(ws.read(&b_rel), "pub fn linked() -> i32 { 7 }\n");

            // Hostile broken syntax on hardlink -> rc=2, inode/nlink/content/mode intact
            let bad = format!("=== {a_rel} ===\n<<<\npub fn linked() -> i32 {{ 7 }}\n===\npub fn linked( -> {{\n>>>\n");
            let r_bad = ws.run_cli(&["splice"], Some(&bad), &[]);
            assert_eq!(r_bad.status.code(), Some(2), "broken syntax on hardlink must exit 2");
            let ma2 = fs::symlink_metadata(&a_abs).unwrap();
            assert_eq!((ma2.dev(), ma2.ino(), ma2.nlink(), ma2.mode() & 0o777), (before.dev(), before.ino(), 2, mode));
            assert_eq!(ws.read(&b_rel), "pub fn linked() -> i32 { 7 }\n");
            // Restore writable bit so Drop cleanup always succeeds
            let _ = fs::set_permissions(&a_abs, fs::Permissions::from_mode(0o644));
        }
        // Symlink escape target for exit-2 check below
        std::os::unix::fs::symlink(ws.outside.join("secret.rs"), ws.repo.join("src/esc_sym.rs")).unwrap();
    }

    // 2. Exit 0 (all written)
    let r0 = ws.run_cli(&["splice"], Some("=== src/ok.rs ===\n<<<\npub fn ok() -> i32 { 1 }\n===\npub fn ok() -> i32 { 2 }\n>>>\n"), &[]);
    assert_eq!(r0.status.code(), Some(0));
    assert_eq!(ws.read("src/ok.rs"), "pub fn ok() -> i32 { 2 }\n");

    // 3. Exit 1 (PARTIAL: 1 valid + 1 syntax error -> valid file commits, invalid rolled back)
    let partial = concat!(
        "=== src/part_a.rs ===\n<<<\npub fn pa() -> i32 { 10 }\n===\npub fn pa() -> i32 { 11 }\n>>>\n",
        "=== src/part_b.rs ===\n<<<\npub fn pb() -> i32 { 20 }\n===\npub fn pb( -> {\n>>>\n",
    );
    let r1 = ws.run_cli(&["splice"], Some(partial), &[]);
    assert_eq!(r1.status.code(), Some(1), "partial batch must exit 1");
    assert_eq!(ws.read("src/part_a.rs"), "pub fn pa() -> i32 { 11 }\n");
    assert_eq!(ws.read("src/part_b.rs"), "pub fn pb() -> i32 { 20 }\n");

    // 4. Exit 2 (0 written across binary, NUL, traversal, symlink escape, mixed valid+binary, disabled)
    let mixed_bin = concat!(
        "=== src/ok.rs ===\n<<<\npub fn ok() -> i32 { 2 }\n===\npub fn ok() -> i32 { 999 }\n>>>\n",
        "=== assets/icon.png:overwrite ===\ncorrupt\n",
    );
    for (label, stream) in [
        ("binary_png", "=== assets/icon.png:overwrite ===\ncorrupt\n"),
        ("nul_txt", "=== src/nul.txt:overwrite ===\nplain\n"),
        ("traversal", "=== ../outside/secret.rs:overwrite ===\npub fn pwn() {}\n"),
        ("mixed_valid_binary", mixed_bin),
    ] {
        let r = ws.run_cli(&["splice"], Some(stream), &[]);
        assert_eq!(r.status.code(), Some(2), "{label} (0 written) must exit 2, stderr={}", String::from_utf8_lossy(&r.stderr));
    }
    #[cfg(unix)]
    {
        let r_sym = ws.run_cli(&["splice"], Some("=== src/esc_sym.rs:overwrite ===\npub fn pwn() {}\n"), &[]);
        assert_eq!(r_sym.status.code(), Some(2), "symlink escape must exit 2");
    }
    assert_eq!(ws.read("src/ok.rs"), "pub fn ok() -> i32 { 2 }\n");
    assert_eq!(fs::read_to_string(ws.outside.join("secret.rs")).unwrap(), "pub fn secret() -> i32 { 99 }\n");

    // Disabled repo -> exit 2, disk untouched
    ws.write("aice.config.json", "{\"enabled\":false}\n");
    let r_dis = ws.run_cli(&["splice"], Some("=== src/ok.rs ===\n<<<\npub fn ok() -> i32 { 2 }\n===\npub fn ok() -> i32 { 3 }\n>>>\n"), &[]);
    assert_eq!(r_dis.status.code(), Some(2), "disabled splice must exit 2");
    assert_eq!(ws.read("src/ok.rs"), "pub fn ok() -> i32 { 2 }\n");

    // Zero orphan .aice.tmp.* files
    let orphans: Vec<_> = fs::read_dir(ws.repo.join("src"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".aice.tmp."))
        .collect();
    assert!(orphans.is_empty(), "orphan tmp files found: {orphans:?}");
}

#[test]
fn step34_e2e_r10_r11_hook_cat_cap_and_rm_vs_write_deny() {
    let ws = E2eWs::new("r10_r11_hook");
    let mut huge = String::new();
    for i in 1..=500 {
        huge.push_str(&format!("pub fn huge_stage_{i:03}(x: u64) -> u64 {{ x.wrapping_add({i} * 13) }}\n"));
    }
    let mut wide = String::new();
    for i in 1..=200 {
        wide.push_str(&format!("pub const WIDE_{i:03}: &str = \"deterministic_wide_payload_row_{i:03}_padded_to_exceed_8800_bytes\";\n"));
    }
    ws.write("src/huge.rs", &huge);
    ws.write("src/wide.rs", &wide);
    ws.write("src/scratch.rs", "pub fn tmp() {}\n");

    let agy = |cmd: &str| format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{}}}}}}}", json_str_escape(cmd));
    let claude = |cmd: &str| format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":{}}},\"cwd\":{}}}",
        json_str_escape(cmd),
        json_str_escape(&ws.repo.display().to_string())
    );

    // 1. `cat src/huge.rs` and `cat src/wide.rs` rewrite WITHOUT `--full` and stay <= 8,800 B when executed!
    for rel in ["src/huge.rs", "src/wide.rs"] {
        let cmd_in = format!("cat {rel}");
        let expect_rew = format!("AICE_HOOK_ROUTED=1 aice read {rel}");
        let a_res = ws.run_hook(&agy(&cmd_in));
        assert_eq!(a_res.as_object().and_then(|o| o.get("decision")).and_then(JsonValue::as_str), Some("allow"));
        let a_ow = a_res.as_object().and_then(|o| o.get("overwrite")).and_then(JsonValue::as_object).and_then(|o| o.get("CommandLine")).and_then(JsonValue::as_str);
        assert_eq!(a_ow, Some(expect_rew.as_str()), "AGY cat rewrite must drop --full: {a_res:?}");

        let c_res = ws.run_hook(&claude(&cmd_in));
        let c_ow = c_res.as_object().and_then(|o| o.get("hookSpecificOutput")).and_then(JsonValue::as_object)
            .and_then(|h| h.get("updatedInput")).and_then(JsonValue::as_object).and_then(|u| u.get("command")).and_then(JsonValue::as_str);
        assert_eq!(c_ow, Some(expect_rew.as_str()), "Claude cat rewrite must drop --full: {c_res:?}");

        // Execute the rewritten command on the real binary and assert <= 8,800 B (zero spill!)
        let exec = ws.run_cli(&["read", rel], None, &[("AICE_HOOK_ROUTED", "1")]);
        assert_eq!(exec.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&exec.stderr));
        assert!(exec.stdout.len() <= 8_800, "hook-routed `aice read {rel}` spilled {}B (> 8,800 B)", exec.stdout.len());
    }

    // tail -n 81 retains `--full | tail -n 81`
    let tail_res = ws.run_hook(&agy("tail -n 81 src/huge.rs"));
    let tail_ow = tail_res.as_object().and_then(|o| o.get("overwrite")).and_then(JsonValue::as_object).and_then(|o| o.get("CommandLine")).and_then(JsonValue::as_str);
    assert_eq!(tail_ow, Some("AICE_HOOK_ROUTED=1 aice read --full src/huge.rs | tail -n 81"));

    // 2. Pure `rm` passthrough vs `rm && sed -i` / `rm > file` / `rm | tee` hard-deny across cli & mcp modes
    let mcp_cfg = ws.home.join(".gemini/config/mcp_config.json");
    fs::create_dir_all(mcp_cfg.parent().unwrap()).unwrap();
    fs::write(&mcp_cfg, "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n").unwrap();

    for mode in ["cli", "mcp"] {
        ws.write("aice.config.json", &format!("{{\"enabled\":true,\"mode\":\"{mode}\"}}\n"));
        let ok_a = ws.run_hook(&agy("rm -f src/scratch.rs"));
        assert_eq!(ok_a.as_object().and_then(|o| o.get("decision")).and_then(JsonValue::as_str), Some("allow"));
        assert!(ok_a.as_object().and_then(|o| o.get("overwrite")).is_none());
        let ok_c = ws.run_hook(&claude("rm -f src/scratch.rs"));
        assert!(ok_c.as_object().is_some_and(|o| o.is_empty()));

        for bad in [
            "rm -f src/scratch.rs && sed -i 's/13/99/' src/huge.rs",
            "rm -f src/scratch.rs > src/huge.rs",
            "rm -f src/scratch.rs | tee src/huge.rs",
        ] {
            let da = ws.run_hook(&agy(bad));
            assert_eq!(da.as_object().and_then(|o| o.get("decision")).and_then(JsonValue::as_str), Some("deny"), "mode={mode} AGY must deny `{bad}`");
            let dc = ws.run_hook(&claude(bad));
            let dec = dc.as_object().and_then(|o| o.get("hookSpecificOutput")).and_then(JsonValue::as_object).and_then(|h| h.get("permissionDecision")).and_then(JsonValue::as_str);
            assert_eq!(dec, Some("deny"), "mode={mode} Claude must deny `{bad}`");
        }
    }

    // Isolated telemetry confirms 0 cli_output_spill from hook-routed cat reads
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&ws.tel), None);
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert!(list.problems.iter().all(|p| p.category != "cli_output_spill"), "unexpected spill: {:?}", list.problems);
}

#[test]
fn step34_e2e_gemini_md_code_key_and_mcp_ops_diff_659b() {
    let ws = E2eWs::new("gemini_mcp_ops");
    ws.write("src/app.rs", "pub fn val() -> i32 { 1 }\n");

    // 1. `aice agents setup --hook=off` writes GEMINI.md naming `{code:...}` within <= 300 exact BPE tokens
    let setup = ws.run_cli(&["agents", "setup", "--hook=off"], None, &[]);
    assert_eq!(setup.status.code(), Some(0), "setup failed: {}", String::from_utf8_lossy(&setup.stderr));
    let gemini = fs::read_to_string(ws.home.join(".gemini/GEMINI.md")).unwrap();
    let splice_line = gemini.lines().find(|l| l.starts_with("- Splice:")).expect("missing - Splice: line in GEMINI.md");
    assert!(splice_line.contains("{code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}"), "GEMINI.md Splice line missing code key: {splice_line}");
    assert!(!gemini.contains("\"ops\"") && !gemini.contains("ops:"));
    assert!(count_cl100k(GLOBAL_GEMINI_RULES_MARKDOWN) <= 300);
    assert!(estimate_markdown_tokens(GLOBAL_GEMINI_RULES_MARKDOWN) <= 300);
    assert!(count_cl100k(&gemini) <= 300, "installed GEMINI.md exceeded 300 BPE: {}", count_cl100k(&gemini));

    // 2. Real MCP `aice mcp`: `{"ops":...}`, heredoc-in-`{"diff":...}`, negative `-32602` gates, and byte-exact 659B `tools/list`
    let ops_payload = "=== src/app.rs ===\n<<<\npub fn val() -> i32 { 1 }\n===\npub fn val() -> i32 { 2 }\n>>>\n";
    let diff_payload = "=== src/app.rs ===\n<<<\npub fn val() -> i32 { 2 }\n===\npub fn val() -> i32 { 3 }\n>>>\n";
    let frames = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_string(),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"ops\":{}}}}}}}", json_str_escape(ops_payload)),
        format!("{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"diff\":{}}}}}}}", json_str_escape(diff_payload)),
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"true"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":"=== src/app.rs ===\n","ops":"=== src/app.rs ===\n"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_splice","arguments":{"bogus":1}}}"#.to_string(),
    ]);
    assert_eq!(frames.len(), 7);
    let tools = frames[1].as_object().unwrap().get("result").unwrap().as_object().unwrap().get("tools").unwrap().to_compact_string();
    assert_eq!(tools.len(), 659);
    assert_eq!(tools, CANONICAL_MCP_TOOLS_JSON);

    assert!(mcp_rpc_err(&frames[2]).is_none() && !mcp_is_tool_err(&frames[2]), "MCP ops failed: {:?}", frames[2]);
    assert!(mcp_rpc_err(&frames[3]).is_none() && !mcp_is_tool_err(&frames[3]), "MCP heredoc-in-diff failed: {:?}", frames[3]);
    assert!(mcp_text(&frames[3]).starts_with("OK "), "heredoc-in-diff must keep diff=false: {}", mcp_text(&frames[3]));
    assert_eq!(ws.read("src/app.rs"), "pub fn val() -> i32 { 3 }\n");

    let (c5, m5) = mcp_rpc_err(&frames[4]).expect("diff:'true' must return -32602");
    assert_eq!(c5, -32602);
    assert!(m5.contains("Expected boolean for 'diff' (return unified diff). Hint: pass === file === / <<< === >>> hunks in 'code'."), "got: {m5}");
    assert_eq!(mcp_rpc_err(&frames[5]).map(|e| e.0), Some(-32602));
    assert_eq!(mcp_rpc_err(&frames[6]).map(|e| e.0), Some(-32602));
}

#[test]
fn step34_e2e_ancestor_suggest_html_style_slice_parallel_cue_and_detail_parity() {
    let ws = E2eWs::new("read_and_tel_parity");
    ws.write(".gitignore", "docs/play-store/ignored-listings.md\n");
    ws.write("docs/play-store/upload-pack/en-US/title.txt", "My App\n");
    ws.write("docs/play-store/store-listings-all-12-locales.md", "# All 12 Locales\n");
    ws.write("docs/play-store/screenshots/shot1.txt", "shot\n");
    ws.write("docs/play-store/ignored-listings.md", "ignored\n");
    fs::write(ws.outside.join("secret_listings.md"), "top secret\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&ws.outside, ws.repo.join("docs/escape-store")).unwrap();

    // 1. 2-level ancestor `Did you mean:` + hostile security controls
    let miss = ws.run_cli(&["read", "docs/play-store/listings/en-US/"], None, &[]);
    assert_eq!(miss.status.code(), Some(1));
    let miss_msg = format!("{}{}", String::from_utf8_lossy(&miss.stdout), String::from_utf8_lossy(&miss.stderr));
    assert!(miss_msg.contains("File not found: docs/play-store/listings/en-US/. Did you mean:"), "got:\n{miss_msg}");
    assert!(miss_msg.contains("docs/play-store/upload-pack/en-US"), "missing depth-2 match:\n{miss_msg}");
    assert!(miss_msg.contains("docs/play-store/store-listings-all-12-locales.md"), "missing depth-1 match:\n{miss_msg}");
    assert!(!miss_msg.contains("ignored-listings") && !miss_msg.contains("screenshots"), "noisy match:\n{miss_msg}");

    let garbage = ws.run_cli(&["read", "foo/bar/zzz_nonexistent_xyz/"], None, &[]);
    assert_eq!(garbage.status.code(), Some(1));
    let garbage_msg = format!("{}{}", String::from_utf8_lossy(&garbage.stdout), String::from_utf8_lossy(&garbage.stderr));
    assert!(!garbage_msg.contains("Did you mean:"), "garbage must not suggest:\n{garbage_msg}");

    #[cfg(unix)]
    {
        let sym = ws.run_cli(&["read", "docs/escape-store/listings/en-US/"], None, &[]);
        assert_eq!(sym.status.code(), Some(1));
        let sym_msg = format!("{}{}", String::from_utf8_lossy(&sym.stdout), String::from_utf8_lossy(&sym.stderr));
        assert!(!sym_msg.contains("secret_listings"), "symlink leaked outside filename:\n{sym_msg}");
    }

    // 2. HTML `<style>` `:Lstart-Lend` verbatim CSS preservation + `batch ALL in SAME turn` parallel cap cue
    let mut html = String::from("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Checklist</title>\n<style>\n");
    for i in 7..=555 {
        html.push_str(&format!(".deploy-card-{i:03} {{ padding: 12px 16px; border: 1px solid #223344; background: #0b1020; color: #e2e8f0; }}\n"));
    }
    html.push_str("</style>\n</head>\n<body>\n<section id=\"preflight\"><h1>Deploy</h1></section>\n<script>\n");
    for i in 1..=20 {
        html.push_str(&format!("const step_{i:02} = \"<div>probe-{i:02}</div>\";\n"));
    }
    html.push_str("</script>\n</body>\n</html>\n");
    ws.write("DEPLOY_CHECKLIST.html", &html);

    let slice = ws.run_cli(&["read", "DEPLOY_CHECKLIST.html:L251-L550"], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(slice.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&slice.stderr));
    let slice_out = String::from_utf8_lossy(&slice.stdout);
    assert!(slice_out.len() <= 8_800, "HTML slice spilled: {}B", slice_out.len());
    assert!(slice_out.contains(".deploy-card-251"), "CSS line 251 missing:\n{slice_out}");
    assert!(!slice_out.contains("pub component Page:"), "HTML slice collapsed to empty stub:\n{slice_out}");
    assert!(
        slice_out.contains("batch ALL in SAME turn; next: DEPLOY_CHECKLIST.html:L")
            && slice_out.contains(" | parallel: DEPLOY_CHECKLIST.html:L"),
        "missing same-turn parallel cap cue:\n{slice_out}"
    );
    let ol = ws.run_cli(&["read", "DEPLOY_CHECKLIST.html:outline"], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(ol.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ol.stdout).contains("section#preflight"));

    // 3. Telemetry `get_project_detail` parity on isolated telemetry written by the binary above
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&ws.tel), None);
    let det = get_project_detail(&snap, &ws.repo.display().to_string()).expect("project detail for repo");
    assert_eq!(det.overview.project_root, ws.repo.display().to_string());
    assert!(det.overview.total_calls >= 2);
    assert!(det.routing.direct_ops >= 2);
    let det_ver = get_project_detail_filtered(&snap, &ws.repo.display().to_string(), false, Some(env!("CARGO_PKG_VERSION")), None, None)
        .expect("version-filtered project detail");
    assert_eq!(det_ver.overview.total_calls, det.overview.total_calls);
    assert_eq!(det_ver.routing.direct_ops, det.routing.direct_ops);
}
