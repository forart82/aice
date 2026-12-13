use std::borrow::Cow;

use crate::r5::checks_css_colons::is_css_url_open;

pub(crate) fn sanitize_css_for_treesitter(src: &str) -> Cow<'_, str> {
    if !src.contains(':') {
        return Cow::Borrowed(src);
    }
    let b = src.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;

    while i < b.len() {
        if let Some(q) = quote {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            if let Some(end) = src[i + 2..].find("*/") {
                i += 2 + end + 2;
                continue;
            }
            break;
        }
        if b[i] == b'\'' || b[i] == b'"' {
            quote = Some(b[i]);
            i += 1;
            continue;
        }
        if is_css_url_open(b, i) {
            if let Some((start, end)) = valid_unquoted_url_span(b, i + 4) {
                if b[start..end].iter().any(|&c| !c.is_ascii_alphanumeric() && c != b'.' && c != b'-' && c != b'_' && c != b'/') {
                    let buf = out.get_or_insert_with(|| b.to_vec());
                    buf[start] = b'u';
                    for byte in &mut buf[start + 1..end] {
                        *byte = b' ';
                    }
                }
                i = end + 1;
                continue;
            }
            i += 4;
            continue;
        }
        if b[i] == b'-'
            && i + 1 < b.len()
            && b[i + 1] == b'-'
            && is_custom_prop_start(b, i)
            && let Some((val_start, val_end, next_i)) = custom_prop_colon_value(b, i)
        {
            if b[val_start..val_end].contains(&b':') {
                let buf = out.get_or_insert_with(|| b.to_vec());
                let mut wrote = false;
                for byte in &mut buf[val_start..val_end] {
                    if *byte != b'\n' && *byte != b'\r' {
                        *byte = if !wrote { wrote = true; b'v' } else { b' ' };
                    }
                }
            }
            i = next_i;
            continue;
        }
        i += 1;
    }

    match out {
        Some(bytes) => Cow::Owned(String::from_utf8(bytes).unwrap_or_else(|_| src.to_string())),
        None => Cow::Borrowed(src),
    }
}

fn valid_unquoted_url_span(b: &[u8], mut i: usize) -> Option<(usize, usize)> {
    while i < b.len() && b[i].is_ascii_whitespace() && b[i] != b'\n' && b[i] != b'\r' {
        i += 1;
    }
    if i >= b.len() || matches!(b[i], b'"' | b'\'' | b')' | b'\n' | b'\r') {
        return None;
    }
    let start = i;
    let mut last_non_ws = start;
    while i < b.len() {
        if b[i] == b'\\' {
            if i + 1 >= b.len() || matches!(b[i + 1], b'\n' | b'\r') {
                return None;
            }
            last_non_ws = i + 2;
            i += 2;
            continue;
        }
        if b[i] == b')' {
            return (last_non_ws > start).then_some((start, last_non_ws));
        }
        if matches!(b[i], b'"' | b'\'' | b'(' | b'\n' | b'\r') || b[i].is_ascii_control() {
            return None;
        }
        if b[i].is_ascii_whitespace() {
            let mut k = i;
            while k < b.len() && b[k].is_ascii_whitespace() && b[k] != b'\n' && b[k] != b'\r' {
                k += 1;
            }
            if k < b.len() && b[k] == b')' {
                return (last_non_ws > start).then_some((start, last_non_ws));
            }
            return None;
        }
        last_non_ws = i + 1;
        i += 1;
    }
    None
}

fn is_custom_prop_start(b: &[u8], i: usize) -> bool {
    let mut k = i;
    while k > 0 && b[k - 1].is_ascii_whitespace() {
        k -= 1;
    }
    k == 0 || matches!(b[k - 1], b'{' | b';')
}

fn custom_prop_colon_value(b: &[u8], start: usize) -> Option<(usize, usize, usize)> {
    let mut i = start + 2;
    let mut has_ident = false;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_')) {
        has_ident = true;
        i += 1;
    }
    if !has_ident {
        return None;
    }
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= b.len() || b[i] != b':' {
        return None;
    }
    i += 1;
    let val_start = i;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut saw_nl = false;
    while i < b.len() {
        if let Some(q) = quote {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            let mut j = i + 2;
            let mut closed = false;
            while j + 1 < b.len() {
                if b[j] == b'*' && b[j + 1] == b'/' {
                    i = j + 2;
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
        match b[i] {
            b'\'' | b'"' => quote = Some(b[i]),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => {
                depth = depth.checked_sub(1)?;
            }
            b'}' => {
                if depth == 0 {
                    let val_end = trim_ws_end(b, val_start, i);
                    return (val_end > val_start && !saw_nl).then_some((val_start, val_end, i));
                }
                depth -= 1;
            }
            b';' if depth == 0 => {
                let val_end = trim_ws_end(b, val_start, i);
                return (val_end > val_start && !saw_nl).then_some((val_start, val_end, i + 1));
            }
            b'\n' if depth == 0 => saw_nl = true,
            _ => {}
        }
        i += 1;
    }
    None
}

fn trim_ws_end(b: &[u8], start: usize, mut end: usize) -> usize {
    while end > start && b[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    end
}
