//! Step 23_03: shell lexer & classifier edge cases for `case ... esac`, `<(...)` / `>(...)`
//! process substitution, and `eval`. All tests drive the real public transcript analyzer
//! (`parse_transcript_sessions`) on real transcript JSONL records — no mocked classification.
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
    let dir = std::env::temp_dir().join(format!("aice_s23_lex_{name}_{}_{id}", std::process::id()));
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

fn analyze_bash(name: &str, cmds: &[&str]) -> AnalyzedSessionSummary {
    let root = fresh_dir(name);
    let proj = root.join("Proj_S23");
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
    fs::write(tr_dir.join("session.jsonl"), jsonl).unwrap();
    let files = discover_transcript_files(Some(&root.join("claude_projects")));
    assert_eq!(files.len(), 1);
    let sessions = parse_transcript_sessions(&files, &proj);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(sessions.len(), 1);
    sessions.into_iter().next().unwrap()
}

fn map(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
}

#[test]
fn case_esac_top_level_and_in_subshell_classifies_commands() {
    let s = analyze_bash(
        "case_esac",
        &[
            "case \"$x\" in a|b) cat secret.txt ;; c) aice read src/lib.rs ;; esac",
            "out=$(case \"$mode\" in fast) aice search foo ;; *) head -n 5 bar.rs ;; esac); echo \"$out\"",
        ],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice read", 1), ("aice search", 1)]));
    assert_eq!(s.native_file_bypasses, map(&[("cat", 1), ("head", 1)]));
}

#[test]
fn process_substitution_classifies_inner_commands_and_ignores_quoted() {
    let s = analyze_bash(
        "proc_sub",
        &[
            "diff <(cat a.rs) <(aice read b.rs)",
            "tee >(grep -n err log.txt) >/dev/null",
            "echo \"<(cat not_executed.rs)\" '<(aice read fake.rs)'",
        ],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice read", 1)]));
    assert_eq!(s.native_file_bypasses, map(&[("cat", 1), ("grep", 1), ("tee", 1)]));
}

#[test]
fn eval_classifies_inner_commands_and_ignores_quoted_literal() {
    let s = analyze_bash(
        "eval_cmd",
        &[
            "eval \"cat secret.txt\"",
            "eval 'aice read src/main.rs'",
            "eval head -n 10 README.md",
            "echo \"eval cat not_executed.txt\"",
        ],
    );
    assert_eq!(s.aice_subcommands, map(&[("aice read", 1)]));
    assert_eq!(s.native_file_bypasses, map(&[("cat", 1), ("head", 1)]));
}
