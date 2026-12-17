use aice_lang_registry::LanguageId;

use crate::ir::{AiceItem, AiceModule, Span, TranspileOpts, Trivia};
use crate::printer::{PrintCtx, effective_lang, print_aice_with_opts, print_item};
use crate::quality_guard::ir_quality_guard_with;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardedPrint {
    pub text: String,
    pub ir_blocks: usize,
    pub fallback_blocks: usize,
}

/// Prints an [`AiceModule`] with per-block `<= 1.10x` quality guarding.
/// Optional `module <lang>` header is emitted outside per-block ratio checks.
pub fn print_aice_guarded_items(
    module: &AiceModule,
    native_src: &str,
    opts: &TranspileOpts,
    measure: impl Fn(&str) -> usize,
) -> String {
    print_aice_guarded_detailed(module, native_src, opts, measure).text
}

/// Detailed variant of [`print_aice_guarded_items`] returning block IR vs fallback counts.
pub fn print_aice_guarded_detailed(
    module: &AiceModule,
    native_src: &str,
    opts: &TranspileOpts,
    measure: impl Fn(&str) -> usize,
) -> GuardedPrint {
    if module.items.is_empty() {
        if !module.raw_fallback.is_empty() {
            return GuardedPrint { text: module.raw_fallback.clone(), ir_blocks: 0, fallback_blocks: 1 };
        }
        let printed = print_aice_with_opts(module, opts);
        let ok = native_src.is_empty()
            || ir_quality_guard_with(native_src, strip_opt_hdr(&printed, opts), &measure);
        return if ok {
            GuardedPrint { ir_blocks: usize::from(!printed.trim().is_empty()), text: printed, fallback_blocks: 0 }
        } else {
            GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: 1 }
        };
    }
    if module.items.iter().all(|it| !item_has_span_field(it)) {
        return guard_whole_module(module, native_src, opts, &measure);
    }
    let spans: Vec<ItemSpanKind> = module.items.iter().map(|it| classify_item_span(it, native_src)).collect();
    if spans.iter().any(|s| matches!(s, ItemSpanKind::Unanchored)) {
        return GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() };
    }
    let all_ivs = collect_intervals(&spans);
    if all_ivs.windows(2).any(|w| w[0].2 != w[1].2 && w[1].0 < w[0].1) {
        return guard_whole_module(module, native_src, opts, &measure);
    }

    let eff_lang = effective_lang(module);
    let line_starts = compute_line_starts(native_src);
    let mut decisions = Vec::with_capacity(module.items.len());
    let (mut ir_blocks, mut fallback_blocks) = (0usize, 0usize);

    for (idx, (item, kind)) in module.items.iter().zip(spans.iter()).enumerate() {
        let mut ictx = PrintCtx::new(opts, eff_lang);
        print_item(&mut ictx, item, 0);
        let ir_item = ictx.out;
        match kind {
            ItemSpanKind::Exact { start, end } => {
                let (ns, ne) = expand_native_slice(native_src, idx, *start, *end, item, opts, &all_ivs);
                if ir_quality_guard_with(native_src[ns..ne].trim_end(), ir_item.trim_end(), &measure) {
                    ir_blocks += 1;
                    decisions.push(BlockDecision::Ir(ir_item));
                } else {
                    fallback_blocks += 1;
                    let sl = byte_to_line(&line_starts, ns);
                    let el = byte_to_line(&line_starts, ne.saturating_sub(1).max(ns)).max(sl);
                    decisions.push(BlockDecision::Native(ns, ne, sl, el));
                }
            }
            ItemSpanKind::MergedClass { primary, externals } => {
                let mut native_cost = measure(native_src[primary.0..primary.1].trim_end()) as u128;
                for &(ms, me) in externals {
                    native_cost += measure(native_src[ms..me].trim_end()) as u128;
                }
                if (measure(ir_item.trim_end()) as u128) * 100 <= native_cost * 110 {
                    ir_blocks += 1;
                    decisions.push(BlockDecision::Ir(ir_item));
                } else {
                    return GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() };
                }
            }
            ItemSpanKind::Unanchored => unreachable!(),
        }
    }
    let text = if ir_blocks == 0 {
        return GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks };
    } else if fallback_blocks == 0 {
        print_aice_with_opts(module, opts)
    } else {
        assemble_mixed(module, native_src, opts, eff_lang, decisions, &all_ivs)
    };
    if ir_quality_guard_with(native_src, strip_opt_hdr(&text, opts), &measure) {
        GuardedPrint { text, ir_blocks, fallback_blocks }
    } else {
        GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() }
    }
}

fn guard_whole_module(
    module: &AiceModule, native_src: &str, opts: &TranspileOpts, measure: &impl Fn(&str) -> usize,
) -> GuardedPrint {
    let printed = print_aice_with_opts(module, opts);
    if ir_quality_guard_with(native_src, strip_opt_hdr(&printed, opts), measure) {
        GuardedPrint { text: printed, ir_blocks: module.items.len(), fallback_blocks: 0 }
    } else {
        GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() }
    }
}

enum ItemSpanKind {
    Exact { start: usize, end: usize },
    MergedClass { primary: (usize, usize), externals: Vec<(usize, usize)> },
    Unanchored,
}

enum BlockDecision {
    Ir(String),
    Native(usize, usize, usize, usize),
}

fn flush_native_run(
    ctx: &mut PrintCtx<'_>, native_src: &str, pending: &mut Option<(usize, usize, usize, usize)>,
    emitted_any: &mut bool, saw_ir: bool, last_end: &mut usize,
) {
    let Some((s, e, sl, el)) = pending.take() else { return };
    if !ctx.opts.compact && *emitted_any { ctx.out.push('\n'); }
    if saw_ir || sl > 1 { ctx.line(0, &format!("// [L{sl}-L{el}]")); }
    let slice = &native_src[s..e];
    ctx.out.push_str(slice);
    if !slice.ends_with('\n') { ctx.out.push('\n'); }
    *emitted_any = true;
    *last_end = e;
}

fn assemble_mixed(
    module: &AiceModule, native_src: &str, opts: &TranspileOpts, eff_lang: LanguageId,
    decisions: Vec<BlockDecision>, all_ivs: &[(usize, usize, usize)],
) -> String {
    let mut ctx = PrintCtx::new(opts, eff_lang);
    ctx.emit_trivia(&module.module_trivia, 0);
    if opts.emit_module_header { ctx.line(0, &format!("module {}", module.module_name)); }
    let (mut emitted_any, mut saw_ir, mut last_end) = (false, false, 0usize);
    let mut pending: Option<(usize, usize, usize, usize)> = None;
    for dec in decisions {
        match dec {
            BlockDecision::Native(s, e, sl, el) => match pending {
                Some((ps, pe, psl, pel)) if s >= pe && !all_ivs.iter().any(|&(is, ie, _)| is < s && ie > pe) => {
                    pending = Some((ps, e.max(pe), psl, el.max(pel)));
                }
                Some(_) => {
                    flush_native_run(&mut ctx, native_src, &mut pending, &mut emitted_any, saw_ir, &mut last_end);
                    pending = Some((s, e, sl, el));
                }
                None => pending = Some((s, e, sl, el)),
            },
            BlockDecision::Ir(ir_text) => {
                flush_native_run(&mut ctx, native_src, &mut pending, &mut emitted_any, saw_ir, &mut last_end);
                if !opts.compact && emitted_any { ctx.out.push('\n'); }
                ctx.out.push_str(&ir_text);
                if !ir_text.ends_with('\n') { ctx.out.push('\n'); }
                emitted_any = true;
                saw_ir = true;
            }
        }
    }
    flush_native_run(&mut ctx, native_src, &mut pending, &mut emitted_any, saw_ir, &mut last_end);
    if last_end < native_src.len() {
        ctx.emit_trivia(&module.trailing_trivia, 0);
        if ctx.opts.preserve_docs && let Some(ref t) = module.trailing_trivia.trailing {
            let clean: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if !clean.is_empty() { ctx.line(0, &format!("# {}", clean.join(" "))); }
        }
    }
    ctx.out
}

fn strip_opt_hdr<'a>(printed: &'a str, opts: &TranspileOpts) -> &'a str {
    if opts.emit_module_header && printed.starts_with("module ") {
        printed.split_once('\n').map_or("", |(_, rest)| rest)
    } else { printed }
}

fn item_has_span_field(item: &AiceItem) -> bool {
    !matches!(item, AiceItem::DbSchema(_) | AiceItem::DbQuery(_) | AiceItem::DbMigration(_) | AiceItem::Doc(_) | AiceItem::Shell(_))
}

fn valid_span(sp: Span, src: &str) -> Option<(usize, usize)> {
    (sp.start_byte < sp.end_byte && sp.end_byte <= src.len()
        && src.is_char_boundary(sp.start_byte) && src.is_char_boundary(sp.end_byte))
    .then_some((sp.start_byte, sp.end_byte))
}

fn classify_item_span(item: &AiceItem, src: &str) -> ItemSpanKind {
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

fn collect_intervals(spans: &[ItemSpanKind]) -> Vec<(usize, usize, usize)> {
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

fn expand_native_slice(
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

fn pull_leading_trivia_lines(src: &str, mut pos: usize, floor: usize, include_comments: bool) -> usize {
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

fn item_trivia(item: &AiceItem) -> Option<&Trivia> {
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

fn compute_line_starts(src: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in src.bytes().enumerate() { if b == b'\n' { starts.push(idx + 1); } }
    starts
}

fn byte_to_line(starts: &[usize], byte_idx: usize) -> usize {
    starts.partition_point(|&s| s <= byte_idx).max(1)
}
