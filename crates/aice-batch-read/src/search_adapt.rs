use aice_ast_engine::EngineRegistry;
use aice_ast_engine::git_meta::{GitBudget, file_churn_and_latest, has_git_root};
use aice_governance::{Governed, OutputSurface};

use crate::budget::{DEFAULT_MCP_MULTI_BYTE_BUDGET, count_cl100k_exact};
use crate::context_frame::{
    ContextFrameData, format_symbol_label, lang_frame_name, render_compact_meta_lines,
    truncate_subject,
};
use crate::enrich_ctx::WorkspaceEnrichCtx;
use crate::search::SearchParams;
use crate::search_bloat::{
    COMPACT_ENRICH_TOP_HITS, apply_search_enrichment_budget, is_non_code_search_lang,
};
use crate::search_enrich::{
    EnrichedSearchHit, find_hit_enclosing_symbol, query_search_git, trim_tiny_search_rels,
};
use crate::search_json::SearchBundleOutcome;
use crate::search_large::SearchSource;
use crate::search_rank::{SearchHit, is_identifier_query};

const MAX_COMPACT_LINES_PER_FILE: usize = 4;
const MAX_COMPACT_LINE_CHARS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchDensityTier {
    Rich,
    Compact,
    FileListSummary,
}

pub(crate) fn choose_density_tier(hit_count: usize, params: &SearchParams<'_>) -> SearchDensityTier {
    if params.files_with_matches || params.raw || params.full || params.json || params.context_lines.is_some() {
        return SearchDensityTier::Rich;
    }
    if hit_count <= 5 { SearchDensityTier::Rich }
    else if hit_count <= 20 { SearchDensityTier::Compact }
    else { SearchDensityTier::FileListSummary }
}

fn format_hit_count(n: usize) -> String {
    if n == 1 { "1 hit".to_string() } else { format!("{n} hits") }
}

fn trim_line_preview(raw: &str, max_chars: usize) -> String {
    let t = raw.trim();
    if t.chars().count() <= max_chars { t.to_string() }
    else { format!("{}...", t.chars().take(max_chars).collect::<String>()) }
}

fn render_compact_lines(hit: &SearchHit, src: &SearchSource, max_lines: usize, max_chars: usize) -> String {
    let mut out = String::new();
    let total = hit.matched_lines.len();
    match src {
        SearchSource::Full(text) => {
            let lines: Vec<&str> = text.lines().collect();
            for &ln in hit.matched_lines.iter().take(max_lines) {
                if let Some(txt) = lines.get(ln.saturating_sub(1)) {
                    out.push_str(&format!("  L{ln}: {}\n", trim_line_preview(txt, max_chars)));
                }
            }
        }
        SearchSource::Sparse { lines, .. } => {
            for &ln in hit.matched_lines.iter().take(max_lines) {
                if let Some(txt) = lines.get(&ln) {
                    out.push_str(&format!("  L{ln}: {}\n", trim_line_preview(txt, max_chars)));
                }
            }
        }
    }
    if total > max_lines { out.push_str(&format!("  .. (+{} more matches)\n", total - max_lines)); }
    out
}

fn format_compact_hit(rank: usize, score: usize, hit: &SearchHit, frame: &ContextFrameData, code: &str) -> String {
    let meta = render_compact_meta_lines(frame);
    format!("// #{rank} [score={score}] {} ({})\n{meta}{code}", hit.rel_path, format_hit_count(hit.matched_lines.len()))
}

pub(crate) fn render_compact_hits(
    hits: &[SearchHit], sources: &[SearchSource], registry: &EngineRegistry, pattern: &str,
    keep_explicit: bool, enrich: &mut WorkspaceEnrichCtx,
) -> Vec<EnrichedSearchHit> {
    let query_ident = is_identifier_query(pattern).then_some(pattern);
    hits.iter().zip(sources.iter()).enumerate().map(|(idx, (hit, src))| {
        let rank = idx + 1;
        let score = hit.score.round().max(0.0) as usize;
        let line_range = hit.windows.first().zip(hit.windows.last()).map(|(&(s, _), &(_, e))| (s, e));
        let code = render_compact_lines(hit, src, MAX_COMPACT_LINES_PER_FILE, MAX_COMPACT_LINE_CHARS);
        let frame = if idx < COMPACT_ENRICH_TOP_HITS && (!is_non_code_search_lang(hit.lang) || keep_explicit) {
            let primary = hit.matched_lines.first().copied().unwrap_or(1);
            let sym = find_hit_enclosing_symbol(hit, src, registry, enrich, primary);
            let mut git = if is_non_code_search_lang(hit.lang) { None } else { query_search_git(enrich, hit, idx, primary, None) };
            let mut expand_git = false;
            let mut rels = enrich.query_relations_and_siblings(&hit.rel_path, hit.lang, sym.as_ref(), query_ident, &[], line_range);
            trim_tiny_search_rels(&mut rels, idx, &code, query_ident.is_some(), keep_explicit, true);
            apply_search_enrichment_budget(
                hit, src, idx, pattern, &code, keep_explicit, false, false, true,
                &mut git, &mut expand_git, &mut rels,
            );
            ContextFrameData {
                path: hit.rel_path.clone(), line_range, lang: lang_frame_name(hit.lang),
                symbol: sym.as_ref().map(format_symbol_label), git, expand_git_history: false,
                uses: rels.uses, uses_overflow: rels.uses_overflow, used_by: rels.used_by,
                used_by_overflow: rels.used_by_overflow, also_in: rels.also_in,
                also_in_overflow: rels.also_in_overflow, idioms_legend: None, ir_shorthand: false,
            }
        } else {
            ContextFrameData { path: hit.rel_path.clone(), line_range, ..ContextFrameData::default() }
        };
        let rendered = format_compact_hit(rank, score, hit, &frame, &code);
        EnrichedSearchHit { hit_idx: idx, rank, score, frame, code, rendered }
    }).collect()
}

fn assemble_chunks(items: &[EnrichedSearchHit]) -> String {
    let mut out = String::new();
    for (idx, eh) in items.iter().enumerate() {
        if idx > 0 && !out.ends_with("\n\n") { out.push('\n'); }
        out.push_str(&eh.rendered);
    }
    out
}

fn fits_caps(s: &str, max_bytes: usize, max_tokens: usize) -> bool {
    s.len() <= max_bytes && count_cl100k_exact(s) <= max_tokens
}

pub(crate) fn format_search_more_hint(rem: usize, pattern: &str, target: &str, surface: OutputSurface) -> String {
    if surface == OutputSurface::Mcp {
        format!("// +{rem} more matching files — narrow with path:\"{target}\", search:\"{pattern}\"")
    } else {
        format!("// +{rem} more matching files — next: aice search \"{pattern}\" {target}")
    }
}

fn format_search_narrow_hint(pattern: &str, target: &str, surface: OutputSurface) -> String {
    if surface == OutputSurface::Mcp {
        format!("narrow with path:\"{target}\", search:\"{pattern}\"")
    } else {
        format!("narrow: aice search \"{pattern}\" {target}")
    }
}

pub(crate) fn budget_compact_hits(
    hits: &[SearchHit], sources: &[SearchSource], enriched: &mut [EnrichedSearchHit],
    pattern: &str, max_tokens: usize, explicit_max_tokens: Option<usize>, surface: OutputSurface,
) -> SearchBundleOutcome {
    if hits.is_empty() || enriched.is_empty() {
        return SearchBundleOutcome { bundle: String::new(), included_indices: Vec::new() };
    }
    let max_bytes = if explicit_max_tokens.is_some() { usize::MAX } else { DEFAULT_MCP_MULTI_BYTE_BUDGET };
    let all_idx: Vec<usize> = enriched.iter().map(|e| e.hit_idx).collect();
    let cur = assemble_chunks(enriched);
    if fits_caps(&cur, max_bytes, max_tokens) { return SearchBundleOutcome { bundle: cur, included_indices: all_idx }; }
    let top_n = enriched.len().min(COMPACT_ENRICH_TOP_HITS);
    for stage in 0..3 {
        for idx in (0..top_n).rev() {
            let eh = &mut enriched[idx];
            let changed = match stage {
                0 => eh.frame.git.take().is_some(),
                1 => { let had = !eh.frame.also_in.is_empty(); eh.frame.also_in.clear(); eh.frame.also_in_overflow = 0; had }
                _ => {
                    let had = !eh.frame.uses.is_empty() || !eh.frame.used_by.is_empty();
                    eh.frame.uses.clear(); eh.frame.uses_overflow = 0; eh.frame.used_by.clear(); eh.frame.used_by_overflow = 0;
                    had
                }
            };
            if changed {
                eh.rendered = format_compact_hit(eh.rank, eh.score, &hits[eh.hit_idx], &eh.frame, &eh.code);
                let cand = assemble_chunks(enriched);
                if fits_caps(&cand, max_bytes, max_tokens) {
                    return SearchBundleOutcome { bundle: cand, included_indices: all_idx };
                }
            }
        }
    }

    // Stage 4: Compact snippet lines/preview widths from lowest rank up so all file paths survive.
    for (lines_cap, chars_cap) in [(2usize, 110usize), (1, 96), (1, 60)] {
        for idx in (0..enriched.len()).rev() {
            let eh = &mut enriched[idx];
            let hit = &hits[eh.hit_idx];
            eh.code = render_compact_lines(hit, &sources[eh.hit_idx], lines_cap, chars_cap);
            eh.rendered = format_compact_hit(eh.rank, eh.score, hit, &eh.frame, &eh.code);
            let cand = assemble_chunks(enriched);
            if fits_caps(&cand, max_bytes, max_tokens) {
                return SearchBundleOutcome { bundle: cand, included_indices: all_idx };
            }
        }
    }

    // Stage 5: Hard ceiling packing with explicit continuation hint.
    let mut bundle = String::new();
    let mut included = Vec::new();
    for (idx, eh) in enriched.iter().enumerate() {
        let sep = if idx > 0 && !bundle.ends_with("\n\n") { "\n" } else { "" };
        let cand = format!("{bundle}{sep}{}", eh.rendered);
        let has_more = hits.len().saturating_sub(idx + 1) > 0;
        let reserve = if has_more { 96 } else { 0 };
        let tok_reserve = if has_more && max_tokens > 48 {
            let next_after = &hits[idx + 1].rel_path;
            count_cl100k_exact(&format!("{}\n", format_search_more_hint(hits.len() - (idx + 1), pattern, next_after, surface)))
        } else {
            0
        };
        if cand.len().saturating_add(reserve) > max_bytes || count_cl100k_exact(&cand).saturating_add(tok_reserve) > max_tokens {
            let rem = hits.len().saturating_sub(idx);
            let next_rel = &hits[eh.hit_idx].rel_path;
            for foot in [
                format!("{}\n", format_search_more_hint(rem, pattern, next_rel, surface)),
                format!("// +{rem} more\n"),
            ] {
                let with_foot = format!("{bundle}{foot}");
                if fits_caps(&with_foot, max_bytes, max_tokens) { bundle = with_foot; break; }
            }
            break;
        }
        bundle = cand;
        included.push(eh.hit_idx);
    }
    SearchBundleOutcome { bundle, included_indices: included }
}

fn build_top_hit_summary_cue(governed: &Governed, top: &SearchHit, pattern: &str) -> String {
    let narrow_target = top.rel_path.rsplit_once('/').map_or(top.rel_path.as_str(), |(d, _)| d);
    let narrow = format_search_narrow_hint(pattern, narrow_target, governed.surface());
    if has_git_root(governed.project_root()).is_some()
        && let Some(rep) = file_churn_and_latest(governed.project_root(), &top.rel_path, &GitBudget::default())
    {
        let subj = truncate_subject(&rep.latest.subject, 40);
        let author = rep.latest.author.trim().trim_start_matches('@');
        let at_auth = if author.is_empty() { "unknown" } else { author };
        return format!(
            "// top #1 {}: git {} {} @{at_auth} \"{subj}\" — {narrow}\n",
            top.rel_path, rep.latest.hash, rep.latest.age
        );
    }
    format!(
        "// top #1 {} ({}) — {narrow}\n",
        top.rel_path, format_hit_count(top.matched_lines.len())
    )
}

pub(crate) fn render_adaptive_file_list(
    governed: &Governed, hits: &[SearchHit], sources: &[SearchSource], pattern: &str, token_budget: usize,
) -> (String, Vec<String>, String, usize) {
    let surface = governed.surface();
    let total = hits.len();
    let header = format!(
        "// [auto: {total} matching files (>20) — showing ranked file list with hit counts; narrow pattern or pass a path for snippets]\n"
    );
    if token_budget == 0 {
        let notice = format!("{}\n", format_search_more_hint(total, pattern, &hits[0].rel_path, surface));
        return (notice, Vec::new(), String::new(), 0);
    }
    let max_bytes = DEFAULT_MCP_MULTI_BYTE_BUDGET;
    let mut out = header;
    let cue = build_top_hit_summary_cue(governed, &hits[0], pattern);
    let first_line = format!("{} ({})\n", hits[0].rel_path, format_hit_count(hits[0].matched_lines.len()));
    let with_cue = format!("{out}{cue}{first_line}");
    if with_cue.len() + 96 <= max_bytes && count_cl100k_exact(&with_cue) <= token_budget {
        out.push_str(&cue);
    }
    let (mut kept, mut included_chars) = (Vec::new(), 0usize);
    for (idx, (hit, src)) in hits.iter().zip(sources.iter()).enumerate() {
        let line = format!("{} ({})\n", hit.rel_path, format_hit_count(hit.matched_lines.len()));
        let reserve = if total.saturating_sub(idx + 1) > 0 { 96 } else { 0 };
        if out.len() + line.len() + reserve > max_bytes || count_cl100k_exact(&format!("{out}{line}")) > token_budget {
            let rem = total.saturating_sub(idx);
            for f in [
                format!("{}\n", format_search_more_hint(rem, pattern, &hit.rel_path, surface)),
                format!("// +{rem} more\n"),
            ] {
                if out.len() + f.len() <= max_bytes && count_cl100k_exact(&format!("{out}{f}")) <= token_budget {
                    out.push_str(&f);
                    break;
                }
            }
            break;
        }
        out.push_str(&line);
        kept.push(hit.rel_path.clone());
        included_chars += src.char_count();
    }
    let baseline = if kept.is_empty() { String::new() } else { format!("{}\n", kept.join("\n")) };
    (out, kept, baseline, included_chars)
}
