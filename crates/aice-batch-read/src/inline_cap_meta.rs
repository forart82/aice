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
