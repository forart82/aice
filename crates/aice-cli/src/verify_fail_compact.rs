//! Rule 11 3-tier priority failure compaction & loud overflow spill for `aice verify`.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::verify_fmt::{
    MAX_VERIFY_BYTES, is_build_progress_noise, is_compiler_echo_line, is_diagnostic_line,
    is_passing_test_line, is_test_runner_chatter, is_warning_line,
};
use crate::verify_spill::write_verify_spill_log;

const RAM_CAP_PREFIX: &str = "... [aice verify: ";
const RAM_CAP_SUFFIX: &str = " bytes omitted in 2 MiB RAM cap] ...";

fn detect_capture_omitted_bytes(clean: &str) -> u64 {
    clean
        .lines()
        .filter_map(|ln| {
            ln.trim()
                .strip_prefix(RAM_CAP_PREFIX)?
                .strip_suffix(RAM_CAP_SUFFIX)?
                .trim()
                .parse::<u64>()
                .ok()
        })
        .fold(0u64, u64::saturating_add)
}

fn is_ram_cap_marker(t: &str) -> bool {
    t.starts_with(RAM_CAP_PREFIX) && t.ends_with(RAM_CAP_SUFFIX)
}

fn collapse_blanks(kept: Vec<&str>) -> Vec<&str> {
    let mut out = Vec::with_capacity(kept.len());
    let mut prev_blank = true;
    for ln in kept {
        let blank = ln.trim().is_empty();
        if !(blank && prev_blank) {
            out.push(ln);
        }
        prev_blank = blank;
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

fn is_rust_bt_frame(t: &str) -> bool {
    t.split_once(": ")
        .is_some_and(|(n, r)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !r.is_empty())
}

fn is_noise_stack_frame(ln: &str, t: &str) -> bool {
    const NOISE: &[&str] = &[
        "at node:internal/", "at internal/", "(node:internal/", "(internal/", "node_modules/",
        "at /rustc/", "at /cargo/", "/library/std/src/", "/library/core/src/",
        "at java.", "at sun.", "at jdk.", "at org.junit.",
    ];
    let php_frame = t.starts_with('#')
        && t[1..].split_once(' ').is_some_and(|(i, r)| {
            !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()) && !r.is_empty()
        });
    NOISE.iter().any(|p| t.contains(p))
        || php_frame
        || (t.starts_with("goroutine ") && t.ends_with("]:"))
        || t.starts_with("created by ")
        || (ln.starts_with('\t') && t.contains("/go/src/"))
        || (t.starts_with("File \"")
            && ["/unittest/", "/pytest", "/_pytest/", "<frozen "].iter().any(|p| t.contains(p)))
}

fn is_verbose_note(t: &str) -> bool {
    ["note: run with `RUST_BACKTRACE", "note: Some details are omitted", "= note:", "= help:", "note: "]
        .iter()
        .any(|p| t.starts_with(p))
}

fn has_file_line_loc(t: &str) -> bool {
    let b = t.as_bytes();
    (1..b.len().saturating_sub(1)).any(|i| {
        b[i] == b':' && b[i + 1].is_ascii_digit() && t[..i].contains(['.', '/', '\\'])
    })
}

pub(crate) fn is_priority_error_line(t: &str) -> bool {
    if t.is_empty() || is_ram_cap_marker(t) || is_verbose_note(t) {
        return false;
    }
    if is_diagnostic_line(t) || is_warning_line(t) {
        return true;
    }
    let low = t.to_ascii_lowercase();
    const KEYS: &[&str] = &[
        "assertion", "panicked at", "thread '", "failures:", "failures!", "errors!",
        "test result: failed", "final summary", "summary:", "expected ", "actual ",
        "left:", "right:", "not ok ", "warning: data race", "traceback (",
    ];
    KEYS.iter().any(|p| low.contains(p))
        || ["--- FAIL:", "FAIL\t", "FAIL:", "FAILED", "✕ ", "✖ ", "× "].iter().any(|p| t.starts_with(p))
        || t.ends_with(" ... FAILED")
        || (!t.starts_with("at ") && !t.starts_with("File \"") && has_file_line_loc(t))
}

fn strip_tier2_stack_and_notes<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::with_capacity(lines.len());
    let (mut in_rust_bt, mut skip_py_code) = (false, false);
    let (mut consec_at, mut consec_notes) = (0usize, 0usize);
    let mut seen_notes: HashSet<&'a str> = HashSet::new();

    for &ln in lines {
        let t = ln.trim();
        if is_ram_cap_marker(t) { continue; }
        if skip_py_code {
            skip_py_code = false;
            if ln.starts_with("    ") && !is_priority_error_line(t) { continue; }
        }
        if t == "stack backtrace:" { in_rust_bt = true; continue; }
        if in_rust_bt {
            if is_rust_bt_frame(t)
                || (ln.starts_with("  ") && t.starts_with("at "))
                || t.starts_with("note: Some details are omitted")
                || t.is_empty()
            {
                continue;
            }
            in_rust_bt = false;
        }
        if is_noise_stack_frame(ln, t) {
            skip_py_code = t.starts_with("File \"");
            continue;
        }
        if t.starts_with("at ") && !is_priority_error_line(t) {
            consec_at += 1;
            if consec_at > 1 { continue; }
        } else if !t.is_empty() {
            consec_at = 0;
        }
        if is_verbose_note(t) {
            consec_notes += 1;
            if t.starts_with("note: run with `RUST_BACKTRACE")
                || t.starts_with("note: Some details are omitted")
                || consec_notes > 2
                || !seen_notes.insert(t)
            {
                continue;
            }
        } else if !t.is_empty() {
            consec_notes = 0;
        }
        out.push(ln);
    }
    collapse_blanks(out)
}

fn format_tier3_banner(
    shown: usize,
    total: usize,
    size_capped: bool,
    capture_dropped: u64,
    spill_res: &Result<PathBuf, String>,
) -> String {
    let reason = match (size_capped, capture_dropped > 0) {
        (true, true) => format!("8 KB cap; 2 MiB RAM capture cap hit, {capture_dropped}B omitted"),
        (false, true) => format!("2 MiB RAM capture cap hit, {capture_dropped}B omitted"),
        _ => "8 KB cap".to_string(),
    };
    let dest = match spill_res {
        Ok(path) => format!("full log: {} or re-run aice verify --raw", path.display()),
        Err(err) => format!("spill write failed ({err}); re-run aice verify --raw"),
    };
    format!("[TRUNCATED: showing {shown}/{total} error lines ({reason}) — {dest}]\n")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(s.len());
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    &s[..end]
}

fn fit_head_tail_lines(lines: &[&str], budget: usize) -> (String, usize) {
    if lines.is_empty() || budget == 0 { return (String::new(), 0); }
    if lines.iter().map(|l| l.len() + 1).sum::<usize>() <= budget {
        return (format!("{}\n", lines.join("\n")), lines.len());
    }
    let sep_reserve = 48usize;
    let head_budget = (budget.saturating_sub(sep_reserve) * 3) / 4;
    let (mut head, mut used) = (Vec::new(), 0usize);
    for &ln in lines {
        if used + ln.len() + 1 > head_budget { break; }
        head.push(ln);
        used += ln.len() + 1;
    }
    let tail_budget = budget.saturating_sub(used + sep_reserve);
    let (mut tail, mut tail_used) = (Vec::new(), 0usize);
    for &ln in lines[head.len()..].iter().rev() {
        if tail_used + ln.len() + 1 > tail_budget { break; }
        tail.push(ln);
        tail_used += ln.len() + 1;
    }
    tail.reverse();
    if head.is_empty() && tail.is_empty() {
        return (format!("{}\n", truncate_utf8(lines[0], budget.saturating_sub(1))), 1);
    }
    let shown = head.len() + tail.len();
    let omitted = lines.len().saturating_sub(shown);
    let mut out = String::with_capacity(budget);
    for ln in &head { out.push_str(ln); out.push('\n'); }
    if omitted > 0 && !tail.is_empty() {
        let sep = format!("... ({omitted} error line(s) omitted) ...\n");
        if out.len() + sep.len() + tail_used <= budget { out.push_str(&sep); }
    }
    for ln in &tail { out.push_str(ln); out.push('\n'); }
    (out, shown)
}

fn strip_tier1_noise<'a>(raw_lines: &[&'a str]) -> (Vec<&'a str>, usize) {
    let (mut kept, mut passed_omitted, mut i) = (Vec::with_capacity(raw_lines.len()), 0usize, 0);
    while i < raw_lines.len() {
        let (ln, t) = (raw_lines[i], raw_lines[i].trim());
        if is_build_progress_noise(t)
            || is_compiler_echo_line(t)
            || is_test_runner_chatter(t)
            || (t.starts_with("test result: ok.") && t.contains("0 failed"))
        {
            i += 1;
            continue;
        }
        if t.starts_with("=== RUN")
            && raw_lines
                .get(i + 1)
                .is_some_and(|n| n.trim().starts_with("--- PASS:") || n.trim().starts_with("--- SKIP:"))
        {
            passed_omitted += 1;
            i += 2;
            continue;
        }
        if is_passing_test_line(t) { passed_omitted += 1; i += 1; continue; }
        kept.push(ln);
        i += 1;
    }
    (collapse_blanks(kept), passed_omitted)
}

pub(crate) fn compact_fail(clean: &str, exit_code: i32, capture_dropped_bytes: u64) -> String {
    let effective_dropped = capture_dropped_bytes.max(detect_capture_omitted_bytes(clean));
    let raw_lines: Vec<&str> = clean.lines().collect();
    let (mut tier1, passed_omitted) = strip_tier1_noise(&raw_lines);
    if tier1.is_empty() {
        if clean.trim().is_empty() && effective_dropped == 0 {
            return format!("FAIL (exit code {exit_code}; command produced no output)\n");
        }
        tier1 = collapse_blanks(raw_lines);
    }
    let mut full_stripped = if passed_omitted > 0 {
        format!("[aice verify: exit={exit_code}, omitted {passed_omitted} passing test line(s)]\n")
    } else {
        String::new()
    };
    full_stripped.push_str(&tier1.join("\n"));
    full_stripped.push('\n');
    if full_stripped.len() <= MAX_VERIFY_BYTES && effective_dropped == 0 {
        return full_stripped;
    }

    let mut stage2a = strip_tier2_stack_and_notes(&tier1);
    if stage2a.is_empty() { stage2a = tier1; }
    let stage2a_body = format!("{}\n", stage2a.join("\n"));
    if stage2a_body.len() <= MAX_VERIFY_BYTES && effective_dropped == 0 {
        return stage2a_body;
    }

    let stage2b: Vec<&str> = stage2a.iter().copied().filter(|l| is_priority_error_line(l.trim())).collect();
    let priority = if stage2b.is_empty() { stage2a.clone() } else { stage2b };
    let stage2b_body = format!("{}\n", priority.join("\n"));
    if stage2b_body.len() <= MAX_VERIFY_BYTES && effective_dropped == 0 {
        return stage2b_body;
    }

    let spill_res = write_verify_spill_log(&full_stripped);
    let display_src = if stage2a_body.len() <= MAX_VERIFY_BYTES && effective_dropped > 0 { &stage2a } else { &priority };
    let total = display_src.len();
    let size_capped = display_src.iter().map(|l| l.len() + 1).sum::<usize>() > MAX_VERIFY_BYTES;
    let probe = format_tier3_banner(total, total, size_capped, effective_dropped, &spill_res);
    let (body, shown) = fit_head_tail_lines(display_src, MAX_VERIFY_BYTES.saturating_sub(probe.len()));
    let banner = format_tier3_banner(shown, total, size_capped || shown < total, effective_dropped, &spill_res);
    let mut final_out = format!("{body}{banner}");
    if final_out.len() > MAX_VERIFY_BYTES {
        let clipped = truncate_utf8(&body, MAX_VERIFY_BYTES.saturating_sub(banner.len() + 1)).trim_end_matches('\n');
        final_out = if clipped.is_empty() {
            truncate_utf8(&banner, MAX_VERIFY_BYTES).to_string()
        } else {
            format!("{clipped}\n{banner}")
        };
    }
    final_out
}
