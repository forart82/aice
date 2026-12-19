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

fn has_swap_closing_eq(rest: &[&str]) -> bool {
    for (j, l) in rest.iter().enumerate() {
        let t = l.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        if is_hunk_fence_line(t, b'<') || is_hunk_fence_line(t, b'>') {
            return false;
        }
        if is_hunk_fence_line(t, b'=') {
            return next_non_empty_starts_hunk_or_header(&rest[j + 1..]);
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
    if *hunk_stage == 3 {
        if is_hunk_fence_line(trimmed, b'=') {
            *hunk_stage = 0;
        }
        return HunkScanAction::Consume;
    }
    if is_hunk_fence_line(trimmed, b'>') {
        if *hunk_stage == 1 && has_swap_closing_eq(&lines[idx + 1..]) {
            *hunk_stage = 3;
        } else {
            *hunk_stage = 0;
        }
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

#[cfg(test)]
mod tests {
    use super::{HunkScanAction, step_hunk_scan};

    #[test]
    fn swapped_fence_keeps_header_like_and_fence_lines_inside_hunk_until_closing_eq() {
        let lines = vec![
            "=== a.rs ===",
            "<<<",
            "old()",
            ">>>",
            "=== not_a_header ===",
            "```rust",
            "new()",
            "```",
            "===",
            "=== b.rs ===",
        ];
        let mut stage = 0u8;
        let mut actions = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            actions.push(step_hunk_scan(&lines, i, line.trim(), "rs", &mut stage));
        }
        assert_eq!(actions[0], HunkScanAction::NotInHunk);
        assert_eq!(actions[1], HunkScanAction::Consume); // <<<
        assert_eq!(actions[3], HunkScanAction::Consume); // >>> -> stage 3
        assert_eq!(actions[4], HunkScanAction::Consume); // =not_a_header kept inside
        assert_eq!(actions[5], HunkScanAction::Consume); // ```rust kept inside
        assert_eq!(actions[8], HunkScanAction::Consume); // === -> stage 0
        assert_eq!(actions[9], HunkScanAction::NotInHunk); // =b.rs is next section
        assert_eq!(stage, 0);
    }

    #[test]
    fn normal_hunk_and_truncated_swap_keep_existing_behavior() {
        let normal = vec!["<<<", "old", "===", "new", ">>>", "=b.rs"];
        let mut stage = 0u8;
        assert_eq!(step_hunk_scan(&normal, 0, "<<<", "rs", &mut stage), HunkScanAction::Consume);
        assert_eq!(stage, 1);
        assert_eq!(step_hunk_scan(&normal, 2, "===", "rs", &mut stage), HunkScanAction::Consume);
        assert_eq!(stage, 2);
        assert_eq!(step_hunk_scan(&normal, 4, ">>>", "rs", &mut stage), HunkScanAction::Consume);
        assert_eq!(stage, 0);

        let truncated = vec!["<<<", "old", ">>>", "=b.rs"];
        stage = 0;
        assert_eq!(step_hunk_scan(&truncated, 0, "<<<", "rs", &mut stage), HunkScanAction::Consume);
        assert_eq!(step_hunk_scan(&truncated, 2, ">>>", "rs", &mut stage), HunkScanAction::Consume);
        assert_eq!(stage, 0);
    }
}
