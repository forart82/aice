use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_batch_write::JsonSpliceInfo;
use aice_governance::{Governed, escape_json_str};

pub(crate) fn snapshot_authorized_text(governed: &Governed) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    for ap in governed.authorized_paths() {
        if !ap.is_binary
            && ap.canonical.is_file()
            && let Ok(txt) = std::fs::read_to_string(&ap.canonical)
        {
            out.insert(ap.canonical.clone(), txt);
        }
    }
    out
}

fn diff_line_bounds(orig: &str, new: &str) -> (usize, usize, String, String) {
    let a: Vec<&str> = orig.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    let max_suf = (a.len() - prefix).min(b.len() - prefix);
    while suffix < max_suf && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }
    let old_slice = a[prefix..a.len() - suffix].join("\n");
    let new_slice = b[prefix..b.len() - suffix].join("\n");
    let start_line = prefix + 1;
    let end_line = (a.len() - suffix).max(start_line);
    (start_line, end_line, old_slice, new_slice)
}

pub(crate) fn refine_hunk_json_info(
    info: &mut JsonSpliceInfo,
    pre_disk: &BTreeMap<PathBuf, String>,
) {
    let orig = pre_disk
        .get(Path::new(&info.file_path))
        .map(String::as_str)
        .unwrap_or("");
    let needs_hunk_fix = info.symbol == ":hunk"
        || (info.original_snippet.is_empty() && info.new_snippet.contains("<<<"));
    if needs_hunk_fix && orig != info.modified_code {
        let (sl, el, old_snip, new_snip) = diff_line_bounds(orig, &info.modified_code);
        info.start_line = sl;
        info.end_line = el;
        info.original_snippet = old_snip;
        info.new_snippet = new_snip;
    }
    let edit_count_for_main = info
        .batch_edits
        .iter()
        .filter(|e| e.file_path == info.file_path)
        .count();
    for be in &mut info.batch_edits {
        if be.file_path == info.file_path
            && edit_count_for_main == 1
            && (be.symbol == ":hunk"
                || (be.original_snippet.is_empty() && be.new_snippet.contains("<<<")))
            && orig != info.modified_code
        {
            let (sl, el, old_snip, new_snip) = diff_line_bounds(orig, &info.modified_code);
            be.start_line = sl;
            be.end_line = el;
            be.original_snippet = old_snip;
            be.new_snippet = new_snip;
        }
    }
}

fn split_lines_keep(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if s.ends_with('\n') {
        lines.pop();
    }
    lines
}

pub(crate) fn unified_diff_text(display_path: &str, old: &str, new: &str) -> String {
    let a = split_lines_keep(old);
    let b = split_lines_keep(new);
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    let max_suf = (a.len() - prefix).min(b.len() - prefix);
    while suffix < max_suf && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }
    let mut out = format!("--- a/{display_path}\n+++ b/{display_path}\n");
    if prefix + suffix == a.len() && prefix + suffix == b.len() {
        return out;
    }
    let gs = prefix.saturating_sub(3);
    let ctx_end = suffix.saturating_sub(3);
    let a_end = a.len() - ctx_end;
    let b_end = b.len() - ctx_end;
    let old_cnt = a_end - gs;
    let new_cnt = b_end - gs;
    let start_line = gs + 1;
    out.push_str(&format!("@@ -{start_line},{old_cnt} +{start_line},{new_cnt} @@\n"));
    for line in &a[gs..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &a[prefix..a.len() - suffix] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &b[prefix..b.len() - suffix] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &a[a.len() - suffix..a_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub(crate) fn compute_splice_diff(
    info: &JsonSpliceInfo,
    pre_disk: &BTreeMap<PathBuf, String>,
    dry_run: bool,
) -> String {
    if info.modified_files.is_empty() {
        let orig = pre_disk
            .get(Path::new(&info.file_path))
            .map(String::as_str)
            .unwrap_or("");
        return unified_diff_text(&info.file_path, orig, &info.modified_code);
    }
    let mut out = String::new();
    for fp in &info.modified_files {
        let orig = pre_disk.get(Path::new(fp)).map(String::as_str).unwrap_or("");
        let new_txt = if fp == &info.file_path {
            Some(info.modified_code.clone())
        } else if !dry_run {
            std::fs::read_to_string(fp).ok()
        } else {
            None
        };
        if let Some(nt) = new_txt {
            out.push_str(&unified_diff_text(fp, orig, &nt));
        }
    }
    out
}

pub(crate) fn inject_diff_field(rendered: String, diff_str: &str) -> String {
    let mut esc = String::with_capacity(diff_str.len() + 8);
    escape_json_str(diff_str, &mut esc);
    if let Some(prefix) = rendered.strip_suffix("\n}\n") {
        format!("{prefix},\n  \"diff\": {esc}\n}}\n")
    } else if let Some(prefix) = rendered.strip_suffix('}') {
        format!("{prefix},\"diff\":{esc}}}")
    } else {
        rendered
    }
}

pub(crate) fn strip_false_dry_run_prefix(emitted: &str) -> String {
    let mut out = String::with_capacity(emitted.len());
    for chunk in emitted.split_inclusive('\n') {
        if let Some(rest) = chunk.strip_prefix("[Dry Run] Successfully spliced ") {
            out.push_str("Successfully spliced ");
            out.push_str(rest);
        } else if let Some(rest) = chunk.strip_prefix("[Dry Run] No changes") {
            out.push_str("No changes");
            out.push_str(rest);
        } else {
            out.push_str(chunk);
        }
    }
    out
}
