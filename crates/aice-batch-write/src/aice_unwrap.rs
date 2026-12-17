use aice_lang_registry::LanguageId;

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

fn is_aice_module_header_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("module ") else {
        return false;
    };
    let arg = rest.trim();
    !arg.is_empty()
        && !arg.contains(char::is_whitespace)
        && !arg.contains(['{', '}', ';', '=', '(', ')', '<', '>'])
}

fn strip_code_comments_and_strings(raw: &str, lang: LanguageId) -> Vec<(usize, String)> {
    let hash_cmt = matches!(
        lang,
        LanguageId::Python | LanguageId::Ruby | LanguageId::Bash | LanguageId::Yaml
            | LanguageId::Toml | LanguageId::GraphQl | LanguageId::Php
    );
    let sql_cmt = matches!(
        lang,
        LanguageId::AnsiSql | LanguageId::MySql | LanguageId::PostgreSql
            | LanguageId::Sqlite | LanguageId::TSql | LanguageId::DbMigration
    );
    let bytes = raw.as_bytes();
    let mut lines: Vec<(usize, String)> = Vec::new();
    let mut cur = String::new();
    let mut line_no = 1usize;
    let mut i = 0usize;
    let mut in_blk = false;
    let mut in_tq: Option<u8> = None;
    let mut in_bt = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            lines.push((line_no, std::mem::take(&mut cur)));
            line_no += 1;
            i += 1;
            continue;
        }
        if in_blk {
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                in_blk = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(q) = in_tq {
            if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                i += 2;
            } else if b == q && bytes.get(i + 1) == Some(&q) && bytes.get(i + 2) == Some(&q) {
                in_tq = None;
                i += 3;
            } else {
                i += 1;
            }
            continue;
        }
        if in_bt {
            if lang != LanguageId::Go
                && b == b'\\'
                && i + 1 < bytes.len()
                && bytes[i + 1] != b'\n'
            {
                i += 2;
            } else if b == b'`' {
                in_bt = false;
                i += 1;
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            in_blk = true;
            i += 2;
            continue;
        }
        if sql_cmt && b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            continue;
        }
        if hash_cmt && b == b'#' && bytes.get(i + 1) != Some(&b'[') {
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            continue;
        }
        if matches!(b, b'"' | b'\'') && bytes.get(i + 1) == Some(&b) && bytes.get(i + 2) == Some(&b) {
            in_tq = Some(b);
            cur.push(' ');
            i += 3;
            continue;
        }
        if b == b'`' && matches!(lang, LanguageId::TypeScript | LanguageId::Tsx | LanguageId::JavaScript | LanguageId::Go) {
            in_bt = true;
            cur.push(' ');
            i += 1;
            continue;
        }
        if lang == LanguageId::Rust
            && (b == b'r' || (b == b'b' && bytes.get(i + 1) == Some(&b'r')))
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
            && let Some((end_i, added_lines)) = skip_rust_raw_string(bytes, i)
        {
            cur.push(' ');
            for _ in 0..added_lines {
                lines.push((line_no, std::mem::take(&mut cur)));
                line_no += 1;
            }
            i = end_i;
            continue;
        }
        if b == b'"' || (b == b'\'' && !is_rust_lifetime(raw, i, lang)) {
            let q = b;
            cur.push(' ');
            i += 1;
            while i < bytes.len() && bytes[i] != b'\n' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        cur.push(ch);
        i += ch.len_utf8();
    }
    lines.push((line_no, cur));
    lines
}

fn skip_rust_raw_string(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut k = if bytes[start] == b'b' { start + 2 } else { start + 1 };
    let mut hashes = 0usize;
    while bytes.get(k) == Some(&b'#') { hashes += 1; k += 1; }
    if bytes.get(k) != Some(&b'"') { return None; }
    k += 1;
    let mut newlines = 0usize;
    while k < bytes.len() {
        if bytes[k] == b'\n' {
            newlines += 1;
        } else if bytes[k] == b'"' {
            let mut m = 0usize;
            while m < hashes && bytes.get(k + 1 + m) == Some(&b'#') { m += 1; }
            if m == hashes { return Some((k + 1 + hashes, newlines)); }
        }
        k += 1;
    }
    Some((bytes.len(), newlines))
}

fn is_rust_lifetime(src: &str, pos: usize, lang: LanguageId) -> bool {
    if lang != LanguageId::Rust {
        return false;
    }
    let bytes = src.as_bytes();
    let Some(&n1) = bytes.get(pos + 1) else { return false };
    if !(n1.is_ascii_alphabetic() || n1 == b'_') {
        return false;
    }
    bytes.get(pos + 2) != Some(&b'\'')
}

fn is_aice_ret_stmt(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("ret ").or_else(|| trimmed.strip_prefix("ret\t")) else {
        return false;
    };
    let after = rest.trim_start();
    if after.is_empty() {
        return false;
    }
    if matches!(after.as_bytes()[0], b'=' | b';' | b',' | b')' | b']' | b'}' | b'?' | b':') {
        return false;
    }
    ![
        "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "==", "!=", "<=", ">=", "&&", "||",
        "+ ", "- ", "* ", "/ ", "% ", "& ", "| ", "^ ", "< ", "> ", "<<", ">>",
        "as ", "in ", "and ", "or ", "is ",
    ]
    .iter()
    .any(|op| after.starts_with(op))
}

fn classify_ir_decl_line(trimmed: &str, lang: LanguageId) -> bool {
    if trimmed.is_empty() || trimmed.contains('{') || trimmed.contains(';') {
        return false;
    }
    let (head, had_vis) = strip_ir_prefixes_meta(trimmed);
    if head.starts_with("fn ") || head.starts_with("fn* ") {
        let is_expr_fn = trimmed.contains(") = ")
            || trimmed.contains(" const = ")
            || (trimmed.contains("->") && trimmed.contains(" = "));
        return trimmed.ends_with(':') || is_expr_fn;
    }
    let has_ir_head = [
        "class ", "struct ", "type ", "interface ", "trait ", "enum ",
        "component ", "style ", "tokens ", "table ", "view ", "model ",
        "query ", "cypher ", "data ", "proc ", "trig ", "index ", "dbtype ",
        "migration ", "gql ",
    ]
    .iter()
    .any(|kw| head.starts_with(kw));
    if has_ir_head && trimmed.ends_with(':') {
        let is_py_cls = lang == LanguageId::Python && !had_vis && head.starts_with("class ");
        return !is_py_cls;
    }
    if head.starts_with("gql ") && trimmed.contains(':') {
        return true;
    }
    false
}

fn is_hybrid_sigil_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix('@') else { return false };
    ["fn", "cls", "type", "class"].iter().any(|kw| {
        rest.strip_prefix(kw)
            .is_some_and(|t| t.is_empty() || t.starts_with([' ', '\t', '(']))
    })
}

pub(crate) fn detect_aice_ir_marker(
    raw: &str,
    lang: LanguageId,
    syntax_failed: bool,
) -> Option<(usize, &'static str)> {
    if matches!(lang, LanguageId::Aice | LanguageId::PlainText | LanguageId::Markdown) {
        return None;
    }
    let code_lines = strip_code_comments_and_strings(raw, lang);
    let is_markup_or_data = matches!(
        lang,
        LanguageId::Html | LanguageId::Twig | LanguageId::Xml
            | LanguageId::Yaml | LanguageId::Toml | LanguageId::Json | LanguageId::Css
    );
    let allow_module_check = !matches!(lang, LanguageId::Ruby | LanguageId::Bash);
    let allow_ret_check = !is_markup_or_data && lang != LanguageId::Bash;
    let allow_decl_always = lang == LanguageId::Php && !raw.contains("<?php");

    let mut first_code_seen = false;
    for (line_no, line) in &code_lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let is_first = !first_code_seen;
        first_code_seen = true;
        let is_indented = line.starts_with([' ', '\t']);
        if allow_module_check
            && (!is_indented || syntax_failed)
            && (!is_markup_or_data || is_first || syntax_failed)
            && is_aice_module_header_line(t)
        {
            return Some((*line_no, "'module ...' header"));
        }
        if (!is_markup_or_data || syntax_failed) && t.contains("::=") {
            return Some((*line_no, "'::=' binding"));
        }
        if allow_ret_check && (syntax_failed || allow_decl_always) && is_aice_ret_stmt(t) {
            return Some((*line_no, "'ret ' statement"));
        }
        if (syntax_failed || allow_decl_always) && classify_ir_decl_line(t, lang) {
            return Some((*line_no, "AICE IR declaration"));
        }
        if syntax_failed && is_hybrid_sigil_line(t) {
            return Some((*line_no, "AICE hybrid sigil"));
        }
    }
    None
}
