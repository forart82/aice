use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::heredoc_targets::{is_hunk_fence_line, starts_with_heredoc_header_for};
use aice_governance::{
    GovernanceError, JsonValue, OperationTargets, OutputSurface, PipelineRequest, WriteOp,
    authorize, split_target_selector_in_dir,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineError, PipelineExecutor, StdoutWriter, meter_and_seal,
};
use aice_telemetry::{TelemetryOpKind, with_suppressed_telemetry};

use crate::cmd_write_quotes::{
    format_governance_err, format_pre_tx_err, normalize_quoted_heredoc_headers, unquote_target_spec,
};
use crate::mcp_args::{RpcErr, format_unknown_keys, opt_bool, opt_str, with_valid_keys};
use crate::{record_batch_error_only, record_write_failure};

const KNOWN_WRITE_KEYS: &[&str] = &["code", "delete", "diff", "dryRun", "filePath", "patch", "symbol"];
const SPLICE_VALID_KEYS: &str = "code, filePath, symbol, delete, dryRun, diff";

fn suggest_splice_key_hint(k: &str) -> Option<&'static str> {
    match k {
        "f" | "file" | "path" | "filepath" | "file_path" | "target" => {
            Some("use 'filePath' (or batch via 'code' with === file === headers)")
        }
        "paths" | "files" | "edits" | "batch" | "changes" => {
            Some("use 'code' with === file === headers to batch 2-4 files")
        }
        "content" | "body" | "source" | "text" | "patch" | "newCode" | "new_code"
        | "newAiceCode" | "replacement" => Some("use 'code'"),
        "sym" | "fn" | "func" | "function" | "selector" => Some("use 'symbol'"),
        "dry_run" | "check" | "preview" => Some("use 'dryRun'"),
        "overwrite" | "create" | "append" | "eof" => {
            Some("use 'code' with '=== file:overwrite ===' or ':eof' header")
        }
        "remove" | "rm" => Some("use 'delete'"),
        "ServerName" | "ToolName" | "Arguments" => {
            Some("Pass arguments directly at top level, e.g. {\"code\":\"=path\\n...\"} or {\"filePath\":\"path\",\"code\":\"...\"} — do NOT wrap in ServerName/ToolName/Arguments.")
        }
        _ => None,
    }
}

fn parse_write_op(
    args: &BTreeMap<String, JsonValue>,
    cwd: &Path,
) -> Result<(WriteOp, Option<String>), RpcErr> {
    let unknown: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|k| !KNOWN_WRITE_KEYS.contains(k))
        .collect();
    if !unknown.is_empty() {
        return Err(format_unknown_keys(
            "aice_splice",
            &unknown,
            SPLICE_VALID_KEYS,
            suggest_splice_key_hint,
        ));
    }
    if args.contains_key("code") && args.contains_key("patch") {
        return Err((
            -32602,
            "Conflicting arguments for aice_splice: cannot combine 'code' and 'patch' — use 'code'".into(),
        ));
    }
    let raw_target = opt_str(args, &["filePath"])?;
    let explicit_sym = opt_str(args, &["symbol"])?;
    let code = opt_str(args, &["code", "patch"])?.map(|c| normalize_quoted_heredoc_headers(&c));
    let dry_run = opt_bool(args, &["dryRun"])?.unwrap_or(false);
    let diff = opt_bool(args, &["diff"])?.unwrap_or(dry_run);

    let (path, mut symbol, conflict_err) = split_target_and_symbol(&raw_target, explicit_sym, cwd);
    let mut delete = match args.get("delete") {
        Some(JsonValue::Bool(true)) => Some(String::new()),
        Some(JsonValue::Bool(false)) | Some(JsonValue::Null) | None => None,
        Some(JsonValue::String(s)) => Some(s.clone()),
        _ => return Err((-32602, "Expected boolean or selector string for 'delete'".into())),
    };
    if symbol.is_none()
        && let Some(del) = &delete
        && !del.is_empty()
    {
        symbol = Some(del.clone());
    } else if delete.as_deref() == Some("")
        && let Some(sym) = &symbol
    {
        delete = Some(sym.clone());
    }

    if delete.is_some() && code.as_deref().is_some_and(|c| !c.trim().is_empty()) {
        return Err((-32602, "Conflicting arguments for aice_splice: cannot combine 'code' and 'delete'".into()));
    }
    if code.is_none() && delete.is_none() {
        let msg = match &path {
            Some(p) => format!("aice_splice requires 'code' (hunks/content) or 'delete' for target '{}'", p.display()),
            None => "aice_splice requires 'code' (single-file or === file === batch) or 'filePath' with 'delete'".into(),
        };
        return Err((-32602, msg));
    }
    if delete.is_some() && path.is_none() {
        return Err((-32602, "aice_splice with 'delete' requires 'filePath' (or use 'code' with '=== file:sym:delete ===' or '=== file:delete --force ===')".into()));
    }
    if delete.as_deref() == Some("") {
        let t = path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<file>".into());
        return Err((-32602, format!(
            "aice_splice \"delete\": true requires \"symbol\" (e.g. \"filePath\": \"{t}\", \"symbol\": \"MyFn\", \"delete\": true) or a \":Lstart-Lend\" selector; for whole-file truncate/clear, pass \"code\": \"=== {t}:delete --force ===\\n\""
        )));
    }
    if path.is_none() && let Some(c) = code.as_deref() && !starts_with_heredoc_header_for(c, None) {
        return Err((-32602, "aice_splice requires \"filePath\" (for single-file edits) or a multi-file \"=== <file> ===\\n...\" heredoc in \"code\"".into()));
    }

    let mut create = false;
    if symbol.is_none()
        && delete.is_none()
        && let Some(p) = &path
        && let Some(c) = code.as_deref()
    {
        let is_heredoc = starts_with_heredoc_header_for(c, Some(p)) || has_hunk_block(c);
        if !is_heredoc && !resolve_path(p, cwd).exists() {
            create = true;
        }
    }

    let target_paths: Vec<PathBuf> = path.iter().cloned().collect();
    let op = WriteOp {
        path,
        symbol,
        code,
        from_file: None,
        from_stdin: false,
        delete,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create,
        overwrite: false,
        force: false,
        dry_run,
        diff,
        json: false,
        preserve_docs: true,
        target_paths,
    };
    Ok((op, conflict_err))
}

pub fn handle_write(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
) -> Result<(), RpcErr> {
    let (op, conflict_err) =
        parse_write_op(args, cwd).map_err(|e| with_valid_keys(e, SPLICE_VALID_KEYS))?;
    let dry_run = op.dry_run;
    let op_kind = if op.create { TelemetryOpKind::Create } else { TelemetryOpKind::Splice };
    let label = op
        .path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<batch-splice>".into());
    let is_batch = op.raw_target_strings().len() > 1;
    let wasted = {
        let payloads = op.inline_payloads();
        (!payloads.is_empty()).then(|| payloads.join("\n"))
    };

    let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Mcp);
    match authorize(req) {
        Ok(gov) => {
            if let Some(msg) = conflict_err {
                let err_msg = format_pre_tx_err(&label, &msg);
                emit_write_err(
                    cwd, op_kind, &label, &err_msg, wasted.as_deref(), dry_run, is_batch, false,
                    id, framed,
                );
                return Ok(());
            }
            match DefaultPipelineExecutor.execute_write(gov) {
                Ok(res) => {
                    let metered = if dry_run {
                        with_suppressed_telemetry(|| meter_and_seal(res))
                    } else {
                        meter_and_seal(res)
                    };
                    if !dry_run && metered.exit_code() != 0 && metered.summary().ledger_path.is_none()
                    {
                        let msg = if metered.stderr_payload().is_empty() {
                            metered.payload()
                        } else {
                            metered.stderr_payload()
                        };
                        record_batch_error_only(
                            cwd, op_kind, OutputSurface::Mcp, &label, msg, wasted.as_deref(),
                        );
                    }
                    let _ = StdoutWriter::emit_mcp_tool_result(metered, id, framed);
                }
                Err(e) => {
                    let raw = match &e { PipelineError::Execution(m) => m.as_str() };
                    let err_msg = format_pre_tx_err(&label, raw);
                    emit_write_err(
                        cwd, op_kind, &label, &err_msg, wasted.as_deref(), dry_run, is_batch,
                        false, id, framed,
                    );
                }
            }
        }
        Err(e) => {
            let err_msg = format_governance_err(&e, &label, cwd);
            emit_write_err(
                cwd,
                op_kind,
                &label,
                &err_msg,
                wasted.as_deref(),
                dry_run,
                is_batch,
                matches!(e, GovernanceError::Disabled),
                id,
                framed,
            );
        }
    }
    Ok(())
}

fn split_target_and_symbol(
    raw_target: &Option<String>,
    explicit_sym: Option<String>,
    cwd: &Path,
) -> (Option<PathBuf>, Option<String>, Option<String>) {
    let (mut path, mut symbol, mut conflict) = (None, explicit_sym.filter(|s| !s.is_empty()), None);
    if let Some(raw) = raw_target {
        let normalized =
            if cwd.join(raw).exists() { raw.clone() } else { unquote_target_spec(raw) };
        let (file, inline_sel) = split_target_selector_in_dir(&normalized, cwd);
        if let Some(sel) = inline_sel {
            if let Some(existing) = &symbol
                && existing != sel
            {
                conflict = Some(format!(
                    "conflicting symbol '{existing}' and selector '{sel}' on target '{raw}' — pass either 'filePath' with ':selector' or separate 'symbol', not both. Valid keys: {SPLICE_VALID_KEYS}."
                ));
            }
            if symbol.is_none() {
                symbol = Some(sel.to_string());
            }
        }
        if !file.is_empty() {
            path = Some(PathBuf::from(file));
        }
    }
    (path, symbol, conflict)
}

fn has_hunk_block(payload: &str) -> bool {
    let mut stage = 0u8;
    for raw in payload.split('\n') {
        let t = raw.strip_suffix('\r').unwrap_or(raw).trim();
        match stage {
            0 if is_hunk_fence_line(t, b'<') => stage = 1,
            1 if is_hunk_fence_line(t, b'=') => stage = 2,
            2 if is_hunk_fence_line(t, b'>') => return true,
            _ => {}
        }
    }
    false
}

fn resolve_path(p: &Path, cwd: &Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}

#[allow(clippy::too_many_arguments)]
fn emit_write_err(
    cwd: &Path,
    op_kind: TelemetryOpKind,
    label: &str,
    msg: &str,
    wasted: Option<&str>,
    dry_run: bool,
    is_batch: bool,
    is_disabled: bool,
    id: &JsonValue,
    framed: bool,
) {
    StdoutWriter::emit_mcp_tool_error(id, msg, framed);
    record_write_failure(
        cwd, op_kind, OutputSurface::Mcp, label, msg, wasted, dry_run, is_batch, is_disabled,
    );
}
