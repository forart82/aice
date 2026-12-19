use std::path::Path;

use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId, SymbolKind, SymbolNode};

use crate::types::split_lines_keep;

pub(crate) fn short_file_label(path: &Path) -> String {
    let comps: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if comps.len() >= 2 && path.is_absolute() {
        format!("{}/{}", comps[comps.len() - 2], comps[comps.len() - 1])
    } else if !comps.is_empty() {
        comps.join("/")
    } else {
        path.display().to_string()
    }
}

fn render_ambiguous_preview(
    lines: &[String],
    s: usize,
    e: usize,
    before: usize,
    after: usize,
    offset: usize,
    anchor: Option<usize>,
) -> String {
    let cs = s.saturating_sub(before);
    let ce = (e + after).min(s + before + after + 4).min(lines.len());
    let mut parts = Vec::new();
    if let Some(anc) = anchor
        && anc < cs
    {
        parts.push(format!("{}│ {}", anc + offset, lines[anc]));
        if anc + 1 < cs {
            parts.push("...".to_string());
        }
    }
    for (i, l) in lines[cs..ce].iter().enumerate() {
        parts.push(format!("{}│ {l}", cs + i + offset));
    }
    parts.join("\n")
}

fn raw_window(lines: &[String], s: usize, e: usize, before: usize, after: usize) -> &[String] {
    let cs = s.saturating_sub(before);
    let ce = (e + after).min(s + before + after + 4).min(lines.len());
    &lines[cs..ce]
}

fn find_distinguishing_anchors(matches: &[(usize, usize)], lines: &[String], before: usize) -> Vec<Option<usize>> {
    let shown: Vec<(usize, usize)> = matches.iter().take(4).copied().collect();
    let mut anchors = vec![None; shown.len()];
    if shown.len() < 2 {
        return anchors;
    }
    for back in (before + 1)..=16 {
        let mut cands: Vec<Option<usize>> = Vec::with_capacity(shown.len());
        for &(s, _) in &shown {
            cands.push(s.checked_sub(back).filter(|&i| !lines[i].trim().is_empty()));
        }
        let first = cands[0].map(|i| lines[i].trim());
        if cands.iter().skip(1).any(|c| c.map(|i| lines[i].trim()) != first) {
            anchors = cands;
            break;
        }
    }
    anchors
}

fn sym_kind_short(k: SymbolKind) -> &'static str {
    match k {
        SymbolKind::Function => "fn",
        SymbolKind::Method => "method",
        SymbolKind::Class => "class",
        SymbolKind::Struct => "struct",
        SymbolKind::Enum => "enum",
        SymbolKind::Trait => "trait",
        SymbolKind::Interface => "interface",
        SymbolKind::Module => "mod",
        _ => "sym",
    }
}

fn enclosing_symbol(syms: &[SymbolNode], line: usize) -> Option<&SymbolNode> {
    syms.iter().filter(|s| s.start_line <= line && line <= s.end_line)
        .min_by_key(|s| s.end_line.saturating_sub(s.start_line))
}

fn find_statement_header(lines: &[String], s: usize) -> Option<String> {
    let start = s.saturating_sub(12);
    for idx in (start..=s).rev() {
        let t = lines.get(idx)?.trim();
        if let Some(rest) = t.strip_prefix("--").map(str::trim_start)
            && let Some(name) = rest.strip_prefix("name:").map(str::trim)
            && !name.is_empty()
        {
            return Some(format!("-- name: {}", name.split_whitespace().next().unwrap_or(name)));
        }
        let up = t.to_ascii_uppercase();
        if up.starts_with("CREATE ") {
            let hdr: String = t.chars().take(48).collect();
            return Some(hdr.trim_end_matches(';').trim().to_string());
        }
    }
    None
}

fn extract_ast_symbols(lang: LanguageId, full_src: &str) -> Vec<SymbolNode> {
    let reg = EngineRegistry::new();
    let Some(adapter) = reg.adapter(lang) else { return Vec::new(); };
    let Ok(tree) = adapter.parse_cst(full_src) else { return Vec::new(); };
    adapter.extract_symbols(&tree, full_src)
}

pub(crate) fn format_ambiguous(matches: &[(usize, usize)], lines: &[String], offset: usize, path: &Path) -> String {
    format_ambiguous_with_ast(matches, lines, offset, path, LanguageId::PlainText, None)
}

pub(crate) fn format_ambiguous_with_ast(
    matches: &[(usize, usize)], lines: &[String], offset: usize, path: &Path, lang: LanguageId, full_src: Option<&str>,
) -> String {
    let label = short_file_label(path);
    let owned_src;
    let src_ref = match full_src { Some(s) => s, None => { owned_src = lines.join("\n"); &owned_src } };
    let syms = extract_ast_symbols(lang, src_ref);
    let mut cands = Vec::with_capacity(matches.len().min(5));
    let mut first_sym: Option<&str> = None;
    for &(s, _) in matches.iter().take(5) {
        let ln = s + offset;
        if let Some(sym) = enclosing_symbol(&syms, ln) {
            first_sym.get_or_insert(sym.qualified_name.as_str());
            cands.push(format!("L{ln} ({} {})", sym_kind_short(sym.kind), sym.qualified_name));
        } else if let Some(hdr) = find_statement_header(lines, s) {
            cands.push(format!("L{ln} ({hdr})"));
        } else {
            cands.push(format!("L{ln}"));
        }
    }
    let more = if matches.len() > 5 { format!(" (+{} more)", matches.len() - 5) } else { String::new() };
    let mut out = format!("Ambiguous hunk matched {} locations in '{label}': {}{more}\n", matches.len(), cands.join(", "));
    let (mut before, mut after) = (2usize, 2usize);
    if matches.len() >= 2 && raw_window(lines, matches[0].0, matches[0].1, before, after) == raw_window(lines, matches[1].0, matches[1].1, before, after) {
        before = 4;
        after = 4;
    }
    let anchors = if matches.len() >= 2 && raw_window(lines, matches[0].0, matches[0].1, before, after) == raw_window(lines, matches[1].0, matches[1].1, before, after) {
        find_distinguishing_anchors(matches, lines, before)
    } else {
        vec![None; matches.len().min(4)]
    };
    for (idx, &(s, e)) in matches.iter().take(4).enumerate() {
        let preview = render_ambiguous_preview(lines, s, e, before, after, offset, anchors[idx]);
        let sym_tag = enclosing_symbol(&syms, s + offset)
            .map(|sym| format!(" ({} {})", sym_kind_short(sym.kind), sym.qualified_name))
            .unwrap_or_default();
        out.push_str(&format!("Match #{} [L{}-L{}]{sym_tag}:\n{preview}\n", idx + 1, s + offset, (e + offset).saturating_sub(1)));
    }
    if let Some(sym) = first_sym {
        out.push_str(&format!("Hint: add 1-2 surrounding lines in <<< ... ===, or target {label}:<symbol> (e.g. {label}:{sym}) or {label}:Lstart-Lend.\n"));
    } else {
        out.push_str(&format!("Hint: add 1-2 surrounding lines in <<< ... ===, or target {label}:Lstart-Lend.\n"));
    }
    out
}

pub(crate) fn try_multiline_inline_match(
    scope_lines: &[String], search_lines: &[String], repl_lines: &[String],
    offset: usize, path: &Path, lang: LanguageId, full_src: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    if search_lines.len() < 2 { return Ok(None); }
    let (scope_lf, needle) = (scope_lines.join("\n"), search_lines.join("\n"));
    if needle.trim().is_empty() { return Ok(None); }
    let hits: Vec<usize> = scope_lf.match_indices(&needle).map(|(pos, _)| pos).collect();
    if hits.is_empty() { return Ok(None); }
    if hits.len() > 1 {
        let spans: Vec<(usize, usize)> = hits.iter().map(|&pos| {
            let start_ln = scope_lf[..pos].bytes().filter(|&b| b == b'\n').count();
            let end_ln = (start_ln + search_lines.len()).min(scope_lines.len());
            (start_ln, end_ln.max(start_ln + 1))
        }).collect();
        return Err(format_ambiguous_with_ast(&spans, scope_lines, offset, path, lang, full_src));
    }
    let pos = hits[0];
    let repl_lf = repl_lines.join("\n");
    let mut next = String::with_capacity(scope_lf.len() - needle.len() + repl_lf.len());
    next.push_str(&scope_lf[..pos]);
    next.push_str(&repl_lf);
    next.push_str(&scope_lf[pos + needle.len()..]);
    let (new_lines, _) = split_lines_keep(&next);
    Ok(Some(new_lines))
}

pub(crate) fn disambiguate_by_hint(
    hits: &[(usize, usize)],
    hint_line: Option<usize>,
    orig_lines: &[Option<usize>],
) -> Option<(usize, usize)> {
    if hits.len() == 1 {
        return Some(hits[0]);
    }
    let hl = hint_line?;
    let mut matched = hits
        .iter()
        .copied()
        .filter(|&(s, _)| orig_lines.get(s).copied().flatten() == Some(hl));
    let first = matched.next()?;
    matched.next().is_none().then_some(first)
}

pub(crate) fn leading_ws(line: &str) -> &str {
    let idx = line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
    &line[..idx]
}

pub(crate) fn splice_inline_span(line: &str, start: usize, end: usize, repl: &[String], eol: &str) -> Vec<String> {
    let indent = leading_ws(line);
    let mut joined = repl.join(eol);
    if repl.len() > 1 {
        joined = repl
            .iter()
            .enumerate()
            .map(|(k, l)| if k == 0 || l.trim().is_empty() { l.clone() } else { format!("{indent}{l}") })
            .collect::<Vec<_>>()
            .join(eol);
    }
    let new_line = format!("{}{}{}", &line[..start], joined, &line[end..]);
    split_lines_keep(&new_line).0
}

fn collapse_ws_with_spans(line: &str) -> (String, Vec<(usize, usize)>) {
    let mut norm = String::with_capacity(line.len());
    let mut spans = Vec::with_capacity(line.len());
    let mut chars = line.char_indices().peekable();
    while chars.peek().is_some_and(|&(_, ch)| ch.is_whitespace()) {
        chars.next();
    }
    while let Some((byte_idx, ch)) = chars.next() {
        if ch.is_whitespace() {
            let ws_start = byte_idx;
            let mut ws_end = byte_idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if !next_ch.is_whitespace() {
                    break;
                }
                ws_end = next_idx + next_ch.len_utf8();
                chars.next();
            }
            if chars.peek().is_some() {
                norm.push(' ');
                spans.push((ws_start, ws_end));
            }
        } else {
            let len = ch.len_utf8();
            norm.push(ch);
            for k in 0..len {
                spans.push((byte_idx + k, byte_idx + k + 1));
            }
        }
    }
    (norm, spans)
}

pub(crate) fn find_inline_collapse_ws_hits(
    scope_lines: &[String],
    needle_col: &str,
) -> Vec<(usize, usize, usize)> {
    let mut hits = Vec::new();
    if needle_col.is_empty() {
        return hits;
    }
    for (i, line) in scope_lines.iter().enumerate() {
        let (norm, spans) = collapse_ws_with_spans(line);
        let mut pos = 0;
        while let Some(rel) = norm[pos..].find(needle_col) {
            let ns = pos + rel;
            let ne = ns + needle_col.len();
            if ns < spans.len() && ne > ns && ne <= spans.len() {
                hits.push((i, spans[ns].0, spans[ne - 1].1));
            }
            pos = ne;
        }
    }
    hits
}
