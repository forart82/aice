//! Inline-cap metadata line classification, disk-line anchor parsing, and Rule 11
//! metadata-first shedding: optional 4Q enrichment header lines are shed in strict
//! priority order (`// git:` -> `// also-in:` -> `// uses:`/`// used-by:`) before any code line
//! is truncated under the inline byte cap.
use aice_aice_ir::IR_READ_ONLY_TAG;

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

pub(crate) fn parse_outline_line_span(line: &str) -> Option<(usize, usize)> {
    parse_range_tag(line, "[L").or_else(|| parse_single_line_tag(line).map(|s| (s, s)))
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

pub(crate) struct LineStates {
    pub states: Vec<(usize, Option<usize>)>,
    pub file_end: Option<usize>,
    pub min_keep: usize,
    pub is_outline: bool,
    pub ir_body: bool,
}

pub(crate) fn build_line_states(header: &str, lines: &[&str], explicit_outline: bool) -> LineStates {
    let header_range = parse_range_tag(header, " [L").or_else(|| parse_range_tag(header, "[L"));
    let (file_start, file_end) = (header_range.map_or(1, |(s, _)| s), header_range.map(|(_, e)| e));
    let hdr_count = header.lines().count().min(lines.len());
    let ir_body = header.contains(IR_READ_ONLY_TAG)
        || lines.iter().take(hdr_count).any(|l| l.starts_with("// idioms:"));
    let is_outline = explicit_outline
        || lines.iter().skip(hdr_count).take(2)
            .any(|l| l.starts_with("// [compacted to :outline") || l.starts_with("// Auto-outlined "));
    let (mut min_keep, mut init_start, mut init_end) = (hdr_count, file_start, file_end);
    while min_keep < lines.len() {
        let ln = lines[min_keep];
        if let Some((s, e)) = parse_slice_header(ln) {
            if min_keep == hdr_count
                || lines[hdr_count..min_keep].iter().all(|p| is_aice_metadata_line(p))
            {
                (init_start, init_end) = (s, Some(e));
            }
            min_keep += 1;
        } else if is_aice_metadata_line(ln) {
            min_keep += 1;
        } else {
            break;
        }
    }
    let mut states = Vec::with_capacity(lines.len() + 1);
    let (mut cur_line, mut cur_end) = (init_start, init_end);
    states.push((cur_line, cur_end));
    for (i, &ln) in lines.iter().enumerate() {
        if i >= hdr_count {
            if is_outline {
                if let Some((ns, _)) = lines.get(i + 1).and_then(|nxt| parse_outline_line_span(nxt)) {
                    cur_line = ns;
                } else if let Some((_, e)) = parse_outline_line_span(ln) {
                    cur_line = e.saturating_add(1);
                }
                cur_end = file_end;
            } else if let Some((s, e)) = parse_slice_header(ln) {
                (cur_line, cur_end) = (s, Some(e));
            } else if !is_aice_metadata_line(ln) && !ir_body {
                cur_line = cur_line.saturating_add(1);
            }
        }
        states.push((cur_line, cur_end));
    }
    LineStates { states, file_end, min_keep: min_keep.min(lines.len()), is_outline, ir_body }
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
}
