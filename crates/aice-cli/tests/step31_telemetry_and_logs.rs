use std::collections::BTreeSet;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    CentralTelemetryCache, CompleteLogFilter, GainQuery, LogExportFormat, LogSort, LogStream,
    ProblemDetailSearchOptions, ProblemFilter, RecordTelemetryErrorInput, RoutingEvent,
    SharedTelemetryCache, StatsFilterExt, TelemetryErrorEvent, TranscriptSource,
    backfill_transcripts_from_sources, build_central_stats_json_filtered_ext, build_gain_report,
    classify_friction_cause, complete_logs_to_json, compute_honest_distribution,
    export_complete_logs, get_problem_detail, get_problem_detail_with_search,
    is_legacy_truncated_error_message, load_central_problems_snapshot, load_routing_events,
    problem_detail_to_json, problems_list_to_json, query_complete_logs, query_problems,
    record_error_event, record_hook_routing_event, run_background_transcript_backfill,
};
use aice_telemetry::error_log::record_error_event_with;
use aice_telemetry::ledger::append_routing_event;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step31_tel_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn step31_02_error_classifier_all_six_precision_fixes() {
    // #32: SyntaxFirewall Unmatched closing delimiter MUST NOT be Line-range delimiter rejection
    assert_eq!(
        classify_friction_cause(
            "SyntaxFirewall rejected (python): Line 632:1 - Unmatched closing delimiter ']'"
        ),
        "Syntax / indentation validation error"
    );
    // Preserve genuine half-open / line-range delimiter rejections
    assert_eq!(
        classify_friction_cause("Invalid half-open delimiter"),
        "Line-range delimiter / boundary rejection"
    );
    // #43: Ambiguous hunk mentioning apiJson MUST be "Ambiguous hunk match" (NOT JSON-YAML parse error!)
    assert_eq!(
        classify_friction_cause(
            "Ambiguous hunk matched 2 locations in 'tests/hebar_bdd.mjs'\nMatch #1:\n  await apiJson('/api/foo')"
        ),
        "Ambiguous hunk match"
    );
    // #53 & #56: Both RAM-only IR and normal ambiguous hunk collapse to "Ambiguous hunk match"
    assert_eq!(
        classify_friction_cause(
            "ERR src/x.ts:1:1 - Ambiguous hunk matched 2 locations in the RAM-only IR projection of 'Test.ts' (Tier-9)"
        ),
        "Ambiguous hunk match"
    );
    // #42 & #46: Overlapping line-range edits (even inside PARTIAL batch) get dedicated category
    assert_eq!(
        classify_friction_cause(
            "PARTIAL 1/2 written\nERR src/a.ts:1:1 - Overlapping line-range edits L680-L828 and L795-L835"
        ),
        "Overlapping line-range edits"
    );
    // #61: aice.config.json disabled message MUST NEVER be JSON-YAML parse error
    assert_eq!(
        classify_friction_cause(
            r#"AICE is disabled for this project via aice.config.json ("enabled": false). Use native tools or run 'aice enable'."#
        ),
        "Project disabled via aice.config.json"
    );
    // Code snippet mentioning apiJson after Context around must NEVER misclassify
    assert_ne!(
        classify_friction_cause(
            "ERR src/x.ts:10:1 - custom error occurred\nContext around L10:\n10│ const x = await apiJson();"
        ),
        "Dialect hunk / JSON-YAML parse error"
    );
    // Genuine JSON/YAML parse errors STILL match
    assert_eq!(
        classify_friction_cause("JSON parse error at line 3"),
        "Dialect hunk / JSON-YAML parse error"
    );
}

#[test]
fn step31_02_ephemeral_routing_guard_and_sandbox_readonly_safety() {
    // F04 / #14: Ephemeral /tmp workspace MUST NOT pollute live ~/.aice/telemetry/routing.jsonl
    let live_routing_path = aice_telemetry::env::resolve_gains_path_with(None, &aice_telemetry::env::std_env)
        .parent()
        .unwrap()
        .join("routing.jsonl");
    let before_len = fs::metadata(&live_routing_path).map(|m| m.len()).unwrap_or(0);
    let eph_evt = RoutingEvent {
        timestamp_ms: 1_798_020_000_000,
        project_root: "/tmp/aice_step31_ephemeral_probe_999".into(),
        project_name: "aice_step31_ephemeral_probe_999".into(),
        agent: "antigravity".into(),
        tool: "Read".into(),
        target: "/tmp/aice_step31_ephemeral_probe_999/src/a.rs".into(),
        routing: "hook_blocked".into(),
        reason: "native_file_tool".into(),
        voluntary: false,
        surface: "hook".into(),
    };
    record_hook_routing_event(&eph_evt).expect("ephemeral hook routing must succeed as no-op");
    let after_len = fs::metadata(&live_routing_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(
        before_len, after_len,
        "F04: record_hook_routing_event MUST NOT append /tmp/aice_step* rows to live routing.jsonl!"
    );

    // F09: Sandbox / read-only directory MUST handle PermissionDenied cleanly with Ok(()) / None and zero crash!
    #[cfg(unix)]
    {
        let ro_dir = fresh_dir("sandbox_ro");
        let nested_gains = ro_dir.join("nested").join("gains.jsonl");
        let nested_routing = ro_dir.join("nested").join("routing.jsonl");
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).expect("chmod 0555");

        let route_res = append_routing_event(&nested_routing, &eph_evt);
        assert!(route_res.is_ok(), "F09: read-only append_routing_event must return Ok(()), got {route_res:?}");

        let err_res = record_error_event_with(
            &RecordTelemetryErrorInput {
                target_path: None,
                project_root: Some(std::path::Path::new("/home/forart/dev/real_proj")),
                file_path: Some("src/lib.rs"),
                operation: "read",
                surface: "cli",
                agent: Some("cli"),
                error_message: "simulated sandbox error",
                wasted_input_tokens: None,
                explicit_telemetry_path: Some(&nested_gains),
            },
            &|_| None,
        );
        assert!(err_res.is_none(), "F09: read-only record_error_event_with must return None cleanly");

        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).expect("restore perms");
        let _ = fs::remove_dir_all(&ro_dir);
    }

    // Explicit writable path MUST still record normally
    let ok_dir = fresh_dir("routing_writable");
    let ok_routing = ok_dir.join("routing.jsonl");
    append_routing_event(&ok_routing, &eph_evt).expect("writable append");
    assert_eq!(load_routing_events(&ok_routing, false).len(), 1);
    let _ = fs::remove_dir_all(&ok_dir);
}

#[test]
fn step31_02_sliced_read_flags_and_chunked_truncated_guards() {
    let dir = fresh_dir("sliced_chunked");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let ts = 1_798_014_500_000u64;

    let gains = [
        format!(r#"{{"t":{ts},"r":"/home/u/pd","p":"pd","f":"<multi-context>","o":"context","s":"mcp","a":"antigravity","nc":50000,"ac":8500,"n1":12000,"a1":2614,"n2":12000,"a2":2614,"rn":2351,"rs":-263,"fl":["truncated","compacted","spill_tip","sel:outline"],"v":"0.9.63"}}"#),
        format!(r#"{{"t":{},"r":"/home/u/pd","p":"pd","f":"<multi-context>","o":"context","s":"mcp","a":"antigravity","nc":50000,"ac":7802,"n1":12000,"a1":2260,"n2":12000,"a2":2260,"rn":4,"rs":-2256,"fl":["truncated","compacted","spill_tip","sel:symbol"],"v":"0.9.63"}}"#, ts + 1_000),
        format!(r#"{{"t":{},"r":"/home/u/pd","p":"pd","f":"src/real_slice.rs","o":"read","s":"mcp","a":"antigravity","nc":4000,"ac":1920,"n1":1000,"a1":480,"n2":1000,"a2":480,"rn":400,"rs":-80,"fl":["sel:lines"],"v":"0.9.63"}}"#, ts + 2_000),
        format!(r#"{{"t":{},"r":"/home/u/pd","p":"pd","f":"src/capped.rs","o":"read","s":"cli","a":"antigravity","nc":14653,"ac":8704,"n1":3500,"a1":2100,"n2":3500,"a2":2100,"h":"hcap","fl":["truncated","spill_tip"],"v":"0.9.63"}}"#, ts + 10_000),
        format!(r#"{{"t":{},"r":"/home/u/pd","p":"pd","f":"src/capped.rs","o":"read","s":"cli","a":"antigravity","nc":14653,"ac":8704,"n1":3500,"a1":2102,"n2":3500,"a2":2102,"h":"hcap","fl":["sel:lines"],"v":"0.9.63"}}"#, ts + 14_000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let evs = aice_telemetry::load_telemetry_events(&dir.join("gains.jsonl"), false);
    let dist = compute_honest_distribution(&evs);
    assert_eq!(
        dist.sliced_read_calls, 1,
        "ONLY the uncapped sel:lines read with rn < n1 should count as sliced_read_calls"
    );

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let slice_p = list
        .problems
        .iter()
        .find(|p| p.category == "sliced_read_framing_bloat")
        .expect("uncapped sel:lines losing slice should still fire");
    assert_eq!(slice_p.occurrences, 1, "truncated outline/symbol rows must NOT fire sliced_read_framing_bloat");
    assert!(
        !list.problems.iter().any(|p| p.category == "chunked_full_file_split"),
        "cap-forced truncated burst must NOT fire chunked_full_file_split"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step31_02_transcript_detector_precision_and_new_detectors() {
    let dir = fresh_dir("tr_precision");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let t_v60 = 1_797_800_000_000u64;
    let t_v63 = 1_798_010_000_000u64;

    let gains = [
        format!(r#"{{"t":{t_v60},"r":"/home/u/app","p":"app","f":"src/v.rs","o":"read","s":"mcp","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.60"}}"#),
        format!(r#"{{"t":{t_v63},"r":"/home/u/app","p":"app","f":"src/v.rs","o":"read","s":"mcp","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Session 1: #04 (next: cursor clamping even 3 turns later!), #07/#11, #23, #25, #28, #33
    let clean_fp = format!(
        concat!(
            r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- /home/u/app"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"input_tokens":1000,"cache_read_tokens":86082,"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/SPEC.md\",\"lines\":\"1-100\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t2},"content":"// file: SPEC.md [L1-L34]\nbody\n// ... [capped at inline limit; next: SPEC.md:L35-L100]"}}"#, "\n",
            // #33: 1-turn provider cache shard blip (cache=0 at t3 -> restored to 93136 at t5 within 60s)
            r#"{{"step_index":3,"type":"PLANNER_RESPONSE","timestamp":{t3},"input_tokens":89000,"cache_read_tokens":0,"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/src/mid.rs\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t4},"content":"// file: src/mid.rs"}}"#, "\n",
            // #25: Failed aice_read -> mandatory native read_file fallback
            r#"{{"step_index":5,"type":"PLANNER_RESPONSE","timestamp":{t5},"input_tokens":1200,"cache_read_tokens":93136,"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/src/outside.rs\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":6,"type":"GENERIC","status":"ERROR","timestamp":{t6},"error":"Path outside allowed project roots: /home/u/app/src/outside.rs","content":"Path outside allowed project roots"}}"#, "\n",
            r#"{{"step_index":7,"type":"PLANNER_RESPONSE","timestamp":{t7},"input_tokens":1200,"cache_read_tokens":94000,"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/app/src/outside.rs"}}}}]}}"#, "\n",
            r#"{{"step_index":8,"type":"GENERIC","status":"DONE","timestamp":{t8},"content":"ok"}}"#, "\n",
            // #04: Obey AICE next: SPEC.md:L35-L100 cursor 4 turns later (NOT within truncation_pagination_chain window!)
            r#"{{"step_index":9,"type":"PLANNER_RESPONSE","timestamp":{t9},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/SPEC.md\",\"lines\":\"35-123\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":10,"type":"GENERIC","status":"DONE","timestamp":{t10},"content":"// file: SPEC.md [L35-L123]"}}"#, "\n",
            // #07 & #11: Native edit_file -> edit_file -> cat
            r#"{{"step_index":11,"type":"PLANNER_RESPONSE","timestamp":{t11},"tool_calls":[{{"name":"edit_file","args":{{"Path":"/home/u/app/src/native.rs"}}}}]}}"#, "\n",
            r#"{{"step_index":12,"type":"PLANNER_RESPONSE","timestamp":{t12},"tool_calls":[{{"name":"edit_file","args":{{"Path":"/home/u/app/src/native.rs"}}}}]}}"#, "\n",
            r#"{{"step_index":13,"type":"PLANNER_RESPONSE","timestamp":{t13},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"cat /home/u/app/src/native.rs\""}}}}]}}"#, "\n",
            // #23: Compound ./install.sh && aice --version spill -> read_file output.txt
            r#"{{"step_index":14,"type":"PLANNER_RESPONSE","timestamp":{t14},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"./install.sh && aice --version\""}}}}]}}"#, "\n",
            r#"{{"step_index":15,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t15},"content":"output saved to: /tmp/brain/steps/15/output.txt"}}"#, "\n",
            r#"{{"step_index":16,"type":"PLANNER_RESPONSE","timestamp":{t16},"tool_calls":[{{"name":"read_file","args":{{"Path":"/tmp/brain/steps/15/output.txt"}}}}]}}"#, "\n",
            // #28: Valid v0.9.63 flags --lines & --raw failing for non-unknown-option reasons
            r#"{{"step_index":17,"type":"PLANNER_RESPONSE","timestamp":{t17},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/app/missing.rs --lines 1-50\""}}}}]}}"#, "\n",
            r#"{{"step_index":18,"type":"GENERIC","status":"DONE","exit_code":1,"timestamp":{t18},"content":"File not found: /home/u/app/missing.rs"}}"#, "\n",
            r#"{{"step_index":19,"type":"PLANNER_RESPONSE","timestamp":{t19},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/app/src/raw_only.rs --raw && grep nope /home/u/app/src/raw_only.rs\""}}}}]}}"#, "\n",
            r#"{{"step_index":20,"type":"GENERIC","status":"DONE","exit_code":1,"timestamp":{t20},"content":""}}"#, "\n"
        ),
        t0 = t_v63 + 1_000, t1 = t_v63 + 2_000, t2 = t_v63 + 3_000, t3 = t_v63 + 17_000,
        t4 = t_v63 + 18_000, t5 = t_v63 + 26_000, t6 = t_v63 + 27_000, t7 = t_v63 + 28_000,
        t8 = t_v63 + 29_000, t9 = t_v63 + 30_000, t10 = t_v63 + 31_000, t11 = t_v63 + 32_000,
        t12 = t_v63 + 33_000, t13 = t_v63 + 34_000, t14 = t_v63 + 35_000, t15 = t_v63 + 36_000,
        t16 = t_v63 + 37_000, t17 = t_v63 + 38_000, t18 = t_v63 + 39_000, t19 = t_v63 + 40_000,
        t20 = t_v63 + 41_000,
    );
    fs::write(tr.join("clean_fp.jsonl"), clean_fp).unwrap();

    // Session 2 (Step 32 D4: 0-write read-only audit session — 9 disjoint slices on 1 file -> turns_per_file=10.0 > 8.0 —
    // records SessionAnomaly ONLY, never consecutive_read_streak)
    let mut ro_streak = format!(
        r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"Active Workspaces:\n- /home/u/app"}}"#,
        t_v60 + 1_000
    );
    ro_streak.push('\n');
    for i in 1..=9 {
        let lo = (i - 1) * 20 + 1;
        let hi = i * 20;
        ro_streak.push_str(&format!(
            r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/src/ro.rs\",\"lines\":\"L{lo}-L{hi}\"}}"}}}}]}}"#,
            t_v60 + 1_000 + (i as u64) * 1_000
        ));
        ro_streak.push('\n');
    }
    ro_streak.push_str(&format!(
        r#"{{"step_index":10,"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"read_board","args":{{"limit":"5"}}}}]}}"#,
        t_v63 + 90_000
    ));
    ro_streak.push('\n');
    fs::write(tr.join("ro_streak_resumed.jsonl"), ro_streak).unwrap();

    // Session 2b (#18 + Step 32 D4: write-bearing streak resumed later in v0.9.63 MUST emit consecutive_read_streak stamped at v0.9.60!)
    let mut rw_streak = format!(
        r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"Active Workspaces:\n- /home/u/app"}}"#,
        t_v60 + 1_000
    );
    rw_streak.push('\n');
    for i in 1..=5 {
        rw_streak.push_str(&format!(
            r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/app/src/rw_{i}.rs\"}}"}}}}]}}"#,
            t_v60 + 1_000 + (i as u64) * 1_000
        ));
        rw_streak.push('\n');
    }
    rw_streak.push_str(&format!(
        r#"{{"step_index":6,"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{{\"code\":\"=== /home/u/app/src/rw_5.rs ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}}"}}}}]}}"#,
        t_v60 + 7_000
    ));
    rw_streak.push('\n');
    rw_streak.push_str(&format!(
        r#"{{"step_index":7,"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"read_board","args":{{"limit":"5"}}}}]}}"#,
        t_v63 + 90_000
    ));
    rw_streak.push('\n');
    fs::write(tr.join("rw_streak_resumed.jsonl"), rw_streak).unwrap();

    // Session 3 (F07): Swarm coordinator with 1 Dec-20 hook denial, 0 AICE ops, 15 read_board/swarm_wait turns
    let mut coord = format!(
        concat!(
            r#"{{"step_index":0,"type":"SYSTEM_MESSAGE","timestamp":{t0},"content":"<swarm_worker> Active Workspaces:\n- /home/u/app"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/app/src/a.rs"}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"ERROR","timestamp":{t2},"error":"tool call denied by pre-tool hook","content":"denied"}}"#, "\n",
        ),
        t0 = t_v60 + 1_000, t1 = t_v60 + 2_000, t2 = t_v60 + 3_000,
    );
    for s in 3..=17 {
        coord.push_str(&format!(
            r#"{{"step_index":{s},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"read_board","args":{{"limit":"10"}}}},{{"name":"swarm_wait","args":{{"since":"1"}}}}]}}"#,
            t_v63 + (s as u64) * 1_000
        ));
        coord.push('\n');
    }
    fs::write(tr.join("swarm_coord_zero_aice.jsonl"), coord).unwrap();

    // Session 4 (#13 timestamp attribution): denied in v0.9.60, resumed in v0.9.63
    let swarm_fb = format!(
        concat!(
            r#"{{"step_index":0,"type":"SYSTEM_MESSAGE","timestamp":{t0},"content":"<swarm_worker> Active Workspaces:\n- /home/u/app"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/app/src/b.rs"}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"ERROR","timestamp":{t2},"error":"tool call denied by pre-tool hook","content":"denied"}}"#, "\n",
            r#"{{"step_index":3,"type":"PLANNER_RESPONSE","timestamp":{t3},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/app/src/b.rs\""}}}}]}}"#, "\n",
            r#"{{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t4},"content":"// file: src/b.rs"}}"#, "\n",
            r#"{{"step_index":5,"type":"PLANNER_RESPONSE","timestamp":{t5},"tool_calls":[{{"name":"read_board","args":{{"limit":"5"}}}}]}}"#, "\n",
        ),
        t0 = t_v60 + 10_000, t1 = t_v60 + 11_000, t2 = t_v60 + 12_000,
        t3 = t_v60 + 13_000, t4 = t_v60 + 14_000, t5 = t_v63 + 50_000,
    );
    fs::write(tr.join("swarm_resumed.jsonl"), swarm_fb).unwrap();

    // Session 5 (F06 chained_aice_cli_spill)
    let chained = format!(
        concat!(
            r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- /home/u/app"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/app/src/a.rs; aice read /home/u/app/src/b.rs\""}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t2},"content":"The tool's output was truncated. You can find the full output in a file at /tmp/steps/2/output.txt"}}"#, "\n",
        ),
        t0 = t_v63 + 60_000, t1 = t_v63 + 61_000, t2 = t_v63 + 62_000,
    );
    fs::write(tr.join("chained_spill.jsonl"), chained).unwrap();

    // Session 6 (F10 swarm_silent_native_bypass: 0 AICE calls, >=8 in-repo native read_file calls)
    let mut bypass = format!(
        r#"{{"step_index":0,"type":"SYSTEM_MESSAGE","timestamp":{},"content":"<swarm_worker> Active Workspaces:\n- /home/u/app"}}"#,
        t_v63 + 70_000
    );
    bypass.push('\n');
    for i in 1..=9 {
        bypass.push_str(&format!(
            r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/app/src/file_{i}.rs"}}}}]}}"#,
            t_v63 + 70_000 + (i as u64) * 1_000
        ));
        bypass.push('\n');
    }
    fs::write(tr.join("swarm_bypass.jsonl"), bypass).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let cats: Vec<&str> = list.problems.iter().map(|p| p.category.as_str()).collect();

    for forbidden in [
        "duplicate_file_read",
        "post_splice_reread_or_resplice",
        "spill_recovery_turn",
        "aice_to_native_reread",
        "hallucinated_cli_flag",
        "uncached_input_spike",
    ] {
        assert!(!cats.contains(&forbidden), "false positive '{forbidden}' must NOT fire; got {cats:?}");
    }

    // Step 32 D4 + #18: 0-write read-only session records SessionAnomaly ONLY (no problem event);
    // write-bearing rw_streak_resumed emits consecutive_read_streak stamped at v0.9.60 streak ts (not v0.9.63)!
    let ro_anom = snap
        .anomalies
        .iter()
        .find(|a| a.session_id == "ro_streak_resumed")
        .expect("D4: 0-write session must record SessionAnomaly");
    assert_eq!(ro_anom.max_consecutive_read_streak, 9);
    assert_eq!(ro_anom.extra_read_turns, 0, "D4: 0-write audit session has 0 extra_read_turns");

    let streak = list.problems.iter().find(|p| p.category == "consecutive_read_streak").expect("rw streak");
    assert_eq!(streak.occurrences, 1, "D4: only write-bearing rw_streak_resumed emits consecutive_read_streak (not 0-write ro_streak_resumed)");
    assert_eq!(streak.extra_turns_est, 4, "write-bearing 5-read streak incurs 4 extra_turns");
    assert_eq!(streak.versions_seen, vec!["0.9.60".to_string()], "#18: streak must stamp streak timestamp, not final_ts");

    // F07: zero-AICE swarm coordinator MUST NOT appear in anomalies!
    assert!(snap.anomalies.iter().all(|a| a.session_id != "swarm_coord_zero_aice"));

    // #13: swarm_no_mcp_cli_fallback stamped at v0.9.60 denial ts!
    let fb = list.problems.iter().find(|p| p.category == "swarm_no_mcp_cli_fallback").expect("swarm fallback");
    assert_eq!(fb.versions_seen, vec!["0.9.60".to_string()]);

    // F06 & F10 new detectors!
    assert!(cats.contains(&"chained_aice_cli_spill"), "chained_aice_cli_spill must fire");
    assert!(cats.contains(&"swarm_silent_native_bypass"), "swarm_silent_native_bypass must fire");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step31_02_fixture_rollup_zero_diff_parity_uncapped_and_complete_log_engine() {
    let dir = fresh_dir("parity_logs");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let ts = 1_798_015_000_000u64;

    // 2 real repo gain rows + 3 /tests/e2e_suite/fixtures/js_pkg_fixture rows
    let gains = [
        format!(r#"{{"t":{ts},"r":"/home/forart/dev/aipl","p":"aipl","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#),
        format!(r#"{{"t":{},"r":"/home/forart/dev/aipl","p":"aipl","f":"src/b.rs","o":"read","s":"mcp","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#, ts + 100),
        format!(r#"{{"t":{},"r":"/home/forart/dev/aipl/tests/e2e_suite/fixtures/js_pkg_fixture","p":"js_pkg_fixture","f":"index.js","o":"read","s":"cli","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#, ts + 200),
        format!(r#"{{"t":{},"r":"/home/forart/dev/aipl/tests/e2e_suite/fixtures/js_pkg_fixture","p":"js_pkg_fixture","f":"pkg.js","o":"read","s":"cli","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#, ts + 300),
        format!(r#"{{"t":{},"r":"/home/forart/dev/aipl/tests/e2e_suite/fixtures/js_pkg_fixture","p":"js_pkg_fixture","f":"util.js","o":"read","s":"cli","a":"agy","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.63"}}"#, ts + 400),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();

    // 30 distinct affected files + 6,000-char error + legacy 1,000-char error + benign server/discover + CSV formula payload
    let mut errs = Vec::new();
    for i in 0..30 {
        let msg = match i {
            0 => format!("File not found: {}", "x".repeat(6000)),
            1 => format!("File not found: {}", "y".repeat(1000 - "File not found: ".len())),
            2 => "=CMD|' /C calc'!A0 File not found: src/evil.rs".to_string(),
            _ => format!("File not found: src/f_{i}.rs"),
        };
        let ev = TelemetryErrorEvent {
            timestamp_ms: ts + 1000 + i as u64,
            project_root: "/home/forart/dev/aipl".into(),
            project_name: "aipl".into(),
            file_path: if i == 2 { "+evil/path.rs".into() } else { format!("src/f_{i}.rs") },
            operation: "read".into(),
            surface: "cli".into(),
            agent: "agy".into(),
            error_message: msg,
            wasted_input_tokens: None,
            aice_version: Some("0.9.63".into()),
        };
        errs.push(ev.to_json_line());
    }
    // Add 2 benign server/discover probes (must be disclosed via benignErrorsExcluded AND visible in Complete Log!)
    for b in 0..2 {
        errs.push(format!(
            r#"{{"timestamp":{},"projectRoot":"/home/forart/dev/aipl","projectName":"aipl","filePath":"<mcp>","operation":"mcp","surface":"mcp","agent":"agy","aiceVersion":"0.9.63","errorMessage":"Method not found: server/discover"}}"#,
            ts + 5000 + b
        ));
    }
    // Add 14 distinct error categories (> old 12 cap on topCategories!)
    let extra_msgs = [
        ("splice", "Pre-write syntax validation failed"),
        ("splice", "SyntaxFirewall rejected: Unmatched closing delimiter ']'"),
        ("splice", "Invalid half-open delimiter"),
        ("context", "Access denied: path escapes workspace root"),
        ("splice", "Ambiguous hunk matched 2 locations"),
        ("splice", "Overlapping line-range edits L1-L5 and L3-L8"),
        ("context", "Invalid regex selector '/foo'"),
        ("splice", "Hunk search block not found"),
        ("splice", "Malformed hunk: missing closing '>>>'"),
        ("splice", "Heredoc stream must start with header"),
        ("context", "Symbol 'foo' not found"),
        ("splice", "Unsupported language '.xyz'"),
        ("read", "unknown option '--bogus'"),
        ("splice", "Invalid line range L99-L10"),
    ];
    for (idx, (op, m)) in extra_msgs.iter().enumerate() {
        errs.push(format!(
            r#"{{"timestamp":{},"projectRoot":"/home/forart/dev/aipl","projectName":"aipl","filePath":"src/cat_{idx}.rs","operation":"{op}","surface":"cli","agent":"agy","aiceVersion":"0.9.63","errorMessage":"{m}"}}"#,
            ts + 6000 + idx as u64
        ));
    }
    fs::write(dir.join("errors.jsonl"), format!("{}\n", errs.join("\n"))).unwrap();

    // Routing rows: 1 clean + 1 ephemeral
    let routing = [
        format!(r#"{{"timestamp":{},"projectRoot":"/home/forart/dev/aipl","projectName":"aipl","agent":"hook","tool":"Read","target":"src/a.rs","routing":"hook_routed","reason":"shell_read_rewrite","voluntary":false,"surface":"hook","aiceVersion":"0.9.63"}}"#, ts + 7000),
        format!(r#"{{"timestamp":{},"projectRoot":"/tmp/aice_step99_eph","projectName":"aice_step99_eph","agent":"hook","tool":"Read","target":"src/e.rs","routing":"hook_blocked","reason":"native_file_tool","voluntary":false,"surface":"hook","aiceVersion":"0.9.63"}}"#, ts + 7100),
    ];
    fs::write(dir.join("routing.jsonl"), format!("{}\n", routing.join("\n"))).unwrap();

    // 25 high-turns-per-file AICE transcripts (> old 20 cap on anomalies!)
    for idx in 0..25 {
        let mut s = format!(
            r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"Active Workspaces:\n- /home/forart/dev/aipl"}}"#,
            ts + 10_000 + (idx as u64) * 100
        );
        s.push('\n');
        for turn in 1..=10 {
            s.push_str(&format!(
                r#"{{"step_index":{turn},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/forart/dev/aipl/src/anom_{idx}.rs\"}}"}}}}]}}"#,
                ts + 10_000 + (idx as u64) * 100 + turn as u64
            ));
            s.push('\n');
        }
        fs::write(tr.join(format!("anom_{idx}.jsonl")), s).unwrap();
    }

    // 1. 0-diff parity: CLI gain == unfiltered stats == filtered stats == Complete Log gains!
    let cli_gain = build_gain_report(&GainQuery {
        project: None, unique: false, telemetry_path: Some(dir.join("gains.jsonl")), drop_ephemeral: true,
    });
    assert_eq!(cli_gain.total_operations, 2);

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(snap.history_coverage.benign_errors_excluded, 2);

    let stats_val = parse_json(&build_central_stats_json_filtered_ext(
        &snap,
        &StatsFilterExt { hide_ephemeral: true, ..Default::default() },
    ))
    .unwrap();
    let stats_obj = stats_val.as_object().unwrap();
    assert_eq!(
        stats_obj.get("globalGain").unwrap().as_object().unwrap().get("totalOperations").unwrap().as_u64(),
        Some(2),
        "0-diff parity: unfiltered stats must match CLI gain (2, not 5!)"
    );
    assert!(
        stats_obj.get("topCategories").unwrap().as_array().unwrap().len() >= 15,
        "topCategories cap (12) must be removed!"
    );
    assert_eq!(
        stats_obj.get("anomalies").unwrap().as_array().unwrap().len(),
        25,
        "anomalies cap (20) must be removed!"
    );
    assert_eq!(stats_obj.get("totalAnomalies").and_then(JsonValue::as_u64), Some(25));
    assert_eq!(stats_obj.get("benignErrorsExcluded").and_then(JsonValue::as_u64), Some(2));

    // 2. Uncapped affected_files + untruncated 6,000-char message + legacyTruncated flag + occurrence search
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: true, ..Default::default() });
    let list_json = parse_json(&problems_list_to_json(&list)).unwrap();
    assert_eq!(
        list_json.as_object().unwrap().get("counts").unwrap().as_object().unwrap().get("benignErrors").and_then(JsonValue::as_u64),
        Some(2)
    );
    let fnf = list.problems.iter().find(|p| p.category == "File read / path not found").expect("fnf");
    let det = get_problem_detail(&snap, &fnf.id).expect("det");
    assert_eq!(det.affected_files.len(), 30);
    assert_eq!(det.total_affected_files, 30);
    let det_json = parse_json(&problem_detail_to_json(&det)).unwrap();
    let det_occs = det_json.as_object().unwrap().get("recentOccurrences").unwrap().as_array().unwrap();
    let long_occ = det_occs.iter().find(|o| o.as_object().unwrap().get("filePath").and_then(JsonValue::as_str) == Some("src/f_0.rs")).unwrap();
    assert!(long_occ.as_object().unwrap().get("message").and_then(JsonValue::as_str).unwrap().len() > 6000);
    assert_eq!(long_occ.as_object().unwrap().get("legacyTruncated").and_then(JsonValue::as_bool), Some(false));
    let leg_occ = det_occs.iter().find(|o| o.as_object().unwrap().get("filePath").and_then(JsonValue::as_str) == Some("src/f_1.rs")).unwrap();
    assert_eq!(leg_occ.as_object().unwrap().get("legacyTruncated").and_then(JsonValue::as_bool), Some(true));
    assert!(is_legacy_truncated_error_message(&"a".repeat(1000)));
    assert!(!is_legacy_truncated_error_message(&"a".repeat(1001)));

    // Occurrence search + oldest sort on problem detail
    let searched = get_problem_detail_with_search(
        &snap, &fnf.id, None, None,
        &ProblemDetailSearchOptions { query: Some("f_17.rs".into()), sort_oldest: true },
        0, 50,
    ).expect("searched detail");
    assert_eq!(searched.total_occurrences, 1);
    assert_eq!(searched.recent_occurrences[0].file_path, "src/f_17.rs");

    // 3. Complete Log Engine: 0-diff gains, benign errors visible, pagination completeness, JSON/NDJSON/CSV escaping!
    let gains_logs = query_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Gains, hide_ephemeral: true, ..Default::default() });
    assert_eq!(gains_logs.total_matched, 2, "Complete Log gains (hide_ephemeral=1) MUST match CLI gain == 2!");
    assert_eq!(gains_logs.ephemeral_excluded.gains, 3);
    assert_eq!(gains_logs.ephemeral_excluded.routing, 1);

    let err_logs = query_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, limit: 10, ..Default::default() });
    assert_eq!(err_logs.total_matched, 46, "ALL 46 error rows (including 2 benign!) must appear in Complete Log");
    assert_eq!(err_logs.stream_counts.benign_errors, 2);
    let err_json = parse_json(&complete_logs_to_json(&err_logs)).expect("valid Complete Log JSON");
    assert_eq!(err_json.as_object().unwrap().get("totalMatched").and_then(JsonValue::as_u64), Some(46));

    // Walk ALL pages of All stream (limit=15) -> 0 duplicates, 0 gaps!
    let all_first = query_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::All, hide_ephemeral: true, limit: 15, sort: LogSort::Oldest, ..Default::default() });
    let mut seen_ids = BTreeSet::new();
    let mut off = 0usize;
    while off < all_first.total_matched {
        let page = query_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::All, hide_ephemeral: true, offset: off, limit: 15, sort: LogSort::Oldest, ..Default::default() });
        assert!(!page.items.is_empty());
        for it in &page.items {
            assert!(seen_ids.insert(it.log_id.clone()), "duplicate logId {}", it.log_id);
        }
        off += page.items.len();
    }
    assert_eq!(seen_ids.len(), all_first.total_matched);

    // Export NDJSON, JSON, CSV (verifying CSV formula-injection neutralization!)
    let (ndjson, nd_count) = export_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, ..Default::default() }, LogExportFormat::Ndjson);
    assert_eq!(nd_count, 46);
    assert_eq!(ndjson.lines().count(), 46);
    let (json_arr, j_count) = export_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, ..Default::default() }, LogExportFormat::Json);
    assert_eq!(j_count, 46);
    assert_eq!(parse_json(&json_arr).unwrap().as_array().unwrap().len(), 46);
    let (csv, c_count) = export_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, ..Default::default() }, LogExportFormat::Csv);
    assert_eq!(c_count, 46);
    assert!(csv.contains("\"'=CMD|"), "CSV must neutralize leading '=' formula injection!");
    assert!(csv.contains("\"'+evil/path.rs\""), "CSV must neutralize leading '+' formula injection!");

    // Benign status filter
    let benign_only = query_complete_logs(&snap, &CompleteLogFilter { stream: LogStream::Errors, status: Some("benign".into()), hide_ephemeral: false, ..Default::default() });
    assert_eq!(benign_only.total_matched, 2);
    assert!(benign_only.items.iter().all(|it| it.benign));

    // Confirm SharedTelemetryCache::run_background_transcript_backfill exits cleanly in explicit mode
    let shared = SharedTelemetryCache::new();
    let shutdown = AtomicBool::new(false);
    let rem = run_background_transcript_backfill(&shared, Some(&dir), Some(&tr), &shutdown).expect("backfill");
    assert_eq!(rem, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step31_02_full_history_incremental_transcript_index_beyond_500_cap() {
    let dir = fresh_dir("tr_index_650");
    let tr_src = dir.join("sessions");
    fs::create_dir_all(&tr_src).unwrap();
    let idx_path = dir.join("transcript_index.v1.jsonl");
    let ts = 1_798_010_000_000u64;

    // Create 650 synthetic real transcripts (> old 500 cap!):
    // - 640 zero-AICE non-swarm sessions (exercises 64 KiB byte prefilter fast-skip!)
    // - 10 AICE sessions (including 1 chained CLI spill)
    for i in 0..650 {
        let content = if i < 10 {
            format!(
                concat!(
                    r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- /home/forart/dev/bigproj"}}"#, "\n",
                    r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/forart/dev/bigproj/src/a_{i}.rs; aice read /home/forart/dev/bigproj/src/b_{i}.rs\""}}}}]}}"#, "\n",
                    r#"{{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t2},"content":"output was truncated. full output in a file at /tmp/steps/2/output.txt"}}"#, "\n",
                ),
                t0 = ts + (i as u64) * 100, t1 = ts + (i as u64) * 100 + 10, t2 = ts + (i as u64) * 100 + 20, i = i
            )
        } else {
            format!(
                r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"plain conversation {i} without special tools"}}"#,
                ts + (i as u64) * 10
            )
        };
        fs::write(tr_src.join(format!("sess_{i:04}.jsonl")), content).unwrap();
    }

    let sources = vec![(TranscriptSource::AntigravityCli, tr_src.clone())];

    // Phase 1: Sync startup miss budget = 500 -> indexes 500, leaves 150 pending, persists index on disk!
    let mut cache1 = CentralTelemetryCache::default();
    let (idx1, total1, pend1) = backfill_transcripts_from_sources(&mut cache1, &idx_path, &sources, 500).expect("phase 1");
    assert_eq!(idx1, 500);
    assert_eq!(total1, 650);
    assert_eq!(pend1, 150);
    assert!(idx_path.is_file(), "transcript_index.v1.jsonl must be persisted atomically");

    // Phase 2: Backfill chunk = 250 -> indexes remaining 150 -> 650/650, pending == 0!
    let (idx2, total2, pend2) = backfill_transcripts_from_sources(&mut cache1, &idx_path, &sources, 250).expect("phase 2");
    assert_eq!(idx2, 650);
    assert_eq!(total2, 650);
    assert_eq!(pend2, 0);

    // Warm restart with brand-new cache and miss_budget = 0 -> loads ALL 650/650 from on-disk index with ZERO re-parses!
    let mut warm_cache = CentralTelemetryCache::default();
    let (idx_warm, total_warm, pend_warm) = backfill_transcripts_from_sources(&mut warm_cache, &idx_path, &sources, 0).expect("warm reload");
    assert_eq!(idx_warm, 650, "warm reload must hit 650/650 from transcript_index.v1.jsonl with miss_budget=0");
    assert_eq!(total_warm, 650);
    assert_eq!(pend_warm, 0);

    // Ensure record_error_event works cleanly with explicit temp path and 6,000-char payload (lifted 16,384 cap!)
    let err_out = record_error_event_with(
        &RecordTelemetryErrorInput {
            target_path: None,
            project_root: Some(std::path::Path::new("/home/forart/dev/bigproj")),
            file_path: Some("src/huge.rs"),
            operation: "splice",
            surface: "mcp",
            agent: Some("antigravity"),
            error_message: &"Z".repeat(6500),
            wasted_input_tokens: Some(42),
            explicit_telemetry_path: Some(&dir.join("gains.jsonl")),
        },
        &|_| None,
    )
    .expect("record 6500-char error");
    assert_eq!(err_out.error_message.len(), 6500);
    let _ = record_error_event as fn(&RecordTelemetryErrorInput<'_>) -> Option<TelemetryErrorEvent>;

    let _ = fs::remove_dir_all(&dir);
}
