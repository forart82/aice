use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::hunk::HunkBlock;
use crate::hunk_diag::{
    disambiguate_by_hint, find_inline_collapse_ws_hits, format_ambiguous, format_no_match,
    leading_ws, splice_inline_span, try_multiline_inline_match,
};
use crate::types::{join_lines_keep, split_lines_keep};

#[derive(Clone, Copy)]
pub struct EnclosingContext<'a> {
    pub full_before: &'a str,
    pub full_after: &'a str,
    pub orig_disk: Option<&'a str>,
}

impl<'a> EnclosingContext<'a> {
    pub fn full_file(orig_disk: Option<&'a str>) -> Self {
        Self { full_before: "", full_after: "", orig_disk }
    }
}

struct HunkEnv<'a> {
    path: &'a Path,
    lang: LanguageId,
    eol: &'a str,
    offset: usize,
    ctx: &'a EnclosingContext<'a>,
    has_bom: bool,
}

pub fn slice_enclosing(
    lines: &[String],
    start: usize,
    end: usize,
    trailing_nl: bool,
    eol: &str,
) -> (String, String, String) {
    let scope = lines[start - 1..end].join(eol);
    let full_before = if start > 1 {
        format!("{}{eol}", lines[..start - 1].join(eol))
    } else {
        String::new()
    };
    let mut full_after = if end < lines.len() {
        format!("{eol}{}", lines[end..].join(eol))
    } else {
        String::new()
    };
    if trailing_nl {
        full_after.push_str(eol);
    }
    (scope, full_before, full_after)
}

fn trim_blank_edges(lines: &[String]) -> Vec<String> {
    let mut s = 0;
    while s < lines.len() && lines[s].trim().is_empty() { s += 1; }
    let mut e = lines.len();
    while e > s && lines[e - 1].trim().is_empty() { e -= 1; }
    lines[s..e].to_vec()
}

fn min_indent<'a>(lines: impl IntoIterator<Item = &'a str>) -> &'a str {
    let mut best: Option<&'a str> = None;
    for l in lines {
        if !l.trim().is_empty() {
            let ws = leading_ws(l);
            if best.is_none_or(|b| ws.len() < b.len()) { best = Some(ws); }
        }
    }
    best.unwrap_or("")
}

fn adapt_repl_indent(repl: &[String], scope_slice: &[String], search_lines: &[String], exact: bool) -> Vec<String> {
    let scope_base = min_indent(scope_slice.iter().map(String::as_str));
    let search_base = min_indent(search_lines.iter().map(String::as_str));
    if exact || scope_base == search_base {
        return repl.to_vec();
    }
    let strip_len = min_indent(repl.iter().map(String::as_str)).len();
    repl.iter().map(|l| {
        if l.trim().is_empty() { String::new() }
        else {
            let tail = l.get(strip_len.min(leading_ws(l).len())..).unwrap_or(l.trim_start());
            format!("{scope_base}{tail}")
        }
    }).collect()
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn replace_span(
    lines: &[String],
    orig_lines: &[Option<usize>],
    start: usize,
    end: usize,
    repl: Vec<String>,
) -> (Vec<String>, Vec<Option<usize>>) {
    let repl_len = repl.len();
    let mut out = Vec::with_capacity(lines.len() - (end - start) + repl_len);
    out.extend_from_slice(&lines[..start]);
    out.extend(repl);
    out.extend_from_slice(&lines[end..]);
    let mut next_orig = Vec::with_capacity(out.len());
    next_orig.extend_from_slice(&orig_lines[..start]);
    next_orig.resize(start + repl_len, None);
    next_orig.extend_from_slice(&orig_lines[end..]);
    (out, next_orig)
}

fn passes_firewall(next_lines: &[String], trailing_nl: bool, env: &HunkEnv<'_>) -> bool {
    let candidate = join_lines_keep(next_lines, trailing_nl, env.eol);
    let bom = if env.has_bom && env.ctx.full_before.is_empty() { "\u{FEFF}" } else { "" };
    let full_candidate = format!("{bom}{}{}{}", env.ctx.full_before, candidate, env.ctx.full_after);
    matches!(
        DefaultSyntaxFirewall.verify_incremental(env.ctx.orig_disk, &full_candidate, env.path, env.lang),
        FirewallVerdict::Valid
    )
}

fn resolve_span_hits(
    hits: &[(usize, usize)],
    hint: Option<usize>,
    scope_lines: &[String],
    orig_lines: &[Option<usize>],
    env: &HunkEnv<'_>,
) -> Result<Option<(usize, usize)>, String> {
    if hits.is_empty() { return Ok(None); }
    disambiguate_by_hint(hits, hint, orig_lines)
        .map(Some)
        .ok_or_else(|| format_ambiguous(hits, scope_lines, env.offset, env.path))
}

fn apply_single_hunk(
    scope_lines: Vec<String>,
    orig_lines: Vec<Option<usize>>,
    trailing_nl: bool,
    hunk: &HunkBlock,
    env: &HunkEnv<'_>,
) -> Result<(Vec<String>, Vec<Option<usize>>), String> {
    let (path, eol, offset) = (env.path, env.eol, env.offset);
    let clean_search = hunk.search.strip_prefix('\u{FEFF}').unwrap_or(&hunk.search);
    let (raw_search, _) = split_lines_keep(clean_search);
    let search = trim_blank_edges(&raw_search);
    if search.is_empty() {
        return Err("Empty hunk search block".into());
    }
    let (repl, _) = split_lines_keep(&hunk.replace);
    let m = search.len();
    if scope_lines.len() >= m {
        let hits: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| scope_lines[i..i + m] == search[..])
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&hits, hunk.hint_line, &scope_lines, &orig_lines, env)? {
            let adapted = adapt_repl_indent(&repl, &scope_lines[s..e], &search, true);
            return Ok(replace_span(&scope_lines, &orig_lines, s, e, adapted));
        }
    }
    if m == 1 {
        let needle = search[0].trim();
        let mut inline_hits = Vec::new();
        for (i, line) in scope_lines.iter().enumerate() {
            let mut start = leading_ws(line).len();
            while let Some(pos) = line[start..].find(needle) {
                let abs = start + pos;
                inline_hits.push((i, abs));
                start = abs + needle.len().max(1);
            }
        }
        if !inline_hits.is_empty() {
            let Some((i, pos)) = disambiguate_by_hint(&inline_hits, hunk.hint_line, &orig_lines) else {
                let spans: Vec<(usize, usize)> = inline_hits.iter().map(|&(i, _)| (i, i + 1)).collect();
                return Err(format_ambiguous(&spans, &scope_lines, offset, path));
            };
            let line = &scope_lines[i];
            let is_whole_line = pos == leading_ws(line).len() && pos + needle.len() == line.trim_end().len();
            if !is_whole_line {
                let new_lines = splice_inline_span(line, pos, pos + needle.len(), &repl, eol);
                return Ok(replace_span(&scope_lines, &orig_lines, i, i + 1, new_lines));
            }
        }
    }
    if scope_lines.len() >= m {
        let s_base = min_indent(search.iter().map(String::as_str)).len();
        let s_norm: Vec<&str> = search.iter().map(|l| l.get(s_base.min(leading_ws(l).len())..).unwrap_or(l).trim_end()).collect();
        let hits: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| {
                let c_base = min_indent(scope_lines[i..i + m].iter().map(String::as_str)).len();
                (0..m).all(|k| {
                    let c = &scope_lines[i + k];
                    (search[k].trim().is_empty() == c.trim().is_empty())
                        && c.get(c_base.min(leading_ws(c).len())..).unwrap_or(c).trim_end() == s_norm[k]
                })
            })
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&hits, hunk.hint_line, &scope_lines, &orig_lines, env)? {
            let adapted = adapt_repl_indent(&repl, &scope_lines[s..e], &search, false);
            return Ok(replace_span(&scope_lines, &orig_lines, s, e, adapted));
        }
        let t4: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| (0..m).all(|k| scope_lines[i + k].trim() == search[k].trim()))
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&t4, hunk.hint_line, &scope_lines, &orig_lines, env)? {
            let adapted = adapt_repl_indent(&repl, &scope_lines[s..e], &search, false);
            return Ok(replace_span(&scope_lines, &orig_lines, s, e, adapted));
        }
    }
    let s_nb: Vec<&str> = search.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if s_nb.len() > 1 {
        let mut t5 = Vec::new();
        for i in 0..scope_lines.len() {
            if scope_lines[i].trim() != s_nb[0] { continue; }
            let (mut k, mut j) = (0, i);
            while j < scope_lines.len() && k < s_nb.len() {
                if scope_lines[j].trim().is_empty() { j += 1; continue; }
                if scope_lines[j].trim() != s_nb[k] { break; }
                k += 1; j += 1;
            }
            if k == s_nb.len() { t5.push((i, j)); }
        }
        if let Some((s, e)) = resolve_span_hits(&t5, hunk.hint_line, &scope_lines, &orig_lines, env)? {
            let adapted = adapt_repl_indent(&repl, &scope_lines[s..e], &search, false);
            return Ok(replace_span(&scope_lines, &orig_lines, s, e, adapted));
        }
    }
    if let Some(inline_next) = try_multiline_inline_match(&scope_lines, &search, &repl, offset, path)? {
        let next_orig = vec![None; inline_next.len()];
        return Ok((inline_next, next_orig));
    }
    if scope_lines.len() >= m {
        let s_col: Vec<String> = search.iter().map(|l| collapse_ws(l)).collect();
        let t6: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| (0..m).all(|k| collapse_ws(&scope_lines[i + k]) == s_col[k]))
            .map(|i| (i, i + m))
            .collect();
        if t6.len() > 1 { return Err(format_ambiguous(&t6, &scope_lines, offset, path)); }
        if let Some(&(s, e)) = t6.first() {
            let adapted = adapt_repl_indent(&repl, &scope_lines[s..e], &search, false);
            let (next_lines, next_orig) = replace_span(&scope_lines, &orig_lines, s, e, adapted);
            if passes_firewall(&next_lines, trailing_nl, env) {
                return Ok((next_lines, next_orig));
            }
        }
    }
    if m == 1 {
        let needle_col = collapse_ws(&search[0]);
        let hits = if needle_col.contains(' ') { find_inline_collapse_ws_hits(&scope_lines, &needle_col) } else { Vec::new() };
        if hits.len() > 1 {
            let spans: Vec<(usize, usize)> = hits.iter().map(|&(i, _, _)| (i, i + 1)).collect();
            return Err(format_ambiguous(&spans, &scope_lines, offset, path));
        }
        if let Some(&(i, orig_s, orig_e)) = hits.first() {
            let line = &scope_lines[i];
            let is_whole = orig_s == line.len() - line.trim_start().len() && orig_e == line.trim_end().len();
            if !is_whole {
                let new_lines = splice_inline_span(line, orig_s, orig_e, &repl, eol);
                let (next_lines, next_orig) = replace_span(&scope_lines, &orig_lines, i, i + 1, new_lines);
                if passes_firewall(&next_lines, trailing_nl, env) { return Ok((next_lines, next_orig)); }
            }
        }
    }
    Err(format_no_match(&search, &scope_lines, offset, path))
}

pub fn apply_hunk_blocks(
    scope_src: &str,
    hunks: &[HunkBlock],
    path: &Path,
    lang: LanguageId,
    eol: &str,
    scope_line_offset: usize,
    ctx: &EnclosingContext<'_>,
) -> Result<String, String> {
    let has_bom = scope_src.starts_with('\u{FEFF}');
    let clean_scope = scope_src.strip_prefix('\u{FEFF}').unwrap_or(scope_src);
    let env = HunkEnv { path, lang, eol, offset: scope_line_offset, ctx, has_bom };
    let (mut lines, trailing_nl) = split_lines_keep(clean_scope);
    let mut orig_lines: Vec<Option<usize>> = (0..lines.len()).map(|i| Some(i + scope_line_offset)).collect();
    for h in hunks {
        (lines, orig_lines) = apply_single_hunk(lines, orig_lines, trailing_nl, h, &env)?;
    }
    let mut out = join_lines_keep(&lines, trailing_nl, eol);
    if has_bom && !out.is_empty() && !out.starts_with('\u{FEFF}') {
        out.insert(0, '\u{FEFF}');
    }
    Ok(out)
}
