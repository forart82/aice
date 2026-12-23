use std::path::PathBuf;
use std::time::{Duration, Instant};

use aice_aice_ir::DefaultAiceTranspiler;
use aice_ast_engine::EngineRegistry;
use aice_governance::binary_probe::DEFAULT_MAX_TEXT_FILE_BYTES;
use aice_governance::{Governed, OperationKind, OperationTargets, ReadOp, SearchOp};
use aice_lang_registry::detect_language;

use crate::budget::effective_token_budget;
use crate::enrich_ctx::{READ_ENRICH_WALL_BUDGET_MS, WorkspaceEnrichCtx};
use crate::gitignore::to_rel_posix;
use crate::render_json::{append_stats_footer_within_budget, resolve_stats_fill_budget};
use crate::search_adapt::{
    SearchDensityTier, budget_compact_hits, choose_density_tier, render_adaptive_file_list,
    render_compact_hits,
};
use crate::search_enrich::{EnrichedSearchHit, enrich_top_hits, is_non_code_search_lang};
use crate::search_glob::walk_search_targets;
use crate::search_json::{budget_files_with_matches, build_budgeted_bundle, format_search_json};
use crate::search_large::{SearchSource, build_mixed_rg_baseline, stream_search_large_file};
use crate::search_rank::{SearchHit, build_windows, score_file_matches};
use crate::search_validate::{
    cap_surface_search_output, compile_search_query, error_pack_with_mode, filter_lines_by_symbol,
    format_missing_targets_note, partition_explicit_targets,
};
use crate::{BatchReadPack, SeenIdiomsMap, verify_authorized_targets};

pub struct SearchParams<'a> {
    pub pattern: &'a str,
    pub targets: &'a [String],
    pub context_lines: Option<usize>,
    pub line_numbers: bool,
    pub symbol: Option<&'a str>,
    pub files_with_matches: bool,
    pub full: bool,
    pub raw: bool,
    pub include_deps: bool,
    pub include_callers: bool,
    pub max_tokens: Option<usize>,
    pub json: bool,
    pub stats: bool,
    pub from_read_flag: bool,
}

pub fn execute_search(governed: &Governed, op: &SearchOp) -> Result<BatchReadPack, String> {
    execute_search_with_session(governed, op, None)
}

pub fn execute_search_with_session(
    governed: &Governed,
    op: &SearchOp,
    seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Result<BatchReadPack, String> {
    let expected = op.target_paths_in_dir(governed.cwd());
    let has_raw = !op.targets.is_empty() || !op.target_paths.is_empty();
    verify_authorized_targets(governed, OperationKind::Search, &expected, has_raw)?;
    let params = SearchParams {
        pattern: &op.pattern, targets: &op.targets, context_lines: op.context_lines,
        line_numbers: op.line_numbers, symbol: op.symbol.as_deref(),
        files_with_matches: op.files_with_matches, full: op.full, raw: false,
        include_deps: false, include_callers: false, max_tokens: op.max_tokens,
        json: op.json, stats: op.stats, from_read_flag: false,
    };
    Ok(run_search_core(governed, &params, seen_idioms))
}

pub fn execute_read_search_with_session(
    governed: &Governed, op: &ReadOp, seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Result<BatchReadPack, String> {
    let params = SearchParams {
        pattern: op.search.as_deref().unwrap_or(""), targets: &op.targets,
        context_lines: op.context_lines, line_numbers: true, symbol: op.symbol.as_deref(),
        files_with_matches: false, full: op.full, raw: op.raw, include_deps: op.include_deps,
        include_callers: op.include_callers, max_tokens: op.max_tokens, json: op.json,
        stats: op.stats, from_read_flag: true,
    };
    Ok(run_search_core(governed, &params, seen_idioms))
}

fn run_search_core(
    governed: &Governed,
    params: &SearchParams<'_>,
    seen_idioms: Option<&mut SeenIdiomsMap>,
) -> BatchReadPack {
    let validated = match compile_search_query(params.pattern) {
        Ok(v) => v,
        Err(msg) => return error_pack_with_mode("<directory>", msg, true, false),
    };
    let (eff_targets, missing_targets) = match partition_explicit_targets(governed, params.targets) {
        Ok(pair) => pair,
        Err(msg) => return error_pack_with_mode("<directory>", msg, true, false),
    };
    let walk = match walk_search_targets(governed, &eff_targets, params.full) {
        Ok(w) => w,
        Err(msg) => return error_pack_with_mode("<directory>", msg, true, false),
    };

    let root = governed.project_root();
    let compiled = validated.compiled;
    let mut stderr_output = validated.hint;
    stderr_output.push_str(&format_missing_targets_note(&missing_targets));
    let ctx = params.context_lines.unwrap_or(0);
    let registry = EngineRegistry::new();
    let transpiler = DefaultAiceTranspiler;

    let mut candidate_hits: Vec<(SearchHit, SearchSource)> = Vec::new();
    for wf in walk.files {
        if wf.is_binary { continue; }
        let rel_path = to_rel_posix(root, &wf.path);
        if wf.byte_size > DEFAULT_MAX_TEXT_FILE_BYTES {
            if params.symbol.is_none()
                && let Some((hit, src)) = stream_search_large_file(&wf, rel_path, params.pattern, &compiled, ctx)
            {
                candidate_hits.push((hit, src));
            }
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&wf.path) else { continue; };
        if src.as_bytes().contains(&0) { continue; }
        let lines: Vec<&str> = src.lines().collect();
        let Some((mut score, mut matched_lines)) =
            score_file_matches(&rel_path, params.pattern, &compiled, &lines)
        else {
            continue;
        };
        let lang = detect_language(&wf.path, &src);
        if let Some(sym_filter) = params.symbol.map(str::trim).filter(|s| !s.is_empty()) {
            let scoped = filter_lines_by_symbol(&registry, lang, &src, sym_filter, &matched_lines);
            if scoped.is_empty() {
                continue;
            }
            matched_lines = scoped;
            score += 200.0;
        }
        let windows = build_windows(&matched_lines, lines.len(), ctx);
        let abs_path: PathBuf = wf.path;
        candidate_hits.push((
            SearchHit {
                rel_path,
                abs_path,
                lang,
                score,
                matched_lines,
                windows,
            },
            SearchSource::Full(src),
        ));
    }

    candidate_hits.sort_by(|a, b| {
        b.0.score.total_cmp(&a.0.score).then_with(|| a.0.rel_path.cmp(&b.0.rel_path))
    });
    let hits: Vec<SearchHit> = candidate_hits.iter().map(|(h, _)| h.clone()).collect();
    let sources: Vec<SearchSource> = candidate_hits.into_iter().map(|(_, s)| s).collect();
    let max_tokens = effective_token_budget(governed.surface(), params.max_tokens);
    let est_chars: usize = sources.iter().map(SearchSource::char_count).sum();
    let (fill_budget, reserved_stats) = resolve_stats_fill_budget(
        max_tokens, params.stats, params.json, params.max_tokens, 0, 0, est_chars,
    );

    let (mut emitted_output, multi_files, raw_baseline, included_chars, dep_cnt, caller_cnt) = if hits.is_empty() {
        let empty_out = if params.json {
            format_search_json(params.pattern, &[], &[], "", params.files_with_matches)
        } else if params.max_tokens == Some(0) {
            String::new()
        } else {
            let scope = if params.targets.is_empty() { ".".to_string() } else { params.targets.join(", ") };
            if governed.surface() == aice_governance::OutputSurface::Mcp || params.from_read_flag {
                format!("// No matches found for \"{}\" in {scope}\n", params.pattern)
            } else {
                format!("// No matches found in {scope}\n")
            }
        };
        (empty_out, Vec::new(), String::new(), 0usize, 0usize, 0usize)
    } else if params.files_with_matches {
        let mut sorted_paths: Vec<String> = hits.iter().map(|h| h.rel_path.clone()).collect();
        sorted_paths.sort();
        let (mut out, mut kept) = budget_files_with_matches(
            params.pattern, &sorted_paths, params.max_tokens, fill_budget, params.json,
        );
        if reserved_stats && kept.is_empty() {
            (out, kept) = budget_files_with_matches(
                params.pattern, &sorted_paths, params.max_tokens, max_tokens, params.json,
            );
        }
        let baseline = if kept.is_empty() { String::new() } else { format!("{}\n", kept.join("\n")) };
        let inc_chars: usize = hits
            .iter()
            .zip(sources.iter())
            .filter(|(h, _)| kept.contains(&h.rel_path))
            .map(|(_, s)| s.char_count())
            .sum();
        (out, kept, baseline, inc_chars, 0usize, 0usize)
    } else if choose_density_tier(hits.len(), params) == SearchDensityTier::FileListSummary {
        let (out, kept, baseline, inc_chars) =
            render_adaptive_file_list(governed, &hits, &sources, params.pattern, fill_budget);
        (out, kept, baseline, inc_chars, 0usize, 0usize)
    } else {
        let mut tier = choose_density_tier(hits.len(), params);
        let run_compact = |budget: usize| {
            let keep_explicit = params.include_deps || params.include_callers;
            let skip_ws = !keep_explicit && hits.iter().take(5).all(|h| is_non_code_search_lang(h.lang));
            let deadline = Instant::now() + Duration::from_millis(READ_ENRICH_WALL_BUDGET_MS);
            let mut enrich = WorkspaceEnrichCtx::build_with_deadline(
                governed, &registry, skip_ws.then(Vec::new), params.raw, Some(deadline),
            );
            let mut list = render_compact_hits(&hits, &sources, &registry, params.pattern, keep_explicit, &mut enrich);
            let b = budget_compact_hits(&hits, &sources, &mut list, params.pattern, budget, params.max_tokens, governed.surface());
            (list, b)
        };
        let (mut enriched, mut bo) = match tier {
            SearchDensityTier::Compact => run_compact(fill_budget),
            SearchDensityTier::Rich | SearchDensityTier::FileListSummary => {
                let list = enrich_top_hits(
                    governed, &hits, &sources, &registry, &transpiler, params, Some(&compiled), seen_idioms,
                );
                let b = build_budgeted_bundle(&hits, &list, params, fill_budget, governed.surface());
                if crate::search_bloat::should_downgrade_rich_to_compact(&hits, &sources, &list, &b.bundle, params) {
                    tier = SearchDensityTier::Compact;
                    run_compact(fill_budget)
                } else {
                    (list, b)
                }
            }
        };
        if reserved_stats && bo.included_indices.is_empty() {
            bo = if tier == SearchDensityTier::Compact {
                budget_compact_hits(&hits, &sources, &mut enriched, params.pattern, max_tokens, params.max_tokens, governed.surface())
            } else {
                build_budgeted_bundle(&hits, &enriched, params, max_tokens, governed.surface())
            };
        }
        let inc_hits: Vec<SearchHit> = bo.included_indices.iter().map(|&i| hits[i].clone()).collect();
        let inc_srcs: Vec<SearchSource> = bo.included_indices.iter().map(|&i| sources[i].clone()).collect();
        let inc_enriched: Vec<EnrichedSearchHit> =
            bo.included_indices.iter().filter_map(|&i| enriched.get(i).cloned()).collect();
        let dep_cnt: usize = inc_enriched.iter().map(|e| e.frame.uses.len()).sum();
        let caller_cnt: usize = inc_enriched.iter().map(|e| e.frame.used_by.len()).sum();
        let kept_files: Vec<String> = inc_hits.iter().map(|h| h.rel_path.clone()).collect();
        let baseline = build_mixed_rg_baseline(&inc_hits, &inc_srcs, false);
        let inc_chars: usize = inc_srcs.iter().map(SearchSource::char_count).sum();
        let out = if params.json {
            format_search_json(params.pattern, &kept_files, &inc_enriched, &bo.bundle, false)
        } else {
            bo.bundle
        };
        (out, kept_files, baseline, inc_chars, dep_cnt, caller_cnt)
    };

    if params.stats && !params.json && !emitted_output.is_empty() && !multi_files.is_empty() {
        append_stats_footer_within_budget(
            &mut emitted_output, if params.include_deps { dep_cnt } else { 0 },
            if params.include_callers { caller_cnt } else { 0 }, included_chars, params.max_tokens,
        );
    }
    let capped = cap_surface_search_output(
        governed.surface(), params.full, params.raw, params.json, params.max_tokens.is_some(),
        &stderr_output, &mut emitted_output,
    );
    let content_truncated = capped
        || (!params.json
            && (emitted_output.contains("\n  .. (+")
                || emitted_output.contains("// ... [truncated")
                || emitted_output.ends_with("// ...\n")));
    let realistic_native_payload = (content_truncated && !raw_baseline.is_empty())
        .then(|| delivered_body_for_truncated_search(&emitted_output));
    let read_flags = crate::inline_cap_meta::collect_output_flags(
        content_truncated, false, false, false, &emitted_output, Some("sel:search"),
    );
    BatchReadPack {
        raw_baseline, emitted_output, file_label: "<directory>".to_string(), stderr_output,
        exit_code: 0, realistic_native_payload, multi_files, language: Some("Multi".to_string()),
        is_search_mode: true, is_files_mode: false, has_expanded_context: true,
        preserved_trivia_tokens: 0, wasted_input_tokens: None, read_flags,
    }
}

fn delivered_body_for_truncated_search(emitted: &str) -> String {
    let mut out = Vec::new();
    for line in emitted.lines() {
        let t = line.trim_start();
        if t.starts_with("// #") || t.starts_with("// git") || t.starts_with("// uses:")
            || t.starts_with("// used-by:") || t.starts_with("// also-in")
            || t.starts_with("// ... [search capped") || t.starts_with("// ... [truncated")
            || t.starts_with("// +") || t.starts_with("// [auto:") || t.starts_with("// top #1")
            || t.starts_with("// stats:") || t.starts_with(".. (+") || t == "// ..."
        {
            continue;
        }
        out.push(line);
    }
    if out.is_empty() { String::new() } else { format!("{}\n", out.join("\n")) }
}
