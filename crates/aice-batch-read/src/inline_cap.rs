use aice_governance::{OutputSurface, ReadOp};

use crate::budget::{
    DEFAULT_CLI_MULTI_BYTE_BUDGET, DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET,
    DEFAULT_MCP_MULTI_BYTE_BUDGET,
};
use crate::budget_fill::{BudgetCandidate, BudgetFillOutcome, water_fill_quotas};

pub(crate) fn resolve_inline_cap(
    surface: OutputSurface,
    op: &ReadOp,
    cand_count: usize,
    has_explicit_selectors: bool,
) -> Option<usize> {
    if op.raw || op.json || op.max_tokens.is_some() {
        return None;
    }
    if surface == OutputSurface::Mcp && (cand_count > 1 || has_explicit_selectors || op.full) {
        Some(DEFAULT_MCP_MULTI_BYTE_BUDGET)
    } else if (2..=3).contains(&cand_count) && !has_explicit_selectors {
        Some(DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET)
    } else if cand_count > 3 && !has_explicit_selectors {
        Some(DEFAULT_CLI_MULTI_BYTE_BUDGET)
    } else {
        None
    }
}

struct ByteSlot {
    orig_idx: usize,
    current: String,
    outline: Option<String>,
    compacted: bool,
}

fn usable_outline_block(cand: &BudgetCandidate) -> Option<String> {
    if cand.outline_text.trim().is_empty() || cand.outline_text.contains("// (no AST symbols") {
        return None;
    }
    let block = format!(
        "{}// [compacted to :outline to fit token budget]\n{}",
        cand.header, cand.outline_text
    );
    (block.len() < cand.emitted.len()).then_some(block)
}

fn joined_len(slots: &[ByteSlot]) -> usize {
    let sum: usize = slots.iter().map(|s| s.current.len()).sum();
    sum.saturating_add(slots.len().saturating_sub(1))
}

fn parse_range_tag(line: &str, prefix: &str) -> Option<(usize, usize)> {
    let idx = line.find(prefix)?;
    let rest = &line[idx + prefix.len()..];
    let (a, b_raw) = rest.split_once("-L")?;
    let b_digits: String = b_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    let start = a.parse::<usize>().ok()?;
    let end = b_digits.parse::<usize>().ok()?;
    Some((start, end))
}

fn infer_line_bounds(cand: &BudgetCandidate, text: &str) -> (usize, Option<usize>, usize) {
    let mut header_lines = cand.header.lines().count();
    let mut start_line = 1usize;
    let mut end_line = parse_range_tag(&cand.header, "[L").map(|(_, e)| e);
    if let Some(next_ln) = text.lines().nth(header_lines)
        && let Some((s, e)) = parse_range_tag(next_ln, "// slice: L")
    {
        start_line = s;
        end_line = Some(e);
        header_lines += 1;
    }
    (start_line, end_line, header_lines)
}

fn trim_slot_to_bytes(cand: &BudgetCandidate, text: &str, quota: usize) -> String {
    if text.len() <= quota {
        return text.to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    let (start_line, end_line, hdr_count) = infer_line_bounds(cand, text);
    let min_keep = hdr_count.min(lines.len());

    let make_footer = |kept_total: usize| -> String {
        let body_kept = kept_total.saturating_sub(hdr_count);
        let next_ln = start_line.saturating_add(body_kept);
        match end_line {
            Some(end) if next_ln <= end => {
                format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{end}]\n", cand.rel_path)
            }
            _ => format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{}]\n", cand.rel_path, next_ln + 150),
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
) -> BudgetFillOutcome {
    if outcome.bundle.len() <= max_bytes || outcome.included_indices.is_empty() {
        return outcome;
    }

    let mut slots: Vec<ByteSlot> = outcome
        .included_indices
        .iter()
        .map(|&idx| {
            let cand = &items[idx];
            ByteSlot {
                orig_idx: idx,
                current: cand.emitted.clone(),
                outline: usable_outline_block(cand),
                compacted: false,
            }
        })
        .collect();

    // Phase 1: Greedy single-file compaction (largest byte savings among overflowing slots)
    // so smaller files within their fair byte share ALWAYS stay 100% FULL.
    while joined_len(&slots) > max_bytes {
        let cur_total = joined_len(&slots);
        let sep_bytes = slots.len().saturating_sub(1);
        let avail = max_bytes.saturating_sub(sep_bytes);
        let demands: Vec<usize> = slots.iter().map(|s| s.current.len()).collect();
        let quotas = water_fill_quotas(&demands, avail);
        let pick = (0..slots.len())
            .filter(|&i| !slots[i].compacted && slots[i].outline.is_some() && slots[i].current.len() > quotas[i])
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
            slots[idx].current = ol;
            slots[idx].compacted = true;
            outcome.any_compacted = true;
        }
    }

    // Phase 2: Exact water-fill byte line-trimming with continuation line-range hints.
    if joined_len(&slots) > max_bytes {
        let sep_bytes = slots.len().saturating_sub(1);
        let avail = max_bytes.saturating_sub(sep_bytes);
        let demands: Vec<usize> = slots.iter().map(|s| s.current.len()).collect();
        let quotas = water_fill_quotas(&demands, avail);
        for (slot, quota) in slots.iter_mut().zip(quotas) {
            if slot.current.len() > quota {
                let cand = &items[slot.orig_idx];
                slot.current = trim_slot_to_bytes(cand, &slot.current, quota);
                outcome.any_truncated = true;
            }
        }
    }

    let mut bundle = slots
        .iter()
        .map(|s| s.current.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if bundle.len() > max_bytes {
        let mut end = max_bytes;
        while end > 0 && !bundle.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(nl) = bundle[..end].rfind('\n') {
            end = nl + 1;
        }
        bundle.truncate(end);
        outcome.any_truncated = true;
    }
    outcome.bundle = bundle;
    outcome
}
