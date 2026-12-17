const MAX_VERIFY_BYTES: usize = 8_000;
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

fn is_build_progress_noise(t: &str) -> bool {
    [
        "Compiling ", "Downloading ", "Downloaded ", "Updating ", "Locking ",
        "Checking ", "Fresh ", "Finished ", "Blocking waiting for file lock",
        "Creating ", "Packaging ", "Running `",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

fn is_passing_test_line(t: &str) -> bool {
    (t.starts_with("test ") && (t.ends_with(" ... ok") || t.ends_with(" ... ignored")))
        || ["--- PASS:", "--- SKIP:", "=== PAUSE", "=== CONT", "✔ ", "ok  \t", "ok\t", "PASS\t"]
            .iter()
            .any(|p| t.starts_with(p))
        || t == "PASS"
}

fn is_warning_line(t: &str) -> bool {
    let low = t.to_ascii_lowercase();
    low.starts_with("warning:") || low.starts_with("warning[")
        || (low.contains(": warning:") && !low.contains("0 warnings"))
}

fn is_summary_line(t: &str) -> bool {
    ["test result:", "# tests ", "# pass ", "# fail ", "Ran ", "OK", "FAILED", "ok  \t", "ok\t", "FAIL\t"]
        .iter()
        .any(|p| t.starts_with(p))
        || t.contains(" passed")
        || t.contains(" failed")
}

fn is_compiler_echo_line(t: &str) -> bool {
    ["g++ ", "gcc ", "clang++ ", "clang ", "cc ", "c++ ", "mkdir -p ", "rm -f "]
        .iter()
        .any(|p| t.starts_with(p))
        && !t.contains("error:")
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

    let mut warnings: Vec<&str> = Vec::new();
    let mut summaries: Vec<&str> = Vec::new();
    let mut ok_tests = 0usize;
    let mut go_pkgs = 0usize;
    let mut in_warn_ctx = 0usize;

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
        if (t.starts_with("test ") && t.ends_with(" ... ok"))
            || t.starts_with("--- PASS:")
            || t.starts_with("✔ ")
        {
            ok_tests += 1;
            continue;
        }
        if t.starts_with("ok  \t") || t.starts_with("ok\t") {
            go_pkgs += 1;
            continue;
        }
        if t.starts_with("=== RUN")
            || t.starts_with("running ")
            || t.starts_with("Running ")
            || t.starts_with("Doc-tests ")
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
        out.push_str(&format!(
            "PASS ({cmd_label}): {go_pkgs} pkg(s), {ok_tests} test(s) ok\n"
        ));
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

fn compact_fail(clean: &str, exit_code: i32) -> String {
    let lines: Vec<&str> = clean.lines().collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut passed_tests_omitted = 0usize;
    let mut i = 0;
    while i < lines.len() {
        let ln = lines[i];
        let t = ln.trim();
        if is_build_progress_noise(t) {
            i += 1;
            continue;
        }
        if t.starts_with("=== RUN") {
            let next_is_pass = lines
                .get(i + 1)
                .is_some_and(|n| n.trim().starts_with("--- PASS:") || n.trim().starts_with("--- SKIP:"));
            if next_is_pass {
                passed_tests_omitted += 1;
                i += 2;
                continue;
            }
        }
        if is_passing_test_line(t) {
            passed_tests_omitted += 1;
            i += 1;
            continue;
        }
        if t.starts_with("test result: ok.") && t.contains("0 failed") {
            i += 1;
            continue;
        }
        kept.push(ln);
        i += 1;
    }

    // Trim leading/trailing blank runs and collapse consecutive blank lines
    let mut collapsed: Vec<&str> = Vec::with_capacity(kept.len());
    let mut prev_blank = true;
    for ln in kept {
        let blank = ln.trim().is_empty();
        if blank && prev_blank {
            continue;
        }
        collapsed.push(ln);
        prev_blank = blank;
    }
    while collapsed.last().is_some_and(|l| l.trim().is_empty()) {
        collapsed.pop();
    }

    // Hard safety fallback: NEVER return empty output on nonzero exit code!
    if collapsed.is_empty() {
        let fallback = cap_head_tail(clean);
        if fallback.trim().is_empty() {
            return format!("FAIL (exit code {exit_code}; command produced no output)\n");
        }
        return if fallback.ends_with('\n') {
            fallback
        } else {
            format!("{fallback}\n")
        };
    }

    let mut body = String::new();
    if passed_tests_omitted > 0 {
        body.push_str(&format!(
            "[aice verify: exit={exit_code}, omitted {passed_tests_omitted} passing test line(s)]\n"
        ));
    }
    body.push_str(&collapsed.join("\n"));
    body.push('\n');
    cap_head_tail(&body)
}

pub(crate) fn compact_verify_output(raw: &str, exit_code: i32, raw_mode: bool, cmd_label: &str) -> String {
    if raw_mode {
        return raw.to_string();
    }
    let clean = strip_ansi_and_cr(raw);
    if exit_code == 0 {
        compact_pass(&clean, cmd_label)
    } else {
        compact_fail(&clean, exit_code)
    }
}
