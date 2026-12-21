use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::BufReader;
use std::path::Path;

use aice_governance::parse_json;

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::analyze_transcript_scan::read_bounded_line;
use crate::patterns::{RawProblemEvent, is_sentinel_path};
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite, extract_turn_record};
use crate::patterns_transcript_rules::session_has_aice_activity;
use crate::patterns_transcript_util::{
    is_intentional_outside_read, norm_target_key, ranges_disjoint, raw_pat_ev, targets_match,
};
use crate::problems_types::{SessionAnomaly, TurnReplayStep};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

const UNCACHED_SPIKE_THRESHOLD: usize = 4_000;
const CACHE_HIT_DROP_PCT: f64 = 75.0;

#[derive(Debug, Clone)]
pub(crate) struct CachedTranscriptPatterns {
    pub mtime_ns: u128,
    pub byte_len: u64,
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
    while let Ok(true) = read_bounded_line(&mut reader, &mut buf) {
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') { continue; }
        let Ok(val) = parse_json(trimmed) else { continue };
        let Some(obj) = val.as_object() else { continue };
        let rec = extract_turn_record(obj);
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
    let project_name = Path::new(&project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string();
    let (events, anomaly_candidate) = analyze_records(
        &records, &session_id, &project_root, &project_name, (mtime_ns / 1_000_000) as u64, is_swarm_wt,
    );
    Some(CachedTranscriptPatterns { mtime_ns, byte_len, project_root, events, anomaly_candidate })
}

fn infer_project_root(records: &[TranscriptRecordLite]) -> String {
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

// (turn, is_outline, is_aice, line_range)
type SeenReadEntry = (usize, bool, bool, Option<(usize, usize)>);

fn analyze_records(
    records: &[TranscriptRecordLite],
    session_id: &str,
    project_root: &str,
    project_name: &str,
    fallback_ts_ms: u64,
    is_swarm_worktree: bool,
) -> (Vec<RawProblemEvent>, Option<(SessionAnomaly, u64)>) {
    let has_aice = session_has_aice_activity(records);
    let mut events = Vec::new();
    let (mut cur_turn, mut last_ts, mut agent) = (0usize, 0u64, "transcript");
    let (mut read_calls, mut cur_streak, mut max_streak, mut extra_read_turns) = (0usize, 0usize, 0usize, 0usize);
    let mut files_touched = BTreeSet::new();
    let mut seen_reads: BTreeMap<String, Vec<SeenReadEntry>> = BTreeMap::new();
    let mut last_aice_reads: Vec<(usize, String, String)> = Vec::new();
    let mut pending_invs: VecDeque<(usize, PendingInvocation)> = VecDeque::new();
    let mut pending_spill: Option<(usize, String, usize)> = None;
    let mut pending_splice: Option<(usize, String, String)> = None;
    let mut last_cap_reads: Vec<(usize, String, String)> = Vec::new();
    let mut seen_msg_ids = BTreeSet::new();

    for rec in records {
        if rec.timestamp_ms > 0 { last_ts = rec.timestamp_ms; }
        if rec.agent != "transcript" { agent = rec.agent; }
        let is_new_turn = rec.is_assistant_turn
            && rec.message_id.as_ref().is_none_or(|id| seen_msg_ids.insert(id.clone()));
        if is_new_turn {
            cur_turn += 1;
            if !rec.invocations.is_empty() { pending_invs.clear(); }
            let denom = rec.input_tokens + rec.cache_read_tokens;
            let hit_pct = if denom > 0 { (rec.cache_read_tokens as f64 / denom as f64) * 100.0 } else { 100.0 };
            if has_aice && cur_turn >= 2 && hit_pct < CACHE_HIT_DROP_PCT && rec.input_tokens > UNCACHED_SPIKE_THRESHOLD {
                let step = TurnReplayStep {
                    turn: cur_turn, role: "assistant".into(), tool: "llm_turn".into(),
                    summary: format!("in={}t cache={}t ({hit_pct:.1}% hit) out={}t", rec.input_tokens, rec.cache_read_tokens, rec.output_tokens),
                    bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens,
                };
                events.push(raw_pat_ev(
                    "pat:uncached_input_spike", "Uncached input token spike (turn >= 2)", "uncached_input_spike",
                    last_ts, project_root, project_name, session_id, "llm_turn", "transcript", agent,
                    rec.input_tokens, 0, format!("Turn {cur_turn} paid {} uncached input tokens ({hit_pct:.1}% cache hit)", rec.input_tokens), vec![step],
                ));
            }
        }
        let matched_inv = if rec.is_tool_result { pending_invs.pop_front() } else { None };
        if !rec.output_text.is_empty() && has_aice {
            let lower = rec.output_text.to_ascii_lowercase();
            let inv_is_aice = matched_inv.as_ref().is_some_and(|(_, i)| i.is_aice)
                || lower.contains("// file:")
                || (lower.contains("pre-tool hook changed") && lower.contains("aice"));
            if inv_is_aice && (lower.contains("output.txt") || lower.contains("saved to:")) {
                pending_spill = Some((cur_turn, rec.output_text.chars().take(180).collect(), rec.output_bytes));
            }
            if lower.contains("[capped at inline limit")
                || lower.contains("[compacted to :outline")
                || lower.contains("auto-outlined")
            {
                let mut added = false;
                if let Some((_, ref inv)) = matched_inv && inv.is_aice && !inv.targets.is_empty() {
                    last_cap_reads = inv.targets.iter().map(|t| (cur_turn, t.clone(), inv.summary.clone())).collect();
                    added = true;
                }
                if !added && let Some((_, f, s)) = last_aice_reads.last() {
                    last_cap_reads = vec![(cur_turn, f.clone(), s.clone())];
                }
            }
        }
        for inv in &rec.invocations {
            pending_invs.push_back((cur_turn, inv.clone()));
        }
        let (mut turn_read, mut turn_other) = (false, false);
        for call in &rec.calls {
            if call.is_test_cmd { pending_splice = None; }
            for t in &call.targets {
                if !is_sentinel_path(t) && !is_intentional_outside_read(t) { files_touched.insert(norm_target_key(t)); }
            }
            if call.is_read {
                read_calls += 1;
                turn_read = true;
                if has_aice
                    && let Some((sp_turn, ref sp_sum, sp_bytes)) = pending_spill.clone()
                    && call.is_native_read && cur_turn <= sp_turn + 2
                    && call.targets.iter().any(|t| t.to_ascii_lowercase().contains("output.txt"))
                {
                    let replay = vec![
                        TurnReplayStep { turn: sp_turn, role: "tool".into(), tool: "spill_output".into(), summary: sp_sum.clone(), bytes: sp_bytes, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                        TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                    ];
                    events.push(raw_pat_ev(
                        "pat:spill_recovery_turn", "Spill recovery turn (output.txt -> native read)", "spill_recovery_turn",
                        last_ts, project_root, project_name, call.targets.first().map_or(session_id, String::as_str),
                        &call.tool_name, "transcript", agent, rec.input_tokens.max(sp_bytes / 4), 1,
                        format!("Session {session_id} turn {cur_turn} read spilled output.txt after turn {sp_turn}"), replay,
                    ));
                    pending_spill = None;
                }
                for tgt in &call.targets {
                    if is_sentinel_path(tgt) || is_intentional_outside_read(tgt) { continue; }
                    if call.is_native_read && let Some((pt, pf, psum)) = last_aice_reads.iter().rev().find(|(pt, pf, _)| cur_turn <= pt + 1 && targets_match(pf, tgt)) {
                        let replay = vec![
                            TurnReplayStep { turn: *pt, role: "assistant".into(), tool: "aice_read".into(), summary: psum.clone(), bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                            TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                        ];
                        events.push(raw_pat_ev(
                            "pat:aice_to_native_reread", "AICE read followed by native re-read", "aice_to_native_reread",
                            last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent,
                            rec.input_tokens.max(150), 1, format!("Turn {cur_turn} fell back to {} on {tgt} right after turn {pt} aice_read ({pf})", call.tool_name), replay,
                        ));
                    }
                    if call.is_aice && !call.is_outline {
                        if let Some(pos) = last_cap_reads.iter().position(|(ct, cf, _)| cur_turn <= ct + 2 && targets_match(cf, tgt)) {
                            let (ct, _, csum) = last_cap_reads.remove(pos);
                            let replay = vec![
                                TurnReplayStep { turn: ct, role: "assistant".into(), tool: "aice_read".into(), summary: csum, bytes: 0, input_tokens: 0, cache_read_tokens: 0, output_tokens: 0 },
                                TurnReplayStep { turn: cur_turn, role: "assistant".into(), tool: call.tool_name.clone(), summary: call.raw_summary.clone(), bytes: 0, input_tokens: rec.input_tokens, cache_read_tokens: rec.cache_read_tokens, output_tokens: rec.output_tokens },
                            ];
                            events.push(raw_pat_ev(
                                "pat:truncation_pagination_chain", "Truncation pagination chain across turns", "truncation_pagination_chain",
                                last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent,
                                rec.input_tokens.max(150), 1, format!("Turn {cur_turn} paginated {tgt} after inline cap/compaction at turn {ct}"), replay,
                            ));
                        }
                        last_aice_reads.push((cur_turn, tgt.clone(), call.raw_summary.clone()));
                    }
                    let prev_list = seen_reads.entry(norm_target_key(tgt)).or_default();
                    if has_aice && call.is_outline && prev_list.iter().any(|(_, o, _, _)| !o) {
                        events.push(raw_pat_ev("pat:post_read_outline", "Post-read outline on already-read file", "post_read_outline", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 100, 1, format!("Turn {cur_turn} requested outline for {tgt} after full/slice read"), Vec::new()));
                    } else if has_aice && !call.is_outline && prev_list.iter().any(|(_, o, pa, r)| !o && !ranges_disjoint(*r, call.line_range) && (call.is_aice || *pa)) {
                        events.push(raw_pat_ev("pat:duplicate_file_read", "Duplicate file read within same session", "duplicate_file_read", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 150, 1, format!("Turn {cur_turn} re-read {tgt} in session {session_id}"), Vec::new()));
                    }
                    prev_list.push((cur_turn, call.is_outline, call.is_aice, call.line_range));
                    if has_aice && let Some((spt, ref spf, ref spsum)) = pending_splice && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                        events.push(raw_pat_ev("pat:post_splice_re-read", "Immediate post-splice re-read (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 120, 1, format!("Turn {cur_turn} re-read {tgt} right after splice ({spsum}) without running tests"), Vec::new()));
                        pending_splice = None;
                    }
                }
            } else {
                turn_other = true;
                if has_aice && call.is_write && let Some(tgt) = call.targets.first().filter(|t| !is_sentinel_path(t) && !is_intentional_outside_read(t)) {
                    if let Some((spt, ref spf, _)) = pending_splice && cur_turn <= spt + 2 && targets_match(spf, tgt) {
                        events.push(raw_pat_ev("pat:post_splice_re-splice", "Immediate post-splice re-splice (no verify)", "post_splice_reread_or_resplice", last_ts, project_root, project_name, tgt, &call.tool_name, "transcript", agent, 120, 1, format!("Turn {cur_turn} re-spliced {tgt} right after splice at turn {spt} without running tests"), Vec::new()));
                    }
                    pending_splice = Some((cur_turn, tgt.clone(), call.raw_summary.clone()));
                }
            }
        }
        if is_new_turn && turn_read && !turn_other {
            cur_streak += 1;
            if cur_streak > 1 { extra_read_turns += 1; }
            max_streak = max_streak.max(cur_streak);
        } else if turn_other { cur_streak = 0; }
    }
    let eff_ts = if last_ts > 0 { last_ts } else { fallback_ts_ms };
    crate::patterns_transcript_v2::analyze_v2_transcript_patterns(
        records, session_id, project_root, project_name, eff_ts, is_swarm_worktree, &mut events,
    );
    if has_aice && (max_streak >= 3 || extra_read_turns >= 2) {
        events.push(raw_pat_ev("pat:consecutive_read_streak", "Excessive consecutive read streak", "consecutive_read_streak", eff_ts, project_root, project_name, session_id, "read", "transcript", agent, extra_read_turns * 200, extra_read_turns, format!("Session {session_id} hit max_consecutive_read_streak={max_streak}, extra_read_turns={extra_read_turns}"), Vec::new()));
    }
    let anomaly = (has_aice && !files_touched.is_empty() && cur_turn > 0).then(|| (SessionAnomaly {
        session_id: session_id.to_string(), project_root: project_root.to_string(), turns: cur_turn,
        files_touched: files_touched.len(), read_calls,
        turns_per_file: cur_turn as f64 / files_touched.len() as f64,
        reads_per_file: read_calls as f64 / files_touched.len() as f64,
        max_consecutive_read_streak: max_streak, extra_read_turns,
    }, eff_ts));
    (events, anomaly)
}
