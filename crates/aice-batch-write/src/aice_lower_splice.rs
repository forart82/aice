use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_idioms::IdiomSet;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_lower::{expand_project_idioms, reject_aice_ir_if_detected};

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
    build_cand: impl FnMut(&str) -> (String, T),
) -> Result<(String, T), String> {
    lower_for_splice_with_idioms(
        raw,
        lang,
        force_aice_ir,
        inside_class,
        unwrap_enclosing_class,
        orig_disk,
        firewall,
        path,
        path,
        None,
        build_cand,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn lower_for_splice_with_idioms<T>(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    _inside_class: bool,
    _unwrap_enclosing_class: bool,
    orig_disk: Option<&str>,
    firewall: &DefaultSyntaxFirewall,
    display_path: &Path,
    canonical_path: &Path,
    idioms: Option<&IdiomSet>,
    mut build_cand: impl FnMut(&str) -> (String, T),
) -> Result<(String, T), String> {
    let expanded = expand_project_idioms(raw, lang, idioms);
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText | LanguageId::Markdown) {
        return Ok(build_cand(&expanded));
    }
    reject_aice_ir_if_detected(&expanded, lang, force_aice_ir, false, display_path)?;

    let effective = if lang == LanguageId::Python && expanded.contains(":=") {
        let (unlowered_cand, _) = build_cand(&expanded);
        if crate::py_walrus::has_illegal_walrus_in_delta(orig_disk, &unlowered_cand) {
            return Ok(build_cand(&expanded));
        }
        let py_hybrid_walrus = crate::py_walrus::has_standalone_hybrid_walrus(&expanded)
            && crate::py_walrus::has_standalone_hybrid_in_delta(orig_disk, &unlowered_cand);
        if py_hybrid_walrus {
            crate::py_walrus::lower_standalone_walrus(&expanded)
        } else {
            expanded
        }
    } else {
        expanded
    };

    let (cand, meta) = build_cand(&effective);
    if matches!(
        firewall.verify_incremental(orig_disk, &cand, canonical_path, lang),
        FirewallVerdict::Valid
    ) {
        return Ok((cand, meta));
    }
    reject_aice_ir_if_detected(&effective, lang, force_aice_ir, true, display_path)?;
    Ok((cand, meta))
}
