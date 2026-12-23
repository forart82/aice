use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    AnalyzeOptions, CentralTelemetryCache, GainQuery, ManualProblemInput, ProblemFilter,
    ProblemKind, ProblemSort, ProblemStatePatch, ProblemStatus, TelemetryErrorEvent,
    TelemetryEvent, analyze_project, analyze_report_to_json, build_central_stats_json,
    build_gain_report, central_project_detail_to_json, classify_friction_cause,
    create_manual_problem, gain_report_to_json, get_problem_detail, get_project_detail,
    list_projects, load_central_problems_snapshot, patch_problem_state, problem_detail_to_json,
    problem_summary_to_json, problems_list_to_json, projects_list_to_json, query_problems,
    render_problem_brief_md, reset_telemetry_history,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step27_tel_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64
}

#[test]
fn enriched_codec_backward_compat_and_error_fingerprinting() {
    let legacy_gain = r#"{"t":1790000000000,"r":"/home/u/proj","f":"src/a.rs","o":"read","nc":400,"ac":100,"n1":100,"a1":25,"n2":98,"a2":24}"#;
    let ev = TelemetryEvent::from_json_line(legacy_gain).expect("parse legacy gain");
    assert_eq!(ev.aice_version, None);
    assert!(ev.read_flags.is_empty());

    let mut enriched = ev.clone();
    enriched.aice_version = Some("0.9.60".into());
    enriched.read_flags = vec!["truncated".into(), "ir_emitted".into(), "sel:lines".into()];
    let line = enriched.to_compact_json_line();
    assert!(line.contains(r#""v":"0.9.60""#));
    assert!(line.contains(r#""fl":["truncated","ir_emitted","sel:lines"]"#));
    let round = TelemetryEvent::from_json_line(&line).expect("roundtrip enriched");
    assert_eq!(round.aice_version.as_deref(), Some("0.9.60"));
    assert_eq!(round.read_flags, enriched.read_flags);

    let legacy_err = r#"{"timestamp":"2026-11-19T04:09:11.895Z","projectRoot":"/home/u/proj","filePath":"<stdin>","operation":"splice","surface":"cli","agent":"agy","errorMessage":"Line-range splice (L21-L58) rejected (pre-write syntax validation failed) in /home/u/proj/a.ts: unbalanced braces"}"#;
    let e1 = TelemetryErrorEvent::from_json_line(legacy_err).expect("parse legacy iso err");
    assert_eq!(e1.aice_version, None);
    assert_eq!(classify_friction_cause(&e1.error_message), "Pre-write syntax validation rejection");
    assert_eq!(classify_friction_cause("Invalid half-open delimiter"), "Line-range delimiter / boundary rejection");
    assert_eq!(classify_friction_cause("JSON parse error"), "Dialect hunk / JSON-YAML parse error");

    let e2 = TelemetryErrorEvent {
        aice_version: Some("0.9.60".into()),
        error_message: "Line-range splice (L90-L120) rejected (pre-write syntax validation failed) in /other/repo/b.ts: unbalanced braces\nContext around L90-L120 (±5 lines):\n90│ fn x() {".into(),
        ..e1.clone()
    };
    let dir = temp_dir("fingerprint");
    let gains = dir.join("gains.jsonl");
    let errs = dir.join("errors.jsonl");
    fs::write(&gains, "").unwrap();
    fs::write(&errs, format!("{}\nnot-json-at-all\n{}\n", e1.to_json_line(), e2.to_json_line())).unwrap();
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&dir.join("no_tr")));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert_eq!(list.counts.errors, 1, "variant path/line/snippet errors must collapse into 1 grouped problem");
    assert_eq!(list.problems[0].occurrences, 2);
    assert_eq!(list.counts.repeating, 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn triage_lifecycle_auto_reopen_reset_preserves_and_corrupt_refuses_overwrite() {
    let dir = temp_dir("triage");
    let gains = dir.join("gains.jsonl");
    let errs = dir.join("errors.jsonl");
    let routing = dir.join("routing.jsonl");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let base_ts = now_ms() - 60_000;
    let err_line = format!(
        r#"{{"timestamp":{base_ts},"projectRoot":"/home/u/alpha","projectName":"alpha","filePath":"src/x.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.60","wastedInputTokens":300,"errorMessage":"Hunk search block did not match target scope."}}"#
    );
    fs::write(&gains, "").unwrap();
    fs::write(&errs, format!("{err_line}\n")).unwrap();
    fs::write(&routing, "").unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert_eq!(list.counts.open, 1);
    let pid = list.problems[0].id.clone();

    // Mark solved
    let solved = patch_problem_state(
        &mut cache,
        Some(&dir),
        Some(&tr),
        &pid,
        &ProblemStatePatch {
            status: Some(ProblemStatus::Solved),
            fixed_in_version: Some("0.9.60".into()),
            fixed_commit: Some("abc1234".into()),
            resolution_note: Some("fixed matcher".into()),
        },
    )
    .expect("patch solved");
    assert_eq!(solved.status, ProblemStatus::Solved);
    assert!(!solved.regressed);

    // Create manual problem (with XSS metacharacters!)
    let manual = create_manual_problem(
        &mut cache,
        Some(&dir),
        Some(&tr),
        &ManualProblemInput {
            title: "Check <script>alert(1)</script> & <batch-splice>".into(),
            project_root: "/home/u/alpha".into(),
            category: Some("Manual QA".into()),
            description: Some("Repro with ```nested``` code".into()),
            file_path: Some("src/x.rs".into()),
            operation: Some("splice".into()),
            surface: Some("mcp".into()),
        },
    )
    .expect("create manual");
    assert_eq!(manual.kind, ProblemKind::Manual);

    // Verify reset preserves problems_state.json
    let state_path = dir.join("problems_state.json");
    let before_reset = fs::read_to_string(&state_path).expect("state exists");
    let reset_res = reset_telemetry_history(Some(&gains)).expect("reset ok");
    assert!(reset_res.removed_gains && reset_res.removed_errors && reset_res.removed_routing);
    assert_eq!(fs::read_to_string(&state_path).expect("state preserved"), before_reset);

    // Case A: newer timestamp triggers auto-reopen
    let later_ts = solved.solved_at_ms.unwrap() + 5_000;
    let reg_line = format!(
        r#"{{"timestamp":{later_ts},"projectRoot":"/home/u/alpha","projectName":"alpha","filePath":"src/y.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.60","wastedInputTokens":250,"errorMessage":"Hunk search block did not match target scope."}}"#
    );
    fs::write(&errs, format!("{err_line}\n{reg_line}\n")).unwrap();
    let snap2 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list2 = query_problems(&snap2, &ProblemFilter { hide_ephemeral: false, sort: ProblemSort::OpenFirst, ..Default::default() });
    let reg = list2.problems.iter().find(|p| p.id == pid).expect("found");
    assert_eq!(reg.status, ProblemStatus::Open);
    assert!(reg.regressed && reg.regression_count >= 1);
    assert_eq!(list2.problems[0].id, pid, "regressed problem must be pinned first");

    // Case B: older timestamp with strictly newer semver ALSO triggers auto-reopen
    let older_new_ver = format!(
        r#"{{"timestamp":{base_ts},"projectRoot":"/home/u/alpha","projectName":"alpha","filePath":"src/z.rs","operation":"splice","surface":"mcp","agent":"antigravity","aiceVersion":"0.9.61","wastedInputTokens":120,"errorMessage":"Hunk search block did not match target scope."}}"#
    );
    let _ = patch_problem_state(
        &mut cache,
        Some(&dir),
        Some(&tr),
        &pid,
        &ProblemStatePatch { status: Some(ProblemStatus::Solved), fixed_in_version: Some("0.9.60".into()), ..Default::default() },
    )
    .expect("re-solve");
    fs::write(&errs, format!("{older_new_ver}\n")).unwrap();
    let snap3 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let det3 = get_problem_detail(&snap3, &pid).expect("detail");
    assert_eq!(det3.summary.status, ProblemStatus::Open);
    assert!(det3.summary.regressed);

    // Verify Markdown brief fences nested backticks safely
    let manual_det = get_problem_detail(&snap3, &manual.id).expect("manual detail");
    let brief = render_problem_brief_md(&manual_det);
    assert!(brief.contains("````text"), "nested triple backticks must upgrade fence");
    assert!(brief.contains(&manual.id));

    // Verify corrupt problems_state.json flags state_corrupt & refuses destructive patch
    fs::write(&state_path, "{not valid json").unwrap();
    let snap_bad = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert!(snap_bad.state_corrupt);
    assert!(patch_problem_state(&mut cache, Some(&dir), Some(&tr), &pid, &ProblemStatePatch { status: Some(ProblemStatus::Solved), ..Default::default() }).is_err());
    assert_eq!(fs::read_to_string(&state_path).unwrap(), "{not valid json");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn flock_concurrency_preserves_all_manual_problems() {
    let dir = Arc::new(temp_dir("flock"));
    let tr = Arc::new(dir.join("tr"));
    fs::create_dir_all(&*tr).unwrap();
    let mut handles = Vec::new();
    for t in 0..8 {
        let d = Arc::clone(&dir);
        let trc = Arc::clone(&tr);
        handles.push(thread::spawn(move || {
            let mut cache = CentralTelemetryCache::default();
            for i in 0..4 {
                create_manual_problem(
                    &mut cache,
                    Some(&d),
                    Some(&trc),
                    &ManualProblemInput {
                        title: format!("concurrent-{t}-{i}"),
                        project_root: "/home/u/conc".into(),
                        ..Default::default()
                    },
                )
                .expect("concurrent insert");
            }
        }));
    }
    for h in handles { h.join().expect("thread ok"); }
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert_eq!(list.counts.manual, 32, "zero lost updates under concurrent flock writes");
    let _ = fs::remove_dir_all(&*dir);
}

#[test]
fn silent_detectors_false_positive_guards_and_transcript_turn_replay() {
    let dir = temp_dir("silent");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    let ts = now_ms() - 10_000;

    let gains_lines = [
        // MCP spill (> 8800 chars) -> MUST detect
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/big.rs","o":"context","s":"mcp","a":"antigravity","nc":12000,"ac":9500,"n1":3000,"a1":2500,"n2":2900,"a2":2400,"h":"h1"}}"#),
        // CLI large output -> MUST NOT detect as mcp_output_spill
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/cli.rs","o":"read","s":"cli","a":"cli","nc":12000,"ac":9500,"n1":3000,"a1":2500,"n2":2900,"a2":2400,"h":"hcli"}}"#),
        // Silent bloat (n1=200, a1=420, rs=-220) -> MUST detect
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/bloat.rs","o":"read","s":"mcp","a":"antigravity","nc":800,"ac":1680,"n1":200,"a1":420,"n2":200,"a2":420,"rs":-220,"h":"h2"}}"#),
        // Small framing overhead (n1=100, a1=105) -> MUST NOT detect
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/tiny.rs","o":"read","s":"mcp","a":"antigravity","nc":400,"ac":420,"n1":100,"a1":105,"n2":100,"a2":105,"rs":-5,"h":"h3"}}"#),
        // Error row (n1=0) -> MUST NOT detect as silent_token_bloat
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"<cli-error>","o":"read","s":"cli","a":"cli","nc":0,"ac":500,"n1":0,"a1":125,"n2":0,"a2":125,"h":""}}"#),
        // Chunked split (gap >= 1.5s, < 12s, sum(ac)>=nc, wasted >= 50) -> MUST detect
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"src/split.rs","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":160,"n2":250,"a2":160,"h":"hsplit"}}"#),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/split.rs","o":"read","s":"mcp","a":"antigravity","nc":1000,"ac":550,"n1":250,"a1":150,"n2":250,"a2":150,"h":"hsplit"}}"#, ts + 2_000),
        // Sentinel <multi-context> split -> MUST NOT detect as chunked_full_file_split
        format!(r#"{{"t":{ts},"r":"/home/u/app","p":"app","f":"<multi-context>","o":"context","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":150,"n2":250,"a2":150,"h":"hsent"}}"#),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"<multi-context>","o":"context","s":"mcp","a":"antigravity","nc":1000,"ac":600,"n1":250,"a1":150,"n2":250,"a2":150,"h":"hsent"}}"#, ts + 1_000),
        // Post-splice immediate re-read -> MUST detect
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/ed.rs","o":"splice","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"h":"hed1"}}"#, ts + 1_000),
        format!(r#"{{"t":{},"r":"/home/u/app","p":"app","f":"src/ed.rs","o":"read","s":"mcp","a":"antigravity","nc":400,"ac":100,"n1":100,"a1":25,"n2":100,"a2":25,"h":"hed2"}}"#, ts + 4_000),
    ];
    fs::write(dir.join("gains.jsonl"), format!("{}\n", gains_lines.join("\n"))).unwrap();

    let routing_lines = [
        // Intentional fallbacks -> MUST NOT flag
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"a.rs","routing":"fallback","reason":"disabled_project","voluntary":false,"surface":"hook"}}"#),
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"a.rs","routing":"fallback","reason":"disabled_project","voluntary":false,"surface":"hook"}}"#),
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"b.png","routing":"fallback","reason":"multimodal_or_binary","voluntary":false,"surface":"hook"}}"#),
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"b.png","routing":"fallback","reason":"multimodal_or_binary","voluntary":false,"surface":"hook"}}"#),
        // Unexpected repeated fallback -> MUST flag
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"c.rs","routing":"fallback","reason":"hook_timeout","voluntary":false,"surface":"hook"}}"#),
        format!(r#"{{"timestamp":{ts},"projectRoot":"/home/u/app","projectName":"app","agent":"hook","tool":"Read","target":"d.rs","routing":"fallback","reason":"hook_timeout","voluntary":false,"surface":"hook"}}"#),
    ];
    fs::write(dir.join("routing.jsonl"), format!("{}\n", routing_lines.join("\n"))).unwrap();

    // Realistic Antigravity transcript triggering spill_recovery_turn, aice_to_native_reread,
    // truncation_pagination_chain, duplicate_file_read, post_read_outline, uncached_input_spike,
    // and consecutive_read_streak — while skipping intentional /.gemini/SKILL.md reads!
    let tr_lines = [
        r#"{"type":"USER_INPUT","content":"Active Workspaces:\n- /home/u/app"}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":1,"input_tokens":5000,"cache_read_tokens":15000,"output_tokens":100,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/main.rs\"]}"}}]}"#,
        r#"{"type":"GENERIC","content":"output saved to: /home/u/.gemini/antigravity-cli/brain/abc/.system_generated/steps/1/output.txt\n// ... [capped at inline limit; next: src/main.rs:L50-L120]"}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":2,"input_tokens":12000,"cache_read_tokens":8000,"output_tokens":120,"tool_calls":[{"name":"read_file","args":{"Path":"/home/u/.gemini/antigravity-cli/brain/abc/.system_generated/steps/1/output.txt"}},{"name":"read_file","args":{"Path":"/home/u/app/src/main.rs"}},{"name":"read_file","args":{"Path":"/home/u/.gemini/config/skills/foo/SKILL.md"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":3,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/main.rs:L50-L120\"]}"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":4,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/main.rs\"],\"outline\":true}"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":5,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/s1.rs\"]}"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":6,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/s2.rs\"]}"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":7,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_read","Arguments":"{\"paths\":[\"src/s3.rs\"]}"}}]}"#,
        r#"{"type":"PLANNER_RESPONSE","step_index":8,"input_tokens":500,"cache_read_tokens":18000,"output_tokens":80,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"aice","ToolName":"aice_splice","Arguments":"{\"filePath\":\"src/s3.rs\"}"}}]}"#,
    ];
    fs::write(tr.join("session.jsonl"), format!("{}\n", tr_lines.join("\n"))).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let cats: Vec<&str> = list.problems.iter().map(|p| p.category.as_str()).collect();
    for expected in [
        "mcp_output_spill",
        "silent_token_bloat",
        "chunked_full_file_split",
        "post_splice_reread_or_resplice",
        "hook_fallback_spike",
        "spill_recovery_turn",
        "aice_to_native_reread",
        "truncation_pagination_chain",
        "post_read_outline",
        "uncached_input_spike",
        "consecutive_read_streak",
    ] {
        assert!(cats.contains(&expected), "missing detector {expected}; got {cats:?}");
    }
    // Verify false-positive guards
    let spill_det = list.problems.iter().find(|p| p.category == "mcp_output_spill").unwrap();
    assert_eq!(spill_det.occurrences, 1, "CLI > 8800 must not trigger mcp_output_spill");
    let bloat_det = list.problems.iter().find(|p| p.category == "silent_token_bloat").unwrap();
    assert_eq!(bloat_det.occurrences, 1, "tiny overhead & n1=0 error must not trigger silent_token_bloat");
    let split_det = list.problems.iter().find(|p| p.category == "chunked_full_file_split").unwrap();
    assert_eq!(split_det.occurrences, 1, "sentinel <multi-context> must not trigger chunked_full_file_split");
    let hook_det = list.problems.iter().find(|p| p.category == "hook_fallback_spike").unwrap();
    assert_eq!(hook_det.occurrences, 2, "disabled_project & multimodal_or_binary must be excluded");

    // Verify Mini Turn Replay on spill_recovery_turn
    let sr = list.problems.iter().find(|p| p.category == "spill_recovery_turn").unwrap();
    let sr_det = get_problem_detail(&snap, &sr.id).expect("sr detail");
    assert_eq!(sr_det.recent_occurrences[0].turn_replay.len(), 2);

    // Verify ALL JSON serializers parse cleanly with zero unescaped junk
    let projs = list_projects(&snap, false);
    let pdet = get_project_detail(&snap, "/home/u/app").expect("proj detail");
    for (label, raw) in [
        ("list", problems_list_to_json(&list)),
        ("summary", problem_summary_to_json(sr)),
        ("detail", problem_detail_to_json(&sr_det)),
        ("projects", projects_list_to_json(&projs)),
        ("proj_detail", central_project_detail_to_json(&pdet)),
        ("stats", build_central_stats_json(&snap, false)),
    ] {
        let parsed = parse_json(&raw).unwrap_or_else(|e| panic!("invalid JSON for {label}: {e}\n{raw}"));
        assert!(matches!(parsed, JsonValue::Object(_)));
    }

    // Verify CLI gain report parity without transcripts (hermetic override)
    let snap_no_tr = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&dir.join("empty_tr")));
    let list_no_tr = query_problems(&snap_no_tr, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let gain = build_gain_report(&GainQuery {
        project: None, unique: false, telemetry_path: Some(dir.join("gains.jsonl")), drop_ephemeral: false,
    });
    let g_json = parse_json(&gain_report_to_json(&gain)).expect("valid gain json");
    let g_open = g_json.as_object().unwrap().get("problemCounts").unwrap().as_object().unwrap().get("open").unwrap().as_u64().unwrap() as usize;
    assert_eq!(g_open, list_no_tr.counts.open, "gain --json must share exact open count with snapshot (no-tr hermetic mode)");

    // Verify analyze report parity WITH explicit transcripts dir
    let an = analyze_project(&AnalyzeOptions {
        project: Some("/home/u/app".into()),
        telemetry_path: Some(dir.join("gains.jsonl")),
        transcripts_dir: Some(tr.clone()),
    });
    let a_json = parse_json(&analyze_report_to_json(&an)).expect("valid analyze json");
    let ts_obj = a_json.as_object().unwrap().get("transcriptSummary").unwrap().as_object().unwrap();
    assert!(ts_obj.contains_key("maxConsecutiveReadStreak"));
    assert!(ts_obj.contains_key("extraReadTurns"));
    assert_eq!(an.problem_counts.open, list.counts.open);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn claude_codex_transcripts_anomalies_and_cache_refresh() {
    let dir = temp_dir("multi_tr");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();

    // Claude Code transcript: duplicate_file_read (overlapping) + true cache retention drop + disjoint ranges NOT duplicate
    let claude = [
        r#"{"workspace":"/home/u/cc","sessionId":"cc-1","message":{"id":"m1","role":"assistant","usage":{"input_tokens":5000,"cache_read_input_tokens":15000,"output_tokens":50},"content":[{"type":"tool_use","name":"mcp__aice__aice_read","input":{"paths":["src/a.rs:L1-L20"]}}]}}"#,
        r#"{"workspace":"/home/u/cc","sessionId":"cc-1","message":{"id":"m2","role":"assistant","usage":{"input_tokens":12000,"cache_read_input_tokens":8000,"output_tokens":60},"content":[{"type":"tool_use","name":"mcp__aice__aice_read","input":{"paths":["src/a.rs:L40-L60"]}}]}}"#,
        r#"{"workspace":"/home/u/cc","sessionId":"cc-1","message":{"id":"m3","role":"assistant","usage":{"input_tokens":400,"cache_read_input_tokens":14000,"output_tokens":40},"content":[{"type":"tool_use","name":"mcp__aice__aice_read","input":{"paths":["src/a.rs:L10-L30"]}}]}}"#,
    ];
    fs::write(tr.join("claude.jsonl"), format!("{}\n", claude.join("\n"))).unwrap();

    // Codex transcript: spill_recovery_turn + duplicate_file_read
    let codex = [
        r#"{"type":"session_meta","payload":{"id":"cx-1","cwd":"/home/u/cx"}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"aice read src/lib.rs\"}"}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call_output","output":"saved to: /tmp/output.txt"}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"cat /tmp/output.txt\"}"}}"#,
    ];
    fs::write(tr.join("codex.jsonl"), format!("{}\n", codex.join("\n"))).unwrap();

    // 10 normal sessions + 1 high-turns-per-file AICE outlier session -> session_anomaly
    // Plus 1 zero-AICE outlier session that MUST NOT fire session_anomaly (Step 29 AICE-session gate)
    for i in 0..10 {
        let s = format!(
            r#"{{"type":"USER_INPUT","content":"Active Workspaces:\n- /home/u/an"}}
{{"type":"PLANNER_RESPONSE","step_index":1,"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"paths\":[\"/home/u/an/f{i}.rs\"]}}"}}}}]}}"#
        );
        fs::write(tr.join(format!("norm_{i}.jsonl")), s).unwrap();
    }
    let mut outlier = String::from("{\"type\":\"USER_INPUT\",\"content\":\"Active Workspaces:\\n- /home/u/an\"}\n");
    for s in 1..=10 {
        outlier.push_str(&format!(
            r#"{{"type":"PLANNER_RESPONSE","step_index":{s},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"paths\":[\"/home/u/an/hot.rs\"]}}"}}}}]}}
"#
        ));
    }
    outlier.push_str(
        "{\"type\":\"PLANNER_RESPONSE\",\"step_index\":13,\"tool_calls\":[{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_splice\",\"Arguments\":\"{\\\"filePath\\\":\\\"/home/u/an/hot.rs\\\"}\"}}]}\n",
    );
    fs::write(tr.join("outlier.jsonl"), outlier).unwrap();
    let mut zero_aice_outlier = String::from("{\"type\":\"USER_INPUT\",\"content\":\"Active Workspaces:\\n- /home/u/no_aice\"}\n");
    for s in 1..=12 {
        zero_aice_outlier.push_str(&format!(
            r#"{{"type":"PLANNER_RESPONSE","step_index":{s},"tool_calls":[{{"name":"read_file","args":{{"Path":"/home/u/no_aice/cold.rs"}}}}]}}
"#
        ));
    }
    fs::write(tr.join("zero_aice_outlier.jsonl"), zero_aice_outlier).unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap1 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert!(
        snap1.anomalies.iter().any(|a| a.session_id == "outlier"),
        "AICE outlier session must still appear in Stats anomalies diagnostic list"
    );
    assert!(
        snap1.anomalies.iter().all(|a| a.session_id != "zero_aice_outlier"),
        "0-AICE session must NEVER fire session_anomaly"
    );
    let l1 = query_problems(&snap1, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let cats: Vec<&str> = l1.problems.iter().map(|p| p.category.as_str()).collect();
    assert!(cats.contains(&"duplicate_file_read"), "got {cats:?}");
    assert!(cats.contains(&"uncached_input_spike"), "got {cats:?}");
    assert!(cats.contains(&"spill_recovery_turn"), "got {cats:?}");
    // Step 30: pat:session_anomaly is kept strictly in Stats anomalies, NOT emitted into Open Problems.
    assert!(!cats.contains(&"session_anomaly"), "session_anomaly must not pollute Open Problems: {cats:?}");
    assert!(l1.problems.iter().find(|p| p.category == "duplicate_file_read").unwrap().occurrences >= 1);

    // Deterministic timestamp & stays Solved across reloads (verified on consecutive_read_streak from outlier.jsonl)
    let an_prob = l1.problems.iter().find(|p| p.category == "consecutive_read_streak").unwrap().clone();
    thread::sleep(std::time::Duration::from_millis(15));
    let snap1b = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let an_prob_b = get_problem_detail(&snap1b, &an_prob.id).expect("an detail").summary;
    assert_eq!(an_prob_b.last_seen_ms, an_prob.last_seen_ms, "session_anomaly lastSeenMs must not drift on reload");
    let solved_an = patch_problem_state(
        &mut cache,
        Some(&dir),
        Some(&tr),
        &an_prob.id,
        &ProblemStatePatch { status: Some(ProblemStatus::Solved), fixed_in_version: Some("0.9.60".into()), ..Default::default() },
    )
    .expect("solve session_anomaly");
    assert_eq!(solved_an.status, ProblemStatus::Solved);
    assert!(!solved_an.regressed, "session_anomaly must stay Solved on immediate reload");
    let snap1c = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(get_problem_detail(&snap1c, &an_prob.id).unwrap().summary.status, ProblemStatus::Solved);

    // High 5 regression test: antigravity-cli worktrees must be classified as ephemeral
    assert!(aice_telemetry::env::is_ephemeral_path(std::path::Path::new(
        "/home/forart/.gemini/antigravity-cli/worktrees/abc/swarm-foo-123"
    )));
    assert!(aice_telemetry::env::is_ephemeral_path(std::path::Path::new(
        "/home/forart/dev/repo/worktrees/feature-x"
    )));

    // Cache reuse + change detection on file update (an_prob remains Solved)
    let snap2 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let c2 = query_problems(&snap2, &ProblemFilter { hide_ephemeral: false, ..Default::default() }).counts;
    assert_eq!(c2.open, l1.counts.open - 1);
    assert_eq!(c2.solved, 1);
    fs::write(
        dir.join("gains.jsonl"),
        format!(
            r#"{{"t":{},"r":"/home/u/an","p":"an","f":"src/big.rs","o":"context","s":"mcp","a":"antigravity","nc":12000,"ac":9500,"n1":3000,"a1":2500,"n2":2900,"a2":2400,"h":"hnew"}}"#,
            now_ms()
        ),
    )
    .unwrap();
    let snap3 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(query_problems(&snap3, &ProblemFilter { hide_ephemeral: false, ..Default::default() }).counts.open, l1.counts.open);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_live_telemetry_snapshot_smoke_readonly() {
    let home = match std::env::var("HOME") { Ok(h) => PathBuf::from(h), Err(_) => return };
    let live = home.join(".aice/telemetry");
    if !live.join("errors.jsonl").is_file() || !live.join("gains.jsonl").is_file() { return; }
    let dir = temp_dir("live_copy");
    for f in ["errors.jsonl", "gains.jsonl", "routing.jsonl"] {
        if live.join(f).is_file() { let _ = fs::copy(live.join(f), dir.join(f)); }
    }
    let tr = dir.join("empty_tr");
    fs::create_dir_all(&tr).unwrap();
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let t0 = std::time::Instant::now();
    let snap_warm = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let warm_ms = t0.elapsed().as_millis();
    assert!(warm_ms < 50, "warm cached snapshot must be < 50ms, took {warm_ms}ms");
    let list = query_problems(&snap_warm, &ProblemFilter::default());
    assert!(list.counts.open > 0);
    let pre_write_clusters: Vec<_> = list
        .problems
        .iter()
        .filter(|p| p.category == "Pre-write syntax validation rejection")
        .collect();
    assert!(
        pre_write_clusters.len() <= 2,
        "Pre-write syntax errors must collapse cleanly, got {} clusters: {:?}",
        pre_write_clusters.len(),
        pre_write_clusters.iter().map(|p| (&p.title, p.occurrences)).collect::<Vec<_>>()
    );
    assert!(parse_json(&problems_list_to_json(&list)).is_ok());
    let clean_stats_raw = build_central_stats_json(&snap, true);
    let clean_stats = parse_json(&clean_stats_raw).expect("valid clean stats json");
    let clean_gain_projs = clean_stats.as_object().unwrap().get("globalGain").unwrap().as_object().unwrap().get("projects").unwrap().as_array().unwrap();
    assert!(
        clean_gain_projs.iter().all(|p| {
            let r = p.as_object().unwrap().get("projectRoot").unwrap().as_str().unwrap();
            !r.starts_with("/tmp/") && !r.contains("/worktrees/")
        }),
        "clean stats globalGain.projects must exclude /tmp/ and /worktrees/"
    );
    let full_stats_raw = build_central_stats_json(&snap, false);
    assert!(parse_json(&full_stats_raw).is_ok());
    assert!(clean_stats_raw.len() <= full_stats_raw.len());
    let _ = fs::remove_dir_all(&dir);
}
