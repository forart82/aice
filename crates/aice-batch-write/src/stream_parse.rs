use std::path::{Path, PathBuf};

use aice_governance::heredoc_targets::{
    CodeLexState, is_md_fence_close, parse_md_fence_open, scan_code_lex_line,
    scan_triple_quote_line,
};
use aice_governance::hunk_scan::{HunkScanAction, step_hunk_scan};
use aice_governance::{WriteOp, split_target_selector_in_dir};

use crate::hunk::has_hunk_markers;
use crate::manifest::validate_selector;
use crate::stream_header::{HeaderMods, malformed_header_label, parse_header_with_ctx};
use crate::types::{BatchSpliceItem, FileSpliceFailure, ParsedManifest};

fn split_lines_norm(raw: &str) -> Vec<&str> {
    let s = raw.trim_start_matches('\u{FEFF}');
    if !s.contains('\n') && s.contains('\r') {
        s.split('\r').collect()
    } else {
        s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
    }
}

fn path_ext(p: &Path, cwd: &Path) -> String {
    let raw = p.to_str().map(|s| Path::new(split_target_selector_in_dir(s, cwd).0)).unwrap_or(p);
    raw.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default()
}

fn clean_body(lines: &[&str]) -> String {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() { end -= 1; }
    if end > 0 {
        let last = lines[end - 1].trim();
        let is_shell_eof_tail = last
            .strip_prefix("EOF")
            .map(str::trim_start)
            .is_some_and(|r| r.starts_with("&&") || r.starts_with("||") || r.starts_with(';'));
        if is_shell_eof_tail {
            end -= 1;
            while end > 0 && lines[end - 1].trim().is_empty() { end -= 1; }
        }
    }
    let mut start = 0;
    while start < end && lines[start].trim().is_empty() { start += 1; }
    if start >= end { return String::new(); }
    let mut out = lines[start..end].join("\n");
    out.push('\n');
    out
}

pub fn parse_heredoc_stream_in_dir(
    raw: &str,
    op: &WriteOp,
    cwd: &Path,
) -> Result<Vec<BatchSpliceItem>, String> {
    let parsed = parse_heredoc_stream_partial_in_dir(raw, op, cwd)?;
    if let Some(first) = parsed.parse_failures.into_iter().next() {
        return Err(first.message);
    }
    Ok(parsed.items)
}

pub(crate) fn parse_heredoc_stream_partial_in_dir(
    raw: &str,
    op: &WriteOp,
    cwd: &Path,
) -> Result<ParsedManifest, String> {
    let lines = split_lines_norm(raw);
    if lines.iter().all(|l| l.trim().is_empty()) {
        return Err("Empty heredoc stream".into());
    }
    let has_unindented = lines.iter().any(|l| {
        let nb = l.trim_start_matches('\u{FEFF}');
        nb.starts_with('=')
            && !nb.trim().bytes().all(|b| b == b'=')
            && matches!(
                parse_header_with_ctx(nb.trim(), true, false, false, op.path.is_some(), "", cwd),
                Ok(Some(_))
            )
    });
    let mut ext = op.path.as_deref().map(|p| path_ext(p, cwd)).unwrap_or_default();
    let (mut sec_first, mut in_fence, mut hunk_stage, mut in_tq, mut code_st) =
        (op.path.is_some(), None::<(u8, usize)>, 0u8, None, CodeLexState::default());
    let mut sections: Vec<(usize, String, HeaderMods, Vec<&str>)> = Vec::new();
    let mut parse_failures: Vec<FileSpliceFailure> = Vec::new();
    let mut discarding_malformed = false;
    for (idx, &line) in lines.iter().enumerate() {
        let trimmed = line.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        if let Some((fch, flen)) = in_fence {
            if is_md_fence_close(trimmed, fch, flen) { in_fence = None; }
            if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(line); }
            continue;
        }
        if in_tq.is_none() && !code_st.is_active() {
            match step_hunk_scan(&lines, idx, trimmed, &ext, &mut hunk_stage) {
                HunkScanAction::Consume => {
                    if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(line); }
                    continue;
                }
                HunkScanAction::ReplaceWithClose => {
                    if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(">>>"); }
                    continue;
                }
                HunkScanAction::CloseBeforeHeader => {
                    if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(">>>"); }
                }
                HunkScanAction::NotInHunk => {}
            }
        }
        if sec_first && !trimmed.is_empty() {
            sec_first = false;
            if ext.is_empty() && trimmed.starts_with("#!") && trimmed.to_ascii_lowercase().contains("python") {
                ext = "py".into();
            }
        }
        if in_tq.is_some() || matches!(ext.as_str(), "py" | "pyi" | "pyw") {
            let started = in_tq.is_some();
            scan_triple_quote_line(line, &mut in_tq, true);
            if started || in_tq.is_some() {
                if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(line); }
                continue;
            }
        }
        if scan_code_lex_line(line, &ext, &mut code_st) {
            if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(line); }
            continue;
        }
        if matches!(ext.as_str(), "md" | "markdown")
            && let Some(fence) = parse_md_fence_open(trimmed)
        {
            in_fence = Some(fence);
            if !discarding_malformed && let Some(sec) = sections.last_mut() { sec.3.push(line); }
            continue;
        }
        let no_bom = line.trim_start_matches('\u{FEFF}');
        let is_indented = no_bom.starts_with(|c: char| c.is_whitespace());
        let allow_header = !has_unindented || no_bom.starts_with('=');
        if allow_header && !trimmed.bytes().all(|b| b == b'=') {
            match parse_header_with_ctx(
                trimmed, op.preserve_docs, is_indented,
                sections.is_empty() && parse_failures.is_empty(),
                op.path.is_some(), &ext, cwd,
            ) {
                Ok(Some((target, mods))) => {
                    (discarding_malformed, in_fence, sec_first, hunk_stage, in_tq, code_st) =
                        (false, None, true, 0, None, CodeLexState::default());
                    if !(target.starts_with(':') || target.starts_with('#')) {
                        ext = path_ext(Path::new(&target), cwd);
                    }
                    sections.push((idx + 1, target, mods, Vec::new()));
                    continue;
                }
                Ok(None) => {}
                Err(msg) => {
                    parse_failures.push(FileSpliceFailure {
                        path: malformed_header_label(trimmed, cwd), line: idx + 1, column: 1,
                        message: msg, context: format!("{}│ {line}\n", idx + 1),
                    });
                    (discarding_malformed, in_fence, sec_first, hunk_stage, in_tq, code_st) =
                        (true, None, false, 0, None, CodeLexState::default());
                    ext.clear();
                    continue;
                }
            }
        }
        if discarding_malformed {
            continue;
        } else if let Some(sec) = sections.last_mut() {
            sec.3.push(line);
        } else if !trimmed.is_empty() {
            return Err("Heredoc stream must start with a '=== <file>:<symbol> ===' header".into());
        }
    }
    if sections.is_empty() && parse_failures.is_empty() {
        return Err("No valid '=== <file> ===' sections found in heredoc stream".into());
    }
    let items = build_items_partial(sections, op, cwd, &mut parse_failures);
    Ok(ParsedManifest { items, parse_failures })
}

fn push_sec_fail(failures: &mut Vec<FileSpliceFailure>, path: String, line: usize, message: String) {
    failures.push(FileSpliceFailure { path, line, column: 1, message, context: String::new() });
}

fn build_items_partial(
    sections: Vec<(usize, String, HeaderMods, Vec<&str>)>,
    op: &WriteOp,
    cwd: &Path,
    failures: &mut Vec<FileSpliceFailure>,
) -> Vec<BatchSpliceItem> {
    let mut last_file: Option<PathBuf> = op.path.clone();
    let mut items = Vec::with_capacity(sections.len());
    for (hdr_ln, target, mut mods, body_lines) in sections {
        let (file_path, symbol) =
            if let Some(rest) = target.strip_prefix(':').or_else(|| target.strip_prefix('#')) {
                let Some(fp) = last_file.clone() else {
                    push_sec_fail(failures, "<heredoc-header>".into(), hdr_ln, format!("Relative selector '{target}' has no default or preceding file"));
                    continue;
                };
                let sel = rest.trim();
                if sel.is_empty() || sel == "+" {
                    push_sec_fail(failures, fp.display().to_string(), hdr_ln, format!("Malformed empty selector in header '{target}'"));
                    continue;
                }
                (fp, Some(sel.to_string()))
            } else if target.ends_with(':') || target.ends_with('#') {
                let lbl = target.trim_end_matches([':', '#']);
                push_sec_fail(
                    failures,
                    if lbl.is_empty() { "<heredoc-header>".into() } else { lbl.to_string() },
                    hdr_ln,
                    format!("Malformed heredoc header '{target}': trailing selector delimiter with empty symbol"),
                );
                continue;
            } else {
                let (fp_str, sel_opt) = split_target_selector_in_dir(&target, cwd);
                if fp_str.is_empty() {
                    push_sec_fail(failures, "<heredoc-header>".into(), hdr_ln, format!("Missing file path in header '{target}'"));
                    continue;
                }
                let fp = PathBuf::from(fp_str);
                last_file = Some(fp.clone());
                (fp, sel_opt.map(str::to_string))
            };
        let mut sel_err = None;
        if let Some(ref sym) = symbol && let Err(e) = validate_selector(sym) { sel_err = Some(e); }
        for opt_sel in [&mods.insert_after, &mods.insert_before, &mods.clone_from].into_iter().flatten() {
            if sel_err.is_none() && !opt_sel.is_empty() && let Err(e) = validate_selector(opt_sel) { sel_err = Some(e); }
        }
        if let Some(e) = sel_err {
            push_sec_fail(failures, file_path.display().to_string(), hdr_ln, e);
            continue;
        }
        let no_rel_mods =
            mods.insert_after.is_none() && mods.insert_before.is_none() && !mods.delete;
        let (mut symbol, mut body_slice) = (symbol, body_lines.as_slice());
        let header_sym_none = symbol.is_none();
        if symbol.is_none() && no_rel_mods {
            if mods.eof { symbol = Some("eof".to_string()); }
            else if mods.overwrite { symbol = Some("overwrite".to_string()); }
        }
        if symbol.is_none()
            && no_rel_mods
            && let Some(first_idx) = body_slice.iter().position(|l| !l.trim().is_empty())
        {
            let first_t = body_slice[first_idx].trim();
            if matches!(first_t.to_ascii_lowercase().as_str(), ":overwrite" | ":create" | ":eof") {
                let rest = &body_slice[first_idx + 1..];
                if !rest.iter().any(|l| !l.trim().is_empty()) {
                    push_sec_fail(failures, file_path.display().to_string(), hdr_ln, format!("Empty body after standalone '{first_t}' directive"));
                    continue;
                }
                symbol = Some(first_t.to_ascii_lowercase());
                body_slice = rest;
            }
        }
        let body = clean_body(body_slice);
        let is_del_marker = body.trim().eq_ignore_ascii_case("--delete") || body.trim() == "DELETE";
        mods.delete |= is_del_marker;
        let kw_symbol = mods.attached_kw.filter(|_| header_sym_none && !is_del_marker && !body.trim().is_empty());
        let is_bare_file = symbol.is_none() && mods.insert_after.is_none() && mods.insert_before.is_none() && !mods.delete;
        let final_sym = if is_bare_file && has_hunk_markers(&body) { Some(":hunk".to_string()) } else { symbol };
        let sym_lower = final_sym.as_deref().map(|s| s.trim().trim_start_matches(':').to_ascii_lowercase());
        let explicit_overwrite = matches!(sym_lower.as_deref(), Some("overwrite" | "*"));
        let explicit_create_sel = matches!(sym_lower.as_deref(), Some("create"));
        let explicit_eof_create = op.path.is_none() && matches!(sym_lower.as_deref(), Some("eof" | "end" | "append"));
        items.push(BatchSpliceItem {
            requested_display: file_path.display().to_string(),
            file_path,
            symbol: final_sym,
            payload: body,
            force_aice_ir: false,
            delete: mods.delete,
            insert_after: mods.insert_after,
            insert_before: mods.insert_before,
            clone_from: mods.clone_from,
            create: op.create || is_bare_file || explicit_create_sel || explicit_overwrite || explicit_eof_create || mods.create,
            explicit_create_flag: op.create || mods.create,
            overwrite: op.overwrite || explicit_overwrite || mods.overwrite,
            force: op.force || mods.force,
            preserve_docs: mods.preserve_docs,
            kw_symbol,
        });
    }
    items
}
