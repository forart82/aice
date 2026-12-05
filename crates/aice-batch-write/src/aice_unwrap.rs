use aice_aice_ir::ir::{AiceItem, AiceModule};
use aice_lang_registry::LanguageId;

use crate::aice_unwrap_cls::{strip_first_matching_line, unwrap_class_wrappers, unwrap_outer_block};

fn strip_ir_prefixes_meta(s: &str) -> (&str, bool) {
    let mut cur = s;
    let mut had_vis = false;
    loop {
        let prev = cur;
        for vis in ["pub ", "priv ", "prot ", "pkg "] {
            if let Some(rest) = cur.strip_prefix(vis) { cur = rest; had_vis = true; break; }
        }
        for kw in ["abstract ", "async ", "static "] {
            if let Some(rest) = cur.strip_prefix(kw) { cur = rest; break; }
        }
        if cur == prev { break; }
    }
    (cur, had_vis)
}

fn strip_ir_prefixes(s: &str) -> &str {
    strip_ir_prefixes_meta(s).0
}

pub(crate) fn dedent_common_indent(raw: &str) -> String {
    let min_ws = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ' || b == b'\t').count())
        .min()
        .unwrap_or(0);
    if min_ws == 0 {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    for line in raw.split('\n') {
        let clean = line.strip_suffix('\r').unwrap_or(line);
        if clean.trim().is_empty() {
            out.push('\n');
        } else {
            let strip = clean.bytes().take(min_ws).take_while(|&b| b == b' ' || b == b'\t').count();
            out.push_str(&clean[strip..]);
            out.push('\n');
        }
    }
    if !raw.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

fn strip_trailing_hash_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let (mut in_sq, mut in_dq, mut esc) = (false, false, false);
    for (i, &b) in bytes.iter().enumerate() {
        if esc { esc = false; continue; }
        if (in_sq || in_dq) && b == b'\\' { esc = true; continue; }
        if !in_dq && b == b'\'' { in_sq = !in_sq; continue; }
        if !in_sq && b == b'"' { in_dq = !in_dq; continue; }
        if !in_sq && !in_dq && b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return line[..i].trim_end();
        }
    }
    line.trim_end()
}

fn classify_ir_header_line(line: &str) -> (bool, bool) {
    let clean = strip_trailing_hash_comment(line.trim());
    if clean.starts_with("module ") && !clean.contains('{') && !clean.contains(';') {
        return (true, false);
    }
    if clean.contains('{') || clean.contains(';') {
        return (false, false);
    }
    let (head, had_vis) = strip_ir_prefixes_meta(clean);
    if head.starts_with("fn ") || head.starts_with("fn* ") {
        let is_expr_fn = clean.contains(") = ")
            || clean.contains(" const = ")
            || (clean.contains("->") && clean.contains(" = "));
        return (clean.ends_with(':') || is_expr_fn, false);
    }
    let has_ir_head = [
        "class ", "struct ", "type ", "interface ", "trait ", "enum ",
        "component ", "style ", "tokens ", "table ", "view ", "model ",
        "query ", "cypher ", "data ", "proc ", "trig ", "index ", "dbtype ", "migration ",
    ]
    .iter()
    .any(|kw| head.starts_with(kw));
    if has_ir_head && clean.ends_with(':') {
        let is_py_cls = !had_vis && head.starts_with("class ");
        return (true, is_py_cls);
    }
    (false, false)
}

fn is_aice_hash_comment(line: &str) -> bool {
    line == "#"
        || line.starts_with("# ")
        || line.starts_with("#\t")
        || line.starts_with("##")
        || (line.starts_with("#!") && !line.starts_with("#!["))
}

fn is_hybrid_at_sigil(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('@') else { return false; };
    ["fn", "cls", "type", "class"].iter().any(|kw| {
        rest.strip_prefix(kw).is_some_and(|tail| {
            tail.is_empty()
                || tail
                    .bytes()
                    .next()
                    .is_some_and(|b| !b.is_ascii_alphanumeric() && b != b'_')
        })
    })
}

fn is_aice_header_prefix(line: &str) -> bool {
    let bare = strip_ir_prefixes(line);
    bare.starts_with("import ")
        || bare.starts_with("from ")
        || line.starts_with("directive ")
        || (line.starts_with('@') && !is_hybrid_at_sigil(line))
}

pub(crate) fn first_ir_header_line(raw: &str) -> &str {
    let mut rest = raw;
    loop {
        rest = rest.trim_start();
        if rest.starts_with("//") {
            rest = rest.split_once('\n').map_or("", |(_, r)| r);
            continue;
        }
        if rest.starts_with("/*") {
            let Some((_, after)) = rest[2..].split_once("*/") else {
                return "";
            };
            rest = after;
            continue;
        }
        let line = rest.lines().next().unwrap_or("").trim();
        if is_aice_hash_comment(line) || is_aice_header_prefix(line) {
            rest = rest.split_once('\n').map_or("", |(_, r)| r);
            continue;
        }
        return line;
    }
}

pub(crate) fn has_explicit_aice_module_header(raw: &str) -> bool {
    let first = first_ir_header_line(raw);
    first.starts_with("module ") && !first.contains('{') && !first.contains(';')
}

fn is_aice_top_binding_line(line: &str) -> bool {
    let clean = strip_trailing_hash_comment(line.trim());
    if clean.is_empty() || clean.contains('{') || clean.contains(';') {
        return false;
    }
    let (head, _) = strip_ir_prefixes_meta(clean);
    head.starts_with("const ") || head.contains(":=") || head.contains("::=")
}

pub(crate) fn looks_like_aice_ir_block(raw: &str) -> bool {
    let first = first_ir_header_line(raw);
    if classify_ir_header_line(first).0 {
        return true;
    }
    is_aice_top_binding_line(first)
        && raw.lines().any(|l| !l.starts_with([' ', '\t']) && classify_ir_header_line(l).0)
}

pub(crate) fn is_unambiguous_aice_ir(raw: &str, lang: LanguageId) -> bool {
    let first = first_ir_header_line(raw);
    let (first_ir, first_py_cls) = classify_ir_header_line(first);
    if first_ir {
        return lang != LanguageId::Python || !first_py_cls;
    }
    is_aice_top_binding_line(first)
        && raw.lines().any(|l| {
            if l.starts_with([' ', '\t']) {
                return false;
            }
            let (is_ir, is_py_cls) = classify_ir_header_line(l);
            is_ir && (lang != LanguageId::Python || !is_py_cls)
        })
}

pub(crate) fn has_custom_module_name(module: &AiceModule, lang_tag: &str) -> bool {
    !module.module_name.is_empty() && module.module_name != "module" && module.module_name != lang_tag
}

fn strip_top_imports(text: &str, go_block: bool, pred: impl Fn(&str) -> bool) -> String {
    let (mut out, mut in_head, mut in_blk) = (Vec::new(), true, false);
    for line in text.lines() {
        let t = line.trim();
        if in_blk { if t == ")" { in_blk = false; } continue; }
        if in_head {
            if t.is_empty() { continue; }
            if go_block && t == "import (" { in_blk = true; continue; }
            if pred(t) { continue; }
            if t.starts_with("//") || t.starts_with('#') { out.push(line); continue; }
            in_head = false;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) { out.pop(); }
    if out.is_empty() { String::new() } else { format!("{}\n", out.join("\n")) }
}

pub(crate) fn unwrap_module_wrappers(compiled: &str, module: &AiceModule, lang: LanguageId, unwrap_enclosing_class: bool) -> String {
    let mut out = compiled.to_string();
    match lang {
        LanguageId::Go => out = strip_first_matching_line(&out, |t| t.starts_with("package ") && !t.contains('{')),
        LanguageId::Php => {
            out = strip_first_matching_line(&out, |t| t == "<?php");
            if has_custom_module_name(module, "php") {
                out = strip_first_matching_line(&out, |t| t.starts_with("namespace ") && t.ends_with(';'));
            }
        }
        LanguageId::Kotlin if has_custom_module_name(module, "kotlin") => {
            out = strip_first_matching_line(&out, |t| t.starts_with("package ") && !t.contains('{'));
        }
        LanguageId::Java if has_custom_module_name(module, "java") => {
            out = strip_first_matching_line(&out, |t| t.starts_with("package ") && t.ends_with(';'));
        }
        LanguageId::Ruby if has_custom_module_name(module, "ruby") => {
            out = unwrap_outer_block(&out, |t| t.starts_with("module "), "end", 2);
        }
        _ => {}
    }
    let has_imports = module.items.iter().any(|it| matches!(it, AiceItem::Import(_)));
    let has_non_imports = module.items.iter().any(|it| !matches!(it, AiceItem::Import(_)));
    if has_imports && has_non_imports {
        out = match lang {
            LanguageId::Go => strip_top_imports(&out, true, |t| t.starts_with("import ") && !t.contains('{')),
            LanguageId::Php => strip_top_imports(&out, false, |t| t.starts_with("use ") && t.ends_with(';')),
            LanguageId::Kotlin => strip_top_imports(&out, false, |t| t.starts_with("import ")),
            LanguageId::Java | LanguageId::Dart | LanguageId::TypeScript | LanguageId::Tsx | LanguageId::JavaScript =>
                strip_top_imports(&out, false, |t| t.starts_with("import ") && t.ends_with(';')),
            LanguageId::CSharp => strip_top_imports(&out, false, |t| t.starts_with("using ") && t.ends_with(';')),
            LanguageId::C | LanguageId::Cpp => strip_top_imports(&out, false, |t| t.starts_with("#include ")),
            LanguageId::Python => strip_top_imports(&out, false, |t| t.starts_with("import ") || (t.starts_with("from ") && t.contains(" import "))),
            LanguageId::Ruby => strip_top_imports(&out, false, |t| t.starts_with("require ")),
            LanguageId::Rust => strip_top_imports(&out, false, |t| (t.starts_with("use ") || t.starts_with("pub use ")) && t.ends_with(';')),
            _ => out,
        };
    }
    unwrap_class_wrappers(out, module, lang, unwrap_enclosing_class)
}
