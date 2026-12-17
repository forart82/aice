use crate::lexer_util::is_rust_lifetime_tick;
use crate::schema::IdiomParam;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Lit(String),
    Param(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TemplateLine {
    pub rel_indent: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TemplateMatch {
    pub start_idx: usize,
    pub end_idx: usize,
    pub indent: String,
    pub args: Vec<String>,
}

fn dedent_lines(raw: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = raw.lines().collect();
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0);
    let last = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
    let slice = if first < last { &lines[first..last] } else { &[] };
    let min_ws = slice.iter().filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|b| *b == b' ' || *b == b'\t').count()).min().unwrap_or(0);
    slice.iter().map(|l| {
        if l.trim().is_empty() { return (String::new(), String::new()); }
        let stripped = &l[min_ws.min(l.len())..];
        let ws = stripped.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
        (stripped[..ws].to_string(), stripped[ws..].trim_end().to_string())
    }).collect()
}

pub(crate) fn compile_template(template: &str, params: &[IdiomParam]) -> Vec<TemplateLine> {
    let mut markers: Vec<(String, usize)> = Vec::new();
    for (idx, p) in params.iter().enumerate() {
        let bare = p.name.trim_start_matches('$');
        if !bare.is_empty() {
            markers.push((format!("{{{{{bare}}}}}"), idx));
            markers.push((format!("{{{bare}}}"), idx));
            markers.push((format!("${bare}"), idx));
        }
        markers.push((format!("${idx}"), idx));
    }
    markers.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.1.cmp(&b.1)));
    markers.dedup_by(|a, b| a.0 == b.0);

    dedent_lines(template)
        .into_iter()
        .map(|(rel_indent, body)| TemplateLine { rel_indent, parts: tokenize_line(&body, &markers) })
        .collect()
}

fn tokenize_line(line: &str, markers: &[(String, usize)]) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let mut matched = None;
        for (pat, idx) in markers {
            if line[i..].starts_with(pat.as_str()) {
                let end = i + pat.len();
                let boundary_ok = if pat.starts_with('$') {
                    !bytes.get(end).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                } else {
                    true
                };
                if boundary_ok {
                    matched = Some((pat.len(), *idx));
                    break;
                }
            }
        }
        if let Some((len, idx)) = matched {
            if !lit.is_empty() {
                parts.push(Part::Lit(std::mem::take(&mut lit)));
            }
            parts.push(Part::Param(idx));
            i += len;
        } else {
            let ch = line[i..].chars().next().unwrap();
            lit.push(ch);
            i += ch.len_utf8();
        }
    }
    if !lit.is_empty() {
        parts.push(Part::Lit(lit));
    }
    parts
}

fn match_line_parts(src: &str, parts: &[Part], captures: &mut [Option<String>], lang: Option<&str>) -> bool {
    if parts.is_empty() {
        return src.trim().is_empty();
    }
    let mut pos = 0usize;
    for (pi, part) in parts.iter().enumerate() {
        match part {
            Part::Lit(lit) => {
                if !src[pos..].starts_with(lit.as_str()) {
                    return false;
                }
                pos += lit.len();
            }
            Part::Param(idx) => {
                let next_lit = parts.get(pi + 1).and_then(|p| match p {
                    Part::Lit(s) => Some(s.as_str()),
                    Part::Param(_) => None,
                });
                let end = match next_lit {
                    Some(anchor) => find_balanced_anchor(src, pos, anchor, lang),
                    None => Some(src.len()),
                };
                let Some(end_pos) = end else { return false };
                let val = src[pos..end_pos].trim();
                if val.is_empty() || val.contains('\n') {
                    return false;
                }
                if let Some(prev) = &captures[*idx] {
                    if prev != val { return false; }
                } else {
                    captures[*idx] = Some(val.to_string());
                }
                pos = end_pos;
            }
        }
    }
    pos == src.len()
}

fn find_balanced_anchor(src: &str, start: usize, anchor: &str, lang: Option<&str>) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start;
    let (mut p, mut b, mut c) = (0usize, 0usize, 0usize);
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if quote.is_none() && p == 0 && b == 0 && c == 0 && i > start && src[i..].starts_with(anchor) {
            return Some(i);
        }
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
            b')' => { if p == 0 { return None; } p -= 1; }
            b'[' => b += 1,
            b']' => { if b == 0 { return None; } b -= 1; }
            b'{' => c += 1,
            b'}' => { if c == 0 { return None; } c -= 1; }
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn find_template_matches(
    lines: &[&str],
    template: &str,
    params: &[IdiomParam],
    lang: Option<&str>,
) -> Vec<TemplateMatch> {
    let tpl = compile_template(template, params);
    if tpl.is_empty() || lines.len() < tpl.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i + tpl.len() <= lines.len() {
        if let Some(m) = try_match_at(lines, i, &tpl, params.len(), lang) {
            let next_i = m.end_idx + 1;
            out.push(m);
            i = next_i;
        } else {
            i += 1;
        }
    }
    out
}

fn try_match_at(
    lines: &[&str],
    start: usize,
    tpl: &[TemplateLine],
    param_count: usize,
    lang: Option<&str>,
) -> Option<TemplateMatch> {
    let first = lines[start];
    if first.trim().is_empty() {
        return None;
    }
    let indent_len = first.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
    let indent = &first[..indent_len];
    let mut captures = vec![None; param_count];
    for (k, tl) in tpl.iter().enumerate() {
        let line = lines[start + k];
        if tl.parts.is_empty() {
            if !line.trim().is_empty() { return None; }
            continue;
        }
        if !line.starts_with(indent) {
            return None;
        }
        let body = line[indent_len..].trim();
        if !match_line_parts(body, &tl.parts, &mut captures, lang) {
            return None;
        }
    }
    let args: Option<Vec<String>> = captures.into_iter().collect();
    Some(TemplateMatch {
        start_idx: start,
        end_idx: start + tpl.len() - 1,
        indent: indent.to_string(),
        args: args?,
    })
}

pub(crate) fn render_template(template: &str, params: &[IdiomParam], args: &[String], indent: &str) -> String {
    let tpl = compile_template(template, params);
    let mut out_lines = Vec::with_capacity(tpl.len());
    for tl in tpl {
        if tl.parts.is_empty() { out_lines.push(String::new()); continue; }
        let mut line = String::from(indent);
        line.push_str(&tl.rel_indent);
        for part in tl.parts {
            match part {
                Part::Lit(s) => line.push_str(&s),
                Part::Param(idx) => if let Some(a) = args.get(idx) { line.push_str(a); },
            }
        }
        out_lines.push(line);
    }
    out_lines.join("\n")
}
