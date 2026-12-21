use std::collections::BTreeSet;

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_extract::TranscriptRecordLite;
use crate::patterns_transcript_util::raw_pat_ev;
use crate::problems_types::TurnReplayStep;

const CLI_TIMEOUT_SECS: u64 = 5;

fn is_hook_denial_text(lower: &str) -> bool {
    lower.contains("tool call denied by pre-tool hook")
        || lower.contains("hook_blocked")
        || (lower.contains("pre-tool hook") && lower.contains("denied"))
}

fn is_help_or_probe_cmd(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    let has_probe = lower.contains("which aice")
        || lower.contains("command -v aice")
        || lower.contains("type aice")
        || lower.contains("aice --help")
        || lower.contains("aice -h")
        || lower.contains("aice help")
        || lower.contains("aice --version");
    if has_probe {
        return true;
    }
    lower.contains("aice ") && lower.contains("--help")
}

fn has_hallucinated_aice_flag(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    if !lower.contains("aice ") {
        return false;
    }
    lower.split_whitespace().any(|tok| {
        let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ')' | '('));
        matches!(t, "--search" | "--start" | "--edits")
    })
}

fn is_aice_non_verify_cli_cmd(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for seg in lower.split(&['&', ';', '|'][..]) {
        let mut toks = seg.split_whitespace().skip_while(|t| t.contains('=') && !t.starts_with('-'));
        let Some(first) = toks.next() else { continue };
        let base = first.rsplit('/').next().unwrap_or(first).trim_matches(|c| matches!(c, '"' | '\''));
        if base == "aice" {
            let sub = toks.find(|t| !t.starts_with('-')).unwrap_or("");
            if matches!(sub, "read" | "splice" | "search" | "find" | "outline" | "context" | "gain" | "analyze" | "status" | "doctor") {
                return true;
            }
        }
    }
    false
}

fn extract_task_desc(content: &str) -> Option<&str> {
    content.lines().find_map(|l| l.trim().strip_prefix("Task Description:").map(str::trim))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_v2_transcript_patterns(
    records: &[TranscriptRecordLite],
    session_id: &str,
    project_root: &str,
    project_name: &str,
    fallback_ts_ms: u64,
    out: &mut Vec<RawProblemEvent>,
) {
    let (mut cur_turn, mut last_ts, mut agent) = (0usize, 0u64, "transcript");
    let mut seen_msg_ids = BTreeSet::new();
    let mut is_swarm = project_root.to_ascii_lowercase().contains("swarm-");
    let (mut aice_mcp_calls, mut aice_cli_calls, mut ok_aice_calls) = (0usize, 0usize, 0usize);

    let mut denials: Vec<(usize, u64, String)> = Vec::new();
    let mut last_denial: Option<(usize, String)> = None;
    let mut first_cli_step: Option<TurnReplayStep> = None;
    let mut last_shell: Option<(usize, String, bool)> = None;
    let mut last_aice_mcp_call: Option<(usize, String, usize)> = None;
    let mut disabled_traps: Vec<(usize, u64, String, Option<TurnReplayStep>, usize)> = Vec::new();

    for rec in records {
        if rec.timestamp_ms > 0 { last_ts = rec.timestamp_ms; }
        if rec.agent != "transcript" { agent = rec.agent; }
        if rec.is_swarm_marker { is_swarm = true; }
        let is_new_turn = rec.is_assistant_turn
            && rec.message_id.as_ref().is_none_or(|id| seen_msg_ids.insert(id.clone()));
        if is_new_turn {
            cur_turn += 1;
        }
        let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };

        // Inspect tool outputs & errors
        let combined_err = if !rec.error_text.is_empty() { &rec.error_text } else { &rec.output_text };
        let lower_err = combined_err.to_ascii_lowercase();
        let lower_out = rec.output_text.to_ascii_lowercase();

        if !combined_err.is_empty() && is_hook_denial_text(&lower_err) {
            let sum: String = combined_err.chars().take(180).collect();
            denials.push((cur_turn, eff_ts, sum.clone()));
            last_denial = Some((cur_turn, sum));
        }

        if !combined_err.is_empty()
            && lower_err.contains("aice is disabled for this project")
            && (cur_turn <= 2 || ok_aice_calls == 0)
        {
            let prev_step = last_aice_mcp_call.as_ref().map(|(t, s, in_tok)| TurnReplayStep {
                turn: *t, role: "assistant".into(), tool: "aice_read".into(), summary: s.clone(),
                bytes: 0, input_tokens: *in_tok, cache_read_tokens: 0, output_tokens: 0,
            });
            let in_t = last_aice_mcp_call.as_ref().map_or(0, |x| x.2);
            disabled_traps.push((cur_turn, eff_ts, combined_err.chars().take(180).collect(), prev_step, in_t));
        } else if rec.error_text.is_empty() && (lower_out.contains("// file:") || lower_out.contains("spliced ")) {
            ok_aice_calls += 1;
        }

        // CLI command timeout (>5s) or backgrounded
        if !rec.output_text.is_empty() {
            let is_bg = lower_out.contains("running as a background task");
            let task_desc = extract_task_desc(&rec.output_text);
            let bg_is_aice = if let Some(td) = task_desc {
                is_aice_non_verify_cli_cmd(td)
            } else {
                last_shell.as_ref().is_some_and(|(_, _, is_aice)| *is_aice)
            };
            let slow_secs = rec.duration_secs.filter(|&d| d > CLI_TIMEOUT_SECS);
            let slow_is_aice = slow_secs.is_some()
                && (last_shell.as_ref().is_some_and(|(_, _, is_aice)| *is_aice)
                    || (lower_out.contains("pre-tool hook changed") && lower_out.contains("// file:")));

            if (is_bg && bg_is_aice) || slow_is_aice {
                let (cmd_turn, cmd_sum) = match (task_desc, &last_shell) {
                    (Some(td), Some((t, _, _))) if is_bg => (*t, td.chars().take(160).collect::<String>()),
                    (Some(td), None) if is_bg => (cur_turn, td.chars().take(160).collect::<String>()),
                    (_, Some((t, c, _))) => (*t, c.chars().take(160).collect::<String>()),
                    _ => (cur_turn, "aice cli command".to_string()),
                };
                let reason = if is_bg {
                    format!("aice CLI command backgrounded: {cmd_sum}")
                } else {
                    format!("aice CLI command took {}s (>5s): {cmd_sum}", slow_secs.unwrap_or(0))
                };
                let replay = vec![
                    TurnReplayStep {
                        turn: cmd_turn, role: "assistant".into(), tool: "run_command".into(),
                        summary: cmd_sum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                    TurnReplayStep {
                        turn: cur_turn, role: "tool".into(), tool: "cli_timeout_bg".into(),
                        summary: rec.output_text.chars().take(180).collect(), bytes: rec.output_bytes,
                        input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                ];
                out.push(raw_pat_ev(
                    "pat:cli_command_timeout_bg",
                    "aice CLI command timed out (>5s) or backgrounded",
                    "cli_command_timeout_bg",
                    eff_ts, project_root, project_name, session_id, "cli_timeout", "transcript", agent,
                    300, 1, reason, replay,
                ));
            }
        }

        // Inspect tool calls
        for call in &rec.calls {
            if call.is_aice_mcp {
                aice_mcp_calls += 1;
                last_aice_mcp_call = Some((cur_turn, call.raw_summary.clone(), rec.input_tokens));
            }
            if call.is_aice_cli {
                aice_cli_calls += 1;
                if first_cli_step.is_none() {
                    first_cli_step = Some(TurnReplayStep {
                        turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(),
                        summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens,
                        cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens,
                    });
                }
            }
            if !call.raw_cmd.is_empty() {
                let is_aice_cmd = is_aice_non_verify_cli_cmd(&call.raw_cmd);
                last_shell = Some((cur_turn, call.raw_cmd.clone(), is_aice_cmd));
                if let Some((dt, ref dsum)) = last_denial
                    && cur_turn <= dt + 6
                    && (is_help_or_probe_cmd(&call.raw_cmd) || has_hallucinated_aice_flag(&call.raw_cmd))
                {
                    let replay = vec![
                        TurnReplayStep {
                            turn: dt, role: "tool".into(), tool: "hook_denied".into(),
                            summary: dsum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                        },
                        TurnReplayStep {
                            turn: cur_turn, role: "assistant".into(), tool: "run_command".into(),
                            summary: call.raw_cmd.chars().take(160).collect(), bytes: 0,
                            input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens,
                            output_tokens: rec.output_tokens,
                        },
                    ];
                    out.push(raw_pat_ev(
                        "pat:hook_forced_help_turn",
                        "Hook denial forced CLI discovery/help turn",
                        "hook_forced_help_turn",
                        eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                        rec.input_tokens.max(300), 1,
                        format!("Turn {cur_turn} ran CLI help/probe '{}' after turn {dt} hook denial", call.raw_cmd.chars().take(100).collect::<String>()),
                        replay,
                    ));
                }
            }
        }
    }

    let final_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };

    if denials.len() >= 2 {
        let unique_turns: BTreeSet<usize> = denials.iter().map(|(t, _, _)| *t).collect();
        let replay: Vec<TurnReplayStep> = denials.iter().take(6).map(|(t, _, s)| TurnReplayStep {
            turn: *t, role: "tool".into(), tool: "hook_denied".into(), summary: s.clone(),
            bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        }).collect();
        let last_d_ts = denials.last().map_or(final_ts, |d| d.1);
        out.push(raw_pat_ev(
            "pat:hook_denial_storm",
            "Pre-tool hook denial storm in session",
            "hook_denial_storm",
            last_d_ts, project_root, project_name, session_id, "hook_blocked", "transcript", agent,
            denials.len() * 150, unique_turns.len().max(1),
            format!("Session {session_id} hit {} pre-tool hook denials across {} turn(s)", denials.len(), unique_turns.len().max(1)),
            replay,
        ));
    }

    if is_swarm && aice_mcp_calls == 0 && !denials.is_empty() && aice_cli_calls > 0 {
        let mut replay = vec![TurnReplayStep {
            turn: denials[0].0, role: "tool".into(), tool: "hook_denied".into(),
            summary: denials[0].2.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        }];
        if let Some(cli_step) = first_cli_step {
            replay.push(cli_step);
        }
        out.push(raw_pat_ev(
            "pat:swarm_no_mcp_cli_fallback",
            "Swarm/subagent forced from missing MCP onto aice CLI",
            "swarm_no_mcp_cli_fallback",
            final_ts, project_root, project_name, session_id, "cli_fallback", "transcript", agent,
            aice_cli_calls * 70 + denials.len() * 150, 1,
            format!("Swarm session {session_id} had 0 AICE MCP calls, {} hook denial(s), and {} forced aice CLI fallback call(s)", denials.len(), aice_cli_calls),
            replay,
        ));
    }

    if !disabled_traps.is_empty() {
        let mut replay = Vec::new();
        if let Some(ref call_st) = disabled_traps[0].3 {
            replay.push(call_st.clone());
        }
        replay.push(TurnReplayStep {
            turn: disabled_traps[0].0, role: "tool".into(), tool: "aice_disabled".into(),
            summary: disabled_traps[0].2.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
        });
        let wasted = disabled_traps[0].4.max(disabled_traps.len() * 150);
        out.push(raw_pat_ev(
            "pat:disabled_project_turn1_trap",
            "Turn-1 aice_read/aice_splice rejected on disabled project",
            "disabled_project_turn1_trap",
            disabled_traps[0].1, project_root, project_name, session_id, "aice_read", "transcript", agent,
            wasted, 1,
            format!("Turn-1 trap in {session_id}: {} AICE tool call(s) rejected because project has aice.config.json enabled=false", disabled_traps.len()),
            replay,
        ));
    }
}
