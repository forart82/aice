//! Step 25_01: global MCP + marker-bounded `~/.gemini/GEMINI.md` card by default.
//! Real files under a temp HOME; the real host `~/.gemini` is never touched.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    AgentSetupOptions, GLOBAL_GEMINI_RULES_MARKDOWN, estimate_markdown_tokens, remove_agents,
    setup_agents,
};

static N: AtomicU64 = AtomicU64::new(1);

fn temp_home() -> PathBuf {
    let n = N.fetch_add(1, Ordering::Relaxed);
    let h = std::env::temp_dir().join(format!("aice_s25_home_{}_{n}", std::process::id()));
    let _ = fs::remove_dir_all(&h);
    fs::create_dir_all(h.join(".gemini/config")).unwrap();
    h
}

fn opts(h: &Path, explicit: Option<bool>) -> AgentSetupOptions {
    AgentSetupOptions {
        home_dir: Some(h.to_path_buf()),
        all: false,
        agent: Some("agy".into()),
        global_rules: false,
        global_rules_explicit: explicit,
    }
}

#[test]
fn default_setup_writes_global_mcp_and_single_card() {
    let h = temp_home();
    fs::write(h.join(".gemini/GEMINI.md"), "# Mine\n\nkeep me\n").unwrap();
    fs::write(h.join(".gemini/config/mcp_config.json"), "").unwrap(); // 0-byte host reality
    let r = setup_agents(&opts(&h, None));
    assert!(r.agents.iter().all(|a| a.error.is_none()), "{:?}", r.agents);
    for f in [".gemini/settings.json", ".gemini/config/mcp_config.json"] {
        let raw = fs::read_to_string(h.join(f)).unwrap();
        assert!(raw.contains("\"aice\""), "{f}: {raw}");
    }
    let md = fs::read_to_string(h.join(".gemini/GEMINI.md")).unwrap();
    assert_eq!(md.matches("<!-- AICE:START").count(), 1);
    assert!(md.contains("keep me") && md.contains("globally active by default"));
    assert!(!md.contains("Gate: aice.config.json"));
    assert!(!h.join(".gemini/config/rules/aice.md").exists(), "no double injection");
    // idempotent
    setup_agents(&opts(&h, None));
    assert_eq!(fs::read_to_string(h.join(".gemini/GEMINI.md")).unwrap(), md);
}

#[test]
fn remove_strips_only_aice_and_opt_out_flag_skips_card() {
    let h = temp_home();
    fs::write(h.join(".gemini/GEMINI.md"), "line one\nline two\n").unwrap();
    setup_agents(&opts(&h, None));
    remove_agents(&opts(&h, None));
    let md = fs::read_to_string(h.join(".gemini/GEMINI.md")).unwrap();
    assert_eq!(md.trim(), "line one\nline two");
    setup_agents(&opts(&h, Some(false)));
    assert!(!fs::read_to_string(h.join(".gemini/GEMINI.md")).unwrap().contains("AICE:START"));
}

#[test]
fn legacy_rule_file_is_deduplicated() {
    let h = temp_home();
    fs::create_dir_all(h.join(".gemini/config/rules")).unwrap();
    fs::write(h.join(".gemini/config/rules/aice.md"), "old").unwrap();
    setup_agents(&opts(&h, None));
    assert!(!h.join(".gemini/config/rules/aice.md").exists());
}

#[test]
fn card_budget_and_no_gate() {
    assert!(estimate_markdown_tokens(GLOBAL_GEMINI_RULES_MARKDOWN) <= 300);
    assert!(GLOBAL_GEMINI_RULES_MARKDOWN.contains("{\"enabled\": false}"));
    assert!(!GLOBAL_GEMINI_RULES_MARKDOWN.contains("Gate:"));
}
