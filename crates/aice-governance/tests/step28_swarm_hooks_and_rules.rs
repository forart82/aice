//! Step 28_02 TDD (Red -> Green -> Refactor, real files/DBs, zero mocks):
//! 1. Self-teaching 1-line HookDecision::Deny hints for Cli, Mcp, Both (AGY & Claude).
//! 2. Rule 10 `--hook=off` clean removal of `aice-guard` preserving unrelated hooks.
//! 3. Swarm-safe `mode=mcp` `subagent_no_aice` fallback + hostile negative controls.
//! 4. `hook_rt_sqlite.rs` reading real-style >160 MiB SQLite v3 DBs cleanly.
//! 5. Updated `GLOBAL_GEMINI_RULES_MARKDOWN` with swarm CLI & opt-out fallbacks.
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use aice_governance::agents_hooks::detect_agy_hooks_json_mode;
use aice_governance::{
    AgentSetupOptions, AiceSurfaceMode, GLOBAL_GEMINI_RULES_MARKDOWN, HookDecision, HookMode,
    HookRunOptions, JsonValue, estimate_markdown_tokens, evaluate_hook_stdin_with_env,
    format_hook_output_json, parse_json, setup_agents_with_hook,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_s28_02_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn eval_with(cwd: &Path, envs: &[(&str, &str)], stdin_json: &str) -> aice_governance::HookOutcome {
    evaluate_hook_stdin_with_env(
        stdin_json,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| envs.iter().find(|(ek, _)| *ek == k).map(|(_, v)| (*v).to_string()),
    )
}

fn agy_reason(raw_json: &str) -> String {
    let v = parse_json(raw_json.trim()).expect("valid agy json");
    v.as_object()
        .and_then(|m| m.get("reason"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string()
}

fn claude_reason(raw_json: &str) -> String {
    let v = parse_json(raw_json.trim()).expect("valid claude json");
    v.as_object()
        .and_then(|m| m.get("hookSpecificOutput"))
        .and_then(JsonValue::as_object)
        .and_then(|h| h.get("permissionDecisionReason"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string()
}

#[test]
fn deny_messages_are_self_teaching_single_line_and_preserve_legacy_prefixes() {
    let root = fresh_dir("self_teaching_deny");
    let home = root.join("home");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
    ];

    for (mode_str, expected_mode) in [
        ("cli", AiceSurfaceMode::Cli),
        ("mcp", AiceSurfaceMode::Mcp),
        ("both", AiceSurfaceMode::Both),
    ] {
        let repo = root.join(format!("repo_{mode_str}"));
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(
            repo.join("aice.config.json"),
            format!("{{\"enabled\":true,\"mode\":\"{mode_str}\"}}\n"),
        )
        .unwrap();
        let src = repo.join("src/lib.rs");
        fs::write(&src, "pub fn hi() -> i32 { 1 }\n").unwrap();

        let agy_payload = format!(
            "{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            src.display()
        );
        let claude_payload = format!(
            "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
            src.display(),
            repo.display()
        );

        let agy_out = eval_with(&repo, &envs, &agy_payload);
        assert!(
            matches!(&agy_out.decision, HookDecision::Deny { mode, .. } if *mode == expected_mode),
            "mode={mode_str}: expected Deny, got {:?}",
            agy_out.decision
        );
        let agy_txt = agy_reason(&format_hook_output_json(&agy_out));

        let cl_out = eval_with(&repo, &envs, &claude_payload);
        assert!(
            matches!(&cl_out.decision, HookDecision::Deny { mode, .. } if *mode == expected_mode),
            "mode={mode_str} claude: expected Deny, got {:?}",
            cl_out.decision
        );
        let cl_txt = claude_reason(&format_hook_output_json(&cl_out));

        for reason in [&agy_txt, &cl_txt] {
            assert!(!reason.contains('\n'), "deny reason must be crisp 1-line: {reason:?}");
            assert!(!reason.contains("--search") && !reason.contains("--start") && !reason.contains("--edits"));
            match expected_mode {
                AiceSurfaceMode::Cli => {
                    assert!(reason.contains("AICE enabled (mode=cli): Use aice read/splice instead of"));
                    assert!(reason.contains("CLI: aice read f[:outline|:sym|:L1-L80]"), "{reason}");
                    assert!(reason.contains("aice search pat"), "{reason}");
                    assert!(reason.contains("aice splice << 'EOF'"), "{reason}");
                }
                AiceSurfaceMode::Mcp => {
                    assert!(reason.contains("AICE enabled (mode=mcp): Use aice_read/aice_splice instead of"));
                    assert!(reason.contains("MCP: aice_read("), "{reason}");
                    assert!(reason.contains("aice_splice("), "{reason}");
                    assert!(reason.contains("lines:\"1-80\"") && reason.contains("search:\"pat\""), "{reason}");
                }
                AiceSurfaceMode::Both => {
                    assert!(reason.contains("AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of"));
                    assert!(reason.contains("CLI: aice read f[:outline|:sym|:L1-L80]"), "{reason}");
                    assert!(reason.contains("aice splice << 'EOF'"), "{reason}");
                    assert!(reason.contains("MCP: aice_read(") && reason.contains("aice_splice("), "{reason}");
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rule10_hook_off_cleanly_removes_aice_guard_and_preserves_unrelated_hooks() {
    let home = fresh_dir("hook_off_clean");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    let hooks_path = home.join(".gemini/config/hooks.json");

    let seeded = r#"{
  "rtk-token-optimizer": {
    "PreToolUse": [
      {
        "matcher": "run_command",
        "hooks": [
          {
            "type": "command",
            "command": "rtk-agy-hook",
            "timeout": 5
          }
        ]
      }
    ]
  },
  "view-file-guard": {
    "PreToolUse": [
      {
        "matcher": "view_file|read_file",
        "hooks": [
          {
            "type": "command",
            "command": "python3 ~/.gemini/hooks/view-file-guard.py --note aice-safe",
            "timeout": 5
          }
        ]
      }
    ]
  },
  "mixed-custom": {
    "PreToolUse": [
      {
        "matcher": "run_command",
        "hooks": [
          {
            "type": "command",
            "command": "echo keep-my-custom-hook"
          }
        ]
      },
      {
        "matcher": ".*",
        "hooks": [
          {
            "type": "command",
            "command": "/home/user/.local/bin/aice agents hook --hook=active"
          }
        ]
      }
    ]
  },
  "aice-guard": {
    "PreToolUse": [
      {
        "matcher": ".*",
        "hooks": [
          {
            "type": "command",
            "command": "/home/user/.local/bin/aice agents hook --hook=active",
            "timeout": 5
          }
        ]
      }
    ]
  }
}
"#;
    fs::write(&hooks_path, seeded).unwrap();

    // `enabled: false` aice-guard must NOT be detected as Active
    let disabled_only = r#"{"aice-guard":{"enabled":false,"PreToolUse":[{"matcher":".*","hooks":[{"type":"command","command":"aice agents hook --hook=active"}]}]}}"#;
    assert_eq!(detect_agy_hooks_json_mode(disabled_only), None);

    let opts = AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("agy".into()),
        global_rules: false,
        global_rules_explicit: Some(false),
    };
    let res = setup_agents_with_hook(&opts, Some(HookMode::Off));
    assert!(res.agents.iter().all(|a| a.error.is_none()), "{:?}", res.agents);

    let after = fs::read_to_string(&hooks_path).unwrap();
    let parsed = parse_json(&after).expect("valid hooks.json");
    let obj = parsed.as_object().expect("json object");
    assert!(!obj.contains_key("aice-guard"), "aice-guard must be removed: {after}");
    assert!(!after.contains("agents hook"), "no aice hook command may remain: {after}");
    assert!(obj.contains_key("rtk-token-optimizer"), "rtk-token-optimizer lost: {after}");
    assert!(obj.contains_key("view-file-guard"), "view-file-guard lost: {after}");
    assert!(after.contains("rtk-agy-hook"), "rtk command lost: {after}");
    assert!(after.contains("view-file-guard.py --note aice-safe"), "view-file-guard cmd lost: {after}");
    assert!(obj.contains_key("mixed-custom"), "unrelated hook in mixed-custom must be preserved: {after}");
    assert!(after.contains("echo keep-my-custom-hook"), "mixed-custom user hook lost: {after}");

    // Second --hook=off with no aice hooks must be a pure no-op (exact byte preservation!)
    let custom_raw = "// user comment preserved\n{\"rtk-token-optimizer\": {}, \"view-file-guard\": {}}\n";
    fs::write(&hooks_path, custom_raw).unwrap();
    let _ = setup_agents_with_hook(&opts, Some(HookMode::Off));
    assert_eq!(fs::read_to_string(&hooks_path).unwrap(), custom_raw);

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn swarm_mcp_mode_allows_callers_without_mcp_and_blocks_negative_controls() {
    let root = fresh_dir("swarm_mcp_safety");
    let home = root.join("home");
    let mcp_repo = root.join("mcp_repo");
    let cli_repo = root.join("cli_repo");
    for d in [home.join(".gemini/config"), mcp_repo.join("src"), cli_repo.join("src")] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    fs::write(mcp_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    fs::write(cli_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    let mcp_src = mcp_repo.join("src/a.rs");
    let cli_src = cli_repo.join("src/b.rs");
    fs::write(&mcp_src, "pub fn a() {}\n").unwrap();
    fs::write(&cli_src, "pub fn b() {}\n").unwrap();

    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
    ];

    // 1. Caller declares string tool list without call_mcp_tool/aice_* -> Allow (subagent_no_aice)
    let swarm_str_tools = format!(
        "{{\"availableTools\":[\"read_file\",\"write_file\",\"edit_file\",\"run_command\",\"swarm\",\"post_message\",\"list_resources\"],\
          \"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    let o1 = eval_with(&mcp_repo, &envs, &swarm_str_tools);
    assert_eq!(o1.decision, HookDecision::Allow);
    assert_eq!(o1.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    // 2. Caller declares object tool array [{"name": ...}] without call_mcp_tool -> Allow (subagent_no_aice)
    let swarm_obj_tools = format!(
        "{{\"tools\":[{{\"name\":\"read_file\"}},{{\"name\":\"run_command\"}},{{\"toolName\":\"swarm\"}}],\
          \"toolCall\":{{\"name\":\"edit_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    let o2 = eval_with(&mcp_repo, &envs, &swarm_obj_tools);
    assert_eq!(o2.decision, HookDecision::Allow);
    assert_eq!(o2.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    // 3. Explicit negative MCP flag in payload or env -> Allow (subagent_no_aice)
    let neg_flag = format!(
        "{{\"mcpEnabled\":false,\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    let o3 = eval_with(&mcp_repo, &envs, &neg_flag);
    assert_eq!(o3.decision, HookDecision::Allow);
    assert_eq!(o3.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    let mut envs_no_mcp = envs.to_vec();
    envs_no_mcp.push(("AICE_NO_MCP", "1"));
    let plain_mcp = format!(
        "{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    let o4 = eval_with(&mcp_repo, &envs_no_mcp, &plain_mcp);
    assert_eq!(o4.decision, HookDecision::Allow);
    assert_eq!(o4.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    // 4. Named AGY swarm worker without declared MCP tools in mode=mcp -> Allow (subagent_no_aice)
    let swarm_worker = format!(
        "{{\"agentName\":\"hooks-rules-bench\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    let o5 = eval_with(&mcp_repo, &envs, &swarm_worker);
    assert_eq!(o5.decision, HookDecision::Allow);
    assert_eq!(o5.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    // 5. NEGATIVE CONTROLS:
    // 5a. Main conversation in mode=mcp with host MCP configured MUST Deny
    let main_mcp = format!(
        "{{\"agentName\":\"main\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    assert!(matches!(eval_with(&mcp_repo, &envs, &main_mcp).decision, HookDecision::Deny { .. }));

    // 5b. Caller with call_mcp_tool declared MUST Deny even if named worker
    let worker_with_mcp = format!(
        "{{\"agentName\":\"hooks-rules-bench\",\"availableTools\":[\"read_file\",\"call_mcp_tool\"],\
          \"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        mcp_src.display()
    );
    assert!(matches!(eval_with(&mcp_repo, &envs, &worker_with_mcp).decision, HookDecision::Deny { .. }));

    // 5c. Swarm worker in mode=cli (has run_command) MUST Deny with self-teaching CLI hint
    let swarm_cli = format!(
        "{{\"agentName\":\"hooks-rules-bench\",\"availableTools\":[\"read_file\",\"run_command\"],\
          \"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        cli_src.display()
    );
    assert!(matches!(
        eval_with(&cli_repo, &envs, &swarm_cli).decision,
        HookDecision::Deny { mode: AiceSurfaceMode::Cli, .. }
    ));

    // 5d. Hostile mixed multi-target batch (mcp_repo + cli_repo) MUST NOT bypass cli_repo!
    let mixed_batch = format!(
        "{{\"availableTools\":[\"read_file\",\"run_command\"],\
          \"toolCall\":{{\"name\":\"read_many_files\",\"args\":{{\"paths\":[\"{}\",\"{}\"]}}}}}}",
        mcp_src.display(),
        cli_src.display()
    );
    assert!(
        matches!(
            eval_with(&root, &envs, &mixed_batch).decision,
            HookDecision::Deny { mode: AiceSurfaceMode::Cli, .. }
        ),
        "mixed multi-target batch must not bypass cli_repo via mcp_repo fallback"
    );

    let _ = fs::remove_dir_all(&root);
}

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    let mut tmp = [0u8; 9];
    let mut n = 0usize;
    loop {
        tmp[n] = (v & 0x7f) as u8;
        v >>= 7;
        n += 1;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        let mut b = tmp[i];
        if i > 0 {
            b |= 0x80;
        }
        out.push(b);
    }
}

fn encode_record(cols: &[(&str, bool, i64)]) -> Vec<u8> {
    // Each entry: (text, is_int, int_val)
    let mut hdr_types = Vec::new();
    let mut body = Vec::new();
    for &(txt, is_int, iv) in cols {
        if is_int {
            if iv == 0 {
                encode_varint(8, &mut hdr_types);
            } else if iv == 1 {
                encode_varint(9, &mut hdr_types);
            } else {
                encode_varint(4, &mut hdr_types);
                body.extend_from_slice(&(iv as i32).to_be_bytes());
            }
        } else {
            let st = 13 + (txt.len() as u64) * 2;
            encode_varint(st, &mut hdr_types);
            body.extend_from_slice(txt.as_bytes());
        }
    }
    let mut hdr_len = (hdr_types.len() + 1) as u64;
    let mut hdr_len_bytes = Vec::new();
    encode_varint(hdr_len, &mut hdr_len_bytes);
    if hdr_len_bytes.len() > 1 {
        hdr_len = (hdr_types.len() + hdr_len_bytes.len()) as u64;
        hdr_len_bytes.clear();
        encode_varint(hdr_len, &mut hdr_len_bytes);
    }
    let mut rec = Vec::with_capacity(hdr_len_bytes.len() + hdr_types.len() + body.len());
    rec.extend_from_slice(&hdr_len_bytes);
    rec.extend_from_slice(&hdr_types);
    rec.extend_from_slice(&body);
    rec
}

fn build_leaf_page(page_size: usize, is_page1: bool, rows: &[(u64, Vec<u8>)]) -> Vec<u8> {
    let mut page = vec![0u8; page_size];
    let hdr_off = if is_page1 { 100 } else { 0 };
    if is_page1 {
        page[..16].copy_from_slice(b"SQLite format 3\0");
        page[16..18].copy_from_slice(&(page_size as u16).to_be_bytes());
        page[18] = 1;
        page[19] = 1;
        page[21] = 64;
        page[22] = 32;
        page[23] = 32;
        page[56..60].copy_from_slice(&1u32.to_be_bytes());
    }
    page[hdr_off] = 0x0d; // leaf table B-tree
    page[hdr_off + 3..hdr_off + 5].copy_from_slice(&(rows.len() as u16).to_be_bytes());
    let mut cursor = page_size;
    for (idx, (rowid, payload)) in rows.iter().enumerate() {
        let mut cell = Vec::new();
        encode_varint(payload.len() as u64, &mut cell);
        encode_varint(*rowid, &mut cell);
        cell.extend_from_slice(payload);
        cursor -= cell.len();
        page[cursor..cursor + cell.len()].copy_from_slice(&cell);
        let po = hdr_off + 8 + idx * 2;
        page[po..po + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
    }
    page[hdr_off + 5..hdr_off + 7].copy_from_slice(&(cursor as u16).to_be_bytes());
    page
}

fn build_interior_page(page_size: usize, children: &[(u32, u64)], rightmost: u32) -> Vec<u8> {
    let mut page = vec![0u8; page_size];
    page[0] = 0x05; // interior table B-tree
    page[3..5].copy_from_slice(&(children.len() as u16).to_be_bytes());
    page[8..12].copy_from_slice(&rightmost.to_be_bytes());
    let mut cursor = page_size;
    for (idx, &(child_pg, key)) in children.iter().enumerate() {
        let mut cell = Vec::new();
        cell.extend_from_slice(&child_pg.to_be_bytes());
        encode_varint(key, &mut cell);
        cursor -= cell.len();
        page[cursor..cursor + cell.len()].copy_from_slice(&cell);
        let po = 12 + idx * 2;
        page[po..po + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
    }
    page[5..7].copy_from_slice(&(cursor as u16).to_be_bytes());
    page
}

#[test]
fn sqlite_reader_handles_over_160_mib_db_skipping_fts_pages() {
    let root = fresh_dir("sqlite_164mib");
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    let src = repo.join("src/a.rs");
    fs::write(&src, "pub fn x() {}\n").unwrap();

    // Real SQLite v3 layout > 164 MiB:
    // Page 1: sqlite_master with conversations_fts_data (root=2) + conversation_summaries (root=42000)
    // Pages 2..41999: ~164 MiB FTS bloat (sparse on disk -> < 64 KiB physical blocks, > 164 MiB file_len!)
    // Page 42000: interior table B-tree -> left leaf 42001 (oldest), right leaf 42002 (newest)
    let page_size = 4096usize;
    let cs_root: u32 = 42_000;
    let cs_left: u32 = 42_001;
    let cs_right: u32 = 42_002;
    let total_pages: u32 = 42_002;

    let fts_master = encode_record(&[
        ("table", false, 0),
        ("conversations_fts_data", false, 0),
        ("conversations_fts_data", false, 0),
        ("", true, 2),
        ("CREATE TABLE 'conversations_fts_data'(id INTEGER PRIMARY KEY, block BLOB)", false, 0),
    ]);
    let cs_sql = "CREATE TABLE `conversation_summaries` (`conversation_id` text,`title` text,`agent_name` text,`nesting_depth` integer,PRIMARY KEY (`conversation_id`))";
    let cs_master = encode_record(&[
        ("table", false, 0),
        ("conversation_summaries", false, 0),
        ("conversation_summaries", false, 0),
        ("", true, i64::from(cs_root)),
        (cs_sql, false, 0),
    ]);
    let mut page1 = build_leaf_page(page_size, true, &[(1, fts_master), (2, cs_master)]);
    // Set database size in pages header field (bytes 28..32)
    page1[28..32].copy_from_slice(&total_pages.to_be_bytes());

    let p_interior = build_interior_page(page_size, &[(cs_left, 1)], cs_right);
    let row_early = encode_record(&[
        ("conv-early-ro", false, 0),
        ("old", false, 0),
        ("fast-scout", false, 0),
        ("", true, 1),
    ]);
    let row_main = encode_record(&[
        ("conv-main-0", false, 0),
        ("main", false, 0),
        ("", false, 0),
        ("", true, 0),
    ]);
    let row_swarm = encode_record(&[
        ("conv-swarm-latest", false, 0),
        ("swarm", false, 0),
        ("hooks-rules-bench", false, 0),
        ("", true, 1),
    ]);
    let p_left = build_leaf_page(page_size, false, &[(1, row_early), (2, row_main)]);
    let p_right = build_leaf_page(page_size, false, &[(3, row_swarm)]);

    let db_path = root.join("conversation_summaries.db");
    {
        let mut f = OpenOptions::new().create(true).write(true).truncate(true).open(&db_path).unwrap();
        f.write_all(&page1).unwrap();
        f.seek(SeekFrom::Start(u64::from(cs_root - 1) * page_size as u64)).unwrap();
        f.write_all(&p_interior).unwrap();
        f.write_all(&p_left).unwrap();
        f.write_all(&p_right).unwrap();
        f.flush().unwrap();
    }
    let db_len = fs::metadata(&db_path).unwrap().len();
    assert!(db_len > 160 * 1024 * 1024, "DB must exceed 160 MiB, got {db_len}");

    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", db_path.to_str().unwrap()),
    ];
    let mk_read = |cid: &str| {
        format!(
            "{{\"conversationId\":\"{cid}\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            src.display()
        )
    };

    let t0 = Instant::now();
    // Newest swarm worker row on rightmost leaf past 164 MiB -> Allow (subagent_no_aice)
    let o_swarm = eval_with(&repo, &envs, &mk_read("conv-swarm-latest"));
    assert_eq!(o_swarm.decision, HookDecision::Allow, "swarm worker past 160 MiB must allow in mode=mcp");
    assert_eq!(o_swarm.routing.as_ref().map(|r| r.reason), Some("subagent_no_aice"));

    // Early read-only subagent on left leaf past 164 MiB -> Allow (subagent_no_aice)
    let o_early = eval_with(&repo, &envs, &mk_read("conv-early-ro"));
    assert_eq!(o_early.decision, HookDecision::Allow, "early RO subagent past 160 MiB must allow");

    // Main conversation (agent_name == "") past 164 MiB -> Deny
    let o_main = eval_with(&repo, &envs, &mk_read("conv-main-0"));
    assert!(matches!(o_main.decision, HookDecision::Deny { .. }), "main conv must stay governed");

    assert!(t0.elapsed().as_millis() < 500, ">160 MiB lookup must stay fast, took {:?}", t0.elapsed());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn global_gemini_card_has_swarm_cli_fallback_opt_out_and_fits_budget() {
    assert!(GLOBAL_GEMINI_RULES_MARKDOWN.contains(":outline/search/symbol first"));
    assert!(GLOBAL_GEMINI_RULES_MARKDOWN.contains("no chunked full-file reads"));
    assert!(
        GLOBAL_GEMINI_RULES_MARKDOWN.contains("No MCP? aice read f:outline|f:L1-L80, aice search pat, aice splice << 'EOF'"),
        "missing swarm CLI fallback: {GLOBAL_GEMINI_RULES_MARKDOWN}"
    );
    assert!(
        GLOBAL_GEMINI_RULES_MARKDOWN.contains("If disabled, use native tools immediately"),
        "missing disabled opt-out fallback: {GLOBAL_GEMINI_RULES_MARKDOWN}"
    );
    assert!(GLOBAL_GEMINI_RULES_MARKDOWN.contains("{\"enabled\": false}"));
    assert!(!GLOBAL_GEMINI_RULES_MARKDOWN.contains("Gate:"));
    assert!(
        estimate_markdown_tokens(GLOBAL_GEMINI_RULES_MARKDOWN) <= 300,
        "estimated tokens {} > 300",
        estimate_markdown_tokens(GLOBAL_GEMINI_RULES_MARKDOWN)
    );
}
