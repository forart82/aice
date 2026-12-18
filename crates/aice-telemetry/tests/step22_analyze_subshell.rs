//! Step 22_06: transcript shell parser must credit `aice` calls inside `$(...)` / backtick
//! command substitutions and after shell control-flow keywords, and must NEVER credit
//! literal/quoted text, arithmetic expansion, or non-aice subshells as `aice`.
//! All tests drive the real public transcript analyzer (`parse_transcript_sessions`) on
//! real transcript JSONL records — no mocked classification.
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_telemetry::analyze_transcript::{
    AnalyzedSessionSummary, discover_transcript_files, parse_transcript_sessions,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_s22_sub_{name}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Writes one authentic Claude Code JSONL session where each command is a separate `Bash`
/// tool_use in its own assistant message, then runs the real transcript analyzer on it.
fn analyze_bash(name: &str, cmds: &[&str]) -> AnalyzedSessionSummary {
    let root = fresh_dir(name);
    let proj = root.join("Proj_S22");
    fs::create_dir_all(&proj).unwrap();
    let encoded: String = proj
        .display()
        .to_string()
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '_' | '.' | ':' | ' ') { '-' } else { c })
        .collect();
    let tr_dir = root.join("claude_projects").join(encoded);
    fs::create_dir_all(&tr_dir).unwrap();
    let cwd = json_str(&proj.display().to_string());
    let mut jsonl = String::new();
    for (i, cmd) in cmds.iter().enumerate() {
        jsonl.push_str(&format!(
            "{{\"type\":\"assistant\",\"cwd\":{cwd},\"message\":{{\"id\":\"msg_{i}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t{i}\",\"name\":\"Bash\",\"input\":{{\"command\":{}}}}}]}}}}\n",
            json_str(cmd)
        ));
    }
    fs::write(tr_dir.join("session-s22.jsonl"), jsonl).unwrap();
    let files = discover_transcript_files(Some(&root.join("claude_projects")));
    let mut sessions = parse_transcript_sessions(&files, &proj);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(sessions.len(), 1, "exactly one matching session");
    sessions.remove(0)
}

fn aice_total(s: &AnalyzedSessionSummary) -> usize {
    s.aice_subcommands.values().sum()
}

fn map(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

/// Verbatim `PLANNER_RESPONSE` record (step_index 38) from the live Step 20 clean proof
/// `HO26_symfony_php_twig__gemini_aice_cli__r2` Antigravity transcript, whose missed
/// `aice find` caused `analyze.transcriptSummary.aiceToolCalls=21 outside [22, 22]`.
const HO26_R2_STEP38: &str = r#"{"step_index":38,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-17T20:52:25Z","model":"gemini-4-hydrogen-medium","input_tokens":2687,"cache_read_tokens":54993,"output_tokens":291,"tool_calls":[{"name":"run_command","args":{"CommandLine":"\"php tests/run_tests.php\"","WaitMsBeforeAsync":"5000","toolSummary":"\"Run full PHP test suite\""}},{"name":"run_command","args":{"CommandLine":"\"for f in $(aice find | awk '/\\\\.(php)$/ {print}' | tr -d '\\\\r'); do :; done; php -l src/Controller/AdminOrderController.php src/Controller/OrderController.php src/Dto/OrderSummary.php src/Entity/Order.php src/Entity/OrderLineItem.php src/Framework/AbstractController.php src/Framework/Autoloader.php src/Framework/Request.php src/Framework/Response.php src/Framework/TwigEngine.php src/Framework/TwigRuntimeError.php src/Repository/OrderRepository.php src/Service/AuthGuard.php src/Service/TaxCalc.php tests/OrderControllerTest.php tests/run_tests.php\"","WaitMsBeforeAsync":"5000","toolSummary":"\"Lint all PHP files under src/ and tests/\""}}]}"#;

#[test]
fn ho26_r2_verbatim_antigravity_record_credits_subshell_aice_find() {
    let root = fresh_dir("ho26_r2");
    let ws = root.join("HO26_ws");
    fs::create_dir_all(&ws).unwrap();
    let logs = root.join("brain/22062206-aaaa-4bbb-8ccc-220622062206/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let sys = format!(
        "{{\"step_index\":0,\"type\":\"SYSTEM_MESSAGE\",\"content\":{}}}\n",
        json_str(&format!("Active Workspaces:\n- {}", ws.display()))
    );
    fs::write(logs.join("transcript.jsonl"), format!("{sys}{HO26_R2_STEP38}\n")).unwrap();
    let files = discover_transcript_files(Some(&root.join("brain")));
    let sessions = parse_transcript_sessions(&files, &ws);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_eq!(s.aice_subcommands, map(&[("aice find", 1)]), "aice find inside $(... | awk | tr) MUST be credited");
    assert!(s.native_file_bypasses.is_empty(), "piped awk/tr inside the substitution are NOT file reads: {:?}", s.native_file_bypasses);
    assert_eq!(s.tool_calls_total, 2, "run_command(php tests) + aice find");
}

#[test]
fn ho26_r2_cli_for_loop_shape_credits_find_and_read() {
    let s = analyze_bash("for_loop", &["for f in $(aice find src | awk '{print $1}'); do aice read \"$f\"; done"]);
    assert_eq!(s.aice_subcommands, map(&[("aice find", 1), ("aice read", 1)]));
    assert!(s.native_file_bypasses.is_empty(), "piped awk MUST NOT be a native file read: {:?}", s.native_file_bypasses);
    assert_eq!(s.tool_calls_total, 2);
}

#[test]
fn nested_and_backtick_substitutions_credit_inner_aice() {
    let s = analyze_bash(
        "nested",
        &[
            "x=$(echo $(aice read src/lib.rs))",
            "echo $(echo $(aice find x))",
            "for f in `aice find --glob '*.rs'`; do aice search foo \"$f\"; done",
            "echo \"files: $(aice find --glob '*.php' | wc -l)\"",
        ],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice find", 3), ("aice read", 1), ("aice search", 1)]));
    assert!(s.native_file_bypasses.is_empty(), "{:?}", s.native_file_bypasses);
}

#[test]
fn control_flow_keywords_are_skipped_before_command_word() {
    let s = analyze_bash(
        "keywords",
        &[
            "if aice find; then aice read a.rs; elif aice search bar; then aice read b.rs; else aice read c.rs; fi",
            "while read -r f; do aice read \"$f\"; done < list.txt",
            "until aice verify; do sleep 1; done",
            "if ! AICE_HOOK_ROUTED=1 aice read d.rs; then echo miss; fi",
            "if aice verify; then echo ok; fi",
        ],
    );
    assert_eq!(
        s.aice_subcommands,
        map(&[("aice find", 1), ("aice read", 5), ("aice search", 1), ("aice verify", 2)])
    );
    assert_eq!(s.hook_routed_calls, 1, "AICE_HOOK_ROUTED=1 after `if !` still counts as hook-routed");
    assert!(s.native_file_bypasses.is_empty(), "{:?}", s.native_file_bypasses);
}

#[test]
fn negative_gate_non_aice_subshells_and_loops_never_credit_aice() {
    let s = analyze_bash(
        "non_aice",
        &["for f in $(grep -l foo src/*.rs); do cat \"$f\"; done", "for i in 1 2 3; do echo $i; done"],
    );
    assert_eq!(aice_total(&s), 0, "no aice call may be credited: {:?}", s.aice_subcommands);
    assert_eq!(s.native_file_bypasses, map(&[("cat", 1), ("grep", 1)]), "grep subshell + cat body are native reads");
}

#[test]
fn negative_gate_quoted_literals_and_arithmetic_never_credit_aice() {
    let s = analyze_bash(
        "literals",
        &[
            "echo '$(aice find)'",
            "echo \"aice read src/lib.rs\"",
            "echo '`aice read x`'",
            "echo \\$(aice find)",
            "echo $((1+2))",
            "n=$(( (3 + 4) * 2 )); echo $n",
        ],
    );
    assert_eq!(aice_total(&s), 0, "quoted/escaped/arithmetic text MUST NOT be credited: {:?}", s.aice_subcommands);
    // `aice search` itself runs, but its single-quoted `$(aice read)` argument is a literal pattern.
    let s2 = analyze_bash("literal_arg", &["aice search '$(aice read)' src"]);
    assert_eq!(s2.aice_subcommands, map(&[("aice search", 1)]));
}

#[test]
fn negative_gate_shell_comments_never_credit_substitutions() {
    let s = analyze_bash(
        "comments",
        &["# $(aice find) is how you list files\necho done", "echo hi # `aice read x`", "echo ${#arr} $# x#$(aice search y)"],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice search", 1)]), "only the non-comment `x#$(...)` word executes");
}

#[test]
fn arithmetic_containing_command_substitution_credits_only_the_command() {
    let s = analyze_bash("arith_cmd", &["echo $(( $(aice find src | wc -l) + 1 ))"]);
    assert_eq!(s.aice_subcommands, map(&[("aice find", 1)]));
}

#[test]
fn hostile_unbalanced_and_deeply_nested_inputs_terminate_without_panic() {
    let mut deep = String::new();
    for _ in 0..200 {
        deep.push_str("$(echo ");
    }
    deep.push_str("aice find");
    for _ in 0..200 {
        deep.push(')');
    }
    let s = analyze_bash(
        "hostile",
        &["echo $(aice find", "echo `aice read x", "echo \"$(aice read", "echo $((1+", &deep, ")))((($$(`"],
    );
    assert_eq!(aice_total(&s), 0, "unbalanced (bash syntax error) or over-depth substitutions are not credited: {:?}", s.aice_subcommands);
    assert_eq!(s.tool_calls_total, 6, "every hostile command still counts as one unclassified Bash call");
    let ok = analyze_bash("shallow_nest", &["echo $(echo $(echo $(echo $(aice find))))"]);
    assert_eq!(ok.aice_subcommands, map(&[("aice find", 1)]), "realistic 4-level nesting stays credited");
}

#[test]
fn legacy_compound_and_pipe_semantics_are_preserved() {
    let s = analyze_bash(
        "legacy",
        &[
            "aice find src | head -n 5",
            "cd /tmp && cat Cargo.toml",
            "bash -c 'aice read a.rs | grep x'",
            "AICE_HOOK_ROUTED=1 sh -c \"aice search foo\"",
        ],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice find", 1), ("aice read", 1), ("aice search", 1)]));
    assert_eq!(s.native_file_bypasses, map(&[("cat", 1)]), "piped head/grep without file operand are filters");
    assert_eq!(s.hook_routed_calls, 1);
}

#[test]
fn nb3_backtick_abs_path_matches_project_root() {
    let root = fresh_dir("nb3_bt_path");
    let proj = root.join("Proj_BT");
    fs::create_dir_all(&proj).unwrap();
    let tr_dir = root.join("claude_projects").join("other-proj");
    fs::create_dir_all(&tr_dir).unwrap();
    let cmd = format!("for f in `aice find {}`; do aice read \"$f\"; done", proj.display());
    let jsonl = format!(
        "{{\"type\":\"assistant\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{{\"command\":{}}}}}]}}}}\n",
        json_str(&cmd)
    );
    fs::write(tr_dir.join("session-bt.jsonl"), jsonl).unwrap();
    let files = discover_transcript_files(Some(&root.join("claude_projects")));
    let sessions = parse_transcript_sessions(&files, &proj);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(sessions.len(), 1, "backtick path must match project root");
    assert_eq!(sessions[0].aice_subcommands, map(&[("aice find", 1), ("aice read", 1)]));
}
