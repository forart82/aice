pub(crate) fn css_decl_has_missing_semi(s: &str, is_custom_prop: bool) -> bool {
    if is_custom_prop && !s.contains('\n') {
        return false;
    }
    let b = s.as_bytes();
    let (mut i, mut depth, mut quote, mut colons) = (0usize, 0usize, None, 0usize);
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
            if let Some(end) = s[i + 2..].find("*/") {
                i += 2 + end + 2;
                continue;
            }
            break;
        }
        if is_css_url_open(b, i) {
            i = skip_css_url_call(b, i + 4);
            continue;
        }
        match b[i] {
            b'\'' | b'"' => quote = Some(b[i]),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b':' if !is_custom_prop && depth == 0 => {
                colons += 1;
                if colons > 1 {
                    return true;
                }
            }
            b'\n' if is_custom_prop && depth == 0 && starts_with_css_prop_colon(b, i + 1) => {
                return true;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn starts_with_css_prop_colon(b: &[u8], mut i: usize) -> bool {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r') {
        i += 1;
    }
    if i >= b.len() || !(b[i].is_ascii_alphabetic() || b[i] == b'-' || b[i] == b'_') {
        return false;
    }
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_')) {
        i += 1;
    }
    while i < b.len() && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    i < b.len() && b[i] == b':' && b.get(i + 1) != Some(&b':')
}

pub(crate) fn is_css_url_open(b: &[u8], i: usize) -> bool {
    if i + 4 > b.len() {
        return false;
    }
    let prev_ok = i == 0 || (!b[i - 1].is_ascii_alphanumeric() && b[i - 1] != b'-' && b[i - 1] != b'_');
    prev_ok
        && b[i].eq_ignore_ascii_case(&b'u')
        && b[i + 1].eq_ignore_ascii_case(&b'r')
        && b[i + 2].eq_ignore_ascii_case(&b'l')
        && b[i + 3] == b'('
}

fn skip_css_url_call(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
        let q = b[i];
        i += 1;
        while i < b.len() {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == q {
                i += 1;
                break;
            }
            i += 1;
        }
        while i < b.len() {
            if b[i] == b')' {
                return i + 1;
            }
            i += 1;
        }
        return b.len();
    }
    let mut paren_depth = 1usize;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        match b[i] {
            b'(' => paren_depth += 1,
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}
