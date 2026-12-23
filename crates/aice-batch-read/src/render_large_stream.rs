use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use aice_aice_ir::{DefaultAiceTranspiler, IR_READ_ONLY_TAG};
use aice_aice_ir::ir::TranspileOpts;
use aice_ast_engine::EngineRegistry;
use aice_governance::ReadOp;
use aice_lang_registry::{AstSlice, LanguageId};

use crate::matcher::ResolvedTarget;
use crate::read_enrich::header_includes_lang;
use crate::regex_compile::compile_slash_regex;
use crate::render_large::MAX_STREAM_LINE_BYTES;
use crate::render_single::{SingleRenderResult, binary_skip_result, err_result};
use crate::search_rank::build_windows;
use crate::selector::TargetSelector;
use crate::transpile::{SliceTranspileReq, transpile_slice_aice_detailed};

const MAX_REGEX_COLLECTED_LINES: usize = 1_000;
const MAX_REGEX_COLLECTED_BYTES: usize = 256 * 1024;

pub(crate) enum LineReadStop {
    Binary,
    Io(String),
}

pub(crate) fn for_each_utf8_line<F>(
    path: &Path,
    rel_path: &str,
    mut on_line: F,
) -> Result<usize, LineReadStop>
where
    F: FnMut(usize, &str) -> bool,
{
    let file = File::open(path).map_err(|e| LineReadStop::Io(format!("Failed reading {rel_path}: {e}")))?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut line_no = 0usize;
    let cap = (MAX_STREAM_LINE_BYTES + 1) as u64;
    loop {
        buf.clear();
        let n = reader
            .by_ref()
            .take(cap)
            .read_until(b'\n', &mut buf)
            .map_err(|e| LineReadStop::Io(format!("Failed reading {rel_path}: {e}")))?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_STREAM_LINE_BYTES {
            return Err(LineReadStop::Io(format!(
                "Line {} in {rel_path} exceeds 512 KiB streaming guard",
                line_no + 1
            )));
        }
        if buf.contains(&0) {
            return Err(LineReadStop::Binary);
        }
        let Ok(s) = std::str::from_utf8(&buf) else {
            return Err(LineReadStop::Binary);
        };
        line_no += 1;
        let line = s.strip_suffix('\n').unwrap_or(s);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if !on_line(line_no, line) {
            break;
        }
    }
    Ok(line_no)
}

pub(crate) fn stream_regex_target(
    target: &ResolvedTarget,
    file_len: u64,
    lang: LanguageId,
    registry: &EngineRegistry,
    transpiler: &DefaultAiceTranspiler,
    op: &ReadOp,
) -> SingleRenderResult {
    let mut compiled = Vec::new();
    for sel in &target.spec.selectors {
        if let TargetSelector::Regex(raw_rx) = sel {
            match compile_slash_regex(raw_rx) {
                Ok(pat) => compiled.push((raw_rx.as_str(), pat)),
                Err(e) => return err_result(format!("Invalid regex {raw_rx}: {e}"), None),
            }
        }
    }

    let pad = op.context_lines.unwrap_or(2);
    let mut lookback: VecDeque<(usize, String)> = VecDeque::with_capacity(pad);
    let mut active_until = 0usize;
    let mut stored: BTreeMap<usize, String> = BTreeMap::new();
    let mut stored_bytes = 0usize;
    let mut matched_by_rx: Vec<Vec<usize>> = vec![Vec::new(); compiled.len()];
    let mut capped = false;

    let total_lines = match for_each_utf8_line(&target.canonical, &target.rel_path, |line_no, line| {
        let mut any_hit = false;
        for (idx, (_, pat)) in compiled.iter().enumerate() {
            if pat.find_in_line(line).is_some() {
                matched_by_rx[idx].push(line_no);
                any_hit = true;
            }
        }
        if any_hit && !capped {
            while let Some((lb_ln, lb_txt)) = lookback.pop_front() {
                if stored.len() < MAX_REGEX_COLLECTED_LINES && stored_bytes < MAX_REGEX_COLLECTED_BYTES {
                    stored_bytes += lb_txt.len();
                    stored.entry(lb_ln).or_insert(lb_txt);
                } else {
                    capped = true;
                    break;
                }
            }
            active_until = active_until.max(line_no.saturating_add(pad));
        }
        if !capped && line_no <= active_until {
            if stored.len() < MAX_REGEX_COLLECTED_LINES && stored_bytes < MAX_REGEX_COLLECTED_BYTES {
                stored_bytes += line.len();
                stored.entry(line_no).or_insert_with(|| line.to_string());
            } else {
                capped = true;
            }
        } else if pad > 0 && !capped {
            if lookback.len() == pad {
                lookback.pop_front();
            }
            lookback.push_back((line_no, line.to_string()));
        }
        true
    }) {
        Ok(n) => n,
        Err(LineReadStop::Binary) => return binary_skip_result(&target.rel_path, file_len),
        Err(LineReadStop::Io(msg)) => return err_result(msg, None),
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
    let mut body_out = String::new();
    let mut realistic_parts = Vec::new();
    let mut emitted_ir = false;
    let use_ir = op.ir && !op.raw;

    for (idx, (raw_rx, _)) in compiled.iter().enumerate() {
        let hits = &matched_by_rx[idx];
        if hits.is_empty() {
            body_out.push_str(&format!("// [no regex matches for {raw_rx} in {}]\n", target.rel_path));
            continue;
        }
        let windows = build_windows(hits, total_lines.max(1), pad);
        let multi = windows.len() > 1;
        for (s_line, e_line) in windows {
            let mut body = String::new();
            let (mut act_s, mut act_e) = (None, 0usize);
            for ln in s_line..=e_line {
                if let Some(txt) = stored.get(&ln) {
                    act_s.get_or_insert(ln);
                    act_e = ln;
                    body.push_str(txt);
                    body.push('\n');
                }
            }
            let Some(ws) = act_s else { continue };
            let slice = AstSlice { start_line: ws, end_line: act_e, content: body.clone() };
            realistic_parts.push(body);
            if multi {
                body_out.push_str(&format!("// slice: L{}-L{}\n", slice.start_line, slice.end_line));
            }
            if use_ir {
                let (txt, used_ir) = transpile_slice_aice_detailed(&SliceTranspileReq {
                    registry, transpiler, tree: None, lang,
                    full_src: &slice.content, slice: &slice, sym_hint: None, opts: &opts,
                });
                emitted_ir |= used_ir;
                body_out.push_str(&txt);
            } else {
                body_out.push_str(&slice.content);
            }
            if !body_out.ends_with('\n') {
                body_out.push('\n');
            }
        }
    }
    if capped {
        body_out.push_str("// ... [capped regex matches on >2 MiB file; narrow regex or use :L<start>-L<end>]\n");
    }
    if emitted_ir && let Some(nl) = header.find('\n') {
        header.insert_str(nl, IR_READ_ONLY_TAG);
    }
    let emitted = format!("{header}{body_out}");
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
