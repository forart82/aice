use std::path::{Path, PathBuf};

pub use crate::heredoc_targets::{has_non_drive_colon_slash, has_non_drive_colon_slash_str};
pub fn split_target_selector(raw: &str) -> (&str, Option<&str>) {
    let offset = if is_drive_prefix(raw) { 2 } else { 0 };
    let tail = &raw[offset..];
    for (pos, ch) in tail.char_indices() {
        if !matches!(ch, ':' | '#') {
            continue;
        }
        let split_at = offset + pos;
        if split_at > 0 {
            let file_part = raw[..split_at].trim_end();
            let sel_part = &raw[split_at + 1..];
            if !file_part.is_empty() && is_valid_selector_tail(sel_part) {
                return (file_part, Some(sel_part));
            }
        }
    }
    (raw, None)
}

pub fn split_target_selector_in_dir<'a>(raw: &'a str, cwd: &Path) -> (&'a str, Option<&'a str>) {
    if raw.is_empty() || raw.contains('\0') {
        return (raw, None);
    }
    let exact = resolve_candidate(raw, cwd);
    if exact.exists() {
        return (raw, None);
    }
    let offset = if is_drive_prefix(raw) { 2 } else { 0 };
    let tail = &raw[offset..];
    for (pos, ch) in tail.char_indices().rev() {
        if !matches!(ch, ':' | '#') {
            continue;
        }
        let split_at = offset + pos;
        if split_at == 0 {
            continue;
        }
        let file_part = raw[..split_at].trim_end();
        let sel_part = &raw[split_at + 1..];
        if !file_part.is_empty() && is_valid_selector_tail(sel_part) && resolve_candidate(file_part, cwd).exists() {
            return (file_part, Some(sel_part));
        }
    }
    split_target_selector(raw)
}

fn resolve_candidate(raw: &str, cwd: &Path) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}

fn is_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    if bytes.len() == 2 || bytes[2] == b'\\' {
        return true;
    }
    if bytes[2] != b'/' {
        return false;
    }
    let tail = &raw[2..];
    if bytes[0].is_ascii_uppercase() {
        !matches!(regex_selector_body(tail), Some(body) if has_regex_syntax(body))
    } else {
        !is_valid_selector_tail(tail)
    }
}

fn has_regex_syntax(body: &str) -> bool {
    body.bytes().any(|b| {
        matches!(
            b,
            b'|' | b'\\' | b'*' | b'+' | b'?' | b'(' | b')' | b'[' | b']'
                | b'{' | b'}' | b'^' | b'$' | b':' | b'#'
        ) || b.is_ascii_whitespace()
    })
}

fn has_valid_unique_regex_flags(flags: &[u8]) -> bool {
    let mut seen = 0u8;
    for &b in flags {
        let bit = match b {
            b'g' => 1 << 0,
            b'i' => 1 << 1,
            b'm' => 1 << 2,
            b's' => 1 << 3,
            b'u' => 1 << 4,
            b'y' => 1 << 5,
            _ => return false,
        };
        if (seen & bit) != 0 {
            return false;
        }
        seen |= bit;
    }
    true
}

pub fn strip_selector(raw: &str) -> &str {
    split_target_selector(raw).0
}

fn regex_selector_body(sel: &str) -> Option<&str> {
    if !sel.starts_with('/') {
        return None;
    }
    let bytes = sel.as_bytes();
    let mut i = 1;
    let mut in_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' | b'\r' => return None,
            b'\\' => {
                if i + 1 >= bytes.len() {
                    return None;
                }
                i += 2;
            }
            b'[' if !in_class => {
                in_class = true;
                i += 1;
            }
            b']' if in_class => {
                in_class = false;
                i += 1;
            }
            b'/' if !in_class => {
                if i > 1 && has_valid_unique_regex_flags(&bytes[i + 1..]) {
                    return Some(&sel[1..i]);
                }
                return None;
            }
            _ => i += 1,
        }
    }
    None
}

fn is_valid_regex_selector(sel: &str) -> bool {
    regex_selector_body(sel).is_some()
}

fn is_line_range_with_dots(sel: &str) -> bool {
    let core = match sel.split_once(':') {
        Some((a, b)) if a.eq_ignore_ascii_case("outline") && !b.contains(':') => b,
        Some((a, b)) if b.eq_ignore_ascii_case("outline") && !a.contains(':') => a,
        _ => sel,
    };
    let Some((lhs, rhs)) = core.split_once("..") else { return false; };
    if rhs.contains("..") { return false; }
    let is_line = |p: &str| {
        let digits = p.strip_prefix(['L', 'l']).unwrap_or(p);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    is_line(lhs) && is_line(rhs)
}

fn is_valid_single_selector(sel: &str) -> bool {
    if sel.is_empty() {
        return false;
    }
    if sel.starts_with('/') {
        return is_valid_regex_selector(sel);
    }
    if sel.contains("..") {
        return is_line_range_with_dots(sel);
    }
    if sel.contains('/') {
        return false;
    }
    if sel.contains('\\') {
        return is_valid_php_namespace_selector(sel);
    }
    true
}

fn is_valid_php_namespace_selector(sel: &str) -> bool {
    if sel.starts_with('\\') || sel.ends_with('\\') || sel.contains("\\\\") || sel.contains(":\\") {
        return false;
    }
    sel.split('\\').all(|seg| {
        let mut chars = seg.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return false;
        }
        let mut prev_colon = false;
        for ch in chars {
            if ch == ':' {
                prev_colon = !prev_colon;
                continue;
            }
            if prev_colon {
                return false;
            }
            if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | '$')) {
                return false;
            }
        }
        !prev_colon
    })
}

pub fn is_valid_selector_tail(sel: &str) -> bool {
    if sel.is_empty() {
        return false;
    }
    let bytes = sel.as_bytes();
    let (mut start, mut i) = (0, 0);
    let (mut in_regex, mut in_class, mut in_quote) = (false, false, None);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' { i += 2; continue; }
            if b == q { in_quote = None; }
        } else if in_regex {
            match b {
                b'\\' => { i += 2; continue; }
                b'[' if !in_class => in_class = true,
                b']' if in_class => in_class = false,
                b'/' if !in_class => in_regex = false,
                _ => {}
            }
        } else {
            match b {
                b'\'' | b'"' => in_quote = Some(b),
                b'/' if i == start => in_regex = true,
                b',' => {
                    if !is_valid_single_selector(&sel[start..i]) { return false; }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    !in_regex && !in_class && in_quote.is_none() && is_valid_single_selector(&sel[start..])
}

pub fn has_regex_selector_part(sel: &str) -> bool {
    let bytes = sel.as_bytes();
    let (mut start, mut i) = (0, 0);
    let (mut in_regex, mut in_class, mut in_quote) = (false, false, None);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' { i += 2; continue; }
            if b == q { in_quote = None; }
        } else if in_regex {
            match b {
                b'\\' => { i += 2; continue; }
                b'[' if !in_class => in_class = true,
                b']' if in_class => in_class = false,
                b'/' if !in_class => in_regex = false,
                _ => {}
            }
        } else {
            match b {
                b'\'' | b'"' => in_quote = Some(b),
                b'/' if i == start => in_regex = true,
                b',' => {
                    if sel[start..i].starts_with('/') { return true; }
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    sel.get(start..).is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn push_unique_path(out: &mut Vec<PathBuf>, path: PathBuf) {
    if !out.contains(&path) {
        out.push(path);
    }
}

pub(crate) fn push_raw_target(out: &mut Vec<PathBuf>, raw: &str) {
    push_unique_path(out, PathBuf::from(strip_selector(raw)));
}

pub(crate) fn push_raw_target_in_dir(out: &mut Vec<PathBuf>, raw: &str, cwd: &Path) {
    push_unique_path(out, PathBuf::from(split_target_selector_in_dir(raw, cwd).0));
}

pub(crate) fn push_path_buf(out: &mut Vec<PathBuf>, path: &Path) {
    push_unique_path(out, path.to_path_buf());
}
