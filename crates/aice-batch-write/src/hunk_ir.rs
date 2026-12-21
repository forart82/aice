//! Step 22_03 Tier-9: asymmetric RAM-only IR-assisted `<<< old >>>` matching.
//!
//! Runs ONLY after Tiers 1-8 found nothing. Projects the native file into AICE IR in RAM
//! (`decompile_to_aice`, never written to disk), aligns every IR line back to its native disk
//! line by a monotone token alignment, matches the search block against the IR projection, and
//! resolves a STRICTLY unique match to an exact native `(start, end)` span. The replacement is
//! applied natively and must pass the unbypassable `SyntaxFirewall`. Anything that cannot be
//! proven lossless (unmapped edge lines, unbalanced brackets, parse errors) is declined.
use std::cmp::Ordering;
use std::collections::HashMap;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

use crate::aice_lower::{decompile_to_aice, reject_aice_ir_if_detected};
use crate::diagnostics::format_firewall_diagnostics;
use crate::hunk_adapt::{adapt_repl_indent, collapse_ws, replace_span};
use crate::hunk_diag::{disambiguate_by_hint, format_ambiguous};
use crate::hunk_match::{HunkEnv, HunkMatchLines, check_firewall};
use crate::types::join_lines_keep;

/// Alignment cost cap (IR lines x native lines); larger files decline Tier-9 instead of stalling.
const MAX_DP_CELLS: usize = 8_000_000;

type Span = (usize, usize);

fn norm(line: &str) -> String {
    let c = collapse_ws(line);
    ["pub ", "prot ", "priv "]
        .iter()
        .find_map(|p| c.strip_prefix(p).map(str::to_string))
        .unwrap_or(c)
}

fn is_closer_only(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| matches!(c, '}' | ')' | ']' | ';' | ','))
}

fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).filter(|w| !w.is_empty())
}

fn hash_comments(lang: LanguageId) -> bool {
    use LanguageId as L;
    matches!(lang, L::Python | L::Ruby | L::Bash | L::Yaml | L::Toml)
}

/// Net `(paren+bracket, brace)` depth of one native line, skipping strings and line comments.
fn depth(line: &str, lang: LanguageId) -> (i64, i64) {
    let b = line.as_bytes();
    let (mut paren, mut brace, mut i) = (0i64, 0i64, 0usize);
    while i < b.len() {
        let c = b[i];
        let char_lit = lang != LanguageId::Rust || b.get(i + 2) == Some(&b'\'') || b.get(i + 1) == Some(&b'\\');
        if c == b'"' || c == b'`' || (c == b'\'' && char_lit) {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
        } else if (c == b'#' && hash_comments(lang)) || (c == b'/' && b.get(i + 1) == Some(&b'/') && !hash_comments(lang)) {
            break;
        } else {
            match c {
                b'(' | b'[' => paren += 1,
                b')' | b']' => paren -= 1,
                b'{' => brace += 1,
                b'}' => brace -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    (paren, brace)
}

fn weight(a: &[u32], b: &[u32]) -> u32 {
    let (mut i, mut j, mut inter) = (0, 0, 0u32);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    if inter == 0 || inter * 2 < a.len() as u32 {
        return 0;
    }
    let miss = (a.len() as u32 - inter) * 2 + (b.len() as u32 - inter);
    (inter * 4).saturating_sub(miss).max(1)
}

fn canon_tok(w: &str) -> String {
    match w.to_ascii_lowercase().as_str() {
        "ret" | "return" => "ret".into(),
        "nil" | "null" | "none" | "nullptr" => "nil".into(),
        s => s.into(),
    }
}

/// Token ids per native line; a multi-line statement (open parens) is one unit on its first line.
fn native_tokens(nat: &[&str], lang: LanguageId) -> (HashMap<String, u32>, Vec<Vec<u32>>) {
    let mut vocab: HashMap<String, u32> = HashMap::new();
    let mut toks: Vec<Vec<u32>> = vec![Vec::new(); nat.len()];
    let (mut unit, mut paren) = (0usize, 0i64);
    for (j, line) in nat.iter().enumerate() {
        if paren <= 0 || j - unit > 64 {
            (unit, paren) = (j, 0);
        }
        paren += depth(line, lang).0;
        for w in words(line) {
            let n = vocab.len() as u32;
            toks[unit].push(*vocab.entry(canon_tok(w)).or_insert(n));
        }
    }
    toks.iter_mut().for_each(|t| t.sort_unstable());
    (vocab, toks)
}

/// Monotone weighted alignment (IR line -> native line). `None` when too large to align.
fn align(ir_toks: &[Vec<u32>], nat_toks: &[Vec<u32>]) -> Option<Vec<Option<usize>>> {
    let ni: Vec<usize> = (0..ir_toks.len()).filter(|&i| !ir_toks[i].is_empty()).collect();
    let nj: Vec<usize> = (0..nat_toks.len()).filter(|&j| !nat_toks[j].is_empty()).collect();
    let (n, m) = (ni.len(), nj.len());
    if n == 0 || m == 0 || n.saturating_mul(m) > MAX_DP_CELLS { return None; }
    let mut bt = vec![0u8; n * m];
    let (mut prev, mut cur) = (vec![0u32; m + 1], vec![0u32; m + 1]);
    for (a, &i) in ni.iter().enumerate() {
        for (b, &j) in nj.iter().enumerate() {
            let w = weight(&ir_toks[i], &nat_toks[j]);
            let (up, left, diag) = (prev[b + 1], cur[b], prev[b] + w);
            let (v, d) = if w > 0 && diag >= up && diag >= left { (diag, 2) }
                else if up >= left { (up, 0) } else { (left, 1) };
            cur[b + 1] = v;
            bt[a * m + b] = d;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let mut map = vec![None; ir_toks.len()];
    let (mut a, mut b) = (n, m);
    while a > 0 && b > 0 {
        match bt[(a - 1) * m + b - 1] {
            2 => { map[ni[a - 1]] = Some(nj[b - 1]); a -= 1; b -= 1; }
            0 => a -= 1,
            _ => b -= 1,
        }
    }
    Some(map)
}

struct Projection<'a> { nat: Vec<&'a str>, map: Vec<Option<usize>>, ir_toks: Vec<Vec<u32>>, lang: LanguageId }

impl Projection<'_> {
    /// Native half-open span for IR lines `first..=last`, with its brace depth equal to `want`.
    fn native_span(&self, first: usize, last: usize, want: i64) -> Option<Span> {
        let (s, l) = (self.map[first]?, self.map[last]?);
        if (first..=last).any(|i| !self.ir_toks[i].is_empty() && self.map[i].is_none()) {
            return None;
        }
        let limit = self.map[last + 1..].iter().flatten().next().copied().unwrap_or(self.nat.len());
        let (mut paren, mut brace) = (0i64, 0i64);
        for line in &self.nat[s..=l] {
            let (p, b) = depth(line, self.lang);
            (paren, brace) = (paren + p, brace + b);
        }
        let mut x = l;
        while paren > 0 && x + 1 < limit {
            x += 1;
            let (p, b) = depth(self.nat[x], self.lang);
            (paren, brace) = (paren + p, brace + b);
        }
        while paren == 0 && brace > want && x + 1 < limit {
            let nx = self.nat[x + 1];
            if !(nx.trim().is_empty() || is_closer_only(nx)) {
                break;
            }
            x += 1;
            let (p, b) = depth(nx, self.lang);
            (paren, brace) = (paren + p, brace + b);
        }
        (paren == 0 && brace == want).then_some((s, x + 1))
    }

    /// True iff IR candidate `first..=last` falls within the scoped native window `scope_start..scope_end`.
    fn in_scope(&self, first: usize, last: usize, scope_start: usize, scope_end: usize) -> bool {
        let mut bounds: Option<(usize, usize)> = None;
        for j in self.map[first..=last].iter().flatten().copied() {
            bounds = Some(bounds.map_or((j, j), |(lo, hi)| (lo.min(j), hi.max(j))));
        }
        if let Some((lo, hi)) = bounds {
            return lo >= scope_start && hi < scope_end;
        }
        let prev = self.map[..first].iter().rev().flatten().next().copied();
        let next = self.map[last + 1..].iter().flatten().next().copied();
        !prev.is_some_and(|p| p >= scope_end) && !next.is_some_and(|n| n <= scope_start)
    }
}

/// Tier-9 entry point: `Ok(None)` declines (falls through to the no-match diagnostic),
/// `Err` on IR ambiguity, IR in the replacement, or a `SyntaxFirewall` rejection.
pub(crate) fn find_ir_match(
    scope_lines: &[String],
    orig_lines: &[Option<usize>],
    trailing_nl: bool,
    search: &[String],
    repl: &[String],
    hint_line: Option<usize>,
    env: &HunkEnv<'_>,
) -> Result<Option<HunkMatchLines>, String> {
    let (lang, before) = (env.lang, env.ctx.full_before);
    if matches!(lang, LanguageId::PlainText | LanguageId::Markdown | LanguageId::Aice)
        || (!before.is_empty() && !before.ends_with('\n'))
    {
        return Ok(None);
    }
    let wanted: Vec<String> = search.iter().filter(|l| !l.trim().is_empty() && !is_closer_only(l)).map(|l| norm(l)).collect();
    if wanted.is_empty() {
        return Ok(None);
    }
    let full = format!("{before}{}{}", join_lines_keep(scope_lines, trailing_nl, "\n"), env.ctx.full_after);
    let scope_start = before.lines().count();
    let nat: Vec<&str> = full.lines().collect();
    let in_sync = scope_lines.iter().enumerate().all(|(k, l)| nat.get(scope_start + k) == Some(&l.trim_end_matches('\r')));
    if !in_sync || !matches!(DefaultSyntaxFirewall.verify(&full, env.path, lang), FirewallVerdict::Valid) {
        return Ok(None);
    }
    let ir_src = decompile_to_aice(&full, lang);
    if ir_src == full {
        return Ok(None);
    }
    let ir: Vec<&str> = ir_src.lines().collect();
    let (vocab, nat_toks) = native_tokens(&nat, lang);
    let ir_toks: Vec<Vec<u32>> = ir
        .iter()
        .map(|line| {
            let mut t: Vec<u32> = words(line).filter_map(|w| vocab.get(&canon_tok(w)).copied()).collect();
            t.sort_unstable();
            t
        })
        .collect();
    let Some(map) = align(&ir_toks, &nat_toks) else { return Ok(None) };
    let proj = Projection { nat, map, ir_toks, lang };

    let scope_end = scope_start + scope_lines.len();
    let ir_norm: Vec<String> = ir.iter().map(|l| norm(l)).collect();
    let nat_norm = |i: usize| proj.map[i].map(|j| norm(proj.nat[j]));
    let ir_nb: Vec<usize> = (0..ir.len()).filter(|&i| !ir[i].trim().is_empty()).collect();
    let mut ir_hits: Vec<Span> = Vec::new();
    for p in 0..ir_nb.len().saturating_sub(wanted.len() - 1) {
        let mut via_ir = false;
        let all = wanted.iter().enumerate().all(|(k, w)| {
            let i = ir_nb[p + k];
            let (ir_eq, nat_eq) = (&ir_norm[i] == w, nat_norm(i).as_ref() == Some(w));
            via_ir |= ir_eq && !nat_eq;
            ir_eq || nat_eq
        });
        let (first, last) = (ir_nb[p], ir_nb[p + wanted.len() - 1]);
        if all && via_ir && proj.in_scope(first, last, scope_start, scope_end) {
            ir_hits.push((first, last));
        }
    }
    if ir_hits.is_empty() { return Ok(None); }
    let want_depth = repl.iter().map(|l| depth(l, lang).1).sum::<i64>();
    let (mut spans, mut unmapped) = (Vec::new(), 0usize);
    for &(first, last) in &ir_hits {
        match proj.native_span(first, last, want_depth) {
            Some((s, e)) if s >= scope_start && e <= scope_end => spans.push((s - scope_start, e - scope_start)),
            Some(_) => {}
            None => unmapped += 1,
        }
    }
    if unmapped > 0 && ir_hits.len() > 1 {
        return Err(format!(
            "Ambiguous hunk matched {} locations in the RAM-only IR projection of '{}' (Tier-9); add more surrounding lines to the <<< search block",
            ir_hits.len(),
            env.path.display()
        ));
    }
    if spans.is_empty() {
        return Ok(None);
    }
    let Some((s, e)) = disambiguate_by_hint(&spans, hint_line, orig_lines) else {
        return Err(format_ambiguous(&spans, scope_lines, env.offset, env.path));
    };
    let adapted = adapt_repl_indent(repl, &scope_lines[s..e], search, false);
    let (next_lines, next_orig) = replace_span(scope_lines, orig_lines, s, e, adapted);
    if let Err((full_cand, diags)) = check_firewall(&next_lines, trailing_nl, env) {
        reject_aice_ir_if_detected(&repl.join("\n"), lang, false, true, env.path)?;
        return Err(format_firewall_diagnostics(env.path, lang, &full_cand, &diags));
    }
    Ok(Some((next_lines, next_orig)))
}
