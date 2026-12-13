use crate::hunk_diag::leading_ws;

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

pub(crate) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn replace_span(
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

pub(crate) fn split_hunk_lines(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect()
}

pub(crate) fn trim_blank_edges(lines: &[String]) -> Vec<String> {
    let mut s = 0;
    while s < lines.len() && lines[s].trim().is_empty() {
        s += 1;
    }
    let mut e = lines.len();
    while e > s && lines[e - 1].trim().is_empty() {
        e -= 1;
    }
    lines[s..e].to_vec()
}

pub(crate) fn trim_symmetric_blank_edges(
    raw_search: &[String],
    raw_repl: &[String],
) -> (Vec<String>, Vec<String>) {
    let lead_s = raw_search.iter().take_while(|l| l.trim().is_empty()).count();
    let trail_s = raw_search[lead_s..]
        .iter()
        .rev()
        .take_while(|l| l.trim().is_empty())
        .count();
    let lead_r = raw_repl.iter().take_while(|l| l.trim().is_empty()).count();
    let trail_r = raw_repl[lead_r..]
        .iter()
        .rev()
        .take_while(|l| l.trim().is_empty())
        .count();

    let shared_lead = lead_s.min(lead_r);
    let mut shared_trail = trail_s.min(trail_r);
    if !raw_repl.is_empty() && shared_lead + shared_trail > raw_repl.len() {
        shared_trail = raw_repl.len().saturating_sub(shared_lead);
    }
    let search = trim_blank_edges(raw_search);
    let trimmed_repl = raw_repl[shared_lead..raw_repl.len() - shared_trail].to_vec();
    (search, trimmed_repl)
}

pub(crate) fn min_indent<'a>(lines: impl IntoIterator<Item = &'a str>) -> &'a str {
    let mut best: Option<&'a str> = None;
    for l in lines {
        if !l.trim().is_empty() {
            let ws = leading_ws(l);
            if best.is_none_or(|b| ws.len() < b.len()) {
                best = Some(ws);
            }
        }
    }
    best.unwrap_or("")
}

pub(crate) fn adapt_repl_indent(
    repl: &[String],
    scope_slice: &[String],
    search_lines: &[String],
    exact: bool,
) -> Vec<String> {
    let scope_base = min_indent(scope_slice.iter().map(String::as_str));
    let search_base = min_indent(search_lines.iter().map(String::as_str));
    if exact || scope_base == search_base {
        return repl.to_vec();
    }
    let repl_base = min_indent(repl.iter().map(String::as_str));
    if !scope_base.is_empty()
        && repl_base.len() >= scope_base.len()
        && repl_base.starts_with(scope_base)
    {
        return repl.to_vec();
    }
    if repl_base == search_base {
        if scope_base.len() > search_base.len() && scope_base.starts_with(search_base) {
            let delta = &scope_base[search_base.len()..];
            return repl
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        String::new()
                    } else {
                        format!("{delta}{l}")
                    }
                })
                .collect();
        }
        if search_base.len() > scope_base.len() && search_base.starts_with(scope_base) {
            let drop_len = search_base.len() - scope_base.len();
            return repl
                .iter()
                .map(|l| {
                    if l.trim().is_empty() {
                        String::new()
                    } else {
                        let ws_len = leading_ws(l).len();
                        l.get(drop_len.min(ws_len)..).unwrap_or(l).to_string()
                    }
                })
                .collect();
        }
    }
    let strip_len = repl_base.len();
    repl.iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                let tail = l
                    .get(strip_len.min(leading_ws(l).len())..)
                    .unwrap_or(l.trim_start());
                format!("{scope_base}{tail}")
            }
        })
        .collect()
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(crate) fn is_delimited_inline_hit(line: &str, start: usize, end: usize) -> bool {
    let matched = &line[start..end];
    let first_ident = matched.chars().next().is_some_and(is_ident_char);
    let last_ident = matched.chars().next_back().is_some_and(is_ident_char);
    if first_ident && line[..start].chars().next_back().is_some_and(is_ident_char) {
        return false;
    }
    if last_ident && line[end..].chars().next().is_some_and(is_ident_char) {
        return false;
    }
    true
}
