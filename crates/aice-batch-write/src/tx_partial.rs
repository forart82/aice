use std::collections::BTreeMap;
use std::path::PathBuf;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_governance::OutputSurface;
use aice_idioms::IdiomSet;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall, detect_language};

use crate::aice_lower::reject_aice_ir_if_detected;
use crate::diagnostics::{
    format_diagnostics_context, summarize_firewall_diagnostics,
    summarize_firewall_diagnostics_for_path,
};
use crate::span_patch::apply_item_to_vfs_with_idioms;
use crate::tx_order::order_file_items;
pub(crate) use crate::tx_report::{
    build_partial_or_final_report, format_failure_block, make_failure_from_error,
};
use crate::types::{BatchSpliceItem, EditSummary, FileSpliceFailure, VirtualFile};
use crate::wire_meter::record_item_wire;

/// Pure in-memory per-file evaluation plan (zero disk-write calls).
pub(crate) struct FileEvalPlan {
    pub valid_files: BTreeMap<PathBuf, VirtualFile>,
    pub valid_order: Vec<PathBuf>,
    pub valid_summaries: BTreeMap<PathBuf, Vec<EditSummary>>,
    pub failed_files: Vec<FileSpliceFailure>,
    pub total_files: usize,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_files(
    mut vfs: BTreeMap<PathBuf, VirtualFile>,
    file_order: &[PathBuf],
    file_items: &BTreeMap<PathBuf, Vec<usize>>,
    items: &[BatchSpliceItem],
    idioms: Option<&IdiomSet>,
    surface: OutputSurface,
    mut failed_files: Vec<FileSpliceFailure>,
) -> FileEvalPlan {
    let total_files = file_order.len() + failed_files.len();
    let mut valid_files = BTreeMap::new();
    let mut valid_order = Vec::new();
    let mut valid_summaries: BTreeMap<PathBuf, Vec<EditSummary>> = BTreeMap::new();
    let fw = DefaultSyntaxFirewall;

    for canon in file_order {
        let Some(mut vf) = vfs.remove(canon) else { continue };
        let indices = file_items.get(canon).map(Vec::as_slice).unwrap_or(&[]);
        let ordered = match order_file_items(items, indices, &vf.display) {
            Ok(ord) => ord,
            Err(e) => {
                failed_files.push(make_failure_from_error(
                    vf.rel_label.clone(), e, vf.original_disk.as_deref(),
                ));
                continue;
            }
        };
        let mut summaries = Vec::with_capacity(ordered.len());
        let mut apply_err: Option<String> = None;
        for orig_idx in ordered {
            let item = &items[orig_idx];
            match apply_item_to_vfs_with_idioms(&mut vf, item, idioms, surface) {
                Ok(s) => {
                    record_item_wire(&mut vf, item, &s);
                    summaries.push(s);
                }
                Err(e) => {
                    apply_err = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = apply_err {
            let ctx_src = if vf.existed_on_disk {
                vf.original_disk.as_deref().or(Some(vf.current.as_str()))
            } else {
                None
            };
            failed_files.push(make_failure_from_error(vf.rel_label.clone(), e, ctx_src));
            continue;
        }
        if vf.has_changed() {
            let lang = detect_language(&vf.canonical, &vf.current);
            if let FirewallVerdict::Invalid { diagnostics } =
                fw.verify_incremental(vf.original_disk.as_deref(), &vf.current, &vf.canonical, lang)
            {
                if let Err(ir_err) = reject_aice_ir_if_detected(
                    &vf.current,
                    lang,
                    false,
                    true,
                    std::path::Path::new(&vf.rel_label),
                ) {
                    failed_files.push(make_failure_from_error(
                        vf.rel_label.clone(),
                        ir_err,
                        Some(&vf.current),
                    ));
                    continue;
                }
                let (line, column, mut message) = summarize_firewall_diagnostics_for_path(
                    Some(&vf.canonical),
                    lang,
                    &diagnostics,
                );
                if let Some(hint) = crate::hunk_mismatch::leaked_mcp_tail_hint(&vf.current) {
                    message.push_str(&format!("\nHint: {hint}"));
                }
                let context = format_diagnostics_context(&vf.current, &diagnostics);
                failed_files.push(FileSpliceFailure {
                    path: vf.rel_label.clone(), line, column, message, context,
                });
                continue;
            }
            if lang == LanguageId::Python {
                let walrus_diags =
                    crate::py_walrus::verify_py_walrus_delta(vf.original_disk.as_deref(), &vf.current);
                if !walrus_diags.is_empty() {
                    let (line, column, message) = summarize_firewall_diagnostics(lang, &walrus_diags);
                    let context = format_diagnostics_context(&vf.current, &walrus_diags);
                    failed_files.push(FileSpliceFailure {
                        path: vf.rel_label.clone(), line, column, message, context,
                    });
                    continue;
                }
            }
        }
        valid_order.push(canon.clone());
        valid_summaries.insert(canon.clone(), summaries);
        valid_files.insert(canon.clone(), vf);
    }

    FileEvalPlan { valid_files, valid_order, valid_summaries, failed_files, total_files }
}
