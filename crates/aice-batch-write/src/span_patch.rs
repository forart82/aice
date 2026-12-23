use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_governance::OutputSurface;
use aice_idioms::IdiomSet;
use aice_lang_registry::{LanguageId, detect_language};

use crate::aice_lower::{
    expand_project_idioms, lower_for_splice_with_idioms, lower_snippet_with_idioms,
    prepare_hunk_blocks_native, reject_aice_ir_if_detected,
};
use crate::ast_splice::{apply_ast_splice_with_ctx, apply_insert_relative_with_ctx};
use crate::diagnostics::{format_empty_wipe_rejected, format_existing_overwrite_rejected};
use crate::hunk::{
    extract_empty_search_hunk_create, extract_hunk_blocks_with_append_for_file,
    extract_new_file_hunk_create_body, has_hunk_markers, is_only_hunk_fences_or_blank,
    strip_leading_empty_hunk_fence, strip_stray_overwrite_hunk_fences,
    strip_trailing_stray_hunk_fence,
};
use crate::hunk_match::{EnclosingContext, apply_hunk_blocks};
use crate::imports_splice::apply_imports_splice;
use crate::line_splice::{apply_line_range_with_idioms, parse_line_range_selector};
use crate::span_ops::{apply_clone, apply_delete_item, file_defines_symbol, mk_summary};
use crate::types::{BatchSpliceItem, EditSummary, VirtualFile};

fn is_eof_sel(s: &str) -> bool {
    matches!(
        s.trim().trim_start_matches(':').to_ascii_lowercase().as_str(),
        "eof" | "end" | "append"
    )
}
fn is_imports_sel(s: &str) -> bool {
    s.trim().trim_start_matches(':').eq_ignore_ascii_case("imports")
}
fn is_create_sel(s: &str) -> bool {
    s.trim().trim_start_matches(':').eq_ignore_ascii_case("create")
}
fn is_overwrite_sel(s: &str) -> bool {
    matches!(
        s.trim().trim_start_matches(':').to_ascii_lowercase().as_str(),
        "overwrite" | "*"
    )
}
fn is_hunk_sel(s: &str) -> bool {
    s.trim().trim_start_matches(':').eq_ignore_ascii_case("hunk")
}

pub(crate) fn apply_item_to_vfs_with_idioms(
    vf: &mut VirtualFile,
    item: &BatchSpliceItem,
    idioms: Option<&IdiomSet>,
    surface: OutputSurface,
) -> Result<EditSummary, String> {
    let lang = detect_language(&vf.canonical, if vf.current.is_empty() { &item.payload } else { &vf.current });
    let fw = DefaultSyntaxFirewall;
    let eol = vf.eol;
    let disp = Path::new(&item.requested_display);

    if let Some(ref clone_sym) = item.clone_from {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let (next, sl, el, snippet) = apply_clone(
            vf, disp, lang, clone_sym, item.symbol.as_deref(), &item.payload,
            item.insert_after.as_deref(), item.insert_before.as_deref(), item.force_aice_ir, idioms,
        )?;
        vf.current = next;
        let lbl = item.symbol.clone().unwrap_or_else(|| clone_sym.clone());
        return Ok(mk_summary(vf, lbl, "Spliced", sl, el, String::new(), snippet));
    }

    if item.insert_after.is_some() && item.insert_before.is_some() {
        return Err(format!("Cannot combine --insert-after and --insert-before on {}", item.requested_display));
    }
    if let Some(ref anchor) = item.insert_after {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let out = apply_insert_relative_with_ctx(
            &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, eol, anchor, true,
            &item.payload, item.force_aice_ir, idioms,
        )?;
        vf.current = out.new_src;
        return Ok(mk_summary(vf, anchor.clone(), "Inserted after", out.start_line, out.end_line, String::new(), out.new_snippet));
    }
    if let Some(ref anchor) = item.insert_before {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let out = apply_insert_relative_with_ctx(
            &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, eol, anchor, false,
            &item.payload, item.force_aice_ir, idioms,
        )?;
        vf.current = out.new_src;
        return Ok(mk_summary(vf, anchor.clone(), "Inserted before", out.start_line, out.end_line, String::new(), out.new_snippet));
    }

    // Step 22_04: `file.py:delete` + body (or bare `--symbol eof` + body) names a real AST symbol.
    if let Some(kw) = item.kw_symbol.as_deref()
        && vf.existed_on_disk
        && file_defines_symbol(&vf.current, lang, kw)
    {
        return ast_symbol_splice(vf, item, disp, lang, kw, idioms);
    }
    if item.delete {
        let eof = item.symbol.as_deref().is_some_and(is_eof_sel);
        return apply_delete_item(vf, item, lang, eof, surface);
    }

    let sym_str = item.symbol.as_deref().unwrap_or("");
    let eof_empty_body = is_eof_sel(sym_str).then(|| extract_empty_search_hunk_create(&item.payload)).flatten();
    let eof_fences_only = is_eof_sel(sym_str) && is_only_hunk_fences_or_blank(&item.payload);
    let eof_stray_fence_body = if is_eof_sel(sym_str) && eof_empty_body.is_none() && !eof_fences_only {
        strip_leading_empty_hunk_fence(&item.payload, lang)
            .filter(|s| !has_hunk_markers(s) && extract_hunk_blocks_with_append_for_file(&item.payload, Some(disp)).is_err())
    } else {
        None
    };
    let is_hunk = eof_empty_body.is_none()
        && eof_stray_fence_body.is_none()
        && !eof_fences_only
        && (is_hunk_sel(sym_str) || ((sym_str.is_empty() || is_eof_sel(sym_str)) && has_hunk_markers(&item.payload)));
    if is_hunk {
        if !vf.existed_on_disk {
            let create_body = extract_empty_search_hunk_create(&item.payload).or_else(|| {
                item.create
                    .then(|| extract_new_file_hunk_create_body(&item.payload, lang))
                    .flatten()
            });
            if let Some(body) = create_body {
                let mut lowered = lower_snippet_with_idioms(&body, lang, item.force_aice_ir, &fw, disp, &vf.canonical, idioms)?;
                if !lowered.is_empty() && !lowered.ends_with('\n') {
                    lowered.push('\n');
                }
                vf.current = lowered.clone();
                vf.eol = crate::types::detect_eol(&vf.current);
                vf.existed_on_disk = true;
                return Ok(mk_summary(vf, ":create".into(), "Spliced", 1, vf.current.lines().count().max(1), String::new(), lowered));
            }
            return Err(format!("Source file not found: {} (cannot apply <<< === >>> hunk to a non-existent file)", item.requested_display));
        }
        let parsed = extract_hunk_blocks_with_append_for_file(&item.payload, Some(disp))?;
        let blocks = prepare_hunk_blocks_native(parsed.blocks, lang, item.force_aice_ir, disp, idioms)?;
        let orig = vf.current.clone();
        let ctx = EnclosingContext::full_file(vf.original_disk.as_deref());
        let mut next = apply_hunk_blocks(&vf.current, &blocks, disp, lang, eol, 1, &ctx)?;
        if let Some(extra) = parsed.trailing_append {
            let extra_exp = expand_project_idioms(&extra, lang, idioms);
            reject_aice_ir_if_detected(&extra_exp, lang, item.force_aice_ir, false, disp)?;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push_str(eol);
            }
            next.push_str(&normalize_eol(&extra_exp, eol));
            next.push_str(eol);
        }
        vf.current = next;
        let lc = orig.lines().count().max(1);
        return Ok(mk_summary(vf, ":hunk".into(), "Spliced", 1, lc, String::new(), item.payload.clone()));
    }

    if is_eof_sel(sym_str) {
        if !vf.existed_on_disk && !item.create { return Err(format!("Source file not found: {}", item.requested_display)); }
        let raw_eof = eof_empty_body.as_deref().or(eof_stray_fence_body.as_deref()).unwrap_or(&item.payload);
        let cleaned_eof = strip_trailing_stray_hunk_fence(raw_eof, lang);
        if cleaned_eof.trim().is_empty() || is_only_hunk_fences_or_blank(raw_eof) {
            return Err(format!("Cannot append empty payload to {}:eof (provide non-empty lines directly after '=== <file>:eof ===' without empty <<< / === / >>> fences)", item.requested_display));
        }
        let (next_src, body) = lower_for_splice_with_idioms(
            &cleaned_eof, lang, item.force_aice_ir, vf.original_disk.as_deref(), &fw, disp, &vf.canonical, idioms,
            |txt| {
                let body = normalize_eol(txt.trim_end_matches(['\r', '\n']), eol);
                let mut cand = vf.current.clone();
                if !cand.is_empty() && !cand.ends_with('\n') {
                    while cand.ends_with('\r') { cand.pop(); }
                    cand.push_str(eol);
                }
                cand.push_str(&body);
                cand.push_str(eol);
                (cand, body)
            },
        )?;
        vf.current = next_src;
        vf.existed_on_disk = true;
        let lc = vf.current.lines().count().max(1);
        return Ok(mk_summary(vf, "eof".into(), "Spliced", lc, lc, String::new(), body));
    }

    if is_imports_sel(sym_str) {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let expanded = expand_project_idioms(&item.payload, lang, idioms);
        reject_aice_ir_if_detected(&expanded, lang, item.force_aice_ir, false, disp)?;
        let (next, orig, sl, el) = apply_imports_splice(&vf.current, lang, eol, &expanded);
        vf.current = next;
        vf.replaced_baselines.push(orig.clone());
        return Ok(mk_summary(vf, "imports".into(), "Spliced", sl, el, orig, expanded));
    }

    if let Some(lr) = parse_line_range_selector(sym_str) {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let (s, e) = lr.map_err(|msg| format!("{msg} in {}", item.requested_display))?;
        let out = apply_line_range_with_idioms(
            &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, eol, s, e,
            &item.payload, false, item.force_aice_ir, idioms,
        )?;
        vf.current = out.new_src;
        if !has_hunk_markers(&item.payload) {
            vf.replaced_baselines.push(out.original_snippet.clone());
        }
        return Ok(mk_summary(vf, sym_str.to_string(), "Spliced", out.start_line, out.end_line, out.original_snippet, out.new_snippet));
    }

    if sym_str.is_empty() || is_create_sel(sym_str) || is_overwrite_sel(sym_str) {
        if !vf.existed_on_disk && !item.create && !is_create_sel(sym_str) {
            return Err(format!("Source file not found: {} (pass --create to create a new file)", item.requested_display));
        }
        if vf.existed_on_disk && (item.explicit_create_flag || is_create_sel(sym_str)) && !item.overwrite && !item.force {
            return Err(format!("Target file '{}' already exists (pass --overwrite to replace)", item.requested_display));
        }
        let orig_ref = vf.original_disk.as_deref().unwrap_or(&vf.current);
        let exp_ow = is_overwrite_sel(sym_str) || item.overwrite;
        if vf.existed_on_disk && !orig_ref.is_empty() && item.payload.trim().is_empty() && !item.force {
            return Err(format_empty_wipe_rejected(disp));
        }
        if vf.existed_on_disk && is_only_hunk_fences_or_blank(&item.payload) && !matches!(lang, LanguageId::Markdown | LanguageId::PlainText) && !item.force {
            return Err(format_empty_wipe_rejected(disp));
        }
        if vf.existed_on_disk && orig_ref.lines().count() > 25 && !item.force && !is_overwrite_sel(sym_str) {
            return Err(format_existing_overwrite_rejected(disp, orig_ref.lines().count()));
        }
        if vf.existed_on_disk && !exp_ow && !item.force {
            return Err(format_existing_overwrite_rejected(disp, orig_ref.lines().count()));
        }
        let cleaned_payload = strip_stray_overwrite_hunk_fences(&item.payload, lang);
        let lowered = lower_snippet_with_idioms(&cleaned_payload, lang, item.force_aice_ir, &fw, disp, &vf.canonical, idioms)?;
        let orig = vf.original_disk.clone().unwrap_or_default();
        let was_new = !vf.existed_on_disk;
        vf.current = lowered.clone();
        vf.eol = crate::types::detect_eol(&vf.current);
        vf.existed_on_disk = true;
        let sym_lbl = if is_create_sel(sym_str) || was_new { ":create" } else { "*" };
        let lc = vf.current.lines().count().max(1);
        return Ok(mk_summary(vf, sym_lbl.into(), "Spliced", 1, lc, orig, lowered));
    }

    if !vf.existed_on_disk {
        return Err(format!("Source file not found: {}", item.requested_display));
    }
    ast_symbol_splice(vf, item, disp, lang, sym_str, idioms)
}

fn ast_symbol_splice(
    vf: &mut VirtualFile,
    item: &BatchSpliceItem,
    disp: &Path,
    lang: LanguageId,
    sym_str: &str,
    idioms: Option<&IdiomSet>,
) -> Result<EditSummary, String> {
    let out = apply_ast_splice_with_ctx(
        &vf.current, vf.original_disk.as_deref(), disp, &vf.canonical, lang, vf.eol, sym_str,
        &item.payload, false, item.preserve_docs, item.force_aice_ir, idioms,
    )?;
    vf.current = out.new_src;
    if !has_hunk_markers(&item.payload) {
        vf.replaced_baselines.push(out.original_snippet.clone());
    }
    if !out.preserved_trivia.is_empty() { vf.preserved_trivia.push(out.preserved_trivia); }
    Ok(mk_summary(vf, sym_str.to_string(), "Spliced", out.start_line, out.end_line, out.original_snippet, out.new_snippet))
}

fn normalize_eol(txt: &str, eol: &str) -> String {
    let lf = txt.replace("\r\n", "\n");
    if eol == "\r\n" { lf.replace('\n', "\r\n") } else { lf }
}
