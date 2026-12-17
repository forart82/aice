use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{
    GovernanceError, JsonValue, OutputSurface, PipelineRequest, ReadOp, authorize,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, SeenIdiomsMap, StdoutWriter, meter_and_seal,
    record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::mcp_args::{RpcErr, opt_line_range_selectors, opt_str};
use crate::mcp_read_targets::{
    all_targets_are_bare_dirs, collect_read_targets, extract_glob_dir_prefix,
};

const KNOWN_READ_KEYS: &[&str] = &["glob", "lines", "path", "paths", "search", "symbol"];

pub fn handle_read(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
) -> Result<(), RpcErr> {
    handle_read_with_session(args, id, cwd, framed, None)
}

pub(crate) fn handle_read_with_session(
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
                "Unknown argument(s) for aice_read: {}. Valid keys: path, paths, search, glob, lines, symbol.",
                unknown.join(", ")
            ),
        ));
    }

    let mut targets = collect_read_targets(args, cwd)?;
    let mut symbol = opt_str(args, &["symbol"])?.filter(|s| !s.trim().is_empty());
    let has_lines = args.get("lines").is_some_and(|v| !matches!(v, JsonValue::Null));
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
    let mut search = opt_str(args, &["search"])?.filter(|s| !s.is_empty());
    let glob = opt_str(args, &["glob"])?.map(|g| g.trim().to_string()).filter(|g| !g.is_empty());

    if targets.is_empty() && search.is_none() && glob.is_none() {
        if has_lines {
            return Err((
                -32602,
                "aice_read with 'lines' requires 'path' or 'paths'".to_string(),
            ));
        }
        targets.push(".".to_string());
    }

    let mut files_only = false;
    if search.is_none() {
        if let Some(g) = glob {
            files_only = true;
            if targets.is_empty()
                && let Some(prefix) = extract_glob_dir_prefix(&g, cwd)
            {
                targets.push(prefix);
            }
            search = Some(g);
        } else if symbol.is_none() && !has_lines && all_targets_are_bare_dirs(&targets, cwd) {
            files_only = true;
        }
    } else if let Some(g) = glob {
        targets.push(g);
    }

    let op = ReadOp {
        targets,
        target_paths: Vec::new(),
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: true,
        depth: None,
        symbol,
        search,
        context_lines: None,
        files_only,
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    };
    let op_kind = if op.files_only || op.search.is_some() || op.targets.len() > 1 {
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
