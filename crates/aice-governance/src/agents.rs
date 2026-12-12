use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::agents_formats::{
    remove_aider_yaml_str, remove_codex_toml_str, remove_goose_yaml_str, remove_json_mcp_str,
    remove_json_mcp_str_pruning_empty, upsert_aider_yaml_str, upsert_codex_toml_str_with_cmd,
    upsert_goose_yaml_str_with_cmd, upsert_json_mcp_str_with_cmd,
};
pub use crate::agents_hooks::{HookMode, hook_script_path};
use crate::agents_hooks::{
    detect_agy_hooks_json_mode, detect_json_pre_tool_use_hook_mode, remove_agy_hooks_json_str,
    remove_json_pre_tool_use_hook_str, upsert_agy_hooks_json_str,
    upsert_json_pre_tool_use_hook_str,
};
use crate::agents_hooks_script::render_pre_tool_use_script;
pub use crate::agents_inspect::{
    detect_binary_in_path, detect_binary_in_path_with, get_agents_status,
};
use crate::agents_inspect::{
    read_file_strict, read_if_file, resolve_agent_home, resolve_aice_command, resolve_claude_paths,
};
pub use crate::agents_render::{
    AgentActionResult, AgentSetupOptions, AgentStatusEntry, SupportedAgentId,
    format_agents_status_table,
};
use crate::config::{
    remove_dir_if_empty, remove_file_if_exists, write_file_atomic, write_file_atomic_mode,
};
use crate::rules_sync::{
    remove_always_on_rule_file, remove_markdown_directive, upsert_always_on_rule_file,
    upsert_markdown_directive,
};

pub fn setup_agents(opts: &AgentSetupOptions) -> AgentActionResult {
    setup_agents_with_hook(opts, None)
}

pub fn setup_agents_with_hook(opts: &AgentSetupOptions, hook: Option<HookMode>) -> AgentActionResult {
    let home = resolve_agent_home(opts.home_dir.as_deref());
    let filter = opts.agent.as_deref().and_then(SupportedAgentId::parse);
    let mut errors: BTreeMap<SupportedAgentId, String> = BTreeMap::new();
    let should = |id: SupportedAgentId, checks: &[PathBuf], bins: &[&str]| -> bool {
        if let Some(f) = filter {
            return f == id;
        }
        if opts.all || !matches!(id, SupportedAgentId::Goose | SupportedAgentId::Cursor) {
            return true;
        }
        checks.iter().any(|p| p.exists()) || detect_binary_in_path(bins).is_some()
    };

    let aice_cmd = resolve_aice_command(&home, opts.home_dir.as_deref());
    let (claude_json, claude_settings, claude_md) =
        resolve_claude_paths(&home, opts.home_dir.as_deref());
    let gemini_settings = home.join(".gemini/settings.json");
    let agy_hooks = home.join(".gemini/config/hooks.json");
    let script_path = hook_script_path(&home);
    let do_claude = should(SupportedAgentId::Claude, &[claude_settings.clone(), claude_json.clone()], &["claude"]);
    let do_agy = should(SupportedAgentId::Agy, &[home.join(".gemini")], &["agy", "gemini"]);

    if let Some(mode @ (HookMode::Nudge | HookMode::Strict)) = hook
        && (do_claude || do_agy)
    {
        let script = render_pre_tool_use_script(mode);
        let res = write_file_atomic_mode(&script_path, &script, Some(0o755))
            .map_err(|e| format!("Failed to write {}: {e}", script_path.display()));
        if let Err(msg) = res {
            if do_claude { record_err(&mut errors, SupportedAgentId::Claude, Err(msg.clone())); }
            if do_agy { record_err(&mut errors, SupportedAgentId::Agy, Err(msg)); }
        }
    }

    if do_claude {
        record_err(&mut errors, SupportedAgentId::Claude, write_json_mcp(&claude_json, false, &aice_cmd));
        // Auto-heal any legacy mcpServers.aice written into ~/.claude/settings.json
        // (Claude Code's settings.json schema rejects top-level mcpServers).
        record_err(&mut errors, SupportedAgentId::Claude, strip_json_mcp_pruning_empty(&claude_settings));
        sync_agent_hook(&mut errors, SupportedAgentId::Claude, &claude_settings, &script_path, hook, false);
        sync_prompt(&mut errors, SupportedAgentId::Claude, &claude_md, opts.global_rules);
    }
    if do_agy {
        record_err(&mut errors, SupportedAgentId::Agy, write_json_mcp(&gemini_settings, false, &aice_cmd));
        record_err(&mut errors, SupportedAgentId::Agy, write_json_mcp(&home.join(".gemini/config/mcp_config.json"), false, &aice_cmd));
        if hook.is_some() {
            record_err(&mut errors, SupportedAgentId::Agy, strip_json_hook(&gemini_settings));
            sync_agent_hook(&mut errors, SupportedAgentId::Agy, &agy_hooks, &script_path, hook, true);
        }
        let rule = home.join(".gemini/config/rules/aice.md");
        sync_prompt(&mut errors, SupportedAgentId::Agy, &home.join(".gemini/GEMINI.md"), opts.global_rules);
        if opts.global_rules {
            record_err(&mut errors, SupportedAgentId::Agy, upsert_always_on_rule_file(&rule));
        } else {
            remove_always_on_rule_file(&rule, true);
        }
    }
    if hook == Some(HookMode::Off) {
        cleanup_unused_hook_script(&script_path, &[(&claude_settings, false), (&gemini_settings, false), (&agy_hooks, true)]);
    }
    if should(SupportedAgentId::Codex, &[home.join(".codex")], &["codex"]) {
        let toml_p = home.join(".codex/config.toml");
        let res = read_file_strict(&toml_p)
            .map(|opt| upsert_codex_toml_str_with_cmd(opt.as_deref(), &aice_cmd))
            .and_then(|next| write_atomic_err(&toml_p, &next));
        record_err(&mut errors, SupportedAgentId::Codex, res);
        sync_prompt(&mut errors, SupportedAgentId::Codex, &home.join(".codex/AGENTS.md"), opts.global_rules);
    }
    if should(SupportedAgentId::Opencode, &[home.join(".config/opencode")], &["opencode"]) {
        record_err(&mut errors, SupportedAgentId::Opencode, write_json_mcp(&home.join(".config/opencode/opencode.json"), true, &aice_cmd));
        sync_prompt(&mut errors, SupportedAgentId::Opencode, &home.join(".config/opencode/AGENTS.md"), opts.global_rules);
    }
    if should(SupportedAgentId::Aider, &[home.join(".aider"), home.join(".aider.conf.yml")], &["aider"]) {
        let conv = home.join(".aider/CONVENTIONS.md");
        sync_prompt(&mut errors, SupportedAgentId::Aider, &conv, opts.global_rules);
        let conf = home.join(".aider.conf.yml");
        let res = read_file_strict(&conf)
            .and_then(|opt| upsert_aider_yaml_str(opt.as_deref(), &conv.display().to_string(), &conf.display().to_string()))
            .and_then(|s| write_atomic_err(&conf, &s));
        record_err(&mut errors, SupportedAgentId::Aider, res);
    }
    if should(SupportedAgentId::Goose, &[home.join(".config/goose")], &["goose"]) {
        let conf = home.join(".config/goose/config.yaml");
        let res = read_file_strict(&conf)
            .and_then(|opt| upsert_goose_yaml_str_with_cmd(opt.as_deref(), &conf.display().to_string(), &aice_cmd))
            .and_then(|s| write_atomic_err(&conf, &s));
        record_err(&mut errors, SupportedAgentId::Goose, res);
    }
    if should(SupportedAgentId::Cursor, &[home.join(".cursor")], &["cursor"]) {
        record_err(&mut errors, SupportedAgentId::Cursor, write_json_mcp(&home.join(".cursor/mcp.json"), false, &aice_cmd));
    }

    let mut out = get_agents_status(opts);
    for e in &mut out.agents {
        if let Some(msg) = errors.remove(&e.id) {
            e.error = Some(msg);
        }
    }
    out
}

pub fn remove_agents(opts: &AgentSetupOptions) -> AgentActionResult {
    let home = resolve_agent_home(opts.home_dir.as_deref());
    let filter = opts.agent.as_deref().and_then(SupportedAgentId::parse);
    let matches = |id: SupportedAgentId| filter.is_none_or(|f| f == id);
    let mut errors: BTreeMap<SupportedAgentId, String> = BTreeMap::new();

    let (claude_json, claude_settings, claude_md) =
        resolve_claude_paths(&home, opts.home_dir.as_deref());
    let gemini_settings = home.join(".gemini/settings.json");
    let agy_hooks = home.join(".gemini/config/hooks.json");

    if matches(SupportedAgentId::Claude) {
        record_err(&mut errors, SupportedAgentId::Claude, strip_json_mcp(&claude_json));
        record_err(&mut errors, SupportedAgentId::Claude, strip_json_mcp_pruning_empty(&claude_settings));
        record_err(&mut errors, SupportedAgentId::Claude, strip_json_hook(&claude_settings));
        record_err(&mut errors, SupportedAgentId::Claude, remove_markdown_directive(&claude_md, true).map(|_| ()));
    }
    if matches(SupportedAgentId::Agy) {
        record_err(&mut errors, SupportedAgentId::Agy, strip_json_mcp(&gemini_settings));
        record_err(&mut errors, SupportedAgentId::Agy, strip_json_hook(&gemini_settings));
        record_err(&mut errors, SupportedAgentId::Agy, strip_agy_hook(&agy_hooks));
        record_err(&mut errors, SupportedAgentId::Agy, strip_json_mcp(&home.join(".gemini/config/mcp_config.json")));
        let _ = remove_markdown_directive(&home.join(".gemini/GEMINI.md"), true);
        remove_always_on_rule_file(&home.join(".gemini/config/rules/aice.md"), true);
    }
    if matches(SupportedAgentId::Claude) || matches(SupportedAgentId::Agy) {
        cleanup_unused_hook_script(&hook_script_path(&home), &[(&claude_settings, false), (&gemini_settings, false), (&agy_hooks, true)]);
    }
    if matches(SupportedAgentId::Codex) {
        let p = home.join(".codex/config.toml");
        if let Some(raw) = read_if_file(&p) && let Some(next) = remove_codex_toml_str(&raw) {
            apply_opt_write(&p, next);
        }
        let _ = remove_markdown_directive(&home.join(".codex/AGENTS.md"), true);
    }
    if matches(SupportedAgentId::Opencode) {
        record_err(&mut errors, SupportedAgentId::Opencode, strip_json_mcp(&home.join(".config/opencode/opencode.json")));
        let _ = remove_markdown_directive(&home.join(".config/opencode/AGENTS.md"), true);
    }
    if matches(SupportedAgentId::Aider) {
        let conv = home.join(".aider/CONVENTIONS.md");
        let _ = remove_markdown_directive(&conv, true);
        let p = home.join(".aider.conf.yml");
        if let Some(raw) = read_if_file(&p) && let Some(next) = remove_aider_yaml_str(&raw, &conv.display().to_string()) {
            apply_opt_write(&p, next);
        }
    }
    if matches(SupportedAgentId::Goose) {
        let p = home.join(".config/goose/config.yaml");
        if let Some(raw) = read_if_file(&p) && let Some(next) = remove_goose_yaml_str(&raw) {
            let _ = write_file_atomic(&p, &next);
        }
    }
    if matches(SupportedAgentId::Cursor) {
        record_err(&mut errors, SupportedAgentId::Cursor, strip_json_mcp(&home.join(".cursor/mcp.json")));
    }
    let mut out = get_agents_status(opts);
    for e in &mut out.agents {
        if let Some(msg) = errors.remove(&e.id) {
            e.error = Some(msg);
        }
    }
    out
}

fn write_atomic_err(p: &Path, content: &str) -> Result<(), String> {
    write_file_atomic(p, content).map_err(|e| format!("Failed to write {}: {e}", p.display()))
}

fn write_json_mcp(p: &Path, also_mcp: bool, aice_cmd: &str) -> Result<(), String> {
    let existing = read_file_strict(p)?;
    let next = upsert_json_mcp_str_with_cmd(existing.as_deref(), also_mcp, &p.display().to_string(), aice_cmd)?;
    write_atomic_err(p, &next)
}

fn strip_json_mcp(p: &Path) -> Result<(), String> {
    let Some(raw) = read_file_strict(p)? else { return Ok(()) };
    if let Some(next) = remove_json_mcp_str(&raw) {
        write_atomic_err(p, &next)?;
    }
    Ok(())
}

fn strip_json_mcp_pruning_empty(p: &Path) -> Result<(), String> {
    let Some(raw) = read_file_strict(p)? else { return Ok(()) };
    if let Some(next) = remove_json_mcp_str_pruning_empty(&raw) {
        write_atomic_err(p, &next)?;
    }
    Ok(())
}

fn apply_opt_write(p: &Path, next: Option<String>) {
    match next {
        None => { let _ = remove_file_if_exists(p); }
        Some(s) => { let _ = write_file_atomic(p, &s); }
    }
}

fn sync_prompt(errors: &mut BTreeMap<SupportedAgentId, String>, id: SupportedAgentId, p: &Path, enable: bool) {
    let res = if enable {
        upsert_markdown_directive(p, None, false, false).map(|_| ())
    } else {
        remove_markdown_directive(p, true).map(|_| ())
    };
    record_err(errors, id, res);
}

fn sync_agent_hook(errors: &mut BTreeMap<SupportedAgentId, String>, id: SupportedAgentId, p: &Path, script_path: &Path, hook: Option<HookMode>, agy_fmt: bool) {
    let res = match hook {
        None => Ok(()),
        Some(HookMode::Off) => if agy_fmt { strip_agy_hook(p) } else { strip_json_hook(p) },
        Some(mode @ (HookMode::Nudge | HookMode::Strict)) => read_file_strict(p).and_then(|existing| {
            let lbl = p.display().to_string();
            let next = if agy_fmt {
                upsert_agy_hooks_json_str(existing.as_deref(), script_path, mode, &lbl)?
            } else {
                upsert_json_pre_tool_use_hook_str(existing.as_deref(), script_path, mode, &lbl)?
            };
            write_atomic_err(p, &next)
        }),
    };
    record_err(errors, id, res);
}

fn strip_json_hook(p: &Path) -> Result<(), String> {
    let Some(raw) = read_file_strict(p)? else { return Ok(()) };
    if let Some(next) = remove_json_pre_tool_use_hook_str(&raw) { write_atomic_err(p, &next)?; }
    Ok(())
}

fn strip_agy_hook(p: &Path) -> Result<(), String> {
    let Some(raw) = read_file_strict(p)? else { return Ok(()) };
    if let Some(next) = remove_agy_hooks_json_str(&raw) { write_atomic_err(p, &next)?; }
    Ok(())
}

fn cleanup_unused_hook_script(script_path: &Path, paths: &[(&Path, bool)]) {
    let still_used = paths.iter().any(|&(p, agy_fmt)| {
        read_if_file(p).is_some_and(|raw| {
            if agy_fmt { detect_agy_hooks_json_mode(&raw).is_some() } else { detect_json_pre_tool_use_hook_mode(&raw).is_some() }
        })
    });
    if !still_used && remove_file_if_exists(script_path).unwrap_or(false) && let Some(hooks_dir) = script_path.parent() {
        let _ = remove_dir_if_empty(hooks_dir);
        if let Some(aice_dir) = hooks_dir.parent() { let _ = remove_dir_if_empty(aice_dir); }
    }
}

fn record_err(errors: &mut BTreeMap<SupportedAgentId, String>, id: SupportedAgentId, res: Result<(), String>) {
    if let Err(msg) = res {
        errors.entry(id).and_modify(|prev| { prev.push_str("; "); prev.push_str(&msg); }).or_insert(msg);
    }
}
