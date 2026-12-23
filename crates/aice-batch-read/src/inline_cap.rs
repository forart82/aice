use aice_aice_ir::IR_READ_ONLY_TAG;
use aice_governance::{OutputSurface, ReadOp};

use crate::budget::{is_coding_agent_env, is_interactive_tty, resolve_cli_agent_cap_for_test};
use crate::budget_fill::{BudgetCandidate, BudgetFillOutcome, water_fill_quotas};
use crate::budget_fill_cand::{has_usable_outline, is_short_file_candidate};
use crate::inline_cap_footer::{CapFooterCtx, format_cap_footer, format_omitted_inline_footer};
use crate::inline_cap_meta::{
    LineStates, SHED_STAGES, build_line_states, is_aice_metadata_line, parse_slice_header,
    shed_header_lines,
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
        if line.starts_with("// file: ") || line.starts_with("// dir: ") {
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
            || (line.starts_with("// +")
                && (line.contains("omitted") || line.contains(" more entries") || line.ends_with(" more")))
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

struct TrimSlotResult {
    text: String,
    kept_content: usize,
    orig_content: usize,
}

#[derive(Clone, Copy)]
struct TrimFlags {
    is_outline: bool,
    is_dir: bool,
    is_mcp: bool,
    cli_full_hint: bool,
}

fn trim_slot_to_bytes(
    rel_path: &str,
    header: &str,
    text: &str,
    quota: usize,
    chunk_quota: usize,
    flags: TrimFlags,
) -> TrimSlotResult {
    let lines: Vec<&str> = text.lines().collect();
    let LineStates { states, file_end, min_keep, is_outline, ir_body } =
        build_line_states(header, &lines, flags.is_outline);
    let orig_content = lines.len().saturating_sub(min_keep);
    if text.len() <= quota {
        return TrimSlotResult { text: text.to_string(), kept_content: orig_content, orig_content };
    }
    let footer_ctx = CapFooterCtx {
        rel_path, lines: &lines, states: &states, file_end, chunk_quota,
        is_outline, is_dir: flags.is_dir, is_mcp: flags.is_mcp, ir_body, cli_full_hint: flags.cli_full_hint,
    };
    let make_footer = |kept_total: usize| format_cap_footer(&footer_ctx, kept_total);
    let build = |k: usize, footer: &str| -> String {
        let mut s = lines[..k].join("\n");
        if !s.is_empty() { s.push('\n'); }
        s.push_str(footer);
        s
    };

    let (mut lo, mut hi) = (min_keep, lines.len());
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let footer = make_footer(mid);
        if build(mid, &footer).len() <= quota { lo = mid; } else { hi = mid - 1; }
    }
    while lo > min_keep && build(lo, &make_footer(lo)).len() > quota {
        lo -= 1;
    }
    let kept_content = lo.saturating_sub(min_keep);
    let primary = build(lo, &make_footer(lo));
    if primary.len() <= quota {
        return TrimSlotResult { text: primary, kept_content, orig_content };
    }
    let fallback = build(lo, "// ...\n");
    if fallback.len() <= quota {
        return TrimSlotResult { text: fallback, kept_content, orig_content };
    }
    let mut end = quota.min(fallback.len());
    while end > 0 && !fallback.is_char_boundary(end) { end -= 1; }
    TrimSlotResult { text: fallback[..end].to_string(), kept_content, orig_content }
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

    // Phase 2: Exact water-fill byte line-trimming with standalone continuation chunk sizing
    // and zero 0-line stub slots (trailing/expanded slots drop cleanly to omitted footer).
    let cli_single_full_hint = surface == OutputSurface::Cli
        && !is_coding_agent_env()
        && items.len() == 1
        && items[0].raw_lines > 0
        && items[0].raw_lines <= AUTO_OUTLINE_MIN_LINES;
    let mut omitted_paths: Vec<String> = Vec::new();
    let omitted_footer = loop {
        let footer_str = format_omitted_inline_footer(&omitted_paths, max_bytes);
        let footer_res = if footer_str.is_empty() { 0 } else { footer_str.len() + 1 };
        let eff_max = max_bytes.saturating_sub(footer_res);
        if joined_len(&slots) <= eff_max {
            break footer_str;
        }
        let sep_bytes = slots.len().saturating_sub(1);
        let avail = eff_max.saturating_sub(sep_bytes);
        let demands: Vec<usize> = slots.iter().map(|s| s.current.len()).collect();
        let quotas = water_fill_quotas(&demands, avail);
        let mut trimmed: Vec<Option<TrimSlotResult>> = Vec::with_capacity(slots.len());
        let mut any_zero_stub = false;
        for (slot, quota) in slots.iter().zip(quotas.iter().copied()) {
            if slot.current.len() > quota {
                let cand = &items[slot.orig_idx];
                let flags = TrimFlags {
                    is_outline: cand.is_outline || slot.compacted,
                    is_dir: cand.is_dir || slot.header.starts_with("// dir: "),
                    is_mcp: surface == OutputSurface::Mcp,
                    cli_full_hint: cli_single_full_hint,
                };
                let res = match cand.native_alt.as_deref().filter(|_| !slot.compacted) {
                    Some(native) => {
                        let hdr = shed_header_lines(&slot.header.replacen(IR_READ_ONLY_TAG, "", 1), |l| l.starts_with("// idioms:"));
                        trim_slot_to_bytes(&cand.rel_path, &hdr, &format!("{hdr}{native}"), quota, max_bytes, flags)
                    }
                    None => trim_slot_to_bytes(&cand.rel_path, &slot.header, &slot.current, quota, max_bytes, flags),
                };
                if res.orig_content > 0 && res.kept_content == 0 {
                    any_zero_stub = true;
                }
                trimmed.push(Some(res));
            } else {
                trimmed.push(None);
            }
        }
        if any_zero_stub && slots.len() > 1 {
            let drop_pos = if topo_prio {
                slots.iter().rposition(|s| items[s.orig_idx].is_expanded)
            } else {
                None
            }
            .unwrap_or(slots.len() - 1);
            let dropped = slots.remove(drop_pos);
            omitted_paths.insert(0, items[dropped.orig_idx].rel_path.clone());
            outcome.any_truncated = true;
            continue;
        }
        for (slot, res) in slots.iter_mut().zip(trimmed) {
            if let Some(tr) = res {
                slot.current = tr.text;
                outcome.any_truncated = true;
            }
        }
        break footer_str;
    };

    outcome.included_indices = slots.iter().map(|s| s.orig_idx).collect();
    let mut bundle = slots.iter().map(|s| s.current.as_str()).collect::<Vec<_>>().join("\n");
    if !omitted_footer.is_empty() {
        if !bundle.is_empty() && !bundle.ends_with('\n') { bundle.push('\n'); }
        bundle.push_str(&omitted_footer);
    }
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
