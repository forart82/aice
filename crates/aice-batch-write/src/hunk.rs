use aice_governance::heredoc_targets::is_hunk_fence_line;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkBlock {
    pub search: String,
    pub replace: String,
}

pub fn has_hunk_markers(payload: &str) -> bool {
    let mut saw_open = false;
    let mut fence: Option<(u8, usize)> = None;
    for raw in payload.split('\n') {
        let t = raw.strip_suffix('\r').unwrap_or(raw).trim();
        if let Some((fch, flen)) = fence {
            if t.len() >= flen && t.bytes().all(|b| b == fch) {
                fence = None;
            }
            continue;
        }
        let fb = t.as_bytes().first().copied();
        if matches!(fb, Some(b'`' | b'~')) {
            let ch = fb.unwrap();
            let count = t.bytes().take_while(|&b| b == ch).count();
            if count >= 3 && (ch == b'~' || !t[count..].contains('`')) {
                fence = Some((ch, count));
                continue;
            }
        }
        if is_hunk_fence_line(t, b'<') {
            saw_open = true;
        } else if saw_open && (is_hunk_fence_line(t, b'=') || is_hunk_fence_line(t, b'>')) {
            return true;
        }
    }
    false
}

pub fn strip_gutter_prefix(line: &str) -> &str {
    if let Some(pos) = line.find('│') {
        let prefix = line[..pos].trim();
        if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) {
            let rest = &line[pos + '│'.len_utf8()..];
            return rest.strip_prefix(' ').unwrap_or(rest);
        }
    }
    line
}

fn is_clamped_banner(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("[Clamped L") && t.ends_with(']')
}

fn parse_line_colon_prefix(line: &str) -> Option<(&str, bool)> {
    let trimmed = line.trim_start();
    let after_l = trimmed.strip_prefix('L').unwrap_or(trimmed);
    let digit_len = after_l.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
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
    Some((body, looks_json))
}

pub fn strip_numbered_gutter_prefixes(text: &str) -> String {
    let raw_lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !is_clamped_banner(l))
        .collect();
    let has_pipe_gutter = raw_lines.iter().any(|l| {
        !l.trim().is_empty() && strip_gutter_prefix(l) != *l
    });
    if has_pipe_gutter {
        return raw_lines
            .into_iter()
            .map(strip_gutter_prefix)
            .collect::<Vec<_>>()
            .join("\n");
    }
    let non_empty: Vec<&str> = raw_lines.iter().copied().filter(|l| !l.trim().is_empty()).collect();
    let all_colon_gutter = !non_empty.is_empty()
        && non_empty
            .iter()
            .all(|l| matches!(parse_line_colon_prefix(l), Some((_, false))));
    if all_colon_gutter {
        return raw_lines
            .into_iter()
            .map(|l| {
                if l.trim().is_empty() {
                    ""
                } else {
                    parse_line_colon_prefix(l).map(|(b, _)| b).unwrap_or(l)
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    raw_lines.join("\n")
}

fn is_marker(trimmed: &str, ch: u8) -> bool {
    is_hunk_fence_line(trimmed, ch)
}

fn is_ignorable_outside_line(trimmed: &str) -> bool {
    trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHunkPayload {
    pub blocks: Vec<HunkBlock>,
    pub trailing_append: Option<String>,
}

pub fn strip_trailing_stray_hunk_fence(
    payload: &str,
    lang: aice_lang_registry::LanguageId,
) -> String {
    if matches!(
        lang,
        aice_lang_registry::LanguageId::Markdown | aice_lang_registry::LanguageId::PlainText
    ) {
        return payload.to_string();
    }
    let mut lines: Vec<&str> = payload.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines
        .last()
        .is_some_and(|l| is_marker(l.trim(), b'=') || is_marker(l.trim(), b'>'))
    {
        lines.pop();
        return lines.join("\n");
    }
    payload.to_string()
}

pub fn strip_trailing_eof_equals(payload: &str, lang: aice_lang_registry::LanguageId) -> String {
    strip_trailing_stray_hunk_fence(payload, lang)
}

pub fn extract_hunk_blocks_with_append(payload: &str) -> Result<ParsedHunkPayload, String> {
    let norm = payload.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut blocks = Vec::new();
    let mut append_lines: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if is_ignorable_outside_line(trimmed) {
            if !append_lines.is_empty() {
                append_lines.push(lines[i]);
            }
            i += 1;
            continue;
        }
        if is_marker(trimmed, b'<') {
            i += 1;
            let mut search_lines = Vec::new();
            let mut found_sep = false;
            while i < lines.len() {
                let t = lines[i].trim();
                if is_marker(t, b'=') {
                    found_sep = true;
                    i += 1;
                    break;
                }
                search_lines.push(lines[i]);
                i += 1;
            }
            if !found_sep {
                return Err(
                    "Malformed hunk: missing '===' separator inside <<< ... >>> (use <<<\\nold\\n===\\nnew\\n>>> for partial hunks, or omit <<< and >>> for full symbol replacement)".into(),
                );
            }
            // Strip a single spurious `>>>` fence immediately before `===`
            // (LLM conflating `<<< old >>> === new >>>` with `<<< old === new >>>`).
            if search_lines.len() >= 2 && is_marker(search_lines.last().unwrap().trim(), b'>') {
                search_lines.pop();
            }
            let mut repl_lines = Vec::new();
            let mut found_end = false;
            while i < lines.len() {
                let t = lines[i].trim();
                if is_marker(t, b'>') {
                    found_end = true;
                    i += 1;
                    break;
                }
                if is_marker(t, b'=') {
                    let next_sig = lines[i + 1..].iter().find(|l| !is_ignorable_outside_line(l.trim()));
                    if next_sig.is_none_or(|l| is_marker(l.trim(), b'<')) {
                        found_end = true;
                        i += 1;
                        break;
                    }
                }
                if is_marker(t, b'<') {
                    found_end = true;
                    break;
                }
                repl_lines.push(lines[i]);
                i += 1;
            }
            if !found_end {
                return Err("Malformed hunk: missing closing '>>>' marker".into());
            }
            let search = strip_numbered_gutter_prefixes(&search_lines.join("\n"));
            if search.trim().is_empty()
                || search.lines().all(|l| l.trim().is_empty() || is_marker(l.trim(), b'>'))
            {
                return Err("Malformed hunk: empty search block inside <<< ... === (include >=1 existing context line, or use === file:eof === to append)".into());
            }
            let replace = strip_numbered_gutter_prefixes(&repl_lines.join("\n"));
            blocks.push(HunkBlock { search, replace });
        } else if is_marker(trimmed, b'=') || is_marker(trimmed, b'>') {
            return Err(format!("Unexpected hunk marker '{trimmed}' outside <<< ... >>> block"));
        } else if !blocks.is_empty() {
            append_lines.push(lines[i]);
            i += 1;
        } else {
            return Err(format!(
                "Unexpected non-hunk line outside <<< ... >>> block: '{}'",
                trimmed.chars().take(60).collect::<String>()
            ));
        }
    }
    if blocks.is_empty() {
        return Err("No <<< ... === ... >>> hunk blocks found".into());
    }
    let trailing_append = if append_lines.iter().any(|l| !l.trim().is_empty()) {
        Some(append_lines.join("\n").trim_end_matches('\n').to_string())
    } else {
        None
    };
    Ok(ParsedHunkPayload { blocks, trailing_append })
}

pub fn extract_hunk_blocks(payload: &str) -> Result<Vec<HunkBlock>, String> {
    let parsed = extract_hunk_blocks_with_append(payload)?;
    if let Some(extra) = parsed.trailing_append {
        let first = extra.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        return Err(format!(
            "Unexpected non-hunk line outside <<< ... >>> block: '{}'",
            first.chars().take(60).collect::<String>()
        ));
    }
    Ok(parsed.blocks)
}

pub fn extract_empty_search_hunk_create(payload: &str) -> Option<String> {
    let norm = payload.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut i = lines.iter().position(|l| !is_ignorable_outside_line(l.trim()))?;
    if !is_marker(lines[i].trim(), b'<') {
        return None;
    }
    i += 1;
    let sep = (i..lines.len()).find(|&k| is_marker(lines[k].trim(), b'='))?;
    if lines[i..sep].iter().any(|l| !l.trim().is_empty()) {
        return None;
    }
    let end = (sep + 1..lines.len()).find(|&k| is_marker(lines[k].trim(), b'>'))?;
    if lines[end + 1..].iter().any(|l| !is_ignorable_outside_line(l.trim())) {
        return None;
    }
    let body = strip_numbered_gutter_prefixes(&lines[sep + 1..end].join("\n"));
    (!body.trim().is_empty()).then_some(body)
}
