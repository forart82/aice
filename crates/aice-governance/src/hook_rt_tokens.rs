use crate::hook_rt_cfg::WRAPPER_CMDS;

pub(crate) const SHELL_CONTROL_KWS: &[&str] = &[
    "do", "then", "else", "elif", "if", "while", "until", "!", "done", "fi",
];

#[derive(Debug, Clone)]
pub(crate) struct ParsedSeg {
    pub(crate) env_assigns: Vec<String>,
    pub(crate) cmd: String,
    pub(crate) args: Vec<String>,
    pub(crate) read_redirs: Vec<String>,
    pub(crate) write_redirs: Vec<String>,
    pub(crate) write_pairs: Vec<(String, String)>,
}

pub(crate) fn split_unquoted_redirs(seg: &str) -> String {
    let chars: Vec<char> = seg.chars().collect();
    let (mut out, mut quote, mut esc, mut i) = (Vec::<char>::new(), None::<char>, false, 0usize);
    while i < chars.len() {
        let ch = chars[i];
        if esc { out.push(ch); esc = false; i += 1; continue; }
        if quote == Some('\'') { if ch == '\'' { quote = None; } out.push(ch); i += 1; continue; }
        if ch == '\\' { esc = true; out.push(ch); i += 1; continue; }
        if quote == Some('"') { if ch == '"' { quote = None; } out.push(ch); i += 1; continue; }
        if ch == '\'' || ch == '"' { quote = Some(ch); out.push(ch); i += 1; continue; }
        let next = chars.get(i + 1).copied();
        let next2 = chars.get(i + 2).copied();
        if ch == '<' && next == Some('<') {
            out.push('<'); out.push('<'); i += 2; continue;
        }
        let op_len = match (ch, next, next2) {
            ('&', Some('>'), Some('>')) => 3,
            ('>', Some('>'), _) | ('>', Some('|'), _) | ('<', Some('>'), _) | ('&', Some('>'), _)
            | ('>', Some('&'), _) | ('<', Some('&'), _) => 2,
            ('<' | '>', _, _) => 1,
            _ => 0,
        };
        if op_len > 0 {
            let mut k = out.len();
            while k > 0 && out[k - 1].is_ascii_digit() { k -= 1; }
            let is_fd = k < out.len() && (k == 0 || out[k - 1].is_whitespace());
            if let Some(&last) = out.last()
                && !last.is_whitespace() && !is_fd
            {
                out.push(' ');
            }
            for step in 0..op_len { out.push(chars[i + step]); }
            i += op_len;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out.into_iter().collect()
}

pub(crate) fn shlex_split(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let (mut toks, mut cur, mut has_tok, mut i) = (Vec::new(), String::new(), false, 0usize);
    let mut quote = None::<char>;
    while i < chars.len() {
        let ch = chars[i];
        match quote {
            Some('\'') => {
                if ch == '\'' { quote = None; } else { cur.push(ch); }
                has_tok = true;
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' && i + 1 < chars.len()
                    && matches!(chars[i + 1], '"' | '\\' | '$' | '`' | '\n')
                {
                    i += 1;
                    if chars[i] != '\n' { cur.push(chars[i]); }
                } else {
                    cur.push(ch);
                }
                has_tok = true;
            }
            None => {
                if ch.is_whitespace() {
                    if has_tok {
                        toks.push(std::mem::take(&mut cur));
                        has_tok = false;
                    }
                } else if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    has_tok = true;
                } else if ch == '\\' && i + 1 < chars.len() {
                    i += 1;
                    if chars[i] != '\n' { cur.push(chars[i]); }
                    has_tok = true;
                } else {
                    cur.push(ch);
                    has_tok = true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if quote.is_some() {
        return input.split_whitespace().map(str::to_string).collect();
    }
    if has_tok {
        toks.push(cur);
    }
    toks
}

pub(crate) fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let safe = s.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-')
    });
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn match_redir_tok(tok: &str) -> Option<(&str, &str, &str)> {
    let b = tok.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    let rest = &tok[i..];
    for op in ["&>>", ">>", ">|", "<>", "&>", ">&", "<&", "<", ">"] {
        if let Some(after) = rest.strip_prefix(op) {
            return Some((&tok[..i], op, after));
        }
    }
    None
}

fn is_ident(s: &str) -> bool {
    let mut it = s.chars();
    let Some(first) = it.next() else { return false; };
    (first.is_ascii_alphabetic() || first == '_') && it.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn basename_str(s: &str) -> &str {
    s.rsplit(['/', '\\']).next().unwrap_or(s)
}

pub(crate) fn parse_redirs_and_tokens(seg: &str) -> ParsedSeg {
    let pre = split_unquoted_redirs(seg);
    let tokens = shlex_split(&pre);
    let (mut r_redirs, mut w_redirs, mut w_pairs, mut clean) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut i = 0;
    while i < tokens.len() {
        if let Some((fd, op, rest)) = match_redir_tok(&tokens[i]) {
            let (target, step) = if rest.is_empty() && i + 1 < tokens.len() {
                (tokens[i + 1].as_str(), 2)
            } else {
                (rest, 1)
            };
            let is_dup = matches!(op, ">&" | "<&")
                && (!fd.is_empty() || (!target.is_empty() && target.bytes().all(|b| b.is_ascii_digit())) || target == "-");
            if !target.is_empty() && !is_dup && target != "/dev/null" && !target.starts_with('&') {
                if matches!(op, "<" | "<>") { r_redirs.push(target.to_string()); }
                if matches!(op, ">" | ">>" | ">|" | "&>" | "&>>" | "<>" | ">&") {
                    w_redirs.push(target.to_string());
                    w_pairs.push((format!("{fd}{op}"), target.to_string()));
                }
            }
            i += step;
            continue;
        }
        clean.push(tokens[i].clone());
        i += 1;
    }
    let (mut env_assigns, mut idx) = (Vec::new(), 0usize);
    while idx < clean.len() && SHELL_CONTROL_KWS.contains(&clean[idx].as_str()) {
        idx += 1;
    }
    while idx < clean.len() {
        let tok = &clean[idx];
        if let Some((k, _)) = tok.split_once('=')
            && !tok.starts_with(['=', '-', '/']) && is_ident(k)
        {
            env_assigns.push(tok.clone());
            idx += 1;
        } else if WRAPPER_CMDS.contains(&basename_str(tok)) {
            let base = basename_str(tok).to_string();
            idx += 1;
            if base == "nice" && clean.get(idx).map(String::as_str) == Some("-n") {
                idx += 2;
            } else if base == "env" {
                while let Some(a) = clean.get(idx) {
                    if !a.starts_with('-') { break; }
                    if matches!(a.as_str(), "-u" | "-C" | "--unset" | "--chdir") { idx += 2; } else { idx += 1; }
                }
            }
        } else {
            break;
        }
    }
    if idx >= clean.len() {
        return ParsedSeg { env_assigns, cmd: String::new(), args: Vec::new(), read_redirs: r_redirs, write_redirs: w_redirs, write_pairs: w_pairs };
    }
    ParsedSeg { env_assigns, cmd: basename_str(&clean[idx]).to_string(), args: clean[idx + 1..].to_vec(), read_redirs: r_redirs, write_redirs: w_redirs, write_pairs: w_pairs }
}
