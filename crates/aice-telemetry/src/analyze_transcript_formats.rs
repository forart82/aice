use std::collections::BTreeMap;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript_extract::{RecordEvents, expand_tool_call, extract_error_value};
use crate::analyze_transcript_shell::{classify_bash_commands_detailed, extract_paths_from_shell_cmd};

pub(crate) fn unwrap_json_str(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        if let Ok(JsonValue::String(inner)) = parse_json(s) {
            return inner.trim().to_string();
        }
        return s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\n", "\n")
            .replace("\\\\", "\\")
            .trim()
            .to_string();
    }
    s.to_string()
}

pub(crate) fn arg_str(args: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = args.get(*k).and_then(JsonValue::as_str) {
            let u = unwrap_json_str(s);
            if !u.is_empty() {
                return Some(u);
            }
        }
    }
    None
}

pub(crate) fn collect_arg_paths(args: &BTreeMap<String, JsonValue>, out: &mut Vec<String>) {
    for key in [
        "Path", "path", "TargetFile", "target_file", "DirectoryPath", "dir_path", "dirpath",
        "directory_path", "SearchPath", "SearchDirectory", "search_directory", "TargetDirectory",
        "target_directory", "AbsolutePath", "Cwd", "cwd", "workdir", "filePath", "file_path",
    ] {
        if let Some(s) = args.get(key).and_then(JsonValue::as_str) {
            let u = unwrap_json_str(s);
            if u.starts_with('/') {
                out.push(u);
            }
        }
    }
    for key in ["paths", "files", "file_paths"] {
        if let Some(arr) = args.get(key).and_then(JsonValue::as_array) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let u = unwrap_json_str(s);
                    if u.starts_with('/') {
                        out.push(u);
                    }
                }
            }
        }
    }
}

fn collect_stringified_args(val: Option<&JsonValue>, out: &mut Vec<String>) {
    let Some(v) = val else { return };
    if let Some(obj) = v.as_object() {
        collect_arg_paths(obj, out);
    } else if let Some(raw) = v.as_str() {
        let u = unwrap_json_str(raw);
        if let Ok(JsonValue::Object(obj)) = parse_json(&u) {
            collect_arg_paths(&obj, out);
        }
    }
}

fn extract_active_workspaces(content: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut in_aw = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with("Active Workspaces:") {
            in_aw = true;
            let rest = t.trim_start_matches("Active Workspaces:").trim();
            if rest.starts_with('/') {
                out.push(rest.to_string());
            }
            continue;
        }
        if in_aw {
            if let Some(path) = t.strip_prefix("- ") {
                let p = path.trim();
                if p.starts_with('/') {
                    out.push(p.to_string());
                }
            } else if !t.is_empty() {
                in_aw = false;
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

pub(crate) fn extract_agy_record(obj: &BTreeMap<String, JsonValue>) -> Option<RecordEvents> {
    let rtype = obj.get("type").and_then(JsonValue::as_str)?;
    if !matches!(rtype, "PLANNER_RESPONSE" | "USER_INPUT" | "SYSTEM_MESSAGE" | "GENERIC") {
        return None;
    }
    let mut ev = RecordEvents::default();
    if let Some(content) = obj.get("content").and_then(JsonValue::as_str) {
        if let Some(aw) = extract_active_workspaces(content) {
            ev.explicit_workspaces.extend(aw);
        }
        if rtype == "USER_INPUT" || rtype == "SYSTEM_MESSAGE" {
            ev.workspace_candidates.extend(extract_paths_from_shell_cmd(content));
        }
        if rtype == "GENERIC" {
            let status = obj.get("status").and_then(JsonValue::as_str).unwrap_or("");
            let exit_code = obj.get("exit_code").or_else(|| obj.get("exitCode")).and_then(JsonValue::as_i64);
            if status == "ERROR" {
                if let Some(err) = extract_error_value(obj.get("error")) {
                    ev.errors.push(err);
                } else if !content.trim().is_empty() {
                    ev.errors.push(content.trim().to_string());
                }
            } else if status == "DONE" && exit_code.is_some_and(|c| c != 0) {
                let snippet = content
                    .split_once("Command output:\n")
                    .map(|(_, body)| body.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| content.trim());
                if !snippet.is_empty() {
                    ev.errors.push(snippet.to_string());
                }
            }
        }
    } else if rtype == "GENERIC"
        && obj.get("status").and_then(JsonValue::as_str) == Some("ERROR")
        && let Some(err) = extract_error_value(obj.get("error"))
    {
        ev.errors.push(err);
    }
    if rtype != "PLANNER_RESPONSE" {
        return Some(ev);
    }
    ev.is_assistant_turn = true;
    if let Some(step) = obj.get("step_index").and_then(JsonValue::as_u64) {
        ev.message_id = Some(format!("agy_step_{step}"));
    }
    if let Some(calls) = obj.get("tool_calls").and_then(JsonValue::as_array) {
        for call in calls {
            let Some(cobj) = call.as_object() else { continue };
            let Some(name) = cobj.get("name").and_then(JsonValue::as_str) else { continue };
            let args = cobj.get("args").and_then(JsonValue::as_object);
            if let Some(a) = args {
                collect_arg_paths(a, &mut ev.workspace_candidates);
            }
            if name == "call_mcp_tool" {
                let server = args.and_then(|a| arg_str(a, &["ServerName", "serverName"])).unwrap_or_default();
                let tool = args.and_then(|a| arg_str(a, &["ToolName", "toolName"])).unwrap_or_default();
                if let Some(a) = args {
                    collect_stringified_args(a.get("Arguments").or_else(|| a.get("arguments")), &mut ev.workspace_candidates);
                }
                if !tool.is_empty() {
                    if server.eq_ignore_ascii_case("aice") {
                        ev.tools.push(tool);
                    } else if !server.is_empty() {
                        ev.tools.push(format!("mcp__{server}__{tool}"));
                    } else {
                        ev.tools.push(tool);
                    }
                }
            } else if name == "run_command" {
                let cmd = args.and_then(|a| arg_str(a, &["CommandLine", "command", "cmd"])).unwrap_or_default();
                ev.workspace_candidates.extend(extract_paths_from_shell_cmd(&cmd));
                let found = classify_bash_commands_detailed(&cmd);
                if found.is_empty() {
                    ev.tools.push(name.to_string());
                } else {
                    for (t, hr) in found {
                        if hr {
                            ev.hook_routed_aice_calls += 1;
                        }
                        ev.tools.push(t);
                    }
                }
            } else {
                ev.tools.extend(expand_tool_call(name, cobj.get("args")));
            }
        }
    }
    Some(ev)
}
