use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::diagnostics::format_firewall_diagnostics;
use crate::hunk::HunkBlock;
pub use crate::hunk_adapt::slice_enclosing;
use crate::hunk_adapt::{
    adapt_repl_indent, collapse_ws, is_delimited_inline_hit, min_indent, replace_span,
    split_hunk_lines, trim_symmetric_blank_edges,
};
use crate::hunk_diag::{
    disambiguate_by_hint, find_inline_collapse_ws_hits, format_ambiguous_with_ast, leading_ws,
    splice_inline_span, try_multiline_inline_match,
};
use crate::hunk_ir::find_ir_match;
use crate::hunk_mismatch::format_no_match;
use crate::hunk_structural::find_structural_match;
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

pub(crate) struct HunkEnv<'a> {
    pub(crate) path: &'a Path,
    pub(crate) lang: LanguageId,
    pub(crate) eol: &'a str,
    pub(crate) offset: usize,
    pub(crate) ctx: &'a EnclosingContext<'a>,
    pub(crate) has_bom: bool,
}

pub(crate) fn check_firewall(
    next_lines: &[String],
    trailing_nl: bool,
    env: &HunkEnv<'_>,
) -> Result<(), (String, Vec<aice_lang_registry::FirewallDiagnostic>)> {
    let candidate = join_lines_keep(next_lines, trailing_nl, env.eol);
    let bom = if env.has_bom && env.ctx.full_before.is_empty() { "\u{FEFF}" } else { "" };
    let full_candidate = format!("{bom}{}{}{}", env.ctx.full_before, candidate, env.ctx.full_after);
    match DefaultSyntaxFirewall.verify_incremental(env.ctx.orig_disk, &full_candidate, env.path, env.lang) {
        FirewallVerdict::Valid => Ok(()),
        FirewallVerdict::Invalid { diagnostics } => Err((full_candidate, diagnostics)),
    }
}

fn err_ambiguous(hits: &[(usize, usize)], scope_lines: &[String], env: &HunkEnv<'_>) -> String {
    format_ambiguous_with_ast(hits, scope_lines, env.offset, env.path, env.lang, env.ctx.orig_disk)
}

fn resolve_span_hits(
    hits: &[(usize, usize)], hint: Option<usize>, scope_lines: &[String],
    orig_lines: &[Option<usize>], env: &HunkEnv<'_>,
) -> Result<Option<(usize, usize)>, String> {
    if hits.is_empty() { return Ok(None); }
    disambiguate_by_hint(hits, hint, orig_lines)
        .map(Some)
        .ok_or_else(|| err_ambiguous(hits, scope_lines, env))
}

pub(crate) type HunkMatchLines = (Vec<String>, Vec<Option<usize>>);

fn try_apply_search(
    scope_lines: &[String],
    orig_lines: &[Option<usize>],
    trailing_nl: bool,
    search: &[String],
    repl: &[String],
    hint_line: Option<usize>,
    env: &HunkEnv<'_>,
) -> Result<Option<HunkMatchLines>, String> {
    let (path, eol, offset) = (env.path, env.eol, env.offset);
    let m = search.len();
    if scope_lines.len() >= m {
        let hits: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| scope_lines[i..i + m] == search[..])
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&hits, hint_line, scope_lines, orig_lines, env)? {
            let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, true);
            return Ok(Some(replace_span(scope_lines, orig_lines, s, e, adapted)));
        }
    }
    if m == 1 {
        let needle = search[0].trim();
        if !needle.is_empty() {
            let mut inline_hits = Vec::new();
            for (i, line) in scope_lines.iter().enumerate() {
                let mut start = leading_ws(line).len();
                while let Some(pos) = line[start..].find(needle) {
                    let abs = start + pos;
                    let end = abs + needle.len();
                    if is_delimited_inline_hit(line, abs, end) {
                        inline_hits.push((i, abs));
                    }
                    start = abs + needle.len().max(1);
                }
            }
            if !inline_hits.is_empty() {
                let Some((i, pos)) = disambiguate_by_hint(&inline_hits, hint_line, orig_lines) else {
                    let spans: Vec<(usize, usize)> = inline_hits.iter().map(|&(i, _)| (i, i + 1)).collect();
                    return Err(err_ambiguous(&spans, scope_lines, env));
                };
                let line = &scope_lines[i];
                let is_whole_line =
                    pos == leading_ws(line).len() && pos + needle.len() == line.trim_end().len();
                if !is_whole_line {
                    let new_lines = splice_inline_span(line, pos, pos + needle.len(), repl, eol);
                    let (next_lines, next_orig) = replace_span(scope_lines, orig_lines, i, i + 1, new_lines);
                    if check_firewall(&next_lines, trailing_nl, env).is_ok() {
                        return Ok(Some((next_lines, next_orig)));
                    }
                }
            }
        }
    }
    if scope_lines.len() >= m {
        let s_base = min_indent(search.iter().map(String::as_str)).len();
        let s_norm: Vec<&str> = search
            .iter()
            .map(|l| l.get(s_base.min(leading_ws(l).len())..).unwrap_or(l).trim_end())
            .collect();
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
        if let Some((s, e)) = resolve_span_hits(&hits, hint_line, scope_lines, orig_lines, env)? {
            let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
            return Ok(Some(replace_span(scope_lines, orig_lines, s, e, adapted)));
        }
        let t4: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| (0..m).all(|k| scope_lines[i + k].trim() == search[k].trim()))
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&t4, hint_line, scope_lines, orig_lines, env)? {
            let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
            return Ok(Some(replace_span(scope_lines, orig_lines, s, e, adapted)));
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
        if let Some((s, e)) = resolve_span_hits(&t5, hint_line, scope_lines, orig_lines, env)? {
            let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
            return Ok(Some(replace_span(scope_lines, orig_lines, s, e, adapted)));
        }
    }
    if let Some(inline_next) = try_multiline_inline_match(scope_lines, search, repl, offset, path, env.lang, env.ctx.orig_disk)? {
        let next_orig = vec![None; inline_next.len()];
        return Ok(Some((inline_next, next_orig)));
    }
    if scope_lines.len() >= m {
        let s_col: Vec<String> = search.iter().map(|l| collapse_ws(l)).collect();
        let t6: Vec<(usize, usize)> = (0..=scope_lines.len() - m)
            .filter(|&i| (0..m).all(|k| collapse_ws(&scope_lines[i + k]) == s_col[k]))
            .map(|i| (i, i + m))
            .collect();
        if let Some((s, e)) = resolve_span_hits(&t6, hint_line, scope_lines, orig_lines, env)? {
            let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
            let (next_lines, next_orig) = replace_span(scope_lines, orig_lines, s, e, adapted);
            if check_firewall(&next_lines, trailing_nl, env).is_ok() {
                return Ok(Some((next_lines, next_orig)));
            }
        }
    }
    if m == 1 {
        let needle_col = collapse_ws(&search[0]);
        let hits: Vec<(usize, usize, usize)> = if needle_col.contains(' ') {
            find_inline_collapse_ws_hits(scope_lines, &needle_col)
                .into_iter()
                .filter(|&(i, s, e)| is_delimited_inline_hit(&scope_lines[i], s, e))
                .collect()
        } else {
            Vec::new()
        };
        if hits.len() > 1 {
            let spans: Vec<(usize, usize)> = hits.iter().map(|&(i, _, _)| (i, i + 1)).collect();
            return Err(err_ambiguous(&spans, scope_lines, env));
        }
        if let Some(&(i, orig_s, orig_e)) = hits.first() {
            let line = &scope_lines[i];
            let is_whole = orig_s == line.len() - line.trim_start().len() && orig_e == line.trim_end().len();
            if !is_whole {
                let new_lines = splice_inline_span(line, orig_s, orig_e, repl, eol);
                let (next_lines, next_orig) = replace_span(scope_lines, orig_lines, i, i + 1, new_lines);
                if check_firewall(&next_lines, trailing_nl, env).is_ok() {
                    return Ok(Some((next_lines, next_orig)));
                }
            }
        }
    }
    if let Some((s, e)) = find_structural_match(scope_lines, search, env.lang)
        .map_err(|amb| err_ambiguous(&amb, scope_lines, env))?
    {
        let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
        let (next_lines, next_orig) = replace_span(scope_lines, orig_lines, s, e, adapted);
        if let Err((full_cand, diags)) = check_firewall(&next_lines, trailing_nl, env) {
            return Err(format_firewall_diagnostics(path, env.lang, &full_cand, &diags));
        }
        return Ok(Some((next_lines, next_orig)));
    }
    find_ir_match(scope_lines, orig_lines, trailing_nl, search, repl, hint_line, env)
}

fn apply_single_hunk(
    scope_lines: Vec<String>,
    orig_lines: Vec<Option<usize>>,
    trailing_nl: bool,
    hunk: &HunkBlock,
    env: &HunkEnv<'_>,
    hunk_idx: usize,
    total_hunks: usize,
) -> Result<HunkMatchLines, String> {
    let clean_search = hunk.search.strip_prefix('\u{FEFF}').unwrap_or(&hunk.search);
    let raw_search = split_hunk_lines(clean_search);
    let raw_repl = split_hunk_lines(&hunk.replace);
    let (search, repl) = trim_symmetric_blank_edges(&raw_search, &raw_repl);
    if search.is_empty() {
        let line_no = hunk.hint_line.unwrap_or(env.offset).max(1);
        let preview = if scope_lines.is_empty() {
            String::new()
        } else {
            let win_e = scope_lines.len().min(6);
            let body = scope_lines[..win_e]
                .iter()
                .enumerate()
                .map(|(i, l)| format!("{}│ {l}", i + env.offset))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\nContext around L{}-L{}:\n{body}\n", env.offset, env.offset + win_e - 1)
        };
        return Err(format!(
            "Empty hunk search block in {}:L{line_no}{preview}",
            env.path.display()
        ));
    }
    if let Some(res) = try_apply_search(
        &scope_lines, &orig_lines, trailing_nl, &search, &repl, hunk.hint_line, env,
    )? {
        return Ok(res);
    }
    Err(format_no_match(&search, &scope_lines, env.offset, env.path, env.lang, hunk_idx, total_hunks))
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
    let total = hunks.len();
    for (idx, h) in hunks.iter().enumerate() {
        (lines, orig_lines) = apply_single_hunk(lines, orig_lines, trailing_nl, h, &env, idx + 1, total)?;
    }
    let mut out = join_lines_keep(&lines, trailing_nl, eol);
    if has_bom && !out.is_empty() && !out.starts_with('\u{FEFF}') {
        out.insert(0, '\u{FEFF}');
    }
    Ok(out)
}
