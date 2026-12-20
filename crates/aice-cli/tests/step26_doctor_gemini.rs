//! Step 26 TDD tests for non-mutating `aice doctor` conflict detection when
//! `~/.gemini/GEMINI.md` contains a 150-line whole-file read rule alongside AICE MCP block.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{GLOBAL_GEMINI_RULES_MARKDOWN, JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("aice_s26_doc_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::canonicalize(&d).unwrap()
}

fn setup_repo_and_home(label: &str, gemini_md: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = fresh(label);
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let md_path = home.join(".gemini/GEMINI.md");
    fs::write(&md_path, gemini_md).unwrap();
    fs::write(
        home.join(".gemini/settings.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    (home, repo, md_path)
}

fn run_doctor_json(home: &Path, repo: &Path) -> JsonValue {
    let out = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["doctor", "--json"])
        .current_dir(repo)
        .env("HOME", home)
        .env("AICE_HOME", home.join(".aice"))
        .env("AICE_AGENT_HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run aice doctor --json");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stdout={stdout}\nstderr={}", String::from_utf8_lossy(&out.stderr));
    parse_json(&stdout).expect("valid doctor json")
}

fn check_by_id(doc: &JsonValue, id: &str) -> std::collections::BTreeMap<String, JsonValue> {
    doc.as_object()
        .and_then(|m| m.get("checks"))
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .find_map(|c| {
            let o = c.as_object()?;
            (o.get("id").and_then(JsonValue::as_str) == Some(id)).then(|| o.clone())
        })
        .unwrap_or_else(|| panic!("missing check {id}"))
}

#[test]
fn doctor_warns_non_mutating_on_conflicting_150_line_gemini_rule() {
    let content = format!(
        "{GLOBAL_GEMINI_RULES_MARKDOWN}\n\n\
         ## Global Output & Safety Rules\n\
         3. **Surgical File Reads:** Never read a whole file over 150 lines at once; always pass `start_line` and `end_line` to `view_file`.\n"
    );
    let (home, repo, md_path) = setup_repo_and_home("conflict", &content);
    let before = fs::read(&md_path).unwrap();
    let doc = run_doctor_json(&home, &repo);
    let after = fs::read(&md_path).unwrap();
    assert_eq!(before, after, "aice doctor must NEVER mutate GEMINI.md");

    let chk = check_by_id(&doc, "agent_setup");
    assert_eq!(chk.get("status").and_then(JsonValue::as_str), Some("WARN"), "{chk:?}");
    let summary = chk.get("summary").and_then(JsonValue::as_str).unwrap_or("");
    assert!(
        summary.contains("global ~/.gemini/GEMINI.md has conflicting 150-line whole-file read rule alongside AICE MCP block"),
        "unexpected summary: {summary}"
    );
    let expected_line = content.lines().position(|l| l.contains("150 lines")).unwrap() + 1;
    let details = chk.get("details").and_then(JsonValue::as_array).unwrap();
    assert!(
        details.iter().any(|d| d.as_str().is_some_and(|s| s.contains(&format!("conflicting GEMINI.md rule (L{expected_line}):")))),
        "missing exact disk line L{expected_line} detail: {details:?}"
    );
    let fix = chk.get("fix").and_then(JsonValue::as_str).unwrap_or("");
    assert!(
        fix.contains("Narrow or remove the 150-line whole-file read rule in ~/.gemini/GEMINI.md"),
        "unexpected fix: {fix}"
    );
    let _ = fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn doctor_keeps_clean_gemini_md_and_fenced_example_pass() {
    let clean = format!(
        "{GLOBAL_GEMINI_RULES_MARKDOWN}\n\n\
         ## Global Output & Safety Rules\n\
         always be concise\n\
         ```md\n\
         Never read a whole file over 150 lines at once; use view_file.\n\
         ```\n"
    );
    let (home, repo, md_path) = setup_repo_and_home("clean", &clean);
    let before = fs::read(&md_path).unwrap();
    let doc = run_doctor_json(&home, &repo);
    assert_eq!(before, fs::read(&md_path).unwrap());

    let chk = check_by_id(&doc, "agent_setup");
    let summary = chk.get("summary").and_then(JsonValue::as_str).unwrap_or("");
    assert!(
        !summary.contains("conflicting 150-line"),
        "clean/fenced GEMINI.md must not trigger conflict warn: {summary}"
    );
    let _ = fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn rule_cards_prioritize_outline_search_symbol_and_stay_within_300_bpe() {
    for (name, card) in [
        ("cli", aice_governance::MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("mcp", aice_governance::MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("both", aice_governance::MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", aice_governance::ALWAYS_ON_AICE_RULE_FILE),
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
    ] {
        let bpe = aice_telemetry::count_cl100k(card);
        println!("rule_card[{name}] exact_cl100k_bpe={bpe}");
        assert!(bpe <= 300, "card `{name}` exceeds 300 exact cl100k_base tokens: {bpe}");
    }
    for (name, card) in [
        ("mcp", aice_governance::MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
    ] {
        assert!(
            card.contains("outline") && card.contains("search") && card.contains("symbol"),
            "card `{name}` missing outline/search/symbol priority:\n{card}"
        );
        assert!(
            card.to_ascii_lowercase().contains("no chunked") || card.to_ascii_lowercase().contains("not chunked"),
            "card `{name}` missing ban on redundant chunked full-file reads:\n{card}"
        );
    }
}
