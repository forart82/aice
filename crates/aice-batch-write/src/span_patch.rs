use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{LanguageId, detect_language};

use crate::aice_lower::{lower_for_splice, lower_snippet};
use crate::ast_splice::{apply_ast_splice, apply_insert_relative};
use crate::diagnostics::{format_empty_wipe_rejected, format_existing_overwrite_rejected};
use crate::hunk::{
    extract_empty_search_hunk_create, extract_hunk_blocks_with_append,
    extract_new_file_hunk_create_body, has_hunk_markers, is_only_hunk_fences_or_blank,
    strip_leading_empty_hunk_fence, strip_stray_overwrite_hunk_fences,
    strip_trailing_stray_hunk_fence,
};
use crate::hunk_match::{EnclosingContext, apply_hunk_blocks};
use crate::imports_splice::apply_imports_splice;
use crate::line_splice::{apply_line_range, parse_line_range_selector};
use crate::span_ops::{apply_clone, apply_delete_item, mk_summary};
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

pub fn apply_item_to_vfs(vf: &mut VirtualFile, item: &BatchSpliceItem) -> Result<EditSummary, String> {
    let lang = detect_language(&vf.canonical, if vf.current.is_empty() { &item.payload } else { &vf.current });
    let fw = DefaultSyntaxFirewall;
    let eol = vf.eol;

    if let Some(ref clone_sym) = item.clone_from {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let (next, sl, el, snippet) = apply_clone(vf, lang, clone_sym, item.symbol.as_deref(), &item.payload, item.insert_after.as_deref(), item.insert_before.as_deref())?;
        vf.current = next;
        let lbl = item.symbol.clone().unwrap_or_else(|| clone_sym.clone());
        return Ok(mk_summary(vf, lbl, "Spliced", sl, el, String::new(), snippet));
    }

    if item.insert_after.is_some() && item.insert_before.is_some() {
        return Err("Cannot combine --insert-after and --insert-before on the same edit".into());
    }
    if let Some(ref anchor) = item.insert_after {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let out = apply_insert_relative(&vf.current, vf.original_disk.as_deref(), &vf.canonical, lang, eol, anchor, true, &item.payload, item.force_aice_ir)?;
        vf.current = out.new_src;
        return Ok(mk_summary(vf, anchor.clone(), "Inserted after", out.start_line, out.end_line, String::new(), out.new_snippet));
    }
    if let Some(ref anchor) = item.insert_before {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let out = apply_insert_relative(&vf.current, vf.original_disk.as_deref(), &vf.canonical, lang, eol, anchor, false, &item.payload, item.force_aice_ir)?;
        vf.current = out.new_src;
        return Ok(mk_summary(vf, anchor.clone(), "Inserted before", out.start_line, out.end_line, String::new(), out.new_snippet));
    }

    if item.delete {
        let eof = item.symbol.as_deref().is_some_and(is_eof_sel);
        return apply_delete_item(vf, item, lang, eof);
    }

    let sym_str = item.symbol.as_deref().unwrap_or("");
    let eof_empty_body = is_eof_sel(sym_str).then(|| extract_empty_search_hunk_create(&item.payload)).flatten();
    let eof_fences_only = is_eof_sel(sym_str) && is_only_hunk_fences_or_blank(&item.payload);
    let eof_stray_fence_body = if is_eof_sel(sym_str) && eof_empty_body.is_none() && !eof_fences_only {
        strip_leading_empty_hunk_fence(&item.payload, lang)
            .filter(|s| !has_hunk_markers(s) && extract_hunk_blocks_with_append(&item.payload).is_err())
    } else {
        None
    };
    let is_hunk = eof_empty_body.is_none()
        && eof_stray_fence_body.is_none()
        && !eof_fences_only
        && (is_hunk_sel(sym_str) || ((sym_str.is_empty() || is_eof_sel(sym_str)) && has_hunk_markers(&item.payload)));
    if is_hunk {
        if !vf.existed_on_disk {
            if item.create && let Some(body) = extract_new_file_hunk_create_body(&item.payload, lang) {
                let lowered = lower_snippet(&body, lang, item.force_aice_ir, false, None, &fw, &vf.canonical)?;
                vf.current = lowered.clone();
                vf.eol = crate::types::detect_eol(&vf.current);
                vf.existed_on_disk = true;
                return Ok(mk_summary(vf, ":create".into(), "Spliced", 1, vf.current.lines().count().max(1), String::new(), lowered));
            }
            return Err(format!("Source file not found: {} (cannot apply <<< === >>> hunk to a non-existent file)", item.requested_display));
        }
        let parsed = extract_hunk_blocks_with_append(&item.payload)?;
        let orig = vf.current.clone();
        let ctx = EnclosingContext::full_file(vf.original_disk.as_deref());
        let mut next = apply_hunk_blocks(&vf.current, &parsed.blocks, &vf.canonical, lang, eol, 1, &ctx)?;
        if let Some(extra) = parsed.trailing_append {
            if !next.is_empty() && !next.ends_with('\n') {
                next.push_str(eol);
            }
            next.push_str(&normalize_eol(&extra, eol));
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
            return Err("Cannot append empty payload to :eof (provide non-empty lines directly after '=== <file>:eof ===' without empty <<< / === / >>> fences)".into());
        }
        let (next_src, body) = lower_for_splice(
            &cleaned_eof, lang, item.force_aice_ir, false, false, vf.original_disk.as_deref(), &fw, &vf.canonical,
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
        let (next, orig, sl, el) = apply_imports_splice(&vf.current, lang, eol, &item.payload);
        vf.current = next;
        vf.replaced_baselines.push(orig.clone());
        return Ok(mk_summary(vf, "imports".into(), "Spliced", sl, el, orig, item.payload.clone()));
    }

    if let Some(lr) = parse_line_range_selector(sym_str) {
        if !vf.existed_on_disk { return Err(format!("Source file not found: {}", item.requested_display)); }
        let (s, e) = lr?;
        let out = apply_line_range(&vf.current, vf.original_disk.as_deref(), Path::new(&item.requested_display), &vf.canonical, lang, eol, s, e, &item.payload, false, item.force_aice_ir)?;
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
            return Err(format_empty_wipe_rejected(Path::new(&item.requested_display)));
        }
        if vf.existed_on_disk && is_only_hunk_fences_or_blank(&item.payload) && !matches!(lang, LanguageId::Markdown | LanguageId::PlainText) && !item.force {
            return Err(format_empty_wipe_rejected(Path::new(&item.requested_display)));
        }
        if vf.existed_on_disk && orig_ref.lines().count() > 25 && !item.force && !is_overwrite_sel(sym_str) {
            return Err(format_existing_overwrite_rejected(Path::new(&item.requested_display), orig_ref.lines().count()));
        }
        if vf.existed_on_disk && !exp_ow && !item.force {
            return Err(format_existing_overwrite_rejected(Path::new(&item.requested_display), orig_ref.lines().count()));
        }
        let cleaned_payload = strip_stray_overwrite_hunk_fences(&item.payload, lang);
        let lowered = lower_snippet(&cleaned_payload, lang, item.force_aice_ir, false, None, &fw, &vf.canonical)?;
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
    let out = apply_ast_splice(&vf.current, vf.original_disk.as_deref(), &vf.canonical, lang, eol, sym_str, &item.payload, false, item.preserve_docs, item.force_aice_ir)?;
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
