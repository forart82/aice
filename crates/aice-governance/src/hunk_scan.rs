use crate::heredoc_targets::{
    is_hunk_fence_line, is_md_or_txt_section_target, is_text_or_md_ext, parse_heredoc_header_line,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkScanAction {
    NotInHunk,
    Consume,
    ReplaceWithClose,
    CloseBeforeHeader,
}

fn next_non_empty_starts_hunk_or_header(rest: &[&str]) -> bool {
    for l in rest {
        let t = l.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        if t.is_empty() {
            continue;
        }
        return is_hunk_fence_line(t, b'<')
            || (l.trim_start_matches('\u{FEFF}').starts_with('=')
                && parse_heredoc_header_line(t).is_some());
    }
    true
}

fn has_closing_gt_before_next_hunk(rest: &[&str]) -> bool {
    for l in rest {
        let t = l.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        if is_hunk_fence_line(t, b'>') {
            return true;
        }
        if is_hunk_fence_line(t, b'<') {
            return false;
        }
    }
    false
}

pub fn step_hunk_scan(
    lines: &[&str],
    idx: usize,
    trimmed: &str,
    ext: &str,
    hunk_stage: &mut u8,
) -> HunkScanAction {
    if *hunk_stage == 0 {
        if is_hunk_fence_line(trimmed, b'<') {
            *hunk_stage = 1;
            return HunkScanAction::Consume;
        }
        return HunkScanAction::NotInHunk;
    }
    if is_hunk_fence_line(trimmed, b'>') {
        *hunk_stage = 0;
        return HunkScanAction::Consume;
    }
    if *hunk_stage == 1 {
        if is_hunk_fence_line(trimmed, b'=') {
            *hunk_stage = 2;
        }
        return HunkScanAction::Consume;
    }
    if is_hunk_fence_line(trimmed, b'=')
        && !is_text_or_md_ext(ext)
        && ext != "rst"
        && next_non_empty_starts_hunk_or_header(&lines[idx + 1..])
    {
        *hunk_stage = 0;
        return HunkScanAction::ReplaceWithClose;
    }
    if lines[idx].trim_start_matches('\u{FEFF}').starts_with('=')
        && !trimmed.bytes().all(|b| b == b'=')
        && parse_heredoc_header_line(trimmed)
            .is_some_and(|tgt| !is_text_or_md_ext(ext) || is_md_or_txt_section_target(tgt))
        && !has_closing_gt_before_next_hunk(&lines[idx + 1..])
    {
        *hunk_stage = 0;
        return HunkScanAction::CloseBeforeHeader;
    }
    HunkScanAction::Consume
}
