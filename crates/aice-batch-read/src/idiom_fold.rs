use aice_idioms::{COMPACTION_REEMIT_BYTES, FoldOpts, IdiomSet, fold_text};
use aice_lang_registry::LanguageId;

use crate::SeenIdiomsMap;

#[derive(Debug, Clone)]
pub(crate) struct FoldedCode {
    pub text: String,
    pub legend_line: Option<String>,
    pub folded_idioms: Vec<String>,
}

struct SentinelSpec {
    marker: String,
    call_with_anchor: String,
    start_line: usize,
    end_line: usize,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fold_code_with_idioms<F>(
    native_src: &str,
    lang: LanguageId,
    base_line: usize,
    protected_lines: &[(usize, usize)],
    idioms: &IdiomSet,
    session_seen: Option<&mut SeenIdiomsMap>,
    use_ir: bool,
    transpile_fn: F,
) -> FoldedCode
where
    F: FnOnce(&str) -> Option<String>,
{
    if !idioms.enabled || idioms.idioms.is_empty() || native_src.is_empty() {
        let text = if use_ir {
            transpile_fn(native_src).unwrap_or_else(|| native_src.to_string())
        } else {
            native_src.to_string()
        };
        return FoldedCode { text, legend_line: None, folded_idioms: Vec::new() };
    }
    let mut opts = FoldOpts {
        lang: (lang != LanguageId::PlainText).then(|| lang.canonical_name()),
        protected_lines,
        base_line: base_line.max(1),
        emit_line_anchors: true,
        session_seen,
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let res = fold_text(native_src, idioms, &mut opts);
    if res.folded_count == 0 {
        let text = if use_ir {
            transpile_fn(native_src).unwrap_or_else(|| native_src.to_string())
        } else {
            native_src.to_string()
        };
        return FoldedCode { text, legend_line: None, folded_idioms: Vec::new() };
    }
    let text = if use_ir {
        let (sent_src, specs) = sentinelize_folded_lines(&res.text, &res.folded_idioms, lang);
        (!specs.is_empty())
            .then(|| transpile_fn(&sent_src).and_then(|ir| restore_sentinels(&ir, &specs)))
            .flatten()
            .unwrap_or(res.text)
    } else {
        res.text
    };
    FoldedCode {
        text,
        legend_line: res.legend_line,
        folded_idioms: res.folded_idioms,
    }
}

/// Window-safe search folding: never dumps unwindowed `full_src`, never leaks ghost
/// padding lines, and commits `session_seen` only for emitted output.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fold_search_hit_with_idioms<F>(
    full_src: &str,
    lang: LanguageId,
    windows: &[(usize, usize)],
    protected_lines: &[(usize, usize)],
    idioms: &IdiomSet,
    session_seen: Option<&mut SeenIdiomsMap>,
    render_windows_fn: F,
) -> FoldedCode
where
    F: FnOnce(&str) -> String,
{
    let mut work_seen = session_seen.as_deref().cloned();
    let mut opts = FoldOpts {
        lang: (lang != LanguageId::PlainText).then(|| lang.canonical_name()),
        protected_lines,
        base_line: 1,
        emit_line_anchors: true,
        session_seen: work_seen.as_mut(),
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let res = fold_text(full_src, idioms, &mut opts);
    if res.folded_count == 0 {
        commit_seen(session_seen, work_seen);
        return FoldedCode {
            text: render_windows_fn(full_src),
            legend_line: None,
            folded_idioms: Vec::new(),
        };
    }
    let (sent_src, specs) = sentinelize_folded_lines(&res.text, &res.folded_idioms, lang);
    let restored = (!specs.is_empty()).then(|| restore_sentinels(&render_windows_fn(&sent_src), &specs)).flatten();
    let text = restored.unwrap_or_else(|| render_folded_search_windows(&res.text, windows, &res.folded_idioms));
    commit_seen(session_seen, work_seen);
    FoldedCode {
        text,
        legend_line: res.legend_line,
        folded_idioms: res.folded_idioms,
    }
}

fn commit_seen(dst: Option<&mut SeenIdiomsMap>, src: Option<SeenIdiomsMap>) {
    if let (Some(d), Some(s)) = (dst, src) {
        *d = s;
    }
}

fn sentinel_call_stmt(idx: usize, lang: LanguageId) -> String {
    match lang {
        LanguageId::Python | LanguageId::Go | LanguageId::Ruby | LanguageId::Bash => {
            format!("__aice_idiom_{idx}__()")
        }
        _ => format!("__aice_idiom_{idx}__();"),
    }
}

fn parse_anchor_range(trimmed: &str) -> Option<(usize, usize)> {
    let idx = trimmed.rfind("# [L")?;
    let inner = trimmed[idx + 4..].strip_suffix(']')?;
    if let Some((a, b)) = inner.split_once("-L") {
        let s = a.parse::<usize>().ok()?;
        let e = b.parse::<usize>().ok()?;
        Some((s, e.max(s)))
    } else {
        let s = inner.parse::<usize>().ok()?;
        Some((s, s))
    }
}

fn is_folded_idiom_line(trimmed: &str, folded_idioms: &[String]) -> bool {
    folded_idioms
        .iter()
        .any(|name| trimmed.starts_with(name.as_str()) && trimmed[name.len()..].starts_with('('))
}

fn sentinelize_folded_lines(
    folded_text: &str,
    folded_idioms: &[String],
    lang: LanguageId,
) -> (String, Vec<SentinelSpec>) {
    let trailing_nl = folded_text.ends_with('\n');
    let mut out_lines = Vec::new();
    let mut specs = Vec::new();
    for line in folded_text.lines() {
        let trimmed = line.trim();
        if is_folded_idiom_line(trimmed, folded_idioms)
            && let Some((start_line, end_line)) = parse_anchor_range(trimmed)
        {
            let indent = &line[..line.len() - line.trim_start().len()];
            let idx = specs.len();
            let marker = format!("__aice_idiom_{idx}__");
            out_lines.push(format!("{indent}{}", sentinel_call_stmt(idx, lang)));
            out_lines.resize(out_lines.len() + end_line.saturating_sub(start_line), String::new());
            specs.push(SentinelSpec { marker, call_with_anchor: trimmed.to_string(), start_line, end_line });
        } else {
            out_lines.push(line.to_string());
        }
    }
    let mut out = out_lines.join("\n");
    if trailing_nl { out.push('\n'); }
    (out, specs)
}

fn find_sentinel_token(line: &str, marker: &str) -> Option<(usize, usize)> {
    for suffix in ["();", "()", ""] {
        let tok = format!("{marker}{suffix}");
        if let Some(pos) = line.find(&tok) {
            return Some((pos, tok.len()));
        }
    }
    None
}

fn parse_gutter_line_no(trimmed: &str) -> Option<(usize, &str)> {
    let (digits, tail) = trimmed.strip_prefix('L')?.split_once(':')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse::<usize>().ok()?, tail))
}

fn restore_sentinels(ir_text: &str, specs: &[SentinelSpec]) -> Option<String> {
    if specs.iter().any(|s| !ir_text.contains(s.marker.as_str())) {
        return None;
    }
    let trailing_nl = ir_text.ends_with('\n');
    let lines: Vec<&str> = ir_text.lines().collect();
    let mut out_lines = Vec::with_capacity(lines.len());
    let (mut matched, mut i) = (0usize, 0usize);

    while i < lines.len() {
        let line = lines[i];
        if let Some(spec) = specs.iter().find(|s| line.contains(s.marker.as_str()))
            && let Some((pos, len)) = find_sentinel_token(line, &spec.marker)
        {
            let (before, after) = (&line[..pos], &line[pos + len..]);
            let bt = before.trim();
            let replaced = if !bt.is_empty()
                && parse_gutter_line_no(bt).is_some_and(|(_, tail)| tail.trim().is_empty())
            {
                format!("  {}{after}", spec.call_with_anchor)
            } else {
                format!("{before}{}{after}", spec.call_with_anchor)
            };
            out_lines.push(replaced);
            matched += 1;
            let max_pad = spec.end_line.saturating_sub(spec.start_line);
            let mut skipped = 0usize;
            while skipped < max_pad && i + 1 < lines.len() {
                let nt = lines[i + 1].trim();
                let is_ghost = nt.is_empty()
                    || parse_gutter_line_no(nt).is_some_and(|(ln, tail)| {
                        tail.trim().is_empty() && ln > spec.start_line && ln <= spec.end_line
                    });
                if !is_ghost { break; }
                i += 1;
                skipped += 1;
            }
        } else {
            out_lines.push(line.to_string());
        }
        i += 1;
    }
    if matched != specs.len() {
        return None;
    }
    let mut out = out_lines.join("\n");
    if trailing_nl { out.push('\n'); }
    Some(out)
}

fn render_folded_search_windows(
    folded_text: &str,
    windows: &[(usize, usize)],
    folded_idioms: &[String],
) -> String {
    let mut entries: Vec<(usize, usize, &str, bool)> = Vec::new();
    let mut disk_ln = 1usize;
    for line in folded_text.lines() {
        let trimmed = line.trim();
        if is_folded_idiom_line(trimmed, folded_idioms)
            && let Some((s, e)) = parse_anchor_range(trimmed)
        {
            entries.push((s, e, trimmed, true));
            disk_ln = e.saturating_add(1);
        } else {
            entries.push((disk_ln, disk_ln, line, false));
            disk_ln = disk_ln.saturating_add(1);
        }
    }
    let mut out = String::new();
    for (wi, &(ws, we)) in windows.iter().enumerate() {
        if wi > 0 { out.push_str("  ..\n"); }
        for &(s, e, text, is_folded) in &entries {
            if e < ws || s > we { continue; }
            if is_folded { out.push_str(&format!("  {text}\n")); }
            else { out.push_str(&format!("  L{s}: {text}\n")); }
        }
    }
    out
}
