use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::count_cl100k;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(name: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_step08_hooks_{name}_{}_{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir temp");
    dir
}

fn aice_bin() -> &'static str {
    env!("CARGO_BIN_EXE_aice")
}

fn run_aice(cwd: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(aice_bin())
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("AICE_AGENT_HOME", home)
        .env("AICE_HOME", home.join(".aice_state"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("run aice")
}

fn run_py_hook(script: &Path, args: &[&str], cwd: &Path, stdin_json: &str) -> JsonValue {
    let mut cmd = Command::new("python3");
    cmd.arg(script).args(args).current_dir(cwd);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3 pre_tool_use.py");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin_json.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait python3 hook");
    assert_eq!(
        out.status.code(),
        Some(0),
        "hook must exit 0; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_json(raw.trim()).unwrap_or_else(|e| panic!("invalid hook JSON: {e}\nstdout={raw}"))
}

fn field<'a>(v: &'a JsonValue, key: &str) -> Option<&'a JsonValue> {
    v.as_object().and_then(|m| m.get(key))
}

#[test]
fn enable_mode_cli_mcp_both_persists_config_and_syncs_single_surface_cards() {
    let root = fresh_dir("enable_modes");
    let home = root.join("home");
    let ws = root.join("repo");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/app.ts"), "export const x = 1;\n").unwrap();

    // 1. Default `aice enable` persists mode="cli" and single-surface CLI AGENTS.md <= 300 tokens
    let en_def = run_aice(&ws, &home, &["enable", "--json"]);
    assert_eq!(en_def.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&en_def.stderr));
    let def_json = parse_json(&String::from_utf8_lossy(&en_def.stdout)).expect("enable json");
    assert_eq!(field(&def_json, "enabled").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(field(&def_json, "mode").and_then(JsonValue::as_str), Some("cli"));

    let cfg_disk = parse_json(&fs::read_to_string(ws.join("aice.config.json")).unwrap()).unwrap();
    assert_eq!(field(&cfg_disk, "mode").and_then(JsonValue::as_str), Some("cli"));

    let cli_card = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(cli_card.contains("aice read"), "CLI card must teach aice read: {cli_card}");
    assert!(cli_card.contains("aice splice"), "CLI card must teach aice splice: {cli_card}");
    assert!(!cli_card.contains("aice_read"), "CLI card must NOT mix MCP aice_read: {cli_card}");
    assert!(!cli_card.contains("aice_splice"), "CLI card must NOT mix MCP aice_splice: {cli_card}");
    assert!(count_cl100k(&cli_card) <= 300, "CLI card exceeded 300 BPE tokens: {}", count_cl100k(&cli_card));

    // 2. `--mode=mcp` persists mode="mcp" and single-surface MCP AGENTS.md <= 300 tokens
    let en_mcp = run_aice(&ws, &home, &["enable", "--mode=mcp", "--json"]);
    assert_eq!(en_mcp.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&en_mcp.stderr));
    let mcp_cfg = parse_json(&fs::read_to_string(ws.join("aice.config.json")).unwrap()).unwrap();
    assert_eq!(field(&mcp_cfg, "mode").and_then(JsonValue::as_str), Some("mcp"));
    let mcp_card = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(mcp_card.contains("aice_read"), "MCP card must teach aice_read: {mcp_card}");
    assert!(mcp_card.contains("aice_splice"), "MCP card must teach aice_splice: {mcp_card}");
    assert!(!mcp_card.contains("aice read"), "MCP card must NOT mix CLI aice read: {mcp_card}");
    assert!(!mcp_card.contains("aice splice"), "MCP card must NOT mix CLI aice splice: {mcp_card}");
    assert!(count_cl100k(&mcp_card) <= 300, "MCP card exceeded 300 BPE tokens: {}", count_cl100k(&mcp_card));

    // 3. `disable` then plain `enable` preserves explicit mode="mcp"
    assert_eq!(run_aice(&ws, &home, &["disable"]).status.code(), Some(0));
    let dis_cfg = parse_json(&fs::read_to_string(ws.join("aice.config.json")).unwrap()).unwrap();
    assert_eq!(field(&dis_cfg, "enabled").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(field(&dis_cfg, "mode").and_then(JsonValue::as_str), Some("mcp"));
    assert_eq!(run_aice(&ws, &home, &["enable"]).status.code(), Some(0));
    let re_cfg = parse_json(&fs::read_to_string(ws.join("aice.config.json")).unwrap()).unwrap();
    assert_eq!(field(&re_cfg, "mode").and_then(JsonValue::as_str), Some("mcp"));

    // 4. `--mode both` (space-separated) persists mode="both" and includes both surfaces <= 300 tokens
    let en_both = run_aice(&ws, &home, &["enable", "--mode", "both", "--json"]);
    assert_eq!(en_both.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&en_both.stderr));
    let both_card = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(both_card.contains("aice read") && both_card.contains("aice_read"));
    assert!(count_cl100k(&both_card) <= 300, "BOTH card exceeded 300 BPE tokens: {}", count_cl100k(&both_card));

    // 5. Legacy config without `mode` defaults cleanly to "cli"; legacy build mode "isolated" still loads
    fs::write(ws.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    let st_leg = run_aice(&ws, &home, &["status", "--json"]);
    assert_eq!(st_leg.status.code(), Some(0));
    let st_leg_j = parse_json(&String::from_utf8_lossy(&st_leg.stdout)).unwrap();
    assert_eq!(field(&st_leg_j, "mode").and_then(JsonValue::as_str), Some("cli"));
    fs::write(ws.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"isolated\"}\n").unwrap();
    assert_eq!(run_aice(&ws, &home, &["status", "--json"]).status.code(), Some(0));

    // 6. Hostile falsification: invalid `--mode`, missing `--mode`, and corrupt config mode MUST fail
    let bad1 = run_aice(&ws, &home, &["enable", "--mode=bogus"]);
    assert_eq!(bad1.status.code(), Some(1), "invalid --mode must fail");
    let bad2 = run_aice(&ws, &home, &["enable", "--mode"]);
    assert_eq!(bad2.status.code(), Some(1), "missing --mode value must fail");
    fs::write(ws.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"bogus\"}\n").unwrap();
    let bad3 = run_aice(&ws, &home, &["status", "--json"]);
    assert_eq!(bad3.status.code(), Some(1), "corrupt config mode must fail closed");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn agents_setup_hook_install_status_and_clean_removal() {
    let root = fresh_dir("agents_hook_lifecycle");
    let home = root.join("home");
    let ws = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(&ws).unwrap();

    // Seed pre-existing user settings & custom hooks that MUST be preserved (including real agy hooks.json group!)
    fs::write(
        home.join(".gemini/settings.json"),
        "{\n  \"theme\": \"dark\",\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\"matcher\": \"Bash\", \"hooks\": [{\"type\": \"command\", \"command\": \"echo user-gemini\"}]}\n    ]\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        home.join(".gemini/config/hooks.json"),
        "{\n  \"rtk-token-optimizer\": {\n    \"PreToolUse\": [\n      {\"matcher\": \"run_command\", \"hooks\": [{\"type\": \"command\", \"command\": \"rtk-agy-hook\", \"timeout\": 5}]}\n    ]\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        "{\n  \"permissions\": {\"allow\": [\"Bash(git status)\"]},\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\"matcher\": \"Bash\", \"hooks\": [{\"type\": \"command\", \"command\": \"echo user-claude\"}]}\n    ]\n  }\n}\n",
    )
    .unwrap();
    fs::write(home.join(".claude.json"), "{\"theme\": \"dark\"}\n").unwrap();

    // 1. Default `aice agents setup` (omitting --hook) installs ZERO hooks
    let s0 = run_aice(&ws, &home, &["agents", "setup", "--json"]);
    assert_eq!(s0.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&s0.stderr));
    let script_path = home.join(".aice/hooks/pre_tool_use.py");
    assert!(!script_path.exists(), "default setup without --hook must not create hook script");
    assert!(!fs::read_to_string(home.join(".gemini/settings.json")).unwrap().contains("pre_tool_use.py"));
    assert!(!fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("pre_tool_use.py"));

    // 2. Opt-in `--hook=nudge` writes 0755 script, wires both claude & agy without duplicating or touching claude mcpServers
    let s1 = run_aice(&ws, &home, &["agents", "setup", "--hook=nudge", "--json"]);
    assert_eq!(s1.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&s1.stderr));
    assert!(script_path.is_file(), "hook script must exist at {}", script_path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&script_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "hook script must have mode 0755, got {:o}", mode);
    }

    // Re-run idempotently: must NOT duplicate AICE entry
    let s1_again = run_aice(&ws, &home, &["agents", "setup", "--hook=nudge", "--json"]);
    assert_eq!(s1_again.status.code(), Some(0));

    let gem_raw = fs::read_to_string(home.join(".gemini/settings.json")).unwrap();
    let agy_hooks_raw = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    let claude_set_raw = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let claude_json_raw = fs::read_to_string(home.join(".claude.json")).unwrap();

    assert!(gem_raw.contains("echo user-gemini") && gem_raw.contains("\"theme\": \"dark\""));
    assert!(!gem_raw.contains("pre_tool_use.py"), "agy hook must live in ~/.gemini/config/hooks.json, not settings.json: {gem_raw}");
    assert!(agy_hooks_raw.contains("rtk-token-optimizer") && agy_hooks_raw.contains("\"aice-guard\""));
    assert_eq!(agy_hooks_raw.matches("pre_tool_use.py").count(), 1, "agy hooks.json must be idempotent: {agy_hooks_raw}");
    assert!(agy_hooks_raw.contains("--hook=nudge") && agy_hooks_raw.contains("\"timeout\": 5"));

    assert!(claude_set_raw.contains("echo user-claude") && claude_set_raw.contains("permissions"));
    assert!(!claude_set_raw.contains("mcpServers"), "CRITICAL: ~/.claude/settings.json must NEVER have mcpServers!");
    assert_eq!(claude_set_raw.matches("pre_tool_use.py").count(), 1, "claude hook must be idempotent: {claude_set_raw}");
    assert!(claude_json_raw.contains("mcpServers") && claude_json_raw.contains("\"aice\""));

    // Status JSON & table expose hookMode="nudge"
    let st_json_out = run_aice(&ws, &home, &["agents", "status", "--json"]);
    assert_eq!(st_json_out.status.code(), Some(0));
    let st_json = parse_json(&String::from_utf8_lossy(&st_json_out.stdout)).unwrap();
    let agents = field(&st_json, "agents").and_then(JsonValue::as_array).unwrap();
    for id in ["claude", "agy"] {
        let entry = agents.iter().find(|a| field(a, "id").and_then(JsonValue::as_str) == Some(id)).unwrap();
        assert_eq!(field(entry, "hookConfigured").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(field(entry, "hookMode").and_then(JsonValue::as_str), Some("nudge"));
    }
    let st_tbl = String::from_utf8_lossy(&run_aice(&ws, &home, &["agents", "status"]).stdout).into_owned();
    assert!(st_tbl.contains("Hook") && st_tbl.contains("nudge"), "status table must show Hook column: {st_tbl}");

    // 3. Upgrade to strict cleanly replaces nudge in-place
    let s2 = run_aice(&ws, &home, &["agents", "setup", "--hook", "strict", "--json"]);
    assert_eq!(s2.status.code(), Some(0));
    let claude_strict = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    assert_eq!(claude_strict.matches("pre_tool_use.py").count(), 1);
    assert!(claude_strict.contains("--hook=strict") && !claude_strict.contains("--hook=nudge"));

    // 4. Single-agent `--hook=off` removes ONLY claude's hook and keeps script alive for agy
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "-a", "claude", "--hook=off"]).status.code(), Some(0));
    assert!(!fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("pre_tool_use.py"));
    assert!(fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap().contains("pre_tool_use.py"));
    assert!(script_path.is_file(), "script must remain while agy still uses it");

    // 5. Full `--hook=off` removes remaining hook and deletes script while keeping user hooks + MCP
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=off"]).status.code(), Some(0));
    assert!(!script_path.exists(), "script must be removed once no agent uses it");
    let gem_off = fs::read_to_string(home.join(".gemini/settings.json")).unwrap();
    let agy_off = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(gem_off.contains("echo user-gemini") && gem_off.contains("mcpServers") && !gem_off.contains("pre_tool_use.py"));
    assert!(agy_off.contains("rtk-token-optimizer") && !agy_off.contains("aice-guard") && !agy_off.contains("pre_tool_use.py"));

    // 6. Re-install strict then `aice agents remove` removes hooks + script + MCP cleanly
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=strict"]).status.code(), Some(0));
    assert!(script_path.is_file());
    assert_eq!(run_aice(&ws, &home, &["agents", "remove"]).status.code(), Some(0));
    assert!(!script_path.exists());
    let claude_removed = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    assert!(claude_removed.contains("echo user-claude") && !claude_removed.contains("pre_tool_use.py"));
    assert!(!claude_removed.contains("mcpServers"));

    // 7. Hostile falsification: bad --hook values exit 1; corrupt settings.json fails closed without wiping
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=invalid"]).status.code(), Some(1));
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook"]).status.code(), Some(1));
    let corrupt_bytes = "{ broken json";
    fs::write(home.join(".claude/settings.json"), corrupt_bytes).unwrap();
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "-a", "claude", "--hook=nudge"]).status.code(), Some(1));
    assert_eq!(fs::read_to_string(home.join(".claude/settings.json")).unwrap(), corrupt_bytes);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pre_tool_use_python_hook_runtime_nudge_strict_and_hostile_cases() {
    let root = fresh_dir("hook_runtime");
    let home = root.join("home");
    let ws_enabled = root.join("ws_enabled");
    let ws_disabled = root.join("ws_disabled");
    let ws_unconfigured = root.join("ws_unconfigured");
    let outside = root.join("outside_dir");
    for d in [
        home.join(".gemini/antigravity-cli/mcp/aice"),
        ws_enabled.join("src"),
        ws_disabled.join("src"),
        ws_unconfigured.join("src"),
        outside.clone(),
    ] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(ws_enabled.join("aice.config.json"), "// jsonc comment\n{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    fs::write(ws_enabled.join("src/app.ts"), "export const a = 1;\n").unwrap();
    fs::write(ws_disabled.join("aice.config.json"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_disabled.join("src/app.ts"), "export const b = 2;\n").unwrap();
    fs::write(ws_unconfigured.join("src/app.ts"), "export const c = 3;\n").unwrap();
    fs::write(outside.join("notes.txt"), "outside\n").unwrap();
    fs::write(home.join(".gemini/antigravity-cli/mcp/aice/aice_read.json"), "{}\n").unwrap();
    fs::write(home.join(".gemini/antigravity-cli/mcp/aice/instructions.md"), "# mcp\n").unwrap();

    // Install real hook script via CLI
    assert_eq!(run_aice(&ws_enabled, &home, &["agents", "setup", "--hook=nudge"]).status.code(), Some(0));
    let script = home.join(".aice/hooks/pre_tool_use.py");
    assert!(script.is_file());

    // 1. Missing config or enabled=false -> IMMEDIATELY allow (even in strict mode!)
    for (dir, label) in [(&ws_unconfigured, "missing"), (&ws_disabled, "disabled")] {
        let target = dir.join("src/app.ts");
        let payload = format!(
            "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
            target.display(),
            dir.display()
        );
        let res = run_py_hook(&script, &["--hook=strict"], dir, &payload);
        assert_eq!(field(&res, "decision").and_then(JsonValue::as_str), Some("allow"), "{label} file read must allow: {res:?}");

        let sh = format!(
            "{{\"tool_name\":\"run_command\",\"tool_input\":{{\"CommandLine\":\"cat src/app.ts\"}},\"cwd\":\"{}\"}}",
            dir.display()
        );
        let sh_res = run_py_hook(&script, &["--hook=strict"], dir, &sh);
        assert_eq!(field(&sh_res, "decision").and_then(JsonValue::as_str), Some("allow"), "{label} shell must allow: {sh_res:?}");
    }

    // 2. Exempt paths MUST always be allowed even in enabled workspace + strict mode
    for exempt in [
        ws_enabled.join("aice.config.json"),
        home.join(".gemini/antigravity-cli/mcp/aice/aice_read.json"),
        home.join(".gemini/antigravity-cli/mcp/aice/instructions.md"),
        ws_enabled.join("instructions.md"),
        outside.join("notes.txt"),
    ] {
        let payload = format!(
            "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
            exempt.display(),
            ws_enabled.display()
        );
        let res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, &payload);
        assert_eq!(
            field(&res, "decision").and_then(JsonValue::as_str),
            Some("allow"),
            "exempt path {} must allow: {res:?}",
            exempt.display()
        );
    }

    // 3. Nudge mode denies all 6 native tools (+ Claude Read/Edit/Write) with 1-line CLI hint, NEVER denies shell or AICE tools
    let app_ts = ws_enabled.join("src/app.ts");
    for tool in [
        "read_file",
        "view_file",
        "edit_file",
        "write_file",
        "replace_file_content",
        "multi_replace_file_content",
        "Read",
        "Edit",
        "Write",
    ] {
        let payload = format!(
            "{{\"tool_name\":\"{tool}\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
            app_ts.display(),
            ws_enabled.display()
        );
        // No --hook arg tests baked-in default (nudge)
        let res = run_py_hook(&script, &[], &ws_enabled, &payload);
        assert_eq!(field(&res, "decision").and_then(JsonValue::as_str), Some("deny"), "nudge must deny {tool}: {res:?}");
        let reason = field(&res, "reason").and_then(JsonValue::as_str).unwrap_or("");
        assert!(!reason.contains('\n'), "hint must be 1 line: {reason:?}");
        assert!(reason.contains("Use aice read/splice"), "CLI hint mismatch: {reason:?}");
    }
    for aice_tool in ["aice_read", "aice_splice", "mcp__aice__aice_read"] {
        let payload = format!(
            "{{\"tool_name\":\"{aice_tool}\",\"tool_input\":{{\"paths\":[\"src/app.ts\"]}},\"cwd\":\"{}\"}}",
            ws_enabled.display()
        );
        let res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, &payload);
        assert_eq!(field(&res, "decision").and_then(JsonValue::as_str), Some("allow"), "{aice_tool} must always allow");
    }
    // Legacy omitted `mode` in aice.config.json defaults to CLI hint
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    let leg_payload = format!(
        "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
        app_ts.display(),
        ws_enabled.display()
    );
    let leg_res = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, &leg_payload);
    assert_eq!(field(&leg_res, "decision").and_then(JsonValue::as_str), Some("deny"));
    assert!(field(&leg_res, "reason").and_then(JsonValue::as_str).unwrap_or("").contains("Use aice read/splice"));
    let nudge_shell = format!(
        "{{\"tool_name\":\"run_command\",\"tool_input\":{{\"CommandLine\":\"cat src/app.ts && grep a src/app.ts\"}},\"cwd\":\"{}\"}}",
        ws_enabled.display()
    );
    let nudge_shell_res = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, &nudge_shell);
    assert_eq!(
        field(&nudge_shell_res, "decision").and_then(JsonValue::as_str),
        Some("allow"),
        "nudge MUST NEVER block shell commands: {nudge_shell_res:?}"
    );

    // 4. MCP mode workspace emits exact MCP hint `Use aice_read/aice_splice`
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"mcp\"}\n").unwrap();
    let mcp_payload = format!(
        "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        app_ts.display(),
        ws_enabled.display()
    );
    let mcp_res = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, &mcp_payload);
    assert_eq!(field(&mcp_res, "decision").and_then(JsonValue::as_str), Some("deny"));
    let mcp_reason = field(&mcp_res, "reason").and_then(JsonValue::as_str).unwrap_or("");
    assert!(!mcp_reason.contains('\n') && mcp_reason.contains("Use aice_read/aice_splice"), "MCP hint mismatch: {mcp_reason:?}");

    // 5. Strict mode denies shell file-I/O bypasses on workspace files
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    for bypass_cmd in [
        "cat src/app.ts",
        "head -n 5 src/app.ts",
        "tail -n 5 src/app.ts",
        "sed -n '1,5p' src/app.ts",
        "awk '{print $1}' src/app.ts",
        "grep export src/app.ts",
        "rg export",
        "find src -name '*.ts'",
        "cat < src/app.ts",
        "cd src && cat app.ts",
        "/usr/bin/cat src/app.ts",
        "env FOO=1 cat src/app.ts",
    ] {
        let payload = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{}\"}},\"cwd\":\"{}\"}}",
            bypass_cmd.replace('"', "\\\""),
            ws_enabled.display()
        );
        let res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, &payload);
        assert_eq!(
            field(&res, "decision").and_then(JsonValue::as_str),
            Some("deny"),
            "strict mode must deny shell bypass `{bypass_cmd}`: {res:?}"
        );
    }

    // 6. Strict mode MUST allow aice commands, piped non-file commands, exempt files, outside paths, and corrupt stdin
    let outside_cat = format!("cat {}", outside.join("notes.txt").display());
    for ok_cmd in [
        "aice read src/app.ts",
        "aice search export src",
        "aice verify -- cargo test",
        "aice splice --stdin << 'EOF'\n=== src/app.ts ===\ncat not_a_shell_cmd\nEOF",
        "git status",
        "cargo test | grep FAILED",
        "git log | head -n 5",
        "cat aice.config.json",
        outside_cat.as_str(),
    ] {
        let mut cmd_json = String::new();
        aice_governance::escape_json_str(ok_cmd, &mut cmd_json);
        let payload = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":{cmd_json}}},\"cwd\":\"{}\"}}",
            ws_enabled.display()
        );
        let res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, &payload);
        assert_eq!(
            field(&res, "decision").and_then(JsonValue::as_str),
            Some("allow"),
            "strict mode must ALLOW `{ok_cmd}`: {res:?}"
        );
    }

    // Corrupt stdin fails open safely
    let corrupt_res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, "{not valid json");
    assert_eq!(field(&corrupt_res, "decision").and_then(JsonValue::as_str), Some("allow"));

    // 7. REAL agy `toolCall` stdin/stdout protocol + search/find/list tools + Claude Grep/Glob
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    for (tool, args_json) in [
        ("view_file", format!("{{\"AbsolutePath\":\"{}\"}}", app_ts.display())),
        ("read_file", format!("{{\"Path\":\"{}\"}}", app_ts.display())),
        ("edit_file", format!("{{\"Path\":\"{}\"}}", app_ts.display())),
        ("grep_search", format!("{{\"SearchPath\":\"{}\",\"Query\":\"export\"}}", ws_enabled.display())),
        ("find_by_name", format!("{{\"SearchDirectory\":\"{}\",\"Pattern\":\"*.ts\"}}", ws_enabled.display())),
        ("list_dir", format!("{{\"DirectoryPath\":\"{}\"}}", ws_enabled.display())),
    ] {
        let agy_payload = format!("{{\"toolCall\":{{\"name\":\"{tool}\",\"args\":{args_json}}}}}");
        let res = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, &agy_payload);
        assert_eq!(
            field(&res, "decision").and_then(JsonValue::as_str),
            Some("deny"),
            "real agy toolCall `{tool}` MUST deny in nudge mode: {res:?}"
        );
        assert!(
            field(&res, "hookSpecificOutput").is_none(),
            "agy toolCall response must stay clean agy JSON without Claude hookSpecificOutput: {res:?}"
        );
    }
    // agy call_mcp_tool for ServerName=aice MUST always allow
    let agy_mcp = "{\"toolCall\":{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":{\"paths\":[\"src/app.ts\"]}}}}";
    let agy_mcp_res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, agy_mcp);
    assert_eq!(field(&agy_mcp_res, "decision").and_then(JsonValue::as_str), Some("allow"), "agy aice MCP must allow: {agy_mcp_res:?}");

    // agy strict mode denies `run_command` `cat src/app.ts` (no `cwd` key in payload -> uses process cwd!)
    let agy_shell = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"cat src/app.ts\"}}}";
    let agy_sh_res = run_py_hook(&script, &["--hook=strict"], &ws_enabled, agy_shell);
    assert_eq!(field(&agy_sh_res, "decision").and_then(JsonValue::as_str), Some("deny"), "agy strict run_command cat must deny: {agy_sh_res:?}");
    let agy_sh_nudge = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, agy_shell);
    assert_eq!(field(&agy_sh_nudge, "decision").and_then(JsonValue::as_str), Some("allow"), "agy nudge run_command must allow: {agy_sh_nudge:?}");

    // Claude Grep & Glob (even with omitted path defaulting to cwd!) MUST deny in enabled workspace, allow in disabled!
    for (tool, inp) in [
        ("Grep", "{\"pattern\":\"export\"}"),
        ("Glob", "{\"pattern\":\"**/*.ts\"}"),
    ] {
        let p_en = format!("{{\"tool_name\":\"{tool}\",\"tool_input\":{inp},\"cwd\":\"{}\"}}", ws_enabled.display());
        let r_en = run_py_hook(&script, &["--hook=nudge"], &ws_enabled, &p_en);
        assert_eq!(field(&r_en, "decision").and_then(JsonValue::as_str), Some("deny"), "Claude {tool} in enabled ws must deny: {r_en:?}");
        let p_dis = format!("{{\"tool_name\":\"{tool}\",\"tool_input\":{inp},\"cwd\":\"{}\"}}", ws_disabled.display());
        let r_dis = run_py_hook(&script, &["--hook=strict"], &ws_disabled, &p_dis);
        assert_eq!(field(&r_dis, "decision").and_then(JsonValue::as_str), Some("allow"), "Claude {tool} in disabled ws must allow: {r_dis:?}");
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn install_sh_final_tips_mention_single_surface_hook_and_doctor() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let script = fs::read_to_string(repo_root.join("install.sh")).expect("read install.sh");
    assert!(script.contains("aice enable --mode=cli"), "install.sh must mention aice enable --mode=cli");
    assert!(script.contains("aice agents setup --hook=nudge"), "install.sh must mention aice agents setup --hook=nudge");
    assert!(script.contains("aice doctor"), "install.sh must mention aice doctor");
}
