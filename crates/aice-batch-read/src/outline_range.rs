use aice_lang_registry::{LanguageId, OutlineEntry, OutlineView};

use crate::inline_cap_meta::{parse_range_tag, parse_single_line_tag};
use crate::outline_fmt::format_outline_entries;
use crate::transpile_helpers::extract_ts_reexport_outline;

/// Renders a ranged outline containing only AST symbols (or TS re-exports / Markdown headings)
/// whose line spans intersect `[start, end]`, or a clean empty-range notice when none fall in range.
pub(crate) fn render_outline_range(
    outline: Option<&OutlineView>,
    lang: LanguageId,
    src: &str,
    rel_path: &str,
    total_lines: usize,
    start: usize,
    end: usize,
) -> String {
    let s = start.max(1);
    let e = end.max(s);
    if total_lines == 0 || s > total_lines {
        return format!(
            "// (no outline symbols in L{s}-L{e} of {rel_path}; total {total_lines}L)\n"
        );
    }
    let clamped_e = e.min(total_lines);

    if let Some(ov) = outline {
        let filtered: Vec<OutlineEntry> = ov
            .entries
            .iter()
            .filter(|entry| entry.end_line >= s && entry.start_line <= clamped_e)
            .cloned()
            .collect();
        if !filtered.is_empty() {
            let mut out = String::new();
            format_outline_entries(&filtered, lang, src, false, &mut out);
            return out;
        }
        if ov.entries.is_empty() {
            let reexports: Vec<String> = extract_ts_reexport_outline(lang, src)
                .into_iter()
                .filter(|line| line_tag_intersects(line, s, clamped_e))
                .collect();
            if !reexports.is_empty() {
                let mut out = reexports.join("\n");
                out.push('\n');
                return out;
            }
        }
        return format!(
            "// (no AST symbols in L{s}-L{clamped_e} of {rel_path}; total {total_lines}L)\n"
        );
    }

    if lang == LanguageId::Markdown {
        let mut out = String::new();
        for (idx, line) in src.lines().enumerate() {
            let ln = idx + 1;
            if ln < s {
                continue;
            }
            if ln > clamped_e {
                break;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                out.push_str(&format!("L{ln}: {trimmed}\n"));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }

    format!(
        "// (no outline symbols in L{s}-L{clamped_e} of {rel_path}; use {rel_path}:L{s}-L{clamped_e} to read lines)\n"
    )
}

fn line_tag_intersects(line: &str, start: usize, end: usize) -> bool {
    if let Some((ls, le)) = parse_range_tag(line, "[L") {
        return le >= start && ls <= end;
    }
    if let Some(ln) = parse_single_line_tag(line) {
        return ln >= start && ln <= end;
    }
    true
}
