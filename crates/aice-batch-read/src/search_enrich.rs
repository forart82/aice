use std::time::{Duration, Instant};

use aice_aice_ir::DefaultAiceTranspiler;
use aice_ast_engine::EngineRegistry;
use aice_ast_engine::git_meta::{
    GitCommitSummary, GitMetaReport, HIGH_CHURN_THRESHOLD, blame_line_span, file_churn_and_latest,
    is_file_dirty, symbol_line_history,
};
use aice_governance::Governed;
use aice_idioms::IdiomSet;
use aice_lang_registry::{AdapterLookup, LanguageId, SymbolNode};

use crate::SeenIdiomsMap;
use crate::context_frame::{
    ContextFrameData, FrameHeaderKind, RelationItem, format_symbol_label, lang_frame_name,
    render_context_frame_header,
};
use crate::enrich_ctx::{
    READ_ENRICH_WALL_BUDGET_MS, RelationBundle, WorkspaceEnrichCtx, find_enclosing_symbol,
};
use crate::idiom_fold::fold_search_hit_with_idioms;
use crate::regex_compile::CompiledPattern;
use crate::search::SearchParams;
use crate::search_aice::render_search_hit_body_detailed;
pub(crate) use crate::search_bloat::is_non_code_search_lang;
use crate::search_bloat::{SEARCH_MAX_EXPANDED_GIT_COMMITS, apply_search_enrichment_budget};
use crate::search_large::SearchSource;
use crate::search_rank::{SearchHit, is_identifier_query};

const TOP_BLAME_HITS: usize = 5;
const SEARCH_GIT_MIN_CHURN: usize = 2;

fn search_git_worth_showing(r: &GitMetaReport) -> bool {
    r.file_churn_30d >= SEARCH_GIT_MIN_CHURN || r.latest.dirty
}

pub(crate) fn trim_tiny_search_rels(
    rels: &mut RelationBundle,
    hit_idx: usize,
    code: &str,
    is_ident: bool,
    keep_explicit: bool,
    compact_tier: bool,
) {
    if keep_explicit || code.lines().count() > 2 || code.len() >= 160 {
        return;
    }
    let keep_bridges = |v: &mut Vec<RelationItem>, ov: &mut usize| {
        v.retain(|item| item.tag.is_some());
        *ov = 0;
    };
    if !is_ident || (compact_tier && hit_idx >= 2) {
        keep_bridges(&mut rels.uses, &mut rels.uses_overflow);
        keep_bridges(&mut rels.used_by, &mut rels.used_by_overflow);
        rels.also_in.clear();
        rels.also_in_overflow = 0;
    } else if compact_tier {
        const CAP: usize = 2;
        if rels.uses.len() > CAP { rels.uses_overflow += rels.uses.len() - CAP; rels.uses.truncate(CAP); }
        if rels.used_by.len() > CAP { rels.used_by_overflow += rels.used_by.len() - CAP; rels.used_by.truncate(CAP); }
        if rels.also_in.len() > CAP { rels.also_in_overflow += rels.also_in.len() - CAP; rels.also_in.truncate(CAP); }
    } else if rels.used_by.len() > 2 && rels.used_by.iter().all(|i| i.tag.is_none()) {
        rels.used_by_overflow += rels.used_by.len() - 2;
        rels.used_by.truncate(2);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EnrichedSearchHit {
    pub hit_idx: usize,
    pub rank: usize,
    pub score: usize,
    pub frame: ContextFrameData,
    pub code: String,
    pub rendered: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn enrich_top_hits(
    governed: &Governed,
    hits: &[SearchHit],
    sources: &[SearchSource],
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    params: &SearchParams<'_>,
    compiled: Option<&CompiledPattern>,
    mut seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Vec<EnrichedSearchHit> {
    let max_files = if params.full { hits.len() } else { hits.len().min(20) };
    let skip_ws = !params.include_deps
        && !params.include_callers
        && hits.iter().take(max_files).all(|h| is_non_code_search_lang(h.lang));
    let deadline = Instant::now() + Duration::from_millis(READ_ENRICH_WALL_BUDGET_MS);
    let mut enrich = WorkspaceEnrichCtx::build_with_deadline(
        governed, registry, skip_ws.then(Vec::new), params.raw, Some(deadline),
    );
    hits.iter()
        .zip(sources.iter())
        .take(max_files)
        .enumerate()
        .map(|(idx, (hit, src))| {
            enrich_search_hit(
                idx, hit, src, registry, transpiler, params, compiled,
                &mut enrich, seen_idioms.as_deref_mut(),
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn enrich_search_hit(
    hit_idx: usize,
    hit: &SearchHit,
    src: &SearchSource,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    params: &SearchParams<'_>,
    compiled: Option<&CompiledPattern>,
    enrich: &mut WorkspaceEnrichCtx,
    session_seen: Option<&mut SeenIdiomsMap>,
) -> EnrichedSearchHit {
    let rank = hit_idx + 1;
    let score = hit.score.round().max(0.0) as usize;
    let line_range = hit.windows.first().zip(hit.windows.last()).map(|(&(s, _), &(_, e))| (s, e));
    if params.raw {
        let code = src.render_raw_body(hit);
        let frame = ContextFrameData { path: hit.rel_path.clone(), line_range, ..ContextFrameData::default() };
        let rendered = format!("{}:\n{code}", hit.rel_path);
        return EnrichedSearchHit { hit_idx, rank, score, frame, code, rendered };
    }

    let primary_line = hit.matched_lines.first().copied().unwrap_or(1);
    let enclosing_sym = find_hit_enclosing_symbol(hit, src, registry, enrich, primary_line);
    let query_ident = is_identifier_query(params.pattern).then_some(params.pattern);
    let (code, legend_line, folded_idioms, used_ir) = render_hit_code_with_idioms(
        hit, src, registry, transpiler, params, compiled, &enrich.idioms, session_seen,
    );
    let hist_span = enclosing_sym.as_ref().map(|s| (s.start_line, s.end_line)).or(line_range);
    let skip_git = !params.full && !params.json && is_non_code_search_lang(hit.lang);
    let mut git = if skip_git { None } else { query_search_git(enrich, hit, hit_idx, primary_line, hist_span) };
    let mut expand_git_history = hit_idx == 0
        && git.as_ref().is_some_and(|r| r.file_churn_30d >= HIGH_CHURN_THRESHOLD && !r.history.is_empty());
    let mut rels = enrich.query_relations_and_siblings(
        &hit.rel_path, hit.lang, enclosing_sym.as_ref(), query_ident, &folded_idioms, line_range,
    );
    let keep_explicit = params.include_deps || params.include_callers;
    trim_tiny_search_rels(&mut rels, hit_idx, &code, query_ident.is_some(), keep_explicit, false);
    apply_search_enrichment_budget(
        hit, src, hit_idx, params.pattern, &code, keep_explicit, params.json, params.full, false,
        &mut git, &mut expand_git_history, &mut rels,
    );
    let frame = ContextFrameData {
        path: hit.rel_path.clone(), line_range, lang: lang_frame_name(hit.lang),
        symbol: enclosing_sym.as_ref().map(format_symbol_label), git, expand_git_history,
        uses: rels.uses, uses_overflow: rels.uses_overflow, used_by: rels.used_by,
        used_by_overflow: rels.used_by_overflow, also_in: rels.also_in,
        also_in_overflow: rels.also_in_overflow, idioms_legend: legend_line, ir_shorthand: used_ir,
    };
    let header = render_context_frame_header(&frame, FrameHeaderKind::SearchHit { rank, score });
    let rendered = format!("{header}{code}");
    EnrichedSearchHit { hit_idx, rank, score, frame, code, rendered }
}

pub(crate) fn find_hit_enclosing_symbol(
    hit: &SearchHit,
    src: &SearchSource,
    registry: &EngineRegistry,
    enrich: &WorkspaceEnrichCtx,
    primary_line: usize,
) -> Option<SymbolNode> {
    if hit.lang == LanguageId::PlainText {
        return None;
    }
    if let Some(syms) = enrich.symbols_for(&hit.rel_path) {
        return find_enclosing_symbol(syms, primary_line).cloned();
    }
    if let SearchSource::Full(text) = src
        && let Some(adapter) = registry.adapter(hit.lang)
        && let Ok(tree) = adapter.parse_cst(text)
    {
        let syms = adapter.extract_symbols(&tree, text);
        return find_enclosing_symbol(&syms, primary_line).cloned();
    }
    None
}

pub(crate) fn query_search_git(
    enrich: &WorkspaceEnrichCtx,
    hit: &SearchHit,
    hit_idx: usize,
    primary_line: usize,
    hist_span: Option<(usize, usize)>,
) -> Option<GitMetaReport> {
    if !enrich.has_git || enrich.is_expired() {
        return None;
    }
    let budget = enrich.effective_git_budget()?;
    let mut report = file_churn_and_latest(&enrich.project_root, &hit.rel_path, &budget);
    let high_churn = report.as_ref().is_some_and(search_git_worth_showing);
    let file_dirty = !high_churn
        && enrich.effective_git_budget().is_some_and(|b| is_file_dirty(&enrich.project_root, &hit.rel_path, &b));
    if !high_churn && !file_dirty {
        return None;
    }
    if hit_idx < TOP_BLAME_HITS && let Some(b) = enrich.effective_git_budget() {
        let blame_end = hit.windows.first().map(|&(_, e)| e.min(primary_line.saturating_add(8))).unwrap_or(primary_line);
        if let Some(mut blame) = blame_line_span(&enrich.project_root, &hit.rel_path, primary_line, blame_end, &b) {
            if file_dirty { blame.dirty = true; }
            match report.as_mut() {
                Some(r) => r.latest = blame,
                None => report = Some(GitMetaReport { latest: blame, file_churn_30d: 0, history: Vec::new() }),
            }
        }
    }
    if file_dirty && !report.as_ref().is_some_and(|r| r.latest.dirty) {
        let latest = GitCommitSummary {
            hash: "dirty".into(), age: "uncommitted".into(), author: "local".into(),
            subject: "uncommitted changes".into(), line: None, dirty: true,
        };
        match report.as_mut() {
            Some(r) => r.latest = latest,
            None => report = Some(GitMetaReport { latest, file_churn_30d: 0, history: Vec::new() }),
        }
    }
    if hit_idx == 0
        && let Some((s, e)) = hist_span
        && let Some(r) = report.as_mut()
        && r.file_churn_30d >= HIGH_CHURN_THRESHOLD
        && let Some(b) = enrich.effective_git_budget()
    {
        r.history = symbol_line_history(&enrich.project_root, &hit.rel_path, s, e, SEARCH_MAX_EXPANDED_GIT_COMMITS, &b);
    }
    report.filter(|r| file_dirty || search_git_worth_showing(r))
}

#[allow(clippy::too_many_arguments)]
fn render_hit_code_with_idioms(
    hit: &SearchHit,
    src: &SearchSource,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    params: &SearchParams<'_>,
    compiled: Option<&CompiledPattern>,
    idioms: &IdiomSet,
    session_seen: Option<&mut SeenIdiomsMap>,
) -> (String, Option<String>, Vec<String>, bool) {
    if !idioms.enabled || idioms.idioms.is_empty() {
        let (code, used_ir) =
            src.render_body_detailed(hit, registry, transpiler, params.line_numbers, params.full, compiled);
        return (code, None, Vec::new(), used_ir);
    }
    let SearchSource::Full(full_src) = src else {
        let (code, used_ir) =
            src.render_body_detailed(hit, registry, transpiler, params.line_numbers, params.full, compiled);
        return (code, None, Vec::new(), used_ir);
    };
    let total = full_src.lines().count().max(1);
    let mut protected: Vec<(usize, usize)> = hit.matched_lines.iter().map(|&l| (l, l)).collect();
    let mut cursor = 1usize;
    for &(ws, we) in &hit.windows {
        if cursor < ws { protected.push((cursor, ws - 1)); }
        cursor = we.saturating_add(1);
    }
    if cursor <= total { protected.push((cursor, total)); }
    let mut used_ir = false;
    let folded = fold_search_hit_with_idioms(
        full_src, hit.lang, &hit.windows, &protected, idioms, session_seen,
        |sentinel_src| {
            let (body, ir) = render_search_hit_body_detailed(
                hit, sentinel_src, registry, transpiler, params.line_numbers, params.full, compiled,
            );
            used_ir = ir;
            body
        },
    );
    (folded.text, folded.legend_line, folded.folded_idioms, used_ir)
}
