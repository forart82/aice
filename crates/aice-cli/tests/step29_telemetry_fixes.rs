use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    CentralTelemetryCache, GainQuery, ProblemFilter, ProblemQueryExtra, ProblemStatus,
    RoutingEvent, SharedTelemetryCache, StatsFilter, TelemetryOpKind, TelemetryRichInput,
    TranscriptSource, append_routing_event, available_versions, build_central_stats_json,
    build_central_stats_json_filtered, build_gain_report, build_gain_report_filtered,
    bulk_solve_problems_before_version, classify_friction_cause, get_problem_detail_filtered,
    get_project_detail, load_central_problems_snapshot, load_routing_events_with_versions,
    meter_rich_payload, problems_list_to_json, query_problems, query_problems_filtered,
    resolve_effective_project_root, resolve_worktree_parent_repo,
    select_live_transcripts_from_sources,
};
use aice_telemetry::env::is_ephemeral_path;
use aice_telemetry::error_norm::fingerprint_error;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step29_tel_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn step29_03_zero_aice_session_gate_eliminates_all_generic_false_positives() {
    let dir = fresh_dir("zero_aice_gate");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // 10 normal + 1 extreme 12-turn 0-AICE session in /home/u/dicer hitting every old FP trigger:
    // duplicate native reads, 15,299 uncached input tokens (both low and high cache hit),
    // python3 spill to output.txt + read_file output.txt, 12-turn consecutive read streak, 12 turns/file anomaly.
    for i in 0..10 {
        let s = format!(
            r#"{{"type":"USER_INPUT","content":"Active Workspaces:\n- /home/u/dicer"}}
{{"type":"PLANNER_RESPONSE","step_index":1,"input_tokens":500,"cache_read_tokens":500,"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/dicer/f{i}.py"}}}}]}}"#
        );
        fs::write(tr.join(format!("dicer_norm_{i}.jsonl")), s).unwrap();
    }
    let mut dicer = String::from("{\"type\":\"USER_INPUT\",\"content\":\"Active Workspaces:\\n- /home/u/dicer\"}\n");
    dicer.push_str(r#"{"type":"PLANNER_RESPONSE","step_index":1,"created_at":"2026-12-21T14:00:00Z","input_tokens":1000,"cache_read_tokens":1000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"python3 bench.py\""}}]}"#);
    dicer.push('\n');
    dicer.push_str(r#"{"type":"GENERIC","step_index":2,"status":"DONE","exit_code":0,"created_at":"2026-12-21T14:00:02Z","content":"output saved to: /tmp/steps/2/output.txt"}"#);
    dicer.push('\n');
    for step in 3..=14 {
        let tgt = if step == 3 {
            "/tmp/steps/2/output.txt"
        } else {
            "/home/u/dicer/main.py"
        };
        dicer.push_str(&format!(
            r#"{{"type":"PLANNER_RESPONSE","step_index":{step},"created_at":"2026-12-21T14:00:{:02}Z","input_tokens":15299,"cache_read_tokens":2000,"output_tokens":200,"tool_calls":[{{"name":"read_file","args":{{"Path":"{tgt}"}}}}]}}"#,
            step
        ));
        dicer.push('\n');
    }
    fs::write(tr.join("dicer_heavy.jsonl"), dicer).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert!(
        list.problems.is_empty(),
        "0-AICE session must emit ZERO alerts, got: {:?}",
        list.problems.iter().map(|p| (&p.category, p.occurrences)).collect::<Vec<_>>()
    );
    assert!(snap.anomalies.is_empty(), "0-AICE session must not populate anomalies");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step29_03_zero_aice_cmd_position_gate_rejects_substrings_and_accepts_real_bins() {
    let run_single = |tag: &str, cmd_json_escaped: &str| {
        let dir = fresh_dir(tag);
        let tr = dir.join("tr");
        fs::create_dir_all(&tr).unwrap();
        fs::write(dir.join("gains.jsonl"), "").unwrap();
        fs::write(dir.join("errors.jsonl"), "").unwrap();
        fs::write(dir.join("routing.jsonl"), "").unwrap();
        let sess = format!(
            concat!(
                "{{\"type\":\"USER_INPUT\",\"content\":\"Active Workspaces:\\n- /home/u/third_party\"}}\n",
                "{{\"type\":\"PLANNER_RESPONSE\",\"step_index\":1,\"created_at\":\"2026-12-21T14:00:00Z\",\"input_tokens\":1000,\"cache_read_tokens\":1000,\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"{cmd}\\\"\"}}}}]}}\n",
                "{{\"type\":\"GENERIC\",\"step_index\":2,\"status\":\"DONE\",\"exit_code\":0,\"created_at\":\"2026-12-21T14:00:01Z\",\"content\":\"ok\"}}\n",
                "{{\"type\":\"PLANNER_RESPONSE\",\"step_index\":3,\"created_at\":\"2026-12-21T14:00:02Z\",\"input_tokens\":12000,\"cache_read_tokens\":1000,\"output_tokens\":200,\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/third_party/main.py\"}}}}]}}\n",
                "{{\"type\":\"PLANNER_RESPONSE\",\"step_index\":4,\"created_at\":\"2026-12-21T14:00:03Z\",\"input_tokens\":500,\"cache_read_tokens\":5000,\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/third_party/main.py\"}}}}]}}\n",
                "{{\"type\":\"PLANNER_RESPONSE\",\"step_index\":5,\"created_at\":\"2026-12-21T14:00:04Z\",\"input_tokens\":500,\"cache_read_tokens\":5000,\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/third_party/other.py\"}}}}]}}\n",
            ),
            cmd = cmd_json_escaped
        );
        fs::write(tr.join("sess.jsonl"), sess).unwrap();
        let mut cache = CentralTelemetryCache::default();
        let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
        let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
        let prob_cats: Vec<String> = list.problems.iter().map(|p| p.category.clone()).collect();
        let anomaly_count = snap.anomalies.len();
        let _ = fs::remove_dir_all(&dir);
        (prob_cats, anomaly_count)
    };

    // Hostile non-AICE commands that merely mention "aice " in paths, quotes, or probes MUST stay 0-AICE!
    let non_aice_cmds = [
        ("git_path", r#"git -C /home/forart/dev/aice log --oneline -n 5"#),
        ("py_print", r#"python3 -c 'print(\"aice read\")'"#),
        ("echo_splice", r#"echo \"aice splice\""#),
        ("cd_aice_dir", r#"cd /home/forart/dev/aice && git status"#),
        ("which_aice", r#"which aice"#),
        ("cmd_v_aice", r#"command -v aice"#),
        ("env_val_only", r#"AICE_BIN=/home/forart/.local/bin/aice echo hi"#),
    ];
    for (tag, cmd) in non_aice_cmds {
        let (probs, anom) = run_single(&format!("neg_{tag}"), cmd);
        assert!(
            probs.is_empty() && anom == 0,
            "non-AICE cmd `{cmd}` must have session_has_aice_activity==false, got probs={probs:?}, anomalies={anom}"
        );
    }

    // Genuine command-position AICE CLI invocations MUST flip session_has_aice_activity == true!
    let real_aice_cmds = [
        ("bare_read", r#"aice read src/a.rs"#),
        ("abs_splice", r#"/home/forart/.local/bin/aice splice"#),
        ("env_search", r#"AICE_BIN=x aice search foo"#),
        ("wrap_ver", r#"env FOO=1 timeout 10 /home/forart/.local/bin/aice --version"#),
        ("chain_help", r#"cd /tmp && aice --help"#),
    ];
    for (tag, cmd) in real_aice_cmds {
        let (probs, anom) = run_single(&format!("pos_{tag}"), cmd);
        // Step 30: consecutive_read_streak requires >=5 consecutive AICE-only read turns; uncached_input_spike proves session_has_aice_activity==true.
        assert!(
            probs.iter().any(|c| c == "uncached_input_spike"),
            "real AICE cmd `{cmd}` must have session_has_aice_activity==true, got probs={probs:?}, anomalies={anom}"
        );
    }
}

#[test]
fn step29_03_detector_false_positive_precision_guards() {
    let dir = fresh_dir("fp_guards");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    let ts = 1_797_900_000_000u64;
    // Gains:
    // 1) MCP write (splice) ac=15000 -> MUST NOT trigger mcp_output_spill
    // 2) CLI write (create) ac=18000 -> MUST NOT trigger cli_output_spill
    // 3) CLI read ac=9595 (<= 9600) -> MUST NOT trigger cli_output_spill
    // 4) CLI read ac=8801 (> 8800, aligned with Step 32 C3 & Step 33_04) -> MUST trigger cli_output_spill
    let gains = [
        format!(r#"{{"t":{ts},"r":"/home/u/proj","p":"proj","f":"src/w1.rs","o":"splice","s":"mcp","a":"antigravity","nc":15000,"ac":15000,"n1":3500,"a1":3500,"n2":3500,"a2":3500,"w":true,"v":"0.9.61"}}"#),
        format!(r#"{{"t":{},"r":"/home/u/proj","p":"proj","f":"src/w2.rs","o":"create","s":"cli","a":"antigravity","nc":18000,"ac":18000,"n1":4200,"a1":4200,"n2":4200,"a2":4200,"w":true,"v":"0.9.61"}}"#, ts + 1000),
        format!(r#"{{"t":{},"r":"/home/u/proj","p":"proj","f":"src/ok_cap.rs","o":"read","s":"cli","a":"antigravity","nc":20000,"ac":8795,"n1":5000,"a1":2300,"n2":5000,"a2":2300,"v":"0.9.61"}}"#, ts + 2000),
        format!(r#"{{"t":{},"r":"/home/u/proj","p":"proj","f":"src/true_spill.rs","o":"read","s":"cli","a":"antigravity","nc":20000,"ac":8801,"n1":5000,"a1":2400,"n2":5000,"a2":2400,"v":"0.9.61"}}"#, ts + 3000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Real AICE session containing ALL 5 remaining false-positive shapes:
    // A) Healthy 82.2% cache-hit turn with input_tokens=15299 -> MUST NOT fire uncached_input_spike
    // B) Normal successful GENERIC output mentioning "hook_blocked" -> MUST NOT fire hook_denial_storm / swarm_no_mcp_cli_fallback
    // C) Parallel 3x python3 (9s/7s/6s) + aice read (1s) -> MUST NOT blame python3 duration on aice read
    // D) Chained `aice splice ... && ./gradlew test` backgrounded -> MUST NOT fire cli_command_timeout_bg
    // E) Non-AICE `python3` spill to output.txt -> read_file output.txt -> MUST NOT fire spill_recovery_turn
    // F) Duplicate native reads of unrelated file `notes.txt` (never read via AICE) -> MUST NOT fire duplicate_file_read
    // G) Parallel 65KB splice streaming wait (0f40d883 step 85-88 shape) -> MUST NOT fire cli_command_timeout_bg
    // H) Native scratch edit under .gemini/brain/.../scratch/ -> MUST NOT fire post_splice_reread_or_resplice
    let session = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T14:50:00Z","content":"<swarm_worker> Active Workspaces:\n- /home/u/proj"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:50:01Z","input_tokens":1000,"cache_read_tokens":9000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/proj/src/lib.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:50:02Z","content":"Created At: 2026-12-21T14:50:01Z\nCompleted At: 2026-12-21T14:50:02Z\n// file: src/lib.rs\nlet x = \"hook_blocked\";\nlet y = \"hook_blocked\";"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:50:10Z","input_tokens":15299,"cache_read_tokens":70645,"output_tokens":300,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"python3 slow1.py\""}},{"name":"run_command","args":{"CommandLine":"\"python3 slow2.py\""}},{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/proj/src/other.rs\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:50:19Z","content":"Created At: 2026-12-21T14:50:10Z\nCompleted At: 2026-12-21T14:50:19Z\noutput saved to: /tmp/steps/4/output.txt"}"#, "\n",
        r#"{"step_index":5,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:50:17Z","content":"Created At: 2026-12-21T14:50:10Z\nCompleted At: 2026-12-21T14:50:17Z\ndone2"}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:50:11Z","content":"Created At: 2026-12-21T14:50:10Z\nCompleted At: 2026-12-21T14:50:11Z\n// file: src/other.rs"}"#, "\n",
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:50:25Z","input_tokens":1000,"cache_read_tokens":80000,"tool_calls":[{"name":"read_file","args":{"Path":"/tmp/steps/4/output.txt"}},{"name":"read_file","args":{"Path":"/home/u/proj/notes.txt"}},{"name":"read_file","args":{"Path":"/home/u/proj/notes.txt"}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","created_at":"2026-12-21T14:50:26Z","content":"ok1"}"#, "\n",
        r#"{"step_index":9,"type":"GENERIC","status":"DONE","created_at":"2026-12-21T14:50:26Z","content":"ok2"}"#, "\n",
        r#"{"step_index":10,"type":"GENERIC","status":"DONE","created_at":"2026-12-21T14:50:26Z","content":"ok3"}"#, "\n",
        r#"{"step_index":11,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:50:30Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\\n=== src/a.rs ===\\nEOF\\n./gradlew test\""}}]}"#, "\n",
        r#"{"step_index":12,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-21T14:50:32Z","content":"Created At: 2026-12-21T14:50:30Z\nTool is running as a background task\nTask Description: aice splice && ./gradlew test"}"#, "\n",
        r#"{"step_index":13,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:51:00Z","tool_calls":[{"name":"read_board","args":{"limit":"10"}},{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\\n=== src/b.rs ===\\nEOF\""}},{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\\n=== src/c.rs ===\\nEOF\""}}]}"#, "\n",
        r#"{"step_index":14,"type":"GENERIC","status":"DONE","created_at":"2026-12-21T14:52:14Z","content":"Created At: 2026-12-21T14:51:00Z\nCompleted At: 2026-12-21T14:52:14Z\n{\"messages\":[]}"}"#, "\n",
        r#"{"step_index":15,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:52:15Z","content":"Created At: 2026-12-21T14:51:03Z\nCompleted At: 2026-12-21T14:52:15Z\nCommand exited with code 0.\nOK 1/1"}"#, "\n",
        r#"{"step_index":16,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:52:15Z","content":"Created At: 2026-12-21T14:52:14Z\nCompleted At: 2026-12-21T14:52:15Z\nCommand exited with code 0.\nOK 1/1"}"#, "\n",
        r#"{"step_index":17,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:52:20Z","tool_calls":[{"name":"write_file","args":{"Path":"/home/u/.gemini/brain/abc/scratch/tmp.py"}}]}"#, "\n",
        r#"{"step_index":18,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:52:21Z","tool_calls":[{"name":"edit_file","args":{"Path":"/home/u/.gemini/brain/abc/scratch/tmp.py"}}]}"#, "\n"
    );
    fs::write(tr.join("clean_aice_session.jsonl"), session).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let cats: Vec<&str> = list.problems.iter().map(|p| p.category.as_str()).collect();

    assert_eq!(cats, vec!["cli_output_spill"], "ONLY the true >8800B CLI read spill must fire; got {cats:?}");
    assert_eq!(list.problems[0].occurrences, 1, "only ac=8801 should fire, not ac=8795 or writes");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step29_03_fork_dedup_new_detectors_error_clustering_and_project_alignment() {
    let dir = fresh_dir("new_det_cluster");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();

    // Error clustering checks:
    assert_eq!(
        classify_friction_cause("Hunk search block not found in src/a.rs"),
        "Hunk search block mismatch"
    );
    assert_eq!(
        classify_friction_cause("Path not found: src/missing.rs"),
        "File read / path not found"
    );
    assert_eq!(
        classify_friction_cause("Target path does not exist: $f"),
        "File read / path not found"
    );
    let (_, _, batch_title) = fingerprint_error(
        "splice",
        "❌ Error splicing <batch-splice>:\nERR custom opaque engine message in foo.rs",
    );
    assert!(
        batch_title.contains("ERR custom opaque engine message") && !batch_title.contains("❌ Error splicing"),
        "title must extract ERR line instead of batch header, got: {batch_title}"
    );

    // Forked transcript dedup (3 forked workers sharing identical timestamped backgrounded standalone aice CLI) +
    // client_mcp_error + D5 ([compacted to :outline does NOT trigger pagination chain; [capped at inline limit DOES)
    // + misaligned duplicate basename projects!
    let forked_event = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T14:55:00Z","content":"Active Workspaces:\n- /home/u/dev/hollow-meridian"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:55:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/dev/hollow-meridian/src/lib.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-21T14:55:08Z","content":"Created At: 2026-12-21T14:55:01Z\nTool is running as a background task\nTask Description: aice read /home/u/dev/hollow-meridian/src/lib.rs\n// [compacted to :outline]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:55:09Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/dev/hollow-meridian/src/lib.rs:L1-L40\""}}]}"#, "\n"
    );
    for i in 0..3 {
        fs::write(tr.join(format!("fork_{i}.jsonl")), forked_event).unwrap();
    }

    // D5: Genuine inline body cap (`[capped at inline limit`) followed by continuation slice triggers truncation_pagination_chain.
    let capped_chain = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T14:55:20Z","content":"Active Workspaces:\n- /home/u/dev/hollow-meridian"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:55:21Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/dev/hollow-meridian/src/big.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-21T14:55:22Z","content":"// file: src/big.rs\nfn big() {}\n// [capped at inline limit: 8800B — next: src/big.rs:L41-L80]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:55:23Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/dev/hollow-meridian/src/big.rs:L41-L80\""}}]}"#, "\n"
    );
    fs::write(tr.join("capped_chain.jsonl"), capped_chain).unwrap();

    // Client-side MCP failure (unlogged in errors.jsonl)
    let mcp_err_sess = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T14:56:00Z","content":"Active Workspaces:\n- /home/u/games/hollow-meridian"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:56:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"\"aice\"","ToolName":"\"aice_read\"","Arguments":"{\"path\":\"/home/u/games/hollow-meridian/src/app.ts\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"ERROR","error":"tool aice_read is not enabled for server aice","created_at":"2026-12-21T14:56:02Z","content":"Encountered error: tool aice_read is not enabled for server aice"}"#, "\n"
    );
    fs::write(tr.join("mcp_err.jsonl"), mcp_err_sess).unwrap();

    // Two projects with duplicate basename `hollow-meridian` + another project `z-zeta` on the SAME error cluster
    let errs = concat!(
        r#"{"timestamp":1797900001000,"projectRoot":"/home/u/dev/hollow-meridian","projectName":"hollow-meridian","filePath":"a.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.61","errorMessage":"Hunk search block not found"}"#, "\n",
        r#"{"timestamp":1797900002000,"projectRoot":"/home/u/games/hollow-meridian","projectName":"hollow-meridian","filePath":"b.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.61","errorMessage":"Hunk search block not found"}"#, "\n",
        r#"{"timestamp":1797900003000,"projectRoot":"/home/u/aaa-alpha","projectName":"z-display","filePath":"c.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.61","errorMessage":"Hunk search block not found"}"#, "\n"
    );
    fs::write(dir.join("errors.jsonl"), errs).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });

    let slow = list.problems.iter().find(|p| p.category == "cli_command_timeout_bg").expect("slow aice read");
    assert_eq!(slow.occurrences, 1, "3 identical forked transcripts must dedup to 1 occurrence");

    let pag = list
        .problems
        .iter()
        .find(|p| p.category == "truncation_pagination_chain")
        .expect("genuine [capped at inline limit re-read must trigger truncation_pagination_chain");
    assert_eq!(pag.occurrences, 1, "D5: only genuine inline cap triggers pagination chain, not [compacted to :outline");
    let pag_det = get_problem_detail_filtered(&snap, &pag.id, None, None, 0, 50).expect("pag detail");
    assert!(
        pag_det.affected_files.iter().any(|f| f.file.ends_with("src/big.rs"))
            && pag_det.affected_files.iter().all(|f| !f.file.ends_with("src/lib.rs")),
        "D5: src/big.rs must trigger pagination chain while [compacted to :outline src/lib.rs must NOT: {:?}",
        pag_det.affected_files
    );
    assert!(
        list.problems.iter().any(|p| p.category == "client_mcp_error"),
        "tool aice_read is not enabled must trigger client_mcp_error"
    );

    // Project pill lockstep alignment & duplicate basename disambiguation
    let hunk = list.problems.iter().find(|p| p.category == "Hunk search block mismatch").expect("hunk cluster");
    assert_eq!(hunk.projects.len(), 3);
    assert_eq!(hunk.projects.len(), hunk.project_names.len(), "projects and projectNames must have identical length");
    for (root, label) in hunk.projects.iter().zip(hunk.project_names.iter()) {
        if root.ends_with("/dev/hollow-meridian") {
            assert_eq!(label, "dev/hollow-meridian", "duplicate basename must disambiguate with parent");
        } else if root.ends_with("/games/hollow-meridian") {
            assert_eq!(label, "games/hollow-meridian", "duplicate basename must disambiguate with parent");
        } else if root.ends_with("/aaa-alpha") {
            assert_eq!(label, "z-display", "non-colliding project name must stay paired with its exact root index");
        }
    }

    // RoutingEvent auto-emits aiceVersion on append without breaking existing struct literal
    let rpath = dir.join("routing_ver.jsonl");
    let rev = RoutingEvent {
        timestamp_ms: 1_797_900_005_000,
        project_root: "/home/u/proj".into(),
        project_name: "proj".into(),
        agent: "agy".into(),
        tool: "read_file".into(),
        target: "src/lib.rs".into(),
        routing: "fallback".into(),
        reason: "external_path".into(),
        voluntary: false,
        surface: "hook".into(),
    };
    append_routing_event(&rpath, &rev).unwrap();
    let raw_r = fs::read_to_string(&rpath).unwrap();
    assert!(raw_r.contains("\"aiceVersion\":"), "append_routing_event must auto-populate aiceVersion: {raw_r}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step29_03_verdict_dead_zero_stats_cap_starvation_and_perf() {
    let dir = fresh_dir("verdict_stats_perf");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    // 1. Positive net savings (+50,000t) + splice error rate 10% (> 5%) -> NET-POSITIVE (HIGH SPLICE ERR), NOT TOKEN-CONSUMING
    let mut gains = String::new();
    for i in 0..20u64 {
        gains.push_str(&format!(
            "{{\"t\":{},\"r\":\"/home/u/alpha\",\"p\":\"alpha\",\"f\":\"src/f_{i}.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":20000,\"ac\":4000,\"n1\":5000,\"a1\":1000,\"n2\":5000,\"a2\":1000,\"rn\":5000,\"rs\":4000,\"v\":\"0.9.61\"}}\n",
            1_797_900_000_000u64 + i * 1000
        ));
    }
    for i in 0..9u64 {
        gains.push_str(&format!(
            "{{\"t\":{},\"r\":\"/home/u/alpha\",\"p\":\"alpha\",\"f\":\"src/w_{i}.rs\",\"o\":\"splice\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":400,\"n1\":1000,\"a1\":100,\"n2\":1000,\"a2\":100,\"rn\":1000,\"rs\":900,\"w\":true,\"v\":\"0.9.61\"}}\n",
            1_797_900_050_000u64 + i * 1000
        ));
    }
    fs::write(dir.join("gains.jsonl"), &gains).unwrap();
    fs::write(
        dir.join("errors.jsonl"),
        "{\"timestamp\":1797900090000,\"projectRoot\":\"/home/u/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/w_bad.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.61\",\"errorMessage\":\"Hunk search block not found\"}\n",
    ).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let gain = build_gain_report(&GainQuery {
        project: None,
        unique: false,
        telemetry_path: Some(dir.join("gains.jsonl")),
        drop_ephemeral: false,
    });
    assert!(gain.economics.net_end_to_end_saved_cl100k > 0);
    assert!(gain.economics.splice_error_rate_pct > 5.0);
    assert_eq!(
        gain.economics.end_to_end_verdict,
        "NET-POSITIVE (HIGH SPLICE ERR)",
        "net-positive savings with >5% splice error rate must not report TOKEN-CONSUMING"
    );

    // 2. globalGain.problemCounts in build_central_stats_json must match top-level problemCounts (not dead zero!)
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let stats_raw = build_central_stats_json(&snap, true);
    let stats_val = parse_json(&stats_raw).expect("valid stats json");
    let s_obj = stats_val.as_object().unwrap();
    let hc = s_obj.get("historyCoverage").unwrap().as_object().unwrap();
    assert!(hc.contains_key("totalRealTranscriptsFound"), "historyCoverage must expose totalRealTranscriptsFound");
    let top_open = s_obj.get("problemCounts").unwrap().as_object().unwrap().get("open").and_then(JsonValue::as_u64).unwrap();
    let gg_open = s_obj.get("globalGain").unwrap().as_object().unwrap().get("problemCounts").unwrap().as_object().unwrap().get("open").and_then(JsonValue::as_u64).unwrap();
    assert!(top_open >= 1);
    assert_eq!(gg_open, top_open, "globalGain.problemCounts.open must match top-level problemCounts.open");
    assert!(s_obj.contains_key("availableVersions"), "stats JSON must expose availableVersions");

    let list = query_problems(&snap, &ProblemFilter::default());
    let list_val = parse_json(&problems_list_to_json(&list)).expect("valid list json");
    assert!(list_val.as_object().unwrap().contains_key("availableVersions"), "list JSON must expose availableVersions");

    // 3. 500-cap starvation: 4-month-old Claude/Codex transcripts must NOT starve recent AntigravityCli sessions
    let cap_root = fresh_dir("cap_starve");
    let agy_cli = cap_root.join("agy_cli/brain");
    let claude = cap_root.join("claude/projects/-home-u-old");
    let codex = cap_root.join("codex/sessions/2026/07/08");
    for d in [&agy_cli, &claude, &codex] {
        fs::create_dir_all(d).unwrap();
    }
    let old_mtime = filetime_secs_ago(120 * 86_400);
    for i in 0..30 {
        let p = claude.join(format!("old_c_{i}.jsonl"));
        fs::write(&p, "{}\n").unwrap();
        set_mtime_secs(&p, old_mtime);
    }
    for i in 0..20 {
        let p = codex.join(format!("old_x_{i}.jsonl"));
        fs::write(&p, "{}\n").unwrap();
        set_mtime_secs(&p, old_mtime);
    }
    for i in 0..50 {
        let uid = format!("aaaaaaaa-1111-2222-3333-{i:012}");
        let p = agy_cli.join(&uid).join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "{}\n").unwrap();
    }
    let (selected, _ephem) = select_live_transcripts_from_sources(
        &[
            (TranscriptSource::AntigravityCli, agy_cli.clone()),
            (TranscriptSource::ClaudeCode, cap_root.join("claude/projects")),
            (TranscriptSource::Codex, cap_root.join("codex/sessions")),
        ],
        &BTreeMap::new(),
        50,
    );
    let agy_picked = selected.iter().filter(|p| p.starts_with(&agy_cli)).count();
    assert_eq!(
        agy_picked, 50,
        "all 50 recent agy-cli transcripts must win over 120-day-old Claude/Codex transcripts, got {agy_picked}/50"
    );

    // 4. get_project_detail warm latency check on 20,000 events (< 50ms, well below 485-784ms!)
    let perf_dir = fresh_dir("proj_detail_perf");
    let mut big_gains = String::with_capacity(20_000 * 140);
    for i in 0..20_000u64 {
        let proj = if i % 5 == 0 { "/home/u/alpha" } else { "/home/u/beta" };
        let pname = if i % 5 == 0 { "alpha" } else { "beta" };
        big_gains.push_str(&format!(
            "{{\"t\":{},\"r\":\"{proj}\",\"p\":\"{pname}\",\"f\":\"src/f.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":400,\"ac\":100,\"n1\":100,\"a1\":25,\"n2\":100,\"a2\":25}}\n",
            1_797_900_000_000u64 + i
        ));
    }
    fs::write(perf_dir.join("gains.jsonl"), &big_gains).unwrap();
    fs::write(perf_dir.join("errors.jsonl"), "").unwrap();
    fs::write(perf_dir.join("routing.jsonl"), "").unwrap();
    let perf_tr = perf_dir.join("tr");
    fs::create_dir_all(&perf_tr).unwrap();
    let mut perf_cache = CentralTelemetryCache::default();
    let perf_snap = load_central_problems_snapshot(&mut perf_cache, Some(&perf_dir), Some(&perf_tr));
    let t0 = Instant::now();
    let pdet = get_project_detail(&perf_snap, "/home/u/alpha").expect("alpha detail");
    let elapsed = t0.elapsed();
    assert_eq!(pdet.overview.total_calls, 4_000);
    assert!(
        elapsed < Duration::from_millis(50),
        "get_project_detail must complete in < 50ms on 20K events, took {elapsed:?}"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&cap_root);
    let _ = fs::remove_dir_all(&perf_dir);
}

fn filetime_secs_ago(secs: u64) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        .saturating_sub(secs)
}

fn set_mtime_secs(path: &Path, epoch_secs: u64) {
    let ts = format!("@{epoch_secs}");
    let st = std::process::Command::new("touch")
        .args(["-d", &ts])
        .arg(path)
        .status()
        .expect("touch mtime");
    assert!(st.success(), "touch -d {ts} failed");
}

#[test]
fn step29_03_cross_source_dedup_hallucinated_flags_and_worktree_rollup() {
    let dir = fresh_dir("dedup_flags_wt");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let base_ts = 1_797_910_000_000u64;

    // 1. Cross-source dedup: BOTH ledger + transcript emit hook_denial_storm AND post_splice_re-read
    let gains = [
        format!(r#"{{"t":{},"r":"/home/u/repo","p":"repo","f":"src/ed.rs","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"w":true,"v":"0.9.61"}}"#, base_ts),
        format!(r#"{{"t":{},"r":"/home/u/repo","p":"repo","f":"src/ed.rs","o":"read","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.61"}}"#, base_ts + 5_000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    let routing = [
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/repo","projectName":"repo","agent":"agy","tool":"read_file","target":"a.rs","routing":"hook_blocked","reason":"denied","voluntary":false,"surface":"hook","aiceVersion":"0.9.61"}}"#, base_ts + 1_000),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/repo","projectName":"repo","agent":"agy","tool":"read_file","target":"b.rs","routing":"hook_blocked","reason":"denied","voluntary":false,"surface":"hook","aiceVersion":"0.9.61"}}"#, base_ts + 2_000),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/repo","projectName":"repo","agent":"agy","tool":"write_file","target":"c.rs","routing":"hook_blocked","reason":"denied","voluntary":false,"surface":"hook","aiceVersion":"0.9.61"}}"#, base_ts + 3_000),
    ];
    fs::write(dir.join("routing.jsonl"), format!("{}\n", routing.join("\n"))).unwrap();

    // Transcript hitting: same hook_denial_storm, same post_splice_re-read, productive `which aice && aice read` (NO alert),
    // failed `--lines`, `--glob`, `--outline`, `--path`, failed `--raw`, and valid succeeding `--raw` (NO alert).
    let sess = format!(
        concat!(
            r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- /home/u/repo"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{{\"path\":\"/home/u/repo/src/ed.rs\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"DONE","timestamp":{t2},"content":"OK 1/1"}}"#, "\n",
            r#"{{"step_index":3,"type":"PLANNER_RESPONSE","timestamp":{t3},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"paths\":[\"/home/u/repo/src/ed.rs\"]}}"}}}}]}}"#, "\n",
            r#"{{"step_index":4,"type":"GENERIC","status":"DONE","timestamp":{t4},"content":"// file: src/ed.rs"}}"#, "\n",
            r#"{{"step_index":5,"type":"GENERIC","status":"ERROR","timestamp":{t5},"error":"tool call denied by pre-tool hook: use aice","content":"denied"}}"#, "\n",
            r#"{{"step_index":6,"type":"GENERIC","status":"ERROR","timestamp":{t6},"error":"tool call denied by pre-tool hook: use aice","content":"denied"}}"#, "\n",
            r#"{{"step_index":7,"type":"PLANNER_RESPONSE","timestamp":{t7},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"which aice && aice read /home/u/repo/src/x.rs\""}}}}]}}"#, "\n",
            r#"{{"step_index":8,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t8},"content":"// file: src/x.rs"}}"#, "\n",
            r#"{{"step_index":9,"type":"PLANNER_RESPONSE","timestamp":{t9},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/repo/src/x.rs --raw\""}}}}]}}"#, "\n",
            r#"{{"step_index":10,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t10},"content":"raw content ok"}}"#, "\n",
            r#"{{"step_index":11,"type":"PLANNER_RESPONSE","timestamp":{t11},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read /home/u/repo/src/x.rs --glob *.rs\""}}}}]}}"#, "\n",
            r#"{{"step_index":12,"type":"GENERIC","status":"DONE","exit_code":1,"timestamp":{t12},"content":"unknown option '--glob'"}}"#, "\n",
            r#"{{"step_index":13,"type":"PLANNER_RESPONSE","timestamp":{t13},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice splice --raw\""}}}}]}}"#, "\n",
            r#"{{"step_index":14,"type":"GENERIC","status":"DONE","exit_code":1,"timestamp":{t14},"content":"unknown option '--raw' for 'splice'"}}"#, "\n"
        ),
        t0 = base_ts,
        t1 = base_ts + 1_000,
        t2 = base_ts + 2_000,
        t3 = base_ts + 5_000,
        t4 = base_ts + 6_000,
        t5 = base_ts + 7_000,
        t6 = base_ts + 8_000,
        t7 = base_ts + 9_000,
        t8 = base_ts + 10_000,
        t9 = base_ts + 11_000,
        t10 = base_ts + 12_000,
        t11 = base_ts + 13_000,
        t12 = base_ts + 14_000,
        t13 = base_ts + 15_000,
        t14 = base_ts + 16_000,
    );
    fs::write(tr.join("dedup_sess.jsonl"), sess).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });

    let storm = list.problems.iter().find(|p| p.category == "hook_denial_storm").expect("storm");
    assert_eq!(storm.occurrences, 1, "ledger + transcript hook_denial_storm in same window must dedup to 1");

    let ps = list.problems.iter().find(|p| p.fingerprint == "pat:post_splice_re-read").expect("post_splice_re-read");
    assert_eq!(ps.occurrences, 1, "ledger + transcript post_splice_re-read on same file within 120s must dedup to 1");

    // Step 30: hallucinated CLI flags stay strictly in hallucinated_cli_flag (not mislabeled as hook_forced_help_turn).
    let help = list.problems.iter().find(|p| p.category == "hallucinated_cli_flag").expect("hallucinated flags");
    assert_eq!(
        help.occurrences, 2,
        "only failed --glob and failed --raw should fire (NOT productive `which aice && aice read` or valid `--raw`)"
    );

    // 2. Real git worktree parent-repo resolution: create a non-tmp real-like dir or test directly on our own real worktree!
    let cwd = std::env::current_dir().unwrap();
    if cwd.to_string_lossy().contains("/worktrees/") && cwd.join(".git").is_file() {
        let parent = resolve_worktree_parent_repo(&cwd).expect("current real swarm worktree must resolve to parent repo");
        assert!(!is_ephemeral_path(&cwd), "live real swarm worktree must NOT be dropped as ephemeral");
        assert_eq!(resolve_effective_project_root(&cwd), parent);
        let wt_gains = dir.join("wt_gains.jsonl");
        let _ = meter_rich_payload(&TelemetryRichInput {
            project_root: &cwd,
            file_label: "src/lib.rs",
            op_kind: TelemetryOpKind::Read,
            surface_label: "cli",
            raw_baseline: "fn a() {}\n",
            emitted_payload: "fn a(){}\n",
            realistic_native_payload: None,
            multi_files: &[],
            language: Some("Rust"),
            agent: Some("antigravity"),
            is_search_mode: false,
            preserved_trivia_tokens: 0,
            wasted_input_tokens: None,
            explicit_telemetry_path: Some(&wt_gains),
            record_ledger: true,
            should_meter_bpe: true,
        });
        let loaded = aice_telemetry::load_telemetry_events(&wt_gains, false);
        assert_eq!(loaded.len(), 1);
        assert_eq!(
            loaded[0].project_root,
            parent.display().to_string(),
            "worktree telemetry must roll up under parent repo root"
        );
    }
    // Synthetic non-existent & /tmp worktrees MUST remain ephemeral!
    assert!(is_ephemeral_path(Path::new("/tmp/worktrees/swarm-fake/repo")));
    assert!(is_ephemeral_path(Path::new("/home/forart/.gemini/antigravity-cli/worktrees/nonexistent/swarm-x")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step29_03_version_filtering_bulk_solve_incremental_cache_and_shared_cache() {
    let dir = fresh_dir("version_bulk_shared");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let ts_old = 1_797_800_000_000u64;
    let ts_new = 1_797_950_000_000u64;

    // v0.9.60: genuinely bloated sliced read (ov=80 > 50 and > 10% of rn=100) + splice error + fallback routing
    // v0.9.61: winning sliced reads + 0 splice errors + direct routing
    let gains = format!(
        concat!(
            "{{\"t\":{t0},\"r\":\"/home/u/app\",\"p\":\"app\",\"f\":\"src/a.rs\",\"o\":\"read\",\"s\":\"cli\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":720,\"n1\":1000,\"a1\":180,\"n2\":1000,\"a2\":180,\"rn\":100,\"rs\":-80,\"v\":\"0.9.60\"}}\n",
            "{{\"t\":{t1},\"r\":\"/home/u/app\",\"p\":\"app\",\"f\":\"src/b.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":100000,\"ac\":6000,\"n1\":25000,\"a1\":1500,\"n2\":25000,\"a2\":1500,\"rn\":25000,\"rs\":23500,\"v\":\"0.9.61\"}}\n"
        ),
        t0 = ts_old,
        t1 = ts_new,
    );
    let errs = format!(
        concat!(
            "{{\"timestamp\":{t0},\"projectRoot\":\"/home/u/app\",\"projectName\":\"app\",\"filePath\":\"src/old.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found\"}}\n",
            "{{\"timestamp\":{t1},\"projectRoot\":\"/home/u/app\",\"projectName\":\"app\",\"filePath\":\"src/new.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.61\",\"errorMessage\":\"Path not found: src/new.rs\"}}\n"
        ),
        t0 = ts_old + 100,
        t1 = ts_new + 100,
    );
    let routing = format!(
        concat!(
            "{{\"timestamp\":{t0},\"projectRoot\":\"/home/u/app\",\"projectName\":\"app\",\"agent\":\"agy\",\"tool\":\"read_file\",\"target\":\"a.rs\",\"routing\":\"fallback\",\"reason\":\"disabled_project\",\"voluntary\":false,\"surface\":\"hook\",\"aiceVersion\":\"0.9.60\"}}\n",
            "{{\"timestamp\":{t1},\"projectRoot\":\"/home/u/app\",\"projectName\":\"app\",\"agent\":\"agy\",\"tool\":\"aice_read\",\"target\":\"b.rs\",\"routing\":\"direct\",\"reason\":\"ok\",\"voluntary\":true,\"surface\":\"mcp\",\"aiceVersion\":\"0.9.61\"}}\n"
        ),
        t0 = ts_old + 200,
        t1 = ts_new + 200,
    );
    fs::write(dir.join("gains.jsonl"), &gains).unwrap();
    fs::write(dir.join("errors.jsonl"), &errs).unwrap();
    fs::write(dir.join("routing.jsonl"), &routing).unwrap();

    // Verify load_routing_events_with_versions preserves per-row aiceVersion
    let rvers = load_routing_events_with_versions(&dir.join("routing.jsonl"), false);
    assert_eq!(rvers.len(), 2);
    assert_eq!(rvers[0].1.as_deref(), Some("0.9.60"));
    assert_eq!(rvers[1].1.as_deref(), Some("0.9.61"));

    // Verify SharedTelemetryCache + available_versions (semver descending!)
    let shared = SharedTelemetryCache::new();
    let snap = shared.snapshot(Some(&dir), Some(&tr)).expect("shared snap");
    assert_eq!(available_versions(&snap), vec!["0.9.61".to_string(), "0.9.60".to_string()]);

    // Version-filtered Problems
    let v61_list = query_problems_filtered(
        &snap,
        &ProblemFilter { hide_ephemeral: false, ..Default::default() },
        &ProblemQueryExtra { version: Some("0.9.61".into()), since_ms: None },
    );
    assert_eq!(v61_list.problems.len(), 1);
    assert_eq!(v61_list.problems[0].category, "File read / path not found");
    let det = get_problem_detail_filtered(
        &snap,
        &v61_list.problems[0].id,
        None,
        Some(&ProblemQueryExtra { version: Some("0.9.61".into()), since_ms: None }),
        0,
        50,
    )
    .expect("v61 detail");
    assert_eq!(det.total_occurrences, 1);

    // Version-filtered Stats (v0.9.61 must show 0% splice error rate & TOKEN-REDUCING, unmasked by v0.9.60!)
    let sf61 = StatsFilter { hide_ephemeral: true, version: Some("0.9.61".into()), window_ms: None, since_ms: None };
    let gain61 = build_gain_report_filtered(&snap, &sf61);
    assert_eq!(gain61.total_operations, 1);
    assert_eq!(gain61.economics.splice_error_rate_pct, 0.0);
    assert_eq!(gain61.economics.end_to_end_verdict, "TOKEN-REDUCING");
    assert_eq!(gain61.routing_stats.fallback_ops, 0);
    let stats61_json = parse_json(&build_central_stats_json_filtered(&snap, &sf61)).unwrap();
    let s61 = stats61_json.as_object().unwrap();
    assert_eq!(
        s61.get("globalGain").unwrap().as_object().unwrap().get("endToEndVerdict").and_then(JsonValue::as_str),
        Some("TOKEN-REDUCING")
    );
    assert_eq!(
        s61.get("problemCounts").unwrap().as_object().unwrap().get("open").and_then(JsonValue::as_u64),
        Some(1)
    );

    // Bulk-solve pre-0.9.61 history: solves ONLY v0.9.60 problems, keeps v0.9.61 problem Open!
    let mut cache = CentralTelemetryCache::default();
    let bulk = bulk_solve_problems_before_version(
        &mut cache,
        Some(&dir),
        Some(&tr),
        "0.9.61",
        false,
        None,
        Some("Archived pre-0.9.61"),
    )
    .expect("bulk solve");
    assert_eq!(bulk.solved_count, 2, "must solve both v0.9.60 problems (hunk mismatch + sliced read bloat)");
    assert_eq!(bulk.skipped_active_count, 1, "must skip active v0.9.61 problem");

    let after_bulk = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let after_list = query_problems(&after_bulk, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert_eq!(after_list.counts.open, 1);
    assert_eq!(after_list.counts.solved, 2);
    let open_only: Vec<_> = after_list.problems.iter().filter(|p| p.status == ProblemStatus::Open).collect();
    assert_eq!(open_only[0].category, "File read / path not found");

    // Incremental append tail-read: appending 1 new line to gains.jsonl updates total_gain_rows cleanly
    std::thread::sleep(Duration::from_millis(15));
    let mut g_appended = gains;
    g_appended.push_str(&format!(
        "{{\"t\":{},\"r\":\"/home/u/app\",\"p\":\"app\",\"f\":\"src/c.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":1000,\"n1\":1000,\"a1\":250,\"n2\":1000,\"a2\":250,\"rn\":1000,\"rs\":750,\"v\":\"0.9.62\"}}\n",
        ts_new + 5_000
    ));
    fs::write(dir.join("gains.jsonl"), &g_appended).unwrap();
    let snap_inc = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(snap_inc.history_coverage.total_gain_rows, 3);
    assert_eq!(available_versions(&snap_inc)[0], "0.9.62");

    // SharedTelemetryCache::snapshot_prefer_cached also sees new row
    let snap_sh = shared.snapshot_prefer_cached(Some(&dir), Some(&tr)).expect("prefer cached");
    assert_eq!(snap_sh.history_coverage.total_gain_rows, 3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step29_03_live_copied_telemetry_perf_and_sanity_smoke() {
    let Ok(home) = std::env::var("HOME") else { return };
    let live = PathBuf::from(home).join(".aice/telemetry");
    if !live.join("gains.jsonl").is_file() || !live.join("errors.jsonl").is_file() {
        return;
    }
    let dir = fresh_dir("live_perf_smoke");
    for f in ["gains.jsonl", "errors.jsonl", "routing.jsonl"] {
        if live.join(f).is_file() {
            let _ = fs::copy(live.join(f), dir.join(f));
        }
    }
    let empty_tr = dir.join("tr");
    fs::create_dir_all(&empty_tr).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&empty_tr));
    let list = query_problems(&snap, &ProblemFilter::default());

    // Every problem's projects[] and projectNames[] must have identical length (0 misalignment!)
    for p in &list.problems {
        assert_eq!(
            p.projects.len(),
            p.project_names.len(),
            "misaligned projects vs projectNames on {}",
            p.fingerprint
        );
    }

    // get_project_detail must complete in < 25ms release / < 150ms debug (vs old 485-784ms!)
    if let Some(first_proj) = list.projects.first() {
        let t0 = Instant::now();
        let det = get_project_detail(&snap, &first_proj.project_root).expect("project detail");
        let elapsed = t0.elapsed();
        eprintln!(
            "[step29 perf] live copied get_project_detail({}) = {:?} (gains={}, routing={})",
            first_proj.project_name,
            elapsed,
            snap.history_coverage.total_gain_rows,
            snap.history_coverage.total_routing_rows,
        );
        assert!(!det.overview.project_root.is_empty());
        #[cfg(not(debug_assertions))]
        let max_ms: u64 = 25;
        #[cfg(debug_assertions)]
        let max_ms: u64 = 150;
        assert!(
            elapsed < Duration::from_millis(max_ms),
            "live copied get_project_detail must be < {max_ms}ms, took {elapsed:?}"
        );
    }

    // globalGain.problemCounts must match top-level problemCounts (0 dead zeros!)
    let stats_val = parse_json(&build_central_stats_json(&snap, true)).expect("valid stats json");
    let obj = stats_val.as_object().unwrap();
    let top_open = obj.get("problemCounts").unwrap().as_object().unwrap().get("open").and_then(JsonValue::as_u64);
    let gg_open = obj.get("globalGain").unwrap().as_object().unwrap().get("problemCounts").unwrap().as_object().unwrap().get("open").and_then(JsonValue::as_u64);
    assert_eq!(gg_open, top_open, "live copied globalGain.problemCounts must match top-level problemCounts");

    let _ = fs::remove_dir_all(&dir);
}
