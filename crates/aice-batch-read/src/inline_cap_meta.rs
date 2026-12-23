//! Inline-cap metadata line classification, disk-line anchor parsing, and Rule 11
//! metadata-first shedding: optional 4Q enrichment header lines are shed in strict
//! priority order (`// git:` -> `// also-in:` -> `// uses:`/`// used-by:`) before any code line
//! is truncated under the inline byte cap.

pub(crate) fn parse_range_tag(line: &str, prefix: &str) -> Option<(usize, usize)> {
    let idx = line.rfind(prefix)?;
    let rest = &line[idx + prefix.len()..];
    let (a, b_raw) = rest.split_once("-L")?;
    let b_digits: String = b_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    let start = a.parse::<usize>().ok()?;
    let end = b_digits.parse::<usize>().ok()?;
    Some((start, end))
}

pub(crate) fn parse_slice_header(line: &str) -> Option<(usize, usize)> {
    ["// slice: L", "// [L", "// aice L"]
        .into_iter()
        .find(|p| line.starts_with(p))
        .and_then(|p| parse_range_tag(line, p))
}

pub(crate) fn is_aice_metadata_line(line: &str) -> bool {
    line.starts_with("// [fuzzy-") || line.starts_with("// [compacted to ")
        || line.starts_with("// [no regex matches ") || line.starts_with("// siblings in ")
        || line.starts_with("// Auto-outlined ")
        || line.starts_with("// git") || line.starts_with("//   ")
        || line.starts_with("// uses:") || line.starts_with("// used-by:")
        || line.starts_with("// also-in") || line.starts_with("// idioms:")
        || line.starts_with("// imports (")
}

pub(crate) fn parse_single_line_tag(line: &str) -> Option<usize> {
    let idx = line.rfind("# [L")?;
    line[idx + 4..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
}

fn is_git_line(line: &str) -> bool {
    line.starts_with("// git") || line.starts_with("//   ")
}

fn is_also_in_line(line: &str) -> bool {
    line.starts_with("// also-in")
}

fn is_relations_line(line: &str) -> bool {
    line.starts_with("// uses:") || line.starts_with("// used-by:")
}

/// Shed stages in strict priority order (first shed first).
pub(crate) const SHED_STAGES: [fn(&str) -> bool; 3] = [is_git_line, is_also_in_line, is_relations_line];

/// Removes header lines matching `pred`, keeping every other header line byte-identical.
pub(crate) fn shed_header_lines(header: &str, pred: fn(&str) -> bool) -> String {
    header.split_inclusive('\n').filter(|l| !pred(l.trim_end_matches(['\n', '\r']))).collect()
}

pub(crate) fn push_read_flag(flags: &mut Vec<String>, flag: &str) {
    if !flag.is_empty() && !flags.iter().any(|f| f == flag) && flags.len() < 12 {
        flags.push(flag.to_string());
    }
}

pub(crate) fn collect_output_flags(
    truncated: bool,
    compacted: bool,
    auto_outlined: bool,
    ir_emitted: bool,
    emitted: &str,
    selector_kind: Option<&str>,
) -> Vec<String> {
    let mut flags = Vec::new();
    if truncated { push_read_flag(&mut flags, "truncated"); }
    if compacted { push_read_flag(&mut flags, "compacted"); }
    if auto_outlined { push_read_flag(&mut flags, "auto_outlined"); }
    if ir_emitted { push_read_flag(&mut flags, "ir_emitted"); }
    if emitted.contains("[capped at inline limit")
        || emitted.contains("saved to:")
        || emitted.contains("narrow with ")
    {
        push_read_flag(&mut flags, "spill_tip");
    }
    if let Some(sel) = selector_kind {
        push_read_flag(&mut flags, sel);
    }
    flags
}

pub(crate) const MAX_CONTINUATION_CHUNKS: usize = 4;

pub(crate) struct CapFooterCtx<'a> {
    pub rel_path: &'a str,
    pub lines: &'a [&'a str],
    pub states: &'a [(usize, Option<usize>)],
    pub file_end: Option<usize>,
    pub quota: usize,
    pub is_outline: bool,
    pub ir_body: bool,
    pub cli_full_hint: bool,
}

/// Computes up to `MAX_CONTINUATION_CHUNKS` exact contiguous line ranges directly
/// from `lines[idx..]` so each range fits strictly `<= quota` (including slice
/// header overhead) when read directly via CLI or MCP.
pub(crate) fn plan_continuation_chunks(
    rel_path: &str,
    lines: &[&str],
    states: &[(usize, Option<usize>)],
    idx: usize,
    quota: usize,
    end_line: Option<usize>,
) -> Vec<(usize, usize)> {
    if idx >= lines.len() || quota == 0 {
        return Vec::new();
    }
    let hdr_reserve = rel_path.len().saturating_add(160).min(quota / 3);
    let chunk_budget = quota.saturating_sub(hdr_reserve).max(1);
    let mut chunks = Vec::with_capacity(MAX_CONTINUATION_CHUNKS);
    let mut pos = idx;
    while pos < lines.len() && chunks.len() < MAX_CONTINUATION_CHUNKS {
        while pos < lines.len() && is_aice_metadata_line(lines[pos]) {
            pos += 1;
        }
        if pos >= lines.len() || parse_slice_header(lines[pos]).is_some() {
            break;
        }
        let start_ln = states[pos].0;
        let mut end_ln = start_ln;
        let mut bytes = 0usize;
        let mut took_any = false;
        while pos < lines.len() {
            let ln = lines[pos];
            if parse_slice_header(ln).is_some() {
                break;
            }
            if is_aice_metadata_line(ln) {
                pos += 1;
                continue;
            }
            let line_bytes = ln.len().saturating_add(1);
            if took_any && bytes.saturating_add(line_bytes) > chunk_budget {
                break;
            }
            bytes = bytes.saturating_add(line_bytes);
            end_ln = states[pos].0;
            took_any = true;
            pos += 1;
            if let Some(limit_end) = end_line && end_ln >= limit_end {
                break;
            }
        }
        if !took_any {
            break;
        }
        let clamped_end = end_line.map_or(end_ln, |e| end_ln.min(e)).max(start_ln);
        chunks.push((start_ln, clamped_end));
        if let Some(limit_end) = end_line && clamped_end >= limit_end {
            break;
        }
    }
    chunks
}

pub(crate) fn format_cap_footer(ctx: &CapFooterCtx<'_>, kept_total: usize) -> String {
    let idx = kept_total.min(ctx.lines.len());
    let (next_ln, end_line) = ctx.states[idx];
    let full_opt = if ctx.cli_full_hint { ", or pass --full" } else { "" };

    if !ctx.is_outline && !ctx.ir_body && idx < ctx.lines.len() {
        let chunks = plan_continuation_chunks(
            ctx.rel_path,
            ctx.lines,
            ctx.states,
            idx,
            ctx.quota,
            end_line,
        );
        if !chunks.is_empty() {
            let (s1, e1) = chunks[0];
            if chunks.len() == 1 {
                return format!(
                    "// ... [capped at inline limit; next: {}:L{s1}-L{e1}{full_opt}]\n",
                    ctx.rel_path
                );
            }
            let parallel: Vec<String> = chunks[1..]
                .iter()
                .map(|(s, e)| format!("{}:L{s}-L{e}", ctx.rel_path))
                .collect();
            return format!(
                "// ... [capped at inline limit; next: {}:L{s1}-L{e1} | parallel: {}{full_opt}]\n",
                ctx.rel_path,
                parallel.join(", ")
            );
        }
    }

    match end_line {
        Some(end) if next_ln <= end => {
            format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{end}{full_opt}]\n", ctx.rel_path)
        }
        Some(_) => {
            if let Some((s, e)) = ctx.lines.get(idx).and_then(|h| parse_slice_header(h)) {
                return format!("// ... [capped at inline limit; next: {}:L{s}-L{e}{full_opt}]\n", ctx.rel_path);
            }
            match ctx.file_end {
                Some(fe) if next_ln <= fe => {
                    format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{fe}{full_opt}]\n", ctx.rel_path)
                }
                _ => format!("// ... [capped at inline limit{full_opt}]\n"),
            }
        }
        None => format!(
            "// ... [capped at inline limit; next: {}:L{next_ln}-L{}{full_opt}]\n",
            ctx.rel_path,
            next_ln.saturating_add(150)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shed_order_and_identity() {
        let hdr = "// file: a.rs [L1-L9] (rust)\n// git (churn: 4/30d):\n//   1. abc 1d @x \"s\"\n// uses: b.rs:f | used-by: c.rs:L3\n// also-in: d.rs:L1\n";
        let g = shed_header_lines(hdr, SHED_STAGES[0]);
        assert_eq!(g, "// file: a.rs [L1-L9] (rust)\n// uses: b.rs:f | used-by: c.rs:L3\n// also-in: d.rs:L1\n");
        let a = shed_header_lines(&g, SHED_STAGES[1]);
        assert_eq!(a, "// file: a.rs [L1-L9] (rust)\n// uses: b.rs:f | used-by: c.rs:L3\n");
        let u = shed_header_lines(&a, SHED_STAGES[2]);
        assert_eq!(u, "// file: a.rs [L1-L9] (rust)\n");
    }

    #[test]
    fn plan_continuation_chunks_splits_dense_tail_without_overlap() {
        let row = "x".repeat(400);
        let mut lines = vec!["// file: docs/spec.md [L1-L60] (markdown)"];
        lines.extend(std::iter::repeat_n(row.as_str(), 60));
        let mut states = vec![(1, Some(60)), (1, Some(60))];
        for ln in 2..=61 {
            states.push((ln, Some(60)));
        }
        let chunks = plan_continuation_chunks("docs/spec.md", &lines, &states, 11, 8_800, Some(60));
        assert!(chunks.len() >= 2 && chunks.len() <= MAX_CONTINUATION_CHUNKS);
        assert_eq!(chunks[0].0, 11);
        assert_eq!(chunks.last().unwrap().1, 60);
        for w in chunks.windows(2) {
            assert_eq!(w[1].0, w[0].1 + 1);
        }
    }
}
