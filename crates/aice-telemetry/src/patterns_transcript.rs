use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::BufReader;
use std::path::Path;

use aice_governance::parse_json;

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::analyze_transcript_scan::read_bounded_line;
use crate::patterns::{RawProblemEvent, is_sentinel_path};
use crate::patterns_transcript_args::{count_session_turns, infer_project_root};
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite, extract_turn_record};
use crate::patterns_transcript_rules::session_has_aice_activity;
use crate::patterns_transcript_util::{
    extract_spill_step_index, is_intentional_outside_read, norm_target_key,
    pop_matching_invocation, raw_pat_ev, selectors_disjoint, targets_match,
};
use crate::problems_types::{SessionAnomaly, TurnReplayStep};
use crate::project_rollup::{
    canonical_repo_root_standalone, is_non_code_or_binary_path, is_real_source_file_target,
};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

const UNCACHED_SPIKE_THRESHOLD: usize = 4_000;
const CACHE_HIT_DROP_PCT: f64 = 75.0;
const CACHE_TTL_GAP_MS: u64 = 180_000;
const MIN_AICE_READ_STREAK: usize = 5;

#[derive(Debug, Clone)]
pub(crate) struct CachedTranscriptPatterns {
    pub mtime_ns: u128,
    pub byte_len: u64,
    pub min_ts_ms: u64,
    pub project_root: String,
    pub events: Vec<RawProblemEvent>,
    pub anomaly_candidate: Option<(SessionAnomaly, u64)>,
}

pub(crate) fn parse_transcript_patterns(
    path: &Path,
    mtime_ns: u128,
    byte_len: u64,
    db_workspaces: &BTreeMap<String, Vec<String>>,
) -> Option<CachedTranscriptPatterns> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(8192);
    let agy_uuid = extract_agy_uuid_from_path(path);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("session").to_string();
    let mut session_id = agy_uuid.clone().unwrap_or_else(|| stem.clone());
    let mut project_root = agy_uuid
        .as_ref()
        .and_then(|id| db_workspaces.get(id))
        .and_then(|ws| ws.first())
        .cloned()
        .unwrap_or_default();
    let mut records = Vec::new();
    let mut min_ts_ms = u64::MAX;
    while let Ok(true) = read_bounded_line(&mut reader, &mut buf) {
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') { continue; }
        let Ok(val) = parse_json(trimmed) else { continue };
        let Some(obj) = val.as_object() else { continue };
        let rec = extract_turn_record(obj);
        if rec.timestamp_ms > 0 { min_ts_ms = min_ts_ms.min(rec.timestamp_ms); }
        if agy_uuid.is_none() && let Some(ref sid) = rec.session_id && session_id == stem {
            session_id = sid.clone();
        }
        if project_root.is_empty() && let Some(ws) = rec.explicit_workspaces.first() {
            project_root = normalize_path_str(ws);
        }
        records.push(rec);
    }
    if project_root.is_empty() { project_root = infer_project_root(&records); }
    let raw_lower = project_root.to_ascii_lowercase();
    let is_swarm_wt = raw_lower.contains("swarm-") || raw_lower.contains("/worktrees/");
    if let Some(parent) = resolve_swarm_worktree_from_db(&project_root, db_workspaces) {
        project_root = normalize_path_str(&parent);
    }
    if !project_root.is_empty() {
        project_root = canonical_repo_root_standalone(&project_root);
    }
    let fallback_ts = (mtime_ns / 1_000_000) as u64;
    let eff_min_ts = if min_ts_ms == u64::MAX { fallback_ts } else { min_ts_ms };
    let project_name = Path::new(&project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
    let (events, anomaly_candidate) = analyze_records(
        &records, &session_id, &project_root, &project_name, fallback_ts, is_swarm_wt,
    );
    Some(CachedTranscriptPatterns { mtime_ns, byte_len, min_ts_ms: eff_min_ts, project_root, events, anomaly_candidate })
}

// (turn, is_outline, is_aice, line_range, symbol)
type SeenReadEntry = (usize, bool, bool, Option<(usize, usize)>, Option<String>);

fn analyze_records(
    records: &[TranscriptRecordLite],
    session_id: &str,
    project_root: &str,
    project_name: &str,
    fallback_ts_ms: u64,
    is_swarm_worktree: bool,
) -> (Vec<RawProblemEvent>, Option<(SessionAnomaly, u64)>) {
    let has_aice = session_has_aice_activity(records);
    let max_turn = count_session_turns(records);
    let mut events = Vec::new();
    let mut claimed_turns = BTreeSet::new();
    let (mut cur_turn, mut last_ts, mut agent) = (0usize, 0u64, "transcript");
    let (mut read_calls, mut cur_aice_streak, mut max_aice_streak) = (0usize, 0usize, 0usize);
    let mut cur_streak_turns: Vec<usize> = Vec::new();
    let mut qualifying_streak_turns: Vec<usize> = Vec::new();
    let (mut prev_turn_had_aice, mut had_reset, mut prev_turn_ts, mut prev_turn_total) = (false, false, 0u64, 0usize);
    let mut files_touched = BTreeSet::new();
    let mut seen_reads: BTreeMap<String, Vec<SeenReadEntry>> = BTreeMap::new();
    let mut last_aice_reads: Vec<(usize, String, String)> = Vec::new();
    let mut pending_invs: VecDeque<(usize, PendingInvocation)> = VecDeque::new();
    let mut pending_spills: Vec<(usize, Option<u64>, bool, String, usize)> = Vec::new();
    let mut pending_splice: Option<(usize, String, String)> = None;
    let mut last_cap_reads: Vec<(usize, String, String)> = Vec::new();
    let mut seen_msg_ids = BTreeSet::new();

    for rec in records {
        if rec.timestamp_ms > 0 { last_ts = rec.timestamp_ms; }
        if rec.agent != "transcript" { agent = rec.agent; }
        if rec.is_user_or_system_reset { had_reset = true; }
        let is_new_turn = rec.is_assistant_turn
            && rec.message_id.as_ref().is_none_or(|id| seen_msg_ids.insert(id.clone()));
        if is_new_turn {
            cur_turn += 1;
            if !rec.invocations.is_empty() { pending_invs.clear(); }
            let denom = rec.input_tokens + rec.cache_read_tokens;
            let hit_pct = if denom > 0 { (rec.cache_read_tokens as f64 / denom as f64) * 100.0 } else { 100.0 };
            let gap_ok = prev_turn_ts == 0 || rec.timestamp_ms == 0
                || (rec.timestamp_ms >= prev_turn_ts && rec.timestamp_ms - prev_turn_ts < CACHE_TTL_GAP_MS);
            let retention_dropped = prev_turn_total > 0
                && rec.cache_read_tokens.saturating_mul(100) < prev_turn_total.saturating_mul(75);
            if has_aice && cur_turn >= 2 && prev_turn_had_aice && !had_reset && gap_ok
                && retention_dropped && hit_pct < CACHE_HIT_DROP_PCT && rec.input_tokens > UNCACHED_SPIKE_THRESHOLD
            {
                let step = TurnReplayStep {
                    turn: cur_turn, role: "assistant".into(), tool: "llm_turn".into(),
                    summary: format!("in={}t cache={}t ({hit_pct:.1}% hit, prev_total={prev_turn_total}t) out={}t", rec.input_tokens, rec.cache_read_tokens, rec.output_tokens),
                    bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens,
                };
                events.push(raw_pat_ev(
                    "pat:uncached_input_spike", "Uncached input token spike (cache retention drop)", "uncached_input_spike",
                    last_ts, project_root, project_name, session_id, "llm_turn", "transcript", agent,
                    0, 0, format!("Turn {cur_turn} dropped cache retention ({} / {prev_turn_total}t, {hit_pct:.1}% hit, {} uncached)", rec.cache_read_tokens, rec.input_tokens), vec![step],
                ));
            }
            prev_turn_had_aice = rec.calls.iter().any(|c| c.is_aice || c.is_aice_mcp || c.is_aice_cli)
                || rec.invocations.iter().any(|i| i.is_aice || i.is_aice_mcp || i.is_aice_cli);
            had_reset = false;
            prev_turn_total = denom;
            if rec.timestamp_ms > 0 { prev_turn_ts = rec.timestamp_ms; }
        }
        let matched_inv = if rec.is_tool_result { pop_matching_invocation(&mut pending_invs, rec.step_index) } else { None };
        if !rec.output_text.is_empty() && has_aice {
            let lower = rec.output_text.to_ascii_lowercase();
            let inv_is_aice = match matched_inv.as_ref() {
                Some((_, i)) => i.is_aice,
                None => lower.contains("// file:") || (lower.contains("pre-tool hook changed") && lower.contains("aice")),
            };
            let path_step = extract_spill_step_index(&rec.output_text);
            let is_spill_notice = lower.contains("saved to:")
                || lower.contains("output was truncated")
                || lower.contains("full output in a file")
                || path_step.is_some();
            let step_consistent = rec.step_index.is_none() || path_step.is_none() || rec.step_index == path_step;
            if inv_is_aice && is_spill_notice && step_consistent {
                pending_spills.retain(|(t, _, _, _, _)| cur_turn.saturating_sub(*t) <= 2);
                pending_spills.push((cur_turn, path_step.or(rec.step_index), path_step.is_some(), rec.output_text.chars().take(180).collect(), rec.output_bytes));
            }
            if lower.contains("[capped at inline limit") || lower.contains("[compacted to :outline") || lower.contains("auto-outlined") {
                if let Some((_, ref inv)) = matched_inv && inv.is_aice && !inv.targets.is_empty() {
                    last_cap_reads = inv.targets.iter().map(|t| (cur_turn, t.clone(), inv.summary.clone())).collect();
                } else if let Some((_, f, s)) = last_aice_reads.last() {
                    last_cap_reads = vec![(cur_turn, f.clone(), s.clone())];
                }
            }
        }
        for inv in &rec.invocations { pending_invs.push_back((cur_turn, inv.clone())); }
        let (mut turn_aice_read, mut turn_other) = (false, false);
        for call in &rec.calls {
            if call.is_test_cmd { pending_splice = None; }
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
                        events.push(raw_pat_ev("pat:spill_recovery_turn", "Spill recovery turn (output.txt -> native read)", "spill_recovery_turn", last_ts, project_root, project_name, out_tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Session {session_id} turn {cur_turn} read spilled output.txt after turn {sp_turn}"), replay));
                    }
                }
                for tgt in &call.targets {
                    if is_sentinel_path(tgt) || is_intentional_outside_read(tgt) { continue; }
                    if call.is_native_read && let Some((pt, pf, psum)) = last_aice_reads.iter().rev().find(|(pt, pf, _)| cur_turn > *pt && cur_turn <= *pt + 1 && targets_match(pf, tgt)) {
                        let replay = vec![
                            TurnReplayStep { turn: *pt, role: "assistant".into(), tool: "aice_read".into(), summary: psum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                            TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                        ];
                        let extra = usize::from(claimed_turns.insert(cur_turn));
                        events.push(raw_pat_ev("pat:aice_to_native_reread", "AICE read followed by native re-read", "aice_to_native_reread", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} fell back to {} on {tgt} right after turn {pt} aice_read ({pf})", call.tool_name), replay));
                    }
                    if call.is_aice && !call.is_outline {
                        if let Some(pos) = last_cap_reads.iter().position(|(ct, cf, _)| cur_turn > *ct && cur_turn <= *ct + 2 && targets_match(cf, tgt)) {
                            let (ct, _, csum) = last_cap_reads.remove(pos);
                            let replay = vec![
                                TurnReplayStep { turn: ct, role: "assistant".into(), tool: "aice_read".into(), summary: csum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                                TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                            ];
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            events.push(raw_pat_ev("pat:truncation_pagination_chain", "Truncation pagination chain across turns", "truncation_pagination_chain", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} paginated {tgt} after inline cap/compaction at turn {ct}"), replay));
                        }
                        if !call.is_search_or_find && is_real_source_file_target(tgt) {
                            last_aice_reads.push((cur_turn, tgt.clone(), call.raw_summary.clone()));
                        }
                    }
                    if !call.is_search_or_find && is_real_source_file_target(tgt) {
                        let prev_list = seen_reads.entry(norm_target_key(tgt)).or_default();
                        if has_aice && call.is_outline && prev_list.iter().any(|(pt, o, _, _, _)| cur_turn > *pt && !o) {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            events.push(raw_pat_ev("pat:post_read_outline", "Post-read outline on already-read file", "post_read_outline", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} requested outline for {tgt} after full/slice read"), Vec::new()));
                        } else if has_aice && !call.is_outline && prev_list.iter().any(|(pt, o, pa, r, sym)| cur_turn > *pt && !o && !selectors_disjoint(*r, sym.as_deref(), call.line_range, call.symbol.as_deref()) && (call.is_aice || *pa)) {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            events.push(raw_pat_ev("pat:duplicate_file_read", "Duplicate file read within same session", "duplicate_file_read", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-read {tgt} in session {session_id}"), Vec::new()));
                        }
                        prev_list.push((cur_turn, call.is_outline, call.is_aice, call.line_range, call.symbol.clone()));
                    }
                    if has_aice && !is_non_code_or_binary_path(tgt) && let Some((spt, ref spf, ref spsum)) = pending_splice && cur_turn > spt && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                        let extra = usize::from(claimed_turns.insert(cur_turn));
                        events.push(raw_pat_ev("pat:post_splice_re-read", "Immediate post-splice re-read (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-read {tgt} right after splice ({spsum}) without running tests"), Vec::new()));
                        pending_splice = None;
                    }
                }
            } else {
                turn_other = true;
                if call.is_write {
                    for tgt in &call.targets { seen_reads.remove(&norm_target_key(tgt)); }
                    if has_aice && let Some(tgt) = call.targets.first().filter(|t| !is_non_code_or_binary_path(t)) {
                        if let Some((spt, ref spf, _)) = pending_splice && cur_turn > spt && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                            let extra = usize::from(claimed_turns.insert(cur_turn));
                            events.push(raw_pat_ev("pat:post_splice_re-splice", "Immediate post-splice re-splice (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 0, extra, format!("Turn {cur_turn} re-spliced {tgt} right after splice at turn {spt} without running tests"), Vec::new()));
                        }
                        pending_splice = Some((cur_turn, tgt.clone(), call.raw_summary.clone()));
                    }
                }
            }
        }
        if is_new_turn && turn_aice_read && !turn_other {
            cur_aice_streak += 1;
            cur_streak_turns.push(cur_turn);
            max_aice_streak = max_aice_streak.max(cur_aice_streak);
        } else if is_new_turn || turn_other {
            if cur_streak_turns.len() >= MIN_AICE_READ_STREAK {
                qualifying_streak_turns.extend(cur_streak_turns.iter().skip(1).copied());
            }
            cur_aice_streak = 0;
            cur_streak_turns.clear();
        }
    }
    if cur_streak_turns.len() >= MIN_AICE_READ_STREAK {
        qualifying_streak_turns.extend(cur_streak_turns.iter().skip(1).copied());
    }
    let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
    crate::patterns_transcript_v2::analyze_v2_transcript_patterns(
        records, session_id, project_root, project_name, eff_ts, is_swarm_worktree, max_turn, &mut claimed_turns, &mut events,
    );
    let streak_extra = qualifying_streak_turns.iter().filter(|&&t| claimed_turns.insert(t)).count();
    if has_aice && max_aice_streak >= MIN_AICE_READ_STREAK {
        events.push(raw_pat_ev("pat:consecutive_read_streak", "Excessive consecutive AICE read streak (>=5 turns)", "consecutive_read_streak", eff_ts, project_root, project_name, session_id, "read", "transcript", agent, 0, streak_extra, format!("Session {session_id} hit max_consecutive_aice_read_streak={max_aice_streak}"), Vec::new()));
    }
    let anomaly = (has_aice && !files_touched.is_empty() && cur_turn > 0).then(|| (SessionAnomaly {
        session_id: session_id.to_string(), project_root: project_root.to_string(), turns: cur_turn,
        files_touched: files_touched.len(), read_calls,
        turns_per_file: cur_turn as f64 / files_touched.len() as f64,
        reads_per_file: read_calls as f64 / files_touched.len() as f64,
        max_consecutive_read_streak: max_aice_streak, extra_read_turns: streak_extra,
        timestamp_ms: eff_ts, aice_version: None,
    }, eff_ts));
    (events, anomaly)
}
