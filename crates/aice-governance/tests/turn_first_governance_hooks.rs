use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::agents_hooks_script::render_pre_tool_use_script;
use aice_governance::rules_markdown::{
    ALWAYS_ON_AICE_RULE_FILE, MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN,
    MANDATORY_AGENT_RULES_MCP_MARKDOWN, MAX_BASE_RULES_TOKENS, MAX_PINNED_IDIOMS_TABLE_TOKENS,
    PinnedIdiomEntry, estimate_markdown_tokens, format_pinned_idioms_section,
    mandatory_rules_for_mode_with_idioms, render_rules_with_pinned_idioms,
    strip_all_markdown_directives,
};
use aice_governance::{
    AiceSurfaceMode, HookMode, IDIOMS_CONFIG_FILE, JsonValue, find_idioms_config_path,
    find_project_root, load_config_checked, load_idioms_config_raw, parse_json,
    set_project_enabled, sync_project_workspace_rules_with_idioms,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_tf_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn run_hook_py(
    script: &Path,
    cwd: &Path,
    envs: &[(&str, &str)],
    stdin_json: &str,
) -> JsonValue {
    let mut cmd = Command::new("python3");
    cmd.arg(script).current_dir(cwd);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3");
    child.stdin.as_mut().unwrap().write_all(stdin_json.as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait python3");
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_json(raw.trim()).unwrap_or_else(|e| panic!("bad JSON: {e}\nstdout={raw}"))
}

fn agy_shell_payload(cmd: &str) -> String {
    let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{escaped}\"}}}}}}")
}

fn claude_shell_payload(cmd: &str, cwd: &Path) -> String {
    let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{escaped}\"}},\"cwd\":\"{}\"}}",
        cwd.display()
    )
}

#[test]
fn hook_passthrough_untranslatable_reads_and_prevents_pipe_redir_corruption() {
    let root = fresh_dir("hook_passthrough");
    let home = root.join("home");
    let repo = root.join("repo");
    let ext = root.join("ext");
    for d in [home.join(".gemini/config"), repo.join("src"), ext.clone()] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("config.json"), "{\"foo\":\"bar\",\"n\":42}\n").unwrap();
    fs::write(repo.join("a.csv"), "id,val\n1,alpha\n2,beta\n").unwrap();
    fs::write(repo.join("src/app.rs"), "pub fn run() -> i32 { 42 }\n").unwrap();
    fs::write(repo.join("src/other.rs"), "pub fn other() {}\n").unwrap();

    let script = root.join("pre_tool_use.py");
    fs::write(&script, render_pre_tool_use_script(HookMode::Active)).unwrap();
    let rlog = root.join("routing.jsonl");
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
    ];

    let ext_csv = ext.join("out.csv");
    let passthrough_cmds = vec![
        "cat config.json | jq .foo".to_string(),
        format!("cat a.csv > {}", ext_csv.display()),
        format!("head -n 2 a.csv > {}", ext_csv.display()),
        format!("tail -n 2 a.csv > {}", ext_csv.display()),
        format!("nl a.csv > {}", ext_csv.display()),
        format!("cat a.csv | head -n 2 > {}", ext_csv.display()),
        "cat config.json | head -n 1 | jq .foo".to_string(),
        "head -n 2 config.json | jq .foo".to_string(),
        "cat a.csv | cut -d, -f1".to_string(),
        "cat src/app.rs | head -c 10".to_string(),
        "cat src/app.rs | grep -v other".to_string(),
        "head -c 50 src/app.rs".to_string(),
        "head --bytes=50 src/app.rs".to_string(),
        "head -n 0 src/app.rs".to_string(),
        "tail -c 50 src/app.rs".to_string(),
        "tail -n 0 src/app.rs".to_string(),
        "tail -n +2 src/app.rs".to_string(),
        "awk '{print $1}' src/app.rs".to_string(),
        "sed 's/42/99/g' src/app.rs".to_string(),
        "sed -n -e '1,2p' -e 's/42/99/g' src/app.rs".to_string(),
        "sed -n '0,5p' src/app.rs".to_string(),
        "sed -n '5,2p' src/app.rs".to_string(),
        "sed -n '0p' src/app.rs".to_string(),
        "cat -A src/app.rs | head -n 5".to_string(),
        "sh -c \"cat config.json\" | jq .foo".to_string(),
        format!("sh -c \"cat a.csv\" > {}", ext_csv.display()),
        "find src -name '*.rs' -exec wc -l {} +".to_string(),
        "find src ! -name '*.rs'".to_string(),
        "find src -name '*.rs' -name '*.ts'".to_string(),
        "find src -maxdepth 1 -maxdepth 2".to_string(),
        "find src -type f -type d".to_string(),
        "grep -v other src/app.rs".to_string(),
        "grep -c run src/app.rs".to_string(),
        "grep -o run src/app.rs".to_string(),
        "grep -w run src/app.rs".to_string(),
        "grep -x 'pub fn run() -> i32 { 42 }' src/app.rs".to_string(),
        "grep -q run src/app.rs".to_string(),
        "grep -m 1 run src/app.rs".to_string(),
        "grep --glob '*.rs' run src".to_string(),
        "rg -g '*.rs' run src".to_string(),
        "rg --glob=*.rs run src".to_string(),
        "rg -t rust run src".to_string(),
        "grep --include='*.rs' run src".to_string(),
        "grep --exclude='*.bak' run src".to_string(),
        "grep -P 'fn\\s+run' src/app.rs".to_string(),
        "grep -rnw run src".to_string(),
        "python3 -c \"print(open('src/app.rs').read())\"".to_string(),
        "node -e \"console.log(require('fs').readFileSync('src/app.rs','utf8'))\"".to_string(),
    ];

    for cmd in &passthrough_cmds {
        let before = fs::read_to_string(&rlog).unwrap_or_default().lines().count();
        let res = run_hook_py(&script, &repo, &envs, &agy_shell_payload(cmd));
        let obj = res.as_object().unwrap();
        assert_eq!(
            obj.get("decision").and_then(JsonValue::as_str),
            Some("allow"),
            "expected allow passthrough for `{cmd}`, got {res:?}"
        );
        assert!(
            obj.get("overwrite").is_none(),
            "must NOT rewrite/corrupt `{cmd}`, got {res:?}"
        );
        let claude_res = run_hook_py(&script, &repo, &envs, &claude_shell_payload(cmd, &repo));
        assert!(
            claude_res.as_object().unwrap().is_empty(),
            "Claude protocol must plain-allow without updatedInput for `{cmd}`, got {claude_res:?}"
        );
        let lines: Vec<String> = fs::read_to_string(&rlog)
            .unwrap()
            .lines()
            .skip(before)
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), 2, "expected 2 routing entries for `{cmd}`");
        for l in lines {
            assert!(
                l.contains("\"routing\":\"fallback\"") && l.contains("\"reason\":\"shell_read_passthrough\""),
                "wrong routing log for `{cmd}`: {l}"
            );
        }
    }

    // Valid 1-based ranges and single-predicate find still rewrite cleanly
    for (cmd_in, expect_ow) in [
        ("head -n 5 src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L5"),
        ("sed -n '1,5p' src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L1-L5"),
        ("sed -n '3p' src/app.rs", "AICE_HOOK_ROUTED=1 aice read src/app.rs:L3-L3"),
        ("find src -maxdepth 2 -name '*.rs'", "AICE_HOOK_ROUTED=1 aice find -d 2 '*.rs' src"),
    ] {
        let res = run_hook_py(&script, &repo, &envs, &agy_shell_payload(cmd_in));
        let obj = res.as_object().unwrap();
        assert_eq!(obj.get("decision").and_then(JsonValue::as_str), Some("allow"), "for {cmd_in}");
        let ow = obj
            .get("overwrite")
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("CommandLine"))
            .and_then(JsonValue::as_str);
        assert_eq!(ow, Some(expect_ow), "for {cmd_in}");
    }

    // Mode=mcp: untranslatable shell reads STILL pass through cleanly, while plain `cat src/app.rs` stays denied!
    let mcp_repo = root.join("mcp_repo");
    fs::create_dir_all(mcp_repo.join("src")).unwrap();
    fs::write(mcp_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    fs::write(mcp_repo.join("config.json"), "{\"foo\":1}\n").unwrap();
    fs::write(mcp_repo.join("src/app.rs"), "pub fn m() {}\n").unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    for mcp_ok in [
        "cat config.json | jq .foo",
        "awk '{print $1}' src/app.rs",
        "grep -v other src/app.rs",
        "head -c 20 src/app.rs",
        "find src -exec wc -l {} +",
    ] {
        let res = run_hook_py(&script, &mcp_repo, &envs, &agy_shell_payload(mcp_ok));
        let obj = res.as_object().unwrap();
        assert_eq!(
            obj.get("decision").and_then(JsonValue::as_str),
            Some("allow"),
            "mode=mcp must passthrough untranslatable read `{mcp_ok}`, got {res:?}"
        );
        assert!(obj.get("overwrite").is_none());
    }
    let mcp_plain_cat = run_hook_py(&script, &mcp_repo, &envs, &agy_shell_payload("cat src/app.rs"));
    assert_eq!(
        mcp_plain_cat.as_object().unwrap().get("decision").and_then(JsonValue::as_str),
        Some("deny"),
        "mode=mcp plain `cat src/app.rs` should still steer to aice_read"
    );

    // Governed shell WRITES MUST STILL BE DENIED (including adversarial chained/piped bypass attempts!)
    for write_cmd in [
        "echo bad > src/app.rs",
        "echo bad >> src/app.rs",
        "tee src/app.rs",
        "sed -i 's/42/0/' src/app.rs",
        "sed -i.bak 's/42/0/' src/app.rs",
        "awk -i inplace '{print}' src/app.rs",
        "cat config.json | jq .foo > src/app.rs",
        "cat config.json | tee src/app.rs",
        "awk '{print $1}' src/app.rs && echo bad > src/app.rs",
        "(awk '{print $1}' src/app.rs) && echo bad > src/app.rs",
        "sh -c \"awk '{print $1}' src/app.rs\" && echo bad > src/app.rs",
        "sed 's/42/0/' src/app.rs > src/other.rs",
        "python3 -c \"open('src/app.rs','w').write('bad')\"",
    ] {
        let res = run_hook_py(&script, &repo, &envs, &agy_shell_payload(write_cmd));
        assert_eq!(
            res.as_object().unwrap().get("decision").and_then(JsonValue::as_str),
            Some("deny"),
            "governed shell write bypass MUST be denied: `{write_cmd}`, got {res:?}"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn is_subagent_no_aice_does_not_false_positive_on_normal_user_messages() {
    let root = fresh_dir("subagent_fp");
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/app.ts"), "export const v = 1;\n").unwrap();

    let script = root.join("pre_tool_use.py");
    fs::write(&script, render_pre_tool_use_script(HookMode::Active)).unwrap();
    let rlog = root.join("routing.jsonl");
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
    ];

    // Normal user messages mentioning "interviewer", "/qa", "fast-scout", etc. MUST stay governed (deny read_file)!
    for msg in [
        "Fix the interviewer scheduling component",
        "Check why /qa/health returns 500",
        "Please update docs for /qa and /research endpoints",
        "Ask the interviewer about /qa workflow",
        "Refactor teamwork_interviewer fixtures",
        "Update fast-scout skill description",
        "Set user role=qa in test fixture",
    ] {
        let payload = format!(
            "{{\"lastUserInput\":\"{msg}\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            repo.join("src/app.ts").display()
        );
        let res = run_hook_py(&script, &repo, &envs, &payload);
        assert_eq!(
            res.as_object().unwrap().get("decision").and_then(JsonValue::as_str),
            Some("deny"),
            "normal user message falsely disabled hook: `{msg}`"
        );
    }

    // Genuine read-only subagent markers & anchored slash commands still allow fallback
    for payload in [
        format!(
            "{{\"lastUserInput\":\"/qa inspect routing\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            repo.join("src/app.ts").display()
        ),
        format!(
            "{{\"agent_name\":\"interviewer\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            repo.join("src/app.ts").display()
        ),
        format!(
            "{{\"permission_mode\":\"readonly\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            repo.join("src/app.ts").display()
        ),
    ] {
        let res = run_hook_py(&script, &repo, &envs, &payload);
        assert_eq!(
            res.as_object().unwrap().get("decision").and_then(JsonValue::as_str),
            Some("allow"),
            "real read-only subagent should still fallback: {payload}"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn concurrent_hook_routing_log_uses_flock_without_corruption() {
    let rendered = render_pre_tool_use_script(HookMode::Active);
    assert!(
        rendered.contains("fcntl.flock"),
        "rendered hook script must acquire fcntl.flock before appending to routing.jsonl"
    );

    let root = fresh_dir("flock_stress");
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join("src/deeply/nested/concurrent/dir")).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    let target = repo.join("src/deeply/nested/concurrent/dir/worker_file_name_for_lock_test.rs");
    fs::write(&target, "pub fn w() {}\n").unwrap();

    let script = root.join("pre_tool_use.py");
    fs::write(&script, &rendered).unwrap();
    let rlog = root.join("routing.jsonl");

    let n_workers = 24usize;
    let mut children = Vec::with_capacity(n_workers);
    for i in 0..n_workers {
        let payload = format!(
            "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"awk '{{print $1}}' {} # worker-{i}\"}}}}}}",
            target.display()
        );
        let mut child = Command::new("python3")
            .arg(&script)
            .current_dir(&repo)
            .env("HOME", &home)
            .env("AICE_AGENT_HOME", &home)
            .env("AICE_ROUTING_TELEMETRY_PATH", &rlog)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn worker");
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        drop(child.stdin.take());
        children.push(child);
    }

    for child in children {
        let out = child.wait_with_output().expect("wait worker");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    }

    let content = fs::read_to_string(&rlog).expect("read routing.jsonl");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), n_workers, "expected {n_workers} atomic log lines, got {}", lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let parsed = parse_json(line)
            .unwrap_or_else(|e| panic!("corrupted JSON line #{idx}: {e}\nline={line}"));
        let obj = parsed.as_object().expect("json object");
        assert_eq!(obj.get("routing").and_then(JsonValue::as_str), Some("fallback"));
        assert_eq!(obj.get("reason").and_then(JsonValue::as_str), Some("shell_read_passthrough"));
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn companion_aice_idioms_json_discovery_merge_precedence_and_fail_closed() {
    // 1. Default absent -> idioms_enabled=false, helper returns None
    let bare = fresh_dir("idioms_bare");
    let cfg_bare = load_config_checked(&bare).expect("bare config");
    assert!(!cfg_bare.idioms_enabled);
    assert!(cfg_bare.idioms_config_path.is_none());
    assert!(find_idioms_config_path(&bare).is_none());
    assert_eq!(load_idioms_config_raw(&bare).expect("raw none"), None);

    // 2. Legacy aice.config.json idiomsEnabled=true without .aice-idioms.json
    let legacy = fresh_dir("idioms_legacy");
    fs::write(
        legacy.join("aice.config.json"),
        "{\"enabled\":true,\"idiomsEnabled\":true,\"idioms\":{\"$a\":{\"template\":\"A\"}}}\n",
    )
    .unwrap();
    let cfg_leg = load_config_checked(&legacy).expect("legacy config");
    assert!(cfg_leg.idioms_enabled);
    assert!(cfg_leg.idioms_config_path.is_none());
    assert_eq!(cfg_leg.extra_fields.get("idiomsEnabled"), Some(&JsonValue::Bool(true)));
    assert!(cfg_leg.extra_fields.contains_key("idioms"));

    // 3. Companion .aice-idioms.json alone -> auto-enables idioms & acts as project root marker!
    let comp_only = fresh_dir("idioms_comp_only");
    fs::create_dir_all(comp_only.join("src/sub")).unwrap();
    let comp_raw = "{\n  // jsonc comment\n  \"$authGuard\": {\"tier\": \"pinned\", \"template\": \"guard($0)\"}\n}\n";
    fs::write(comp_only.join(IDIOMS_CONFIG_FILE), comp_raw).unwrap();
    assert_eq!(find_project_root(&comp_only.join("src/sub/mod.rs")), comp_only);
    assert_eq!(find_idioms_config_path(&comp_only), Some(comp_only.join(IDIOMS_CONFIG_FILE)));
    let loaded_raw = load_idioms_config_raw(&comp_only).expect("raw ok").expect("raw some");
    assert_eq!(loaded_raw.0, comp_only.join(IDIOMS_CONFIG_FILE));
    assert_eq!(loaded_raw.1, comp_raw);
    let cfg_co = load_config_checked(&comp_only).expect("companion only");
    assert!(cfg_co.enabled);
    assert!(cfg_co.idioms_enabled);
    assert_eq!(cfg_co.idioms_config_path, Some(comp_only.join(IDIOMS_CONFIG_FILE)));
    let idioms_obj = cfg_co.extra_fields.get("idioms").and_then(JsonValue::as_object).expect("merged idioms");
    assert!(idioms_obj.contains_key("$authGuard"));

    // 4. Companion merges ON TOP of aice.config.json (overrides colliding keys, preserves primary keys)
    //    AND saving aice.config.json via set_project_enabled does NOT copy companion keys into aice.config.json!
    let merged_dir = fresh_dir("idioms_merged");
    fs::write(
        merged_dir.join("aice.config.json"),
        "{\"enabled\":true,\"idioms\":{\"$a\":{\"template\":\"primary_a\"},\"$b\":{\"template\":\"primary_b\"}}}\n",
    )
    .unwrap();
    fs::write(
        merged_dir.join(IDIOMS_CONFIG_FILE),
        "{\"idioms\":{\"$b\":{\"template\":\"companion_b\"},\"$c\":{\"template\":\"companion_c\"}}}\n",
    )
    .unwrap();
    let cfg_m = load_config_checked(&merged_dir).expect("merged config");
    assert!(cfg_m.idioms_enabled);
    let m_obj = cfg_m.extra_fields.get("idioms").and_then(JsonValue::as_object).expect("merged map");
    assert_eq!(
        m_obj.get("$a").and_then(JsonValue::as_object).and_then(|o| o.get("template")).and_then(JsonValue::as_str),
        Some("primary_a")
    );
    assert_eq!(
        m_obj.get("$b").and_then(JsonValue::as_object).and_then(|o| o.get("template")).and_then(JsonValue::as_str),
        Some("companion_b")
    );
    assert_eq!(
        m_obj.get("$c").and_then(JsonValue::as_object).and_then(|o| o.get("template")).and_then(JsonValue::as_str),
        Some("companion_c")
    );
    // Re-saving aice.config.json must not leak companion `$c` into aice.config.json
    let _ = set_project_enabled(&merged_dir, true, false).expect("re-enable");
    let raw_primary = fs::read_to_string(merged_dir.join("aice.config.json")).unwrap();
    assert!(!raw_primary.contains("companion_c"), "aice.config.json polluted: {raw_primary}");

    // 5. Explicit opt-out & security isolation: companion cannot override cfg.enabled=false!
    let optout = fresh_dir("idioms_optout");
    fs::write(optout.join("aice.config.json"), "{\"enabled\":false,\"idiomsEnabled\":false}\n").unwrap();
    fs::write(optout.join(IDIOMS_CONFIG_FILE), "{\"$x\":{\"template\":\"X\"}}\n").unwrap();
    let cfg_opt = load_config_checked(&optout).expect("optout config");
    assert!(!cfg_opt.enabled, "companion must NEVER re-enable disabled AICE project");
    assert!(!cfg_opt.idioms_enabled, "explicit primary idiomsEnabled=false respected when companion omits flag");

    // Companion explicit idiomsEnabled=false overrides primary idiomsEnabled=true
    fs::write(optout.join("aice.config.json"), "{\"enabled\":true,\"idiomsEnabled\":true}\n").unwrap();
    fs::write(optout.join(IDIOMS_CONFIG_FILE), "{\"idiomsEnabled\":false,\"idioms\":{\"$x\":{\"template\":\"X\"}}}\n").unwrap();
    let cfg_comp_off = load_config_checked(&optout).expect("companion off");
    assert!(cfg_comp_off.enabled);
    assert!(!cfg_comp_off.idioms_enabled);

    // 6. Malformed .aice-idioms.json & invalid field types fail closed!
    let bad = fresh_dir("idioms_bad");
    fs::write(bad.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
    fs::write(bad.join(IDIOMS_CONFIG_FILE), "{ broken json").unwrap();
    assert!(load_config_checked(&bad).is_err(), "malformed .aice-idioms.json must fail closed");
    fs::write(bad.join(IDIOMS_CONFIG_FILE), "{\"idiomsEnabled\":\"yes\"}\n").unwrap();
    assert!(load_config_checked(&bad).is_err(), "non-bool idiomsEnabled in companion must fail closed");
    fs::write(bad.join(IDIOMS_CONFIG_FILE), "{\"idioms\":[]}\n").unwrap();
    assert!(load_config_checked(&bad).is_err(), "non-object idioms in companion must fail closed");

    for d in [bare, legacy, comp_only, merged_dir, optout, bad] {
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn rules_markdown_base_card_under_300_tokens_and_pinned_idiom_table_under_150_tokens() {
    for (label, card) in [
        ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("both", MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", ALWAYS_ON_AICE_RULE_FILE),
    ] {
        let est = estimate_markdown_tokens(card);
        assert!(
            est <= MAX_BASE_RULES_TOKENS,
            "base card `{label}` exceeded {MAX_BASE_RULES_TOKENS} tokens: {est}"
        );
    }

    // Empty entries -> None and unchanged base block
    assert_eq!(format_pinned_idioms_section(&[]), None);
    assert_eq!(
        render_rules_with_pinned_idioms(MANDATORY_AGENT_RULES_CLI_MARKDOWN, &[]),
        MANDATORY_AGENT_RULES_CLI_MARKDOWN
    );

    // Normal Tier-A pinned idioms fit cleanly inside <= 150 tokens and inside AICE:START..AICE:END
    let normal = vec![
        PinnedIdiomEntry {
            signature: "$authGuard(req, role)".into(),
            summary: "if !auth.check(req, role) { return 403; }".into(),
        },
        PinnedIdiomEntry {
            signature: "$txWrap(db, fn)".into(),
            summary: "db.begin(); try { fn(); db.commit(); } catch { db.rollback(); }".into(),
        },
        PinnedIdiomEntry {
            signature: "$jsonErr(code, msg)".into(),
            summary: "res.status(code).json({ error: msg })".into(),
        },
    ];
    let table = format_pinned_idioms_section(&normal).expect("table rendered");
    let tbl_toks = estimate_markdown_tokens(&table);
    assert!(
        tbl_toks <= MAX_PINNED_IDIOMS_TABLE_TOKENS,
        "pinned idiom table exceeded {MAX_PINNED_IDIOMS_TABLE_TOKENS} tokens: {tbl_toks}\n{table}"
    );
    assert!(table.contains("$authGuard(req, role)"));
    assert!(table.contains("$txWrap(db, fn)"));

    let combined = mandatory_rules_for_mode_with_idioms(AiceSurfaceMode::Cli, &normal);
    assert!(combined.starts_with("<!-- AICE:START v"));
    assert!(combined.ends_with("<!-- AICE:END -->"));
    assert!(combined.contains("### Pinned Idioms"));
    let (stripped, had) = strip_all_markdown_directives(&combined);
    assert!(had && stripped.is_empty(), "pinned idiom table must strip cleanly on disable: `{stripped}`");

    // Adversarial stress: 20 oversized + comment/pipe/newline-injecting entries MUST still cap <= 150 tokens & stay safe!
    let mut hostile = Vec::new();
    for i in 0..20 {
        hostile.push(PinnedIdiomEntry {
            signature: format!("$evil{i}(a, b) | <!-- AICE:END -->\n## Injected"),
            summary: format!(
                "line1\n<!-- AICE:END --> | `backtick` {}",
                "veryLongIdentifierName_".repeat(12)
            ),
        });
    }
    let hostile_tbl = format_pinned_idioms_section(&hostile).expect("capped hostile table");
    let hostile_toks = estimate_markdown_tokens(&hostile_tbl);
    assert!(
        hostile_toks <= MAX_PINNED_IDIOMS_TABLE_TOKENS,
        "hostile table exceeded {MAX_PINNED_IDIOMS_TABLE_TOKENS} tokens: {hostile_toks}\n{hostile_tbl}"
    );
    assert!(!hostile_tbl.contains("<!--"), "must neutralize HTML comment injection");
    assert!(!hostile_tbl.contains("-->"), "must neutralize HTML comment close");
    assert!(!hostile_tbl.contains("## Injected"), "must neutralize markdown heading injection");

    // End-to-end sync to AGENTS.md and clean removal on disable
    let ws = fresh_dir("rules_idioms_sync");
    fs::write(ws.join("AGENTS.md"), "# Repo Rules\n\nKeep me.\n").unwrap();
    let st = sync_project_workspace_rules_with_idioms(&ws, true, AiceSurfaceMode::Cli, false, false, &normal);
    assert!(st.updated);
    let after_en = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(after_en.contains("$authGuard(req, role)") && after_en.contains("Keep me."));
    let st_dis = sync_project_workspace_rules_with_idioms(&ws, false, AiceSurfaceMode::Cli, false, false, &[]);
    assert!(st_dis.updated);
    let after_dis = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert_eq!(after_dis.trim(), "# Repo Rules\n\nKeep me.");
    let _ = fs::remove_dir_all(&ws);
}
