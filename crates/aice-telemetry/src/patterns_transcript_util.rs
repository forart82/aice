use std::collections::BTreeMap;

use aice_governance::JsonValue;

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_formats::{arg_str, unwrap_json_str};
use crate::analyze_transcript_shell::{
    classify_bash_commands_detailed, extract_paths_from_shell_cmd, has_aice_cli_command,
    strip_heredoc_bodies,
};
use crate::analyze_transcript_shell_lex::split_segments;
use crate::patterns::is_sentinel_path;
use crate::patterns_transcript_rules::is_standalone_aice_cli_cmd;
pub(crate) use crate::patterns_transcript_args::{
    extract_active_ws_into, extract_content_str, extract_line_range, is_test_command,
    parse_lines_param, parse_maybe_json_obj, parse_usize_arg, path_has_outline_suffix, raw_pat_ev,
    strip_selector_suffix,
};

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
    pub expected_step_index: Option<u64>,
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
    pub is_search_or_find: bool,
    pub is_test_cmd: bool,
    pub is_native_read: bool,
    pub targets: Vec<String>,
    pub line_range: Option<(usize, usize)>,
    pub symbol: Option<String>,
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
        expected_step_index: None,
    }
}

pub(crate) fn invocation_from_shell(
    cmd: &str,
    fallback: &str,
    pushed: &[TurnToolCall],
    input_tokens: usize,
) -> PendingInvocation {
    let has_core_aice = pushed.iter().any(|c| c.is_aice && (c.is_read || c.is_write));
    let is_aice = has_core_aice && is_standalone_aice_cli_cmd(cmd);
    let is_aice_cli = is_aice || pushed.iter().any(|c| c.is_aice_cli);
    let targets: Vec<String> = pushed.iter().flat_map(|c| c.targets.iter().cloned()).take(6).collect();
    PendingInvocation {
        tool_name: fallback.to_string(),
        raw_cmd: cmd.chars().take(2_048).collect(),
        is_aice,
        is_aice_mcp: false,
        is_aice_cli,
        targets,
        summary: cmd.chars().take(1_024).collect(),
        input_tokens,
        expected_step_index: None,
    }
}

pub(crate) fn pop_matching_invocation(
    pending: &mut std::collections::VecDeque<(usize, PendingInvocation)>,
    step_index: Option<u64>,
) -> Option<(usize, PendingInvocation)> {
    if let Some(si) = step_index
        && let Some(pos) = pending.iter().position(|(_, inv)| inv.expected_step_index == Some(si))
    {
        return pending.remove(pos);
    }
    pending.pop_front()
}

pub(crate) fn extract_spill_step_index(s: &str) -> Option<u64> {
    let norm = s.replace('\\', "/").to_ascii_lowercase();
    let mut rest = norm.as_str();
    while let Some(idx) = rest.find("steps/") {
        let after = &rest[idx + "steps/".len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && after[digits..].starts_with("/output.txt")
            && let Ok(n) = after[..digits].parse::<u64>()
        {
            return Some(n);
        }
        rest = after;
    }
    None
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
        (Some((a1, b1)), Some((a2, b2))) => {
            b1 < a2
                || b2 < a1
                || ((a1, b1) != (a2, b2) && ((b1 == a2 && a1 < b2) || (b2 == a1 && a2 < b1)))
        }
        _ => false,
    }
}

pub(crate) fn selectors_disjoint(
    r1: Option<(usize, usize)>,
    s1: Option<&str>,
    r2: Option<(usize, usize)>,
    s2: Option<&str>,
) -> bool {
    if ranges_disjoint(r1, r2) {
        return true;
    }
    if let (Some(a), Some(b)) = (s1, s2)
        && !a.eq_ignore_ascii_case(b)
    {
        return true;
    }
    (s1.is_some() && r2.is_some()) || (r1.is_some() && s2.is_some())
}

/// Binds extracted shell paths strictly per command segment so compound commands like
/// `bash -n foo.sh && awk '{...}' /proc/swaps` never smear `foo.sh` onto `awk`.
pub(crate) fn push_shell_calls(cmd: &str, fallback: &str, out: &mut Vec<TurnToolCall>) {
    let stripped = strip_heredoc_bodies(cmd);
    let is_test = is_test_command(cmd);
    let raw_cmd: String = cmd.chars().take(2_048).collect();
    let mut emitted_any = false;

    for seg in split_segments(&stripped) {
        let seg_txt = seg.text.trim();
        if seg_txt.is_empty() { continue; }
        let found = classify_bash_commands_detailed(seg_txt);
        if found.is_empty() { continue; }
        let seg_paths = extract_paths_from_shell_cmd(seg_txt);
        let seg_has_outline = seg_txt.contains("--outline")
            || seg_paths.iter().any(|p| path_has_outline_suffix(p));
        let seg_range = extract_line_range(seg_txt);
        let targets: Vec<String> = seg_paths.iter().take(4).map(|p| strip_selector_suffix(p)).collect();

        for (tool, _) in found {
            let is_aice = tool.starts_with("aice_") || tool.starts_with("aice ");
            let is_native_read = matches!(tool.as_str(), "cat" | "head" | "tail" | "nl" | "awk" | "grep" | "rg");
            let is_search_or_find = matches!(tool.as_str(), "aice search" | "aice find" | "find" | "grep" | "rg");
            let is_read = is_native_read || (is_aice && (tool.contains("read") || tool.contains("search") || tool.contains("find") || tool.contains("outline") || tool.contains("context")));
            let is_write = is_aice && (tool.contains("splice") || tool.contains("write"));
            out.push(TurnToolCall {
                tool_name: tool, is_aice: is_aice && (is_read || is_write), is_aice_mcp: false, is_aice_cli: is_aice,
                is_read, is_write, is_outline: seg_has_outline, is_search_or_find,
                is_test_cmd: is_test, is_native_read,
                targets: if is_search_or_find { Vec::new() } else { targets.clone() },
                line_range: seg_range, symbol: None,
                raw_summary: seg_txt.chars().take(1_024).collect(),
                raw_cmd: if !emitted_any { raw_cmd.clone() } else { String::new() },
            });
            emitted_any = true;
        }
    }

    if !emitted_any {
        let is_aice_cli = has_aice_cli_command(cmd);
        out.push(TurnToolCall {
            tool_name: fallback.to_string(), is_aice: false, is_aice_cli,
            is_test_cmd: is_test, raw_summary: cmd.chars().take(1_024).collect(), raw_cmd,
            ..TurnToolCall::default()
        });
    }
}

pub(crate) fn build_tool_call(name: &str, args: Option<&BTreeMap<String, JsonValue>>) -> TurnToolCall {
    let (mut targets, mut is_outline, mut line_range, mut symbol, mut is_search_or_find) =
        (Vec::new(), false, None, None, false);
    if let Some(a) = args {
        for key in ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "filePath"] {
            if let Some(raw) = a.get(key).and_then(JsonValue::as_str) {
                let u = unwrap_json_str(raw);
                if path_has_outline_suffix(&u) { is_outline = true; }
                line_range = line_range.or_else(|| extract_line_range(&u));
                targets.push(strip_selector_suffix(&u));
            }
        }
        if let Some(arr) = a.get("paths").and_then(JsonValue::as_array) {
            for item in arr.iter().take(6) {
                if let Some(raw) = item.as_str() {
                    let u = unwrap_json_str(raw);
                    if path_has_outline_suffix(&u) { is_outline = true; }
                    line_range = line_range.or_else(|| extract_line_range(&u));
                    targets.push(strip_selector_suffix(&u));
                }
            }
        }
        if let Some(lines_s) = arg_str(a, &["lines", "Lines"]) {
            line_range = line_range.or_else(|| parse_lines_param(&lines_s));
        }
        if line_range.is_none()
            && let (Some(sl), Some(el)) = (
                parse_usize_arg(a, &["StartLine", "start_line", "startLine"]),
                parse_usize_arg(a, &["EndLine", "end_line", "endLine"]),
            )
        {
            line_range = Some((sl, el));
        }
        if let Some(sym) = arg_str(a, &["symbol", "Symbol"]) && !sym.trim().is_empty() {
            if sym.trim().eq_ignore_ascii_case("outline") { is_outline = true; } else { symbol = Some(sym.trim().to_string()); }
        }
        if a.get("outline").and_then(JsonValue::as_bool) == Some(true) { is_outline = true; }
        if arg_str(a, &["search", "glob"]).is_some_and(|s| !s.trim().is_empty()) { is_search_or_find = true; }
    }
    let is_aice = name.starts_with("aice_") || name.starts_with("aice ");
    let is_aice_mcp = name.starts_with("aice_");
    let is_native_read = matches!(name, "read_file" | "view_file" | "Read" | "Grep" | "grep_search" | "search_file_content");
    if matches!(name, "Grep" | "grep_search" | "search_file_content") { is_search_or_find = true; }
    let is_read = is_native_read || (is_aice && (name.contains("read") || name.contains("search")));
    let is_write = matches!(name, "aice_splice" | "edit_file" | "write_file" | "replace_file_content" | "Edit" | "Write");
    let summary = targets.first().map_or_else(|| name.to_string(), |f| format!("{name}({f})"));
    TurnToolCall {
        tool_name: name.to_string(), is_aice, is_aice_mcp, is_aice_cli: false, is_read, is_write,
        is_outline, is_search_or_find, is_test_cmd: false, is_native_read, targets, line_range,
        symbol, raw_summary: summary, raw_cmd: String::new(),
    }
}
