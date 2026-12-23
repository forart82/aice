use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_formats::unwrap_json_str;
use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_extract::TranscriptRecordLite;
use crate::patterns_transcript_util::is_intentional_outside_read;
use crate::problems_types::{ProblemKind, ProblemOccurrence, TurnReplayStep};

pub(crate) fn infer_project_root(records: &[TranscriptRecordLite]) -> String {
    for r in records {
        for cand in &r.workspace_candidates {
            if !cand.starts_with('/') || is_intentional_outside_read(cand) { continue; }
            let norm = normalize_path_str(cand);
            let parts: Vec<&str> = norm.split('/').collect();
            if parts.len() < 4 { continue; }
            let top = parts[1];
            if matches!(top, "api" | "v1" | "v2" | "v3" | "http" | "https" | "ws" | "wss" | "assets" | "static")
                && !Path::new(&format!("/{top}")).exists()
            {
                continue;
            }
            if Path::new(&norm).exists() {
                let pr = aice_governance::find_project_root(Path::new(&norm));
                let prs = normalize_path_str(&pr.display().to_string());
                let p_parts: Vec<&str> = prs.split('/').collect();
                if p_parts.len() >= 4
                    && !(p_parts.len() == 4 && matches!(p_parts[1], "home" | "Users") && matches!(p_parts[3], "dev" | "projects" | "repos" | "src" | "work" | "workspace" | "code" | "git"))
                {
                    return prs;
                }
            }
            let take_n = if parts.len() >= 5
                && matches!(parts[1], "home" | "Users")
                && matches!(parts[3], "dev" | "projects" | "repos" | "src" | "work" | "workspace" | "code" | "git")
            { 5 } else { 4 };
            return parts[..take_n].join("/");
        }
    }
    String::new()
}

pub(crate) fn count_session_turns(records: &[TranscriptRecordLite]) -> usize {
    let mut seen = BTreeSet::new();
    let mut n = 0usize;
    for r in records {
        if r.is_assistant_turn && r.message_id.as_ref().is_none_or(|id| seen.insert(id.clone())) {
            n += 1;
        }
    }
    n
}

pub(crate) fn is_test_command(cmd: &str) -> bool {
    let l = cmd.to_ascii_lowercase();
    l.contains("cargo test")
        || l.contains("pytest")
        || l.contains("npm test")
        || l.contains("vitest")
        || l.contains("aice verify")
        || l.contains("go test")
}

pub(crate) fn path_has_outline_suffix(s: &str) -> bool {
    s.trim()
        .rsplit_once(':')
        .is_some_and(|(_, tail)| tail.eq_ignore_ascii_case("outline"))
}

pub(crate) fn strip_selector_suffix(s: &str) -> String {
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

pub(crate) fn parse_lines_param(raw: &str) -> Option<(usize, usize)> {
    let clean = raw.trim().trim_start_matches(['L', 'l']);
    let (a, b) = clean
        .split_once("-L")
        .or_else(|| clean.split_once("-l"))
        .or_else(|| clean.split_once(".."))
        .or_else(|| clean.split_once('-'))?;
    let start = a.trim().parse::<usize>().ok()?;
    let end: String = b.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((start, end.parse::<usize>().ok()?))
}

pub(crate) fn parse_usize_arg(args: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Option<usize> {
    for k in keys {
        match args.get(*k) {
            Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => return Some(*n as usize),
            Some(JsonValue::String(s)) => {
                if let Ok(v) = unwrap_json_str(s).trim().parse::<usize>() {
                    return Some(v);
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn extract_line_range(s: &str) -> Option<(usize, usize)> {
    if let Some(idx) = s.find(":L") {
        let tail = &s[idx + 2..];
        let (a, b) = tail.split_once("-L").or_else(|| tail.split_once('-'))?;
        let start = a.parse::<usize>().ok()?;
        let end: String = b.chars().take_while(|c| c.is_ascii_digit()).collect();
        return Some((start, end.parse::<usize>().ok()?));
    }
    if let Some((_, tail)) = s.rsplit_once(':')
        && tail.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return parse_lines_param(tail);
    }
    None
}

pub(crate) fn parse_maybe_json_obj(val: &JsonValue) -> Option<BTreeMap<String, JsonValue>> {
    if let Some(o) = val.as_object() {
        return Some(o.clone());
    }
    parse_json(&unwrap_json_str(val.as_str()?)).ok()?.as_object().cloned()
}

pub(crate) fn extract_content_str(val: Option<&JsonValue>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_object()?.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

pub(crate) fn extract_active_ws_into(content: &str, out: &mut Vec<String>) {
    let mut in_aw = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with("Active Workspaces:") {
            in_aw = true;
            continue;
        }
        if in_aw {
            if let Some(p) = t.strip_prefix("- ") {
                if p.trim().starts_with('/') {
                    out.push(p.trim().to_string());
                }
            } else if !t.is_empty() {
                in_aw = false;
            }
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

/// Parses AICE inline-cap continuation cursors like `next: SPEC.md:L35-L100` -> `("SPEC.md", 35)`.
pub(crate) fn extract_next_cursors(output: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let lower = output.to_ascii_lowercase();
    let mut start = 0usize;
    while let Some(pos) = lower[start..].find("next:") {
        let abs = start + pos + 5;
        let tail = output[abs..].trim_start();
        let tok: &str = tail
            .split(|c: char| c.is_whitespace() || matches!(c, ']' | ',' | ';' | ')' | '\'' | '"'))
            .find(|s| !s.is_empty())
            .unwrap_or("");
        if let Some((s_line, _)) = extract_line_range(tok) && s_line > 1 {
            let file_only = strip_selector_suffix(tok);
            if !file_only.is_empty() {
                out.push((file_only, s_line));
            }
        }
        start = abs;
    }
    out
}

/// Returns true when a cache drop turn is a transient 1-turn upstream provider cache-shard blip
/// whose immediately following assistant turn restores cache within 60s (ignoring `[board]` nudges).
/// On AICE MCP turns (`prev_turn_had_aice_mcp`), only full `cache == 0` shard blips are suppressed
/// so real MCP partial prefix-mutation invalidations remain strictly detected.
pub(crate) fn is_transient_provider_cache_blip(
    records: &[TranscriptRecordLite],
    idx: usize,
    cur_ts: u64,
    prev_turn_total: usize,
    prev_cache: usize,
    prev_turn_had_aice_mcp: bool,
) -> bool {
    let cur = &records[idx];
    if prev_turn_total == 0 {
        return false;
    }
    if prev_turn_had_aice_mcp && cur.cache_read_tokens != 0 {
        return false;
    }
    if cur.cache_read_tokens.saturating_mul(100) >= prev_turn_total.saturating_mul(75) {
        return false;
    }
    if cur.cache_read_tokens > 0 && prev_cache > 0 && cur.cache_read_tokens >= prev_cache {
        return false;
    }
    let cur_total = cur.input_tokens + cur.cache_read_tokens;
    for next in &records[idx + 1..] {
        if next.is_user_or_system_reset {
            return false;
        }
        if !next.is_assistant_turn {
            continue;
        }
        if cur.message_id.is_some() && next.message_id == cur.message_id {
            continue;
        }
        let denom = next.input_tokens + next.cache_read_tokens;
        if denom == 0 {
            continue;
        }
        let gap_ok = cur_ts == 0
            || next.timestamp_ms == 0
            || (next.timestamp_ms >= cur_ts && next.timestamp_ms - cur_ts <= 60_000);
        let restored_prev = next.cache_read_tokens.saturating_mul(100) >= prev_turn_total.saturating_mul(80);
        let restored_cur = cur.cache_read_tokens == 0
            || next.cache_read_tokens.saturating_mul(100) >= cur_total.saturating_mul(75);
        let healthy_hit = next.cache_read_tokens.saturating_mul(100) >= denom.saturating_mul(75);
        return gap_ok && restored_prev && restored_cur && healthy_hit;
    }
    false
}

pub(crate) fn is_swarm_coord_only_turn(rec: &TranscriptRecordLite) -> bool {
    !rec.calls.is_empty()
        && rec.calls.iter().all(|c| {
            matches!(
                c.tool_name.as_str(),
                "read_board" | "swarm_wait" | "post_message" | "swarm"
            )
        })
}

pub(crate) fn is_core_aice_call(call: &crate::patterns_transcript_util::TurnToolCall) -> bool {
    call.is_aice && (call.is_aice_mcp || call.is_read || call.is_write)
}

pub(crate) fn mega_line_has_signal(raw: &str) -> bool {
    raw.contains("\"tool_calls\"")
        || raw.contains("\"tool_use\"")
        || raw.contains("\"tool_result\"")
        || raw.contains("\"function_call\"")
        || raw.contains("\"PLANNER_RESPONSE\"")
        || raw.contains("\"GENERIC\"")
        || raw.contains("\"USER_INPUT\"")
        || raw.contains("\"SYSTEM_MESSAGE\"")
        || raw.contains("\"session_meta\"")
        || raw.contains("\"event_msg\"")
        || raw.contains("\"usage\"")
        || raw.contains("\"error\"")
        || raw.contains("aice")
        || raw.contains("AICE")
}
