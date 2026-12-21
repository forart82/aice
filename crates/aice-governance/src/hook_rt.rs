use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::agents_formats::parse_json_lenient_surrogates;
use crate::agents_hooks::HookMode;
use crate::config_discovery::AiceSurfaceMode;
use crate::hook_rt_cfg::{FILE_TOOLS, SEARCH_LIST_TOOLS, SHELL_TOOLS, find_aice_config};
use crate::hook_rt_files::handle_file_or_search_tool;
use crate::hook_rt_paths::{
    EnvFn, first_str, first_str_with_key, inside_root, norm_join, normalize_lexical,
    realpath_best_effort, std_env, unwrap_json_str,
};
use crate::hook_rt_rewrite::{ShellAction, analyze_shell_text};
use crate::json::JsonValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRoutingRecord {
    pub project_root: PathBuf,
    pub tool: String,
    pub target: String,
    pub routing: &'static str,
    pub reason: &'static str,
    pub is_agy: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HookDecision {
    Allow,
    RewriteAllow {
        cmd_key: String,
        rewritten_cmd: String,
        updated_input: BTreeMap<String, JsonValue>,
    },
    Deny {
        mode: AiceSurfaceMode,
        tool_label: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookOutcome {
    pub is_agy: bool,
    pub decision: HookDecision,
    pub routing: Option<HookRoutingRecord>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HookRunOptions {
    pub mode: HookMode,
    pub force_agy: Option<bool>,
}

pub(crate) fn make_routing(
    project_root: &Path,
    tool: &str,
    target: &Path,
    routing: &'static str,
    reason: &'static str,
    is_agy: bool,
) -> HookRoutingRecord {
    let root_real = if project_root.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        realpath_best_effort(project_root)
    };
    let mut rel_target = target.display().to_string();
    if !root_real.as_os_str().is_empty() && !rel_target.is_empty() && inside_root(&root_real, target) {
        let t_real = realpath_best_effort(target);
        if let Ok(rel) = t_real.strip_prefix(&root_real) {
            let s = rel.display().to_string();
            rel_target = if s.is_empty() { ".".to_string() } else { s };
        }
    }
    HookRoutingRecord {
        project_root: root_real,
        tool: tool.to_string(),
        target: rel_target.chars().take(256).collect(),
        routing,
        reason,
        is_agy,
    }
}

fn extract_cwd(payload: &BTreeMap<String, JsonValue>, fallback_cwd: &Path, env: EnvFn<'_>) -> PathBuf {
    for key in ["cwd", "workspace"] {
        if let Some(v) = payload.get(key).and_then(JsonValue::as_str) && !v.trim().is_empty() {
            return norm_join(fallback_cwd, v, env);
        }
    }
    if let Some(arr) = payload.get("workspacePaths").and_then(JsonValue::as_array) {
        for w in arr {
            if let Some(s) = w.as_str() && !s.trim().is_empty() {
                return norm_join(fallback_cwd, s, env);
            }
        }
    }
    normalize_lexical(fallback_cwd)
}

pub fn evaluate_hook_stdin(raw_stdin: &str, cwd: &Path, opts: &HookRunOptions) -> HookOutcome {
    evaluate_hook_stdin_with_env(raw_stdin, cwd, opts, &std_env)
}

pub fn evaluate_hook_stdin_with_env(
    raw_stdin: &str,
    cwd: &Path,
    opts: &HookRunOptions,
    env: &dyn Fn(&str) -> Option<String>,
) -> HookOutcome {
    let default_agy = opts.force_agy.unwrap_or(false);
    let trimmed = raw_stdin.trim();
    let payload_val = if trimmed.is_empty() {
        JsonValue::Object(BTreeMap::new())
    } else {
        match parse_json_lenient_surrogates(trimmed) {
            Ok(v) => v,
            Err(_) => return HookOutcome { is_agy: default_agy, decision: HookDecision::Allow, routing: None },
        }
    };
    let Some(payload) = payload_val.as_object() else {
        return HookOutcome { is_agy: default_agy, decision: HookDecision::Allow, routing: None };
    };
    let (is_agy, tool, inp) = if let Some(tc) = payload.get("toolCall").and_then(JsonValue::as_object) {
        let t = tc.get("name").and_then(JsonValue::as_str).unwrap_or("").trim().to_string();
        let a = tc.get("args").and_then(JsonValue::as_object).cloned().unwrap_or_default();
        (opts.force_agy.unwrap_or(true), t, a)
    } else {
        let t = payload.get("tool_name")
            .or_else(|| payload.get("toolName"))
            .or_else(|| payload.get("name"))
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let a = payload.get("tool_input")
            .or_else(|| payload.get("toolInput"))
            .or_else(|| payload.get("input"))
            .or_else(|| payload.get("arguments"))
            .and_then(JsonValue::as_object)
            .cloned()
            .unwrap_or_default();
        (opts.force_agy.unwrap_or(false), t, a)
    };
    let env_disabled = env("AICE_HOOK_DISABLED").as_deref() == Some("1");
    if opts.mode == HookMode::Off || env_disabled {
        let routing = (env_disabled && opts.mode != HookMode::Off).then(|| {
            let eff_cwd = extract_cwd(payload, cwd, env);
            let lbl = if tool.is_empty() { "unknown" } else { tool.as_str() };
            make_routing(&eff_cwd, lbl, Path::new(""), "fallback", "disabled_project", is_agy)
        });
        return HookOutcome { is_agy, decision: HookDecision::Allow, routing };
    }
    let low_tool = tool.to_ascii_lowercase();
    if low_tool.is_empty() || low_tool.contains("aice") {
        return HookOutcome { is_agy, decision: HookDecision::Allow, routing: None };
    }
    if low_tool == "call_mcp_tool" {
        let srv = inp.get("ServerName").or_else(|| inp.get("serverName")).and_then(JsonValue::as_str).unwrap_or("");
        if unwrap_json_str(srv).eq_ignore_ascii_case("aice") {
            return HookOutcome { is_agy, decision: HookDecision::Allow, routing: None };
        }
    }
    let eff_cwd = extract_cwd(payload, cwd, env);
    if FILE_TOOLS.contains(&low_tool.as_str()) || SEARCH_LIST_TOOLS.contains(&low_tool.as_str()) {
        return handle_file_or_search_tool(&tool, &low_tool, &inp, &eff_cwd, payload, is_agy, env);
    }
    if SHELL_TOOLS.contains(&low_tool.as_str())
        && let Some((cmd_key, cmd_str)) = first_str_with_key(&inp, &["commandline", "command", "cmd"])
    {
        let cmd_cwd = first_str(&inp, &["cwd", "workdir", "workingdirectory"])
            .map(|r| norm_join(&eff_cwd, &r, env))
            .unwrap_or(eff_cwd);
        let cwd_cfg = find_aice_config(&cmd_cwd, env);
        let (cwd_root, cwd_enabled) = match &cwd_cfg {
            Some((r, en, _)) => (Some(r.as_path()), Some(*en)),
            None => (None, None),
        };
        if cwd_enabled == Some(false) {
            return HookOutcome {
                is_agy,
                decision: HookDecision::Allow,
                routing: Some(make_routing(cwd_root.unwrap_or(&cmd_cwd), &tool, &cmd_cwd, "fallback", "disabled_project", is_agy)),
            };
        }
        return match analyze_shell_text(&cmd_str, &cmd_cwd, cwd_root, cwd_enabled, payload, is_agy, env) {
            ShellAction::Deny { root, target, reason, mode, cmd_label } => HookOutcome {
                is_agy,
                decision: HookDecision::Deny { mode, tool_label: format!("{tool} ({cmd_label})") },
                routing: Some(make_routing(&root, &tool, &target, "hook_blocked", reason, is_agy)),
            },
            ShellAction::Rewrite { root, target, reason, rewritten } => {
                let mut updated = inp;
                updated.insert(cmd_key.clone(), JsonValue::String(rewritten.clone()));
                HookOutcome {
                    is_agy,
                    decision: HookDecision::RewriteAllow { cmd_key, rewritten_cmd: rewritten, updated_input: updated },
                    routing: Some(make_routing(&root, &tool, &target, "hook_routed", reason, is_agy)),
                }
            }
            ShellAction::Fallback { root, target, reason } => HookOutcome {
                is_agy,
                decision: HookDecision::Allow,
                routing: Some(make_routing(&root, &tool, &target, "fallback", reason, is_agy)),
            },
            ShellAction::Allow => HookOutcome { is_agy, decision: HookDecision::Allow, routing: None },
        };
    }
    HookOutcome { is_agy, decision: HookDecision::Allow, routing: None }
}

pub fn format_hook_output_json(outcome: &HookOutcome) -> String {
    let val = match &outcome.decision {
        HookDecision::Allow => {
            if outcome.is_agy {
                let mut m = BTreeMap::new();
                m.insert("decision".into(), JsonValue::String("allow".into()));
                JsonValue::Object(m)
            } else {
                JsonValue::Object(BTreeMap::new())
            }
        }
        HookDecision::RewriteAllow { cmd_key, rewritten_cmd, updated_input } => {
            if outcome.is_agy {
                let mut ow = BTreeMap::new();
                ow.insert(cmd_key.clone(), JsonValue::String(rewritten_cmd.clone()));
                let mut m = BTreeMap::new();
                m.insert("decision".into(), JsonValue::String("allow".into()));
                m.insert("reason".into(), JsonValue::String("AICE auto-routed shell read".into()));
                m.insert("overwrite".into(), JsonValue::Object(ow));
                JsonValue::Object(m)
            } else {
                let mut hso = BTreeMap::new();
                hso.insert("hookEventName".into(), JsonValue::String("PreToolUse".into()));
                hso.insert("permissionDecision".into(), JsonValue::String("allow".into()));
                hso.insert("updatedInput".into(), JsonValue::Object(updated_input.clone()));
                let mut m = BTreeMap::new();
                m.insert("hookSpecificOutput".into(), JsonValue::Object(hso));
                JsonValue::Object(m)
            }
        }
        HookDecision::Deny { mode, tool_label } => {
            let hint = match mode {
                AiceSurfaceMode::Mcp => format!(
                    "AICE enabled (mode=mcp): Use aice_read/aice_splice instead of {tool_label}. \
                     MCP: aice_read({{paths:[\"f:outline\"]}} | {{path:\"f\",lines:\"1-80\"}} | {{search:\"pat\"}}), \
                     aice_splice({{code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}})."
                ),
                AiceSurfaceMode::Both => format!(
                    "AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of {tool_label}. \
                     CLI: aice read f[:outline|:sym|:L1-L80], aice search pat [dir], aice splice << 'EOF' (=== f === / <<< old === new >>>); \
                     MCP: aice_read({{path:\"f\",lines:\"1-80\"}} | {{search:\"pat\"}}), aice_splice({{code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}})."
                ),
                AiceSurfaceMode::Cli => format!(
                    "AICE enabled (mode=cli): Use aice read/splice instead of {tool_label}. \
                     CLI: aice read f[:outline|:sym|:L1-L80], aice search pat [dir], aice splice << 'EOF' (=== f === / <<< old === new >>>)."
                ),
            };
            if outcome.is_agy {
                let mut m = BTreeMap::new();
                m.insert("decision".into(), JsonValue::String("deny".into()));
                m.insert("reason".into(), JsonValue::String(hint));
                JsonValue::Object(m)
            } else {
                let mut hso = BTreeMap::new();
                hso.insert("hookEventName".into(), JsonValue::String("PreToolUse".into()));
                hso.insert("permissionDecision".into(), JsonValue::String("deny".into()));
                hso.insert("permissionDecisionReason".into(), JsonValue::String(hint));
                let mut m = BTreeMap::new();
                m.insert("hookSpecificOutput".into(), JsonValue::Object(hso));
                JsonValue::Object(m)
            }
        }
    };
    format!("{}\n", val.to_compact_string())
}
