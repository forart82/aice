use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_telemetry::analyze_transcript::{discover_transcript_files, parse_transcript_sessions};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_claude_tr_{name}_{}_{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

#[test]
fn parses_real_claude_code_jsonl_streaming_turns_compound_bash_and_errors() {
    let root = fresh_dir("real_claude");
    let proj = root.join("My_Project");
    let tr_dir = root.join("claude_projects/-home-alice-my_project");
    fs::create_dir_all(&proj).unwrap();
    fs::create_dir_all(&tr_dir).unwrap();
    let proj_str = proj.display().to_string();
    let proj_ci = proj_str.to_ascii_lowercase();

    // Authentic Claude Code streaming JSONL: multiple content blocks sharing message.id = "msg_1"
    // must count as 1 assistant turn & 1 parallel read turn (0 extra_read_turns), NOT inflated.
    let claude_jsonl = format!(
        concat!(
            "{{\"type\":\"assistant\",\"cwd\":\"{p_ci}\",\"message\":{{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"Inspecting\"}}]}}}}\n",
            "{{\"type\":\"assistant\",\"cwd\":\"{p_ci}\",\"message\":{{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"mcp__aice__aice_read\",\"input\":{{\"targets\":[\"src/lib.rs\"]}}}}]}}}}\n",
            "{{\"type\":\"assistant\",\"cwd\":\"{p_ci}\",\"message\":{{\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t2\",\"name\":\"mcp__aice__aice_read\",\"input\":{{\"targets\":[\"src/main.rs\"]}}}}]}}}}\n",
            "{{\"type\":\"user\",\"cwd\":\"{p_ci}\",\"message\":{{\"role\":\"user\",\"content\":[",
            "{{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"is_error\":false,\"content\":\"ok\"}},",
            "{{\"type\":\"tool_result\",\"tool_use_id\":\"t2\",\"is_error\":true,\"content\":\"Symbol not found: missingFn\"}}",
            "]}}}}\n",
            "{{\"type\":\"assistant\",\"cwd\":\"{p}\",\"message\":{{\"id\":\"msg_2\",\"role\":\"assistant\",\"content\":[",
            "{{\"type\":\"tool_use\",\"id\":\"t3\",\"name\":\"Read\",\"input\":{{\"file_path\":\"{p}/README.md\"}}}},",
            "{{\"type\":\"tool_use\",\"id\":\"t4\",\"name\":\"Grep\",\"input\":{{\"pattern\":\"foo\"}}}},",
            "{{\"type\":\"tool_use\",\"id\":\"t5\",\"name\":\"mcp__aice__aice_splice\",\"input\":{{\"target\":\"src/lib.rs\"}}}},",
            "{{\"type\":\"tool_use\",\"id\":\"t6\",\"name\":\"Bash\",\"input\":{{\"command\":\"FOO=1 \\\"/home/alice/.local/bin/aice\\\" ctx src/app.rs && cd /tmp && cat Cargo.toml\"}}}}",
            "]}}}}\n",
            "{{\"type\":\"user\",\"cwd\":\"{p}\",\"message\":{{\"role\":\"user\",\"content\":[",
            "{{\"type\":\"tool_result\",\"tool_use_id\":\"t5\",\"is_error\":true,\"content\":[{{\"type\":\"text\",\"text\":\"SyntaxFirewall blocked invalid edit\"}}]}}",
            "]}}}}\n",
            "{{\"type\":\"assistant\",\"cwd\":\"{p}\",\"isApiErrorMessage\":true,\"error\":{{\"message\":\"rate_limit_error\"}}}}\n"
        ),
        p = proj_str,
        p_ci = proj_ci
    );
    let session_file = tr_dir.join("session-1234.jsonl");
    fs::write(&session_file, claude_jsonl).unwrap();

    // Negative gate: unrelated project transcript must NOT be returned
    fs::write(
        tr_dir.join("other-session.jsonl"),
        "{\"type\":\"assistant\",\"cwd\":\"/tmp/unrelated_other_repo\",\"message\":{\"id\":\"x\",\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"x\",\"name\":\"Read\",\"input\":{}}]}}\n",
    )
    .unwrap();

    let files = discover_transcript_files(Some(&root.join("claude_projects")));
    let sessions = parse_transcript_sessions(&files, &proj);
    assert_eq!(sessions.len(), 1, "only matching workspace session (case-insensitive) should be included");

    let s = &sessions[0];
    assert_eq!(s.llm_turns, 2, "streaming msg_1 blocks deduplicate to 1 turn; isApiErrorMessage excluded");
    assert_eq!(s.extra_read_turns, 0, "parallel aice_read in same msg_1 must NOT be penalized as extra_read_turns");
    assert_eq!(s.tool_calls_total, 7, "2x aice_read + Read + Grep + aice_splice + compound Bash (aice read + cat)");
    assert_eq!(s.aice_subcommands.get("aice_read"), Some(&2));
    assert_eq!(s.aice_subcommands.get("aice_splice"), Some(&1));
    assert_eq!(s.aice_subcommands.get("aice read"), Some(&1), "FOO=1 quoted aice ctx -> aice read");
    assert_eq!(s.native_file_bypasses.get("Read"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("Grep"), Some(&1));
    assert_eq!(s.native_file_bypasses.get("cat"), Some(&1), "chained && cat -> cat bypass");
    assert_eq!(s.errors.len(), 3, "2 is_error:true tool_results + 1 API error object");
    assert!(s.errors.iter().any(|e| e.snippet.contains("missingFn")));
    assert!(s.errors.iter().any(|e| e.snippet.contains("SyntaxFirewall")));
    assert!(s.errors.iter().any(|e| e.snippet.contains("rate_limit_error")));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn preserves_legacy_flat_transcript_format_parity_and_mtime_ordering() {
    let root = fresh_dir("flat_legacy");
    let proj = root.join("legacy_repo");
    fs::create_dir_all(&proj).unwrap();
    let p = proj.display().to_string();
    let f = root.join("legacy.jsonl");
    fs::write(
        &f,
        format!(
            "{{\"workspace\":\"{p}\",\"role\":\"assistant\",\"tool\":\"aice_read\"}}\n\
             {{\"workspace\":\"{p}\",\"role\":\"assistant\",\"tool\":\"read_file\",\"error\":\"Permission denied\"}}\n"
        ),
    )
    .unwrap();

    let sessions = parse_transcript_sessions(&[f], &proj);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].llm_turns, 2);
    assert_eq!(sessions[0].aice_subcommands.get("aice_read"), Some(&1));
    assert_eq!(sessions[0].native_file_bypasses.get("read_file"), Some(&1));
    assert_eq!(sessions[0].errors.len(), 1);

    // Mtime-descending cap check with 520 files: newest file must be retained inside top 512
    let many = root.join("many");
    fs::create_dir_all(&many).unwrap();
    for i in 0..520 {
        fs::write(many.join(format!("s_{i:04}.jsonl")), "{}\n").unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
    let newest = many.join("z_newest_active.jsonl");
    fs::write(&newest, "{}\n").unwrap();
    let discovered = discover_transcript_files(Some(&many));
    assert_eq!(discovered.len(), 512);
    assert_eq!(discovered[0], newest, "newest transcript must be prioritized first");

    let _ = fs::remove_dir_all(&root);
}
