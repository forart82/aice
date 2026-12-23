use std::collections::BTreeMap;

use crate::patterns_transcript_args::extract_next_cursors;
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite};
use crate::patterns_transcript_rules::{
    is_client_mcp_error_text, is_cmd_failure_record, is_error_record, is_standalone_aice_cli_cmd,
};
use crate::patterns_transcript_util::{extract_spill_step_index, norm_target_key, targets_match};

pub(crate) type SeenReadEntry = (usize, bool, bool, Option<(usize, usize)>, Option<String>);
pub(crate) type PendingSpill = (usize, Option<u64>, bool, String, usize);

#[allow(clippy::too_many_arguments)]
pub(crate) fn process_tool_result(
    rec: &TranscriptRecordLite,
    cur_turn: usize,
    matched_inv: Option<&(usize, PendingInvocation)>,
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    last_aice_reads: &mut Vec<(usize, String, String)>,
    pending_spills: &mut Vec<PendingSpill>,
    last_cap_reads: &mut Vec<(usize, String, String)>,
) {
    let lower = rec.output_text.to_ascii_lowercase();
    let err_l = if !rec.error_text.is_empty() {
        rec.error_text.to_ascii_lowercase()
    } else {
        lower.clone()
    };
    let inv_mcp = matched_inv.is_some_and(|(_, i)| i.is_aice_mcp);
    let failed_res = is_error_record(rec)
        || is_cmd_failure_record(rec)
        || is_client_mcp_error_text(&err_l, inv_mcp)
        || err_l.contains("outside allowed project roots")
        || err_l.contains("aice is disabled");
    if failed_res && let Some((inv_t, inv)) = matched_inv {
        if inv.is_aice || inv.is_aice_mcp {
            last_aice_reads
                .retain(|(pt, pf, _)| !(*pt == *inv_t && inv.targets.iter().any(|t| targets_match(pf, t))));
        }
        for t in &inv.targets {
            if let Some(entries) = seen_reads.get_mut(&norm_target_key(t)) {
                entries.retain(|(pt, _, _, _, _)| *pt != *inv_t);
            }
        }
    }
    if rec.output_text.is_empty() {
        return;
    }
    // #04: Clamp recorded seen_reads end-line to AICE's delivered truncation cursor.
    for (cfile, next_start) in extract_next_cursors(&rec.output_text) {
        let delivered_end = next_start.saturating_sub(1);
        for (k, list) in seen_reads.iter_mut() {
            if targets_match(k, &cfile)
                && let Some(last) = list.last_mut()
            {
                last.3 = Some(match last.3 {
                    Some((s, e)) => (s, e.min(delivered_end).max(s)),
                    None => (1, delivered_end.max(1)),
                });
            }
        }
    }
    let inv_is_aice = match matched_inv {
        Some((_, i)) => i.is_aice_mcp || (i.is_aice && is_standalone_aice_cli_cmd(&i.raw_cmd)),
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
        pending_spills.push((
            cur_turn,
            path_step.or(rec.step_index),
            path_step.is_some(),
            rec.output_text.chars().take(1_024).collect(),
            rec.output_bytes,
        ));
    }
    if lower.contains("[capped at inline limit")
        || lower.contains("[compacted to :outline")
        || lower.contains("auto-outlined")
    {
        if let Some((_, inv)) = matched_inv
            && inv.is_aice
            && !inv.targets.is_empty()
        {
            *last_cap_reads = inv
                .targets
                .iter()
                .map(|t| (cur_turn, t.clone(), inv.summary.clone()))
                .collect();
        } else if let Some((_, f, s)) = last_aice_reads.last() {
            *last_cap_reads = vec![(cur_turn, f.clone(), s.clone())];
        }
    }
}
