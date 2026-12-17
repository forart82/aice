use std::path::Path;

use aice_governance::heredoc_targets::is_hunk_fence_line;

pub use crate::hunk_clean::{
    strip_gutter_prefix, strip_numbered_gutter_prefixes, strip_numbered_gutter_prefixes_with_hint,
};
pub use crate::hunk_fence::{
    is_only_hunk_fences_or_blank, strip_leading_empty_hunk_fence,
    strip_stray_overwrite_hunk_fences, strip_trailing_eof_equals, strip_trailing_stray_hunk_fence,
};

const MISSING_EQ_ERR: &str = "Malformed hunk: missing '===' separator inside <<< ... >>> (use <<<\\nold\\n===\\nnew\\n>>> for partial hunks, or omit <<< and >>> for full symbol replacement)";

fn with_loc(display_path: Option<&Path>, line_no: usize, msg: &str) -> String {
    let ln = line_no.max(1);
    match display_path {
        Some(p) => format!("{}:L{ln}: {msg}", p.display()),
        None => format!("L{ln}: {msg}"),
    }
}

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
    extract_hunk_blocks_with_append_for_file(payload, None)
}

pub fn extract_hunk_blocks_with_append_for_file(
    payload: &str,
    display_path: Option<&Path>,
) -> Result<ParsedHunkPayload, String> {
    let norm = payload.replace("\r\n", "\n");
    let lines: Vec<&str> = norm.split('\n').collect();
    let mut blocks = Vec::new();
    let mut append_lines: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        let cur_ln = i + 1;
        if is_ignorable_outside_line(trimmed) {
            if !append_lines.is_empty() {
                append_lines.push(lines[i]);
            }
            i += 1;
            continue;
        }
        if is_marker(trimmed, b'<') {
            let open_ln = cur_ln;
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
                            return Err(with_loc(display_path, open_ln, MISSING_EQ_ERR));
                        }
                        _ => return Err(with_loc(display_path, open_ln, MISSING_EQ_ERR)),
                    }
                }
                search_lines.push(lines[i]);
                i += 1;
            }
            if !three_fence_done {
                if !found_sep {
                    return Err(with_loc(display_path, open_ln, MISSING_EQ_ERR));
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
                    return Err(with_loc(
                        display_path,
                        open_ln,
                        "Malformed hunk: missing closing '>>>' marker",
                    ));
                }
            }
            let (search, hint_line) =
                strip_numbered_gutter_prefixes_with_hint(&search_lines.join("\n"));
            if search.trim().is_empty()
                || search
                    .lines()
                    .all(|l| l.trim().is_empty() || is_marker(l.trim(), b'>'))
            {
                return Err(with_loc(
                    display_path,
                    open_ln,
                    "Malformed hunk: empty search block inside <<< ... === (include >=1 existing context line, or use === file:eof === to append)",
                ));
            }
            let replace = strip_numbered_gutter_prefixes(&repl_lines.join("\n"));
            blocks.push(HunkBlock { search, replace, hint_line });
        } else if !blocks.is_empty()
            && append_lines.iter().all(|l| l.trim().is_empty())
            && matches!(trimmed.to_ascii_lowercase().as_str(), ":eof" | ":end" | ":append")
        {
            let mut k = i + 1;
            while k < lines.len() && lines[k].trim().is_empty() {
                k += 1;
            }
            let mut end = lines.len();
            while end > k && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            if k >= end {
                return Err(with_loc(
                    display_path,
                    cur_ln,
                    "Cannot append empty payload after :eof (provide non-empty lines after ':eof')",
                ));
            }
            append_lines.clear();
            append_lines.extend_from_slice(&lines[k..end]);
            break;
        } else if is_marker(trimmed, b'=') || is_marker(trimmed, b'>') {
            return Err(with_loc(
                display_path,
                cur_ln,
                &format!("Unexpected hunk marker '{trimmed}' outside <<< ... >>> block"),
            ));
        } else if !blocks.is_empty() {
            append_lines.push(lines[i]);
            i += 1;
        } else {
            return Err(with_loc(
                display_path,
                cur_ln,
                &format!(
                    "Unexpected non-hunk line outside <<< ... >>> block: '{}'",
                    trimmed.chars().take(60).collect::<String>()
                ),
            ));
        }
    }
    if blocks.is_empty() {
        return Err(with_loc(display_path, 1, "No <<< ... === ... >>> hunk blocks found"));
    }
    let trailing_append = if append_lines.iter().any(|l| !l.trim().is_empty()) {
        Some(append_lines.join("\n").trim_end_matches('\n').to_string())
    } else {
        None
    };
    Ok(ParsedHunkPayload { blocks, trailing_append })
}

pub fn extract_hunk_blocks(payload: &str) -> Result<Vec<HunkBlock>, String> {
    extract_hunk_blocks_for_file(payload, None)
}

pub fn extract_hunk_blocks_for_file(
    payload: &str,
    display_path: Option<&Path>,
) -> Result<Vec<HunkBlock>, String> {
    let parsed = extract_hunk_blocks_with_append_for_file(payload, display_path)?;
    if let Some(extra) = parsed.trailing_append {
        let first = extra.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        return Err(with_loc(
            display_path,
            1,
            &format!(
                "Unexpected non-hunk line outside <<< ... >>> block: '{}'",
                first.chars().take(60).collect::<String>()
            ),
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
