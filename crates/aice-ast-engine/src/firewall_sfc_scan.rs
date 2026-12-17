use crate::r5::checks_tags::{find_tag_end, scan_tag_name};

pub(crate) enum AstroFm {
    None,
    Unterminated(usize),
    Closed { body_start: usize, body_end: usize, after_end: usize },
}

pub(crate) fn scan_astro_frontmatter(src: &str) -> AstroFm {
    let mut pos = if src.starts_with('\u{FEFF}') { 3 } else { 0 };
    let mut line_no = 1usize;
    let b = src.as_bytes();
    while pos < b.len() {
        let line_end = src[pos..].find('\n').map_or(b.len(), |r| pos + r);
        let trimmed = src[pos..line_end].trim();
        if trimmed.is_empty() {
            pos = (line_end + 1).min(b.len());
            line_no += 1;
            continue;
        }
        if trimmed != "---" {
            return AstroFm::None;
        }
        let body_start = (line_end + 1).min(b.len());
        return match find_astro_fm_close(src, body_start) {
            Some((body_end, after_end)) => AstroFm::Closed { body_start, body_end, after_end },
            None => AstroFm::Unterminated(line_no),
        };
    }
    AstroFm::None
}

fn find_astro_fm_close(src: &str, start: usize) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let (mut i, mut at_bol, mut in_blk, mut in_line, mut quote) =
        (start, true, false, false, None::<u8>);
    while i < b.len() {
        if at_bol && !in_blk && quote.is_none() {
            let line_end = src[i..].find('\n').map_or(b.len(), |r| i + r);
            if src[i..line_end].trim() == "---" {
                return Some((i, (line_end + 1).min(b.len())));
            }
        }
        let ch = b[i];
        at_bol = ch == b'\n';
        if in_line {
            if ch == b'\n' {
                in_line = false;
            }
            i += 1;
        } else if in_blk {
            if ch == b'*' && b.get(i + 1) == Some(&b'/') {
                in_blk = false;
                i += 2;
            } else {
                i += 1;
            }
        } else if let Some(q) = quote {
            if ch == b'\\' && i + 1 < b.len() {
                if b[i + 1] == b'\n' {
                    at_bol = true;
                }
                i += 2;
            } else {
                if ch == q || (ch == b'\n' && q != b'`') {
                    quote = None;
                }
                i += 1;
            }
        } else if ch == b'/' && b.get(i + 1) == Some(&b'/') {
            in_line = true;
            i += 2;
        } else if ch == b'/' && b.get(i + 1) == Some(&b'*') {
            in_blk = true;
            i += 2;
        } else if matches!(ch, b'"' | b'\'' | b'`') {
            quote = Some(ch);
            i += 1;
        } else {
            i += 1;
        }
    }
    None
}

pub(crate) fn find_rawtext_close_span(
    src: &str,
    body_start: usize,
    name: &str,
) -> Option<(usize, usize)> {
    let hb = &src.as_bytes()[body_start..];
    let prefix = format!("</{name}");
    let pb = prefix.as_bytes();
    let mut pos = 0usize;
    while pos + pb.len() < hb.len() {
        let rel = hb[pos..]
            .windows(pb.len())
            .position(|w| w.eq_ignore_ascii_case(pb))?;
        let tag_start = pos + rel;
        let mut end = tag_start + pb.len();
        while end < hb.len() && hb[end].is_ascii_whitespace() {
            end += 1;
        }
        if end < hb.len() && hb[end] == b'>' {
            return Some((body_start + tag_start, body_start + end + 1));
        }
        pos = tag_start + 1;
    }
    None
}

pub(crate) fn find_nested_template_close(src: &str, body_start: usize) -> Option<(usize, usize)> {
    let b = src.as_bytes();
    let (mut i, mut depth) = (body_start, 1usize);
    while i < b.len() {
        let Some(rel) = b[i..].iter().position(|&c| c == b'<') else {
            break;
        };
        i += rel;
        if src[i..].starts_with("<!--") {
            let r = src[i + 4..].find("-->")?;
            i += 4 + r + 3;
            continue;
        }
        if src[i..].starts_with("</") {
            let ne = scan_tag_name(b, i + 2);
            if src[i + 2..ne].eq_ignore_ascii_case("template") {
                let end = find_tag_end(b, ne)?;
                depth -= 1;
                if depth == 0 {
                    return Some((i, end + 1));
                }
                i = end + 1;
            } else {
                i = find_tag_end(b, ne).map_or(i + 2, |e| e + 1);
            }
            continue;
        }
        let ne = scan_tag_name(b, i + 1);
        let is_tag_delim = b
            .get(ne)
            .is_some_and(|&c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'));
        if ne > i + 1 && is_tag_delim {
            if src[i + 1..ne].eq_ignore_ascii_case("template") {
                let end = find_tag_end(b, ne)?;
                if !src[ne..end].trim_end().ends_with('/') {
                    depth += 1;
                }
                i = end + 1;
            } else {
                i = find_tag_end(b, ne).map_or(i + 1, |e| e + 1);
            }
        } else {
            i += 1;
        }
    }
    None
}

pub(crate) fn extract_lang_attr(attrs: &str) -> Option<String> {
    let b = attrs.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && !b[i].is_ascii_alphabetic() {
            i += 1;
        }
        let start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_' | b':')) {
            i += 1;
        }
        let key = &attrs[start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let val = if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            i += 1;
            let vs = i;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            let s = &attrs[vs..i];
            if i < b.len() {
                i += 1;
            }
            s
        } else {
            let vs = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'/' {
                i += 1;
            }
            &attrs[vs..i]
        };
        if key.eq_ignore_ascii_case("lang") {
            return Some(val.to_string());
        }
    }
    None
}

pub(crate) fn mask_vue_mustaches(body: &str) -> String {
    if !body.contains("{{") {
        return body.to_string();
    }
    let mut out = body.as_bytes().to_vec();
    let mut i = 0usize;
    while i + 1 < out.len() {
        if out[i] == b'{' && out[i + 1] == b'{' {
            let mut j = i + 2;
            while j + 1 < out.len() && !(out[j] == b'}' && out[j + 1] == b'}') {
                if out[j] != b'\n' && out[j] != b'\r' {
                    out[j] = b' ';
                }
                j += 1;
            }
            i = (j + 2).min(out.len());
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| body.to_string())
}

pub(crate) fn find_balanced_brace_end(src: &str, open_idx: usize) -> Option<usize> {
    let b = src.as_bytes();
    if b.get(open_idx) != Some(&b'{') {
        return None;
    }
    let (mut i, mut depth, mut quote) = (open_idx + 1, 1usize, None::<u8>);
    let (mut in_line, mut in_blk) = (false, false);
    while i < b.len() {
        let ch = b[i];
        if in_line {
            if ch == b'\n' { in_line = false; }
            i += 1;
        } else if in_blk {
            if ch == b'*' && b.get(i + 1) == Some(&b'/') { in_blk = false; i += 2; } else { i += 1; }
        } else if let Some(q) = quote {
            if ch == b'\\' && i + 1 < b.len() { i += 2; }
            else { if ch == q { quote = None; } i += 1; }
        } else if ch == b'/' && b.get(i + 1) == Some(&b'/') {
            in_line = true; i += 2;
        } else if ch == b'/' && b.get(i + 1) == Some(&b'*') {
            in_blk = true; i += 2;
        } else if matches!(ch, b'"' | b'\'' | b'`') {
            quote = Some(ch); i += 1;
        } else if ch == b'{' {
            depth += 1; i += 1;
        } else if ch == b'}' {
            depth -= 1;
            i += 1;
            if depth == 0 { return Some(i); }
        } else {
            i += 1;
        }
    }
    None
}

pub(crate) fn line_col_at(src: &str, byte_idx: usize) -> (usize, usize) {
    let head = &src[..byte_idx.min(src.len())];
    let line = head.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = head.rfind('\n').map_or(head.len(), |nl| head.len() - nl - 1) + 1;
    (line, col)
}
