use std::path::Path;

use aice_governance::heredoc_targets::starts_with_heredoc_header_for;
use aice_governance::{WriteOp, has_regex_selector_part, is_valid_selector_tail};

use crate::json_manifest::{parse_batch_json_in_dir, parse_edits_json_in_dir};
use crate::stream_parse::parse_heredoc_stream_partial_in_dir;
pub(crate) use crate::types::{BatchSpliceItem, ParsedManifest};

pub(crate) fn validate_selector(sel: &str) -> Result<(), String> {
    if sel.is_empty()
        || has_regex_selector_part(sel)
        || !is_valid_selector_tail(sel)
        || sel.split(',').any(|p| p.trim().starts_with('/'))
    {
        return Err(format!("regex or invalid selector '{sel}' is not supported for splice"));
    }
    Ok(())
}

fn ok_items(items: Vec<BatchSpliceItem>) -> Result<ParsedManifest, String> {
    Ok(ParsedManifest { items, parse_failures: Vec::new() })
}

pub(crate) fn parse_manifest_partial_in_dir(op: &WriteOp, cwd: &Path) -> Result<ParsedManifest, String> {
    if let Some(raw) = &op.batch {
        let trimmed = raw.trim_start_matches('\u{FEFF}').trim();
        if trimmed.is_empty() {
            return Err("Empty --batch payload".into());
        }
        if trimmed.starts_with('[') || trimmed.starts_with('{') {
            return parse_batch_json_in_dir(trimmed, op, cwd).and_then(ok_items);
        }
        return parse_heredoc_stream_partial_in_dir(raw, op, cwd);
    }
    if let Some(raw) = &op.edits {
        return parse_edits_json_in_dir(raw, op, cwd).and_then(ok_items);
    }
    if let Some(raw) = &op.code
        && op.symbol.is_none()
        && (op.path.is_none() || starts_with_heredoc_header_for(raw, op.path.as_deref()))
    {
        return parse_heredoc_stream_partial_in_dir(raw, op, cwd);
    }

    let path = op
        .path
        .as_ref()
        .ok_or_else(|| "splice requires a target file, --batch, --edits, or heredoc stream".to_string())?;
    let payload = op.code.clone().unwrap_or_default();

    if let (Some(sym), Some(del)) = (&op.symbol, &op.delete)
        && !del.is_empty()
        && sym != del
    {
        return ok_items(vec![
            make_single_item(path, Some(sym.clone()), payload, false, op),
            make_single_item(path, Some(del.clone()), String::new(), true, op),
        ]);
    }

    ok_items(vec![make_single_item(
        path,
        op.symbol.clone(),
        payload,
        op.delete.is_some(),
        op,
    )])
}

fn make_single_item(
    path: &std::path::Path,
    symbol: Option<String>,
    payload: String,
    delete: bool,
    op: &WriteOp,
) -> BatchSpliceItem {
    let explicit_overwrite = symbol
        .as_deref()
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "overwrite" | ":overwrite" | "*"));
    let explicit_create_sel = symbol
        .as_deref()
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "create" | ":create"));
    let is_bare_file = symbol.is_none()
        && !delete
        && op.insert_after.is_none()
        && op.insert_before.is_none();
    // Step 22_04: bare `--symbol create|overwrite|eof|delete` (any case, e.g. Go `Overwrite`) +
    // code body may name a real AST symbol; `:create`/`:Overwrite` or explicit flags force file-mode.
    let kw_symbol = symbol
        .as_deref()
        .filter(|s| matches!(s.to_ascii_lowercase().as_str(), "create" | "overwrite" | "eof" | "delete"))
        .filter(|_| !delete && !op.create && !op.overwrite && !payload.trim().is_empty())
        .map(str::to_string);
    BatchSpliceItem {
        requested_display: path.display().to_string(),
        file_path: path.to_path_buf(),
        symbol,
        payload,
        force_aice_ir: false,
        delete,
        insert_after: op.insert_after.clone(),
        insert_before: op.insert_before.clone(),
        clone_from: None,
        create: op.create || is_bare_file || explicit_overwrite || explicit_create_sel,
        explicit_create_flag: op.create,
        overwrite: op.overwrite || explicit_overwrite,
        force: op.force,
        preserve_docs: op.preserve_docs,
        kw_symbol,
    }
}
