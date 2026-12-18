//! Step 22_04 (governance side) + Step 22_05: `::` modifier collision guard and
//! Turn-First rule-card parity. Real payloads, real workspaces, no mocks.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::heredoc_targets::parse_heredoc_header_line;
use aice_governance::{
    ALWAYS_ON_AICE_RULE_FILE, GovernanceError, MANDATORY_AGENT_RULES_CLI_MARKDOWN,
    MANDATORY_AGENT_RULES_MARKDOWN, MANDATORY_AGENT_RULES_MCP_MARKDOWN, MAX_BASE_RULES_TOKENS,
    OutputSurface, PipelineRequest, WriteOp, authorize, estimate_markdown_tokens,
    sync_project_workspace_rules,
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

const CARDS: [(&str, &str); 4] = [
    ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
    ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
    ("both", MANDATORY_AGENT_RULES_MARKDOWN),
    ("always_on", ALWAYS_ON_AICE_RULE_FILE),
];

fn temp_ws(label: &str) -> PathBuf {
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_s22_gov_{label}_{}_{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    fs::write(dir.join("src/store.cpp"), "struct Store { void del(); };\nvoid Store::del() {}\n").unwrap();
    fs::write(dir.join("src/buf.rs"), "pub struct Buf;\nimpl Buf {\n    pub fn eof(&self) -> bool { true }\n}\n").unwrap();
    fs::write(dir.join("src/app.py"), "class Q:\n    def delete(self, key):\n        return key\n").unwrap();
    fs::write(dir.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    dir
}

fn write_op(batch: &str) -> WriteOp {
    WriteOp {
        path: None, symbol: None, code: None, from_file: None, from_stdin: false, delete: None,
        insert_after: None, insert_before: None, edits: None, batch: Some(batch.to_string()),
        create: false, overwrite: false, force: false, dry_run: true, diff: false, json: false,
        preserve_docs: true, target_paths: vec![],
    }
}

fn requested(dir: &Path, batch: &str) -> Result<Vec<PathBuf>, GovernanceError> {
    let gov = authorize(PipelineRequest::new(write_op(batch), dir.to_path_buf(), OutputSurface::Cli))?;
    Ok(gov.state().authorized_paths().iter().map(|p| p.canonical.clone()).collect())
}

// ---------------------------------------------------------------- 22_04 ----

#[test]
fn double_colon_modifier_names_are_symbols_not_file_modifiers() {
    for (hdr, want) in [
        ("=== src/store.cpp:Store::delete ===", "src/store.cpp:Store::delete"),
        ("=== src/buf.rs:Buf::eof ===", "src/buf.rs:Buf::eof"),
        ("=== src/cfg.rs:Config::overwrite ===", "src/cfg.rs:Config::overwrite"),
        ("=== src/f.rs:Factory::create ===", "src/f.rs:Factory::create"),
        ("=== src/store.cpp:Store::DELETE ===", "src/store.cpp:Store::DELETE"),
        ("=== src/store.cpp:Store::delete --force ===", "src/store.cpp:Store::delete"),
        ("=== src/store.cpp:Store::delete :delete ===", "src/store.cpp:Store::delete"),
        ("=== src/buf.rs:Buf::eof:delete ===", "src/buf.rs:Buf::eof"),
    ] {
        assert_eq!(parse_heredoc_header_line(hdr), Some(want), "hdr={hdr}");
    }
}

#[test]
fn genuine_single_colon_modifiers_still_strip_at_governance_layer() {
    for (hdr, want) in [
        ("=== file.py:delete ===", "file.py"),
        ("=== file.rs:delete ===", "file.rs"),
        ("=== file.rs:eof ===", "file.rs"),
        ("=== file.rs:EOF ===", "file.rs"),
        ("=== file.py:overwrite ===", "file.py"),
        ("=== new.py:create ===", "new.py"),
        ("=== file.py:old_fn :delete ===", "file.py:old_fn"),
        ("=== src/a.rs:a:delete ===", "src/a.rs:a"),
        ("=== src/b.rs:overwrite --force ===", "src/b.rs"),
    ] {
        assert_eq!(parse_heredoc_header_line(hdr), Some(want), "hdr={hdr}");
    }
}

#[test]
fn double_colon_targets_authorize_exact_file_paths_and_escapes_stay_blocked() {
    let dir = temp_ws("dcolon");
    let canon = |rel: &str| fs::canonicalize(dir.join(rel)).unwrap();
    let stream = concat!(
        "=== src/store.cpp:Store::delete ===\nvoid Store::del() {}\n",
        "=== src/buf.rs:Buf::eof ===\n    pub fn eof(&self) -> bool { false }\n",
        "=== src/app.py:delete ===\n    def delete(self, key):\n        return None\n",
        "=== src/a.rs:eof ===\npub fn z() {}\n",
    );
    let mut got = requested(&dir, stream).expect("qualified + modifier targets must authorize");
    got.sort();
    let mut want = vec![canon("src/store.cpp"), canon("src/buf.rs"), canon("src/app.py"), canon("src/a.rs")];
    want.sort();
    assert_eq!(got, want, "governance must resolve the real file for `::` symbols");

    for bad in [
        "=== ../escape.py:Store::delete ===\nevil\n",
        "=== src/a.rs ===\nok\n=== /etc/shadow:Buf::eof ===\nevil\n",
        "=== ../../etc/passwd:Factory::create ===\nevil\n",
        "=== /etc/shadow::delete ===\nevil\n",
        "=== ../escape.py::eof ===\nevil\n",
        "=== src/a.rs ===\nok\n=== src/../../x.rs:Store::overwrite --force ===\nevil\n",
    ] {
        let err = requested(&dir, bad).unwrap_err();
        assert!(matches!(err, GovernanceError::PathOutsideAllowedRoots(_)), "bad={bad} err={err:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- 22_05 ----

#[test]
fn rule_cards_stay_within_token_and_byte_budgets() {
    for (label, card) in CARDS {
        let est = estimate_markdown_tokens(card);
        assert!(est <= MAX_BASE_RULES_TOKENS && est <= 300, "`{label}` est tokens {est} > 300");
        assert!(card.len() <= 900, "`{label}` is {} B > 900 B", card.len());
    }
}

#[test]
fn rule_cards_encode_turn_first_workflow_parity() {
    for (label, card) in CARDS {
        for phrase in [
            "Turn-First:",
            "in parallel upfront",
            "(no re-reads)",
            "plan all edits upfront",
            "Splice native code",
            "5+ files: parallel",
        ] {
            assert!(card.contains(phrase), "`{label}` missing `{phrase}`: {card}");
        }
        let batch_at = card.find("5+ files: parallel").unwrap();
        let verify_at = card.rfind("verify").unwrap();
        assert!(batch_at < verify_at, "`{label}` must batch 5+ files BEFORE verify: {card}");
        assert!(card.contains("2-4"), "`{label}` must keep 1 batched call for 2-4 files");
    }
    for card in [MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN, ALWAYS_ON_AICE_RULE_FILE] {
        assert!(card.contains("aice verify \"<test_cmd>\""), "missing explicit verify: {card}");
        assert!(card.contains("1 `aice splice << 'EOF'`"), "missing CLI heredoc batching: {card}");
    }
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("5+ files: parallel aice_splice calls"));
}

#[test]
fn rule_cards_drop_alarmist_ir_wording_and_keep_exact_mcp_keys() {
    for (label, card) in CARDS {
        for banned in [
            "[ir:read-only]", "ir:read-only", "no IR in splice", "\"f\"", "filesOnly", "full:true",
            "depth:", "--stdin", "{find:true", "call_mcp_tool", "ServerName:\"aice\"", "mcp/aice/*.json",
        ] {
            assert!(!card.contains(banned), "`{label}` contains banned `{banned}`: {card}");
        }
        for keep in ["no native/", "Binary (.png/.pdf) or outside (../): use native read_file.", "aice agents hook",
            "do NOT read it first", "NEVER wrap full replacements in `<<< >>>`", "output.txt"] {
            assert!(card.contains(keep), "`{label}` lost `{keep}`: {card}");
        }
    }
    let mcp = MANDATORY_AGENT_RULES_MCP_MARKDOWN;
    for key in ["{paths:[", "{path:\"dir/\"}", "{glob:\"*.rs\"}", "{search:\"pat\"}", "lines:\"1-80\"", "{filePath,code}", "{code:\""] {
        assert!(mcp.contains(key), "mcp card lost exact key `{key}`");
    }
    for card in [MANDATORY_AGENT_RULES_MARKDOWN, ALWAYS_ON_AICE_RULE_FILE] {
        for key in ["aice_read({paths:", "{path:\"dir/\"}", "{glob:\"*.rs\"}", "aice_splice({code:", "{filePath,code}"] {
            assert!(card.contains(key), "card lost exact key `{key}`: {card}");
        }
    }
}

#[test]
fn rules_sync_round_trip_is_idempotent_for_small_and_oversized_agents_md() {
    let small = temp_ws("sync_small");
    fs::write(small.join("AGENTS.md"), "# Project\n\nKeep me.\n").unwrap();
    let big = temp_ws("sync_big");
    let filler = "- user rule line that must survive the AICE refresh untouched\n".repeat(400);
    let stale = "<!-- AICE:START v0.9.1 -->\n## AICE\n- [ir:read-only]/opt-in idioms: no IR in splice.\n<!-- AICE:END -->\n";
    fs::write(big.join("AGENTS.md"), format!("# Big\n\n{stale}\n{filler}")).unwrap();
    assert!(fs::metadata(big.join("AGENTS.md")).unwrap().len() > 22_000);

    for ws in [&small, &big] {
        for _ in 0..3 {
            let _ = sync_project_workspace_rules(ws, true, false);
        }
        let doc = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
        assert_eq!(doc.matches("<!-- AICE:START").count(), 1, "dup start in {}", ws.display());
        assert_eq!(doc.matches("<!-- AICE:END -->").count(), 1, "dup end in {}", ws.display());
        assert!(doc.contains(&format!("<!-- AICE:START v{} -->", env!("CARGO_PKG_VERSION"))));
        assert!(doc.contains("plan all edits upfront") && !doc.contains("[ir:read-only]"), "{doc}");
        let _ = sync_project_workspace_rules_strip(ws);
    }
    let big_doc = fs::read_to_string(big.join("AGENTS.md")).unwrap();
    assert_eq!(big_doc.matches("must survive the AICE refresh").count(), 400);
    for d in [small, big] {
        let _ = fs::remove_dir_all(&d);
    }
}

fn sync_project_workspace_rules_strip(ws: &Path) -> bool {
    let _ = sync_project_workspace_rules(ws, false, false);
    let doc = fs::read_to_string(ws.join("AGENTS.md")).unwrap_or_default();
    assert!(!doc.contains("<!-- AICE:START"), "disable must strip directive: {doc}");
    true
}
