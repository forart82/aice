use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{
    GovernanceError, JsonValue, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, StdoutWriter, meter_and_seal, record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::mcp_args::{RpcErr, opt_bool, opt_line_range_selectors, opt_str, opt_usize};
use crate::mcp_read_targets::{collect_read_targets, extract_files_only_filter};

const KNOWN_READ_KEYS: &[&str] = &[
    "path", "paths", "targets", "files", "filesOrDirs", "ranges", "filePath", "fileOrDir", "file",
    "dir", "target", "inputPath", "source", "symbol", "selector", "sym", "range", "lines",
    "lineRange", "line_range", "startLine", "start_line", "endLine", "end_line", "search",
    "filesOnly", "files_only", "filesWithMatches", "files_with_matches", "contextLines",
    "context_lines", "context", "outline", "outlineTarget", "outline_target", "full", "raw", "ir",
    "depth", "maxTokens", "max_tokens", "compact", "types", "includeTypes",
    "include_types", "includeDeps", "include_deps", "deps", "includeCallers",
    "include_callers", "callers", "stats", "json",
];

pub fn handle_read(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
) -> Result<(), RpcErr> {
    let (mut targets, full_override) = collect_read_targets(args, cwd)?;
    let mut symbol = opt_str(args, &["symbol", "selector", "sym"])?;
    if symbol.is_none() {
        let sels = opt_line_range_selectors(args)?;
        if sels.len() == 1 {
            symbol = sels.into_iter().next();
        } else if sels.len() > 1 && !targets.is_empty() {
            let base = std::mem::take(&mut targets);
            for t in base {
                for s in &sels {
                    targets.push(format!("{t}:{s}"));
                }
            }
        }
    }
    let search = opt_str(args, &["search"])?;
    let files_only = opt_bool(args, &["filesOnly", "files_only"])?.unwrap_or(false);
    let files_with_matches =
        opt_bool(args, &["filesWithMatches", "files_with_matches"])?.unwrap_or(false);
    let context_lines = opt_usize(args, &["contextLines", "context_lines", "context"])?;
    let outline = opt_bool(args, &["outline"])?.unwrap_or(false);
    let outline_target = opt_bool(args, &["outlineTarget", "outline_target"])?.unwrap_or(false);
    let full = opt_bool(args, &["full"])?.unwrap_or(false) || full_override;
    let raw = opt_bool(args, &["raw"])?.unwrap_or(false);
    let ir = opt_bool(args, &["ir"])?.unwrap_or(false);
    let depth = opt_usize(args, &["depth"])?;
    let max_tokens = opt_usize(args, &["maxTokens", "max_tokens"])?;
    let compact = opt_bool(args, &["compact"])?.unwrap_or(true);
    let include_types =
        opt_bool(args, &["types", "includeTypes", "include_types"])?.unwrap_or(true);
    let include_deps = opt_bool(args, &["includeDeps", "include_deps", "deps"])?
        .unwrap_or_else(|| !outline && !outline_target && depth.is_some_and(|d| d > 0));
    let include_callers =
        opt_bool(args, &["includeCallers", "include_callers", "callers"])?.unwrap_or(false);
    let stats = opt_bool(args, &["stats"])?.unwrap_or(false);
    let json = opt_bool(args, &["json"])?.unwrap_or(false);

    if targets.is_empty() && !files_only && search.is_none() {
        let unknown: Vec<&str> = args
            .keys()
            .map(String::as_str)
            .filter(|k| !KNOWN_READ_KEYS.contains(k))
            .collect();
        if !unknown.is_empty() {
            return Err((
                -32602,
                format!(
                    "Unknown argument(s) for aice_read: {}. Valid keys: path, paths, symbol, search, filesOnly, outline, full, depth, contextLines, maxTokens.",
                    unknown.join(", ")
                ),
            ));
        }
        targets.push(".".to_string());
    }

    if files_with_matches && let Some(pattern) = search {
        let label = targets.first().cloned().unwrap_or_else(|| "<directory>".to_string());
        let op = SearchOp {
            pattern,
            targets,
            target_paths: Vec::new(),
            context_lines,
            line_numbers: true,
            symbol,
            files_with_matches: true,
            full,
            max_tokens,
            json,
            stats,
        };
        let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Mcp);
        match authorize(req) {
            Ok(gov) => match DefaultPipelineExecutor.execute_search(gov) {
                Ok(res) => {
                    let _ = StdoutWriter::emit_mcp_tool_result(meter_and_seal(res), id, framed);
                }
                Err(e) => emit_read_err(
                    cwd, TelemetryOpKind::Context, &label, &e.to_string(), false, id, framed,
                ),
            },
            Err(e) => emit_read_err(
                cwd,
                TelemetryOpKind::Context,
                &label,
                &e.to_string(),
                matches!(e, GovernanceError::Disabled),
                id,
                framed,
            ),
        }
        return Ok(());
    }

    let mut op = ReadOp {
        targets,
        target_paths: Vec::new(),
        outline,
        outline_target,
        full,
        raw,
        ir,
        depth,
        symbol,
        search,
        context_lines,
        files_only,
        compact,
        include_types,
        include_deps,
        include_callers,
        max_tokens,
        json,
        stats,
    };
    if op.files_only && op.search.is_none() {
        extract_files_only_filter(&mut op, cwd);
    }
    let op_kind = if op.outline
        || (op.outline_target && !op.include_deps && !op.include_callers && op.targets.len() <= 1)
    {
        TelemetryOpKind::Outline
    } else if op.files_only
        || op.search.is_some()
        || op.targets.len() > 1
        || op.include_deps
        || op.include_callers
    {
        TelemetryOpKind::Context
    } else {
        TelemetryOpKind::Read
    };
    let label = op.targets.first().cloned().unwrap_or_else(|| "<read>".to_string());
    let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Mcp);
    match authorize(req) {
        Ok(gov) => match DefaultPipelineExecutor.execute_read(gov) {
            Ok(res) => {
                let _ = StdoutWriter::emit_mcp_tool_result(meter_and_seal(res), id, framed);
            }
            Err(e) => emit_read_err(cwd, op_kind, &label, &e.to_string(), false, id, framed),
        },
        Err(e) => emit_read_err(
            cwd,
            op_kind,
            &label,
            &e.to_string(),
            matches!(e, GovernanceError::Disabled),
            id,
            framed,
        ),
    }
    Ok(())
}

fn emit_read_err(
    cwd: &Path,
    op_kind: TelemetryOpKind,
    label: &str,
    msg: &str,
    is_disabled: bool,
    id: &JsonValue,
    framed: bool,
) {
    StdoutWriter::emit_mcp_tool_error(id, msg, framed);
    record_failure_for_cli(cwd, op_kind, OutputSurface::Mcp, label, msg, None, is_disabled);
}
