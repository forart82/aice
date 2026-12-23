use std::collections::BTreeMap;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript_formats::{arg_str, collect_arg_paths};
use crate::analyze_transcript_shell::extract_paths_from_shell_cmd;
pub(crate) use crate::patterns_transcript_util::{PendingInvocation, TurnToolCall};
use crate::patterns_transcript_res::clip_output_preserving_signals;
use crate::patterns_transcript_util::{
    build_tool_call, extract_active_ws_into, extract_content_str, invocation_from_call, invocation_from_shell, parse_maybe_json_obj, push_shell_calls,
};
use crate::time_hash::parse_iso_to_epoch_ms;

#[derive(Debug, Clone, Default)]
pub(crate) struct TranscriptRecordLite {
    pub step_index: Option<u64>,
    pub timestamp_ms: u64,
    pub is_assistant_turn: bool,
    pub is_user_or_system_reset: bool,
    pub message_id: Option<String>,
    pub input_tokens: usize,
    pub cache_read_tokens: usize,
    pub output_tokens: usize,
    pub calls: Vec<TurnToolCall>,
    pub invocations: Vec<PendingInvocation>,
    pub is_tool_result: bool,
    pub status: String,
    pub exit_code: Option<i64>,
    pub created_ms: Option<u64>,
    pub completed_ms: Option<u64>,
    pub output_bytes: usize,
    pub output_text: String,
    pub error_text: String,
    pub is_swarm_marker: bool,
    pub duration_secs: Option<u64>,
    pub explicit_workspaces: Vec<String>,
    pub workspace_candidates: Vec<String>,
    pub session_id: Option<String>,
    pub agent: &'static str,
}

pub(crate) fn extract_turn_record(obj: &BTreeMap<String, JsonValue>) -> TranscriptRecordLite {
    let mut rec = TranscriptRecordLite {
        timestamp_ms: extract_ts_ms(obj),
        agent: "transcript",
        ..TranscriptRecordLite::default()
    };
    if let Some(sid) = obj.get("sessionId").and_then(JsonValue::as_str) {
        rec.session_id = Some(sid.to_string());
    }
    for key in ["workspace", "cwd", "projectRoot", "project_root"] {
        if let Some(ws) = obj.get(key).and_then(JsonValue::as_str) {
            rec.explicit_workspaces.push(ws.to_string());
        }
    }
    if let Some(rtype) = obj.get("type").and_then(JsonValue::as_str) {
        if matches!(rtype, "PLANNER_RESPONSE" | "GENERIC" | "USER_INPUT" | "SYSTEM_MESSAGE") {
            rec.agent = "antigravity";
            extract_agy_lite(rtype, obj, &mut rec);
            return rec;
        }
        if matches!(rtype, "response_item" | "session_meta" | "event_msg") {
            rec.agent = "codex";
            extract_codex_lite(rtype, obj, &mut rec);
            return rec;
        }
    }
    rec.agent = "claude-code";
    extract_claude_lite(obj, &mut rec);
    rec
}

fn extract_ts_ms(obj: &BTreeMap<String, JsonValue>) -> u64 {
    for key in ["timestamp", "created_at", "ts", "time", "t"] {
        match obj.get(key) {
            Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => {
                let v = *n as u64;
                return if v > 0 && v < 10_000_000_000 { v * 1000 } else { v };
            }
            Some(JsonValue::String(s)) => if let Some(ms) = parse_iso_to_epoch_ms(s) { return ms; },
            _ => {}
        }
    }
    0
}

fn read_usage(obj: &BTreeMap<String, JsonValue>, rec: &mut TranscriptRecordLite) {
    let u = obj.get("usage").and_then(JsonValue::as_object).unwrap_or(obj);
    let in_t = u.get("input_tokens").and_then(JsonValue::as_u64).unwrap_or(0) as usize;
    let cache_t = u.get("cache_read_tokens").or_else(|| u.get("cache_read_input_tokens")).and_then(JsonValue::as_u64).unwrap_or(0) as usize;
    let out_t = u.get("output_tokens").and_then(JsonValue::as_u64).unwrap_or(0) as usize;
    if in_t > 0 || cache_t > 0 || out_t > 0 {
        rec.input_tokens = in_t;
        rec.cache_read_tokens = cache_t;
        rec.output_tokens = out_t;
    }
}

fn extract_error_field(val: Option<&JsonValue>) -> String {
    match val {
        Some(JsonValue::String(s)) => s.chars().take(4_096).collect(),
        Some(JsonValue::Object(m)) => m.get("message").and_then(JsonValue::as_str).map(|s| s.chars().take(4_096).collect()).unwrap_or_default(),
        _ => String::new(),
    }
}

fn parse_step_timestamps(content: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let (mut created, mut completed) = (None, None);
    for line in content.lines().take(6) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Created At:") {
            created = parse_iso_to_epoch_ms(rest.trim());
        } else if let Some(rest) = t.strip_prefix("Completed At:") {
            completed = parse_iso_to_epoch_ms(rest.trim());
        }
    }
    let dur = match (created, completed) {
        (Some(a), Some(b)) if b >= a => Some((b - a) / 1000),
        _ => None,
    };
    (created, completed, dur)
}

fn has_swarm_text_marker(content: &str) -> bool {
    let l = content.to_ascii_lowercase();
    l.contains("<swarm_worker>")
        || l.contains("one agent in a swarm")
        || l.contains("recorded on the board as #")
        || l.contains("you are a subagent")
}

fn extract_agy_lite(rtype: &str, obj: &BTreeMap<String, JsonValue>, rec: &mut TranscriptRecordLite) {
    rec.step_index = obj.get("step_index").and_then(JsonValue::as_u64);
    if let Some(st) = obj.get("status").and_then(JsonValue::as_str) {
        rec.status = st.to_string();
    }
    rec.exit_code = obj.get("exit_code").or_else(|| obj.get("exitCode")).and_then(JsonValue::as_i64);
    let err_s = extract_error_field(obj.get("error"));
    if !err_s.is_empty() {
        rec.error_text = err_s;
    }
    if rtype == "GENERIC" {
        rec.is_tool_result = true;
    }
    if let Some(content) = obj.get("content").and_then(JsonValue::as_str) {
        if rtype == "GENERIC" {
            rec.output_bytes = content.len();
            rec.output_text = clip_output_preserving_signals(content);
            let (cr, comp, dur) = parse_step_timestamps(content);
            rec.created_ms = cr;
            rec.completed_ms = comp;
            rec.duration_secs = dur;
        } else if matches!(rtype, "USER_INPUT" | "SYSTEM_MESSAGE") {
            if !(rtype == "SYSTEM_MESSAGE" && content.contains("[board]")) { rec.is_user_or_system_reset = true; }
            extract_active_ws_into(content, &mut rec.explicit_workspaces);
            if has_swarm_text_marker(content) {
                rec.is_swarm_marker = true;
            }
        }
    } else if matches!(rtype, "USER_INPUT" | "SYSTEM_MESSAGE") {
        rec.is_user_or_system_reset = true;
    }
    read_usage(obj, rec);
    if rtype != "PLANNER_RESPONSE" { return; }
    rec.is_assistant_turn = true;
    if let Some(step) = rec.step_index {
        rec.message_id = Some(format!("agy_{step}"));
    }
    let Some(calls) = obj.get("tool_calls").and_then(JsonValue::as_array) else { return };
    for (call_idx, c) in calls.iter().enumerate() {
        let Some(cobj) = c.as_object() else { continue };
        let Some(name) = cobj.get("name").and_then(JsonValue::as_str) else { continue };
        let exp_step = rec.step_index.map(|s| s + 1 + call_idx as u64);
        if matches!(name, "read_board" | "post_message" | "swarm_wait" | "swarm") {
            rec.is_swarm_marker = true;
        }
        let args = cobj.get("args").and_then(JsonValue::as_object);
        if let Some(a) = args { collect_arg_paths(a, &mut rec.workspace_candidates); }
        if name == "call_mcp_tool" {
            let server = args.and_then(|a| arg_str(a, &["ServerName", "serverName"])).unwrap_or_default();
            let tool = args.and_then(|a| arg_str(a, &["ToolName", "toolName"])).unwrap_or_default();
            let parsed_obj = args
                .and_then(|a| a.get("Arguments").or_else(|| a.get("arguments")))
                .and_then(parse_maybe_json_obj);
            if let Some(ref po) = parsed_obj { collect_arg_paths(po, &mut rec.workspace_candidates); }
            let eff = if server.eq_ignore_ascii_case("aice") { tool } else { format!("mcp__{server}__{tool}") };
            let tc = build_tool_call(&eff, parsed_obj.as_ref().or(args));
            let mut inv = invocation_from_call(&tc, rec.input_tokens);
            inv.expected_step_index = exp_step;
            rec.invocations.push(inv);
            rec.calls.push(tc);
        } else if name == "run_command" {
            let cmd = args.and_then(|a| arg_str(a, &["CommandLine", "command", "cmd"])).unwrap_or_default();
            rec.workspace_candidates.extend(extract_paths_from_shell_cmd(&cmd));
            let before = rec.calls.len();
            push_shell_calls(&cmd, name, &mut rec.calls);
            let mut inv = invocation_from_shell(&cmd, name, &rec.calls[before..], rec.input_tokens);
            inv.expected_step_index = exp_step;
            rec.invocations.push(inv);
        } else {
            let tc = build_tool_call(name, args);
            let mut inv = invocation_from_call(&tc, rec.input_tokens);
            inv.expected_step_index = exp_step;
            rec.invocations.push(inv);
            rec.calls.push(tc);
        }
    }
}

fn extract_claude_lite(obj: &BTreeMap<String, JsonValue>, rec: &mut TranscriptRecordLite) {
    let msg = obj.get("message").and_then(JsonValue::as_object);
    if let Some(m) = msg {
        read_usage(m, rec);
        rec.message_id = m.get("id").and_then(JsonValue::as_str).map(str::to_string);
    } else {
        read_usage(obj, rec);
    }
    let role = obj.get("role").or_else(|| msg.and_then(|m| m.get("role"))).and_then(JsonValue::as_str);
    rec.is_assistant_turn = role == Some("assistant") || obj.get("type").and_then(JsonValue::as_str) == Some("assistant");
    let mut has_tool_result = false;
    if let Some(items) = msg.and_then(|m| m.get("content")).and_then(JsonValue::as_array) {
        for item in items {
            let Some(b) = item.as_object() else { continue };
            match b.get("type").and_then(JsonValue::as_str) {
                Some("tool_use") => {
                    let Some(name) = b.get("name").and_then(JsonValue::as_str) else { continue };
                    let inp = b.get("input").and_then(JsonValue::as_object);
                    if let Some(i) = inp { collect_arg_paths(i, &mut rec.workspace_candidates); }
                    if matches!(name, "Bash" | "bash") {
                        let cmd = inp.and_then(|i| arg_str(i, &["command", "cmd"])).unwrap_or_default();
                        let before = rec.calls.len();
                        push_shell_calls(&cmd, name, &mut rec.calls);
                        rec.invocations.push(invocation_from_shell(&cmd, name, &rec.calls[before..], rec.input_tokens));
                    } else {
                        let tc = build_tool_call(name.strip_prefix("mcp__aice__").unwrap_or(name), inp);
                        rec.invocations.push(invocation_from_call(&tc, rec.input_tokens));
                        rec.calls.push(tc);
                    }
                }
                Some("tool_result") => {
                    has_tool_result = true;
                    rec.is_tool_result = true;
                    let txt = extract_content_str(b.get("content"));
                    if b.get("is_error").and_then(JsonValue::as_bool) == Some(true) && rec.error_text.is_empty() {
                        rec.status = "ERROR".to_string();
                        rec.error_text = txt.chars().take(4_096).collect();
                    }
                    if txt.len() > rec.output_bytes {
                        rec.output_bytes = txt.len();
                        rec.output_text = clip_output_preserving_signals(&txt);
                    }
                }
                _ => {}
            }
        }
    }
    if role == Some("user") && !has_tool_result {
        rec.is_user_or_system_reset = true;
    }
}

fn extract_codex_lite(rtype: &str, obj: &BTreeMap<String, JsonValue>, rec: &mut TranscriptRecordLite) {
    let Some(p) = obj.get("payload").and_then(JsonValue::as_object) else { return };
    if rtype == "session_meta" {
        if let Some(cwd) = p.get("cwd").and_then(JsonValue::as_str) { rec.explicit_workspaces.push(cwd.to_string()); }
        if let Some(id) = p.get("id").and_then(JsonValue::as_str) { rec.session_id = Some(id.to_string()); }
        return;
    }
    if rtype == "event_msg" {
        if let Some(last) = p.get("info").and_then(JsonValue::as_object).and_then(|i| i.get("last_token_usage")).and_then(JsonValue::as_object) {
            read_usage(last, rec);
        }
        return;
    }
    match p.get("type").and_then(JsonValue::as_str).unwrap_or("") {
        "function_call" => {
            rec.is_assistant_turn = true;
            let name = p.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let args_val = p.get("arguments").and_then(JsonValue::as_str).and_then(|s| parse_json(s).ok());
            let aobj = args_val.as_ref().and_then(JsonValue::as_object);
            if matches!(name, "exec_command" | "shell_command" | "shell") {
                let cmd = aobj.and_then(|m| arg_str(m, &["cmd", "command"])).unwrap_or_default();
                let before = rec.calls.len();
                push_shell_calls(&cmd, name, &mut rec.calls);
                rec.invocations.push(invocation_from_shell(&cmd, name, &rec.calls[before..], rec.input_tokens));
            } else if !name.is_empty() {
                let tc = build_tool_call(name, aobj);
                rec.invocations.push(invocation_from_call(&tc, rec.input_tokens));
                rec.calls.push(tc);
            }
        }
        "function_call_output" | "custom_tool_call_output" => {
            rec.is_tool_result = true;
            let txt = extract_content_str(p.get("output"));
            rec.output_bytes = txt.len();
            rec.output_text = clip_output_preserving_signals(&txt);
        }
        _ => {}
    }
}
