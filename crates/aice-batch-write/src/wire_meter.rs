use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::hunk::{extract_hunk_blocks, has_hunk_markers};
use crate::types::{BatchSpliceItem, EditSummary, VirtualFile};

pub(crate) fn record_item_wire(vf: &mut VirtualFile, item: &BatchSpliceItem, summary: &EditSummary) {
    vf.native_write_inputs.push(format_native_item_wire(item, summary));
    vf.aice_write_inputs.push(format_aice_item_wire(item));
}

pub(crate) fn join_vfs_wire(vfs: &BTreeMap<PathBuf, VirtualFile>) -> (String, String) {
    let native = vfs
        .values()
        .flat_map(|v| v.native_write_inputs.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");
    let aice = vfs
        .values()
        .flat_map(|v| v.aice_write_inputs.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");
    (native, aice)
}

fn is_sym_keyword(sym: &str, names: &[&str]) -> bool {
    let norm = sym.trim().trim_start_matches(':').to_ascii_lowercase();
    names.iter().any(|n| norm == *n)
}

/// Canonical representation of what the agent actually generated to invoke `aice splice`
/// for this edit item (selector/directive header + inline payload).
pub(crate) fn format_aice_item_wire(item: &BatchSpliceItem) -> String {
    let header = if let Some(ref src) = item.clone_from {
        let mut h = format!("{} @clone({src})", item.requested_display);
        if let Some(ref sym) = item.symbol
            && !sym.is_empty()
        {
            h.push(':');
            h.push_str(sym);
        }
        if let Some(ref a) = item.insert_after {
            h.push_str(&format!(" --insert-after {a}"));
        } else if let Some(ref b) = item.insert_before {
            h.push_str(&format!(" --insert-before {b}"));
        }
        h
    } else if let Some(ref a) = item.insert_after {
        format!("{} --insert-after {a}", item.requested_display)
    } else if let Some(ref b) = item.insert_before {
        format!("{} --insert-before {b}", item.requested_display)
    } else if item.delete {
        let sym = item.symbol.as_deref().unwrap_or("");
        format!("{} --delete {sym}", item.requested_display)
    } else if let Some(ref sym) = item.symbol
        && !sym.is_empty()
    {
        format!("{}:{sym}", item.requested_display)
    } else if item.create {
        format!("{}:create", item.requested_display)
    } else if item.overwrite {
        format!("{}:overwrite", item.requested_display)
    } else {
        item.requested_display.clone()
    };

    if item.payload.is_empty() {
        header
    } else {
        format!("{header}\n{}", item.payload)
    }
}

/// Canonical representation of what a standard native edit tool (`edit_file` / `write_file`)
/// requires the agent to generate to produce the exact same file mutation.
pub(crate) fn format_native_item_wire(item: &BatchSpliceItem, summary: &EditSummary) -> String {
    if item.clone_from.is_some()
        || item.insert_after.is_some()
        || item.insert_before.is_some()
    {
        return summary.new_snippet.clone();
    }
    if item.delete {
        return summary.original_snippet.clone();
    }

    let sym = item.symbol.as_deref().unwrap_or("");
    if is_sym_keyword(sym, &["hunk"]) || has_hunk_markers(&item.payload) {
        if let Ok(hunks) = extract_hunk_blocks(&item.payload) {
            return hunks
                .iter()
                .map(|h| format!("{}\n{}", h.search, h.replace))
                .collect::<Vec<_>>()
                .join("\n");
        }
        return item.payload.clone();
    }

    if is_sym_keyword(sym, &["eof", "end", "append", "create", "overwrite", "*"]) || sym.is_empty() {
        return summary.new_snippet.clone();
    }

    // Direct symbol, :L range, or :imports replace: native `edit_file` emits Target + Replacement.
    if summary.original_snippet.is_empty() {
        summary.new_snippet.clone()
    } else if summary.new_snippet.is_empty() {
        summary.original_snippet.clone()
    } else {
        format!("{}\n{}", summary.original_snippet, summary.new_snippet)
    }
}
