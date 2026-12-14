use crate::analyze_transcript_formats::unwrap_json_str;

pub(crate) fn strip_heredoc_bodies(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut active_delim: Option<(String, bool)> = None;
    for raw_line in cmd.split_inclusive('\n') {
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        if let Some((ref delim, strip_tabs)) = active_delim {
            let check = if strip_tabs { line_no_nl.trim_start_matches('\t') } else { line_no_nl };
            if check == delim {
                active_delim = None;
            }
            continue;
        }
        out.push_str(raw_line);
        if let Some(found) = find_heredoc_operator(line_no_nl) {
            active_delim = Some(found);
        }
    }
    out
}

fn find_heredoc_operator(line: &str) -> Option<(String, bool)> {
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
                while j < bytes.len() {
                    let c = bytes[j];
                    if delim_q.is_some_and(|q| c == q)
                        || (delim_q.is_none() && !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
                    {
                        break;
                    }
                    j += 1;
                }
                if j > start { return Some((line[start..j].to_string(), strip_tabs)); }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

pub(crate) fn split_shell_segments(cmd: &str) -> Vec<(String, bool)> {
    let (mut segs, mut cur, mut next_piped) = (Vec::new(), String::new(), false);
    let chars: Vec<char> = cmd.chars().collect();
    let (mut i, mut quote) = (0usize, None::<char>);
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            cur.push(ch);
            if ch == '\\' && q == '"' && i + 1 < chars.len() { i += 1; cur.push(chars[i]); }
            else if ch == q { quote = None; }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' { quote = Some(ch); cur.push(ch); i += 1; }
        else if ch == ';' || ch == '|' || ch == '\n' || (ch == '&' && chars.get(i + 1) == Some(&'&')) {
            let is_double = (ch == '&' || ch == '|') && chars.get(i + 1) == Some(&ch);
            let is_pipe = ch == '|' && !is_double;
            if !cur.trim().is_empty() { segs.push((std::mem::take(&mut cur), next_piped)); }
            next_piped = is_pipe;
            i += if is_double { 2 } else { 1 };
        } else { cur.push(ch); i += 1; }
    }
    if !cur.trim().is_empty() { segs.push((cur, next_piped)); }
    segs
}

pub(crate) fn shell_tokens(seg: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None::<char>);
    let chars: Vec<char> = seg.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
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
                    if matches!(f, "-u" | "-C" | "-S") && idx < toks.len() { idx += 1; }
                }
            }
            "command" => {
                idx += 1;
                while idx < toks.len() && matches!(toks[idx].as_str(), "-p" | "-v" | "-V" | "--") { idx += 1; }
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
    let stripped = strip_heredoc_bodies(cmd);
    let mut out = Vec::new();
    for (seg, is_piped) in split_shell_segments(&stripped) {
        let clean_seg = seg.trim().trim_start_matches(['(', '{']).trim_end_matches([')', '}']).trim();
        let toks = shell_tokens(clean_seg);
        let hook_routed = toks
            .iter()
            .take_while(|t| is_env_assign(t) || *t == "env")
            .any(|t| t == "AICE_HOOK_ROUTED=1" || t.eq_ignore_ascii_case("AICE_HOOK_ROUTED=true"));
        let idx = skip_wrappers(&toks);
        let Some(first) = toks.get(idx) else { continue };
        let bin = first.rsplit('/').next().unwrap_or(first);
        if bin == "aice" {
            if let Some(sub) = find_aice_subcommand(&toks[idx + 1..]) {
                let canon = match sub { "ctx" | "context" => "read", "grep" => "search", "tree" => "find", "write" => "splice", other => other };
                out.push((format!("aice {canon}"), hook_routed));
            }
        } else if matches!(bin, "sh" | "bash" | "zsh" | "dash") {
            let mut j = idx + 1;
            while j < toks.len() {
                if toks[j] == "-c" || (toks[j].starts_with('-') && toks[j].contains('c') && !toks[j].starts_with("--")) {
                    if let Some(inner) = toks.get(j + 1) {
                        for (c, hr) in classify_bash_commands_detailed(inner) { out.push((c, hr || hook_routed)); }
                    }
                    break;
                }
                j += 1;
            }
        } else if matches!(bin, "cat" | "head" | "tail" | "nl" | "awk" | "sed" | "grep" | "rg") {
            if !is_piped || filter_has_file_operand(bin, &toks[idx + 1..]) {
                out.push((bin.to_string(), false));
            }
        } else if matches!(bin, "find" | "tee") {
            out.push((bin.to_string(), false));
        }
    }
    out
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

fn find_aice_subcommand(args: &[String]) -> Option<&str> {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" { return args.get(i + 1).map(String::as_str); }
        if matches!(a, "-C" | "--cwd" | "-p" | "--project") { i += 2; continue; }
        if a.starts_with('-') { i += 1; continue; }
        return Some(a);
    }
    None
}

pub(crate) fn extract_paths_from_shell_cmd(cmd: &str) -> Vec<String> {
    let stripped = strip_heredoc_bodies(cmd);
    let mut out = Vec::new();
    for tok in stripped.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '|' | '(' | ')' | '=')
    }) {
        let clean = unwrap_json_str(tok);
        if clean.starts_with('/') && clean.len() > 1 && !clean.starts_with("//") {
            out.push(clean);
        }
    }
    out
}
