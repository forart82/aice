use aice_ast_engine::git_meta::GitMetaReport;
use aice_lang_registry::LanguageId;

use crate::budget::count_cl100k_exact;
use crate::context_frame::RelationItem;
use crate::enrich_ctx::RelationBundle;
use crate::search::SearchParams;
use crate::search_enrich::EnrichedSearchHit;
use crate::search_large::{SearchSource, build_mixed_rg_baseline};
use crate::search_rank::{SearchHit, is_identifier_query};

/// Maximum expanded git history commits on search `#1` top hit (keeps churn context concise).
pub(crate) const SEARCH_MAX_EXPANDED_GIT_COMMITS: usize = 3;
/// Compact search enriches at most the top 2 hits (cuts 60% of 10-file header bloat while
/// preserving Step 20 4Q top-hit framing).
pub(crate) const COMPACT_ENRICH_TOP_HITS: usize = 2;

/// Non-code / markup / config languages where search should omit git/relation enrichment noise.
pub(crate) fn is_non_code_search_lang(lang: LanguageId) -> bool {
    matches!(
        lang,
        LanguageId::Markdown
            | LanguageId::PlainText
            | LanguageId::Json
            | LanguageId::Yaml
            | LanguageId::Toml
            | LanguageId::Css
            | LanguageId::Xml
    )
}

/// Returns true when the search query is a multi-pattern regex alternation or regex expression
/// (not a single identifier) that typically spans unrelated symbols.
pub(crate) fn is_multi_pattern_or_regex_query(pattern: &str) -> bool {
    if is_identifier_query(pattern) {
        return false;
    }
    pattern.contains('|')
        || pattern.contains(".*")
        || pattern.contains(".+")
        || pattern.contains("(?")
        || pattern.contains('[')
        || pattern.contains("\\s")
}

/// Computes the matched-window `rg` baseline byte size for a single search hit.
pub(crate) fn single_hit_rg_bytes(hit: &SearchHit, src: &SearchSource) -> usize {
    build_mixed_rg_baseline(std::slice::from_ref(hit), std::slice::from_ref(src), false).len()
}

fn retain_bridges_only(items: &mut Vec<RelationItem>, ov: &mut usize) {
    items.retain(|item| item.tag.is_some());
    *ov = 0;
}

/// Applies proportional enrichment shedding for a single search hit (Rich or Compact):
/// - XML & non-code languages: shed git + relations + siblings (unless explicitly requested).
/// - Multi-pattern regex / non-identifier queries: never expand multi-line git history, and
///   shed non-bridge relations/siblings aggressively so metadata never bloats 2x-5x over `rg`.
/// - Secondary hits (`hit_idx >= 1`): proportionally cap relations/siblings against matched bytes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_search_enrichment_budget(
    hit: &SearchHit,
    src: &SearchSource,
    hit_idx: usize,
    pattern: &str,
    code: &str,
    keep_explicit: bool,
    json_mode: bool,
    full_mode: bool,
    compact_tier: bool,
    git: &mut Option<GitMetaReport>,
    expand_git_history: &mut bool,
    rels: &mut RelationBundle,
) {
    if json_mode {
        return;
    }
    let non_code = is_non_code_search_lang(hit.lang);
    if non_code {
        if !full_mode {
            *git = None;
            *expand_git_history = false;
        }
        if !keep_explicit {
            rels.uses.clear();
            rels.uses_overflow = 0;
            rels.used_by.clear();
            rels.used_by_overflow = 0;
            rels.also_in.clear();
            rels.also_in_overflow = 0;
        }
        return;
    }

    let is_ident = is_identifier_query(pattern);
    let is_multi_rx = is_multi_pattern_or_regex_query(pattern);
    if is_multi_rx || !is_ident {
        *expand_git_history = false;
        if let Some(g) = git.as_mut() {
            g.history.clear();
        }
    }

    let rg_bytes = single_hit_rg_bytes(hit, src).max(code.len());

    // Non-identifier / multi-pattern regex queries: shed non-bridge uses/used-by/also-in completely
    // (unless user explicitly requested `--deps` / `--callers`), and drop git on secondary hits
    // when multi-pattern regex would bloat over matched baseline.
    if !keep_explicit && (!is_ident || is_multi_rx) {
        retain_bridges_only(&mut rels.uses, &mut rels.uses_overflow);
        retain_bridges_only(&mut rels.used_by, &mut rels.used_by_overflow);
        rels.also_in.clear();
        rels.also_in_overflow = 0;
        if hit_idx >= 1 && (is_multi_rx || rg_bytes < 280) {
            *git = None;
        }
        return;
    }

    // Identifier queries on code files: cap secondary hits proportionally to matched baseline.
    if !keep_explicit && hit_idx >= 1 && (compact_tier || rg_bytes < 240) {
        if compact_tier && hit_idx >= COMPACT_ENRICH_TOP_HITS {
            *git = None;
            retain_bridges_only(&mut rels.uses, &mut rels.uses_overflow);
            retain_bridges_only(&mut rels.used_by, &mut rels.used_by_overflow);
            rels.also_in.clear();
            rels.also_in_overflow = 0;
            return;
        }
        if rels.uses.len() > 2 {
            rels.uses_overflow += rels.uses.len() - 2;
            rels.uses.truncate(2);
        }
        if rels.used_by.len() > 2 {
            rels.used_by_overflow += rels.used_by.len() - 2;
            rels.used_by.truncate(2);
        }
        if compact_tier && hit_idx == 1 {
            if rels.also_in.len() > 2 {
                rels.also_in_overflow += rels.also_in.len() - 2;
                rels.also_in.truncate(2);
            }
        } else if hit_idx >= 1 && rg_bytes < 240 {
            rels.also_in.clear();
            rels.also_in_overflow = 0;
        }
    }
}

/// Checks if a Rich search bundle exceeds 2x the matched `rg` baseline (excluding tiny single-hit
/// identifier 4Q controls and explicit `--full`/`--raw`/`--json`/`-C` queries) and should
/// downgrade to Compact mode to prevent multi-kilotoken search bloat.
pub(crate) fn should_downgrade_rich_to_compact(
    hits: &[SearchHit],
    sources: &[SearchSource],
    enriched: &[EnrichedSearchHit],
    bundle: &str,
    params: &SearchParams<'_>,
) -> bool {
    if params.full
        || params.raw
        || params.json
        || params.context_lines.is_some()
        || params.include_deps
        || params.include_callers
        || hits.is_empty()
        || enriched.is_empty()
    {
        return false;
    }
    let baseline = build_mixed_rg_baseline(hits, sources, false);
    let rg_tok = count_cl100k_exact(&baseline);
    let rich_tok = count_cl100k_exact(bundle);
    let total_matched_lines: usize = hits.iter().map(|h| h.matched_lines.len()).sum();

    // Downgrade ONLY when Rich actually bloats > 2x over the matched `rg` window (preserving
    // non-bloating Rich snippet matches like Step 32 C3 and small cross-language 4Q identifier
    // frames like Symfony/Twig while catching dense or multi-kilotoken enrichment/symbol bloat).
    let all_non_code = hits.iter().all(|h| is_non_code_search_lang(h.lang));
    let is_ident = is_identifier_query(params.pattern);
    if rich_tok > rg_tok.saturating_mul(2) {
        if all_non_code || !is_ident {
            return rich_tok.saturating_sub(rg_tok) > 60;
        }
        if total_matched_lines > 20 {
            return true;
        }
        let has_cross_lang_bridge = enriched.iter().any(|e| {
            e.frame
                .uses
                .iter()
                .chain(e.frame.used_by.iter())
                .any(|r| r.tag.is_some())
        });
        let per_hit_budget = if has_cross_lang_bridge { 100 } else { 70 };
        let headroom = hits.len().saturating_mul(per_hit_budget).max(180);
        return rich_tok.saturating_sub(rg_tok) > headroom;
    }
    false
}
