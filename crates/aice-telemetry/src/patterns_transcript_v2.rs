use std::collections::{BTreeSet, VecDeque};

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite};
use crate::patterns_transcript_rules::{
    CLI_TIMEOUT_SECS, collect_turn_sibling_created_ms, effective_batch_duration_secs,
    emit_v2_session_summaries, extract_task_desc, has_aice_raw_flag, has_hallucinated_aice_flag,
    is_client_mcp_error_text, is_cmd_failure_record, is_error_record, is_help_or_probe_cmd,
    is_real_hook_denial_record, is_standalone_aice_cli_cmd,
};
use crate::patterns_transcript_util::raw_pat_ev;
use crate::problems_types::TurnReplayStep;

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_v2_transcript_patterns(
    records: &[TranscriptRecordLite],
    session_id: &str,
    project_root: &str,
    project_name: &str,
    fallback_ts_ms: u64,
    is_swarm_worktree: bool,
    out: &mut Vec<RawProblemEvent>,
) {
    let sibling_created = collect_turn_sibling_created_ms(records);
    let (mut cur_turn, mut last_ts, mut agent) = (0usize, 0u64, "transcript");
    let mut seen_msg_ids = BTreeSet::new();
    let mut is_swarm = is_swarm_worktree || project_root.to_ascii_lowercase().contains("swarm-");
    let (mut aice_mcp_calls, mut aice_cli_calls, mut ok_aice_calls) = (0usize, 0usize, 0usize);

    let mut denials: Vec<(usize, u64, String)> = Vec::new();
    let mut last_denial: Option<(usize, String)> = None;
    let mut first_cli_step: Option<TurnReplayStep> = None;
    let mut pending_invs: VecDeque<(usize, PendingInvocation, bool)> = VecDeque::new();
    let mut last_aice_mcp_call: Option<(usize, String, usize)> = None;
    let mut disabled_traps: Vec<(usize, u64, String, Option<TurnReplayStep>, usize)> = Vec::new();

    for (rec_idx, rec) in records.iter().enumerate() {
        if rec.timestamp_ms > 0 { last_ts = rec.timestamp_ms; }
        if rec.agent != "transcript" { agent = rec.agent; }
        if rec.is_swarm_marker { is_swarm = true; }
        let is_new_turn = rec.is_assistant_turn
            && rec.message_id.as_ref().is_none_or(|id| seen_msg_ids.insert(id.clone()));
        if is_new_turn {
            cur_turn += 1;
            if !rec.invocations.is_empty() {
                pending_invs.clear();
            }
        }
        let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
        let matched = if rec.is_tool_result { pending_invs.pop_front() } else { None };
        let lower_out = rec.output_text.to_ascii_lowercase();

        // Real error/denial detection: NEVER match "hook_blocked" inside normal successful output_text!
        let err_source = if !rec.error_text.is_empty() {
            &rec.error_text
        } else if rec.status.eq_ignore_ascii_case("ERROR") {
            &rec.output_text
        } else {
            ""
        };
        let lower_err = err_source.to_ascii_lowercase();

        if is_real_hook_denial_record(rec) {
            let sum: String = err_source.chars().take(180).collect();
            denials.push((cur_turn, eff_ts, sum.clone()));
            last_denial = Some((cur_turn, sum));
        }

        if is_error_record(rec)
            && lower_err.contains("aice is disabled for this project")
            && (cur_turn <= 2 || ok_aice_calls == 0)
        {
            let prev_step = matched
                .as_ref()
                .map(|(t, inv, _)| TurnReplayStep {
                    turn: *t, role: "assistant".into(), tool: inv.tool_name.clone(),
                    summary: inv.summary.clone(), bytes: 0, input_tokens: inv.input_tokens,
                    cache_read_tokens: 0, output_tokens: 0,
                })
                .or_else(|| last_aice_mcp_call.as_ref().map(|(t, s, in_tok)| TurnReplayStep {
                    turn: *t, role: "assistant".into(), tool: "aice_read".into(), summary: s.clone(),
                    bytes: 0, input_tokens: *in_tok, cache_read_tokens: 0, output_tokens: 0,
                }));
            let in_t = matched.as_ref().map_or_else(|| last_aice_mcp_call.as_ref().map_or(0, |x| x.2), |m| m.1.input_tokens);
            disabled_traps.push((cur_turn, eff_ts, err_source.chars().take(180).collect(), prev_step, in_t));
        } else if !is_error_record(rec) && (lower_out.contains("// file:") || lower_out.contains("spliced ")) {
            ok_aice_calls += 1;
        }

        // Client-side MCP error (unlogged in errors.jsonl): e.g. "tool aice_read is not enabled for server aice"
        let inv_is_aice_mcp = matched.as_ref().is_some_and(|(_, inv, _)| inv.is_aice_mcp);
        if is_error_record(rec) && is_client_mcp_error_text(&lower_err, inv_is_aice_mcp) {
            let (call_turn, call_tool, call_sum) = matched
                .as_ref()
                .map(|(t, inv, _)| (*t, inv.tool_name.clone(), inv.summary.clone()))
                .unwrap_or((cur_turn, "aice_mcp".to_string(), "call_mcp_tool(aice)".to_string()));
            let replay = vec![
                TurnReplayStep {
                    turn: call_turn, role: "assistant".into(), tool: call_tool.clone(),
                    summary: call_sum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
                TurnReplayStep {
                    turn: cur_turn, role: "tool".into(), tool: "client_mcp_error".into(),
                    summary: err_source.chars().take(180).collect(), bytes: rec.output_bytes,
                    input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
            ];
            out.push(raw_pat_ev(
                "pat:client_mcp_error",
                "Client-side AICE MCP error (unlogged in errors.jsonl)",
                "client_mcp_error",
                eff_ts, project_root, project_name, session_id, &call_tool, "transcript", agent,
                300, 1, err_source.chars().take(200).collect(), replay,
            ));
        }

        // Failed hallucinated CLI flag on GENERIC result (including failed --raw)
        if let Some((inv_turn, ref inv, already_flagged)) = matched
            && !already_flagged
            && !inv.raw_cmd.is_empty()
            && (is_cmd_failure_record(rec) || lower_out.contains("unknown option"))
            && (has_hallucinated_aice_flag(&inv.raw_cmd) || has_aice_raw_flag(&inv.raw_cmd))
        {
            let replay = vec![
                TurnReplayStep {
                    turn: inv_turn, role: "assistant".into(), tool: "run_command".into(),
                    summary: inv.raw_cmd.chars().take(160).collect(), bytes: 0,
                    input_tokens: inv.input_tokens, cache_read_tokens: 0, output_tokens: 0,
                },
                TurnReplayStep {
                    turn: cur_turn, role: "tool".into(), tool: "cli_error".into(),
                    summary: rec.output_text.chars().take(180).collect(), bytes: rec.output_bytes,
                    input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
            ];
            if let Some((dt, _)) = last_denial && inv_turn <= dt + 6 {
                out.push(raw_pat_ev(
                    "pat:hook_forced_help_turn", "Hook denial forced CLI discovery/help turn", "hook_forced_help_turn",
                    eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                    inv.input_tokens.clamp(300, 4_000), 1,
                    format!("Turn {inv_turn} ran failed aice flag '{}' after turn {dt} hook denial", inv.raw_cmd.chars().take(100).collect::<String>()),
                    replay,
                ));
            } else {
                out.push(raw_pat_ev(
                    "pat:hallucinated_cli_flag", "Hallucinated / invalid aice CLI flag", "hallucinated_cli_flag",
                    eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                    300, 1, format!("Failed aice CLI flag: {}", inv.raw_cmd.chars().take(140).collect::<String>()), replay,
                ));
            }
        }

        // CLI command timeout (>5s) or backgrounded — 1-to-1 correlated, standalone aice only!
        if !rec.output_text.is_empty() {
            let is_bg = lower_out.contains("running as a background task");
            let task_desc = extract_task_desc(&rec.output_text);
            let inv_standalone = matched.as_ref().is_some_and(|(_, inv, _)| is_standalone_aice_cli_cmd(&inv.raw_cmd));
            let bg_is_aice = if let Some(td) = task_desc {
                is_standalone_aice_cli_cmd(td)
                    && matched.as_ref().is_none_or(|(_, inv, _)| inv.raw_cmd.is_empty() || is_standalone_aice_cli_cmd(&inv.raw_cmd))
            } else {
                inv_standalone
            };
            let eff_dur = effective_batch_duration_secs(rec.created_ms, rec.completed_ms, &sibling_created[rec_idx])
                .or(rec.duration_secs);
            let slow_secs = eff_dur.filter(|&d| d > CLI_TIMEOUT_SECS);
            let slow_is_aice = slow_secs.is_some()
                && (inv_standalone
                    || (matched.is_none() && lower_out.contains("pre-tool hook changed") && lower_out.contains("// file:")));

            if (is_bg && bg_is_aice) || slow_is_aice {
                let (cmd_turn, cmd_sum) = match (task_desc, &matched) {
                    (Some(td), Some((t, _, _))) if is_bg => (*t, td.chars().take(160).collect::<String>()),
                    (Some(td), None) if is_bg => (cur_turn, td.chars().take(160).collect::<String>()),
                    (_, Some((t, inv, _))) => (*t, inv.raw_cmd.chars().take(160).collect::<String>()),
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
                    "pat:cli_command_timeout_bg", "aice CLI command timed out (>5s) or backgrounded", "cli_command_timeout_bg",
                    eff_ts, project_root, project_name, session_id, "cli_timeout", "transcript", agent,
                    300, 1, reason, replay,
                ));
            }
        }

        // Queue invocations 1-to-1 and inspect tool calls
        for inv in &rec.invocations {
            let mut flagged_help = false;
            if !inv.raw_cmd.is_empty()
                && let Some((dt, ref dsum)) = last_denial
                && cur_turn <= dt + 6
                && (is_help_or_probe_cmd(&inv.raw_cmd) || has_hallucinated_aice_flag(&inv.raw_cmd))
            {
                flagged_help = true;
                let replay = vec![
                    TurnReplayStep {
                        turn: dt, role: "tool".into(), tool: "hook_denied".into(),
                        summary: dsum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                    TurnReplayStep {
                        turn: cur_turn, role: "assistant".into(), tool: "run_command".into(),
                        summary: inv.raw_cmd.chars().take(160).collect(), bytes: 0,
                        input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens,
                        output_tokens: rec.output_tokens,
                    },
                ];
                out.push(raw_pat_ev(
                    "pat:hook_forced_help_turn", "Hook denial forced CLI discovery/help turn", "hook_forced_help_turn",
                    eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                    rec.input_tokens.clamp(300, 4_000), 1,
                    format!("Turn {cur_turn} ran CLI help/probe '{}' after turn {dt} hook denial", inv.raw_cmd.chars().take(100).collect::<String>()),
                    replay,
                ));
            }
            pending_invs.push_back((cur_turn, inv.clone(), flagged_help));
        }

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
        }
    }

    let final_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
    emit_v2_session_summaries(
        session_id, project_root, project_name, agent, final_ts, is_swarm,
        aice_mcp_calls, aice_cli_calls, &denials, first_cli_step, &disabled_traps, out,
    );
}
