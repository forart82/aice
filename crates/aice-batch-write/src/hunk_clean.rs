fn parse_pipe_gutter_prefix(line: &str) -> Option<(usize, &str)> {
    let pos = line.find('│')?;
    let prefix = line[..pos].trim();
    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let line_num = prefix.parse::<usize>().ok()?;
    let rest = &line[pos + '│'.len_utf8()..];
    Some((line_num, rest.strip_prefix(' ').unwrap_or(rest)))
}

pub fn strip_gutter_prefix(line: &str) -> &str {
    parse_pipe_gutter_prefix(line).map_or(line, |(_, rest)| rest)
}

fn is_clamped_banner(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("[Clamped L") && t.ends_with(']')
}

struct ColonLine<'a> {
    num: usize,
    digit_len: usize,
    lead_ws_len: usize,
    has_l: bool,
    body: &'a str,
    looks_data: bool,
}

fn starts_with_code_keyword(val_trim: &str) -> bool {
    const STMT_KW: &[&str] = &["return", "break", "continue"];
    if STMT_KW.iter().any(|kw| {
        val_trim.strip_prefix(kw).is_some_and(|r| {
            r.is_empty() || r.starts_with(char::is_whitespace) || r.starts_with(';')
        })
    }) {
        return true;
    }
    const KW: &[&str] = &[
        "let", "const", "var", "fn", "pub", "def", "func", "if", "else", "for", "while",
        "match", "import", "from", "export", "use", "package", "type", "struct", "class",
        "async", "await", "throw", "raise", "yield",
    ];
    KW.iter().any(|kw| {
        val_trim
            .strip_prefix(kw)
            .is_some_and(|r| r.starts_with(char::is_whitespace))
    })
}

fn looks_like_data_or_map_value(body: &str, has_l: bool) -> bool {
    if has_l {
        return false;
    }
    let val_trim = body.trim();
    if val_trim.is_empty() {
        return false;
    }
    let core = val_trim.trim_end_matches([',', '}', ']']).trim_end();
    let num = core.strip_prefix('-').unwrap_or(core);
    let looks_num_val = !core.is_empty()
        && num.bytes().any(|b| b.is_ascii_digit())
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'_');
    let looks_json = val_trim.starts_with(['"', '\'', '[', '{'])
        || matches!(
            val_trim.trim_end_matches(',').trim(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
        )
        || val_trim.starts_with("true")
        || val_trim.starts_with("false")
        || val_trim.starts_with("null")
        || looks_num_val
        || (val_trim.bytes().next().is_some_and(|b| b.is_ascii_digit())
            && val_trim.ends_with([',', '}']));
    if looks_json || val_trim.ends_with([',', '{', '[']) {
        return true;
    }
    !val_trim.ends_with(';') && !val_trim.contains('=') && !starts_with_code_keyword(val_trim)
}

fn parse_line_colon_prefix(line: &str) -> Option<ColonLine<'_>> {
    let lead_ws_len = line.len() - line.trim_start().len();
    let trimmed = &line[lead_ws_len..];
    let has_l = trimmed.starts_with('L');
    let after_l = if has_l { &trimmed[1..] } else { trimmed };
    let digit_len = after_l.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let line_num = after_l[..digit_len].parse::<usize>().ok()?;
    let after_colon = after_l[digit_len..].strip_prefix(':')?;
    if !after_colon.is_empty() && !after_colon.starts_with(' ') && !after_colon.starts_with('\t') {
        return None;
    }
    let body = after_colon.strip_prefix(' ').unwrap_or(after_colon);
    let looks_data = looks_like_data_or_map_value(body, has_l);
    Some(ColonLine {
        num: line_num,
        digit_len,
        lead_ws_len,
        has_l,
        body,
        looks_data,
    })
}

fn first_non_blank_hint(entries: &[(Option<usize>, &str)]) -> Option<usize> {
    let first_nb = entries.iter().position(|(_, s)| !s.trim().is_empty())?;
    if let Some(n) = entries[first_nb].0 {
        return Some(n);
    }
    for idx in (0..first_nb).rev() {
        if let Some(n) = entries[idx].0 {
            return Some(n + (first_nb - idx));
        }
    }
    None
}

fn is_valid_colon_gutter_block(raw_lines: &[&str]) -> bool {
    let mut parsed: Vec<(usize, ColonLine<'_>)> = Vec::new();
    for (idx, &l) in raw_lines.iter().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let Some(c) = parse_line_colon_prefix(l) else {
            return false;
        };
        if c.looks_data {
            return false;
        }
        parsed.push((idx, c));
    }
    if parsed.is_empty() {
        return false;
    }
    let all_l = parsed.iter().all(|(_, c)| c.has_l);
    if !all_l {
        let Some((_, col0)) = parsed.iter().find(|(_, c)| c.lead_ws_len == 0) else {
            return false;
        };
        let aligned_width = col0.digit_len;
        if parsed
            .iter()
            .any(|(_, c)| c.lead_ws_len > 0 && (c.lead_ws_len + c.digit_len != aligned_width))
        {
            return false;
        }
    }
    if parsed.len() >= 2 {
        for w in parsed.windows(2) {
            let (i0, ref c0) = w[0];
            let (i1, ref c1) = w[1];
            if c1.num != c0.num + (i1 - i0) {
                return false;
            }
        }
    }
    true
}

pub fn strip_numbered_gutter_prefixes_with_hint(text: &str) -> (String, Option<usize>) {
    let raw_lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !is_clamped_banner(l))
        .collect();
    let has_pipe_gutter = raw_lines
        .iter()
        .any(|l| !l.trim().is_empty() && parse_pipe_gutter_prefix(l).is_some());
    if has_pipe_gutter {
        let entries: Vec<(Option<usize>, &str)> = raw_lines
            .into_iter()
            .map(|l| match parse_pipe_gutter_prefix(l) {
                Some((n, rest)) => ((n > 0).then_some(n), rest),
                None => (None, l),
            })
            .collect();
        let hint = first_non_blank_hint(&entries);
        let joined = entries.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n");
        return (joined, hint);
    }
    if is_valid_colon_gutter_block(&raw_lines) {
        let entries: Vec<(Option<usize>, &str)> = raw_lines
            .into_iter()
            .map(|l| {
                if l.trim().is_empty() {
                    (None, "")
                } else if let Some(c) = parse_line_colon_prefix(l) {
                    ((c.num > 0).then_some(c.num), c.body)
                } else {
                    (None, l)
                }
            })
            .collect();
        let hint = first_non_blank_hint(&entries);
        let joined = entries.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join("\n");
        return (joined, hint);
    }
    (raw_lines.join("\n"), None)
}

pub fn strip_numbered_gutter_prefixes(text: &str) -> String {
    strip_numbered_gutter_prefixes_with_hint(text).0
}
