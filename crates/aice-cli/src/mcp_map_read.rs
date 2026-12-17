use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{
    GovernanceError, JsonValue, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, SeenIdiomsMap, StdoutWriter, meter_and_seal,
    record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::mcp_args::{RpcErr, opt_bool, opt_line_range_selectors, opt_str, opt_usize};
use crate::mcp_read_targets::{
    collect_read_targets, ext_glob_from_list, extract_files_only_filter, merge_glob_and_ext,
    parse_ext_list,
};

const KNOWN_READ_KEYS: &[&str] = &[
    "path", "paths", "targets", "files", "filesOrDirs", "ranges", "filePath", "fileOrDir", "file",
    "dir", "target", "inputPath", "source", "symbol", "selector", "sym", "range", "lines",
    "lineRange", "line_range", "startLine", "start_line", "endLine", "end_line", "search",
    "mode", "pattern", "query", "regex", "grep", "glob", "ext", "extension",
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
    handle_read_with_session(args, id, cwd, framed, None)
}

pub fn handle_read_with_session(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
    seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Result<(), RpcErr> {
    let unknown: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|k| !KNOWN_READ_KEYS.contains(k))
        .collect();
    if !unknown.is_empty() {
        return Err((
            -32602,
            format!(
                "Unknown argument(s) for aice_read: {}. Valid keys: path, paths, symbol, lines, search, filesOnly, outline, full, depth, contextLines, maxTokens.",
                unknown.join(", ")
            ),
        ));
    }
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
    let mode = opt_str(args, &["mode"])?.map(|m| m.trim().to_ascii_lowercase());
    let pat_alias = opt_str(args, &["pattern", "query", "regex", "grep"])?;
    let glob_alias = opt_str(args, &["glob"])?;
    let ext_alias = opt_str(args, &["ext", "extension"])?;
    let mut search = opt_str(args, &["search"])?;
    let mut files_only = opt_bool(args, &["filesOnly", "files_only"])?.unwrap_or(false);
    let files_with_matches =
        opt_bool(args, &["filesWithMatches", "files_with_matches"])?.unwrap_or(false);
    let context_lines = opt_usize(args, &["contextLines", "context_lines", "context"])?;
    let mut outline = opt_bool(args, &["outline"])?.unwrap_or(false);
    let outline_target = opt_bool(args, &["outlineTarget", "outline_target"])?.unwrap_or(false);
    let mut full = opt_bool(args, &["full"])?.unwrap_or(false) || full_override;
    match mode.as_deref() {
        Some("find" | "files" | "filesonly" | "files_only" | "list") => files_only = true,
        Some("outline") => outline = true,
        Some("full") => full = true,
        Some("search" | "grep") if search.is_none() => search = pat_alias.clone(),
        _ => {}
    }
    let has_content_search = search.is_some()
        || (matches!(mode.as_deref(), Some("search" | "grep")) && pat_alias.is_some())
        || (!files_only && pat_alias.is_some());
    if search.is_none() {
        if files_only || (files_with_matches && (glob_alias.is_some() || ext_alias.is_some())) {
            files_only = true;
            if let (Some(g), Some(e)) = (glob_alias.as_deref(), ext_alias.as_deref()) {
                search = merge_glob_and_ext(Some(g), Some(e), cwd).into_iter().next();
            } else if let Some(g) = glob_alias {
                search = Some(g);
            } else if let Some(ext_raw) = ext_alias {
                let exts = parse_ext_list(&ext_raw);
                if exts.len() == 1 {
                    search = Some(format!("*.{}", exts[0]));
                } else if exts.len() > 1 {
                    search = Some(format!("/\\.({})$/i", exts.join("|")));
                }
            } else if let Some(p) = pat_alias {
                search = Some(p);
            }
        } else if let Some(p) = pat_alias {
            search = Some(p);
        } else if let Some(ext_raw) = ext_alias {
            let exts = parse_ext_list(&ext_raw);
            if !exts.is_empty() {
                files_only = true;
                search = if exts.len() == 1 {
                    Some(format!("*.{}", exts[0]))
                } else {
                    Some(format!("/\\.({})$/i", exts.join("|")))
                };
            }
        } else if let Some(g) = glob_alias {
            targets.push(g);
        }
    } else {
        let merged = merge_glob_and_ext(glob_alias.as_deref(), ext_alias.as_deref(), cwd);
        if merged.is_empty() && let Some(eg) = ext_alias.as_deref().and_then(|e| ext_glob_from_list(&parse_ext_list(e))) {
            targets.push(eg);
        } else {
            targets.extend(merged);
        }
    }
    let raw = opt_bool(args, &["raw"])?.unwrap_or(false);
    let ir = opt_bool(args, &["ir"])?.unwrap_or(true);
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
        if args.contains_key("lines") {
            return Err((
                -32602,
                "aice_read with 'lines' requires 'path' or 'paths'".to_string(),
            ));
        }
        targets.push(".".to_string());
    }

    if files_with_matches && has_content_search && let Some(pattern) = search {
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
            Ok(gov) => match DefaultPipelineExecutor.execute_search_with_session(gov, seen_idioms) {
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
        Ok(gov) => match DefaultPipelineExecutor.execute_read_with_session(gov, seen_idioms) {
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
