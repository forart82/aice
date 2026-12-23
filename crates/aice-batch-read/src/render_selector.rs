use aice_aice_ir::DefaultAiceTranspiler;
use aice_aice_ir::ir::TranspileOpts;
use aice_ast_engine::EngineRegistry;
use aice_find_engine::{SymbolResolution, format_symbol_suggestions};
use aice_governance::ReadOp;
use aice_idioms::IdiomSet;
use aice_lang_registry::{
    AdapterLookup, AstSlice, LanguageId, ParsedTree, SymbolNode, SymbolSelector,
};

use crate::SeenIdiomsMap;
use crate::enrich_ctx::find_enclosing_symbol;
use crate::idiom_fold::fold_code_with_idioms;
use crate::import_summary::{format_import_summary_if_hidden, format_line_range_prefix};
use crate::matcher::{ResolvedTarget, resolve_symbol_fuzzy};
use crate::read_enrich::ReadTargetMeta;
use crate::regex_compile::compile_slash_regex;
use crate::search_rank::build_windows;
use crate::selector::TargetSelector;
use crate::transpile::{
    SliceTranspileReq, parse_for_read, render_imports_aice_with_raw, render_outline_aice_with_src,
    sibling_hints, transpile_full_aice_detailed, transpile_intra_block_aice_detailed,
    transpile_slice_aice_detailed,
};

pub(crate) struct SelectorCtx<'a> {
    pub target: &'a ResolvedTarget,
    pub src: &'a str,
    pub total_lines: usize,
    pub lang: LanguageId,
    pub tree: Option<&'a ParsedTree>,
    pub syms: &'a [SymbolNode],
    pub registry: &'a EngineRegistry,
    pub transpiler: &'a DefaultAiceTranspiler,
    pub opts: &'a TranspileOpts,
    pub op: &'a ReadOp,
}

pub(crate) struct SelectorOut<'a> {
    pub emitted: &'a mut String,
    pub realistic_parts: &'a mut Vec<String>,
    pub meta: &'a mut ReadTargetMeta,
    pub idioms: Option<&'a IdiomSet>,
    pub session_seen: Option<&'a mut SeenIdiomsMap>,
}

fn emit_slice(
    ctx: &SelectorCtx<'_>,
    slice: &AstSlice,
    tree: Option<&ParsedTree>,
    sym_hint: Option<&str>,
    protected_lines: &[(usize, usize)],
    use_ir: bool,
    out: &mut SelectorOut<'_>,
) -> bool {
    if !ctx.op.raw && let Some(idioms) = out.idioms && idioms.enabled && !idioms.idioms.is_empty() {
        let mut used_ir = false;
        let folded = fold_code_with_idioms(
            &slice.content, ctx.lang, slice.start_line, protected_lines, idioms,
            out.session_seen.as_deref_mut(), use_ir,
            |s| {
                let (txt, ir) = if std::ptr::eq(s.as_ptr(), slice.content.as_ptr()) && s.len() == slice.content.len() {
                    transpile_slice_aice_detailed(&SliceTranspileReq {
                        registry: ctx.registry, transpiler: ctx.transpiler, tree,
                        lang: ctx.lang, full_src: ctx.src, slice, sym_hint, opts: ctx.opts,
                    })
                } else {
                    let mod_slice = AstSlice { start_line: slice.start_line, end_line: slice.end_line, content: s.to_string() };
                    transpile_slice_aice_detailed(&SliceTranspileReq {
                        registry: ctx.registry, transpiler: ctx.transpiler, tree: None,
                        lang: ctx.lang, full_src: s, slice: &mod_slice, sym_hint, opts: ctx.opts,
                    })
                };
                used_ir = ir;
                Some(txt)
            },
        );
        out.meta.emitted_ir |= used_ir;
        out.meta.record_fold(folded.legend_line, folded.folded_idioms);
        out.emitted.push_str(&folded.text);
        return used_ir;
    }
    if use_ir {
        let (txt, used_ir) = transpile_slice_aice_detailed(&SliceTranspileReq {
            registry: ctx.registry, transpiler: ctx.transpiler, tree,
            lang: ctx.lang, full_src: ctx.src, slice, sym_hint, opts: ctx.opts,
        });
        out.meta.emitted_ir |= used_ir;
        out.emitted.push_str(&txt);
        used_ir
    } else {
        out.emitted.push_str(&slice.content);
        false
    }
}

pub(crate) fn render_selector_part(
    sel: &TargetSelector,
    ctx: &SelectorCtx<'_>,
    emitted: &mut String,
    realistic_parts: &mut Vec<String>,
) -> Result<(), String> {
    let mut meta = ReadTargetMeta::default();
    let mut out = SelectorOut { emitted, realistic_parts, meta: &mut meta, idioms: None, session_seen: None };
    render_selector_part_enriched(sel, ctx, &mut out)
}

pub(crate) fn render_selector_part_enriched(
    sel: &TargetSelector,
    ctx: &SelectorCtx<'_>,
    out: &mut SelectorOut<'_>,
) -> Result<(), String> {
    let use_ir = ctx.op.ir && !ctx.op.raw;
    match sel {
        TargetSelector::Full => {
            if !ctx.op.raw && let Some(idioms) = out.idioms && idioms.enabled && !idioms.idioms.is_empty() {
                let mut used_ir = false;
                let folded = fold_code_with_idioms(
                    ctx.src, ctx.lang, 1, &[], idioms, out.session_seen.as_deref_mut(), use_ir,
                    |s| {
                        let (txt, ir) = if std::ptr::eq(s.as_ptr(), ctx.src.as_ptr()) && s.len() == ctx.src.len() {
                            transpile_full_aice_detailed(ctx.transpiler, ctx.tree, ctx.lang, ctx.src, ctx.opts)
                        } else {
                            let (_, t) = parse_for_read(ctx.registry, &ctx.target.canonical, s);
                            transpile_full_aice_detailed(ctx.transpiler, t.as_ref(), ctx.lang, s, ctx.opts)
                        };
                        used_ir = ir;
                        Some(txt)
                    },
                );
                out.meta.emitted_ir |= used_ir;
                out.meta.record_fold(folded.legend_line, folded.folded_idioms);
                out.emitted.push_str(&folded.text);
            } else if use_ir {
                let (txt, used_ir) = transpile_full_aice_detailed(ctx.transpiler, ctx.tree, ctx.lang, ctx.src, ctx.opts);
                out.meta.emitted_ir |= used_ir;
                out.emitted.push_str(&txt);
            } else {
                out.emitted.push_str(ctx.src);
            }
        }
        TargetSelector::Outline => {
            if let (Some(slicer), Some(t)) = (ctx.registry.slicer(ctx.lang), ctx.tree) {
                if let Some(imp) = format_import_summary_if_hidden(ctx.src, ctx.lang, None) { out.emitted.push_str(&imp); }
                let ov = slicer.outline(t, ctx.src, ctx.op.depth.unwrap_or(0), ctx.op.include_types);
                out.emitted.push_str(&render_outline_aice_with_src(&ov, ctx.lang, ctx.src, &ctx.target.rel_path, false));
            } else { out.emitted.push_str(ctx.src); }
        }
        TargetSelector::OutlineRange { start, end } => {
            let slice = slice_lines(ctx.src, *start, *end);
            out.meta.line_range = Some((slice.start_line, slice.end_line)); out.realistic_parts.push(slice.content);
            let ov = ctx.registry.slicer(ctx.lang).zip(ctx.tree).map(|(sl, t)| sl.outline(t, ctx.src, ctx.op.depth.unwrap_or(0), ctx.op.include_types));
            out.emitted.push_str(&crate::outline_range::render_outline_range(ov.as_ref(), ctx.lang, ctx.src, &ctx.target.rel_path, ctx.total_lines, *start, *end));
        }
        TargetSelector::Imports => {
            let (body, raw_imports, used_ir) = render_imports_aice_with_raw(ctx.transpiler, ctx.tree, ctx.lang, ctx.src, ctx.opts);
            out.meta.emitted_ir |= use_ir && used_ir;
            out.emitted.push_str(if use_ir { &body } else { raw_imports.as_deref().unwrap_or(&body) });
            if let Some(raw) = raw_imports { out.realistic_parts.push(raw); }
        }
        TargetSelector::InvertedLineRange { start, end } => return Err(format!("Invalid line range L{start}-L{end} for {}", ctx.target.rel_path)),
        TargetSelector::LineRange { start, end } => {
            let slice = slice_lines(ctx.src, *start, *end);
            out.meta.line_range = Some((slice.start_line, slice.end_line));
            out.realistic_parts.push(slice.content.clone());
            let start_off = out.emitted.len();
            let used_ir = emit_slice(ctx, &slice, ctx.tree, None, &[(slice.start_line, slice.end_line)], use_ir, out);
            let pfx = format_line_range_prefix(&ctx.target.rel_path, ctx.src, ctx.lang, &slice, &out.emitted[start_off..], used_ir, ctx.target.spec.selectors.len() == 1, ctx.op);
            if !pfx.is_empty() { out.emitted.insert_str(start_off, &pfx); }
            if !out.emitted.ends_with('\n') { out.emitted.push('\n'); }
        }
        TargetSelector::Regex(raw_rx) => {
            let pat = compile_slash_regex(raw_rx).map_err(|e| format!("Invalid regex {raw_rx}: {e}"))?;
            let pad = ctx.op.context_lines.unwrap_or(2);
            let matched_lines = pat.matching_lines(ctx.src);
            if matched_lines.is_empty() {
                out.emitted.push_str(&format!("// [no regex matches for {raw_rx} in {}]\n", ctx.target.rel_path));
            } else {
                let protected: Vec<(usize, usize)> = matched_lines.iter().map(|&l| (l, l)).collect();
                let windows = build_windows(&matched_lines, ctx.total_lines.max(1), pad);
                let multi = windows.len() > 1;
                for (s_line, e_line) in windows {
                    let slice = slice_lines(ctx.src, s_line, e_line);
                    out.realistic_parts.push(slice.content.clone());
                    if multi {
                        out.emitted.push_str(&format!("// slice: L{}-L{}\n", slice.start_line, slice.end_line));
                    }
                    emit_slice(ctx, &slice, ctx.tree, None, &protected, use_ir, out);
                    if !out.emitted.ends_with('\n') { out.emitted.push('\n'); }
                }
            }
        }
        TargetSelector::Symbol(sym_sel) => render_symbol_selector(sym_sel, ctx, use_ir, out)?,
        TargetSelector::IntraBlock(blk_sel) => {
            let Some((slicer, t)) = ctx.registry.slicer(ctx.lang).zip(ctx.tree) else {
                return Err(format!("Intra-block '{}' not supported in {}", blk_sel.symbol, ctx.target.rel_path));
            };
            match slicer.slice_intra_block(t, ctx.src, blk_sel) {
                Ok(slice) => {
                    out.meta.line_range = Some((slice.start_line, slice.end_line));
                    out.meta.focused_symbol = find_enclosing_symbol(ctx.syms, slice.start_line).cloned();
                    out.realistic_parts.push(slice.content.clone());
                    if use_ir {
                        let (txt, used_ir) = transpile_intra_block_aice_detailed(&SliceTranspileReq {
                            registry: ctx.registry, transpiler: ctx.transpiler, tree: Some(t),
                            lang: ctx.lang, full_src: ctx.src, slice: &slice,
                            sym_hint: Some(&blk_sel.symbol), opts: ctx.opts,
                        });
                        out.meta.emitted_ir |= used_ir;
                        out.emitted.push_str(&txt);
                    } else {
                        out.emitted.push_str(&format!("// [L{}-L{}]\n", slice.start_line, slice.end_line));
                        out.emitted.push_str(&slice.content);
                    }
                }
                Err(e) => return Err(format!("{} in {}", e.message, ctx.target.rel_path)),
            }
        }
    }
    Ok(())
}

fn render_symbol_selector(
    sym_sel: &SymbolSelector,
    ctx: &SelectorCtx<'_>,
    use_ir: bool,
    out: &mut SelectorOut<'_>,
) -> Result<(), String> {
    if let Some(msg) = aice_governance::detect_chained_selector_error(&ctx.target.rel_path, &sym_sel.name) {
        return Err(msg);
    }
    let Some((slicer, t)) = ctx.registry.slicer(ctx.lang).zip(ctx.tree) else {
        return Err(format!("Symbol '{}' not supported for PlainText file {}", sym_sel.name, ctx.target.rel_path));
    };
    match slicer.slice_symbol(t, ctx.src, sym_sel) {
        Ok(slice) => {
            let focused = find_symbol_for_slice(ctx.syms, &sym_sel.name, slice.start_line);
            emit_symbol_slice(ctx, t, &slice, &sym_sel.name, focused, None, use_ir, out);
            Ok(())
        }
        Err(_) => match resolve_symbol_fuzzy(ctx.registry, ctx.lang, ctx.src, &sym_sel.name) {
            SymbolResolution::Exact(matched) | SymbolResolution::AutoResolved { symbol: matched, .. } => {
                let resolved_sel = SymbolSelector { name: matched.qualified_name.clone(), ordinal: sym_sel.ordinal };
                match slicer.slice_symbol(t, ctx.src, &resolved_sel) {
                    Ok(slice) => {
                        let fuzzy_from = (matched.qualified_name != sym_sel.name).then_some(sym_sel.name.as_str());
                        let qname = matched.qualified_name.clone();
                        emit_symbol_slice(ctx, t, &slice, &qname, Some(matched), fuzzy_from, use_ir, out);
                        Ok(())
                    }
                    Err(e) => Err(format!("{} in {}", e.message, ctx.target.rel_path)),
                }
            }
            SymbolResolution::Ambiguous(matches) => {
                let sug = format_symbol_suggestions(&matches, false);
                Err(format!("Symbol '{}' not found in {} (ambiguous).{sug}", sym_sel.name, ctx.target.rel_path))
            }
            SymbolResolution::NotFound => Err(format_symbol_not_found(&sym_sel.name, &ctx.target.rel_path)),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_symbol_slice(
    ctx: &SelectorCtx<'_>, t: &ParsedTree, slice: &AstSlice, sym_name: &str,
    focused: Option<SymbolNode>, fuzzy_from: Option<&str>, use_ir: bool, out: &mut SelectorOut<'_>,
) {
    out.meta.line_range = Some((slice.start_line, slice.end_line));
    out.meta.focused_symbol = focused;
    out.realistic_parts.push(slice.content.clone());
    if let Some(raw_name) = fuzzy_from {
        out.emitted.push_str(&format!("// [fuzzy-symbol '{raw_name}' -> '{sym_name}']\n"));
    }
    if !use_ir { out.emitted.push_str(&format!("// [L{}-L{}]\n", slice.start_line, slice.end_line)); }
    if let Some(imp) = format_import_summary_if_hidden(ctx.src, ctx.lang, Some(slice.start_line)) { out.emitted.push_str(&imp); }
    let protected = [(slice.start_line, slice.end_line)];
    emit_slice(ctx, slice, Some(t), Some(sym_name), &protected, use_ir, out);
    if !out.emitted.ends_with('\n') { out.emitted.push('\n'); }
    if let Some(hint) = sibling_hints(ctx.syms, sym_name) { out.emitted.push_str(&hint); }
}

fn format_symbol_not_found(name: &str, rel_path: &str) -> String {
    match name {
        "raw" | "--raw" => format!("Symbol '{name}' not found in {rel_path} (hint: ':raw' is not a selector — use CLI '--raw' or explicit 'file:L1-LN' / 'file:Symbol')"),
        "full" | "--full" => format!("Symbol '{name}' not found in {rel_path} (hint: ':full' is not a selector — use CLI '--full' or explicit 'file:L1-LN')"),
        _ => format!("Symbol '{name}' not found in {rel_path}"),
    }
}
fn find_symbol_for_slice(syms: &[SymbolNode], name: &str, start_line: usize) -> Option<SymbolNode> {
    syms.iter().find(|s| (s.qualified_name == name || s.name == name) && s.start_line == start_line)
        .or_else(|| syms.iter().find(|s| s.qualified_name == name || s.name == name))
        .or_else(|| find_enclosing_symbol(syms, start_line)).cloned()
}
pub(crate) fn slice_lines(src: &str, start: usize, end: usize) -> AstSlice {
    let lines: Vec<&str> = src.lines().collect();
    if lines.is_empty() { return AstSlice { start_line: 1, end_line: 1, content: String::new() }; }
    let s = start.clamp(1, lines.len());
    let e = end.clamp(s, lines.len());
    AstSlice { start_line: s, end_line: e, content: format!("{}\n", lines[(s - 1)..e].join("\n")) }
}
