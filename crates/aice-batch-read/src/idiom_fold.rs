use aice_idioms::{COMPACTION_REEMIT_BYTES, FoldOpts, IdiomSet, fold_text};
use aice_lang_registry::LanguageId;

use crate::SeenIdiomsMap;

#[derive(Debug, Clone)]
pub(crate) struct FoldedCode {
    pub text: String,
    pub legend_line: Option<String>,
    pub folded_idioms: Vec<String>,
    pub folded_count: usize,
}

/// Folds project idioms with Rule 1 (`protected_lines`), Rule 2 (BPE break-even),
/// and Rule 3 (Tier-A pinned / Tier-B session tracking).
///
/// When `use_ir == true` and native boilerplate idioms matched, substitutes each folded
/// block with a line-preserving sentinel statement before running `transpile_fn`, then
/// restores the `$idiom(...)  # [Lstart-Lend]` call inside the resulting AICE IR so
/// surrounding code still benefits from compact IR.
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
        return FoldedCode {
            text,
            legend_line: None,
            folded_idioms: Vec::new(),
            folded_count: 0,
        };
    }

    let lang_str = (lang != LanguageId::PlainText).then(|| lang.canonical_name());
    let mut opts = FoldOpts {
        lang: lang_str,
        protected_lines,
        base_line: base_line.max(1),
        emit_line_anchors: true,
        session_seen,
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let native_res = fold_text(native_src, idioms, &mut opts);

    if native_res.folded_count == 0 {
        let text = if use_ir {
            transpile_fn(native_src).unwrap_or_else(|| native_src.to_string())
        } else {
            native_src.to_string()
        };
        return FoldedCode {
            text,
            legend_line: None,
            folded_idioms: Vec::new(),
            folded_count: 0,
        };
    }

    if !use_ir {
        return FoldedCode {
            text: native_res.text,
            legend_line: native_res.legend_line,
            folded_idioms: native_res.folded_idioms,
            folded_count: native_res.folded_count,
        };
    }

    let (sentinel_src, replacements) = sentinelize_folded_lines(
        &native_res.text,
        &native_res.folded_idioms,
        lang,
    );
    if !replacements.is_empty()
        && let Some(ir_text) = transpile_fn(&sentinel_src)
        && let Some(restored) = restore_sentinels(&ir_text, &replacements)
    {
        return FoldedCode {
            text: restored,
            legend_line: native_res.legend_line,
            folded_idioms: native_res.folded_idioms,
            folded_count: native_res.folded_count,
        };
    }

    FoldedCode {
        text: native_res.text,
        legend_line: native_res.legend_line,
        folded_idioms: native_res.folded_idioms,
        folded_count: native_res.folded_count,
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

fn parse_anchor_span(trimmed: &str) -> Option<usize> {
    let idx = trimmed.rfind("# [L")?;
    let rest = &trimmed[idx + 4..];
    let inner = rest.strip_suffix(']')?;
    if let Some((a, b)) = inner.split_once("-L") {
        let s = a.parse::<usize>().ok()?;
        let e = b.parse::<usize>().ok()?;
        Some(e.saturating_sub(s) + 1)
    } else {
        let _ = inner.parse::<usize>().ok()?;
        Some(1)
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
) -> (String, Vec<(String, String)>) {
    let trailing_nl = folded_text.ends_with('\n');
    let mut out_lines = Vec::new();
    let mut replacements = Vec::new();

    for line in folded_text.lines() {
        let trimmed = line.trim();
        if is_folded_idiom_line(trimmed, folded_idioms)
            && let Some(span_lines) = parse_anchor_span(trimmed)
        {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let idx = replacements.len();
            let marker = format!("__aice_idiom_{idx}__");
            let stmt = sentinel_call_stmt(idx, lang);
            out_lines.push(format!("{indent}{stmt}"));
            for _ in 1..span_lines {
                out_lines.push(String::new());
            }
            replacements.push((marker, trimmed.to_string()));
        } else {
            out_lines.push(line.to_string());
        }
    }

    let mut out = out_lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    (out, replacements)
}

fn restore_sentinels(ir_text: &str, replacements: &[(String, String)]) -> Option<String> {
    for (marker, _) in replacements {
        if !ir_text.contains(marker.as_str()) {
            return None;
        }
    }
    let trailing_nl = ir_text.ends_with('\n');
    let mut out_lines = Vec::new();
    let mut matched_count = 0usize;

    for line in ir_text.lines() {
        let mut replaced = None;
        for (marker, call_with_anchor) in replacements {
            if line.contains(marker.as_str()) {
                let indent_len = line.len() - line.trim_start().len();
                let indent = &line[..indent_len];
                replaced = Some(format!("{indent}{call_with_anchor}"));
                matched_count += 1;
                break;
            }
        }
        out_lines.push(replaced.unwrap_or_else(|| line.to_string()));
    }

    if matched_count != replacements.len() {
        return None;
    }
    let mut out = out_lines.join("\n");
    if trailing_nl {
        out.push('\n');
    }
    Some(out)
}
