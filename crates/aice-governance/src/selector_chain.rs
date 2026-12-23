fn parse_line_num_token(p: &str, require_l: bool) -> Option<Option<usize>> {
    let t = p.trim();
    let d = if let Some(rest) = t.strip_prefix(['L', 'l']) {
        rest
    } else if require_l {
        return None;
    } else {
        t
    };
    (!d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())).then(|| d.parse::<usize>().ok())
}

fn parse_explicit_line_range(tok: &str) -> Option<Result<(usize, usize), &'static str>> {
    let trimmed = tok.trim();
    let (a, b) = trimmed.split_once("..").or_else(|| trimmed.split_once('-'))?;
    if b.contains("..") || b.contains('-') {
        return None;
    }
    let (sa, sb) = (parse_line_num_token(a, false)?, parse_line_num_token(b, false)?);
    Some(match (sa, sb) {
        (Some(start), Some(end)) if start >= 1 && end >= start => Ok((start, end)),
        (Some(0), _) => Err("line range start must be >= 1"),
        (Some(start), Some(end)) if end < start => Err("line range end must be >= start"),
        _ => Err("line range bounds out of range"),
    })
}

fn is_line_range_token(tok: &str) -> bool {
    parse_explicit_line_range(tok).is_some() || parse_line_num_token(tok, true).is_some()
}

fn is_reserved_sel_kw(tok: &str) -> bool {
    matches!(
        tok.trim().to_ascii_lowercase().as_str(),
        "outline" | "imports" | "files" | "full" | "raw"
    )
}

fn split_single_colon_segments(p: &str) -> Vec<&str> {
    let (bytes, mut segs, mut start) = (p.as_bytes(), Vec::new(), 0);
    for (idx, &b) in bytes.iter().enumerate() {
        let is_single = b == b':'
            && !(idx > 0 && bytes[idx - 1] == b':')
            && !(idx + 1 < bytes.len() && bytes[idx + 1] == b':');
        if is_single {
            segs.push(p[start..idx].trim());
            start = idx + 1;
        }
    }
    segs.push(p[start..].trim());
    segs
}

fn split_comma_selector_parts(sel: &str) -> Vec<&str> {
    let (bytes, mut parts, mut start, mut i) = (sel.as_bytes(), Vec::new(), 0, 0);
    let (mut in_regex, mut in_class, mut in_quote) = (false, false, None);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
        } else if in_regex {
            match b {
                b'\\' => {
                    i += 2;
                    continue;
                }
                b'[' if !in_class => in_class = true,
                b']' if in_class => in_class = false,
                b'/' if !in_class => in_regex = false,
                _ => {}
            }
        } else {
            match b {
                b'\'' | b'"' => in_quote = Some(b),
                b'/' if sel[start..i].trim().is_empty() => in_regex = true,
                b',' => {
                    parts.push(&sel[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if let Some(tail) = sel.get(start..) {
        parts.push(tail);
    }
    parts
}

pub fn detect_chained_selector_error(file_part: &str, sel_part: &str) -> Option<String> {
    for part in split_comma_selector_parts(sel_part) {
        let p = part.trim();
        if p.is_empty() || p.starts_with('/') {
            continue;
        }
        let segs = split_single_colon_segments(p);
        if segs.len() < 2 {
            continue;
        }
        if segs[0].eq_ignore_ascii_case("search") {
            let rhs = p.split_once(':').map(|(_, r)| r.trim()).unwrap_or("");
            if !rhs.is_empty() {
                return Some(format!(
                    "Invalid selector '{p}' on '{file_part}' — do not chain ':search:'; use `aice search \"{rhs}\" {file_part}` instead."
                ));
            }
        }
        if segs.len() > 2 {
            return Some(format!(
                "Invalid chained selector '{p}' on '{file_part}' — too many chained ':' modifiers; use '{file_part}:L<start>-L<end>:outline', '{file_part}:outline', or a single selector."
            ));
        }
        let (lhs, rhs) = (segs[0], segs[1]);
        let (lhs_ol, rhs_ol) = (lhs.eq_ignore_ascii_case("outline"), rhs.eq_ignore_ascii_case("outline"));
        let (lhs_rng, rhs_rng) = (parse_explicit_line_range(lhs), parse_explicit_line_range(rhs));
        if (lhs_ol && rhs_rng.is_some()) || (rhs_ol && lhs_rng.is_some()) {
            match if lhs_ol { rhs_rng.unwrap() } else { lhs_rng.unwrap() } {
                Ok(_) => continue,
                Err(why) => {
                    return Some(format!(
                        "Invalid ranged outline selector '{p}' on '{file_part}' — {why}; use '{file_part}:L<start>-L<end>:outline' with 1 <= start <= end."
                    ));
                }
            }
        }
        if lhs.is_empty() || rhs.is_empty() {
            if is_line_range_token(lhs)
                || is_line_range_token(rhs)
                || is_reserved_sel_kw(lhs)
                || is_reserved_sel_kw(rhs)
            {
                return Some(format!(
                    "Invalid chained selector '{p}' on '{file_part}' — unexpected empty modifier around ':'."
                ));
            }
            continue;
        }
        if (is_line_range_token(lhs) && is_reserved_sel_kw(rhs))
            || (is_reserved_sel_kw(lhs) && is_line_range_token(rhs))
        {
            let (kw, rng) = if is_reserved_sel_kw(rhs) { (rhs, lhs) } else { (lhs, rhs) };
            if kw.eq_ignore_ascii_case("outline") {
                return Some(format!(
                    "Invalid ranged outline selector '{p}' on '{file_part}' — specify an explicit line range like '{file_part}:L<start>-L<end>:outline' (with 1 <= start <= end)."
                ));
            }
            return Some(format!(
                "Invalid chained selector '{p}' on '{file_part}' — do not combine line range and ':{kw}'; use '{file_part}:{kw}' or '{file_part}:{rng}'."
            ));
        }
        if is_line_range_token(lhs) || is_line_range_token(rhs) {
            return Some(format!(
                "Invalid chained selector '{p}' on '{file_part}' — do not chain symbol and line range; use '{file_part}:{lhs}' or '{file_part}:{rhs}'."
            ));
        }
        if is_reserved_sel_kw(lhs) || is_reserved_sel_kw(rhs) {
            return Some(format!(
                "Invalid chained selector '{p}' on '{file_part}' — use '{file_part}:{lhs}' or '{file_part}:{rhs}'."
            ));
        }
    }
    None
}
