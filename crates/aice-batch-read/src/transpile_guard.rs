use aice_aice_ir::ir::{AiceItem, AiceModule, TranspileOpts};
use aice_aice_ir::{ir_emit_gate_assembled_with, ir_emit_gate_with};
use aice_aice_ir::printer::{print_aice_guarded_detailed, print_aice_with_opts};
use aice_lang_registry::{AstSlice, SymbolNode};

use crate::aice_project_util::{item_line_range, slice_lines_range, span_lines};
use crate::budget::count_cl100k_exact;

pub(crate) fn strip_opt_module_hdr<'a>(printed: &'a str, opts: &TranspileOpts) -> &'a str {
    if opts.emit_module_header && printed.starts_with("module ") {
        printed.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        printed
    }
}

pub(crate) fn sub_spans_within_lines(
    sub: &AiceModule,
    starts: &[usize],
    full_src: &str,
    start_line: usize,
    end_line: usize,
) -> bool {
    if sub.items.is_empty() {
        return false;
    }
    sub.items.iter().all(|item| {
        let sp = match item {
            AiceItem::Import(v) => v.span, AiceItem::Type(v) => v.span, AiceItem::Enum(v) => v.span,
            AiceItem::Class(v) => v.span, AiceItem::Fn(v) => v.span, AiceItem::Const(v) => v.span,
            AiceItem::Var(v) => v.span, AiceItem::Component(v) => v.span, AiceItem::Style(v) => v.span,
            AiceItem::TokenSheet(v) => v.span, AiceItem::Data(v) => v.span,
            AiceItem::Directive { span, .. } => *span,
            _ => return false,
        };
        sp.start_byte < sp.end_byte
            && sp.end_byte <= full_src.len()
            && span_lines(sp, starts).is_some_and(|(s, e)| s >= start_line && e <= end_line)
    })
}

pub(crate) fn guard_projected_slice(
    sub: &AiceModule,
    full_src: &str,
    slice: &AstSlice,
    starts: &[usize],
    syms: &[SymbolNode],
    opts: &TranspileOpts,
) -> Option<(String, bool)> {
    let (start_line, end_line) = (slice.start_line, slice.end_line);
    let slice_content = slice.content.as_str();
    if sub.items.is_empty() {
        return None;
    }
    if sub_spans_within_lines(sub, starts, full_src, start_line, end_line) {
        let res = print_aice_guarded_detailed(sub, full_src, opts, count_cl100k_exact);
        if !res.text.trim().is_empty() {
            // The module guard measured against the whole file; re-check honestly against the window.
            let body = strip_opt_module_hdr(&res.text, opts).trim_end();
            let honest = res.ir_blocks > 0 && ir_emit_gate_assembled_with(slice_content.trim_end(), body, count_cl100k_exact);
            return Some(if honest { (res.text, true) } else { (slice_content.to_string(), false) });
        }
        return None;
    }

    let item_opts = TranspileOpts { emit_module_header: false, ..opts.clone() };
    let mut out = String::new();
    let (mut ir_blocks, mut fallback_blocks, mut saw_ir) = (0usize, 0usize, false);

    for item in &sub.items {
        let mut single = AiceModule::new(sub.source_lang, sub.module_name.clone());
        single.items.push(item.clone());
        let ir_item = print_aice_with_opts(&single, &item_opts);
        if ir_item.trim().is_empty() {
            continue;
        }
        let Some((is, ie)) = item_line_range(item, starts, syms, full_src) else {
            return fallback_whole_slice(sub, slice_content, opts);
        };
        let cs = is.max(start_line);
        let ce = ie.min(end_line);
        if cs > ce {
            return fallback_whole_slice(sub, slice_content, opts);
        }
        let nat = slice_lines_range(full_src, starts, cs, ce);
        // Honest accounting: compare the FULL emitted IR item (incl. enclosing headers / elision
        // markers on mid-slice windows) against the native lines it replaces.
        if ir_emit_gate_with(nat.trim_end(), ir_item.trim_end(), count_cl100k_exact) {
            if !opts.compact && (ir_blocks + fallback_blocks) > 0 { out.push('\n'); }
            out.push_str(&ir_item);
            if !ir_item.ends_with('\n') { out.push('\n'); }
            ir_blocks += 1;
            saw_ir = true;
        } else {
            if !opts.compact && (ir_blocks + fallback_blocks) > 0 { out.push('\n'); }
            if saw_ir { out.push_str(&format!("// [L{cs}-L{ce}]\n")); }
            out.push_str(nat);
            if !nat.ends_with('\n') { out.push('\n'); }
            fallback_blocks += 1;
        }
    }

    if ir_blocks == 0 || !ir_emit_gate_assembled_with(slice_content.trim_end(), out.trim_end(), count_cl100k_exact) {
        return Some((slice_content.to_string(), false));
    }
    if opts.emit_module_header {
        out = format!("module {}\n{out}", sub.module_name);
    }
    Some((out, true))
}

fn fallback_whole_slice(
    sub: &AiceModule,
    slice_content: &str,
    opts: &TranspileOpts,
) -> Option<(String, bool)> {
    let printed = print_aice_with_opts(sub, opts);
    if printed.trim().is_empty() {
        return None;
    }
    let body = strip_opt_module_hdr(&printed, opts);
    if ir_emit_gate_assembled_with(slice_content.trim_end(), body.trim_end(), count_cl100k_exact) {
        Some((printed, true))
    } else {
        Some((slice_content.to_string(), false))
    }
}
