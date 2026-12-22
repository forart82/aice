use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::analyze::{AnalyzeOptions, analyze_project};
use aice_telemetry::economics::compute_project_systemic_economics;
use aice_telemetry::error_log::TelemetryErrorEvent;
use aice_telemetry::ledger::append_event;
use aice_telemetry::{
    GainQuery, TelemetryEvent, analyze_report_to_json, build_gain_report,
    format_global_gain_dashboard, gain_report_to_json,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_turn_econ_{tag}_{}_{seq}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct EventSpec<'a> {
    ts_ms: u64,
    file_path: &'a str,
    multi_files: &'a [&'a str],
    op: &'a str,
    is_write: bool,
    is_search: bool,
    native_cl100k: usize,
    aice_cl100k: usize,
    realistic_native: Option<usize>,
}

fn make_event(s: EventSpec<'_>) -> TelemetryEvent {
    let rn = s.realistic_native.unwrap_or(s.native_cl100k);
    TelemetryEvent {
        timestamp_ms: s.ts_ms,
        timestamp: "2026-12-17T07:00:00.000Z".into(),
        project_root: "/home/test/symfony_shop".into(),
        project_name: "symfony_shop".into(),
        file_path: s.file_path.into(),
        multi_files: s.multi_files.iter().map(|v| (*v).to_string()).collect(),
        language: "PHP".into(),
        operation: s.op.into(),
        surface: "cli".into(),
        agent: "cli".into(),
        is_write: s.is_write,
        is_search_mode: s.is_search,
        native_chars: s.native_cl100k * 4,
        aice_chars: s.aice_cl100k * 4,
        saved_chars: (s.native_cl100k * 4) as isize - (s.aice_cl100k * 4) as isize,
        native_cl100k: s.native_cl100k,
        aice_cl100k: s.aice_cl100k,
        saved_cl100k: s.native_cl100k as isize - s.aice_cl100k as isize,
        native_o200k: s.native_cl100k,
        aice_o200k: s.aice_cl100k,
        saved_o200k: s.native_cl100k as isize - s.aice_cl100k as isize,
        realistic_native_cl100k: s.realistic_native,
        realistic_saved_cl100k: Some(rn as isize - s.aice_cl100k as isize),
        native_write_out_cl100k: None,
        aice_write_out_cl100k: None,
        preserved_trivia_tokens: 0,
        structural_compression_pct: None,
        wasted_input_tokens: None,
        hook_routed: false,
        content_hash: format!("h_{}_{}", s.ts_ms, s.file_path),
        aice_version: None,
        read_flags: Vec::new(),
    }
}

fn read_ev(ts_ms: u64, file: &str, native: usize, aice: usize, rn: Option<usize>) -> TelemetryEvent {
    make_event(EventSpec {
        ts_ms,
        file_path: file,
        multi_files: &[],
        op: "read",
        is_write: false,
        is_search: false,
        native_cl100k: native,
        aice_cl100k: aice,
        realistic_native: rn,
    })
}

fn splice_ev(ts_ms: u64, file: &str, native: usize, aice: usize) -> TelemetryEvent {
    make_event(EventSpec {
        ts_ms,
        file_path: file,
        multi_files: &[],
        op: "splice",
        is_write: true,
        is_search: false,
        native_cl100k: native,
        aice_cl100k: aice,
        realistic_native: Some(native),
    })
}

fn search_ev(ts_ms: u64, file: &str, multi: &[&str], native: usize, aice: usize) -> TelemetryEvent {
    make_event(EventSpec {
        ts_ms,
        file_path: file,
        multi_files: multi,
        op: "read",
        is_write: false,
        is_search: true,
        native_cl100k: native,
        aice_cl100k: aice,
        realistic_native: Some(native),
    })
}

fn make_splice_error(ts_ms: u64, file_path: &str, msg: &str) -> TelemetryErrorEvent {
    TelemetryErrorEvent {
        timestamp_ms: ts_ms,
        project_root: "/home/test/symfony_shop".into(),
        project_name: "symfony_shop".into(),
        file_path: file_path.into(),
        operation: "splice".into(),
        surface: "cli".into(),
        agent: "cli".into(),
        error_message: msg.into(),
        wasted_input_tokens: Some(40),
        aice_version: None,
    }
}

#[test]
fn empty_and_single_call_overhead_without_turn_gain_are_honest() {
    let empty = compute_project_systemic_economics(&[], &[]);
    assert_eq!(empty.estimated_turns_saved, 0);
    assert_eq!(empty.single_call_token_overhead_cl100k, 0);
    assert_eq!(empty.turn_efficiency_verdict, "NEUTRAL");

    // Rich metadata/framing on a tiny single-file read that saves 0 turns must be disclosed honestly.
    let bloated_single = vec![read_ev(1_000, "src/tiny.php", 20, 55, Some(20))];
    let econ = compute_project_systemic_economics(&bloated_single, &[]);
    assert_eq!(econ.estimated_turns_saved, 0);
    assert_eq!(econ.single_call_token_overhead_cl100k, 35);
    assert_eq!(econ.turn_efficiency_verdict, "TOKEN-OVERHEAD-NO-TURN-GAIN");
}

#[test]
fn rich_cross_language_search_to_direct_splice_saves_turns_and_discloses_overhead() {
    // Turn 1: aice search with AST + relations + git metadata costs +80 single-call tokens
    // over raw rg (180 vs 100), but surfaces both OrderController.php and show.html.twig.
    // Turn 2: agent directly splices both files with zero follow-up read turn.
    let events = vec![
        search_ev(
            10_000,
            "<multi-context>",
            &["src/Controller/OrderController.php", "templates/order/show.html.twig"],
            100,
            180,
        ),
        splice_ev(30_000, "src/Controller/OrderController.php", 80, 60),
        splice_ev(30_010, "templates/order/show.html.twig", 50, 40),
    ];
    let econ = compute_project_systemic_economics(&events, &[]);
    assert_eq!(econ.inline_context_turns_saved, 1);
    assert_eq!(econ.estimated_turns_saved, 1);
    assert_eq!(econ.single_call_token_overhead_cl100k, 80);
    assert_eq!(econ.turn_efficiency_verdict, "TURN-REDUCING");

    // Hostile counterfactual 1: dead-end multi-file search with +80t metadata overhead
    // and ZERO direct splices MUST NOT claim turn savings.
    let dead_end_search = vec![search_ev(
        10_000,
        "<multi-context>",
        &["src/Controller/OrderController.php", "templates/order/show.html.twig"],
        100,
        180,
    )];
    let dead_econ = compute_project_systemic_economics(&dead_end_search, &[]);
    assert_eq!(dead_econ.inline_context_turns_saved, 0);
    assert_eq!(dead_econ.estimated_turns_saved, 0);
    assert_eq!(dead_econ.single_call_token_overhead_cl100k, 80);
    assert_eq!(dead_econ.turn_efficiency_verdict, "TOKEN-OVERHEAD-NO-TURN-GAIN");

    // Hostile counterfactual 2: single-file search followed by a separate read of that SAME file
    // gets ZERO inline turn-saving credit AND incurs a sequential follow-up pagination penalty (-1).
    let followup_read = vec![
        search_ev(10_000, "src/OrderController.php", &[], 50, 90),
        read_ev(30_000, "src/OrderController.php", 200, 120, Some(200)),
        splice_ev(50_000, "src/OrderController.php", 60, 50),
    ];
    let cf_econ = compute_project_systemic_economics(&followup_read, &[]);
    assert_eq!(cf_econ.inline_context_turns_saved, 0);
    assert_eq!(cf_econ.sequential_pagination_turns, 1);
    assert_eq!(cf_econ.single_call_token_overhead_cl100k, 40);
    assert_eq!(cf_econ.estimated_turns_saved, -1);
    assert_eq!(cf_econ.turn_efficiency_verdict, "TURN-CONSUMING");
}

#[test]
fn batched_reads_large_outline_slices_and_pagination_penalties_are_conservative() {
    // 1. Batched multi-file read credits 0 turns (Step 30: modern agents invoke parallel native reads in 1 turn).
    let many_files: Vec<String> = (0..16).map(|i| format!("src/f{i}.php")).collect();
    let many_refs: Vec<&str> = many_files.iter().map(String::as_str).collect();
    let batch_ev = vec![make_event(EventSpec {
        ts_ms: 10_000,
        file_path: "<multi-context>",
        multi_files: &many_refs,
        op: "context",
        is_write: false,
        is_search: false,
        native_cl100k: 1_200,
        aice_cl100k: 600,
        realistic_native: Some(1_200),
    })];
    let batch_econ = compute_project_systemic_economics(&batch_ev, &[]);
    assert_eq!(batch_econ.eliminated_followup_read_turns, 0);
    assert_eq!(batch_econ.estimated_turns_saved, 0);
    assert_eq!(batch_econ.turn_efficiency_verdict, "NEUTRAL");

    // 2. Truly large-file (>= 12,000 tok) outline -> targeted slice saves 1 pagination turn; smaller files do not.
    let large_outline_slice = vec![
        make_event(EventSpec {
            ts_ms: 10_000,
            file_path: "src/HugeService.php",
            multi_files: &[],
            op: "outline",
            is_write: false,
            is_search: false,
            native_cl100k: 14_000,
            aice_cl100k: 450,
            realistic_native: Some(14_000),
        }),
        read_ev(25_000, "src/HugeService.php", 14_000, 220, Some(300)),
    ];
    let lg_econ = compute_project_systemic_economics(&large_outline_slice, &[]);
    assert_eq!(lg_econ.eliminated_followup_read_turns, 1);
    assert_eq!(lg_econ.sequential_pagination_turns, 0);
    assert_eq!(lg_econ.estimated_turns_saved, 1);

    let tiny_outline_slice = vec![
        make_event(EventSpec {
            ts_ms: 10_000,
            file_path: "src/Small.php",
            multi_files: &[],
            op: "outline",
            is_write: false,
            is_search: false,
            native_cl100k: 200,
            aice_cl100k: 80,
            realistic_native: Some(200),
        }),
        read_ev(25_000, "src/Small.php", 200, 70, Some(90)),
    ];
    let tiny_econ = compute_project_systemic_economics(&tiny_outline_slice, &[]);
    assert_eq!(tiny_econ.eliminated_followup_read_turns, 0);
    assert_eq!(tiny_econ.estimated_turns_saved, 0);

    // 3. Sequential pagination loop produces negative estimated_turns_saved (never clamped).
    let pag_events = vec![
        read_ev(10_000, "src/Big.php", 900, 400, Some(400)),
        read_ev(30_000, "src/Big.php", 900, 400, Some(400)),
        read_ev(50_000, "src/Big.php", 900, 400, Some(400)),
    ];
    let pag_econ = compute_project_systemic_economics(&pag_events, &[]);
    assert_eq!(pag_econ.sequential_pagination_turns, 2);
    assert_eq!(pag_econ.estimated_turns_saved, -2);
    assert_eq!(pag_econ.turn_efficiency_verdict, "TURN-CONSUMING");
}

#[test]
fn partial_commit_retry_savings_vs_total_rollback_and_unhealthy_splice_gate() {
    // 1. Total rollback failure: 0 valid writes committed + 1 splice error -> -1 turn, TURN-CONSUMING.
    let err_only = vec![make_splice_error(10_000, "src/Broken.php", "SyntaxFirewall rejected")];
    let rb_econ = compute_project_systemic_economics(&[], &err_only);
    assert_eq!(rb_econ.partial_commit_turns_saved, 0);
    assert_eq!(rb_econ.failed_retry_turns, 1);
    assert_eq!(rb_econ.estimated_turns_saved, -1);
    assert_eq!(rb_econ.turn_efficiency_verdict, "TURN-CONSUMING");

    // 2. Partial-commit batch: 2 valid files committed + 1 broken file at same timestamp
    // saves 1 full-batch rollback turn vs total rollback, yet NEVER falsely claims TURN-REDUCING.
    let partial_writes = vec![
        splice_ev(10_000, "src/OrderController.php", 80, 60),
        splice_ev(10_005, "src/AdminOrderController.php", 80, 60),
    ];
    let partial_errs = vec![make_splice_error(
        10_012,
        "templates/order/show.html.twig",
        "PARTIAL 2/3 written; syntax error at L14",
    )];
    let part_econ = compute_project_systemic_economics(&partial_writes, &partial_errs);
    assert_eq!(part_econ.partial_commit_turns_saved, 1);
    assert_eq!(part_econ.failed_retry_turns, 1);
    assert_eq!(part_econ.estimated_turns_saved, 0);
    assert_eq!(part_econ.turn_efficiency_verdict, "TURN-CONSUMING");

    // 3. Positive turn savings on reads/search + unhealthy splice error rate (>5%) -> MIXED, not TURN-REDUCING.
    let mixed_events = vec![
        search_ev(
            1_000,
            "<multi-context>",
            &["src/OrderController.php", "src/AdminOrderController.php"],
            100,
            140,
        ),
        splice_ev(20_000, "src/OrderController.php", 80, 60),
    ];
    let mixed_errs = vec![make_splice_error(20_015, "src/AdminOrderController.php", "PARTIAL 1/2")];
    let mixed_econ = compute_project_systemic_economics(&mixed_events, &mixed_errs);
    assert_eq!(mixed_econ.estimated_turns_saved, 1);
    assert!(mixed_econ.splice_error_rate_pct > 5.0);
    assert_eq!(mixed_econ.turn_efficiency_verdict, "MIXED");
}

#[test]
fn turn_first_fields_serialize_cleanly_in_gain_and_analyze_reports() {
    let tmp = unique_temp_dir("json_parity");
    let ws = tmp.join("symfony_shop");
    fs::create_dir_all(ws.join("src")).expect("mkdir src");
    fs::write(ws.join("src/OrderController.php"), "<?php // demo\n").expect("write php");
    let gains = tmp.join("gains.jsonl");

    let mut ev1 = search_ev(
        10_000,
        "<multi-context>",
        &["src/OrderController.php", "templates/order/show.html.twig"],
        100,
        165,
    );
    ev1.project_root = ws.to_string_lossy().into_owned();
    let mut ev2 = splice_ev(30_000, "src/OrderController.php", 80, 60);
    ev2.project_root = ws.to_string_lossy().into_owned();
    append_event(&gains, &ev1).expect("append ev1");
    append_event(&gains, &ev2).expect("append ev2");

    let report = build_gain_report(&GainQuery {
        telemetry_path: Some(gains.clone()),
        drop_ephemeral: false,
        ..Default::default()
    });
    assert_eq!(report.economics.estimated_turns_saved, 1);
    assert_eq!(report.economics.single_call_token_overhead_cl100k, 65);
    assert_eq!(report.economics.turn_efficiency_verdict, "TURN-REDUCING");

    let json_str = gain_report_to_json(&report);
    let parsed = parse_json(&json_str).expect("valid gain json");
    let obj = parsed.as_object().expect("root obj");
    assert_eq!(obj.get("estimatedTurnsSaved").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(obj.get("singleCallTokenOverheadCl100k").and_then(JsonValue::as_u64), Some(65));
    assert_eq!(
        obj.get("turnEfficiencyVerdict").and_then(JsonValue::as_str),
        Some("TURN-REDUCING")
    );
    assert_eq!(obj.get("inlineContextTurnsSaved").and_then(JsonValue::as_u64), Some(1));

    let dash = format_global_gain_dashboard(&report);
    assert!(dash.contains("TURN-REDUCING"), "dashboard missing turn verdict: {dash}");
    assert!(dash.contains("+65t"), "dashboard must disclose single-call overhead: {dash}");

    let empty_transcripts = tmp.join("transcripts");
    fs::create_dir_all(&empty_transcripts).expect("mkdir transcripts");
    let analyze = analyze_project(&AnalyzeOptions {
        project: Some(ws.to_string_lossy().into_owned()),
        telemetry_path: Some(gains),
        transcripts_dir: Some(empty_transcripts),
    });
    assert_eq!(analyze.end_to_end_economics.estimated_turns_saved, 1);
    assert_eq!(analyze.end_to_end_economics.single_call_token_overhead_cl100k, 65);
    assert_eq!(analyze.end_to_end_economics.turn_efficiency_verdict, "TURN-REDUCING");
    let analyze_json = analyze_report_to_json(&analyze);
    let ap = parse_json(&analyze_json).expect("valid analyze json");
    let e2e = ap.as_object().unwrap().get("endToEndEconomics").unwrap().as_object().unwrap();
    assert_eq!(e2e.get("estimatedTurnsSaved").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(e2e.get("singleCallTokenOverheadCl100k").and_then(JsonValue::as_u64), Some(65));
    assert_eq!(e2e.get("turnEfficiencyVerdict").and_then(JsonValue::as_str), Some("TURN-REDUCING"));

    let _ = fs::remove_dir_all(&tmp);
    let _ = Path::new("");
}
