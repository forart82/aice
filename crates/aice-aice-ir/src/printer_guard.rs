use aice_lang_registry::LanguageId;

use crate::ir::{AiceModule, TranspileOpts};
use crate::printer::{PrintCtx, effective_lang, print_aice_with_opts, print_item};
use crate::printer_guard_span::{
    ItemSpanKind, byte_to_line, classify_item_span, collect_intervals, compute_line_starts, expand_native_slice,
    item_has_span_field, strip_opt_hdr,
};
use crate::quality_guard::{ir_emit_costs_ok, ir_emit_gate_assembled_with, ir_emit_gate_with};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardedPrint {
    pub text: String,
    pub ir_blocks: usize,
    pub fallback_blocks: usize,
}

/// Prints an [`AiceModule`] with Rule 4 per-block guarding: a block is emitted as IR only when it
/// compresses to `<= 0.85x` (inside the hard `<= 1.10x` ceiling); otherwise `1.00x` verbatim native.
/// The assembled output (incl. native-run `// [Lx-Ly]` anchors and the `[ir:read-only]` tag) must
/// also stay `<= 0.85x`, else the whole module falls back to verbatim native (`ir_blocks == 0`).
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
            || ir_emit_gate_assembled_with(native_src, strip_opt_hdr(&printed, opts), &measure);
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
                if ir_emit_gate_with(native_src[ns..ne].trim_end(), ir_item.trim_end(), &measure) {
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
                let mut native_cost = measure(native_src[primary.0..primary.1].trim_end());
                for &(ms, me) in externals {
                    native_cost = native_cost.saturating_add(measure(native_src[ms..me].trim_end()));
                }
                if ir_emit_costs_ok(measure(ir_item.trim_end()), native_cost) {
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
    if ir_emit_gate_assembled_with(native_src, strip_opt_hdr(&text, opts), &measure) {
        GuardedPrint { text, ir_blocks, fallback_blocks }
    } else {
        GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() }
    }
}

fn guard_whole_module(
    module: &AiceModule, native_src: &str, opts: &TranspileOpts, measure: &impl Fn(&str) -> usize,
) -> GuardedPrint {
    let printed = print_aice_with_opts(module, opts);
    if ir_emit_gate_assembled_with(native_src, strip_opt_hdr(&printed, opts), measure) {
        GuardedPrint { text: printed, ir_blocks: module.items.len(), fallback_blocks: 0 }
    } else {
        GuardedPrint { text: native_src.to_string(), ir_blocks: 0, fallback_blocks: module.items.len() }
    }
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

