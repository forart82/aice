use crate::lexer_util::is_rust_lifetime_tick;
use crate::schema::{IdiomSet, ProjectIdiomDefinition};
use crate::template::render_template;

const MAX_EXPAND_PASSES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandResult {
    pub text: String,
    pub expanded_count: usize,
    pub expanded_idioms: Vec<String>,
}

/// Rule 4: Expand known `$idiom(...)` calls back to exact native target code before `SyntaxFirewall`.
/// Unknown `$ident` (such as PHP `$user` or `$this->render(...)`), arity mismatches, and
/// occurrences inside string literals or comments are left strictly untouched.
pub fn expand_idioms(src: &str, idioms: &IdiomSet, lang: Option<&str>) -> ExpandResult {
    if !idioms.enabled || idioms.idioms.is_empty() || !src.contains('$') {
        return ExpandResult { text: src.to_string(), expanded_count: 0, expanded_idioms: Vec::new() };
    }
    let mut current = src.to_string();
    let mut total_count = 0usize;
    let mut names = Vec::new();

    for _ in 0..MAX_EXPAND_PASSES {
        let (next, count, pass_names) = expand_once(&current, idioms, lang);
        if count == 0 {
            break;
        }
        total_count += count;
        for nm in pass_names {
            if !names.contains(&nm) {
                names.push(nm);
            }
        }
        current = next;
    }

    ExpandResult { text: current, expanded_count: total_count, expanded_idioms: names }
}

fn expand_once(src: &str, idioms: &IdiomSet, lang: Option<&str>) -> (String, usize, Vec<String>) {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut count = 0usize;
    let mut names = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        // Skip string/char literals verbatim, but never treat Rust lifetimes (`'a`/`'static`) as strings.
        if matches!(b, b'"' | b'`') || (b == b'\'' && !is_rust_lifetime_tick(src, i, lang)) {
            let end = skip_quoted(src, i, b);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        // Skip line comments `//` and `#` verbatim.
        if (b == b'/' && bytes.get(i + 1) == Some(&b'/'))
            || (b == b'#' && !bytes.get(i + 1).is_some_and(|n| *n == b'['))
        {
            let mut end = i;
            while end < bytes.len() && bytes[end] != b'\n' { end += 1; }
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        // Skip block comments `/* ... */` verbatim.
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let mut end = i + 2;
            while end + 1 < bytes.len() && !(bytes[end] == b'*' && bytes[end + 1] == b'/') { end += 1; }
            end = (end + 2).min(bytes.len());
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if b == b'$'
            && !is_prev_ident(bytes, i)
            && let Some((def, args, call_end)) = try_match_call(src, i, idioms, lang)
        {
            let line_start = src[..i].rfind('\n').map_or(0, |n| n + 1);
            let line_prefix = &src[line_start..i];
            let standalone_line = line_prefix.bytes().all(|c| c == b' ' || c == b'\t');
            let indent = if standalone_line { line_prefix } else { "" };
            let after_end = if standalone_line { strip_trailing_anchor(src, call_end) } else { call_end };
            let expanded = render_template(&def.native_template, &def.params, &args, indent);
            if standalone_line {
                // `line_prefix` was already pushed into `out`; trim it so `expanded` owns indentation.
                out.truncate(out.len() - line_prefix.len());
            }
            out.push_str(&expanded);
            count += 1;
            names.push(def.name.clone());
            i = after_end;
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, count, names)
}

fn is_prev_ident(bytes: &[u8], i: usize) -> bool {
    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn skip_quoted(src: &str, start: usize, q: u8) -> usize {
    let bytes = src.as_bytes();
    if matches!(q, b'"' | b'\'') && bytes.get(start + 1) == Some(&q) && bytes.get(start + 2) == Some(&q) {
        let mut i = start + 3;
        while i + 2 < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() { i += 2; continue; }
            if bytes[i] == q && bytes[i + 1] == q && bytes[i + 2] == q { return i + 3; }
            i += 1;
        }
        return bytes.len();
    }
    let mut i = start + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' && i + 1 < bytes.len() { i += 2; continue; }
        if c == q { return i + 1; }
        if c == b'\n' && q != b'`' { return i; }
        i += 1;
    }
    bytes.len()
}

fn try_match_call<'a>(
    src: &str,
    dollar_pos: usize,
    idioms: &'a IdiomSet,
    lang: Option<&str>,
) -> Option<(&'a ProjectIdiomDefinition, Vec<String>, usize)> {
    let bytes = src.as_bytes();
    let mut end = dollar_pos + 1;
    if !bytes.get(end).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    if bytes.get(end) != Some(&b'(') {
        return None;
    }
    let name = &src[dollar_pos..end];
    let def = idioms.idioms.iter().find(|d| d.name == name && d.matches_lang(lang))?;
    let (args, close_pos) = parse_call_args(src, end, lang)?;
    if args.len() != def.params.len() {
        return None;
    }
    Some((def, args, close_pos + 1))
}

fn parse_call_args(src: &str, lparen: usize, lang: Option<&str>) -> Option<(Vec<String>, usize)> {
    let bytes = src.as_bytes();
    let mut i = lparen + 1;
    let mut args = Vec::new();
    let mut arg_start = i;
    let (mut p, mut b, mut c) = (0usize, 0usize, 0usize);
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let ch = bytes[i];
        if let Some(q) = quote {
            if ch == b'\\' && i + 1 < bytes.len() { i += 2; continue; }
            if ch == q { quote = None; }
            i += 1;
            continue;
        }
        match ch {
            b'\'' if is_rust_lifetime_tick(src, i, lang) => {}
            b'"' | b'\'' | b'`' => quote = Some(ch),
            b'(' => p += 1,
            b')' => {
                if p == 0 && b == 0 && c == 0 {
                    let seg = src[arg_start..i].trim();
                    if !seg.is_empty() || !args.is_empty() {
                        args.push(seg.to_string());
                    }
                    return Some((args, i));
                }
                p = p.saturating_sub(1);
            }
            b'[' => b += 1,
            b']' => b = b.saturating_sub(1),
            b'{' => c += 1,
            b'}' => c = c.saturating_sub(1),
            b',' if p == 0 && b == 0 && c == 0 => {
                args.push(src[arg_start..i].trim().to_string());
                arg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Strips optional `# [Lstart-Lend]` or `# [Lline]` anchor comment copied after a standalone `$idiom(...)`.
fn strip_trailing_anchor(src: &str, after_call: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = after_call;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') { i += 1; }
    if let Some(rest) = src[i..].strip_prefix("# [L") {
        let line_len = rest.find(['\n', '\r']).unwrap_or(rest.len());
        let tail = rest[..line_len].trim_end();
        if let Some(inner) = tail.strip_suffix(']') {
            let valid = if let Some((a, b)) = inner.split_once("-L") {
                !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit())
            } else {
                !inner.is_empty() && inner.bytes().all(|c| c.is_ascii_digit())
            };
            if valid {
                return i + 4 + line_len;
            }
        }
    }
    after_call
}
