use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::agents_formats::{parse_json_lenient_surrogates, parse_json_object_or_empty};
use crate::config_discovery::strip_jsonc_comments;
use crate::json::JsonValue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HookMode {
    #[default]
    Off,
    Active,
}

impl HookMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Active => "active",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "active" => Some(Self::Active),
            _ => None,
        }
    }
}

pub fn hook_script_path(home: &Path) -> PathBuf {
    home.join(".aice").join("hooks").join("pre_tool_use.py")
}

pub(crate) fn hook_command_for_bin(aice_cmd: &str, mode: HookMode) -> String {
    let escaped = if aice_cmd.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':' | b'\\')
    }) {
        aice_cmd.to_string()
    } else {
        format!("'{}'", aice_cmd.replace('\'', "'\\''"))
    };
    format!("{escaped} agents hook --hook={}", mode.as_str())
}

pub fn is_legacy_python_hook_command(cmd: &str) -> bool {
    cmd.replace('\\', "/").contains(".aice/hooks/pre_tool_use.py")
}

fn split_hook_cmd_tokens(cmd: &str) -> Vec<String> {
    let s = cmd.trim();
    if s.is_empty() { return Vec::new(); }
    let (first, rest) = if let Some(after_q) = s.strip_prefix('\'') {
        let (mut tok, mut cur, mut closed) = (String::new(), after_q, false);
        while let Some(idx) = cur.find('\'') {
            tok.push_str(&cur[..idx]);
            cur = &cur[idx + 1..];
            if let Some(next) = cur.strip_prefix("\\''").or_else(|| cur.strip_prefix("\"'\"'")) {
                tok.push('\'');
                cur = next;
            } else {
                closed = true;
                break;
            }
        }
        if closed { (tok, cur) } else { return s.split_whitespace().map(str::to_string).collect(); }
    } else if let Some(after_q) = s.strip_prefix('"') {
        match after_q.find('"') {
            Some(idx) => (after_q[..idx].to_string(), &after_q[idx + 1..]),
            None => return s.split_whitespace().map(str::to_string).collect(),
        }
    } else {
        let end = s.find(char::is_whitespace).unwrap_or(s.len());
        (s[..end].to_string(), &s[end..])
    };
    let mut toks = vec![first];
    toks.extend(rest.split_whitespace().map(str::to_string));
    toks
}

pub fn is_native_aice_hook_command(cmd: &str) -> bool {
    let toks = split_hook_cmd_tokens(cmd);
    if toks.len() < 3 { return false; }
    let bin_norm = toks[0].replace('\\', "/");
    let base = bin_norm.rsplit('/').next().unwrap_or("");
    let stem = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base);
    stem.eq_ignore_ascii_case("aice") && toks[1] == "agents" && toks[2] == "hook"
}

pub fn is_aice_hook_command(cmd: &str) -> bool {
    is_legacy_python_hook_command(cmd) || is_native_aice_hook_command(cmd)
}

pub fn extract_native_hook_binary(cmd: &str) -> Option<String> {
    is_native_aice_hook_command(cmd).then(|| split_hook_cmd_tokens(cmd).into_iter().next()).flatten()
}

fn collect_entry_commands<'a>(entry: &'a JsonValue, out: &mut Vec<&'a str>) {
    let Some(obj) = entry.as_object() else { return; };
    if let Some(c) = obj.get("command").and_then(JsonValue::as_str) { out.push(c); }
    if let Some(arr) = obj.get("hooks").and_then(JsonValue::as_array) {
        for h in arr {
            if let Some(c) = h.as_object().and_then(|m| m.get("command")).and_then(JsonValue::as_str) {
                out.push(c);
            }
        }
    }
}

fn entry_is_aice_hook(entry: &JsonValue) -> bool {
    let mut cmds = Vec::new();
    collect_entry_commands(entry, &mut cmds);
    cmds.into_iter().any(is_aice_hook_command)
}

fn extract_mode_from_entry(entry: &JsonValue) -> Option<HookMode> {
    let mut cmds = Vec::new();
    collect_entry_commands(entry, &mut cmds);
    cmds.into_iter().find(|c| is_aice_hook_command(c)).map(|cmd| {
        if cmd.contains("--hook=off") { HookMode::Off } else { HookMode::Active }
    })
}

fn push_aice_cmds_from_entries(arr: &[JsonValue], out: &mut Vec<String>) {
    for entry in arr {
        let mut cmds = Vec::new();
        collect_entry_commands(entry, &mut cmds);
        out.extend(cmds.into_iter().filter(|c| is_aice_hook_command(c)).map(str::to_string));
    }
}

pub fn extract_wired_hook_commands(existing: &str, agy_fmt: bool) -> Vec<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    let Ok(val) = parse_json_lenient_surrogates(&stripped) else { return Vec::new(); };
    let Some(root) = val.as_object() else { return Vec::new(); };
    let mut out = Vec::new();
    if agy_fmt {
        for group in root.values() {
            if let Some(arr) = group.as_object().and_then(|g| g.get("PreToolUse")).and_then(JsonValue::as_array) {
                push_aice_cmds_from_entries(arr, &mut out);
            }
        }
    } else if let Some(arr) = root.get("hooks").and_then(JsonValue::as_object).and_then(|h| h.get("PreToolUse")).and_then(JsonValue::as_array) {
        push_aice_cmds_from_entries(arr, &mut out);
    }
    out
}

pub fn has_legacy_python_hook_in_json(existing: &str, agy_fmt: bool) -> bool {
    extract_wired_hook_commands(existing, agy_fmt).iter().any(|c| is_legacy_python_hook_command(c))
}

fn build_aice_hook_entry(aice_cmd: &str, mode: HookMode) -> JsonValue {
    let mut inner = BTreeMap::new();
    inner.insert("type".into(), JsonValue::String("command".into()));
    inner.insert("command".into(), JsonValue::String(hook_command_for_bin(aice_cmd, mode)));
    let mut outer = BTreeMap::new();
    outer.insert("matcher".into(), JsonValue::String(".*".into()));
    outer.insert("hooks".into(), JsonValue::Array(vec![JsonValue::Object(inner)]));
    JsonValue::Object(outer)
}

pub(crate) fn upsert_json_pre_tool_use_hook_str(
    existing: Option<&str>,
    aice_cmd: &str,
    mode: HookMode,
    path_label: &str,
) -> Result<String, String> {
    let mut root = parse_json_object_or_empty(existing, path_label)?;
    let hooks_obj = match root.get_mut("hooks") {
        Some(JsonValue::Object(map)) => map,
        _ => {
            root.insert("hooks".into(), JsonValue::Object(BTreeMap::new()));
            root.get_mut("hooks").and_then(JsonValue::as_object_mut).unwrap()
        }
    };
    let pre_list = match hooks_obj.get_mut("PreToolUse") {
        Some(JsonValue::Array(arr)) => arr,
        _ => {
            hooks_obj.insert("PreToolUse".into(), JsonValue::Array(Vec::new()));
            hooks_obj.get_mut("PreToolUse").and_then(JsonValue::as_array_mut).unwrap()
        }
    };
    pre_list.retain(|entry| !entry_is_aice_hook(entry));
    pre_list.push(build_aice_hook_entry(aice_cmd, mode));
    Ok(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub(crate) fn remove_json_pre_tool_use_hook_str(existing: &str) -> Option<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let mut root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    let (mut modified, mut prune_hooks) = (false, false);
    if let Some(JsonValue::Object(hooks_obj)) = root.get_mut("hooks") {
        let mut prune_pre = false;
        if let Some(JsonValue::Array(pre_list)) = hooks_obj.get_mut("PreToolUse") {
            let before = pre_list.len();
            pre_list.retain(|entry| !entry_is_aice_hook(entry));
            if pre_list.len() != before {
                modified = true;
                prune_pre = pre_list.is_empty();
            }
        }
        if prune_pre {
            hooks_obj.remove("PreToolUse");
        }
        prune_hooks = hooks_obj.is_empty();
    }
    if prune_hooks && modified {
        root.remove("hooks");
    }
    modified.then(|| format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn detect_json_pre_tool_use_hook_mode(existing: &str) -> Option<HookMode> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let val = parse_json_lenient_surrogates(&stripped).ok()?;
    let pre = val.as_object()?.get("hooks")?.as_object()?.get("PreToolUse")?.as_array()?;
    pre.iter().find_map(extract_mode_from_entry)
}

const AGY_HOOK_GROUP_NAME: &str = "aice-guard";

fn build_agy_hook_group(aice_cmd: &str, mode: HookMode) -> JsonValue {
    let mut inner = BTreeMap::new();
    inner.insert("type".into(), JsonValue::String("command".into()));
    inner.insert("command".into(), JsonValue::String(hook_command_for_bin(aice_cmd, mode)));
    inner.insert("timeout".into(), JsonValue::Number(5.0));
    let mut matcher = BTreeMap::new();
    matcher.insert("matcher".into(), JsonValue::String(".*".into()));
    matcher.insert("hooks".into(), JsonValue::Array(vec![JsonValue::Object(inner)]));
    let mut group = BTreeMap::new();
    group.insert("PreToolUse".into(), JsonValue::Array(vec![JsonValue::Object(matcher)]));
    JsonValue::Object(group)
}

fn prune_aice_hooks_in_agy_root(root: &mut BTreeMap<String, JsonValue>) -> bool {
    let mut modified = root.remove(AGY_HOOK_GROUP_NAME).is_some();
    root.retain(|_, val| {
        let Some(g) = val.as_object_mut() else { return true; };
        let Some(JsonValue::Array(pre)) = g.get_mut("PreToolUse") else { return true; };
        let before = pre.len();
        pre.retain(|entry| !entry_is_aice_hook(entry));
        if pre.len() == before { return true; }
        modified = true;
        if pre.is_empty() { g.remove("PreToolUse"); }
        !g.is_empty()
    });
    modified
}

pub(crate) fn upsert_agy_hooks_json_str(
    existing: Option<&str>,
    aice_cmd: &str,
    mode: HookMode,
    path_label: &str,
) -> Result<String, String> {
    let mut root = parse_json_object_or_empty(existing, path_label)?;
    prune_aice_hooks_in_agy_root(&mut root);
    root.insert(AGY_HOOK_GROUP_NAME.into(), build_agy_hook_group(aice_cmd, mode));
    Ok(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub(crate) fn remove_agy_hooks_json_str(existing: &str) -> Option<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() { return None; }
    let mut root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    prune_aice_hooks_in_agy_root(&mut root)
        .then(|| format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn detect_agy_hooks_json_mode(existing: &str) -> Option<HookMode> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() { return None; }
    let root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    root.values().find_map(|group| {
        let g = group.as_object()?;
        if g.get("enabled").and_then(JsonValue::as_bool) == Some(false) { return None; }
        g.get("PreToolUse")?.as_array()?.iter().find_map(extract_mode_from_entry)
    })
}
