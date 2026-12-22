use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::agents_hooks::{
    detect_agy_hooks_json_mode, detect_json_pre_tool_use_hook_mode,
};
use aice_governance::agents_formats::has_opencode_mcp_str;
use aice_governance::rules_markdown::{
    ALWAYS_ON_AICE_RULE_FILE, MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN,
    MANDATORY_AGENT_RULES_MCP_MARKDOWN,
};
use aice_governance::{
    AgentSetupOptions, GovernanceError, HookMode, HookRunOptions, JsonValue, OutputSurface,
    PipelineRequest, ReadOp, WriteOp, authorize, escape_json_str, evaluate_hook_stdin_with_env,
    find_project_root, format_hook_output_json, load_config_checked, parse_json, remove_agents,
    set_project_enabled, setup_agents, setup_agents_with_hook, split_target_selector,
    split_target_selector_in_dir,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_m1_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn run_hook_rust(
    cwd: &Path,
    envs: &[(&str, &str)],
    stdin_json: &str,
) -> JsonValue {
    let outcome = evaluate_hook_stdin_with_env(
        stdin_json,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| envs.iter().find(|(ek, _)| *ek == k).map(|(_, v)| (*v).to_string()),
    );
    if let Some(rec) = &outcome.routing
        && let Some((_, rlog)) = envs.iter().find(|(k, _)| *k == "AICE_ROUTING_TELEMETRY_PATH")
    {
        let mut line = String::from("{\"routing\":");
        escape_json_str(rec.routing, &mut line);
        line.push_str(",\"reason\":");
        escape_json_str(rec.reason, &mut line);
        line.push_str(",\"tool\":");
        escape_json_str(&rec.tool, &mut line);
        line.push_str("}\n");
        if let Some(p) = Path::new(rlog).parent() {
            let _ = fs::create_dir_all(p);
        }
        let mut f = OpenOptions::new().create(true).append(true).open(rlog).expect("open rlog");
        f.write_all(line.as_bytes()).expect("write rlog");
    }
    let raw = format_hook_output_json(&outcome);
    parse_json(raw.trim()).unwrap_or_else(|e| panic!("bad JSON: {e}\nstdout={raw}"))
}

#[test]
fn hook_mode_upgrade_preservation_and_global_rules_explicit() {
    let home = fresh_dir("hook_upgrade_gr");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(home.join(".claude.json"), "{}\n").unwrap();

    // HookMode::parse accepts strictly active | off (retiring legacy nudge/strict/on/none/disabled)
    for raw in ["active", "ACTIVE"] {
        assert_eq!(HookMode::parse(raw), Some(HookMode::Active));
    }
    for raw in ["off", "OFF"] {
        assert_eq!(HookMode::parse(raw), Some(HookMode::Off));
    }
    for rejected in ["nudge", "strict", "on", "none", "disabled", "invalid"] {
        assert_eq!(HookMode::parse(rejected), None, "legacy/invalid hook mode '{rejected}' must be rejected");
    }

    // 1. Fresh setup without --hook keeps hooks Off (no script created)
    let base_opts = AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: None,
        global_rules: false,
        global_rules_explicit: None,
    };
    let res0 = setup_agents_with_hook(&base_opts, None);
    assert!(!home.join(".aice/hooks/pre_tool_use.py").exists());
    assert_eq!(res0.agents.iter().find(|a| a.id.as_str() == "claude").unwrap().hook_mode, Some(HookMode::Off));

    // 2. Seed legacy --hook=nudge / --hook=strict and stale hook script -> setup without --hook upgrades both to --hook=active!
    fs::create_dir_all(home.join(".aice/hooks")).unwrap();
    fs::write(home.join(".aice/hooks/pre_tool_use.py"), "# aice-pre-tool-use-hook v0.9.10 default=nudge\n").unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        "{\"hooks\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 /tmp/.aice/hooks/pre_tool_use.py --hook=nudge\"}]}]}}\n",
    ).unwrap();
    fs::write(
        home.join(".gemini/config/hooks.json"),
        "{\"aice-guard\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 /tmp/.aice/hooks/pre_tool_use.py --hook=strict\",\"timeout\":5}]}]}}\n",
    ).unwrap();

    let _ = setup_agents_with_hook(&base_opts, None);
    let claude_set = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let agy_hooks = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(claude_set.contains("agents hook --hook=active") && !claude_set.contains("--hook=nudge") && !claude_set.contains("python3"));
    assert!(agy_hooks.contains("agents hook --hook=active") && !agy_hooks.contains("--hook=strict") && !agy_hooks.contains("python3"));
    assert!(!home.join(".aice/hooks/pre_tool_use.py").exists(), "stale pre_tool_use.py must be cleaned up after native migration");
    assert_eq!(detect_json_pre_tool_use_hook_mode(&claude_set), Some(HookMode::Active));
    assert_eq!(detect_agy_hooks_json_mode(&agy_hooks), Some(HookMode::Active));

    // 3. Global rules: Some(true) installs, None preserves & refreshes stale, Some(false) removes
    let mut gr_install = base_opts.clone();
    gr_install.global_rules_explicit = Some(true);
    let _ = setup_agents(&gr_install);
    assert!(home.join(".claude/CLAUDE.md").is_file());
    assert!(home.join(".gemini/GEMINI.md").is_file());
    // Step 25: the single global card lives in GEMINI.md; the always-on rule file would double-inject.
    assert!(!home.join(".gemini/config/rules/aice.md").exists());

    // Simulate stale version in global rule, then run setup without --global-rules (None) -> preserves & refreshes!
    fs::write(home.join(".claude/CLAUDE.md"), "# My Note\n\n<!-- AICE:START v0.9.10 -->\nold\n<!-- AICE:END -->\n").unwrap();
    let _ = setup_agents(&base_opts);
    let claude_md = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
    assert!(claude_md.contains("# My Note"));
    assert!(claude_md.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
    assert!(home.join(".gemini/GEMINI.md").is_file());
    // Step 25: the single global card lives in GEMINI.md; the always-on rule file would double-inject.
    assert!(!home.join(".gemini/config/rules/aice.md").exists());

    // Explicit --no-global-rules (Some(false)) removes AICE global rules cleanly
    let mut gr_remove = base_opts.clone();
    gr_remove.global_rules_explicit = Some(false);
    let _ = setup_agents(&gr_remove);
    let claude_md_after = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
    assert_eq!(claude_md_after.trim(), "# My Note");
    assert!(!home.join(".gemini/GEMINI.md").exists());
    assert!(!home.join(".gemini/config/rules/aice.md").exists());

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn opencode_mcp_only_and_uninstalled_agents_not_polluted() {
    let home = fresh_dir("opencode_pollution");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join(".claude.json"), "{}\n").unwrap();

    // Without --all or --agent, setup MUST NOT create configs for uninstalled, unconfigured agents
    let _ = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: None,
        global_rules: false,
        global_rules_explicit: None,
    });
    if aice_governance::agents::detect_binary_in_path(&["aider"]).is_none() {
        assert!(!home.join(".aider").exists());
        assert!(!home.join(".aider.conf.yml").exists());
    }
    if aice_governance::agents::detect_binary_in_path(&["codex"]).is_none() {
        assert!(!home.join(".codex").exists());
    }
    if aice_governance::agents::detect_binary_in_path(&["opencode"]).is_none() {
        assert!(!home.join(".config/opencode").exists());
    }
    if aice_governance::agents::detect_binary_in_path(&["agy", "gemini"]).is_none() {
        assert!(!home.join(".gemini").exists());
    }
    if aice_governance::agents::detect_binary_in_path(&["goose"]).is_none() {
        assert!(!home.join(".config/goose").exists());
    }
    if aice_governance::agents::detect_binary_in_path(&["cursor"]).is_none() {
        assert!(!home.join(".cursor").exists());
    }

    // Legacy opencode.json with mcpServers.aice -> healed to strictly "mcp": {"aice": ...}
    fs::create_dir_all(home.join(".config/opencode")).unwrap();
    fs::write(
        home.join(".config/opencode/opencode.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]},\"other\":{\"command\":\"x\"}}}\n",
    ).unwrap();
    let res = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("opencode".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(res.agents[0].mcp_configured);
    let oc_raw = fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap();
    assert!(has_opencode_mcp_str(&oc_raw));
    let parsed = parse_json(&oc_raw).unwrap();
    let obj = parsed.as_object().unwrap();
    assert!(obj.get("mcp").and_then(JsonValue::as_object).is_some_and(|m| m.contains_key("aice")));
    let servers = obj.get("mcpServers").and_then(JsonValue::as_object).unwrap();
    assert!(!servers.contains_key("aice") && servers.contains_key("other"));

    // Clean removal strips mcp.aice and prunes empty mcp
    let _ = remove_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("opencode".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    let oc_after = fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap();
    assert!(!parse_json(&oc_after).unwrap().as_object().unwrap().contains_key("mcp"));

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn monorepo_root_discovery_save_config_aicerc_and_claude_md_lifecycle() {
    let mono = fresh_dir("monorepo");
    fs::write(mono.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    for (sub, marker) in [
        ("crates/core", "Cargo.toml"),
        ("packages/web", "package.json"),
        ("services/api", "pyproject.toml"),
        ("services/gw", "go.mod"),
        ("services/php", "composer.json"),
    ] {
        let dir = mono.join(sub);
        fs::create_dir_all(dir.join("src")).unwrap();
        let body = if marker == "package.json" { "{\"name\":\"web\"}" } else { "" };
        fs::write(dir.join(marker), body).unwrap();
        assert_eq!(find_project_root(&dir.join("src/main")), mono, "failed for {sub}/{marker}");
    }

    // Nested package.json WITH "aice" object wins as nearest explicit AICE root
    let sub_aice = mono.join("packages/sub_aice");
    fs::create_dir_all(sub_aice.join("src")).unwrap();
    fs::write(sub_aice.join("package.json"), "{\"name\":\"sub\",\"aice\":{\"enabled\":false}}\n").unwrap();
    assert_eq!(find_project_root(&sub_aice.join("src/index.ts")), sub_aice);

    // Non-AICE git monorepo prefers enclosing `.git` root over nested member manifest (Step 30_01)
    let non_aice = fresh_dir("non_aice_mono");
    fs::create_dir_all(non_aice.join(".git")).unwrap();
    fs::create_dir_all(non_aice.join("crates/sub/src")).unwrap();
    fs::write(non_aice.join("crates/sub/Cargo.toml"), "[package]\nname=\"sub\"\n").unwrap();
    assert_eq!(find_project_root(&non_aice.join("crates/sub/src/lib.rs")), non_aice);

    // save_config updates .aicerc in-place without creating aice.config.json; default enable does NOT create CLAUDE.md
    let rc_repo = fresh_dir("aicerc_save");
    fs::write(rc_repo.join(".aicerc"), "{\"enabled\":true,\"mode\":\"mcp\",\"owner\":\"core\"}\n").unwrap();
    let (st_en, _) = set_project_enabled(&rc_repo, true, false).unwrap();
    assert!(st_en.enabled);
    assert!(!rc_repo.join("aice.config.json").exists(), "must not create shadowing aice.config.json");
    assert!(rc_repo.join("AGENTS.md").is_file());
    assert!(!rc_repo.join("CLAUDE.md").exists(), "default fresh repo enable must NOT create untracked CLAUDE.md");

    // Existing CLAUDE.md IS updated in-place on enable, and emptied CLAUDE.md IS removed on disable
    fs::write(rc_repo.join("CLAUDE.md"), "# Local Claude\n").unwrap();
    let (st_en2, _) = set_project_enabled(&rc_repo, true, false).unwrap();
    assert!(st_en2.enabled);
    let claude_after = fs::read_to_string(rc_repo.join("CLAUDE.md")).unwrap();
    assert!(claude_after.contains("<!-- AICE:START") && claude_after.contains("# Local Claude"));

    let (st_dis, _) = set_project_enabled(&rc_repo, false, false).unwrap();
    assert!(!st_dis.enabled);
    assert!(!rc_repo.join("aice.config.json").exists());
    assert!(!rc_repo.join("AGENTS.md").exists());
    assert_eq!(fs::read_to_string(rc_repo.join("CLAUDE.md")).unwrap().trim(), "# Local Claude");
    let rc_cfg = load_config_checked(&rc_repo).unwrap();
    assert!(!rc_cfg.enabled);
    assert_eq!(rc_cfg.extra_fields.get("owner").and_then(JsonValue::as_str), Some("core"));

    // package.json["aice"] repo writes aice.config.json without mutating package.json
    let pkg_repo = fresh_dir("pkg_save");
    let orig_pkg = "{\n  \"name\": \"pkg-aice\",\n  \"aice\": { \"enabled\": false }\n}\n";
    fs::write(pkg_repo.join("package.json"), orig_pkg).unwrap();
    let (pkg_en, _) = set_project_enabled(&pkg_repo, true, false).unwrap();
    assert!(pkg_en.enabled);
    assert!(pkg_repo.join("aice.config.json").is_file());
    assert_eq!(fs::read_to_string(pkg_repo.join("package.json")).unwrap(), orig_pkg);

    let _ = fs::remove_dir_all(&mono);
    let _ = fs::remove_dir_all(&non_aice);
    let _ = fs::remove_dir_all(&rc_repo);
    let _ = fs::remove_dir_all(&pkg_repo);
}

#[test]
fn target_spec_allows_regex_and_range_dots_while_blocking_traversal_and_verify_rules() {
    for (raw, file, sel) in [
        ("src/a.rs:/foo..bar/", "src/a.rs", "/foo..bar/"),
        ("src/a.rs:/a..b/i", "src/a.rs", "/a..b/i"),
        ("src/a.rs:10..20", "src/a.rs", "10..20"),
        ("src/a.rs:L10..L20", "src/a.rs", "L10..L20"),
        ("src/a.rs:Sym,/foo..bar/", "src/a.rs", "Sym,/foo..bar/"),
    ] {
        assert_eq!(split_target_selector(raw), (file, Some(sel)), "for {raw}");
    }
    let dir = fresh_dir("dots_auth");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
    fs::write(dir.join("src/a.rs"), "pub fn foo() {}\n").unwrap();
    fs::write(dir.join("src/v1:config.rs"), "a\nb\nc\nd\n").unwrap();
    fs::write(dir.join("src/v1#tag.rs"), "a\nb\nc\nd\n").unwrap();
    fs::write(dir.join("src/v1:foo..bar.rs"), "ok\n").unwrap();

    assert_eq!(split_target_selector("src/v1:config.rs:2..3"), ("src/v1:config.rs", Some("2..3")));
    assert_eq!(split_target_selector_in_dir("src/v1:config.rs:2..3", &dir), ("src/v1:config.rs", Some("2..3")));
    assert_eq!(split_target_selector_in_dir("src/v1#tag.rs:2..3", &dir), ("src/v1#tag.rs", Some("2..3")));
    assert_eq!(split_target_selector_in_dir("src/v1:foo..bar.rs", &dir), ("src/v1:foo..bar.rs", None));

    for ok in [
        "src/a.rs:/foo..bar/",
        "src/a.rs:10..20",
        "src/a.rs:L10..L20",
        "src/v1:config.rs:2..3",
        "src/v1:config.rs:L2..L3",
        "src/v1:config.rs:/foo..bar/",
        "src/v1#tag.rs:2..3",
        "src/v1:foo..bar.rs",
    ] {
        let req = PipelineRequest::new(
            ReadOp {
                targets: vec![ok.into()], target_paths: vec![], outline: false, outline_target: false,
                full: false, raw: false, ir: false, depth: None, symbol: None, search: None,
                context_lines: None, files_only: false, compact: true, include_types: true,
                include_deps: true, include_callers: true, max_tokens: None, json: false, stats: false,
            },
            dir.clone(),
            OutputSurface::Cli,
        );
        assert!(authorize(req).is_ok(), "expected Ok for {ok}");
    }
    for (ok_write, expected_name) in [
        ("=== src/v1:config.rs ===\n<<<\nb\n===\nB\n>>>\n", "v1:config.rs"),
        ("=== src/v1:config.rs:Sym ===\n<<<\nb\n===\nB\n>>>\n", "v1:config.rs"),
        ("=== src/v1:config.rs:2..3 ===\n<<<\nb\n===\nB\n>>>\n", "v1:config.rs"),
        ("=== src/v1:config.rs:/foo..bar/ ===\n<<<\na\n===\nA\n>>>\n", "v1:config.rs"),
        ("=== src/v1#tag.rs ===\n<<<\nb\n===\nB\n>>>\n", "v1#tag.rs"),
        ("=== src/v1#tag.rs:Sym ===\n<<<\nb\n===\nB\n>>>\n", "v1#tag.rs"),
        ("=== tests/window_test.rs ===:eof\nlet x = 1;\n", "window_test.rs"),
        ("=== tests/foo.js ===:overwrite\nlet y = 2;\n", "foo.js"),
        ("=== src/new.rs ===:create\npub fn n() {}\n", "new.rs"),
        ("=== src/old.rs ===:delete\n", "old.rs"),
        ("=== tests/foo.js ===--force\nlet y = 2;\n", "foo.js"),
        ("=== tests/foo.js ===:overwrite\nlet y = 2;\n", "foo.js"),
        ("=== src/new.rs:create ===\npub fn n() {}\n", "new.rs"),
        ("=== src/old.rs:delete ===\n", "old.rs"),
    ] {
        let req = PipelineRequest::new(
            WriteOp {
                path: None, symbol: None, code: None, from_file: None,
                from_stdin: false, delete: None, insert_after: None, insert_before: None, edits: None,
                batch: Some(ok_write.into()), create: false, overwrite: false, force: false,
                dry_run: true, diff: false, json: false, preserve_docs: true, target_paths: vec![],
            },
            dir.clone(),
            OutputSurface::Cli,
        );
        let gov = authorize(req).unwrap_or_else(|e| panic!("expected Ok write for {ok_write}: {e}"));
        assert_eq!(gov.state().authorized_paths().len(), 1);
        assert!(
            gov.state().authorized_paths()[0].requested.ends_with(expected_name),
            "expected {expected_name}, got {:?}",
            gov.state().authorized_paths()[0].requested
        );
    }
    for json_target in ["src/v1:config.rs", "src/v1:config.rs:Sym", "src/v1:config.rs:2..3", "src/v1#tag.rs:Sym"] {
        let expected_name = if json_target.contains("v1#tag.rs") { "v1#tag.rs" } else { "v1:config.rs" };
        let payload = format!("[{{\"path\":\"{json_target}\",\"code\":\"ok\"}}]");
        let req = PipelineRequest::new(
            WriteOp {
                path: None, symbol: None, code: None, from_file: None,
                from_stdin: false, delete: None, insert_after: None, insert_before: None,
                edits: Some(payload), batch: None, create: false, overwrite: false, force: false,
                dry_run: true, diff: false, json: false, preserve_docs: true, target_paths: vec![],
            },
            dir.clone(),
            OutputSurface::Cli,
        );
        let gov = authorize(req).unwrap_or_else(|e| panic!("expected Ok json write for {json_target}: {e}"));
        assert_eq!(gov.state().authorized_paths().len(), 1);
        assert!(
            gov.state().authorized_paths()[0].requested.ends_with(expected_name),
            "expected {expected_name} for {json_target}, got {:?}",
            gov.state().authorized_paths()[0].requested
        );
    }
    for bad_write in [
        "=== src/a.rs:../etc/passwd ===\nx\n",
        "=== src/v1:config.rs:../etc/passwd ===\nx\n",
        "=== src/a.rs:10..20..30 ===\nx\n",
        "=== src/a.rs:.. ===\nx\n",
        "=== ../escape.rs ===:eof\nx\n",
        "=== ../escape.js ===:overwrite\nx\n",
    ] {
        let req = PipelineRequest::new(
            WriteOp {
                path: None, symbol: None, code: None, from_file: None,
                from_stdin: false, delete: None, insert_after: None, insert_before: None, edits: None,
                batch: Some(bad_write.into()), create: false, overwrite: false, force: false,
                dry_run: true, diff: false, json: false, preserve_docs: true, target_paths: vec![],
            },
            dir.clone(),
            OutputSurface::Cli,
        );
        assert!(matches!(authorize(req), Err(GovernanceError::PathOutsideAllowedRoots(_))), "bad={bad_write}");
    }

    for doc in [
        MANDATORY_AGENT_RULES_CLI_MARKDOWN,
        MANDATORY_AGENT_RULES_MCP_MARKDOWN,
        MANDATORY_AGENT_RULES_MARKDOWN,
        ALWAYS_ON_AICE_RULE_FILE,
    ] {
        assert!(doc.contains("Binary (.png/.pdf) or outside (../): use native read_file."), "missing external/binary fallback guidance in: {doc}");
        assert!(doc.contains("no native/"), "missing 'no native/' ban in universal rule card: {doc}");
        assert!(!doc.contains("{find:true"), "broken {{find:true}} must NEVER appear in rule card: {doc}");
        assert!(!doc.contains("call_mcp_tool"), "Antigravity-only call_mcp_tool must NOT leak into universal rule card: {doc}");
        assert!(!doc.contains("ServerName:\"aice\""), "Antigravity-only ServerName must NOT leak into universal rule card: {doc}");
        assert!(!doc.contains("mcp/aice/*.json"), "Antigravity-only mcp/aice/*.json must NOT leak into universal rule card: {doc}");
    }
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("2-4 targets (`<8KB`)"));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("{path:\"dir/\"}"));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("{glob:\"*.rs\"}"));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("lines:\"1-80\""));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("a.rs:outline"));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("1 `aice_splice` call for 2-4 files"));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("=== a.rs ==="));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("=== b.rs ==="));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("=== a.rs:overwrite ==="));
    assert!(MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("filePath"));
    assert!(!MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("\"f\""));
    assert!(!MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("f:outline"));
    assert!(!MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("filesOnly"));
    assert!(!MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("full:true"));
    assert!(!MANDATORY_AGENT_RULES_MCP_MARKDOWN.contains("depth:"));
    for doc in [
        MANDATORY_AGENT_RULES_CLI_MARKDOWN,
        MANDATORY_AGENT_RULES_MCP_MARKDOWN,
        MANDATORY_AGENT_RULES_MARKDOWN,
        ALWAYS_ON_AICE_RULE_FILE,
    ] {
        // Step 22_05: alarmist `[ir:read-only]` wording retired; native-only splice stated calmly.
        assert!(!doc.contains("[ir:read-only]"), "alarmist [ir:read-only] wording must be gone: {doc}");
        assert!(doc.contains("Splice native code"), "missing native-code splice note in: {doc}");
        assert!(doc.contains("aice agents hook"), "missing pure-Rust hook note in: {doc}");
    }
    assert!(MANDATORY_AGENT_RULES_MARKDOWN.contains("{path:\"dir/\"}"));
    assert!(MANDATORY_AGENT_RULES_MARKDOWN.contains("filePath"));
    assert!(ALWAYS_ON_AICE_RULE_FILE.contains("{path:\"dir/\"}"));
    for doc in [MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN, ALWAYS_ON_AICE_RULE_FILE] {
        assert!(doc.contains("aice verify \"<test_cmd>\""), "missing explicit verify test_cmd in: {doc}");
        assert!(!doc.contains("`aice verify`"), "bare aice verify must be gone: {doc}");
        assert!(!doc.contains("--stdin"), "retired --stdin must NOT appear in rule card: {doc}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pre_tool_use_py_fallbacks_rewrites_shell_and_routing_telemetry() {
    let root = fresh_dir("py_hook");
    let home = root.join("home");
    let repo = root.join("repo");
    let other_repo = root.join("other_repo");
    let tmp_ext = root.join("ext_tmp");
    for d in [home.join(".gemini/config"), repo.join("src"), repo.join("docs"), other_repo.join("src"), tmp_ext.clone()] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/app.ts"), "export const x = 1;\n").unwrap();
    fs::write(repo.join("docs/arch.png"), b"\x89PNG").unwrap();
    fs::write(repo.join("docs/spec.pdf"), b"%PDF").unwrap();
    fs::write(repo.join("docs/diag.svg"), "<svg></svg>\n").unwrap();
    fs::write(other_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(other_repo.join("src/lib.rs"), "pub fn other() {}\n").unwrap();
    fs::write(tmp_ext.join("a.txt"), "hello\n").unwrap();
    fs::create_dir_all(home.join("tmp")).unwrap();
    fs::write(home.join("tmp/note.txt"), "home tmp\n").unwrap();

    // Real SQLite WAL conversation_summaries.db
    let db_path = root.join("conversation_summaries.db");
    let py_db = format!(
        "import sqlite3; c=sqlite3.connect('{}'); c.execute('PRAGMA journal_mode=WAL'); c.execute('CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, agent_name TEXT, nesting_depth INTEGER)'); c.execute(\"INSERT INTO conversation_summaries VALUES ('conv-ro','teamwork_interviewer',1),('conv-main','main',0)\"); c.commit(); c.close()",
        db_path.display()
    );
    assert!(Command::new("python3").args(["-c", &py_db]).status().unwrap().success());

    let routing_log = root.join("routing.jsonl");
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", routing_log.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", db_path.to_str().unwrap()),
    ];

    // 1. Double-encoded agy args + camelCase workspacePaths -> deny + routing.jsonl hook_blocked
    let dbl = format!(
        "{{\"conversationId\":\"conv-main\",\"workspacePaths\":[\"{}\"],\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"\\\"{}\\\"\"}}}}}}",
        repo.display(), repo.join("src/app.ts").display()
    );
    let r_dbl = run_hook_rust(&repo, &envs, &dbl);
    assert_eq!(r_dbl.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"));

    // 2. Multimodal/binary (.png, .pdf) allowed as fallback, while .svg is still blocked!
    for f in ["docs/arch.png", "docs/spec.pdf"] {
        let p = format!("{{\"toolCall\":{{\"name\":\"view_file\",\"args\":{{\"AbsolutePath\":\"{}\"}}}}}}", repo.join(f).display());
        let res = run_hook_rust(&repo, &envs, &p);
        assert_eq!(res.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));
    }
    let p_svg = format!("{{\"toolCall\":{{\"name\":\"view_file\",\"args\":{{\"AbsolutePath\":\"{}\"}}}}}}", repo.join("docs/diag.svg").display());
    assert_eq!(run_hook_rust(&repo, &envs, &p_svg).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"));

    // 3. Cross-repo read & read-only subagent (SQLite WAL + available_tools) -> allow fallback
    let p_cross = format!("{{\"workspacePaths\":[\"{}\"],\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", repo.display(), other_repo.join("src/lib.rs").display());
    assert_eq!(run_hook_rust(&repo, &envs, &p_cross).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    let p_sub = format!("{{\"conversationId\":\"conv-ro\",\"workspacePaths\":[\"{}\"],\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", repo.display(), repo.join("src/app.ts").display());
    assert_eq!(run_hook_rust(&repo, &envs, &p_sub).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    let p_tools = format!("{{\"available_tools\":[\"read_file\",\"grep_search\"],\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}", repo.join("src/app.ts").display(), repo.display());
    assert!(run_hook_rust(&repo, &envs, &p_tools).as_object().unwrap().is_empty());

    // 4. Gemini CLI tools (replace, list_directory, search_file_content, read_many_files) & Codex apply_patch
    let r_many = format!("{{\"tool_name\":\"read_many_files\",\"tool_input\":{{\"paths\":[\"{}\",\"{}\"]}},\"cwd\":\"{}\"}}", repo.join("docs/arch.png").display(), repo.join("src/app.ts").display(), repo.display());
    assert_eq!(run_hook_rust(&repo, &envs, &r_many).as_object().unwrap().get("hookSpecificOutput").and_then(JsonValue::as_object).and_then(|m| m.get("permissionDecision")).and_then(JsonValue::as_str), Some("deny"));
    let r_patch = format!("{{\"tool_name\":\"apply_patch\",\"tool_input\":{{\"patch\":\"*** Begin Patch\\n*** Update File: src/app.ts\\n*** End Patch\"}},\"cwd\":\"{}\"}}", repo.display());
    assert_eq!(run_hook_rust(&repo, &envs, &r_patch).as_object().unwrap().get("hookSpecificOutput").and_then(JsonValue::as_object).and_then(|m| m.get("permissionDecision")).and_then(JsonValue::as_str), Some("deny"));

    // 5. Zero-turn shell rewrites (agy overwrite & Claude updatedInput) with AICE_HOOK_ROUTED=1
    for (cmd_in, expect_sub) in [
        ("cat src/app.ts", "AICE_HOOK_ROUTED=1 aice read --full src/app.ts"),
        ("cat src/app.ts | head -n 100", "AICE_HOOK_ROUTED=1 aice read src/app.ts:L1-L100"),
        ("(cat src/app.ts)", "AICE_HOOK_ROUTED=1 aice read --full src/app.ts"),
        ("sh -c \"cat src/app.ts\"", "AICE_HOOK_ROUTED=1 aice read --full src/app.ts"),
        ("cd src && sh -c \"cat app.ts\"", "cd src && AICE_HOOK_ROUTED=1 aice read --full app.ts"),
        ("grep -n export src/app.ts", "AICE_HOOK_ROUTED=1 aice search -n export src/app.ts"),
        ("find src -name '*.ts'", "AICE_HOOK_ROUTED=1 aice find '*.ts' src"),
    ] {
        let agy_sh = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", cmd_in.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &agy_sh);
        assert_eq!(res.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"), "for {cmd_in}");
        let ow = res.as_object().unwrap().get("overwrite").and_then(JsonValue::as_object).unwrap().get("CommandLine").and_then(JsonValue::as_str).unwrap();
        assert_eq!(ow, expect_sub, "for {cmd_in}");

        let cl_sh = format!("{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{}\"}},\"cwd\":\"{}\"}}", cmd_in.replace('"', "\\\""), repo.display());
        let cres = run_hook_rust(&repo, &envs, &cl_sh);
        let ui = cres.as_object().unwrap().get("hookSpecificOutput").and_then(JsonValue::as_object).unwrap().get("updatedInput").and_then(JsonValue::as_object).unwrap().get("command").and_then(JsonValue::as_str).unwrap();
        assert_eq!(ui, expect_sub, "claude for {cmd_in}");
    }

    // 6. Shell false denials fixed -> ALL allow
    for ok_cmd in [
        format!("cat {} > {}", tmp_ext.join("a.txt").display(), tmp_ext.join("b.txt").display()),
        format!("cat {} 2>/dev/null", tmp_ext.join("a.txt").display()),
        "echo ok 1>&2".to_string(),
        format!("grep -v foo {}", tmp_ext.join("a.txt").display()),
        format!("grep -F pat {}", tmp_ext.join("a.txt").display()),
        format!("find -L {}", tmp_ext.display()),
        "cd ~/tmp && cat note.txt".to_string(),
        format!("cd -P {} && cat a.txt", tmp_ext.display()),
    ] {
        let agy_ok = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", ok_cmd.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &agy_ok);
        let obj = res.as_object().unwrap();
        assert_eq!(obj.get("decision").and_then(JsonValue::as_str), Some("allow"), "false denial on `{ok_cmd}`");
        assert!(obj.get("overwrite").is_none(), "external command `{ok_cmd}` must not rewrite");
    }

    // 7. Shell bypasses closed -> ALL deny
    for bad_cmd in [
        "echo x > src/app.ts",
        "printf x > src/app.ts",
        "> src/app.ts",
        "tee src/app.ts",
        "sed -i 's/a/b/' src/app.ts",
        "echo $(cat src/app.ts)",
        "echo `cat src/app.ts`",
        "sh -c \"echo x > src/app.ts\"",
        "python3 -c \"open('src/app.ts','w').write('x')\"",
    ] {
        let agy_bad = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", bad_cmd.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &agy_bad);
        assert_eq!(res.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"), "bypass missed on `{bad_cmd}`");
    }

    // 8. package.json["aice"] enabled=false disables hook & logs routing.jsonl
    let pkg_repo = root.join("pkg_repo");
    fs::create_dir_all(pkg_repo.join("src")).unwrap();
    fs::write(pkg_repo.join("package.json"), "{\"name\":\"p\",\"aice\":{\"enabled\":false}}\n").unwrap();
    fs::write(pkg_repo.join("src/index.ts"), "export {};\n").unwrap();
    let p_pkg = format!("{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", pkg_repo.join("src/index.ts").display());
    assert_eq!(run_hook_rust(&pkg_repo, &envs, &p_pkg).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    // 9. mode=mcp without MCP configured -> fallback subagent_no_aice; with MCP configured -> denies shell file I/O & allows non-workspace cmds
    let mcp_repo = root.join("mcp_repo");
    fs::create_dir_all(mcp_repo.join("src")).unwrap();
    fs::write(mcp_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    fs::write(mcp_repo.join("src/m.ts"), "export const m = 1;\n").unwrap();
    let mcp_cat = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"cat src/m.ts\"}}}";
    assert_eq!(run_hook_rust(&mcp_repo, &envs, mcp_cat).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));
    fs::write(home.join(".gemini/config/mcp_config.json"), "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n").unwrap();
    assert_eq!(run_hook_rust(&mcp_repo, &envs, mcp_cat).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"));
    let mcp_cargo = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"cargo test | grep FAILED\"}}}";
    assert_eq!(run_hook_rust(&mcp_repo, &envs, mcp_cargo).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    // Verify routing.jsonl captured hook_blocked, hook_routed, and fallback events cleanly
    let log_txt = fs::read_to_string(&routing_log).unwrap();
    assert!(log_txt.contains("\"routing\":\"hook_blocked\""));
    assert!(log_txt.contains("\"routing\":\"hook_routed\""));
    assert!(log_txt.contains("\"routing\":\"fallback\""));
    assert!(log_txt.contains("\"reason\":\"multimodal_or_binary\""));
    assert!(log_txt.contains("\"reason\":\"cross_repo_read\""));
    assert!(log_txt.contains("\"reason\":\"subagent_no_aice\""));
    assert!(log_txt.contains("\"reason\":\"disabled_project\""));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn uninstall_sh_fallback_cleans_all_agents_and_hooks_even_with_keep_telemetry() {
    let root = fresh_dir("uninstall_fb");
    let home = root.join("home");
    for d in [
        home.join(".aice/hooks"),
        home.join(".aice/telemetry"),
        home.join(".claude"),
        home.join(".gemini/config/rules"),
        home.join(".gemini/antigravity/mcp/aice"),
        home.join(".gemini/antigravity-cli/mcp/aice"),
        home.join(".codex"),
        home.join(".config/opencode"),
        home.join(".config/goose"),
        home.join(".aider"),
        home.join(".cursor"),
    ] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(home.join(".aice/hooks/pre_tool_use.py"), "# hook\n").unwrap();
    fs::write(home.join(".aice/telemetry/gains.jsonl"), "{}\n").unwrap();
    fs::write(home.join(".claude.json"), "{\"theme\":\"dark\",\"mcpServers\":{\"aice\":{\"command\":\"aice\"}}}\n").unwrap();
    fs::write(home.join(".claude/settings.json"), "{\"permissions\":{},\"mcpServers\":{\"aice\":{}},\"hooks\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 ~/.aice/hooks/pre_tool_use.py --hook=active\"}]}]}}\n").unwrap();
    fs::write(home.join(".gemini/settings.json"), "{\"theme\":\"dark\",\"mcpServers\":{\"aice\":{\"command\":\"aice\",},},}\n").unwrap();
    fs::write(home.join(".gemini/config/mcp_config.json"), "{\"mcpServers\":{\"aice\":{\"command\":\"aice\"}}}\n").unwrap();
    fs::write(home.join(".gemini/config/hooks.json"), "{\"other\":{},\"aice-guard\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 ~/.aice/hooks/pre_tool_use.py --hook=active\"}]}]}}\n").unwrap();
    fs::write(home.join(".gemini/config/rules/aice.md"), "rule\n").unwrap();
    fs::write(home.join(".gemini/antigravity/mcp/aice/aice_read.json"), "{}\n").unwrap();
    fs::write(home.join(".gemini/antigravity-cli/mcp/aice/aice_read.json"), "{}\n").unwrap();
    fs::write(home.join(".config/opencode/opencode.json"), "{\"mcp\":{\"aice\":{\"type\":\"local\"}},\"mcpServers\":{\"aice\":{\"command\":\"aice\"}}}\n").unwrap();
    fs::write(home.join(".codex/config.toml"), "[user]\nmodel=\"o3\"\n\n[mcp_servers.aice]\ncommand=\"aice\"\nargs=[\"mcp\"]\n").unwrap();
    fs::write(home.join(".config/goose/config.yaml"), "GOOSE_MODEL: sonnet\nextensions:\n  aice:\n    name: aice\n").unwrap();
    fs::write(home.join(".aider/CONVENTIONS.md"), "<!-- AICE:START -->\nrule\n<!-- AICE:END -->\n").unwrap();
    fs::write(home.join(".aider.conf.yml"), format!("model: gpt-4o\nread:\n  - {}\n", home.join(".aider/CONVENTIONS.md").display())).unwrap();
    fs::write(home.join(".cursor/mcp.json"), "{\"mcpServers\":{\"aice\":{\"command\":\"aice\"}}}\n").unwrap();

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let out = Command::new("bash")
        .arg(repo_root.join("uninstall.sh"))
        .args(["-y", "--keep-telemetry", "--keep-project-configs"])
        .env("HOME", &home)
        .env("AICE_AGENT_HOME", &home)
        .env("AICE_HOME", home.join(".aice"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run uninstall.sh");
    assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));

    // Hooks MUST be removed even with --keep-telemetry, while gains.jsonl stays!
    assert!(!home.join(".aice/hooks").exists());
    assert!(home.join(".aice/telemetry/gains.jsonl").is_file());
    assert!(!home.join(".gemini/antigravity/mcp/aice").exists());
    assert!(!home.join(".gemini/antigravity-cli/mcp/aice").exists());
    assert!(!home.join(".gemini/config/rules/aice.md").exists());
    assert!(!fs::read_to_string(home.join(".claude.json")).unwrap().contains("\"aice\""));
    assert!(!fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("pre_tool_use.py"));
    assert!(!fs::read_to_string(home.join(".gemini/settings.json")).unwrap().contains("\"aice\""));
    assert!(!fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap().contains("aice-guard"));
    assert!(!fs::read_to_string(home.join(".config/opencode/opencode.json")).unwrap().contains("\"aice\""));
    assert!(!fs::read_to_string(home.join(".codex/config.toml")).unwrap().contains("mcp_servers.aice"));
    assert!(!fs::read_to_string(home.join(".config/goose/config.yaml")).unwrap().contains("aice:"));
    assert!(!fs::read_to_string(home.join(".aider.conf.yml")).unwrap().contains("CONVENTIONS.md"));
    assert!(!fs::read_to_string(home.join(".cursor/mcp.json")).unwrap().contains("\"aice\""));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn gate2_audit_fixes_markdown_panic_inspect_aider_and_hook_edge_cases() {
    use aice_governance::get_agents_status;
    use aice_governance::rules_markdown::strip_all_markdown_directives;

    // 1. Short HTML comments must never panic in rules_markdown
    let (stripped, had) = strip_all_markdown_directives("<!-->\n<!--->\nhello\n");
    assert!(!had && stripped.contains("hello"));

    // 2. agents_inspect reports wired HookMode::Active even if pre_tool_use.py is missing on disk
    let home = fresh_dir("gate2_inspect");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        "{\"hooks\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 /tmp/.aice/hooks/pre_tool_use.py --hook=active\"}]}]}}\n",
    ).unwrap();
    fs::write(
        home.join(".gemini/config/hooks.json"),
        "{\"aice-guard\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 /tmp/.aice/hooks/pre_tool_use.py --hook=active\"}]}]}}\n",
    ).unwrap();
    let st = get_agents_status(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: None,
        global_rules: false,
        global_rules_explicit: None,
    });
    assert_eq!(st.agents.iter().find(|a| a.id.as_str() == "claude").unwrap().hook_mode, Some(HookMode::Active));
    assert_eq!(st.agents.iter().find(|a| a.id.as_str() == "agy").unwrap().hook_mode, Some(HookMode::Active));

    // 3. Aider does NOT inject read: CONVENTIONS.md when global_mode is None and CONVENTIONS.md absent;
    //    remove_agents prunes empty mcpServers from ~/.gemini/settings.json
    fs::write(home.join(".aider.conf.yml"), "model: gpt-4o\n").unwrap();
    fs::write(home.join(".gemini/settings.json"), "{\"mcpServers\":{\"aice\":{\"command\":\"aice\"}}}\n").unwrap();
    let _ = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("aider".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(!fs::read_to_string(home.join(".aider.conf.yml")).unwrap().contains("CONVENTIONS.md"));
    let _ = remove_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("agy".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(!fs::read_to_string(home.join(".gemini/settings.json")).unwrap().contains("mcpServers"));

    // 4. pre_tool_use.py Gate 2 fixes (unspaced redirs, dir_path, JSON-str arrays, ext redir, env prefix, ||, cd subshell, grep flags, python3 -c, /qa+/research, URI #/?)
    let repo = home.join("repo");
    let ext = home.join("ext");
    fs::create_dir_all(repo.join("src/sub")).unwrap();
    fs::create_dir_all(repo.join("docs")).unwrap();
    fs::create_dir_all(repo.join("assets")).unwrap();
    fs::create_dir_all(&ext).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("Makefile"), "all:\n\techo ok\n").unwrap();
    fs::write(repo.join("src/app.ts"), "export const x = 1;\n").unwrap();
    fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(repo.join("src/sub/a.rs"), "pub fn a() {}\n").unwrap();
    fs::write(repo.join("docs/arch.png"), b"\x89PNG").unwrap();
    fs::write(repo.join("assets/receipt_sample.png"), b"\x89PNG").unwrap();
    fs::write(ext.join("a.txt"), "hello\n").unwrap();

    let db_path = home.join("db#test?.db");
    let py_db = format!(
        "import sqlite3; c=sqlite3.connect('{}'); c.execute('CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, agent_name TEXT, nesting_depth INTEGER)'); c.execute(\"INSERT INTO conversation_summaries VALUES ('c-qa','qa',1)\"); c.commit(); c.close()",
        db_path.display()
    );
    assert!(Command::new("python3").args(["-c", &py_db]).status().unwrap().success());

    let rlog = home.join("routing_g2.jsonl");
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", db_path.to_str().unwrap()),
    ];

    // Unspaced redir writes into workspace + python3 -c write (source or binary) -> deny
    for bad in [
        "echo hi>src/app.ts".to_string(),
        format!("cat {}>src/app.ts", ext.join("a.txt").display()),
        "python3 -c \"open('Makefile','w').write('x')\"".to_string(),
        "python3 -c \"open('assets/receipt_sample.png','wb').write(b'x')\"".to_string(),
    ] {
        let p = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", bad.replace('"', "\\\""));
        assert_eq!(run_hook_rust(&repo, &envs, &p).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"), "expected deny for {bad}");
    }
    // Untranslatable read-only shell commands (python3 -c reads, grep -w) -> safe pass-through allow (fallback)
    for ok_ro in [
        "python3 -c \"print(open('src/app.ts').read())\"",
        "python3 -c \"open('src/main.rs').read()\"",
        "python3 -c \"open('assets/receipt_sample.png','rb').read(); open('src/main.rs').read()\"",
        "grep -w export src/app.ts",
    ] {
        let p = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", ok_ro.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &p);
        let obj = res.as_object().unwrap();
        assert_eq!(obj.get("decision").and_then(JsonValue::as_str), Some("allow"), "expected passthrough allow for {ok_ro}");
        assert!(obj.get("overwrite").is_none(), "read-only passthrough must not rewrite: {ok_ro}");
    }
    let log_before_bin = fs::read_to_string(&rlog).unwrap_or_default().lines().count();
    for ok_bin in [
        "python3 -c \"open('assets/receipt_sample.png','rb').read()\"",
        "python3 -c \"import struct, zlib; d=open('assets/receipt_sample.png','rb').read(); print(struct.unpack('>II', d[16:24]))\"",
        "node -e \"require('fs').readFileSync('assets/receipt_sample.png')\"",
    ] {
        let p = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", ok_bin.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &p);
        let obj = res.as_object().unwrap();
        assert_eq!(obj.get("decision").and_then(JsonValue::as_str), Some("allow"), "expected allow fallback for {ok_bin}");
        assert!(obj.get("overwrite").is_none(), "binary python3/node inspection must not rewrite: {ok_bin}");
    }
    let new_log_lines: Vec<String> = fs::read_to_string(&rlog).unwrap().lines().skip(log_before_bin).map(str::to_string).collect();
    assert_eq!(new_log_lines.len(), 3);
    assert!(new_log_lines.iter().all(|l| l.contains("\"routing\":\"fallback\"") && l.contains("\"reason\":\"multimodal_or_binary\"")), "logs={new_log_lines:?}");

    // Gemini dir_path external -> allow fallback
    for tool in ["list_directory", "search_file_content"] {
        let p = format!("{{\"toolCall\":{{\"name\":\"{tool}\",\"args\":{{\"dir_path\":\"{}\"}}}}}}", ext.display());
        assert_eq!(run_hook_rust(&repo, &envs, &p).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"), "expected allow for {tool}");
    }

    // read_many_files JSON-string-encoded array
    let rmf_bad = format!("{{\"tool_name\":\"read_many_files\",\"tool_input\":{{\"paths\":\"[\\\"src/app.ts\\\"]\"}},\"cwd\":\"{}\"}}", repo.display());
    assert_eq!(run_hook_rust(&repo, &envs, &rmf_bad).as_object().unwrap().get("hookSpecificOutput").and_then(JsonValue::as_object).and_then(|m| m.get("permissionDecision")).and_then(JsonValue::as_str), Some("deny"));
    let rmf_ok = format!("{{\"tool_name\":\"read_many_files\",\"tool_input\":{{\"paths\":\"[\\\"docs/arch.png\\\"]\"}},\"cwd\":\"{}\"}}", repo.display());
    assert!(run_hook_rust(&repo, &envs, &rmf_ok).as_object().unwrap().is_empty());

    // Redirected `cat src/app.ts > ext_out` passes through cleanly (no // file: header corruption);
    // FOO=1 sh -c, || chain, (cd sub && cat) isolation, grep -i / --regexp= rewrite cleanly
    let ext_out = ext.join("out.txt");
    let redir_p = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cat src/app.ts > {}\"}}}}}}",
        ext_out.display()
    );
    let redir_res = run_hook_rust(&repo, &envs, &redir_p);
    let redir_obj = redir_res.as_object().unwrap();
    assert_eq!(redir_obj.get("decision").and_then(JsonValue::as_str), Some("allow"));
    assert!(redir_obj.get("overwrite").is_none(), "redirected cat must pass through without injecting // file: headers");
    let cases = [
        ("FOO=1 sh -c 'cat src/app.ts'".to_string(), "FOO=1 AICE_HOOK_ROUTED=1 aice read --full src/app.ts".to_string()),
        ("cat src/app.ts || echo fallback".to_string(), "AICE_HOOK_ROUTED=1 aice read --full src/app.ts || echo fallback".to_string()),
        ("(cd src/sub && cat a.rs) && cat src/app.ts".to_string(), "(cd src/sub && AICE_HOOK_ROUTED=1 aice read --full a.rs) && AICE_HOOK_ROUTED=1 aice read --full src/app.ts".to_string()),
        ("(cd src/sub && cat a.rs)".to_string(), "(cd src/sub && AICE_HOOK_ROUTED=1 aice read --full a.rs)".to_string()),
        ("sh -c \"cd src/sub && cat a.rs\"".to_string(), "(cd src/sub && AICE_HOOK_ROUTED=1 aice read --full a.rs)".to_string()),
        ("(cd src/sub && cat a.rs) && (cd src && cat app.ts)".to_string(), "(cd src/sub && AICE_HOOK_ROUTED=1 aice read --full a.rs) && (cd src && AICE_HOOK_ROUTED=1 aice read --full app.ts)".to_string()),
        ("grep -i --regexp=export src/app.ts".to_string(), "AICE_HOOK_ROUTED=1 aice search -i export src/app.ts".to_string()),
        ("grep -F export src/app.ts".to_string(), "AICE_HOOK_ROUTED=1 aice search -F export src/app.ts".to_string()),
    ];
    for (cmd_in, expected_ow) in cases {
        let p = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{}\"}}}}}}", cmd_in.replace('"', "\\\""));
        let res = run_hook_rust(&repo, &envs, &p);
        let obj = res.as_object().unwrap();
        assert_eq!(obj.get("decision").and_then(JsonValue::as_str), Some("allow"), "for {cmd_in}");
        let ow = obj.get("overwrite").and_then(JsonValue::as_object).unwrap().get("CommandLine").and_then(JsonValue::as_str).unwrap();
        assert_eq!(ow, expected_ow, "for {cmd_in}");
    }

    // Verify executing rewritten `(cd src/sub && cat a.rs)` + `; pwd` in bash does NOT leak `cd` to outer shell
    let sub_p = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"(cd src/sub && cat a.rs)\"}}}";
    let sub_ow = run_hook_rust(&repo, &envs, sub_p)
        .as_object().unwrap().get("overwrite").and_then(JsonValue::as_object).unwrap()
        .get("CommandLine").and_then(JsonValue::as_str).unwrap().to_string();
    let pwd_out = Command::new("bash")
        .args(["-c", &format!("{sub_ow} >/dev/null 2>&1; pwd")])
        .current_dir(&repo)
        .output()
        .expect("run bash pwd check");
    let expected_pwd = fs::canonicalize(&repo).unwrap().display().to_string();
    assert_eq!(String::from_utf8_lossy(&pwd_out.stdout).trim(), expected_pwd, "cd leaked out of {sub_ow}");

    // lastUserInput /qa & /research + SQLite URI with #/?
    for input in ["/qa check tests", "/research inspect src"] {
        let p = format!("{{\"lastUserInput\":\"{input}\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", repo.join("src/app.ts").display());
        assert_eq!(run_hook_rust(&repo, &envs, &p).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"), "for {input}");
    }
    let p_norm_prompt = format!("{{\"lastUserInput\":\"please do research on bug 1\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", repo.join("src/app.ts").display());
    assert_eq!(run_hook_rust(&repo, &envs, &p_norm_prompt).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("deny"));
    let p_db = format!("{{\"conversationId\":\"c-qa\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}", repo.join("src/app.ts").display());
    assert_eq!(run_hook_rust(&repo, &envs, &p_db).as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    // 5. install.sh uses CARGO_TARGET_DIR and guards ~/.gemini schema dir creation
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let inst_src = fs::read_to_string(repo_root.join("install.sh")).unwrap();
    assert!(inst_src.contains("CARGO_TARGET_DIR"));
    let dry_out = Command::new("bash")
        .arg(repo_root.join("install.sh"))
        .args(["--dry-run", "--no-update", "--no-cheatsheet"])
        .env("HOME", &home)
        .env("AICE_AGENT_HOME", home.join("clean_home"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("install.sh dry-run");
    assert!(dry_out.status.success(), "stderr={}", String::from_utf8_lossy(&dry_out.stderr));
    let dry_txt = String::from_utf8_lossy(&dry_out.stdout);
    assert!(!dry_txt.contains("antigravity-cli/mcp/aice"), "must not create .gemini schemas when .gemini & agy/gemini absent: {dry_txt}");

    let _ = fs::remove_dir_all(&home);
}
