//! Cycle-free structural syntax validator for `.aice` (AICE IR) files.

use crate::r5::checks::ErrorSpan;

pub(crate) fn verify_aice_spans(src: &str) -> Vec<ErrorSpan> {
    let mut errors = Vec::new();
    let mut delim_stack: Vec<(u8, usize, usize)> = Vec::new();
    let mut indent_stack: Vec<usize> = vec![0];
    let mut in_triple: Option<usize> = None;
    let mut pending_block: Option<(usize, usize)> = None;

    for (idx, raw_line) in src.lines().enumerate() {
        let ln = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if let Some(_open_ln) = in_triple {
            if let Some(after) = consume_triple_close(line) {
                in_triple = None;
                scan_line_tokens(after, ln, line.len() - after.len(), &mut delim_stack, &mut in_triple, &mut errors);
            }
            continue;
        }

        let (indent, mixed_ws) = measure_indent(line);
        let code = strip_aice_comment(&line[indent..]).trim();
        if code.is_empty() {
            continue;
        }
        if mixed_ws {
            errors.push(mk_err(ln, 1, "Mixed tabs and spaces in AICE indentation".into()));
        }

        let at_stmt_level = delim_stack.is_empty();
        if at_stmt_level {
            if let Some((hdr_ln, hdr_ind)) = pending_block.take()
                && indent <= hdr_ind
            {
                errors.push(mk_err(hdr_ln, hdr_ind + 1, "Expected indented block after ':'".into()));
            }
            check_indent_stack(ln, indent, &mut indent_stack, &mut errors);
            check_aice_header(code, ln, indent + 1, &mut errors);
        }

        scan_line_tokens(line, ln, 0, &mut delim_stack, &mut in_triple, &mut errors);

        if in_triple.is_none()
            && delim_stack.is_empty()
            && code.ends_with(':')
            && !code.ends_with("::")
            && !code.ends_with(":=")
            && !code.ends_with("::=")
        {
            pending_block = Some((ln, indent));
        }
    }

    if let Some(open_ln) = in_triple {
        errors.push(mk_err(open_ln, 1, "Unterminated triple-quoted string literal".into()));
    }
    if let Some((hdr_ln, hdr_ind)) = pending_block {
        errors.push(mk_err(hdr_ln, hdr_ind + 1, "Expected indented block after ':'".into()));
    }
    for (op, open_ln, open_col) in delim_stack {
        errors.push(mk_err(open_ln, open_col, format!("Unclosed delimiter '{}'", op as char)));
    }
    errors
}

fn measure_indent(line: &str) -> (usize, bool) {
    let (mut sp, mut tb) = (0usize, 0usize);
    for b in line.bytes() {
        match b {
            b' ' => sp += 1,
            b'\t' => tb += 1,
            _ => break,
        }
    }
    (sp + tb, sp > 0 && tb > 0)
}

fn check_indent_stack(ln: usize, indent: usize, stack: &mut Vec<usize>, errors: &mut Vec<ErrorSpan>) {
    let top = *stack.last().unwrap_or(&0);
    if indent > top {
        stack.push(indent);
    } else if indent < top {
        while stack.len() > 1 && *stack.last().unwrap_or(&0) > indent { stack.pop(); }
        if *stack.last().unwrap_or(&0) != indent {
            errors.push(mk_err(ln, 1, format!("Inconsistent indentation width {indent}")));
        }
    }
}

fn check_aice_header(code: &str, ln: usize, col: usize, errors: &mut Vec<ErrorSpan>) {
    if code.starts_with("<<<<<<<") || code.starts_with("=======") || code.starts_with(">>>>>>>") {
        errors.push(mk_err(ln, col, "Unresolved merge conflict marker in AICE file".into()));
        return;
    }
    if code.starts_with("===") || code.starts_with("???") {
        errors.push(mk_err(ln, col, "Unexpected stray punctuation at start of AICE statement".into()));
        return;
    }
    if let Some(rest) = strip_kw_prefix(code, "module") {
        let name = rest.trim();
        if name.is_empty() || !name.as_bytes()[0].is_ascii_alphabetic() {
            errors.push(mk_err(ln, col, "Invalid or missing module name after 'module'".into()));
            return;
        }
    }
    let body = strip_visibility(code);
    if let Some(after_async) = strip_kw_prefix(body, "async") {
        let t = after_async.trim_start();
        let valid_async = strip_kw_prefix(t, "fn").is_some()
            || strip_kw_prefix(t, "with").is_some()
            || strip_kw_prefix(t, "for").is_some()
            || strip_kw_prefix(t, "move").is_some()
            || t.starts_with('{')
            || t.starts_with(":=")
            || t.starts_with("::=");
        if !valid_async {
            errors.push(mk_err(ln, col, "Invalid construct after 'async'".into()));
            return;
        }
    }
    let fn_rest = strip_kw_prefix(body, "async").map(str::trim_start).unwrap_or(body);
    if let Some(after_fn) = strip_kw_prefix(fn_rest, "fn") {
        let t = after_fn.trim();
        if !t.starts_with(":=") && !t.starts_with("::=") {
            let name = t.split(['(', '<', ':', ' ', '\t']).next().unwrap_or("");
            if name.is_empty() || !is_aice_ident_start(name.as_bytes()[0]) || !t.contains('(') {
                errors.push(mk_err(ln, col, "Malformed 'fn' declaration (expected name and '(')".into()));
                return;
            }
        }
    }
    for kw in ["class", "struct", "interface", "trait", "enum", "type"] {
        if let Some(after) = strip_kw_prefix(body, kw) {
            let t = after.trim();
            if !t.starts_with(":=") && !t.starts_with("::=") {
                let name = t.split(['(', '<', ':', '{', ' ', '\t', '=']).next().unwrap_or("");
                if name.is_empty() || !is_aice_ident_start(name.as_bytes()[0]) {
                    errors.push(mk_err(ln, col, format!("Missing identifier name after '{kw}'")));
                    return;
                }
            }
        }
    }
    if code.ends_with(":=") || code.ends_with("::=") {
        errors.push(mk_err(ln, col, "Incomplete binding: missing expression after assignment operator".into()));
    }
}

fn strip_visibility(mut code: &str) -> &str {
    while let Some(rest) = ["pub", "priv", "prot", "pkg", "abstract"]
        .into_iter()
        .find_map(|vis| strip_kw_prefix(code, vis))
    {
        code = rest.trim_start();
    }
    code
}

fn strip_kw_prefix<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

fn is_aice_comment_hash(b: &[u8], i: usize) -> bool {
    b[i] == b'#' && b.get(i + 1) != Some(&b'[') && (i == 0 || b[i - 1].is_ascii_whitespace())
}

fn is_aice_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn strip_aice_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let (mut i, mut in_dq, mut in_sq) = (0usize, false, false);
    while i < b.len() {
        if in_dq {
            if b[i] == b'\\' && i + 1 < b.len() { i += 2; continue; }
            if b[i] == b'"' { in_dq = false; }
        } else if in_sq {
            if b[i] == b'\\' && i + 1 < b.len() { i += 2; continue; }
            if b[i] == b'\'' { in_sq = false; }
        } else if b[i..].starts_with(b"\"\"\"") {
            if let Some(after) = consume_triple_close(&line[i + 3..]) {
                i = line.len() - after.len();
                continue;
            }
            return line;
        } else if b[i] == b'"' {
            in_dq = true;
        } else if b[i] == b'\'' && !is_lifetime_quote(b, i) {
            in_sq = true;
        } else if b[i..].starts_with(b"//") || is_aice_comment_hash(b, i) {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn scan_line_tokens(
    line: &str,
    ln: usize,
    base_col: usize,
    stack: &mut Vec<(u8, usize, usize)>,
    in_triple: &mut Option<usize>,
    errors: &mut Vec<ErrorSpan>,
) {
    let b = line.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i..].starts_with(b"//") || is_aice_comment_hash(b, i) {
            break;
        }
        if b[i..].starts_with(b"\"\"\"") {
            i += 3;
            if let Some(after) = consume_triple_close(&line[i..]) {
                i = line.len() - after.len();
                continue;
            }
            *in_triple = Some(ln);
            return;
        }
        if b[i] == b'"' || (b[i] == b'\'' && !is_lifetime_quote(b, i)) {
            let (q, start_col) = (b[i], base_col + i + 1);
            if !consume_single_line_quote(b, &mut i, q) {
                let msg = if q == b'"' { "Unterminated string literal" } else { "Unterminated single-quoted literal" };
                errors.push(mk_err(ln, start_col, msg.into()));
            }
            continue;
        }
        if matches!(b[i], b'(' | b'[' | b'{') {
            stack.push((b[i], ln, base_col + i + 1));
        } else if matches!(b[i], b')' | b']' | b'}') {
            let want = match b[i] { b')' => b'(', b']' => b'[', _ => b'{' };
            match stack.last() {
                Some(&(op, _, _)) if op == want => { stack.pop(); }
                Some(&(op, _, _)) => errors.push(mk_err(
                    ln,
                    base_col + i + 1,
                    format!("Mismatched closing delimiter '{}' for '{}'", b[i] as char, op as char),
                )),
                None => errors.push(mk_err(
                    ln,
                    base_col + i + 1,
                    format!("Unmatched closing delimiter '{}'", b[i] as char),
                )),
            }
        }
        i += 1;
    }
}

fn consume_single_line_quote(b: &[u8], i: &mut usize, q: u8) -> bool {
    *i += 1;
    while *i < b.len() {
        if b[*i] == b'\\' && *i + 1 < b.len() { *i += 2; continue; }
        if b[*i] == q { *i += 1; return true; }
        *i += 1;
    }
    false
}

fn consume_triple_close(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() { i += 2; continue; }
        if b[i..].starts_with(b"\"\"\"") {
            return Some(&s[i + 3..]);
        }
        i += 1;
    }
    None
}

fn is_lifetime_quote(b: &[u8], i: usize) -> bool {
    let Some(&n1) = b.get(i + 1) else { return false; };
    if !(n1.is_ascii_alphabetic() || n1 == b'_') {
        return false;
    }
    let mut j = i + 2;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
        j += 1;
    }
    b.get(j) != Some(&b'\'')
}

fn mk_err(line: usize, column: usize, message: String) -> ErrorSpan {
    ErrorSpan { line, column, end_line: line, message }
}
