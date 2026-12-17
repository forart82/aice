pub(crate) mod c_cpp;
pub(crate) mod c_lang;
pub(crate) mod cpp_lang;
pub(crate) mod csharp;
pub(crate) mod csharp_java;
pub(crate) mod cst_util;
pub(crate) mod dart;
pub(crate) mod dart_params;
pub(crate) mod data_fmt;
pub(crate) mod data_yaml;
pub(crate) mod expr_common;
pub(crate) mod expr_interp;
pub(crate) mod expr_lit;
mod expr_lit_esc;
pub(crate) mod fallback;
pub(crate) mod go_lang;
mod iter_env;
mod iter_expr;
mod iter_expr_call;
mod iter_expr_comp;
mod iter_expr_fin;
mod iter_jsx;
mod iter_match;
mod iter_stmt;
mod iter_stmt_cf;
mod iter_stmt_fin;
pub(crate) mod java_lang;
pub(crate) mod kotlin;
pub(crate) mod kotlin_dart;
pub(crate) mod match_cf;
pub(crate) mod match_kotlin;
pub(crate) mod op_map;
pub(crate) mod php;
pub(crate) mod php_ruby;
pub(crate) mod prisma_gql_cypher;
pub(crate) mod python;
pub(crate) mod ruby;
mod rust_helpers;
pub(crate) mod rust_lang;
pub(crate) mod shell_md;
pub(crate) mod sql_db;
pub(crate) mod sql_rd_proc;
pub(crate) mod sql_rd_scan;
pub(crate) mod sql_rd_tbl;
pub(crate) mod sql_ts;
pub(crate) mod stmt_cf_util;
pub(crate) mod stmt_common;
pub(crate) mod stmt_for;
pub(crate) mod stmt_vars;
pub(crate) mod trivia;
pub(crate) mod ts_helpers;
pub(crate) mod ts_js;
pub(crate) mod tsx_jsx;
pub(crate) mod twig;
pub(crate) mod twig_scan;
pub(crate) mod web_html_css;
pub(crate) mod xml_fmt;

use aice_lang_registry::{LanguageId, ParsedTree};

use crate::ir::{AiceModule, TranspileError, TranspileOpts};

pub fn decompile_tree(
    tree: &ParsedTree,
    src: &str,
    opts: &TranspileOpts,
) -> Result<AiceModule, TranspileError> {
    let lang = tree.language();
    match lang {
        LanguageId::TypeScript | LanguageId::Tsx | LanguageId::JavaScript => {
            ts_js::decompile(tree, src, opts)
        }
        LanguageId::Python => python::decompile(tree, src, opts),
        LanguageId::Rust => rust_lang::decompile(tree, src, opts),
        LanguageId::Go => go_lang::decompile(tree, src, opts),
        LanguageId::C | LanguageId::Cpp => c_cpp::decompile(tree, src, opts),
        LanguageId::CSharp | LanguageId::Java => csharp_java::decompile(tree, src, opts),
        LanguageId::Kotlin | LanguageId::Dart => kotlin_dart::decompile(tree, src, opts),
        LanguageId::Php | LanguageId::Ruby => php_ruby::decompile(tree, src, opts),
        LanguageId::Bash | LanguageId::Markdown => shell_md::decompile(tree, src, opts),
        LanguageId::Html | LanguageId::Css => web_html_css::decompile(tree, src, opts),
        LanguageId::Twig => twig::decompile(tree, src, opts),
        LanguageId::Json | LanguageId::Yaml | LanguageId::Toml | LanguageId::Xml => {
            data_fmt::decompile(tree, src, opts)
        }
        LanguageId::AnsiSql
        | LanguageId::PostgreSql
        | LanguageId::MySql
        | LanguageId::Sqlite
        | LanguageId::TSql
        | LanguageId::DbMigration => sql_db::decompile(tree, src, opts),
        LanguageId::Prisma | LanguageId::GraphQl | LanguageId::Cypher => {
            prisma_gql_cypher::decompile(tree, src, opts)
        }
        LanguageId::Aice => crate::parser::parse_aice(src).map(|mut m| {
            m.source_lang = LanguageId::Aice;
            m
        }),
        LanguageId::PlainText => {
            let mut m = AiceModule::new(lang, "raw");
            m.raw_fallback = src.to_string();
            Ok(m)
        }
    }
}
