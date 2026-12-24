use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::patterns::{RawProblemEvent, is_sentinel_path};
use crate::patterns_transcript_args::{
    count_session_turns, infer_project_root, is_core_aice_call, is_swarm_coord_only_turn,
    is_transient_provider_cache_blip,
};
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite};
use crate::patterns_transcript_hydrate::{range_continues_cursor, stream_transcript_records};
use crate::patterns_transcript_reads::{SeenReadEntry, TranscriptEventLog};
use crate::patterns_transcript_res::{CapReadEntry, PendingSpill, process_tool_result};
use crate::patterns_transcript_rules::session_has_aice_activity;
use crate::patterns_transcript_util::{
    extract_spill_step_index, is_intentional_outside_read, norm_target_key,
    pop_matching_invocation, raw_pat_ev, selectors_disjoint, targets_match,
};
use crate::problems_types::{SessionAnomaly, TurnReplayStep};
use crate::project_rollup::{
    canonical_repo_root_standalone, is_binary_or_media_path, is_non_code_or_binary_path,
    is_real_source_file_target,
};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

const UNCACHED_SPIKE_THRESHOLD: usize = 4_000;
const CACHE_HIT_DROP_PCT: f64 = 75.0;
const CACHE_TTL_GAP_MS: u64 = 180_000;
const MIN_AICE_READ_STREAK: usize = 5;

struct AnalyzedTranscript {
    events: Vec<RawProblemEvent>,
    anomaly: Option<(SessionAnomaly, u64)>,
    cleared_splices: Vec<(u64, String)>,
}

#[derive(Debug, Clone)]
pub(crate) struct CachedTranscriptPatterns {
    pub mtime_ns: u128,
    pub byte_len: u64,
    pub min_ts_ms: u64,
    pub project_root: String,
    pub events: Vec<RawProblemEvent>,
    pub anomaly_candidate: Option<(SessionAnomaly, u64)>,
    pub cleared_splices: Vec<(u64, String)>,
}

pub(crate) fn parse_transcript_patterns(
    path: &Path, mtime_ns: u128, byte_len: u64, db_workspaces: &BTreeMap<String, Vec<String>>,
) -> Option<CachedTranscriptPatterns> {
    let agy_uuid = extract_agy_uuid_from_path(path);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("session").to_string();
    let mut session_id = agy_uuid.clone().unwrap_or_else(|| stem.clone());
    let mut project_root = agy_uuid
        .as_ref()
        .and_then(|id| db_workspaces.get(id))
        .and_then(|ws| ws.first())
        .cloned()
        .unwrap_or_default();
    let (records, min_ts_ms) = stream_transcript_records(
        path, byte_len, agy_uuid.as_deref(), &stem, &mut session_id, &mut project_root,
    )?;
    if project_root.is_empty() { project_root = infer_project_root(&records); }
    let raw_lower = project_root.to_ascii_lowercase();
    let is_swarm_wt = raw_lower.contains("swarm-") || raw_lower.contains("/worktrees/");
    if let Some(parent) = resolve_swarm_worktree_from_db(&project_root, db_workspaces) {
        project_root = normalize_path_str(&parent);
    }
    if !project_root.is_empty() { project_root = canonical_repo_root_standalone(&project_root); }
    let fallback_ts = (mtime_ns / 1_000_000) as u64;
    let eff_min_ts = if min_ts_ms == u64::MAX { fallback_ts } else { min_ts_ms };
    let project_name = Path::new(&project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
    let analyzed = analyze_records(&records, &session_id, &project_root, &project_name, fallback_ts, is_swarm_wt);
    drop(records);
    Some(CachedTranscriptPatterns {
        mtime_ns, byte_len, min_ts_ms: eff_min_ts, project_root,
        events: analyzed.events, anomaly_candidate: analyzed.anomaly, cleared_splices: analyzed.cleared_splices,
    })
}

fn analyze_records(
    records: &[TranscriptRecordLite], session_id: &str, project_root: &str,
    project_name: &str, fallback_ts_ms: u64, is_swarm_worktree: bool,
) -> AnalyzedTranscript {
    let has_aice = session_has_aice_activity(records);
    let max_turn = count_session_turns(records);
    let mut ev_log = TranscriptEventLog::default();
    let mut claimed_turns = BTreeSet::new();
    let (mut cur_turn, mut work_turns, mut last_ts, mut agent) = (0usize, 0usize, 0u64, "transcript");
    let (mut read_calls, mut cur_aice_streak, mut max_aice_streak, mut aice_ops, mut last_aice_ts, mut session_write_count) = (0usize, 0usize, 0usize, 0usize, 0u64, 0usize);
    let (mut cur_streak_end_ts, mut qualifying_streak_ts, mut cur_streak_turns, mut qualifying_streak_turns) = (0u64, 0u64, Vec::new(), Vec::new());
    let (mut prev_turn_had_aice, mut prev_turn_had_aice_mcp, mut prev_turn_had_mm, mut had_reset) = (false, false, false, false);
    let (mut prev_turn_ts, mut prev_turn_total, mut prev_cache_tok) = (0u64, 0usize, 0usize);
    let (mut files_touched, mut seen_msg_ids) = (BTreeSet::new(), BTreeSet::new());
    let mut seen_reads: BTreeMap<String, Vec<SeenReadEntry>> = BTreeMap::new();
    let (mut last_aice_reads, mut last_cap_reads): (Vec<(usize, String, String)>, Vec<CapReadEntry>) = (Vec::new(), Vec::new());
    let mut pending_invs: VecDeque<(usize, PendingInvocation)> = VecDeque::new();
    let mut pending_spills: Vec<PendingSpill> = Vec::new();
    let mut pending_splice: Option<(usize, String, String)> = None;
    let mut cleared_splices: Vec<(u64, String)> = Vec::new();

    for (rec_idx, rec) in records.iter().enumerate() {
        if rec.timestamp_ms > 0 { last_ts = rec.timestamp_ms; }
        if rec.agent != "transcript" { agent = rec.agent; }
        if rec.is_user_or_system_reset { had_reset = true; }
        if rec.is_compaction { seen_reads.clear(); last_cap_reads.clear(); last_aice_reads.clear(); pending_splice = None; ev_log.pending_dups.clear(); }
        if rec.has_multimodal_media { prev_turn_had_mm = true; }
        let is_new_turn = rec.is_assistant_turn
            && rec.message_id.as_ref().is_none_or(|id| seen_msg_ids.insert(id.clone()));
        if is_new_turn {
            cur_turn += 1;
            if !is_swarm_coord_only_turn(rec) { work_turns += 1; }
            if !rec.invocations.is_empty() { pending_invs.clear(); }
            let denom = rec.input_tokens + rec.cache_read_tokens;
            let hit_pct = if denom > 0 { (rec.cache_read_tokens as f64 / denom as f64) * 100.0 } else { 100.0 };
            let gap_ok = prev_turn_ts == 0 || rec.timestamp_ms == 0
                || (rec.timestamp_ms >= prev_turn_ts && rec.timestamp_ms - prev_turn_ts < CACHE_TTL_GAP_MS);
            let retention_dropped = prev_turn_total > 0
                && rec.cache_read_tokens.saturating_mul(100) < prev_turn_total.saturating_mul(75);
            if has_aice && cur_turn >= 2 && prev_turn_had_aice && !had_reset && !prev_turn_had_mm && gap_ok
                && retention_dropped && hit_pct < CACHE_HIT_DROP_PCT && rec.input_tokens > UNCACHED_SPIKE_THRESHOLD
                && !is_transient_provider_cache_blip(records, rec_idx, last_ts, prev_turn_total, prev_cache_tok, prev_turn_had_aice_mcp)
            {
                let step = TurnReplayStep {
                    turn: cur_turn, role: "assistant".into(), tool: "llm_turn".into(),
                    summary: format!("in={}t cache={}t ({hit_pct:.1}% hit, prev_total={prev_turn_total}t) out={}t", rec.input_tokens, rec.cache_read_tokens, rec.output_tokens),
                    bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens,
                };
                ev_log.push(cur_turn, false, raw_pat_ev(
                    "pat:uncached_input_spike", "Uncached input token spike (cache retention drop)", "uncached_input_spike",
                    last_ts, project_root, project_name, session_id, "llm_turn", "transcript", agent,
                    0, 0, format!("Turn {cur_turn} dropped cache retention ({} / {prev_turn_total}t, {hit_pct:.1}% hit, {} uncached)", rec.cache_read_tokens, rec.input_tokens), vec![step],
                ));
            }
            prev_turn_had_aice = rec.calls.iter().any(|c| c.is_aice || c.is_aice_mcp || c.is_aice_cli)
                || rec.invocations.iter().any(|i| i.is_aice || i.is_aice_mcp || i.is_aice_cli);
            prev_turn_had_aice_mcp = rec.calls.iter().any(|c| c.is_aice_mcp) || rec.invocations.iter().any(|i| i.is_aice_mcp);
            prev_turn_had_mm = rec.calls.iter().any(|c| c.is_native_read && c.targets.iter().any(|t| is_binary_or_media_path(t)));
            had_reset = false;
            prev_turn_total = denom;
            prev_cache_tok = rec.cache_read_tokens;
            if rec.timestamp_ms > 0 { prev_turn_ts = rec.timestamp_ms; }
        }
        let matched_inv = if rec.is_tool_result { pop_matching_invocation(&mut pending_invs, rec.step_index) } else { None };
        if rec.is_tool_result && has_aice {
            process_tool_result(
                rec, cur_turn, last_ts, matched_inv.as_ref(), &mut seen_reads,
                &mut last_aice_reads, &mut pending_spills, &mut last_cap_reads,
                &mut pending_splice, &mut cleared_splices, &mut ev_log, &mut claimed_turns,
            );
        }
        for inv in &rec.invocations { pending_invs.push_back((cur_turn, inv.clone())); }
        let (mut turn_aice_read, mut turn_other) = (false, false);
        for call in &rec.calls {
            if is_core_aice_call(call) { aice_ops += 1; if last_ts > 0 { last_aice_ts = last_ts; } }
            if !call.is_write && call.is_test_cmd {
                if let Some((_, ref spf, _)) = pending_splice { cleared_splices.push((last_ts, norm_target_key(spf))); }
                pending_splice = None;
            }
            if call.tool_name == "swarm_wait" { seen_reads.clear(); last_cap_reads.clear(); }
            for t in &call.targets {
                if !is_sentinel_path(t) && !is_intentional_outside_read(t) { files_touched.insert(norm_target_key(t)); }
            }
            if call.is_read {
                read_calls += 1;
                if call.is_aice { turn_aice_read = true; } else { turn_other = true; }
                if has_aice && call.is_native_read && !pending_spills.is_empty()
                    && let Some(out_tgt) = call.targets.iter().find(|t| t.to_ascii_lowercase().contains("output.txt"))
                {
                    let tgt_step = extract_spill_step_index(out_tgt);
                    if let Some(pos) = pending_spills.iter().position(|(sp_turn, sp_step, has_steps, _, _)| {
                        cur_turn > *sp_turn && cur_turn <= *sp_turn + 2
                            && match tgt_step { Some(ts) => *sp_step == Some(ts), None => !*has_steps }
                    }) {
                        let (sp_turn, _, _, sp_sum, sp_bytes) = pending_spills.remove(pos);
                        let replay = vec![
                            TurnReplayStep { turn: sp_turn, role: "tool".into(), tool: "spill_output".into(), summary: sp_sum, bytes: sp_bytes, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                            TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                        ];
                        let extra = usize::from(claimed_turns.insert(cur_turn));
                        ev_log.push(cur_turn, true, raw_pat_ev("pat:spill_recovery_turn", "Spill recovery turn (output.txt -> native read)", "spill_recovery_turn", last_ts, project_root, project_name, out_tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Session {session_id} turn {cur_turn} read spilled output.txt after turn {sp_turn}"), replay));
                    }
                }
                for (t_idx, tgt) in call.targets.iter().enumerate() {
                    if is_sentinel_path(tgt) || is_intentional_outside_read(tgt) { continue; }
                    let (tgt_outline, tgt_range) = (call.target_is_outline(t_idx), call.target_range(t_idx));
                    if call.is_native_read && let Some((pt, pf, psum)) = last_aice_reads.iter().rev().find(|(pt, pf, _)| cur_turn > *pt && cur_turn <= *pt + 1 && targets_match(pf, tgt)) {
                        let replay = vec![
                            TurnReplayStep { turn: *pt, role: "assistant".into(), tool: "aice_read".into(), summary: psum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                            TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                        ];
                        let extra = usize::from(claimed_turns.insert(cur_turn));
                        ev_log.push(cur_turn, true, raw_pat_ev("pat:aice_to_native_reread", "AICE read followed by native re-read", "aice_to_native_reread", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} fell back to {} on {tgt} right after turn {pt} aice_read ({pf})", call.tool_name), replay));
                    }
                    let mut was_cap_paginated = false;
                    if call.is_aice && !tgt_outline {
                        if let Some(pos) = last_cap_reads.iter().rposition(|(ct, cf, _, ns)| cur_turn > *ct && targets_match(cf, tgt) && range_continues_cursor(tgt_range, *ns) && (cur_turn <= *ct + 2 || ns.is_some())) {
                            let (ct, _, csum, _) = last_cap_reads.remove(pos);
                            was_cap_paginated = true;
                            if cur_turn <= ct + 2 {
                                let replay = vec![
                                    TurnReplayStep { turn: ct, role: "assistant".into(), tool: "aice_read".into(), summary: csum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                                    TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                                ];
                                let extra = usize::from(claimed_turns.insert(cur_turn));
                                ev_log.push(cur_turn, true, raw_pat_ev("pat:truncation_pagination_chain", "Truncation pagination chain across turns", "truncation_pagination_chain", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} paginated {tgt} after inline cap/compaction at turn {ct}"), replay));
                            }
                        }
                        if !call.is_search_or_find && is_real_source_file_target(tgt) {
                            last_aice_reads.push((cur_turn, tgt.clone(), call.raw_summary.clone()));
                        }
                    }
                    if !call.is_search_or_find && is_real_source_file_target(tgt) {
                        let had_full_read = has_aice && tgt_outline && seen_reads.iter().any(|(k, list)| {
                            targets_match(k, tgt) && list.iter().any(|e| cur_turn > e.turn && !e.is_outline && e.eff_range.is_none())
                        });
                        let tgt_key = norm_target_key(tgt);
                        let prev_list = seen_reads.entry(tgt_key.clone()).or_default();
                        if had_full_read {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            ev_log.push(cur_turn, true, raw_pat_ev("pat:post_read_outline", "Post-read outline on already-read file", "post_read_outline", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} requested outline for {tgt} after full read"), Vec::new()));
                        } else if has_aice && !tgt_outline && !was_cap_paginated && prev_list.iter().any(|e| cur_turn > e.turn && !e.is_outline && !selectors_disjoint(e.eff_range, e.symbol.as_deref(), tgt_range, call.symbol.as_deref()) && (call.is_aice || e.is_aice)) {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            ev_log.push_dup(cur_turn, call.inv_idx, tgt_key, tgt_range, call.symbol.clone(), raw_pat_ev("pat:duplicate_file_read", "Duplicate file read within same session", "duplicate_file_read", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-read {tgt} in session {session_id}"), Vec::new()));
                        }
                        prev_list.push(SeenReadEntry { turn: cur_turn, inv_idx: call.inv_idx, is_outline: tgt_outline, is_aice: call.is_aice, req_range: tgt_range, eff_range: tgt_range, symbol: call.symbol.clone(), fp: None });
                    }
                    if has_aice && !is_non_code_or_binary_path(tgt) && let Some((spt, ref spf, ref spsum)) = pending_splice && cur_turn > spt && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                        let extra = usize::from(claimed_turns.insert(cur_turn));
                        ev_log.push(cur_turn, true, raw_pat_ev("pat:post_splice_re-read", "Immediate post-splice re-read (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-read {tgt} right after splice ({spsum}) without running tests"), Vec::new()));
                        pending_splice = None;
                    }
                }
            } else {
                turn_other = true;
                if call.is_write {
                    session_write_count += 1;
                    for tgt in &call.targets {
                        seen_reads.remove(&norm_target_key(tgt));
                        last_cap_reads.retain(|(_, cf, _, _)| !targets_match(cf, tgt));
                    }
                    if call.is_aice && let Some(tgt) = call.targets.first().filter(|t| !is_non_code_or_binary_path(t)) {
                        if let Some((spt, ref spf, _)) = pending_splice && cur_turn > spt && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            ev_log.push(cur_turn, true, raw_pat_ev("pat:post_splice_re-splice", "Immediate post-splice re-splice (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-spliced {tgt} right after splice at turn {spt} without running tests"), Vec::new()));
                        }
                        if call.is_test_cmd {
                            cleared_splices.push((last_ts, norm_target_key(tgt)));
                            pending_splice = None;
                        } else {
                            pending_splice = Some((cur_turn, tgt.clone(), call.raw_summary.clone()));
                        }
                    } else if let Some((_, ref spf, _)) = pending_splice && call.targets.iter().any(|t| targets_match(spf, t)) {
                        pending_splice = None;
                    }
                }
            }
        }
        if is_new_turn && turn_aice_read && !turn_other {
            cur_aice_streak += 1;
            cur_streak_turns.push(cur_turn);
            if last_ts > 0 { cur_streak_end_ts = last_ts; }
            max_aice_streak = max_aice_streak.max(cur_aice_streak);
        } else if is_new_turn || turn_other {
            if cur_streak_turns.len() >= MIN_AICE_READ_STREAK {
                qualifying_streak_turns.extend(cur_streak_turns.iter().skip(1).copied());
                if cur_streak_end_ts > 0 { qualifying_streak_ts = cur_streak_end_ts; }
            }
            cur_aice_streak = 0; cur_streak_end_ts = 0; cur_streak_turns.clear();
        }
    }
    if cur_streak_turns.len() >= MIN_AICE_READ_STREAK {
        qualifying_streak_turns.extend(cur_streak_turns.iter().skip(1).copied());
        if cur_streak_end_ts > 0 { qualifying_streak_ts = cur_streak_end_ts; }
    }
    let mut events = ev_log.into_events();
    let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
    crate::patterns_transcript_v2::analyze_v2_transcript_patterns(
        records, session_id, project_root, project_name, eff_ts, is_swarm_worktree, max_turn, &mut claimed_turns, &mut events,
    );
    let streak_extra = if session_write_count == 0 { 0 } else { qualifying_streak_turns.iter().filter(|&&t| claimed_turns.insert(t)).count() };
    if has_aice && session_write_count > 0 && max_aice_streak >= MIN_AICE_READ_STREAK {
        let streak_ts = if qualifying_streak_ts > 0 { qualifying_streak_ts } else { eff_ts };
        events.push(raw_pat_ev("pat:consecutive_read_streak", "Excessive consecutive AICE read streak (>=5 turns)", "consecutive_read_streak", streak_ts, project_root, project_name, session_id, "read", "transcript", agent, 0, streak_extra, format!("Session {session_id} hit max_consecutive_aice_read_streak={max_aice_streak}"), Vec::new()));
    }
    let anom_ts = if last_aice_ts > 0 { last_aice_ts } else { eff_ts };
    let anomaly = (aice_ops > 0 && !files_touched.is_empty() && work_turns > 0).then(|| (SessionAnomaly {
        session_id: session_id.to_string(), project_root: project_root.to_string(), turns: work_turns,
        files_touched: files_touched.len(), read_calls,
        turns_per_file: work_turns as f64 / files_touched.len() as f64,
        reads_per_file: read_calls as f64 / files_touched.len() as f64,
        max_consecutive_read_streak: max_aice_streak, extra_read_turns: streak_extra,
        timestamp_ms: anom_ts, aice_version: None,
    }, anom_ts));
    AnalyzedTranscript { events, anomaly, cleared_splices }
}
