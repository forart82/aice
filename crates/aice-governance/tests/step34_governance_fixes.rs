//! Step 34_01: Real-data TDD (Red -> Green -> Refactor) + adversarial negative-gate tests
//! for `aice-governance`:
//! 1. `GLOBAL_GEMINI_RULES_MARKDOWN` explicitly names `code:` on the `Splice:` bullet
//!    (closing `#39` Problems #5 & #6 prompt root cause) while keeping all 5 rule cards
//!    strictly within `MAX_BASE_RULES_TOKENS` (`<= 300`).
//! 2. `hook_rt_translate.rs` drops forced `--full` on `cat`/`nl` shell rewrites
//!    (closing `#40` `#r10 x #r11` 21,314 B terminal spill bug) so `AICE_HOOK_ROUTED=1 aice read`
//!    honors `>300L` auto-outline and the `8,800 B` coding-agent cap, while preserving
//!    ranged `head`/`tail`/`sed -n` rewrites, `rm` passthrough, and all write hard-denies.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    ALWAYS_ON_AICE_RULE_FILE, AgentSetupOptions, AiceSurfaceMode, GLOBAL_GEMINI_RULES_MARKDOWN,
    HookDecision, HookMode, HookOutcome, HookRunOptions, MANDATORY_AGENT_RULES_CLI_MARKDOWN,
    MANDATORY_AGENT_RULES_MARKDOWN, MANDATORY_AGENT_RULES_MCP_MARKDOWN, MAX_BASE_RULES_TOKENS,
    estimate_markdown_tokens, evaluate_hook_stdin_with_env, remove_agents, setup_agents,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_s34_gov_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn fresh_repo_with_huge_file(tag: &str, mode: &str) -> PathBuf {
    let dir = fresh_dir(tag);
    fs::create_dir_all(dir.join("src/sub")).unwrap();
    fs::write(
        dir.join("aice.config.json"),
        format!("{{\"enabled\":true,\"mode\":\"{mode}\"}}\n"),
    )
    .unwrap();
    // Authentic 500-line Rust file (>21 KB) reproducing #40's `cat huge.rs` 21,314 B spill
    let mut huge = String::with_capacity(24_000);
    for i in 1..=500 {
        huge.push_str(&format!(
            "pub fn fn_{i:03}(x: i64) -> i64 {{ x.wrapping_add({i}) }}\n"
        ));
    }
    assert!(huge.len() > 21_000, "fixture must exceed 21 KB, got {}", huge.len());
    fs::write(dir.join("src/huge.rs"), &huge).unwrap();
    fs::write(dir.join("src/small.rs"), "pub fn small() -> i32 { 42 }\n").unwrap();
    fs::write(dir.join("src/sub/mod.rs"), "pub fn sub_fn() -> i32 { 7 }\n").unwrap();
    dir
}

fn eval_agy_shell(cwd: &Path, home: &Path, cmd: &str) -> HookOutcome {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let payload = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{esc}\"}}}}}}"
    );
    let home_s = home.to_string_lossy().into_owned();
    evaluate_hook_stdin_with_env(
        &payload,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| matches!(k, "HOME" | "AICE_AGENT_HOME").then(|| home_s.clone()),
    )
}

fn eval_claude_shell(cwd: &Path, home: &Path, cmd: &str) -> HookOutcome {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let payload = format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{esc}\"}},\"cwd\":\"{}\"}}",
        cwd.display()
    );
    let home_s = home.to_string_lossy().into_owned();
    evaluate_hook_stdin_with_env(
        &payload,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| matches!(k, "HOME" | "AICE_AGENT_HOME").then(|| home_s.clone()),
    )
}

fn assert_rewrite_both_agents(cwd: &Path, home: &Path, cmd: &str, expected: &str) {
    let agy = eval_agy_shell(cwd, home, cmd);
    match &agy.decision {
        HookDecision::RewriteAllow { rewritten_cmd, .. } => {
            assert_eq!(rewritten_cmd, expected, "AGY rewrite mismatch for `{cmd}`");
        }
        other => panic!("AGY expected RewriteAllow for `{cmd}`, got {other:?}"),
    }
    let routing = agy.routing.as_ref().expect("AGY rewrite must emit routing record");
    assert_eq!(routing.routing, "hook_routed", "AGY routing for `{cmd}`");
    assert_eq!(routing.reason, "shell_read_rewrite", "AGY reason for `{cmd}`");

    let claude = eval_claude_shell(cwd, home, cmd);
    match &claude.decision {
        HookDecision::RewriteAllow { rewritten_cmd, .. } => {
            assert_eq!(rewritten_cmd, expected, "Claude rewrite mismatch for `{cmd}`");
        }
        other => panic!("Claude expected RewriteAllow for `{cmd}`, got {other:?}"),
    }
    let cl_routing = claude.routing.as_ref().expect("Claude rewrite must emit routing record");
    assert_eq!(cl_routing.routing, "hook_routed", "Claude routing for `{cmd}`");
    assert_eq!(cl_routing.reason, "shell_read_rewrite", "Claude reason for `{cmd}`");
}

#[test]
fn s34_01_global_gemini_rule_card_names_splice_code_key_within_budget() {
    let g = GLOBAL_GEMINI_RULES_MARKDOWN;
    let splice_line = g
        .lines()
        .find(|l| l.starts_with("- Splice:"))
        .expect("GLOBAL_GEMINI_RULES_MARKDOWN must have a `- Splice:` bullet");

    // 1. Positive requirement: `- Splice:` bullet explicitly names `code:` for MCP `aice_splice`
    assert!(
        splice_line.contains("code:"),
        "GLOBAL_GEMINI_RULES_MARKDOWN `- Splice:` bullet must name `code:` key:\n{splice_line}"
    );
    assert!(
        splice_line.contains("{code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}"),
        "GLOBAL_GEMINI_RULES_MARKDOWN `- Splice:` bullet should show exact `{{code:\"...\"}}` shape:\n{splice_line}"
    );

    // 2. All MCP-bearing rule cards explicitly name `code:` on their Splice bullet
    for (name, card) in [
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
        ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("both", MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", ALWAYS_ON_AICE_RULE_FILE),
    ] {
        let s_line = card
            .lines()
            .find(|l| l.starts_with("- Splice"))
            .unwrap_or_else(|| panic!("card `{name}` missing `- Splice` line"));
        assert!(
            s_line.contains("code:"),
            "MCP-bearing card `{name}` Splice line must name `code:`:\n{s_line}"
        );
    }

    // 3. All 5 cards stay strictly <= MAX_BASE_RULES_TOKENS (300) estimated tokens
    for (name, card) in [
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
        ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("both", MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", ALWAYS_ON_AICE_RULE_FILE),
    ] {
        let est = estimate_markdown_tokens(card);
        assert!(
            est <= MAX_BASE_RULES_TOKENS && est <= 300,
            "card `{name}` estimated tokens {est} > {MAX_BASE_RULES_TOKENS}"
        );
        if name != "global_gemini" {
            assert!(card.len() <= 900, "card `{name}` exceeded 900 B: {}", card.len());
        }
    }

    // 4. Negative gates: preserve required guidance & never advertise bogus/retired keys
    for keep in [
        "globally active by default",
        "{\"enabled\": false}",
        "If disabled, use native tools immediately",
        ":outline/search/symbol first",
        "no chunked full-file reads",
        "(paths, path:\"dir/\", glob, search, symbol, lines)",
        ":sym/:eof/:sym:delete",
        "=== f:overwrite ===",
        "never wrap full rewrites in <<< >>>",
        "1 aice/shell; never chain && ; newlines, parallel calls",
    ] {
        assert!(g.contains(keep), "GLOBAL_GEMINI_RULES_MARKDOWN lost `{keep}`:\n{g}");
    }
    for banned in ["\"ops\"", "ops:", "\"patch\"", "Gate:", "--stdin"] {
        assert!(!g.contains(banned), "GLOBAL_GEMINI_RULES_MARKDOWN must not contain `{banned}`:\n{g}");
    }

    // 5. Real host-layout setup_agents / remove_agents roundtrip into temp HOME
    let home = fresh_dir("gemini_setup");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(home.join(".gemini/GEMINI.md"), "# User Notes\n\nKeep intact.\n").unwrap();
    let opts = AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("agy".into()),
        global_rules: false,
        global_rules_explicit: None,
    };
    let res = setup_agents(&opts);
    assert!(res.agents.iter().all(|a| a.error.is_none()), "{:?}", res.agents);
    let installed = fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap();
    assert!(installed.contains("{code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}"));
    assert!(installed.contains("Keep intact."));

    let _ = remove_agents(&opts);
    let after_rm = fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap();
    assert_eq!(after_rm.trim(), "# User Notes\n\nKeep intact.");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn s34_02_hook_cat_and_nl_rewrites_drop_forced_full_to_prevent_terminal_spill() {
    let home = fresh_dir("cat_cap_home");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    let cli_repo = fresh_repo_with_huge_file("cat_cap_cli", "cli");
    let both_repo = fresh_repo_with_huge_file("cat_cap_both", "both");
    let ext_dir = fresh_dir("cat_cap_ext");
    let ext_err = ext_dir.join("err.log");
    let cat_ext_err = format!("cat src/huge.rs 2>{}", ext_err.display());
    let exp_ext_err = format!("AICE_HOOK_ROUTED=1 aice read src/huge.rs 2> {}", ext_err.display());

    // 1. All plain/numbered/chained/subshell `cat` & `nl` rewrites MUST omit `--full`
    let cli_cases = [
        ("cat src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("cat src/small.rs", "AICE_HOOK_ROUTED=1 aice read src/small.rs"),
        ("cat src/small.rs src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/small.rs src/huge.rs"),
        ("cat -n src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("cat --number src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("nl src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("(cat src/huge.rs)", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("sh -c \"cat src/huge.rs\"", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("FOO=1 sh -c 'cat src/huge.rs'", "FOO=1 AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        ("cd src && cat huge.rs", "cd src && AICE_HOOK_ROUTED=1 aice read huge.rs"),
        (
            "(cd src/sub && cat mod.rs) && cat src/huge.rs",
            "(cd src/sub && AICE_HOOK_ROUTED=1 aice read mod.rs) && AICE_HOOK_ROUTED=1 aice read src/huge.rs",
        ),
        (
            "cat src/huge.rs && rm -f src/small.rs",
            "AICE_HOOK_ROUTED=1 aice read src/huge.rs && rm -f src/small.rs",
        ),
        ("cat src/huge.rs 2>/dev/null", "AICE_HOOK_ROUTED=1 aice read src/huge.rs"),
        (cat_ext_err.as_str(), exp_ext_err.as_str()),
    ];
    for (cmd, expected) in cli_cases {
        assert!(
            !expected.contains("--full"),
            "test bug: expected rewrite for `{cmd}` must not contain --full"
        );
        assert_rewrite_both_agents(&cli_repo, &home, cmd, expected);
    }

    // 2. `mode=both` also rewrites `cat src/huge.rs` without `--full`
    assert_rewrite_both_agents(
        &both_repo,
        &home,
        "cat src/huge.rs",
        "AICE_HOOK_ROUTED=1 aice read src/huge.rs",
    );

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&cli_repo);
    let _ = fs::remove_dir_all(&both_repo);
    let _ = fs::remove_dir_all(&ext_dir);
}

#[test]
fn s34_03_hook_ranged_reads_rm_passthrough_and_write_denies_adversarial_gates() {
    let home = fresh_dir("cat_adv_home");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    let cli_repo = fresh_repo_with_huge_file("cat_adv_cli", "cli");
    let mcp_repo = fresh_repo_with_huge_file("cat_adv_mcp", "mcp");
    let ext_dir = fresh_dir("cat_adv_ext");
    let ext_out = ext_dir.join("out.txt");

    // 1. Ranged >80L `head`/`tail`/`sed -n` and `cat | head`/`tail`/`grep` rewrites stay intact
    for (cmd, expected) in [
        ("head -n 100 src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs:L1-L100"),
        ("cat src/huge.rs | head -n 100", "AICE_HOOK_ROUTED=1 aice read src/huge.rs:L1-L100"),
        ("sed -n '1,100p' src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs:L1-L100"),
        ("sed -n '50,200p' src/huge.rs", "AICE_HOOK_ROUTED=1 aice read src/huge.rs:L50-L200"),
        ("tail -n 81 src/huge.rs", "AICE_HOOK_ROUTED=1 aice read --full src/huge.rs | tail -n 81"),
        ("cat src/huge.rs | tail -n 81", "AICE_HOOK_ROUTED=1 aice read --full src/huge.rs | tail -n 81"),
        ("cat src/huge.rs | grep fn_400", "AICE_HOOK_ROUTED=1 aice search fn_400 src/huge.rs"),
    ] {
        assert_rewrite_both_agents(&cli_repo, &home, cmd, expected);
    }

    // 2. Small slices (<=80L), untranslatable/redirected `cat`, and pure `rm` pass through cleanly
    let redir_ext = format!("cat src/small.rs > {}", ext_out.display());
    for ok_pass in [
        "head -n 80 src/huge.rs",
        "tail -n 80 src/huge.rs",
        "sed -n '1,80p' src/huge.rs",
        "cat src/huge.rs | head -n 40",
        "cat src/huge.rs | jq .",
        "cat -A src/small.rs",
        redir_ext.as_str(),
        "rm -f src/small.rs",
    ] {
        assert_eq!(
            eval_agy_shell(&cli_repo, &home, ok_pass).decision,
            HookDecision::Allow,
            "AGY CLI passthrough failed for `{ok_pass}`"
        );
        assert_eq!(
            eval_claude_shell(&cli_repo, &home, ok_pass).decision,
            HookDecision::Allow,
            "Claude CLI passthrough failed for `{ok_pass}`"
        );
    }
    assert_eq!(
        eval_agy_shell(&mcp_repo, &home, "rm -f src/small.rs").decision,
        HookDecision::Allow,
        "MCP mode pure rm must still passthrough"
    );

    // 3. Adversarial negative gate: `mode=mcp` MUST still hard-deny plain `cat src/huge.rs`
    assert!(
        matches!(
            eval_agy_shell(&mcp_repo, &home, "cat src/huge.rs").decision,
            HookDecision::Deny { mode: AiceSurfaceMode::Mcp, .. }
        ),
        "mode=mcp must still deny plain `cat src/huge.rs`"
    );

    // 4. Adversarial negative gate: ALL governed shell writes & subshell bypasses MUST still DENY
    for dir in [&cli_repo, &mcp_repo] {
        for bad_cmd in [
            "cat > src/huge.rs",
            "cat src/small.rs > src/huge.rs",
            "cat src/small.rs >> src/huge.rs",
            "echo hacked > src/huge.rs",
            "tee src/huge.rs",
            "sed -i 's/1/2/' src/huge.rs",
            "rm -f src/small.rs > src/huge.rs",
            "rm -f src/small.rs && sed -i 's/1/2/' src/huge.rs",
            "echo $(cat src/huge.rs)",
            "python3 -c \"open('src/huge.rs','w').write('x')\"",
            "cp src/small.rs src/huge.rs",
            "mv src/small.rs src/huge.rs",
        ] {
            assert!(
                matches!(eval_agy_shell(dir, &home, bad_cmd).decision, HookDecision::Deny { .. }),
                "AGY must deny `{bad_cmd}` in {}",
                dir.display()
            );
            assert!(
                matches!(eval_claude_shell(dir, &home, bad_cmd).decision, HookDecision::Deny { .. }),
                "Claude must deny `{bad_cmd}` in {}",
                dir.display()
            );
        }
    }

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&cli_repo);
    let _ = fs::remove_dir_all(&mcp_repo);
    let _ = fs::remove_dir_all(&ext_dir);
}
