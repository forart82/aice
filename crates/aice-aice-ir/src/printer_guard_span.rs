//! Span classification and native-slice helpers for the per-block IR quality guard.

use crate::ir::{AiceItem, Span, TranspileOpts, Trivia};

pub(crate) enum ItemSpanKind {
    Exact { start: usize, end: usize },
    MergedClass { primary: (usize, usize), externals: Vec<(usize, usize)> },
    Unanchored,
}

pub(crate) fn strip_opt_hdr<'a>(printed: &'a str, opts: &TranspileOpts) -> &'a str {
    if opts.emit_module_header && printed.starts_with("module ") {
        printed.split_once('\n').map_or("", |(_, rest)| rest)
    } else { printed }
}

pub(crate) fn item_has_span_field(item: &AiceItem) -> bool {
    !matches!(item, AiceItem::DbSchema(_) | AiceItem::DbQuery(_) | AiceItem::DbMigration(_) | AiceItem::Doc(_) | AiceItem::Shell(_))
}

pub(crate) fn valid_span(sp: Span, src: &str) -> Option<(usize, usize)> {
    (sp.start_byte < sp.end_byte && sp.end_byte <= src.len()
        && src.is_char_boundary(sp.start_byte) && src.is_char_boundary(sp.end_byte))
    .then_some((sp.start_byte, sp.end_byte))
}

pub(crate) fn classify_item_span(item: &AiceItem, src: &str) -> ItemSpanKind {
    let sp = match item {
        AiceItem::Class(cls) => {
            let Some((cs, ce)) = valid_span(cls.span, src) else { return ItemSpanKind::Unanchored };
            let mut ext = Vec::new();
            for m in &cls.methods {
                if m.span == Span::empty() { continue; }
                let Some((ms, me)) = valid_span(m.span, src) else { return ItemSpanKind::Unanchored };
                if ms < cs || me > ce { ext.push((ms, me)); }
            }
            return if ext.is_empty() { ItemSpanKind::Exact { start: cs, end: ce } }
            else { ItemSpanKind::MergedClass { primary: (cs, ce), externals: ext } };
        }
        AiceItem::Import(v) => v.span, AiceItem::Type(v) => v.span, AiceItem::Enum(v) => v.span,
        AiceItem::Fn(v) => v.span, AiceItem::Const(v) => v.span, AiceItem::Var(v) => v.span,
        AiceItem::Component(v) => v.span, AiceItem::Style(v) => v.span,
        AiceItem::TokenSheet(v) => v.span, AiceItem::Data(v) => v.span,
        AiceItem::Directive { span, .. } => *span,
        _ => return ItemSpanKind::Unanchored,
    };
    valid_span(sp, src).map_or(ItemSpanKind::Unanchored, |(start, end)| ItemSpanKind::Exact { start, end })
}

pub(crate) fn collect_intervals(spans: &[ItemSpanKind]) -> Vec<(usize, usize, usize)> {
    let mut ivs = Vec::with_capacity(spans.len());
    for (idx, sp) in spans.iter().enumerate() {
        match sp {
            ItemSpanKind::Exact { start, end } => ivs.push((*start, *end, idx)),
            ItemSpanKind::MergedClass { primary, externals } => {
                ivs.push((primary.0, primary.1, idx));
                for &(ms, me) in externals { ivs.push((ms, me, idx)); }
            }
            ItemSpanKind::Unanchored => {}
        }
    }
    ivs.sort_unstable();
    ivs
}

pub(crate) fn expand_native_slice(
    src: &str, item_idx: usize, start: usize, end: usize,
    item: &AiceItem, opts: &TranspileOpts, all_ivs: &[(usize, usize, usize)],
) -> (usize, usize) {
    let prev_end = all_ivs.iter().filter(|&&(s, e, i)| i != item_idx && e <= start && s < start).map(|&(_, e, _)| e).max().unwrap_or(0);
    let next_start = all_ivs.iter().filter(|&&(s, _, i)| i != item_idx && s >= end).map(|&(s, _, _)| s).min().unwrap_or(src.len());
    let line_start = src[..start].rfind('\n').map_or(0, |n| n + 1);
    let mut slice_start = if line_start >= prev_end { line_start } else { start };
    if let Some(tr) = item_trivia(item) && !tr.leading.is_empty() {
        slice_start = pull_leading_trivia_lines(src, slice_start, prev_end, opts.preserve_docs);
    }
    let line_end = src[end..].find('\n').map_or(src.len(), |off| end + off);
    let slice_end = if line_end <= next_start { line_end } else { end };
    (slice_start, slice_end)
}

pub(crate) fn pull_leading_trivia_lines(src: &str, mut pos: usize, floor: usize, include_comments: bool) -> usize {
    let mut in_blk_cmt = false;
    while pos > floor {
        let before = &src[floor..pos];
        let trimmed_nl = before.strip_suffix('\n').unwrap_or(before);
        let prev_ls = floor + trimmed_nl.rfind('\n').map_or(0, |n| n + 1);
        let line = src[prev_ls..pos].trim();
        if in_blk_cmt {
            pos = prev_ls;
            if line.starts_with("/*") { in_blk_cmt = false; }
            continue;
        }
        let is_attr = line.starts_with("#[") || line.starts_with('@');
        let is_cmt = include_comments && (line.starts_with("//") || line.starts_with('#')
            || line.starts_with("/*") || line.starts_with('*') || line.ends_with("*/") || line.starts_with("--"));
        if !line.is_empty() && (is_attr || is_cmt) {
            if include_comments && line.ends_with("*/") && !line.starts_with("/*") { in_blk_cmt = true; }
            pos = prev_ls;
        } else { break; }
    }
    pos
}

pub(crate) fn item_trivia(item: &AiceItem) -> Option<&Trivia> {
    match item {
        AiceItem::Import(v) => Some(&v.trivia), AiceItem::Type(v) => Some(&v.trivia),
        AiceItem::Enum(v) => Some(&v.trivia), AiceItem::Class(v) => Some(&v.trivia),
        AiceItem::Fn(v) => Some(&v.trivia), AiceItem::Const(v) => Some(&v.trivia),
        AiceItem::Var(v) => Some(&v.trivia), AiceItem::Component(v) => Some(&v.trivia),
        AiceItem::Style(v) => Some(&v.trivia), AiceItem::TokenSheet(v) => Some(&v.trivia),
        AiceItem::Data(v) => Some(&v.trivia), AiceItem::Directive { trivia, .. } => Some(trivia),
        _ => None,
    }
}

pub(crate) fn compute_line_starts(src: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in src.bytes().enumerate() { if b == b'\n' { starts.push(idx + 1); } }
    starts
}

pub(crate) fn byte_to_line(starts: &[usize], byte_idx: usize) -> usize {
    starts.partition_point(|&s| s <= byte_idx).max(1)
}
