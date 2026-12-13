use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_governance::{Governed, WriteOp};
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall, detect_language};

use crate::aice_lower::decompile_to_aice;
use crate::diagnostics::format_firewall_diagnostics;
use crate::diff::{format_splice_json, render_dry_run_diff};
use crate::span_patch::apply_item_to_vfs;
use crate::tx_fs::{
    commit_vfs_atomically, is_case_alias_same_file, is_nonexistent_case_alias,
};
use crate::tx_lock::acquire_tx_locks;
use crate::tx_order::build_execution_order;
use crate::types::{
    BatchSpliceItem, BatchWriteReport, EditSummary, JsonBatchEdit, JsonSpliceInfo, VirtualFile,
    detect_eol,
};
use crate::wire_meter::{join_vfs_wire, record_item_wire};

pub const TOKENS_SAVED_PLACEHOLDER: &str = "__AICE_TOKENS_SAVED__";

fn rel_label(root: &Path, abs: &Path) -> String {
    abs.strip_prefix(root)
        .unwrap_or(abs)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn resolve_authorized<'a>(
    governed: &'a Governed,
    item_path: &Path,
) -> Result<&'a aice_governance::AuthorizedPath, String> {
    let abs = if item_path.is_absolute() {
        item_path.to_path_buf()
    } else {
        governed.cwd().join(item_path)
    };
    governed
        .authorized_paths()
        .iter()
        .find(|ap| ap.requested == abs || ap.canonical == abs)
        .ok_or_else(|| format!("governance rejected unauthorized write target: {}", item_path.display()))
}

type LoadedVfs = (BTreeMap<PathBuf, VirtualFile>, BTreeMap<PathBuf, PathBuf>);

fn load_vfs(governed: &Governed, items: &[BatchSpliceItem]) -> Result<LoadedVfs, String> {
    let mut vfs: BTreeMap<PathBuf, VirtualFile> = BTreeMap::new();
    let mut aliases: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for item in items {
        let ap = resolve_authorized(governed, &item.file_path)?;
        if ap.is_binary {
            return Err(format!("Refusing to write or splice binary file \"{}\"", ap.canonical.display()));
        }
        if vfs.contains_key(&ap.canonical) || aliases.contains_key(&ap.canonical) {
            continue;
        }
        let existed = ap.canonical.exists();
        if let Some(existing_key) = vfs.keys().find(|k| {
            if existed {
                is_case_alias_same_file(&ap.canonical, k)
            } else {
                is_nonexistent_case_alias(&ap.canonical, k)
            }
        }).cloned() {
            aliases.insert(ap.canonical.clone(), existing_key);
            continue;
        }
        let (orig, orig_meta) = if existed {
            let f = fs::File::open(&ap.canonical)
                .map_err(|e| format!("Failed reading {}: {e}", ap.canonical.display()))?;
            let meta = f
                .metadata()
                .map_err(|e| format!("Failed statting {}: {e}", ap.canonical.display()))?;
            let max_bytes = aice_governance::binary_probe::DEFAULT_MAX_TEXT_FILE_BYTES;
            if meta.len() > max_bytes {
                return Err(format!(
                    "Refusing to splice file \"{}\" ({} bytes exceeds 2 MiB text limit)",
                    ap.canonical.display(),
                    meta.len()
                ));
            }
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            f.take(max_bytes + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Failed reading {}: {e}", ap.canonical.display()))?;
            if bytes.len() as u64 > max_bytes {
                return Err(format!(
                    "Refusing to splice file \"{}\" ({} bytes exceeds 2 MiB text limit)",
                    ap.canonical.display(),
                    bytes.len()
                ));
            }
            if bytes.contains(&0) {
                return Err(format!(
                    "Refusing to write or splice binary file \"{}\" (contains NUL byte)",
                    ap.canonical.display()
                ));
            }
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("Refusing to splice non-UTF-8 file \"{}\"", ap.canonical.display()))?;
            (Some(text), Some((meta.len(), meta.modified().ok())))
        } else {
            (None, None)
        };
        let current = orig.clone().unwrap_or_default();
        let eol = detect_eol(&current);
        vfs.insert(
            ap.canonical.clone(),
            VirtualFile {
                canonical: ap.canonical.clone(),
                display: item.requested_display.clone(),
                rel_label: rel_label(governed.project_root(), &ap.canonical),
                original_disk: orig,
                current,
                existed_on_disk: existed,
                orig_meta,
                eol,
                replaced_baselines: Vec::new(),
                native_write_inputs: Vec::new(),
                aice_write_inputs: Vec::new(),
                preserved_trivia: Vec::new(),
            },
        );
    }
    Ok((vfs, aliases))
}

pub fn run_transaction(
    governed: &Governed,
    op: &WriteOp,
    items: &[BatchSpliceItem],
    label: String,
) -> BatchWriteReport {
    let pre_batch = items.len() > 1 || op.batch.is_some() || op.edits.is_some();
    let _lock_guard = match acquire_tx_locks(governed, items) {
        Ok(g) => g,
        Err(e) => return err_report(e, label, pre_batch),
    };
    let (mut vfs, aliases) = match load_vfs(governed, items) {
        Ok(v) => v,
        Err(e) => return err_report(e, label, pre_batch),
    };
    let is_batch = vfs.len() > 1 || pre_batch;
    let exec_order = match build_execution_order(governed, items, &aliases) {
        Ok(ord) => ord,
        Err(e) => return err_report(e, label, is_batch),
    };
    let mut summary_slots: Vec<Option<EditSummary>> = vec![None; items.len()];
    for orig_idx in exec_order {
        let item = &items[orig_idx];
        let Ok(ap) = resolve_authorized(governed, &item.file_path) else {
            return err_report(format!("Unauthorized target {}", item.file_path.display()), label, is_batch);
        };
        let vfs_key = aliases.get(&ap.canonical).unwrap_or(&ap.canonical);
        let vf = vfs.get_mut(vfs_key).expect("loaded in vfs");
        match apply_item_to_vfs(vf, item) {
            Ok(s) => {
                record_item_wire(vf, item, &s);
                summary_slots[orig_idx] = Some(s);
            }
            Err(e) => return err_report(e, label, is_batch),
        }
    }
    let summaries: Vec<EditSummary> = summary_slots.into_iter().flatten().collect();
    let fw = DefaultSyntaxFirewall;
    for vf in vfs.values().filter(|v| v.has_changed()) {
        let lang = detect_language(&vf.canonical, &vf.current);
        if let FirewallVerdict::Invalid { diagnostics } =
            fw.verify_incremental(vf.original_disk.as_deref(), &vf.current, &vf.canonical, lang)
        {
            return err_report(
                format_firewall_diagnostics(Path::new(&vf.display), lang, &vf.current, &diagnostics),
                label,
                is_batch,
            );
        }
        if lang == LanguageId::Python {
            let walrus_diags =
                crate::py_walrus::verify_py_walrus_delta(vf.original_disk.as_deref(), &vf.current);
            if !walrus_diags.is_empty() {
                return err_report(
                    format_firewall_diagnostics(Path::new(&vf.display), lang, &vf.current, &walrus_diags),
                    label,
                    is_batch,
                );
            }
        }
    }
    if !op.dry_run
        && let Err(e) = commit_vfs_atomically(&vfs)
    {
        return err_report(e, label, is_batch);
    }
    build_success_report(op, &vfs, &summaries, label)
}

fn err_report(msg: String, label: String, is_batch_rollback: bool) -> BatchWriteReport {
    BatchWriteReport {
        raw_baseline: String::new(), native_write_input: String::new(), aice_write_input: String::new(),
        emitted_output: msg, file_label: label, exit_code: 1,
        multi_files: Vec::new(), primary_lang: None, realistic_native_payload: None,
        preserved_trivia_text: String::new(), is_batch_rollback,
        banner_needs_tokens: false, json_info: None,
    }
}

fn build_success_report(
    op: &WriteOp,
    vfs: &BTreeMap<PathBuf, VirtualFile>,
    summaries: &[EditSummary],
    label: String,
) -> BatchWriteReport {
    let raw_baseline = vfs.values().flat_map(|v| v.replaced_baselines.iter().cloned()).collect::<Vec<_>>().join("\n");
    let preserved_trivia_text = vfs.values().flat_map(|v| v.preserved_trivia.iter().cloned()).collect::<Vec<_>>().join("\n");
    let multi_files: Vec<String> = vfs.values().map(|v| v.rel_label.clone()).collect();
    let primary_lang = (vfs.len() == 1).then(|| vfs.values().next().map(|v| detect_language(&v.canonical, &v.current))).flatten();
    let (mut json_info, mut banner_needs_tokens) = (None, false);
    let emitted_output = if op.json {
        let Some(last) = summaries.last() else {
            return err_report("No splice edits to emit in JSON output".into(), label, false);
        };
        let Some(vf) = vfs.get(&last.file_canonical) else {
            return err_report("Internal error: missing VFS entry for summary".into(), label, false);
        };
        let lang = detect_language(&vf.canonical, &vf.current);
        let is_multi = vfs.len() > 1 || summaries.len() > 1;
        let modified_files = if is_multi {
            vfs.values().filter(|v| v.has_changed()).map(|v| v.canonical.display().to_string()).collect()
        } else { Vec::new() };
        let batch_edits = if is_multi {
            summaries.iter().map(|s| JsonBatchEdit {
                file_path: s.file_canonical.display().to_string(),
                symbol: s.symbol_label.clone(),
                start_line: s.start_line,
                end_line: s.end_line,
                original_snippet: s.original_snippet.clone(),
                new_snippet: s.new_snippet.clone(),
            }).collect()
        } else { Vec::new() };
        let info = JsonSpliceInfo {
            success: true, file_path: vf.canonical.display().to_string(), symbol: last.symbol_label.clone(),
            start_line: last.start_line, end_line: last.end_line, original_snippet: last.original_snippet.clone(),
            new_snippet: last.new_snippet.clone(), modified_code: vf.current.clone(),
            new_aice_source: decompile_to_aice(&vf.current, lang), preserved_trivia_text: preserved_trivia_text.clone(),
            dry_run: op.dry_run, modified_files, batch_edits,
        };
        let preview = format_splice_json(&info, 0, 0, 0);
        json_info = Some(info);
        preview
    } else if op.diff {
        render_dry_run_diff(vfs)
    } else if summaries.len() == 1 && vfs.len() == 1 {
        banner_needs_tokens = true;
        let (s, pfx) = (&summaries[0], if op.dry_run { "[Dry Run] " } else { "" });
        format!("{pfx}OK {} ({TOKENS_SAVED_PLACEHOLDER}t)\n", s.file_rel)
    } else {
        banner_needs_tokens = true;
        let pfx = if op.dry_run { "[Dry Run] " } else { "" };
        format!("{pfx}OK {}/{} ({TOKENS_SAVED_PLACEHOLDER}t)\n", summaries.len(), vfs.len())
    };
    let (native_write_input, aice_write_input) = join_vfs_wire(vfs);
    BatchWriteReport {
        raw_baseline, native_write_input, aice_write_input, emitted_output, file_label: label, exit_code: 0, multi_files, primary_lang,
        realistic_native_payload: None, preserved_trivia_text,
        is_batch_rollback: false, banner_needs_tokens, json_info,
    }
}
