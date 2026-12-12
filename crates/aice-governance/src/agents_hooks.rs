use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::agents_formats::{parse_json_lenient_surrogates, parse_json_object_or_empty};
use crate::config_discovery::strip_jsonc_comments;
use crate::json::JsonValue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HookMode {
    #[default]
    Off,
    Nudge,
    Strict,
}

impl HookMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Nudge => "nudge",
            Self::Strict => "strict",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "nudge" => Some(Self::Nudge),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }
}

pub fn hook_script_path(home: &Path) -> PathBuf {
    home.join(".aice").join("hooks").join("pre_tool_use.py")
}

pub fn hook_command_for_script(script_path: &Path, mode: HookMode) -> String {
    let raw = script_path.display().to_string();
    let escaped = if raw.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':' | b'\\')
    }) {
        raw
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    };
    format!("python3 {escaped} --hook={}", mode.as_str())
}

fn is_aice_hook_command(cmd: &str) -> bool {
    let norm = cmd.replace('\\', "/");
    norm.contains(".aice/hooks/pre_tool_use.py")
}

fn entry_is_aice_hook(entry: &JsonValue) -> bool {
    let Some(obj) = entry.as_object() else {
        return false;
    };
    if obj
        .get("command")
        .and_then(JsonValue::as_str)
        .is_some_and(is_aice_hook_command)
    {
        return true;
    }
    obj.get("hooks")
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|h| {
                h.as_object()
                    .and_then(|m| m.get("command"))
                    .and_then(JsonValue::as_str)
                    .is_some_and(is_aice_hook_command)
            })
        })
}

fn extract_mode_from_entry(entry: &JsonValue) -> Option<HookMode> {
    let obj = entry.as_object()?;
    let mut cmds = Vec::new();
    if let Some(c) = obj.get("command").and_then(JsonValue::as_str) {
        cmds.push(c);
    }
    if let Some(arr) = obj.get("hooks").and_then(JsonValue::as_array) {
        for h in arr {
            if let Some(c) = h.as_object().and_then(|m| m.get("command")).and_then(JsonValue::as_str) {
                cmds.push(c);
            }
        }
    }
    for cmd in cmds {
        if !is_aice_hook_command(cmd) {
            continue;
        }
        if cmd.contains("--hook=strict") {
            return Some(HookMode::Strict);
        }
        return Some(HookMode::Nudge);
    }
    None
}

fn build_aice_hook_entry(script_path: &Path, mode: HookMode) -> JsonValue {
    let mut inner = BTreeMap::new();
    inner.insert("type".into(), JsonValue::String("command".into()));
    inner.insert(
        "command".into(),
        JsonValue::String(hook_command_for_script(script_path, mode)),
    );
    let mut outer = BTreeMap::new();
    outer.insert("matcher".into(), JsonValue::String(".*".into()));
    outer.insert("hooks".into(), JsonValue::Array(vec![JsonValue::Object(inner)]));
    JsonValue::Object(outer)
}

pub fn upsert_json_pre_tool_use_hook_str(
    existing: Option<&str>,
    script_path: &Path,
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
            hooks_obj
                .get_mut("PreToolUse")
                .and_then(JsonValue::as_array_mut)
                .unwrap()
        }
    };
    pre_list.retain(|entry| !entry_is_aice_hook(entry));
    pre_list.push(build_aice_hook_entry(script_path, mode));
    Ok(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn remove_json_pre_tool_use_hook_str(existing: &str) -> Option<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let mut root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    let mut modified = false;
    let mut prune_hooks = false;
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
    if modified {
        Some(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
    } else {
        None
    }
}

pub fn detect_json_pre_tool_use_hook_mode(existing: &str) -> Option<HookMode> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let val = parse_json_lenient_surrogates(&stripped).ok()?;
    let pre = val
        .as_object()?
        .get("hooks")?
        .as_object()?
        .get("PreToolUse")?
        .as_array()?;
    pre.iter().find_map(extract_mode_from_entry)
}

pub const AGY_HOOK_GROUP_NAME: &str = "aice-guard";

fn build_agy_hook_group(script_path: &Path, mode: HookMode) -> JsonValue {
    let mut inner = BTreeMap::new();
    inner.insert("type".into(), JsonValue::String("command".into()));
    inner.insert(
        "command".into(),
        JsonValue::String(hook_command_for_script(script_path, mode)),
    );
    inner.insert("timeout".into(), JsonValue::Number(5.0));
    let mut matcher = BTreeMap::new();
    matcher.insert("matcher".into(), JsonValue::String(".*".into()));
    matcher.insert("hooks".into(), JsonValue::Array(vec![JsonValue::Object(inner)]));
    let mut group = BTreeMap::new();
    group.insert("PreToolUse".into(), JsonValue::Array(vec![JsonValue::Object(matcher)]));
    JsonValue::Object(group)
}

fn agy_group_has_aice_hook(val: &JsonValue) -> bool {
    val.as_object()
        .and_then(|m| m.get("PreToolUse"))
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| arr.iter().any(entry_is_aice_hook))
}

pub fn upsert_agy_hooks_json_str(
    existing: Option<&str>,
    script_path: &Path,
    mode: HookMode,
    path_label: &str,
) -> Result<String, String> {
    let mut root = parse_json_object_or_empty(existing, path_label)?;
    root.retain(|k, v| k != AGY_HOOK_GROUP_NAME && !agy_group_has_aice_hook(v));
    root.insert(AGY_HOOK_GROUP_NAME.into(), build_agy_hook_group(script_path, mode));
    Ok(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn remove_agy_hooks_json_str(existing: &str) -> Option<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let mut root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    let before = root.len();
    root.retain(|k, v| k != AGY_HOOK_GROUP_NAME && !agy_group_has_aice_hook(v));
    (root.len() != before).then(|| format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn detect_agy_hooks_json_mode(existing: &str) -> Option<HookMode> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    root.values().find_map(|group| {
        group
            .as_object()?
            .get("PreToolUse")?
            .as_array()?
            .iter()
            .find_map(extract_mode_from_entry)
    })
}
