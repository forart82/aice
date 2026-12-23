use std::collections::BTreeMap;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript_extract::{RecordEvents, expand_tool_call};
use crate::analyze_transcript_formats::{arg_str, collect_arg_paths};
use crate::analyze_transcript_shell::{classify_bash_commands_detailed, extract_paths_from_shell_cmd};

pub(crate) fn extract_apply_patch_paths(patch: &str, out: &mut Vec<String>) {
    for line in patch.lines() {
        let t = line.trim();
        for prefix in ["*** Update File:", "*** Add File:", "*** Delete File:", "*** Move to:"] {
            if let Some(rest) = t.strip_prefix(prefix) {
                let p = rest.trim();
                if p.starts_with('/') {
                    out.push(p.to_string());
                }
            }
        }
    }
}

pub(crate) fn extract_codex_record(obj: &BTreeMap<String, JsonValue>) -> Option<RecordEvents> {
    let rtype = obj.get("type").and_then(JsonValue::as_str)?;
    let payload = obj.get("payload").and_then(JsonValue::as_object)?;
    let mut ev = RecordEvents::default();
    if rtype == "session_meta" {
        if let Some(cwd) = payload.get("cwd").and_then(JsonValue::as_str) {
            ev.explicit_workspaces.push(cwd.to_string());
        }
        if let Some(id) = payload.get("id").and_then(JsonValue::as_str) {
            ev.session_id = Some(id.to_string());
        }
        return Some(ev);
    }
    if rtype != "response_item" {
        return None;
    }
    let ptype = payload.get("type").and_then(JsonValue::as_str).unwrap_or("");
    let turn_id = payload
        .get("internal_chat_message_metadata_passthrough")
        .and_then(JsonValue::as_object)
        .and_then(|m| m.get("turn_id"))
        .and_then(JsonValue::as_str)
        .map(|id| format!("codex_turn_{id}"));
    match ptype {
        "message" if payload.get("role").and_then(JsonValue::as_str) == Some("assistant") => {
            ev.is_assistant_turn = true;
            ev.message_id = turn_id.or_else(|| payload.get("id").and_then(JsonValue::as_str).map(str::to_string));
        }
        "function_call" => {
            ev.is_assistant_turn = true;
            ev.message_id = turn_id.or_else(|| payload.get("call_id").and_then(JsonValue::as_str).map(str::to_string));
            let name = payload.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let args_raw = payload.get("arguments").and_then(JsonValue::as_str).unwrap_or("");
            let args_val = parse_json(args_raw).ok();
            if let Some(aobj) = args_val.as_ref().and_then(JsonValue::as_object) {
                collect_arg_paths(aobj, &mut ev.workspace_candidates);
                for k in ["patch", "input", "raw"] {
                    if let Some(p) = aobj.get(k).and_then(JsonValue::as_str) {
                        extract_apply_patch_paths(p, &mut ev.workspace_candidates);
                    }
                }
            } else if name == "apply_patch" || name == "patch" {
                extract_apply_patch_paths(args_raw, &mut ev.workspace_candidates);
            }
            if matches!(name, "exec_command" | "shell_command" | "shell") {
                let cmd = args_val.as_ref().and_then(JsonValue::as_object).and_then(|m| arg_str(m, &["cmd", "command"])).unwrap_or_default();
                ev.workspace_candidates.extend(extract_paths_from_shell_cmd(&cmd));
                push_detailed_shell(&cmd, &mut ev, name);
            } else if !name.is_empty() {
                ev.tools.extend(expand_tool_call(name, args_val.as_ref()));
            }
        }
        "custom_tool_call" => {
            ev.is_assistant_turn = true;
            ev.message_id = turn_id.or_else(|| payload.get("call_id").and_then(JsonValue::as_str).map(str::to_string));
            let name = payload.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let input_str = payload.get("input").and_then(JsonValue::as_str).unwrap_or("");
            ev.workspace_candidates.extend(extract_paths_from_shell_cmd(input_str));
            extract_apply_patch_paths(input_str, &mut ev.workspace_candidates);
            if name == "exec" {
                let cmd = extract_codex_exec_cmd(input_str);
                ev.workspace_candidates.extend(extract_paths_from_shell_cmd(&cmd));
                push_detailed_shell(&cmd, &mut ev, name);
            } else if !name.is_empty() {
                ev.tools.push(name.to_string());
            }
        }
        "function_call_output" | "custom_tool_call_output" => {
            if let Some(err) = extract_codex_output_error(payload.get("output")) {
                ev.errors.push(err);
            }
        }
        _ => {}
    }
    Some(ev)
}

fn push_detailed_shell(cmd: &str, ev: &mut RecordEvents, fallback: &str) {
    let found = classify_bash_commands_detailed(cmd);
    if found.is_empty() {
        ev.tools.push(fallback.to_string());
    } else {
        for (t, hr) in found {
            if hr {
                ev.hook_routed_aice_calls += 1;
            }
            ev.tools.push(t);
        }
    }
}

fn find_codex_cmd_literal(input: &str) -> Option<(char, &str)> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let after_key = if bytes[i..].starts_with(b"\"cmd\"") {
            Some(i + 5)
        } else if bytes[i..].starts_with(b"cmd")
            && (i == 0 || matches!(bytes[i - 1], b'{' | b',' | b' ' | b'\t' | b'\n' | b'\r'))
            && !bytes.get(i + 3).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            Some(i + 3)
        } else {
            None
        };
        if let Some(mut j) = after_key {
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b':') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if let Some(&q) = bytes.get(j)
                    && matches!(q, b'"' | b'\'' | b'`')
                {
                    return Some((q as char, &input[j + 1..]));
                }
            }
        }
        i += 1;
    }
    None
}

pub(crate) fn extract_codex_exec_cmd(input: &str) -> String {
    if let Some((quote, rest)) = find_codex_cmd_literal(input) {
        let mut out = String::new();
        let mut esc = false;
        for ch in rest.chars() {
            if esc {
                match ch {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    '`' => out.push('`'),
                    other => out.push(other),
                }
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == quote {
                break;
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    input.to_string()
}

fn parse_leading_i64(s: &str) -> Option<i64> {
    let digits: String = s
        .trim_start()
        .chars()
        .enumerate()
        .take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && c == '-'))
        .map(|(_, c)| c)
        .collect();
    digits.parse::<i64>().ok()
}

fn scan_chunk_exit_code(chunk: &str) -> Option<i64> {
    let trimmed = chunk.trim();
    if trimmed.starts_with('{')
        && let Ok(JsonValue::Object(obj)) = parse_json(trimmed)
        && (obj.contains_key("exit_code") || obj.contains_key("chunk_id"))
    {
        return obj.get("exit_code").and_then(JsonValue::as_i64);
    }
    let lower = chunk.to_ascii_lowercase();
    let mut found_zero = false;
    for pat in ["exit code: ", "process exited with code "] {
        let mut off = 0usize;
        while let Some(idx) = lower[off..].find(pat) {
            let start = off + idx + pat.len();
            if let Some(code) = parse_leading_i64(&lower[start..]) {
                if code != 0 {
                    return Some(code);
                }
                found_zero = true;
            }
            off = start;
        }
    }
    let mut off = 0usize;
    while let Some(idx) = lower[off..].find("\"exit_code\"") {
        let start = off + idx + "\"exit_code\"".len();
        if let Some(after_colon) = lower[start..].trim_start().strip_prefix(':')
            && let Some(code) = parse_leading_i64(after_colon)
        {
            if code != 0 {
                return Some(code);
            }
            found_zero = true;
        }
        off = start;
    }
    found_zero.then_some(0)
}

pub(crate) fn extract_codex_exit_code(val: Option<&JsonValue>) -> Option<i64> {
    let v = val?;
    if let Some(obj) = v.as_object() {
        return obj.get("exit_code").and_then(JsonValue::as_i64);
    }
    if let Some(s) = v.as_str() {
        return scan_chunk_exit_code(s);
    }
    let mut found_zero = false;
    for item in v.as_array()? {
        let Some(text) = item.as_object().and_then(|o| o.get("text")).and_then(JsonValue::as_str) else {
            continue;
        };
        if let Some(code) = scan_chunk_exit_code(text) {
            if code != 0 {
                return Some(code);
            }
            found_zero = true;
        }
    }
    found_zero.then_some(0)
}

pub(crate) fn extract_codex_output_error(val: Option<&JsonValue>) -> Option<String> {
    let v = val?;
    let text = if let Some(s) = v.as_str() {
        s.to_string()
    } else {
        v.as_array()?
            .iter()
            .filter_map(|x| x.as_object()?.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let nonzero_exit = extract_codex_exit_code(Some(v)).is_some_and(|c| c != 0);
    if nonzero_exit || text.contains("<tool_use_error>") {
        Some(text)
    } else {
        None
    }
}
