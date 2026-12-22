use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::analyze::{AnalyzeOptions, analyze_project, analyze_report_to_json};
use aice_telemetry::analyze_format::format_analyze_report;
use aice_telemetry::analyze_transcript::{
    discover_transcript_files, discover_transcript_files_in_dirs, parse_transcript_sessions,
};
use aice_telemetry::env::{detect_caller_agent_with, is_ephemeral_path};
use aice_telemetry::error_log::{
    RecordTelemetryErrorInput, is_benign_non_error_message, load_non_benign_errors_by_project,
    load_telemetry_errors, record_error_event_with,
};
use aice_telemetry::gain_format::{
    format_global_gain_dashboard_with_options, format_project_gain_detail_with_options,
};
use aice_telemetry::gain_json::{gain_report_to_json, project_detail_to_json, reset_result_to_json};
use aice_telemetry::gain_report::{GainQuery, build_gain_report};
use aice_telemetry::ledger::{
    append_routing_event, check_routing_ledger_health, load_routing_events, load_telemetry_events,
    reset_telemetry_history,
};
use aice_telemetry::meter::{TelemetryRichInput, meter_rich_payload_with};
use aice_telemetry::record::TelemetryEvent;
use aice_telemetry::routing::RoutingEvent;
use aice_telemetry::time_hash::parse_iso_to_epoch_ms;
use aice_telemetry::{TelemetryOpKind, count_cl100k};

static M2_SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = M2_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_m2_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

#[test]
fn m2_routing_jsonl_anti_double_counting_reset_and_doctor_health() {
    let root = fresh_dir("routing");
    let ws = root.join("proj_r");
    fs::create_dir_all(&ws).unwrap();
    let gains = root.join("gains.jsonl");
    let routing = root.join("routing.jsonl");

    // 1. Direct voluntary AICE read (AICE_HOOK_ROUTED unset)
    let no_hook_env = |_: &str| -> Option<String> { None };
    meter_rich_payload_with(
        &TelemetryRichInput {
            project_root: &ws,
            file_label: "src/lib.rs",
            op_kind: TelemetryOpKind::Read,
            surface_label: "cli",
            raw_baseline: "pub fn a() { let x = 1; }\n",
            emitted_payload: "fn a()\n",
            realistic_native_payload: None,
            multi_files: &[],
            language: Some("Rust"),
            agent: Some("antigravity"),
            is_search_mode: false,
            preserved_trivia_tokens: 0,
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&gains),
            record_ledger: true,
            should_meter_bpe: true,
        },
        &no_hook_env,
    );

    // 2. Hook-routed invocation (AICE_HOOK_ROUTED=1) + matching routing.jsonl hook_routed row
    let hook_env = |k: &str| -> Option<String> {
        if k == "AICE_HOOK_ROUTED" { Some("1".to_string()) } else { None }
    };
    meter_rich_payload_with(
        &TelemetryRichInput {
            project_root: &ws,
            file_label: "src/main.rs",
            op_kind: TelemetryOpKind::Read,
            surface_label: "cli",
            raw_baseline: "fn main() { println!(\"hi\"); }\n",
            emitted_payload: "fn main()\n",
            realistic_native_payload: None,
            multi_files: &[],
            language: Some("Rust"),
            agent: Some("antigravity"),
            is_search_mode: false,
            preserved_trivia_tokens: 0,
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&gains),
            record_ledger: true,
            should_meter_bpe: true,
        },
        &hook_env,
    );

    let loaded = load_telemetry_events(&gains, false);
    assert_eq!(loaded.len(), 2);
    assert!(!loaded[0].hook_routed);
    assert!(loaded[1].hook_routed, "AICE_HOOK_ROUTED=1 must set hr=1 on gains row");

    let mk_rev = |tool: &str, kind: &str, reason: &str| RoutingEvent {
        timestamp_ms: 1_765_627_000_000,
        project_root: ws.display().to_string(),
        project_name: "proj_r".to_string(),
        agent: "agy".to_string(),
        tool: tool.to_string(),
        target: "src/main.rs".to_string(),
        routing: kind.to_string(),
        reason: reason.to_string(),
        voluntary: false,
        surface: "hook".to_string(),
    };
    append_routing_event(&routing, &mk_rev("run_command", "hook_routed", "shell_read_rewrite")).unwrap();
    append_routing_event(&routing, &mk_rev("replace_file_content", "hook_blocked", "native_file_tool")).unwrap();
    append_routing_event(&routing, &mk_rev("view_file", "fallback", "multimodal_or_binary")).unwrap();
    append_routing_event(&routing, &mk_rev("view_file", "fallback", "cross_repo_read")).unwrap();

    assert_eq!(load_routing_events(&routing, false).len(), 4);

    let rep = build_gain_report(&GainQuery {
        project: Some(ws.display().to_string()),
        telemetry_path: Some(gains.clone()),
        ..Default::default()
    });
    assert_eq!(rep.routing_stats.direct_ops, 1, "must NOT double-count hook_routed as direct");
    assert_eq!(rep.routing_stats.hook_routed_ops, 1, "must NOT double-count gains hr:1 + routing.jsonl");
    assert_eq!(rep.routing_stats.hook_blocked_ops, 1);
    // Step 30: multimodal_or_binary is an expected bypass; cross_repo_read is the 1 actionable fallback.
    assert_eq!(rep.routing_stats.fallback_ops, 1);
    assert_eq!(rep.routing_stats.expected_bypass_ops, 1);
    assert_eq!(rep.routing_stats.total_fallback_ops, 2);
    assert!((rep.routing_stats.direct_pct - 25.0).abs() < 0.1);
    assert!((rep.routing_stats.non_voluntary_pct - 50.0).abs() < 0.1);
    assert!((rep.routing_stats.fallback_pct - 25.0).abs() < 0.1);
    assert_eq!(rep.routing_stats.fallback_reasons.get("multimodal_or_binary"), Some(&1));
    assert_eq!(rep.routing_stats.fallback_reasons.get("cross_repo_read"), Some(&1));

    let g_json = gain_report_to_json(&rep);
    let g_val = parse_json(&g_json).expect("valid gain json");
    let rs = g_val.as_object().unwrap().get("routingStats").and_then(JsonValue::as_object).unwrap();
    assert_eq!(rs.get("directOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rs.get("hookRoutedOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rs.get("hookBlockedOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rs.get("fallbackOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rs.get("expectedBypassOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rs.get("totalFallbackOps").and_then(JsonValue::as_u64), Some(2));

    let d_json = project_detail_to_json(&gains, false, rep.project_detail.as_ref().unwrap());
    let d_val = parse_json(&d_json).expect("valid detail json");
    assert!(d_val.as_object().unwrap().contains_key("routingStats"));

    let interactive_global = format_global_gain_dashboard_with_options(&rep, true);
    assert!(interactive_global.contains("Routing: direct=1") && interactive_global.contains("Projects (1):"));
    let interactive_detail = format_project_gain_detail_with_options(rep.project_detail.as_ref().unwrap(), true);
    assert!(interactive_detail.contains("Routing: direct=1") && interactive_detail.contains("Top Files:"));

    let reset = reset_telemetry_history(Some(&gains)).expect("reset removes routing.jsonl too");
    assert!(reset.removed_gains);
    assert!(reset.removed_routing);
    assert!(!routing.exists());
    let r_json = reset_result_to_json(&reset);
    assert!(r_json.contains("\"removedRouting\": true"));

    // Doctor health check when routing.jsonl does not exist is valid/0 events, NOT an error
    let health = check_routing_ledger_health();
    assert!(health.readable || !health.exists);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_agy_transcript_planner_response_double_encoded_args_and_wal_db() {
    let root = fresh_dir("agy_tr");
    let ws = root.join("agy_ws");
    let other_ws = root.join("other_ws");
    let brain = root.join("brain");
    let uuid1 = "64f33937-fe0c-459b-acbb-271e4b0e466e";
    let uuid2 = "11111111-2222-3333-4444-555555555555";
    let logs1 = brain.join(uuid1).join(".system_generated/logs");
    let logs2 = brain.join(uuid2).join(".system_generated/logs");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&other_ws).unwrap();
    fs::create_dir_all(&logs1).unwrap();
    fs::create_dir_all(&logs2).unwrap();
    fs::write(ws.join("src/lib.rs"), "pub fn x() {}\n").unwrap();

    // Session 1: no Active Workspaces in transcript, resolved via WAL sidecar of conversation_summaries.db!
    // Also includes sibling transcript_full.jsonl which MUST NOT double-count.
    let tr1 = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"hello\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[",
            "{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"\\\"aice\\\"\",\"ToolName\":\"\\\"aice_read\\\"\"}}}},",
            "{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"\\\"github\\\"\",\"ToolName\":\"\\\"get_issue\\\"\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"AICE_HOOK_ROUTED=1 aice read --full {ws}/src/lib.rs && head -n 5 {ws}/src/lib.rs\\\"\"}}}},",
            "{{\"name\":\"view_file\",\"args\":{{\"AbsolutePath\":\"\\\"{ws}/src/lib.rs\\\"\"}}}},",
            "{{\"name\":\"replace\",\"args\":{{\"file_path\":\"\\\"{ws}/src/lib.rs\\\"\"}}}},",
            "{{\"name\":\"list_directory\",\"args\":{{\"dir_path\":\"\\\"{ws}/src\\\"\"}}}},",
            "{{\"name\":\"search_file_content\",\"args\":{{\"directory_path\":\"\\\"{ws}/src\\\"\"}}}},",
            "{{\"name\":\"read_many_files\",\"args\":{{\"paths\":[\"\\\"{ws}/src/lib.rs\\\"\"]}}}}",
            "]}}\n",
            "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"ERROR\",\"content\":\"SyntaxFirewall blocked edit\"}}\n"
        ),
        ws = ws.display()
    );
    fs::write(logs1.join("transcript.jsonl"), &tr1).unwrap();
    fs::write(logs1.join("transcript_full.jsonl"), &tr1).unwrap();

    // Seed fake SQLite .db + -wal bytes (WAL overrides .db!)
    let mut db_bytes = Vec::new();
    db_bytes.extend_from_slice(uuid1.as_bytes());
    db_bytes.extend_from_slice(b"\x00\x01[\"file:///some/stale/path\"]");
    fs::write(root.join("conversation_summaries.db"), &db_bytes).unwrap();
    let mut wal_bytes = Vec::new();
    wal_bytes.extend_from_slice(uuid1.as_bytes());
    wal_bytes.extend_from_slice(format!("\x00\x02[\"file://{}\"]", ws.display()).as_bytes());
    fs::write(root.join("conversation_summaries.db-wal"), &wal_bytes).unwrap();

    // Session 2: explicitly belongs to other_ws, reads a file from ws cross-repo -> MUST NOT match ws!
    let tr2 = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"Active Workspaces:\\n- {other}\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"\\\"{ws}/src/lib.rs\\\"\"}}}}]}}\n"
        ),
        other = other_ws.display(),
        ws = ws.display()
    );
    fs::write(logs2.join("transcript.jsonl"), tr2).unwrap();

    let discovered = discover_transcript_files(Some(&brain));
    assert_eq!(discovered.len(), 2, "transcript_full.jsonl must be skipped when transcript.jsonl exists");

    let sessions = parse_transcript_sessions(&discovered, &ws);
    assert_eq!(sessions.len(), 1, "cross-repo read from other_ws must NOT contaminate ws");
    let s = &sessions[0];
    assert_eq!(s.conversation_id, uuid1, "must capture real UUID from parent dir, not 'transcript'");
    assert_eq!(s.llm_turns, 1);
    assert_eq!(s.aice_subcommands.get("aice_read"), Some(&1));
    assert_eq!(s.aice_subcommands.get("aice read"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("head"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("view_file"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("replace"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("list_directory"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("search_file_content"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("read_many_files"), Some(&1));
    assert_eq!(s.tool_calls_total, 9, "2 aice + 1 mcp__github__get_issue + 6 native bypasses");
    assert!(!s.native_file_bypasses.contains_key("mcp__github__get_issue"));
    assert_eq!(s.errors.len(), 1);

    let report = analyze_project(&AnalyzeOptions {
        project: Some(ws.display().to_string()),
        telemetry_path: Some(root.join("gains.jsonl")),
        transcripts_dir: Some(brain),
    });
    let json = analyze_report_to_json(&report);
    let parsed = parse_json(&json).expect("analyze json valid");
    assert!(parsed.as_object().unwrap().contains_key("routingStats"));
    assert!(format_analyze_report(&report).contains("Routing:"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_codex_sessions_and_streaming_over_16mib() {
    let root = fresh_dir("codex");
    let ws = root.join("codex_ws");
    let sess_dir = root.join("sessions/2026/12/13");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&sess_dir).unwrap();

    let fpath = sess_dir.join("rollout-big.jsonl");
    let mut big = String::new();
    big.push_str(&format!(
        "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"codex-uuid-1\",\"cwd\":\"{}\"}}}}\n",
        ws.display()
    ));
    // Pad > 16.5 MiB with neutral message lines + 1 oversized >2 MiB line that must be skipped without halting
    let pad_line = "{\"type\":\"response_item\",\"payload\":{\"type\":\"event\",\"text\":\"padding_chunk_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"}}\n";
    while big.len() < 16 * 1024 * 1024 + 512 * 1024 {
        big.push_str(pad_line);
    }
    big.push_str(&format!("{{\"type\":\"oversized\",\"blob\":\"{}\"}}\n", "Z".repeat(2_200_000)));
    big.push_str(
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"aice read src/lib.rs && awk '{print}' Cargo.toml\\\"}\",\"internal_chat_message_metadata_passthrough\":{\"turn_id\":\"t1\"}}}\n",
    );
    big.push_str(
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"custom_tool_call\",\"name\":\"apply_patch\",\"input\":\"*** Begin Patch\\n*** Update File: src/lib.rs\",\"internal_chat_message_metadata_passthrough\":{\"turn_id\":\"t1\"}}}\n",
    );
    big.push_str(
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"output\":\"Exit code: 0\\nOutput:\\nok\"}}\n",
    );
    big.push_str(
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"output\":\"Exit code: 2\\nOutput:\\npatch failed\"}}\n",
    );
    fs::write(&fpath, big).unwrap();

    let sessions = parse_transcript_sessions(&[fpath], &ws);
    assert_eq!(sessions.len(), 1, "> 16 MiB Codex session must be streamed, not skipped");
    let s = &sessions[0];
    assert_eq!(s.conversation_id, "codex-uuid-1");
    assert_eq!(s.llm_turns, 1, "turn_id deduplicates parallel calls");
    assert_eq!(s.aice_subcommands.get("aice read"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("awk"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("apply_patch"), Some(&1));
    assert_eq!(s.errors.len(), 1, "Exit code: 0 ignored, Exit code: 2 captured");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_claude_depth_12_sorted_mtime_heredoc_wrappers_mcp_and_symlinks() {
    let root = fresh_dir("claude_adv");
    let ws = root.join("my_app");
    let projects = root.join("claude_projects");
    let encoded_name = ws
        .display()
        .to_string()
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '_' | '.' | ':' | ' ') { '-' } else { c })
        .collect::<String>();
    let deep = projects.join(&encoded_name).join("a/b/c/d/e/f/g");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&deep).unwrap();

    // Symlink + cycle guard test
    #[cfg(unix)]
    {
        let link_dir = root.join("linked_projects");
        std::os::unix::fs::symlink(&projects, &link_dir).unwrap();
        let cycle = deep.join("cycle_back");
        std::os::unix::fs::symlink(&projects, &cycle).unwrap();
    }

    // Create 2060 files in a dir and ensure the newest file AFTER 2048 is retained after mtime sort!
    let many = root.join("many_2060");
    fs::create_dir_all(&many).unwrap();
    for i in 0..2060 {
        fs::write(many.join(format!("old_{i:04}.jsonl")), "{}\n").unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(25));
    let newest = many.join("aaa_newest.jsonl");
    fs::write(&newest, "{}\n").unwrap();
    let disc_many = discover_transcript_files(Some(&many));
    assert_eq!(disc_many.len(), 512);
    assert_eq!(disc_many[0], newest, "must sort by mtime BEFORE truncating to 2048");

    // Depth-8 transcript with NO cwd field (matched via encoded dir name!), heredoc body injection,
    // command wrappers, head/tail/awk/nl, and non-AICE mcp__other__ tool!
    let deep_file = deep.join("subagent-1.jsonl");
    let content = concat!(
        "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[",
        "{\"type\":\"tool_use\",\"id\":\"1\",\"name\":\"Bash\",\"input\":{\"command\":\"aice splice --stdin << 'EOF'\\n=== src/a.rs ===\\ncat fake.rs\\ngrep fake\\nfind .\\nEOF\"}},",
        "{\"type\":\"tool_use\",\"id\":\"2\",\"name\":\"Bash\",\"input\":{\"command\":\"command cat a.rs && time head -n 5 a.rs && nice -n 5 tail -n 3 a.rs && nohup env nl a.rs\"}},",
        "{\"type\":\"tool_use\",\"id\":\"3\",\"name\":\"mcp__github__list_issues\",\"input\":{}}",
        "]}}\n"
    );
    fs::write(&deep_file, content).unwrap();

    let disc_deep = discover_transcript_files(Some(&projects));
    assert!(disc_deep.contains(&deep_file), "depth > 4 must be discovered cleanly");

    let sessions = parse_transcript_sessions(&disc_deep, &ws);
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_ne!(s.workspace, "root");
    assert_eq!(s.aice_subcommands.get("aice splice"), Some(&1));
    assert!(!s.native_file_bypasses.contains_key("grep"), "heredoc body must be stripped");
    assert!(!s.native_file_bypasses.contains_key("find"), "heredoc body must be stripped");
    assert_eq!(s.native_file_bypasses.get("cat"), Some(&1), "command wrapper cat");
    assert_eq!(s.native_file_bypasses.get("head"), Some(&1), "time wrapper head");
    assert_eq!(s.native_file_bypasses.get("tail"), Some(&1), "nice wrapper tail");
    assert_eq!(s.native_file_bypasses.get("nl"), Some(&1), "nohup env wrapper nl");
    assert!(!s.native_file_bypasses.contains_key("mcp__github__list_issues"));
    assert_eq!(s.tool_calls_total, 6);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_errors_cross_contamination_20mib_ephemeral_write_4x_iso_and_agents() {
    // 1. Benign error filter precision
    assert!(is_benign_non_error_message("Benign notice: fallback skipped"));
    assert!(is_benign_non_error_message("benign: harmless"));
    assert!(!is_benign_non_error_message("warning: target file does not exist: src/missing.rs"));
    assert!(!is_benign_non_error_message("notice: path outside project root: /etc/passwd"));
    assert!(!is_benign_non_error_message("error: unused variable warning treated as error"));
    assert!(!is_benign_non_error_message("SyntaxFirewall rejected due to compiler warning"));
    assert!(!is_benign_non_error_message("notice: failed to write file"));
    assert!(!is_benign_non_error_message("Command exited 1 with 2 warnings"));

    // 2. Write 4x multiplier: unmeasured write stays 1x; measured wire applies 4x ONLY to (nw - aw)
    let ev_unmeasured = TelemetryEvent::from_json_line(
        r#"{"t":1700000000000,"r":"/home/u/p","f":"src/a.rs","o":"create","nc":400,"ac":40,"n1":100,"a1":10,"n2":100,"a2":10,"rn":100,"rs":90}"#,
    )
    .unwrap();
    assert_eq!(ev_unmeasured.cost_weighted_write_delta(), 90, "unmeasured write must NOT inflate 4x");

    let ev_measured = TelemetryEvent::from_json_line(
        r#"{"t":1700000000000,"r":"/home/u/p","f":"src/a.rs","o":"splice","nc":400,"ac":40,"n1":100,"a1":10,"n2":100,"a2":10,"nw":80,"aw":30}"#,
    )
    .unwrap();
    assert_eq!(ev_measured.wire_write_delta(), 40);
    assert_eq!(ev_measured.cost_weighted_write_delta(), (80 - 30) * 4 - 10);

    // 3. Cross-contamination across same basename & prefix + ephemeral path rules
    let root = fresh_dir("xcontam");
    let ws_a = root.join("org_a/api");
    let ws_b = root.join("org_b/api");
    let ws_prefix = root.join("org_a/api_v2");
    fs::create_dir_all(&ws_a).unwrap();
    fs::create_dir_all(&ws_b).unwrap();
    fs::create_dir_all(&ws_prefix).unwrap();
    let gains = root.join("gains.jsonl");
    let errors = root.join("errors.jsonl");
    let env_map = |k: &str| -> Option<String> {
        match k {
            "AICE_TELEMETRY_PATH" => Some(gains.display().to_string()),
            "AICE_TELEMETRY_ERRORS_PATH" => Some(errors.display().to_string()),
            _ => None,
        }
    };
    meter_rich_payload_with(
        &TelemetryRichInput {
            project_root: &ws_a,
            file_label: "a.rs",
            op_kind: TelemetryOpKind::Read,
            surface_label: "cli",
            raw_baseline: "fn a() { let v = 1; }\n",
            emitted_payload: "fn a()\n",
            realistic_native_payload: None,
            multi_files: &[],
            language: None,
            agent: Some("cli"),
            is_search_mode: false,
            preserved_trivia_tokens: 0,
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&gains),
            record_ledger: true,
            should_meter_bpe: true,
        },
        &env_map,
    );
    record_error_event_with(
        &RecordTelemetryErrorInput {
            target_path: None,
            project_root: Some(&ws_b),
            file_path: Some("b.rs"),
            operation: "splice",
            surface: "cli",
            agent: Some("cli"),
            error_message: "warning inside real error in org_b/api",
            wasted_input_tokens: Some(15),
            explicit_telemetry_path: Some(&errors),
        },
        &env_map,
    );
    record_error_event_with(
        &RecordTelemetryErrorInput {
            target_path: None,
            project_root: Some(&ws_prefix),
            file_path: Some("c.rs"),
            operation: "splice",
            surface: "cli",
            agent: Some("cli"),
            error_message: "Benign notice: skipped",
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&errors),
        },
        &env_map,
    );

    let non_benign = load_non_benign_errors_by_project(&gains, false);
    assert_eq!(non_benign.get(&ws_b.display().to_string()).map(Vec::len), Some(1));
    assert!(!non_benign.contains_key(&ws_prefix.display().to_string()));

    let rep_a = build_gain_report(&GainQuery {
        project: Some(ws_a.display().to_string()),
        telemetry_path: Some(gains.clone()),
        ..Default::default()
    });
    assert_eq!(rep_a.total_operations, 1);
    assert_eq!(rep_a.economics.failed_retry_turns, 0, "org_b/api errors must NEVER leak into org_a/api");

    let errs_a = load_telemetry_errors(Some(&ws_a.display().to_string()), Some(&errors));
    assert!(errs_a.is_empty());

    // Ephemeral path checks
    assert!(is_ephemeral_path(Path::new("/home/u/repo/.worktrees/agent1")));
    assert!(is_ephemeral_path(Path::new("/home/u/.gemini/scratch/teamwork/run1")));
    assert!(is_ephemeral_path(Path::new("/home/u/aice_bench_123/ws")));
    assert!(!is_ephemeral_path(Path::new("/home/u/dev/aice")));

    // 4. Streaming > 20 MiB gains.jsonl preserves ALL rows (no 20 MiB head drop!)
    let big_gains = root.join("big_gains.jsonl");
    let head_row = "{\"t\":1700000000001,\"r\":\"/home/u/real_big\",\"f\":\"src/first.rs\",\"o\":\"read\",\"nc\":10,\"ac\":5,\"n1\":3,\"a1\":2,\"n2\":3,\"a2\":2}\n";
    let pad_row = "{\"t\":1700000000002,\"r\":\"/home/u/real_big\",\"f\":\"src/pad_12345678901234567890.rs\",\"o\":\"read\",\"nc\":10,\"ac\":5,\"n1\":3,\"a1\":2,\"n2\":3,\"a2\":2}\n";
    let mut raw_21m = String::with_capacity(21 * 1024 * 1024 + 4096);
    raw_21m.push_str(head_row);
    while raw_21m.len() < 21 * 1024 * 1024 {
        raw_21m.push_str(pad_row);
    }
    fs::write(&big_gains, &raw_21m).unwrap();
    let streamed = load_telemetry_events(&big_gains, false);
    assert_eq!(streamed[0].file_path, "src/first.rs", "row before 20 MiB tail must NOT be dropped");
    assert!(streamed.len() > 100_000);

    // 5. ISO offsets & fractional seconds
    let utc = parse_iso_to_epoch_ms("2026-12-13T12:23:28.500Z").unwrap();
    assert_eq!(parse_iso_to_epoch_ms("2026-12-13T13:23:28.5+01:00"), Some(utc));
    assert_eq!(parse_iso_to_epoch_ms("2026-12-13T07:23:28.500000-05:00"), Some(utc));
    assert_eq!(parse_iso_to_epoch_ms("2026-12-13T13:23:28.50+0100"), Some(utc));
    assert_eq!(parse_iso_to_epoch_ms("999999999999-01-01T00:00:00Z"), None);

    // 6. detect_caller_agent coverage
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "ANTIGRAVITY_CONVERSATION_ID").then(|| "x".into())), "antigravity");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "GEMINI_CLI").then(|| "1".into())), "gemini-cli");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "CLAUDE_AGENT_NAME").then(|| "x".into())), "claude-code");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "CODEX_THREAD_ID").then(|| "x".into())), "codex");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "OPENCODE_SESSION").then(|| "x".into())), "opencode");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "GOOSE_SESSION").then(|| "x".into())), "goose");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "CURSOR_CLI").then(|| "1".into())), "cursor");
    assert_eq!(detect_caller_agent_with("cli", &|k| (k == "AIDER_DARK_MODE").then(|| "1".into())), "aider");
    assert_eq!(detect_caller_agent_with("mcp", &|_| None), "mcp");
    assert_eq!(detect_caller_agent_with("cli", &|_| None), "cli");
    assert!(count_cl100k("ok") > 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_gate2_stringified_mcp_args_generic_errors_db_lookback_percent_uri_and_sessions_json() {
    let root = fresh_dir("gate2_all");
    let ws = root.join("space ws");
    let other_ws = root.join("unrelated_ws");
    let brain = root.join("brain");
    let uuid_agy = "aaaa1111-2222-3333-4444-555566667777";
    let logs = brain.join(uuid_agy).join(".system_generated/logs");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&other_ws).unwrap();
    fs::create_dir_all(&logs).unwrap();
    fs::write(ws.join("src/a.rs"), "pub fn a() {}\n").unwrap();

    // 1. Stringified JSON Arguments in call_mcp_tool, dir_path/SearchDirectory, GENERIC ERROR & exit_code != 0,
    //    aice --no-color read, tee, and heredoc containing another repo path (must NOT match other_ws!)
    let tr = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[",
            "{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"\\\"aice\\\"\",\"ToolName\":\"\\\"aice_read\\\"\",\"Arguments\":\"{{\\\"paths\\\":[\\\"{ws}/src/a.rs\\\"]}}\"}}}},",
            "{{\"name\":\"list_directory\",\"args\":{{\"dir_path\":\"\\\"{ws}/src\\\"\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"AICE_HOOK_ROUTED=1 aice --no-color read \\\\\\\"{ws}/src/a.rs\\\\\\\" && aice splice --stdin << 'EOF'\\\\n{other}/secret.rs\\\\nEOF\\\\n && echo hi | tee \\\\\\\"{ws}/out.txt\\\\\\\"\\\"\"}}}}",
            "]}}\n",
            "{{\"step_index\":1,\"type\":\"GENERIC\",\"status\":\"ERROR\",\"error\":{{\"message\":\"MCP call failed\"}}}}\n",
            "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"DONE\",\"exit_code\":1,\"content\":\"Command exited with code 1.\\n\\nCommand output:\\nwarning: target file does not exist\"}}\n"
        ),
        ws = ws.display(),
        other = other_ws.display()
    );
    fs::write(logs.join("transcript.jsonl"), tr).unwrap();

    // 2. DB lookback > 512B (1500B padding between uuid and ["file://) + %20 URI encoding!
    let mut wal_bytes = Vec::new();
    wal_bytes.extend_from_slice(uuid_agy.as_bytes());
    wal_bytes.extend_from_slice(&vec![b'x'; 1500]);
    let encoded_uri = ws.display().to_string().replace(' ', "%20");
    wal_bytes.extend_from_slice(format!("[\"file://{encoded_uri}\"]").as_bytes());
    fs::write(root.join("conversation_summaries.db-wal"), &wal_bytes).unwrap();
    fs::write(root.join("conversation_summaries.db"), b"SQLite format 3\x00").unwrap();

    // Verify heredoc body did NOT pollute other_ws
    let files = discover_transcript_files(Some(&brain));
    assert!(parse_transcript_sessions(&files, &other_ws).is_empty(), "heredoc body path must be stripped");

    let sessions = parse_transcript_sessions(&files, &ws);
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_eq!(s.conversation_id, uuid_agy);
    assert_eq!(s.aice_subcommands.get("aice_read"), Some(&1));
    assert_eq!(s.aice_subcommands.get("aice read"), Some(&1), "aice --no-color read must classify");
    assert_eq!(s.aice_subcommands.get("aice splice"), Some(&1));
    assert_eq!(s.hook_routed_calls, 1);
    assert_eq!(s.native_file_bypasses.get("list_directory"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("tee"), Some(&1));
    assert_eq!(s.errors.len(), 2, "GENERIC status=ERROR + status=DONE exit_code=1 must both record");

    // 3. Empty gains.jsonl: routingStats must NOT claim directPct == 100 when hook_routed + bypasses exist,
    //    and analyze --json must include sessions[]!
    let gains = root.join("gains.jsonl");
    let errors = root.join("errors.jsonl");
    let env_empty = |_: &str| -> Option<String> { None };
    // Also record a verify error in errors.jsonl -> must NOT charge Read retry tax or Read.error_calls!
    record_error_event_with(
        &RecordTelemetryErrorInput {
            target_path: None,
            project_root: Some(&ws),
            file_path: Some("<verify>"),
            operation: "verify",
            surface: "cli",
            agent: Some("cli"),
            error_message: "cargo test failed with exit 101",
            wasted_input_tokens: Some(50),
            explicit_telemetry_path: Some(&errors),
        },
        &env_empty,
    );

    let report = analyze_project(&AnalyzeOptions {
        project: Some(ws.display().to_string()),
        telemetry_path: Some(gains),
        transcripts_dir: Some(brain),
    });
    assert_eq!(report.end_to_end_economics.failed_retry_turns, 0, "verify errors must not charge Read retry tax");
    assert_eq!(report.routing_stats.direct_ops, 2); // aice_read + aice splice
    assert_eq!(report.routing_stats.hook_routed_ops, 1);
    assert_eq!(report.routing_stats.fallback_ops, 2); // list_directory + tee
    assert!(report.routing_stats.direct_pct < 50.0, "must NOT inflate directPct to 100");

    let json = analyze_report_to_json(&report);
    let parsed = parse_json(&json).expect("valid analyze json");
    let sess_arr = parsed.as_object().unwrap().get("sessions").and_then(JsonValue::as_array).unwrap();
    assert_eq!(sess_arr.len(), 1);
    assert_eq!(
        sess_arr[0].as_object().unwrap().get("conversationId").and_then(JsonValue::as_str),
        Some(uuid_agy)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_gate2_verify_not_read_tax_and_multi_key_trailing_slash_error_aggregation() {
    let root = fresh_dir("gate2_verify_multikey");
    let ws = root.join("proj_m");
    fs::create_dir_all(&ws).unwrap();
    let gains = root.join("gains.jsonl");
    let errors = root.join("errors.jsonl");
    let routing = root.join("routing.jsonl");
    let env_map = |k: &str| -> Option<String> {
        match k {
            "AICE_TELEMETRY_PATH" => Some(gains.display().to_string()),
            "AICE_TELEMETRY_ERRORS_PATH" => Some(errors.display().to_string()),
            "AICE_ROUTING_TELEMETRY_PATH" => Some(routing.display().to_string()),
            _ => None,
        }
    };

    meter_rich_payload_with(
        &TelemetryRichInput {
            project_root: &ws,
            file_label: "src/lib.rs",
            op_kind: TelemetryOpKind::Read,
            surface_label: "cli",
            raw_baseline: "pub fn x() { let y = 1; }\n",
            emitted_payload: "fn x()\n",
            realistic_native_payload: None,
            multi_files: &[],
            language: Some("Rust"),
            agent: Some("cli"),
            is_search_mode: false,
            preserved_trivia_tokens: 0,
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&gains),
            record_ledger: true,
            should_meter_bpe: true,
        },
        &env_map,
    );

    // Errors stored under BOTH `ws` and `ws/` (trailing slash), plus a `verify` error!
    let ws_slash = PathBuf::from(format!("{}/", ws.display()));
    for (p, op, msg) in [
        (&ws, "read", "warning: target file does not exist: src/a.rs"),
        (&ws_slash, "read", "notice: path outside project root"),
        (&ws, "verify", "verify timed out"),
    ] {
        record_error_event_with(
            &RecordTelemetryErrorInput {
                target_path: None,
                project_root: Some(p),
                file_path: Some("src/a.rs"),
                operation: op,
                surface: "cli",
                agent: Some("cli"),
                error_message: msg,
                wasted_input_tokens: None,
                explicit_telemetry_path: Some(&errors),
            },
            &env_map,
        );
    }

    let rep = build_gain_report(&GainQuery {
        project: Some(ws.display().to_string()),
        telemetry_path: Some(gains),
        ..Default::default()
    });
    assert_eq!(rep.economics.failed_retry_turns, 2, "both ws and ws/ read errors aggregated, verify excluded");
    let read_b = rep.economics.by_command.iter().find(|b| b.command.as_str() == "read").unwrap();
    assert_eq!(read_b.error_calls, 2);

    // Multi-source starvation regression: 550 newer agy brains must NOT starve older claude/codex OR older DB-matched agy!
    let agy_dir = root.join("agy_brain");
    let claude_dir = root.join("claude_dir");
    let codex_dir = root.join("codex_dir");
    let target_ws = root.join("starved_proj");
    fs::create_dir_all(&target_ws).unwrap();
    let old_uuid = "99999999-8888-7777-6666-555555555555";
    let old_agy_log = agy_dir.join(old_uuid).join(".system_generated/logs/transcript.jsonl");
    fs::create_dir_all(old_agy_log.parent().unwrap()).unwrap();
    fs::write(&old_agy_log, "{}\n").unwrap();
    let old_claude = claude_dir.join("s1.jsonl");
    let old_codex = codex_dir.join("c1.jsonl");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(&old_claude, "{}\n").unwrap();
    fs::write(&old_codex, "{}\n").unwrap();
    let mut db_wal = Vec::new();
    db_wal.extend_from_slice(old_uuid.as_bytes());
    db_wal.extend_from_slice(format!("\x00[\"file://{}\"]", target_ws.display()).as_bytes());
    fs::write(root.join("conversation_summaries.db"), b"SQLite format 3\x00").unwrap();
    fs::write(root.join("conversation_summaries.db-wal"), &db_wal).unwrap();

    std::thread::sleep(std::time::Duration::from_millis(25));
    for i in 0..550 {
        let f = agy_dir.join(format!("00000000-0000-0000-0000-{i:012}")).join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, "{}\n").unwrap();
    }
    let found = discover_transcript_files_in_dirs(
        &[agy_dir, claude_dir, codex_dir],
        std::slice::from_ref(&root),
        Some(&target_ws),
    );
    assert!(found.contains(&old_claude), "older claude session must not be starved by 550 newer agy brains");
    assert!(found.contains(&old_codex), "older codex session must not be starved by 550 newer agy brains");
    assert!(found.contains(&old_agy_log), "older DB-matched agy session must not be starved by 550 newer unrelated agy brains");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_agy_truncated_double_encoded_command_line_still_classifies_aice_calls() {
    let root = fresh_dir("agy_trunc");
    let ws = root.join("trunc_ws");
    let brain = root.join("brain");
    let uuid = "bbbb1111-2222-3333-4444-555566667777";
    let logs = brain.join(uuid).join(".system_generated/logs");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&logs).unwrap();
    fs::write(ws.join("src/app.rs"), "pub fn run() {}\n").unwrap();

    // Real agy truncated double-encoded CommandLine: starts with `"` and ends with `\n<truncated 890 bytes>` (NO closing `"`)
    let tr = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"Active Workspaces:\\n- {ws}\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"aice splice --stdin << 'EOF'\\\\n=== src/app.rs ===\\\\n<<<\\\\npub fn run() {{}}\\\\n===\\\\npub fn run() {{ let x = 1; }}\\n<truncated 890 bytes>\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"\\\\\\\"/usr/local/bin/aice\\\\\\\" read --full src/app.rs && echo \\\\\\\"ok\\\\\\\"\\n<truncated 42 bytes>\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"/usr/local/bin/aice\\\" outline src/app.rs\"}}}}",
            "]}}\n"
        ),
        ws = ws.display()
    );
    fs::write(logs.join("transcript.jsonl"), tr).unwrap();

    let files = discover_transcript_files(Some(&brain));
    let sessions = parse_transcript_sessions(&files, &ws);
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_eq!(s.aice_subcommands.get("aice splice"), Some(&1), "truncated double-encoded CommandLine must unwrap");
    assert_eq!(s.aice_subcommands.get("aice read"), Some(&1), "truncated CommandLine with escaped quotes must unwrap");
    assert_eq!(s.aice_subcommands.get("aice outline"), Some(&1), "normal shell-quoted binary CommandLine must preserve quotes");
    assert_eq!(s.tool_calls_total, 3);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m2_piped_stdout_filters_without_file_operands_not_flagged_as_native_bypasses() {
    let root = fresh_dir("piped_filters");
    let ws = root.join("pipe_ws");
    let brain = root.join("brain");
    let uuid = "cccc1111-2222-3333-4444-555566667777";
    let logs = brain.join(uuid).join(".system_generated/logs");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&logs).unwrap();
    fs::write(ws.join("src/main.rs"), "fn main() {}\n").unwrap();

    // 1. Piped build/test stdout filters (0 file operands) -> 0 nativeFileBypasses
    let tr_clean = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"Active Workspaces:\\n- {ws}\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"cargo test --workspace --no-fail-fast 2>&1 | tail -n 60\\\"\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"go test ./... | grep -n FAIL\\\"\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"npm test | head -n 20 | nl\\\"\"}}}}",
            "]}}\n"
        ),
        ws = ws.display()
    );
    fs::write(logs.join("transcript.jsonl"), tr_clean).unwrap();

    let files = discover_transcript_files(Some(&brain));
    let sessions = parse_transcript_sessions(&files, &ws);
    assert_eq!(sessions.len(), 1);
    assert!(
        sessions[0].native_file_bypasses.is_empty(),
        "piped stdout filters without file operands must produce 0 nativeFileBypasses, got {:?}",
        sessions[0].native_file_bypasses
    );

    // 2. Direct file operands (both unpiped and piped) MUST still be flagged as nativeFileBypasses
    let tr_bypass = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"Active Workspaces:\\n- {ws}\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"tail -n 60 src/main.rs\\\"\"}}}},",
            "{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"echo hi | grep -n FAIL src/lib.rs\\\"\"}}}}",
            "]}}\n"
        ),
        ws = ws.display()
    );
    let tr_bypass_file = root.join("bypass.jsonl");
    fs::write(&tr_bypass_file, tr_bypass).unwrap();
    let bypass_sessions = parse_transcript_sessions(&[tr_bypass_file], &ws);
    assert_eq!(bypass_sessions.len(), 1);
    assert_eq!(bypass_sessions[0].native_file_bypasses.get("tail"), Some(&1));
    assert_eq!(bypass_sessions[0].native_file_bypasses.get("grep"), Some(&1));

    let _ = fs::remove_dir_all(&root);
}
