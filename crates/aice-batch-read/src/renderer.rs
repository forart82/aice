use std::time::{Duration, Instant};

use aice_aice_ir::DefaultAiceTranspiler;
use aice_ast_engine::EngineRegistry;
use aice_governance::{Governed, OutputSurface, ReadOp};
use aice_lang_registry::LanguageId;

use crate::budget::{count_cl100k_exact, count_lines_exact, effective_read_token_budget};
use crate::budget_fill::{BudgetCandidate, apply_water_fill_budget};
use crate::enrich_ctx::{READ_ENRICH_WALL_BUDGET_MS, WorkspaceEnrichCtx};
use crate::inline_cap::{
    delivered_body_for_truncated_read, greedy_cap_bundle_to_bytes, resolve_inline_cap,
};
use crate::inline_cap_meta::collect_output_flags;
use crate::matcher::{
    ResolvedTarget, apply_cli_symbol_flag, resolve_targets_with_governance, validate_dir_selectors,
};
use crate::read_enrich::{
    TIGHT_BUDGET_MIN_HEADER_TOKENS, expand_directory_targets, is_line_range_only,
};
use crate::render_json::{
    ReadJsonInput, append_stats_footer_within_budget, format_read_json, resolve_pack_language,
    resolve_stats_fill_budget,
};
use crate::render_single::{SingleRenderResult, render_resolved_target_enriched};
use crate::selector::{ParsedTargetSpec, TargetSelector};
use crate::topo_order::build_topo_pack;
use crate::{BatchReadPack, SeenIdiomsMap};

pub(crate) fn render_pack_with_session(
    governed: &Governed,
    specs: &[ParsedTargetSpec],
    op: &ReadOp,
    file_label: String,
    mut seen_idioms: Option<&mut SeenIdiomsMap>,
) -> BatchReadPack {
    let mut working_specs = specs.to_vec();
    apply_cli_symbol_flag(&mut working_specs, op.symbol.as_deref());

    let (resolved, resolve_errors) = resolve_targets_with_governance(governed, &working_specs);
    if resolved.is_empty() && !resolve_errors.is_empty() {
        return error_pack(file_label, resolve_errors.join("\n"), None);
    }
    let dir_sel_errors = validate_dir_selectors(&resolved, governed.surface());
    if !dir_sel_errors.is_empty() {
        return error_pack(file_label, dir_sel_errors.join("\n"), None);
    }

    let expanded = expand_directory_targets(governed, resolved, op);
    if expanded.is_empty() && resolve_errors.is_empty() && !op.json && op.max_tokens != Some(0) {
        return BatchReadPack {
            raw_baseline: String::new(), emitted_output: format!("// No files found in {file_label}\n"),
            file_label, stderr_output: String::new(), exit_code: 0, realistic_native_payload: None,
            multi_files: Vec::new(), language: None, is_search_mode: false, is_files_mode: false,
            has_expanded_context: false, preserved_trivia_tokens: 0, wasted_input_tokens: None, read_flags: Vec::new(),
        };
    }
    let registry = EngineRegistry::new();
    let transpiler = DefaultAiceTranspiler;
    let topo = build_topo_pack(governed, expanded, &registry, op);
    let skip_enrich = op.raw || op.max_tokens.is_some_and(|mt| mt <= TIGHT_BUDGET_MIN_HEADER_TOKENS);
    let all_line_ranges = !op.outline
        && !op.outline_target
        && !op.include_deps
        && !op.include_callers
        && !topo.ordered_targets.is_empty()
        && topo.ordered_targets.iter().filter(|t| !t.is_dir).all(is_line_range_only);
    let mut enrich = if skip_enrich {
        WorkspaceEnrichCtx::empty(governed.project_root().to_path_buf())
    } else if all_line_ranges {
        WorkspaceEnrichCtx::idioms_only(governed)
    } else {
        let deadline = Instant::now() + Duration::from_millis(READ_ENRICH_WALL_BUDGET_MS);
        WorkspaceEnrichCtx::build_with_deadline(governed, &registry, topo.ws_inputs, false, Some(deadline))
    };
    let is_single_target = topo.ordered_targets.len() == 1;

    let mut rendered: Vec<(ResolvedTarget, SingleRenderResult)> = Vec::new();
    let mut errors = resolve_errors;
    let mut wasted_tokens = 0usize;
    let mut has_wasted = false;

    for t in topo.ordered_targets {
        let single = if t.is_dir {
            crate::dir_listing::render_dir_listing_target(governed, &t, op)
        } else {
            render_resolved_target_enriched(
                &t, &registry, &transpiler, op, governed.surface(),
                is_single_target, Some(&mut enrich), seen_idioms.as_deref_mut(),
            )
        };
        if let Some(err) = single.error {
            errors.push(err);
            if let Some(w) = single.wasted_payload {
                wasted_tokens += count_cl100k_exact(&w);
                has_wasted = true;
            }
            continue;
        }
        rendered.push((t, single));
    }

    if rendered.is_empty() && !errors.is_empty() {
        return error_pack(
            file_label,
            errors.join("\n"),
            has_wasted.then_some(wasted_tokens),
        );
    }

    let has_sel = |t: &ResolvedTarget| {
        !t.is_expanded && t.spec.selectors.iter().any(|s| {
            matches!(s, TargetSelector::Symbol(_) | TargetSelector::LineRange { .. } | TargetSelector::Regex(_) | TargetSelector::IntraBlock(_))
        })
    };
    let has_explicit_selectors = rendered.iter().any(|(t, _)| has_sel(t));
    let single_mcp_full = governed.surface() == OutputSurface::Mcp && rendered.len() == 1 && op.full;
    let no_compact = |t: &ResolvedTarget| {
        t.is_dir || has_sel(t) || op.outline || op.outline_target || t.spec.selectors.iter().any(|s| {
            matches!(s, TargetSelector::Outline | TargetSelector::OutlineRange { .. } | TargetSelector::Imports)
        })
    };
    let candidates: Vec<BudgetCandidate> = rendered
        .iter()
        .map(|(t, s)| BudgetCandidate {
            rel_path: t.rel_path.clone(),
            header: s.header.clone(),
            emitted: s.emitted.clone(),
            outline_text: if no_compact(t) || single_mcp_full { String::new() } else { s.outline_text.clone() },
            is_expanded: t.is_expanded,
            synthetic_module_line: (s.lang != LanguageId::PlainText && s.lang != LanguageId::Aice)
                .then(|| format!("module {}", s.lang.canonical_name())),
            native_alt: s.native_alt.clone(),
            raw_lines: count_lines_exact(&s.raw_baseline),
            raw_bytes: s.raw_baseline.len(),
            is_markdown: s.lang == LanguageId::Markdown,
            is_outline: s.is_outline, is_dir: t.is_dir,
        })
        .collect();
    let caller_paths: Vec<String> = topo.caller_hits.iter().map(|h| h.caller_path.clone()).collect();
    let max_tokens = effective_read_token_budget(
        governed.surface(),
        op.max_tokens,
        op.full || op.raw,
        has_explicit_selectors,
    );
    let topo_prio = op.include_deps || op.include_callers;
    let est_chars: usize = rendered
        .iter()
        .filter(|(t, _)| !t.is_expanded)
        .map(|(_, s)| s.raw_baseline.chars().count())
        .sum();
    let (fill_budget, reserved_stats) = resolve_stats_fill_budget(
        max_tokens, op.stats, op.json, op.max_tokens, topo.dep_paths.len(), caller_paths.len(), est_chars,
    );
    let mut outcome = apply_water_fill_budget(&candidates, fill_budget, topo_prio);
    if reserved_stats && outcome.included_indices.is_empty() {
        outcome = apply_water_fill_budget(&candidates, max_tokens, topo_prio);
    }
    let inline_cap = resolve_inline_cap(governed.surface(), op, candidates.len(), has_explicit_selectors);
    if let Some(cap_bytes) = inline_cap {
        let err_reserve = if governed.surface() == OutputSurface::Mcp && !op.json && !errors.is_empty() {
            errors.join("\n").len().saturating_add(1)
        } else {
            0
        };
        outcome = greedy_cap_bundle_to_bytes(
            &candidates, outcome, cap_bytes.saturating_sub(err_reserve), topo_prio, governed.surface(),
        );
    }
    let bundle = outcome.bundle;

    let mut raw_parts = Vec::new();
    let mut realistic_parts = Vec::new();
    let mut multi_files = Vec::new();
    let mut detected_langs = Vec::new();
    let mut target_content = String::new();
    let mut target_outline = String::new();
    let mut target_chars = 0usize;

    let any_realistic = outcome.included_indices.iter().any(|&i| rendered[i].1.realistic_native.is_some());
    let (mut any_auto_outline, mut any_ir) = (false, false);
    for idx in outcome.included_indices {
        let (t, s) = &rendered[idx];
        any_auto_outline |= s.auto_outlined;
        any_ir |= s.emitted_ir;
        multi_files.push(t.rel_path.clone());
        if !t.is_binary {
            detected_langs.push(s.lang);
        }
        if !t.is_expanded {
            if target_content.is_empty() {
                target_content = s.emitted.clone();
                target_outline = s.outline_text.clone();
            } else {
                target_content.push_str(&s.emitted);
            }
            target_chars += s.raw_baseline.chars().count();
        }
        if !s.raw_baseline.is_empty() {
            raw_parts.push(s.raw_baseline.as_str());
        }
        if any_realistic {
            let part = s.realistic_native.as_deref().unwrap_or(s.raw_baseline.as_str());
            if !part.is_empty() {
                realistic_parts.push(part);
            }
        }
    }

    let has_expanded = !topo.dep_paths.is_empty() || !caller_paths.is_empty();
    let raw_baseline = raw_parts.join("\n");
    let mut realistic_native_payload =
        (!realistic_parts.is_empty()).then(|| realistic_parts.join("\n"));
    if outcome.any_truncated && !raw_baseline.is_empty() {
        let delivered = delivered_body_for_truncated_read(&bundle);
        let keep_existing = realistic_native_payload
            .as_deref()
            .is_some_and(|rn| count_cl100k_exact(rn) <= count_cl100k_exact(&delivered));
        if !keep_existing {
            realistic_native_payload = Some(delivered);
        }
    }

    let mut emitted_output = if op.json {
        let primary_path = multi_files.first().map_or(file_label.as_str(), String::as_str);
        format_read_json(&ReadJsonInput {
            target_path: primary_path,
            target_content: &target_content,
            target_outline: &target_outline,
            dependencies: &topo.dep_paths,
            callers: &caller_paths,
            formatted_bundle: &bundle,
        })
    } else {
        bundle
    };

    if op.stats && !op.json {
        append_stats_footer_within_budget(
            &mut emitted_output,
            topo.dep_paths.len(),
            caller_paths.len(),
            target_chars,
            op.max_tokens,
        );
    }

    let language = resolve_pack_language(&detected_langs);
    let preserved_trivia_tokens = emitted_output
        .lines()
        .filter(|l| l.trim_start().starts_with('#'))
        .map(count_cl100k_exact)
        .sum();
    let stderr_output = if errors.is_empty() {
        String::new()
    } else {
        format!("{}\n", errors.join("\n"))
    };

    let has_sel_kind = |pred: fn(&TargetSelector) -> bool| {
        working_specs.iter().any(|sp| sp.selectors.iter().any(pred))
    };
    let sel_kind = if op.outline || op.outline_target {
        Some("sel:outline")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::LineRange { .. } | TargetSelector::InvertedLineRange { .. })) {
        Some("sel:lines")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::Symbol(_))) {
        Some("sel:symbol")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::Regex(_))) {
        Some("sel:regex")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::IntraBlock(_))) {
        Some("sel:intra")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::Imports)) {
        Some("sel:imports")
    } else if has_sel_kind(|s| matches!(s, TargetSelector::Outline | TargetSelector::OutlineRange { .. })) {
        Some("sel:outline")
    } else {
        Some("sel:full")
    };
    let read_flags = collect_output_flags(
        outcome.any_truncated, outcome.any_compacted, any_auto_outline, any_ir, &emitted_output, sel_kind,
    );

    BatchReadPack {
        raw_baseline, emitted_output, file_label, stderr_output, exit_code: 0,
        realistic_native_payload, multi_files, language, is_search_mode: false, is_files_mode: false,
        has_expanded_context: has_expanded, preserved_trivia_tokens, wasted_input_tokens: None, read_flags,
    }
}

fn error_pack(file_label: String, mut stderr: String, wasted: Option<usize>) -> BatchReadPack {
    if !stderr.is_empty() && !stderr.ends_with('\n') { stderr.push('\n'); }
    BatchReadPack {
        raw_baseline: String::new(), emitted_output: String::new(), file_label, stderr_output: stderr,
        exit_code: 1, realistic_native_payload: None, multi_files: Vec::new(), language: None,
        is_search_mode: false, is_files_mode: false, has_expanded_context: false,
        preserved_trivia_tokens: 0, wasted_input_tokens: wasted, read_flags: Vec::new(),
    }
}
