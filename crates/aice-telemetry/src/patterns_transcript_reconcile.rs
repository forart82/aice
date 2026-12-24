use std::collections::{BTreeMap, BTreeSet};

use crate::patterns_transcript_extract::PendingInvocation;
use crate::patterns_transcript_reads::{
    FileOutputFingerprint, FileOutputSection, PendingDupEvent, SeenReadEntry, TranscriptEventLog,
};
use crate::patterns_transcript_util::{selectors_disjoint, targets_match};

pub(crate) fn fingerprint_proves_disk_change(
    prev: &SeenReadEntry,
    cur_req_range: Option<(usize, usize)>,
    cur_sym: Option<&str>,
    cur_fp: &FileOutputFingerprint,
) -> bool {
    let Some(ref prev_fp) = prev.fp else { return false };
    let prev_unranged = prev.req_range.is_none() && prev.symbol.is_none();
    let cur_unranged = cur_req_range.is_none() && cur_sym.is_none();
    let same_sel = prev.req_range == cur_req_range && prev.symbol.as_deref() == cur_sym;
    if same_sel && let (Some(ps), Some(cs)) = (prev_fp.span, cur_fp.span) && ps != cs {
        return true;
    }
    if prev_unranged && let (Some((_, pe)), Some((_, ce))) = (prev_fp.span, cur_fp.span) && ce > pe {
        return true;
    }
    if cur_unranged && let (Some((_, pe)), Some((_, ce))) = (prev_fp.span, cur_fp.span) && pe > ce {
        return true;
    }
    let comparable = match (prev_fp.span, cur_fp.span) {
        (Some(ps), Some(cs)) => ps == cs,
        (None, None) => prev_unranged && cur_unranged,
        _ => false,
    };
    comparable
        && !prev_fp.is_capped
        && !cur_fp.is_capped
        && !prev_fp.body_truncated
        && !cur_fp.body_truncated
        && prev_fp.body_hash != cur_fp.body_hash
}

fn find_pending_dup_pos(
    dups: &[PendingDupEvent],
    target: &str,
    inv_turn: Option<usize>,
    inv_idx: Option<usize>,
    span: Option<(usize, usize)>,
) -> Option<usize> {
    let matches_inv = |d: &PendingDupEvent| {
        targets_match(&d.target_key, target)
            && inv_turn.is_none_or(|t| d.turn == t)
            && inv_idx.is_none_or(|ii| d.inv_idx == ii)
    };
    if span.is_some()
        && let Some(p) = dups.iter().rposition(|d| matches_inv(d) && d.req_range == span)
    {
        return Some(p);
    }
    dups.iter().rposition(matches_inv)
}

fn attach_seen_fp(
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    sec: &FileOutputSection,
    inv_turn: Option<usize>,
    inv_idx: Option<usize>,
    fp: &FileOutputFingerprint,
) {
    for (k, list) in seen_reads.iter_mut() {
        if !targets_match(k, &sec.path) {
            continue;
        }
        let pos = match (inv_turn, inv_idx) {
            (Some(t), Some(ii)) => list
                .iter()
                .rposition(|e| e.turn == t && e.inv_idx == ii && e.req_range == sec.span && e.fp.is_none())
                .or_else(|| list.iter().rposition(|e| e.turn == t && e.inv_idx == ii && e.fp.is_none()))
                .or_else(|| list.iter().rposition(|e| e.turn == t && e.inv_idx == ii)),
            (Some(t), None) => list
                .iter()
                .rposition(|e| e.turn == t && e.fp.is_none())
                .or_else(|| list.iter().rposition(|e| e.turn == t)),
            _ => list.len().checked_sub(1),
        };
        if let Some(i) = pos {
            list[i].fp = Some(fp.clone());
        }
    }
}

fn mark_outlined_and_retract(
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    target: &str,
    inv_turn: Option<usize>,
    inv_idx: Option<usize>,
    ev_log: &mut TranscriptEventLog,
    claimed_turns: &mut BTreeSet<usize>,
) {
    for (k, list) in seen_reads.iter_mut() {
        if !targets_match(k, target) {
            continue;
        }
        if let Some(t) = inv_turn {
            for e in list.iter_mut().rev() {
                if e.turn == t && inv_idx.is_none_or(|ii| e.inv_idx == ii) {
                    e.is_outline = true;
                }
            }
        } else if let Some(last) = list.last_mut() {
            last.is_outline = true;
        }
    }
    while let Some(pos) = find_pending_dup_pos(&ev_log.pending_dups, target, inv_turn, inv_idx, None) {
        let dup = ev_log.pending_dups.remove(pos);
        ev_log.retract(dup.event_idx, dup.turn, claimed_turns);
    }
}

pub(crate) fn reconcile_read_sections(
    sections: &[FileOutputSection],
    any_outline_banner: bool,
    matched_inv: Option<&(usize, PendingInvocation)>,
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    ev_log: &mut TranscriptEventLog,
    claimed_turns: &mut BTreeSet<usize>,
) {
    let inv_turn = matched_inv.map(|(t, _)| *t);
    let inv_idx = matched_inv.map(|(_, i)| i.inv_idx);
    if sections.is_empty() {
        if any_outline_banner && let Some((_, inv)) = matched_inv {
            for t in &inv.targets {
                mark_outlined_and_retract(seen_reads, t, inv_turn, inv_idx, ev_log, claimed_turns);
            }
        }
        return;
    }
    for sec in sections {
        if sec.is_outlined {
            mark_outlined_and_retract(seen_reads, &sec.path, inv_turn, inv_idx, ev_log, claimed_turns);
            continue;
        }
        let fp = FileOutputFingerprint {
            span: sec.span,
            body_hash: sec.body_hash,
            is_capped: sec.is_capped,
            body_truncated: sec.body_truncated,
        };
        attach_seen_fp(seen_reads, sec, inv_turn, inv_idx, &fp);
        let Some(pos) = find_pending_dup_pos(&ev_log.pending_dups, &sec.path, inv_turn, inv_idx, sec.span) else {
            continue;
        };
        let dup = ev_log.pending_dups.remove(pos);
        let (mut max_ov, mut max_chg) = (None::<usize>, None::<usize>);
        for (k, list) in seen_reads.iter() {
            if !targets_match(k, &dup.target_key) {
                continue;
            }
            for e in list {
                if e.turn >= dup.turn || e.is_outline
                    || selectors_disjoint(e.eff_range, e.symbol.as_deref(), dup.req_range, dup.symbol.as_deref())
                {
                    continue;
                }
                max_ov = Some(max_ov.map_or(e.turn, |m| m.max(e.turn)));
                if fingerprint_proves_disk_change(e, dup.req_range, dup.symbol.as_deref(), &fp) {
                    max_chg = Some(max_chg.map_or(e.turn, |m| m.max(e.turn)));
                }
            }
        }
        if let Some(ov_turn) = max_ov && max_chg == Some(ov_turn) {
            ev_log.retract(dup.event_idx, dup.turn, claimed_turns);
            for (k, list) in seen_reads.iter_mut() {
                if targets_match(k, &dup.target_key) {
                    list.retain(|e| e.turn > ov_turn);
                }
            }
        }
    }
}
