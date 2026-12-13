use std::borrow::Cow;
use std::path::Path;

pub(crate) fn is_jsonc_path(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "jsonc" {
        return true;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if name.starts_with("tsconfig") || name.starts_with("jsconfig") || name == "devcontainer.json" {
        return true;
    }
    ext == "json"
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|d| matches!(d, ".vscode" | ".devcontainer"))
}

fn next_jsonc_sig_byte(b: &[u8], mut j: usize) -> Option<u8> {
    while j < b.len() {
        if b[j].is_ascii_whitespace() {
            j += 1;
            continue;
        }
        if j + 1 < b.len() && b[j] == b'/' && b[j + 1] == b'/' {
            j += 2;
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            continue;
        }
        if j + 1 < b.len() && b[j] == b'/' && b[j + 1] == b'*' {
            j += 2;
            let mut closed = false;
            while j + 1 < b.len() {
                if b[j] == b'*' && b[j + 1] == b'/' {
                    j += 2;
                    closed = true;
                    break;
                }
                j += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        return Some(b[j]);
    }
    None
}

pub(crate) fn sanitize_jsonc_trailing_commas(src: &str) -> Cow<'_, str> {
    if !src.contains(',') {
        return Cow::Borrowed(src);
    }
    let b = src.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0usize;
    let mut in_str = false;
    let mut in_line_cmt = false;
    let mut in_blk_cmt = false;
    let mut last_sig: Option<u8> = None;

    while i < b.len() {
        if in_line_cmt {
            if b[i] == b'\n' {
                in_line_cmt = false;
            }
            i += 1;
            continue;
        }
        if in_blk_cmt {
            if b[i] == b'*' && i + 1 < b.len() && b[i + 1] == b'/' {
                in_blk_cmt = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_str {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                in_str = false;
                last_sig = Some(b'"');
            }
            i += 1;
            continue;
        }
        if b[i] == b'/' && i + 1 < b.len() {
            if b[i + 1] == b'/' {
                in_line_cmt = true;
                i += 2;
                continue;
            }
            if b[i + 1] == b'*' {
                in_blk_cmt = true;
                i += 2;
                continue;
            }
        }
        if b[i] == b'"' {
            in_str = true;
            last_sig = Some(b'"');
            i += 1;
            continue;
        }
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i] == b',' {
            let prev_ok = matches!(last_sig, Some(p) if !matches!(p, b'[' | b'{' | b',' | b':'));
            if prev_ok && matches!(next_jsonc_sig_byte(b, i + 1), Some(b'}' | b']')) {
                out.get_or_insert_with(|| b.to_vec())[i] = b' ';
            } else {
                last_sig = Some(b',');
            }
            i += 1;
            continue;
        }
        last_sig = Some(b[i]);
        i += 1;
    }

    match out {
        Some(bytes) => Cow::Owned(String::from_utf8(bytes).unwrap_or_else(|_| src.to_string())),
        None => Cow::Borrowed(src),
    }
}
