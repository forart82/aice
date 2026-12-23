use aice_aice_ir::DefaultAiceTranspiler;
use aice_aice_ir::ir::TranspileOpts;
use aice_ast_engine::EngineRegistry;
use aice_governance::binary_probe::DEFAULT_MAX_TEXT_FILE_BYTES;
use aice_governance::{OutputSurface, ReadOp};
use aice_lang_registry::{AdapterLookup, LanguageId, SymbolNode, detect_language};

use crate::SeenIdiomsMap;
use crate::budget::count_lines_exact;
use crate::enrich_ctx::WorkspaceEnrichCtx;
use crate::import_summary::format_import_summary_if_hidden;
use crate::matcher::ResolvedTarget;
use crate::read_enrich::{ReadTargetMeta, build_read_header, header_includes_lang, is_line_range_only};
use crate::render_large::render_oversized_target;
use crate::render_selector::{SelectorCtx, SelectorOut, render_selector_part_enriched};
use crate::selector::TargetSelector;
use crate::transpile::{
    parse_for_read, render_outline_aice_for_surface, render_outline_aice_with_src,
    transpile_full_aice, transpile_full_aice_detailed,
};
use crate::transpile_helpers::extract_ts_reexport_outline;

/// Rule 9 module ceiling: files `<= 300L` are delivered in full on Turn 1 (no outline round-trip).
pub(crate) const AUTO_OUTLINE_MIN_LINES: usize = 300;

pub(crate) struct SingleRenderResult {
    pub header: String,
    pub raw_baseline: String,
    pub realistic_native: Option<String>,
    pub emitted: String,
    pub outline_text: String,
    pub lang: LanguageId,
    pub error: Option<String>,
    pub wasted_payload: Option<String>,
    /// Native body (no IR / no idiom folding) with disk-line anchors when `emitted` is IR-compressed.
    pub native_alt: Option<String>,
    pub auto_outlined: bool,
    pub emitted_ir: bool,
    pub is_outline: bool,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_resolved_target_enriched(
    target: &ResolvedTarget,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    op: &ReadOp,
    surface: OutputSurface,
    is_single_target: bool,
    enrich: Option<&mut WorkspaceEnrichCtx>,
    mut session_seen: Option<&mut SeenIdiomsMap>,
) -> SingleRenderResult {
    if target.is_binary {
        let bytes = std::fs::metadata(&target.canonical).map_or(0, |m| m.len());
        return binary_skip_result(&target.rel_path, bytes);
    }

    let meta_fs = match std::fs::metadata(&target.canonical) {
        Ok(m) => m,
        Err(e) => return err_result(format!("Failed to stat {}: {e}", target.rel_path), None),
    };
    if meta_fs.len() > DEFAULT_MAX_TEXT_FILE_BYTES {
        return render_oversized_target(target, meta_fs.len(), registry, transpiler, op);
    }
    let src = match std::fs::read_to_string(&target.canonical) {
        Ok(s) if !s.as_bytes().contains(&0) => s,
        Ok(_) => return binary_skip_result(&target.rel_path, meta_fs.len()),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            return binary_skip_result(&target.rel_path, meta_fs.len());
        }
        Err(e) => return err_result(format!("Failed reading {}: {e}", target.rel_path), None),
    };

    let is_empty_ok = target
        .spec
        .selectors
        .iter()
        .all(|s| matches!(s, TargetSelector::Full | TargetSelector::Outline | TargetSelector::OutlineRange { .. }));
    if src.is_empty() && is_empty_ok {
        let header = format!("// file: {}\n", target.rel_path);
        return SingleRenderResult {
            header: header.clone(),
            raw_baseline: String::new(),
            realistic_native: None,
            emitted: header,
            outline_text: String::new(),
            lang: LanguageId::PlainText,
            error: None,
            wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: false,
        };
    }

    let fast_md_lines = !op.outline
        && !op.outline_target
        && !op.json
        && !target.spec.selectors.is_empty()
        && target.spec.selectors.iter().all(|s| {
            matches!(s, TargetSelector::LineRange { .. } | TargetSelector::InvertedLineRange { .. })
        })
        && detect_language(&target.canonical, &src) == LanguageId::Markdown;
    let (lang, tree) = if fast_md_lines {
        (LanguageId::Markdown, None)
    } else {
        parse_for_read(registry, &target.canonical, &src)
    };
    let use_ir = op.ir && !op.raw;
    let header_has_lang = header_includes_lang(lang, op);
    let opts = TranspileOpts {
        compact: op.compact,
        include_types: op.include_types,
        preserve_docs: true,
        emit_module_header: !header_has_lang,
    };
    let total_lines = count_lines_exact(&src);
    let skip_ast_summary = !op.outline && !op.outline_target && !op.json && is_line_range_only(target);
    let syms: Vec<SymbolNode> = if skip_ast_summary {
        Vec::new()
    } else {
        tree.as_ref()
            .and_then(|t| registry.adapter(lang).map(|a| a.extract_symbols(t, &src)))
            .unwrap_or_default()
    };
    let outline_view = if skip_ast_summary {
        None
    } else {
        registry
            .slicer(lang)
            .and_then(|s| tree.as_ref().map(|t| s.outline(t, &src, op.depth.unwrap_or(0), op.include_types)))
    };
    let has_outline_content = outline_view.as_ref().is_some_and(|ov| {
        !ov.entries.is_empty() || !extract_ts_reexport_outline(lang, &src).is_empty()
    });
    let outline_text = outline_view
        .as_ref()
        .filter(|_| has_outline_content)
        .map(|ov| render_outline_aice_with_src(ov, lang, &src, &target.rel_path, false))
        .unwrap_or_default();

    let is_reexport_only = outline_view.as_ref().is_some_and(|ov| ov.entries.is_empty())
        && !extract_ts_reexport_outline(lang, &src).is_empty();
    let is_full_only = target.spec.selectors.len() == 1
        && matches!(target.spec.selectors[0], TargetSelector::Full);
    let force_outline = op.outline || (op.outline_target && !target.is_expanded);
    if force_outline {
        let opt_range = target.spec.selectors.iter().find_map(|s| match *s {
            TargetSelector::OutlineRange { start, end } | TargetSelector::LineRange { start, end } => Some((start, end)),
            _ => None,
        });
        let meta = ReadTargetMeta { line_range: opt_range.map(|(s, e)| (s.max(1).min(total_lines.max(1)), e.max(s).min(total_lines.max(1)))), ..ReadTargetMeta::default() };
        let header = build_read_header(target, lang, total_lines, &syms, &meta, op, is_single_target, enrich);
        let mut emitted = header.clone();
        let (is_outline_body, realistic_native) = if let Some((s, e)) = opt_range {
            emitted.push_str(&crate::outline_range::render_outline_range(outline_view.as_ref(), lang, &src, &target.rel_path, total_lines, s, e));
            let slice = crate::render_selector::slice_lines(&src, s, e).content;
            (true, (!slice.is_empty()).then_some(slice))
        } else if let Some(ov) = outline_view.as_ref() {
            if let Some(imp) = format_import_summary_if_hidden(&src, lang, None) { emitted.push_str(&imp); }
            emitted.push_str(&render_outline_aice_with_src(ov, lang, &src, &target.rel_path, false));
            (true, None)
        } else if use_ir {
            emitted.push_str(&transpile_full_aice(transpiler, tree.as_ref(), lang, &src, &opts));
            (false, None)
        } else {
            emitted.push_str(&src);
            (false, None)
        };
        return SingleRenderResult {
            header, raw_baseline: src, realistic_native, emitted, outline_text, lang,
            error: None, wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: is_outline_body,
        };
    }

    let want_auto_outline = is_full_only
        && !op.full
        && !op.raw
        && total_lines > AUTO_OUTLINE_MIN_LINES
        && lang != LanguageId::PlainText
        && has_outline_content;
    if want_auto_outline && let Some(ov) = outline_view.as_ref() {
        let is_mcp = matches!(surface, OutputSurface::Mcp);
        let auto_out = render_outline_aice_for_surface(ov, lang, &src, &target.rel_path, true, is_mcp);
        let auto_out_with_imp = format_import_summary_if_hidden(&src, lang, None)
            .map(|imp| format!("{imp}{auto_out}"))
            .unwrap_or_else(|| auto_out.clone());
        let (body, emitted_ir, used_auto) = if is_reexport_only {
            (auto_out, false, true)
        } else if use_ir {
            let (full_aice, used_ir) = transpile_full_aice_detailed(transpiler, tree.as_ref(), lang, &src, &opts);
            let saves_enough = full_aice.len().saturating_sub(auto_out.len()) >= 1_000;
            let use_auto = saves_enough
                && auto_out.len() * 100 < full_aice.len() * 80
                && auto_out.len() < src.len();
            if use_auto { (auto_out_with_imp, false, true) } else { (full_aice, used_ir, false) }
        } else {
            let saves_enough = src.len().saturating_sub(auto_out.len()) >= 1_000;
            let use_auto = saves_enough && auto_out.len() * 100 < src.len() * 80;
            if use_auto { (auto_out_with_imp, false, true) } else { (src.clone(), false, false) }
        };
        let native_alt = emitted_ir.then(|| src.clone());
        let meta = ReadTargetMeta { emitted_ir, ..ReadTargetMeta::default() };
        let mut header = build_read_header(target, lang, total_lines, &syms, &meta, op, is_single_target, enrich);
        if !used_auto && !op.include_deps && !op.include_callers && !op.raw && !op.json {
            header = crate::read_header_cap::enforce_whole_file_header_ceiling(header, &target.rel_path, &body, &src, true);
        }
        let mut emitted = format!("{header}{body}");
        if !emitted.ends_with('\n') { emitted.push('\n'); }
        return SingleRenderResult {
            header, raw_baseline: src, realistic_native: None, emitted, outline_text, lang,
            error: None, wasted_payload: None, native_alt, auto_outlined: used_auto, emitted_ir, is_outline: used_auto,
        };
    }

    let ctx = SelectorCtx {
        target, src: &src, total_lines, lang, tree: tree.as_ref(), syms: &syms,
        registry, transpiler, opts: &opts, op,
    };
    let idioms_ref = enrich.as_deref().map(|e| &e.idioms).cloned();
    let mut body = String::new();
    let mut realistic_parts = Vec::new();
    let mut target_meta = ReadTargetMeta::default();
    for sel in &target.spec.selectors {
        let mut out = SelectorOut {
            emitted: &mut body,
            realistic_parts: &mut realistic_parts,
            meta: &mut target_meta,
            idioms: idioms_ref.as_ref(),
            session_seen: session_seen.as_deref_mut(),
        };
        if let Err(msg) = render_selector_part_enriched(sel, &ctx, &mut out) {
            return err_result(msg, None);
        }
        if !body.ends_with('\n') { body.push('\n'); }
    }
    if !body.ends_with('\n') { body.push('\n'); }
    let native_alt = (target_meta.emitted_ir || !target_meta.folded_idioms.is_empty())
        .then(|| render_native_body(&ctx, &target.spec.selectors))
        .flatten();
    let mut header = build_read_header(target, lang, total_lines, &syms, &target_meta, op, is_single_target, enrich);
    let enforce_whole_cap = is_full_only && !op.include_deps && !op.include_callers && !op.raw && !op.json;
    header = crate::read_header_cap::enforce_whole_file_header_ceiling(header, &target.rel_path, &body, &src, enforce_whole_cap);
    let emitted = format!("{header}{body}");
    let has_full_or_outline = target.spec.selectors.iter()
        .any(|s| matches!(s, TargetSelector::Full | TargetSelector::Outline));
    let is_outline = !target.spec.selectors.is_empty()
        && target.spec.selectors.iter().all(|s| matches!(s, TargetSelector::Outline | TargetSelector::OutlineRange { .. }))
        && (tree.is_some() || target.spec.selectors.iter().any(|s| matches!(s, TargetSelector::OutlineRange { .. })));
    let realistic_native = (!realistic_parts.is_empty() && !has_full_or_outline).then(|| realistic_parts.join("\n"));
    SingleRenderResult {
        header, raw_baseline: src, realistic_native, emitted, outline_text, lang,
        error: None, wasted_payload: None, native_alt, auto_outlined: false, emitted_ir: target_meta.emitted_ir, is_outline,
    }
}

/// Native (no IR, no idiom folding) rendering of the same selectors with real disk-line anchors,
/// used by the inline cap so `next: <file>:Lx-Ly` cursors always reference authentic disk lines.
fn render_native_body(ctx: &SelectorCtx<'_>, selectors: &[TargetSelector]) -> Option<String> {
    let native_op = ReadOp { ir: false, ..ctx.op.clone() };
    let nctx = SelectorCtx { op: &native_op, ..*ctx };
    let (mut body, mut parts, mut meta) = (String::new(), Vec::new(), ReadTargetMeta::default());
    for sel in selectors {
        let mut out = SelectorOut {
            emitted: &mut body, realistic_parts: &mut parts, meta: &mut meta, idioms: None, session_seen: None,
        };
        render_selector_part_enriched(sel, &nctx, &mut out).ok()?;
        if !body.ends_with('\n') { body.push('\n'); }
    }
    Some(body)
}

pub(crate) fn binary_skip_result(rel_path: &str, bytes: u64) -> SingleRenderResult {
    SingleRenderResult {
        header: String::new(),
        raw_baseline: String::new(),
        realistic_native: None,
        emitted: format!("// [binary file skipped: {rel_path} ({bytes} bytes)]\n"),
        outline_text: String::new(),
        lang: LanguageId::PlainText,
        error: None,
        wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: false,
    }
}

pub(crate) fn err_result(msg: String, wasted: Option<String>) -> SingleRenderResult {
    SingleRenderResult {
        header: String::new(),
        raw_baseline: String::new(),
        realistic_native: None,
        emitted: String::new(),
        outline_text: String::new(),
        lang: LanguageId::PlainText,
        error: Some(msg),
        wasted_payload: wasted, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: false,
    }
}
