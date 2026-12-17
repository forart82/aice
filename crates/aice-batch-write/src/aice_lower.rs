use std::path::Path;

use aice_aice_ir::TranspileOpts;
use aice_aice_ir::decompile::decompile_tree;
use aice_aice_ir::printer::print_aice;
use aice_ast_engine::{DefaultSyntaxFirewall, EngineRegistry};
use aice_idioms::{IdiomSet, expand_idioms};
use aice_lang_registry::{AdapterLookup, FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_unwrap::detect_aice_ir_marker;

pub use crate::aice_lower_splice::{lower_for_splice, lower_for_splice_with_idioms};

pub(crate) fn idiom_lang_tag(lang: LanguageId) -> Option<&'static str> {
    match lang {
        LanguageId::Rust => Some("rust"),
        LanguageId::Go => Some("go"),
        LanguageId::Php => Some("php"),
        LanguageId::Python => Some("python"),
        LanguageId::TypeScript | LanguageId::Tsx => Some("typescript"),
        LanguageId::JavaScript => Some("javascript"),
        LanguageId::Java => Some("java"),
        LanguageId::Kotlin => Some("kotlin"),
        LanguageId::CSharp => Some("csharp"),
        LanguageId::Cpp => Some("cpp"),
        LanguageId::C => Some("c"),
        LanguageId::Ruby => Some("ruby"),
        LanguageId::Dart => Some("dart"),
        LanguageId::Html => Some("html"),
        LanguageId::Twig => Some("twig"),
        LanguageId::Css => Some("css"),
        LanguageId::Bash => Some("bash"),
        LanguageId::GraphQl => Some("graphql"),
        LanguageId::Prisma => Some("prisma"),
        LanguageId::AnsiSql
        | LanguageId::MySql
        | LanguageId::PostgreSql
        | LanguageId::Sqlite
        | LanguageId::TSql
        | LanguageId::DbMigration => Some("sql"),
        LanguageId::Cypher => Some("cypher"),
        LanguageId::Yaml => Some("yaml"),
        LanguageId::Toml => Some("toml"),
        LanguageId::Json => Some("json"),
        LanguageId::Xml => Some("xml"),
        LanguageId::Markdown | LanguageId::PlainText | LanguageId::Aice => None,
    }
}

pub fn expand_project_idioms(raw: &str, lang: LanguageId, idioms: Option<&IdiomSet>) -> String {
    if matches!(lang, LanguageId::PlainText | LanguageId::Markdown | LanguageId::Aice) {
        return raw.to_string();
    }
    if let Some(set) = idioms
        && set.enabled
        && !set.idioms.is_empty()
        && raw.contains('$')
    {
        return expand_idioms(raw, set, idiom_lang_tag(lang)).text;
    }
    raw.to_string()
}

pub(crate) fn prepare_hunk_blocks_native(
    blocks: Vec<crate::hunk::HunkBlock>,
    lang: LanguageId,
    force_aice_ir: bool,
    display_path: &Path,
    idioms: Option<&IdiomSet>,
) -> Result<Vec<crate::hunk::HunkBlock>, String> {
    let mut out = Vec::with_capacity(blocks.len());
    for mut b in blocks {
        if b.search.contains('$') {
            b.search = expand_project_idioms(&b.search, lang, idioms);
        }
        b.replace = expand_project_idioms(&b.replace, lang, idioms);
        reject_aice_ir_if_detected(&b.replace, lang, force_aice_ir, false, display_path)?;
        out.push(b);
    }
    Ok(out)
}

pub(crate) fn format_native_only_ir_error(
    display_path: &Path,
    lang: LanguageId,
    line: usize,
    marker: &str,
) -> String {
    format!(
        "Native-only write rejected AICE IR in {}:L{} ({}, detected {marker}): aice splice accepts native {} source code directly (plus active project $idiom(...) macros). Rewrite this edit in native {}.",
        display_path.display(),
        line.max(1),
        lang.canonical_name(),
        lang.canonical_name(),
        lang.canonical_name(),
    )
}

pub(crate) fn reject_aice_ir_if_detected(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    syntax_failed: bool,
    display_path: &Path,
) -> Result<(), String> {
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText | LanguageId::Markdown) {
        return Ok(());
    }
    if force_aice_ir {
        return Err(format_native_only_ir_error(
            display_path,
            lang,
            1,
            "explicit AICE IR mode",
        ));
    }
    if let Some((line, marker)) = detect_aice_ir_marker(raw, lang, syntax_failed) {
        return Err(format_native_only_ir_error(display_path, lang, line, marker));
    }
    Ok(())
}

pub fn lower_snippet(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    inside_class: bool,
    go_receiver: Option<String>,
    firewall: &DefaultSyntaxFirewall,
    path: &Path,
) -> Result<String, String> {
    lower_snippet_with_idioms(raw, lang, force_aice_ir, inside_class, go_receiver, firewall, path, path, None)
}

#[allow(clippy::too_many_arguments)]
pub fn lower_snippet_with_idioms(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    _inside_class: bool,
    _go_receiver: Option<String>,
    firewall: &DefaultSyntaxFirewall,
    display_path: &Path,
    canonical_path: &Path,
    idioms: Option<&IdiomSet>,
) -> Result<String, String> {
    let expanded = expand_project_idioms(raw, lang, idioms);
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText | LanguageId::Markdown) {
        return Ok(expanded);
    }
    reject_aice_ir_if_detected(&expanded, lang, force_aice_ir, false, display_path)?;

    let candidate = if lang == LanguageId::Python
        && expanded.contains(":=")
        && crate::py_walrus::has_standalone_hybrid_walrus(&expanded)
    {
        crate::py_walrus::lower_standalone_walrus(&expanded)
    } else {
        expanded
    };

    if matches!(firewall.verify(&candidate, canonical_path, lang), FirewallVerdict::Valid) {
        return Ok(candidate);
    }
    reject_aice_ir_if_detected(&candidate, lang, force_aice_ir, true, display_path)?;
    Ok(candidate)
}

pub fn decompile_to_aice(src: &str, lang: LanguageId) -> String {
    if matches!(lang, LanguageId::PlainText | LanguageId::Aice) {
        return src.to_string();
    }
    let reg = EngineRegistry::new();
    let Some(adapter) = reg.adapter(lang) else {
        return src.to_string();
    };
    let Ok(tree) = adapter.parse_cst(src) else {
        return src.to_string();
    };
    let opts = TranspileOpts::default();
    match decompile_tree(&tree, src, &opts) {
        Ok(module) => print_aice(&module),
        Err(_) => src.to_string(),
    }
}
