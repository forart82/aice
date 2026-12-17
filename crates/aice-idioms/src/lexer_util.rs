fn is_char_lit_at(src: &str, pos: usize) -> bool {
    let b = src.as_bytes();
    if b.get(pos) != Some(&b'\'') {
        return false;
    }
    let Some(&first) = b.get(pos + 1) else {
        return false;
    };
    if first == b'\'' || first == b'\n' || first == b'\r' {
        return false;
    }
    if first == b'\\' {
        let mut j = pos + 2;
        while j < b.len() && j < pos + 14 && b[j] != b'\n' && b[j] != b'\'' {
            j += 1;
        }
        return b.get(j) == Some(&b'\'');
    }
    src[pos + 1..]
        .chars()
        .next()
        .is_some_and(|ch| b.get(pos + 1 + ch.len_utf8()) == Some(&b'\''))
}

/// Returns true if `'` at `pos` is a Rust lifetime/label tick (`'a`, `'static`, `'_`, `'outer:`)
/// rather than a quoted string or char literal.
pub(crate) fn is_rust_lifetime_tick(src: &str, pos: usize, lang: Option<&str>) -> bool {
    if lang.is_some_and(|l| !l.eq_ignore_ascii_case("rust")) {
        return false;
    }
    let b = src.as_bytes();
    if b.get(pos) != Some(&b'\'')
        || (b.get(pos + 1) == Some(&b'\'') && b.get(pos + 2) == Some(&b'\''))
        || is_char_lit_at(src, pos)
    {
        return false;
    }
    let Some(&first) = b.get(pos + 1) else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    let mut end = pos + 2;
    while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'_') {
        end += 1;
    }
    if b.get(end) == Some(&b'\'') {
        return false;
    }
    if lang.is_some_and(|l| l.eq_ignore_ascii_case("rust")) {
        return true;
    }
    let prev_non_ws = src[..pos].bytes().rev().find(|c| !matches!(c, b' ' | b'\t'));
    if matches!(prev_non_ws, Some(b'&' | b'<' | b'+')) {
        return true;
    }
    let mut scan = end;
    while scan < b.len() && b[scan] != b'\n' {
        if b[scan] == b'\\' && scan + 1 < b.len() {
            scan += 2;
            continue;
        }
        if b[scan] == b'\'' {
            return false;
        }
        scan += 1;
    }
    true
}
