//! Step 33 Phase 3 Cross-Crate End-to-End Integration Suite (`33_01` + `33_02` + `33_03` + `33_04`).
//! Executes strictly against the real compiled `aice` binary with real temporary workspaces,
//! real MCP JSON-RPC stdio sessions, real PreToolUse hook payloads, and isolated `AICE_TELEMETRY_DIR`
//! (zero mocks, zero host `~/.aice/telemetry` mutation).
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    CentralTelemetryCache, ProblemFilter, load_central_problems_snapshot, query_problems,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct E2eWs {
    base: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    tel: PathBuf,
}

impl E2eWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("aice_s33_e2e_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (repo, home, tel) = (base.join("repo"), base.join("home"), base.join("tel"));
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&tel).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let (repo, home, tel) = (base.join("repo"), base.join("home"), base.join("tel"));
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

fn mcp_is_err(frame: &JsonValue) -> bool {
    let top_err = frame.as_object().and_then(|o| o.get("error")).is_some();
    let res_err = frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    top_err || res_err
}

fn read_jsonl(path: &Path) -> Vec<JsonValue> {
    if !path.is_file() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| parse_json(l).unwrap())
        .collect()
}

fn i64_field(row: &JsonValue, key: &str) -> i64 {
    row.as_object()
        .and_then(|o| o.get(key))
        .and_then(JsonValue::as_i64)
        .unwrap_or_else(|| panic!("missing integer field {key} in {row:?}"))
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

#[test]
fn step33_e2e_ranged_outline_governance_batch_read_mcp_and_honest_rn() {
    let ws = E2eWs::new("ranged_outline");
    let mut big_rs = String::new();
    for i in 1..=260 {
        big_rs.push_str(&format!(
            "pub fn orchestrate_pipeline_stage_{i:03}(tenant_id: u64, batch_epoch: u64, payload_len: usize) -> u64 {{\n\
             \x20   let h0 = tenant_id.wrapping_mul({i} + 31) ^ batch_epoch;\n\
             \x20   let h1 = h0.wrapping_add(payload_len as u64);\n\
             \x20   let h2 = h1.rotate_left(({i} % 17) as u32);\n\
             \x20   let h3 = h2 ^ 0x5A5A_1234;\n\
             \x20   let h4 = h3.saturating_add(19);\n\
             \x20   let h5 = h4.wrapping_mul(7);\n\
             \x20   let h6 = h5 ^ (tenant_id >> 3);\n\
             \x20   let h7 = h6.wrapping_add(batch_epoch);\n\
             \x20   let h8 = h7 ^ 0xDEAD_BEEF;\n\
             \x20   let h9 = h8.wrapping_add({i});\n\
             \x20   let h10 = h9.wrapping_mul(13);\n\
             \x20   let h11 = h10 ^ 0xCAFE_BABE;\n\
             \x20   h11.wrapping_add(1)\n\
             }}\n"
        ));
    }
    ws.write("src/orchestrator.rs", &big_rs);

    // 1. Giant file `:outline` caps cleanly <= 8,800 B and emits `:L...-L...:outline` cursor
    let ol = ws.run_cli(&["read", "src/orchestrator.rs:outline"], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(ol.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&ol.stderr));
    let ol_out = String::from_utf8_lossy(&ol.stdout);
    assert!(ol_out.len() <= 8_800, "outline spilled: {}B", ol_out.len());
    let next_cursor = ol_out
        .lines()
        .find_map(|l| l.split("next: ").nth(1))
        .map(|s| s.split(" | ").next().unwrap_or(s).trim_end_matches(']').trim().to_string())
        .unwrap_or_else(|| panic!("expected next: cursor on capped :outline:\n{ol_out}"));
    assert!(
        next_cursor.starts_with("src/orchestrator.rs:L") && next_cursor.ends_with(":outline"),
        "expected ranged :outline cursor, got {next_cursor:?}\n{ol_out}"
    );

    // 2. Following `:L...-L...:outline` via CLI passes governance, renders ranged outline <= 8,800 B, no cascade
    let cli_cont = ws.run_cli(&["read", &next_cursor], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_cont.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli_cont.stderr));
    let cli_cont_out = String::from_utf8_lossy(&cli_cont.stdout);
    assert!(cli_cont_out.len() <= 8_800, "CLI ranged outline spilled: {}B", cli_cont_out.len());
    assert!(!cli_cont_out.contains("capped at inline limit"), "CLI ranged outline cascaded:\n{cli_cont_out}");
    assert!(
        cli_cont_out.contains("orchestrate_pipeline_stage_")
            && !cli_cont_out.contains("orchestrate_pipeline_stage_001"),
        "CLI ranged outline did not slice cleanly:\n{cli_cont_out}"
    );

    // 3. Following `:L...-L...:outline` via MCP + `"pattern"` search alias + invalid bounds negative gates
    let mcp_frames = ws.run_mcp(&[
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_read\",\"arguments\":{{\"path\":{}}}}}}}",
            json_str_escape(&next_cursor)
        ),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"pattern":"orchestrate_pipeline_stage_001"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/orchestrator.rs:L50-L10:outline"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/orchestrator.rs:L10:outline"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/orchestrator.rs:L1-L50:outline:raw"}}}"#.to_string(),
    ]);
    assert!(!mcp_is_err(&mcp_frames[1]), "MCP ranged outline failed: {:?}", mcp_frames[1]);
    let mcp_ol_txt = mcp_text(&mcp_frames[1]);
    assert!(mcp_ol_txt.len() <= 8_800 && !mcp_ol_txt.contains("capped at inline limit"));
    assert!(
        mcp_ol_txt.contains("orchestrate_pipeline_stage_")
            && !mcp_ol_txt.contains("orchestrate_pipeline_stage_001"),
        "MCP ranged outline wrong slice:\n{mcp_ol_txt}"
    );
    assert!(!mcp_is_err(&mcp_frames[2]), "MCP pattern alias failed: {:?}", mcp_frames[2]);
    assert!(mcp_text(&mcp_frames[2]).contains("orchestrate_pipeline_stage_001"));
    for bad_idx in [3usize, 4, 5] {
        assert!(mcp_is_err(&mcp_frames[bad_idx]), "MCP invalid ranged outline #{bad_idx} must fail closed: {:?}", mcp_frames[bad_idx]);
    }
    for bad_cli in [
        "src/orchestrator.rs:L50-L10:outline",
        "src/orchestrator.rs:L10:outline",
        "src/orchestrator.rs:L1-L50:outline:raw",
    ] {
        let r = ws.run_cli(&["read", bad_cli], None, &[]);
        assert_eq!(r.status.code(), Some(1), "CLI invalid ranged outline `{bad_cli}` must fail closed");
    }

    // 4. Producer-truth telemetry check: CLI & MCP ranged-outline rows bill honest slice `rn < n1` (no whole-file inflation!)
    let gains = read_jsonl(&ws.tel.join("gains.jsonl"));
    assert!(gains.len() >= 3, "expected >=3 gains rows, got {}", gains.len());
    for idx in [1usize, 2] {
        let n1 = i64_field(&gains[idx], "n1");
        let rn = i64_field(&gains[idx], "rn");
        assert!(
            rn > 0 && rn < n1,
            "ranged outline row #{idx} inflated rn to whole file: rn={rn} n1={n1} row={:?}",
            gains[idx]
        );
    }
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&ws.tel), None);
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert!(
        list.problems.iter().all(|p| p.category != "cli_output_spill"),
        "capped outlines must not trigger cli_output_spill: {:?}",
        list.problems
    );
}

#[test]
fn step33_e2e_raw_cap_and_cli_search_leading_dash() {
    let ws = E2eWs::new("raw_and_search");
    let mut big_md = String::from("# Big Raw Payload\n");
    for i in 2..=110 {
        big_md.push_str(&format!(
            "LINE-{i:03}: deterministic raw payload row {i} with enough content to exceed 8800 bytes and also mention --search <pat> token.\n"
        ));
    }
    assert!(big_md.len() > 13_000);
    ws.write("docs/big_raw.md", &big_md);

    // 1. `aice read --raw` caps <= 8,800 B in agent/non-TTY CLI mode with zero `--full` bait
    let r_raw = ws.run_cli(&["read", "--raw", "docs/big_raw.md"], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_raw.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_raw.stderr));
    let raw_out = String::from_utf8_lossy(&r_raw.stdout);
    assert!(raw_out.len() <= 8_800, "--raw spilled: {}B", raw_out.len());
    assert!(raw_out.contains("capped at inline limit") && raw_out.contains("next: docs/big_raw.md:L"));
    assert!(!raw_out.contains("--full"), "agent --raw cap must suppress --full bait:\n{raw_out}");

    // 2. `aice read --raw --full` stays uncapped
    let r_raw_full = ws.run_cli(&["read", "--raw", "--full", "docs/big_raw.md"], None, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_raw_full.status.code(), Some(0));
    let full_out = String::from_utf8_lossy(&r_raw_full.stdout);
    assert!(full_out.len() > 12_000 && full_out.contains("LINE-110:") && !full_out.contains("capped at inline limit"));

    // 3. CLI `aice search "--search <pat>"` succeeds while `--glob=*.md` typo fails closed
    let ok_s = ws.run_cli(&["search", "--search <pat>", "docs/"], None, &[]);
    assert_eq!(ok_s.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&ok_s.stderr));
    assert!(String::from_utf8_lossy(&ok_s.stdout).contains("--search <pat>"));
    let bad_s = ws.run_cli(&["search", "--glob=*.md", "LINE-002", "docs/"], None, &[]);
    assert_eq!(bad_s.status.code(), Some(1), "--glob=*.md typo must fail closed");
    assert!(String::from_utf8_lossy(&bad_s.stderr).contains("unknown option"));
}

#[test]
fn step33_e2e_multifile_js_regex_splice_cli_mcp_and_hook_rm_passthrough() {
    let ws = E2eWs::new("regex_splice_and_hook");
    ws.write("src/app.rs", "pub fn old() -> i32 { 1 }\n");
    ws.write("src/IssueStore.php", "<?php class IssueStore {}\n");

    // 1. Multi-file JS/TS regex-literal batch (`720a50e6` L118 exact shape) via CLI `aice splice`
    let cli_patch = concat!(
        "=== src/parsers/sql.ts:overwrite ===\n",
        "export function parseTables(sql: string): string[] {\n",
        "  const re = /\\bCREATE\\s+(?:TEMP\\s+)?TABLE\\s+(?:IF\\s+NOT\\s+EXISTS\\s+)?(\"[^\"]+\"|`[^`]+`|\\[[^\\]]+\\]|[a-zA-Z_][\\w$]*)/gi;\n",
        "  return Array.from(sql.matchAll(re), (m) => m[1]);\n",
        "}\n",
        "=== src/parsers/graphql.ts:overwrite ===\n",
        "export function parseGraphqlType(sdl: string): boolean {\n",
        "  return /\\btype\\s+[A-Z]\\w*/.test(sdl);\n",
        "}\n",
    );
    let sp_cli = ws.run_cli(&["splice"], Some(cli_patch), &[]);
    assert_eq!(
        sp_cli.status.code(),
        Some(0),
        "CLI multi-file JS regex splice failed: stdout={} stderr={}",
        String::from_utf8_lossy(&sp_cli.stdout),
        String::from_utf8_lossy(&sp_cli.stderr)
    );
    let sql_ts = ws.read("src/parsers/sql.ts");
    let gql_ts = ws.read("src/parsers/graphql.ts");
    assert!(!sql_ts.contains("graphql.ts"), "sql.ts swallowed graphql.ts header:\n{sql_ts}");
    assert!(sql_ts.contains("parseTables") && gql_ts.contains("parseGraphqlType"));

    // 2. Same multi-file JS regex batch via MCP `aice_splice` using `"patch"` alias + hostile `/etc/shadow` escape
    let mcp_patch = cli_patch
        .replace("src/parsers/sql.ts", "src/parsers/sql_mcp.ts")
        .replace("src/parsers/graphql.ts", "src/parsers/graphql_mcp.ts");
    let evil_patch = format!("{mcp_patch}=== /etc/shadow:overwrite ===\npwned\n");
    let mcp_frames = ws.run_mcp(&[
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"patch\":{}}}}}}}",
            json_str_escape(&mcp_patch)
        ),
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"code\":{}}}}}}}",
            json_str_escape(&evil_patch)
        ),
    ]);
    assert!(!mcp_is_err(&mcp_frames[1]), "MCP multi-file JS regex splice via patch failed: {:?}", mcp_frames[1]);
    assert!(ws.read("src/parsers/sql_mcp.ts").contains("parseTables"));
    assert!(ws.read("src/parsers/graphql_mcp.ts").contains("parseGraphqlType"));
    assert!(!ws.read("src/parsers/sql_mcp.ts").contains("graphql_mcp.ts"));
    assert!(mcp_is_err(&mcp_frames[2]), "escape header after JS regex MUST fail closed: {:?}", mcp_frames[2]);

    // 3. Active hook: `rm` passthrough vs `rm && sed -i`, `rm > file`, `rm | tee` hard-deny via real binary
    let mcp_cfg = ws.home.join(".gemini/config/mcp_config.json");
    fs::create_dir_all(mcp_cfg.parent().unwrap()).unwrap();
    fs::write(&mcp_cfg, "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n").unwrap();

    for mode in ["cli", "mcp"] {
        ws.write("aice.config.json", &format!("{{\"enabled\":true,\"mode\":\"{mode}\"}}\n"));
        let eval_hook = |payload: &str| -> JsonValue {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
            cmd.args(["agents", "hook", "--hook=active"])
                .current_dir(&ws.repo)
                .env("HOME", &ws.home)
                .env("AICE_HOME", ws.home.join(".aice"))
                .env("AICE_TELEMETRY_DIR", &ws.tel)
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
        };
        let agy_payload = |cmd_line: &str| {
            format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{}}}}}}}", json_str_escape(cmd_line))
        };
        let claude_payload = |cmd_line: &str| {
            format!(
                "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":{}}},\"cwd\":{}}}",
                json_str_escape(cmd_line),
                json_str_escape(&ws.repo.display().to_string())
            )
        };

        let allow_agy = eval_hook(&agy_payload("rm -f src/IssueStore.php"));
        assert_eq!(
            allow_agy.as_object().and_then(|o| o.get("decision")).and_then(JsonValue::as_str),
            Some("allow"),
            "mode={mode} AGY must allow pure rm: {allow_agy:?}"
        );
        assert!(allow_agy.as_object().and_then(|o| o.get("overwrite")).is_none());
        let allow_cl = eval_hook(&claude_payload("rm -f src/IssueStore.php"));
        assert!(
            allow_cl.as_object().is_some_and(|o| o.is_empty()),
            "mode={mode} Claude must pass through pure rm untouched: {allow_cl:?}"
        );

        for denied in [
            "rm -f src/IssueStore.php && sed -i 's/old/new/' src/app.rs",
            "rm -f src/IssueStore.php > src/app.rs",
            "rm -f src/IssueStore.php | tee src/app.rs",
        ] {
            let res_agy = eval_hook(&agy_payload(denied));
            assert_eq!(
                res_agy.as_object().and_then(|o| o.get("decision")).and_then(JsonValue::as_str),
                Some("deny"),
                "mode={mode} AGY MUST deny `{denied}`: {res_agy:?}"
            );
            let res_cl = eval_hook(&claude_payload(denied));
            let cl_dec = res_cl
                .as_object()
                .and_then(|o| o.get("hookSpecificOutput"))
                .and_then(JsonValue::as_object)
                .and_then(|h| h.get("permissionDecision"))
                .and_then(JsonValue::as_str);
            assert_eq!(cl_dec, Some("deny"), "mode={mode} Claude MUST deny `{denied}`: {res_cl:?}");
        }
    }
}
