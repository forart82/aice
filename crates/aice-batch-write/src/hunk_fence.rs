use aice_governance::heredoc_targets::is_hunk_fence_line;
use aice_lang_registry::LanguageId;

fn is_any_hunk_fence(trimmed: &str) -> bool {
    is_hunk_fence_line(trimmed, b'<')
        || is_hunk_fence_line(trimmed, b'=')
        || is_hunk_fence_line(trimmed, b'>')
}

pub fn is_only_hunk_fences_or_blank(payload: &str) -> bool {
    payload.split('\n').all(|l| {
        let t = l.trim();
        t.is_empty() || is_any_hunk_fence(t)
    })
}

pub fn strip_trailing_stray_hunk_fence(payload: &str, lang: LanguageId) -> String {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return payload.to_string();
    }
    let had_trailing_nl = payload.ends_with('\n');
    let mut lines: Vec<&str> = payload.split('\n').collect();
    let mut stripped = false;
    loop {
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        if lines.last().is_some_and(|l| is_any_hunk_fence(l.trim())) {
            lines.pop();
            stripped = true;
        } else {
            break;
        }
    }
    if stripped {
        let mut out = lines.join("\n");
        if had_trailing_nl && !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out
    } else {
        payload.to_string()
    }
}

pub fn strip_trailing_eof_equals(payload: &str, lang: LanguageId) -> String {
    strip_trailing_stray_hunk_fence(payload, lang)
}

pub fn strip_leading_empty_hunk_fence(payload: &str, lang: LanguageId) -> Option<String> {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return None;
    }
    let lines: Vec<&str> = payload.split('\n').collect();
    let idx = lines.iter().position(|l| !l.trim().is_empty())?;
    if !is_hunk_fence_line(lines[idx].trim(), b'<') {
        return None;
    }
    let mut j = idx + 1;
    while j < lines.len() && lines[j].trim().is_empty() {
        j += 1;
    }
    if j >= lines.len() {
        return None;
    }
    let jt = lines[j].trim();
    if !is_hunk_fence_line(jt, b'>') && !is_hunk_fence_line(jt, b'=') {
        return None;
    }
    let mut after = j + 1;
    while after < lines.len()
        && (lines[after].trim().is_empty() || is_any_hunk_fence(lines[after].trim()))
    {
        after += 1;
    }
    if after >= lines.len() || is_only_hunk_fences_or_blank(&lines[after..].join("\n")) {
        return None;
    }
    Some(lines[after..].join("\n"))
}

pub fn strip_stray_overwrite_hunk_fences(payload: &str, lang: LanguageId) -> String {
    if matches!(lang, LanguageId::Markdown | LanguageId::PlainText) {
        return payload.to_string();
    }
    let after_lead = strip_leading_empty_hunk_fence(payload, lang).unwrap_or_else(|| {
        let lines: Vec<&str> = payload.split('\n').collect();
        let has_eq = lines.iter().any(|l| is_hunk_fence_line(l.trim(), b'='));
        if !has_eq
            && let Some(first) = lines.iter().position(|l| !l.trim().is_empty())
            && is_hunk_fence_line(lines[first].trim(), b'<')
        {
            let mut k = first + 1;
            while k < lines.len()
                && (lines[k].trim().is_empty() || is_any_hunk_fence(lines[k].trim()))
            {
                k += 1;
            }
            if k < lines.len() {
                return lines[k..].join("\n");
            }
        }
        payload.to_string()
    });
    let after_both = strip_trailing_stray_hunk_fence(&after_lead, lang);
    if !payload.trim().is_empty() && after_both.trim().is_empty() {
        return payload.to_string();
    }
    after_both
}
