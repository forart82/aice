use std::collections::HashSet;
use std::path::Path;

use crate::types::split_lines_keep;

pub fn short_file_label(path: &Path) -> String {
    let comps: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if comps.len() >= 2 && path.is_absolute() {
        format!("{}/{}", comps[comps.len() - 2], comps[comps.len() - 1])
    } else if !comps.is_empty() {
        comps.join("/")
    } else {
        path.display().to_string()
    }
}

pub fn format_ambiguous(
    matches: &[(usize, usize)],
    lines: &[String],
    offset: usize,
    path: &Path,
) -> String {
    let mut out = format!(
        "Ambiguous hunk matched {} locations in '{}':\n",
        matches.len(),
        short_file_label(path)
    );
    for (idx, (s, e)) in matches.iter().take(4).enumerate() {
        let cs = s.saturating_sub(2);
        let preview = lines[cs..(*e).min(*s + 3)]
            .iter()
            .enumerate()
            .map(|(i, l)| format!("{}│ {l}", cs + i + offset))
            .collect::<Vec<_>>()
            .join("\n");
        out.push_str(&format!(
            "Match #{} [L{}-L{}]:\n{}\n",
            idx + 1,
            s + offset,
            e + offset - 1,
            preview
        ));
    }
    out
}

pub fn format_no_match(
    search: &[String],
    lines: &[String],
    offset: usize,
    path: &Path,
) -> String {
    let mut msg = format!(
        "Hunk search block did not match target scope.\nFile: {}\n",
        short_file_label(path)
    );
    if lines.is_empty() {
        return msg;
    }
    let search_trimmed: Vec<&str> = search
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let search_toks: HashSet<String> = search_trimmed
        .iter()
        .flat_map(|l| {
            l.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .filter(|w| w.len() >= 2)
                .map(str::to_string)
        })
        .collect();
    let mut best: Option<(i32, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let lt = line.trim();
        let mut sc = if search_trimmed.contains(&lt) { 25 } else { 0 };
        if sc == 0
            && !lt.is_empty()
            && search_trimmed
                .iter()
                .any(|st| lt.contains(st) || st.contains(lt))
        {
            sc += 8;
        }
        for tok in lt.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            if search_toks.contains(tok) {
                sc += 3;
            }
        }
        if best.is_none_or(|(b, _)| sc > b) {
            best = Some((sc, i));
        }
    }
    let center = best.map(|(_, i)| i).unwrap_or(0);
    let win_s = center.saturating_sub(6);
    let win_e = (win_s + 22).min(lines.len());
    msg.push_str(&format!(
        "Closest disk context [L{}-L{}] (retry splice directly without re-reading):\n",
        win_s + offset,
        win_e + offset - 1
    ));
    for (idx, line) in lines.iter().enumerate().take(win_e).skip(win_s) {
        msg.push_str(&format!("{}│ {line}\n", idx + offset));
    }
    msg
}

/// Safe, strictly-unique multi-line exact substring match (e.g. a 2-line hunk
/// starting mid-line and/or ending mid-line). Ambiguous occurrences (>1) fail
/// cleanly with `Ambiguous hunk matched N locations`.
pub fn try_multiline_inline_match(
    scope_lines: &[String],
    search_lines: &[String],
    repl_lines: &[String],
    offset: usize,
    path: &Path,
) -> Result<Option<Vec<String>>, String> {
    if search_lines.len() < 2 {
        return Ok(None);
    }
    let scope_lf = scope_lines.join("\n");
    let needle = search_lines.join("\n");
    if needle.trim().is_empty() {
        return Ok(None);
    }
    let hits: Vec<usize> = scope_lf.match_indices(&needle).map(|(pos, _)| pos).collect();
    if hits.is_empty() {
        return Ok(None);
    }
    if hits.len() > 1 {
        let spans: Vec<(usize, usize)> = hits
            .iter()
            .map(|&pos| {
                let start_ln = scope_lf[..pos].bytes().filter(|&b| b == b'\n').count();
                let end_ln = (start_ln + search_lines.len()).min(scope_lines.len());
                (start_ln, end_ln.max(start_ln + 1))
            })
            .collect();
        return Err(format_ambiguous(&spans, scope_lines, offset, path));
    }
    let pos = hits[0];
    let repl_lf = repl_lines.join("\n");
    let mut next = String::with_capacity(scope_lf.len() - needle.len() + repl_lf.len());
    next.push_str(&scope_lf[..pos]);
    next.push_str(&repl_lf);
    next.push_str(&scope_lf[pos + needle.len()..]);
    let (new_lines, _) = split_lines_keep(&next);
    Ok(Some(new_lines))
}
