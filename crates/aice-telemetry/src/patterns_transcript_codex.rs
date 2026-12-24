use std::collections::BTreeMap;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript_codex::{
    extract_apply_patch_paths, extract_codex_exec_cmd, extract_codex_exit_code,
    extract_codex_output_error,
};
use crate::analyze_transcript_formats::{arg_str, collect_arg_paths};
use crate::analyze_transcript_shell::extract_paths_from_shell_cmd;
use crate::patterns_transcript_extract::TranscriptRecordLite;
use crate::patterns_transcript_reads::extract_output_file_sections;
use crate::patterns_transcript_res::clip_output_preserving_signals;
use crate::patterns_transcript_util::{
    build_tool_call, extract_content_str, invocation_from_call, invocation_from_shell,
    push_shell_calls,
};

fn read_codex_usage(obj: &BTreeMap<String, JsonValue>, rec: &mut TranscriptRecordLite) {
    let in_t = obj.get("input_tokens").and_then(JsonValue::as_u64).unwrap_or(0) as usize;
    let cache_t = obj
        .get("cache_read_tokens")
        .or_else(|| obj.get("cache_read_input_tokens"))
        .or_else(|| obj.get("cached_input_tokens"))
        .and_then(JsonValue::as_u64)
        .unwrap_or(0) as usize;
    let out_t = obj.get("output_tokens").and_then(JsonValue::as_u64).unwrap_or(0) as usize;
    if in_t > 0 || cache_t > 0 || out_t > 0 {
        rec.input_tokens = in_t;
        rec.cache_read_tokens = cache_t;
        rec.output_tokens = out_t;
    }
}

pub(crate) fn extract_codex_lite(
    rtype: &str,
    obj: &BTreeMap<String, JsonValue>,
    rec: &mut TranscriptRecordLite,
) {
    let Some(p) = obj.get("payload").and_then(JsonValue::as_object) else { return };
    if rtype == "session_meta" {
        if let Some(cwd) = p.get("cwd").and_then(JsonValue::as_str) {
            rec.explicit_workspaces.push(cwd.to_string());
        }
        if let Some(id) = p.get("id").and_then(JsonValue::as_str) {
            rec.session_id = Some(id.to_string());
        }
        return;
    }
    if rtype == "event_msg" {
        if let Some(last) = p
            .get("info")
            .and_then(JsonValue::as_object)
            .and_then(|i| i.get("last_token_usage"))
            .and_then(JsonValue::as_object)
        {
            read_codex_usage(last, rec);
        }
        return;
    }
    let inv_idx = rec.invocations.len();
    match p.get("type").and_then(JsonValue::as_str).unwrap_or("") {
        "function_call" => {
            rec.is_assistant_turn = true;
            let name = p.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let args_raw = p.get("arguments").and_then(JsonValue::as_str).unwrap_or("");
            let args_val = parse_json(args_raw).ok();
            let aobj = args_val.as_ref().and_then(JsonValue::as_object);
            if let Some(a) = aobj {
                collect_arg_paths(a, &mut rec.workspace_candidates);
                for k in ["patch", "input", "raw"] {
                    if let Some(pv) = a.get(k).and_then(JsonValue::as_str) {
                        extract_apply_patch_paths(pv, &mut rec.workspace_candidates);
                    }
                }
            } else if name == "apply_patch" || name == "patch" {
                extract_apply_patch_paths(args_raw, &mut rec.workspace_candidates);
            }
            if matches!(name, "exec_command" | "shell_command" | "shell") {
                let cmd = aobj.and_then(|m| arg_str(m, &["cmd", "command"])).unwrap_or_default();
                rec.workspace_candidates.extend(extract_paths_from_shell_cmd(&cmd));
                let before = rec.calls.len();
                push_shell_calls(&cmd, name, &mut rec.calls);
                for c in &mut rec.calls[before..] {
                    c.inv_idx = inv_idx;
                }
                let mut inv = invocation_from_shell(&cmd, name, &rec.calls[before..], rec.input_tokens);
                inv.inv_idx = inv_idx;
                rec.invocations.push(inv);
            } else if !name.is_empty() {
                let mut tc = build_tool_call(name, aobj);
                tc.inv_idx = inv_idx;
                let mut inv = invocation_from_call(&tc, rec.input_tokens);
                inv.inv_idx = inv_idx;
                rec.invocations.push(inv);
                rec.calls.push(tc);
            }
        }
        "custom_tool_call" => {
            rec.is_assistant_turn = true;
            let name = p.get("name").and_then(JsonValue::as_str).unwrap_or("");
            let input_str = p.get("input").and_then(JsonValue::as_str).unwrap_or("");
            rec.workspace_candidates.extend(extract_paths_from_shell_cmd(input_str));
            extract_apply_patch_paths(input_str, &mut rec.workspace_candidates);
            if matches!(name, "exec" | "exec_command" | "shell_command" | "shell") {
                let cmd = extract_codex_exec_cmd(input_str);
                let before = rec.calls.len();
                push_shell_calls(&cmd, name, &mut rec.calls);
                for c in &mut rec.calls[before..] {
                    c.inv_idx = inv_idx;
                }
                let mut inv = invocation_from_shell(&cmd, name, &rec.calls[before..], rec.input_tokens);
                inv.inv_idx = inv_idx;
                rec.invocations.push(inv);
            } else if !name.is_empty() {
                let parsed = parse_json(input_str).ok();
                let mut tc = build_tool_call(name, parsed.as_ref().and_then(JsonValue::as_object));
                if matches!(name, "apply_patch" | "patch") {
                    tc.is_write = true;
                    extract_apply_patch_paths(input_str, &mut tc.targets);
                }
                tc.inv_idx = inv_idx;
                let mut inv = invocation_from_call(&tc, rec.input_tokens);
                inv.inv_idx = inv_idx;
                rec.invocations.push(inv);
                rec.calls.push(tc);
            }
        }
        "function_call_output" | "custom_tool_call_output" => {
            rec.is_tool_result = true;
            let out_val = p.get("output");
            let txt = extract_content_str(out_val);
            rec.output_bytes = txt.len();
            rec.file_sections = extract_output_file_sections(&txt);
            rec.output_text = clip_output_preserving_signals(&txt);
            rec.exit_code = extract_codex_exit_code(out_val);
            if let Some(err) = extract_codex_output_error(out_val) {
                rec.status = "ERROR".to_string();
                rec.error_text = err.chars().take(4_096).collect();
            }
        }
        _ => {}
    }
}
