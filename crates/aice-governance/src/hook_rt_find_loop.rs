use crate::hook_rt_shell::{split_shell_chains, unwrap_group};
use crate::hook_rt_tokens::parse_redirs_and_tokens;

const FORBIDDEN_FIND_FLAGS: &[&str] = &[
    "-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprintf", "-fls", "-fprint", "-fprint0",
    "-ls",
];

/// Returns `true` ONLY when `full_cmd` is a strictly read-only syntax/lint loop whose
/// `$(find ...)` substitution solely enumerates filenames (no `-exec`, `-delete`, write
/// redirections, or content-reading tools).
///
/// Example allowed:
/// `for f in $(find src tests -name '*.php' | sort); do php -l "$f" || exit 1; done`
pub(crate) fn is_safe_readonly_find_lint_loop(full_cmd: &str, sub_cmd: &str) -> bool {
    if !is_filename_only_find_sub(sub_cmd) {
        return false;
    }
    let trimmed = full_cmd.trim();
    if !trimmed.starts_with("for ") {
        return false;
    }
    let Some(in_idx) = trimmed.find(" in ") else {
        return false;
    };
    let Some(do_idx) = find_keyword_boundary(&trimmed[in_idx..], "do").map(|rel| in_idx + rel) else {
        return false;
    };
    let header_in = trimmed[in_idx + 4..do_idx].trim();
    if !header_in.contains("$(") && !header_in.contains('`') {
        return false;
    }
    let after_do = trimmed[do_idx + 2..].trim_start();
    let after_do = after_do.strip_prefix(';').unwrap_or(after_do).trim();
    let Some(body) = after_do.strip_suffix("done") else {
        return false;
    };
    let body = body.trim().trim_end_matches(';').trim();
    if body.is_empty() || body.contains("$(") || body.contains('`') {
        return false;
    }

    let chains = split_shell_chains(body);
    if chains.is_empty() {
        return false;
    }
    for (_, p_segs) in chains {
        for (_, seg) in p_segs {
            let p = parse_redirs_and_tokens(&unwrap_group(&seg));
            if !p.write_redirs.is_empty() || !is_readonly_lint_cmd(&p.cmd, &p.args) {
                return false;
            }
        }
    }
    true
}

fn is_filename_only_find_sub(sub_cmd: &str) -> bool {
    let chains = split_shell_chains(sub_cmd);
    if chains.len() != 1 {
        return false;
    }
    let (_, p_segs) = &chains[0];
    if p_segs.is_empty() {
        return false;
    }
    let first = parse_redirs_and_tokens(&unwrap_group(&p_segs[0].1));
    if first.cmd != "find" || !first.write_redirs.is_empty() {
        return false;
    }
    if first.args.iter().any(|a| FORBIDDEN_FIND_FLAGS.contains(&a.as_str())) {
        return false;
    }
    for (_, seg) in &p_segs[1..] {
        let p = parse_redirs_and_tokens(&unwrap_group(seg));
        if !p.write_redirs.is_empty() || !is_safe_find_pipe_filter(&p.cmd, &p.args) {
            return false;
        }
    }
    true
}

fn is_safe_find_pipe_filter(cmd: &str, args: &[String]) -> bool {
    match cmd {
        "sort" => !args.iter().any(|a| {
            a == "-o"
                || a.starts_with("-o")
                || a == "--output"
                || a.starts_with("--output=")
                || a == "--files0-from"
                || a.starts_with("--files0-from=")
        }),
        "uniq" => !args.iter().any(|a| !a.starts_with('-') || a == "-"),
        _ => false,
    }
}

fn is_readonly_lint_cmd(cmd: &str, args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    match cmd {
        "php" => has("-l"),
        "python" | "python3" => args.windows(2).any(|w| w[0] == "-m" && w[1] == "py_compile"),
        "node" => has("--check"),
        "bash" | "sh" => has("-n"),
        "gofmt" => !has("-w") && (has("-l") || has("-d")),
        "go" => args.first().map(String::as_str) == Some("vet"),
        "ruff" => args.first().map(String::as_str) == Some("check") && !has("--fix"),
        "eslint" => !has("--fix") && !has("--fix-dry-run"),
        "tsc" => has("--noEmit"),
        "exit" | "true" | "false" | "echo" => true,
        _ => false,
    }
}

fn find_keyword_boundary(s: &str, kw: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let klen = kw.len();
    let mut i = 0;
    while i + klen <= bytes.len() {
        if &s[i..i + klen] == kw {
            let prev_ok = i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b';');
            let next_ok = i + klen == bytes.len()
                || matches!(bytes[i + klen], b' ' | b'\t' | b'\n' | b';');
            if prev_ok && next_ok {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::is_safe_readonly_find_lint_loop;

    #[test]
    fn allows_readonly_find_lint_loops() {
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find src tests -name '*.php' | sort); do php -l "$f" || exit 1; done"#,
            "find src tests -name '*.php' | sort",
        ));
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find pkg -name '*.go' | sort | uniq); do gofmt -l "$f"; done"#,
            "find pkg -name '*.go' | sort | uniq",
        ));
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.py'); do python3 -m py_compile "$f" || exit 1; done"#,
            "find src -name '*.py'",
        ));
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find web -name '*.js'); do node --check "$f" || exit 1; done"#,
            "find web -name '*.js'",
        ));
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find scripts -name '*.sh'); do bash -n "$f"; done"#,
            "find scripts -name '*.sh'",
        ));
        assert!(is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.py'); do ruff check "$f"; done"#,
            "find src -name '*.py'",
        ));
    }

    #[test]
    fn rejects_unsafe_find_and_mutating_or_content_reading_loops() {
        // Standalone find is NOT a lint loop
        assert!(!is_safe_readonly_find_lint_loop(
            "find src -name '*.php'",
            "find src -name '*.php'",
        ));
        // Content-reading loop body
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php'); do cat "$f"; done"#,
            "find src -name '*.php'",
        ));
        // find with -exec / -delete / write redir
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' -exec cat {} +); do php -l "$f"; done"#,
            "find src -name '*.php' -exec cat {} +",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' -delete); do php -l "$f"; done"#,
            "find src -name '*.php' -delete",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' > list.txt); do php -l "$f"; done"#,
            "find src -name '*.php' > list.txt",
        ));
        // Mutating / write-redirected loop bodies
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php'); do php -l "$f" > out.txt; done"#,
            "find src -name '*.php'",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find pkg -name '*.go'); do gofmt -w "$f"; done"#,
            "find pkg -name '*.go'",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.py'); do ruff check --fix "$f"; done"#,
            "find src -name '*.py'",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find web -name '*.js'); do eslint --fix "$f"; done"#,
            "find web -name '*.js'",
        ));
        // Non-filename-sorting pipe downstream of find
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | xargs cat); do php -l "$f"; done"#,
            "find src -name '*.php' | xargs cat",
        ));
        // sort -o / --output / --files0-from and uniq output operand must stay rejected
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | sort -o out.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | sort -o out.txt",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | sort --output=out.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | sort --output=out.txt",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | sort -oout.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | sort -oout.txt",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | sort --files0-from=in.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | sort --files0-from=in.txt",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | uniq in.txt out.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | uniq in.txt out.txt",
        ));
        assert!(!is_safe_readonly_find_lint_loop(
            r#"for f in $(find src -name '*.php' | uniq - out.txt); do php -l "$f"; done"#,
            "find src -name '*.php' | uniq - out.txt",
        ));
    }
}
