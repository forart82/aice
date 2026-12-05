use std::collections::{BTreeMap, BTreeSet};

use aice_governance::JsonValue;

use crate::analyze_transcript::{AnalyzedSessionSummary, TranscriptErrorSample};
use crate::error_log::classify_friction_cause;

#[derive(Default)]
pub(crate) struct RecordEvents {
    pub is_assistant_turn: bool,
    pub message_id: Option<String>,
    pub tools: Vec<String>,
    pub errors: Vec<String>,
}

pub(crate) fn extract_record_events(obj: &BTreeMap<String, JsonValue>) -> RecordEvents {
    let mut ev = RecordEvents::default();
    if obj.get("isApiErrorMessage").and_then(JsonValue::as_bool) == Some(true) {
        if let Some(err) = extract_error_value(obj.get("error")) {
            ev.errors.push(err);
        }
        return ev;
    }
    let msg_obj = obj.get("message").and_then(JsonValue::as_object);
    let top_role = obj.get("role").and_then(JsonValue::as_str);
    let msg_role = msg_obj.and_then(|m| m.get("role")).and_then(JsonValue::as_str);
    let top_type = obj.get("type").and_then(JsonValue::as_str);
    ev.message_id = msg_obj
        .and_then(|m| m.get("id"))
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    ev.is_assistant_turn =
        top_role == Some("assistant") || msg_role == Some("assistant") || top_type == Some("assistant");

    if let Some(tool) = obj.get("tool").and_then(JsonValue::as_str) {
        ev.tools.extend(expand_tool_call(tool, obj.get("input")));
    } else if msg_obj.is_none()
        && let Some(name) = obj.get("name").and_then(JsonValue::as_str)
        && !matches!(top_type, Some("system" | "summary" | "progress" | "metadata"))
    {
        ev.tools.extend(expand_tool_call(name, obj.get("input")));
    }

    if let Some(err) = extract_error_value(obj.get("error")) {
        ev.errors.push(err);
    }

    if let Some(items) = msg_obj.and_then(|m| m.get("content")).and_then(JsonValue::as_array) {
        for item in items {
            let Some(block) = item.as_object() else { continue };
            match block.get("type").and_then(JsonValue::as_str) {
                Some("tool_use") => {
                    if let Some(name) = block.get("name").and_then(JsonValue::as_str) {
                        ev.tools.extend(expand_tool_call(name, block.get("input")));
                    }
                }
                Some("tool_result") => {
                    let text = extract_tool_result_text(block.get("content"));
                    let explicit_err = block.get("is_error").and_then(JsonValue::as_bool) == Some(true);
                    let tagged_err = block.get("is_error").is_none()
                        && text.as_deref().is_some_and(|t| t.contains("<tool_use_error>"));
                    if (explicit_err || tagged_err)
                        && let Some(t) = text
                        && !t.trim().is_empty()
                    {
                        ev.errors.push(t);
                    }
                }
                _ => {}
            }
        }
    }
    ev
}

fn extract_error_value(val: Option<&JsonValue>) -> Option<String> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return (!s.trim().is_empty()).then(|| s.to_string());
    }
    let obj = v.as_object()?;
    for key in ["message", "error", "detail", "type"] {
        if let Some(s) = obj.get(key).and_then(JsonValue::as_str)
            && !s.trim().is_empty()
        {
            return Some(s.to_string());
        }
    }
    None
}

fn expand_tool_call(name: &str, input: Option<&JsonValue>) -> Vec<String> {
    if let Some(rest) = name.strip_prefix("mcp__aice__") {
        return vec![rest.to_string()];
    }
    if name == "Bash"
        && let Some(cmd) = input
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("command"))
            .and_then(JsonValue::as_str)
    {
        let found = classify_bash_commands(cmd);
        if !found.is_empty() {
            return found;
        }
    }
    vec![name.to_string()]
}

fn split_shell_segments(cmd: &str) -> Vec<String> {
    let (mut segs, mut cur) = (Vec::new(), String::new());
    let chars: Vec<char> = cmd.chars().collect();
    let (mut i, mut quote) = (0usize, None::<char>);
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            cur.push(ch);
            if ch == '\\' && q == '"' && i + 1 < chars.len() {
                i += 1;
                cur.push(chars[i]);
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            cur.push(ch);
            i += 1;
        } else if ch == ';' || ch == '|' || ch == '\n'
            || (ch == '&' && chars.get(i + 1) == Some(&'&'))
        {
            if !cur.trim().is_empty() {
                segs.push(std::mem::take(&mut cur));
            }
            i += if (ch == '&' || ch == '|') && chars.get(i + 1) == Some(&ch) { 2 } else { 1 };
        } else {
            cur.push(ch);
            i += 1;
        }
    }
    if !cur.trim().is_empty() {
        segs.push(cur);
    }
    segs
}

fn shell_tokens(seg: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None::<char>);
    let chars: Vec<char> = seg.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == '\\' && q == '"' && i + 1 < chars.len() {
                i += 1;
                cur.push(chars[i]);
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_env_assign(tok: &str) -> bool {
    let Some((k, _)) = tok.split_once('=') else { return false };
    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn classify_bash_commands(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for seg in split_shell_segments(cmd) {
        let toks = shell_tokens(&seg);
        let mut idx = 0;
        while idx < toks.len() && (is_env_assign(&toks[idx]) || toks[idx] == "env") {
            idx += 1;
        }
        let Some(first) = toks.get(idx) else { continue };
        let bin = first.rsplit('/').next().unwrap_or(first);
        if bin == "aice" {
            if let Some(sub) = toks.get(idx + 1).filter(|s| !s.starts_with('-')) {
                let canon = match sub.as_str() {
                    "ctx" | "context" => "read",
                    "grep" => "search",
                    "tree" => "find",
                    "write" => "splice",
                    other => other,
                };
                out.push(format!("aice {canon}"));
            }
        } else if matches!(bin, "cat" | "grep" | "rg" | "sed" | "find") {
            out.push(bin.to_string());
        }
    }
    out
}

fn extract_tool_result_text(content: Option<&JsonValue>) -> Option<String> {
    let val = content?;
    if let Some(s) = val.as_str() {
        return Some(s.to_string());
    }
    let arr = val.as_array()?;
    let mut joined = String::new();
    for item in arr {
        if let Some(t) = item.as_object().and_then(|o| o.get("text")).and_then(JsonValue::as_str) {
            if !joined.is_empty() {
                joined.push('\n');
            }
            joined.push_str(t);
        }
    }
    (!joined.is_empty()).then_some(joined)
}

pub(crate) fn apply_record_events(
    ev: RecordEvents,
    conv_id: &str,
    s: &mut AnalyzedSessionSummary,
    cur_read_streak: &mut usize,
    seen_msg_ids: &mut BTreeSet<String>,
    last_read_msg_id: &mut Option<String>,
) {
    let is_new_msg = match &ev.message_id {
        Some(id) => seen_msg_ids.insert(id.clone()),
        None => true,
    };
    if ev.is_assistant_turn && is_new_msg {
        s.llm_turns += 1;
    }
    let same_turn_as_prev_read =
        ev.message_id.is_some() && ev.message_id == *last_read_msg_id;
    let mut turn_had_read = false;
    let mut turn_had_non_read = false;

    for tool in ev.tools {
        s.tool_calls_total += 1;
        if tool.starts_with("aice_") || tool.starts_with("aice ") {
            *s.aice_subcommands.entry(tool.clone()).or_insert(0) += 1;
            if tool.contains("read") || tool.contains("search") || tool.contains("find") {
                turn_had_read = true;
            } else {
                turn_had_non_read = true;
            }
        } else if matches!(
            tool.as_str(),
            "read_file" | "view_file" | "cat" | "grep" | "rg" | "find" | "Read" | "Grep" | "Glob"
        ) {
            *s.native_file_bypasses.entry(tool).or_insert(0) += 1;
            turn_had_read = true;
        } else if matches!(
            tool.as_str(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "sed"
        ) {
            *s.native_file_bypasses.entry(tool).or_insert(0) += 1;
            turn_had_non_read = true;
        } else {
            turn_had_non_read = true;
        }
    }
    if turn_had_read && !turn_had_non_read {
        if !same_turn_as_prev_read {
            s.read_turns += 1;
            *cur_read_streak += 1;
            if *cur_read_streak > 1 {
                s.extra_read_turns += 1;
            }
            s.max_consecutive_read_streak = s.max_consecutive_read_streak.max(*cur_read_streak);
        }
        *last_read_msg_id = ev.message_id;
    } else if turn_had_non_read {
        *cur_read_streak = 0;
        *last_read_msg_id = None;
    }
    for err in ev.errors {
        s.errors.push(TranscriptErrorSample {
            conversation_id: conv_id.to_string(),
            step: s.total_steps,
            snippet: err.chars().take(240).collect(),
            cause: classify_friction_cause(&err).to_string(),
        });
    }
}
