use aice_lang_registry::LanguageId;

const MAX_IMPORT_SUMMARY_BYTES: usize = 160;
const MAX_SCAN_LINES: usize = 120;

/// Returns a single-line compact import summary (`// imports (L<start>-L<end>): ...`)
/// capped at `<= 160` bytes when the file's top-of-file import block is NOT visible
/// in the returned snippet.
///
/// - `shown_start_line == None`: outline view (imports omitted) -> emit if imports exist.
/// - `shown_start_line == Some(s)`: slice starting at 1-indexed line `s` -> emit ONLY
///   when `s > import_end_line` (returns `None` = 0 extra bytes when `L1` or any part
///   of the import block is already shown).
pub(crate) fn format_import_summary_if_hidden(
    src: &str,
    lang: LanguageId,
    shown_start_line: Option<usize>,
) -> Option<String> {
    if !matches!(
        lang,
        LanguageId::Go
            | LanguageId::Rust
            | LanguageId::Python
            | LanguageId::JavaScript
            | LanguageId::TypeScript
            | LanguageId::Tsx
            | LanguageId::Php
            | LanguageId::C
            | LanguageId::Cpp
    ) {
        return None;
    }

    let (start_ln, end_ln, items) = extract_top_imports(src, lang)?;
    if let Some(s) = shown_start_line
        && s <= end_ln
    {
        return None;
    }
    if items.is_empty() {
        return None;
    }

    let prefix = format!("// imports (L{start_ln}-L{end_ln}): ");
    let mut out = String::with_capacity(MAX_IMPORT_SUMMARY_BYTES.min(prefix.len() + 128));
    out.push_str(&prefix);
    let max_body = MAX_IMPORT_SUMMARY_BYTES.saturating_sub(1); // reserve trailing '\n'
    for (idx, item) in items.iter().enumerate() {
        let sep = if idx == 0 { "" } else { ", " };
        let needed = sep.len() + item.len();
        if out.len() + needed > max_body {
            let rem = items.len().saturating_sub(idx);
            let tail = format!(", +{rem}");
            if out.len() + tail.len() <= max_body {
                out.push_str(&tail);
            } else if out.len() + 3 <= max_body && idx > 0 {
                out.push_str("...");
            }
            break;
        }
        out.push_str(sep);
        out.push_str(item);
    }
    out.push('\n');
    Some(out)
}

fn extract_top_imports(src: &str, lang: LanguageId) -> Option<(usize, usize, Vec<String>)> {
    let mut start_ln: Option<usize> = None;
    let mut end_ln: usize = 0;
    let mut items: Vec<String> = Vec::new();
    let mut in_go_block = false;
    let mut in_py_paren = false;
    let mut in_block_comment = false;
    let mut seen_code = false;

    for (idx, raw) in src.lines().enumerate() {
        let ln = idx + 1;
        if ln > MAX_SCAN_LINES {
            break;
        }
        let t = raw.trim();
        if in_block_comment {
            if t.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if t.is_empty() || is_comment_or_header(t, lang) {
            continue;
        }
        if t.starts_with("/*") && !t.contains("*/") {
            in_block_comment = true;
            continue;
        }

        if lang == LanguageId::Go {
            if in_go_block {
                if t.starts_with(')') {
                    in_go_block = false;
                    end_ln = ln;
                    continue;
                }
                if let Some(pkg) = parse_go_import_spec(t) {
                    push_unique(&mut items, pkg);
                    end_ln = ln;
                }
                continue;
            }
            if t.starts_with("package ") {
                continue;
            }
            if t.starts_with("import (") || t == "import(" {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                if let Some(close_pos) = t.find(')') {
                    let inner = &t[t.find('(').unwrap_or(0) + 1..close_pos];
                    if let Some(pkg) = parse_go_import_spec(inner.trim()) {
                        push_unique(&mut items, pkg);
                    }
                } else {
                    in_go_block = true;
                }
                continue;
            }
            if let Some(rest) = t.strip_prefix("import ") {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                if let Some(pkg) = parse_go_import_spec(rest.trim()) {
                    push_unique(&mut items, pkg);
                }
                continue;
            }
        } else if lang == LanguageId::Rust {
            if t.starts_with("use ") || t.starts_with("pub use ") || t.starts_with("pub(crate) use ") {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                push_unique(&mut items, compact_rust_use(t));
                continue;
            }
            if start_ln.is_some() && (t.starts_with("mod ") || t.starts_with("#[")) {
                continue;
            }
        } else if lang == LanguageId::Python {
            if in_py_paren {
                end_ln = ln;
                if t.contains(')') {
                    in_py_paren = false;
                }
                continue;
            }
            if t.starts_with("from ") && t.contains(" import ") {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                if let Some(mod_name) = t.strip_prefix("from ").and_then(|r| r.split_whitespace().next()) {
                    push_unique(&mut items, mod_name.to_string());
                }
                if t.contains('(') && !t.contains(')') {
                    in_py_paren = true;
                }
                continue;
            }
            if let Some(rest) = t.strip_prefix("import ") {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                for part in rest.split(',') {
                    let name = part.split_whitespace().next().unwrap_or("").trim();
                    if !name.is_empty() {
                        push_unique(&mut items, name.to_string());
                    }
                }
                continue;
            }
        } else if matches!(lang, LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx) {
            if t.starts_with("import ") || (t.starts_with("import{") && t.contains("from")) {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                if let Some(spec) = extract_quoted_from(t) {
                    push_unique(&mut items, spec);
                }
                continue;
            }
            if start_ln.is_some() && !seen_code && (t.starts_with("from ") || t.ends_with(',') || t.starts_with('}')) {
                end_ln = ln;
                if let Some(spec) = extract_quoted_from(t) {
                    push_unique(&mut items, spec);
                }
                continue;
            }
        } else if lang == LanguageId::Php {
            if t.starts_with("<?php") || t.starts_with("declare(") || t.starts_with("namespace ") {
                continue;
            }
            if let Some(rest) = t.strip_prefix("use ") {
                let clean = rest.trim_end_matches(';').trim();
                let short = clean.rsplit('\\').next().unwrap_or(clean);
                start_ln.get_or_insert(ln);
                end_ln = ln;
                push_unique(&mut items, short.to_string());
                continue;
            }
        } else if matches!(lang, LanguageId::C | LanguageId::Cpp)
            && let Some(rest) = t.strip_prefix("#include")
        {
            let clean = rest.trim().trim_matches(|c| c == '"' || c == '<' || c == '>');
            if !clean.is_empty() {
                start_ln.get_or_insert(ln);
                end_ln = ln;
                push_unique(&mut items, clean.to_string());
            }
            continue;
        }

        if start_ln.is_some() {
            break;
        }
        if !matches!(lang, LanguageId::C | LanguageId::Cpp) {
            seen_code = true;
            break;
        }
    }

    let _ = seen_code;
    start_ln.map(|s| (s, end_ln, items))
}

fn is_comment_or_header(t: &str, lang: LanguageId) -> bool {
    t.starts_with("//")
        || t.starts_with('#') && !matches!(lang, LanguageId::C | LanguageId::Cpp)
        || t.starts_with("/*") && t.contains("*/")
        || t.starts_with('*')
        || (lang == LanguageId::Python && (t.starts_with("\"\"\"") || t.starts_with("'''")))
}

fn parse_go_import_spec(spec: &str) -> Option<String> {
    let q_start = spec.find('"')?;
    let rest = &spec[q_start + 1..];
    let q_end = rest.find('"')?;
    let path = &rest[..q_end];
    if path.is_empty() { None } else { Some(path.to_string()) }
}

fn compact_rust_use(line: &str) -> String {
    let rest = line
        .strip_prefix("pub(crate) use ")
        .or_else(|| line.strip_prefix("pub use "))
        .or_else(|| line.strip_prefix("use "))
        .unwrap_or(line)
        .trim_end_matches(';')
        .trim();
    if let Some(idx) = rest.find("::{") {
        rest[..idx].to_string()
    } else {
        rest.to_string()
    }
}

fn extract_quoted_from(line: &str) -> Option<String> {
    let after = line.rsplit("from").next().unwrap_or(line);
    for q in ['"', '\''] {
        if let Some(s) = after.find(q) {
            let r = &after[s + 1..];
            if let Some(e) = r.find(q) {
                return Some(r[..e].to_string());
            }
        }
    }
    None
}

fn push_unique(items: &mut Vec<String>, val: String) {
    if !val.is_empty() && !items.iter().any(|existing| existing == &val) {
        items.push(val);
    }
}
