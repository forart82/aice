use aice_aice_ir::IR_READ_ONLY_TAG;
use aice_governance::{OutputSurface, ReadOp};

use crate::budget::{is_coding_agent_env, is_interactive_tty, resolve_cli_agent_cap_for_test};
use crate::budget_fill::{BudgetCandidate, BudgetFillOutcome, water_fill_quotas};
use crate::budget_fill_cand::{has_usable_outline, is_short_file_candidate};
use crate::inline_cap_meta::{
    SHED_STAGES, is_aice_metadata_line, parse_range_tag, parse_single_line_tag, parse_slice_header, shed_header_lines,
};
use crate::render_single::AUTO_OUTLINE_MIN_LINES;

pub(crate) fn resolve_inline_cap(
    surface: OutputSurface, op: &ReadOp, cand_count: usize, has_explicit_selectors: bool,
) -> Option<usize> {
    let agent_env = surface == OutputSurface::Cli && is_coding_agent_env();
    let tty = surface != OutputSurface::Cli || is_interactive_tty();
    resolve_cli_agent_cap_for_test(
        surface, op.full, op.raw, op.json, op.max_tokens.is_some(),
        cand_count, has_explicit_selectors, agent_env, tty,
    )
}

/// Strips AICE headers and truncation/omission footers from a truncated read bundle
/// so `realistic_native_payload` reflects only delivered body content (never omitted bytes).
pub(crate) fn delivered_body_for_truncated_read(bundle: &str) -> String {
    let mut out = Vec::new();
    let mut in_header = false;
    for line in bundle.lines() {
        if line.starts_with("// file: ") {
            in_header = true;
            continue;
        }
        if in_header && (is_aice_metadata_line(line) || parse_slice_header(line).is_some()) {
            continue;
        }
        in_header = false;
        if line == "// ..."
            || line.starts_with("// ... [capped at inline limit")
            || line.starts_with("// ... [truncated")
            || (line.starts_with("// +") && line.contains("omitted"))
        {
            continue;
        }
        out.push(line);
    }
    if out.is_empty() { String::new() } else { format!("{}\n", out.join("\n")) }
}

struct ByteSlot {
    orig_idx: usize,
    header: String,
    current: String,
    outline: Option<String>,
    compacted: bool,
}

impl ByteSlot {
    fn new(idx: usize, cand: &BudgetCandidate) -> Self {
        let header = if cand.emitted.starts_with(&cand.header) { cand.header.clone() } else { String::new() };
        Self { orig_idx: idx, header, current: cand.emitted.clone(), outline: usable_outline_body(cand), compacted: false }
    }

    fn shed(&mut self, pred: fn(&str) -> bool) {
        let new_hdr = shed_header_lines(&self.header, pred);
        if new_hdr.len() != self.header.len() {
            self.current = format!("{new_hdr}{}", &self.current[self.header.len()..]);
            self.header = new_hdr;
        }
    }
}

fn usable_outline_body(cand: &BudgetCandidate) -> Option<String> {
    if !has_usable_outline(cand) {
        return None;
    }
    let body = format!("// [compacted to :outline to fit token budget]\n{}", cand.outline_text);
    (cand.header.len() + body.len() < cand.emitted.len()).then_some(body)
}

fn joined_len(slots: &[ByteSlot]) -> usize {
    let sum: usize = slots.iter().map(|s| s.current.len()).sum();
    sum.saturating_add(slots.len().saturating_sub(1))
}

struct LineStates { states: Vec<(usize, Option<usize>)>, file_end: Option<usize>, min_keep: usize }

fn build_line_states(header: &str, lines: &[&str]) -> LineStates {
    let header_range = parse_range_tag(header, " [L").or_else(|| parse_range_tag(header, "[L"));
    let (file_start, file_end) = (header_range.map_or(1, |(s, _)| s), header_range.map(|(_, e)| e));
    let hdr_count = header.lines().count().min(lines.len());
    // IR / idiom-folded bodies do not map 1:1 to disk lines: never advance the cursor on them
    // (callers swap in the native body first; this is the conservative no-lost-lines fallback).
    let ir_body = header.contains(IR_READ_ONLY_TAG) || lines.iter().take(hdr_count).any(|l| l.starts_with("// idioms:"));
    let is_outline = lines.iter().skip(hdr_count).take(2)
        .any(|l| l.starts_with("// [compacted to :outline") || l.starts_with("// Auto-outlined "));
    let (mut min_keep, mut init_start, mut init_end) = (hdr_count, file_start, file_end);
    while min_keep < lines.len() {
        let ln = lines[min_keep];
        if let Some((s, e)) = parse_slice_header(ln) {
            if min_keep == hdr_count || lines[hdr_count..min_keep].iter().all(|p| is_aice_metadata_line(p)) {
                (init_start, init_end) = (s, Some(e));
            }
            min_keep += 1;
        } else if is_aice_metadata_line(ln) {
            min_keep += 1;
        } else {
            break;
        }
    }
    let mut states = Vec::with_capacity(lines.len() + 1);
    let (mut cur_line, mut cur_end) = (init_start, init_end);
    states.push((cur_line, cur_end));
    for (i, &ln) in lines.iter().enumerate() {
        if i >= hdr_count {
            if is_outline {
                if let Some((_, e)) = parse_range_tag(ln, "[L") { cur_line = e.saturating_add(1); }
                else if let Some(s) = parse_single_line_tag(ln) { cur_line = s.saturating_add(1); }
                cur_end = file_end;
            } else if let Some((s, e)) = parse_slice_header(ln) {
                (cur_line, cur_end) = (s, Some(e));
            } else if !is_aice_metadata_line(ln) && !ir_body {
                cur_line = cur_line.saturating_add(1);
            }
        }
        states.push((cur_line, cur_end));
    }
    LineStates { states, file_end, min_keep: min_keep.min(lines.len()) }
}

fn trim_slot_to_bytes(rel_path: &str, header: &str, text: &str, quota: usize, cli_full_hint: bool) -> String {
    if text.len() <= quota { return text.to_string(); }
    let lines: Vec<&str> = text.lines().collect();
    let LineStates { states, file_end, min_keep } = build_line_states(header, &lines);
    let full_opt = if cli_full_hint { ", or pass --full" } else { "" };

    let make_footer = |kept_total: usize| -> String {
        let idx = kept_total.min(lines.len());
        let (next_ln, end_line) = states[idx];
        match end_line {
            Some(end) if next_ln <= end => {
                format!("// ... [capped at inline limit; next: {rel_path}:L{next_ln}-L{end}{full_opt}]\n")
            }
            Some(_) => {
                if let Some((s, e)) = lines.get(idx).and_then(|h| parse_slice_header(h)) {
                    return format!("// ... [capped at inline limit; next: {rel_path}:L{s}-L{e}{full_opt}]\n");
                }
                match file_end {
                    Some(fe) if next_ln <= fe => format!("// ... [capped at inline limit; next: {rel_path}:L{next_ln}-L{fe}{full_opt}]\n"),
                    _ => format!("// ... [capped at inline limit{full_opt}]\n"),
                }
            }
            None => format!("// ... [capped at inline limit; next: {rel_path}:L{next_ln}-L{}{full_opt}]\n", next_ln.saturating_add(150)),
        }
    };

    let build = |k: usize, footer: &str| -> String {
        let mut s = lines[..k].join("\n");
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(footer);
        s
    };

    let mut lo = min_keep;
    let mut hi = lines.len();
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let footer = make_footer(mid);
        if build(mid, &footer).len() <= quota {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let primary = build(lo, &make_footer(lo));
    if primary.len() <= quota {
        return primary;
    }
    let fallback = build(lo, "// ...\n");
    if fallback.len() <= quota {
        return fallback;
    }
    let mut end = quota.min(fallback.len());
    while end > 0 && !fallback.is_char_boundary(end) {
        end -= 1;
    }
    fallback[..end].to_string()
}

pub(crate) fn greedy_cap_bundle_to_bytes(
    items: &[BudgetCandidate],
    mut outcome: BudgetFillOutcome,
    max_bytes: usize,
    topo_prio: bool,
    surface: OutputSurface,
) -> BudgetFillOutcome {
    if outcome.bundle.len() <= max_bytes || outcome.included_indices.is_empty() {
        return outcome;
    }

    let mut slots: Vec<ByteSlot> =
        outcome.included_indices.iter().map(|&idx| ByteSlot::new(idx, &items[idx])).collect();

    // Phase 0: Metadata-first shedding (`// git:` -> `// also-in:` -> `// uses:`) before any code loss.
    for pred in SHED_STAGES {
        if joined_len(&slots) <= max_bytes {
            break;
        }
        for slot in &mut slots {
            slot.shed(pred);
        }
    }

    // Phase 1: Greedy single-file compaction (largest byte savings among overflowing slots)
    // so smaller files within their fair byte share ALWAYS stay 100% FULL.
    while joined_len(&slots) > max_bytes {
        let cur_total = joined_len(&slots);
        let sep_bytes = slots.len().saturating_sub(1);
        let avail = max_bytes.saturating_sub(sep_bytes);
        let demands: Vec<usize> = slots.iter().map(|s| s.current.len()).collect();
        let quotas = water_fill_quotas(&demands, avail);
        let pick = (0..slots.len())
            .filter(|&i| !slots[i].compacted && !is_short_file_candidate(&items[slots[i].orig_idx]) && slots[i].outline.is_some() && slots[i].current.len() > quotas[i])
            .max_by_key(|&i| {
                let out_len = slots[i].outline.as_ref().map_or(slots[i].current.len(), String::len);
                let savings = slots[i].current.len().saturating_sub(out_len);
                let prio = usize::from(topo_prio && items[slots[i].orig_idx].is_expanded);
                (prio, savings, i)
            });
        let Some(idx) = pick else {
            break;
        };
        let cur_len = slots[idx].current.len();
        let avail_for_this = max_bytes.saturating_sub(cur_total.saturating_sub(cur_len));
        let uncompacted_left = slots.iter().filter(|s| !s.compacted).count();
        if avail_for_this.saturating_mul(100) >= cur_len.saturating_mul(60)
            || (uncompacted_left == 1 && avail_for_this >= 2_500)
        {
            break;
        }
        if let Some(ol) = slots[idx].outline.take() {
            let hdr = shed_header_lines(&slots[idx].header.replacen(IR_READ_ONLY_TAG, "", 1), |l| l.starts_with("// idioms:"));
            slots[idx].header = hdr;
            slots[idx].current = format!("{}{ol}", slots[idx].header);
            slots[idx].compacted = true;
            outcome.any_compacted = true;
        }
    }

    // Phase 2: Exact water-fill byte line-trimming with continuation line-range hints.
    let cli_single_full_hint = surface == OutputSurface::Cli
        && items.len() == 1
        && items[0].raw_lines > 0
        && items[0].raw_lines <= AUTO_OUTLINE_MIN_LINES;
    if joined_len(&slots) > max_bytes {
        let sep_bytes = slots.len().saturating_sub(1);
        let avail = max_bytes.saturating_sub(sep_bytes);
        let demands: Vec<usize> = slots.iter().map(|s| s.current.len()).collect();
        let quotas = water_fill_quotas(&demands, avail);
        for (slot, quota) in slots.iter_mut().zip(quotas) {
            if slot.current.len() > quota {
                let cand = &items[slot.orig_idx];
                slot.current = match cand.native_alt.as_deref().filter(|_| !slot.compacted) {
                    Some(native) => {
                        let hdr = shed_header_lines(&slot.header.replacen(IR_READ_ONLY_TAG, "", 1), |l| l.starts_with("// idioms:"));
                        trim_slot_to_bytes(&cand.rel_path, &hdr, &format!("{hdr}{native}"), quota, cli_single_full_hint)
                    }
                    None => trim_slot_to_bytes(&cand.rel_path, &slot.header, &slot.current, quota, cli_single_full_hint),
                };
                outcome.any_truncated = true;
            }
        }
    }

    let mut bundle = slots.iter().map(|s| s.current.as_str()).collect::<Vec<_>>().join("\n");
    if bundle.len() > max_bytes {
        let mut end = max_bytes;
        while end > 0 && !bundle.is_char_boundary(end) { end -= 1; }
        if let Some(nl) = bundle[..end].rfind('\n') { end = nl + 1; }
        bundle.truncate(end);
        outcome.any_truncated = true;
    }
    outcome.bundle = bundle;
    outcome
}
