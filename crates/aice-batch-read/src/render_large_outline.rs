use aice_aice_ir::DefaultAiceTranspiler;
use aice_aice_ir::ir::TranspileOpts;
use aice_ast_engine::EngineRegistry;
use aice_governance::ReadOp;
use aice_lang_registry::{AdapterLookup, LanguageId};

use crate::budget::{count_lines_exact, truncate_to_token_budget};
use crate::import_summary::format_import_summary_if_hidden;
use crate::matcher::ResolvedTarget;
use crate::read_enrich::header_includes_lang;
use crate::render_large_stream::{LineReadStop, for_each_utf8_line};
use crate::render_selector::{SelectorCtx, render_selector_part};
use crate::render_single::{SingleRenderResult, binary_skip_result, err_result};
use crate::selector::TargetSelector;
use crate::transpile::{parse_for_read, render_outline_aice_with_src};
use crate::transpile_helpers::extract_ts_reexport_outline;

const MAX_AST_LARGE_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn stream_outline_or_ast_target(
    target: &ResolvedTarget,
    file_len: u64,
    lang: LanguageId,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    op: &ReadOp,
) -> SingleRenderResult {
    let opt_ol_range = target.spec.selectors.iter().find_map(|s| match *s {
        TargetSelector::OutlineRange { start, end } => Some((start, end)),
        TargetSelector::LineRange { start, end } if op.outline || op.outline_target => Some((start, end)),
        _ => None,
    });
    let want_outline = op.outline
        || op.outline_target
        || (!target.spec.selectors.is_empty()
            && target
                .spec
                .selectors
                .iter()
                .all(|s| matches!(s, TargetSelector::Outline | TargetSelector::OutlineRange { .. })));
    if file_len > MAX_AST_LARGE_BYTES {
        if want_outline {
            return stream_large_plain_outline(target, file_len, lang);
        }
        return err_result(
            format!(
                "File {} ({file_len} bytes) is too large for full AST symbol slicing; use :L1-L80, /regex/, or --outline",
                target.rel_path
            ),
            None,
        );
    }

    let mut src = String::with_capacity(file_len as usize);
    match for_each_utf8_line(&target.canonical, &target.rel_path, |_, line| {
        src.push_str(line);
        src.push('\n');
        true
    }) {
        Ok(_) => {}
        Err(LineReadStop::Binary) => return binary_skip_result(&target.rel_path, file_len),
        Err(LineReadStop::Io(msg)) => return err_result(msg, None),
    }

    let (lang, tree) = parse_for_read(registry, &target.canonical, &src);
    let total_lines = count_lines_exact(&src);
    let syms = tree
        .as_ref()
        .and_then(|t| registry.adapter(lang).map(|a| a.extract_symbols(t, &src)))
        .unwrap_or_default();
    let outline_view = registry
        .slicer(lang)
        .and_then(|s| tree.as_ref().map(|t| s.outline(t, &src, op.depth.unwrap_or(0), op.include_types)));
    let has_outline_content = outline_view.as_ref().is_some_and(|ov| {
        !ov.entries.is_empty() || !extract_ts_reexport_outline(lang, &src).is_empty()
    });
    let outline_text = outline_view
        .as_ref()
        .filter(|_| has_outline_content)
        .map(|ov| render_outline_aice_with_src(ov, lang, &src, &target.rel_path, false))
        .unwrap_or_default();
    let header_has_lang = header_includes_lang(lang, op);
    let mut header = if header_has_lang && lang != LanguageId::PlainText {
        format!("// file: {} [L1-L{total_lines}] ({})\n", target.rel_path, lang.canonical_name())
    } else {
        format!("// file: {} [L1-L{total_lines}]\n", target.rel_path)
    };
    if let Some(note) = &target.fuzzy_note {
        header.push_str(note);
    }
    if want_outline {
        if let Some((s, e)) = opt_ol_range {
            let (cs, ce) = (s.max(1).min(total_lines.max(1)), e.max(s).min(total_lines.max(1)));
            let r_hdr = if header_has_lang && lang != LanguageId::PlainText {
                format!("// file: {} [L{cs}-L{ce}] ({})\n", target.rel_path, lang.canonical_name())
            } else {
                format!("// file: {} [L{cs}-L{ce}]\n", target.rel_path)
            };
            let body = crate::outline_range::render_outline_range(outline_view.as_ref(), lang, &src, &target.rel_path, total_lines, s, e);
            let slice = crate::render_selector::slice_lines(&src, s, e).content;
            return SingleRenderResult {
                header: r_hdr.clone(), raw_baseline: slice.clone(), realistic_native: (!slice.is_empty()).then_some(slice),
                emitted: format!("{r_hdr}{body}"), outline_text, lang, error: None,
                wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: true,
            };
        }
        if has_outline_content && let Some(ov) = outline_view.as_ref() {
            let mut emitted = header.clone();
            if let Some(imp) = format_import_summary_if_hidden(&src, lang, None) {
                emitted.push_str(&imp);
            }
            emitted.push_str(&render_outline_aice_with_src(ov, lang, &src, &target.rel_path, false));
            return SingleRenderResult {
                header, raw_baseline: outline_text.clone(), realistic_native: None,
                emitted, outline_text, lang, error: None, wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: true,
            };
        }
        return stream_large_plain_outline(target, file_len, lang);
    }

    let opts = TranspileOpts {
        compact: op.compact,
        include_types: op.include_types,
        preserve_docs: true,
        emit_module_header: !header_has_lang,
    };
    let ctx = SelectorCtx {
        target, src: &src, total_lines, lang, tree: tree.as_ref(),
        syms: &syms, registry, transpiler, opts: &opts, op,
    };
    let mut emitted = header.clone();
    let mut realistic_parts = Vec::new();
    for sel in &target.spec.selectors {
        if let Err(msg) = render_selector_part(sel, &ctx, &mut emitted, &mut realistic_parts) {
            return err_result(msg, None);
        }
        if !emitted.ends_with('\n') {
            emitted.push('\n');
        }
    }
    let joined = realistic_parts.join("\n");
    SingleRenderResult {
        header,
        raw_baseline: joined.clone(),
        realistic_native: (!joined.is_empty()).then_some(joined),
        emitted,
        outline_text,
        lang,
        error: None,
        wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: false,
    }
}

pub(crate) fn stream_large_plain_outline(
    target: &ResolvedTarget,
    file_len: u64,
    lang: LanguageId,
) -> SingleRenderResult {
    let mut head_lines = Vec::new();
    let mut headings = Vec::new();
    let line_no = match for_each_utf8_line(&target.canonical, &target.rel_path, |ln, line| {
        if head_lines.len() < 25 {
            head_lines.push(line.to_string());
        }
        let trimmed = line.trim_start();
        if lang == LanguageId::Markdown && trimmed.starts_with('#') && headings.len() < 80 {
            headings.push(format!("L{ln}: {trimmed}"));
        }
        true
    }) {
        Ok(n) => n,
        Err(LineReadStop::Binary) => return binary_skip_result(&target.rel_path, file_len),
        Err(LineReadStop::Io(msg)) => return err_result(msg, None),
    };
    let header = format!("// file: {} [L1-L{line_no}]\n", target.rel_path);
    let mut body = format!(
        "// [large text file outline: {} ({line_no}L, {file_len} bytes)]\n",
        target.rel_path
    );
    if !headings.is_empty() {
        for h in &headings {
            body.push_str(h);
            body.push('\n');
        }
    } else {
        for (i, l) in head_lines.iter().enumerate() {
            body.push_str(&format!("L{}: {l}\n", i + 1));
        }
    }
    body.push_str(&format!(
        "// ... [use {}:L1-L80 or /regex/ to read specific sections]\n",
        target.rel_path
    ));
    let emitted = format!("{header}{body}");
    SingleRenderResult {
        header,
        raw_baseline: body.clone(),
        realistic_native: Some(body),
        emitted,
        outline_text: String::new(),
        lang,
        error: None,
        wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: true,
    }
}

pub(crate) fn stream_bounded_prefix(
    target: &ResolvedTarget,
    file_len: u64,
    lang: LanguageId,
    max_tokens: usize,
) -> SingleRenderResult {
    let byte_cap = max_tokens.saturating_mul(8).clamp(8_192, 262_144);
    let mut prefix = String::new();
    match for_each_utf8_line(&target.canonical, &target.rel_path, |_, line| {
        prefix.push_str(line);
        prefix.push('\n');
        prefix.len() < byte_cap
    }) {
        Ok(_) => {}
        Err(LineReadStop::Binary) => return binary_skip_result(&target.rel_path, file_len),
        Err(LineReadStop::Io(msg)) => return err_result(msg, None),
    }
    let header = format!("// file: {}\n", target.rel_path);
    let hint = format!(
        "// ... [large file {file_len} bytes; streamed prefix; use {}:L1-L80 or /regex/]",
        target.rel_path
    );
    let (body, _) = truncate_to_token_budget(&prefix, max_tokens.max(16), Some(&hint));
    let emitted = format!("{header}{body}");
    SingleRenderResult {
        header,
        raw_baseline: prefix,
        realistic_native: None,
        emitted,
        outline_text: String::new(),
        lang,
        error: None,
        wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir: false, is_outline: false,
    }
}
