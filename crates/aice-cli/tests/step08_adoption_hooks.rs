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

fn run_native_hook(args: &[&str], cwd: &Path, home: &Path, stdin_json: &str) -> JsonValue {
    let mut cmd = Command::new(aice_bin());
    cmd.args(["agents", "hook"])
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("AICE_AGENT_HOME", home)
        .env("AICE_HOME", home.join(".aice"))
        .env("PATH", "");
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pure-Rust aice agents hook");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin_json.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait aice agents hook");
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

fn assert_claude_allow(res: &JsonValue, ctx: &str) {
    let obj = res
        .as_object()
        .unwrap_or_else(|| panic!("{ctx}: expected JSON object, got {res:?}"));
    assert!(
        field(res, "decision").is_none(),
        "{ctx}: Claude allow MUST NOT emit top-level decision: {res:?}"
    );
    assert!(
        obj.is_empty(),
        "{ctx}: Claude allow MUST be exact empty object {{}}: {res:?}"
    );
}

fn assert_claude_deny(res: &JsonValue, expected_substr: &str, ctx: &str) {
    let obj = res
        .as_object()
        .unwrap_or_else(|| panic!("{ctx}: expected JSON object, got {res:?}"));
    assert!(
        field(res, "decision").is_none(),
        "{ctx}: Claude deny MUST NOT emit top-level decision: {res:?}"
    );
    assert!(
        field(res, "reason").is_none(),
        "{ctx}: Claude deny MUST NOT emit top-level reason: {res:?}"
    );
    assert_eq!(
        obj.len(),
        1,
        "{ctx}: Claude deny MUST contain ONLY hookSpecificOutput at top level: {res:?}"
    );
    let hso = field(res, "hookSpecificOutput")
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("{ctx}: Claude deny missing hookSpecificOutput object: {res:?}"));
    assert_eq!(
        hso.get("hookEventName").and_then(JsonValue::as_str),
        Some("PreToolUse"),
        "{ctx}: hookEventName mismatch: {res:?}"
    );
    assert_eq!(
        hso.get("permissionDecision").and_then(JsonValue::as_str),
        Some("deny"),
        "{ctx}: permissionDecision mismatch: {res:?}"
    );
    let reason = hso
        .get("permissionDecisionReason")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(!reason.contains('\n'), "{ctx}: hint must be 1 line: {reason:?}");
    assert!(
        reason.contains(expected_substr),
        "{ctx}: expected hint containing `{expected_substr}`, got {reason:?}"
    );
}

fn assert_agy_allow(res: &JsonValue, ctx: &str) {
    let obj = res
        .as_object()
        .unwrap_or_else(|| panic!("{ctx}: expected JSON object, got {res:?}"));
    assert_eq!(
        field(res, "decision").and_then(JsonValue::as_str),
        Some("allow"),
        "{ctx}: agy allow MUST emit decision=allow: {res:?}"
    );
    assert!(
        field(res, "hookSpecificOutput").is_none(),
        "{ctx}: agy allow MUST NOT emit hookSpecificOutput: {res:?}"
    );
    assert_eq!(obj.len(), 1, "{ctx}: agy allow MUST emit only decision key: {res:?}");
}

fn assert_agy_deny(res: &JsonValue, expected_substr: &str, ctx: &str) {
    let obj = res
        .as_object()
        .unwrap_or_else(|| panic!("{ctx}: expected JSON object, got {res:?}"));
    assert_eq!(
        field(res, "decision").and_then(JsonValue::as_str),
        Some("deny"),
        "{ctx}: agy deny MUST emit decision=deny: {res:?}"
    );
    assert!(
        field(res, "hookSpecificOutput").is_none(),
        "{ctx}: agy deny MUST NOT emit hookSpecificOutput: {res:?}"
    );
    assert_eq!(
        obj.len(),
        2,
        "{ctx}: agy deny MUST emit only decision and reason keys: {res:?}"
    );
    let reason = field(res, "reason").and_then(JsonValue::as_str).unwrap_or("");
    assert!(!reason.contains('\n'), "{ctx}: hint must be 1 line: {reason:?}");
    assert!(
        reason.contains(expected_substr),
        "{ctx}: expected hint containing `{expected_substr}`, got {reason:?}"
    );
}

fn assert_claude_routed(res: &JsonValue, expected_cmd_substr: &str, ctx: &str) {
    let hso = field(res, "hookSpecificOutput")
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("{ctx}: Claude routed missing hookSpecificOutput: {res:?}"));
    assert_eq!(hso.get("hookEventName").and_then(JsonValue::as_str), Some("PreToolUse"), "{ctx}: {res:?}");
    assert_eq!(hso.get("permissionDecision").and_then(JsonValue::as_str), Some("allow"), "{ctx}: {res:?}");
    let updated = hso
        .get("updatedInput")
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("{ctx}: missing updatedInput: {res:?}"));
    let cmd = updated
        .get("CommandLine")
        .or_else(|| updated.get("command"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(
        cmd.contains("AICE_HOOK_ROUTED=1") && cmd.contains(expected_cmd_substr),
        "{ctx}: expected routed command containing `{expected_cmd_substr}`, got {cmd:?}"
    );
}

fn assert_agy_routed(res: &JsonValue, expected_cmd_substr: &str, ctx: &str) {
    assert_eq!(field(res, "decision").and_then(JsonValue::as_str), Some("allow"), "{ctx}: {res:?}");
    let over = field(res, "overwrite")
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("{ctx}: agy routed missing overwrite: {res:?}"));
    let cmd = over
        .get("CommandLine")
        .or_else(|| over.get("command"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(
        cmd.contains("AICE_HOOK_ROUTED=1") && cmd.contains(expected_cmd_substr),
        "{ctx}: expected routed command containing `{expected_cmd_substr}`, got {cmd:?}"
    );
}

fn assert_claude_routed_or_denied(res: &JsonValue, ctx: &str) {
    let hso = field(res, "hookSpecificOutput")
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("{ctx}: expected Claude routed/deny hookSpecificOutput, got {res:?}"));
    match hso.get("permissionDecision").and_then(JsonValue::as_str) {
        Some("allow") => assert_claude_routed(res, "aice ", ctx),
        Some("deny") => assert_claude_deny(res, "Use aice read/splice", ctx),
        other => panic!("{ctx}: unexpected permissionDecision {other:?} in {res:?}"),
    }
}

fn assert_agy_routed_or_denied(res: &JsonValue, ctx: &str) {
    match field(res, "decision").and_then(JsonValue::as_str) {
        Some("allow") if field(res, "overwrite").is_some() => assert_agy_routed(res, "aice ", ctx),
        Some("deny") => assert_agy_deny(res, "Use aice read/splice", ctx),
        other => panic!("{ctx}: expected agy routed or deny, got {other:?} in {res:?}"),
    }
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
    assert!(!script_path.exists(), "default setup without --hook must not create legacy hook script");
    assert!(!fs::read_to_string(home.join(".gemini/settings.json")).unwrap().contains("agents hook"));
    assert!(!fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap().contains("agents hook"));
    assert!(!fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("agents hook"));

    // 2. Opt-in `--hook=active` wires native pure-Rust `aice agents hook --hook=active` for both claude & agy
    //    without writing legacy pre_tool_use.py or touching claude mcpServers; legacy `--hook=nudge|strict` are rejected
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=nudge", "--json"]).status.code(), Some(1));
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=strict", "--json"]).status.code(), Some(1));
    let s1 = run_aice(&ws, &home, &["agents", "setup", "--hook=active", "--json"]);
    assert_eq!(s1.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&s1.stderr));
    assert!(!script_path.exists(), "pure-Rust hook setup must NOT create legacy pre_tool_use.py");

    // Re-run idempotently: must NOT duplicate AICE entry
    let s1_again = run_aice(&ws, &home, &["agents", "setup", "--hook=active", "--json"]);
    assert_eq!(s1_again.status.code(), Some(0));

    let gem_raw = fs::read_to_string(home.join(".gemini/settings.json")).unwrap();
    let agy_hooks_raw = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    let claude_set_raw = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let claude_json_raw = fs::read_to_string(home.join(".claude.json")).unwrap();

    assert!(gem_raw.contains("echo user-gemini") && gem_raw.contains("\"theme\": \"dark\""));
    assert!(!gem_raw.contains("agents hook"), "agy hook must live in ~/.gemini/config/hooks.json, not settings.json: {gem_raw}");
    assert!(agy_hooks_raw.contains("rtk-token-optimizer") && agy_hooks_raw.contains("\"aice-guard\""));
    assert_eq!(agy_hooks_raw.matches("agents hook --hook=active").count(), 1, "agy hooks.json must be idempotent: {agy_hooks_raw}");
    assert!(agy_hooks_raw.contains("\"timeout\": 5") && !agy_hooks_raw.contains("pre_tool_use.py"));

    assert!(claude_set_raw.contains("echo user-claude") && claude_set_raw.contains("permissions"));
    assert!(!claude_set_raw.contains("mcpServers"), "CRITICAL: ~/.claude/settings.json must NEVER have mcpServers!");
    assert_eq!(claude_set_raw.matches("agents hook --hook=active").count(), 1, "claude hook must be idempotent: {claude_set_raw}");
    assert!(!claude_set_raw.contains("pre_tool_use.py"));
    assert!(claude_json_raw.contains("mcpServers") && claude_json_raw.contains("\"aice\""));

    // 2b. Legacy `pre_tool_use.py` detection & auto-migration to pure-Rust native hook
    fs::create_dir_all(script_path.parent().unwrap()).unwrap();
    fs::write(&script_path, "#!/usr/bin/env python3\n").unwrap();
    let legacy_agy = format!(
        "{{\n  \"rtk-token-optimizer\": {{\n    \"PreToolUse\": [\n      {{\"matcher\": \"run_command\", \"hooks\": [{{\"type\": \"command\", \"command\": \"rtk-agy-hook\", \"timeout\": 5}}]}}\n    ]\n  }},\n  \"aice-guard\": {{\n    \"PreToolUse\": [\n      {{\"matcher\": \"run_command\", \"hooks\": [{{\"type\": \"command\", \"command\": \"python3 {} --hook=active\", \"timeout\": 5}}]}}\n    ]\n  }}\n}}\n",
        script_path.display()
    );
    fs::write(home.join(".gemini/config/hooks.json"), legacy_agy).unwrap();
    let leg_status_out = run_aice(&ws, &home, &["agents", "status", "--json"]);
    assert_eq!(leg_status_out.status.code(), Some(0));
    let leg_status = parse_json(&String::from_utf8_lossy(&leg_status_out.stdout)).unwrap();
    let leg_agy = field(&leg_status, "agents")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .find(|a| field(a, "id").and_then(JsonValue::as_str) == Some("agy"))
        .unwrap();
    assert_eq!(field(leg_agy, "hookConfigured").and_then(JsonValue::as_bool), Some(true));
    let mig = run_aice(&ws, &home, &["agents", "setup", "--hook=active", "--json"]);
    assert_eq!(mig.status.code(), Some(0));
    assert!(!script_path.exists(), "auto-migration must delete stale pre_tool_use.py");
    let mig_agy = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(mig_agy.contains("agents hook --hook=active") && !mig_agy.contains("pre_tool_use.py"), "mig_agy={mig_agy}");

    // Status JSON & table expose hookMode="active"
    let st_json_out = run_aice(&ws, &home, &["agents", "status", "--json"]);
    assert_eq!(st_json_out.status.code(), Some(0));
    let st_json = parse_json(&String::from_utf8_lossy(&st_json_out.stdout)).unwrap();
    let agents = field(&st_json, "agents").and_then(JsonValue::as_array).unwrap();
    for id in ["claude", "agy"] {
        let entry = agents.iter().find(|a| field(a, "id").and_then(JsonValue::as_str) == Some(id)).unwrap();
        assert_eq!(field(entry, "hookConfigured").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(field(entry, "hookMode").and_then(JsonValue::as_str), Some("active"));
    }
    let st_tbl = String::from_utf8_lossy(&run_aice(&ws, &home, &["agents", "status"]).stdout).into_owned();
    assert!(st_tbl.contains("Hook") && st_tbl.contains("active"), "status table must show Hook column: {st_tbl}");

    // 3. Re-running `--hook active` keeps `--hook=active` idempotently (legacy `--hook strict` rejected)
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook", "strict", "--json"]).status.code(), Some(1));
    let s2 = run_aice(&ws, &home, &["agents", "setup", "--hook", "active", "--json"]);
    assert_eq!(s2.status.code(), Some(0));
    let claude_active = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    assert_eq!(claude_active.matches("agents hook --hook=active").count(), 1);
    assert!(claude_active.contains("--hook=active") && !claude_active.contains("--hook=strict") && !claude_active.contains("--hook=nudge"));

    // 3b. `--no-global-rules` suppresses installing global rules files
    assert!(!home.join(".claude/CLAUDE.md").exists(), "global CLAUDE.md should not exist yet before explicit check");
    let no_gr = run_aice(&ws, &home, &["agents", "setup", "--hook=active", "--no-global-rules"]);
    assert_eq!(no_gr.status.code(), Some(0));
    assert!(!home.join(".claude/CLAUDE.md").exists(), "--no-global-rules must suppress global CLAUDE.md");
    assert!(!home.join(".gemini/GEMINI.md").exists(), "--no-global-rules must suppress global GEMINI.md");

    // 4. Single-agent `--hook=off` removes ONLY claude's hook and keeps agy's native hook alive
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "-a", "claude", "--hook=off"]).status.code(), Some(0));
    assert!(!fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("agents hook"));
    assert!(fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap().contains("agents hook --hook=active"));

    // 5. Full `--hook=off` removes remaining hook while keeping user hooks + MCP
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=off"]).status.code(), Some(0));
    assert!(!script_path.exists());
    let gem_off = fs::read_to_string(home.join(".gemini/settings.json")).unwrap();
    let agy_off = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(gem_off.contains("echo user-gemini") && gem_off.contains("mcpServers") && !gem_off.contains("agents hook"));
    assert!(agy_off.contains("rtk-token-optimizer") && !agy_off.contains("aice-guard") && !agy_off.contains("agents hook"));

    // 6. Re-install active then `aice agents remove` removes hooks + MCP cleanly
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=active"]).status.code(), Some(0));
    assert!(fs::read_to_string(home.join(".claude/settings.json")).unwrap().contains("agents hook --hook=active"));
    assert_eq!(run_aice(&ws, &home, &["agents", "remove"]).status.code(), Some(0));
    assert!(!script_path.exists());
    let claude_removed = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    assert!(claude_removed.contains("echo user-claude") && !claude_removed.contains("agents hook"));
    assert!(!claude_removed.contains("mcpServers"));

    // 7. Hostile falsification: bad --hook values exit 1; corrupt settings.json fails closed without wiping
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook=invalid"]).status.code(), Some(1));
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "--hook"]).status.code(), Some(1));
    let corrupt_bytes = "{ broken json";
    fs::write(home.join(".claude/settings.json"), corrupt_bytes).unwrap();
    assert_eq!(run_aice(&ws, &home, &["agents", "setup", "-a", "claude", "--hook=active"]).status.code(), Some(1));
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

    // Pure-Rust hook setup wires native `aice agents hook --hook=active` without creating pre_tool_use.py
    assert_eq!(run_aice(&ws_enabled, &home, &["agents", "setup", "--hook=active"]).status.code(), Some(0));
    assert!(!home.join(".aice/hooks/pre_tool_use.py").exists());
    assert_eq!(run_aice(&ws_enabled, &home, &["agents", "hook", "--hook=nudge"]).status.code(), Some(1));
    assert_eq!(run_aice(&ws_enabled, &home, &["agents", "hook", "--hook=strict"]).status.code(), Some(1));

    // 1. Missing config or enabled=false -> IMMEDIATELY allow with exact Claude {} (even in active mode!)
    for (dir, label) in [(&ws_unconfigured, "missing"), (&ws_disabled, "disabled")] {
        let target = dir.join("src/app.ts");
        let payload = format!(
            "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
            target.display(),
            dir.display()
        );
        let res = run_native_hook(&["--hook=active"], dir, &home, &payload);
        assert_claude_allow(&res, &format!("{label} file read"));

        let sh = format!(
            "{{\"tool_name\":\"run_command\",\"tool_input\":{{\"CommandLine\":\"cat src/app.ts\"}},\"cwd\":\"{}\"}}",
            dir.display()
        );
        let sh_res = run_native_hook(&["--hook=active"], dir, &home, &sh);
        assert_claude_allow(&sh_res, &format!("{label} shell"));
    }

    // 2. Exempt paths MUST always be allowed even in enabled workspace + active mode
    for exempt in [
        ws_enabled.join("aice.config.json"),
        ws_enabled.join(".aicerc"),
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
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &payload);
        assert_claude_allow(&res, &format!("exempt path {}", exempt.display()));
    }

    // 3. Active mode (and omitted --hook default) denies native file tools with Claude hookSpecificOutput-only deny, NEVER denies AICE tools
    let app_ts = ws_enabled.join("src/app.ts");
    for tool in [
        "read_file",
        "view_file",
        "view_file_outline",
        "view_code_item",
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
        // No --hook arg tests baked-in default (active)
        let res = run_native_hook(&[], &ws_enabled, &home, &payload);
        assert_claude_deny(&res, "Use aice read/splice", &format!("active {tool}"));
    }
    for aice_tool in ["aice_read", "aice_splice", "mcp__aice__aice_read"] {
        let payload = format!(
            "{{\"tool_name\":\"{aice_tool}\",\"tool_input\":{{\"paths\":[\"src/app.ts\"]}},\"cwd\":\"{}\"}}",
            ws_enabled.display()
        );
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &payload);
        assert_claude_allow(&res, &format!("aice tool {aice_tool}"));
    }
    // Legacy omitted `mode` in aice.config.json defaults to CLI hint
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    let leg_payload = format!(
        "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"Path\":\"{}\"}},\"cwd\":\"{}\"}}",
        app_ts.display(),
        ws_enabled.display()
    );
    let leg_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &leg_payload);
    assert_claude_deny(&leg_res, "Use aice read/splice", "legacy omitted mode");
    let active_shell = format!(
        "{{\"tool_name\":\"run_command\",\"tool_input\":{{\"CommandLine\":\"cat src/app.ts && grep a src/app.ts\"}},\"cwd\":\"{}\"}}",
        ws_enabled.display()
    );
    let active_shell_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &active_shell);
    assert_claude_routed(&active_shell_res, "aice read --full src/app.ts && AICE_HOOK_ROUTED=1 aice search a src/app.ts", "active shell must auto-route");

    // 4. MCP & both mode workspaces emit exact mode-specific hints (and MCP mode denies shell bypasses)
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"mcp\"}\n").unwrap();
    let mcp_payload = format!(
        "{{\"tool_name\":\"read_file\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        app_ts.display(),
        ws_enabled.display()
    );
    let mcp_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &mcp_payload);
    assert_claude_deny(&mcp_res, "Use aice_read/aice_splice", "mcp mode hint");
    let mcp_shell_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &active_shell);
    assert_claude_deny(&mcp_shell_res, "Use aice_read/aice_splice", "mcp shell deny");
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"both\"}\n").unwrap();
    let both_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &mcp_payload);
    assert_claude_deny(&both_res, "Use aice read/splice or aice_read/aice_splice", "both mode hint");

    // 5. Active mode either auto-routes or denies shell file-I/O bypasses on workspace files (never naked allows)
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    for bypass_cmd in [
        "cat src/app.ts",
        "head -n 5 src/app.ts",
        "tail -n 5 src/app.ts",
        "sed -n '1,5p' src/app.ts",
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
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &payload);
        assert_claude_routed_or_denied(&res, &format!("active shell bypass `{bypass_cmd}`"));
    }
    // Shell writes MUST always be denied (never auto-routed)
    for write_cmd in ["echo x > src/app.ts", "tee src/app.ts"] {
        let payload = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{write_cmd}\"}},\"cwd\":\"{}\"}}",
            ws_enabled.display()
        );
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &payload);
        assert_claude_deny(&res, "Use aice read/splice", &format!("active shell write `{write_cmd}`"));
    }

    // 6. Active mode MUST allow aice commands, piped non-file commands, exempt files, outside paths, --hook=off, and corrupt stdin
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
        "cat .aicerc",
        "awk '{print $1}' src/app.ts",
        outside_cat.as_str(),
    ] {
        let mut cmd_json = String::new();
        aice_governance::escape_json_str(ok_cmd, &mut cmd_json);
        let payload = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":{cmd_json}}},\"cwd\":\"{}\"}}",
            ws_enabled.display()
        );
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &payload);
        assert_claude_allow(&res, &format!("active allowed shell `{ok_cmd}`"));
    }

    // Corrupt / non-dict / empty stdin fails open safely with clean {}
    for bad_stdin in ["{not valid json", "[1, 2, 3]", ""] {
        let corrupt_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, bad_stdin);
        assert_claude_allow(&corrupt_res, &format!("corrupt/empty stdin `{bad_stdin}`"));
    }

    // --hook=off MUST still detect protocol before allow()!
    let off_claude_payload = format!(
        "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        app_ts.display(),
        ws_enabled.display()
    );
    let off_claude_res = run_native_hook(&["--hook=off"], &ws_enabled, &home, &off_claude_payload);
    assert_claude_allow(&off_claude_res, "hook=off Claude payload");
    let off_agy_payload = format!(
        "{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        app_ts.display()
    );
    let off_agy_res = run_native_hook(&["--hook=off"], &ws_enabled, &home, &off_agy_payload);
    assert_agy_allow(&off_agy_res, "hook=off agy toolCall payload");

    // 7. REAL agy `toolCall` stdin/stdout protocol + view_file_outline / view_code_item + Claude Grep/Glob/LS
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    for (tool, args_json) in [
        ("view_file", format!("{{\"AbsolutePath\":\"{}\"}}", app_ts.display())),
        ("view_file_outline", format!("{{\"AbsolutePath\":\"{}\"}}", app_ts.display())),
        ("view_code_item", format!("{{\"File\":\"{}\",\"NodePaths\":[\"a\"]}}", app_ts.display())),
        ("read_file", format!("{{\"Path\":\"{}\"}}", app_ts.display())),
        ("edit_file", format!("{{\"Path\":\"{}\"}}", app_ts.display())),
        ("grep_search", format!("{{\"SearchPath\":\"{}\",\"Query\":\"export\"}}", ws_enabled.display())),
        ("find_by_name", format!("{{\"SearchDirectory\":\"{}\",\"Pattern\":\"*.ts\"}}", ws_enabled.display())),
        ("list_dir", format!("{{\"DirectoryPath\":\"{}\"}}", ws_enabled.display())),
    ] {
        let agy_payload = format!("{{\"toolCall\":{{\"name\":\"{tool}\",\"args\":{args_json}}}}}");
        let res = run_native_hook(&["--hook=active"], &ws_enabled, &home, &agy_payload);
        assert_agy_deny(&res, "Use aice read/splice", &format!("real agy toolCall `{tool}`"));
    }
    // agy view_file_outline & view_code_item in disabled workspace MUST allow cleanly
    let dis_app_ts = ws_disabled.join("src/app.ts");
    for (tool, args_json) in [
        ("view_file_outline", format!("{{\"AbsolutePath\":\"{}\"}}", dis_app_ts.display())),
        ("view_code_item", format!("{{\"File\":\"{}\",\"NodePaths\":[\"b\"]}}", dis_app_ts.display())),
    ] {
        let agy_payload = format!("{{\"toolCall\":{{\"name\":\"{tool}\",\"args\":{args_json}}}}}");
        let res = run_native_hook(&["--hook=active"], &ws_disabled, &home, &agy_payload);
        assert_agy_allow(&res, &format!("disabled ws agy `{tool}`"));
    }
    // agy call_mcp_tool for ServerName=aice MUST always allow
    let agy_mcp = "{\"toolCall\":{\"name\":\"call_mcp_tool\",\"args\":{\"ServerName\":\"aice\",\"ToolName\":\"aice_read\",\"Arguments\":{\"paths\":[\"src/app.ts\"]}}}}";
    let agy_mcp_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, agy_mcp);
    assert_agy_allow(&agy_mcp_res, "agy aice MCP call_mcp_tool");

    // agy active mode auto-routes `run_command` `cat src/app.ts` (no `cwd` key in payload -> uses process cwd!), while `--hook=off` allows
    let agy_shell = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"cat src/app.ts\"}}}";
    let agy_sh_res = run_native_hook(&["--hook=active"], &ws_enabled, &home, agy_shell);
    assert_agy_routed(&agy_sh_res, "aice read --full src/app.ts", "agy active run_command cat");
    let agy_sh_off = run_native_hook(&["--hook=off"], &ws_enabled, &home, agy_shell);
    assert_agy_allow(&agy_sh_off, "agy off run_command");

    // Claude Grep, Glob & LS (omitted path defaulting to cwd AND explicit path!) MUST deny in enabled, allow in disabled/outside!
    for (tool, inp) in [
        ("Grep", "{\"pattern\":\"export\"}"),
        ("Glob", "{\"pattern\":\"**/*.ts\"}"),
        ("LS", "{}"),
    ] {
        let p_en = format!("{{\"tool_name\":\"{tool}\",\"tool_input\":{inp},\"cwd\":\"{}\"}}", ws_enabled.display());
        let r_en = run_native_hook(&["--hook=active"], &ws_enabled, &home, &p_en);
        assert_claude_deny(&r_en, "Use aice read/splice", &format!("Claude {tool} enabled ws"));
        let p_dis = format!("{{\"tool_name\":\"{tool}\",\"tool_input\":{inp},\"cwd\":\"{}\"}}", ws_disabled.display());
        let r_dis = run_native_hook(&["--hook=active"], &ws_disabled, &home, &p_dis);
        assert_claude_allow(&r_dis, &format!("Claude {tool} disabled ws"));
    }
    let ls_explicit_en_from_neutral = format!(
        "{{\"tool_name\":\"LS\",\"tool_input\":{{\"path\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_enabled.join("src").display(),
        outside.display()
    );
    assert_claude_deny(
        &run_native_hook(&["--hook=active"], &outside, &home, &ls_explicit_en_from_neutral),
        "Use aice read/splice",
        "Claude LS explicit enabled path from neutral cwd",
    );
    let ls_explicit_en_from_dis = format!(
        "{{\"tool_name\":\"LS\",\"tool_input\":{{\"path\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_enabled.join("src").display(),
        ws_disabled.display()
    );
    assert_claude_allow(
        &run_native_hook(&["--hook=active"], &ws_disabled, &home, &ls_explicit_en_from_dis),
        "Claude LS from explicitly disabled cwd falls back to allow",
    );
    let ls_explicit_out = format!(
        "{{\"tool_name\":\"LS\",\"tool_input\":{{\"path\":\"{}\"}},\"cwd\":\"{}\"}}",
        outside.display(),
        ws_enabled.display()
    );
    assert_claude_allow(
        &run_native_hook(&["--hook=active"], &ws_enabled, &home, &ls_explicit_out),
        "Claude LS explicit outside path",
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pre_tool_use_hook_handles_shell_cwd_and_aicerc_precedence() {
    let root = fresh_dir("hook_cwd_aicerc");
    let home = root.join("home");
    let ws_enabled = root.join("ws_enabled");
    let ws_disabled = root.join("ws_disabled");
    let ws_aicerc_cli = root.join("ws_aicerc_cli");
    let ws_aicerc_mcp = root.join("ws_aicerc_mcp");
    let ws_aicerc_disabled = root.join("ws_aicerc_disabled");
    let ws_precedence = root.join("ws_precedence");
    let ws_nested_off = ws_enabled.join("nested_off");
    let ws_corrupt_rc = ws_enabled.join("corrupt_rc");
    for d in [
        home.clone(),
        ws_enabled.join("src"),
        ws_disabled.join("src"),
        ws_aicerc_cli.join("src"),
        ws_aicerc_mcp.join("src"),
        ws_aicerc_disabled.join("src"),
        ws_precedence.join("src"),
        ws_nested_off.clone(),
        ws_corrupt_rc.clone(),
    ] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(ws_enabled.join("aice.config.json"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    fs::write(ws_enabled.join("src/app.ts"), "export const a = 1;\n").unwrap();
    fs::write(ws_disabled.join("aice.config.json"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_disabled.join("src/app.ts"), "export const b = 2;\n").unwrap();
    fs::write(ws_aicerc_cli.join(".aicerc"), "// jsonc rc\n{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    fs::write(ws_aicerc_cli.join("src/app.ts"), "export const rc = 1;\n").unwrap();
    fs::write(ws_aicerc_mcp.join(".aicerc"), "{\"enabled\": true, \"mode\": \"mcp\"}\n").unwrap();
    fs::write(ws_aicerc_mcp.join("src/app.ts"), "export const rc2 = 2;\n").unwrap();
    fs::write(ws_aicerc_disabled.join(".aicerc"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_aicerc_disabled.join("src/app.ts"), "export const rc3 = 3;\n").unwrap();
    fs::write(ws_precedence.join("aice.config.json"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_precedence.join(".aicerc"), "{\"enabled\": true, \"mode\": \"cli\"}\n").unwrap();
    fs::write(ws_precedence.join("src/app.ts"), "export const p = 1;\n").unwrap();
    fs::write(ws_nested_off.join(".aicerc"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_nested_off.join("inner.ts"), "export const n = 1;\n").unwrap();
    fs::write(ws_corrupt_rc.join(".aicerc"), "{ broken json").unwrap();
    fs::write(ws_corrupt_rc.join("inner.ts"), "export const c = 1;\n").unwrap();

    assert_eq!(run_aice(&ws_enabled, &home, &["agents", "setup", "--hook=active"]).status.code(), Some(0));
    assert!(!home.join(".aice/hooks/pre_tool_use.py").exists());

    // 1. Explicit Cwd / cwd / workdir / working_directory on SHELL_TOOLS (absolute + relative)
    let agy_cwd_en = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        ws_enabled.display()
    );
    assert_agy_routed(
        &run_native_hook(&["--hook=active"], &ws_disabled, &home, &agy_cwd_en),
        "aice read --full src/app.ts",
        "agy run_command explicit Cwd=enabled from disabled process cwd",
    );
    assert_agy_allow(
        &run_native_hook(&["--hook=off"], &ws_disabled, &home, &agy_cwd_en),
        "agy run_command hook=off ignores shell even with Cwd=enabled",
    );
    let agy_cwd_dis = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        ws_disabled.display()
    );
    assert_agy_allow(
        &run_native_hook(&["--hook=active"], &ws_enabled, &home, &agy_cwd_dis),
        "agy run_command explicit Cwd=disabled from enabled process cwd",
    );
    let agy_rel_en = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"rg export\",\"Cwd\":\"ws_enabled\"}}}";
    assert_agy_routed(
        &run_native_hook(&["--hook=active"], &root, &home, agy_rel_en),
        "aice search export",
        "agy run_command relative Cwd=ws_enabled",
    );
    let agy_rel_dis = "{\"toolCall\":{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"rg export\",\"Cwd\":\"ws_disabled\"}}}";
    assert_agy_allow(
        &run_native_hook(&["--hook=active"], &root, &home, agy_rel_dis),
        "agy run_command relative Cwd=ws_disabled",
    );

    // Claude Bash with cwd / workdir / working_directory
    let claude_bash_en = format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"cat src/app.ts\",\"cwd\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_enabled.display(),
        ws_disabled.display()
    );
    assert_claude_routed(
        &run_native_hook(&["--hook=active"], &ws_disabled, &home, &claude_bash_en),
        "aice read --full src/app.ts",
        "Claude Bash explicit cwd=enabled",
    );
    let claude_bash_dis = format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"cat src/app.ts\",\"cwd\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_disabled.display(),
        ws_enabled.display()
    );
    assert_claude_allow(
        &run_native_hook(&["--hook=active"], &ws_enabled, &home, &claude_bash_dis),
        "Claude Bash explicit cwd=disabled",
    );
    for key in ["workdir", "working_directory"] {
        let p_rel_en = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"cat src/app.ts\",\"{key}\":\"ws_enabled\"}},\"cwd\":\"{}\"}}",
            root.display()
        );
        assert_claude_routed(
            &run_native_hook(&["--hook=active"], &root, &home, &p_rel_en),
            "aice read --full src/app.ts",
            &format!("Claude Bash relative {key}=ws_enabled"),
        );
        let p_rel_dis = format!(
            "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"cat src/app.ts\",\"{key}\":\"ws_disabled\"}},\"cwd\":\"{}\"}}",
            root.display()
        );
        assert_claude_allow(
            &run_native_hook(&["--hook=active"], &root, &home, &p_rel_dis),
            &format!("Claude Bash relative {key}=ws_disabled"),
        );
    }

    // 2. `.aicerc`-only enabled repos (CLI & MCP modes), disabled `.aicerc`, precedence, nested disable, corrupt `.aicerc`
    let rc_cli_file = ws_aicerc_cli.join("src/app.ts");
    let rc_claude_read = format!(
        "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        rc_cli_file.display(),
        ws_aicerc_cli.display()
    );
    assert_claude_deny(
        &run_native_hook(&["--hook=active"], &ws_aicerc_cli, &home, &rc_claude_read),
        "Use aice read/splice",
        ".aicerc-only CLI Claude Read",
    );
    let rc_agy_outline = format!(
        "{{\"toolCall\":{{\"name\":\"view_file_outline\",\"args\":{{\"AbsolutePath\":\"{}\"}}}}}}",
        rc_cli_file.display()
    );
    assert_agy_deny(
        &run_native_hook(&["--hook=active"], &ws_aicerc_cli, &home, &rc_agy_outline),
        "Use aice read/splice",
        ".aicerc-only CLI agy view_file_outline",
    );
    let rc_agy_shell = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        ws_aicerc_cli.display()
    );
    assert_agy_routed(
        &run_native_hook(&["--hook=active"], &ws_disabled, &home, &rc_agy_shell),
        "aice read --full src/app.ts",
        ".aicerc-only CLI active run_command with Cwd",
    );
    let rc_self_read = format!(
        "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_aicerc_cli.join(".aicerc").display(),
        ws_aicerc_cli.display()
    );
    assert_claude_allow(
        &run_native_hook(&["--hook=active"], &ws_aicerc_cli, &home, &rc_self_read),
        ".aicerc itself is exempt",
    );

    // .aicerc MCP mode & omitted-enabled both mode
    let rc_mcp_read = format!(
        "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
        ws_aicerc_mcp.join("src/app.ts").display(),
        ws_aicerc_mcp.display()
    );
    assert_claude_deny(
        &run_native_hook(&["--hook=active"], &ws_aicerc_mcp, &home, &rc_mcp_read),
        "Use aice_read/aice_splice",
        ".aicerc-only MCP hint",
    );
    fs::write(ws_aicerc_mcp.join(".aicerc"), "{\"mode\": \"both\"}\n").unwrap();
    assert_claude_deny(
        &run_native_hook(&["--hook=active"], &ws_aicerc_mcp, &home, &rc_mcp_read),
        "Use aice read/splice or aice_read/aice_splice",
        ".aicerc omitted enabled defaults true with both hint",
    );

    // Hostile Cwd + cd transitions & agy view_file_outline/view_code_item on exempt .aicerc
    let agy_neutral_cd_en = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cd ws_enabled && cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        root.display()
    );
    assert_agy_routed_or_denied(
        &run_native_hook(&["--hook=active"], &root, &home, &agy_neutral_cd_en),
        "agy run_command neutral Cwd then cd ws_enabled",
    );
    let agy_cwd_cd_en = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cd ../ws_enabled && cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        ws_disabled.display()
    );
    assert_agy_allow(
        &run_native_hook(&["--hook=active"], &root, &home, &agy_cwd_cd_en),
        "agy run_command Cwd=disabled allows via disabled_project fallback",
    );
    let agy_cwd_cd_dis = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cd ../ws_disabled && cat src/app.ts\",\"Cwd\":\"{}\"}}}}}}",
        ws_enabled.display()
    );
    assert_agy_allow(
        &run_native_hook(&["--hook=active"], &root, &home, &agy_cwd_cd_dis),
        "agy run_command Cwd=enabled then cd ../ws_disabled",
    );
    let agy_exempt_outline = format!(
        "{{\"toolCall\":{{\"name\":\"view_file_outline\",\"args\":{{\"AbsolutePath\":\"{}\"}}}}}}",
        ws_aicerc_cli.join(".aicerc").display()
    );
    assert_agy_allow(
        &run_native_hook(&["--hook=active"], &ws_aicerc_cli, &home, &agy_exempt_outline),
        "agy view_file_outline on exempt .aicerc",
    );

    // .aicerc disabled, aice.config.json(false) > .aicerc(true) precedence, nested .aicerc(false), corrupt .aicerc
    for (label, dir, file) in [
        ("aicerc disabled", &ws_aicerc_disabled, ws_aicerc_disabled.join("src/app.ts")),
        ("aice.config.json(false) overrides .aicerc(true)", &ws_precedence, ws_precedence.join("src/app.ts")),
        ("nested .aicerc(false) overrides enabled parent", &ws_nested_off, ws_nested_off.join("inner.ts")),
        ("corrupt .aicerc fails open safely", &ws_corrupt_rc, ws_corrupt_rc.join("inner.ts")),
    ] {
        let p_claude = format!(
            "{{\"tool_name\":\"Read\",\"tool_input\":{{\"file_path\":\"{}\"}},\"cwd\":\"{}\"}}",
            file.display(),
            dir.display()
        );
        assert_claude_allow(&run_native_hook(&["--hook=active"], dir, &home, &p_claude), label);
        let p_agy = format!(
            "{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            file.display()
        );
        assert_agy_allow(&run_native_hook(&["--hook=active"], dir, &home, &p_agy), label);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn install_sh_final_tips_mention_single_surface_hook_and_doctor() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let script = fs::read_to_string(repo_root.join("install.sh")).expect("read install.sh");
    assert!(script.contains("aice enable --mode=cli"), "install.sh must mention aice enable --mode=cli");
    assert!(script.contains("aice agents setup --hook=active"), "install.sh must mention aice agents setup --hook=active");
    assert!(script.contains("aice doctor"), "install.sh must mention aice doctor");
}

#[test]
fn step12_enable_claude_md_policy_and_large_agents_md_cap() {
    let root = fresh_dir("step12_rollout");
    let home = root.join("home");
    let ws = root.join("repo");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(ws.join("src/lib.rs"), "pub fn ok() -> i32 { 1 }\n").unwrap();

    // 1. Default `aice enable` does NOT create untracked CLAUDE.md
    let en = run_aice(&ws, &home, &["enable", "--json"]);
    assert_eq!(en.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&en.stderr));
    assert!(ws.join("AGENTS.md").is_file());
    assert!(!ws.join("CLAUDE.md").exists(), "default enable must not create CLAUDE.md");
    let en_j = parse_json(&String::from_utf8_lossy(&en.stdout)).expect("enable json");
    assert_eq!(field(&en_j, "rulesSynced").and_then(JsonValue::as_bool), Some(true));

    // 2. Explicit `--claude-md` creates CLAUDE.md; `aice disable` cleans empty CLAUDE.md
    let en_c = run_aice(&ws, &home, &["enable", "--claude-md"]);
    assert_eq!(en_c.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&en_c.stderr));
    assert!(ws.join("CLAUDE.md").is_file(), "--claude-md must create CLAUDE.md");
    assert!(fs::read_to_string(ws.join("CLAUDE.md")).unwrap().contains("<!-- AICE:START"));
    assert_eq!(run_aice(&ws, &home, &["disable"]).status.code(), Some(0));
    assert!(!ws.join("CLAUDE.md").exists(), "disable must delete empty CLAUDE.md");

    // 3. Large AGENTS.md (>22KB) without existing directive skips with warning & JSON metadata until --force
    let big_payload = format!("# Big Protocol\n\n{}\n", "line of protocol text\n".repeat(1200));
    assert!(big_payload.len() > 22_000);
    fs::write(ws.join("AGENTS.md"), &big_payload).unwrap();
    let en_big = run_aice(&ws, &home, &["enable", "--json"]);
    assert_eq!(en_big.status.code(), Some(0));
    let stderr_big = String::from_utf8_lossy(&en_big.stderr);
    assert!(stderr_big.contains("22000B") && stderr_big.contains("--force"), "expected cap warning: {stderr_big}");
    let big_j = parse_json(&String::from_utf8_lossy(&en_big.stdout)).expect("big json");
    assert_eq!(field(&big_j, "rulesSynced").and_then(JsonValue::as_bool), Some(false));
    assert!(field(&big_j, "rulesSkippedReason").and_then(JsonValue::as_str).is_some_and(|s| s.contains("--force")));
    assert_eq!(fs::read_to_string(ws.join("AGENTS.md")).unwrap(), big_payload, "skipped >22KB file must stay untouched");

    // 4. `aice enable --force --json` injects cleanly preserving 100% of body
    let en_force = run_aice(&ws, &home, &["enable", "--force", "--json"]);
    assert_eq!(en_force.status.code(), Some(0));
    let force_j = parse_json(&String::from_utf8_lossy(&en_force.stdout)).expect("force json");
    assert_eq!(field(&force_j, "rulesSynced").and_then(JsonValue::as_bool), Some(true));
    let forced_text = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(forced_text.contains(&format!("<!-- AICE:START v{}", env!("CARGO_PKG_VERSION"))));
    assert!(forced_text.contains(&"line of protocol text\n".repeat(1200)));

    // 5. Already-directived >22KB AGENTS.md refreshes in-place WITHOUT --force
    let stale = forced_text.replace(env!("CARGO_PKG_VERSION"), "0.9.10");
    fs::write(ws.join("AGENTS.md"), &stale).unwrap();
    let en_refresh = run_aice(&ws, &home, &["enable", "--json"]);
    assert_eq!(en_refresh.status.code(), Some(0));
    let ref_j = parse_json(&String::from_utf8_lossy(&en_refresh.stdout)).expect("refresh json");
    assert_eq!(field(&ref_j, "rulesSynced").and_then(JsonValue::as_bool), Some(true));
    let refreshed_text = fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(refreshed_text.contains(&format!("<!-- AICE:START v{}", env!("CARGO_PKG_VERSION"))));

    let _ = fs::remove_dir_all(&root);
}
