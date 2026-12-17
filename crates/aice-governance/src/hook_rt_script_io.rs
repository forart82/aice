fn is_write_mode_lit(lit: &str) -> bool {
    let b = lit.as_bytes();
    if b.is_empty() {
        return false;
    }
    if matches!(b[0], b'w' | b'a' | b'x') {
        return b[1..].iter().all(|c| matches!(c, b'b' | b't' | b'+'));
    }
    b.len() >= 2 && b[0] == b'r' && b[1] == b'+' && b[2..].iter().all(|c| matches!(c, b'b' | b't'))
}

fn is_simple_filename(s: &str) -> bool {
    let Some((stem, ext)) = s.rsplit_once('.') else { return false; };
    !stem.is_empty()
        && (1..=8).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(crate) fn extract_python_node_operands(
    args: &[String],
    r_paths: &mut Vec<String>,
    w_paths: &mut Vec<String>,
) {
    if !args.iter().any(|a| a == "-c" || a == "-e") {
        return;
    }
    let script = args.join(" ");
    const IO_HINTS: &[&str] = &[
        "open(", "Path(", "write_text(", "write_bytes(", "read_text(", "read_bytes(",
        "writeFile", "readFile",
    ];
    if !IO_HINTS.iter().any(|k| script.contains(k)) {
        return;
    }
    const WR_HINTS: &[&str] = &["write_text", "write_bytes", "writeFile", "os.replace", "os.rename"];
    const CALL_HINTS: &[&str] = &[
        "open(", "Path(", "readFile(", "readFileSync(", "writeFile(", "writeFileSync(",
        "os.replace(", "os.rename(",
    ];
    const SKIP_MODES: &[&str] = &[
        "r", "w", "a", "x", "rb", "wb", "ab", "xb", "rt", "wt", "r+", "w+", "rb+", "wb+",
        "utf-8", "utf8", "ascii",
    ];
    let mut is_wr = WR_HINTS.iter().any(|k| script.contains(k));
    let mut cands = Vec::new();
    let bytes = script.as_bytes();
    for pat in CALL_HINTS {
        let mut from = 0;
        while let Some(rel) = script[from..].find(pat) {
            let mut j = from + rel + pat.len();
            from = j;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() { j += 1; }
            let kw_start = j;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') { j += 1; }
            let mut k = j;
            while k < bytes.len() && bytes[k].is_ascii_whitespace() { k += 1; }
            if k < bytes.len() && bytes[k] == b'=' {
                k += 1;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() { k += 1; }
                j = k;
            } else {
                j = kw_start;
            }
            if j < bytes.len() && (bytes[j] == b'\'' || bytes[j] == b'"') {
                let q = bytes[j];
                j += 1;
                let st = j;
                while j < bytes.len() && bytes[j] != q { j += 1; }
                if j < bytes.len() {
                    let s = &script[st..j];
                    if !cands.iter().any(|c| c == s) {
                        cands.push(s.to_string());
                    }
                }
            }
        }
    }
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            let has_str_pfx = i > 0 && matches!(bytes[i - 1], b'b' | b'B' | b'r' | b'R' | b'u' | b'U' | b'f' | b'F');
            let st = i + 1;
            let mut j = st;
            while j < bytes.len() && bytes[j] != q { j += 1; }
            if j < bytes.len() {
                let lit = &script[st..j];
                if is_write_mode_lit(lit) {
                    is_wr = true;
                }
                if !has_str_pfx && !cands.iter().any(|c| c == lit)
                    && (lit.contains('/') || lit.contains('\\') || is_simple_filename(lit))
                {
                    cands.push(lit.to_string());
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    for cand in cands {
        if !cand.is_empty()
            && !cand.starts_with(['-', '>', '<'])
            && !SKIP_MODES.contains(&cand.as_str())
            && !cand.chars().any(char::is_whitespace)
        {
            if is_wr { w_paths.push(cand); } else { r_paths.push(cand); }
        }
    }
}
