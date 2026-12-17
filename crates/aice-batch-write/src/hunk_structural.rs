use aice_lang_registry::LanguageId;

const MIN_IDENT_OR_LIT_TOKENS: usize = 2;
const MIN_STRUCTURAL_CHARS: usize = 12;

pub(crate) type LineSpan = (usize, usize);

#[derive(Clone, Debug)]
struct NormTok {
    text: String,
    start_line: usize,
    end_line: usize,
    is_ident_or_lit: bool,
}

fn has_slash_comments(lang: LanguageId) -> bool {
    use LanguageId as L;
    matches!(
        lang,
        L::Rust | L::TypeScript | L::Tsx | L::JavaScript | L::Go | L::C | L::Cpp
            | L::CSharp | L::Java | L::Kotlin | L::Dart | L::Php | L::Css | L::Prisma
            | L::Cypher | L::Json
    )
}

fn has_hash_comments(lang: LanguageId) -> bool {
    use LanguageId as L;
    matches!(lang, L::Python | L::Ruby | L::Bash | L::Yaml | L::Toml | L::GraphQl | L::Php)
}

fn has_dash_comments(lang: LanguageId) -> bool {
    use LanguageId as L;
    matches!(lang, L::AnsiSql | L::PostgreSql | L::MySql | L::Sqlite | L::TSql | L::DbMigration)
}

fn has_backtick_strings(lang: LanguageId) -> bool {
    use LanguageId as L;
    matches!(lang, L::JavaScript | L::TypeScript | L::Tsx | L::Go | L::Bash | L::MySql | L::Sqlite)
}

fn is_rust_char_lit(line: &str, i: usize) -> bool {
    let b = line.as_bytes();
    if b.get(i + 1) == Some(&b'\\') {
        let mut j = i + 2;
        while j < b.len() && j <= i + 12 {
            if b[j] == b'\'' { return true; }
            j += if b[j] == b'\\' { 2 } else { 1 };
        }
        return false;
    }
    line.get(i + 1..)
        .and_then(|s| s.chars().next())
        .is_some_and(|c| c != '\'' && b.get(i + 1 + c.len_utf8()) == Some(&b'\''))
}

fn scan_quoted(line: &str, start: usize, quote: u8, no_esc: bool) -> usize {
    let b = line.as_bytes();
    if matches!(quote, b'"' | b'\'') && b[start..].starts_with(&[quote, quote, quote]) {
        let mut i = start + 3;
        while i + 2 < b.len() {
            if b[i] == b'\\' { i += 2; continue; }
            if b[i] == quote && b[i + 1] == quote && b[i + 2] == quote { return i + 3; }
            i += 1;
        }
        return b.len();
    }
    let mut i = start + 1;
    while i < b.len() {
        if !no_esc && b[i] == b'\\' { i = (i + 2).min(b.len()); continue; }
        if b[i] == quote { return i + 1; }
        i += 1;
    }
    b.len()
}

fn scan_rust_raw_string(b: &[u8], start: usize) -> Option<usize> {
    if b.get(start) != Some(&b'r') { return None; }
    let mut i = start + 1;
    let mut hashes = 0usize;
    while i < b.len() && b[i] == b'#' { hashes += 1; i += 1; }
    if b.get(i) != Some(&b'"') { return None; }
    i += 1;
    while i < b.len() {
        if b[i] == b'"' {
            let end = i + 1 + hashes;
            if end <= b.len() && b[i + 1..end].iter().all(|&c| c == b'#') { return Some(end); }
        }
        i += 1;
    }
    Some(b.len())
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || c.is_alphabetic()
}

fn tokenize_lines(lines: &[String], lang: LanguageId) -> (Vec<NormTok>, Vec<bool>) {
    let (slash, hash, dash) = (has_slash_comments(lang), has_hash_comments(lang), has_dash_comments(lang));
    let markup = matches!(lang, LanguageId::Html | LanguageId::Xml | LanguageId::Twig);
    let mut out = Vec::new();
    let mut comment_only = vec![false; lines.len()];
    let mut in_block = false;

    for (line_idx, line) in lines.iter().enumerate() {
        let before = out.len();
        let trimmed = line.trim();
        let mut saw_comment = in_block;
        if trimmed.is_empty() { continue; }
        if markup
            && ((trimmed.starts_with("<!--") && trimmed.ends_with("-->"))
                || (lang == LanguageId::Twig && trimmed.starts_with("{#") && trimmed.ends_with("#}")))
        {
            comment_only[line_idx] = true;
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0usize;
        while i < b.len() {
            if in_block {
                saw_comment = true;
                if i + 1 < b.len() && b[i] == b'*' && b[i + 1] == b'/' { in_block = false; i += 2; } else { i += 1; }
                continue;
            }
            if b[i].is_ascii_whitespace() { i += 1; continue; }
            if slash && i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' { saw_comment = true; break; }
            if slash && i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' { saw_comment = true; in_block = true; i += 2; continue; }
            if hash && b[i] == b'#' && !(lang == LanguageId::Php && b.get(i + 1) == Some(&b'[')) { saw_comment = true; break; }
            if dash && i + 1 < b.len() && b[i] == b'-' && b[i + 1] == b'-' { saw_comment = true; break; }
            if lang == LanguageId::Rust && let Some(end) = scan_rust_raw_string(b, i) {
                out.push(NormTok { text: line[i..end].to_string(), start_line: line_idx, end_line: line_idx, is_ident_or_lit: true });
                i = end;
                continue;
            }
            if b[i] == b'"'
                || (b[i] == b'\'' && (lang != LanguageId::Rust || is_rust_char_lit(line, i)))
                || (b[i] == b'`' && has_backtick_strings(lang))
            {
                let end = scan_quoted(line, i, b[i], lang == LanguageId::Go && b[i] == b'`');
                out.push(NormTok { text: line[i..end].to_string(), start_line: line_idx, end_line: line_idx, is_ident_or_lit: true });
                i = end;
                continue;
            }
            let ch = line[i..].chars().next().unwrap();
            if is_ident_char(ch) {
                let start = i;
                i += ch.len_utf8();
                while i < b.len() {
                    let c2 = line[i..].chars().next().unwrap();
                    if is_ident_char(c2) { i += c2.len_utf8(); } else { break; }
                }
                out.push(NormTok { text: line[start..i].to_string(), start_line: line_idx, end_line: line_idx, is_ident_or_lit: true });
            } else {
                let end = i + ch.len_utf8();
                out.push(NormTok { text: line[i..end].to_string(), start_line: line_idx, end_line: line_idx, is_ident_or_lit: false });
                i = end;
            }
        }
        if out.len() == before && saw_comment { comment_only[line_idx] = true; }
    }
    (out, comment_only)
}

fn find_matching_delim(toks: &[NormTok], open_idx: usize, open: &str, close: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        if t.text == open { depth += 1; } else if t.text == close {
            depth -= 1;
            if depth == 0 { return Some(idx); }
        }
    }
    None
}

fn is_grouping_paren_prefix(toks: &[NormTok], open_idx: usize) -> bool {
    if open_idx == 0 { return true; }
    let prev = &toks[open_idx - 1];
    if !prev.is_ident_or_lit { return !matches!(prev.text.as_str(), ")" | "]"); }
    matches!(
        prev.text.as_str(),
        "if" | "elif" | "while" | "return" | "ret" | "assert" | "not" | "and" | "or"
            | "in" | "is" | "yield" | "await" | "throw" | "case" | "match" | "else"
            | "when" | "unless" | "until" | "for" | "catch" | "switch"
    )
}

fn normalize_tokens(raw: &[NormTok], drop_grouping_parens: bool) -> Vec<NormTok> {
    let n = raw.len();
    let mut drop_mask = vec![false; n];
    for i in 0..n {
        if raw[i].text == "," && raw.get(i + 1).is_some_and(|nx| matches!(nx.text.as_str(), ")" | "]" | "}")) {
            drop_mask[i] = true;
        }
        if raw[i].text == "{" && i > 0 {
            let is_closure = raw[i - 1].text == "|" || (i >= 2 && raw[i - 2].text == "=" && raw[i - 1].text == ">");
            if is_closure
                && let Some(close_idx) = find_matching_delim(raw, i, "{", "}")
                && close_idx > i + 1
                && !raw[i + 1..close_idx].iter().any(|t| t.text == ";")
            {
                drop_mask[i] = true;
                drop_mask[close_idx] = true;
            }
        }
        if drop_grouping_parens
            && raw[i].text == "("
            && is_grouping_paren_prefix(raw, i)
            && let Some(close_idx) = find_matching_delim(raw, i, "(", ")")
            && close_idx > i + 1
        {
            drop_mask[i] = true;
            drop_mask[close_idx] = true;
        }
    }
    let mut kept: Vec<NormTok> = Vec::with_capacity(n);
    let mut pending_start: Option<usize> = None;
    for (i, tok) in raw.iter().enumerate() {
        if drop_mask[i] {
            if matches!(tok.text.as_str(), "{" | "(") {
                pending_start = Some(pending_start.map_or(tok.start_line, |p| p.min(tok.start_line)));
            } else if let Some(last) = kept.last_mut() {
                last.end_line = last.end_line.max(tok.end_line);
            }
            continue;
        }
        let mut t = tok.clone();
        if let Some(ps) = pending_start.take() { t.start_line = t.start_line.min(ps); }
        kept.push(t);
    }
    kept
}

fn passes_nontriviality_floor(search_toks: &[NormTok]) -> bool {
    let ident_lits = search_toks.iter().filter(|t| t.is_ident_or_lit).count();
    let chars: usize = search_toks.iter().map(|t| t.text.len()).sum();
    ident_lits >= MIN_IDENT_OR_LIT_TOKENS && chars >= MIN_STRUCTURAL_CHARS
}

fn find_aligned_spans(
    scope_toks: &[NormTok],
    search_toks: &[NormTok],
    scope_comment_only: &[bool],
    search_starts_with_comment: bool,
) -> Vec<LineSpan> {
    let m = search_toks.len();
    if m == 0 || scope_toks.len() < m { return Vec::new(); }
    let mut hits = Vec::new();
    for p in 0..=scope_toks.len() - m {
        if !(0..m).all(|k| scope_toks[p + k].text == search_toks[k].text) { continue; }
        let mut s_line = scope_toks[p].start_line;
        let e_line = scope_toks[p + m - 1].end_line;
        if p > 0 && scope_toks[p - 1].end_line >= s_line { continue; }
        if p + m < scope_toks.len() && scope_toks[p + m].start_line <= e_line { continue; }
        if search_starts_with_comment {
            while s_line > 0 && scope_comment_only[s_line - 1] { s_line -= 1; }
        }
        let span = (s_line, e_line + 1);
        if hits.last() != Some(&span) { hits.push(span); }
    }
    hits
}

/// Tier 8 structural-equivalence matcher (runs ONLY after Tiers 1-7 find 0 matches).
/// Returns `Ok(Some((start, end)))` on a unique aligned match, `Err(hits)` on ambiguity (`>= 2`),
/// or `Ok(None)` when refused by the non-triviality floor or 0 spans match.
pub(crate) fn find_structural_match(
    scope_lines: &[String],
    search_lines: &[String],
    lang: LanguageId,
) -> Result<Option<LineSpan>, Vec<LineSpan>> {
    let (raw_search, search_comment_only) = tokenize_lines(search_lines, lang);
    let stage_a_search = normalize_tokens(&raw_search, false);
    if !passes_nontriviality_floor(&stage_a_search) { return Ok(None); }
    let starts_with_comment = search_comment_only.first().copied().unwrap_or(false);
    let (raw_scope, scope_comment_only) = tokenize_lines(scope_lines, lang);

    for drop_parens in [false, true] {
        let s_toks = if drop_parens { normalize_tokens(&raw_search, true) } else { stage_a_search.clone() };
        if drop_parens && !passes_nontriviality_floor(&s_toks) { return Ok(None); }
        let scope_toks = normalize_tokens(&raw_scope, drop_parens);
        let hits = find_aligned_spans(&scope_toks, &s_toks, &scope_comment_only, starts_with_comment);
        if hits.len() > 1 { return Err(hits); }
        if let Some(&span) = hits.first() { return Ok(Some(span)); }
    }
    Ok(None)
}
