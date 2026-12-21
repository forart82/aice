use crate::hook_rt_cfg::SUBSHELL_CMDS;

fn find_heredoc_delim(line: &str) -> Option<String> {
    let b = line.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == b'<' && b[i + 1] == b'<' {
            let mut j = i + 2;
            if j < b.len() && b[j] == b'-' { j += 1; }
            while j < b.len() && b[j].is_ascii_whitespace() { j += 1; }
            if j < b.len() && (b[j] == b'\'' || b[j] == b'"') { j += 1; }
            let start = j;
            if j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'_') {
                j += 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') { j += 1; }
                return Some(line[start..j].to_string());
            }
        }
        i += 1;
    }
    None
}

pub(crate) fn strip_heredocs(command: &str) -> String {
    let mut kept = Vec::new();
    let mut waiting: Option<String> = None;
    for line in command.lines() {
        if let Some(ref delim) = waiting {
            if line.trim() == delim { waiting = None; }
            continue;
        }
        kept.push(line);
        if let Some(delim) = find_heredoc_delim(line) {
            waiting = Some(delim);
        }
    }
    kept.join("\n")
}

pub(crate) fn split_shell_chains(command: &str) -> Vec<(String, Vec<(bool, String)>)> {
    let chars: Vec<char> = command.chars().collect();
    let (mut chains, mut cur, mut buf) = (Vec::new(), Vec::new(), String::new());
    let (mut quote, mut esc, mut depth, mut i) = (None::<char>, false, 0usize, 0usize);
    while i < chars.len() {
        let ch = chars[i];
        if esc { buf.push(ch); esc = false; i += 1; continue; }
        if quote == Some('\'') { if ch == '\'' { quote = None; } buf.push(ch); i += 1; continue; }
        if ch == '\\' { esc = true; buf.push(ch); i += 1; continue; }
        if quote == Some('"') { if ch == '"' { quote = None; } buf.push(ch); i += 1; continue; }
        if ch == '\'' || ch == '"' { quote = Some(ch); buf.push(ch); i += 1; continue; }
        let prev = buf.chars().next_back();
        if (ch == '(' || ch == '{')
            && prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '{' | ';' | '|' | '&'))
        {
            depth += 1; buf.push(ch); i += 1; continue;
        }
        if (ch == ')' || ch == '}') && depth > 0 {
            depth -= 1; buf.push(ch); i += 1; continue;
        }
        if depth == 0 {
            if ch == ';' || ch == '\n' {
                cur.push((!cur.is_empty(), std::mem::take(&mut buf)));
                chains.push((";".to_string(), std::mem::take(&mut cur)));
                i += 1; continue;
            }
            if ch == '&' && chars.get(i + 1) == Some(&'&') {
                cur.push((!cur.is_empty(), std::mem::take(&mut buf)));
                chains.push(("&&".to_string(), std::mem::take(&mut cur)));
                i += 2; continue;
            }
            if ch == '|' && chars.get(i + 1) == Some(&'|') {
                cur.push((!cur.is_empty(), std::mem::take(&mut buf)));
                chains.push(("||".to_string(), std::mem::take(&mut cur)));
                i += 2; continue;
            }
            if ch == '|' {
                if prev == Some('>') {
                    buf.push(ch);
                    i += 1; continue;
                }
                cur.push((!cur.is_empty(), std::mem::take(&mut buf)));
                i += 1; continue;
            }
        }
        buf.push(ch);
        i += 1;
    }
    if !buf.is_empty() || !cur.is_empty() {
        cur.push((!cur.is_empty(), buf));
        chains.push((String::new(), cur));
    }
    chains
}

pub(crate) fn is_single_balanced_group(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 2 { return false; }
    let (op_ch, cl_ch) = match (chars[0], chars[chars.len() - 1]) {
        ('(', ')') => ('(', ')'),
        ('{', '}') => ('{', '}'),
        _ => return false,
    };
    let (mut depth, mut quote, mut esc) = (0usize, None::<char>, false);
    for (i, &ch) in chars.iter().enumerate() {
        if esc { esc = false; continue; }
        if quote == Some('\'') { if ch == '\'' { quote = None; } continue; }
        if ch == '\\' { esc = true; continue; }
        if quote == Some('"') { if ch == '"' { quote = None; } continue; }
        if ch == '\'' || ch == '"' { quote = Some(ch); continue; }
        if ch == op_ch {
            depth += 1;
        } else if ch == cl_ch {
            depth = depth.saturating_sub(1);
            if depth == 0 && i + 1 < chars.len() { return false; }
        }
    }
    depth == 0
}

pub(crate) fn unwrap_group(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    while is_single_balanced_group(&s) {
        let inner = &s[1..s.len() - 1];
        s = if s.starts_with('(') {
            inner.trim().to_string()
        } else {
            inner.trim().trim_end_matches(';').trim().to_string()
        };
    }
    s
}

pub(crate) fn extract_substitutions(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let (mut subs, mut quote, mut esc, mut i) = (Vec::new(), None::<char>, false, 0usize);
    while i < chars.len() {
        let ch = chars[i];
        if esc { esc = false; i += 1; continue; }
        if quote == Some('\'') { if ch == '\'' { quote = None; } i += 1; continue; }
        if ch == '\\' { esc = true; i += 1; continue; }
        if quote == Some('"') { if ch == '"' { quote = None; } }
        else if ch == '\'' || ch == '"' { quote = Some(ch); i += 1; continue; }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            let (mut j, mut d, mut q2, mut e2) = (i + 2, 1usize, None::<char>, false);
            while j < chars.len() && d > 0 {
                let c2 = chars[j];
                if e2 { e2 = false; }
                else if q2 == Some('\'') { if c2 == '\'' { q2 = None; } }
                else if c2 == '\\' { e2 = true; }
                else if q2 == Some('"') { if c2 == '"' { q2 = None; } }
                else if c2 == '\'' || c2 == '"' { q2 = Some(c2); }
                else if c2 == '(' { d += 1; }
                else if c2 == ')' { d -= 1; }
                j += 1;
            }
            if d == 0 {
                subs.push(chars[i + 2..j - 1].iter().collect());
                i = j; continue;
            }
        } else if ch == '`' {
            let (mut j, mut e2) = (i + 1, false);
            while j < chars.len() {
                if e2 { e2 = false; }
                else if chars[j] == '\\' { e2 = true; }
                else if chars[j] == '`' { break; }
                j += 1;
            }
            if j < chars.len() {
                subs.push(chars[i + 1..j].iter().collect());
                i = j + 1; continue;
            }
        }
        i += 1;
    }
    subs
}

pub(crate) fn extract_subshell_c(cmd: &str, args: &[String]) -> Option<String> {
    if !SUBSHELL_CMDS.contains(&cmd) { return None; }
    for (i, a) in args.iter().enumerate() {
        if a == "--" { break; }
        if a == "-c" || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('c')) {
            return args.get(i + 1).cloned();
        }
    }
    None
}

pub(crate) fn has_shell_var_or_cmd_syntax(s: &str) -> bool {
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'`' {
            return true;
        }
        if c == b'$'
            && let Some(&next) = b.get(i + 1)
            && (next.is_ascii_alphanumeric()
                || matches!(
                    next,
                    b'_' | b'{' | b'(' | b'*' | b'@' | b'#' | b'?' | b'!' | b'$' | b'-'
                ))
        {
            return true;
        }
    }
    false
}

pub(crate) fn has_unexpanded_target_syntax(s: &str) -> bool {
    s.contains('$') || s.contains('`')
}

pub(crate) fn has_unexpanded_cmd_tokens(
    ops: &[String],
    read_redirs: &[String],
    ext_w_pairs: &[(String, String)],
    args: &[String],
    env_assigns: &[String],
) -> bool {
    ops.iter().any(|o| has_unexpanded_target_syntax(o))
        || read_redirs.iter().any(|r| has_unexpanded_target_syntax(r))
        || ext_w_pairs.iter().any(|(_, t)| has_unexpanded_target_syntax(t))
        || args.iter().any(|a| has_shell_var_or_cmd_syntax(a))
        || env_assigns.iter().any(|e| has_shell_var_or_cmd_syntax(e))
}

pub(crate) fn strip_leading_control_kw(mut s: &str) -> &str {
    loop {
        let t = s.trim_start();
        let end = t.find(char::is_whitespace).unwrap_or(t.len());
        if crate::hook_rt_tokens::SHELL_CONTROL_KWS.contains(&&t[..end]) {
            s = &t[end..];
        } else {
            return t;
        }
    }
}

pub(crate) fn has_shell_control_loop(chains: &[(String, Vec<(bool, String)>)]) -> bool {
    chains.iter().any(|(_, segs)| {
        segs.iter().any(|(_, raw)| {
            let unwrapped = unwrap_group(raw);
            let raw_first = crate::hook_rt_tokens::shlex_split(&unwrapped)
                .into_iter()
                .next()
                .unwrap_or_default();
            matches!(
                raw_first.as_str(),
                "for" | "while" | "until" | "select" | "do" | "done" | "case" | "esac"
                    | "if" | "then" | "elif" | "else" | "fi" | "!" | "xargs"
            ) || crate::hook_rt_tokens::parse_redirs_and_tokens(&unwrapped).cmd == "xargs"
        })
    })
}
