use std::collections::BTreeMap;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_formats::{arg_str, unwrap_json_str};
use crate::analyze_transcript_shell::{classify_bash_commands_detailed, extract_paths_from_shell_cmd};
use crate::patterns::{RawProblemEvent, is_sentinel_path};
use crate::problems_types::{ProblemKind, ProblemOccurrence, TurnReplayStep};

#[derive(Debug, Clone, Default)]
pub(crate) struct PendingInvocation {
    pub tool_name: String,
    pub raw_cmd: String,
    pub is_aice: bool,
    pub is_aice_mcp: bool,
    pub is_aice_cli: bool,
    pub targets: Vec<String>,
    pub summary: String,
    pub input_tokens: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TurnToolCall {
    pub tool_name: String,
    pub is_aice: bool,
    pub is_aice_mcp: bool,
    pub is_aice_cli: bool,
    pub is_read: bool,
    pub is_write: bool,
    pub is_outline: bool,
    pub is_test_cmd: bool,
    pub is_native_read: bool,
    pub targets: Vec<String>,
    pub line_range: Option<(usize, usize)>,
    pub raw_summary: String,
    pub raw_cmd: String,
}

pub(crate) fn invocation_from_call(call: &TurnToolCall, input_tokens: usize) -> PendingInvocation {
    PendingInvocation {
        tool_name: call.tool_name.clone(),
        raw_cmd: call.raw_cmd.clone(),
        is_aice: call.is_aice,
        is_aice_mcp: call.is_aice_mcp,
        is_aice_cli: call.is_aice_cli,
        targets: call.targets.clone(),
        summary: call.raw_summary.clone(),
        input_tokens,
    }
}

pub(crate) fn invocation_from_shell(
    cmd: &str,
    fallback: &str,
    pushed: &[TurnToolCall],
    input_tokens: usize,
) -> PendingInvocation {
    let is_aice = pushed.iter().any(|c| c.is_aice || c.is_aice_cli);
    let targets: Vec<String> = pushed.iter().flat_map(|c| c.targets.iter().cloned()).take(6).collect();
    PendingInvocation {
        tool_name: fallback.to_string(),
        raw_cmd: cmd.chars().take(300).collect(),
        is_aice,
        is_aice_mcp: false,
        is_aice_cli: is_aice,
        targets,
        summary: cmd.chars().take(160).collect(),
        input_tokens,
    }
}

pub(crate) fn is_intentional_outside_read(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    norm.contains("/.gemini/")
        || norm.contains("/brain/")
        || norm.ends_with("/SKILL.md")
        || norm.contains("/.claude/")
        || norm.contains("/.codex/")
        || norm.contains("/artifacts/")
}

pub(crate) fn norm_target_key(raw: &str) -> String {
    normalize_path_str(raw)
}

pub(crate) fn targets_match(a: &str, b: &str) -> bool {
    let na = norm_target_key(a);
    let nb = norm_target_key(b);
    if na.is_empty() || nb.is_empty() || is_sentinel_path(&na) || is_sentinel_path(&nb) {
        return false;
    }
    na == nb || na.ends_with(&format!("/{nb}")) || nb.ends_with(&format!("/{na}"))
}

pub(crate) fn ranges_disjoint(r1: Option<(usize, usize)>, r2: Option<(usize, usize)>) -> bool {
    match (r1, r2) {
        (Some((a1, b1)), Some((a2, b2))) => b1 < a2 || b2 < a1,
        _ => false,
    }
}

pub(crate) fn push_shell_calls(cmd: &str, fallback: &str, out: &mut Vec<TurnToolCall>) {
    let found = classify_bash_commands_detailed(cmd);
    let is_test = is_test_command(cmd);
    let raw_cmd: String = cmd.chars().take(300).collect();
    if found.is_empty() {
        let lower = cmd.to_ascii_lowercase();
        let is_aice_cli = lower.contains("aice ") && !lower.contains("which aice");
        out.push(TurnToolCall {
            tool_name: fallback.to_string(),
            is_aice: is_aice_cli,
            is_aice_cli,
            is_test_cmd: is_test,
            raw_summary: cmd.chars().take(140).collect(),
            raw_cmd,
            ..TurnToolCall::default()
        });
        return;
    }
    let paths = extract_paths_from_shell_cmd(cmd);
    for (idx, (tool, _)) in found.into_iter().enumerate() {
        let is_aice = tool.starts_with("aice_") || tool.starts_with("aice ");
        let is_native_read = matches!(tool.as_str(), "cat" | "head" | "tail" | "nl" | "awk" | "grep" | "rg");
        let is_read = is_native_read || (is_aice && (tool.contains("read") || tool.contains("search") || tool.contains("find")));
        let is_write = is_aice && (tool.contains("splice") || tool.contains("write"));
        out.push(TurnToolCall {
            tool_name: tool,
            is_aice,
            is_aice_mcp: false,
            is_aice_cli: is_aice,
            is_read,
            is_write,
            is_outline: cmd.contains("--outline"),
            is_test_cmd: is_test,
            is_native_read,
            targets: paths.iter().take(4).map(|p| strip_selector_suffix(p)).collect(),
            line_range: extract_line_range(cmd),
            raw_summary: cmd.chars().take(140).collect(),
            raw_cmd: if idx == 0 { raw_cmd.clone() } else { String::new() },
        });
    }
}

pub(crate) fn build_tool_call(name: &str, args: Option<&BTreeMap<String, JsonValue>>) -> TurnToolCall {
    let mut targets = Vec::new();
    let mut is_outline = false;
    let mut line_range = None;
    if let Some(a) = args {
        for key in ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "filePath"] {
            if let Some(raw) = a.get(key).and_then(JsonValue::as_str) {
                let u = unwrap_json_str(raw);
                line_range = line_range.or_else(|| extract_line_range(&u));
                targets.push(strip_selector_suffix(&u));
            }
        }
        if let Some(arr) = a.get("paths").and_then(JsonValue::as_array) {
            for item in arr.iter().take(6) {
                if let Some(raw) = item.as_str() {
                    let u = unwrap_json_str(raw);
                    line_range = line_range.or_else(|| extract_line_range(&u));
                    targets.push(strip_selector_suffix(&u));
                }
            }
        }
        is_outline = a.get("outline").and_then(JsonValue::as_bool) == Some(true)
            || arg_str(a, &["symbol"]).is_some_and(|s| s.eq_ignore_ascii_case("outline"));
    }
    let is_aice = name.starts_with("aice_") || name.starts_with("aice ");
    let is_aice_mcp = name.starts_with("aice_");
    let is_native_read = matches!(name, "read_file" | "view_file" | "Read" | "Grep" | "grep_search" | "search_file_content");
    let is_read = is_native_read || (is_aice && (name.contains("read") || name.contains("search")));
    let is_write = matches!(name, "aice_splice" | "edit_file" | "write_file" | "replace_file_content" | "Edit" | "Write");
    let summary = targets.first().map_or_else(|| name.to_string(), |f| format!("{name}({f})"));
    TurnToolCall { tool_name: name.to_string(), is_aice, is_aice_mcp, is_aice_cli: false, is_read, is_write, is_outline, is_test_cmd: false, is_native_read, targets, line_range, raw_summary: summary, raw_cmd: String::new() }
}

fn is_test_command(cmd: &str) -> bool {
    let l = cmd.to_ascii_lowercase();
    l.contains("cargo test") || l.contains("pytest") || l.contains("npm test") || l.contains("vitest") || l.contains("aice verify") || l.contains("go test")
}

fn strip_selector_suffix(s: &str) -> String {
    if let Some((base, tail)) = s.rsplit_once(':')
        && !base.is_empty()
        && (tail.starts_with('L')
            || tail.eq_ignore_ascii_case("outline")
            || tail.eq_ignore_ascii_case("imports")
            || tail.chars().next().is_some_and(|c| c.is_ascii_digit()))
    {
        return base.to_string();
    }
    s.to_string()
}

fn extract_line_range(s: &str) -> Option<(usize, usize)> {
    let idx = s.find(":L")?;
    let (a, b) = s[idx + 2..].split_once("-L")?;
    let start = a.parse::<usize>().ok()?;
    let end: String = b.chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((start, end.parse::<usize>().ok()?))
}

pub(crate) fn parse_maybe_json_obj(val: &JsonValue) -> Option<BTreeMap<String, JsonValue>> {
    if let Some(o) = val.as_object() { return Some(o.clone()); }
    parse_json(&unwrap_json_str(val.as_str()?)).ok()?.as_object().cloned()
}

pub(crate) fn extract_content_str(val: Option<&JsonValue>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.as_str() { return s.to_string(); }
    if let Some(arr) = v.as_array() {
        return arr.iter().filter_map(|x| x.as_object()?.get("text")?.as_str()).collect::<Vec<_>>().join("\n");
    }
    String::new()
}

pub(crate) fn extract_active_ws_into(content: &str, out: &mut Vec<String>) {
    let mut in_aw = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with("Active Workspaces:") { in_aw = true; continue; }
        if in_aw {
            if let Some(p) = t.strip_prefix("- ") {
                if p.trim().starts_with('/') { out.push(p.trim().to_string()); }
            } else if !t.is_empty() { in_aw = false; }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn raw_pat_ev(
    fp: &str, title: &str, cat: &str, ts: u64, root: &str, name: &str, file: &str, op: &str,
    surface: &str, agent: &str, wasted: usize, extra_turns: usize, msg: String, replay: Vec<TurnReplayStep>,
) -> RawProblemEvent {
    RawProblemEvent {
        fingerprint: fp.to_string(),
        title: title.to_string(),
        category: cat.to_string(),
        kind: ProblemKind::SilentPattern,
        occurrence: ProblemOccurrence {
            timestamp_ms: ts, project_root: root.to_string(), project_name: name.to_string(),
            file_path: file.to_string(), operation: op.to_string(), surface: surface.to_string(),
            agent: agent.to_string(), aice_version: None, wasted_tokens: wasted, extra_turns,
            message: msg, turn_replay: replay,
        },
    }
}
