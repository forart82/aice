use std::path::Path;

use aice_aice_ir::compile::compile_module;
use aice_aice_ir::decompile::decompile_tree;
use aice_aice_ir::hybrid_lower::{HybridLowerOpts, lower_hybrid_sigils_with_opts};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice;
use aice_aice_ir::TranspileOpts;
use aice_ast_engine::{DefaultSyntaxFirewall, EngineRegistry};
use aice_lang_registry::{AdapterLookup, FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_unwrap::{
    dedent_common_indent, has_explicit_aice_module_header, is_unambiguous_aice_ir,
    looks_like_aice_ir_block, unwrap_module_wrappers,
};

pub use crate::aice_lower_splice::lower_for_splice;
pub(crate) use crate::aice_lower_splice::lower_line_range_candidates;

pub(crate) fn supports_module_header_aice_ir(lang: LanguageId) -> bool {
    matches!(
        lang,
        LanguageId::TypeScript | LanguageId::Tsx | LanguageId::JavaScript | LanguageId::Python
            | LanguageId::Rust | LanguageId::Go | LanguageId::C | LanguageId::Cpp
            | LanguageId::CSharp | LanguageId::Java | LanguageId::Kotlin | LanguageId::Dart
            | LanguageId::Php | LanguageId::Ruby | LanguageId::GraphQl | LanguageId::MySql
            | LanguageId::PostgreSql | LanguageId::Sqlite | LanguageId::TSql | LanguageId::AnsiSql
            | LanguageId::DbMigration | LanguageId::Prisma | LanguageId::Cypher
            | LanguageId::Html | LanguageId::Css
    )
}

fn resolve_aice_target_lang(module_name: &str, lang: LanguageId) -> LanguageId {
    if !matches!(
        lang,
        LanguageId::AnsiSql
            | LanguageId::MySql
            | LanguageId::PostgreSql
            | LanguageId::Sqlite
            | LanguageId::TSql
            | LanguageId::DbMigration
    ) {
        return lang;
    }
    match module_name.to_ascii_lowercase().as_str() {
        "mysql" => LanguageId::MySql,
        "postgresql" | "postgres" | "plpgsql" | "pg" => LanguageId::PostgreSql,
        "sqlite" | "sqlite3" => LanguageId::Sqlite,
        "tsql" | "mssql" => LanguageId::TSql,
        "migration" | "dbmigration" | "db_migration" => LanguageId::DbMigration,
        _ => lang,
    }
}

pub(crate) fn is_explicit_aice_module(raw: &str, lang: LanguageId) -> bool {
    let dedented = dedent_common_indent(raw);
    supports_module_header_aice_ir(lang)
        && has_explicit_aice_module_header(&dedented)
        && parse_aice(&dedented).is_ok_and(|m| {
            let eff = resolve_aice_target_lang(&m.module_name, lang);
            !m.items.is_empty()
                && compile_module(&m, eff)
                    .is_ok_and(|c| dedented.trim().is_empty() || !c.trim().is_empty())
        })
}

pub(crate) fn wrap_in_synthetic_class(dedented: &str) -> String {
    let mut out = String::from("class __AiceWrap__:\n");
    for line in dedented.lines() {
        if line.trim().is_empty() {
            out.push('\n');
        } else {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub(crate) fn compile_aice_candidate(
    dedented: &str,
    lang: LanguageId,
    whole_file: bool,
    unwrap_enclosing_class: bool,
) -> Result<(String, String, LanguageId), String> {
    let module = parse_aice(dedented).map_err(|e| format!("AICE IR parse error: {e}"))?;
    if module.items.is_empty() {
        return Err("AICE IR parsed zero items".into());
    }
    let eff = resolve_aice_target_lang(&module.module_name, lang);
    let compiled = compile_module(&module, eff).map_err(|e| format!("AICE IR compile error: {e}"))?;
    if !dedented.trim().is_empty() && compiled.trim().is_empty() {
        return Err(format!("AICE IR produced empty output for {}", eff.canonical_name()));
    }
    let lowered = if whole_file {
        compiled.clone()
    } else {
        unwrap_module_wrappers(&compiled, &module, eff, unwrap_enclosing_class)
    };
    Ok((compiled, lowered, eff))
}

pub(crate) fn format_ir_lower_error(path: &Path, lang: LanguageId, detail: &str) -> String {
    format!(
        "AICE IR lowering failed for {} ({}): {detail}. Tip: aice splice accepts native {} source code directly.",
        path.display(),
        lang.canonical_name(),
        lang.canonical_name()
    )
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
    lower_snippet_with_scope(raw, lang, force_aice_ir, inside_class, go_receiver, firewall, path, true, false)
}

#[allow(clippy::too_many_arguments)]
pub fn lower_snippet_with_scope(
    raw: &str,
    lang: LanguageId,
    force_aice_ir: bool,
    inside_class: bool,
    go_receiver: Option<String>,
    firewall: &DefaultSyntaxFirewall,
    path: &Path,
    whole_file: bool,
    unwrap_enclosing_class: bool,
) -> Result<String, String> {
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText) {
        return Ok(raw.to_string());
    }
    let dedented = dedent_common_indent(raw);
    if force_aice_ir {
        match compile_aice_candidate(&dedented, lang, whole_file, unwrap_enclosing_class) {
            Ok((_, lowered, _)) => return Ok(lowered),
            Err(e) if inside_class && !whole_file => {
                let wrapped = wrap_in_synthetic_class(&dedented);
                return compile_aice_candidate(&wrapped, lang, false, true)
                    .map(|(_, lowered, _)| lowered)
                    .map_err(|_| e);
            }
            Err(e) => return Err(e),
        }
    }
    let py_hybrid_walrus =
        lang == LanguageId::Python && crate::py_walrus::has_standalone_hybrid_walrus(raw);
    let walrus_lowered;
    let fast_raw = if py_hybrid_walrus {
        walrus_lowered = crate::py_walrus::lower_standalone_walrus(raw);
        walrus_lowered.as_str()
    } else {
        raw
    };
    let explicit_aice_mod = is_explicit_aice_module(raw, lang);
    if !explicit_aice_mod && matches!(firewall.verify(fast_raw, path, lang), FirewallVerdict::Valid) {
        return Ok(fast_raw.to_string());
    }
    if lang == LanguageId::Python && crate::py_walrus::has_illegal_walrus(raw) {
        return Ok(raw.to_string());
    }
    if (!has_explicit_aice_module_header(&dedented) || supports_module_header_aice_ir(lang))
        && looks_like_aice_ir_block(&dedented)
    {
        let mut compiled_fallback: Option<String> = None;
        let last_err = match compile_aice_candidate(&dedented, lang, whole_file, unwrap_enclosing_class) {
            Ok((compiled, lowered, eff)) => {
                if matches!(firewall.verify(&compiled, path, eff), FirewallVerdict::Valid) {
                    return Ok(lowered);
                }
                compiled_fallback = Some(lowered);
                "compiled output failed syntax verification".to_string()
            }
            Err(e) => e,
        };
        if inside_class && !whole_file {
            let wrapped = wrap_in_synthetic_class(&dedented);
            if let Ok((compiled, lowered, eff)) = compile_aice_candidate(&wrapped, lang, false, true)
                && matches!(firewall.verify(&compiled, path, eff), FirewallVerdict::Valid)
            {
                return Ok(lowered);
            }
        }
        if let Some(lowered) = compiled_fallback {
            return Ok(lowered);
        }
        if is_unambiguous_aice_ir(&dedented, lang) {
            return Err(format_ir_lower_error(path, lang, &last_err));
        }
    }
    let opts = HybridLowerOpts {
        inside_class,
        go_receiver,
    };
    Ok(lower_hybrid_sigils_with_opts(raw, lang, &opts))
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
