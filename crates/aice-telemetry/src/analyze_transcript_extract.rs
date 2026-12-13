use std::collections::{BTreeMap, BTreeSet};

use aice_governance::JsonValue;

use crate::analyze_transcript::{AnalyzedSessionSummary, TranscriptErrorSample};
use crate::analyze_transcript_codex::extract_codex_record;
use crate::analyze_transcript_formats::{extract_agy_record, unwrap_json_str};
use crate::analyze_transcript_shell::{classify_bash_commands_detailed, extract_paths_from_shell_cmd};
use crate::error_log::classify_friction_cause;

#[derive(Default)]
pub(crate) struct RecordEvents {
    pub is_assistant_turn: bool,
    pub message_id: Option<String>,
    pub session_id: Option<String>,
    pub explicit_workspaces: Vec<String>,
    pub workspace_candidates: Vec<String>,
    pub tools: Vec<String>,
    pub hook_routed_aice_calls: usize,
    pub errors: Vec<String>,
}

pub(crate) fn extract_record_events(obj: &BTreeMap<String, JsonValue>) -> RecordEvents {
    if let Some(agy) = extract_agy_record(obj) {
        return agy;
    }
    if let Some(codex) = extract_codex_record(obj) {
        return codex;
    }
    let mut ev = RecordEvents::default();
    for key in ["workspace", "cwd", "projectRoot", "project_root"] {
        if let Some(ws) = obj.get(key).and_then(JsonValue::as_str) {
            ev.explicit_workspaces.push(ws.to_string());
        }
    }
    if let Some(sid) = obj.get("sessionId").and_then(JsonValue::as_str) {
        ev.session_id = Some(sid.to_string());
    }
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
        collect_input_paths(obj.get("input"), &mut ev.workspace_candidates);
        let (tools, hr) = expand_tool_call_detailed(tool, obj.get("input"));
        ev.tools.extend(tools);
        ev.hook_routed_aice_calls += hr;
    } else if msg_obj.is_none()
        && let Some(name) = obj.get("name").and_then(JsonValue::as_str)
        && !matches!(top_type, Some("system" | "summary" | "progress" | "metadata"))
    {
        collect_input_paths(obj.get("input"), &mut ev.workspace_candidates);
        let (tools, hr) = expand_tool_call_detailed(name, obj.get("input"));
        ev.tools.extend(tools);
        ev.hook_routed_aice_calls += hr;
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
                        collect_input_paths(block.get("input"), &mut ev.workspace_candidates);
                        let (tools, hr) = expand_tool_call_detailed(name, block.get("input"));
                        ev.tools.extend(tools);
                        ev.hook_routed_aice_calls += hr;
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

fn collect_input_paths(input: Option<&JsonValue>, out: &mut Vec<String>) {
    let Some(obj) = input.and_then(JsonValue::as_object) else { return };
    for key in ["file_path", "path", "Path", "cwd", "workdir", "TargetFile", "DirectoryPath"] {
        if let Some(s) = obj.get(key).and_then(JsonValue::as_str) {
            let u = unwrap_json_str(s);
            if u.starts_with('/') {
                out.push(u);
            }
        }
    }
    if let Some(cmd) = obj.get("command").or_else(|| obj.get("CommandLine")).and_then(JsonValue::as_str) {
        out.extend(extract_paths_from_shell_cmd(cmd));
    }
}

pub(crate) fn extract_error_value(val: Option<&JsonValue>) -> Option<String> {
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

pub(crate) fn expand_tool_call(name: &str, input: Option<&JsonValue>) -> Vec<String> {
    expand_tool_call_detailed(name, input).0
}

pub(crate) fn expand_tool_call_detailed(
    name: &str,
    input: Option<&JsonValue>,
) -> (Vec<String>, usize) {
    if let Some(rest) = name.strip_prefix("mcp__aice__") {
        return (vec![rest.to_string()], 0);
    }
    if name.starts_with("mcp__") {
        return (vec![name.to_string()], 0);
    }
    if matches!(name, "Bash" | "bash")
        && let Some(cmd) = input
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("command").or_else(|| m.get("cmd")))
            .and_then(JsonValue::as_str)
    {
        let found = classify_bash_commands_detailed(cmd);
        if !found.is_empty() {
            let hr = found.iter().filter(|(_, h)| *h).count();
            let tools = found.into_iter().map(|(t, _)| t).collect();
            return (tools, hr);
        }
    }
    (vec![name.to_string()], 0)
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
    let same_turn_as_prev_read = ev.message_id.is_some() && ev.message_id == *last_read_msg_id;
    let mut turn_had_read = false;
    let mut turn_had_non_read = false;

    s.hook_routed_calls += ev.hook_routed_aice_calls;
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
            "read_file"
                | "view_file"
                | "view_file_outline"
                | "view_code_item"
                | "read_many_files"
                | "grep_search"
                | "find_by_name"
                | "list_dir"
                | "list_directory"
                | "search_file_content"
                | "cat"
                | "head"
                | "tail"
                | "nl"
                | "awk"
                | "grep"
                | "rg"
                | "find"
                | "Read"
                | "Grep"
                | "Glob"
                | "LS"
        ) {
            *s.native_file_bypasses.entry(tool).or_insert(0) += 1;
            turn_had_read = true;
        } else if matches!(
            tool.as_str(),
            "Edit"
                | "Write"
                | "MultiEdit"
                | "NotebookEdit"
                | "sed"
                | "replace_file_content"
                | "multi_replace_file_content"
                | "write_to_file"
                | "write_file"
                | "edit_file"
                | "replace"
                | "sed_file"
                | "apply_patch"
                | "patch"
                | "tee"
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
