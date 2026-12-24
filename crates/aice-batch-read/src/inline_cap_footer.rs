use crate::inline_cap_meta::{
    is_aice_metadata_line, parse_outline_line_span, parse_slice_header,
};

pub(crate) const MAX_CONTINUATION_CHUNKS: usize = 4;

pub(crate) struct CapFooterCtx<'a> {
    pub rel_path: &'a str,
    pub lines: &'a [&'a str],
    pub states: &'a [(usize, Option<usize>)],
    pub file_end: Option<usize>,
    pub chunk_quota: usize,
    pub is_outline: bool,
    pub is_dir: bool,
    pub is_mcp: bool,
    pub ir_body: bool,
    pub cli_full_hint: bool,
}

pub(crate) fn format_omitted_inline_footer(omitted: &[String], max_bytes: usize) -> String {
    if omitted.is_empty() || max_bytes == 0 {
        return String::new();
    }
    let prefix = format!("// +{} more file(s) omitted (inline limit): ", omitted.len());
    let mut line = prefix.clone();
    let max_line = max_bytes.min(240).saturating_sub(1);
    for (i, rel) in omitted.iter().enumerate() {
        let sep = if i == 0 { "" } else { ", " };
        let rem = omitted.len().saturating_sub(i);
        let more = format!(", +{rem} more");
        if line.len() + sep.len() + rel.len() + (if rem > 1 { more.len() } else { 0 }) > max_line {
            if i > 0 {
                line.push_str(&format!(", +{rem} more"));
            }
            break;
        }
        line.push_str(sep);
        line.push_str(rel);
    }
    if line == prefix {
        line = format!("// +{} more file(s) omitted (inline limit)", omitted.len());
    }
    line.push('\n');
    if line.len() <= max_bytes {
        line
    } else {
        let short = format!("// +{} omitted\n", omitted.len());
        if short.len() <= max_bytes { short } else { String::new() }
    }
}

/// Computes up to `MAX_CONTINUATION_CHUNKS` exact contiguous line ranges directly
/// from `lines[idx..]` so each range fits strictly `<= quota` (including slice
/// header overhead) when read directly via CLI or MCP. Handles merged multi-slice headers cleanly.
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
    let mut cur_end = end_line;
    while pos < lines.len() && chunks.len() < MAX_CONTINUATION_CHUNKS {
        while pos < lines.len() {
            if let Some((_, se)) = parse_slice_header(lines[pos]) {
                cur_end = Some(se);
                pos += 1;
            } else if is_aice_metadata_line(lines[pos]) {
                pos += 1;
            } else {
                break;
            }
        }
        if pos >= lines.len() {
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
            if let Some(limit_end) = cur_end && end_ln >= limit_end {
                break;
            }
        }
        if !took_any {
            break;
        }
        let clamped_end = cur_end.map_or(end_ln, |e| end_ln.min(e)).max(start_ln);
        chunks.push((start_ln, clamped_end));
        if let Some(limit_end) = cur_end
            && clamped_end >= limit_end
            && !lines[pos..].iter().any(|l| parse_slice_header(l).is_some())
        {
            break;
        }
    }
    chunks
}

fn plan_outline_continuation_chunks(
    rel_path: &str,
    lines: &[&str],
    states: &[(usize, Option<usize>)],
    idx: usize,
    quota: usize,
    file_end: Option<usize>,
) -> Vec<(usize, usize)> {
    if idx >= lines.len() || quota == 0 {
        return Vec::new();
    }
    let hdr_reserve = rel_path.len().saturating_add(280).min(quota / 3);
    let chunk_budget = quota.saturating_sub(hdr_reserve).max(1);
    let mut chunks = Vec::with_capacity(MAX_CONTINUATION_CHUNKS);
    let mut pos = idx;
    while pos < lines.len() && chunks.len() < MAX_CONTINUATION_CHUNKS {
        while pos < lines.len() && is_aice_metadata_line(lines[pos]) {
            pos += 1;
        }
        if pos >= lines.len() {
            break;
        }
        let start_ln = parse_outline_line_span(lines[pos]).map_or(states[pos].0, |(s, _)| s);
        let mut max_end = start_ln;
        let mut bytes = 0usize;
        let mut took_any = false;
        while pos < lines.len() {
            let ln = lines[pos];
            if is_aice_metadata_line(ln) {
                pos += 1;
                continue;
            }
            let line_bytes = ln.len().saturating_add(1);
            if took_any && bytes.saturating_add(line_bytes) > chunk_budget {
                break;
            }
            bytes = bytes.saturating_add(line_bytes);
            if let Some((_, le)) = parse_outline_line_span(ln) {
                max_end = max_end.max(le);
            }
            took_any = true;
            pos += 1;
        }
        if !took_any {
            break;
        }
        let next_start = lines[pos..]
            .iter()
            .find(|l| !is_aice_metadata_line(l))
            .and_then(|l| parse_outline_line_span(l).map(|(s, _)| s));
        let end_ln = match next_start {
            Some(ns) if ns > start_ln => ns.saturating_sub(1),
            _ => file_end.map_or(max_end, |fe| max_end.max(fe)).max(start_ln),
        };
        let clamped_end = file_end.map_or(end_ln, |fe| end_ln.min(fe)).max(start_ln);
        chunks.push((start_ln, clamped_end));
        if pos >= lines.len() {
            break;
        }
    }
    chunks
}

pub(crate) fn format_cap_footer(ctx: &CapFooterCtx<'_>, kept_total: usize) -> String {
    if ctx.is_dir {
        let clean = ctx.rel_path.trim_end_matches('/');
        let (sub_prefix, dir_arg) = if clean.is_empty() || clean == "." {
            (String::new(), ".".to_string())
        } else {
            (format!("{clean}/"), format!("{clean}/"))
        };
        return if ctx.is_mcp {
            format!(
                "// ... [capped at inline limit; narrow with path:\"{sub_prefix}<subdir>/\" or glob:\"*.ext\"]\n"
            )
        } else {
            format!(
                "// ... [capped at inline limit; narrow with aice find {sub_prefix}<subdir> or aice search <pat> {dir_arg}]\n"
            )
        };
    }
    let idx = kept_total.min(ctx.lines.len());
    let (next_ln, end_line) = ctx.states[idx];
    let full_opt = if ctx.cli_full_hint { ", or pass --full" } else { "" };
    let suffix = if ctx.is_outline { ":outline" } else { "" };

    if !ctx.ir_body && idx < ctx.lines.len() {
        let chunks = if ctx.is_outline {
            plan_outline_continuation_chunks(
                ctx.rel_path, ctx.lines, ctx.states, idx, ctx.chunk_quota, ctx.file_end.or(end_line),
            )
        } else {
            plan_continuation_chunks(
                ctx.rel_path, ctx.lines, ctx.states, idx, ctx.chunk_quota, end_line,
            )
        };
        if !chunks.is_empty() {
            let (s1, e1) = chunks[0];
            if chunks.len() == 1 {
                return format!(
                    "// ... [capped at inline limit; next: {}:L{s1}-L{e1}{suffix}{full_opt}]\n",
                    ctx.rel_path
                );
            }
            let parallel: Vec<String> = chunks[1..]
                .iter()
                .map(|(s, e)| format!("{}:L{s}-L{e}{suffix}", ctx.rel_path))
                .collect();
            return format!(
                "// ... [capped at inline limit; batch ALL in SAME turn; next: {}:L{s1}-L{e1}{suffix} | parallel: {}{full_opt}]\n",
                ctx.rel_path,
                parallel.join(", ")
            );
        }
    }

    match end_line {
        Some(end) if next_ln <= end => {
            format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{end}{suffix}{full_opt}]\n", ctx.rel_path)
        }
        Some(_) => {
            if let Some((s, e)) = ctx.lines.get(idx).and_then(|h| parse_slice_header(h)) {
                return format!("// ... [capped at inline limit; next: {}:L{s}-L{e}{suffix}{full_opt}]\n", ctx.rel_path);
            }
            match ctx.file_end {
                Some(fe) if next_ln <= fe => {
                    format!("// ... [capped at inline limit; next: {}:L{next_ln}-L{fe}{suffix}{full_opt}]\n", ctx.rel_path)
                }
                _ => format!("// ... [capped at inline limit{full_opt}]\n"),
            }
        }
        None => format!(
            "// ... [capped at inline limit; next: {}:L{next_ln}-L{}{suffix}{full_opt}]\n",
            ctx.rel_path,
            next_ln.saturating_add(150)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
