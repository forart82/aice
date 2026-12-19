use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use aice_lang_registry::LanguageId;

use crate::aice_unwrap::detect_aice_ir_marker;
use crate::hunk_diag::short_file_label;

const MAX_SNIPPET_CHARS: usize = 100;

fn trunc_line(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() > MAX_SNIPPET_CHARS {
        let pfx: String = t.chars().take(MAX_SNIPPET_CHARS).collect();
        format!("{pfx}...")
    } else {
        t.to_string()
    }
}

fn line_tokens(line: &str) -> Vec<&str> {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 2)
        .collect()
}

fn score_alignment(search: &[String], s_ne: &[(usize, &str)], lines: &[String], start: usize) -> i32 {
    let win_end = (start + search.len() + 16).min(lines.len());
    let mut score = 0i32;
    let mut cursor = start;
    let mut prev_matched_disk: Option<usize> = None;

    for &(s_idx, s_txt) in s_ne {
        let expected_d = start + s_idx;
        if expected_d < lines.len() && lines[expected_d].trim() == s_txt {
            score += 40;
            if prev_matched_disk.is_some_and(|p| expected_d == p + 1) {
                score += 6;
            }
            prev_matched_disk = Some(expected_d);
            cursor = (expected_d + 1).max(cursor);
            continue;
        }
        let found = (cursor..win_end).find(|&d| lines[d].trim() == s_txt);
        if let Some(d) = found {
            score += 24;
            if prev_matched_disk.is_some_and(|p| d == p + 1) {
                score += 5;
            }
            prev_matched_disk = Some(d);
            cursor = d + 1;
        } else {
            let s_toks: HashSet<&str> = line_tokens(s_txt).into_iter().collect();
            if !s_toks.is_empty() && expected_d < lines.len() {
                let hits = line_tokens(lines[expected_d].trim())
                    .into_iter()
                    .filter(|t| s_toks.contains(t))
                    .count();
                if hits > 0 {
                    score += (hits as i32 * 3).min(12);
                }
            }
        }
    }
    score
}

fn find_best_alignment(search: &[String], lines: &[String]) -> usize {
    let s_ne: Vec<(usize, &str)> = search
        .iter()
        .enumerate()
        .map(|(i, l)| (i, l.trim()))
        .filter(|(_, t)| !t.is_empty())
        .collect();
    if s_ne.is_empty() || lines.is_empty() {
        return 0;
    }

    let mut cand_starts: BTreeSet<usize> = BTreeSet::new();
    let anchors: Vec<(usize, &str)> = s_ne
        .iter()
        .take(6)
        .chain(s_ne.iter().rev().take(3))
        .copied()
        .collect();
    for (d, line) in lines.iter().enumerate() {
        let lt = line.trim();
        if lt.is_empty() {
            continue;
        }
        for &(s_idx, s_txt) in &anchors {
            if lt == s_txt || (s_txt.len() >= 10 && (lt.contains(s_txt) || s_txt.contains(lt))) {
                cand_starts.insert(d.saturating_sub(s_idx));
            }
        }
    }

    // Fallback token-overlap anchor (handles IR-in-search or every-line-edited hunks)
    let first_toks: HashSet<&str> = line_tokens(s_ne[0].1).into_iter().collect();
    let all_toks: HashSet<&str> = s_ne
        .iter()
        .flat_map(|(_, t)| line_tokens(t))
        .collect();
    let mut best_tok: Option<(i32, usize)> = None;
    let mut best_first: Option<(i32, usize)> = None;
    for (d, line) in lines.iter().enumerate() {
        let lt = line.trim();
        if lt.is_empty() {
            continue;
        }
        let toks = line_tokens(lt);
        let sc_all = toks.iter().filter(|t| all_toks.contains(**t)).count() as i32 * 3;
        if sc_all > 0 && best_tok.is_none_or(|(b, _)| sc_all > b) {
            best_tok = Some((sc_all, d));
        }
        let sc_first = toks.iter().filter(|t| first_toks.contains(**t)).count() as i32 * 4;
        if sc_first > 0 && best_first.is_none_or(|(b, _)| sc_first > b) {
            best_first = Some((sc_first, d));
        }
    }
    if let Some((_, d)) = best_first {
        cand_starts.insert(d.saturating_sub(s_ne[0].0));
    }
    if let Some((_, d)) = best_tok {
        cand_starts.insert(d);
    }
    if cand_starts.is_empty() {
        return 0;
    }

    let mut best: Option<(i32, usize)> = None;
    for start in cand_starts.into_iter().take(80) {
        let sc = score_alignment(search, &s_ne, lines, start);
        if best.is_none_or(|(b, _)| sc > b) {
            best = Some((sc, start));
        }
    }
    best.map_or(0, |(_, s)| s)
}

const IR_PIPE_PREFIXES: &[&str] = &[
    "ddl| ", "pragma| ", "con| ", "opt| ", "dec| ", "prolog| ", "shebang| ", "set| ", "var| ",
    "cmd| ",
];

fn detect_ir_pipe_prefix(search: &[String]) -> Option<&'static str> {
    search.iter().find_map(|line| {
        let t = line.trim_start();
        IR_PIPE_PREFIXES.iter().copied().find(|pfx| t.starts_with(pfx))
    })
}

pub(crate) fn leaked_mcp_tail_hint(text: &str) -> Option<&'static str> {
    (text.contains("},ServerName:") || text.contains("},ToolName:")).then_some(
        "Detected leaked MCP JSON tail (transport corruption: '},ServerName:' / '},ToolName:'); re-send clean code/hunk ending with a standalone '>>>' line."
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn format_no_match(
    search: &[String],
    lines: &[String],
    offset: usize,
    path: &Path,
    lang: LanguageId,
    hunk_idx: usize,
    total_hunks: usize,
) -> String {
    let prefix = if total_hunks > 1 {
        format!("Hunk #{hunk_idx}/{total_hunks}: ")
    } else {
        String::new()
    };
    let mut msg = format!(
        "{prefix}Hunk search block did not match target scope.\nFile: {}\n",
        short_file_label(path)
    );
    if let Some(pfx) = detect_ir_pipe_prefix(search) {
        msg.push_str(&format!(
            "Hint: search block starts with read-only IR prefix '{}'; strip it and copy raw disk lines from the closest context snippet below.\n",
            pfx.trim_end()
        ));
    } else if let Some((_, marker)) = detect_aice_ir_marker(&search.join("\n"), lang, true) {
        msg.push_str(&format!(
            "Hint: search block looks like AICE IR ({marker}); aice splice matches native {} source lines on disk.\n",
            lang.canonical_name()
        ));
    }
    if lines.is_empty() {
        return msg;
    }

    let align = find_best_alignment(search, lines);
    let mut mismatch: Option<(usize, usize, String, String)> = None;
    for (k, s_line) in search.iter().enumerate() {
        let st = s_line.trim();
        let d_idx = align + k;
        let dt = lines.get(d_idx).map_or("<EOF>", |l| l.trim());
        if st != dt {
            let clamped_d = d_idx.min(lines.len().saturating_sub(1));
            mismatch = Some((k + 1, clamped_d, trunc_line(s_line), trunc_line(dt)));
            break;
        }
    }

    let center = if let Some((s_ln, d_idx, ref s_txt, ref d_txt)) = mismatch {
        msg.push_str(&format!(
            "First mismatch (disk L{} vs search line {s_ln}):\n  search: {s_txt}\n  disk:   {d_txt}\n",
            d_idx + offset
        ));
        d_idx
    } else {
        align
    };

    let mut win_s = center.saturating_sub(6);
    let win_e = (win_s + 22).min(lines.len());
    if win_e - win_s < 22 {
        win_s = win_e.saturating_sub(22);
    }
    msg.push_str(&format!(
        "Closest disk context [L{}-L{}] (retry splice directly without re-reading):\n",
        win_s + offset,
        (win_e + offset).saturating_sub(1)
    ));
    for (idx, line) in lines.iter().enumerate().take(win_e).skip(win_s) {
        msg.push_str(&format!("{}│ {line}\n", idx + offset));
    }
    msg
}

pub(crate) fn format_malformed_hunk(
    payload_lines: &[&str],
    focus_ln: usize,
    reason: &str,
    hint: &str,
    show_tail: bool,
) -> String {
    let ln = focus_ln.max(1);
    let mut out = format!("{reason} (payload line {ln}; {hint})");
    if payload_lines.is_empty() {
        return out;
    }
    let idx = ln.saturating_sub(1).min(payload_lines.len() - 1);
    let s = idx.saturating_sub(1);
    let e = (idx + 3).min(payload_lines.len());
    out.push_str(&format!("\nHunk payload around line {ln}:\n"));
    for (i, line) in payload_lines.iter().enumerate().take(e).skip(s) {
        out.push_str(&format!("p{}│ {}\n", i + 1, trunc_line(line)));
    }
    if show_tail && payload_lines.len() > e {
        let tail_s = payload_lines.len().saturating_sub(3).max(e);
        if tail_s > e {
            out.push_str("...\n");
        }
        for (i, line) in payload_lines.iter().enumerate().skip(tail_s) {
            out.push_str(&format!("p{}│ {}\n", i + 1, trunc_line(line)));
        }
    }
    if let Some(hint_line) = payload_lines.iter().find_map(|l| leaked_mcp_tail_hint(l)) {
        out.push('\n');
        out.push_str(hint_line);
        out.push('\n');
    }
    out
}
