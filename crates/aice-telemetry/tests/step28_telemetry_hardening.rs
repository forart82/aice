use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    CentralTelemetryCache, GainQuery, ProblemFilter, build_central_stats_json,
    build_gain_report, build_gain_report_from_slices, compute_honest_distribution,
    evaluate_system_health, gain_report_to_json, get_problem_detail_paged,
    load_central_problems_snapshot, problem_detail_to_json, problems_list_to_json,
    query_problems,
};
use aice_telemetry::analyze_transcript::{discover_transcript_files, discover_transcript_files_in_dirs};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step28_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn step28_03_direct_probe_brain_skips_steps_scratch_and_conversations() {
    let root = fresh_dir("direct_probe");
    let brain = root.join("brain");
    let convs = root.join("conversations");
    let u1 = "7122cb3e-4d17-49c5-a556-94614794e75d";
    let u2 = "6588dcea-187d-4681-a057-50c76fe1b47d";

    let log1 = brain.join(u1).join(".system_generated/logs/transcript.jsonl");
    let full1 = brain.join(u1).join(".system_generated/logs/transcript_full.jsonl");
    let step_decoy = brain.join(u1).join(".system_generated/steps/10/decoy.jsonl");
    let scratch_decoy = brain.join(u1).join("scratch/notes.jsonl");
    let full2_only = brain.join(u2).join(".system_generated/logs/transcript_full.jsonl");
    let conv_decoy = convs.join("should_never_be_scanned.jsonl");

    for p in [&log1, &full1, &step_decoy, &scratch_decoy, &full2_only, &conv_decoy] {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "{}\n").unwrap();
    }

    let found = discover_transcript_files_in_dirs(std::slice::from_ref(&brain), &[], None);
    assert_eq!(found.len(), 2, "brain direct-probe must find primary + fallback-only transcript, got {found:?}");
    assert!(found.contains(&log1), "must find transcript.jsonl");
    assert!(found.contains(&full2_only), "must fall back to transcript_full.jsonl when primary absent");
    assert!(!found.contains(&full1), "must skip transcript_full.jsonl when primary exists");
    assert!(!found.contains(&step_decoy), "must NEVER descend into .system_generated/steps/");
    assert!(!found.contains(&scratch_decoy), "must NEVER descend into scratch/");

    // Claude / Codex / explicit non-brain dirs keep recursive discovery
    let claude = root.join("claude_projects/-home-u-proj");
    let codex = root.join("codex_sessions/2026/12/20");
    fs::create_dir_all(&claude).unwrap();
    fs::create_dir_all(&codex).unwrap();
    let cf = claude.join("sess.jsonl");
    let xf = codex.join("rollout.jsonl");
    fs::write(&cf, "{}\n").unwrap();
    fs::write(&xf, "{}\n").unwrap();
    let rec_claude = discover_transcript_files(Some(&root.join("claude_projects")));
    let rec_codex = discover_transcript_files(Some(&root.join("codex_sessions")));
    assert_eq!(rec_claude, vec![cf]);
    assert_eq!(rec_codex, vec![xf]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn step28_03_sqlite_btree_multipage_overflow_wal_and_corrupt_guard() {
    let root = fresh_dir("sqlite_btree");
    let db = root.join("conversation_summaries.db");

    // Build a real multi-page SQLite 3 WAL DB with huge FTS decoy table + overflow BLOBs + WAL update
    let py_script = r#"
import sqlite3, sys, os
db_path = sys.argv[1]
con = sqlite3.connect(db_path)
con.execute("PRAGMA page_size = 4096")
con.execute("PRAGMA journal_mode = WAL")
con.execute("PRAGMA wal_autocheckpoint = 0")
con.execute("""
CREATE TABLE `conversation_summaries` (
  `conversation_id` text,
  `title` text NOT NULL DEFAULT "",
  `preview` text NOT NULL DEFAULT "",
  `step_count` integer NOT NULL DEFAULT 0,
  `last_modified_time` datetime NOT NULL,
  `workspace_uris` text NOT NULL,
  `raw_summary` BLOB,
  PRIMARY KEY (`conversation_id`)
)
""")
con.execute("CREATE TABLE conversations_fts_data(id INTEGER PRIMARY KEY, block BLOB)")
# Insert >2MB of FTS decoy pages (must be skipped!)
blob_big = b"Z" * 8000
for i in range(300):
    con.execute("INSERT INTO conversations_fts_data VALUES (?, ?)", (i + 1, blob_big))
# Insert 120 real conversation_summaries rows, some with huge preview+raw_summary forcing overflow pages
for i in range(120):
    uid = f"11111111-2222-3333-4444-{i:012d}"
    preview = ("P" * 450) if i % 3 == 0 else "short"
    ws = f'["file:///home/forart/dev/proj_{i % 5}"]'
    raw = b"R" * 5000 if i % 4 == 0 else b"r" * 20
    con.execute(
        "INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?)",
        (uid, f"title {i}", preview, i, "2026-12-20T18:00:00Z", ws, raw),
    )
con.commit()
con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
# Now write a committed WAL update for row 0 + insert a brand new WAL-only row
con.execute(
    "UPDATE conversation_summaries SET workspace_uris = ? WHERE conversation_id = ?",
    ('["file:///home/forart/dev/wal%20updated"]', "11111111-2222-3333-4444-000000000000"),
)
con.execute(
    "INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?)",
    ("99999999-8888-7777-6666-555555555555", "wal new", "p", 1, "2026-12-21T00:00:00Z", '["file:///home/forart/dev/wal_only_repo"]', b"x"),
)
con.commit()
con.close()
"#;
    let st = Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .arg(&db)
        .status()
        .expect("run python3 sqlite3 fixture generator");
    assert!(st.success(), "python3 sqlite3 generator failed");

    let (map, status) = aice_telemetry::load_agy_db_workspaces_with_status(std::slice::from_ref(&root));
    assert_eq!(status.status, "ok", "expected ok status, got {status:?}");
    assert_eq!(map.len(), 121, "must load all 120 main + 1 WAL-only rows");
    assert_eq!(
        map.get("11111111-2222-3333-4444-000000000000").map(Vec::as_slice),
        Some(&["/home/forart/dev/wal updated".to_string()][..]),
        "WAL update + percent decode must override base page"
    );
    assert_eq!(
        map.get("99999999-8888-7777-6666-555555555555").map(Vec::as_slice),
        Some(&["/home/forart/dev/wal_only_repo".to_string()][..]),
        "WAL-only newly inserted row must be visible"
    );
    assert!(
        status.pages_read < 200,
        "must skip FTS decoy pages (pages_read={} should be << total DB pages ~700)",
        status.pages_read
    );

    // Hostile corrupt DB guard: random garbage / truncated header must never panic
    let corrupt_root = fresh_dir("sqlite_corrupt");
    fs::write(corrupt_root.join("conversation_summaries.db"), b"SQLite format 3\x00corrupt_garbage_bytes").unwrap();
    let (cmap, cstat) = aice_telemetry::load_agy_db_workspaces_with_status(std::slice::from_ref(&corrupt_root));
    assert!(cmap.is_empty());
    assert_ne!(cstat.status, "ok");

    // Live read-only smoke check on real >160 MiB conversation_summaries.db if present on host
    if let Ok(home) = std::env::var("HOME") {
        let live_root = PathBuf::from(home).join(".gemini/antigravity-cli");
        let live_db = live_root.join("conversation_summaries.db");
        if live_db.is_file() && fs::metadata(&live_db).map(|m| m.len()).unwrap_or(0) > 160 * 1024 * 1024 {
            let (lmap, lstat) = aice_telemetry::load_agy_db_workspaces_with_status(&[live_root]);
            assert_eq!(lstat.status, "ok", "live >160MiB DB must load cleanly: {lstat:?}");
            assert!(lstat.entries_loaded > 5_000, "live DB must load >5000 workspaces, got {}", lstat.entries_loaded);
            assert!(lstat.pages_read < 15_000, "live DB must skip FTS tables, read {} pages", lstat.pages_read);
            assert_eq!(
                lmap.get("7122cb3e-4d17-49c5-a556-94614794e75d").and_then(|v| v.first()).map(String::as_str),
                Some("/home/forart/dev/ada"),
                "live DB must resolve 7122cb3e -> /home/forart/dev/ada"
            );
            assert_eq!(
                lmap.get("022ab6fe-8e1c-4a7d-b7cf-2c5bba609fe6").and_then(|v| v.first()).map(String::as_str),
                Some("/home/forart/dev/aice"),
                "live DB must resolve 022ab6fe -> /home/forart/dev/aice"
            );
        }
    }

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&corrupt_root);
}

#[test]
fn step28_03_ephemeral_filter_before_cap_and_per_source_fair_quotas() {
    let root = fresh_dir("fair_quota");
    let agy_cli = root.join("agy_cli/brain");
    let agy_ide = root.join("agy_ide/brain");
    let claude = root.join("claude/projects/-home-forart-dev-ada");
    let claude_tmp = root.join("claude/projects/-tmp-aice-bench-HO32-run");
    let codex = root.join("codex/sessions/2026/12/20");

    for d in [&agy_cli, &agy_ide, &claude, &claude_tmp, &codex] {
        fs::create_dir_all(d).unwrap();
    }

    // Create 10 real older agy-cli sessions, 3 agy-ide, 4 claude real, 2 claude ephemeral, 3 codex real
    let mut db_rows = Vec::new();
    for i in 0..10 {
        let uid = format!("aaaaaaaa-0000-0000-0000-{i:012}");
        let p = agy_cli.join(&uid).join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "{\"step_index\":0,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[]}\n").unwrap();
        db_rows.push((uid, "/home/forart/dev/ada".to_string()));
    }
    for i in 0..3 {
        let uid = format!("bbbbbbbb-0000-0000-0000-{i:012}");
        let p = agy_ide.join(&uid).join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "{\"step_index\":0,\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[]}\n").unwrap();
        db_rows.push((uid, "/home/forart/dev/jc_ai".to_string()));
    }
    for i in 0..4 {
        fs::write(claude.join(format!("c_{i}.jsonl")), "{\"role\":\"assistant\",\"cwd\":\"/home/forart/dev/ada\",\"message\":{\"content\":[]}}\n").unwrap();
    }
    for i in 0..2 {
        fs::write(claude_tmp.join(format!("ct_{i}.jsonl")), "{\"role\":\"assistant\",\"cwd\":\"/tmp/aice_bench_HO32_run\",\"message\":{\"content\":[]}}\n").unwrap();
    }
    for i in 0..3 {
        fs::write(codex.join(format!("x_{i}.jsonl")), "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/home/forart/dev/aice\"}}\n").unwrap();
    }

    // Sleep briefly so benchmark flood has strictly newer mtimes!
    std::thread::sleep(std::time::Duration::from_millis(20));

    // Flood 550 newer benchmark/ephemeral agy-cli transcripts!
    for i in 0..550 {
        let uid = format!("ffffffff-0000-0000-0000-{i:012}");
        let p = agy_cli.join(&uid).join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "{}\n").unwrap();
        let ws = match i % 4 {
            0 => format!("/tmp/aice_bench_HO32_task_{i}/repo"),
            1 => format!("/home/forart/dev/aice-stress-arena/run_{i}"),
            2 => format!("/home/forart/.gemini/antigravity-cli/worktrees/abc/swarm-worker-{i}"),
            _ => format!("/home/forart/dev/benchmarks/HO34_case_{i}"),
        };
        db_rows.push((uid, ws));
    }

    let db_map: std::collections::BTreeMap<String, Vec<String>> = db_rows
        .into_iter()
        .map(|(u, w)| (u, vec![w]))
        .collect();

    let (selected, ephem_skipped) = aice_telemetry::select_live_transcripts_from_sources(
        &[
            (aice_telemetry::TranscriptSource::AntigravityCli, agy_cli.clone()),
            (aice_telemetry::TranscriptSource::AntigravityIde, agy_ide.clone()),
            (aice_telemetry::TranscriptSource::ClaudeCode, root.join("claude/projects")),
            (aice_telemetry::TranscriptSource::Codex, root.join("codex/sessions")),
        ],
        &db_map,
        500,
    );

    assert_eq!(ephem_skipped, 552, "must skip all 550 agy benchmarks + 2 claude tmp benchmarks BEFORE cap");
    assert_eq!(selected.len(), 20, "must retain all 20 real sessions across all 4 sources without eviction");
    assert!(selected.iter().any(|p| p.to_string_lossy().contains("aaaaaaaa-0000")), "real agy-cli preserved");
    assert!(selected.iter().any(|p| p.to_string_lossy().contains("bbbbbbbb-0000")), "real agy-ide preserved");
    assert!(selected.iter().any(|p| p.to_string_lossy().contains("c_0.jsonl")), "real claude preserved");
    assert!(selected.iter().any(|p| p.to_string_lossy().contains("x_0.jsonl")), "real codex preserved");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn step28_03_slice_gain_report_parity_and_routing_independent_cache() {
    let dir = fresh_dir("slice_cache");
    let gains = dir.join("gains.jsonl");
    let errs = dir.join("errors.jsonl");
    let routing = dir.join("routing.jsonl");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    let g_lines = concat!(
        "{\"t\":1797800001000,\"r\":\"/home/u/alpha\",\"p\":\"alpha\",\"f\":\"src/a.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":1000,\"n1\":1000,\"a1\":250,\"n2\":990,\"a2\":245,\"rn\":500,\"rs\":250}\n",
        "{\"t\":1797800002000,\"r\":\"/tmp/aice_bench_HO31_x\",\"p\":\"bench\",\"f\":\"src/b.rs\",\"o\":\"read\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":4500,\"n1\":1000,\"a1\":1100,\"n2\":990,\"a2\":1090,\"rn\":1000,\"rs\":-100}\n"
    );
    let e_lines = "{\"timestamp\":1797800003000,\"projectRoot\":\"/home/u/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"errorMessage\":\"Hunk search block did not match target scope.\"}\n";
    let r_lines = "{\"timestamp\":1797800004000,\"projectRoot\":\"/home/u/alpha\",\"projectName\":\"alpha\",\"agent\":\"antigravity\",\"surface\":\"cli\",\"tool\":\"read_file\",\"target\":\"src/a.rs\",\"routing\":\"hook_routed\",\"reason\":\"ok\"}\n";

    fs::write(&gains, g_lines).unwrap();
    fs::write(&errs, e_lines).unwrap();
    fs::write(&routing, r_lines).unwrap();

    // Parity check: build_gain_report_from_slices vs build_gain_report
    let evs = aice_telemetry::load_telemetry_events(&gains, false);
    let err_evs = aice_telemetry::load_telemetry_errors(None, Some(&gains));
    let rt_evs = aice_telemetry::load_routing_events(&routing, false);

    for drop_ephem in [false, true] {
        let q = GainQuery { project: None, unique: false, telemetry_path: Some(gains.clone()), drop_ephemeral: drop_ephem };
        let from_disk = build_gain_report(&q);
        let from_slices = build_gain_report_from_slices(gains.clone(), &q, &evs, &err_evs, &rt_evs);
        assert_eq!(from_slices.total_operations, from_disk.total_operations);
        assert_eq!(from_slices.total_realistic_saved_cl100k, from_disk.total_realistic_saved_cl100k);
        assert_eq!(from_slices.economics.honest_distribution, from_disk.economics.honest_distribution);
        assert_eq!(from_slices.routing_stats, from_disk.routing_stats);
        assert_eq!(from_slices.projects.len(), from_disk.projects.len());
    }

    // Independent cache check: appending routing.jsonl MUST NOT re-parse gains.jsonl
    let mut cache = CentralTelemetryCache::default();
    let snap1 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let gains_ptr1 = snap1.gains_arc_ptr();
    assert_eq!(snap1.history_coverage.total_routing_rows, 1);

    std::thread::sleep(std::time::Duration::from_millis(15));
    let mut r2 = r_lines.to_string();
    r2.push_str("{\"timestamp\":1797800009000,\"projectRoot\":\"/home/u/alpha\",\"projectName\":\"alpha\",\"agent\":\"antigravity\",\"surface\":\"cli\",\"tool\":\"read_file\",\"target\":\"src/b.rs\",\"routing\":\"hook_blocked\",\"reason\":\"native_tool_denied\"}\n");
    fs::write(&routing, r2).unwrap();

    let snap2 = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    assert_eq!(snap2.history_coverage.total_routing_rows, 2, "routing append must be reflected");
    assert_eq!(
        snap2.gains_arc_ptr(),
        gains_ptr1,
        "routing.jsonl append MUST reuse cached gains Arc without re-parsing gains.jsonl"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step28_04_all_8_detectors_real_2026_12_20_data_and_zero_false_positives() {
    let dir = fresh_dir("detectors8");
    let tr = dir.join("tr");
    let disabled_proj = dir.join("disabled_proj");
    let fake_home = dir.join("fake_home");
    fs::create_dir_all(&tr).unwrap();
    fs::create_dir_all(&disabled_proj).unwrap();
    fs::create_dir_all(fake_home.join(".gemini/config")).unwrap();

    // Seed real disabled project opt-out + conflicting GEMINI.md + active hook
    fs::write(disabled_proj.join("aice.config.json"), r#"{"enabled": false}"#).unwrap();
    fs::write(
        fake_home.join(".gemini/GEMINI.md"),
        "<!-- AICE:START v0.9.60 -->\n- ONLY MCP aice_read/aice_splice\n<!-- AICE:END -->\n3. **Surgical File Reads:** Never read a whole file over 150 lines at once; always pass `start_line` and `end_line` to `view_file`.\n",
    ).unwrap();
    fs::write(
        fake_home.join(".gemini/config/hooks.json"),
        r#"{"aice-guard":{"PreToolUse":[{"hooks":[{"command":"/home/forart/.local/bin/aice agents hook --hook=active","type":"command"}],"matcher":".*"}]}}"#,
    ).unwrap();

    // 1. Real 2026-12-20 transcript 7122cb3e: hook_denial_storm + hook_forced_help_turn + swarm_no_mcp_cli_fallback + slow aice (>5s) + non-aice npm bg (must NOT trigger timeout!)
    let tr_7122 = concat!(
        r#"{"step_index":0,"source":"SYSTEM","type":"SYSTEM_MESSAGE","created_at":"2026-12-20T18:07:37Z","content":"Your assignment (recorded on the board as #32 for @backend-dev): work on /home/forart/dev/ada"}"#, "\n",
        r#"{"step_index":10,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:07:47Z","input_tokens":2792,"cache_read_tokens":29048,"output_tokens":605,"tool_calls":[{"name":"read_file","args":{"Path":"\"/home/forart/dev/ada/src/adapters/storage/paperStore.ts\"","StartLine":"280","EndLine":"315"}}]}"#, "\n",
        r#"{"step_index":11,"type":"GENERIC","status":"ERROR","error":"tool call denied by pre-tool hook: AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of read_file.","created_at":"2026-12-20T18:07:50Z","content":"Created At: 2026-12-20T19:07:50+01:00\nCompleted At: 2026-12-20T19:07:51+01:00\nEncountered error in step execution: tool call denied by pre-tool hook"}"#, "\n",
        r#"{"step_index":12,"type":"GENERIC","status":"ERROR","error":"tool call denied by pre-tool hook: AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of read_file.","created_at":"2026-12-20T18:07:50Z","content":"Created At: 2026-12-20T19:07:50+01:00\nCompleted At: 2026-12-20T19:07:51+01:00\nEncountered error in step execution: tool call denied by pre-tool hook"}"#, "\n",
        r#"{"step_index":19,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:07:56Z","input_tokens":2400,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/forart/dev/ada/src/app/dashboard/fleetInsights.ts:470-660\""}}]}"#, "\n",
        r#"{"step_index":20,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-20T18:07:57Z","content":"Created At: 2026-12-20T19:07:57+01:00\nCompleted At: 2026-12-20T19:08:04+01:00\nCommand exited with code 0.\n\nCommand output:\n// file: src/app/dashboard/fleetInsights.ts [L470-L660]"}"#, "\n",
        r#"{"step_index":75,"type":"GENERIC","status":"ERROR","error":"tool call denied by pre-tool hook: AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of write_file.","created_at":"2026-12-20T18:10:45Z","content":"Encountered error in step execution: tool call denied by pre-tool hook"}"#, "\n",
        r#"{"step_index":76,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:10:46Z","input_tokens":12189,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"which aice && aice --version 2>&1 || true\""}}]}"#, "\n",
        r#"{"step_index":78,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:10:52Z","input_tokens":2192,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice --help 2>&1 | head -n 50\""}}]}"#, "\n",
        r#"{"step_index":79,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:10:53Z","input_tokens":1500,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/forart/dev/ada/src/app/dashboard/api.ts --start 10\""}}]}"#, "\n",
        r#"{"step_index":130,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:13:54Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"npm run typecheck && npx vitest run\""}}]}"#, "\n",
        r#"{"step_index":131,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-20T18:13:55Z","content":"Created At: 2026-12-20T19:13:55+01:00\nTool is running as a background task with task id: 7122cb3e/task-131\nTask Description: npm run typecheck && npx vitest run"}"#, "\n"
    );

    // 2. Real 2026-12-20 transcript ad425b21: standalone backgrounded aice read + bogus /api/teams/overview test
    let tr_ad42 = concat!(
        r#"{"step_index":0,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:24:00Z","tool_calls":[{"name":"read_board","args":{"limit":"20"}}]}"#, "\n",
        r#"{"step_index":73,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:25:00Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"curl -s http://127.0.0.1/api/teams/overview\""}}]}"#, "\n",
        r#"{"step_index":74,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:25:05Z","input_tokens":3305,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"aice read /home/forart/dev/ada/src/app/dashboard/assets/app.js:640-715\""}}]}"#, "\n",
        r#"{"step_index":75,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-20T18:25:10Z","content":"Created At: 2026-12-20T19:25:10+01:00\nTool is running as a background task with task id: ad425b21/task-75\nTask Description: aice read src/app/dashboard/assets/app.js:640-715"}"#, "\n"
    );

    // 3. Real 2026-12-21 transcript 022ab6fe: disabled_project_turn1_trap
    let tr_022a = format!(
        concat!(
            r#"{{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T07:21:52Z","content":"Active Workspaces:\n- {dp}"}}"#, "\n",
            r#"{{"step_index":4,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T07:21:59Z","input_tokens":2869,"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"\"aice\"","ToolName":"\"aice_read\"","Arguments":"{{\"path\":\"{dp}/src/main.rs\"}}"}}}}]}}"#, "\n",
            r#"{{"step_index":5,"type":"GENERIC","status":"ERROR","error":"AICE is disabled for this project via aice.config.json (\"enabled\": false). Use native tools or run 'aice enable'.","created_at":"2026-12-21T07:22:10Z","content":"Encountered error in step execution: AICE is disabled for this project via aice.config.json"}}"#, "\n"
        ),
        dp = disabled_proj.display()
    );

    fs::write(tr.join("7122cb3e.jsonl"), tr_7122).unwrap();
    fs::write(tr.join("ad425b21.jsonl"), tr_ad42).unwrap();
    fs::write(tr.join("022ab6fe.jsonl"), tr_022a).unwrap();

    // 4. Gains: cli_output_spill (surface=cli, ac=13537 > 8800) + sliced_read_framing_bloat (rn=3038 < n1=40147, a1=3383 > rn)
    let gains_line = "{\"t\":1797839961868,\"r\":\"/home/forart/dev/ada\",\"p\":\"ada\",\"f\":\"src/core/backtest/replayEngine.ts\",\"l\":\"TypeScript\",\"o\":\"context\",\"a\":\"antigravity\",\"nc\":150584,\"ac\":13537,\"n1\":40147,\"a1\":3383,\"n2\":39263,\"a2\":3343,\"rn\":3038,\"rs\":-345,\"v\":\"0.9.60\",\"fl\":[\"sel:lines\"]}\n";
    fs::write(dir.join("gains.jsonl"), gains_line).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let resp = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });

    let cats: std::collections::BTreeSet<&str> = resp.problems.iter().map(|p| p.category.as_str()).collect();
    for expected in [
        "cli_output_spill",
        "hook_denial_storm",
        "hook_forced_help_turn",
        "swarm_no_mcp_cli_fallback",
        "sliced_read_framing_bloat",
        "cli_command_timeout_bg",
        "disabled_project_turn1_trap",
        "config_and_rule_health",
    ] {
        assert!(cats.contains(expected), "missing expected detector '{expected}'; found {cats:?}");
    }

    // Verify Mini Turn Replay exists on transcript detectors & non-aice npm bg did NOT trigger timeout
    let bg_prob = resp.problems.iter().find(|p| p.category == "cli_command_timeout_bg").unwrap();
    let bg_det = get_problem_detail_paged(&snap, &bg_prob.id, None, 0, 50).unwrap();
    assert!(
        bg_det.recent_occurrences.iter().all(|o| !o.message.contains("npm run typecheck")),
        "non-aice npm background task must NOT be flagged as cli_command_timeout_bg"
    );
    assert!(
        bg_det.recent_occurrences.iter().any(|o| !o.turn_replay.is_empty()),
        "cli_command_timeout_bg must include Mini Turn Replay"
    );
    for cat in ["hook_denial_storm", "hook_forced_help_turn", "swarm_no_mcp_cli_fallback", "disabled_project_turn1_trap"] {
        let p = resp.problems.iter().find(|x| x.category == cat).unwrap();
        let d = get_problem_detail_paged(&snap, &p.id, None, 0, 50).unwrap();
        assert!(d.recent_occurrences.iter().any(|o| !o.turn_replay.is_empty()), "{cat} must emit Mini Turn Replay");
    }

    // Verify bogus project roots NEVER appear
    for p in &resp.projects {
        assert_ne!(p.project_root, "/home/forart/dev", "must never truncate /home/forart/dev/ada to /home/forart/dev");
        assert_ne!(p.project_root, "/api/teams/overview", "must never treat API URL path as workspace root");
    }

    // 5. Verify config_and_rule_health directly with fake_home + disabled_proj
    let health = evaluate_system_health(
        Some(&fake_home),
        &[disabled_proj.display().to_string()],
        aice_telemetry::ConversationDbStatus {
            status: "ok".into(), db_bytes: 170_000_000, entries_loaded: 10_210, pages_read: 3035, message: "ok".into(),
        },
    );
    assert!(health.gemini_150_line_conflict, "must detect GEMINI.md 150-line conflict");
    assert_eq!(health.disabled_projects, vec![disabled_proj.display().to_string()]);
    assert!(health.active_hook_warning.is_some(), "must detect --hook=active");
    assert!(health.warnings.len() >= 3);

    // 6. Negative control: clean session MUST produce ZERO of the 8 detectors!
    let clean_dir = fresh_dir("clean_ctrl");
    let clean_tr = clean_dir.join("tr");
    let clean_home = clean_dir.join("home");
    fs::create_dir_all(&clean_tr).unwrap();
    fs::create_dir_all(clean_home.join(".gemini/config")).unwrap();
    fs::write(clean_home.join(".gemini/GEMINI.md"), "<!-- AICE:START v0.9.61 -->\n- Use aice_read\n<!-- AICE:END -->\n").unwrap();
    fs::write(clean_home.join(".gemini/config/hooks.json"), r#"{"aice-guard":{"PreToolUse":[{"hooks":[{"command":"aice agents hook --hook=advisory"}]}]}}"#).unwrap();

    let clean_session = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-20T18:00:00Z","content":"Active Workspaces:\n- /home/u/cleanproj"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:00:01Z","input_tokens":500,"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"\"aice\"","ToolName":"\"aice_read\"","Arguments":"{\"path\":\"/home/u/cleanproj/src/lib.rs\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"DONE","exit_code":0,"created_at":"2026-12-20T18:00:02Z","content":"Created At: 2026-12-20T19:00:01+01:00\nCompleted At: 2026-12-20T19:00:02+01:00\nOK"}"#, "\n",
        r#"{"step_index":3,"type":"PLANNER_RESPONSE","created_at":"2026-12-20T18:00:03Z","tool_calls":[{"name":"run_command","args":{"CommandLine":"\"cargo test --workspace\""}}]}"#, "\n",
        r#"{"step_index":4,"type":"GENERIC","status":"RUNNING","created_at":"2026-12-20T18:00:04Z","content":"Tool is running as a background task\nTask Description: cargo test --workspace"}"#, "\n"
    );
    fs::write(clean_tr.join("clean.jsonl"), clean_session).unwrap();
    fs::write(
        clean_dir.join("gains.jsonl"),
        "{\"t\":1797839961000,\"r\":\"/home/u/cleanproj\",\"p\":\"cleanproj\",\"f\":\"src/lib.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":800,\"n1\":1000,\"a1\":200,\"n2\":980,\"a2\":195,\"rn\":400,\"rs\":200}\n",
    ).unwrap();
    fs::write(clean_dir.join("errors.jsonl"), "").unwrap();
    fs::write(clean_dir.join("routing.jsonl"), "").unwrap();

    let mut clean_cache = CentralTelemetryCache::default();
    let clean_snap = load_central_problems_snapshot(&mut clean_cache, Some(&clean_dir), Some(&clean_tr));
    let clean_resp = query_problems(&clean_snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    assert!(clean_resp.problems.is_empty(), "clean control session must fire 0 problems, got {:?}", clean_resp.problems);
    let clean_health = evaluate_system_health(
        Some(&clean_home),
        &[],
        aice_telemetry::ConversationDbStatus { status: "ok".into(), db_bytes: 4096, entries_loaded: 10, pages_read: 2, message: "ok".into() },
    );
    assert!(!clean_health.gemini_150_line_conflict);
    assert!(clean_health.disabled_projects.is_empty());
    assert!(clean_health.active_hook_warning.is_none());
    assert!(clean_health.warnings.is_empty());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&clean_dir);
}

#[test]
fn step28_04_honest_distribution_history_coverage_and_paginated_detail() {
    let dir = fresh_dir("dist_paged");
    let tr = dir.join("tr");
    fs::create_dir_all(&tr).unwrap();

    // Adversarial outlier-illusion dataset:
    // 1 huge MCP outlier saving +50,000 tokens + 99 CLI losing sliced reads saving -10 each!
    // Mean is strongly positive (+49,010), yet median is -10 and 99% of calls lose tokens!
    let mut g_buf = String::new();
    g_buf.push_str("{\"t\":1797800000000,\"r\":\"/home/u/alpha\",\"p\":\"alpha\",\"f\":\"src/big.rs\",\"o\":\"read\",\"s\":\"mcp\",\"a\":\"antigravity\",\"nc\":240000,\"ac\":40000,\"n1\":60000,\"a1\":10000,\"n2\":60000,\"a2\":10000,\"rn\":60000,\"rs\":50000}\n");
    for i in 1..100 {
        g_buf.push_str(&format!(
            "{{\"t\":{},\"r\":\"/home/u/alpha\",\"p\":\"alpha\",\"f\":\"src/f_{i}.rs\",\"o\":\"read\",\"a\":\"antigravity\",\"nc\":4000,\"ac\":440,\"n1\":1000,\"a1\":110,\"n2\":1000,\"a2\":110,\"rn\":100,\"rs\":-10}}\n",
            1797800000000u64 + i * 1000
        ));
    }
    fs::write(dir.join("gains.jsonl"), &g_buf).unwrap();

    // Seed 125 error occurrences for pagination > 50 items (100 in alpha, 25 in beta)
    let mut e_buf = String::new();
    for i in 0..125u64 {
        let (root, name) = if i < 100 { ("/home/u/alpha", "alpha") } else { ("/home/u/beta", "beta") };
        e_buf.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"{root}\",\"projectName\":\"{name}\",\"filePath\":\"src/e_{i}.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"errorMessage\":\"Hunk search block did not match target scope.\"}}\n",
            1797810000000u64 + i * 1000
        ));
    }
    fs::write(dir.join("errors.jsonl"), &e_buf).unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    // Check HonestDistributionStats directly + in gain_report_to_json + in build_central_stats_json
    let evs = aice_telemetry::load_telemetry_events(&dir.join("gains.jsonl"), false);
    let dist = compute_honest_distribution(&evs);
    assert_eq!(dist.median_delta_cl100k, -10);
    assert_eq!(dist.p75_delta_cl100k, -10);
    assert_eq!(dist.losing_calls_count, 99);
    assert!((dist.losing_calls_pct - 99.0).abs() < 0.01);
    assert_eq!(dist.sliced_read_calls, 99);
    assert!((dist.sliced_read_win_pct - 0.0).abs() < 0.01);
    assert_eq!(dist.mcp_calls, 1);
    assert_eq!(dist.cli_calls, 99);
    assert!((dist.top50_outlier_share_pct - 100.0).abs() < 0.01);

    let gain_rep = build_gain_report(&GainQuery { project: None, unique: false, telemetry_path: Some(dir.join("gains.jsonl")), drop_ephemeral: false });
    let gain_json: JsonValue = parse_json(&gain_report_to_json(&gain_rep)).expect("valid gain json");
    let g_hd = gain_json.as_object().unwrap().get("honestDistribution").and_then(JsonValue::as_object).expect("honestDistribution in gain --json");
    assert_eq!(g_hd.get("medianDeltaCl100k").and_then(JsonValue::as_f64), Some(-10.0));
    assert_eq!(g_hd.get("losingCallsCount").and_then(JsonValue::as_u64), Some(99));

    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&dir), Some(&tr));
    let stats_json: JsonValue = parse_json(&build_central_stats_json(&snap, false)).expect("valid stats json");
    let s_obj = stats_json.as_object().unwrap();
    assert!(s_obj.contains_key("honestDistribution"), "build_central_stats_json must include honestDistribution");
    assert!(s_obj.contains_key("historyCoverage"), "build_central_stats_json must include historyCoverage");
    assert!(s_obj.contains_key("systemHealth"), "build_central_stats_json must include systemHealth");

    let list = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let list_json: JsonValue = parse_json(&problems_list_to_json(&list)).expect("valid list json");
    let l_obj = list_json.as_object().unwrap();
    let hc = l_obj.get("historyCoverage").and_then(JsonValue::as_object).expect("historyCoverage in list json");
    assert_eq!(hc.get("totalErrorRows").and_then(JsonValue::as_u64), Some(125));
    assert_eq!(hc.get("totalGainRows").and_then(JsonValue::as_u64), Some(100));
    assert!(l_obj.contains_key("systemHealth"), "problems_list_to_json must include systemHealth");

    // Pagination check across 125 error occurrences
    let err_prob = list.problems.iter().find(|p| p.occurrences == 125).expect("125-occ problem");
    let p1 = get_problem_detail_paged(&snap, &err_prob.id, None, 0, 50).unwrap();
    let p2 = get_problem_detail_paged(&snap, &err_prob.id, None, 50, 50).unwrap();
    let p3 = get_problem_detail_paged(&snap, &err_prob.id, None, 100, 50).unwrap();
    let p4 = get_problem_detail_paged(&snap, &err_prob.id, None, 200, 50).unwrap();
    assert_eq!(p1.total_occurrences, 125);
    assert_eq!(p1.recent_occurrences.len(), 50);
    assert!(p1.has_more);
    assert_eq!(p2.recent_occurrences.len(), 50);
    assert!(p2.has_more);
    assert_eq!(p3.recent_occurrences.len(), 25);
    assert!(!p3.has_more);
    assert_eq!(p4.recent_occurrences.len(), 0);
    assert!(!p4.has_more);
    assert_ne!(p1.recent_occurrences[0].file_path, p2.recent_occurrences[0].file_path);

    // Filter passthrough + extreme limit clamp
    let filtered = get_problem_detail_paged(
        &snap,
        &err_prob.id,
        Some(&ProblemFilter { project: Some("alpha".into()), hide_ephemeral: false, ..Default::default() }),
        0,
        999_999,
    ).unwrap();
    assert_eq!(filtered.total_occurrences, 100);
    assert_eq!(filtered.recent_occurrences.len(), 100);
    assert!(filtered.limit <= 500, "limit must be safely clamped");

    let det_json: JsonValue = parse_json(&problem_detail_to_json(&p1)).expect("valid detail json");
    let d_obj = det_json.as_object().unwrap();
    assert_eq!(d_obj.get("offset").and_then(JsonValue::as_u64), Some(0));
    assert_eq!(d_obj.get("limit").and_then(JsonValue::as_u64), Some(50));
    assert_eq!(d_obj.get("hasMore").and_then(JsonValue::as_bool), Some(true));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn step28_adversarial_wal_uncommitted_cycle_routing_burst_and_full_real_2026_12_20_copies() {
    // 1. Ephemeral path precision: real project names starting with 'ho' must NOT be falsely filtered
    assert!(!aice_telemetry::env::is_ephemeral_path(std::path::Path::new("/home/forart/dev/hollow-meridian")));
    assert!(!aice_telemetry::env::is_ephemeral_path(std::path::Path::new("/home/forart/dev/home_app")));
    assert!(!aice_telemetry::env::is_ephemeral_path(std::path::Path::new("/home/forart/dev/ho99_real")));
    assert!(aice_telemetry::env::is_ephemeral_path(std::path::Path::new("/home/forart/dev/aice-stress-arena")));
    assert!(aice_telemetry::env::is_ephemeral_path(std::path::Path::new("/tmp/aice_bench_HO34_case/repo")));

    // 2. Cyclic SQLite interior page pointer must terminate safely without infinite loop or panic
    let cyc_dir = fresh_dir("sqlite_cycle");
    let mut cyc = vec![0u8; 4096 * 2];
    cyc[0..16].copy_from_slice(b"SQLite format 3\0");
    cyc[16..18].copy_from_slice(&4096u16.to_be_bytes());
    cyc[100] = 0x05; // interior table b-tree on page 1 pointing back to page 1 & page 2
    cyc[103..105].copy_from_slice(&1u16.to_be_bytes());
    cyc[108..112].copy_from_slice(&2u32.to_be_bytes()); // rightmost = 2
    cyc[112..114].copy_from_slice(&200u16.to_be_bytes());
    cyc[200..204].copy_from_slice(&1u32.to_be_bytes()); // left child = 1 (self-cycle!)
    cyc[4096] = 0x05; // page 2 points back to page 2 (self-cycle!)
    cyc[4096 + 8..4096 + 12].copy_from_slice(&2u32.to_be_bytes());
    fs::write(cyc_dir.join("conversation_summaries.db"), &cyc).unwrap();
    let (cmap, cstat) = aice_telemetry::load_agy_db_workspaces_with_status(std::slice::from_ref(&cyc_dir));
    assert!(cmap.is_empty());
    assert_eq!(cstat.status, "error");
    assert!(cstat.pages_read <= 4, "cycle guard must halt immediately, read {}", cstat.pages_read);

    // 3. Routing-only hook_denial_storm + errors-only disabled_project_turn1_trap + DB error health
    let led_dir = fresh_dir("ledger_only_det");
    let empty_tr = led_dir.join("tr");
    fs::create_dir_all(&empty_tr).unwrap();
    fs::write(led_dir.join("gains.jsonl"), "").unwrap();
    fs::write(
        led_dir.join("errors.jsonl"),
        "{\"timestamp\":1797850000000,\"projectRoot\":\"/home/u/optout\",\"projectName\":\"optout\",\"filePath\":\"src/a.rs\",\"operation\":\"read\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"errorMessage\":\"AICE is disabled for this project via aice.config.json\"}\n",
    ).unwrap();
    fs::write(
        led_dir.join("routing.jsonl"),
        concat!(
            "{\"timestamp\":1797850001000,\"projectRoot\":\"/home/u/p\",\"projectName\":\"p\",\"agent\":\"antigravity\",\"surface\":\"cli\",\"tool\":\"read_file\",\"target\":\"a.rs\",\"routing\":\"hook_blocked\",\"reason\":\"denied\"}\n",
            "{\"timestamp\":1797850002000,\"projectRoot\":\"/home/u/p\",\"projectName\":\"p\",\"agent\":\"antigravity\",\"surface\":\"cli\",\"tool\":\"read_file\",\"target\":\"b.rs\",\"routing\":\"hook_blocked\",\"reason\":\"denied\"}\n",
            "{\"timestamp\":1797850003000,\"projectRoot\":\"/home/u/p\",\"projectName\":\"p\",\"agent\":\"antigravity\",\"surface\":\"cli\",\"tool\":\"write_file\",\"target\":\"c.rs\",\"routing\":\"hook_blocked\",\"reason\":\"denied\"}\n"
        ),
    ).unwrap();
    let mut cache = CentralTelemetryCache::default();
    let snap = load_central_problems_snapshot(&mut cache, Some(&led_dir), Some(&empty_tr));
    let resp = query_problems(&snap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
    let cats: std::collections::BTreeSet<&str> = resp.problems.iter().map(|p| p.category.as_str()).collect();
    assert!(cats.contains("hook_denial_storm"), "routing hook_blocked burst must fire hook_denial_storm");
    assert!(cats.contains("disabled_project_turn1_trap"), "errors.jsonl disabled rejection must fire disabled_project_turn1_trap");

    let db_err_health = evaluate_system_health(
        None,
        &[],
        aice_telemetry::ConversationDbStatus {
            status: "error".into(), db_bytes: 170_000_000, entries_loaded: 0, pages_read: 1, message: "corrupt".into(),
        },
    );
    assert!(db_err_health.warnings.iter().any(|w| w.code == "conversation_db_status" && w.severity == "error"));

    // 4. Real full copied 2026-12-20 transcripts (7122cb3e, 6588dcea, ad425b21, 022ab6fe) when present on host
    if let Ok(home) = std::env::var("HOME") {
        let brain = PathBuf::from(&home).join(".gemini/antigravity-cli/brain");
        let real_copy_dir = fresh_dir("real_2026_12_20_full");
        let real_tr = real_copy_dir.join("brain");
        let mut copied = 0usize;
        for uuid in [
            "7122cb3e-4d17-49c5-a556-94614794e75d",
            "6588dcea-187d-4681-a057-50c76fe1b47d",
            "ad425b21-4438-4ca5-bcb6-2e421b29ff9b",
            "022ab6fe-8e1c-4a7d-b7cf-2c5bba609fe6",
        ] {
            let src = brain.join(uuid).join(".system_generated/logs/transcript.jsonl");
            if src.is_file() {
                let dst = real_tr.join(uuid).join(".system_generated/logs/transcript.jsonl");
                fs::create_dir_all(dst.parent().unwrap()).unwrap();
                fs::copy(&src, &dst).unwrap();
                copied += 1;
            }
        }
        if copied == 4 {
            fs::write(real_copy_dir.join("gains.jsonl"), "").unwrap();
            fs::write(real_copy_dir.join("errors.jsonl"), "").unwrap();
            fs::write(real_copy_dir.join("routing.jsonl"), "").unwrap();
            let mut rcache = CentralTelemetryCache::default();
            let rsnap = load_central_problems_snapshot(&mut rcache, Some(&real_copy_dir), Some(&real_tr));
            let rlist = query_problems(&rsnap, &ProblemFilter { hide_ephemeral: false, ..Default::default() });
            let rcats: std::collections::BTreeSet<&str> = rlist.problems.iter().map(|p| p.category.as_str()).collect();
            for req in [
                "hook_denial_storm",
                "hook_forced_help_turn",
                "swarm_no_mcp_cli_fallback",
                "cli_command_timeout_bg",
                "disabled_project_turn1_trap",
            ] {
                assert!(rcats.contains(req), "full real 2026-12-20 transcripts missing detector '{req}', got {rcats:?}");
            }
            for p in &rlist.projects {
                assert_ne!(p.project_root, "/home/forart/dev", "real transcripts must not yield bogus /home/forart/dev");
                assert_ne!(p.project_root, "/api/teams/overview", "real transcripts must not yield bogus /api/teams/overview");
            }
        }
        let _ = fs::remove_dir_all(&real_copy_dir);
    }

    let _ = fs::remove_dir_all(&cyc_dir);
    let _ = fs::remove_dir_all(&led_dir);
}
