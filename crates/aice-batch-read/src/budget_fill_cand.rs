use crate::budget::{count_cl100k_exact, truncate_to_token_budget};

pub(crate) const SHORT_FILE_MAX_LINES: usize = 80;
pub(crate) const SHORT_FILE_MAX_BYTES: usize = 3_600;

pub struct BudgetCandidate {
    pub rel_path: String,
    pub header: String,
    pub emitted: String,
    pub outline_text: String,
    pub is_expanded: bool,
    pub synthetic_module_line: Option<String>,
    /// Native body with disk-line anchors when `emitted` is IR/idiom-compressed (honest cap cursors).
    pub native_alt: Option<String>,
    pub raw_lines: usize,
    pub raw_bytes: usize,
    pub is_markdown: bool,
    pub is_outline: bool,
    pub is_dir: bool,
}
pub(crate) struct ActiveSlot {
    pub orig_idx: usize,
    pub current: String,
    pub full_tok: usize,
    pub tok: usize,
    pub outline: Option<(String, usize)>,
    pub compacted: bool,
    pub kept: bool,
}

impl ActiveSlot {
    pub(crate) fn new(orig_idx: usize, cand: &BudgetCandidate) -> Self {
        let current = cand.emitted.clone();
        let full_tok = count_cl100k_exact(&current);
        let outline = if !has_usable_outline(cand) {
            None
        } else {
            let s = format!(
                "{}// [compacted to :outline to fit token budget]\n{}",
                cand.header, cand.outline_text
            );
            let ot = count_cl100k_exact(&s);
            (ot < full_tok).then_some((s, ot))
        };
        Self { orig_idx, current, full_tok, tok: full_tok, outline, compacted: false, kept: true }
    }
}

pub(crate) fn is_short_file_candidate(cand: &BudgetCandidate) -> bool {
    let body = cand.emitted.strip_prefix(&cand.header).unwrap_or(&cand.emitted);
    let effective_lines = if cand.raw_lines > 0 { cand.raw_lines } else { body.lines().count() };
    let effective_bytes = if cand.raw_bytes > 0 { cand.raw_bytes } else { body.len() };
    effective_lines <= SHORT_FILE_MAX_LINES && (cand.is_markdown || effective_bytes <= SHORT_FILE_MAX_BYTES)
}

pub(crate) fn has_usable_outline(cand: &BudgetCandidate) -> bool {
    if cand.outline_text.trim().is_empty()
        || cand.outline_text.contains("// (no AST symbols")
        || is_short_file_candidate(cand)
    {
        return false;
    }
    if cand.is_markdown {
        let headings = cand
            .outline_text
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with("//")
            })
            .count();
        if headings < 3 {
            return false;
        }
    }
    true
}

fn first_outline_line(cand: &BudgetCandidate) -> Option<&str> {
    if !has_usable_outline(cand) {
        return None;
    }
    cand.outline_text
        .lines()
        .find(|l| !is_non_content_marker(cand, l) && !l.trim().starts_with("// Auto-outlined "))
}

pub(crate) fn is_non_content_marker(cand: &BudgetCandidate, line: &str) -> bool {
    let t = line.trim();
    t.is_empty()
        || t.starts_with("// ... [truncated")
        || t == "// ..."
        || t.starts_with("// [compacted to :outline")
        || cand.synthetic_module_line.as_deref() == Some(t)
}

pub(crate) fn content_line_count(cand: &BudgetCandidate, text: &str) -> usize {
    text.lines()
        .skip(cand.header.lines().count())
        .filter(|l| !is_non_content_marker(cand, l))
        .count()
}

pub(crate) fn min_kept_lines(cand: &BudgetCandidate) -> usize {
    if cand.header.is_empty() {
        1
    } else {
        cand.header.lines().count() + 1
    }
}

pub(crate) fn has_target_identity(cand: &BudgetCandidate, text: &str) -> bool {
    if cand.header.is_empty() {
        return !text.is_empty() && text.contains(&cand.rel_path);
    }
    let hdr_line = cand.header.lines().next().unwrap_or("");
    !hdr_line.is_empty()
        && text.starts_with(cand.header.as_str())
        && content_line_count(cand, text) >= 1
}

pub(crate) fn minimal_target_tokens(cand: &BudgetCandidate) -> Option<usize> {
    let full_tok = count_cl100k_exact(&cand.emitted);
    if cand.header.is_empty() {
        return Some(full_tok);
    }
    let first_content = cand
        .emitted
        .lines()
        .skip(cand.header.lines().count())
        .find(|l| !is_non_content_marker(cand, l))?;
    let mut best = ["// ... [truncated]\n", "// ...\n"]
        .into_iter()
        .map(|tail| count_cl100k_exact(&format!("{}{first_content}\n{tail}", cand.header)))
        .min()?
        .min(full_tok);
    if let Some(ol_line) = first_outline_line(cand)
        && let Some(ol_min) = ["// ... [truncated]\n", "// ...\n"]
            .into_iter()
            .map(|tail| {
                count_cl100k_exact(&format!(
                    "{}// [compacted to :outline to fit token budget]\n{ol_line}\n{tail}",
                    cand.header
                ))
            })
            .min()
    {
        best = best.min(ol_min);
    }
    Some(best)
}

pub(crate) fn fit_minimal_target(cand: &BudgetCandidate, budget: usize) -> Option<String> {
    if cand.header.is_empty() {
        return (count_cl100k_exact(&cand.emitted) <= budget).then(|| cand.emitted.clone());
    }
    let first_content = cand
        .emitted
        .lines()
        .skip(cand.header.lines().count())
        .find(|l| !is_non_content_marker(cand, l))?;
    if let Some(fit) = ["// ... [truncated]\n", "// ...\n"]
        .into_iter()
        .map(|tail| format!("{}{first_content}\n{tail}", cand.header))
        .find(|s| count_cl100k_exact(s) <= budget)
    {
        return Some(fit);
    }
    if let Some(ol_line) = first_outline_line(cand)
        && let Some(fit) = ["// ... [truncated]\n", "// ...\n"]
            .into_iter()
            .map(|tail| {
                format!(
                    "{}// [compacted to :outline to fit token budget]\n{ol_line}\n{tail}",
                    cand.header
                )
            })
            .find(|s| count_cl100k_exact(s) <= budget)
    {
        return Some(fit);
    }
    if count_cl100k_exact(first_content) > 40 {
        return fit_truncated_single_line(cand, first_content, budget);
    }
    None
}

fn fit_truncated_single_line(
    cand: &BudgetCandidate,
    line: &str,
    budget: usize,
) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let tail = "// ...\n";
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let prefix: String = chars[..mid].iter().collect();
        let probe = format!("{}{prefix}...\n{tail}", cand.header);
        if count_cl100k_exact(&probe) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo < 8 {
        return None;
    }
    let prefix: String = chars[..lo].iter().collect();
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let out = format!("{}{trimmed}...\n{tail}", cand.header);
    (count_cl100k_exact(&out) <= budget).then_some(out)
}

pub(crate) fn is_viable_candidate(cand: &BudgetCandidate, max_tokens: usize) -> bool {
    if !cand.header.is_empty() && content_line_count(cand, &cand.emitted) == 0 {
        return false;
    }
    if cand.emitted.lines().count() <= 4 && count_cl100k_exact(&cand.emitted) <= max_tokens {
        return true;
    }
    if !cand.header.is_empty() && count_cl100k_exact(&cand.header) >= max_tokens {
        return false;
    }
    fit_minimal_target(cand, max_tokens).is_some()
}

pub(crate) fn trim_candidate_to_quota(
    cand: &BudgetCandidate,
    current: &str,
    full_tok: usize,
    quota: usize,
) -> Option<(String, bool)> {
    let hint = if quota < 16 {
        "// ... [truncated]".to_string()
    } else {
        format!("// ... [truncated {}; {} tokens]", cand.rel_path, full_tok)
    };
    let (trimmed, was_trunc) = truncate_to_token_budget(current, quota, Some(&hint));
    if count_cl100k_exact(&trimmed) <= quota && has_target_identity(cand, &trimmed) {
        Some((trimmed, was_trunc))
    } else {
        fit_minimal_target(cand, quota).map(|min_fit| (min_fit, true))
    }
}

pub(crate) fn footer_reserve_for(
    omitted: usize,
    alive: usize,
    max_tokens: usize,
    min_alive_tok: usize,
) -> usize {
    if omitted == 0 {
        return 0;
    }
    let join_sep = alive.saturating_sub(1);
    let long_ft = count_cl100k_exact(&format!("// +{omitted} more target(s) omitted (budget)\n")) + 1;
    if max_tokens >= join_sep + long_ft + min_alive_tok {
        return long_ft;
    }
    let short_ft = count_cl100k_exact(&format!("// +{omitted} omitted\n")) + 1;
    if max_tokens >= join_sep + short_ft + min_alive_tok {
        return short_ft;
    }
    0
}

pub(crate) fn append_omitted_notice(joined: String, omitted: usize, max_tokens: usize) -> String {
    let long = if joined.is_empty() {
        format!("// +{omitted} target(s) omitted (budget)\n")
    } else {
        format!("// +{omitted} more target(s) omitted (budget)\n")
    };
    let short = format!("// +{omitted} omitted\n");
    let cands: [&str; 3] = if joined.is_empty() {
        [&long, &short, "// ...\n"]
    } else {
        [&long, &short, ""]
    };
    for cand in cands.into_iter().filter(|c| !c.is_empty()) {
        let with_footer = if joined.is_empty() {
            cand.to_string()
        } else if joined.ends_with('\n') {
            format!("{joined}{cand}")
        } else {
            format!("{joined}\n{cand}")
        };
        if count_cl100k_exact(&with_footer) <= max_tokens {
            return with_footer;
        }
    }
    joined
}
