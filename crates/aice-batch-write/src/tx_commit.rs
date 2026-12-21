use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use aice_governance::{Governed, WriteOp};
use aice_idioms::{IdiomSet, load_project_idioms};

use crate::tx_fs::{
    commit_single_file_atomically, is_case_alias_same_file, is_nonexistent_case_alias,
};
use crate::tx_lock::acquire_tx_locks;
use crate::tx_partial::{
    build_partial_or_final_report, evaluate_files, format_failure_block, make_failure_from_error,
};
use crate::types::{
    BatchSpliceItem, BatchWriteReport, EditSummary, FileSpliceFailure, VirtualFile, detect_eol,
};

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
        .ok_or_else(|| {
            format!(
                "governance rejected unauthorized write target: {}",
                item_path.display()
            )
        })
}

fn load_active_project_idioms(governed: &Governed) -> Option<IdiomSet> {
    if !governed.config().idioms_enabled {
        return None;
    }
    match load_project_idioms(governed.project_root()) {
        Ok(set) if set.enabled && !set.idioms.is_empty() => Some(set),
        _ => None,
    }
}

fn load_single_vfs_file(
    governed: &Governed,
    canonical: &Path,
    display: &str,
) -> Result<VirtualFile, String> {
    let existed = canonical.exists();
    let (orig, orig_meta) = if existed {
        let f = fs::File::open(canonical)
            .map_err(|e| format!("Failed reading {}: {e}", canonical.display()))?;
        let meta = f
            .metadata()
            .map_err(|e| format!("Failed statting {}: {e}", canonical.display()))?;
        let max_bytes = aice_governance::binary_probe::DEFAULT_MAX_TEXT_FILE_BYTES;
        if meta.len() > max_bytes {
            return Err(format!(
                "Refusing to splice file \"{}\" ({} bytes exceeds 2 MiB text limit)",
                canonical.display(),
                meta.len()
            ));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        f.take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Failed reading {}: {e}", canonical.display()))?;
        if bytes.len() as u64 > max_bytes {
            return Err(format!(
                "Refusing to splice file \"{}\" ({} bytes exceeds 2 MiB text limit)",
                canonical.display(),
                bytes.len()
            ));
        }
        if bytes.contains(&0) {
            return Err(format!(
                "Refusing to write or splice binary file \"{}\" (contains NUL byte)",
                canonical.display()
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("Refusing to splice non-UTF-8 file \"{}\"", canonical.display()))?;
        (Some(text), Some((meta.len(), meta.modified().ok())))
    } else {
        (None, None)
    };
    let current = orig.clone().unwrap_or_default();
    let eol = detect_eol(&current);
    Ok(VirtualFile {
        canonical: canonical.to_path_buf(),
        display: display.to_string(),
        rel_label: rel_label(governed.project_root(), canonical),
        original_disk: orig,
        current,
        existed_on_disk: existed,
        orig_meta,
        eol,
        replaced_baselines: Vec::new(),
        native_write_inputs: Vec::new(),
        aice_write_inputs: Vec::new(),
        preserved_trivia: Vec::new(),
    })
}

struct GroupedVfs {
    vfs: BTreeMap<PathBuf, VirtualFile>,
    file_order: Vec<PathBuf>,
    file_items: BTreeMap<PathBuf, Vec<usize>>,
    initial_failures: Vec<FileSpliceFailure>,
}

fn load_and_group_vfs(
    governed: &Governed,
    items: &[BatchSpliceItem],
    parse_failures: Vec<FileSpliceFailure>,
) -> GroupedVfs {
    let mut vfs: BTreeMap<PathBuf, VirtualFile> = BTreeMap::new();
    let mut aliases: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut file_order: Vec<PathBuf> = Vec::new();
    let mut file_items: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    let mut failed_keys: BTreeSet<PathBuf> = BTreeSet::new();
    for pf in &parse_failures {
        if !pf.path.starts_with('<') {
            let p = Path::new(&pf.path);
            let abs = if p.is_absolute() { p.to_path_buf() } else { governed.cwd().join(p) };
            let canon = fs::canonicalize(&abs).unwrap_or_else(|_| {
                abs.parent()
                    .and_then(|par| fs::canonicalize(par).ok())
                    .and_then(|cpar| abs.file_name().map(|n| cpar.join(n)))
                    .unwrap_or(abs)
            });
            failed_keys.insert(canon);
        }
    }
    let mut initial_failures: Vec<FileSpliceFailure> = parse_failures;

    for (idx, item) in items.iter().enumerate() {
        let ap = match resolve_authorized(governed, &item.file_path) {
            Ok(ap) => ap,
            Err(e) => {
                initial_failures.push(make_failure_from_error(item.requested_display.clone(), e, None));
                continue;
            }
        };
        if ap.is_binary {
            if failed_keys.insert(ap.canonical.clone()) {
                let msg = format!("Refusing to write or splice binary file \"{}\"", ap.canonical.display());
                initial_failures.push(make_failure_from_error(
                    rel_label(governed.project_root(), &ap.canonical),
                    msg,
                    None,
                ));
            }
            continue;
        }
        if failed_keys.contains(&ap.canonical) {
            continue;
        }
        if let Some(target_key) = aliases.get(&ap.canonical).cloned() {
            file_items.entry(target_key).or_default().push(idx);
            continue;
        }
        if vfs.contains_key(&ap.canonical) {
            file_items.entry(ap.canonical.clone()).or_default().push(idx);
            continue;
        }
        let existed = ap.canonical.exists();
        if let Some(existing_key) = vfs
            .keys()
            .find(|k| {
                if existed {
                    is_case_alias_same_file(&ap.canonical, k)
                } else {
                    is_nonexistent_case_alias(&ap.canonical, k)
                }
            })
            .cloned()
        {
            aliases.insert(ap.canonical.clone(), existing_key.clone());
            file_items.entry(existing_key).or_default().push(idx);
            continue;
        }
        match load_single_vfs_file(governed, &ap.canonical, &item.requested_display) {
            Ok(vf) => {
                file_order.push(ap.canonical.clone());
                file_items.entry(ap.canonical.clone()).or_default().push(idx);
                vfs.insert(ap.canonical.clone(), vf);
            }
            Err(e) => {
                failed_keys.insert(ap.canonical.clone());
                initial_failures.push(make_failure_from_error(
                    rel_label(governed.project_root(), &ap.canonical),
                    e,
                    None,
                ));
            }
        }
    }

    GroupedVfs { vfs, file_order, file_items, initial_failures }
}

pub(crate) fn run_transaction(
    governed: &Governed,
    op: &WriteOp,
    items: &[BatchSpliceItem],
    parse_failures: Vec<FileSpliceFailure>,
    label: String,
) -> BatchWriteReport {
    let pre_batch = items.len() + parse_failures.len() > 1 || op.batch.is_some() || op.edits.is_some();
    let _lock_guard = match acquire_tx_locks(governed, items) {
        Ok(g) => g,
        Err(e) => return preflight_err_report(e, label, pre_batch),
    };
    let idioms = load_active_project_idioms(governed);
    let grouped = load_and_group_vfs(governed, items, parse_failures);
    let is_batch = grouped.file_order.len() + grouped.initial_failures.len() > 1 || pre_batch;

    let mut plan = evaluate_files(
        grouped.vfs,
        &grouped.file_order,
        &grouped.file_items,
        items,
        idioms.as_ref(),
        grouped.initial_failures,
    );

    let mut committed_vfs: BTreeMap<PathBuf, VirtualFile> = BTreeMap::new();
    let mut written_order: Vec<PathBuf> = Vec::new();
    let mut written_summaries: Vec<EditSummary> = Vec::new();

    for canon in plan.valid_order {
        let Some(vf) = plan.valid_files.remove(&canon) else { continue };
        let file_summaries = plan.valid_summaries.remove(&canon).unwrap_or_default();
        if !op.dry_run
            && let Err(e) = commit_single_file_atomically(&vf)
        {
            plan.failed_files.push(make_failure_from_error(
                vf.rel_label.clone(),
                e,
                Some(&vf.current),
            ));
            continue;
        }
        written_order.push(canon.clone());
        written_summaries.extend(file_summaries);
        committed_vfs.insert(canon, vf);
    }

    build_partial_or_final_report(
        op,
        &committed_vfs,
        &written_order,
        &written_summaries,
        plan.failed_files,
        plan.total_files,
        label,
        is_batch,
    )
}

fn preflight_err_report(msg: String, label: String, is_batch_rollback: bool) -> BatchWriteReport {
    let failure = make_failure_from_error(label.clone(), msg, None);
    let emitted = format_failure_block(&failure);
    BatchWriteReport {
        raw_baseline: String::new(),
        native_write_input: String::new(),
        aice_write_input: String::new(),
        emitted_output: emitted,
        file_label: label,
        exit_code: 2,
        multi_files: Vec::new(),
        written_files: Vec::new(),
        failed_files: vec![failure],
        primary_lang: None,
        realistic_native_payload: None,
        preserved_trivia_text: String::new(),
        is_batch_rollback,
        banner_needs_tokens: false,
        json_info: None,
    }
}
