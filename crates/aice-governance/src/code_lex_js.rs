use crate::code_lex::CodeLexState;

fn is_js_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 0x80
}

fn is_js_ident_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn is_js_regex_prefix_kw(word: &str) -> bool {
    matches!(
        word,
        "return" | "throw" | "case" | "in" | "instanceof" | "typeof" | "void" | "delete"
            | "new" | "yield" | "await" | "else" | "do" | "default"
    )
}

fn is_jsx_close_slash(b: &[u8], i: usize) -> bool {
    i > 0
        && b[i - 1] == b'<'
        && b.get(i + 1)
            .is_some_and(|&c| c == b'>' || is_js_ident_start(c))
}

fn try_scan_js_regex(b: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if j >= b.len() {
        return None;
    }
    let mut in_class = false;
    while j < b.len() {
        match b[j] {
            b'\\' => {
                if j + 1 >= b.len() {
                    return None;
                }
                j += 2;
            }
            b'[' if !in_class => {
                in_class = true;
                j += 1;
            }
            b']' if in_class => {
                in_class = false;
                j += 1;
            }
            b'/' if !in_class => {
                j += 1;
                while j < b.len() && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                return Some(j);
            }
            b'\n' | b'\r' => return None,
            _ => j += 1,
        }
    }
    None
}

pub(crate) fn scan_js_token(
    line: &str,
    b: &[u8],
    i: usize,
    is_jsx: bool,
    st: &mut CodeLexState,
) -> usize {
    match b[i] {
        b' ' | b'\t' | b'\r' | 0x0b | 0x0c => i + 1,
        b'/' => {
            if !st.js_after_value
                && !(is_jsx && is_jsx_close_slash(b, i))
                && let Some(next) = try_scan_js_regex(b, i)
            {
                st.set_js_value(true);
                return next;
            }
            st.set_js_value(false);
            i + 1
        }
        b'(' => {
            st.js_ctrl_parens.push(st.js_last_ctrl_kw);
            st.set_js_value(false);
            i + 1
        }
        b')' => {
            let was_ctrl = st.js_ctrl_parens.pop().unwrap_or(false);
            st.set_js_value(!was_ctrl);
            i + 1
        }
        b']' => {
            st.set_js_value(true);
            i + 1
        }
        b'{' => {
            if let Some(d) = st.tpl.last_mut() && *d > 0 {
                *d += 1;
            }
            st.set_js_value(false);
            i + 1
        }
        b'}' => {
            if let Some(d) = st.tpl.last_mut() && *d > 0 {
                *d -= 1;
            }
            st.set_js_value(false);
            i + 1
        }
        b'+' | b'-' if b.get(i + 1) == Some(&b[i]) => {
            st.js_after_dot = false;
            st.js_last_ctrl_kw = false;
            i + 2
        }
        b'.' => {
            if b[i..].starts_with(b"...") {
                st.set_js_value(false);
                i + 3
            } else if b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                st.set_js_value(true);
                j
            } else {
                st.js_after_dot = true;
                st.js_last_ctrl_kw = false;
                i + 1
            }
        }
        b'!' => {
            if b.get(i + 1) == Some(&b'=') {
                st.js_after_value = false;
            }
            st.js_after_dot = false;
            st.js_last_ctrl_kw = false;
            i + 1
        }
        c if c.is_ascii_digit() => {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.') {
                j += 1;
            }
            st.set_js_value(true);
            j
        }
        c if is_js_ident_start(c) => {
            let mut j = i + 1;
            while j < b.len() && is_js_ident_part(b[j]) {
                j += 1;
            }
            let word = line.get(i..j).unwrap_or("");
            let after_dot = st.js_after_dot;
            st.js_after_dot = false;
            if !after_dot && is_js_regex_prefix_kw(word) {
                st.set_js_value(false);
            } else if !after_dot && matches!(word, "if" | "while" | "for" | "with") {
                st.js_after_value = true;
                st.js_last_ctrl_kw = true;
            } else {
                st.set_js_value(true);
            }
            j
        }
        _ => {
            st.set_js_value(false);
            i + 1
        }
    }
}
