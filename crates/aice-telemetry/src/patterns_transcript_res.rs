use std::collections::BTreeMap;

use crate::patterns::is_sentinel_path;
use crate::patterns_transcript_args::{
    extract_next_cursors, parse_lines_param, strip_selector_suffix,
};
use crate::patterns_transcript_extract::{PendingInvocation, TranscriptRecordLite};
use crate::patterns_transcript_hydrate::{clamp_seen_reads_for_cursors, is_splice_failure_output};
use crate::patterns_transcript_rules::{
    is_client_mcp_error_text, is_cmd_failure_record, is_error_record,
};
use crate::patterns_transcript_util::{extract_spill_step_index, norm_target_key, targets_match};

pub(crate) type SeenReadEntry = (usize, usize, bool, bool, Option<(usize, usize)>, Option<String>);
pub(crate) type PendingSpill = (usize, Option<u64>, bool, String, usize);
pub(crate) type CapReadEntry = (usize, String, String, Option<usize>);

/// Bounds stored tool output while preserving head, tail, and any middle AICE file/cap/outline/error banners
/// so `8.8KB+` capped reads never lose trailing `next: <file>:L...` cursors.
pub(crate) fn clip_output_preserving_signals(s: &str) -> String {
    if s.len() <= 4_096 { return s.to_string(); }
    let mut head_end = s.len().min(2_400);
    while head_end > 0 && !s.is_char_boundary(head_end) { head_end -= 1; }
    if head_end < s.len() && head_end > 0 && s.as_bytes()[head_end - 1] != b'\n'
        && let Some(nl) = s[..head_end].rfind('\n')
    {
        head_end = nl + 1;
    }
    let mut tail_start = s.len().saturating_sub(1_500).max(head_end);
    while tail_start < s.len() && !s.is_char_boundary(tail_start) { tail_start += 1; }
    if tail_start > head_end && s.as_bytes()[tail_start - 1] != b'\n' {
        let line_start = s[head_end..tail_start].rfind('\n').map_or(head_end, |i| head_end + i + 1);
        if tail_start - line_start <= 512 {
            tail_start = line_start;
        } else if let Some(off) = s[tail_start..].find('\n') {
            tail_start += off + 1;
        }
    }
    let mut out = String::with_capacity(6_000);
    out.push_str(&s[..head_end]);
    if !out.ends_with('\n') { out.push('\n'); }
    let mut mid_budget = 2_400usize;
    for line in s[head_end..tail_start].lines() {
        let t = line.trim();
        let tl = t.to_ascii_lowercase();
        if t.starts_with("// file:")
            || is_outline_banner_line(line)
            || tl.contains("[capped at inline limit")
            || tl.contains("next:")
            || t.contains("❌ Error splicing")
            || t.starts_with("ERR ")
            || tl.contains("showing binary file of type")
        {
            let take = line.len().min(mid_budget);
            if take == 0 { break; }
            let mut end = take;
            while end > 0 && !line.is_char_boundary(end) { end -= 1; }
            out.push_str(&line[..end]);
            out.push('\n');
            mid_budget = mid_budget.saturating_sub(end + 1);
        }
    }
    out.push_str(&s[tail_start..]);
    out
}

/// Extracts `=== <path>[:selector] ===` file targets from `aice splice` heredoc bodies before stripping.
pub(crate) fn extract_splice_heredoc_targets(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in cmd.lines() {
        let Some(inner) = line.trim().strip_prefix("===").and_then(|s| s.strip_suffix("===")) else { continue };
        let tok = inner.split_whitespace().next().unwrap_or("").trim_matches(['"', '\'']);
        let path_part = match tok.get(2..).and_then(|r| r.find(':')) { Some(p) => &tok[..2 + p], None => tok };
        if path_part.is_empty() || is_sentinel_path(path_part) { continue; }
        let s = path_part.to_string();
        if !out.contains(&s) { out.push(s); if out.len() >= 8 { break; } }
    }
    out
}

/// Extracts segment-level CLI `--lines <range>` / `--lines=<range>` without smearing path `:L` suffixes.
pub(crate) fn extract_cli_lines_flag(seg_txt: &str) -> Option<(usize, usize)> {
    let mut toks = seg_txt.split_whitespace();
    while let Some(tok) = toks.next() {
        if let Some(rest) = tok.strip_prefix("--lines=")
            && let Some(r) = parse_lines_param(rest)
        {
            return Some(r);
        } else if matches!(tok, "--lines" | "-L")
            && let Some(next) = toks.next()
            && let Some(r) = parse_lines_param(next)
        {
            return Some(r);
        }
    }
    None
}

fn is_outline_banner_line(raw_line: &str) -> bool {
    if raw_line.starts_with([' ', '\t']) { return false; }
    let tl = raw_line.trim().to_ascii_lowercase();
    tl.starts_with("// [compacted to :outline") || tl.starts_with("[compacted to :outline")
        || tl.starts_with("// auto-outlined") || tl.starts_with("auto-outlined ")
}

fn classify_output_sections(output: &str) -> (Vec<String>, Vec<String>, bool, bool, bool) {
    let (mut outlined, mut body_capped) = (Vec::new(), Vec::new());
    let (mut has_headers, mut any_outline, mut any_cap) = (false, false, false);
    let (mut cur_file, mut sec_outlined, mut sec_capped) = (None::<String>, false, false);
    let flush = |cf: &mut Option<String>, so: bool, sc: bool, ol: &mut Vec<String>, bc: &mut Vec<String>| {
        if let Some(f) = cf.take() {
            if so {
                ol.push(f);
            } else if sc {
                bc.push(f);
            }
        }
    };
    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if let Some(rest) = trimmed.strip_prefix("// file:") {
            flush(&mut cur_file, sec_outlined, sec_capped, &mut outlined, &mut body_capped);
            has_headers = true;
            sec_outlined = false;
            sec_capped = false;
            let tok = rest.split_whitespace().next().unwrap_or("").trim_end_matches(':');
            let f = strip_selector_suffix(tok);
            if !f.is_empty() {
                cur_file = Some(f);
            }
            continue;
        }
        if is_outline_banner_line(raw_line) {
            sec_outlined = true;
            any_outline = true;
        }
        if trimmed.to_ascii_lowercase().contains("[capped at inline limit") {
            sec_capped = true;
            any_cap = true;
        }
    }
    flush(&mut cur_file, sec_outlined, sec_capped, &mut outlined, &mut body_capped);
    (outlined, body_capped, has_headers, any_outline, any_cap)
}

fn mark_seen_read_outlined(
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    target: &str,
    inv_turn: Option<usize>,
) {
    for (k, list) in seen_reads.iter_mut() {
        if !targets_match(k, target) { continue; }
        if let Some(t) = inv_turn {
            for entry in list.iter_mut().rev() { if entry.0 == t { entry.2 = true; } }
        } else if let Some(last) = list.last_mut() {
            last.2 = true;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn process_tool_result(
    rec: &TranscriptRecordLite,
    cur_turn: usize,
    eff_ts: u64,
    matched_inv: Option<&(usize, PendingInvocation)>,
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    last_aice_reads: &mut Vec<(usize, String, String)>,
    pending_spills: &mut Vec<PendingSpill>,
    last_cap_reads: &mut Vec<CapReadEntry>,
    pending_splice: &mut Option<(usize, String, String)>,
    cleared_splices: &mut Vec<(u64, String)>,
) {
    let lower = rec.output_text.to_ascii_lowercase();
    let err_l = if !rec.error_text.is_empty() { rec.error_text.to_ascii_lowercase() } else { lower.clone() };
    let inv_mcp = matched_inv.is_some_and(|(_, i)| i.is_aice_mcp);
    let failed_res = is_error_record(rec)
        || is_cmd_failure_record(rec)
        || is_client_mcp_error_text(&err_l, inv_mcp)
        || err_l.contains("outside allowed project roots")
        || err_l.contains("aice is disabled");
    let splice_failed = failed_res || is_splice_failure_output(&rec.output_text);
    if splice_failed && let Some((spt, ref spf, _)) = *pending_splice {
        let matches_pending = match matched_inv {
            Some((inv_t, inv)) => {
                (inv.is_write || is_splice_failure_output(&rec.output_text))
                    && (*inv_t == spt || inv.targets.iter().any(|t| targets_match(spf, t)))
            }
            None => spt == cur_turn,
        };
        if matches_pending {
            cleared_splices.push((eff_ts, norm_target_key(spf)));
            *pending_splice = None;
        }
    }
    if failed_res && let Some((inv_t, inv)) = matched_inv {
        if inv.is_aice || inv.is_aice_mcp {
            last_aice_reads
                .retain(|(pt, pf, _)| !(*pt == *inv_t && inv.targets.iter().any(|t| targets_match(pf, t))));
        }
        for t in &inv.targets {
            if let Some(entries) = seen_reads.get_mut(&norm_target_key(t)) {
                entries.retain(|e| !(e.0 == *inv_t && e.1 == inv.inv_idx));
            }
        }
    }
    if rec.output_text.is_empty() {
        return;
    }
    let (outlined_files, body_capped_files, has_file_headers, any_outline_banner, any_cap_banner) =
        classify_output_sections(&rec.output_text);
    let inv_turn = matched_inv.map(|(t, _)| *t);
    let inv_idx = matched_inv.map(|(_, i)| i.inv_idx);
    if has_file_headers {
        for of in &outlined_files {
            mark_seen_read_outlined(seen_reads, of, inv_turn);
        }
    } else if any_outline_banner && let Some((_, inv)) = matched_inv {
        for t in &inv.targets {
            mark_seen_read_outlined(seen_reads, t, inv_turn);
        }
    }
    let cursors = extract_next_cursors(&rec.output_text);
    clamp_seen_reads_for_cursors(seen_reads, &cursors, inv_turn, inv_idx);
    let inv_is_aice = match matched_inv {
        Some((_, i)) => i.is_aice_mcp || (i.is_aice && i.is_standalone_aice),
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
            cur_turn, path_step.or(rec.step_index), path_step.is_some(),
            rec.output_text.chars().take(1_024).collect(), rec.output_bytes,
        ));
    }
    if any_cap_banner {
        let is_sec_outlined = |f: &str| outlined_files.iter().any(|of| targets_match(of, f));
        let cursor_for = |f: &str| cursors.iter().find(|(cf, _)| targets_match(cf, f)).map(|(_, ns)| *ns);
        let capped: Vec<CapReadEntry> = if let Some((_, inv)) = matched_inv {
            if inv.is_aice && !inv.is_outline {
                let is_inv_outlined = |f: &str| {
                    inv.targets.iter().enumerate().any(|(i, t)| inv.target_is_outline(i) && targets_match(t, f))
                };
                if has_file_headers {
                    let mut src: Vec<(String, Option<usize>)> = if !cursors.is_empty() {
                        cursors.iter().map(|(cf, ns)| (cf.clone(), Some(*ns))).collect()
                    } else {
                        body_capped_files.into_iter().map(|cf| (cf, None)).collect()
                    };
                    if rec.output_text.contains("<truncated ") {
                        for (i, t) in inv.targets.iter().enumerate() {
                            if !inv.target_is_outline(i) && !src.iter().any(|(s, _)| targets_match(s, t)) {
                                src.push((t.clone(), None));
                            }
                        }
                    }
                    src.into_iter()
                        .filter(|(cf, _)| !is_inv_outlined(cf) && !is_sec_outlined(cf))
                        .map(|(cf, ns)| (cur_turn, cf, inv.summary.clone(), ns))
                        .collect()
                } else if !any_outline_banner {
                    inv.targets.iter().enumerate()
                        .filter(|(i, t)| !inv.target_is_outline(*i) && (cursors.is_empty() || cursor_for(t).is_some()))
                        .map(|(_, t)| (cur_turn, t.clone(), inv.summary.clone(), cursor_for(t)))
                        .collect()
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        } else if !any_outline_banner && let Some((_, f, s)) = last_aice_reads.last() && !is_sec_outlined(f) {
            vec![(cur_turn, f.clone(), s.clone(), cursor_for(f))]
        } else {
            Vec::new()
        };
        if !capped.is_empty() {
            for item in capped {
                if !last_cap_reads.iter().any(|(t, f, _, ns)| *t == item.0 && targets_match(f, &item.1) && *ns == item.3) {
                    last_cap_reads.push(item);
                }
            }
            if last_cap_reads.len() > 128 {
                let excess = last_cap_reads.len() - 128;
                last_cap_reads.drain(..excess);
            }
        }
    }
}
