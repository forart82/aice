use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aice_telemetry::{
    CentralTelemetryCache, ProblemFilter, TranscriptSource, backfill_transcripts_from_sources,
    get_problem_detail_paged, load_central_problems_snapshot, query_problems,
};

fn tmp_dir(tag: &str) -> PathBuf {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("aice_step34_{tag}_{}_{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

type ProbTriples = Vec<(String, String, usize)>;
type OccRows = Vec<(String, u64, String, String, usize)>;

fn collect_snapshot_details(
    snap: &aice_telemetry::CentralTelemetrySnapshot,
) -> (ProbTriples, OccRows) {
    let resp = query_problems(
        snap,
        &ProblemFilter {
            hide_ephemeral: false,
            ..Default::default()
        },
    );
    let mut occs = Vec::new();
    for pr in &resp.problems {
        if let Some(det) = get_problem_detail_paged(snap, &pr.id, None, 0, 100) {
            for o in det.recent_occurrences {
                occs.push((
                    pr.category.clone(),
                    o.timestamp_ms,
                    o.file_path,
                    o.message,
                    o.extra_turns,
                ));
            }
        }
    }
    let triples = resp
        .problems
        .into_iter()
        .map(|p| (p.category, p.fingerprint, p.occurrences))
        .collect();
    (triples, occs)
}

fn run_single_detailed(tag: &str, fname: &str, jsonl: &str) -> (ProbTriples, OccRows) {
    let dir = tmp_dir(tag);
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();
    fs::write(tr.join(fname), jsonl).unwrap();
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let out = collect_snapshot_details(&snap);
    let _ = fs::remove_dir_all(&dir);
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[test]
fn step34_b1_compaction_resets_read_and_splice_state_and_negative_gate() {
    // B1a: CHECKPOINT clears seen_reads, last_cap_reads, last_aice_reads, and pending_splice.
    // Re-reading publish.yaml / storyboard.json / src/app.rs ONCE after CHECKPOINT must emit 0 FPs.
    // Negative gate: re-reading unchanged publish.yaml a SECOND time *after* CHECKPOINT MUST STILL FIRE!
    let tr_checkpoint = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"publish.yaml\",\"docs/storyboard.json\"]}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{\"code\":\"=== src/app.rs ===\\n<<<\\nfn a() {}\\n===\\nfn a() { 1 }\\n>>>\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:02Z","content":"// file: publish.yaml [L1-L133] (yaml)\napp: headitup\npromo_video_url: \"\"\n// file: docs/storyboard.json [L1-L152] (json)\n{\"fps\":60}\n// ... [capped at inline limit; next: docs/storyboard.json:L120-L152]\n"}"#, "\n",
        r#"{"step_index":3,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:02Z","content":"OK 1/1"}"#, "\n",
        r##"{"step_index":4,"type":"CHECKPOINT","status":"DONE","created_at":"2026-12-23T15:18:37Z","content":"# Resuming from a compaction — lost access to full history"}"##, "\n",
        // Turn 2 (first post-compaction turn): reads publish.yaml, storyboard.json:L120-L152, and native read_file on src/app.rs -> ALL 0 FPs!
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:58Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"publish.yaml\",\"docs/storyboard.json:L120-L152\"]}"}},{"name":"read_file","args":{"Path":"/home/u/headitup/src/app.rs"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:59Z","content":"// file: publish.yaml [L1-L133] (yaml)\napp: headitup\npromo_video_url: \"\"\n// file: docs/storyboard.json [L120-L152] (json)\n{\"end\":true}\n"}"#, "\n",
        r#"{"step_index":7,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:59Z","content":"fn a() { 1 }\n"}"#, "\n",
        // Turn 3 (second post-compaction read of UNCHANGED publish.yaml): MUST FIRE duplicate_file_read!
        r#"{"step_index":8,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:42:30Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":9,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:42:31Z","content":"// file: publish.yaml [L1-L133] (yaml)\napp: headitup\npromo_video_url: \"\"\n"}"#, "\n"
    );
    let (probs, occs) = run_single_detailed("b1_checkpoint", "checkpoint.jsonl", tr_checkpoint);
    assert!(
        probs.iter().all(|(c, _, _)| c != "post_splice_reread_or_resplice"
            && c != "truncation_pagination_chain"
            && c != "aice_to_native_reread"),
        "B1a: CHECKPOINT must clear pending_splice, last_cap_reads, and last_aice_reads; got {probs:?}"
    );
    let dups: Vec<_> = occs
        .iter()
        .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
        .collect();
    assert_eq!(
        dups.len(),
        1,
        "B1a: Turn 2 post-CHECKPOINT must emit 0 dups while Turn 3 repeat MUST fire exactly 1 dup; got {dups:?}"
    );
    assert!(
        dups[0].2.ends_with("publish.yaml") && dups[0].3.contains("Turn 3"),
        "B1a negative gate must pinpoint Turn 3 publish.yaml; got {dups:?}"
    );

    // B1b: CONTEXT_COMPACTION also clears prior read state while catching post-compaction repeat!
    let tr_cc = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-23T14:00:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T14:00:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/lib.rs\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T14:00:02Z","content":"// file: src/lib.rs [L1-L20] (rust)\npub fn hi() {}\n"}"#, "\n",
        r#"{"step_index":3,"type":"CONTEXT_COMPACTION","status":"DONE","created_at":"2026-12-23T15:00:00Z","content":"Compacted context"}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T15:01:00Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/lib.rs\"}"}}]}"#, "\n",
        r#"{"step_index":5,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T15:01:01Z","content":"// file: src/lib.rs [L1-L20] (rust)\npub fn hi() {}\n"}"#, "\n",
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","created_at":"2026-12-23T15:01:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/lib.rs\"}"}}]}"#, "\n",
        r#"{"step_index":7,"type":"GENERIC","status":"DONE","created_at":"2026-12-23T15:01:11Z","content":"// file: src/lib.rs [L1-L20] (rust)\npub fn hi() {}\n"}"#, "\n"
    );
    let (_, occs_cc) = run_single_detailed("b1_cc", "cc.jsonl", tr_cc);
    let dups_cc: Vec<_> = occs_cc
        .iter()
        .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
        .collect();
    assert_eq!(
        dups_cc.len(),
        1,
        "B1b: CONTEXT_COMPACTION must clear Turn 1 read while Turn 3 repeat fires exactly 1 dup; got {dups_cc:?}"
    );
    assert!(dups_cc[0].3.contains("Turn 3"), "got {dups_cc:?}");
}

#[test]
fn step34_b2_done_schema_version_preserves_seen_reads_and_error_negative_gate() {
    // B2a: Successful DONE aice_read containing `"schema_version": 1` (plus literal `"invalid argument"`
    // & `"outside allowed project roots"` inside file contents) MUST NOT evict seen_reads ->
    // subsequent unchanged re-read of publish.yaml MUST FIRE duplicate_file_read!
    let tr_done_schema = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:58Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\".apb/state.json\",\"publish.yaml\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:42:00Z","content":"// file: .apb/state.json [L1-L38] (json)\n{\n  \"schema_version\": 1,\n  \"note\": \"invalid argument outside allowed project roots\"\n}\n// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"\"\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:42:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:42:21Z","content":"// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"\"\n"}"#, "\n"
    );
    let (_, occs_ok) = run_single_detailed("b2_done_schema", "done_schema.jsonl", tr_done_schema);
    let dups_ok: Vec<_> = occs_ok
        .iter()
        .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
        .collect();
    assert_eq!(
        dups_ok.len(),
        1,
        "B2a: DONE read containing '\"schema_version\": 1' must NOT evict seen_reads -> unchanged re-read MUST fire; got {occs_ok:?}"
    );
    assert!(dups_ok[0].2.ends_with("publish.yaml"), "got {dups_ok:?}");

    // B2b Negative Gate: Real ERROR MCP record with `"schema"` error MUST set failed_res=true
    // and evict Turn 1's failed read from seen_reads (0 duplicate_file_read on retry, client_mcp_error fires).
    let tr_err_schema = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:58Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"ERROR","error":"calling \"tools/call\": schema validation failed for aice_read","created_at":"2026-12-24T07:41:59Z","content":"Encountered error: schema validation failed"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:42:05Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:42:06Z","content":"// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"\"\n"}"#, "\n"
    );
    let (probs_err, _) = run_single_detailed("b2_err_schema", "err_schema.jsonl", tr_err_schema);
    assert!(
        probs_err.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "B2b: real ERROR MCP schema failure must evict failed Turn 1 read; got {probs_err:?}"
    );
    assert!(
        probs_err.iter().any(|(c, _, _)| c == "client_mcp_error"),
        "B2b: real ERROR MCP schema failure must still emit client_mcp_error; got {probs_err:?}"
    );

    // B2c Negative Gate: Real CLI `ERR ` / `❌ Error splicing` failure (even with status DONE and no exit_code)
    // still clears pending_splice & evicts failed CLI read!
    let tr_cli_err = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/missing.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:02Z","content":"ERR File not found: src/missing.rs\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:05Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/missing.rs\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-24T07:41:06Z","content":"// file: src/missing.rs [L1-L10] (rust)\nfn ok() {}\n"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice splice << 'EOF'\n=== src/missing.rs ===\n<<<\nfn bad() {}\n===\nfn ok() { 1 }\n>>>\nEOF\""}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"❌ Error splicing src/missing.rs: target not found\n"}"#, "\n",
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:15Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/missing.rs\""}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-24T07:41:16Z","content":"// file: src/missing.rs [L1-L10] (rust)\nfn ok() {}\n"}"#, "\n"
    );
    let (probs_cli, _) = run_single_detailed("b2_cli_err", "cli_err.jsonl", tr_cli_err);
    assert!(
        probs_cli
            .iter()
            .all(|(c, _, _)| c != "post_splice_reread_or_resplice"),
        "B2c: ❌ Error splicing must still clear pending_splice; got {probs_cli:?}"
    );
    assert!(
        probs_cli
            .iter()
            .all(|(c, _, _)| c != "duplicate_file_read"),
        "B2c: failed CLI ERR read must evict seen_reads (and Turn 5 splice already cleared seen_reads); got {probs_cli:?}"
    );
}

#[test]
fn step34_b3_disk_mutation_and_auto_outline_retract_and_unchanged_negative_gates() {
    // B3a + B3d: External CLI mutates publish.yaml (133L->139L) & .apb/state.json (38L->42L) ->
    // Turn 3 re-read RETRACTED (0 dups). Then Turn 4 re-reads UNCHANGED publish.yaml (139L) ->
    // MUST FIRE exactly 1 duplicate_file_read (Turn 4)!
    let tr_line_change = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:58Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\".apb/state.json\",\"publish.yaml\"]}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:42:00Z","content":"// file: .apb/state.json [L1-L38] (json)\n{\"schema_version\":1,\"updated_at\":\"old\"}\n// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"\"\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:43:00Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"apb youtube publish --path . --json\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-24T07:43:30Z","content":"{\"video_id\":\"Nq6VJ9bHeis\"}"}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:44:34Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\".apb/state.json\",\"publish.yaml\"]}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:44:35Z","content":"// file: .apb/state.json [L1-L42] (json)\n{\"schema_version\":1,\"updated_at\":\"new\"}\n// file: publish.yaml [L1-L139] (yaml)\n// git: fa53d36 19h @forart82 \"chore\"\npromo_video_url: https://www.youtube.com/watch?v=Nq6VJ9bHeis\n"}"#, "\n",
        // Negative gate (B3d): Turn 4 re-reads UNCHANGED publish.yaml (139L, git age ticks 19h -> 20h!)
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:45:00Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","error":null,"created_at":"2026-12-24T07:45:01Z","content":"// file: publish.yaml [L1-L139] (yaml)\n// git: fa53d36 20h @forart82 \"chore\"\npromo_video_url: https://www.youtube.com/watch?v=Nq6VJ9bHeis\n"}"#, "\n"
    );
    let (_, occs_lc) = run_single_detailed("b3_line_change", "line_change.jsonl", tr_line_change);
    let dups_lc: Vec<_> = occs_lc
        .iter()
        .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
        .collect();
    assert_eq!(
        dups_lc.len(),
        1,
        "B3a+B3d: Turn 3 disk mutation (38L->42L, 133L->139L) must retract; Turn 4 unchanged re-read (even with git 19h->20h) MUST fire; got {dups_lc:?}"
    );
    assert!(
        dups_lc[0].2.ends_with("publish.yaml") && dups_lc[0].3.contains("Turn 4") && dups_lc[0].4 == 1,
        "B3d must fire on Turn 4 with extra_turns=1; got {dups_lc:?}"
    );

    // B3b: Same-line-count content mutation (`[L1-L133]` -> `[L1-L133]`, body changed!) retracts FP.
    let tr_same_len_mut = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"\"\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"// file: publish.yaml [L1-L133] (yaml)\npromo_video_url: \"https://youtu.be/abc\"\n"}"#, "\n"
    );
    let (probs_sl, _) = run_single_detailed("b3_same_len", "same_len.jsonl", tr_same_len_mut);
    assert!(
        probs_sl.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "B3b: same-line-count content mutation on disk must retract duplicate_file_read; got {probs_sl:?}"
    );

    // B3c: Auto-outlined re-read (`// Auto-outlined`) retracts tentative duplicate_file_read!
    let tr_auto_outline = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/headitup"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"docs/marketing-copy.json:L1-L90\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"// file: docs/marketing-copy.json [L1-L90] (json)\n{\"version\":1}\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"docs/marketing-copy.json\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"// file: docs/marketing-copy.json [L1-L332] (json)\n// Auto-outlined docs/marketing-copy.json (332L)\nconst version # [L2-L8]\n"}"#, "\n"
    );
    let (probs_ao, _) = run_single_detailed("b3_auto_ol", "auto_ol.jsonl", tr_auto_outline);
    assert!(
        probs_ao.iter().all(|(c, _, _)| c != "duplicate_file_read"),
        "B3c: auto-outlined re-read must retract tentative duplicate_file_read; got {probs_ao:?}"
    );

    // B3f Negative Gate: Unchanged sub-range re-read (L1-L240 -> L50-L180) MUST STILL FIRE!
    let tr_subrange = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/engine.rs:L1-L240\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"// file: src/engine.rs [L1-L240] (rust)\nfn line1() {}\nfn line50() {}\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/engine.rs:L50-L180\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"// file: src/engine.rs [L50-L180] (rust)\nfn line50() {}\n"}"#, "\n"
    );
    let (probs_sub, _) = run_single_detailed("b3_subrange", "subrange.jsonl", tr_subrange);
    assert!(
        probs_sub.iter().any(|(c, _, n)| c == "duplicate_file_read" && *n == 1),
        "B3f negative gate: unchanged sub-range re-read MUST STILL FIRE duplicate_file_read; got {probs_sub:?}"
    );

    // B3g + B3i: Multi-file > 5KB output where middle target.yaml changed in-place (same 10L) while
    // unchanged pad_before.rs & pad_after.rs STILL fire with conserved extra_turns == 1!
    let pad_a: String = (0..120).map(|i| format!("let a_{i} = \"aaaaaaaaaaaa_{i}\";\n")).collect();
    let pad_b: String = (0..100).map(|i| format!("let b_{i} = \"bbbbbbbbbbbb_{i}\";\n")).collect();
    let out1 = format!(
        "// file: src/pad_a.rs [L1-L120] (rust)\n// idioms: $g=guard\n{pad_a}// file: target.yaml [L1-L10] (yaml)\nurl: \"\"\n// file: src/pad_b.rs [L1-L100] (rust)\n{pad_b}"
    );
    let out2 = format!(
        "// file: src/pad_a.rs [L1-L120] (rust)\n{pad_a}// file: target.yaml [L1-L10] (yaml)\nurl: \"https://changed\"\n// file: src/pad_b.rs [L1-L100] (rust)\n{pad_b}"
    );
    assert!(out1.len() > 5_000 && out2.len() > 5_000);
    let tr_mid = format!(
        "{}\n{}\n{}\n{}\n{}\n",
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"target.yaml\",\"src/pad_a.rs\",\"src/pad_b.rs\"]}"}}]}"#,
        format_args!(r#"{{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"{}"}}"#, json_escape(&out1)),
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"target.yaml\",\"src/pad_a.rs\",\"src/pad_b.rs\"]}"}}]}"#,
        format_args!(r#"{{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"{}"}}"#, json_escape(&out2)),
    );
    let (_, occs_mid) = run_single_detailed("b3_mid_unclipped", "mid.jsonl", &tr_mid);
    let dups_mid: Vec<_> = occs_mid
        .iter()
        .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
        .collect();
    assert!(
        dups_mid.iter().all(|(_, _, f, _, _)| !f.ends_with("target.yaml")),
        "B3i: mutated middle target.yaml (>5KB) must be retracted; got {dups_mid:?}"
    );
    assert_eq!(
        dups_mid.len(),
        2,
        "B3g+B3i: unchanged pad_a.rs (ignoring Tier-B // idioms:) & pad_b.rs MUST STILL fire; got {dups_mid:?}"
    );
    let total_extra: usize = dups_mid.iter().map(|d| d.4).sum();
    assert_eq!(
        total_extra, 1,
        "B3g: retracting first target.yaml must transfer extra_turns=1 to remaining Turn 2 dup; got {dups_mid:?}"
    );

    // B3h Negative Gate: Unhydrated compact `<truncated N bytes>` body MUST NOT falsely retract
    // an unchanged same-span re-read!
    let tr_trunc = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"// file: publish.yaml [L1-L133] (yaml)\napp: headitup\n<truncated 1200 of 4500 bytes from the middle of the output>\nend: true\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"publish.yaml\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"// file: publish.yaml [L1-L133] (yaml)\napp: headitup\nmid: full\nend: true\n"}"#, "\n"
    );
    let (probs_tr, _) = run_single_detailed("b3_trunc_neg", "trunc.jsonl", tr_trunc);
    assert!(
        probs_tr.iter().any(|(c, _, n)| c == "duplicate_file_read" && *n == 1),
        "B3h negative gate: transcript-logger <truncated> body mismatch on same span must NOT retract dup; got {probs_tr:?}"
    );

    // B3j Negative Gate (cursor continuation anti-loophole):
    // Capped at next: L648-L728 -> follow-up L620-L650 (28 overlap lines vs only 3 new lines) MUST STILL FIRE!
    let tr_cursor_abuse = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T07:41:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/mcp.rs:L540-L728\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:11Z","content":"// file: src/mcp.rs [L540-L728] (rust)\nfn x() {}\n// ... [capped at inline limit; next: src/mcp.rs:L648-L728]\n"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T07:41:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"src/mcp.rs:L620-L650\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","created_at":"2026-12-24T07:41:21Z","content":"// file: src/mcp.rs [L620-L650] (rust)\nfn x() {}\n"}"#, "\n"
    );
    let (probs_ca, _) = run_single_detailed("b3_cursor_abuse", "cursor_abuse.jsonl", tr_cursor_abuse);
    assert!(
        probs_ca.iter().any(|(c, _, n)| c == "duplicate_file_read" && *n == 1),
        "B3j negative gate: mostly-redundant L620-L650 (28 overlap vs 3 new) after next:L648-L728 MUST fire dup; got {probs_ca:?}"
    );
}

#[test]
fn step34_b4_timeout_detector_ignores_source_snippets_and_negative_gates() {
    // FP guard: fast failing `aice splice` with `timeoutMillis`/`timeout_ms`/`readTimeout`
    // and even `"timed out"` inside numbered `│` source context preview lines MUST emit 0 cli_command_timeout_bg!
    let splice_err_out = concat!(
        "Command exited with code 2.\n\nCommand output:\n",
        "❌ Error splicing <batch-splice>:\n",
        "ERR app/src/androidTest/E2eTest.kt:124:1 - Ambiguous hunk matched 2 locations\n",
        "Match #1 [L124-L124]:\n",
        "124│         composeRule.onNodeWithTag(\"save\").performClick()\n",
        "125│         composeRule.waitUntil(timeoutMillis = 10_000L) { /* readTimeout / timeout_ms / timed out */ }\n",
        "Hint: add 1-2 surrounding lines around timeoutMillis\n"
    );
    let tr_fp = format!(
        "{{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-24T09:10:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/app\"}}\n\
         {{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-24T09:10:01Z\",\"tool_calls\":[{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"\\\"aice splice << 'EOF'\\n=== E2eTest.kt ===\\n<<<\\na\\n===\\nb\\n>>>\\nEOF\\\"\"}}}}]}}\n\
         {{\"step_index\":2,\"type\":\"GENERIC\",\"status\":\"DONE\",\"exit_code\":2,\"created_at\":\"2026-12-24T09:10:01Z\",\"content\":\"{}\"}}\n",
        json_escape(splice_err_out)
    );
    let (probs_fp, _) = run_single_detailed("b4_splice_fp", "fp.jsonl", &tr_fp);
    assert!(
        probs_fp.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"),
        "B4: splice error preview with timeoutMillis/timed out in │ context must NOT fire cli_command_timeout_bg; got {probs_fp:?}"
    );

    // Adversarial Negative Gates: real timed-out / exit-124 / running-in-background standalone aice commands MUST STILL DETECT!
    let tr_neg = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-24T09:11:00Z","content":"Active Workspaces:\n- /home/u/app"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T09:11:01Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/huge.rs\""}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"ERROR","exit_code":124,"created_at":"2026-12-24T09:11:31Z","content":"Command exited with code 124.\nCommand timed out after 30s"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T09:11:40Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice search foo src/\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":124,"created_at":"2026-12-24T09:12:10Z","content":"Command exited with code 124."}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-24T09:12:20Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read src/other.rs\""}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-24T09:12:25Z","content":"Tool is running in the background\nTask Description: aice read src/other.rs"}"#, "\n"
    );
    let (probs_neg, _) = run_single_detailed("b4_timeout_neg", "neg.jsonl", tr_neg);
    assert!(
        probs_neg.iter().any(|(c, _, n)| c == "cli_command_timeout_bg" && *n == 3),
        "B4 negative gate: real timed out + exit 124 + running in the background must detect 3 cli_command_timeout_bg; got {probs_neg:?}"
    );
}

#[test]
fn step34_schema_v6_invalidates_stale_v5_index_and_persists_v6() {
    let dir = tmp_dir("schema_v6");
    let idx_dir = tmp_dir("schema_v6_idx");
    let tr_src = dir.join("tr_src");
    fs::create_dir_all(&tr_src).unwrap();
    let sess_path = tr_src.join("clean_v6.jsonl");
    fs::write(
        &sess_path,
        "{\"step_index\":0,\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-24T07:40:00Z\",\"content\":\"Active Workspaces:\\n- /home/u/repo\"}\n{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-24T07:40:01Z\",\"tool_calls\":[{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":\"{\\\"path\\\":\\\"/home/u/repo/src/ok.rs\\\"}\"}}]}\n",
    )
    .unwrap();
    let meta = fs::metadata(&sess_path).unwrap();
    let mtime_ns = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let byte_len = meta.len();
    let idx_path = idx_dir.join("transcript_index.v1.jsonl");
    let stale_v5 = format!(
        "{{\"v\":5,\"p\":\"{}\",\"mt\":\"{mtime_ns}\",\"sz\":{byte_len},\"ts\":1798040000000,\"pr\":\"/home/u/repo\",\"ev\":[{{\"fp\":\"pat:cli_command_timeout_bg\",\"ti\":\"Timeout\",\"c\":\"cli_command_timeout_bg\",\"k\":\"silent_pattern\",\"ts\":1798040000000,\"pr\":\"/home/u/repo\",\"pn\":\"repo\",\"f\":\"e24e348c\",\"o\":\"cli_timeout\",\"s\":\"transcript\",\"a\":\"antigravity\",\"v\":null,\"wt\":0,\"et\":1,\"m\":\"stale v5 fp\",\"tr\":[]}}],\"cs\":[],\"an\":null,\"ants\":0}}\n",
        sess_path.display()
    );
    fs::write(&idx_path, stale_v5).unwrap();

    let sources = vec![(TranscriptSource::AntigravityCli, tr_src.clone())];
    let mut cache_v6 = CentralTelemetryCache::default();
    let (idx_n, tot_n, pend_n) =
        backfill_transcripts_from_sources(&mut cache_v6, &idx_path, &sources, 10).expect("backfill v6");
    assert_eq!((idx_n, tot_n, pend_n), (1, 1, 0));
    let rebuilt = fs::read_to_string(&idx_path).unwrap();
    assert!(rebuilt.contains("\"v\":6"), "rebuilt index must emit v:6 schema; got {rebuilt}");
    assert!(!rebuilt.contains("\"v\":5"), "stale v:5 line must be gone; got {rebuilt}");
    assert!(!rebuilt.contains("stale v5 fp"), "stale v:5 FP event must not survive re-index; got {rebuilt}");

    let mut warm = CentralTelemetryCache::default();
    let (w_idx, w_tot, w_pend) =
        backfill_transcripts_from_sources(&mut warm, &idx_path, &sources, 0).expect("warm v6");
    assert_eq!((w_idx, w_tot, w_pend), (1, 1, 0));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&idx_dir);
}

#[test]
fn step34_real_host_901d6202_and_step33_forensic_transcripts_readonly() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let brain = home.join(".gemini/antigravity-cli/brain");
    let replay_host = |uuid: &str| -> Option<(ProbTriples, OccRows)> {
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
        let out = collect_snapshot_details(&snap);
        let _ = fs::remove_dir_all(&dir);
        Some(out)
    };

    // 1. Real host 901d6202 (v0.9.66 rollout ts = 1798043605260):
    //    ALL 4 post-v0.9.66 pat:duplicate_file_read FPs MUST drop to 0!
    //    Negative gate: genuine pre-compaction duplicate reads (Turns 48/49/51/75) MUST STILL FIRE!
    if let Some((probs, occs)) = replay_host("901d6202-778b-44f9-bed6-dfd35e4640a1") {
        const V0966_ROLLOUT_MS: u64 = 1_798_043_605_260;
        let post_dups: Vec<_> = occs
            .iter()
            .filter(|(c, ts, _, _, _)| c == "duplicate_file_read" && *ts >= V0966_ROLLOUT_MS)
            .collect();
        assert!(
            post_dups.is_empty(),
            "901d6202 must have 0 post-v0.9.66 duplicate_file_read FPs (T337/T340/T341/T350); got {post_dups:?}"
        );
        assert!(
            probs.iter().all(|(c, _, _)| c != "uncached_input_spike"),
            "901d6202 must keep 0 uncached_input_spike; got {probs:?}"
        );
        let pre_dups: Vec<_> = occs
            .iter()
            .filter(|(c, ts, _, _, _)| c == "duplicate_file_read" && *ts < V0966_ROLLOUT_MS)
            .collect();
        assert!(
            !pre_dups.is_empty(),
            "901d6202 negative gate: pre-compaction genuine duplicate reads (T48/49/51/75) must STILL fire; got {occs:?}"
        );
    }

    // 2. Step 33 forensic transcripts regression & negative-gate verification:
    if let Some((_, occs)) = replay_host("8ed437cd-e9df-49cb-b893-2be5e4f26c7c") {
        let dups: Vec<_> = occs
            .iter()
            .filter(|(c, _, _, _, _)| c == "duplicate_file_read")
            .collect();
        assert_eq!(
            dups.len(),
            1,
            "8ed437cd must keep exactly 1 genuine Turn 18 play.rs duplicate_file_read; got {dups:?}"
        );
        assert!(dups[0].2.ends_with("play.rs"), "got {dups:?}");
    }
    if let Some((probs, occs)) = replay_host("137fce8f-1447-466f-a404-72512cfd39ec") {
        assert!(
            probs.iter().all(|(c, _, _)| c != "duplicate_file_read"),
            "137fce8f must keep 0 duplicate_file_read; got {probs:?} occs={:?}",
            occs.iter().filter(|(c, _, _, _, _)| c == "duplicate_file_read").collect::<Vec<_>>()
        );
    }
    if let Some((probs, _)) = replay_host("491da42f-7b72-45df-bf6a-d451cf92cece") {
        assert!(
            probs.iter().any(|(c, _, _)| c == "post_splice_reread_or_resplice"),
            "491da42f negative gate: genuine back-to-back re-splice MUST STILL FIRE; got {probs:?}"
        );
    }
    // 3. Real host e24e348c (trail-and-warranty-killer, steps 129 & 130 `timeoutMillis` in Ambiguous hunk):
    //    MUST emit 0 pat:cli_command_timeout_bg false positives!
    if let Some((probs, occs)) = replay_host("e24e348c-0d98-4c21-989d-0f1ec6fd9063") {
        assert!(
            probs.iter().all(|(c, _, _)| c != "cli_command_timeout_bg"),
            "e24e348c must emit 0 cli_command_timeout_bg FPs (timeoutMillis in Ambiguous hunk preview); got {probs:?} occs={:?}",
            occs.iter().filter(|(c, _, _, _, _)| c == "cli_command_timeout_bg").collect::<Vec<_>>()
        );
    }
}
