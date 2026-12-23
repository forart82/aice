use std::path::Path;

use aice_ast_engine::{DefaultSyntaxFirewall, EngineRegistry};
use aice_governance::OutputSurface;
use aice_idioms::IdiomSet;
use aice_lang_registry::{AdapterLookup, FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_lower::prepare_hunk_blocks_native;
use crate::ast_splice::{
    apply_ast_splice_with_ctx, apply_insert_relative_with_ctx, resolve_symbol_node_in_file,
};
use crate::diagnostics::{format_delete_target_required_for_surface, format_firewall_diagnostics};
use crate::hunk::{extract_hunk_blocks_for_file, has_hunk_markers};
use crate::hunk_match::{EnclosingContext, apply_hunk_blocks};
use crate::line_splice::{apply_line_range_with_idioms, parse_line_range_selector};
use crate::types::{BatchSpliceItem, EditSummary, VirtualFile};

#[allow(clippy::too_many_arguments)]
pub(crate) fn mk_summary(
    vf: &VirtualFile,
    symbol_label: String,
    verb: &'static str,
    start_line: usize,
    end_line: usize,
    original_snippet: String,
    new_snippet: String,
) -> EditSummary {
    EditSummary {
        file_canonical: vf.canonical.clone(),
        file_rel: vf.rel_label.clone(),
        file_abs: vf.display.clone(),
        symbol_label,
        verb,
        start_line,
        end_line,
        original_snippet,
        new_snippet,
    }
}

/// Step 22_04: does the parsed file define a symbol literally named `name` (e.g. `def delete`)?
pub(crate) fn file_defines_symbol(src: &str, lang: LanguageId, name: &str) -> bool {
    let reg = EngineRegistry::new();
    let Some(adapter) = reg.adapter(lang) else { return false };
    let Ok(tree) = adapter.parse_cst(src) else { return false };
    adapter.extract_symbols(&tree, src).iter().any(|s| s.name == name || s.qualified_name == name)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_clone(
    vf: &VirtualFile,
    display_path: &Path,
    lang: LanguageId,
    clone_sym: &str,
    target_sym: Option<&str>,
    payload: &str,
    insert_after: Option<&str>,
    insert_before: Option<&str>,
    force_aice_ir: bool,
    idioms: Option<&IdiomSet>,
) -> Result<(String, usize, usize, String), String> {
    if insert_after.is_some() && insert_before.is_some() {
        return Err(format!("Cannot combine --insert-after and --insert-before with @clone in {}", display_path.display()));
    }
    let reg = EngineRegistry::new();
    let adapter = reg
        .adapter(lang)
        .ok_or_else(|| format!("@clone unsupported for {} in {}:L1", lang.canonical_name(), display_path.display()))?;
    let tree = adapter
        .parse_cst(&vf.current)
        .map_err(|e| format!("Parse error in {}:L1: {e}", display_path.display()))?;
    let syms = adapter.extract_symbols(&tree, &vf.current);
    let src_sym = resolve_symbol_node_in_file(&syms, clone_sym, None, Some(display_path), Some(&vf.current))?;
    let mut cloned = vf
        .current
        .get(src_sym.start_byte..src_sym.end_byte)
        .unwrap_or("")
        .to_string();
    if let Some(t) = target_sym {
        let old_short = clone_sym.rsplit(['.', ':']).next().unwrap_or(clone_sym);
        let new_short = t.rsplit(['.', ':']).next().unwrap_or(t);
        cloned = cloned.replace(old_short, new_short);
    }
    if has_hunk_markers(payload) {
        let hunks = extract_hunk_blocks_for_file(payload, Some(display_path))?;
        let hunks = prepare_hunk_blocks_native(hunks, lang, force_aice_ir, display_path, idioms)?;
        let fb = format!("{}{}", &vf.current[..src_sym.end_byte], vf.eol.repeat(2));
        let ctx = EnclosingContext {
            full_before: &fb,
            full_after: &vf.current[src_sym.end_byte..],
            orig_disk: vf.original_disk.as_deref(),
        };
        cloned = apply_hunk_blocks(
            &cloned, &hunks, display_path, lang, vf.eol, src_sym.start_line, &ctx,
        )?;
    }
    if let Some(anchor) = insert_after.or(insert_before) {
        let out = apply_insert_relative_with_ctx(
            &vf.current, vf.original_disk.as_deref(), display_path, &vf.canonical, lang, vf.eol,
            anchor, insert_after.is_some(), &cloned, false, idioms,
        )?;
        return Ok((out.new_src, out.start_line, out.end_line, out.new_snippet));
    }
    let next = format!(
        "{}{}{}{}",
        &vf.current[..src_sym.end_byte],
        vf.eol.repeat(2),
        cloned,
        &vf.current[src_sym.end_byte..]
    );
    Ok((next, src_sym.start_line, src_sym.end_line, cloned))
}

fn check_delete_payload_firewall(
    item: &BatchSpliceItem,
    vf: &VirtualFile,
    lang: LanguageId,
) -> Result<(), String> {
    if !item.payload.trim().is_empty() {
        let fw = DefaultSyntaxFirewall;
        if let FirewallVerdict::Invalid { diagnostics } =
            fw.verify(&item.payload, &vf.canonical, lang)
        {
            return Err(format_firewall_diagnostics(
                Path::new(&item.requested_display),
                lang,
                &item.payload,
                &diagnostics,
            ));
        }
    }
    Ok(())
}

pub(crate) fn apply_delete_item(
    vf: &mut VirtualFile,
    item: &BatchSpliceItem,
    lang: LanguageId,
    is_eof: bool,
    surface: OutputSurface,
) -> Result<EditSummary, String> {
    let eol = vf.eol;
    let disp = Path::new(&item.requested_display);
    check_delete_payload_firewall(item, vf, lang)?;
    if !vf.existed_on_disk {
        return Err(format!("Source file not found: {}", item.requested_display));
    }
    let Some(ref sym_raw) = item.symbol else {
        if item.force && item.payload.trim().is_empty() {
            let orig = std::mem::take(&mut vf.current);
            let el = orig.lines().count().max(1);
            vf.replaced_baselines.push(orig.clone());
            return Ok(mk_summary(vf, ":delete".into(), "Deleted", 1, el, orig, String::new()));
        }
        return Err(format_delete_target_required_for_surface(disp, surface));
    };
    if is_eof {
        return Err(format!("Cannot delete 'eof' in {}", item.requested_display));
    }
    let parts: Vec<&str> = sym_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let (mut line_ranges, mut ast_parts) = (Vec::new(), Vec::new());
    for (idx, part) in parts.into_iter().enumerate() {
        if let Some(lr) = parse_line_range_selector(part) {
            let (s, e) = lr.map_err(|msg| format!("{msg} in {}", item.requested_display))?;
            line_ranges.push((idx, s, e));
        } else {
            ast_parts.push((idx, part));
        }
    }
    line_ranges.sort_by_key(|&(_, s, e)| (s, e));
    for w in line_ranges.windows(2) {
        if w[0].2 >= w[1].1 {
            return Err(format!(
                "Overlapping line ranges L{}-L{} and L{}-L{} in --delete for {}",
                w[0].1, w[0].2, w[1].1, w[1].2, item.requested_display
            ));
        }
    }
    line_ranges.sort_by_key(|b| std::cmp::Reverse(b.1));
    let mut collected = Vec::new();
    for (idx, s, e) in line_ranges {
        let o = apply_line_range_with_idioms(
            &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, eol, s, e, "",
            true, false, None,
        )?;
        vf.current = o.new_src;
        collected.push((idx, o.original_snippet, o.start_line, o.end_line));
    }
    for (idx, part) in ast_parts {
        let o = apply_ast_splice_with_ctx(
            &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, eol, part, "",
            true, item.preserve_docs, false, None,
        )?;
        vf.current = o.new_src;
        collected.push((idx, o.original_snippet, o.start_line, o.end_line));
    }
    collected.sort_by_key(|c| c.0);
    let sl = collected.iter().map(|c| c.2).min().unwrap_or(1);
    let el = collected.iter().map(|c| c.3).max().unwrap_or(1);
    let joined_orig = collected
        .into_iter()
        .map(|c| c.1)
        .collect::<Vec<_>>()
        .join(eol);
    vf.replaced_baselines.push(joined_orig.clone());
    Ok(mk_summary(vf, sym_raw.clone(), "Deleted", sl, el, joined_orig, String::new()))
}
