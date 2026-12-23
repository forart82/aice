use std::collections::BTreeSet;

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_util::{norm_target_key, targets_match};
use crate::project_filter::normalize_root;

const DENIAL_DEDUP_WINDOW_MS: u64 = 600_000;
const POST_SPLICE_DEDUP_WINDOW_MS: u64 = 120_000;

/// Deduplicates identical events inherited across forked swarm worker transcripts by
/// `(timestamp_ms, category, normalized_key)` while keeping zero-timestamp synthetic fixtures distinct.
pub(crate) fn dedup_forked_transcript_events(events: Vec<RawProblemEvent>) -> Vec<RawProblemEvent> {
    let mut seen: BTreeSet<(u64, String, String)> = BTreeSet::new();
    let mut out = Vec::with_capacity(events.len());
    for ev in events {
        let ts = ev.occurrence.timestamp_ms;
        if ts == 0 {
            out.push(ev);
            continue;
        }
        let norm_key = fork_normalized_key(&ev);
        if seen.insert((ts, ev.category.clone(), norm_key)) {
            out.push(ev);
        }
    }
    out
}

fn fork_normalized_key(ev: &RawProblemEvent) -> String {
    let o = &ev.occurrence;
    let proj = normalize_root(&o.project_root);
    match ev.category.as_str() {
        "cli_command_timeout_bg"
        | "chained_aice_cli_spill"
        | "hook_forced_help_turn"
        | "hallucinated_cli_flag"
        | "client_mcp_error"
        | "disabled_project_turn1_trap" => {
            let replay_sig = o
                .turn_replay
                .first()
                .map(|s| s.summary.trim().to_ascii_lowercase())
                .unwrap_or_else(|| strip_session_id(&o.message, &o.file_path));
            format!("{proj}|{}|{replay_sig}", o.operation)
        }
        "uncached_input_spike" => {
            format!("{proj}|{}", o.wasted_tokens)
        }
        "hook_denial_storm" | "swarm_no_mcp_cli_fallback" | "swarm_silent_native_bypass" => {
            format!("{proj}|{}|{}", o.operation, o.wasted_tokens)
        }
        _ => {
            format!("{proj}|{}|{}", o.operation, norm_target_key(&o.file_path))
        }
    }
}

fn strip_session_id(msg: &str, session_id: &str) -> String {
    let cleaned = if !session_id.is_empty() {
        msg.replace(session_id, "<sid>")
    } else {
        msg.to_string()
    };
    cleaned.trim().to_ascii_lowercase()
}

/// Deduplicates `hook_denial_storm` and `post_splice_reread_or_resplice` across ledger
/// (`gains.jsonl`/`routing.jsonl`) and transcript sources so the same incident is never double-counted.
pub(crate) fn merge_and_dedup_cross_source(
    errors_pats: &[RawProblemEvent],
    gains_pats: &[RawProblemEvent],
    routing_pats: &[RawProblemEvent],
    transcript_pats: &[RawProblemEvent],
    health_events: Vec<RawProblemEvent>,
) -> Vec<RawProblemEvent> {
    let mut tr_storms: Vec<(String, u64)> = Vec::new();
    for ev in transcript_pats {
        if ev.category == "hook_denial_storm" {
            tr_storms.push((normalize_root(&ev.occurrence.project_root), ev.occurrence.timestamp_ms));
        }
    }

    let mut gain_post_splices: Vec<(String, String, String, u64)> = Vec::new();
    for ev in gains_pats {
        if ev.category == "post_splice_reread_or_resplice" {
            gain_post_splices.push((
                ev.fingerprint.clone(),
                normalize_root(&ev.occurrence.project_root),
                ev.occurrence.file_path.clone(),
                ev.occurrence.timestamp_ms,
            ));
        }
    }

    let mut out = Vec::with_capacity(
        errors_pats.len()
            + gains_pats.len()
            + routing_pats.len()
            + transcript_pats.len()
            + health_events.len(),
    );
    out.extend(errors_pats.iter().cloned());
    out.extend(gains_pats.iter().cloned());

    // Keep routing events unless a richer transcript hook_denial_storm already covers the same 10m project window.
    for ev in routing_pats {
        if ev.category == "hook_denial_storm" {
            let root = normalize_root(&ev.occurrence.project_root);
            let ts = ev.occurrence.timestamp_ms;
            let dup = tr_storms.iter().any(|(tr_root, tr_ts)| {
                *tr_root == root
                    && (*tr_ts == 0 || ts == 0 || tr_ts.abs_diff(ts) <= DENIAL_DEDUP_WINDOW_MS)
            });
            if dup {
                continue;
            }
        }
        out.push(ev.clone());
    }

    // Keep transcript events unless gains.jsonl already emitted the exact same post-splice event within 120s.
    for ev in transcript_pats {
        if ev.category == "post_splice_reread_or_resplice" {
            let root = normalize_root(&ev.occurrence.project_root);
            let ts = ev.occurrence.timestamp_ms;
            let dup = gain_post_splices.iter().any(|(fp, g_root, g_file, g_ts)| {
                *fp == ev.fingerprint
                    && *g_root == root
                    && targets_match(g_file, &ev.occurrence.file_path)
                    && (*g_ts == 0 || ts == 0 || g_ts.abs_diff(ts) <= POST_SPLICE_DEDUP_WINDOW_MS)
            });
            if dup {
                continue;
            }
        }
        out.push(ev.clone());
    }

    out.extend(health_events);
    out
}
