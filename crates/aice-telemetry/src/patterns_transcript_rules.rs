use std::collections::BTreeSet;

use crate::analyze_transcript_shell::strip_heredoc_bodies;
use crate::patterns_transcript_extract::TranscriptRecordLite;

pub(crate) fn is_error_record(rec: &TranscriptRecordLite) -> bool {
    !rec.error_text.is_empty() || rec.status.eq_ignore_ascii_case("ERROR")
}

pub(crate) fn is_cmd_failure_record(rec: &TranscriptRecordLite) -> bool {
    is_error_record(rec) || rec.exit_code.is_some_and(|c| c != 0)
}

fn is_timeout_diag_line(line: &str) -> bool {
    let t = line.trim();
    let skip = t.is_empty() || t.starts_with("err ") || t.starts_with("match #") || t.starts_with("hint:")
        || t.split_once('│').is_some_and(|(p, _)| !p.is_empty() && p.trim_start_matches('p').bytes().all(|b| b.is_ascii_digit()));
    !skip && (t.contains("timed out") || t.contains("timeout exceeded") || t.contains("timeout after")
        || t.contains("timeout waiting") || t.contains("timeout expired")
        || t.contains("command timeout") || t.contains("execution timeout")
        || t.contains("deadline exceeded") || t.contains("killed after") || t.contains("etimedout")
        || t.contains("exited with code 124") || t.contains("exit code 124") || t.contains("exit code: 124"))
}

pub(crate) fn is_timeout_error_text(lower_out: &str, lower_err: &str) -> bool {
    lower_err.lines().any(is_timeout_diag_line) || lower_out.lines().any(is_timeout_diag_line)
}

pub(crate) fn is_hook_denial_text(lower: &str) -> bool {
    lower.contains("tool call denied by pre-tool hook")
        || lower.contains("hook_blocked")
        || (lower.contains("pre-tool hook") && lower.contains("denied"))
}

pub(crate) fn is_real_hook_denial_record(rec: &TranscriptRecordLite) -> bool {
    if !is_error_record(rec) {
        return false;
    }
    let err_lower = rec.error_text.to_ascii_lowercase();
    if !err_lower.is_empty() && is_hook_denial_text(&err_lower) {
        return true;
    }
    rec.status.eq_ignore_ascii_case("ERROR")
        && is_hook_denial_text(&rec.output_text.to_ascii_lowercase())
}

pub(crate) fn is_client_mcp_error_text(err_lower: &str, inv_is_aice_mcp: bool) -> bool {
    if err_lower.is_empty()
        || is_hook_denial_text(err_lower)
        || err_lower.contains("aice is disabled for this project")
    {
        return false;
    }
    if err_lower.contains("tool aice_read is not enabled")
        || err_lower.contains("tool aice_splice is not enabled")
        || err_lower.contains("is not enabled for server aice")
        || (err_lower.contains("not enabled for server") && err_lower.contains("aice"))
        || (err_lower.contains("server aice") && err_lower.contains("not enabled"))
    {
        return true;
    }
    if inv_is_aice_mcp {
        return err_lower.contains("not enabled") || err_lower.contains("invalid argument")
            || err_lower.contains("schema") || err_lower.contains("missing required")
            || err_lower.contains("tool not found") || err_lower.contains("connection closed")
            || err_lower.contains("transport") || err_lower.contains("call_mcp_tool")
            || err_lower.contains("mcp error");
    }
    false
}

pub(crate) fn session_has_aice_activity(records: &[TranscriptRecordLite]) -> bool {
    for rec in records {
        if rec.calls.iter().any(|c| c.is_aice || c.is_aice_mcp || c.is_aice_cli)
            || rec.invocations.iter().any(|i| i.is_aice || i.is_aice_mcp || i.is_aice_cli)
        {
            return true;
        }
        if is_real_hook_denial_record(rec) {
            return true;
        }
        if is_error_record(rec) {
            let err_l = if !rec.error_text.is_empty() {
                rec.error_text.to_ascii_lowercase()
            } else {
                rec.output_text.to_ascii_lowercase()
            };
            if err_l.contains("aice is disabled for this project")
                || is_client_mcp_error_text(&err_l, false)
            {
                return true;
            }
        }
    }
    false
}

fn split_cmd_segments(cmd: &str) -> Vec<String> {
    let stripped = strip_heredoc_bodies(cmd);
    stripped
        .split(['&', ';', '|', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn seg_first_cmd_and_sub(seg: &str) -> Option<(String, Option<String>, Vec<String>)> {
    let lower = seg.to_ascii_lowercase();
    let mut toks = lower.split_whitespace().skip_while(|t| {
        (t.contains('=') && !t.starts_with('-'))
            || matches!(*t, "env" | "command" | "time" | "nohup")
    });
    let first = toks.next()?;
    let base = first
        .rsplit('/')
        .next()
        .unwrap_or(first)
        .trim_matches(|c| matches!(c, '"' | '\'' | '(' | '{'));
    let rest: Vec<String> = toks.map(str::to_string).collect();
    let sub = rest.iter().find(|t| !t.starts_with('-')).cloned();
    Some((base.to_string(), sub, rest))
}

pub(crate) fn is_help_or_probe_cmd(cmd: &str) -> bool {
    let segs = split_cmd_segments(cmd);
    let mut has_probe = false;
    for seg in &segs {
        let Some((base, sub, rest)) = seg_first_cmd_and_sub(seg) else { continue };
        if base == "aice" {
            let is_help = rest.iter().any(|t| matches!(t.as_str(), "--help" | "-h" | "--version"))
                || sub.as_deref() == Some("help");
            if is_help {
                has_probe = true;
            } else if matches!(
                sub.as_deref(),
                Some("read" | "splice" | "search" | "find" | "outline" | "context" | "verify")
            ) {
                return false;
            }
        } else if ((base == "which" || base == "type") && rest.iter().any(|t| t == "aice"))
            || seg.to_ascii_lowercase().contains("command -v aice")
        {
            has_probe = true;
        }
    }
    has_probe
}

pub(crate) fn has_hallucinated_aice_flag(cmd: &str) -> bool {
    split_cmd_segments(cmd).iter().any(|seg| {
        seg_first_cmd_and_sub(seg).is_some_and(|(base, _, rest)| {
            base == "aice" && rest.iter().any(|tok| {
                let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ')' | '('));
                matches!(t, "--search" | "--start" | "--end" | "--max-lines" | "--no-outline" | "--manifest" | "--range" | "--limit")
                    || t.starts_with("--search=") || t.starts_with("--start=") || t.starts_with("--end=") || t.starts_with("--max-lines=")
            })
        })
    })
}

pub(crate) fn aice_cmd_has_flag(cmd: &str) -> bool {
    split_cmd_segments(cmd).iter().any(|seg| {
        seg_first_cmd_and_sub(seg).is_some_and(|(b, _, r)| b == "aice" && r.iter().any(|t| t.starts_with('-') && t.len() >= 2))
    })
}

pub(crate) fn is_unknown_flag_error_text(lower_out: &str, lower_err: &str) -> bool {
    let check = |s: &str| s.contains("unknown option") || s.contains("unknown subcommand")
        || s.contains("unknown command") || s.contains("unrecognized option") || s.contains("unexpected argument");
    check(lower_out) || check(lower_err)
}

pub(crate) fn count_aice_read_search_segments(cmd: &str) -> usize {
    let mut count = 0usize;
    for seg in split_cmd_segments(cmd) {
        if let Some((base, sub, _)) = seg_first_cmd_and_sub(&seg)
            && base == "aice"
            && matches!(sub.as_deref(), Some("read" | "search" | "find" | "outline" | "context" | "ctx" | "grep" | "tree"))
        {
            count += 1;
        }
    }
    count
}

/// Strict standalone/pure-batch `aice` CLI check for timeout/bg detection:
/// - Excludes `aice gain` / `aice analyze` (legitimately scan full ledgers).
/// - Excludes compound commands containing any non-setup external command (`ls`, `curl`, `cargo`, etc.),
///   while allowing pure-AICE batches separated only by `cd`/`export`/`true`/`echo`/`printf`.
pub(crate) fn is_standalone_aice_cli_cmd(cmd: &str) -> bool {
    let segs = split_cmd_segments(cmd);
    let mut aice_count = 0usize;
    for seg in &segs {
        let Some((base, sub, _)) = seg_first_cmd_and_sub(seg) else { continue };
        if base == "aice" {
            if matches!(
                sub.as_deref(),
                Some("read" | "splice" | "search" | "find" | "outline" | "context" | "status" | "doctor")
            ) {
                aice_count += 1;
            } else {
                return false;
            }
        } else if !matches!(base.as_str(), "cd" | "export" | "true" | "echo" | "printf") {
            return false;
        }
    }
    aice_count >= 1
}

pub(crate) fn extract_task_desc(content: &str) -> Option<&str> {
    content
        .lines()
        .find_map(|l| l.trim().strip_prefix("Task Description:").map(str::trim))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_v2_session_summaries(
    session_id: &str, project_root: &str, project_name: &str, agent: &str, final_ts: u64,
    is_swarm: bool, aice_mcp_calls: usize, aice_cli_calls: usize, native_in_repo_reads: usize,
    last_native_read_ts: u64, max_turn: usize,
    denials: &[(usize, u64, String)], first_cli_step: Option<crate::problems_types::TurnReplayStep>,
    disabled_traps: &[(usize, u64, String, Option<crate::problems_types::TurnReplayStep>, usize)],
    claimed_turns: &mut BTreeSet<usize>,
    out: &mut Vec<crate::patterns::RawProblemEvent>,
) {
    use crate::patterns_transcript_util::raw_pat_ev;
    use crate::problems_types::TurnReplayStep;

    if denials.len() >= 2 {
        let unique_turns: BTreeSet<usize> = denials.iter().map(|(t, _, _)| *t).collect();
        let observed_extra = unique_turns
            .iter()
            .filter(|&&t| t > 0 && t < max_turn && claimed_turns.insert(t))
            .count();
        let replay: Vec<TurnReplayStep> = denials.iter().take(50).map(|(t, _, s)| TurnReplayStep {
            turn: *t, role: "tool".into(), tool: "hook_denied".into(), summary: s.clone(),
            bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        }).collect();
        let last_d_ts = denials.last().map_or(final_ts, |d| d.1);
        out.push(raw_pat_ev(
            "pat:hook_denial_storm", "Pre-tool hook denial storm in session", "hook_denial_storm",
            last_d_ts, project_root, project_name, session_id, "hook_blocked", "transcript", agent,
            0, observed_extra,
            format!("Session {session_id} hit {} pre-tool hook denials across {} turn(s)", denials.len(), unique_turns.len().max(1)),
            replay,
        ));
    }
    if is_swarm && aice_mcp_calls == 0 && !denials.is_empty() && aice_cli_calls > 0 {
        let mut replay = vec![TurnReplayStep {
            turn: denials[0].0, role: "tool".into(), tool: "hook_denied".into(),
            summary: denials[0].2.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        }];
        if let Some(cli_step) = first_cli_step { replay.push(cli_step); }
        let last_d_ts = denials.last().map_or(final_ts, |d| d.1);
        out.push(raw_pat_ev(
            "pat:swarm_no_mcp_cli_fallback", "Swarm/subagent forced from missing MCP onto aice CLI", "swarm_no_mcp_cli_fallback",
            last_d_ts, project_root, project_name, session_id, "cli_fallback", "transcript", agent,
            0, 0,
            format!("Swarm session {session_id} had 0 AICE MCP calls, {} hook denial(s), and {} forced aice CLI fallback call(s)", denials.len(), aice_cli_calls),
            replay,
        ));
    }
    if is_swarm && aice_mcp_calls == 0 && aice_cli_calls == 0 && denials.is_empty()
        && native_in_repo_reads >= 8 && !project_root.is_empty()
    {
        let rp = std::path::Path::new(project_root);
        let explicitly_disabled = rp.is_dir() && !aice_governance::load_config(rp).enabled;
        if !explicitly_disabled {
            let bypass_ts = if last_native_read_ts > 0 { last_native_read_ts } else { final_ts };
            out.push(raw_pat_ev(
                "pat:swarm_silent_native_bypass", "Swarm/subagent silent native bypass (0 AICE calls, >=8 native reads)", "swarm_silent_native_bypass",
                bypass_ts, project_root, project_name, session_id, "read_file", "transcript", agent,
                0, 0,
                format!("Swarm session {session_id} ran 0 AICE calls and {native_in_repo_reads} in-repo native read_file calls (default --hook=off bypass)"),
                Vec::new(),
            ));
        }
    }
    if !disabled_traps.is_empty() {
        let mut replay = Vec::new();
        if let Some(ref call_st) = disabled_traps[0].3 { replay.push(call_st.clone()); }
        replay.push(TurnReplayStep {
            turn: disabled_traps[0].0, role: "tool".into(), tool: "aice_disabled".into(),
            summary: disabled_traps[0].2.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        });
        let trap_turn = disabled_traps[0].0;
        let extra = usize::from(trap_turn > 0 && trap_turn < max_turn && claimed_turns.insert(trap_turn));
        out.push(raw_pat_ev(
            "pat:disabled_project_turn1_trap", "Turn-1 aice_read/aice_splice rejected on disabled project", "disabled_project_turn1_trap",
            disabled_traps[0].1, project_root, project_name, session_id, "aice_read", "transcript", agent,
            0, extra, format!("Turn-1 trap in {session_id}: {} AICE tool call(s) rejected because project has aice.config.json enabled=false", disabled_traps.len()),
            replay,
        ));
    }
}
