use aice_governance::heredoc_targets::is_hunk_fence_line;
use aice_lang_registry::LanguageId;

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

fn parse_line_colon_prefix(line: &str) -> Option<(usize, &str, bool)> {
    let trimmed = line.trim_start();
    let after_l = trimmed.strip_prefix('L').unwrap_or(trimmed);
    let digit_len = after_l.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let line_num = after_l[..digit_len].parse::<usize>().ok()?;
    let after_num = &after_l[digit_len..];
    let after_colon = after_num.strip_prefix(':')?;
    if !after_colon.is_empty() && !after_colon.starts_with(' ') && !after_colon.starts_with('\t') {
        return None;
    }
    let body = after_colon.strip_prefix(' ').unwrap_or(after_colon);
    let val_trim = body.trim_start();
    let vt = val_trim.trim_end();
    let core = vt.trim_end_matches([',', '}', ']']).trim_end();
    let num = core.strip_prefix('-').unwrap_or(core);
    let looks_num_val = !core.is_empty()
        && num.bytes().any(|b| b.is_ascii_digit())
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'_');
    let looks_json = !trimmed.starts_with('L')
        && (val_trim.starts_with('"')
            || val_trim.starts_with('\'')
            || val_trim.starts_with('[')
            || val_trim.starts_with('{')
            || val_trim.starts_with("true")
            || val_trim.starts_with("false")
            || val_trim.starts_with("null")
            || looks_num_val
            || (vt.bytes().next().is_some_and(|b| b.is_ascii_digit())
                && vt.ends_with([',', '}'])));
    Some((line_num, body, looks_json))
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
    let non_empty: Vec<&str> = raw_lines
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let all_colon_gutter = !non_empty.is_empty()
        && non_empty
            .iter()
            .all(|l| matches!(parse_line_colon_prefix(l), Some((_, _, false))));
    if all_colon_gutter {
        let entries: Vec<(Option<usize>, &str)> = raw_lines
            .into_iter()
            .map(|l| {
                if l.trim().is_empty() {
                    (None, "")
                } else if let Some((n, body, _)) = parse_line_colon_prefix(l) {
                    ((n > 0).then_some(n), body)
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

pub fn strip_trailing_stray_hunk_fence(payload: &str, lang: LanguageId) -> String {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return payload.to_string();
    }
    let mut lines: Vec<&str> = payload.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines
        .last()
        .is_some_and(|l| is_hunk_fence_line(l.trim(), b'=') || is_hunk_fence_line(l.trim(), b'>'))
    {
        lines.pop();
        return lines.join("\n");
    }
    payload.to_string()
}

pub fn strip_trailing_eof_equals(payload: &str, lang: LanguageId) -> String {
    strip_trailing_stray_hunk_fence(payload, lang)
}

pub fn strip_leading_empty_hunk_fence(payload: &str, lang: LanguageId) -> Option<String> {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return None;
    }
    let lines: Vec<&str> = payload.split('\n').collect();
    let idx = lines.iter().position(|l| !l.trim().is_empty())?;
    if !is_hunk_fence_line(lines[idx].trim(), b'<') {
        return None;
    }
    let mut j = idx + 1;
    while j < lines.len() && lines[j].trim().is_empty() {
        j += 1;
    }
    if j >= lines.len() {
        return None;
    }
    let jt = lines[j].trim();
    if !is_hunk_fence_line(jt, b'>') && !is_hunk_fence_line(jt, b'=') {
        return None;
    }
    let mut after = j + 1;
    while after < lines.len() && lines[after].trim().is_empty() {
        after += 1;
    }
    if after >= lines.len() || !lines[after..].iter().any(|l| !l.trim().is_empty()) {
        return None;
    }
    Some(lines[after..].join("\n"))
}

pub fn strip_stray_overwrite_hunk_fences(payload: &str, lang: LanguageId) -> String {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return payload.to_string();
    }
    let after_lead = strip_leading_empty_hunk_fence(payload, lang)
        .unwrap_or_else(|| payload.to_string());
    let after_both = strip_trailing_stray_hunk_fence(&after_lead, lang);
    if !payload.trim().is_empty() && after_both.trim().is_empty() {
        return payload.to_string();
    }
    after_both
}

pub fn is_only_hunk_fences_or_blank(payload: &str) -> bool {
    payload.split('\n').all(|l| {
        let t = l.trim();
        t.is_empty()
            || is_hunk_fence_line(t, b'<')
            || is_hunk_fence_line(t, b'=')
            || is_hunk_fence_line(t, b'>')
    })
}
