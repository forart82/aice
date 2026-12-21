use crate::hook_rt_operands::extract_operands;
use crate::hook_rt_shell::{has_unexpanded_cmd_tokens, unwrap_group};
use crate::hook_rt_tokens::{parse_redirs_and_tokens, shlex_quote};

pub(crate) fn format_env_prefix(env_assigns: &[String]) -> String {
    if env_assigns.is_empty() { return String::new(); }
    let parts: Vec<String> = env_assigns
        .iter()
        .filter_map(|e| e.split_once('='))
        .map(|(k, v)| format!("{k}={}", shlex_quote(v)))
        .collect();
    if parts.is_empty() { String::new() } else { format!("{} ", parts.join(" ")) }
}

pub(crate) fn format_write_redirs(w_pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    for (op, t) in w_pairs {
        out.push_str(&format!(" {op} {}", shlex_quote(t)));
    }
    out
}

pub(crate) fn has_stdout_write_redir(w_pairs: &[(String, String)]) -> bool {
    w_pairs.iter().any(|(op, _)| !op.starts_with("2>") && !op.starts_with("2<"))
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn parse_head_tail_lines(args: &[String]) -> Option<usize> {
    let (mut lines, mut i) = (10usize, 0usize);
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        if matches!(
            a,
            "-c" | "--bytes" | "-f" | "--follow" | "-F" | "-q" | "--quiet" | "--silent"
                | "-v" | "--verbose" | "-z" | "--zero-terminated"
        ) || a.starts_with("-c") || a.starts_with("--bytes=") || a.starts_with("--follow=") {
            return None;
        }
        if matches!(a, "-n" | "--lines") {
            let next = args.get(i + 1)?;
            if !is_ascii_digits(next) { return None; }
            lines = next.parse().ok()?;
            i += 2; continue;
        }
        if let Some(val) = a.strip_prefix("--lines=") {
            if !is_ascii_digits(val) { return None; }
            lines = val.parse().ok()?;
            i += 1; continue;
        }
        if let Some(rest) = a.strip_prefix("-n") && !rest.is_empty() {
            if !is_ascii_digits(rest) { return None; }
            lines = rest.parse().ok()?;
            i += 1; continue;
        }
        if let Some(rest) = a.strip_prefix('-') && a != "-" {
            if is_ascii_digits(rest) {
                lines = rest.parse().ok()?;
                i += 1; continue;
            }
            return None;
        }
        i += 1;
    }
    (lines > 0).then_some(lines)
}

pub(crate) fn parse_grep_rewrite(cmd: &str, args: &[String]) -> Option<(Vec<String>, String)> {
    let (mut flags, mut pat, mut has_e, mut end_opts, mut i) =
        (Vec::new(), None::<String>, false, false, 0usize);
    while i < args.len() {
        let a = args[i].as_str();
        if end_opts {
            if pat.is_none() && !has_e { pat = Some(a.to_string()); }
            i += 1; continue;
        }
        if a == "--" { end_opts = true; i += 1; continue; }
        if matches!(a, "-e" | "--regexp") {
            if has_e { return None; }
            pat = Some(args.get(i + 1)?.clone());
            has_e = true; i += 2; continue;
        }
        if let Some(val) = a.strip_prefix("--regexp=") {
            if has_e { return None; }
            pat = Some(val.to_string());
            has_e = true; i += 1; continue;
        }
        if let Some(rest) = a.strip_prefix("-e") && !rest.is_empty() {
            if has_e { return None; }
            pat = Some(rest.trim_start_matches('=').to_string());
            has_e = true; i += 1; continue;
        }
        if matches!(a, "-C" | "-A" | "-B") {
            let val = args.get(i + 1)?;
            if !is_ascii_digits(val) { return None; }
            flags.push(a.to_string());
            flags.push(val.clone());
            i += 2; continue;
        }
        if let Some((k, val)) = a.split_once('=')
            && matches!(k, "--context" | "--after-context" | "--before-context")
        {
            if !is_ascii_digits(val) { return None; }
            let mapped = match k {
                "--context" => "-C",
                "--after-context" => "-A",
                _ => "-B",
            };
            flags.push(mapped.to_string());
            flags.push(val.to_string());
            i += 1; continue;
        }
        match a {
            "-n" | "--line-number" => { flags.push("-n".into()); i += 1; continue; }
            "-l" | "--files-with-matches" => { flags.push("-l".into()); i += 1; continue; }
            "-i" | "--ignore-case" => { flags.push("-i".into()); i += 1; continue; }
            "-F" | "--fixed-strings" => { flags.push("-F".into()); i += 1; continue; }
            "-E" | "--extended-regexp" | "-H" | "--with-filename" => { i += 1; continue; }
            "-r" | "-R" | "--recursive" if cmd == "grep" => { i += 1; continue; }
            _ => {}
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 2 {
            let bytes = a.as_bytes();
            if matches!(bytes[1], b'C' | b'A' | b'B') && is_ascii_digits(&a[2..]) {
                flags.push(format!("-{}", bytes[1] as char));
                flags.push(a[2..].to_string());
                i += 1; continue;
            }
            let ok = a[1..].chars().all(|ch| {
                matches!(ch, 'n' | 'l' | 'i' | 'F' | 'E' | 'H')
                    || (cmd == "grep" && matches!(ch, 'r' | 'R'))
            });
            if ok {
                for ch in a[1..].chars() {
                    if matches!(ch, 'n' | 'l' | 'i' | 'F') {
                        flags.push(format!("-{ch}"));
                    }
                }
                i += 1; continue;
            }
            return None;
        }
        if a.starts_with('-') && a != "-" {
            return None;
        }
        if pat.is_none() && !has_e {
            pat = Some(a.to_string());
        }
        i += 1;
    }
    pat.filter(|p| !p.is_empty()).map(|p| (flags, p))
}

const SMALL_SLICE_PASSTHROUGH_MAX_LINES: usize = 80;

pub(crate) fn has_safe_downstream(downstream_segs: &[String]) -> bool {
    for raw_seg in downstream_segs {
        let p = parse_redirs_and_tokens(&unwrap_group(raw_seg));
        if has_stdout_write_redir(&p.write_pairs)
            || has_unexpanded_cmd_tokens(&[], &p.read_redirs, &p.write_pairs, &p.args, &p.env_assigns)
            || !matches!(p.cmd.as_str(), "head" | "tail" | "grep" | "rg")
        {
            return false;
        }
        if matches!(p.cmd.as_str(), "head" | "tail")
            && parse_head_tail_lines(&p.args).is_none_or(|n| n <= SMALL_SLICE_PASSTHROUGH_MAX_LINES)
        {
            return false;
        }
        if matches!(p.cmd.as_str(), "grep" | "rg") && parse_grep_rewrite(&p.cmd, &p.args).is_none() {
            return false;
        }
    }
    true
}

fn parse_sed_line_expr(expr: &str) -> Option<(usize, usize)> {
    let body = expr.strip_suffix('p')?;
    if let Some((a, b)) = body.split_once(',') {
        if !is_ascii_digits(a) || !is_ascii_digits(b) { return None; }
        let s: usize = a.parse().ok()?;
        let e: usize = b.parse().ok()?;
        return (s >= 1 && e >= s).then_some((s, e));
    }
    if !is_ascii_digits(body) { return None; }
    let ln: usize = body.parse().ok()?;
    (ln >= 1).then_some((ln, ln))
}

pub(crate) fn translate_single_cmd(
    cmd: &str,
    args: &[String],
    read_redirs: &[String],
    env_assigns: &[String],
    ext_w_pairs: &[(String, String)],
    downstream_segs: &[String],
) -> Option<String> {
    let base = format!("{}AICE_HOOK_ROUTED=1 aice", format_env_prefix(env_assigns));
    let wsfx = format_write_redirs(ext_w_pairs);
    let (ops, _) = extract_operands(cmd, args, read_redirs, &[], false);
    if ops.is_empty()
        || has_unexpanded_cmd_tokens(&ops, read_redirs, ext_w_pairs, args, env_assigns)
        || has_stdout_write_redir(ext_w_pairs)
        || !has_safe_downstream(downstream_segs)
    {
        return None;
    }
    let q_ops: Vec<String> = ops.iter().map(|o| shlex_quote(o)).collect();
    match cmd {
        "cat" | "nl" => {
            if args.iter().any(|a| a == "-") { return None; }
            if cmd == "cat" && args.iter().any(|a| a.starts_with('-') && !matches!(a.as_str(), "-n" | "--number" | "--")) {
                return None;
            }
            Some(format!("{base} read --full {}{wsfx}", q_ops.join(" ")))
        }
        "head" | "tail" => {
            if args.iter().any(|a| a == "-") { return None; }
            let lines = parse_head_tail_lines(args)?;
            if lines <= SMALL_SLICE_PASSTHROUGH_MAX_LINES { return None; }
            if cmd == "head" && ops.len() == 1 {
                let target = format!("{}:L1-L{lines}", ops[0]);
                return Some(format!("{base} read {}{wsfx}", shlex_quote(&target)));
            }
            Some(format!("{base} read --full {} | {cmd} -n {lines}{wsfx}", q_ops.join(" ")))
        }
        "sed" => {
            if ops.len() != 1 || !args.iter().any(|a| a == "-n") { return None; }
            let mut exprs = Vec::new();
            for a in args {
                if matches!(a.as_str(), "-n" | "-e" | "--") || a == &ops[0] { continue; }
                if a.starts_with('-') { return None; }
                exprs.push(a.as_str());
            }
            if exprs.len() != 1 { return None; }
            let (s_ln, e_ln) = parse_sed_line_expr(exprs[0])?;
            if e_ln.saturating_sub(s_ln).saturating_add(1) <= SMALL_SLICE_PASSTHROUGH_MAX_LINES {
                return None;
            }
            let target = format!("{}:L{s_ln}-L{e_ln}", ops[0]);
            Some(format!("{base} read {}{wsfx}", shlex_quote(&target)))
        }
        "grep" | "rg" => {
            let (flags, pat) = parse_grep_rewrite(cmd, args)?;
            let mut parts = flags;
            if pat.starts_with('-') {
                parts.push("--".into());
            }
            parts.push(shlex_quote(&pat));
            parts.extend(q_ops);
            Some(format!("{base} search {}{wsfx}", parts.join(" ")))
        }
        "find" => {
            let (mut depth, mut name_pat, mut dirs_only, mut seen_type, mut i) =
                (None::<String>, None::<String>, false, false, 0usize);
            while i < args.len() {
                let a = args[i].as_str();
                if matches!(a, "!" | "(" | ")" | ",") { return None; }
                if a == "-maxdepth" {
                    let v = args.get(i + 1)?;
                    if depth.is_some() || !is_ascii_digits(v) { return None; }
                    depth = Some(v.clone()); i += 2; continue;
                }
                if a == "-name" {
                    let v = args.get(i + 1)?;
                    if name_pat.is_some() { return None; }
                    name_pat = Some(v.clone()); i += 2; continue;
                }
                if a == "-type" {
                    let v = args.get(i + 1)?;
                    if seen_type { return None; }
                    seen_type = true;
                    match v.as_str() {
                        "d" => dirs_only = true,
                        "f" => {}
                        _ => return None,
                    }
                    i += 2; continue;
                }
                if a.starts_with('-') && !matches!(a, "-H" | "-L" | "-P") { return None; }
                i += 1;
            }
            let mut parts = vec![format!("{base} find")];
            if let Some(d) = depth { parts.push("-d".into()); parts.push(d); }
            if dirs_only { parts.push("-type".into()); parts.push("d".into()); }
            if let Some(np) = name_pat { parts.push(shlex_quote(&np)); }
            parts.extend(q_ops);
            Some(format!("{}{wsfx}", parts.join(" ")))
        }
        _ => None,
    }
}
