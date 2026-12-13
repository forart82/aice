use std::collections::BTreeMap;

use crate::config_discovery::strip_jsonc_comments;
use crate::json::{JsonValue, parse_json};
pub use crate::agents_yaml::{
    has_aider_yaml_str, has_goose_yaml_str, remove_aider_yaml_str, remove_goose_yaml_str,
    upsert_aider_yaml_str, upsert_goose_yaml_str, upsert_goose_yaml_str_with_cmd,
};

pub fn upsert_json_mcp_str(
    existing: Option<&str>,
    also_set_mcp_key: bool,
    path_label: &str,
) -> Result<String, String> {
    upsert_json_mcp_str_with_cmd(existing, also_set_mcp_key, path_label, "aice")
}

fn ensure_obj_field<'a>(
    root: &'a mut BTreeMap<String, JsonValue>,
    key: &str,
) -> &'a mut BTreeMap<String, JsonValue> {
    if !matches!(root.get(key), Some(JsonValue::Object(_))) {
        root.insert(key.into(), JsonValue::Object(BTreeMap::new()));
    }
    root.get_mut(key).and_then(JsonValue::as_object_mut).unwrap()
}

pub fn upsert_json_mcp_str_with_cmd(
    existing: Option<&str>,
    also_set_mcp_key: bool,
    path_label: &str,
    aice_cmd: &str,
) -> Result<String, String> {
    let mut root = parse_json_object_or_empty(existing, path_label)?;

    if also_set_mcp_key {
        if let Some(JsonValue::Object(servers)) = root.get_mut("mcpServers") {
            servers.remove("aice");
            if servers.is_empty() {
                root.remove("mcpServers");
            }
        }
        let mut opencode_entry = BTreeMap::new();
        opencode_entry.insert("type".into(), JsonValue::String("local".into()));
        opencode_entry.insert(
            "command".into(),
            JsonValue::Array(vec![JsonValue::String(aice_cmd.into()), JsonValue::String("mcp".into())]),
        );
        opencode_entry.insert("enabled".into(), JsonValue::Bool(true));
        ensure_obj_field(&mut root, "mcp").insert("aice".into(), JsonValue::Object(opencode_entry));
    } else {
        let mut aice_entry = BTreeMap::new();
        aice_entry.insert("command".into(), JsonValue::String(aice_cmd.into()));
        aice_entry.insert("args".into(), JsonValue::Array(vec![JsonValue::String("mcp".into())]));
        ensure_obj_field(&mut root, "mcpServers").insert("aice".into(), JsonValue::Object(aice_entry));
    }

    Ok(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
}

pub fn remove_json_mcp_str(existing: &str) -> Option<String> {
    remove_json_mcp_str_impl(existing, false)
}

pub fn remove_json_mcp_str_pruning_empty(existing: &str) -> Option<String> {
    remove_json_mcp_str_impl(existing, true)
}

fn remove_json_mcp_str_impl(existing: &str, prune_empty: bool) -> Option<String> {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return None;
    }
    let mut root = parse_json_lenient_surrogates(&stripped).ok()?.as_object().cloned()?;
    let mut modified = false;
    let mut empty_servers = false;
    if let Some(JsonValue::Object(servers)) = root.get_mut("mcpServers")
        && servers.remove("aice").is_some()
    {
        modified = true;
        empty_servers = servers.is_empty();
    }
    if prune_empty && empty_servers {
        root.remove("mcpServers");
    }
    let mut empty_mcp = false;
    if let Some(JsonValue::Object(mcp)) = root.get_mut("mcp")
        && mcp.remove("aice").is_some()
    {
        modified = true;
        empty_mcp = mcp.is_empty();
    }
    if prune_empty && empty_mcp {
        root.remove("mcp");
    }
    if modified {
        Some(format!("{}\n", JsonValue::Object(root).to_pretty_string()))
    } else {
        None
    }
}

pub fn has_opencode_mcp_str(existing: &str) -> bool {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return false;
    }
    let Ok(val) = parse_json_lenient_surrogates(&stripped) else {
        return false;
    };
    val.as_object()
        .and_then(|r| r.get("mcp"))
        .and_then(JsonValue::as_object)
        .is_some_and(|m| m.contains_key("aice"))
}

pub fn has_json_mcp_str(existing: &str) -> bool {
    let stripped = strip_jsonc_comments(existing).trim().to_string();
    if stripped.is_empty() {
        return false;
    }
    let Ok(val) = parse_json_lenient_surrogates(&stripped) else {
        return false;
    };
    let Some(root) = val.as_object() else {
        return false;
    };
    let in_servers = root
        .get("mcpServers")
        .and_then(JsonValue::as_object)
        .is_some_and(|m| m.contains_key("aice"));
    let in_mcp = root
        .get("mcp")
        .and_then(JsonValue::as_object)
        .is_some_and(|m| m.contains_key("aice"));
    in_servers || in_mcp
}

pub(crate) fn parse_json_lenient_surrogates(input: &str) -> Result<JsonValue, crate::json::JsonError> {
    match parse_json(input) {
        Ok(v) => Ok(v),
        Err(err) if err.message.contains("surrogate") => parse_json(&sanitize_lone_surrogates(input)),
        Err(err) => Err(err),
    }
}

fn hex4(b: &[u8]) -> Option<u16> {
    (b.len() >= 4 && b[..4].iter().all(u8::is_ascii_hexdigit))
        .then(|| u16::from_str_radix(std::str::from_utf8(&b[..4]).ok()?, 16).ok())
        .flatten()
}

fn sanitize_lone_surrogates(input: &str) -> String {
    let bytes = input.as_bytes();
    let (mut out, mut i, mut in_str) = (String::with_capacity(input.len()), 0usize, false);
    while i < bytes.len() {
        if in_str && bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'u' && i + 6 <= bytes.len()
                && let Some(code) = hex4(&bytes[i + 2..i + 6])
            {
                if (0xD800..=0xDBFF).contains(&code) {
                    let paired = i + 12 <= bytes.len()
                        && &bytes[i + 6..i + 8] == b"\\u"
                        && hex4(&bytes[i + 8..i + 12]).is_some_and(|lo| (0xDC00..=0xDFFF).contains(&lo));
                    out.push_str(if paired { &input[i..i + 12] } else { "\\uFFFD" });
                    i += if paired { 12 } else { 6 };
                    continue;
                }
                if (0xDC00..=0xDFFF).contains(&code) {
                    out.push_str("\\uFFFD");
                    i += 6;
                    continue;
                }
            }
            out.push('\\');
            let next = input[i + 1..].chars().next().unwrap();
            out.push(next);
            i += 1 + next.len_utf8();
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        if ch == '"' { in_str = !in_str; }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(crate) fn parse_json_object_or_empty(
    existing: Option<&str>,
    path_label: &str,
) -> Result<BTreeMap<String, JsonValue>, String> {
    let Some(raw) = existing else {
        return Ok(BTreeMap::new());
    };
    let stripped = strip_jsonc_comments(raw).trim().to_string();
    if stripped.is_empty() {
        return Ok(BTreeMap::new());
    }
    let val = parse_json_lenient_surrogates(&stripped)
        .map_err(|e| format!("Cannot merge AICE MCP config into malformed JSON file {path_label}: {e}"))?;
    val.as_object()
        .cloned()
        .ok_or_else(|| format!("Cannot merge AICE MCP config into malformed JSON file {path_label}: root JSON value is not an object"))
}

fn is_toml_table_header(line: &str) -> bool {
    let t = line.trim();
    if t == "[\"mcp\"]" {
        return false;
    }
    let body = t.split('#').next().unwrap_or("").trim();
    (body.starts_with("[[") && body.ends_with("]]") && body.len() > 4)
        || (body.starts_with('[') && body.ends_with(']') && !body[1..body.len() - 1].contains('['))
}

fn is_aice_toml_header(line: &str) -> bool {
    let body = line.trim().split('#').next().unwrap_or("").trim();
    body == "[mcp_servers.aice]"
}

pub fn upsert_codex_toml_str(existing: Option<&str>) -> String {
    upsert_codex_toml_str_with_cmd(existing, "aice")
}

pub fn upsert_codex_toml_str_with_cmd(existing: Option<&str>, aice_cmd: &str) -> String {
    let safe = aice_cmd.replace(['\r', '\n'], "");
    let escaped = safe.replace('\\', "\\\\").replace('"', "\\\"");
    let cmd_line = format!("command = \"{escaped}\"");
    let section = ["[mcp_servers.aice]", cmd_line.as_str(), "args = [\"mcp\"]"];
    let raw = existing.unwrap_or("");
    let mut out = Vec::new();
    let mut in_aice = false;
    let mut replaced = false;

    for line in raw.lines() {
        if is_aice_toml_header(line) {
            in_aice = true;
            if !replaced {
                out.extend(section);
                replaced = true;
            }
            continue;
        }
        if in_aice {
            if is_toml_table_header(line) {
                in_aice = false;
                if out.last().is_some_and(|l| !l.is_empty()) {
                    out.push("");
                }
                out.push(line);
            }
            continue;
        }
        out.push(line);
    }

    if replaced {
        return format!("{}\n", out.join("\n").trim_end());
    }
    let trimmed = raw.trim_end();
    let block = section.join("\n");
    if trimmed.is_empty() {
        format!("{block}\n")
    } else {
        format!("{trimmed}\n\n{block}\n")
    }
}

pub fn remove_codex_toml_str(existing: &str) -> Option<Option<String>> {
    let mut out = Vec::new();
    let mut in_aice = false;
    let mut found = false;
    for line in existing.lines() {
        if is_aice_toml_header(line) {
            in_aice = true;
            found = true;
            continue;
        }
        if in_aice {
            if is_toml_table_header(line) {
                in_aice = false;
                out.push(line);
            }
            continue;
        }
        out.push(line);
    }
    if !found {
        return None;
    }
    let joined = out.join("\n");
    let trimmed = joined.trim();
    if trimmed.is_empty() { Some(None) } else { Some(Some(format!("{trimmed}\n"))) }
}

pub fn has_codex_toml_str(existing: &str) -> bool {
    existing.lines().any(is_aice_toml_header)
}
