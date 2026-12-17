use std::collections::BTreeMap;
use std::path::PathBuf;

use aice_ast_engine::is_sfc_path;
use aice_governance::WriteOp;
use aice_lang_registry::{LanguageId, detect_language};

const PLAINTEXT_DISCLOSURE: &str = " [PlainText: binary/size checked; no AST grammar]";

fn is_unparsed_plaintext(vf: &VirtualFile) -> bool {
    detect_language(&vf.canonical, &vf.current) == LanguageId::PlainText
        && !is_sfc_path(&vf.canonical)
}

use crate::aice_lower::decompile_to_aice;
use crate::diagnostics::format_context_window;
use crate::diff::{format_splice_json, render_dry_run_diff};
use crate::tx_commit::TOKENS_SAVED_PLACEHOLDER;
use crate::types::{
    BatchWriteReport, EditSummary, FileSpliceFailure, JsonBatchEdit, JsonSpliceInfo, VirtualFile,
};
use crate::wire_meter::join_vfs_wire;

fn parse_uint_prefix(s: &str) -> Option<(usize, usize)> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    s[..digits_len].parse::<usize>().ok().map(|v| (v, digits_len))
}

fn extract_line_col_from_error(msg: &str) -> (usize, usize) {
    if let Some(pos) = msg.find("Line ")
        && let Some((l, n1)) = parse_uint_prefix(&msg[pos + 5..])
    {
        let rest = &msg[pos + 5 + n1..];
        let c = rest
            .strip_prefix(':')
            .and_then(parse_uint_prefix)
            .map(|(v, _)| v.max(1))
            .unwrap_or(1);
        return (l.max(1), c);
    }
    for marker in [":L", "[L", "(L", " L"] {
        if let Some(pos) = msg.find(marker)
            && let Some((l, _)) = parse_uint_prefix(&msg[pos + marker.len()..])
        {
            return (l.max(1), 1);
        }
    }
    if let Some(rest) = msg.strip_prefix('L')
        && let Some((l, _)) = parse_uint_prefix(rest)
    {
        return (l.max(1), 1);
    }
    (1, 1)
}

fn split_message_and_context(err: &str) -> (String, String) {
    for pat in ["\nContext around ", "\nClosest disk context ", "\nMatch #", "\nHunk payload "] {
        if let Some(pos) = err.find(pat) {
            return (err[..pos].trim().to_string(), err[pos + 1..].to_string());
        }
    }
    let mut offset = 0usize;
    for line in err.split('\n') {
        if offset > 0 {
            let trimmed = line.trim_start();
            let dlen = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            if dlen > 0 && trimmed[dlen..].starts_with('│') {
                return (err[..offset - 1].trim().to_string(), err[offset..].to_string());
            }
        }
        offset += line.len() + 1;
    }
    (err.trim().to_string(), String::new())
}

pub(crate) fn make_failure_from_error(
    path: String,
    err: String,
    src: Option<&str>,
) -> FileSpliceFailure {
    let (line, column) = extract_line_col_from_error(&err);
    let (message, mut context) = split_message_and_context(&err);
    if context.is_empty()
        && let Some(s) = src
        && !s.is_empty()
    {
        context = format_context_window(s, line, line);
    }
    FileSpliceFailure { path, line, column, message, context }
}

pub(crate) fn format_failure_block(f: &FileSpliceFailure) -> String {
    let mut out = format!("ERR {}:{}:{} - {}\n", f.path, f.line.max(1), f.column.max(1), f.message);
    if !f.context.is_empty() {
        out.push_str(&f.context);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn build_json_info(
    op: &WriteOp,
    committed_vfs: &BTreeMap<PathBuf, VirtualFile>,
    summaries: &[EditSummary],
    written_files: &[String],
    failed_files: &[FileSpliceFailure],
    preserved_trivia_text: &str,
    success: bool,
) -> JsonSpliceInfo {
    let is_multi = committed_vfs.len() > 1 || summaries.len() > 1 || !failed_files.is_empty();
    let modified_files = if is_multi {
        committed_vfs
            .values()
            .filter(|v| v.has_changed())
            .map(|v| v.canonical.display().to_string())
            .collect()
    } else {
        Vec::new()
    };
    let batch_edits = if is_multi {
        summaries
            .iter()
            .map(|s| JsonBatchEdit {
                file_path: s.file_canonical.display().to_string(),
                symbol: s.symbol_label.clone(),
                start_line: s.start_line,
                end_line: s.end_line,
                original_snippet: s.original_snippet.clone(),
                new_snippet: s.new_snippet.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let emit_written = if is_multi { written_files.to_vec() } else { Vec::new() };
    if let Some(last) = summaries.last()
        && let Some(vf) = committed_vfs.get(&last.file_canonical)
    {
        let lang = detect_language(&vf.canonical, &vf.current);
        JsonSpliceInfo {
            success,
            file_path: vf.canonical.display().to_string(),
            symbol: last.symbol_label.clone(),
            start_line: last.start_line,
            end_line: last.end_line,
            original_snippet: last.original_snippet.clone(),
            new_snippet: last.new_snippet.clone(),
            modified_code: vf.current.clone(),
            new_aice_source: decompile_to_aice(&vf.current, lang),
            preserved_trivia_text: preserved_trivia_text.to_string(),
            dry_run: op.dry_run,
            modified_files,
            batch_edits,
            written_files: emit_written,
            failed_files: failed_files.to_vec(),
        }
    } else {
        let fallback_path = failed_files.first().map(|f| f.path.clone()).unwrap_or_default();
        JsonSpliceInfo {
            success: false, file_path: fallback_path, symbol: String::new(), start_line: 0, end_line: 0,
            original_snippet: String::new(), new_snippet: String::new(), modified_code: String::new(),
            new_aice_source: String::new(), preserved_trivia_text: String::new(), dry_run: op.dry_run,
            modified_files: Vec::new(), batch_edits: Vec::new(), written_files: Vec::new(),
            failed_files: failed_files.to_vec(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_partial_or_final_report(
    op: &WriteOp,
    committed_vfs: &BTreeMap<PathBuf, VirtualFile>,
    written_order: &[PathBuf],
    summaries: &[EditSummary],
    failed_files: Vec<FileSpliceFailure>,
    total_files: usize,
    label: String,
    is_batch: bool,
) -> BatchWriteReport {
    let written_files: Vec<String> = written_order
        .iter()
        .filter_map(|p| committed_vfs.get(p).map(|v| v.rel_label.clone()))
        .collect();
    let written_n = written_files.len();
    let failed_n = failed_files.len();
    let exit_code = if failed_n == 0 { 0 } else if written_n > 0 { 1 } else { 2 };
    let raw_baseline = committed_vfs.values().flat_map(|v| v.replaced_baselines.iter().cloned()).collect::<Vec<_>>().join("\n");
    let preserved_trivia_text = committed_vfs.values().flat_map(|v| v.preserved_trivia.iter().cloned()).collect::<Vec<_>>().join("\n");
    let multi_files: Vec<String> = committed_vfs.values().map(|v| v.rel_label.clone()).collect();
    let primary_lang = (committed_vfs.len() == 1 && failed_n == 0)
        .then(|| committed_vfs.values().next().map(|v| detect_language(&v.canonical, &v.current)))
        .flatten();
    let (native_write_input, aice_write_input) = join_vfs_wire(committed_vfs);
    let pfx = if op.dry_run { "[Dry Run] " } else { "" };

    let (mut json_info, mut banner_needs_tokens) = (None, false);
    let emitted_output = if op.json {
        let info = build_json_info(
            op, committed_vfs, summaries, &written_files, &failed_files,
            &preserved_trivia_text, exit_code == 0,
        );
        let rendered = format_splice_json(&info, 0, 0, 0);
        json_info = Some(info);
        rendered
    } else if exit_code == 0 {
        let pt_tag = if committed_vfs.values().any(is_unparsed_plaintext) {
            PLAINTEXT_DISCLOSURE
        } else {
            ""
        };
        if op.diff {
            let mut diff_out = render_dry_run_diff(committed_vfs);
            if !pt_tag.is_empty() {
                diff_out.push_str(&format!("{}\n", pt_tag.trim_start()));
            }
            diff_out
        } else if summaries.len() == 1 && committed_vfs.len() == 1 {
            banner_needs_tokens = true;
            format!("{pfx}OK {} ({TOKENS_SAVED_PLACEHOLDER}t){pt_tag}\n", summaries[0].file_rel)
        } else {
            banner_needs_tokens = true;
            format!("{pfx}OK {written_n}/{total_files} ({TOKENS_SAVED_PLACEHOLDER}t){pt_tag}\n")
        }
    } else if exit_code == 1 {
        banner_needs_tokens = true;
        let mut out = String::new();
        if op.diff { out.push_str(&render_dry_run_diff(committed_vfs)); }
        out.push_str(&format!("{pfx}PARTIAL {written_n}/{total_files} written ({TOKENS_SAVED_PLACEHOLDER}t)\n"));
        for p in written_order {
            if let Some(vf) = committed_vfs.get(p) {
                let tag = if is_unparsed_plaintext(vf) { PLAINTEXT_DISCLOSURE } else { "" };
                out.push_str(&format!("OK {}{tag}\n", vf.rel_label));
            }
        }
        for f in &failed_files { out.push_str(&format_failure_block(f)); }
        out
    } else {
        failed_files.iter().map(format_failure_block).collect()
    };

    BatchWriteReport {
        raw_baseline, native_write_input, aice_write_input, emitted_output, file_label: label,
        exit_code, multi_files, written_files, failed_files, primary_lang,
        realistic_native_payload: None, preserved_trivia_text,
        is_batch_rollback: exit_code == 2 && is_batch, banner_needs_tokens, json_info,
    }
}
