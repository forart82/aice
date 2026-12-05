use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_lower::{
    compile_aice_candidate, format_ir_lower_error, is_explicit_aice_module,
    lower_snippet_with_scope, supports_module_header_aice_ir, wrap_in_synthetic_class,
};
use crate::aice_unwrap::{
    dedent_common_indent, has_explicit_aice_module_header, is_unambiguous_aice_ir,
    looks_like_aice_ir_block,
};

fn reindent_candidate(text: &str, indent: &str) -> String {
    if indent.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + indent.len() * 8);
    for line in text.split('\n') {
        if line.trim().is_empty() {
            out.push('\n');
        } else {
            out.push_str(indent);
            out.push_str(line);
            out.push('\n');
        }
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

pub(crate) fn lower_line_range_candidates(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    in_class: bool,
    base_indent: &str,
    firewall: &DefaultSyntaxFirewall,
    path: &Path,
) -> Result<Vec<String>, String> {
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText) {
        return Ok(vec![raw.to_string()]);
    }
    let dedented = dedent_common_indent(raw);
    if force_aice_ir
        || ((!has_explicit_aice_module_header(&dedented) || supports_module_header_aice_ir(lang))
            && looks_like_aice_ir_block(&dedented))
    {
        let mut cands = Vec::new();
        let mut last_err = String::new();
        match compile_aice_candidate(&dedented, lang, false, false) {
            Ok((_, lowered, _)) => {
                cands.push(reindent_candidate(&lowered, base_indent));
                if !base_indent.is_empty() {
                    cands.push(lowered);
                }
            }
            Err(e) => last_err = e,
        }
        if in_class {
            let wrapped = wrap_in_synthetic_class(&dedented);
            if let Ok((_, lowered, _)) = compile_aice_candidate(&wrapped, lang, false, true) {
                cands.push(reindent_candidate(&lowered, base_indent));
            }
        }
        if !cands.is_empty() {
            return Ok(cands);
        }
        if force_aice_ir || is_unambiguous_aice_ir(&dedented, lang) {
            return Err(format_ir_lower_error(path, lang, &last_err));
        }
    }
    let lowered = lower_snippet_with_scope(
        raw, lang, force_aice_ir, in_class, None, firewall, path, false, false,
    )?;
    Ok(vec![lowered])
}

#[allow(clippy::too_many_arguments)]
pub fn lower_for_splice<T>(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    inside_class: bool,
    unwrap_enclosing_class: bool,
    orig_disk: Option<&str>,
    firewall: &DefaultSyntaxFirewall,
    path: &Path,
    mut build_cand: impl FnMut(&str) -> (String, T),
) -> Result<(String, T), String> {
    if !force_aice_ir && !is_explicit_aice_module(raw, lang) {
        if lang == LanguageId::Python && raw.contains(":=") {
            let (unlowered_cand, _) = build_cand(raw);
            if crate::py_walrus::has_illegal_walrus_in_delta(orig_disk, &unlowered_cand) {
                return Ok(build_cand(raw));
            }
            let py_hybrid_walrus = crate::py_walrus::has_standalone_hybrid_walrus(raw)
                && crate::py_walrus::has_standalone_hybrid_in_delta(orig_disk, &unlowered_cand);
            let walrus_lowered;
            let fast_raw = if py_hybrid_walrus {
                walrus_lowered = crate::py_walrus::lower_standalone_walrus(raw);
                walrus_lowered.as_str()
            } else {
                raw
            };
            let (raw_cand, raw_meta) = build_cand(fast_raw);
            if matches!(
                firewall.verify_incremental(orig_disk, &raw_cand, path, lang),
                FirewallVerdict::Valid
            ) {
                return Ok((raw_cand, raw_meta));
            }
        } else {
            let (raw_cand, raw_meta) = build_cand(raw);
            if matches!(
                firewall.verify_incremental(orig_disk, &raw_cand, path, lang),
                FirewallVerdict::Valid
            ) {
                return Ok((raw_cand, raw_meta));
            }
        }
    }
    let dedented = dedent_common_indent(raw);
    if !matches!(lang, LanguageId::Aice | LanguageId::PlainText)
        && (force_aice_ir
            || ((!has_explicit_aice_module_header(&dedented)
                || supports_module_header_aice_ir(lang))
                && looks_like_aice_ir_block(&dedented)))
    {
        let mut compiled_fallback: Option<(String, T)> = None;
        let last_err = match compile_aice_candidate(&dedented, lang, false, unwrap_enclosing_class) {
            Ok((_, lowered, _)) => {
                let (cand, meta) = build_cand(&lowered);
                if matches!(
                    firewall.verify_incremental(orig_disk, &cand, path, lang),
                    FirewallVerdict::Valid
                ) {
                    return Ok((cand, meta));
                }
                compiled_fallback = Some((cand, meta));
                "compiled AICE IR failed enclosing-file syntax check".to_string()
            }
            Err(e) => e,
        };
        if inside_class || unwrap_enclosing_class {
            let wrapped = wrap_in_synthetic_class(&dedented);
            if let Ok((_, lowered, _)) = compile_aice_candidate(&wrapped, lang, false, true) {
                let (cand, meta) = build_cand(&lowered);
                if matches!(
                    firewall.verify_incremental(orig_disk, &cand, path, lang),
                    FirewallVerdict::Valid
                ) {
                    return Ok((cand, meta));
                }
            }
        }
        if let Some(fallback) = compiled_fallback {
            return Ok(fallback);
        }
        if force_aice_ir || is_unambiguous_aice_ir(&dedented, lang) {
            return Err(format_ir_lower_error(path, lang, &last_err));
        }
    }
    let lowered = lower_snippet_with_scope(
        raw, lang, force_aice_ir, inside_class, None, firewall, path, false, unwrap_enclosing_class,
    )?;
    Ok(build_cand(&lowered))
}
