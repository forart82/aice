use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    BulkSolveScope, CentralTelemetryCache, GainQuery, ProblemFilter, ProblemQueryExtra,
    ProblemQueryOptions, SharedTelemetryCache, StatsFilterExt, TelemetryEvent,
    build_central_stats_json, build_central_stats_json_filtered_ext, build_gain_report,
    build_gain_report_filtered_ext, bulk_solve_problems_before_version,
    bulk_solve_problems_before_version_scoped, get_project_detail_filtered,
    is_expected_bypass_reason, list_projects, list_projects_filtered,
    load_central_problems_snapshot, preview_bulk_solve_scoped, query_problems,
    query_problems_filtered, query_problems_with_options,
};
use aice_telemetry::economics::compute_project_systemic_economics;
use aice_telemetry::env::is_ephemeral_path;
use aice_telemetry::error_norm::fingerprint_error;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step30_tel_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn step30_02_zero_fabrication_ledger_and_detector_precision_guards() {
    let dir = fresh_dir("zero_fab_ledger");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let ts = 1_798_000_000_000u64;

    // Ledger rows exercising EVERY old false-positive & fabrication source:
    // 1. MCP spill (ac=9500 > 8800): MUST emit extra_turns=0, wasted_tokens=0 (not a1-2200 or +1t!)
    // 2. CLI spill (ac=10200 > 9600): MUST emit extra_turns=0, wasted_tokens=0
    // 3. v0.9.62 normal sliced read header (+19 tok overhead, rn=400, a1=419): MUST NOT fire sliced_read_framing_bloat
    // 4. Genuine heavy sliced read framing bloat (+80 tok > 50 AND > 10% of rn=400): MUST fire with wasted=80, extra_turns=0
    // 5. Search mode bloat (sm=1, <directory>, a1=120, n1=16): MUST NOT fire silent_token_bloat
    // 6. Sentinel <multi-context> bloat: MUST NOT fire silent_token_bloat
    // 7. Same-turn parallel chunked reads (16ms & 44ms apart): MUST NOT fire chunked_full_file_split
    // 8. Genuine sequential chunked split (3000ms apart, wasted=80 >= 50): MUST fire with extra_turns=0, wasted=80
    // 9. Post-splice on .md doc (5s later) & 45s TDD re-splice on .rs: MUST NOT fire post_splice_*
    // 10. Post-splice on .rs 8s later: MUST fire with extra_turns=0, wasted_tokens=0
    let gains = [
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/big.rs","o":"context","s":"mcp","a":"antigravity","nc":20000,"ac":9500,"n1":5000,"a1":2600,"n2":5000,"a2":2600,"rn":5000,"rs":2400,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/big_cli.rs","o":"read","s":"cli","a":"antigravity","nc":20000,"ac":10200,"n1":5000,"a1":2700,"n2":5000,"a2":2700,"rn":5000,"rs":2300,"v":"0.9.62"}}"#, ts + 1_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/clean_slice.rs","o":"read","s":"mcp","a":"antigravity","nc":4000,"ac":1680,"n1":1000,"a1":419,"n2":1000,"a2":419,"rn":400,"rs":-19,"v":"0.9.62"}}"#, ts + 2_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/bloated_slice.rs","o":"read","s":"mcp","a":"antigravity","nc":4000,"ac":1920,"n1":1000,"a1":480,"n2":1000,"a2":480,"rn":400,"rs":-80,"v":"0.9.60"}}"#, ts + 3_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"<directory>","o":"context","s":"mcp","a":"antigravity","sm":1,"nc":64,"ac":480,"n1":16,"a1":120,"n2":16,"a2":120,"rn":16,"rs":-104,"v":"0.9.62"}}"#, ts + 4_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"<multi-context>","o":"context","s":"mcp","a":"antigravity","nc":400,"ac":900,"n1":100,"a1":225,"n2":100,"a2":225,"rn":100,"rs":-125,"v":"0.9.62"}}"#, ts + 5_000),
        // Same-turn parallel reads (16ms & 44ms apart) -> MUST NOT fire chunked_full_file_split
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/par.sh","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":160,"n2":250,"a2":160,"h":"hpar","v":"0.9.62"}}"#, ts + 10_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/par.sh","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":160,"n2":250,"a2":160,"h":"hpar","v":"0.9.62"}}"#, ts + 10_016),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/par.sh","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":160,"n2":250,"a2":160,"h":"hpar","v":"0.9.62"}}"#, ts + 10_044),
        // Genuine sequential chunked split (3000ms apart, wasted=80 >= 50)
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/seq.rs","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":170,"n2":250,"a2":170,"h":"hseq","v":"0.9.62"}}"#, ts + 20_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/seq.rs","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":160,"n2":250,"a2":160,"h":"hseq","v":"0.9.62"}}"#, ts + 23_000),
        // Non-code .md doc splice + re-read 5s later -> MUST NOT fire
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"README.md","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 30_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"README.md","o":"read","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 35_000),
        // Normal 45s TDD iteration on .rs (> 15s) -> MUST NOT fire
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/tdd.rs","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 40_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/tdd.rs","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 85_000),
        // Immediate 8s post-splice re-read on .rs -> MUST fire with extra_turns=0, wasted_tokens=0
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/immediate.rs","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 100_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/immediate.rs","o":"read","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"v":"0.9.62"}}"#, ts + 108_000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();

    // Errors:
    // 1. Benign server/discover probe -> MUST be filtered out of Open Problems!
    // 2. Historical bogus read selector error with unsent full-file wastedInputTokens=59722 -> MUST be capped to 0!
    // 3. Two residual ERR <path>:<line> singletons with different paths/lines -> MUST cluster into 1 problem, extra_turns=0!
    let errs = [
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","filePath":"<mcp>","operation":"mcp","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.62","wastedInputTokens":10,"errorMessage":"Method not found: server/discover"}}"#),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","filePath":"src/GLBatch.ts","operation":"read","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.61","wastedInputTokens":59722,"errorMessage":"Symbol 'L1350-L2366:outline' not found"}}"#, ts + 100),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","filePath":"src/a.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.62","wastedInputTokens":120,"errorMessage":"ERR src/a.rs:42:3 - custom engine constraint violated"}}"#, ts + 200),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","filePath":"src/b.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.62","wastedInputTokens":110,"errorMessage":"ERR src/other/b.rs:99:12 - custom engine constraint violated"}}"#, ts + 300),
    ];
    fs::write(dir.join("errors.jsonl"), format!("{}\n", errs.join("\n"))).unwrap();

    // Routing:
    // - shell_read_passthrough -> MUST NOT fire hook_fallback_spike
    // - heredoc targets <EOF, <PY -> MUST be skipped
    // - real unknown fallback -> fires hook_fallback_spike with extra_turns=0, wasted_tokens=0
    let routing = [
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"agy","tool":"run_command","target":"<EOF","routing":"fallback","reason":"shell_read_passthrough","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","agent":"agy","tool":"run_command","target":"<PY","routing":"fallback","reason":"shell_read_passthrough","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, ts + 10),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","agent":"agy","tool":"run_command","target":"<EOF","routing":"fallback","reason":"hook_timeout","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, ts + 20),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","agent":"agy","tool":"read_file","target":"src/x.rs","routing":"fallback","reason":"hook_timeout","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, ts + 30),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/app","projectName":"app","agent":"agy","tool":"read_file","target":"src/y.rs","routing":"fallback","reason":"hook_timeout","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, ts + 40),
    ];
    fs::write(dir.join("routing.jsonl"), format!("{}\n", routing.join("\n"))).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });

    // ZERO ledger-only problem may EVER fabricate extra_turns > 0!
    for p in &list.problems {
        assert_eq!(
            p.extra_turns_est, 0,
            "ledger-only problem {} must have extra_turns_est == 0, got {}",
            p.fingerprint, p.extra_turns_est
        );
    }

    // Verify benign server/discover excluded
    assert!(
        !list.problems.iter().any(|p| p.category == "MCP client capability probe"),
        "server/discover probe must be filtered out of Open Problems"
    );

    // Verify historical bogus 59,722 read-selector error capped to 0
    let sym_err = list.problems.iter().find(|p| p.category.contains("Symbol not found")).expect("symbol error");
    assert_eq!(sym_err.wasted_tokens, 0, "bogus 59,722 unread file error must be capped to 0");

    // Verify residual ERR <path>:<line> singletons cluster into 1 problem
    let resid: Vec<_> = list.problems.iter().filter(|p| p.category == "AICE execution / tool error").collect();
    assert_eq!(resid.len(), 1, "ERR <path>:<line> variants must cluster cleanly, got {:?}", resid.iter().map(|p| &p.title).collect::<Vec<_>>());
    assert_eq!(resid[0].occurrences, 2);

    // Verify spills have 0 wasted_tokens and 0 extra_turns
    let mcp_spill = list.problems.iter().find(|p| p.category == "mcp_output_spill").expect("mcp spill");
    assert_eq!(mcp_spill.wasted_tokens, 0);
    let cli_spill = list.problems.iter().find(|p| p.category == "cli_output_spill").expect("cli spill");
    assert_eq!(cli_spill.wasted_tokens, 0);

    // Verify sliced_read_framing_bloat ONLY flagged the +80t row, NOT the normal +19t row
    let slice_bloat = list.problems.iter().find(|p| p.category == "sliced_read_framing_bloat").expect("slice bloat");
    assert_eq!(slice_bloat.occurrences, 1);
    assert_eq!(slice_bloat.wasted_tokens, 80);

    // Verify silent_token_bloat ignored search-mode <directory> & <multi-context>
    assert!(
        !list.problems.iter().any(|p| p.category == "silent_token_bloat"),
        "search mode and sentinel paths must NOT trigger silent_token_bloat"
    );

    // Verify chunked_full_file_split ignored 16ms/44ms parallel reads and caught 3000ms sequential split
    let split = list.problems.iter().find(|p| p.category == "chunked_full_file_split").expect("chunked split");
    assert_eq!(split.occurrences, 1);
    assert_eq!(split.wasted_tokens, 80);

    // Verify post_splice_* ignored README.md and 45s TDD edit, caught only 8s .rs immediate re-read with 0 wasted
    let ps: Vec<_> = list.problems.iter().filter(|p| p.category == "post_splice_reread_or_resplice").collect();
    assert_eq!(ps.len(), 1);
    assert_eq!(ps[0].occurrences, 1);
    assert_eq!(ps[0].wasted_tokens, 0);

    // Verify hook_fallback_spike ignored shell_read_passthrough & heredoc <EOF target
    let fb: Vec<_> = list.problems.iter().filter(|p| p.category == "hook_fallback_spike").collect();
    assert_eq!(fb.len(), 1);
    assert_eq!(fb[0].fingerprint, "pat:hook_fallback_spike:hook_timeout");
    assert_eq!(fb[0].occurrences, 2, "<EOF target must be skipped");

    let (fp1, _, t1) = fingerprint_error("splice", "ERR src/foo.rs:10:5 - widget broken");
    let (fp2, _, _) = fingerprint_error("splice", "ERR crates/x/src/bar.rs:88:1 - widget broken");
    assert_eq!(fp1, fp2, "ERR <path>:<line>:<col> errors with same reason must share fingerprint");
    assert!(!t1.contains("src/foo.rs:10:5"), "clean error title should strip raw path:line noise: {t1}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_02_transcript_detectors_zero_false_positives_and_exact_turn_dedup() {
    let dir = fresh_dir("tr_precision");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Session 1: ALL the live 2026-12-22 transcript false positives that MUST produce ZERO alerts:
    // - Idle/sleep cache TTL expiry after 10 min gap (600s >= 180s) -> 0 uncached_input_spike
    // - Early-turn context growth (prev_total=35194, cur cache_read=35192 = 99.994% retention) -> 0 uncached_input_spike
    // - Intervening USER_INPUT reset before cache miss -> 0 uncached_input_spike
    // - Disjoint MCP `lines` slices ("1-80", "81-160") & different `symbol`s & `search` -> 0 duplicate_file_read
    // - Native `read_file` with disjoint `StartLine`/`EndLine` -> 0 duplicate_file_read
    // - CLI `:outline` then full read, or read -> edit -> re-read -> 0 duplicate_file_read
    // - Same-turn `aice_read` + compound `bash -n src/s.sh && awk '{print $1}' /proc/swaps` -> 0 aice_to_native_reread
    // - Exit-0 9s `aice search` & `aice gain --json` -> 0 cli_command_timeout_bg
    // - 4 consecutive AICE read turns (< 5) -> 0 consecutive_read_streak
    // - High-turn session -> NEVER emits pat:session_anomaly into Open Problems!
    let clean_aice = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-22T10:00:00Z","content":"Active Workspaces:\n- /home/u/repo"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:00:01Z","input_tokens":35194,"cache_read_tokens":0,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/lib.rs\",\"lines\":\"1-80\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:00:02Z","content":"// file: src/lib.rs"}"#, "\n",
        // Early-turn growth: 35192/35194 = 99.994% retention, input_tokens=15123 -> MUST NOT fire uncached_input_spike!
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:00:10Z","input_tokens":15123,"cache_read_tokens":35192,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/lib.rs\",\"lines\":\"81-160\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:00:11Z","content":"// file: src/lib.rs"}"#, "\n",
        // 10-minute idle sleep TTL expiry (600s >= 180s) -> MUST NOT fire uncached_input_spike!
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:15Z","input_tokens":60000,"cache_read_tokens":0,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/lib.rs\",\"symbol\":\"alpha\"}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:16Z","content":"// file: src/lib.rs"}"#, "\n",
        // Different symbol + CLI :outline + exit-0 slow aice gain -> MUST NOT fire duplicate_file_read or cli_command_timeout_bg!
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:20Z","input_tokens":1000,"cache_read_tokens":60000,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/lib.rs\",\"symbol\":\"beta\"}"}},{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/repo/src/mod.rs:outline\""}},{"name":"run_command","args":{"CommandLine":"\"aice gain --json\""}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:21Z","content":"ok"}"#, "\n",
        r#"{"step_index":9,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:21Z","content":"// outline"}"#, "\n",
        r#"{"step_index":10,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:30Z","content":"Created At: 2026-12-22T10:10:20Z\nCompleted At: 2026-12-22T10:10:30Z\nCommand exited with code 0.\n{}"}"#, "\n",
        // Intervening USER_INPUT reset before cache miss -> MUST NOT fire uncached_input_spike!
        r#"{"step_index":11,"type":"USER_INPUT","created_at":"2026-12-22T10:10:32Z","content":"continue"}"#, "\n",
        // Edit src/lib.rs (invalidates seen_reads!) + same-turn compound bash -n & awk
        r#"{"step_index":12,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:35Z","input_tokens":45000,"cache_read_tokens":0,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{\"filePath\":\"/home/u/repo/src/lib.rs\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/s.sh\"}"}},{"name":"run_command","args":{"CommandLine":"\"bash -n /home/u/repo/src/s.sh && awk '{print $1}' /proc/swaps\""}}]}"#, "\n",
        r#"{"step_index":13,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:36Z","content":"OK"}"#, "\n",
        r#"{"step_index":14,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:36Z","content":"// file: src/s.sh"}"#, "\n",
        r#"{"step_index":15,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:36Z","content":"ok"}"#, "\n",
        // Verify with cargo test between splice and subsequent read (normal TDD cycle -> clears pending_splice)
        r#"{"step_index":16,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:38Z","input_tokens":500,"cache_read_tokens":45000,"output_tokens":100,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"cargo test\""}}]}"#, "\n",
        r#"{"step_index":17,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T10:10:39Z","content":"test result: ok"}"#, "\n",
        // Read src/lib.rs again AFTER edit (invalidated!) + native disjoint StartLine/EndLine + aice search on directory -> 0 duplicate_file_read!
        r#"{"step_index":18,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:40Z","input_tokens":500,"cache_read_tokens":45000,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/repo/src/lib.rs\",\"lines\":\"1-80\"}"}},{"name":"read_file","args":{"Path":"/home/u/repo/src/view.rs","StartLine":1,"EndLine":50}},{"name":"run_command","args":{"CommandLine":"\"aice search /api/stats /home/u/repo\""}}]}"#, "\n",
        r#"{"step_index":19,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T10:10:45Z","input_tokens":500,"cache_read_tokens":45000,"output_tokens":100,"tool_calls":[{"name":"read_file","args":{"Path":"/home/u/repo/src/view.rs","StartLine":51,"EndLine":100}},{"name":"run_command","args":{"CommandLine":"\"aice search /api/stats /home/u/repo\""}}]}"#, "\n"
    );
    fs::write(tr.join("clean_s30.jsonl"), clean_aice).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert!(
        list.problems.is_empty(),
        "clean session with sleep TTL, early-turn growth, disjoint slices, post-edit reread, exit-0 gain, same-turn compound cmd must emit 0 alerts; got: {:?}",
        list.problems.iter().map(|p| (&p.category, p.occurrences, p.wasted_tokens, p.extra_turns_est)).collect::<Vec<_>>()
    );

    // Session 2: Genuine problems MUST fire with wasted_tokens == 0 and deduped extra_turns!
    // - True cache retention drop (<180s after AICE turn, no reset, cache_read 10000 < 0.75 * 50000)
    // - True 5-turn consecutive AICE-only read streak
    // - True backgrounded standalone aice read (with follow-up turn -> extra_turns == 1, wasted == 0)
    // - True hook denial followed by `aice --help` at turn +1 (hook_forced_help_turn) vs failed `--lines` (hallucinated_cli_flag)
    let real_issues = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-22T11:00:00Z","content":"Active Workspaces:\n- /home/u/real"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:01Z","input_tokens":10000,"cache_read_tokens":40000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/real/src/a.rs\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T11:00:02Z","content":"// file: src/a.rs"}"#, "\n",
        // Turn 2: real cache retention drop (cache 10000 < 0.75 * 50000 = 37500) within 10s!
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:11Z","input_tokens":42000,"cache_read_tokens":10000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/real/src/b.rs\"}"}}]}"#, "\n",
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:15Z","input_tokens":1000,"cache_read_tokens":50000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/real/src/c.rs\"}"}}]}"#, "\n",
        r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:20Z","input_tokens":1000,"cache_read_tokens":51000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/real/src/d.rs\"}"}}]}"#, "\n",
        r#"{"step_index":6,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:25Z","input_tokens":1000,"cache_read_tokens":52000,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/real/src/e.rs\"}"}}]}"#, "\n",
        // Turn 6: hook denial -> Turn 7: aice --help -> Turn 8: failed hallucinated --lines -> Turn 9: bg standalone aice read -> Turn 10: followup
        r#"{"step_index":7,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:30Z","tool_calls":[{"name":"read_file","args":{"Path":"/home/u/real/src/f.rs"}}]}"#, "\n",
        r#"{"step_index":8,"type":"GENERIC","status":"ERROR","error":"tool call denied by pre-tool hook","created_at":"2026-12-22T11:00:31Z","content":"denied"}"#, "\n",
        r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:35Z","input_tokens":15000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice --help\""}}]}"#, "\n",
        r#"{"step_index":10,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T11:00:36Z","content":"usage"}"#, "\n",
        r#"{"step_index":11,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:40Z","input_tokens":15000,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/real/src/f.rs --lines 1-10\""}}]}"#, "\n",
        r#"{"step_index":12,"type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-22T11:00:41Z","content":"unknown option '--lines'"}"#, "\n",
        r#"{"step_index":13,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:45Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/real/src/big.rs\""}}]}"#, "\n",
        r#"{"step_index":14,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-22T11:00:50Z","content":"Tool is running as a background task\nTask Description: aice read /home/u/real/src/big.rs"}"#, "\n",
        r#"{"step_index":15,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T11:00:55Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{\"filePath\":\"/home/u/real/src/a.rs\"}"}}]}"#, "\n"
    );
    fs::write(tr.join("real_issues.jsonl"), real_issues).unwrap();

    let snap2 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list2 = query_problems(&snap2, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let by_cat = |c: &str| list2.problems.iter().find(|p| p.category == c);

    // pat:session_anomaly MUST NEVER appear in Open Problems!
    assert!(by_cat("session_anomaly").is_none(), "pat:session_anomaly must NEVER be emitted into Open Problems");

    let spike = by_cat("uncached_input_spike").expect("true cache retention drop must fire");
    assert_eq!(spike.wasted_tokens, 0, "uncached_input_spike must have wasted_tokens == 0");

    let streak = by_cat("consecutive_read_streak").expect("5 consecutive AICE read turns must fire");
    assert_eq!(streak.wasted_tokens, 0, "consecutive_read_streak must have wasted_tokens == 0");

    let help = by_cat("hook_forced_help_turn").expect("aice --help after denial must fire");
    assert_eq!(help.occurrences, 1, "hallucinated --lines must NOT inflate hook_forced_help_turn");
    assert_eq!(help.wasted_tokens, 0);

    let hall = by_cat("hallucinated_cli_flag").expect("failed --lines must fire hallucinated_cli_flag");
    assert_eq!(hall.occurrences, 1);
    assert_eq!(hall.wasted_tokens, 0);

    let bg = by_cat("cli_command_timeout_bg").expect("true backgrounded standalone aice read must fire");
    assert_eq!(bg.occurrences, 1);
    assert_eq!(bg.wasted_tokens, 0);
    assert_eq!(bg.extra_turns_est, 1, "observed follow-up turn -> extra_turns == 1");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_02_exact_additive_economics_project_rollup_and_routing_truth() {
    let dir = fresh_dir("econ_additive");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let t0 = 1_798_000_000_000u64;

    // Multi-project ledger with:
    // - Two projects (alpha, beta) with overlapping timestamps (tests cross-project isolation!)
    // - Write with write-wire (nw=300, aw=280, a1=15 -> raice=295, rs=+5)
    // - Exact break-even rs == 0 call (rn=200, a1=200 -> neutral, NOT losing AND NOT winning!)
    // - Historical truncated read (fl=["truncated"], rn=4712, a1=2562 -> credited rn capped to 2562, rs=0!)
    // - Multi-file <multi-context> read (0 fake turns saved!)
    // - Outline (2400 tok < 12000) -> slice (0 fake turns saved!) vs huge outline (15000 >= 12000) -> slice (+1 turn!)
    // - Two disjoint slices of same file within 90s (rn=200 vs rn=300 -> NOT repeatReadCalls!)
    // - Two identical reads of same file within 90s (rn=200, a1=150 twice -> 1 repeatReadCalls!)
    // - Unmatched splice error with wastedInputTokens=80
    let gains = [
        // Alpha: winning read, write-wire splice, truncated read, break-even read, multi-context, 2400-tok outline+slice
        format!(r#"{{"t":{},"r":"/home/u/alpha","p":"alpha","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":8000,"ac":2000,"n1":2000,"a1":500,"n2":2000,"a2":500,"rn":2000,"rs":1500,"v":"0.9.62"}}"#, t0),
        format!(r#"{{"t":{},"r":"/home/u/alpha","p":"alpha","f":"src/a.rs","o":"splice","s":"mcp","a":"agy","nc":1200,"ac":60,"n1":300,"a1":15,"n2":300,"a2":15,"nw":300,"aw":280,"v":"0.9.62"}}"#, t0 + 20_000),
        format!(r#"{{"t":{},"r":"/home/u/alpha","p":"alpha","f":"SPEC.md","o":"read","s":"mcp","a":"agy","nc":18848,"ac":10248,"n1":4712,"a1":2562,"n2":4712,"a2":2562,"rn":4712,"rs":2150,"fl":["truncated","spill_tip"],"v":"0.9.62"}}"#, t0 + 40_000),
        format!(r#"{{"t":{},"r":"/home/u/alpha","p":"alpha","f":"src/eq.rs","o":"read","s":"mcp","a":"agy","nc":800,"ac":800,"n1":200,"a1":200,"n2":200,"a2":200,"rn":200,"rs":0,"v":"0.9.62"}}"#, t0 + 60_000),
        format!(r#"{{"t":{},"r":"/home/u/alpha","p":"alpha","f":"<multi-context>","mf":["src/x.rs","src/y.rs"],"o":"context","s":"mcp","a":"agy","nc":1600,"ac":800,"n1":400,"a1":200,"n2":400,"a2":200,"rn":400,"rs":200,"v":"0.9.62"}}"#, t0 + 80_000),
        // Beta interleaved at t0 + 5_000 and t0 + 25_000 (same relative file src/a.rs! Must NOT collide with alpha!)
        format!(r#"{{"t":{},"r":"/home/u/beta","p":"beta","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":800,"n1":1000,"a1":200,"n2":1000,"a2":200,"rn":200,"rs":0,"v":"0.9.62"}}"#, t0 + 5_000),
        format!(r#"{{"t":{},"r":"/home/u/beta","p":"beta","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1200,"n1":1000,"a1":280,"n2":1000,"a2":280,"rn":300,"rs":20,"v":"0.9.62"}}"#, t0 + 25_000),
        // Beta identical repeat read (same op, rn=300, a1=280 within 90s)
        format!(r#"{{"t":{},"r":"/home/u/beta","p":"beta","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1200,"n1":1000,"a1":280,"n2":1000,"a2":280,"rn":300,"rs":20,"v":"0.9.62"}}"#, t0 + 45_000),
        // Beta huge outline (15000 >= 12000) -> targeted slice (+1 eliminated followup turn!)
        format!(r#"{{"t":{},"r":"/home/u/beta","p":"beta","f":"src/huge.rs","o":"outline","s":"mcp","a":"agy","nc":60000,"ac":2000,"n1":15000,"a1":500,"n2":15000,"a2":500,"rn":15000,"rs":14500,"v":"0.9.62"}}"#, t0 + 2_000_000),
        format!(r#"{{"t":{},"r":"/home/u/beta","p":"beta","f":"src/huge.rs","o":"read","s":"mcp","a":"agy","nc":60000,"ac":1200,"n1":15000,"a1":300,"n2":15000,"a2":300,"rn":400,"rs":100,"v":"0.9.62"}}"#, t0 + 2_020_000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    let errs = format!(
        r#"{{"timestamp":{},"projectRoot":"/home/u/alpha","projectName":"alpha","filePath":"src/err.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.62","wastedInputTokens":80,"errorMessage":"Hunk search block not found"}}"#,
        t0 + 100_000
    );
    fs::write(dir.join("errors.jsonl"), format!("{errs}\n")).unwrap();

    // Routing starts AFTER t0 + 50_000 (tests time-window alignment!)
    // Includes 10 expected bypasses (disabled_project, multimodal_or_binary, shell_read_passthrough) + 1 actionable (cross_repo_read)
    let mut r_lines = Vec::new();
    for i in 0..8u64 {
        r_lines.push(format!(r#"{{"timestamp":{},"projectRoot":"/home/u/alpha","projectName":"alpha","agent":"agy","tool":"read_file","target":"a.rs","routing":"fallback","reason":"disabled_project","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, t0 + 55_000 + i));
    }
    r_lines.push(format!(r#"{{"timestamp":{},"projectRoot":"/home/u/alpha","projectName":"alpha","agent":"agy","tool":"read_file","target":"img.png","routing":"fallback","reason":"multimodal_or_binary","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, t0 + 56_000));
    r_lines.push(format!(r#"{{"timestamp":{},"projectRoot":"/home/u/alpha","projectName":"alpha","agent":"agy","tool":"run_command","target":"a.rs","routing":"fallback","reason":"shell_read_passthrough","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, t0 + 56_010));
    r_lines.push(format!(r#"{{"timestamp":{},"projectRoot":"/home/u/alpha","projectName":"alpha","agent":"agy","tool":"read_file","target":"other.rs","routing":"fallback","reason":"cross_repo_read","voluntary":false,"surface":"hook","aiceVersion":"0.9.62"}}"#, t0 + 56_020));
    fs::write(dir.join("routing.jsonl"), format!("{}\n", r_lines.join("\n"))).unwrap();

    let report = build_gain_report(&GainQuery {
        project: None,
        unique: false,
        telemetry_path: Some(dir.join("gains.jsonl")),
        drop_ephemeral: false,
    });

    // 1. EXACT 1:1 token equations (ZERO diff!)
    assert_eq!(
        report.total_realistic_native_cl100k as isize - report.aice_cl100k as isize,
        report.total_realistic_saved_cl100k,
        "realisticNative - realisticAice MUST equal realisticSaved to the exact token"
    );
    assert_eq!(
        report.total_realistic_saved_cl100k - report.economics.total_systemic_tax_cl100k as isize,
        report.economics.net_end_to_end_saved_cl100k,
        "realisticSaved - systemicTax MUST equal netEndToEndSaved to the exact token"
    );
    let cmd_rnat: usize = report.economics.by_command.iter().map(|b| b.realistic_native_cl100k).sum();
    let cmd_aice: usize = report.economics.by_command.iter().map(|b| b.aice_cl100k).sum();
    let cmd_net: isize = report.economics.by_command.iter().map(|b| b.net_delta_cl100k).sum();
    assert_eq!(cmd_rnat, report.total_realistic_native_cl100k, "sum(byCommand.realisticNative) == global");
    assert_eq!(cmd_aice, report.aice_cl100k, "sum(byCommand.aiceCl100k) == global.aiceCl100k");
    assert_eq!(cmd_net, report.total_realistic_saved_cl100k, "sum(byCommand.netDelta) == global.realisticSaved");

    // 2. EXACT SUM(projects) == GLOBAL (ZERO diff!)
    let sum_proj_net: isize = report.projects.iter().map(|p| p.economics.net_end_to_end_saved_cl100k).sum();
    let sum_proj_tax: usize = report.projects.iter().map(|p| p.economics.total_systemic_tax_cl100k).sum();
    let sum_proj_rnat: usize = report.projects.iter().map(|p| p.economics.realistic_native_cl100k).sum();
    let sum_proj_rsav: isize = report.projects.iter().map(|p| p.economics.realistic_saved_cl100k).sum();
    assert_eq!(sum_proj_net, report.economics.net_end_to_end_saved_cl100k, "SUM(projects.netEndToEndSaved) == global");
    assert_eq!(sum_proj_tax, report.economics.total_systemic_tax_cl100k, "SUM(projects.systemicTax) == global");
    assert_eq!(sum_proj_rnat, report.total_realistic_native_cl100k, "SUM(projects.realisticNative) == global");
    assert_eq!(sum_proj_rsav, report.total_realistic_saved_cl100k, "SUM(projects.realisticSaved) == global");

    // 3. Truncated SPEC.md row booked 0 fake savings (rn capped from 4712 to 2562!)
    // Total realistic native = alpha(2000 + 300 + 2562 + 200 + 400 = 5462) + beta(200 + 300 + 300 + 15000 + 400 = 16200) = 21662
    assert_eq!(report.total_realistic_native_cl100k, 21_662);

    // 4. Break-even rs == 0 is NOT losing and NOT overhead!
    assert_eq!(report.overhead_operations, 0, "rs == 0 rows must NOT count as overheadOperations");
    assert_eq!(report.economics.honest_distribution.losing_calls_count, 0, "rs == 0 rows must NOT count as losingCallsCount");

    // 5. Repeat read tracker only counts true identical repeats (beta's 2 identical rn=300/a1=280 reads = 1, NOT disjoint slices!)
    assert_eq!(report.repeat_read_calls, 1, "only identical (file, op, rn, a1) repeat counts");

    // 6. <multi-context> credits 0 fake turns; only huge >=12000 outline->slice credits +1
    assert_eq!(report.economics.eliminated_followup_read_turns, 1);

    // 7. Error penalty is 1x wasted_input (80), NOT 2x (160) or 8x!
    assert_eq!(report.economics.wasted_retry_output_tokens_cl100k, 80);

    // 8. Routing headline fallback_ops is ONLY actionable (1 cross_repo_read), NOT the 10 expected bypasses!
    assert_eq!(report.routing_stats.fallback_ops, 1, "headline fallback_ops must count ONLY actionable fallbacks");

    // 9. Verdict unity: majority-losing outlier-skewed dataset MUST NEVER emit TOKEN-REDUCING!
    let mut skewed_evs = Vec::new();
    skewed_evs.push(TelemetryEvent::from_json_line(
        &format!(r#"{{"t":{t0},"r":"/home/u/skew","p":"skew","f":"src/big.rs","o":"read","s":"mcp","a":"agy","nc":200000,"ac":4000,"n1":50000,"a1":1000,"n2":50000,"a2":1000,"rn":50000,"rs":49000,"v":"0.9.62"}}"#)
    ).unwrap());
    for i in 1..10u64 {
        skewed_evs.push(TelemetryEvent::from_json_line(
            &format!(r#"{{"t":{},"r":"/home/u/skew","p":"skew","f":"src/s{i}.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":500,"n1":1000,"a1":125,"n2":1000,"a2":125,"rn":100,"rs":-25,"v":"0.9.62"}}"#, t0 + i * 1000)
        ).unwrap());
    }
    let skewed_econ = compute_project_systemic_economics(&skewed_evs, &[]);
    assert!(skewed_econ.net_end_to_end_saved_cl100k > 0);
    assert!(skewed_econ.honest_distribution.losing_calls_pct >= 50.0);
    assert_eq!(
        skewed_econ.end_to_end_verdict,
        "OUTLIER-SKEWED (MAJORITY LOSING)",
        "majority-losing positive aggregate MUST NEVER emit TOKEN-REDUCING"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_02_project_rollup_version_inference_and_safe_bulk_solve() {
    let dir = fresh_dir("rollup_ver_bulk");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    let t_legacy = 1_795_000_000_000u64;
    let t_v61 = 1_797_900_000_000u64;
    let t_v62 = 1_798_000_000_000u64;

    // Sub-crates under /home/u/dev/aice + node_modules + fixtures + bare /home/u
    let gains = [
        format!(r#"{{"t":{t_legacy},"r":"/home/u/dev/aice","p":"aice","f":"src/main.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750}}"#),
        format!(r#"{{"t":{t_v61},"r":"/home/u/dev/aice/crates/aice-telemetry","p":"aice-telemetry","f":"src/lib.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.61"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/dev/aice/crates/aice-ast-engine","p":"aice-ast-engine","f":"src/lib.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/dev/ovh","p":"ovh","f":"index.html","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/dev/ovh/site","p":"site","f":"app.js","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/dev/app/node_modules/playwright","p":"playwright","f":"index.js","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u","p":"u","f":".bashrc","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();

    // Old v0.9.61 error + recent unversioned error seen AFTER v0.9.62 rollout!
    let errs = [
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/aice/crates/aice-telemetry","projectName":"aice-telemetry","filePath":"src/old.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.61","errorMessage":"Hunk search block not found"}}"#, t_v61 + 100),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/aice","projectName":"aice","filePath":"src/recent.rs","operation":"read","surface":"cli","agent":"agy","errorMessage":"Path not found: src/recent.rs"}}"#, t_v62 + 500),
    ];
    fs::write(dir.join("errors.jsonl"), format!("{}\n", errs.join("\n"))).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Live transcript after v0.9.62 rollout (has NO aiceVersion field -> MUST inherit "0.9.62" from gains.jsonl timeline!)
    let tr_live = format!(
        concat!(
            r#"{{"step_index":0,"type":"SYSTEM_MESSAGE","timestamp":{t0},"content":"Active Workspaces:\n- /home/u/dev/aice"}}"#, "\n",
            r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/dev/aice/src/app.rs\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":2,"type":"GENERIC","status":"ERROR","timestamp":{t2},"error":"tool aice_read is not enabled for server aice","content":"tool aice_read is not enabled for server aice"}}"#, "\n"
        ),
        t0 = t_v62 + 1_000,
        t1 = t_v62 + 2_000,
        t2 = t_v62 + 3_000,
    );
    fs::write(tr.join("live_v62.jsonl"), tr_live).unwrap();

    assert!(is_ephemeral_path(Path::new("/home/u/dev/app/node_modules/playwright")));
    assert!(is_ephemeral_path(Path::new("/home/u/dev/aipl/tests/e2e_suite/fixtures/js_pkg_fixture")));
    assert!(is_ephemeral_path(Path::new("/home/u")));

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));

    // 1. Sub-crates & /site rolled up cleanly into 2 projects (/home/u/dev/aice & /home/u/dev/ovh); node_modules & bare /home/u hidden!
    let projects = list_projects(&snap, true);
    assert_eq!(projects.len(), 2, "aice sub-crates & ovh/site must roll up cleanly and junk excluded: {:?}", projects.iter().map(|p| &p.project_root).collect::<Vec<_>>());
    let aice_p = projects.iter().find(|p| p.project_root == "/home/u/dev/aice").expect("aice project");
    assert_eq!(aice_p.total_calls, 3);
    let ovh_p = projects.iter().find(|p| p.project_root == "/home/u/dev/ovh").expect("ovh project");
    assert_eq!(ovh_p.total_calls, 2);

    // 2. Transcript problem inherited "0.9.62" from gains.jsonl timeline -> visible under version=0.9.62!
    let v62_list = query_problems_filtered(
        &snap,
        &ProblemFilter { hide_ephemeral: true, ..Default::default() },
        &ProblemQueryExtra { version: Some("0.9.62".into()), since_ms: None },
    );
    assert!(
        v62_list.problems.iter().any(|p| p.category == "client_mcp_error"),
        "transcript event after v0.9.62 rollout MUST inherit version 0.9.62: {:?}",
        v62_list.problems.iter().map(|p| (&p.category, &p.versions_seen)).collect::<Vec<_>>()
    );

    // 3. bulk_solve_problems_before_version("0.9.62") archives ONLY pre-v0.9.62 problem (hunk mismatch),
    // NEVER the inferred-0.9.62 transcript problem NOR the recent unversioned error seen after v0.9.62 rollout!
    let bulk = bulk_solve_problems_before_version(
        &mut cache,
        Some(&dir),
        Some(&tr),
        "0.9.62",
        true,
        None,
        Some("archive pre-0.9.62"),
    )
    .expect("bulk solve");
    assert_eq!(bulk.solved_count, 1, "ONLY the old v0.9.61 hunk error should be archived");
    assert_eq!(bulk.skipped_active_count, 2, "both inferred-0.9.62 transcript & post-rollout unversioned error must stay open");

    // 4. Stats JSON exposes legacyMixWarning & oldestScannedTranscriptMs
    let stats_val = parse_json(&build_central_stats_json(&snap, true)).expect("stats json");
    let s_obj = stats_val.as_object().unwrap();
    assert!(
        s_obj.get("legacyMixWarning").and_then(JsonValue::as_str).is_some(),
        "mixing legacy unversioned and v0.9.62 rows must populate legacyMixWarning"
    );
    let hc = s_obj.get("historyCoverage").and_then(JsonValue::as_object).unwrap();
    assert!(
        hc.get("oldestScannedTranscriptMs").and_then(JsonValue::as_u64).unwrap_or(0) > 0,
        "historyCoverage must expose oldestScannedTranscriptMs"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_02_stage2b_filter_propagation_category_and_scoped_bulk_solve() {
    let dir = fresh_dir("stage2b_apis");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let t_v61 = 1_797_900_000_000u64;
    let t_v62 = 1_798_000_000_000u64;

    // Two projects:
    // - proj_a has v0.9.61 + v0.9.62 gains & v0.9.61 hunk error + v0.9.62 spill
    // - proj_b has ONLY v0.9.61 gains & v0.9.61 hunk error (MUST NOT appear under version=0.9.62!)
    let gains = [
        format!(r#"{{"t":{t_v61},"r":"/home/u/proj_a","p":"proj_a","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.61"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/proj_a","p":"proj_a","f":"src/big.rs","o":"read","s":"mcp","a":"agy","nc":20000,"ac":9500,"n1":5000,"a1":2500,"n2":5000,"a2":2500,"rn":5000,"rs":2500,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v61},"r":"/home/u/proj_b","p":"proj_b","f":"src/b.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.61"}}"#),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();
    let errs = [
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/proj_a","projectName":"proj_a","filePath":"src/a.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.61","wastedInputTokens":50,"errorMessage":"Hunk search block not found"}}"#, t_v61 + 100),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/proj_b","projectName":"proj_b","filePath":"src/b.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.61","wastedInputTokens":60,"errorMessage":"Path not found: src/missing.rs"}}"#, t_v61 + 200),
    ];
    fs::write(dir.join("errors.jsonl"), format!("{}\n", errs.join("\n"))).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Transcript session for proj_a (v0.9.62 inferred) so anomalies exist & get filtered by project/version!
    let mut tr_lines = vec![
        format!(r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"Active Workspaces:\n- /home/u/proj_a"}}"#, t_v62 + 1_000),
    ];
    for i in 1..=10u64 {
        tr_lines.push(format!(
            r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/proj_a/src/a.rs\",\"lines\":\"{}-{}\"}}"}}}}]}}"#,
            t_v62 + 1_000 + i * 1_000,
            (i - 1) * 20 + 1,
            i * 20
        ));
    }
    fs::write(tr.join("s_proj_a.jsonl"), format!("{}\n", tr_lines.join("\n"))).unwrap();

    assert!(is_expected_bypass_reason("disabled_project"));
    assert!(is_expected_bypass_reason("shell_read_passthrough"));
    assert!(!is_expected_bypass_reason("cross_repo_read"));
    assert!(!is_expected_bypass_reason("subagent_no_aice"));

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));

    // 1. Dedicated category filter (without hijacking q!)
    let cat_only = query_problems_with_options(
        &snap,
        &ProblemFilter { hide_ephemeral: false, ..Default::default() },
        &ProblemQueryOptions { category: Some("mcp_output_spill".into()), ..Default::default() },
    );
    assert_eq!(cat_only.problems.len(), 1);
    assert_eq!(cat_only.problems[0].category, "mcp_output_spill");

    // 2. list_projects_filtered & get_project_detail_filtered respect version=0.9.62 (0 dead jumps!)
    let projs_v62 = list_projects_filtered(&snap, false, Some("0.9.62"), None, None);
    assert_eq!(projs_v62.len(), 1, "only proj_a has v0.9.62 activity");
    assert_eq!(projs_v62[0].project_root, "/home/u/proj_a");
    assert!(
        get_project_detail_filtered(&snap, "/home/u/proj_b", false, Some("0.9.62"), None, None).is_none(),
        "proj_b has 0 v0.9.62 activity and must not appear as a dead project"
    );
    let det_a = get_project_detail_filtered(&snap, "/home/u/proj_a", false, Some("0.9.62"), None, None)
        .expect("proj_a v0.9.62 detail");
    assert_eq!(det_a.overview.total_calls, 1);

    // 3. StatsFilterExt with project filter scopes BOTH gain report AND anomalies!
    let stats_a_val = parse_json(&build_central_stats_json_filtered_ext(
        &snap,
        &StatsFilterExt {
            hide_ephemeral: false,
            project: Some("/home/u/proj_a".into()),
            version: Some("0.9.62".into()),
            ..Default::default()
        },
    ))
    .expect("stats_a json");
    let sa = stats_a_val.as_object().unwrap();
    assert_eq!(
        sa.get("globalGain").and_then(JsonValue::as_object).and_then(|g| g.get("totalOperations")).and_then(JsonValue::as_u64),
        Some(1)
    );
    assert_eq!(sa.get("anomalies").and_then(JsonValue::as_array).map(|a| a.len()), Some(1));
    let stats_b_val = parse_json(&build_central_stats_json_filtered_ext(
        &snap,
        &StatsFilterExt {
            hide_ephemeral: false,
            project: Some("/home/u/proj_b".into()),
            ..Default::default()
        },
    ))
    .expect("stats_b json");
    let sb = stats_b_val.as_object().unwrap();
    assert_eq!(
        sb.get("globalGain").and_then(JsonValue::as_object).and_then(|g| g.get("totalOperations")).and_then(JsonValue::as_u64),
        Some(1)
    );
    assert_eq!(sb.get("anomalies").and_then(JsonValue::as_array).map(|a| a.len()), Some(0));

    let rep_b = build_gain_report_filtered_ext(
        &snap,
        &StatsFilterExt {
            hide_ephemeral: false,
            project: Some("/home/u/proj_b".into()),
            ..Default::default()
        },
    );
    assert_eq!(rep_b.total_operations, 1);
    assert_eq!(rep_b.projects.len(), 1);
    assert_eq!(rep_b.projects[0].project_root, "/home/u/proj_b");

    // 4. Scoped bulk solve archives ONLY proj_a's pre-0.9.62 problem, leaving proj_b's open!
    let shared = SharedTelemetryCache::new();
    let res_a = shared
        .bulk_solve_problems_before_version_scoped(
            Some(&dir),
            Some(&tr),
            "0.9.62",
            &BulkSolveScope {
                hide_ephemeral: false,
                project: Some("/home/u/proj_a".into()),
                window_ms: None,
                since_ms: None,
            },
            None,
            Some("scoped archive proj_a"),
        )
        .expect("scoped bulk solve");
    assert_eq!(res_a.solved_count, 1, "only proj_a pre-0.9.62 hunk error archived");

    // Verify proj_b's pre-0.9.62 error is STILL open, then archive it via direct scoped API!
    let snap_after_a = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let open_b = query_problems(
        &snap_after_a,
        &ProblemFilter {
            hide_ephemeral: false,
            project: Some("/home/u/proj_b".into()),
            ..Default::default()
        },
    );
    assert_eq!(open_b.problems.len(), 1, "proj_b problem must remain open after proj_a scoped archive");

    let res_b = bulk_solve_problems_before_version_scoped(
        &mut cache,
        Some(&dir),
        Some(&tr),
        "0.9.62",
        &BulkSolveScope {
            hide_ephemeral: false,
            project: Some("/home/u/proj_b".into()),
            window_ms: None,
            since_ms: None,
        },
        None,
        Some("scoped archive proj_b"),
    )
    .expect("scoped bulk solve b");
    assert_eq!(res_b.solved_count, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_02_live_copied_telemetry_truth_invariants() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
    let live_dir = home.join(".aice/telemetry");
    if !live_dir.join("gains.jsonl").is_file() {
        eprintln!("[step30_live_smoke] SKIP: ~/.aice/telemetry/gains.jsonl not accessible in sandbox");
        return;
    }

    let copy_dir = fresh_dir("live_copy");
    let empty_tr = copy_dir.join("empty_tr");
    fs::create_dir_all(&empty_tr).unwrap();
    for name in ["gains.jsonl", "errors.jsonl", "routing.jsonl"] {
        let src = live_dir.join(name);
        if src.is_file() {
            fs::copy(&src, copy_dir.join(name)).expect("copy live telemetry file");
        }
    }

    // 1. GainReport exact additive invariants on copied live ledger!
    let report = build_gain_report(&GainQuery {
        project: None,
        unique: false,
        telemetry_path: Some(copy_dir.join("gains.jsonl")),
        drop_ephemeral: true,
    });

    assert_eq!(
        report.total_realistic_native_cl100k as isize - report.aice_cl100k as isize,
        report.total_realistic_saved_cl100k,
        "live: realisticNative - realisticAice MUST equal realisticSaved"
    );
    assert_eq!(
        report.total_realistic_saved_cl100k - report.economics.total_systemic_tax_cl100k as isize,
        report.economics.net_end_to_end_saved_cl100k,
        "live: realisticSaved - systemicTax MUST equal netEndToEndSaved"
    );
    let sum_cmd_rnat: usize = report.economics.by_command.iter().map(|b| b.realistic_native_cl100k).sum();
    let sum_cmd_aice: usize = report.economics.by_command.iter().map(|b| b.aice_cl100k).sum();
    let sum_cmd_net: isize = report.economics.by_command.iter().map(|b| b.net_delta_cl100k).sum();
    assert_eq!(sum_cmd_rnat, report.total_realistic_native_cl100k, "live: sum(byCommand.rnat) == global");
    assert_eq!(sum_cmd_aice, report.aice_cl100k, "live: sum(byCommand.aice) == global");
    assert_eq!(sum_cmd_net, report.total_realistic_saved_cl100k, "live: sum(byCommand.net) == global");

    let sum_proj_net: isize = report.projects.iter().map(|p| p.economics.net_end_to_end_saved_cl100k).sum();
    let sum_proj_tax: usize = report.projects.iter().map(|p| p.economics.total_systemic_tax_cl100k).sum();
    let sum_proj_rnat: usize = report.projects.iter().map(|p| p.economics.realistic_native_cl100k).sum();
    let sum_proj_rsav: isize = report.projects.iter().map(|p| p.economics.realistic_saved_cl100k).sum();
    assert_eq!(sum_proj_net, report.economics.net_end_to_end_saved_cl100k, "live: SUM(projects.net) == global");
    assert_eq!(sum_proj_tax, report.economics.total_systemic_tax_cl100k, "live: SUM(projects.tax) == global");
    assert_eq!(sum_proj_rnat, report.total_realistic_native_cl100k, "live: SUM(projects.rnat) == global");
    assert_eq!(sum_proj_rsav, report.total_realistic_saved_cl100k, "live: SUM(projects.rsav) == global");

    // 2. Canonical project rollup: aice sub-crates consolidated into 1 /home/forart/dev/aice, 0 node_modules or bare $HOME!
    let aice_projs: Vec<_> = report
        .projects
        .iter()
        .filter(|p| p.project_root.contains("/dev/aice") && !p.project_root.contains("/dev/aice_"))
        .map(|p| p.project_root.clone())
        .collect();
    assert!(
        aice_projs.len() <= 1,
        "live: aice sub-crates must roll up into 1 /home/forart/dev/aice project, found: {aice_projs:?}"
    );
    let ovh_projs: Vec<_> = report
        .projects
        .iter()
        .filter(|p| p.project_root == "/home/forart/dev/ovh" || p.project_root.starts_with("/home/forart/dev/ovh/"))
        .map(|p| p.project_root.clone())
        .collect();
    assert!(
        ovh_projs.len() <= 1,
        "live: ovh/site must roll up into 1 /home/forart/dev/ovh project, found: {ovh_projs:?}"
    );
    assert!(
        !report.projects.iter().any(|p| p.project_root.contains("/node_modules/") || p.project_root == home.to_string_lossy()),
        "live: node_modules and bare $HOME must be excluded when drop_ephemeral=true"
    );

    // 3. Ledger-only problems snapshot: ZERO extra_turns on any ledger-only problem!
    let mut cache = CentralTelemetryCache::default();
    let ledger_snap = load_central_problems_snapshot(&mut cache, Some(&copy_dir), Some(&empty_tr));
    let ledger_list = query_problems(&ledger_snap, &ProblemFilter { hide_ephemeral: true, ..Default::default() });
    let ledger_extra: usize = ledger_list.problems.iter().map(|p| p.extra_turns_est).sum();
    let ledger_wasted: usize = ledger_list.problems.iter().map(|p| p.wasted_tokens).sum();
    assert_eq!(ledger_extra, 0, "live ledger-only problems MUST have 0 extra_turns");

    // 4. Full live-copied snapshot (with read-only live transcript discovery):
    let mut full_cache = CentralTelemetryCache::default();
    let full_snap = load_central_problems_snapshot(&mut full_cache, Some(&copy_dir), None);
    let full_list = query_problems(&full_snap, &ProblemFilter { hide_ephemeral: true, ..Default::default() });
    let full_wasted: usize = full_list.problems.iter().map(|p| p.wasted_tokens).sum();
    let full_extra: usize = full_list.problems.iter().map(|p| p.extra_turns_est).sum();
    assert!(
        !full_list.problems.iter().any(|p| p.category == "session_anomaly"),
        "live: pat:session_anomaly must NEVER appear in Open Problems"
    );
    assert!(
        full_wasted < 5_000_000,
        "live: wasted_tokens must drop massively from 149M fake, got {full_wasted}"
    );
    assert!(
        full_extra < 3_000,
        "live: extra_turns must drop massively from 8,423 fake, got {full_extra}"
    );

    // Zero pat:* alerts on 0-AICE-call projects (excluding disabled_project_turn1_trap if any)
    let projects_all = list_projects(&full_snap, true);
    let zero_aice_roots: std::collections::BTreeSet<String> = projects_all
        .iter()
        .filter(|p| p.total_calls == 0)
        .map(|p| p.project_root.clone())
        .collect();
    let mut pat_on_zero_aice = Vec::new();
    for p in &full_list.problems {
        if p.fingerprint.starts_with("pat:") {
            for r in &p.projects {
                if zero_aice_roots.contains(r) {
                    pat_on_zero_aice.push((p.fingerprint.clone(), r.clone()));
                }
            }
        }
    }

    // Version 0.9.62 problems check (proves transcript version inference works on live data!)
    let v62_list = query_problems_filtered(
        &full_snap,
        &ProblemFilter { hide_ephemeral: true, ..Default::default() },
        &ProblemQueryExtra { version: Some("0.9.62".into()), since_ms: None },
    );

    // Adversarial check on temp copy: bulk_solve_problems_before_version("0.9.62") MUST leave ALL v0.9.62 problems open!
    let bulk_live = bulk_solve_problems_before_version(
        &mut full_cache,
        Some(&copy_dir),
        None,
        "0.9.62",
        true,
        None,
        Some("live copy smoke check"),
    )
    .expect("live copy bulk solve");
    let snap_post_bulk = load_central_problems_snapshot(&mut full_cache, Some(&copy_dir), None);
    let v62_after_bulk = query_problems_filtered(
        &snap_post_bulk,
        &ProblemFilter { hide_ephemeral: true, status: Some(aice_telemetry::ProblemStatus::Open), ..Default::default() },
        &ProblemQueryExtra { version: Some("0.9.62".into()), since_ms: None },
    );
    assert_eq!(
        v62_after_bulk.problems.len(),
        v62_list.problems.len(),
        "live: bulk_solve before 0.9.62 must NEVER archive any v0.9.62 problem!"
    );

    eprintln!(
        "[step30_live_smoke] ops={} projects={} rnat={} aice={} rsav={} tax={} (meas={} mod={}) net={} verdict='{}' losing_pct={:.1}% median={} trunc={} routing(act={}/{:.2}%, exp={}, tot={}) ledger(probs={}, wasted={}, extra={}) full(probs={}, occs={}, wasted={}, extra={}) v0.9.62(probs={}, occs={}) bulk_pre_v62(solved={}, skipped_active={}) zero_aice_pats={:?}",
        report.total_operations,
        report.projects.len(),
        report.total_realistic_native_cl100k,
        report.aice_cl100k,
        report.total_realistic_saved_cl100k,
        report.economics.total_systemic_tax_cl100k,
        report.economics.measured_systemic_tax_cl100k,
        report.economics.modeled_replay_tax_cl100k,
        report.economics.net_end_to_end_saved_cl100k,
        report.economics.end_to_end_verdict,
        report.economics.honest_distribution.losing_calls_pct,
        report.economics.honest_distribution.median_delta_cl100k,
        report.economics.truncated_calls,
        report.routing_stats.fallback_ops,
        report.routing_stats.fallback_pct,
        report.routing_stats.expected_bypass_ops,
        report.routing_stats.total_fallback_ops,
        ledger_list.problems.len(),
        ledger_wasted,
        ledger_extra,
        full_list.problems.len(),
        full_list.problems.iter().map(|p| p.occurrences).sum::<usize>(),
        full_wasted,
        full_extra,
        v62_list.problems.len(),
        v62_list.problems.iter().map(|p| p.occurrences).sum::<usize>(),
        bulk_live.solved_count,
        bulk_live.skipped_active_count,
        pat_on_zero_aice,
    );
    let mut top_p = full_list.problems.clone();
    top_p.sort_by(|a, b| b.wasted_tokens.cmp(&a.wasted_tokens).then_with(|| b.extra_turns_est.cmp(&a.extra_turns_est)).then_with(|| b.occurrences.cmp(&a.occurrences)));
    for p in top_p.iter().take(12) {
        eprintln!("  [top] fp={} occ={} wasted={} extra={} vers={:?}", p.fingerprint, p.occurrences, p.wasted_tokens, p.extra_turns_est, p.versions_seen);
    }
    for p in &v62_list.problems {
        eprintln!("  [v62] fp={} occ={} wasted={} extra={} vers={:?}", p.fingerprint, p.occurrences, p.wasted_tokens, p.extra_turns_est, p.versions_seen);
    }
    eprintln!("  [projects] {:?}", report.projects.iter().map(|p| &p.project_root).collect::<Vec<_>>());

    assert!(
        pat_on_zero_aice.is_empty(),
        "live: 0-AICE projects must have 0 pat:* alerts, got: {pat_on_zero_aice:?}"
    );

    let _ = fs::remove_dir_all(&copy_dir);
}

#[test]
fn step30_03_scoped_bulk_solve_global_guard_and_zero_cross_project_wipeout() {
    let dir = fresh_dir("s30_p0_guard");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    let t_v60 = 1_797_000_000_000u64;
    let t_v61 = 1_797_500_000_000u64;
    let t_v62 = 1_798_000_000_000u64;
    let t_v63 = 1_798_500_000_000u64;

    // Gains establish v0.9.61, v0.9.62, and v0.9.63 rollout timestamps
    let gains = [
        format!(r#"{{"t":{t_v61},"r":"/home/u/dev/ada","p":"ada","f":"src/a.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.61"}}"#),
        format!(r#"{{"t":{t_v62},"r":"/home/u/dev/aice","p":"aice","f":"src/lib.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.62"}}"#),
        format!(r#"{{"t":{t_v63},"r":"/home/u/dev/aice","p":"aice","f":"src/lib.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.63"}}"#),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains.join("\n"))).unwrap();

    // Proof #1: Shared fingerprint (Hunk search block not found) has old v0.9.60 in ada AND live v0.9.63 in aice!
    // Proof #3: Shared historical fingerprint (Path not found) has v0.9.60 in BOTH aice & ada!
    // Exclusive historical fingerprints: Unsupported language ONLY in aice, Invalid line range ONLY in ada!
    let errs = [
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/ada","projectName":"ada","filePath":"src/old.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.60","wastedInputTokens":100,"errorMessage":"Hunk search block not found in old.rs"}}"#, t_v60 + 100),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/aice","projectName":"aice","filePath":"src/cur.rs","operation":"splice","surface":"mcp","agent":"agy","aiceVersion":"0.9.63","wastedInputTokens":100,"errorMessage":"Hunk search block not found in cur.rs"}}"#, t_v63 + 100),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/ada","projectName":"ada","filePath":"src/m1.rs","operation":"read","surface":"cli","agent":"agy","aiceVersion":"0.9.60","wastedInputTokens":50,"errorMessage":"Path not found: src/m1.rs"}}"#, t_v60 + 200),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/aice","projectName":"aice","filePath":"src/m2.rs","operation":"read","surface":"cli","agent":"agy","aiceVersion":"0.9.60","wastedInputTokens":50,"errorMessage":"Path not found: src/m2.rs"}}"#, t_v60 + 300),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/aice","projectName":"aice","filePath":"src/bin.dat","operation":"read","surface":"cli","agent":"agy","aiceVersion":"0.9.60","wastedInputTokens":0,"errorMessage":"Unsupported language for src/bin.dat"}}"#, t_v60 + 400),
        format!(r#"{{"timestamp":{},"projectRoot":"/home/u/dev/ada","projectName":"ada","filePath":"src/r.rs","operation":"read","surface":"mcp","agent":"agy","aiceVersion":"0.9.60","wastedInputTokens":0,"errorMessage":"Invalid line range L99-L10"}}"#, t_v60 + 500),
    ];
    fs::write(dir.join("errors.jsonl"), format!("{}\n", errs.join("\n"))).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Proof #2: Live v0.9.62 write-bearing transcript problems (cli_command_timeout_bg, spill_recovery_turn, consecutive_read_streak)
    // exist BOTH at v0.9.61 in ada AND at v0.9.62 in aice! (Step 32 D4: write-bearing emits consecutive_read_streak; 0-write records SessionAnomaly only.)
    let mk_tr = |proj: &str, base_ts: u64| {
        format!(
            concat!(
                r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- {proj}"}}"#, "\n",
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read {proj}/src/s1.rs\""}}}}]}}"#, "\n",
                r#"{{"step_index":2,"type":"GENERIC","status":"RUNNING","timestamp":{t2},"content":"Tool is running as a background task\nTask Description: aice read {proj}/src/s1.rs"}}"#, "\n",
                r#"{{"step_index":3,"type":"PLANNER_RESPONSE","timestamp":{t3},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/s2.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":4,"type":"GENERIC","status":"DONE","exit_code":0,"timestamp":{t4},"content":"output saved to: /tmp/brain/steps/4/output.txt"}}"#, "\n",
                r#"{{"step_index":5,"type":"PLANNER_RESPONSE","timestamp":{t5},"tool_calls":[{{"name":"read_file","args":{{"Path":"/tmp/brain/steps/4/output.txt"}}}}]}}"#, "\n",
                r#"{{"step_index":6,"type":"PLANNER_RESPONSE","timestamp":{t6},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/c1.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":7,"type":"PLANNER_RESPONSE","timestamp":{t7},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/c2.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":8,"type":"PLANNER_RESPONSE","timestamp":{t8},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/c3.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":9,"type":"PLANNER_RESPONSE","timestamp":{t9},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/c4.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":10,"type":"PLANNER_RESPONSE","timestamp":{t10},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/c5.rs\"}}"}}}}]}}"#, "\n",
                r#"{{"step_index":11,"type":"PLANNER_RESPONSE","timestamp":{t11},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{{\"code\":\"=== {proj}/src/c5.rs ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}}"}}}}]}}"#, "\n"
            ),
            proj = proj,
            t0 = base_ts,
            t1 = base_ts + 1_000,
            t2 = base_ts + 2_000,
            t3 = base_ts + 3_000,
            t4 = base_ts + 4_000,
            t5 = base_ts + 5_000,
            t6 = base_ts + 6_000,
            t7 = base_ts + 7_000,
            t8 = base_ts + 8_000,
            t9 = base_ts + 9_000,
            t10 = base_ts + 10_000,
            t11 = base_ts + 11_000,
        )
    };
    fs::write(tr.join("ada_v61.jsonl"), mk_tr("/home/u/dev/ada", t_v61 + 5_000)).unwrap();
    fs::write(tr.join("aice_v62.jsonl"), mk_tr("/home/u/dev/aice", t_v62 + 5_000)).unwrap();
    // D4 companion: 0-write read-only audit session (9 disjoint slices on 1 file -> turns_per_file=9.0 > 8.0)
    // records SessionAnomaly without emitting consecutive_read_streak.
    let mut ro_tr = format!(
        r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{},"content":"Active Workspaces:\n- /home/u/dev/aice"}}"#,
        t_v62 + 50_000
    );
    ro_tr.push('\n');
    for i in 1..=9 {
        let lo = (i - 1) * 20 + 1;
        let hi = i * 20;
        ro_tr.push_str(&format!(
            r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","timestamp":{},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"/home/u/dev/aice/src/ro.rs\",\"lines\":\"L{lo}-L{hi}\"}}"}}}}]}}"#,
            t_v62 + 50_000 + (i as u64) * 1_000
        ));
        ro_tr.push('\n');
    }
    fs::write(tr.join("ro_audit_zero_write.jsonl"), ro_tr).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap0 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert!(
        snap0.anomalies.iter().any(|a| a.session_id == "ro_audit_zero_write" && a.max_consecutive_read_streak == 9 && a.extra_read_turns == 0),
        "D4: 0-write session must still record SessionAnomaly"
    );
    let streak_all = query_problems(&snap0, &ProblemFilter { hide_ephemeral: true, ..Default::default() })
        .problems
        .into_iter()
        .find(|p| p.category == "consecutive_read_streak")
        .expect("write-bearing sessions must emit consecutive_read_streak");
    assert_eq!(streak_all.occurrences, 2, "D4: only write-bearing ada_v61 & aice_v62 emit consecutive_read_streak (not 0-write ro_audit)");
    let count_open = |snap: &aice_telemetry::CentralTelemetrySnapshot, proj: Option<&str>, ver: Option<&str>| {
        query_problems_with_options(
            snap,
            &ProblemFilter {
                project: proj.map(str::to_string),
                status: Some(aice_telemetry::ProblemStatus::Open),
                hide_ephemeral: true,
                ..Default::default()
            },
            &ProblemQueryOptions {
                version: ver.map(str::to_string),
                ..Default::default()
            },
        )
        .problems
        .len()
    };

    assert_eq!(count_open(&snap0, Some("/home/u/dev/aice"), Some("0.9.63")), 1);
    assert_eq!(count_open(&snap0, Some("/home/u/dev/aice"), Some("0.9.62")), 3);
    let aice_all_before = count_open(&snap0, Some("/home/u/dev/aice"), None);
    let ada_all_before = count_open(&snap0, Some("/home/u/dev/ada"), None);
    assert_eq!(aice_all_before, 6);
    assert_eq!(ada_all_before, 6);

    // Proof #1 + Proof #2: Bulk-solve before 0.9.62 scoped to project=ada MUST NOT wipe aice@v0.9.63, aice@v0.9.62, OR shared v0.9.60!
    // ONLY ada's 1 exclusive old problem (Invalid line range) is archivable!
    let ada_scope = BulkSolveScope {
        hide_ephemeral: true,
        project: Some("/home/u/dev/ada".into()),
        window_ms: None,
        since_ms: None,
    };
    let prev_ada = preview_bulk_solve_scoped(&snap0, "0.9.62", &ada_scope, None);
    assert_eq!(prev_ada.eligible_count, 1, "ada preview must allow ONLY 1 exclusive problem");
    assert_eq!(prev_ada.skipped_active_count, 4, "1 aice@0.9.63 + 3 aice@0.9.62 globally active");
    assert_eq!(prev_ada.skipped_shared_cross_project_count, 1, "1 shared v0.9.60 Path not found skipped");
    let res_ada = bulk_solve_problems_before_version_scoped(
        &mut cache,
        Some(&dir),
        Some(&tr),
        "0.9.62",
        &ada_scope,
        None,
        Some("proof 1 & 2 ada scoped"),
    )
    .expect("ada scoped bulk solve");
    assert_eq!(res_ada.solved_count, prev_ada.eligible_count, "preview N MUST equal solvedCount 1:1");
    assert_eq!(res_ada.skipped_active_count, prev_ada.skipped_active_count);
    assert_eq!(res_ada.skipped_shared_cross_project_count, prev_ada.skipped_shared_cross_project_count);
    let snap1 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(count_open(&snap1, Some("/home/u/dev/aice"), Some("0.9.63")), 1, "Proof #1: aice@v0.9.63 MUST survive ada bulk-solve!");
    assert_eq!(count_open(&snap1, Some("/home/u/dev/aice"), Some("0.9.62")), 3, "Proof #2: all 3 aice@v0.9.62 transcript issues MUST survive ada bulk-solve!");
    assert_eq!(count_open(&snap1, Some("/home/u/dev/aice"), None), aice_all_before, "Proof #1/#2/#3: aice(All) open count MUST NOT drop from ada bulk-solve!");

    // Proof #3: Bulk-solve before 0.9.63 scoped to project=aice MUST archive ONLY aice's 1 exclusive problem (Unsupported language),
    // NEVER silently wiping shared v0.9.60 (Path not found) or v0.9.62/v0.9.61 transcript issues from ada!
    let ada_before_aice_bulk = count_open(&snap1, Some("/home/u/dev/ada"), None);
    let aice_scope = BulkSolveScope {
        hide_ephemeral: true,
        project: Some("/home/u/dev/aice".into()),
        window_ms: None,
        since_ms: None,
    };
    let prev_aice = preview_bulk_solve_scoped(&snap1, "0.9.63", &aice_scope, None);
    assert_eq!(prev_aice.eligible_count, 1);
    assert_eq!(prev_aice.skipped_active_count, 1, "aice@0.9.63 kept open");
    assert_eq!(prev_aice.skipped_shared_cross_project_count, 4, "4 shared cross-project fingerprints skipped");
    let res_aice = bulk_solve_problems_before_version_scoped(
        &mut cache,
        Some(&dir),
        Some(&tr),
        "0.9.63",
        &aice_scope,
        None,
        Some("proof 3 aice scoped"),
    )
    .expect("aice scoped bulk solve");
    assert_eq!(res_aice.solved_count, prev_aice.eligible_count, "Proof #3: preview N == solvedCount 1:1");
    assert_eq!(res_aice.skipped_shared_cross_project_count, 4);
    let snap2 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(
        count_open(&snap2, Some("/home/u/dev/ada"), None),
        ada_before_aice_bulk,
        "Proof #3: ada open count MUST NOT drop silently when archiving aice!"
    );
    assert_eq!(count_open(&snap2, Some("/home/u/dev/aice"), Some("0.9.63")), 1, "aice@v0.9.63 MUST stay open!");

    // All-projects scope (project: None) archives the 4 shared pre-0.9.63 fingerprints while keeping aice@0.9.63 open!
    let all_scope = BulkSolveScope { hide_ephemeral: true, project: None, window_ms: None, since_ms: None };
    let prev_all = preview_bulk_solve_scoped(&snap2, "0.9.63", &all_scope, None);
    assert_eq!(prev_all.eligible_count, 4);
    assert_eq!(prev_all.skipped_active_count, 1);
    assert_eq!(prev_all.skipped_shared_cross_project_count, 0);
    let res_all = bulk_solve_problems_before_version_scoped(&mut cache, Some(&dir), Some(&tr), "0.9.63", &all_scope, None, None).unwrap();
    assert_eq!(res_all.solved_count, 4);
    let snap3 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(count_open(&snap3, None, Some("0.9.63")), 1, "v0.9.63 MUST remain open even after All-projects pre-0.9.63 archive!");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step30_03_project_stats_perf_and_24h_detector_precision() {
    let dir = fresh_dir("s30_perf_prec");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let t0 = 1_798_000_000_000u64;

    // 1. Perf regression test: 60,000 gain rows (matching live 61k ledger!) across 20 projects (incl. /tmp ephemeral) -> filtered /api/stats?project=... MUST be < 80ms in release!
    let mut g_buf = String::with_capacity(9_500_000);
    for i in 0..60_000u64 {
        let (root, pname) = match i % 20 {
            0..=2 => ("/home/u/dev/aice", "aice"),
            3..=4 => ("/tmp/ephem_noise_bench", "ephem_noise_bench"),
            k => match k % 5 {
                0 => ("/home/u/dev/proj_a", "proj_a"),
                1 => ("/home/u/dev/proj_b", "proj_b"),
                2 => ("/home/u/dev/proj_c", "proj_c"),
                3 => ("/home/u/dev/proj_d", "proj_d"),
                _ => ("/home/u/dev/proj_e", "proj_e"),
            },
        };
        g_buf.push_str(&format!(
            r#"{{"t":{},"r":"{root}","p":"{pname}","f":"src/f{}.rs","o":"read","s":"mcp","a":"agy","nc":4000,"ac":1000,"n1":1000,"a1":250,"n2":1000,"a2":250,"rn":1000,"rs":750,"v":"0.9.63"}}"#,
            t0 + i * 10,
            i % 40
        ));
        g_buf.push('\n');
    }
    fs::write(dir.join("gains.jsonl"), &g_buf).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // 2. 24h detector precision transcript:
    // - Parallel turn (step 18): aice_read (step 19, returns "// file: src/lib.rs" mentioning "output.txt")
    //   + python3 (step 20, spills to steps/20/output.txt, preview includes "// file:")
    //   -> next turn reads steps/20/output.txt -> MUST emit ZERO spill_recovery_turn!
    // - Out-of-order parallel turn (step 28): aice_read (step 29) + python3 (step 30, spills to steps/30/output.txt),
    //   GENERIC step 30 arrives BEFORE step 29 -> next turn reads steps/30/output.txt -> MUST emit ZERO spill_recovery_turn!
    // - Real AICE spill (step 38): aice_read (step 39) spills to steps/39/output.txt -> next turn reads steps/39/output.txt -> MUST emit 1 spill_recovery_turn!
    // - 1-line inclusive boundary continuations: L590-L680 -> L680-L735, L25-L70 -> L70-L85, L1-L95 -> L95-L315 -> MUST emit ZERO duplicate_file_read!
    // - True duplicate reads: L680-L680 -> L680-L680 AND L590-L680 -> L600-L735 -> MUST emit duplicate_file_read!
    let tr_prec = concat!(
        r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-12-22T12:00:00Z","content":"Active Workspaces:\n- /home/u/dev/aice"}"#, "\n",
        r#"{"step_index":18,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/a.rs\",\"lines\":\"590-680\"}"}},{"name":"run_command","args":{"CommandLine":"\"python3 audit.py\""}}]}"#, "\n",
        r#"{"step_index":19,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:02Z","content":"// file: src/a.rs\n// mentions output.txt in comment"}"#, "\n",
        r#"{"step_index":20,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:03Z","content":"The tool's output was truncated due to being too long. You can find the full output in a file at file:///home/u/.gemini/brain/s/.system_generated/steps/20/output.txt\n// file: audit preview"}"#, "\n",
        r#"{"step_index":21,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:05Z","tool_calls":[{"name":"read_file","args":{"Path":"/home/u/.gemini/brain/s/.system_generated/steps/20/output.txt"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/a.rs\",\"lines\":\"680-735\"}"}}]}"#, "\n",
        // Out-of-order parallel completion: step 30 (python3) completes before step 29 (aice_read)
        r#"{"step_index":28,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:10Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/b.rs\",\"lines\":\"25-70\"}"}},{"name":"run_command","args":{"CommandLine":"\"python3 check.py\""}}]}"#, "\n",
        r#"{"step_index":30,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:11Z","content":"The tool's output was truncated. file:///home/u/.gemini/brain/s/.system_generated/steps/30/output.txt"}"#, "\n",
        r#"{"step_index":29,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:12Z","content":"// file: src/b.rs"}"#, "\n",
        r#"{"step_index":31,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:15Z","tool_calls":[{"name":"read_file","args":{"Path":"/home/u/.gemini/brain/s/.system_generated/steps/30/output.txt"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/b.rs\",\"lines\":\"70-85\"}"}}]}"#, "\n",
        // Boundary continuation L1-L95 -> L95-L315 + real AICE spill at step 39
        r#"{"step_index":38,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:20Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/c.rs\",\"lines\":\"1-95\"}"}},{"name":"run_command","args":{"CommandLine":"\"aice read /home/u/dev/aice/src/big.rs\""}}]}"#, "\n",
        r#"{"step_index":39,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:21Z","content":"// file: src/c.rs"}"#, "\n",
        r#"{"step_index":40,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-22T12:00:22Z","content":"The tool's output was truncated. file:///home/u/.gemini/brain/s/.system_generated/steps/40/output.txt"}"#, "\n",
        r#"{"step_index":41,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:25Z","tool_calls":[{"name":"read_file","args":{"Path":"/home/u/.gemini/brain/s/.system_generated/steps/40/output.txt"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/c.rs\",\"lines\":\"95-315\"}"}}]}"#, "\n",
        // True duplicates MUST still fire: exact 1-line repeat (L680-L680 twice) + multi-line overlap (L590-L680 -> L600-L735)
        r#"{"step_index":45,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:30Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/d.rs\",\"lines\":\"680-680\"}"}}]}"#, "\n",
        r#"{"step_index":46,"type":"PLANNER_RESPONSE","created_at":"2026-12-22T12:00:35Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/d.rs\",\"lines\":\"680-680\"}"}},{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"path\":\"/home/u/dev/aice/src/a.rs\",\"lines\":\"600-735\"}"}}]}"#, "\n"
    );
    fs::write(tr.join("prec_24h.jsonl"), tr_prec).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));

    // Perf check on filtered project stats
    let t_start = std::time::Instant::now();
    let stats_json = build_central_stats_json_filtered_ext(
        &snap,
        &StatsFilterExt {
            hide_ephemeral: true,
            project: Some("/home/u/dev/aice".into()),
            version: None,
            window_ms: None,
            since_ms: None,
        },
    );
    let elapsed_ms = t_start.elapsed().as_millis();
    let sv = parse_json(&stats_json).expect("valid stats json");
    assert_eq!(
        sv.as_object()
            .and_then(|o| o.get("globalGain"))
            .and_then(JsonValue::as_object)
            .and_then(|g| g.get("totalOperations"))
            .and_then(JsonValue::as_u64),
        Some(9_000)
    );
    let max_ms = if cfg!(debug_assertions) { 600 } else { 80 };
    eprintln!("[step30_03_perf] 60k-row filtered project stats elapsed={}ms (limit={}ms)", elapsed_ms, max_ms);
    assert!(
        elapsed_ms < max_ms,
        "filtered project stats took {elapsed_ms}ms (must be < {max_ms}ms)"
    );

    // Precision check on 24h detectors
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let spill = list.problems.iter().find(|p| p.category == "spill_recovery_turn").expect("genuine AICE spill at step 40 must fire");
    assert_eq!(
        spill.occurrences, 1,
        "ONLY genuine AICE step 40 spill must fire (parallel python3 steps 20 & 30 MUST NOT!), got {}",
        spill.occurrences
    );
    let dup = list.problems.iter().find(|p| p.category == "duplicate_file_read").expect("true duplicates must still fire");
    assert_eq!(
        dup.occurrences, 2,
        "1-line boundary continuations (590-680->680-735, 25-70->70-85, 1-95->95-315) must NOT fire; ONLY 680-680 repeat & 600-735 overlap (2) must fire, got {}",
        dup.occurrences
    );

    let _ = fs::remove_dir_all(&dir);
}
