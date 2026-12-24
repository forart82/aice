use std::collections::{BTreeSet, VecDeque};

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite};
use crate::patterns_transcript_rules::{
    aice_cmd_has_flag, count_aice_read_search_segments, emit_v2_session_summaries,
    extract_task_desc, has_hallucinated_aice_flag, is_client_mcp_error_text, is_cmd_failure_record,
    is_error_record, is_help_or_probe_cmd, is_real_hook_denial_record, is_standalone_aice_cli_cmd,
    is_timeout_error_text, is_unknown_flag_error_text,
};
use crate::patterns_transcript_util::{
    extract_spill_step_index, is_intentional_outside_read, norm_target_key,
    pop_matching_invocation, raw_pat_ev,
};
use crate::problems_types::TurnReplayStep;
use crate::project_rollup::is_real_source_file_target;

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_v2_transcript_patterns(
    records: &[TranscriptRecordLite],
    session_id: &str,
    project_root: &str,
    project_name: &str,
    fallback_ts_ms: u64,
    is_swarm_worktree: bool,
    max_turn: usize,
    claimed_turns: &mut BTreeSet<usize>,
    out: &mut Vec<RawProblemEvent>,
) {
    let (mut cur_turn, mut last_ts, mut agent) = (0usize, 0u64, "transcript");
    let mut seen_msg_ids = BTreeSet::new();
    let mut is_swarm = is_swarm_worktree || project_root.to_ascii_lowercase().contains("swarm-");
    let (mut aice_mcp_calls, mut aice_cli_calls, mut ok_aice_calls) = (0usize, 0usize, 0usize);
    let (mut native_in_repo_reads, mut last_native_read_ts) = (0usize, 0u64);
    let norm_proj = norm_target_key(project_root);

    let mut denials: Vec<(usize, u64, String)> = Vec::new();
    let mut last_denial: Option<(usize, String)> = None;
    let mut first_cli_step: Option<TurnReplayStep> = None;
    let mut pending_invs: VecDeque<(usize, PendingInvocation)> = VecDeque::new();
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
            if !rec.invocations.is_empty() {
                pending_invs.clear();
            }
        }
        let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
        let matched = if rec.is_tool_result {
            pop_matching_invocation(&mut pending_invs, rec.step_index)
        } else {
            None
        };
        let lower_out = rec.output_text.to_ascii_lowercase();
        let err_source = if !rec.error_text.is_empty() {
            &rec.error_text
        } else if rec.status.eq_ignore_ascii_case("ERROR") {
            &rec.output_text
        } else {
            ""
        };
        let lower_err = err_source.to_ascii_lowercase();

        if is_real_hook_denial_record(rec) {
            let sum: String = err_source.chars().take(1_024).collect();
            denials.push((cur_turn, eff_ts, sum.clone()));
            last_denial = Some((cur_turn, sum));
        }

        if is_error_record(rec)
            && lower_err.contains("aice is disabled for this project")
            && (cur_turn <= 2 || ok_aice_calls == 0)
        {
            let prev_step = matched
                .as_ref()
                .map(|(t, inv)| TurnReplayStep {
                    turn: *t, role: "assistant".into(), tool: inv.tool_name.clone(),
                    summary: inv.summary.clone(), bytes: 0, input_tokens: inv.input_tokens,
                    cache_read_tokens: 0, output_tokens: 0,
                })
                .or_else(|| last_aice_mcp_call.as_ref().map(|(t, s, in_tok)| TurnReplayStep {
                    turn: *t, role: "assistant".into(), tool: "aice_read".into(), summary: s.clone(),
                    bytes: 0, input_tokens: *in_tok, cache_read_tokens: 0, output_tokens: 0,
                }));
            let in_t = matched.as_ref().map_or_else(|| last_aice_mcp_call.as_ref().map_or(0, |x| x.2), |m| m.1.input_tokens);
            disabled_traps.push((cur_turn, eff_ts, err_source.chars().take(1_024).collect(), prev_step, in_t));
        } else if !is_error_record(rec) && (lower_out.contains("// file:") || lower_out.contains("spliced ")) {
            ok_aice_calls += 1;
        }

        // Client-side MCP error (unlogged in errors.jsonl): wasted_tokens = 0, extra_turns only if next turn observed
        let inv_is_aice_mcp = matched.as_ref().is_some_and(|(_, inv)| inv.is_aice_mcp);
        if is_error_record(rec) && is_client_mcp_error_text(&lower_err, inv_is_aice_mcp) {
            let (call_turn, call_tool, call_sum) = matched
                .as_ref()
                .map(|(t, inv)| (*t, inv.tool_name.clone(), inv.summary.clone()))
                .unwrap_or((cur_turn, "aice_mcp".to_string(), "call_mcp_tool(aice)".to_string()));
            let replay = vec![
                TurnReplayStep {
                    turn: call_turn, role: "assistant".into(), tool: call_tool.clone(),
                    summary: call_sum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
                TurnReplayStep {
                    turn: cur_turn, role: "tool".into(), tool: "client_mcp_error".into(),
                    summary: err_source.chars().take(1_024).collect(), bytes: rec.output_bytes,
                    input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
            ];
            let extra = usize::from(cur_turn > 0 && cur_turn < max_turn && claimed_turns.insert(cur_turn));
            out.push(raw_pat_ev(
                "pat:client_mcp_error",
                "Client-side AICE MCP error (unlogged in errors.jsonl)",
                "client_mcp_error",
                eff_ts, project_root, project_name, session_id, &call_tool, "transcript", agent,
                0, extra, err_source.chars().take(4_096).collect(), replay,
            ));
        }

        let exited_ok = rec.exit_code == Some(0) || lower_out.contains("command exited with code 0");
        let is_src_out = lower_out.contains("// file:");
        // #28 / F12 / D6: Hallucinated CLI flag ONLY on real non-zero command failure (never exited-0 source output)!
        if let Some((inv_turn, ref inv)) = matched
            && !inv.raw_cmd.is_empty()
            && is_cmd_failure_record(rec) && !exited_ok && !is_src_out
            && is_unknown_flag_error_text(&lower_out, &lower_err)
            && (has_hallucinated_aice_flag(&inv.raw_cmd)
                || (is_standalone_aice_cli_cmd(&inv.raw_cmd)
                    && (aice_cmd_has_flag(&inv.raw_cmd)
                        || lower_out.contains("unknown subcommand") || lower_err.contains("unknown subcommand")
                        || lower_out.contains("unknown command") || lower_err.contains("unknown command"))))
        {
            let replay = vec![
                TurnReplayStep {
                    turn: inv_turn, role: "assistant".into(), tool: "run_command".into(),
                    summary: inv.raw_cmd.chars().take(1_024).collect(), bytes: 0,
                    input_tokens: inv.input_tokens, cache_read_tokens: 0, output_tokens: 0,
                },
                TurnReplayStep {
                    turn: cur_turn, role: "tool".into(), tool: "cli_error".into(),
                    summary: rec.output_text.chars().take(1_024).collect(), bytes: rec.output_bytes,
                    input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                },
            ];
            let extra = usize::from(inv_turn > 0 && inv_turn < max_turn && claimed_turns.insert(inv_turn));
            out.push(raw_pat_ev(
                "pat:hallucinated_cli_flag", "Hallucinated / invalid aice CLI flag", "hallucinated_cli_flag",
                eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                0, extra, format!("Failed aice CLI flag: {}", inv.raw_cmd.chars().take(2_048).collect::<String>()), replay,
            ));
        }

        // F06: Chained `aice read A; aice read B` / `&&` shell command spilling to output.txt
        if let Some((inv_turn, ref inv)) = matched && !inv.raw_cmd.is_empty() {
            let chained_n = count_aice_read_search_segments(&inv.raw_cmd);
            let is_spill = lower_out.contains("saved to:") || lower_out.contains("output was truncated")
                || lower_out.contains("full output in a file") || extract_spill_step_index(&rec.output_text).is_some();
            if chained_n >= 2 && is_spill {
                let replay = vec![
                    TurnReplayStep {
                        turn: inv_turn, role: "assistant".into(), tool: "run_command".into(),
                        summary: inv.raw_cmd.chars().take(1_024).collect(), bytes: 0,
                        input_tokens: inv.input_tokens, cache_read_tokens: 0, output_tokens: 0,
                    },
                    TurnReplayStep {
                        turn: cur_turn, role: "tool".into(), tool: "chained_spill".into(),
                        summary: rec.output_text.chars().take(1_024).collect(), bytes: rec.output_bytes,
                        input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                ];
                out.push(raw_pat_ev(
                    "pat:chained_aice_cli_spill", "Chained aice CLI commands spilled output (>8.8KB combined)", "chained_aice_cli_spill",
                    eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                    0, 0, format!("Chained {chained_n} aice read/search calls spilled to output.txt: {}", inv.raw_cmd.chars().take(2_048).collect::<String>()), replay,
                ));
            }
        }

        // D7: CLI command timeout or backgrounded: ONLY true RUNNING backgrounded OR non-zero timeout (never exited-0 source output)!
        if !rec.output_text.is_empty() || !rec.error_text.is_empty() || rec.exit_code == Some(124) {
            let is_bg = !exited_ok && !is_src_out
                && (lower_out.contains("running as a background task") || lower_out.contains("running in the background"))
                && (rec.status.is_empty() || rec.status.eq_ignore_ascii_case("RUNNING"));
            let is_nonzero_timeout = is_cmd_failure_record(rec)
                && !exited_ok && !is_src_out
                && (rec.exit_code == Some(124) || is_timeout_error_text(&lower_out, &lower_err));
            let task_desc = extract_task_desc(&rec.output_text);
            let inv_standalone = matched.as_ref().is_some_and(|(_, inv)| inv.is_standalone_aice);
            let bg_is_aice = match &matched {
                Some((_, inv)) if !inv.raw_cmd.is_empty() => inv.is_standalone_aice,
                _ => task_desc.is_some_and(is_standalone_aice_cli_cmd),
            };
            if (is_bg && bg_is_aice) || (is_nonzero_timeout && inv_standalone) {
                let (cmd_turn, cmd_sum) = match (task_desc, &matched) {
                    (Some(td), Some((t, _))) if is_bg => (*t, td.chars().take(1_024).collect::<String>()),
                    (Some(td), None) if is_bg => (cur_turn, td.chars().take(1_024).collect::<String>()),
                    (_, Some((t, inv))) => (*t, inv.raw_cmd.chars().take(1_024).collect::<String>()),
                    _ => (cur_turn, "aice cli command".to_string()),
                };
                let reason = if is_bg {
                    format!("aice CLI command backgrounded: {cmd_sum}")
                } else {
                    format!("aice CLI command timed out (non-zero exit): {cmd_sum}")
                };
                let replay = vec![
                    TurnReplayStep {
                        turn: cmd_turn, role: "assistant".into(), tool: "run_command".into(),
                        summary: cmd_sum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                    TurnReplayStep {
                        turn: cur_turn, role: "tool".into(), tool: "cli_timeout_bg".into(),
                        summary: rec.output_text.chars().take(1_024).collect(), bytes: rec.output_bytes,
                        input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                ];
                let extra = usize::from(cur_turn > 0 && cur_turn < max_turn && claimed_turns.insert(cur_turn));
                out.push(raw_pat_ev(
                    "pat:cli_command_timeout_bg", "aice CLI command timed out or backgrounded", "cli_command_timeout_bg",
                    eff_ts, project_root, project_name, session_id, "cli_timeout", "transcript", agent,
                    0, extra, reason, replay,
                ));
            }
        }

        // Queue invocations 1-to-1 and inspect hook-forced help/probe turns (strictly cur_turn > dt && <= dt + 2)
        for inv in &rec.invocations {
            if !inv.raw_cmd.is_empty()
                && let Some((dt, ref dsum)) = last_denial
                && cur_turn > dt
                && cur_turn <= dt + 2
                && is_help_or_probe_cmd(&inv.raw_cmd)
            {
                let replay = vec![
                    TurnReplayStep {
                        turn: dt, role: "tool".into(), tool: "hook_denied".into(),
                        summary: dsum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0,
                    },
                    TurnReplayStep {
                        turn: cur_turn, role: "assistant".into(), tool: "run_command".into(),
                        summary: inv.raw_cmd.chars().take(1_024).collect(), bytes: 0,
                        input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens,
                        output_tokens: rec.output_tokens,
                    },
                ];
                let extra = usize::from(claimed_turns.insert(cur_turn));
                out.push(raw_pat_ev(
                    "pat:hook_forced_help_turn", "Hook denial forced CLI discovery/help turn", "hook_forced_help_turn",
                    eff_ts, project_root, project_name, session_id, "run_command", "transcript", agent,
                    0, extra,
                    format!("Turn {cur_turn} ran CLI help/probe '{}' after turn {dt} hook denial", inv.raw_cmd.chars().take(2_048).collect::<String>()),
                    replay,
                ));
            }
            pending_invs.push_back((cur_turn, inv.clone()));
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
            if matches!(call.tool_name.as_str(), "read_file" | "view_file" | "Read")
                && call.targets.iter().any(|t| {
                    is_real_source_file_target(t) && !is_intentional_outside_read(t)
                        && (!t.starts_with('/') || (!norm_proj.is_empty() && norm_target_key(t).starts_with(&norm_proj)))
                })
            {
                native_in_repo_reads += 1;
                if last_ts > 0 { last_native_read_ts = last_ts; }
            }
        }
    }

    let final_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
    emit_v2_session_summaries(
        session_id, project_root, project_name, agent, final_ts, is_swarm,
        aice_mcp_calls, aice_cli_calls, native_in_repo_reads, last_native_read_ts,
        max_turn, &denials, first_cli_step, &disabled_traps, claimed_turns, out,
    );
}
