use std::path::Path;

use aice_aice_ir::ir::{AiceItem, AiceModule, TranspileOpts};
use aice_aice_ir::printer::{print_aice_guarded_detailed, print_aice_with_opts};
use aice_aice_ir::{
    AiceTranspiler, DefaultAiceTranspiler, TranspileOutcome, ir_emit_gate_assembled_with,
    ir_emit_gate_with,
};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{
    AdapterLookup, AstSlice, LanguageId, OutlineView, ParsedTree, SymbolNode, detect_language,
};

use crate::aice_project::{ProjectWindowArgs, project_module_window};
use crate::aice_project_mid::{ends_with_unfilled_call, preserves_call_args_text};
use crate::aice_project_util::{
    balance_closers_for_lang, compute_line_starts, wrap_method_for_lang,
};
use crate::budget::count_cl100k_exact;
pub(crate) use crate::intra_transpile::transpile_intra_block_aice_detailed;
use crate::outline_fmt::format_outline_entries;
use crate::transpile_guard::{guard_projected_slice, strip_opt_module_hdr};
use crate::transpile_helpers::{
    dedent_block, extract_raw_imports_for_rn, extract_ts_reexport_outline, module_is_empty_stub,
    normalize_fragment_comments, parse_clean_module, tree_has_parse_error,
};

pub(crate) fn parse_for_read(
    registry: &EngineRegistry,
    path: &Path,
    src: &str,
) -> (LanguageId, Option<ParsedTree>) {
    let lang = detect_language(path, src);
    if lang == LanguageId::PlainText {
        return (lang, None);
    }
    let tree = registry.adapter(lang).and_then(|a| a.parse_cst(src).ok());
    (lang, tree)
}

pub(crate) fn transpile_full_aice(
    transpiler: &DefaultAiceTranspiler,
    tree: Option<&ParsedTree>,
    lang: LanguageId,
    src: &str,
    opts: &TranspileOpts,
) -> String {
    transpile_full_aice_detailed(transpiler, tree, lang, src, opts).0
}

pub(crate) fn transpile_full_aice_detailed(
    transpiler: &DefaultAiceTranspiler,
    tree: Option<&ParsedTree>,
    lang: LanguageId,
    src: &str,
    opts: &TranspileOpts,
) -> (String, bool) {
    if lang == LanguageId::PlainText || src.is_empty() {
        return (src.to_string(), false);
    }
    if let Some(t) = tree
        && !tree_has_parse_error(t)
        && let Ok(outcome) = transpiler.to_aice(t, src, opts)
    {
        match outcome {
            TranspileOutcome::Transpiled(module) => {
                if !src.trim().is_empty() && module_is_empty_stub(&module) {
                    return (src.to_string(), false);
                }
                let res = print_aice_guarded_detailed(&module, src, opts, count_cl100k_exact);
                if !res.text.trim().is_empty() {
                    return (res.text, res.ir_blocks > 0);
                }
            }
            TranspileOutcome::UnsupportedPassthrough { raw_text, .. } => return (raw_text, false),
        }
    }
    if tree.is_some_and(tree_has_parse_error) || lang == LanguageId::Markdown {
        return (src.to_string(), false);
    }
    (normalize_fragment_comments(src), false)
}

pub(crate) struct SliceTranspileReq<'a> {
    pub registry: &'a EngineRegistry,
    pub transpiler: &'a DefaultAiceTranspiler,
    pub tree: Option<&'a ParsedTree>,
    pub lang: LanguageId,
    pub full_src: &'a str,
    pub slice: &'a AstSlice,
    pub sym_hint: Option<&'a str>,
    pub opts: &'a TranspileOpts,
}

pub(crate) fn transpile_slice_aice_detailed(req: &SliceTranspileReq<'_>) -> (String, bool) {
    if req.lang == LanguageId::PlainText {
        return (req.slice.content.clone(), false);
    }
    if req.sym_hint.is_none()
        && matches!(req.lang, LanguageId::Html | LanguageId::Xml | LanguageId::Twig)
    {
        return (req.slice.content.clone(), false);
    }
    if req.lang == LanguageId::Markdown {
        if let Some(adapter) = req.registry.adapter(LanguageId::Markdown)
            && let Ok(slice_tree) = adapter.parse_cst(&req.slice.content)
            && let Ok(TranspileOutcome::Transpiled(sub)) =
                req.transpiler.to_aice(&slice_tree, &req.slice.content, req.opts)
        {
            let res = print_aice_guarded_detailed(&sub, &req.slice.content, req.opts, count_cl100k_exact);
            let body = res.text.strip_prefix("module markdown").unwrap_or(&res.text);
            if res.ir_blocks > 0 && !body.trim().is_empty() {
                return (res.text, true);
            }
        }
        return (req.slice.content.clone(), false);
    }
    if let Some(t) = req.tree
        && let Ok(TranspileOutcome::Transpiled(module)) = req.transpiler.to_aice(t, req.full_src, req.opts)
    {
        let starts = compute_line_starts(req.full_src);
        let syms: Vec<SymbolNode> = req.registry.adapter(req.lang).map(|a| a.extract_symbols(t, req.full_src)).unwrap_or_default();
        if let Some(sub) = project_module_window(&ProjectWindowArgs {
            module: &module, full_src: req.full_src, starts: &starts, syms: &syms,
            registry: req.registry, transpiler: req.transpiler, opts: req.opts,
            start_line: req.slice.start_line, end_line: req.slice.end_line, sym_hint: req.sym_hint,
        })
            && let Some(out) = guard_projected_slice(&sub, req.full_src, req.slice, &starts, &syms, req.opts)
        {
            return out;
        }
    }
    let dedented = dedent_block(&req.slice.content);
    let is_markup = matches!(
        req.lang,
        LanguageId::Html | LanguageId::Xml | LanguageId::Twig | LanguageId::Markdown
    );
    let can_balance = req.sym_hint.is_none() && !is_markup && !ends_with_unfilled_call(&dedented);
    let slice_src = if can_balance { balance_closers_for_lang(req.lang, &dedented) } else { dedented.clone() };
    let candidates = if req.sym_hint.is_some() { vec![slice_src, wrap_method_for_lang(req.lang, &dedented)] } else { vec![slice_src] };
    for cand in candidates {
        if let Some(m) = parse_clean_module(req.lang, &cand, req.registry, req.transpiler, req.opts) {
            let res = print_aice_guarded_detailed(&m, &cand, req.opts, count_cl100k_exact);
            let body = strip_opt_module_hdr(&res.text, req.opts);
            if res.ir_blocks > 0
                && !res.text.trim().is_empty()
                && preserves_call_args_text(&req.slice.content, &res.text)
                && ir_emit_gate_assembled_with(&req.slice.content, body, count_cl100k_exact)
            {
                return (res.text, true);
            }
        }
    }
    (req.slice.content.clone(), false)
}

pub(crate) fn render_outline_aice_with_src(
    outline: &OutlineView,
    lang: LanguageId,
    src: &str,
    rel_path: &str,
    is_auto: bool,
) -> String {
    render_outline_aice_for_surface(outline, lang, src, rel_path, is_auto, false)
}

pub(crate) fn render_outline_aice_for_surface(
    outline: &OutlineView,
    lang: LanguageId,
    src: &str,
    rel_path: &str,
    is_auto: bool,
    is_mcp: bool,
) -> String {
    let mut out = String::new();
    if is_auto {
        if is_mcp {
            out.push_str(&format!(
                "// Auto-outlined {rel_path} ({}L) — batch symbols: aice_read({{paths:[\"{rel_path}:<Sym1>,<Sym2>\"]}}) or lines/search\n",
                outline.total_lines
            ));
        } else {
            out.push_str(&format!(
                "// Auto-outlined {rel_path} ({}L) — batch symbols: aice read {rel_path}:<Sym1>,<Sym2> or :L1-L150 / aice search <pat> {rel_path}\n",
                outline.total_lines
            ));
        }
    }
    if outline.entries.is_empty() {
        let reexports = extract_ts_reexport_outline(lang, src);
        if !reexports.is_empty() {
            for line in reexports {
                out.push_str(&line);
                out.push('\n');
            }
            return out;
        }
        out.push_str(&format!("// (no AST symbols in {rel_path})\n"));
        return out;
    }
    format_outline_entries(&outline.entries, lang, src, is_auto, &mut out);
    out
}

const MAX_SIBLING_HINTS: usize = 8;

pub(crate) fn render_imports_aice_with_raw(
    transpiler: &DefaultAiceTranspiler,
    tree: Option<&ParsedTree>,
    lang: LanguageId,
    src: &str,
    opts: &TranspileOpts,
) -> (String, Option<String>, bool) {
    if let Some(t) = tree
        && let Ok(TranspileOutcome::Transpiled(module)) = transpiler.to_aice(t, src, opts)
    {
        let imports: Vec<AiceItem> = module
            .items
            .into_iter()
            .filter(|it| matches!(it, AiceItem::Import(_)))
            .collect();
        if !imports.is_empty() {
            let raw = extract_raw_imports_for_rn(src, &imports);
            let mut sub = AiceModule::new(lang, lang.canonical_name());
            sub.items = imports;
            let printed = print_aice_with_opts(&sub, opts);
            if let Some(ref raw_str) = raw {
                let body = strip_opt_module_hdr(&printed, opts).trim_end();
                if !body.is_empty()
                    && ir_emit_gate_with(raw_str.trim_end(), body, count_cl100k_exact)
                    && ir_emit_gate_assembled_with(raw_str.trim_end(), body, count_cl100k_exact)
                {
                    return (printed, raw, true);
                }
                return (raw_str.clone(), raw, false);
            }
            return ("// (no imports)\n".to_string(), None, false);
        }
    }
    ("// (no imports)\n".to_string(), None, false)
}

pub(crate) fn sibling_hints(syms: &[SymbolNode], matched_name: &str) -> Option<String> {
    let norm = matched_name.replace('.', "::");
    let container = norm.rsplit_once("::").map(|(c, _)| c)?;
    let short = norm.rsplit("::").next().unwrap_or(&norm);
    let prefix = format!("{container}::");
    let mut siblings: Vec<&str> = Vec::new();
    let mut match_pos: Option<usize> = None;
    for s in syms {
        let sq = s.qualified_name.replace('.', "::");
        if !sq.starts_with(&prefix) {
            continue;
        }
        if s.name == short {
            if match_pos.is_none() {
                match_pos = Some(siblings.len());
            }
            continue;
        }
        let name = s.name.as_str();
        if !siblings.contains(&name) {
            siblings.push(name);
        }
    }
    if siblings.is_empty() {
        return None;
    }
    if siblings.len() <= MAX_SIBLING_HINTS {
        return Some(format!("// siblings in {container}: {}\n", siblings.join(", ")));
    }
    let anchor = match_pos.unwrap_or(0);
    let start = anchor
        .saturating_sub(MAX_SIBLING_HINTS / 2)
        .min(siblings.len() - MAX_SIBLING_HINTS);
    let shown = &siblings[start..start + MAX_SIBLING_HINTS];
    let rem = siblings.len() - MAX_SIBLING_HINTS;
    Some(format!("// siblings in {container}: {} (+{rem} more)\n", shown.join(", ")))
}
