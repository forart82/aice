use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use crate::config_discovery::{AiceSurfaceMode, strip_jsonc_comments};
use crate::hook_rt_cfg::{READONLY_SUBAGENT_ROLES, SHELL_TOOLS};
use crate::hook_rt_paths::{EnvFn, env_home_dir, expand_tilde};
use crate::hook_rt_sqlite::lookup_conversation_agent_name;
use crate::json::{JsonValue, parse_json};

fn parse_tool_list_val(raw: &JsonValue) -> HashSet<String> {
    let mut items = HashSet::new();
    match raw {
        JsonValue::Array(arr) => {
            for x in arr {
                if let Some(s) = x.as_str()
                    && !s.trim().is_empty()
                {
                    items.insert(s.trim().to_ascii_lowercase());
                }
            }
        }
        JsonValue::String(s) => {
            parse_tool_list_str(s, &mut items);
        }
        _ => {}
    }
    items
}

fn parse_tool_list_str(raw: &str, items: &mut HashSet<String>) {
    let s = raw.trim();
    if s.is_empty() {
        return;
    }
    if s.starts_with('[')
        && let Ok(JsonValue::Array(arr)) = parse_json(s)
    {
        for x in arr {
            if let Some(st) = x.as_str()
                && !st.trim().is_empty()
            {
                items.insert(st.trim().to_ascii_lowercase());
            }
        }
        return;
    }
    for part in s.split(',') {
        let p = part.trim();
        if !p.is_empty() {
            items.insert(p.to_ascii_lowercase());
        }
    }
}

fn agent_home_dir(env: EnvFn<'_>) -> PathBuf {
    if let Some(h) = env("AICE_AGENT_HOME") {
        return PathBuf::from(expand_tilde(h.trim(), env));
    }
    env_home_dir(env)
}

fn app_data_dir(env: EnvFn<'_>) -> PathBuf {
    let home = agent_home_dir(env);
    let has_override = env("AICE_AGENT_HOME").is_some();
    if !has_override && let Some(dir) = env("ANTIGRAVITY_APP_DATA_DIR") {
        return PathBuf::from(expand_tilde(dir.trim(), env));
    }
    home.join(".gemini").join("antigravity-cli")
}

fn has_mcp_aice_configured(is_agy: bool, env: EnvFn<'_>) -> bool {
    let home = agent_home_dir(env);
    let app_dir = app_data_dir(env);
    let schema_dirs = [
        app_dir.join("mcp").join("aice"),
        home.join(".gemini").join("antigravity-cli").join("mcp").join("aice"),
        home.join(".gemini").join("antigravity").join("mcp").join("aice"),
    ];
    if schema_dirs.iter().any(|d| d.is_dir()) {
        return true;
    }
    let mut json_cfgs = vec![
        home.join(".gemini").join("settings.json"),
        home.join(".gemini").join("config").join("mcp_config.json"),
    ];
    if !is_agy {
        if env("AICE_AGENT_HOME").is_none() && let Some(cdir) = env("CLAUDE_CONFIG_DIR") {
            json_cfgs.push(PathBuf::from(expand_tilde(cdir.trim(), env)).join(".claude.json"));
        }
        json_cfgs.push(home.join(".claude.json"));
    }
    for p in json_cfgs {
        let Ok(raw) = std::fs::read_to_string(&p) else { continue; };
        let cleaned = strip_jsonc_comments(raw.trim_start_matches('\u{feff}'));
        let Ok(val) = parse_json(&cleaned) else { continue; };
        if let Some(obj) = val.as_object() {
            for key in ["mcpServers", "mcp"] {
                if obj.get(key).and_then(JsonValue::as_object).is_some_and(|m| m.contains_key("aice")) {
                    return true;
                }
            }
        }
    }
    false
}

fn toolset_lacks_surface(tset: &HashSet<String>, mode: AiceSurfaceMode) -> bool {
    if tset.is_empty() {
        return false;
    }
    let has_mcp = tset.iter().any(|t| t.contains("aice_") || t == "call_mcp_tool");
    let has_sh = tset.iter().any(|t| SHELL_TOOLS.contains(&t.as_str()));
    match mode {
        AiceSurfaceMode::Mcp => !has_mcp,
        AiceSurfaceMode::Cli => !has_sh,
        AiceSurfaceMode::Both => !has_mcp && !has_sh,
    }
}

fn is_readonly_last_user_input(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return false;
    }
    for cmd in ["/qa", "/research"] {
        if let Some(rest) = s.strip_prefix(cmd)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return true;
        }
    }
    for pfx in ["role", "subagent"] {
        if let Some(rest) = s.strip_prefix(pfx) {
            let trimmed = rest.trim_start();
            if let Some(after_sep) = trimmed.strip_prefix(':').or_else(|| trimmed.strip_prefix('=')) {
                let val_rest = after_sep.trim_start();
                let tok = val_rest.split_whitespace().next().unwrap_or("");
                if READONLY_SUBAGENT_ROLES.contains(&tok) {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn is_subagent_no_aice(
    payload: &BTreeMap<String, JsonValue>,
    mode: AiceSurfaceMode,
    is_agy: bool,
    env: EnvFn<'_>,
) -> bool {
    for k in ["available_tools", "availableTools", "tools", "allowed_tools", "allowedTools"] {
        if let Some(v) = payload.get(k) {
            let tset = parse_tool_list_val(v);
            if toolset_lacks_surface(&tset, mode) {
                return true;
            }
        }
    }
    if let Some(raw_env) = env("AICE_CALLER_TOOLS") {
        let mut tset = HashSet::new();
        parse_tool_list_str(&raw_env, &mut tset);
        if toolset_lacks_surface(&tset, mode) {
            return true;
        }
    }
    for k in ["agent_name", "agentName", "subagent_type", "subagentType", "role"] {
        if let Some(v) = payload.get(k).and_then(JsonValue::as_str)
            && READONLY_SUBAGENT_ROLES.contains(&v.trim().to_ascii_lowercase().as_str())
        {
            return true;
        }
    }
    let perm = payload
        .get("permission_mode")
        .or_else(|| payload.get("permissionMode"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(perm.as_str(), "readonly" | "read_only" | "plan") {
        return true;
    }
    for ek in ["ANTIGRAVITY_AGENT_NAME", "AICE_AGENT_ROLE", "CLAUDE_AGENT_NAME"] {
        if let Some(ev) = env(ek)
            && READONLY_SUBAGENT_ROLES.contains(&ev.trim().to_ascii_lowercase().as_str())
        {
            return true;
        }
    }
    let last_in = payload
        .get("lastUserInput")
        .or_else(|| payload.get("last_user_input"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if is_readonly_last_user_input(last_in) {
        return true;
    }
    let conv_id = payload
        .get("conversationId")
        .or_else(|| payload.get("conversation_id"))
        .and_then(JsonValue::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| env("ANTIGRAVITY_CONVERSATION_ID").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    if let Some(cid) = conv_id {
        let db_path = env("AICE_CONVERSATION_DB")
            .map(|v| PathBuf::from(expand_tilde(v.trim(), env)))
            .unwrap_or_else(|| app_data_dir(env).join("conversation_summaries.db"));
        if let Some(agent_name) = lookup_conversation_agent_name(&db_path, &cid)
            && READONLY_SUBAGENT_ROLES.contains(&agent_name.trim().to_ascii_lowercase().as_str())
        {
            return true;
        }
    }
    mode == AiceSurfaceMode::Mcp && !has_mcp_aice_configured(is_agy, env)
}
