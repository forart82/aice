use std::fs::File;
use std::io::{BufRead, BufReader, Read};

use aice_aice_ir::{DefaultAiceTranspiler, IR_READ_ONLY_TAG};
use aice_aice_ir::ir::TranspileOpts;
use aice_ast_engine::EngineRegistry;
use aice_governance::ReadOp;
use aice_governance::binary_probe::{
    BinaryProbeResult, DEFAULT_BINARY_PROBE_BYTES, DEFAULT_MAX_TEXT_FILE_BYTES,
    probe_bytes_with_partial,
};
use aice_lang_registry::{AstSlice, LanguageId, detect_language};

use crate::matcher::ResolvedTarget;
use crate::read_enrich::header_includes_lang;
use crate::render_large_outline::{stream_bounded_prefix, stream_outline_or_ast_target};
use crate::render_large_stream::stream_regex_target;
use crate::render_single::{SingleRenderResult, binary_skip_result, err_result};
use crate::selector::TargetSelector;
use crate::transpile::{SliceTranspileReq, transpile_slice_aice_detailed};

pub(crate) const MAX_STREAM_LINE_BYTES: usize = 512 * 1024;

pub(crate) fn render_oversized_target(
    target: &ResolvedTarget,
    file_len: u64,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    op: &ReadOp,
) -> SingleRenderResult {
    let mut file = match File::open(&target.canonical) {
        Ok(f) => f,
        Err(e) => return err_result(format!("Failed reading {}: {e}", target.rel_path), None),
    };
    let mut probe = vec![0u8; DEFAULT_BINARY_PROBE_BYTES];
    let n = match read_probe(&mut file, &mut probe) {
        Ok(n) => n,
        Err(e) => return err_result(format!("Failed reading {}: {e}", target.rel_path), None),
    };
    if !matches!(
        probe_bytes_with_partial(&probe[..n], file_len > n as u64),
        BinaryProbeResult::Text
    ) {
        return binary_skip_result(&target.rel_path, file_len);
    }

    for sel in &target.spec.selectors {
        if let TargetSelector::InvertedLineRange { start, end } = sel {
            return err_result(
                format!("Invalid line range L{start}-L{end} for {}", target.rel_path),
                None,
            );
        }
    }

    let head_str = match std::str::from_utf8(&probe[..n]) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&probe[..e.valid_up_to()]).unwrap_or(""),
    };
    let lang = detect_language(&target.canonical, head_str);

    if op.outline || op.outline_target {
        return stream_outline_or_ast_target(target, file_len, lang, registry, transpiler, op);
    }
    let all_line_ranges = !target.spec.selectors.is_empty()
        && target
            .spec
            .selectors
            .iter()
            .all(|s| matches!(s, TargetSelector::LineRange { .. }));
    if !all_line_ranges {
        let has_bounded_sel = target.spec.selectors.iter().any(|s| {
            matches!(
                s,
                TargetSelector::Outline
                    | TargetSelector::OutlineRange { .. }
                    | TargetSelector::Regex(_)
                    | TargetSelector::Symbol(_)
                    | TargetSelector::Imports
                    | TargetSelector::IntraBlock(_)
            )
        });
        if target
            .spec
            .selectors
            .iter()
            .all(|s| matches!(s, TargetSelector::Regex(_)))
            && !target.spec.selectors.is_empty()
        {
            return stream_regex_target(target, file_len, lang, registry, transpiler, op);
        }
        if has_bounded_sel {
            return stream_outline_or_ast_target(target, file_len, lang, registry, transpiler, op);
        }
        if let Some(mt) = op.max_tokens {
            return stream_bounded_prefix(target, file_len, lang, mt);
        }
        return err_result(
            format!(
                "File {} exceeds maximum text size ({file_len} > {DEFAULT_MAX_TEXT_FILE_BYTES} bytes); use a bounded selector like {}:L1-L80, /regex/, --outline, or --max-tokens",
                target.rel_path, target.rel_path
            ),
            None,
        );
    }
    let min_start = target
        .spec
        .selectors
        .iter()
        .filter_map(|s| match s {
            TargetSelector::LineRange { start, .. } => Some((*start).max(1)),
            _ => None,
        })
        .min()
        .unwrap_or(1);
    let max_end = target
        .spec
        .selectors
        .iter()
        .filter_map(|s| match s {
            TargetSelector::LineRange { end, .. } => Some(*end),
            _ => None,
        })
        .max()
        .unwrap_or(min_start)
        .max(min_start);

    let stream_file = match File::open(&target.canonical) {
        Ok(f) => f,
        Err(e) => return err_result(format!("Failed reading {}: {e}", target.rel_path), None),
    };
    let window = match read_lines_prefix(stream_file, min_start, max_end) {
        Ok(StreamRead::Window(w)) => w,
        Ok(StreamRead::Binary) => return binary_skip_result(&target.rel_path, file_len),
        Ok(StreamRead::LineTooLong(ln)) => {
            return err_result(
                format!(
                    "Line {ln} in {} exceeds 512 KiB streaming guard",
                    target.rel_path
                ),
                None,
            );
        }
        Err(e) => return err_result(format!("Failed reading {}: {e}", target.rel_path), None),
    };

    let header_has_lang = header_includes_lang(lang, op);
    let opts = TranspileOpts {
        compact: op.compact,
        include_types: op.include_types,
        preserve_docs: true,
        emit_module_header: !header_has_lang,
    };
    let mut header = if header_has_lang && lang != LanguageId::PlainText {
        format!("// file: {} ({})\n", target.rel_path, lang.canonical_name())
    } else {
        format!("// file: {}\n", target.rel_path)
    };
    if let Some(note) = &target.fuzzy_note {
        header.push_str(note);
    }
    let mut body = String::new();
    let mut realistic_parts = Vec::new();
    let mut emitted_ir = false;
    for sel in &target.spec.selectors {
        if let TargetSelector::LineRange { start, end } = sel {
            let slice = slice_streamed_lines(&window, *start, *end);
            realistic_parts.push(slice.content.clone());
            body.push_str(&format!("// slice: L{}-L{}\n", slice.start_line, slice.end_line));
            if op.ir && !op.raw {
                let (txt, used_ir) = transpile_slice_aice_detailed(&SliceTranspileReq {
                    registry,
                    transpiler,
                    tree: None,
                    lang,
                    full_src: &slice.content,
                    slice: &slice,
                    sym_hint: None,
                    opts: &opts,
                });
                emitted_ir |= used_ir;
                body.push_str(&txt);
            } else {
                body.push_str(&slice.content);
            }
            if !body.ends_with('\n') {
                body.push('\n');
            }
        }
    }
    if emitted_ir && let Some(nl) = header.find('\n') {
        header.insert_str(nl, IR_READ_ONLY_TAG);
    }
    let emitted = format!("{header}{body}");
    let joined = realistic_parts.join("\n");
    SingleRenderResult {
        header,
        raw_baseline: joined.clone(),
        realistic_native: (!joined.is_empty()).then_some(joined),
        emitted,
        outline_text: String::new(),
        lang,
        error: None,
        wasted_payload: None, native_alt: None, auto_outlined: false, emitted_ir, is_outline: false,
    }
}

fn read_probe(file: &mut File, dst: &mut [u8]) -> std::io::Result<usize> {
    let mut pos = 0;
    while pos < dst.len() {
        match file.read(&mut dst[pos..]) {
            Ok(0) => break,
            Ok(n) => pos += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(pos)
}

struct StreamWindow {
    start_line: usize,
    total_read: usize,
    lines: Vec<String>,
    last_line: Option<String>,
}

enum StreamRead {
    Window(StreamWindow),
    Binary,
    LineTooLong(usize),
}

fn read_lines_prefix(file: File, min_start: usize, max_end: usize) -> std::io::Result<StreamRead> {
    let mut reader = BufReader::new(file);
    let min_s = min_start.max(1);
    let max_e = max_end.max(min_s);
    let mut out = Vec::with_capacity((max_e - min_s + 1).min(4096));
    let mut buf = Vec::new();
    let mut cur_line = 0usize;
    let mut last_line = None;
    let cap = (MAX_STREAM_LINE_BYTES + 1) as u64;

    while cur_line < max_e {
        buf.clear();
        let n = reader.by_ref().take(cap).read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        cur_line += 1;
        if buf.len() > MAX_STREAM_LINE_BYTES {
            return Ok(StreamRead::LineTooLong(cur_line));
        }
        if buf.contains(&0) {
            return Ok(StreamRead::Binary);
        }
        let Ok(s) = std::str::from_utf8(&buf) else {
            return Ok(StreamRead::Binary);
        };
        let line = s.strip_suffix('\n').unwrap_or(s);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if cur_line >= min_s {
            out.push(line.to_string());
        } else {
            last_line = Some(line.to_string());
        }
    }
    Ok(StreamRead::Window(StreamWindow {
        start_line: min_s,
        total_read: cur_line,
        lines: out,
        last_line,
    }))
}

fn slice_streamed_lines(win: &StreamWindow, start: usize, end: usize) -> AstSlice {
    if win.total_read == 0 {
        return AstSlice { start_line: 1, end_line: 1, content: String::new() };
    }
    if win.lines.is_empty() {
        let ln = win.total_read;
        let content = win.last_line.as_deref().map_or_else(String::new, |l| format!("{l}\n"));
        return AstSlice { start_line: ln, end_line: ln, content };
    }
    let last_avail = win.start_line + win.lines.len() - 1;
    let s = start.clamp(win.start_line, last_avail);
    let e = end.clamp(s, last_avail);
    let slice = &win.lines[(s - win.start_line)..=(e - win.start_line)];
    AstSlice { start_line: s, end_line: e, content: format!("{}\n", slice.join("\n")) }
}
