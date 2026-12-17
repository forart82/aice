pub(crate) const MAX_VERIFY_BYTES: usize = 8_000;
const CAP_HEAD_BYTES: usize = 5_500;
const CAP_TAIL_BYTES: usize = 2_000;

pub(crate) fn strip_ansi_and_cr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    let mut lines = Vec::new();
    for raw_ln in out.split('\n') {
        let ln = raw_ln.strip_suffix('\r').unwrap_or(raw_ln);
        // Handle carriage-return progress overwrites by keeping final segment
        let clean = ln.rsplit('\r').next().unwrap_or(ln);
        lines.push(clean);
    }
    lines.join("\n")
}

pub(crate) fn is_diagnostic_line(t: &str) -> bool {
    let low = t.to_ascii_lowercase();
    [
        "error:", "error[", "fatal error", "undefined reference", "cannot find ",
        "unresolved import", "mismatched types", "syntaxerror", "typeerror",
        "referenceerror", "assertionerror", "valueerror", "runtimeerror",
        "keyerror", "attributeerror", "importerror", "nameerror", "zerodivisionerror",
        "exception:",
    ]
    .iter()
    .any(|p| low.contains(p))
        || t.contains("Error:")
        || t.starts_with("ERR ")
        || t.contains("[-Werror")
}

pub(crate) fn is_build_progress_noise(t: &str) -> bool {
    !is_diagnostic_line(t)
        && [
            "Compiling ", "Downloading ", "Downloaded ", "Updating ", "Locking ",
            "Checking ", "Fresh ", "Finished ", "Blocking waiting for file lock",
            "Creating ", "Packaging ", "Running `",
        ]
        .iter()
        .any(|p| t.starts_with(p))
}

pub(crate) fn is_test_runner_chatter(t: &str) -> bool {
    !is_diagnostic_line(t)
        && ((t.starts_with("running ") && (t.ends_with(" test") || t.ends_with(" tests")))
            || t.starts_with("Doc-tests "))
}

fn is_phpunit_passing_dots(t: &str) -> bool {
    let mut parts = t.splitn(2, char::is_whitespace);
    let Some(prefix) = parts.next() else {
        return false;
    };
    if !prefix.bytes().all(|b| b == b'.') {
        return false;
    }
    let rest = parts.next().map_or("", str::trim);
    if rest.is_empty() {
        return prefix.len() >= 5;
    }
    prefix.len() >= 3
        && rest.contains('/')
        && rest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'/' | b'(' | b')' | b'%' | b' '))
}

pub(crate) fn is_passing_test_line(t: &str) -> bool {
    if is_diagnostic_line(t)
        || t.contains("FAILED")
        || t.contains("FAIL:")
        || t.starts_with("--- FAIL:")
        || t.starts_with("FAIL\t")
    {
        return false;
    }
    t.ends_with(" ... ok")
        || t.ends_with(" ... ignored")
        || t.contains(" ... skipped")
        || t.ends_with(" PASSED")
        || (t.contains(" PASSED [") && t.ends_with("%]"))
        || [
            "--- PASS:", "--- SKIP:", "=== PAUSE", "=== CONT", "✔ ", "✓ ", "[x] ",
            "ok  \t", "ok\t", "PASS\t",
        ]
        .iter()
        .any(|p| t.starts_with(p))
        || t == "PASS"
        || is_phpunit_passing_dots(t)
}

pub(crate) fn is_warning_line(t: &str) -> bool {
    let low = t.to_ascii_lowercase();
    low.starts_with("warning:")
        || low.starts_with("warning[")
        || (low.contains(": warning:") && !low.contains("0 warnings"))
}

fn is_summary_line(t: &str) -> bool {
    ["test result:", "# tests ", "# pass ", "# fail ", "Ran ", "OK", "FAILED", "ok  \t", "ok\t", "FAIL\t"]
        .iter()
        .any(|p| t.starts_with(p))
        || t.contains(" passed")
        || t.contains(" failed")
}

pub(crate) fn is_compiler_echo_line(t: &str) -> bool {
    if is_diagnostic_line(t) || is_warning_line(t) {
        return false;
    }
    let mut toks = t.split_whitespace();
    let Some(first) = toks.next() else {
        return false;
    };
    let cmd_tok = if matches!(first, "ccache" | "distcc") {
        let Some(next) = toks.next() else {
            return false;
        };
        next
    } else {
        first
    };
    let Some(arg1) = toks.next() else {
        return false;
    };
    let bin = cmd_tok.rsplit('/').next().unwrap_or(cmd_tok);
    match bin {
        "g++" | "gcc" | "clang++" | "clang" | "cc" | "c++" | "javac" | "rustc" | "ar" | "ld" => true,
        "mkdir" => arg1 == "-p",
        "rm" => matches!(arg1, "-f" | "-rf"),
        _ => false,
    }
}

fn cap_head_tail(text: &str) -> String {
    if text.len() <= MAX_VERIFY_BYTES {
        return text.to_string();
    }
    let mut head_end = CAP_HEAD_BYTES.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    if let Some(nl) = text[..head_end].rfind('\n')
        && nl > CAP_HEAD_BYTES / 2
    {
        head_end = nl + 1;
    }
    let mut tail_start = text.len().saturating_sub(CAP_TAIL_BYTES);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if let Some(nl) = text[tail_start..].find('\n') {
        tail_start += nl + 1;
    }
    if tail_start <= head_end {
        return text[..head_end].to_string();
    }
    let omitted = tail_start - head_end;
    format!(
        "{}\n... [{omitted} bytes omitted; re-run with `aice verify --raw` for full output] ...\n{}",
        text[..head_end].trim_end_matches('\n'),
        text[tail_start..].trim_start_matches('\n')
    )
}

fn compact_pass(clean: &str, cmd_label: &str) -> String {
    let lines: Vec<&str> = clean.lines().collect();
    if lines.len() <= 10 && clean.len() <= 600 {
        return if clean.ends_with('\n') || clean.is_empty() {
            clean.to_string()
        } else {
            format!("{clean}\n")
        };
    }

    let (mut warnings, mut summaries) = (Vec::new(), Vec::new());
    let (mut ok_tests, mut go_pkgs, mut in_warn_ctx) = (0usize, 0usize, 0usize);

    for &ln in &lines {
        let t = ln.trim();
        if t.is_empty() {
            in_warn_ctx = 0;
            continue;
        }
        if is_warning_line(t) {
            warnings.push(ln);
            in_warn_ctx = 2;
            continue;
        }
        if in_warn_ctx > 0 && (t.starts_with("-->") || t.starts_with('|') || t.starts_with("= ")) {
            warnings.push(ln);
            in_warn_ctx -= 1;
            continue;
        }
        in_warn_ctx = 0;
        if is_build_progress_noise(t) || is_compiler_echo_line(t) {
            continue;
        }
        if t.ends_with(" ... ok") || t.starts_with("--- PASS:") || t.starts_with("✔ ") {
            ok_tests += 1;
            continue;
        }
        if t.starts_with("ok  \t") || t.starts_with("ok\t") {
            go_pkgs += 1;
            continue;
        }
        if t.starts_with("=== RUN")
            || is_test_runner_chatter(t)
            || t.starts_with("Running ")
            || is_passing_test_line(t)
        {
            continue;
        }
        if is_summary_line(t) && !t.starts_with("test result: ok. 0 passed") {
            summaries.push(t);
        }
    }

    let mut out = String::new();
    if !summaries.is_empty() {
        out.push_str(&format!("PASS ({cmd_label}):\n"));
        for s in summaries.iter().take(12) {
            out.push_str("  ");
            out.push_str(s);
            out.push('\n');
        }
        if summaries.len() > 12 {
            out.push_str(&format!("  ... ({} total test suites passed)\n", summaries.len()));
        }
    } else if go_pkgs > 0 || ok_tests > 0 {
        out.push_str(&format!("PASS ({cmd_label}): {go_pkgs} pkg(s), {ok_tests} test(s) ok\n"));
    } else {
        out.push_str(&format!("PASS ({cmd_label}, {} lines compacted):\n", lines.len()));
        let non_empty: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !is_build_progress_noise(t) && !is_compiler_echo_line(t)
            })
            .collect();
        let start = non_empty.len().saturating_sub(6);
        for ln in &non_empty[start..] {
            out.push_str(ln);
            out.push('\n');
        }
    }
    if !warnings.is_empty() {
        out.push_str(&format!("Warnings ({} lines):\n", warnings.len()));
        for w in warnings.iter().take(30) {
            out.push_str(w);
            out.push('\n');
        }
        if warnings.len() > 30 {
            out.push_str(&format!("... (+{} more warning lines)\n", warnings.len() - 30));
        }
    }
    cap_head_tail(&out)
}

pub(crate) fn compact_verify_output(
    raw: &str,
    exit_code: i32,
    raw_mode: bool,
    cmd_label: &str,
    capture_dropped_bytes: u64,
) -> String {
    if raw_mode {
        return raw.to_string();
    }
    let clean = strip_ansi_and_cr(raw);
    if exit_code == 0 {
        compact_pass(&clean, cmd_label)
    } else {
        crate::verify_fail_compact::compact_fail(&clean, exit_code, capture_dropped_bytes)
    }
}
