use aice_governance::heredoc_targets::{
    is_hunk_fence_line, is_md_fence_close, parse_md_fence_open,
};

pub(crate) fn unquote_target_spec(raw: &str) -> String {
    let t = raw.trim();
    let Some(q) = t.chars().next().filter(|&c| c == '"' || c == '\'') else {
        return raw.to_string();
    };
    if let Some(rel_end) = t[1..].find(q) {
        let end = 1 + rel_end;
        let inner = &t[1..end];
        let rest = &t[end + 1..];
        if !inner.is_empty()
            && (rest.is_empty()
                || rest.starts_with([':', '#'])
                || rest.starts_with(|c: char| c.is_ascii_whitespace()))
        {
            return format!("{inner}{rest}");
        }
    }
    raw.to_string()
}

fn unquote_heredoc_header_line(line: &str) -> Option<String> {
    let no_cr = line.strip_suffix('\r').unwrap_or(line);
    let cr = if line.ends_with('\r') { "\r" } else { "" };
    let trimmed = no_cr.trim();
    let eq_l = trimmed.bytes().take_while(|&b| b == b'=').count();
    if eq_l < 3 || trimmed.bytes().all(|b| b == b'=') {
        return None;
    }
    let after_open = &trimmed[eq_l..];
    let rel_close = after_open.find("===")?;
    let close_start = eq_l + rel_close;
    let inner_raw = &trimmed[eq_l..close_start];
    let inner_trim = inner_raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    if !(inner_trim.starts_with('"') || inner_trim.starts_with('\'')) {
        return None;
    }
    let unquoted = unquote_target_spec(inner_trim);
    if unquoted == inner_trim {
        return None;
    }
    let lead_ws_len = no_cr.len() - no_cr.trim_start().len();
    let lead_ws = &no_cr[..lead_ws_len];
    let eq_open = &trimmed[..eq_l];
    let rest_after_inner = &trimmed[close_start..];
    Some(format!("{lead_ws}{eq_open} {unquoted} {rest_after_inner}{cr}"))
}

pub(crate) fn normalize_quoted_heredoc_headers(raw: &str) -> String {
    if !raw.contains("===") || (!raw.contains('"') && !raw.contains('\'')) {
        return raw.to_string();
    }
    let mut out = Vec::new();
    let mut hunk_stage = 0u8;
    let mut md_fence: Option<(u8, usize)> = None;
    let mut changed = false;

    for line in raw.split('\n') {
        let t = line.strip_suffix('\r').unwrap_or(line).trim();
        if let Some((fch, flen)) = md_fence {
            if is_md_fence_close(t, fch, flen) {
                md_fence = None;
            }
            out.push(line.to_string());
            continue;
        }
        if hunk_stage == 0 && is_hunk_fence_line(t, b'<') {
            hunk_stage = 1;
            out.push(line.to_string());
            continue;
        } else if hunk_stage == 1 && is_hunk_fence_line(t, b'=') {
            hunk_stage = 2;
            out.push(line.to_string());
            continue;
        } else if hunk_stage == 2 && is_hunk_fence_line(t, b'>') {
            hunk_stage = 0;
            out.push(line.to_string());
            continue;
        }
        if hunk_stage == 0
            && let Some(fence) = parse_md_fence_open(t)
        {
            md_fence = Some(fence);
            out.push(line.to_string());
            continue;
        }
        if hunk_stage == 0
            && let Some(rewritten) = unquote_heredoc_header_line(line)
        {
            changed = true;
            out.push(rewritten);
        } else {
            out.push(line.to_string());
        }
    }

    if changed {
        out.join("\n")
    } else {
        raw.to_string()
    }
}
