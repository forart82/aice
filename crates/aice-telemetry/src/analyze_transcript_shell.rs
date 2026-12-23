use crate::analyze_transcript_formats::unwrap_json_str;
use crate::analyze_transcript_shell_lex::{shell_tokens, split_segments};

/// Bound on nested `$(...)` / backtick / `sh -c` recursion so hostile nesting cannot exhaust the stack.
const MAX_SUBST_DEPTH: usize = 16;

pub(crate) fn strip_heredoc_bodies(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut active_delim: Option<(String, bool)> = None;
    for raw_line in cmd.split_inclusive('\n') {
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        if let Some((ref delim, strip_tabs)) = active_delim {
            let check = if strip_tabs { line_no_nl.trim_start_matches('\t') } else { line_no_nl };
            if check == delim { active_delim = None; }
            continue;
        }
        if let Some((delim, strip_tabs, op_start, op_end)) = find_heredoc_operator(line_no_nl) {
            out.push_str(&raw_line[..op_start]);
            out.push_str(&raw_line[op_end..]);
            active_delim = Some((delim, strip_tabs));
        } else { out.push_str(raw_line); }
    }
    out
}

fn find_heredoc_operator(line: &str) -> Option<(String, bool, usize, usize)> {
    let bytes = line.as_bytes();
    let (mut i, mut quote) = (0usize, None::<u8>);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' && i + 1 < bytes.len() { i += 2; continue; }
            if b == q { quote = None; }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' { quote = Some(b); i += 1; continue; }
        if b == b'<' && i + 1 < bytes.len() && bytes[i + 1] == b'<' {
            if i + 2 < bytes.len() && bytes[i + 2] == b'<' { i += 3; continue; }
            let mut j = i + 2;
            let strip_tabs = if j < bytes.len() && bytes[j] == b'-' { j += 1; true } else { false };
            while j < bytes.len() && bytes[j].is_ascii_whitespace() { j += 1; }
            if j < bytes.len() {
                let delim_q = (bytes[j] == b'\'' || bytes[j] == b'"').then(|| { let q = bytes[j]; j += 1; q });
                let start = j;
                while j < bytes.len() && !delim_q.is_some_and(|q| bytes[j] == q)
                    && (delim_q.is_some() || bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
                {
                    j += 1;
                }
                if j > start {
                    let op_end = if delim_q.is_some() && j < bytes.len() { j + 1 } else { j };
                    return Some((line[start..j].to_string(), strip_tabs, i, op_end));
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

fn is_env_assign(tok: &str) -> bool {
    let Some((k, _)) = tok.split_once('=') else { return false };
    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn skip_wrappers(toks: &[String]) -> usize {
    let mut idx = 0usize;
    while idx < toks.len() {
        let t = toks[idx].as_str();
        if is_env_assign(t) { idx += 1; continue; }
        let bin = t.rsplit('/').next().unwrap_or(t);
        match bin {
            "env" => {
                idx += 1;
                while idx < toks.len() && toks[idx].starts_with('-') {
                    let f = toks[idx].as_str();
                    idx += 1;
                    if f == "--" { break; }
                    if matches!(f, "-u" | "-C" | "-S") && idx < toks.len() { idx += 1; }
                }
            }
            "command" => {
                let mut j = idx + 1;
                let mut is_query = false;
                while j < toks.len() && toks[j].starts_with('-') {
                    let f = toks[j].as_str();
                    j += 1;
                    if f == "--" { break; }
                    if f.contains('v') || f.contains('V') { is_query = true; }
                }
                if is_query { break; }
                idx = j;
            }
            "time" => {
                idx += 1;
                while idx < toks.len() && matches!(toks[idx].as_str(), "-p" | "--") { idx += 1; }
            }
            "nice" => {
                idx += 1;
                if idx < toks.len() && toks[idx] == "-n" { idx = (idx + 2).min(toks.len()); }
                else if idx < toks.len() && toks[idx].starts_with('-') && toks[idx][1..].bytes().all(|b| b.is_ascii_digit()) { idx += 1; }
            }
            "nohup" => idx += 1,
            "timeout" => {
                idx += 1;
                while idx < toks.len() && toks[idx].starts_with('-') {
                    let f = toks[idx].as_str();
                    idx += 1;
                    if matches!(f, "-s" | "-k" | "--signal" | "--kill-after") && idx < toks.len() { idx += 1; }
                }
                if idx < toks.len() { idx += 1; }
            }
            _ => break,
        }
    }
    idx
}

pub(crate) fn classify_bash_commands_detailed(cmd: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    classify_into(cmd, 0, true, &mut out);
    out
}

/// Classifies every executed command in `cmd`. Substitution bodies run before their segment's
/// own command word; `as_cmd == false` (arithmetic `$((...))` bodies) only yields substitutions.
fn classify_into(cmd: &str, depth: usize, as_cmd: bool, out: &mut Vec<(String, bool)>) {
    if depth > MAX_SUBST_DEPTH { return; }
    let stripped = strip_heredoc_bodies(cmd);
    for seg in split_segments(&stripped) {
        for (body, is_cmd) in &seg.subs { classify_into(body, depth + 1, *is_cmd, out); }
        if !as_cmd { continue; }
        let clean_seg = seg.text.trim().trim_start_matches(['(', '{']).trim_end_matches([')', '}']).trim();
        let all_toks = shell_tokens(clean_seg);
        let kw = all_toks.iter().take_while(|t| matches!(t.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!")).count();
        // `for x in ...` / `select x in ...` headers name a variable and a word list, never a command.
        if matches!(all_toks.get(kw).map(String::as_str), Some("for" | "select")) { continue; }
        let toks = &all_toks[kw..];
        let hook_routed = toks
            .iter()
            .take_while(|t| is_env_assign(t) || *t == "env")
            .any(|t| t == "AICE_HOOK_ROUTED=1" || t.eq_ignore_ascii_case("AICE_HOOK_ROUTED=true"));
        let idx = skip_wrappers(toks);
        let Some(first) = toks.get(idx) else { continue };
        let bin = first.rsplit('/').next().unwrap_or(first);
        if bin == "aice" {
            if let Some(sub) = find_aice_subcommand(&toks[idx + 1..]) {
                let canon = match sub { "ctx" | "context" => "read", "grep" => "search", "tree" => "find", "write" => "splice", other => other };
                out.push((format!("aice {canon}"), hook_routed));
            }
        } else if matches!(bin, "sh" | "bash" | "zsh" | "dash") {
            if let Some(inner) = find_dash_c_arg(&toks[idx + 1..]) {
                let mut found = Vec::new();
                classify_into(inner, depth + 1, true, &mut found);
                out.extend(found.into_iter().map(|(c, hr)| (c, hr || hook_routed)));
            }
        } else if bin == "eval" {
            let inner = toks[idx + 1..].join(" ");
            if !inner.trim().is_empty() {
                let mut found = Vec::new();
                classify_into(&inner, depth + 1, true, &mut found);
                out.extend(found.into_iter().map(|(c, hr)| (c, hr || hook_routed)));
            }
        } else if matches!(bin, "cat" | "head" | "tail" | "nl" | "awk" | "sed" | "grep" | "rg") {
            if !seg.piped || filter_has_file_operand(bin, &toks[idx + 1..]) {
                out.push((bin.to_string(), false));
            }
        } else if matches!(bin, "find" | "tee") {
            out.push((bin.to_string(), false));
        }
    }
}

fn filter_has_file_operand(bin: &str, args: &[String]) -> bool {
    let (mut clean, mut i) = (Vec::new(), 0usize);
    while i < args.len() {
        let a = args[i].as_str();
        let fd_pfx = a.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(rest) = fd_pfx.strip_prefix('<') {
            let tgt = if rest.is_empty() { i += 1; args.get(i).map(String::as_str).unwrap_or("") } else { rest };
            if !tgt.is_empty() && tgt != "/dev/null" && !tgt.starts_with('&') { return true; }
        } else if let Some(rest) = fd_pfx.strip_prefix('>') {
            if rest.is_empty() { i += 1; }
        } else { clean.push(a); }
        i += 1;
    }
    if matches!(bin, "cat" | "head" | "tail" | "nl") {
        let (mut skip, mut past_dd) = (false, false);
        for a in clean {
            if skip { skip = false; continue; }
            if !past_dd && a == "--" { past_dd = true; continue; }
            if !past_dd && ((matches!(bin, "head" | "tail") && matches!(a, "-n" | "-c" | "--lines" | "--bytes"))
                || (bin == "nl" && matches!(a, "-b" | "-d" | "-f" | "-h" | "-i" | "-l" | "-n" | "-s" | "-v" | "-w"))) {
                skip = true; continue;
            }
            if !past_dd && a.starts_with('-') && a != "-" { continue; }
            if a != "-" { return true; }
        }
        return false;
    }
    let (mut has_expr, mut skip, mut past_dd, mut pos) = (false, false, false, Vec::new());
    for a in clean {
        if skip { skip = false; continue; }
        if !past_dd && a == "--" { past_dd = true; continue; }
        if !past_dd && a.starts_with('-') && a != "-" {
            if matches!(a, "-e" | "-f" | "--regexp" | "--file") { has_expr = true; skip = true; }
            else if ["-e", "-f", "--regexp=", "--file="].iter().any(|p| a.starts_with(p)) { has_expr = true; }
            else if matches!(a, "-m" | "-A" | "-B" | "-C" | "-g" | "-t" | "--max-count" | "--context" | "--glob" | "--type" | "--exclude" | "--include" | "--exclude-dir" | "--include-dir")
                || (bin == "awk" && matches!(a, "-F" | "-v" | "-i")) { skip = true; }
            else if bin == "sed" && (a == "-i" || a.starts_with("-i") || a.starts_with("--in-place")) { return true; }
            continue;
        }
        if a != "-" { pos.push(a); }
    }
    if has_expr { !pos.is_empty() } else { pos.len() > 1 }
}

fn find_dash_c_arg(args: &[String]) -> Option<&str> {
    for (j, a) in args.iter().enumerate() {
        if a == "--" { break; }
        if a == "-c" || (a.starts_with('-') && a.contains('c') && !a.starts_with("--")) {
            return args.get(j + 1).map(String::as_str);
        }
    }
    None
}

fn is_aice_bin_token(tok: &str) -> bool {
    let base = tok.rsplit(['/', '\\']).next().unwrap_or(tok);
    base == "aice" || base.eq_ignore_ascii_case("aice.exe")
}

/// Strict command-position detector for `aice` CLI invocations (never matches paths/args/strings).
pub(crate) fn has_aice_cli_command(cmd: &str) -> bool {
    has_aice_cli_in(cmd, 0, true)
}

fn has_aice_cli_in(cmd: &str, depth: usize, as_cmd: bool) -> bool {
    if depth > MAX_SUBST_DEPTH { return false; }
    let stripped = strip_heredoc_bodies(cmd);
    for seg in split_segments(&stripped) {
        if seg.subs.iter().any(|(body, is_cmd)| has_aice_cli_in(body, depth + 1, *is_cmd)) {
            return true;
        }
        if !as_cmd { continue; }
        let clean_seg = seg.text.trim().trim_start_matches(['(', '{']).trim_end_matches([')', '}']).trim();
        let all_toks = shell_tokens(clean_seg);
        let kw = all_toks.iter().take_while(|t| {
            matches!(t.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "done" | "fi")
        }).count();
        if matches!(all_toks.get(kw).map(String::as_str), Some("for" | "select")) { continue; }
        let toks = &all_toks[kw..];
        let idx = skip_wrappers(toks);
        let Some(first) = toks.get(idx) else { continue };
        if is_aice_bin_token(first) { return true; }
        let bin = first.rsplit('/').next().unwrap_or(first);
        if matches!(bin, "sh" | "bash" | "zsh" | "dash") {
            if let Some(inner) = find_dash_c_arg(&toks[idx + 1..]) && has_aice_cli_in(inner, depth + 1, true) {
                return true;
            }
        } else if bin == "eval" {
            let inner = toks[idx + 1..].join(" ");
            if !inner.trim().is_empty() && has_aice_cli_in(&inner, depth + 1, true) { return true; }
        }
    }
    false
}

fn find_aice_subcommand(args: &[String]) -> Option<&str> {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let fd_rest = a.trim_start_matches(|c: char| c.is_ascii_digit());
        if a == "--" { return args.get(i + 1).map(String::as_str); }
        if matches!(a, "-C" | "--cwd" | "-p" | "--project") || matches!(fd_rest, ">" | ">>" | "<" | "<>" | "&>" | "&>>") { i += 2; continue; }
        if a.starts_with('-') || fd_rest.starts_with(['>', '<']) { i += 1; continue; }
        return Some(a);
    }
    None
}

pub(crate) fn extract_paths_from_shell_cmd(cmd: &str) -> Vec<String> {
    let stripped = strip_heredoc_bodies(cmd);
    let mut out = Vec::new();
    for tok in stripped.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ';' | '&' | '|' | '(' | ')' | '=')
    }) {
        let clean = unwrap_json_str(tok);
        if clean.starts_with('/') && clean.len() > 1 && !clean.starts_with("//") && !is_aice_bin_token(&clean) {
            out.push(clean);
        }
    }
    out
}
