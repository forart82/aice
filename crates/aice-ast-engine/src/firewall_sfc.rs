use std::path::Path;

use aice_lang_registry::LanguageId;

use crate::firewall_sfc_scan::{
    AstroFm, extract_lang_attr, find_balanced_brace_end, find_nested_template_close,
    find_rawtext_close_span, line_col_at, mask_vue_mustaches, scan_astro_frontmatter,
};
use crate::firewall_span::refine_error_spans;
use crate::r5::checks::{ErrorSpan, collect_r5_error_spans_with_tree};
use crate::r5::checks_tags::{find_tag_end, scan_tag_name};
use crate::ts_pool::ParserPool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SfcKind {
    Vue,
    Svelte,
    Astro,
}

fn sfc_kind(path: &Path) -> Option<SfcKind> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("vue") {
        Some(SfcKind::Vue)
    } else if ext.eq_ignore_ascii_case("svelte") {
        Some(SfcKind::Svelte)
    } else if ext.eq_ignore_ascii_case("astro") {
        Some(SfcKind::Astro)
    } else {
        None
    }
}

pub fn is_sfc_path(path: &Path) -> bool {
    sfc_kind(path).is_some()
}

pub fn sfc_lang_label(path: &Path) -> Option<&'static str> {
    sfc_kind(path).map(|k| match k {
        SfcKind::Vue => "vue",
        SfcKind::Svelte => "svelte",
        SfcKind::Astro => "astro",
    })
}

pub(crate) fn verify_sfc_spans(src: &str, path: &Path, pool: &mut ParserPool) -> Vec<ErrorSpan> {
    let Some(kind) = sfc_kind(path) else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    let mut scan_start = 0usize;

    if kind == SfcKind::Astro {
        match scan_astro_frontmatter(src) {
            AstroFm::None => {}
            AstroFm::Unterminated(open_line) => {
                errors.push(err_at(open_line, 1, "Unterminated Astro frontmatter '---' block"));
                return errors;
            }
            AstroFm::Closed { body_start, body_end, after_end } => {
                if !src[body_start..body_end].trim().is_empty() {
                    errors.extend(validate_slice(
                        src,
                        body_start,
                        &src[body_start..body_end],
                        LanguageId::TypeScript,
                        Path::new("frontmatter.ts"),
                        pool,
                    ));
                }
                scan_start = after_end;
            }
        }
    }

    scan_sfc_blocks(src, scan_start, kind, pool, &mut errors);
    errors
}

fn scan_sfc_blocks(
    src: &str,
    start: usize,
    kind: SfcKind,
    pool: &mut ParserPool,
    errors: &mut Vec<ErrorSpan>,
) {
    let b = src.as_bytes();
    let mut i = start;
    while i < b.len() {
        let Some(rel) = b[i..].iter().position(|&c| c == b'<' || (kind != SfcKind::Vue && c == b'{')) else {
            break;
        };
        i += rel;
        if b[i] == b'{' {
            i = find_balanced_brace_end(src, i).unwrap_or(i + 1);
            continue;
        }
        if src[i..].starts_with("<!--") {
            match src[i + 4..].find("-->") {
                Some(rel) => {
                    i += 4 + rel + 3;
                    continue;
                }
                None => {
                    let (ln, col) = line_col_at(src, i);
                    errors.push(err_at(ln, col, "Unterminated HTML comment '<!--'"));
                    break;
                }
            }
        }
        if src[i..].starts_with("</") {
            let ne = scan_tag_name(b, i + 2);
            let norm = src[i + 2..ne].to_ascii_lowercase();
            if is_tracked_root_tag(&norm, kind) {
                let (ln, col) = line_col_at(src, i);
                errors.push(err_at(
                    ln,
                    col,
                    format!("Unexpected closing tag '</{}>'", &src[i + 2..ne]),
                ));
                i = find_tag_end(b, ne).map_or(b.len(), |e| e + 1);
            } else {
                i = find_tag_end(b, ne).map_or(i + 2, |e| e + 1);
            }
            continue;
        }
        if i > start && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'_' | b')' | b']')) {
            i += 1;
            continue;
        }
        let ne = scan_tag_name(b, i + 1);
        let valid_delim = b.get(ne).is_none_or(|&c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/'));
        if ne == i + 1 || !valid_delim {
            i += 1;
            continue;
        }
        let raw_name = &src[i + 1..ne];
        let norm = raw_name.to_ascii_lowercase();
        if !is_tracked_root_tag(&norm, kind) {
            i = find_tag_end(b, ne).map_or(ne, |e| e + 1);
            continue;
        }
        let (open_ln, open_col) = line_col_at(src, i);
        let Some(tag_end) = find_tag_end(b, ne) else {
            errors.push(err_at(open_ln, open_col, format!("Unclosed start tag '<{raw_name}>'")));
            break;
        };
        let attrs = &src[ne..tag_end];
        let body_start = tag_end + 1;
        if attrs.trim_end().ends_with('/') {
            i = body_start;
            continue;
        }
        let close = if norm == "template" {
            find_nested_template_close(src, body_start)
        } else {
            find_rawtext_close_span(src, body_start, &norm)
        };
        let Some((body_end, after_close)) = close else {
            errors.push(err_at(open_ln, open_col, format!("Unclosed <{norm}> block")));
            break;
        };
        let lang_attr = extract_lang_attr(attrs);
        validate_sfc_tag_body(
            src,
            body_start,
            body_end,
            &norm,
            lang_attr.as_deref(),
            kind,
            pool,
            errors,
        );
        i = after_close;
    }
}

fn is_tracked_root_tag(norm: &str, kind: SfcKind) -> bool {
    matches!(norm, "script" | "style") || (kind == SfcKind::Vue && norm == "template")
}

#[allow(clippy::too_many_arguments)]
fn validate_sfc_tag_body(
    src: &str,
    body_start: usize,
    body_end: usize,
    tag: &str,
    lang_attr: Option<&str>,
    kind: SfcKind,
    pool: &mut ParserPool,
    errors: &mut Vec<ErrorSpan>,
) {
    let body = &src[body_start..body_end];
    if body.trim().is_empty() {
        return;
    }
    let attr = lang_attr.map(|s| s.trim().to_ascii_lowercase());
    match tag {
        "script" => {
            let block_lang = match attr.as_deref() {
                None => Some(if kind == SfcKind::Astro {
                    LanguageId::TypeScript
                } else {
                    LanguageId::JavaScript
                }),
                Some("js" | "javascript" | "mjs" | "cjs") => Some(LanguageId::JavaScript),
                Some("ts" | "typescript" | "mts" | "cts") => Some(LanguageId::TypeScript),
                Some("tsx" | "jsx") => Some(LanguageId::Tsx),
                Some(_) => None,
            };
            if let Some(lang) = block_lang {
                let vp = match lang {
                    LanguageId::TypeScript => "block.ts",
                    LanguageId::Tsx => "block.tsx",
                    _ => "block.js",
                };
                errors.extend(validate_slice(src, body_start, body, lang, Path::new(vp), pool));
            }
        }
        "style" if matches!(attr.as_deref(), None | Some("css")) => {
            errors.extend(validate_slice(
                src,
                body_start,
                body,
                LanguageId::Css,
                Path::new("block.css"),
                pool,
            ));
        }
        "template" if matches!(attr.as_deref(), None | Some("html")) => {
            let masked = mask_vue_mustaches(body);
            errors.extend(validate_slice(
                src,
                body_start,
                &masked,
                LanguageId::Html,
                Path::new("block.html"),
                pool,
            ));
        }
        _ => {}
    }
}

fn validate_slice(
    full_src: &str,
    body_start: usize,
    body: &str,
    lang: LanguageId,
    vpath: &Path,
    pool: &mut ParserPool,
) -> Vec<ErrorSpan> {
    let (spans, tree) = match collect_r5_error_spans_with_tree(lang, body, vpath, pool) {
        Ok(res) => res,
        Err(sp) => (vec![sp], None),
    };
    let refined = refine_error_spans(lang, body, vpath, None, tree.as_ref(), spans, pool);
    let (start_line, start_col) = line_col_at(full_src, body_start);
    refined
        .into_iter()
        .map(|mut sp| {
            sp.column = if sp.line <= 1 {
                start_col + sp.column.saturating_sub(1)
            } else {
                sp.column
            };
            sp.line = start_line + sp.line.saturating_sub(1);
            sp.end_line = start_line + sp.end_line.saturating_sub(1);
            sp
        })
        .collect()
}

fn err_at(line: usize, column: usize, message: impl Into<String>) -> ErrorSpan {
    ErrorSpan { line, column, end_line: line, message: message.into() }
}
