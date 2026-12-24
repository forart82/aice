use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_telemetry::{
    CentralTelemetryCache, ProblemFilter, TranscriptSource, backfill_transcripts_from_sources,
    get_problem_detail_paged, load_central_problems_snapshot, query_problems,
    select_live_transcripts_from_sources,
};

fn tmp_dir(tag: &str) -> PathBuf {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("aice_step33_{tag}_{}_{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn collect_problem_triples(
    snap: &aice_telemetry::CentralTelemetrySnapshot,
) -> Vec<(String, String, usize)> {
    let resp = query_problems(
        snap,
        &ProblemFilter {
            hide_ephemeral: false,
            ..Default::default()
        },
    );
    resp.problems
        .into_iter()
        .map(|p| (p.category, p.fingerprint, p.occurrences))
        .collect()
}

fn run_transcript_dir(
    tag: &str,
    setup: impl FnOnce(&Path, &Path),
) -> (PathBuf, aice_telemetry::CentralTelemetrySnapshot, Vec<(String, String, usize)>) {
    let dir = tmp_dir(tag);
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();
    setup(&dir, &tr);
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let triples = collect_problem_triples(&snap);
    (dir, snap, triples)
}

fn run_single(tag: &str, fname: &str, jsonl: &str) -> Vec<(String, String, usize)> {
    let (dir, _, triples) = run_transcript_dir(tag, |_, tr| {
        fs::write(tr.join(fname), jsonl).unwrap();
    });
    let _ = fs::remove_dir_all(&dir);
    triples
}

#[test]
fn step33_fix1_hydration_parallel_clamping_and_per_turn_cap_accumulation() {
    // 1A: Compact transcript.jsonl truncates middle next: cursor (`truncated_fields:["content"]`),
    // while sibling transcript_full.jsonl preserves all 3 files + middle next: cursors (901d6202/137fce8f shape).
    let (dir_hyd, _, probs_hyd) = run_transcript_dir("fix1_hydrate", |_, tr| {
        let sess_logs = tr.join("sess_901").join(".system_generated").join("logs");
        fs::create_dir_all(&sess_logs).unwrap();
        let compact = concat!(
            r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"docs/storyboard.json:L1-L160\",\"SPEC.md:outline\",\"tools/verify.py:outline\"]}"}}]}"#, "\n",
            r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:02Z","content":"// file: docs/storyboard.json [L1-L160] (json)\n{\"scene\":1}\n<truncated 4772 bytes>\n// file: SPEC.md [L1-L137] (markdown)\nsec Top # [L1-L20]\n","truncated_fields":["content"]}"#, "\n",
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"docs/storyboard.json:L95-L160\"]}"}}]}"#, "\n",
            r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:06Z","content":"// file: docs/storyboard.json [L95-L160] (json)\n{\"scene\":5}\n"}"#, "\n"
        );
        let full = concat!(
            r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"docs/storyboard.json:L1-L160\",\"SPEC.md:outline\",\"tools/verify.py:outline\"]}"}}]}"#, "\n",
            r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:02Z","content":"// file: docs/storyboard.json [L1-L160] (json)\n{\"scene\":1}\n// ... [capped at inline limit; next: docs/storyboard.json:L95-L160]\n\n// file: tools/verify.py [L1-L346] (python)\nfn main # [L308-L346]\n\n// file: SPEC.md [L1-L137] (markdown)\nsec Top # [L1-L20]\n"}"#, "\n",
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"docs/storyboard.json:L95-L160\"]}"}}]}"#, "\n",
            r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:06Z","content":"// file: docs/storyboard.json [L95-L160] (json)\n{\"scene\":5}\n"}"#, "\n"
        );
        fs::write(sess_logs.join("transcript.jsonl"), compact).unwrap();
        fs::write(sess_logs.join("transcript_full.jsonl"), full).unwrap();
    });
    let _ = fs::remove_dir_all(&dir_hyd);
    assert!(
        probs_hyd.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Fix #1a: hydrating truncated_fields from transcript_full.jsonl must prevent false duplicate_file_read; got {probs_hyd:?}"
    );
    assert!(
        probs_hyd.iter().any(|(c, _, _)| c == "truncation_pagination_chain"),
        "Fix #1a: hydrated cursor must still detect genuine pagination chain; got {probs_hyd:?}"
    );

    // 1B & 1C: Parallel same-file calls in one turn (8ed437cd shape) — range-matched clamping +
    // per-turn last_cap_reads accumulation (3 parallel capped slices of play_forms.rs + locators.rs).
    let parallel_tr = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:38:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"1-650\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"651-1305\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"3330-3815\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/locators.rs\",\"lines\":\"1-310\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: crates/apb-browser/src/play_forms.rs [L1-L650]\ncode\n// ... [capped at inline limit; next: crates/apb-browser/src/play_forms.rs:L241-L453 | parallel: crates/apb-browser/src/play_forms.rs:L454-L650]"}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: crates/apb-browser/src/play_forms.rs [L651-L1305]\ncode\n// ... [capped at inline limit; next: crates/apb-browser/src/play_forms.rs:L886-L1113]"}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: crates/apb-browser/src/play_forms.rs [L3330-L3815]\ncode\n// ... [capped at inline limit; next: crates/apb-browser/src/play_forms.rs:L3606-L3815]"}"#, "\n",
        r#"{"step_index":5,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: crates/apb-browser/src/locators.rs [L1-L310]\ncode\n// ... [capped at inline limit; next: crates/apb-browser/src/locators.rs:L204-L310]"}"#, "\n",
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:15Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"880-1305\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"3600-3815\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/play_forms.rs\",\"lines\":\"240-655\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"crates/apb-browser/src/locators.rs\",\"lines\":\"200-310\"}"}}]}"#, "\n"
    );
    let probs_par = run_single("fix1_parallel", "par.jsonl", parallel_tr);
    assert!(
        probs_par.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Fix #1b/1c: parallel same-file clamping + accumulated last_cap_reads must emit 0 duplicate_file_read; got {probs_par:?}"
    );

    // Adversarial Negative Gate: genuine overlapping re-read on already-delivered range MUST STILL DETECT!
    let neg_tr = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:38:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/play_forms.rs\",\"lines\":\"1-650\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/play_forms.rs\",\"lines\":\"3330-3815\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: src/play_forms.rs [L1-L650]\ncode\n// ... [capped at inline limit; next: src/play_forms.rs:L241-L650]"}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: src/play_forms.rs [L3330-L3815]\ncode\n"}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:15Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/play_forms.rs\",\"lines\":\"50-180\"}"}}]}"#, "\n"
    );
    let probs_neg = run_single("fix1_neg", "neg.jsonl", neg_tr);
    assert!(
        probs_neg.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Negative gate: re-reading already-delivered L50-L180 MUST detect duplicate_file_read; got {probs_neg:?}"
    );

    // 1D: Non-monotonic multi-slice cap drop (137fce8f step 23/83 shape) + tiny seam + later-turn cursor resume + negative gates!
    let multi_slice_clean = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:38:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/orchestrator.rs:L2838-L3385\",\"src/orchestrator.rs:L2220-L2441\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:06Z","content":"// file: src/orchestrator.rs (rust)\n// slice: L2838-L3385\ncode\n// ... [capped at inline limit; next: src/orchestrator.rs:L3070-L3331]"}"#, "\n",
        // Turn 2 reads undelivered L2220-L2441 + unrelated reads across Turns 3-4 so cursor ages >2 turns
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/orchestrator.rs:L2220-L2441\"]}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:11Z","content":"// file: src/orchestrator.rs [L2220-L2441]\ncode"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:15Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/other.rs:L1-L40\"]}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:16Z","content":"// file: src/other.rs [L1-L40]\ncode"}"#, "\n",
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/other.rs:L35-L120\"]}"}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:21Z","content":"// file: src/other.rs [L35-L120]\ncode"}"#, "\n",
        // Turn 5 (4 turns after Turn 1) resumes cap cursor L3070 with 10L context seam (L3060-L3331)
        r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:25Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/orchestrator.rs:L3060-L3331\"]}"}}]}"#, "\n"
    );
    let probs_ms = run_single("fix1_multislice", "ms.jsonl", multi_slice_clean);
    assert!(
        probs_ms.iter().all(|(c, _, _)| c != "duplicate_file_read" && c != "truncation_pagination_chain"),
        "Fix #1d: undelivered non-monotonic slice + tiny 6L seam + delayed cursor resume must emit 0 dup/pagination; got {probs_ms:?}"
    );

    // Negative gate: earlier DELIVERED slice in multi-slice call MUST stay tracked; re-reading >25L before cursor MUST detect!
    let multi_slice_neg = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:38:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/play.rs:L131-L242\",\"src/play.rs:L748-L1300\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:38:06Z","content":"// file: src/play.rs (rust)\n// slice: L131-L242\ncode\n// slice: L748-L1300\ncode\n// ... [capped at inline limit; next: src/play.rs:L859-L1089]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:38:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/play.rs:L140-L230\"]}"}}]}"#, "\n"
    );
    let probs_ms_neg = run_single("fix1_multislice_neg", "ms_neg.jsonl", multi_slice_neg);
    assert!(
        probs_ms_neg.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Negative gate: re-reading already-delivered slice 0 (L140-L230 inside L131-L242) MUST detect duplicate_file_read; got {probs_ms_neg:?}"
    );
}

#[test]
fn step33_fix2_cli_timeout_bg_heredoc_fp_and_standalone_negative_gate() {
    // 2A: >2KB heredoc `aice splice << 'EOF' <5KB> EOF && npx vitest` truncated in compact transcript.jsonl,
    // hydrated from transcript_full.jsonl -> MUST NOT fire cli_command_timeout_bg (248008cb / 856d05b5 shape)!
    let big_body = "const x = 1;\n".repeat(400); // > 5KB
    let full_cmd = format!(
        "aice splice << 'EOF'\n=== src/ui/HudView.ts ===\n<<<\nold\n===\n{big_body}\n>>>\nEOF\nnpx vitest run src/tests/Hud.test.ts"
    );
    let full_cmd_json = serde_json_escape(&full_cmd);
    let trunc_cmd_json = serde_json_escape(&full_cmd[..2_000]);

    let (dir, _, probs) = run_transcript_dir("fix2_heredoc", |_, tr| {
        let logs = tr.join("sess_248").join(".system_generated").join("logs");
        fs::create_dir_all(&logs).unwrap();
        let compact = format!(
            concat!(
                "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T14:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/snake_ts\"}}\n",
                "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T14:00:01Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{trunc_cmd_json}}}}}],\"truncated_fields\":[\"tool_calls\"]}}\n",
                "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"RUNNING\",\"created_at\":\"2026-12-23T14:00:02Z\",\"content\":\"Tool is running as a background task with task id: 248/task-2\\nTask Description: aice splice << 'EOF'\"}}\n"
            ),
            trunc_cmd_json = trunc_cmd_json,
        );
        let full = format!(
            concat!(
                "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T14:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/snake_ts\"}}\n",
                "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T14:00:01Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{full_cmd_json}}}}}]}}\n",
                "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"RUNNING\",\"created_at\":\"2026-12-23T14:00:02Z\",\"content\":\"Tool is running as a background task with task id: 248/task-2\\nTask Description: aice splice << 'EOF'\"}}\n"
            ),
            full_cmd_json = full_cmd_json,
        );
        fs::write(logs.join("transcript.jsonl"), compact).unwrap();
        fs::write(logs.join("transcript_full.jsonl"), full).unwrap();
    });
    let _ = fs::remove_dir_all(&dir);
    assert!(
        probs.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"),
        "Fix #2: >2KB heredoc `aice splice << 'EOF' ... EOF && npx vitest` must NOT trigger cli_command_timeout_bg; got {probs:?}"
    );

    // 2B: Even without compact truncation (single untruncated transcript with >2KB heredoc before && vitest) -> 0 FP!
    let untrunc = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T14:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/snake_ts\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T14:00:01Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{full_cmd_json}}}}}]}}\n",
            "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"DONE\",\"exit_code\":124,\"created_at\":\"2026-12-23T14:00:32Z\",\"content\":\"Command timed out after 30s\"}}\n"
        ),
        full_cmd_json = full_cmd_json,
    );
    let probs_untrunc = run_single("fix2_untrunc", "untrunc.jsonl", &untrunc);
    assert!(
        probs_untrunc.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"),
        "Fix #2: compound heredoc + vitest timing out must NOT trigger cli_command_timeout_bg; got {probs_untrunc:?}"
    );

    // Adversarial Negative Gate: standalone timed-out `aice read` MUST STILL DETECT!
    let neg_timeout = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/snake_ts"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/huge.ts:L1-L500\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"ERROR","exit_code":124,"created_at":"2026-12-23T14:00:31Z","content":"Command exited with code 124. Command timed out"}"#, "\n"
    );
    let probs_neg = run_single("fix2_neg", "neg_to.jsonl", neg_timeout);
    assert!(
        probs_neg.iter().any(|(c, _, _)| c == "cli_command_timeout_bg"),
        "Negative gate: standalone timed-out `aice read` MUST still trigger cli_command_timeout_bg; got {probs_neg:?}"
    );
}

#[test]
fn step33_fix3_post_splice_precision_gains_reconcile_and_491da42f_negative_gate() {
    let ts_base: u64 = 1_798_030_000_000;
    let (dir, _, probs) = run_transcript_dir("fix3_clean", |dir, tr| {
        let transcript = concat!(
            r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T12:46:40Z","content":"Active Workspaces:\n- /home/u/snake_ts"}"#, "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:46:41Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== scripts/repro.mjs ===\n<<<\na\n===\nb\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":2,"created_at":"2026-12-23T12:46:42Z","content":"Command exited with code 2.\nERR scripts/repro.mjs: ambiguous hunk"}"#, "\n",
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:46:45Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== scripts/repro.mjs ===\n<<<\na1\n===\nb1\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:46:46Z","content":"OK scripts/repro.mjs"}"#, "\n",
            r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:00Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== src/tests/Helmet.test.ts ===\n<<<\nx\n===\ny\nEOF\""}}]}"#, "\n",
            r#"{"step_index":6,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:47:01Z","content":"❌ Error splicing src/tests/Helmet.test.ts: malformed hunk"}"#, "\n",
            r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:05Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== src/tests/Helmet.test.ts ===\n<<<\nx\n===\ny\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":8,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:47:06Z","content":"OK src/tests/Helmet.test.ts"}"#, "\n",
            r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:20Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== scripts/audio_verify.mjs ===\n<<<\n1\n===\n2\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":10,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:47:21Z","content":"OK scripts/audio_verify.mjs"}"#, "\n",
            r#"{"step_index":11,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:25Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"node --check scripts/audio_verify.mjs && node scripts/audio_verify.mjs\""}}]}"#, "\n",
            r#"{"step_index":12,"type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-23T12:47:26Z","content":"SyntaxError"}"#, "\n",
            r#"{"step_index":13,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:30Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== scripts/audio_verify.mjs ===\n<<<\n2\n===\n3\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":14,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:47:31Z","content":"OK scripts/audio_verify.mjs"}"#, "\n",
            r#"{"step_index":15,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:50Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== src/tests/Balance.test.ts ===\n<<<\na\n===\nb\n>>>\nEOF\nnpx vitest run src/tests/Balance.test.ts\""}}]}"#, "\n",
            r#"{"step_index":16,"type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-23T12:47:54Z","content":"OK src/tests/Balance.test.ts\nFAIL ReferenceError"}"#, "\n",
            r#"{"step_index":17,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:47:59Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/tests/Balance.test.ts:L20-L45\""}}]}"#, "\n"
        );
        fs::write(tr.join("snake.jsonl"), transcript).unwrap();
        let gains = format!(
            concat!(
                "{{\"t\":{t1},\"r\":\"/home/u/snake_ts\",\"p\":\"snake_ts\",\"f\":\"scripts/audio_verify.mjs\",\"l\":\"JavaScript\",\"o\":\"splice\",\"s\":\"cli\",\"a\":\"cli\",\"w\":1,\"nc\":5000,\"ac\":120,\"n1\":1200,\"a1\":30,\"n2\":1200,\"a2\":30,\"h\":\"h1\"}}\n",
                "{{\"t\":{t2},\"r\":\"/home/u/snake_ts\",\"p\":\"snake_ts\",\"f\":\"scripts/audio_verify.mjs\",\"l\":\"JavaScript\",\"o\":\"splice\",\"s\":\"cli\",\"a\":\"cli\",\"w\":1,\"nc\":5000,\"ac\":120,\"n1\":1200,\"a1\":30,\"n2\":1200,\"a2\":30,\"h\":\"h2\"}}\n",
                "{{\"t\":{t3},\"r\":\"/home/u/snake_ts\",\"p\":\"snake_ts\",\"f\":\"src/tests/Balance.test.ts\",\"l\":\"TypeScript\",\"o\":\"splice\",\"s\":\"cli\",\"a\":\"cli\",\"w\":1,\"nc\":8000,\"ac\":120,\"n1\":2000,\"a1\":30,\"n2\":2000,\"a2\":30,\"h\":\"h3\"}}\n",
                "{{\"t\":{t4},\"r\":\"/home/u/snake_ts\",\"p\":\"snake_ts\",\"f\":\"src/tests/Balance.test.ts\",\"l\":\"TypeScript\",\"o\":\"read\",\"s\":\"cli\",\"a\":\"cli\",\"nc\":8000,\"ac\":500,\"n1\":2000,\"a1\":130,\"n2\":2000,\"a2\":130,\"rn\":120,\"fl\":[\"sel:lines\"],\"h\":\"h4\"}}\n"
            ),
            t1 = ts_base + 40_000,
            t2 = ts_base + 50_000,
            t3 = ts_base + 70_000,
            t4 = ts_base + 79_000,
        );
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
    });
    let _ = fs::remove_dir_all(&dir);
    assert!(
        probs.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"),
        "Fix #3: failed splice retries, intervening `node` test, and targeted sel:lines post-vitest read must emit 0 post_splice_reread_or_resplice; got {probs:?}"
    );

    // 3B: Expanded is_test_command coverage
    for verify_cmd in [
        "npx tsc --noEmit",
        "cargo check -p app",
        "cargo clippy --all-targets",
        "cargo build --release",
        "npx jest src/a.test.ts",
        "bun test",
        "pnpm test",
        "yarn test",
        "./gradlew testDebugUnitTest",
        "npx playwright test",
        "mypy src/",
        "ruff check src/",
        "npx eslint src/",
    ] {
        let tr = format!(
            concat!(
                "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T13:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/app\"}}\n",
                "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T13:00:01Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"aice splice << 'EOF'\\n=== src/mod.ts ===\\n<<<\\na\\n===\\nb\\n>>>\\nEOF\\\"\"}}}}]}}\n",
                "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"DONE\",\"exit_code\":0,\"created_at\":\"2026-12-23T13:00:02Z\",\"content\":\"OK src/mod.ts\"}}\n",
                "{{\"step_index\":3,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T13:00:04Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":{cmd}}}}}]}}\n",
                "{{\"step_index\":4,\"type\":\"GENERIC\",\"status\":\"DONE\",\"exit_code\":1,\"created_at\":\"2026-12-23T13:00:05Z\",\"content\":\"failed\"}}\n",
                "{{\"step_index\":5,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T13:00:08Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"aice splice << 'EOF'\\n=== src/mod.ts ===\\n<<<\\nb\\n===\\nc\\n>>>\\nEOF\\\"\"}}}}]}}\n"
            ),
            cmd = serde_json_escape(&format!("\"{verify_cmd}\""))
        );
        let p = run_single("fix3_cmd", "cmd.jsonl", &tr);
        assert!(
            p.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"),
            "Fix #3: verify command `{verify_cmd}` must clear pending_splice; got {p:?}"
        );
    }

    // 3C: Adversarial Negative Gate (491da42f shape): genuine back-to-back unverified re-splice MUST STILL DETECT!
    let (dir_neg, _, probs_neg) = run_transcript_dir("fix3_neg_491", |dir, tr| {
        let transcript = concat!(
            r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:58:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:58:09Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== crates/apb-google-api/tests/step18.rs ===\n<<<\na\n===\nb\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T14:58:34Z","content":"OK crates/apb-google-api/tests/step18.rs (-61t)"}"#, "\n",
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:58:34Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== crates/apb-google-api/tests/step18.rs ===\n<<<\nb\n===\nc\n>>>\nEOF\""}}]}"#, "\n",
            r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T14:58:40Z","content":"OK crates/apb-google-api/tests/step18.rs (-51t)"}"#, "\n"
        );
        fs::write(tr.join("491_neg.jsonl"), transcript).unwrap();
        let gains = format!(
            concat!(
                "{{\"t\":{t1},\"r\":\"/home/u/apb\",\"p\":\"apb\",\"f\":\"crates/apb-google-api/tests/step18.rs\",\"l\":\"Rust\",\"o\":\"splice\",\"s\":\"cli\",\"a\":\"cli\",\"w\":1,\"nc\":5000,\"ac\":120,\"n1\":1200,\"a1\":30,\"n2\":1200,\"a2\":30,\"h\":\"h1\"}}\n",
                "{{\"t\":{t2},\"r\":\"/home/u/apb\",\"p\":\"apb\",\"f\":\"crates/apb-google-api/tests/step18.rs\",\"l\":\"Rust\",\"o\":\"splice\",\"s\":\"cli\",\"a\":\"cli\",\"w\":1,\"nc\":5000,\"ac\":120,\"n1\":1200,\"a1\":30,\"n2\":1200,\"a2\":30,\"h\":\"h2\"}}\n"
            ),
            t1 = 1_798_037_914_000u64,
            t2 = 1_798_037_920_000u64,
        );
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
    });
    let _ = fs::remove_dir_all(&dir_neg);
    assert!(
        probs_neg
            .iter()
            .any(|(c, fp, _)| c == "post_splice_reread_or_resplice" && fp == "pat:post_splice_re-splice"),
        "Negative gate (491da42f): genuine back-to-back unverified re-splice MUST STILL DETECT; got {probs_neg:?}"
    );
}

#[test]
fn step33_fix4_uncached_input_spike_checkpoint_multimodal_and_mcp_negative_gate() {
    // 4A: Antigravity CHECKPOINT / CONTEXT_COMPACTION record resets cache expectation (577f6b0f T115 shape) -> 0 FP!
    let cp_tr = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/snake"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:10Z","input_tokens":5000,"cache_read_tokens":500000,"output_tokens":500,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/audio.ts:L1-L50\""}}]}"#, "\n",
        r##"{"step_index":2,"type":"CHECKPOINT","source":"SYSTEM","status":"DONE","created_at":"2026-12-23T14:00:20Z","content":"# Resuming from a compaction\nSummary..."}"##, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:25Z","input_tokens":24000,"cache_read_tokens":0,"output_tokens":300,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/synth.ts:L1-L50\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"CONTEXT_COMPACTION","source":"SYSTEM","status":"DONE","created_at":"2026-12-23T14:00:30Z","content":"compacted"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:35Z","input_tokens":18000,"cache_read_tokens":0,"output_tokens":300,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/main.ts:L1-L50\""}}]}"#, "\n"
    );
    let probs_cp = run_single("fix4_cp", "cp.jsonl", cp_tr);
    assert!(
        probs_cp.iter().all(|(c, _, _)| c != "uncached_input_spike"),
        "Fix #4a: CHECKPOINT and CONTEXT_COMPACTION must reset cache expectation; got {probs_cp:?}"
    );

    // 4B: Prior turn loaded multimodal media (.mp4 / .png via read_file) -> 0 FP (901d6202 T217 shape)!
    let mm_tr = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:10:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:10:59Z","input_tokens":10182,"cache_read_tokens":110423,"output_tokens":1430,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"SPEC.md:L1-L65\"]}"}},{"name":"read_file","args":{"Path":"/home/u/headitup/raw_clips/clip_01.mp4"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:11:18Z","content":"// file: SPEC.md [L1-L65]\ntext"}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:11:19Z","content":"Showing binary file of type video/mp4","media":[{"mime_type":"video/mp4","uri":"/tmp/m.mp4"}]}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:11:23Z","input_tokens":94369,"cache_read_tokens":31209,"output_tokens":848,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"README.md:L1-L40\"]}"}}]}"#, "\n"
    );
    let probs_mm = run_single("fix4_mm", "mm.jsonl", mm_tr);
    assert!(
        probs_mm.iter().all(|(c, _, _)| c != "uncached_input_spike"),
        "Fix #4b: multimodal read_file (.mp4/.png) cache re-bucketing must be excluded; got {probs_mm:?}"
    );

    // 4C: Adversarial Negative Gate: pure AICE MCP prefix-rewrite cache drop MUST STILL DETECT!
    let neg_mcp = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:10:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:10:10Z","input_tokens":5000,"cache_read_tokens":100000,"output_tokens":300,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/lib.rs:L1-L60\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:10:11Z","content":"// file: src/lib.rs [L1-L60]\nfn a() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:10:20Z","input_tokens":75000,"cache_read_tokens":30000,"output_tokens":300,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/main.rs:L1-L60\"]}"}}]}"#, "\n"
    );
    let probs_neg = run_single("fix4_neg", "neg_mcp.jsonl", neg_mcp);
    assert!(
        probs_neg.iter().any(|(c, _, _)| c == "uncached_input_spike"),
        "Negative gate: pure-AICE-MCP prefix-rewrite drop MUST STILL DETECT uncached_input_spike; got {probs_neg:?}"
    );
}

#[test]
fn step33_fix5_cursor_aware_pagination_and_fix6_full_read_only_post_read_outline() {
    // Fix #5: mcp.rs:L620-L728 capped at next: L709-L728 -> follow-up reads unrelated L250-L320 -> 0 pagination chain!
    let unrelated = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:40:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/mcp.rs:L620-L728\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:40:02Z","content":"// file: crates/apb-cli/src/mcp.rs [L620-L728]\ncode\n// ... [capped at inline limit; next: crates/apb-cli/src/mcp.rs:L709-L728]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/mcp.rs:L250-L320\"]}"}}]}"#, "\n"
    );
    let probs_unrel = run_single("fix5_unrel", "unrel.jsonl", unrelated);
    assert!(
        probs_unrel.iter().all(|(c, _, _)| c != "truncation_pagination_chain"),
        "Fix #5: unrelated L250-L320 after next: L709-L728 must NOT trigger truncation_pagination_chain; got {probs_unrel:?}"
    );

    // Fix #5 Negative Gate: continuing at L709-L728 MUST STILL DETECT truncation_pagination_chain!
    let cont = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:40:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/mcp.rs:L620-L728\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:40:02Z","content":"// file: crates/apb-cli/src/mcp.rs [L620-L728]\ncode\n// ... [capped at inline limit; next: crates/apb-cli/src/mcp.rs:L709-L728]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/mcp.rs:L709-L728\"]}"}}]}"#, "\n"
    );
    let probs_cont = run_single("fix5_cont", "cont.jsonl", cont);
    assert!(
        probs_cont.iter().any(|(c, _, _)| c == "truncation_pagination_chain"),
        "Negative gate (Fix #5): continuing at next_start L709-L728 MUST detect truncation_pagination_chain; got {probs_cont:?}"
    );

    // Fix #6: Narrow slice `detector.rs:L215-L270` -> `detector.rs:outline` (01e663ea shape) -> 0 post_read_outline!
    let slice_then_outline = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:40:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-core/src/detector.rs:L215-L270\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:40:02Z","content":"// file: crates/apb-core/src/detector.rs [L215-L270]\nfn detect() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-core/src/detector.rs:outline\"]}"}}]}"#, "\n"
    );
    let probs_so = run_single("fix6_slice", "so.jsonl", slice_then_outline);
    assert!(
        probs_so.iter().all(|(c, _, _)| c != "post_read_outline"),
        "Fix #6: narrow slice followed by :outline must NOT trigger post_read_outline; got {probs_so:?}"
    );

    // Fix #6 Negative Gate: unranged full-file read followed by :outline MUST STILL FIRE!
    let full_then_outline = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:40:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-core/src/detector.rs\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:40:02Z","content":"// file: crates/apb-core/src/detector.rs [L1-L90]\nfn detect() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-core/src/detector.rs:outline\"]}"}}]}"#, "\n"
    );
    let probs_fo = run_single("fix6_full", "fo.jsonl", full_then_outline);
    assert!(
        probs_fo.iter().any(|(c, _, _)| c == "post_read_outline"),
        "Negative gate (Fix #6): full-file read followed by :outline MUST STILL FIRE post_read_outline; got {probs_fo:?}"
    );
}

#[test]
fn step33_fix7_framing_bloat_scaling_and_fix8_chained_selector_strip() {
    // Fix #7: 3 files (+83t <= 100) and 4 files (+87t <= 125) MUST NOT fire (cd7a1d54 gains L37434/L37436);
    // Negative gates: 1 file (+55t > 50) and 3 files (+110t > 100) MUST STILL FIRE!
    let (dir, snap, probs) = run_transcript_dir("fix7_bloat", |dir, _| {
        let gains = concat!(
            r#"{"t":1798037549000,"r":"/home/u/apb","p":"apb","f":"<multi-context>","mf":["a.rs","b.rs","c.rs"],"l":"Rust","o":"context","a":"antigravity","nc":125498,"ac":3954,"n1":28037,"a1":897,"n2":28213,"a2":899,"rn":814,"rs":-83,"v":"0.9.65","fl":["sel:lines"]}"#, "\n",
            r#"{"t":1798037549024,"r":"/home/u/apb","p":"apb","f":"<multi-context>","mf":["a.rs","b.rs","c.rs","d.rs"],"l":"Rust","o":"context","a":"antigravity","nc":368930,"ac":3162,"n1":80387,"a1":759,"n2":80866,"a2":757,"rn":672,"rs":-87,"v":"0.9.65","fl":["sel:lines"]}"#, "\n",
            r#"{"t":1798037549100,"r":"/home/u/apb","p":"apb","f":"src/single.rs","mf":["src/single.rs"],"l":"Rust","o":"read","a":"antigravity","nc":10000,"ac":1200,"n1":2500,"a1":355,"n2":2500,"a2":355,"rn":300,"rs":-55,"v":"0.9.65","fl":["sel:lines"]}"#, "\n",
            r#"{"t":1798037549200,"r":"/home/u/apb","p":"apb","f":"<multi-context>","mf":["x.rs","y.rs","z.rs"],"l":"Rust","o":"context","a":"antigravity","nc":40000,"ac":3200,"n1":10000,"a1":910,"n2":10000,"a2":910,"rn":800,"rs":-110,"v":"0.9.65","fl":["sel:lines"]}"#, "\n"
        );
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
    });
    let bloat = probs.iter().find(|(c, _, _)| c == "sliced_read_framing_bloat");
    assert_eq!(
        bloat.map(|x| x.2),
        Some(2),
        "Fix #7: only 1-file +55t and 3-file +110t must fire (expected 2 occurrences); got {probs:?}"
    );
    let _ = fs::remove_dir_all(&dir);
    let _ = snap;

    // Fix #8: Chained selector suffixes (`:L1343-L4279:outline` and `:outline:L1343-L4279`) normalize to base path!
    let chained = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:40:00Z","content":"Active Workspaces:\n- /home/u/apb"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/orchestrator.rs\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:40:02Z","content":"// file: crates/apb-cli/src/orchestrator.rs [L1-L50]\nfn main() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/orchestrator.rs:L1343-L4279:outline\"]}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:40:08Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"crates/apb-cli/src/orchestrator.rs:outline:L1343-L4279\"]}"}}]}"#, "\n"
    );
    let (dir_ch, snap_ch, probs_ch) = run_transcript_dir("fix8_chain", |_, tr| {
        fs::write(tr.join("ch.jsonl"), chained).unwrap();
    });
    let pro = probs_ch
        .iter()
        .find(|(c, _, _)| c == "post_read_outline")
        .expect("Fix #8: chained :L...:outline & :outline:L... after full read must match normalized orchestrator.rs");
    assert_eq!(pro.2, 2, "both chained outline orders must normalize to orchestrator.rs; got {probs_ch:?}");
    let list_ch = query_problems(&snap_ch, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let pro_id = &list_ch.problems.iter().find(|p| p.category == "post_read_outline").unwrap().id;
    let det = get_problem_detail_paged(&snap_ch, pro_id, None, 0, 10).unwrap();
    for occ in &det.recent_occurrences {
        assert_eq!(
            occ.file_path, "crates/apb-cli/src/orchestrator.rs",
            "Fix #8: chained selector suffix must be fully stripped from file_path; got {}",
            occ.file_path
        );
    }
    let _ = fs::remove_dir_all(&dir_ch);
}

#[test]
fn step33_fix9_multihop_worktree_cycle_guard_and_codex_v2_parity() {
    // 9A: Multi-hop nested swarm worktrees (helper-of-helper: child -> mid -> parent -> /home/forart/dev/aice)
    // plus adversarial cycle guard (cycle_a -> cycle_b -> cycle_a)!
    let dir = tmp_dir("fix9_wt");
    let brain = dir.join("brain");
    let u_child = "95273f3a-db94-48e7-9abe-fcc7607d1ecc";
    let u_mid = "d33993ed-1111-4444-8888-111111111111";
    let u_parent = "1416094b-2222-4444-8888-222222222222";
    let u_cyc_a = "aaaaaaaa-1111-4444-8888-aaaaaaaaaaaa";
    let u_cyc_b = "bbbbbbbb-2222-4444-8888-bbbbbbbbbbbb";

    for u in [u_child, u_cyc_a] {
        let p = brain.join(u).join(".system_generated").join("logs");
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("transcript.jsonl"),
            r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/lib.rs\""}}]}"#,
        )
        .unwrap();
    }

    let mut db: BTreeMap<String, Vec<String>> = BTreeMap::new();
    db.insert(
        u_child.into(),
        vec![format!("/home/forart/.gemini/antigravity-cli/worktrees/{u_mid}/swarm-helper-1")],
    );
    db.insert(
        u_mid.into(),
        vec![format!("/home/forart/.gemini/antigravity-cli/worktrees/{u_parent}/swarm-worker-1")],
    );
    db.insert(u_parent.into(), vec!["/home/forart/dev/aice".into()]);
    db.insert(
        u_cyc_a.into(),
        vec![format!("/home/forart/.gemini/antigravity-cli/worktrees/{u_cyc_b}/swarm-loop-1")],
    );
    db.insert(
        u_cyc_b.into(),
        vec![format!("/home/forart/.gemini/antigravity-cli/worktrees/{u_cyc_a}/swarm-loop-2")],
    );

    let sources = vec![(TranscriptSource::AntigravityCli, brain.clone())];
    let (selected, ephem_skipped) = select_live_transcripts_from_sources(&sources, &db, 64);
    assert_eq!(
        selected.len(),
        1,
        "Fix #9a: 2-hop nested swarm worktree {u_child} must be selected while cycle {u_cyc_a} is safely skipped; got {selected:?}"
    );
    assert!(selected[0].to_string_lossy().contains(u_child));
    assert_eq!(ephem_skipped, 1, "cycle worktree must be safely dropped");
    let _ = fs::remove_dir_all(&dir);

    // 9B: Codex v2 extractor parity (`custom_tool_call` + non-zero exit code / `<tool_use_error>`)
    let codex_tr = concat!(
        r#"{"type":"session_meta","timestamp":"2026-12-23T14:00:00Z","payload":{"id":"codex-s1","cwd":"/home/u/codex_app"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:01Z","payload":{"type":"custom_tool_call","call_id":"c1","name":"exec","input":"{\"cmd\":\"aice read src/app.rs --bogus\"}"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:02Z","payload":{"type":"custom_tool_call_output","call_id":"c1","output":"Exit code: 2\nerror: unexpected argument '--bogus' found"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:05Z","payload":{"type":"custom_tool_call","call_id":"c2","name":"exec","input":"{\"cmd\":\"aice read src/huge.rs\"}"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:36Z","payload":{"type":"custom_tool_call_output","call_id":"c2","output":"Process exited with code 124\nCommand timed out"}}"#, "\n"
    );
    let probs_codex = run_single("fix9_codex", "codex.jsonl", codex_tr);
    assert!(
        probs_codex.iter().any(|(c, _, _)| c == "hallucinated_cli_flag"),
        "Fix #9b: Codex custom_tool_call + non-zero exit must detect hallucinated_cli_flag; got {probs_codex:?}"
    );
    assert!(
        probs_codex.iter().any(|(c, _, _)| c == "cli_command_timeout_bg"),
        "Fix #9b: Codex custom_tool_call + Exit code 124 timeout must detect cli_command_timeout_bg; got {probs_codex:?}"
    );
}

#[test]
fn step33_fix10_cli_spill_8800_skip_aice_bin_token_and_schema_v4() {
    // 10A: CLI_SPILL_BYTE_LIMIT = 8_800 (`ac = 8_801` fires with "8.8KB" & "8,800 B"; `ac = 8_800` does NOT fire)
    let (dir_sp, snap_sp, probs_sp) = run_transcript_dir("fix10_spill", |dir, _| {
        let gains = concat!(
            r#"{"t":1798037549000,"r":"/home/u/app","p":"app","f":"src/at_limit.rs","l":"Rust","o":"read","s":"cli","a":"cli","nc":20000,"ac":8800,"n1":5000,"a1":2200,"n2":5000,"a2":2200,"h":"h0"}"#, "\n",
            r#"{"t":1798037549100,"r":"/home/u/app","p":"app","f":"src/over_limit.rs","l":"Rust","o":"read","s":"cli","a":"cli","nc":20000,"ac":8801,"n1":5000,"a1":2201,"n2":5000,"a2":2201,"h":"h1"}"#, "\n"
        );
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
    });
    let spill = probs_sp
        .iter()
        .find(|(c, _, _)| c == "cli_output_spill")
        .expect("Fix #10a: ac=8801 CLI read must fire cli_output_spill");
    assert_eq!(spill.2, 1, "only ac=8801 (not ac=8800) must fire; got {probs_sp:?}");
    let list_sp = query_problems(&snap_sp, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let sp_summary = list_sp.problems.iter().find(|p| p.category == "cli_output_spill").unwrap();
    assert!(
        sp_summary.title.contains("8.8KB"),
        "Fix #10a: cli_output_spill title must say 8.8KB; got {}",
        sp_summary.title
    );
    let sp_det = get_problem_detail_paged(&snap_sp, &sp_summary.id, None, 0, 10).unwrap();
    assert!(
        sp_det.recent_occurrences[0].message.contains("8,800 B"),
        "Fix #10a: cli_output_spill message must say 8,800 B; got {}",
        sp_det.recent_occurrences[0].message
    );
    let _ = fs::remove_dir_all(&dir_sp);

    // 10B: Absolute `/home/forart/.local/bin/aice` binary token MUST NOT be recorded as target path!
    let abs_bin_tr = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/app"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"/home/forart/.local/bin/aice read /home/u/app/src/a.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T14:00:02Z","content":"// file: src/a.rs [L1-L20]\nfn a() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"/home/forart/.local/bin/aice read /home/u/app/src/b.rs\""}}]}"#, "\n"
    );
    let probs_bin = run_single("fix10_bin", "abs_bin.jsonl", abs_bin_tr);
    assert!(
        probs_bin.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Fix #10b: absolute `/home/forart/.local/bin/aice` bin token must not trigger duplicate_file_read across distinct files; got {probs_bin:?}"
    );

    // 10C: TRANSCRIPT_INDEX_SCHEMA_VER v3 -> v4 invalidates stale v3 entries & persists v4
    let dir = tmp_dir("fix10_v4");
    let idx_dir = tmp_dir("fix10_v4_idx");
    let tr_src = dir.join("tr_src");
    fs::create_dir_all(&tr_src).unwrap();
    let sess_path = tr_src.join("clean_v4.jsonl");
    fs::write(
        &sess_path,
        "{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T14:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/repo\"}\n{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T14:00:01Z\",\"tool_calls\":[{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{\\\"path\\\":\\\"/home/u/repo/src/ok.rs\\\"}\"}}]}\n",
    )
    .unwrap();
    let meta = fs::metadata(&sess_path).unwrap();
    let mtime_ns = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let byte_len = meta.len();
    let idx_path = idx_dir.join("transcript_index.v1.jsonl");
    let stale_v3 = format!(
        "{{\"v\":3,\"p\":\"{}\",\"mt\":\"{mtime_ns}\",\"sz\":{byte_len},\"ts\":1798030000000,\"pr\":\"/home/u/repo\",\"ev\":[{{\"fp\":\"pat:duplicate_file_read\",\"ti\":\"Duplicate\",\"c\":\"duplicate_file_read\",\"k\":\"silent_pattern\",\"ts\":1798030000000,\"pr\":\"/home/u/repo\",\"pn\":\"repo\",\"f\":\"src/ok.rs\",\"o\":\"aice_read\",\"s\":\"transcript\",\"a\":\"antigravity\",\"v\":null,\"wt\":0,\"et\":1,\"m\":\"stale v3\",\"tr\":[]}}],\"an\":null,\"ants\":0}}\n",
        sess_path.display()
    );
    fs::write(&idx_path, stale_v3).unwrap();

    let sources = vec![(TranscriptSource::AntigravityCli, tr_src.clone())];
    let mut cache_v4 = CentralTelemetryCache::default();
    let (idx_n, tot_n, pend_n) =
        backfill_transcripts_from_sources(&mut cache_v4, &idx_path, &sources, 10).expect("backfill v4");
    assert_eq!((idx_n, tot_n, pend_n), (1, 1, 0));
    let rebuilt = fs::read_to_string(&idx_path).unwrap();
    assert!(rebuilt.contains("\"v\":5"), "rebuilt index must emit v:5 schema; got {rebuilt}");
    assert!(!rebuilt.contains("\"v\":3"), "stale v:3 line must be gone; got {rebuilt}");
    assert!(!rebuilt.contains("stale v3"), "stale v:3 FP event must not survive re-index; got {rebuilt}");

    let mut warm = CentralTelemetryCache::default();
    let (w_idx, w_tot, w_pend) =
        backfill_transcripts_from_sources(&mut warm, &idx_path, &sources, 0).expect("warm v4");
    assert_eq!((w_idx, w_tot, w_pend), (1, 1, 0));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&idx_dir);
}

#[test]
fn step33_real_host_forensic_transcripts_readonly_verification() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let brain = home.join(".gemini/antigravity-cli/brain");
    type ProbTriples = Vec<(String, String, usize)>;
    type OccRows = Vec<(String, u64, String, String)>;
    let replay_host_full = |uuid: &str| -> Option<(ProbTriples, OccRows)> {
        let logs = brain.join(uuid).join(".system_generated/logs");
        let compact = logs.join("transcript.jsonl");
        if !compact.is_file() {
            return None;
        }
        let dir = tmp_dir(&format!("host_{}", &uuid[..8]));
        let tr = dir.join("tr").join(uuid).join(".system_generated/logs");
        fs::create_dir_all(&tr).unwrap();
        fs::write(dir.join("gains.jsonl"), "").unwrap();
        fs::write(dir.join("errors.jsonl"), "").unwrap();
        fs::write(dir.join("routing.jsonl"), "").unwrap();
        fs::copy(&compact, tr.join("transcript.jsonl")).unwrap();
        let full = logs.join("transcript_full.jsonl");
        if full.is_file() {
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&full, tr.join("transcript_full.jsonl"));
            #[cfg(not(unix))]
            let _ = fs::copy(&full, tr.join("transcript_full.jsonl"));
        }
        let mut cache = CentralTelemetryCache::default();
        let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&dir.join("tr")));
        let resp = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
        let mut occs = Vec::new();
        for pr in &resp.problems {
            if let Some(det) = get_problem_detail_paged(&snap, &pr.id, None, 0, 50) {
                for o in det.recent_occurrences {
                    occs.push((pr.category.clone(), o.timestamp_ms, o.file_path, o.message));
                }
            }
        }
        let probs = collect_problem_triples(&snap);
        let _ = fs::remove_dir_all(&dir);
        Some((probs, occs))
    };
    let replay_host = |uuid: &str| -> Option<Vec<(String, String, usize)>> {
        replay_host_full(uuid).map(|(p, _)| p)
    };

    if let Some((p, occs)) = replay_host_full("901d6202-778b-44f9-bed6-dfd35e4640a1") {
        assert!(p.iter().all(|(c, _, _)| c != "uncached_input_spike"), "901d6202 must emit 0 uncached_input_spike; got {p:?}");
        assert!(occs.iter().all(|(c, _, f, _)| !(c == "duplicate_file_read" && f.contains("storyboard.json"))), "901d6202 must emit 0 storyboard.json duplicate_file_read; got {occs:?}");
    }
    if let Some((_, occs)) = replay_host_full("8ed437cd-e9df-49cb-b893-2be5e4f26c7c") {
        // 35 false positives eliminated; ONLY genuine Turn 18 play.rs:L1350-L1419 (64-line 91% re-read) remains!
        let dups: Vec<_> = occs.iter().filter(|(c, _, _, _)| c == "duplicate_file_read").collect();
        assert!(dups.len() <= 1, "8ed437cd must eliminate all 35 parallel/cap FPs (leaving at most 1 genuine play.rs re-read); got {dups:?}");
        assert!(dups.iter().all(|(_, _, f, _)| f.ends_with("play.rs")), "8ed437cd must have 0 duplicate_file_read on play_forms/manifest/detector/audit; got {dups:?}");
    }
    if let Some(p) = replay_host("577f6b0f-a4d8-4d90-a006-fe9778ac0acf") {
        assert!(p.iter().all(|(c, _, _)| c != "uncached_input_spike"), "577f6b0f must emit 0 uncached_input_spike; got {p:?}");
    }
    if let Some(p) = replay_host("248008cb-b4a3-4035-b60d-8b2b73dcd8c1") {
        assert!(p.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"), "248008cb must emit 0 cli_command_timeout_bg; got {p:?}");
        assert!(p.iter().all(|(c, _, _)| c != "uncached_input_spike"), "248008cb must emit 0 uncached_input_spike; got {p:?}");
    }
    if let Some(p) = replay_host("856d05b5-b812-41dd-9e9a-f82d425067dd") {
        assert!(p.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"), "856d05b5 must emit 0 cli_command_timeout_bg; got {p:?}");
        assert!(p.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"), "856d05b5 must emit 0 post_splice_reread_or_resplice; got {p:?}");
    }
    if let Some(p) = replay_host("d89ad949-d0a3-42d2-9aed-6398f9328dc3") {
        assert!(p.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"), "d89ad949 must emit 0 post_splice_reread_or_resplice; got {p:?}");
    }
    if let Some(p) = replay_host("01e663ea-64bc-466e-91df-f8078be9e633") {
        assert!(p.iter().all(|(c, _, _)| c != "post_read_outline"), "01e663ea must emit 0 post_read_outline; got {p:?}");
    }
    if let Some(p) = replay_host("fbd85744-ea91-4ff2-aa8e-6bf1c2baf30e") {
        assert!(p.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"), "fbd85744 must emit 0 post_splice_reread_or_resplice; got {p:?}");
    }
    if let Some((p, occs)) = replay_host_full("137fce8f-1447-466f-a404-72512cfd39ec") {
        assert!(p.iter().all(|(c, _, _)| c != "duplicate_file_read"), "137fce8f must emit 0 duplicate_file_read; got {p:?}");
        assert!(
            occs.iter().all(|(c, _, f, m)| !(c == "truncation_pagination_chain" && f.ends_with("mcp.rs") && m.contains("Turn 33"))),
            "137fce8f Turn 33 unrelated mcp.rs:L250-L320 must emit 0 truncation_pagination_chain; got {occs:?}"
        );
    }
    // Negative gate: real host 491da42f genuine back-to-back unverified re-splice MUST STILL DETECT!
    if let Some(p) = replay_host("491da42f-7b72-45df-bf6a-d451cf92cece") {
        assert!(
            p.iter().any(|(c, _, _)| c == "post_splice_reread_or_resplice"),
            "Negative gate: real host 491da42f genuine back-to-back re-splice MUST STILL DETECT; got {p:?}"
        );
    }
}

#[test]
fn step33_rework1_clamp_seen_reads_preserves_prior_delivered_slice() {
    // 1. False-negative loophole in clamp_seen_reads_for_cursors:
    // Slice 0 (L500-L700) delivered in full, Slice 1 (L1-L200) capped at L100 -> Turn 2 re-reading L520-L680 MUST fire!
    let tr_bug1_dup = concat!(
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/a.rs:L500-L700","src/a.rs:L1-L200"]}}]}"#, "\n",
        r#"{"step_index":1,"type":"GENERIC","created_at":"2026-12-23T14:00:01Z","content":"// file: src/a.rs [L500-L700]\nfn top() {}\n// file: src/a.rs [L1-L99]\nfn low() {}\n// ... [capped at inline limit; next: src/a.rs:L100-L200]"}"#, "\n",
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/a.rs:L520-L680"]}}]}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/a.rs [L520-L680]\nfn top() {}"}"#, "\n"
    );
    let probs_b1_dup = run_single("rework_b1_dup", "b1_dup.jsonl", tr_bug1_dup);
    assert!(
        probs_b1_dup.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Rework #1: Turn 2 re-read of already-delivered Slice 0 (L500-L700) when Slice 1 (L1-L200) capped at L100 MUST fire duplicate_file_read; got {probs_b1_dup:?}"
    );
    // And non-monotonic Slice 0 cap (Slice 0 caps at L600 -> Slice 1 L1-L200 never delivered) still MUST NOT fire!
    let tr_bug1_ok = concat!(
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/a.rs:L500-L700","src/a.rs:L1-L200"]}}]}"#, "\n",
        r#"{"step_index":1,"type":"GENERIC","created_at":"2026-12-23T14:00:01Z","content":"// file: src/a.rs [L500-L599]\nfn top() {}\n// ... [capped at inline limit; next: src/a.rs:L600-L700]"}"#, "\n",
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/a.rs:L1-L200"]}}]}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/a.rs [L1-L200]\nfn low() {}"}"#, "\n"
    );
    let probs_b1_ok = run_single("rework_b1_ok", "b1_ok.jsonl", tr_bug1_ok);
    assert!(
        probs_b1_ok.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Rework #1: undelivered Slice 1 after Slice 0 cap must still NOT fire duplicate_file_read; got {probs_b1_ok:?}"
    );

}

#[test]
fn step33_rework2_codex_v2_unquoted_cmd_and_json_exit_code() {
    // 2. Codex v2 unquoted {cmd:"..."}, backtick {cmd:`...`}, \n unescaping, negative guards, and JSON "exit_code":N
    let codex_v2 = concat!(
        r#"{"type":"session_meta","timestamp":"2026-12-23T14:00:00Z","payload":{"id":"codex-v2-rework","cwd":"/home/u/codex_app"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:01Z","payload":{"type":"custom_tool_call","call_id":"c1","name":"exec","input":"const r = await tools.exec_command({cmd:\"aice read src/app.rs\\naice read src/other.rs\",\"workdir\":\"/home/u/codex_app\"});"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:02Z","payload":{"type":"custom_tool_call_output","call_id":"c1","output":[{"type":"input_text","text":"Script completed\nWall time 0.1 seconds\nOutput:\n"},{"type":"input_text","text":"{\"chunk_id\":\"c0\",\"exit_code\":0,\"output\":\"grep hit: \\\"exit_code\\\":1\"}"}]}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:04Z","payload":{"type":"custom_tool_call","call_id":"c2","name":"exec","input":"const r = await tools.exec_command({cmd:`aice read src/app.rs --bogus`,workdir:\"/home/u/codex_app\"});"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:05Z","payload":{"type":"custom_tool_call_output","call_id":"c2","output":[{"type":"input_text","text":"Script completed\nWall time 0.1 seconds\nOutput:\n"},{"type":"input_text","text":"{\"chunk_id\":\"4e4eee\",\"exit_code\":2,\"output\":\"error: unexpected argument '--bogus' found\"}"}]}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:07Z","payload":{"type":"custom_tool_call","call_id":"c3","name":"exec","input":"const r = await tools.exec_command({cmd:\"aice splice << 'EOF'\\n=== src/app.rs ===\\n<<<\\na\\n===\\nb\\n>>>\\nEOF\",\"workdir\":\"/home/u/codex_app\"});"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:08Z","payload":{"type":"custom_tool_call_output","call_id":"c3","output":[{"type":"input_text","text":"Script completed\nWall time 0.1 seconds\nOutput:\n"},{"type":"input_text","text":"{\"chunk_id\":\"sp1\",\"exit_code\":1,\"output\":\"hunk mismatch\"}"}]}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:10Z","payload":{"type":"custom_tool_call","call_id":"c4","name":"exec","input":"const r = await tools.exec_command({cmd:\"aice splice << 'EOF'\\n=== src/app.rs ===\\n<<<\\na2\\n===\\nb2\\n>>>\\nEOF\",\"workdir\":\"/home/u/codex_app\"});"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:11Z","payload":{"type":"custom_tool_call_output","call_id":"c4","output":[{"type":"input_text","text":"Script completed\nWall time 0.1 seconds\nOutput:\n"},{"type":"input_text","text":"{\"chunk_id\":\"sp2\",\"exit_code\":0,\"output\":\"ok\"}"}]}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:12Z","payload":{"type":"custom_tool_call","call_id":"c5","name":"exec","input":"tools.exec_command({ workdir: \"/home/u/codex_app\", cmd: 'aice read src/single.rs' })"}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:12Z","payload":{"type":"custom_tool_call_output","call_id":"c5","output":"{\"chunk_id\":\"trunc\",\"exit_code\": 2, \"output\":\"truncated..."}}"#, "\n",
        r#"{"type":"response_item","timestamp":"2026-12-23T14:00:13Z","payload":{"type":"custom_tool_call","call_id":"c6","name":"exec","input":"const x = {my_cmd:\"aice read src/fake.rs\", cmd: cmd, workdir:\"/home/u/codex_app\"};"}}"#, "\n"
    );
    let dir_c = tmp_dir("rework_b2_codex");
    let cfile = dir_c.join("codex_v2.jsonl");
    fs::write(&cfile, codex_v2).unwrap();
    let sessions = aice_telemetry::analyze_transcript::parse_transcript_sessions(
        std::slice::from_ref(&cfile),
        Path::new("/home/u/codex_app"),
    );
    assert_eq!(sessions.len(), 1, "Rework #2: codex_v2 session must parse");
    // 2 aice reads in c1 (\n unescaped!) + 1 in c2 (backtick) + 1 in c5 (single-quoted) + 2 splices in c3/c4; c6 must NOT match my_cmd!
    let aice_read_cnt = sessions[0].aice_subcommands.get("aice read").copied().unwrap_or(0);
    let aice_splice_cnt = sessions[0].aice_subcommands.get("aice splice").copied().unwrap_or(0);
    assert_eq!(aice_read_cnt, 4, "Rework #2: unquoted cmd:\"..\\\\n..\" + backtick + single-quote must parse 4 aice read (and ignore my_cmd); subcommands={:?}", sessions[0].aice_subcommands);
    assert_eq!(aice_splice_cnt, 2, "Rework #2: unquoted cmd:\"aice splice\" must parse 2 aice splice; subcommands={:?}", sessions[0].aice_subcommands);
    assert_eq!(sessions[0].errors.len(), 3, "Rework #2: JSON exit_code 2 + 1 + truncated exit_code: 2 must produce 3 errors while exit_code 0 with grep text must NOT error; got {:?}", sessions[0].errors);
    let _ = fs::remove_dir_all(&dir_c);

    let probs_b2 = run_single("rework_b2_probs", "codex_v2.jsonl", codex_v2);
    assert!(
        probs_b2.iter().any(|(c, _, _)| c == "hallucinated_cli_flag"),
        "Rework #2: backtick cmd + JSON exit_code:2 must detect hallucinated_cli_flag; got {probs_b2:?}"
    );
    assert!(
        probs_b2.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"),
        "Rework #2: JSON exit_code:1 on failed splice c3 must clear pending_splice so retry c4 is NOT post_splice_re-splice; got {probs_b2:?}"
    );
    // Real host Codex v2 rollout verification (read-only, skipped cleanly if absent on host):
    let real_codex = PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join(".codex/sessions/2026/07/29/rollout-2026-07-29T12-55-57-019fad84-4f88-7693-8a3c-8d87525a6b85.jsonl");
    if real_codex.exists() {
        let real_sessions = aice_telemetry::analyze_transcript::parse_transcript_sessions(
            std::slice::from_ref(&real_codex),
            Path::new("/home/forart/dev/dicer"),
        );
        assert_eq!(real_sessions.len(), 1, "real host Codex rollout must parse");
        let bypass_cnt: usize = real_sessions[0].native_file_bypasses.values().sum();
        assert!(
            bypass_cnt > 0,
            "real host Codex rollout with 46 unquoted {{cmd:\"...\"}} calls must classify shell commands; got {real_sessions:?}"
        );
        assert!(
            !real_sessions[0].errors.is_empty(),
            "real host Codex rollout with JSON exit_code:1 chunk must extract error; got {:?}",
            real_sessions[0].errors
        );
    }
}

#[test]
fn step33_rework3_clip_output_snaps_line_boundaries() {
    // 3. clip_output_preserving_signals mid-line bisection (head_end=2400, tail_start=len-1500, and outline header straddle)
    // 3A: cap banner straddling byte 2400 right through `[capped at inline limit` AND through `next: src/...`
    let mut head_straddle = String::from("// file: src/head_straddle.rs [L1-L99]\n");
    while head_straddle.len() < 2_382 {
        head_straddle.push_str("let v = 1234567890;\n");
    }
    let cur_pos = head_straddle.len();
    assert!(cur_pos < 2_400 && cur_pos + 69 > 2_400, "cursor line must straddle byte 2400 (pos={cur_pos})");
    head_straddle.push_str("// ... [capped at inline limit; next: src/head_straddle.rs:L100-L200]\n");
    while head_straddle.len() < 5_000 {
        head_straddle.push_str("let tail_pad = 9876543210;\n");
    }
    let tr_b3a = format!(
        "{}\n{{\"step_index\":1,\"type\":\"GENERIC\",\"created_at\":\"2026-12-23T14:00:01Z\",\"content\":{}}}\n{}\n{}\n",
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/head_straddle.rs:L1-L200"]}}]}"#,
        serde_json_escape(&head_straddle),
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/head_straddle.rs:L100-L200"]}}]}"#,
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/head_straddle.rs [L100-L200]\nfn rest() {}"}"#,
    );
    let probs_b3a = run_single("rework_b3a", "b3a.jsonl", &tr_b3a);
    assert!(
        probs_b3a.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Rework #3A: cap cursor straddling byte 2400 must NOT be bisected into false duplicate_file_read; got {probs_b3a:?}"
    );
    // 3A-neg: when cursor straddles byte 2400 right through `next: src/...`, re-reading ALREADY-DELIVERED L10-L80 MUST STILL fire duplicate_file_read!
    let mut head_straddle_neg = String::from("// file: src/head_straddle.rs [L1-L99]\n");
    while head_straddle_neg.len() < 2_350 {
        head_straddle_neg.push_str("let v = 1234567890;\n");
    }
    head_straddle_neg.push_str("// ... [capped at inline limit; next: src/head_straddle.rs:L100-L200]\n");
    while head_straddle_neg.len() < 5_000 {
        head_straddle_neg.push_str("let tail_pad = 9876543210;\n");
    }
    let tr_b3a_neg = format!(
        "{}\n{{\"step_index\":1,\"type\":\"GENERIC\",\"created_at\":\"2026-12-23T14:00:01Z\",\"content\":{}}}\n{}\n{}\n",
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/head_straddle.rs:L1-L200"]}}]}"#,
        serde_json_escape(&head_straddle_neg),
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/head_straddle.rs:L10-L80"]}}]}"#,
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/head_straddle.rs [L10-L80]\nfn dup() {}"}"#,
    );
    let probs_b3a_neg = run_single("rework_b3a_neg", "b3a_neg.jsonl", &tr_b3a_neg);
    assert!(
        probs_b3a_neg.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Rework #3A-neg: preserved next cursor at byte 2400 must clamp to L1-L99 so re-reading L10-L80 still fires duplicate_file_read; got {probs_b3a_neg:?}"
    );

    // 3B: cap cursor straddling len - 1500 even after middle budget is exhausted by earlier // file: lines
    let mut tail_straddle = String::from("// file: src/tail_straddle.rs [L1-L99]\n");
    while tail_straddle.len() < 2_500 {
        tail_straddle.push_str("let head_pad = 1234567890;\n");
    }
    for i in 0..80 {
        tail_straddle.push_str(&format!("// file: src/filler_module_{i:02}_with_a_long_path_name.rs [L1-L10]\n"));
    }
    tail_straddle.push_str("// ... [capped at inline limit; next: src/tail_straddle.rs:L100-L200]\n");
    let mut trailing = String::new();
    while trailing.len() < 1_475 {
        trailing.push_str("let after_cursor_pad = 11111111;\n");
    }
    tail_straddle.push_str(&trailing);
    let tr_b3b = format!(
        "{}\n{{\"step_index\":1,\"type\":\"GENERIC\",\"created_at\":\"2026-12-23T14:00:01Z\",\"content\":{}}}\n{}\n{}\n",
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/tail_straddle.rs:L1-L200"]}}]}"#,
        serde_json_escape(&tail_straddle),
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/tail_straddle.rs:L100-L200"]}}]}"#,
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/tail_straddle.rs [L100-L200]\nfn rest() {}"}"#,
    );
    let probs_b3b = run_single("rework_b3b", "b3b.jsonl", &tr_b3b);
    assert!(
        probs_b3b.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Rework #3B: cap cursor straddling len-1500 must NOT be bisected into false duplicate_file_read; got {probs_b3b:?}"
    );

    // 3C: // file: banner straddling byte 2400 before // [compacted to :outline]
    let mut outline_straddle = String::from("// file: src/first.rs [L1-L20]\n");
    while outline_straddle.len() < 2_385 {
        outline_straddle.push_str("let pad_line = 42;\n");
    }
    outline_straddle.push_str("// file: src/outline_straddle.rs\n// [compacted to :outline; budget reached]\nfn sig();\n");
    while outline_straddle.len() < 5_000 {
        outline_straddle.push_str("let end_pad = 99;\n");
    }
    let tr_b3c = format!(
        "{}\n{{\"step_index\":1,\"type\":\"GENERIC\",\"created_at\":\"2026-12-23T14:00:01Z\",\"content\":{}}}\n{}\n{}\n",
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/first.rs","src/outline_straddle.rs"]}}]}"#,
        serde_json_escape(&outline_straddle),
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/outline_straddle.rs:L1-L50"]}}]}"#,
        r#"{"step_index":3,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/outline_straddle.rs [L1-L50]\nfn sig() {}"}"#,
    );
    let probs_b3c = run_single("rework_b3c", "b3c.jsonl", &tr_b3c);
    assert!(
        probs_b3c.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "Rework #3C: // file: header straddling byte 2400 before outline banner must NOT be bisected; got {probs_b3c:?}"
    );

}

#[test]
fn step33_rework4_failing_parallel_sibling_preserves_ok_seen_reads() {
    // 4. Optional polish: failing parallel sibling call must NOT wipe succeeding sibling's seen_reads entry
    let tr_b4 = concat!(
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:00Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/sib.rs:L1-L100"]}},{"name":"aice_read","args":{"paths":["src/sib.rs:L500-L600"]}}]}"#, "\n",
        r#"{"step_index":1,"type":"GENERIC","created_at":"2026-12-23T14:00:01Z","content":"// file: src/sib.rs [L1-L100]\nfn ok() {}"}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","created_at":"2026-12-23T14:00:01Z","status":"ERROR","content":"Range out of bounds"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:05Z","tool_calls":[{"name":"aice_read","args":{"paths":["src/sib.rs:L10-L80"]}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","created_at":"2026-12-23T14:00:06Z","content":"// file: src/sib.rs [L10-L80]\nfn ok() {}"}"#, "\n"
    );
    let probs_b4 = run_single("rework_b4", "b4.jsonl", tr_b4);
    assert!(
        probs_b4.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Rework #4: failing parallel sibling call must NOT wipe succeeding sibling's seen_reads entry; got {probs_b4:?}"
    );
}

fn serde_json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
