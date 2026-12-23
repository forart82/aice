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
use crate::patterns_transcript_res::{extract_cli_lines_flag, extract_splice_heredoc_targets};
use crate::patterns_transcript_rules::is_standalone_aice_cli_cmd;
pub(crate) use crate::patterns_transcript_args::{
    extract_active_ws_into, extract_content_str, extract_line_range, is_test_command,
    parse_lines_param, parse_maybe_json_obj, parse_usize_arg, path_has_outline_suffix, raw_pat_ev,
    strip_selector_suffix,
};

#[derive(Debug, Clone, Default)]
pub(crate) struct PendingInvocation {
    pub tool_name: String, pub raw_cmd: String,
    pub is_aice: bool, pub is_aice_mcp: bool, pub is_aice_cli: bool, pub is_outline: bool,
    pub is_standalone_aice: bool, pub is_write: bool, pub inv_idx: usize,
    pub targets: Vec<String>, pub target_outlines: Vec<bool>,
    pub summary: String, pub input_tokens: usize, pub expected_step_index: Option<u64>,
}

impl PendingInvocation {
    pub(crate) fn target_is_outline(&self, idx: usize) -> bool {
        self.is_outline || self.target_outlines.get(idx).copied().unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TurnToolCall {
    pub tool_name: String, pub inv_idx: usize,
    pub is_aice: bool, pub is_aice_mcp: bool, pub is_aice_cli: bool,
    pub is_read: bool, pub is_write: bool, pub is_outline: bool,
    pub is_search_or_find: bool, pub is_test_cmd: bool, pub is_native_read: bool,
    pub targets: Vec<String>,
    pub target_ranges: Vec<Option<(usize, usize)>>,
    pub target_outlines: Vec<bool>,
    pub line_range: Option<(usize, usize)>,
    pub symbol: Option<String>,
    pub raw_summary: String, pub raw_cmd: String,
}

impl TurnToolCall {
    pub(crate) fn target_range(&self, idx: usize) -> Option<(usize, usize)> {
        self.target_ranges
            .get(idx)
            .copied()
            .flatten()
            .or_else(|| self.target_ranges.is_empty().then_some(self.line_range).flatten())
    }

    pub(crate) fn target_is_outline(&self, idx: usize) -> bool {
        self.target_outlines.get(idx).copied().unwrap_or(self.is_outline)
    }
}

pub(crate) fn invocation_from_call(call: &TurnToolCall, input_tokens: usize) -> PendingInvocation {
    PendingInvocation {
        tool_name: call.tool_name.clone(), raw_cmd: call.raw_cmd.clone(),
        is_aice: call.is_aice, is_aice_mcp: call.is_aice_mcp, is_aice_cli: call.is_aice_cli,
        is_outline: call.is_outline, is_standalone_aice: false, is_write: call.is_write,
        inv_idx: call.inv_idx, targets: call.targets.clone(),
        target_outlines: call.target_outlines.clone(), summary: call.raw_summary.clone(),
        input_tokens, expected_step_index: None,
    }
}

pub(crate) fn invocation_from_shell(
    cmd: &str, fallback: &str, pushed: &[TurnToolCall], input_tokens: usize,
) -> PendingInvocation {
    let stripped = strip_heredoc_bodies(cmd);
    let is_standalone_aice = is_standalone_aice_cli_cmd(&stripped);
    let has_core_aice = pushed.iter().any(|c| c.is_aice && (c.is_read || c.is_write));
    let is_aice = has_core_aice && is_standalone_aice;
    let is_aice_cli = is_aice || pushed.iter().any(|c| c.is_aice_cli);
    let is_write = pushed.iter().any(|c| c.is_write);
    let pairs: Vec<(String, bool)> = pushed
        .iter()
        .flat_map(|c| c.targets.iter().enumerate().map(|(i, t)| (t.clone(), c.target_is_outline(i))))
        .take(6)
        .collect();
    let targets: Vec<String> = pairs.iter().map(|(t, _)| t.clone()).collect();
    let target_outlines: Vec<bool> = pairs.iter().map(|(_, o)| *o).collect();
    let is_outline = !target_outlines.is_empty() && target_outlines.iter().all(|&o| o);
    PendingInvocation {
        tool_name: fallback.to_string(), raw_cmd: stripped.chars().take(2_048).collect(),
        is_aice, is_aice_mcp: false, is_aice_cli, is_outline, is_standalone_aice, is_write,
        inv_idx: 0, targets, target_outlines,
        summary: stripped.chars().take(1_024).collect(), input_tokens, expected_step_index: None,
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
    let (Some((a1, b1)), Some((a2, b2))) = (r1, r2) else { return false };
    if b1 < a2 || b2 < a1 { return true; }
    if (a2 >= a1 && b2 <= b1) || (a1 >= a2 && b1 <= b2) { return false; }
    let ov = b1.min(b2).saturating_sub(a1.max(a2)) + 1;
    let (len1, len2) = (b1.saturating_sub(a1) + 1, b2.saturating_sub(a2) + 1);
    ov == 1 || (ov <= 10 && ov.saturating_mul(2) < len1 && ov.saturating_mul(2) < len2)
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
    let heredoc_targets = extract_splice_heredoc_targets(cmd);
    let stripped = strip_heredoc_bodies(cmd);
    let is_test = is_test_command(&stripped);
    let raw_cmd: String = stripped.chars().take(2_048).collect();
    let mut emitted_any = false;

    for seg in split_segments(&stripped) {
        let seg_txt = seg.text.trim();
        if seg_txt.is_empty() { continue; }
        let found = classify_bash_commands_detailed(seg_txt);
        if found.is_empty() { continue; }
        let seg_paths = extract_paths_from_shell_cmd(seg_txt);
        let seg_flag_outline = seg_txt.split_whitespace().any(|t| t == "--outline");
        let seg_flag_range = extract_cli_lines_flag(seg_txt);
        let (mut targets, mut t_ranges, mut t_outlines) = (Vec::new(), Vec::new(), Vec::new());
        for p in seg_paths.iter().take(6) {
            let o = seg_flag_outline || path_has_outline_suffix(p);
            let r = extract_line_range(p).or(if o { None } else { seg_flag_range });
            targets.push(strip_selector_suffix(p));
            t_ranges.push(r);
            t_outlines.push(o);
        }
        let seg_range = t_ranges.iter().copied().flatten().next().or(seg_flag_range);
        let seg_outline = if t_outlines.is_empty() { seg_flag_outline } else { t_outlines.iter().all(|&o| o) };

        for (tool, _) in found {
            let is_aice = tool.starts_with("aice_") || tool.starts_with("aice ");
            let is_native_read = matches!(tool.as_str(), "cat" | "head" | "tail" | "nl" | "awk" | "grep" | "rg");
            let is_search_or_find = matches!(tool.as_str(), "aice search" | "aice find" | "find" | "grep" | "rg");
            let is_read = is_native_read || (is_aice && (tool.contains("read") || tool.contains("search") || tool.contains("find") || tool.contains("outline") || tool.contains("context")));
            let is_write = is_aice && (tool.contains("splice") || tool.contains("write"));
            let (mut call_targets, mut call_ranges, mut call_outlines) = if is_search_or_find {
                (Vec::new(), Vec::new(), Vec::new())
            } else {
                (targets.clone(), t_ranges.clone(), t_outlines.clone())
            };
            if is_aice && is_write {
                for ht in &heredoc_targets {
                    if !call_targets.iter().any(|t| targets_match(t, ht)) {
                        call_targets.push(ht.clone());
                        call_ranges.push(None);
                        call_outlines.push(false);
                    }
                }
            }
            out.push(TurnToolCall {
                tool_name: tool, inv_idx: 0, is_aice: is_aice && (is_read || is_write), is_aice_mcp: false, is_aice_cli: is_aice,
                is_read, is_write, is_outline: seg_outline, is_search_or_find, is_test_cmd: is_test, is_native_read,
                targets: call_targets, target_ranges: call_ranges, target_outlines: call_outlines,
                line_range: seg_range, symbol: None, raw_summary: seg_txt.chars().take(1_024).collect(),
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
    let (mut raw_items, mut call_outline, mut call_range, mut symbol, mut is_search_or_find) =
        (Vec::new(), false, None, None, false);
    if let Some(a) = args {
        for key in ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "filePath"] {
            if let Some(raw) = a.get(key).and_then(JsonValue::as_str) { raw_items.push(unwrap_json_str(raw)); }
        }
        if let Some(arr) = a.get("paths").and_then(JsonValue::as_array) {
            for item in arr.iter().take(6) {
                if let Some(raw) = item.as_str() { raw_items.push(unwrap_json_str(raw)); }
            }
        }
        if let Some(lines_s) = arg_str(a, &["lines", "Lines"]) { call_range = call_range.or_else(|| parse_lines_param(&lines_s)); }
        if call_range.is_none()
            && let (Some(sl), Some(el)) = (
                parse_usize_arg(a, &["StartLine", "start_line", "startLine"]),
                parse_usize_arg(a, &["EndLine", "end_line", "endLine"]),
            )
        {
            call_range = Some((sl, el));
        }
        if let Some(sym) = arg_str(a, &["symbol", "Symbol"]) && !sym.trim().is_empty() {
            if sym.trim().eq_ignore_ascii_case("outline") { call_outline = true; } else { symbol = Some(sym.trim().to_string()); }
        }
        if a.get("outline").and_then(JsonValue::as_bool) == Some(true) { call_outline = true; }
        if arg_str(a, &["search", "glob"]).is_some_and(|s| !s.trim().is_empty()) { is_search_or_find = true; }
    }
    let (mut targets, mut target_ranges, mut target_outlines) = (Vec::new(), Vec::new(), Vec::new());
    for u in &raw_items {
        let o = call_outline || path_has_outline_suffix(u);
        let r = extract_line_range(u).or(if o { None } else { call_range });
        targets.push(strip_selector_suffix(u));
        target_ranges.push(r);
        target_outlines.push(o);
    }
    let is_outline = call_outline || (!target_outlines.is_empty() && target_outlines.iter().all(|&o| o));
    let line_range = target_ranges.iter().copied().flatten().next().or(call_range);
    let is_aice = name.starts_with("aice_") || name.starts_with("aice ");
    let is_aice_mcp = name.starts_with("aice_");
    let is_native_read = matches!(name, "read_file" | "view_file" | "Read" | "Grep" | "grep_search" | "search_file_content");
    if matches!(name, "Grep" | "grep_search" | "search_file_content") { is_search_or_find = true; }
    let is_read = is_native_read || (is_aice && (name.contains("read") || name.contains("search")));
    let is_write = matches!(name, "aice_splice" | "edit_file" | "write_file" | "replace_file_content" | "Edit" | "Write");
    let summary = targets.first().map_or_else(|| name.to_string(), |f| format!("{name}({f})"));
    TurnToolCall {
        tool_name: name.to_string(), inv_idx: 0, is_aice, is_aice_mcp, is_aice_cli: false, is_read, is_write,
        is_outline, is_search_or_find, is_test_cmd: false, is_native_read, targets, target_ranges,
        target_outlines, line_range, symbol, raw_summary: summary, raw_cmd: String::new(),
    }
}
