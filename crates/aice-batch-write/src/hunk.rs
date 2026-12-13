use aice_governance::heredoc_targets::is_hunk_fence_line;

pub use crate::hunk_clean::{
    strip_gutter_prefix, strip_numbered_gutter_prefixes, strip_numbered_gutter_prefixes_with_hint,
};
pub use crate::hunk_fence::{
    is_only_hunk_fences_or_blank, strip_leading_empty_hunk_fence,
    strip_stray_overwrite_hunk_fences, strip_trailing_eof_equals, strip_trailing_stray_hunk_fence,
};

const MISSING_EQ_ERR: &str = "Malformed hunk: missing '===' separator inside <<< ... >>> (use <<<\\nold\\n===\\nnew\\n>>> for partial hunks, or omit <<< and >>> for full symbol replacement)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkBlock {
    pub search: String,
    pub replace: String,
    pub hint_line: Option<usize>,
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
            let mut repl_lines = Vec::new();
            let mut found_sep = false;
            let mut three_fence_done = false;
            while i < lines.len() {
                let t = lines[i].trim();
                if is_marker(t, b'=') {
                    found_sep = true;
                    i += 1;
                    break;
                }
                if is_marker(t, b'>') {
                    let next_sig = (i + 1..lines.len()).find(|&k| !lines[k].trim().is_empty());
                    match next_sig {
                        Some(k) if is_marker(lines[k].trim(), b'=') => {
                            found_sep = true;
                            i = k + 1;
                            break;
                        }
                        Some(k)
                            if !is_marker(lines[k].trim(), b'<')
                                && !is_marker(lines[k].trim(), b'>') =>
                        {
                            let first_marker = (k + 1..lines.len()).find(|&m| {
                                let mt = lines[m].trim();
                                is_marker(mt, b'<') || is_marker(mt, b'=') || is_marker(mt, b'>')
                            });
                            if let Some(end_gt) = first_marker
                                && is_marker(lines[end_gt].trim(), b'>')
                            {
                                repl_lines.extend_from_slice(&lines[i + 1..end_gt]);
                                three_fence_done = true;
                                i = end_gt + 1;
                                break;
                            }
                            return Err(MISSING_EQ_ERR.into());
                        }
                        _ => return Err(MISSING_EQ_ERR.into()),
                    }
                }
                search_lines.push(lines[i]);
                i += 1;
            }
            if !three_fence_done {
                if !found_sep {
                    return Err(MISSING_EQ_ERR.into());
                }
                let mut found_end = false;
                while i < lines.len() {
                    let t = lines[i].trim();
                    if is_marker(t, b'>') {
                        found_end = true;
                        i += 1;
                        break;
                    }
                    if is_marker(t, b'=') {
                        let next_sig = lines[i + 1..]
                            .iter()
                            .find(|l| !is_ignorable_outside_line(l.trim()));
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
            }
            let (search, hint_line) =
                strip_numbered_gutter_prefixes_with_hint(&search_lines.join("\n"));
            if search.trim().is_empty()
                || search
                    .lines()
                    .all(|l| l.trim().is_empty() || is_marker(l.trim(), b'>'))
            {
                return Err("Malformed hunk: empty search block inside <<< ... === (include >=1 existing context line, or use === file:eof === to append)".into());
            }
            let replace = strip_numbered_gutter_prefixes(&repl_lines.join("\n"));
            blocks.push(HunkBlock { search, replace, hint_line });
        } else if !blocks.is_empty()
            && append_lines.iter().all(|l| l.trim().is_empty())
            && matches!(trimmed.to_ascii_lowercase().as_str(), ":eof" | ":end" | ":append")
        {
            let mut k = i + 1;
            while k < lines.len() {
                let kt = lines[k].trim();
                if kt.is_empty() || is_marker(kt, b'<') || is_marker(kt, b'=') || is_marker(kt, b'>') {
                    k += 1;
                } else {
                    break;
                }
            }
            let mut end = lines.len();
            while end > k {
                let et = lines[end - 1].trim();
                if et.is_empty() || is_marker(et, b'>') || is_marker(et, b'=') || is_marker(et, b'<') {
                    end -= 1;
                } else {
                    break;
                }
            }
            if k >= end || !lines[k..end].iter().any(|l| !l.trim().is_empty()) {
                return Err("Cannot append empty payload after :eof (provide non-empty lines after ':eof' without empty <<< / === / >>> fences)".into());
            }
            append_lines.clear();
            append_lines.extend_from_slice(&lines[k..end]);
            break;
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

pub fn extract_new_file_hunk_create_body(
    payload: &str,
    lang: aice_lang_registry::LanguageId,
) -> Option<String> {
    extract_empty_search_hunk_create(payload).or_else(|| {
        strip_leading_empty_hunk_fence(payload, lang)
            .map(|s| strip_trailing_stray_hunk_fence(&s, lang))
            .filter(|s| !s.trim().is_empty())
    })
}
