//! Quote- and substitution-aware shell lexing for transcript command classification (Step 22_06).
//! Iterative (heap stack, no recursion) so hostile nesting cannot exhaust the call stack.

#[derive(Clone, Copy)]
enum Frame {
    Sub,
    Paren,
    Case,
    Arith(u32),
    Dq,
    Bt,
}

/// One top-level shell segment plus the bodies of its top-level substitutions.
/// `subs` holds `(body, is_command)`: `false` marks `$((...))` arithmetic expansion.
pub(crate) struct Seg {
    pub(crate) text: String,
    pub(crate) piped: bool,
    pub(crate) subs: Vec<(String, bool)>,
}

fn is_word_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '{' | '}')
}

fn word_at(chars: &[char], i: usize, kw: &str) -> bool {
    if i > 0 && !is_word_sep(chars[i - 1]) {
        return false;
    }
    let klen = kw.len();
    if i + klen > chars.len() {
        return false;
    }
    if !kw.chars().enumerate().all(|(k, c)| chars[i + k] == c) {
        return false;
    }
    i + klen == chars.len() || is_word_sep(chars[i + klen])
}

fn opens_at(chars: &[char], i: usize, in_dq: bool) -> Option<(Frame, usize)> {
    match (chars.get(i), chars.get(i + 1), chars.get(i + 2)) {
        (Some('$'), Some('('), Some('(')) => Some((Frame::Arith(0), 3)),
        (Some('$'), Some('('), _) => Some((Frame::Sub, 2)),
        (Some('<' | '>'), Some('('), _) if !in_dq => Some((Frame::Sub, 2)),
        (Some('`'), _, _) => Some((Frame::Bt, 1)),
        _ => None,
    }
}

/// Matches the substitution opening at `i`. Returns `(body_start, body_end, next, is_command)`,
/// or `None` when it is unbalanced (a bash syntax error: nothing executes).
fn subst_span(chars: &[char], i: usize, in_dq: bool) -> Option<(usize, usize, usize, bool)> {
    let (first, w) = opens_at(chars, i, in_dq)?;
    let is_cmd = !matches!(first, Frame::Arith(_));
    let start = i + w;
    let (mut j, mut stack) = (start, vec![first]);
    while let Some(top) = stack.last().copied() {
        let c = *chars.get(j)?;
        let mut step = 1usize;
        match top {
            Frame::Arith(d) => {
                if let Some((f, n)) = opens_at(chars, j, false) {
                    stack.push(f);
                    step = n;
                } else if c == '(' {
                    stack.pop();
                    stack.push(Frame::Arith(d + 1));
                } else if c == ')' && d > 0 {
                    stack.pop();
                    stack.push(Frame::Arith(d - 1));
                } else if c == ')' {
                    stack.pop();
                    step = if chars.get(j + 1) == Some(&')') { 2 } else { 1 };
                }
            }
            Frame::Dq | Frame::Bt if c == '\\' => step = 2,
            Frame::Dq if c == '"' => {
                stack.pop();
            }
            Frame::Dq => {
                if let Some((f, n)) = opens_at(chars, j, true) {
                    stack.push(f);
                    step = n;
                }
            }
            Frame::Bt if c == '`' => {
                stack.pop();
            }
            Frame::Sub | Frame::Paren | Frame::Case if c == '\\' => step = 2,
            Frame::Sub | Frame::Paren | Frame::Case | Frame::Bt if c == '\'' => {
                step = 2 + chars[j + 1..].iter().position(|&q| q == '\'')?;
            }
            Frame::Sub | Frame::Paren | Frame::Case | Frame::Bt if c == '"' => stack.push(Frame::Dq),
            Frame::Sub | Frame::Paren | Frame::Case if word_at(chars, j, "case") => {
                stack.push(Frame::Case);
                step = 4;
            }
            Frame::Case if word_at(chars, j, "esac") => {
                stack.pop();
                step = 4;
            }
            Frame::Case if c == ')' => {}
            Frame::Sub | Frame::Paren if c == '(' => stack.push(Frame::Paren),
            Frame::Sub | Frame::Paren if c == ')' => {
                stack.pop();
            }
            _ => {
                if let Some((f, n)) = opens_at(chars, j, false) {
                    stack.push(f);
                    step = n;
                }
            }
        }
        if stack.is_empty() {
            return Some((start, j, j + step, is_cmd));
        }
        j += step;
    }
    None
}

/// Splits `cmd` on top-level `;`, `|`, `||`, `&&`, and newlines. Separators inside quotes or
/// `$(...)` / `<(...)` / backtick / `$((...))` never split; their command bodies are collected per segment.
pub(crate) fn split_segments(cmd: &str) -> Vec<Seg> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut segs = Vec::new();
    let mut cur = Seg { text: String::new(), piped: false, subs: Vec::new() };
    let (mut i, mut in_dq, mut case_depth, mut in_case_pat) = (0usize, false, 0usize, false);
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            let end = (i + 2).min(chars.len());
            cur.text.extend(&chars[i..end]);
            i = end;
        } else if matches!(ch, '$' | '`' | '<' | '>') && opens_at(&chars, i, in_dq).is_some() {
            let Some((bs, be, next, is_cmd)) = subst_span(&chars, i, in_dq) else {
                cur.text.extend(&chars[i..]);
                break;
            };
            cur.subs.push((chars[bs..be].iter().collect(), is_cmd));
            cur.text.extend(&chars[i..next]);
            i = next;
        } else if in_dq {
            in_dq = ch != '"';
            cur.text.push(ch);
            i += 1;
        } else if ch == '\'' {
            let end = chars[i + 1..].iter().position(|&q| q == '\'').map_or(chars.len(), |p| i + p + 2);
            cur.text.extend(&chars[i..end]);
            i = end;
        } else if ch == '#' && cur.text.chars().last().is_none_or(char::is_whitespace) {
            // Word-initial `#` starts a comment: nothing up to the newline executes.
            i = chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p);
        } else if word_at(&chars, i, "case") {
            case_depth += 1;
            in_case_pat = true;
            cur.text.extend(&chars[i..i + 4]);
            i += 4;
        } else if case_depth > 0 && word_at(&chars, i, "esac") {
            case_depth -= 1;
            in_case_pat = false;
            cur.text.extend(&chars[i..i + 4]);
            i += 4;
        } else if case_depth > 0 && in_case_pat && ch == ')' {
            in_case_pat = false;
            let prev = std::mem::replace(&mut cur, Seg { text: String::new(), piped: false, subs: Vec::new() });
            if !prev.subs.is_empty() {
                segs.push(Seg { text: String::new(), piped: false, subs: prev.subs });
            }
            i += 1;
        } else if ch == ';' || ch == '|' || ch == '\n' || (ch == '&' && chars.get(i + 1) == Some(&'&')) {
            let is_double = (ch == '&' || ch == '|' || ch == ';') && chars.get(i + 1) == Some(&ch);
            if ch == ';' && is_double && case_depth > 0 {
                in_case_pat = true;
            }
            let piped = ch == '|' && !is_double && !in_case_pat;
            let prev = std::mem::replace(&mut cur, Seg { text: String::new(), piped, subs: Vec::new() });
            if !prev.text.trim().is_empty() || !prev.subs.is_empty() {
                segs.push(prev);
            }
            i += if is_double { 2 } else { 1 };
        } else {
            in_dq = ch == '"';
            cur.text.push(ch);
            i += 1;
        }
    }
    if !cur.text.trim().is_empty() || !cur.subs.is_empty() {
        segs.push(cur);
    }
    segs
}

/// Word-splits one segment, honouring quotes and keeping each `$(...)` / `<(...)` / backtick span whole.
pub(crate) fn shell_tokens(seg: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None::<char>);
    let chars: Vec<char> = seg.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let in_dq = quote == Some('"');
        if quote != Some('\'') && matches!(ch, '$' | '`' | '<' | '>') && let Some((_, _, next, _)) = subst_span(&chars, i, in_dq) {
            cur.extend(&chars[i..next]);
            i = next;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' && q == '"' && i + 1 < chars.len() { i += 1; cur.push(chars[i]); }
            else if ch == q { quote = None; }
            else { cur.push(ch); }
        } else if ch == '\'' || ch == '"' { quote = Some(ch); }
        else if ch.is_whitespace() { if !cur.is_empty() { out.push(std::mem::take(&mut cur)); } }
        else { cur.push(ch); }
        i += 1;
    }
    if !cur.is_empty() { out.push(cur); }
    out
}
