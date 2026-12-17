pub(crate) mod bash;
mod bash_abort;
mod bash_abort_bounds;
mod bash_abort_cond;
mod bash_abort_flat;
mod bash_bt;
mod bash_cmd_helpers;
mod bash_comment;
mod bash_deps;
mod bash_deps_hd;
mod bash_deps_hd_case;
mod bash_deps_walk;
mod bash_desync;
pub(crate) mod bash_hd_bt;
mod bash_hd_cond;
mod bash_hd_delim;
mod bash_hd_desync;
mod bash_hd_meta;
mod bash_hd_norm;
mod bash_hd_norm_step;
mod bash_hd_unq;
mod bash_heredoc;
mod bash_subst;
mod bash_subst_scan;
mod bash_time_bounds;
mod bash_time_brace;
pub(crate) mod c_lang;
pub(crate) mod checks;
pub(crate) mod checks_css_colons;
pub(crate) mod checks_css_helpers;
pub(crate) mod checks_lang;
pub(crate) mod checks_markup;
pub(crate) mod checks_markup_helpers;
pub(crate) mod checks_tags;
pub(crate) mod cpp_lang;
pub(crate) mod csharp;
pub(crate) mod css;
pub(crate) mod cst_helpers;
pub(crate) mod dart_lang;
pub(crate) mod dep_extract;
pub(crate) mod dep_helpers;
pub(crate) mod firewall_delta;
pub(crate) mod firewall_mid;
pub(crate) mod go_lang;
pub(crate) mod html;
pub(crate) mod java_lang;
pub(crate) mod javascript;
pub(crate) mod json;
pub(crate) mod kotlin;
pub(crate) mod markdown;
pub(crate) mod php_lang;
pub(crate) mod python;
pub mod ruby_lang;
pub(crate) mod rust_lang;
pub(crate) mod snippet_blk;
pub(crate) mod snippet_cache;
pub(crate) mod snippet_closed;
pub(crate) mod snippet_container;
pub(crate) mod snippet_container_compat;
pub(crate) mod snippet_cst;
pub(crate) mod snippet_ctx;
pub(crate) mod snippet_ctx_bash;
pub(crate) mod snippet_ctx_scan;
pub(crate) mod snippet_del;
pub(crate) mod snippet_del_lang;
pub(crate) mod snippet_del_suf;
pub(crate) mod snippet_del_win;
pub(crate) mod snippet_del_xml;
pub(crate) mod snippet_diff;
pub(crate) mod snippet_eof;
pub(crate) mod snippet_eof_ctx;
pub(crate) mod snippet_hdr;
pub(crate) mod snippet_hdr_ts;
pub(crate) mod snippet_hunk;
pub(crate) mod snippet_js_decl;
pub(crate) mod snippet_js_lex;
pub(crate) mod snippet_js_punct;
pub(crate) mod snippet_js_step;
pub mod snippet_lex;
pub(crate) mod snippet_lit;
pub(crate) mod snippet_ml_extra;
pub(crate) mod snippet_ml_lit;
pub(crate) mod snippet_omissions;
pub(crate) mod snippet_ops;
pub mod snippet_probe;
pub(crate) mod snippet_rs_angle;
pub(crate) mod snippet_rs_attr;
pub(crate) mod snippet_rs_blk;
pub(crate) mod snippet_rs_hdr;
pub(crate) mod snippet_rs_probe;
pub(crate) mod snippet_rs_tail;
pub(crate) mod snippet_semi_op;
pub(crate) mod snippet_synth;
pub(crate) mod snippet_ts_brace;
pub(crate) mod snippet_ts_cast;
pub(crate) mod snippet_ts_cls;
pub(crate) mod snippet_ts_expr;
pub(crate) mod snippet_ts_gen;
pub(crate) mod snippet_ts_gen_ambig;
pub(crate) mod snippet_ts_gen_chk;
pub(crate) mod snippet_ts_gen_close;
pub(crate) mod snippet_ts_gen_ctx;
pub(crate) mod snippet_ts_hdr;
pub(crate) mod snippet_ts_multi;
pub(crate) mod snippet_ts_ret;
pub(crate) mod snippet_ts_type;
pub(crate) mod snippet_type_body;
pub(crate) mod toml;
pub(crate) mod twig_branch_expand;
pub(crate) mod twig_branch_fallback;
pub(crate) mod twig_branches;
pub(crate) mod twig_html;
pub(crate) mod twig_html_balance;
pub(crate) mod twig_html_eval;
pub(crate) mod twig_html_scan;
pub(crate) mod twig_html_tree;
pub(crate) mod twig_lexer;
pub(crate) mod twig_parser;
pub mod twig_rd;
pub(crate) mod twig_tag_validators;
pub(crate) mod twig_tags;
pub(crate) mod typescript;
pub(crate) mod xml;
pub(crate) mod yaml;
use crate::AdapterBundle;

pub(crate) fn all_adapters() -> Vec<Box<dyn AdapterBundle>> {
    vec![
        Box::new(json::JsonAdapter),
        Box::new(yaml::YamlAdapter),
        Box::new(toml::TomlAdapter),
        Box::new(markdown::MarkdownAdapter),
        Box::new(html::HtmlAdapter),
        Box::new(css::CssAdapter),
        Box::new(xml::XmlAdapter),
        Box::new(bash::BashAdapter),
        Box::new(rust_lang::RustAdapter),
        Box::new(typescript::TypeScriptAdapter),
        Box::new(typescript::TsxAdapter),
        Box::new(javascript::JavaScriptAdapter),
        Box::new(python::PythonAdapter),
        Box::new(go_lang::GoAdapter),
        Box::new(c_lang::CAdapter),
        Box::new(cpp_lang::CppAdapter),
        Box::new(csharp::CSharpAdapter),
        Box::new(java_lang::JavaAdapter),
        Box::new(kotlin::KotlinAdapter),
        Box::new(dart_lang::DartAdapter),
        Box::new(php_lang::PhpAdapter),
        Box::new(ruby_lang::RubyAdapter),
        Box::new(twig_parser::TwigAdapter),
    ]
}
