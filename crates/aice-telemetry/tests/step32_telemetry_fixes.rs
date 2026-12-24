use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_telemetry::error_norm::{fingerprint_error, problem_id_from_fingerprint};
use aice_telemetry::{
    CentralTelemetryCache, CompleteLogFilter, LogStream, ProblemFilter, ProblemQueryOptions,
    ProblemStatePatch, ProblemStatus, TranscriptSource, backfill_transcripts_from_sources,
    get_problem_detail, load_central_problems_snapshot, patch_problem_state, query_complete_logs,
    query_problems, query_problems_with_options,
};

fn fresh_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("aice_s32_tel_{tag}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn empty_ledgers(dir: &Path) {
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();
}

fn run_single_transcript(tag: &str, name: &str, content: &str) -> (aice_telemetry::CentralTelemetrySnapshot, Vec<(String, usize, usize)>) {
    let dir = fresh_dir(tag);
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    empty_ledgers(&dir);
    fs::write(tr.join(name), content).unwrap();
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let summary = list
        .problems
        .iter()
        .map(|p| (p.category.clone(), p.occurrences, p.extra_turns_est))
        .collect();
    let _ = fs::remove_dir_all(&dir);
    (snap, summary)
}

#[test]
fn step32_d1_duplicate_file_read_precision_and_negative_gate() {
    // Clean session covering D1a (MCP & CLI per-target selectors), D1b (compacted to :outline),
    // D1c (CLI `aice splice << 'EOF'` heredoc clears seen_reads), and D1d (`swarm_wait` clears seen_reads).
    let clean = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:30:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        // D1b: bare aice_read compacted to :outline (0 body lines)
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:01Z","input_tokens":500,"cache_read_tokens":50000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"steps/31_05.md\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:02Z","content":"// file: steps/31_05.md [L1-L120] (markdown)\n// [compacted to :outline to fit token budget]\nsec Overview # [L1-L120] : # Overview\n"}"#, "\n",
        // D1a (MCP): batch two disjoint ranges on same file, then a third disjoint range next turn
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:05Z","input_tokens":500,"cache_read_tokens":51000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"steps/31_05.md:L1-L45\",\"steps/31_05.md:L105-L120\"]}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:06Z","content":"// file: steps/31_05.md [L1-L45]\nbody\n// file: steps/31_05.md [L105-L120]\nbody\n"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:10Z","input_tokens":500,"cache_read_tokens":52000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"steps/31_05.md:L50-L90\"]}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:11Z","content":"// file: steps/31_05.md [L50-L90]\nbody\n"}"#, "\n",
        // D1a (CLI): multi-target CLI read must NOT smear L90-L104 from Frame.kt onto SosView.kt
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:15Z","input_tokens":500,"cache_read_tokens":53000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/Frame.kt:L90-L104 /home/u/repo/src/SosView.kt:L207-L294\""}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:16Z","content":"// file: src/Frame.kt [L90-L104]\n// file: src/SosView.kt [L207-L294]"}"#, "\n",
        // Reading SosView.kt:L1-L120 is disjoint from L207-L294 (would falsely collide if L90-L104 smeared!)
        r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:20Z","input_tokens":500,"cache_read_tokens":54000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/SosView.kt:L1-L120\""}}]}"#, "\n",
        r#"{"step_index":10,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:21Z","content":"// file: src/SosView.kt [L1-L120]"}"#, "\n",
        // D1c: CLI heredoc `aice splice << 'EOF'` invalidates seen_reads for src/app.ts
        r#"{"step_index":11,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:25Z","input_tokens":500,"cache_read_tokens":55000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/app.ts:L10-L50\""}}]}"#, "\n",
        r#"{"step_index":12,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:26Z","content":"// file: src/app.ts [L10-L50]"}"#, "\n",
        r#"{"step_index":13,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:30Z","input_tokens":500,"cache_read_tokens":56000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== /home/u/repo/src/app.ts:L10-L20 ===\n<<<\nold\n===\nnew\n>>>\nEOF\""}}]}"#, "\n",
        r#"{"step_index":14,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:31Z","content":"OK /home/u/repo/src/app.ts"}"#, "\n",
        r#"{"step_index":15,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:35Z","input_tokens":500,"cache_read_tokens":57000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"cargo test\""}}]}"#, "\n",
        r#"{"step_index":16,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:36Z","content":"ok"}"#, "\n",
        r#"{"step_index":17,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:40Z","input_tokens":500,"cache_read_tokens":58000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/app.ts:L10-L50\""}}]}"#, "\n",
        r#"{"step_index":18,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:30:41Z","content":"// file: src/app.ts [L10-L50]"}"#, "\n",
        // D1d: swarm_wait clears seen_reads so re-reading after peer edits is NOT a duplicate
        r#"{"step_index":19,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:45Z","input_tokens":500,"cache_read_tokens":59000,"tool_calls":[{"name":"swarm_wait","args":{"since":"5"}}]}"#, "\n",
        r#"{"step_index":20,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:31:00Z","input_tokens":500,"cache_read_tokens":60000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/app.ts:L10-L50\""}}]}"#, "\n"
    );
    let (_, clean_probs) = run_single_transcript("d1_clean", "clean.jsonl", clean);
    assert!(
        clean_probs.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "D1 clean session must emit 0 duplicate_file_read; got {clean_probs:?}"
    );
    assert!(
        clean_probs.iter().all(|(c, _, _)| c != "truncation_pagination_chain"),
        "D1/D5 compacted outline follow-up must emit 0 truncation_pagination_chain; got {clean_probs:?}"
    );

    // Adversarial Negative Gate 1: true overlapping re-read with no edit/wait MUST STILL DETECT!
    let true_dup = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:35:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:35:01Z","input_tokens":500,"cache_read_tokens":50000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/real_dup.rs:L10-L50\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:35:02Z","content":"// file: src/real_dup.rs [L10-L50]\nfn a() {}"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:35:05Z","input_tokens":500,"cache_read_tokens":51000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/real_dup.rs:L10-L50\"]}"}}]}"#, "\n"
    );
    let (_, dup_probs) = run_single_transcript("d1_neg_dup", "dup.jsonl", true_dup);
    assert!(
        dup_probs.iter().any(|(c, n, _)| c == "duplicate_file_read" && *n == 1),
        "Negative gate: true overlapping re-read MUST detect duplicate_file_read; got {dup_probs:?}"
    );

    // Adversarial Negative Gate 2: CLI multi-target overlapping second target + back-to-back CLI heredoc re-splice MUST DETECT!
    let cli_neg = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:36:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:36:01Z","input_tokens":500,"cache_read_tokens":50000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/Frame.kt:L90-L104 /home/u/repo/src/SosView.kt:L207-L294\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T11:36:02Z","content":"ok"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:36:05Z","input_tokens":500,"cache_read_tokens":51000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/SosView.kt:L220-L250\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:36:10Z","input_tokens":500,"cache_read_tokens":52000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== /home/u/repo/src/e2e.mjs ===\n<<<\na\n===\nb\n>>>\nEOF\""}}]}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:36:15Z","input_tokens":500,"cache_read_tokens":53000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== /home/u/repo/src/e2e.mjs ===\n<<<\nb\n===\nc\n>>>\nEOF\""}}]}"#, "\n"
    );
    let (_, cli_neg_probs) = run_single_transcript("d1_neg_cli", "cli_neg.jsonl", cli_neg);
    assert!(
        cli_neg_probs.iter().any(|(c, _, _)| c == "duplicate_file_read"),
        "Negative gate: overlapping 2nd CLI target SosView.kt:L220-L250 MUST detect duplicate_file_read; got {cli_neg_probs:?}"
    );
    assert!(
        cli_neg_probs.iter().any(|(c, _, _)| c == "post_splice_reread_or_resplice"),
        "Negative gate: back-to-back CLI heredoc splice MUST update pending_splice and detect re-splice; got {cli_neg_probs:?}"
    );
}

#[test]
fn step32_d2_uncached_input_spike_blips_and_negative_gates() {
    // D2a: Pure CLI partial drop blip (b27a4ad0 shape: 18,918/77,945 -> 98,318 [87.9%] in 35s) -> suppressed!
    let cli_partial = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T10:57:00Z","content":"Active Workspaces:\n- /home/u/snake"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T10:57:30Z","input_tokens":24533,"cache_read_tokens":53412,"output_tokens":868,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/main.ts:L1-L40\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T10:57:45Z","content":"ok"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T10:57:46Z","input_tokens":79402,"cache_read_tokens":18918,"output_tokens":1709,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/app.ts:L1-L40\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T10:58:18Z","content":"ok"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T10:58:21Z","input_tokens":13568,"cache_read_tokens":98318,"output_tokens":420,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/game.ts:L1-L40\""}}]}"#, "\n"
    );
    let (_, p_partial) = run_single_transcript("d2_cli_partial", "partial.jsonl", cli_partial);
    assert!(
        p_partial.iter().all(|(c, _, _)| c != "uncached_input_spike"),
        "D2a: CLI partial provider blip recovering in 35s MUST be suppressed; got {p_partial:?}"
    );

    // D2b: cache=0 -> 98.4% across [board] SYSTEM_MESSAGE in 12s (72c7a8df T119 shape) -> suppressed!
    let board_blip = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-20T14:16:00Z","content":"Active Workspaces:\n- /home/u/snake"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T14:16:09Z","input_tokens":3039,"cache_read_tokens":287582,"output_tokens":414,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/a.ts:L1-L40\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-20T14:16:15Z","content":"ok"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T14:16:16Z","input_tokens":292561,"cache_read_tokens":0,"output_tokens":2508,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== src/a.ts ===\n<<<\na\n===\nb\n>>>\nEOF\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-20T14:16:28Z","content":"OK src/a.ts"}"#, "\n",
        r#"{"step_index":5,"type":"SYSTEM_MESSAGE","status":"DONE","created_at":"2026-12-20T14:16:28Z","content":"<SYSTEM_MESSAGE>\n[board] the latest message is #118 (you have read up to #117).\n</SYSTEM_MESSAGE>"}"#, "\n",
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T14:16:28Z","input_tokens":4587,"cache_read_tokens":290619,"output_tokens":109,"tool_calls":[{"name":"read_board","args":{"since":"117"}}]}"#, "\n"
    );
    let (_, p_board) = run_single_transcript("d2_board", "board.jsonl", board_blip);
    assert!(
        p_board.iter().all(|(c, _, _)| c != "uncached_input_spike"),
        "D2b: cache=0 blip recovering across [board] SYSTEM_MESSAGE MUST be suppressed; got {p_board:?}"
    );

    // Adversarial Negative Gate 1: sustained 2-turn drop (0 -> 0) MUST STILL DETECT!
    let sustained = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:00:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:00:01Z","input_tokens":2000,"cache_read_tokens":80000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/a.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:00:11Z","input_tokens":82000,"cache_read_tokens":0,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/b.rs\""}}]}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:00:21Z","input_tokens":85000,"cache_read_tokens":0,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/c.rs\""}}]}"#, "\n"
    );
    let (_, p_sustained) = run_single_transcript("d2_neg_sust", "sust.jsonl", sustained);
    assert!(
        p_sustained.iter().any(|(c, _, _)| c == "uncached_input_spike"),
        "Negative gate: sustained 2-turn drop (0 -> 0) MUST detect; got {p_sustained:?}"
    );

    // Adversarial Negative Gate 2: MCP prefix-rewrite (prev_turn_had_aice_mcp + partial drop + next.cache == cur_total) MUST STILL DETECT!
    let mcp_rewrite = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:10:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:10:01Z","input_tokens":2000,"cache_read_tokens":48000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/a.rs\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:10:11Z","input_tokens":50000,"cache_read_tokens":10000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/b.rs\"}"}}]}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:10:21Z","input_tokens":1200,"cache_read_tokens":60000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/c.rs\"}"}}]}"#, "\n"
    );
    let (_, p_mcp) = run_single_transcript("d2_neg_mcp", "mcp_rw.jsonl", mcp_rewrite);
    assert!(
        p_mcp.iter().any(|(c, _, _)| c == "uncached_input_spike"),
        "Negative gate: MCP prefix-rewrite MUST detect uncached_input_spike; got {p_mcp:?}"
    );
}

#[test]
fn step32_d3_swarm_silent_native_bypass_binary_media_and_negative_gate() {
    // 20 binary/media native reads (.png/.ogg/.mp4/.pdf/.wasm/.apk) + 6 real code reads (.kt/.py) -> 0 bypass!
    let exts = ["png", "png", "ogg", "ogg", "mp4", "webp", "jpg", "jpeg", "gif", "bmp", "ico", "tiff", "webm", "wav", "mp3", "pdf", "zip", "apk", "wasm", "sqlite"];
    let mut media_sess = String::from("{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"created_at\":\"2026-12-23T10:30:00Z\",\"content\":\"<swarm_worker> Active Workspaces:\\n- /home/u/game\"}\n");
    for (i, ext) in exts.iter().enumerate() {
        media_sess.push_str(&format!(
            "{{\"step_index\":{},\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:30:{:02}Z\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/game/assets/a_{i}.{ext}\"}}}}]}}\n",
            i + 1,
            (i + 1).min(59)
        ));
    }
    for i in 0..6 {
        media_sess.push_str(&format!(
            "{{\"step_index\":{},\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:31:{:02}Z\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/game/src/File{i}.kt\"}}}}]}}\n",
            21 + i,
            i + 1
        ));
    }
    let (_, p_media) = run_single_transcript("d3_media", "media.jsonl", &media_sess);
    assert!(
        p_media.iter().all(|(c, _, _)| c != "swarm_silent_native_bypass"),
        "D3: 20 binary/media + 6 .kt reads MUST emit 0 swarm_silent_native_bypass; got {p_media:?}"
    );

    // Adversarial Negative Gate: 8 real in-repo .kt/.py reads + 0 AICE calls -> MUST DETECT!
    let mut real_bypass = String::from("{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"created_at\":\"2026-12-23T10:35:00Z\",\"content\":\"<swarm_worker> Active Workspaces:\\n- /home/u/game\"}\n");
    for i in 0..8 {
        let ext = if i % 2 == 0 { "kt" } else { "py" };
        real_bypass.push_str(&format!(
            "{{\"step_index\":{},\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:35:{:02}Z\",\"tool_calls\":[{{\"name\":\"read_file\",\"args\":{{\"Path\":\"/home/u/game/src/Mod{i}.{ext}\"}}}}]}}\n",
            i + 1,
            i + 1
        ));
    }
    let (_, p_bypass) = run_single_transcript("d3_neg", "bypass.jsonl", &real_bypass);
    assert!(
        p_bypass.iter().any(|(c, _, _)| c == "swarm_silent_native_bypass"),
        "Negative gate: 8 in-repo .kt/.py reads with 0 AICE calls MUST detect swarm_silent_native_bypass; got {p_bypass:?}"
    );
}

#[test]
fn step32_d4_consecutive_read_streak_write_gate_and_negative_gate() {
    // 0-write read-only session with streak 9 on 1 file (disjoint slices -> turns_per_file=9.0 > 8.0) -> 0 problem event, anomaly still records streak=9!
    let mut ro = String::from("{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T10:40:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/app\"}\n");
    for i in 1..=9 {
        let lo = (i - 1) * 20 + 1;
        let hi = i * 20;
        ro.push_str(&format!(
            "{{\"step_index\":{i},\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:40:{i:02}Z\",\"tool_calls\":[{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{{\\\"path\\\":\\\"/home/u/app/src/audit.rs\\\",\\\"lines\\\":\\\"{lo}-{hi}\\\"}}\"}}}}]}}\n"
        ));
    }
    let (ro_snap, ro_probs) = run_single_transcript("d4_ro", "ro_audit.jsonl", &ro);
    assert!(
        ro_probs.iter().all(|(c, _, _)| c != "consecutive_read_streak"),
        "D4: 0-write audit session with streak 9 must emit 0 consecutive_read_streak; got {ro_probs:?}"
    );
    let ro_anom = ro_snap.anomalies.iter().find(|a| a.session_id == "ro_audit").expect("anomaly recorded");
    assert_eq!(ro_anom.max_consecutive_read_streak, 9);
    assert_eq!(ro_anom.extra_read_turns, 0);

    // Adversarial Negative Gate: write-bearing session with streak 5 -> MUST STILL DETECT!
    let mut rw = String::from("{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T10:45:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/app\"}\n");
    for i in 1..=5 {
        rw.push_str(&format!(
            "{{\"step_index\":{i},\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:45:{i:02}Z\",\"tool_calls\":[{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{{\\\"path\\\":\\\"/home/u/app/src/w{i}.rs\\\"}}\"}}}}]}}\n"
        ));
    }
    rw.push_str("{\"step_index\":6,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T10:45:10Z\",\"tool_calls\":[{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_splice\",\"Arguments\":\"{\\\"filePath\\\":\\\"/home/u/app/src/w1.rs\\\"}\"}}]}\n");
    let (_, rw_probs) = run_single_transcript("d4_rw", "rw_streak.jsonl", &rw);
    assert!(
        rw_probs.iter().any(|(c, _, extra)| c == "consecutive_read_streak" && *extra == 4),
        "Negative gate: write-bearing session with streak 5 MUST detect consecutive_read_streak (extra=4); got {rw_probs:?}"
    );
}

#[test]
fn step32_d5_truncation_pagination_chain_outline_vs_real_cap() {
    // Clean: explicit :outline (mixed batch) AND auto-outlined/compacted-to-outline -> targeted slices -> 0 pagination chain!
    let clean = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:30:38Z","content":"Active Workspaces:\n- /home/u/aice"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:39Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"SPEC.md:outline\",\"package.json\",\"README.md:outline\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T11:30:40Z","content":"// file: README.md [L1-L286] (markdown)\nsec A # [L1-L10]\n// ... [capped at inline limit; next: SPEC.md:L33-L756]\nFile not found: package.json"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:45Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"SPEC.md:L620-L756\"]}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T11:30:46Z","content":"// file: SPEC.md [L620-L756]\nbody\n"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:50Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/big.ts\"]}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T11:30:51Z","content":"// file: src/big.ts [L1-L500] (typescript)\n// Auto-outlined src/big.ts (500L) — batch symbols\nfn run # [L10-L80]\n"}"#, "\n",
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:30:55Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/big.ts:L10-L80\"]}"}}]}"#, "\n"
    );
    let (_, p_clean) = run_single_transcript("d5_clean", "outline_clean.jsonl", clean);
    assert!(
        p_clean.iter().all(|(c, _, _)| c != "truncation_pagination_chain" && c != "duplicate_file_read"),
        "D5/D1b: :outline & auto-outlined -> targeted slices must emit 0 pagination/duplicate; got {p_clean:?}"
    );

    // Adversarial Negative Gate: genuine body `[capped at inline limit` -> continuation slice MUST STILL DETECT!
    let real_cap = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T11:31:00Z","content":"Active Workspaces:\n- /home/u/aice"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:31:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"SPEC.md:L670-L756\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T11:31:02Z","content":"// file: SPEC.md [L670-L682] (markdown)\nreal dense content\n// ... [capped at inline limit; next: SPEC.md:L683-L756]"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T11:31:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"SPEC.md:L683-L756\"]}"}}]}"#, "\n"
    );
    let (_, p_cap) = run_single_transcript("d5_neg", "real_cap.jsonl", real_cap);
    assert!(
        p_cap.iter().any(|(c, _, _)| c == "truncation_pagination_chain"),
        "Negative gate: real [capped at inline limit -> continuation slice MUST detect truncation_pagination_chain; got {p_cap:?}"
    );

    // 8.8KB real-size capped payload: trailing `next: SPEC.md:L683-L756` past byte 4096 MUST still clamp & detect pagination without duplicate_file_read!
    let big_body = "x".repeat(8_000);
    let big_cap = format!(
        concat!(
            "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T11:31:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/aice\"}}\n",
            "{{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T11:31:01Z\",\"tool_calls\":[{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{{\\\"paths\\\":[\\\"SPEC.md:L670-L756\\\"]}}\"}}}}]}}\n",
            "{{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"DONE\",\"created_at\":\"2026-12-23T11:31:02Z\",\"content\":\"// file: SPEC.md [L670-L682] (markdown)\\n{body}\\n// ... [capped at inline limit; next: SPEC.md:L683-L756]\"}}\n",
            "{{\"step_index\":3,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T11:31:05Z\",\"tool_calls\":[{{\"name\":\"call_mcp_tool\",\"args\":{{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{{\\\"paths\\\":[\\\"SPEC.md:L683-L756\\\"]}}\"}}}}]}}\n"
        ),
        body = big_body
    );
    let (_, p_big) = run_single_transcript("d5_big_cap", "big_cap.jsonl", &big_cap);
    assert!(
        p_big.iter().any(|(c, _, _)| c == "truncation_pagination_chain"),
        "8.8KB capped output must preserve trailing cursor and detect pagination; got {p_big:?}"
    );
    assert!(
        p_big.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "8.8KB capped output must clamp seen_reads and emit 0 duplicate_file_read; got {p_big:?}"
    );
}

#[test]
fn step32_m1_m4_and_schema_v3_complete_log_benign_scope_and_index_invalidation() {
    let dir = fresh_dir("m1_m4_v3");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    let t_old = now.saturating_sub(3 * 86_400_000); // 3d ago (outside 24h)
    let t_now = now.saturating_sub(60_000); // 1m ago (inside 24h)

    // Errors:
    // 1) disabled_project error on /home/u/ada (v0.9.63) -> M1 must link to pat:disabled_project_turn1_trap!
    // 2) normal error on /home/u/ada (v0.9.64)
    // 3) benign server/discover on /home/u/ada (v0.9.63, 3d ago)
    // 4) benign server/discover on /home/u/beta (v0.9.63, 3d ago)
    // 5) benign server/discover on /tmp/aice_ephemeral_probe (v0.9.64, 1m ago — ephemeral!)
    let errors = format!(
        concat!(
            "{{\"timestamp\":{t_old},\"projectRoot\":\"/home/u/ada\",\"projectName\":\"ada\",\"filePath\":\"src/a.rs\",\"operation\":\"context\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.63\",\"errorMessage\":\"AICE is disabled for this project via aice.config.json (\\\"enabled\\\": false). Use native tools.\"}}\n",
            "{{\"timestamp\":{t_now},\"projectRoot\":\"/home/u/ada\",\"projectName\":\"ada\",\"filePath\":\"src/missing.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.64\",\"errorMessage\":\"File not found: src/missing.rs\"}}\n",
            "{{\"timestamp\":{t_old},\"projectRoot\":\"/home/u/ada\",\"projectName\":\"ada\",\"filePath\":\"<mcp>\",\"operation\":\"rpc\",\"surface\":\"mcp\",\"agent\":\"mcp\",\"aiceVersion\":\"0.9.63\",\"errorMessage\":\"Method not found: server/discover\"}}\n",
            "{{\"timestamp\":{t_old},\"projectRoot\":\"/home/u/beta\",\"projectName\":\"beta\",\"filePath\":\"<mcp>\",\"operation\":\"rpc\",\"surface\":\"mcp\",\"agent\":\"mcp\",\"aiceVersion\":\"0.9.63\",\"errorMessage\":\"Method not found: server/discover\"}}\n",
            "{{\"timestamp\":{t_now},\"projectRoot\":\"/tmp/aice_ephemeral_probe\",\"projectName\":\"aice_ephemeral_probe\",\"filePath\":\"<mcp>\",\"operation\":\"rpc\",\"surface\":\"mcp\",\"agent\":\"mcp\",\"aiceVersion\":\"0.9.64\",\"errorMessage\":\"Method not found: server/discover\"}}\n"
        ),
        t_old = t_old,
        t_now = t_now
    );
    fs::write(dir.join("errors.jsonl"), errors).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));

    // M1: disabled_project row in Complete Log resolves to real pat:disabled_project_turn1_trap cluster (no 404!)
    let expected_fp = "pat:disabled_project_turn1_trap";
    let expected_pid = problem_id_from_fingerprint(expected_fp);
    let err_logs = query_complete_logs(
        &snap,
        &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, ..Default::default() },
    );
    assert_eq!(err_logs.total_matched, 5, "M1 must preserve ALL raw error rows");
    assert_eq!(err_logs.stream_counts.silent, 1, "M1 must preserve raw silent row parity");
    let dis_row = err_logs
        .items
        .iter()
        .find(|it| it.message.to_ascii_lowercase().contains("aice is disabled for this project"))
        .expect("disabled_project row present");
    assert_eq!(dis_row.fingerprint.as_deref(), Some(expected_fp));
    assert_eq!(dis_row.problem_id.as_deref(), Some(expected_pid.as_str()));
    assert_eq!(dis_row.category, "disabled_project_turn1_trap");
    assert_eq!(dis_row.title, "Turn-1 aice_read/aice_splice rejected on disabled project");
    assert_eq!(dis_row.problem_status.as_deref(), Some("open"));
    assert!(
        get_problem_detail(&snap, &expected_pid).is_some(),
        "GET /api/problems/{expected_pid} must resolve to 200 (Some), never 404!"
    );

    // Solve the disabled_project cluster and verify Complete Log problemStatus flips to "solved"
    patch_problem_state(
        &mut cache,
        Some(&dir),
        Some(&tr),
        &expected_pid,
        &ProblemStatePatch {
            status: Some(ProblemStatus::Solved),
            fixed_in_version: Some("0.9.64".into()),
            fixed_commit: None,
            resolution_note: Some("verified M1".into()),
        },
    )
    .expect("patch solved");
    let snap_solved = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let err_logs_after = query_complete_logs(
        &snap_solved,
        &CompleteLogFilter { stream: LogStream::Errors, hide_ephemeral: false, ..Default::default() },
    );
    let dis_after = err_logs_after
        .items
        .iter()
        .find(|it| it.message.to_ascii_lowercase().contains("aice is disabled for this project"))
        .unwrap();
    assert_eq!(dis_after.problem_status.as_deref(), Some("solved"));

    // M4: counts.benign_errors obeys active filter (hide_ephemeral, project, version, window_ms, since_ms) matching /api/logs!
    let p_all_inc_eph = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: false, ..Default::default() },
        &ProblemQueryOptions::default(),
    );
    assert_eq!(p_all_inc_eph.counts.benign_errors, 3, "hide_ephemeral=false sees all 3 benign rows");

    let p_all_clean = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: true, ..Default::default() },
        &ProblemQueryOptions::default(),
    );
    assert_eq!(p_all_clean.counts.benign_errors, 2, "hide_ephemeral=true excludes 1 ephemeral benign row");

    let p_v64 = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: true, ..Default::default() },
        &ProblemQueryOptions { version: Some("0.9.64".into()), ..Default::default() },
    );
    assert_eq!(p_v64.counts.benign_errors, 0, "M4: version=0.9.64 (hide_ephemeral=true) must return benign_errors == 0");

    let p_24h = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: true, window_ms: Some(86_400_000), ..Default::default() },
        &ProblemQueryOptions::default(),
    );
    assert_eq!(p_24h.counts.benign_errors, 0, "M4: window=24h (hide_ephemeral=true) must return benign_errors == 0");

    let p_ada = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: true, project: Some("ada".into()), ..Default::default() },
        &ProblemQueryOptions::default(),
    );
    assert_eq!(p_ada.counts.benign_errors, 1, "M4: project=ada must count only ada's benign row (1, not 2)");

    let p_since = query_problems_with_options(
        &snap_solved,
        &ProblemFilter { hide_ephemeral: true, ..Default::default() },
        &ProblemQueryOptions { since_ms: Some(t_now - 10_000), ..Default::default() },
    );
    assert_eq!(p_since.counts.benign_errors, 0, "M4: since_ms after old benign rows must return 0");

    // Schema v3: stale v:2 transcript_index.v1.jsonl entry MUST be rejected & rebuilt as v:3!
    let idx_dir = fresh_dir("schema_v3");
    let tr_src = idx_dir.join("sessions");
    fs::create_dir_all(&tr_src).unwrap();
    let sess_path = tr_src.join("clean_v3.jsonl");
    fs::write(
        &sess_path,
        "{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-23T11:00:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/repo\"}\n{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-23T11:00:01Z\",\"tool_calls\":[{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{\\\"path\\\":\\\"/home/u/repo/src/ok.rs\\\"}\"}}]}\n",
    )
    .unwrap();
    let meta = fs::metadata(&sess_path).unwrap();
    let mtime_ns = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let byte_len = meta.len();
    let idx_path = idx_dir.join("transcript_index.v1.jsonl");
    let stale_v2 = format!(
        "{{\"v\":2,\"p\":\"{}\",\"mt\":\"{mtime_ns}\",\"sz\":{byte_len},\"ts\":1798020000000,\"pr\":\"/home/u/repo\",\"ev\":[{{\"fp\":\"pat:duplicate_file_read\",\"ti\":\"Duplicate\",\"ca\":\"duplicate_file_read\",\"k\":\"silent_pattern\",\"ts\":1798020000000,\"pr\":\"/home/u/repo\",\"pn\":\"repo\",\"f\":\"src/ok.rs\",\"op\":\"aice_read\",\"sf\":\"transcript\",\"ag\":\"antigravity\",\"wt\":0,\"et\":1,\"m\":\"stale v2\"}}],\"an\":null,\"ants\":0}}\n",
        sess_path.display()
    );
    fs::write(&idx_path, stale_v2).unwrap();

    let sources = vec![(TranscriptSource::AntigravityCli, tr_src.clone())];
    let mut cache_v3 = CentralTelemetryCache::default();
    let (idx_n, tot_n, pend_n) =
        backfill_transcripts_from_sources(&mut cache_v3, &idx_path, &sources, 10).expect("backfill v3");
    assert_eq!((idx_n, tot_n, pend_n), (1, 1, 0));
    let rebuilt = fs::read_to_string(&idx_path).unwrap();
    assert!(rebuilt.contains("\"v\":6"), "rebuilt index must emit v:6 schema; got {rebuilt}");
    assert!(!rebuilt.contains("\"v\":2"), "stale v:2 line must be gone; got {rebuilt}");
    assert!(!rebuilt.contains("stale v2"), "stale v:2 false-positive event must not survive re-index; got {rebuilt}");

    // Warm reload with miss_budget=0 hits 1/1 from the rebuilt v:3 index!
    let mut warm = CentralTelemetryCache::default();
    let (w_idx, w_tot, w_pend) =
        backfill_transcripts_from_sources(&mut warm, &idx_path, &sources, 0).expect("warm v3");
    assert_eq!((w_idx, w_tot, w_pend), (1, 1, 0));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&idx_dir);
}

#[test]
fn step32_d6_d7_exited_zero_aice_read_source_output_and_negative_gates() {
    // D6 & D7 clean: exited-0 `aice read` printing Rust test source containing literal
    // "unknown option", "unexpected argument", "running as a background task", and "timed out"!
    let clean = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T12:50:00Z","content":"Active Workspaces:\n- /home/u/aice"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:50:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read crates/aice-cli/tests/step30_telemetry_truth.rs:L235-L275\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:50:02Z","content":"Command exited with code 0.\n\nCommand output:\n// file: crates/aice-cli/tests/step30_telemetry_truth.rs [L235-L275] (rust)\n\"unknown option '--lines'\"\n\"unexpected argument '--bogus'\"\n\"Tool is running as a background task\\nTask Description: aice read /home/u/real/src/big.rs\"\n\"Command timed out\"\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:50:05Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read --raw crates/aice-telemetry/src/patterns_transcript_rules.rs:L150-L180\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-23T12:50:06Z","content":"Command exited with code 0.\n\nCommand output:\n// file: crates/aice-telemetry/src/patterns_transcript_rules.rs [L150-L180] (rust)\n        s.contains(\"unknown option\")\n"}"#, "\n"
    );
    let (_, clean_probs) = run_single_transcript("d6_d7_clean", "clean_src_read.jsonl", clean);
    assert!(
        clean_probs.iter().all(|(c, _, _)| c != "hallucinated_cli_flag" && c != "cli_command_timeout_bg"),
        "D6/D7: exited-0 `aice read` source output must emit 0 hallucinated_cli_flag & 0 cli_command_timeout_bg; got {clean_probs:?}"
    );

    // D6 Adversarial Negative Gate: genuine failing `aice read --bogus-flag` (unknown option + unexpected argument) MUST DETECT!
    let neg_d6 = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T12:51:00Z","content":"Active Workspaces:\n- /home/u/aice"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:51:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read --bogus-flag src/foo.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-23T12:51:02Z","content":"Command exited with code 1.\nerror: unknown option '--bogus-flag'"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:51:05Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read --nope src/bar.rs\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":2,"created_at":"2026-12-23T12:51:06Z","content":"Command exited with code 2.\nerror: unexpected argument '--nope' found"}"#, "\n"
    );
    let (_, neg_d6_probs) = run_single_transcript("d6_neg", "neg_d6.jsonl", neg_d6);
    assert!(
        neg_d6_probs.iter().any(|(c, n, _)| c == "hallucinated_cli_flag" && *n == 2),
        "Negative gate D6: failing --bogus-flag & --nope MUST detect 2 hallucinated_cli_flag; got {neg_d6_probs:?}"
    );

    // D7 Adversarial Negative Gate: genuine RUNNING backgrounded `aice read` AND non-zero timed-out `aice read` MUST DETECT!
    let neg_d7 = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T12:52:00Z","content":"Active Workspaces:\n- /home/u/aice"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:52:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/huge.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-23T12:52:06Z","content":"Tool is running as a background task\nTask Description: aice read src/huge.rs"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T12:52:10Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/slow.rs\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":124,"created_at":"2026-12-23T12:52:20Z","content":"Command exited with code 124.\nCommand timed out after 10s"}"#, "\n"
    );
    let (_, neg_d7_probs) = run_single_transcript("d7_neg", "neg_d7.jsonl", neg_d7);
    assert!(
        neg_d7_probs.iter().any(|(c, n, _)| c == "cli_command_timeout_bg" && *n == 2),
        "Negative gate D7: real RUNNING bg + exit-124 timeout MUST detect 2 cli_command_timeout_bg; got {neg_d7_probs:?}"
    );
}

#[test]
fn step32_d8_file_not_found_with_symbol_in_filename_vs_real_symbol_not_found() {
    // D8 live regression: filename containing "symbol" MUST classify as File read / path not found!
    for msg in [
        "File not found: crates/aice-find-engine/src/ast_symbols.rs.\nDid you mean: crates/aice-find-engine/src/symbol_rank.rs",
        "Path not found: src/symbol_table.ts",
        "No such file or directory: crates/symbols/mod.rs",
    ] {
        let (fp, cat, title) = fingerprint_error("read", msg);
        assert_eq!(cat, "File read / path not found", "D8 misclassified '{msg}' -> {cat} ({fp})");
        assert!(fp.starts_with("err:read:file_read_path_not_found:"), "unexpected fp {fp}");
        assert_eq!(title, "File read / path not found (read)");
    }

    // D8 Adversarial Negative Gate: genuine Symbol not found / header hijack MUST STILL classify accurately!
    for (op, msg) in [
        ("read", "Symbol 'foo' not found in src/lib.rs"),
        ("read", "Symbol not found: missingFn"),
        ("read", "Symbol 'L1350-L2366:outline' not found"),
        ("splice", "Symbol 'import foo' not found"),
    ] {
        let (fp, cat, _) = fingerprint_error(op, msg);
        assert_eq!(cat, "Symbol not found (or header hijack)", "Negative gate D8 broke '{msg}' -> {cat} ({fp})");
        assert!(fp.starts_with(&format!("err:{op}:symbol_not_found_or_header_hijac:")), "unexpected fp {fp}");
    }
}

#[test]
fn step32_real_host_forensic_transcripts_readonly_verification() {
    let Ok(home) = std::env::var("HOME") else { return };
    let brain = PathBuf::from(home).join(".gemini/antigravity-cli/brain");
    let check_real = |tag: &str, uuid: &str, ws_prefix: Option<&str>, must_absent: &[&str], must_present: &[&str]| {
        let src = brain.join(uuid).join(".system_generated/logs/transcript.jsonl");
        if !src.is_file() {
            return;
        }
        let dir = fresh_dir(tag);
        let tr = dir.join("brain").join(uuid).join(".system_generated/logs");
        fs::create_dir_all(&tr).unwrap();
        if let Some(ws) = ws_prefix {
            let body = fs::read_to_string(&src).unwrap();
            let hdr = format!("{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":\"Active Workspaces:\\n- {ws}\"}}\n");
            fs::write(tr.join("transcript.jsonl"), format!("{hdr}{body}")).unwrap();
        } else {
            fs::copy(&src, tr.join("transcript.jsonl")).unwrap();
        }
        empty_ledgers(&dir);
        let mut cache = CentralTelemetryCache::default();
        let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&dir.join("brain")));
        let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
        let cats: Vec<(String, usize)> = list.problems.iter().map(|p| (p.category.clone(), p.occurrences)).collect();
        for a in must_absent {
            assert!(
                cats.iter().all(|(c, _)| c != a),
                "real forensic session {uuid} must NOT emit false-positive '{a}'; got {cats:?}"
            );
        }
        for p in must_present {
            assert!(
                cats.iter().any(|(c, _)| c == p),
                "real forensic session {uuid} MUST still detect real issue '{p}'; got {cats:?}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    };

    // b27a4ad0: D2a CLI partial drop must be suppressed; real chained_aice_cli_spill MUST remain detected!
    check_real(
        "real_b27a4ad0",
        "b27a4ad0-9490-4a00-8759-3a38bbf073ae",
        None,
        &["uncached_input_spike"],
        &["chained_aice_cli_spill"],
    );
    // 72c7a8df: D2b [board] SYSTEM_MESSAGE cache blip must be suppressed!
    check_real(
        "real_72c7a8df",
        "72c7a8df-c778-4eb5-89d1-07cab06e8724",
        None,
        &["uncached_input_spike"],
        &[],
    );
    // 3725c6cb (DB workspace = /home/forart/dev/headitup): D3 binary media exclusion -> 0 swarm_silent_native_bypass!
    check_real(
        "real_3725c6cb",
        "3725c6cb-608c-4e20-ba0c-fd02cf247ff7",
        Some("/home/forart/dev/headitup"),
        &["swarm_silent_native_bypass"],
        &[],
    );
    // c5f953ec: D1a/D1b/D5 must emit 0 duplicate_file_read while STILL catching real SPEC.md pagination!
    check_real(
        "real_c5f953ec",
        "c5f953ec-d597-4e47-b4b2-4b07905a9370",
        None,
        &["duplicate_file_read"],
        &["truncation_pagination_chain"],
    );
}
