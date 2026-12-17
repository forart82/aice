use std::collections::HashMap;

use crate::count_bpe_tokens;
use crate::schema::{IdiomSet, IdiomTier, ProjectIdiomDefinition};
use crate::template::{TemplateMatch, find_template_matches};

/// Re-emit Tier-B session idiom legend after 120 KB of emitted session output (compaction safety).
pub const COMPACTION_REEMIT_BYTES: usize = 120 * 1024;

pub struct FoldOpts<'a> {
    pub lang: Option<&'a str>,
    pub protected_lines: &'a [(usize, usize)],
    pub base_line: usize,
    pub emit_line_anchors: bool,
    pub session_seen: Option<&'a mut HashMap<String, (u64, usize)>>,
    pub compaction_threshold_bytes: usize,
}

impl<'a> FoldOpts<'a> {
    pub fn stateless(lang: Option<&'a str>, protected_lines: &'a [(usize, usize)]) -> Self {
        Self {
            lang,
            protected_lines,
            base_line: 1,
            emit_line_anchors: true,
            session_seen: None,
            compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldResult {
    pub text: String,
    pub legend_line: Option<String>,
    pub folded_count: usize,
    pub raw_bpe_tokens: usize,
    pub folded_bpe_tokens: usize,
    pub net_tokens_saved: isize,
    pub folded_idioms: Vec<String>,
}

struct CandidateOcc {
    m: TemplateMatch,
    rendered_call: String,
    raw_tokens: usize,
    call_tokens: usize,
}

fn overlaps_protected(start: usize, end: usize, protected: &[(usize, usize)]) -> bool {
    protected.iter().any(|&(a, b)| {
        let (ps, pe) = if a <= b { (a, b) } else { (b, a) };
        start <= pe && ps <= end
    })
}

fn format_folded_call(def: &ProjectIdiomDefinition, m: &TemplateMatch, abs_start: usize, abs_end: usize, emit_anchor: bool) -> String {
    let call = format!("{}{}({})", m.indent, def.name, m.args.join(", "));
    if !emit_anchor {
        return call;
    }
    if abs_start == abs_end {
        format!("{call}  # [L{abs_start}]")
    } else {
        format!("{call}  # [L{abs_start}-L{abs_end}]")
    }
}

/// Fold project idioms in `text` enforcing all 3 read-time cost-reducing rules:
/// - Rule 1: Never fold any match overlapping `opts.protected_lines`; emit `# [Lstart-Lend]` anchors.
/// - Rule 2: Strict real BPE token break-even gate `sum(R - c) > D` (and per-occurrence `R > c`).
/// - Rule 3: Tier-A pinned idioms emit zero repeat legend (`D = 0`); Tier-B supports caller-owned
///   MCP session tracking (`seen_idioms` hash + 120 KB compaction threshold) and stateless CLI batching.
pub fn fold_text(text: &str, idioms: &IdiomSet, opts: &mut FoldOpts<'_>) -> FoldResult {
    let raw_total = count_bpe_tokens(text);
    if !idioms.enabled || idioms.idioms.is_empty() || text.is_empty() {
        return unchanged(text, raw_total);
    }

    let trailing_nl = text.ends_with('\n');
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return unchanged(text, raw_total);
    }

    let mut defs: Vec<&ProjectIdiomDefinition> = idioms
        .idioms
        .iter()
        .filter(|d| d.matches_lang(opts.lang))
        .collect();
    // Prefer longer templates first so specific multi-line idioms win over shorter sub-patterns.
    defs.sort_by(|a, b| b.template.len().cmp(&a.template.len()).then_with(|| a.name.cmp(&b.name)));

    let base_line = opts.base_line.max(1);
    let mut occupied = vec![false; lines.len()];
    let mut accepted: Vec<CandidateOcc> = Vec::new();
    let mut legend_entries: Vec<String> = Vec::new();
    let mut newly_emitted_session: Vec<(String, u64)> = Vec::new();
    let mut folded_idioms: Vec<String> = Vec::new();

    for def in defs {
        let mut occs: Vec<CandidateOcc> = Vec::new();
        for m in find_template_matches(&lines, &def.template, &def.params, opts.lang) {
            if (m.start_idx..=m.end_idx).any(|idx| occupied[idx]) {
                continue;
            }
            let abs_start = base_line + m.start_idx;
            let abs_end = base_line + m.end_idx;
            // Rule 1: NEVER fold any idiom overlapping active/protected target lines.
            if overlaps_protected(abs_start, abs_end, opts.protected_lines) {
                continue;
            }
            let raw_block = lines[m.start_idx..=m.end_idx].join("\n");
            let rendered_call = format_folded_call(def, &m, abs_start, abs_end, opts.emit_line_anchors);
            let raw_tokens = count_bpe_tokens(&raw_block);
            let call_tokens = count_bpe_tokens(&rendered_call);
            // Rule 2 (per-occurrence): reject tiny 1-liners or calls that do not beat raw BPE tokens.
            if raw_tokens <= call_tokens {
                continue;
            }
            occs.push(CandidateOcc { m, rendered_call, raw_tokens, call_tokens });
        }
        if occs.is_empty() {
            continue;
        }
        let gross_saved: usize = occs.iter().map(|o| o.raw_tokens - o.call_tokens).sum();

        // Rule 3: Tier-A pinned -> D = 0; Tier-B -> check session tracker or pay legend D.
        let needs_legend = match def.tier {
            IdiomTier::Pinned => false,
            IdiomTier::Local => match opts.session_seen.as_deref() {
                Some(seen) => !matches!(
                    seen.get(&def.name),
                    Some(&(hash, bytes_since))
                        if hash == def.content_hash && bytes_since < opts.compaction_threshold_bytes
                ),
                None => true,
            },
        };

        let legend_entry = if needs_legend { Some(def.compact_legend_entry()) } else { None };
        let legend_cost = legend_entry
            .as_deref()
            .map(|e| count_bpe_tokens(&format!("// idioms: {e}")))
            .unwrap_or(0);

        // Rule 2 (aggregate break-even): strictly k * (R - c) > D.
        if gross_saved <= legend_cost {
            continue;
        }
        for occ in &occs {
            for slot in &mut occupied[occ.m.start_idx..=occ.m.end_idx] {
                *slot = true;
            }
        }
        if let Some(entry) = legend_entry {
            legend_entries.push(entry);
            newly_emitted_session.push((def.name.clone(), def.content_hash));
        }
        folded_idioms.push(def.name.clone());
        accepted.extend(occs);
    }

    if accepted.is_empty() {
        if let Some(seen) = opts.session_seen.as_deref_mut() {
            for (_, bytes) in seen.values_mut() {
                *bytes = bytes.saturating_add(text.len());
            }
        }
        return unchanged(text, raw_total);
    }

    accepted.sort_by_key(|o| o.m.start_idx);
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut cursor = 0usize;
    for occ in &accepted {
        while cursor < occ.m.start_idx {
            out_lines.push(lines[cursor].to_string());
            cursor += 1;
        }
        out_lines.push(occ.rendered_call.clone());
        cursor = occ.m.end_idx + 1;
    }
    while cursor < lines.len() {
        out_lines.push(lines[cursor].to_string());
        cursor += 1;
    }

    let mut out_text = out_lines.join("\n");
    if trailing_nl {
        out_text.push('\n');
    }
    let legend_line = if legend_entries.is_empty() {
        None
    } else {
        Some(format!("// idioms: {}", legend_entries.join(" | ")))
    };

    let emitted_bytes = out_text.len() + legend_line.as_ref().map_or(0, |l| l.len() + 1);
    if let Some(seen) = opts.session_seen.as_deref_mut() {
        for (_, bytes) in seen.values_mut() {
            *bytes = bytes.saturating_add(emitted_bytes);
        }
        for (name, hash) in newly_emitted_session {
            seen.insert(name, (hash, 0));
        }
    }

    let folded_tokens = count_bpe_tokens(&out_text)
        + legend_line.as_deref().map(count_bpe_tokens).unwrap_or(0);
    let net_tokens_saved = raw_total as isize - folded_tokens as isize;

    FoldResult {
        text: out_text,
        legend_line,
        folded_count: accepted.len(),
        raw_bpe_tokens: raw_total,
        folded_bpe_tokens: folded_tokens,
        net_tokens_saved,
        folded_idioms,
    }
}

fn unchanged(text: &str, raw_total: usize) -> FoldResult {
    FoldResult {
        text: text.to_string(),
        legend_line: None,
        folded_count: 0,
        raw_bpe_tokens: raw_total,
        folded_bpe_tokens: raw_total,
        net_tokens_saved: 0,
        folded_idioms: Vec::new(),
    }
}
