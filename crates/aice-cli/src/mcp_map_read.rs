use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{
    GovernanceError, JsonValue, OutputSurface, PipelineRequest, ReadOp, authorize,
    split_target_selector_in_dir,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, SeenIdiomsMap, StdoutWriter, meter_and_seal,
    record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::mcp_args::{
    RpcErr, format_unknown_keys, opt_line_range_selectors, opt_str, with_valid_keys,
};
use crate::mcp_read_targets::{
    all_targets_are_bare_dirs, collect_read_targets, extract_glob_dir_prefix,
    normalize_dir_files_targets,
};

const KNOWN_READ_KEYS: &[&str] = &["glob", "lines", "path", "paths", "pattern", "search", "symbol"];
pub(crate) const READ_VALID_KEYS: &str = "path, paths, search, glob, lines, symbol";

pub(crate) fn suggest_read_key_hint(k: &str) -> Option<&'static str> {
    match k {
        "f" | "file" | "filePath" | "file_path" | "filepath" | "target" | "dir" | "directory" | "folder" => {
            Some("use 'path' (or 'paths' for multi-file batch)")
        }
        "files" | "targets" | "filePaths" | "file_paths" => Some("use 'paths' (array of 2-4 targets)"),
        "pattern" | "query" | "grep" | "regex" | "q" | "text" => Some("use 'search'"),
        "line" | "range" | "ranges" | "lineRange" | "line_range" | "startLine" | "start_line"
        | "endLine" | "end_line" | "start" | "end" => Some("use 'lines' (e.g. \"1-80\" or [1, 80])"),
        "sym" | "fn" | "func" | "function" | "class" | "selector" => Some("use 'symbol'"),
        "ext" | "extension" | "filter" | "include" | "filesOnly" | "files_only" | "find" => {
            Some("use 'glob' (e.g. \"*.rs\") or bare dir 'path'")
        }
        "raw" => Some("omit \"raw\" — valid keys: path, paths, search, glob, lines, symbol"),
        "outline" | "full" => Some("use 'path' selector like \"file:outline\" or \"file:L1-L80\""),
        "ServerName" | "ToolName" | "Arguments" => {
            Some("Pass arguments directly at top level, e.g. {\"path\":\"file\"} — do NOT wrap in ServerName/ToolName/Arguments.")
        }
        _ => None,
    }
}

pub fn handle_read(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
) -> Result<(), RpcErr> {
    handle_read_with_session(args, id, cwd, framed, None)
}

fn parse_read_op(args: &BTreeMap<String, JsonValue>, cwd: &Path) -> Result<ReadOp, RpcErr> {
    let unknown: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|k| !KNOWN_READ_KEYS.contains(k))
        .collect();
    if !unknown.is_empty() {
        return Err(format_unknown_keys(
            "aice_read",
            &unknown,
            READ_VALID_KEYS,
            suggest_read_key_hint,
        ));
    }

    if args.contains_key("search") && args.contains_key("pattern") {
        return Err((
            -32602,
            "Conflicting arguments for aice_read: cannot combine 'search' and 'pattern' — use 'search'"
                .to_string(),
        ));
    }

    let mut targets = collect_read_targets(args, cwd)?;
    let mut symbol = opt_str(args, &["symbol"])?.filter(|s| !s.trim().is_empty());
    let has_lines = args.get("lines").is_some_and(|v| !matches!(v, JsonValue::Null));
    let sels = opt_line_range_selectors(args)?;
    let mut search = opt_str(args, &["search", "pattern"])?.filter(|s| !s.is_empty());
    let glob = opt_str(args, &["glob"])?.map(|g| g.trim().to_string()).filter(|g| !g.is_empty());
    if symbol.is_some() && !sels.is_empty() {
        return Err((
            -32602,
            "Conflicting arguments for aice_read: cannot combine 'symbol' and 'lines' — use one selector per call"
                .to_string(),
        ));
    }
    if search.is_some() {
        strip_line_ranges_for_search(&mut targets, cwd);
    } else if symbol.is_none() {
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

    if targets.is_empty() && search.is_none() && glob.is_none() {
        if has_lines {
            return Err((-32602, "aice_read with 'lines' requires 'path' or 'paths'".to_string()));
        }
        if symbol.is_some() {
            return Err((
                -32602,
                "aice_read with 'symbol' requires 'path' or 'paths' (use 'search' to find symbols across files)"
                    .to_string(),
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
        } else if symbol.is_none()
            && !has_lines
            && (normalize_dir_files_targets(&mut targets, cwd)
                || all_targets_are_bare_dirs(&targets, cwd))
        {
            files_only = true;
        }
    } else if let Some(g) = glob {
        targets.push(g);
    }

    Ok(ReadOp {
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
    })
}

fn is_line_range_part(part: &str) -> bool {
    let s = part.trim();
    if s.is_empty() {
        return false;
    }
    let parse_num = |tok: &str| -> Option<usize> {
        let d = tok.trim().trim_start_matches(['L', 'l']);
        (!d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())).then(|| d.parse::<usize>().ok()).flatten()
    };
    if let Some((a, b)) = s.split_once("..").or_else(|| s.split_once('-')) {
        return parse_num(a).zip(parse_num(b)).is_some_and(|(sa, sb)| sa >= 1 && sb >= sa);
    }
    parse_num(s).is_some_and(|n| n >= 1)
}

fn strip_line_ranges_for_search(targets: &mut Vec<String>, cwd: &Path) {
    let mut cleaned = Vec::with_capacity(targets.len());
    for raw in targets.drain(..) {
        let (base, sel_opt) = split_target_selector_in_dir(&raw, cwd);
        let stripped = sel_opt.and_then(|sel| {
            let parts_ok = !sel.trim().is_empty() && sel.split(',').all(is_line_range_part);
            let p = Path::new(base);
            let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
            (parts_ok
                && !base.is_empty()
                && (std::fs::metadata(&abs).is_ok() || std::fs::read_link(&abs).is_ok()))
                .then(|| base.to_string())
        });
        let entry = stripped.unwrap_or(raw);
        if !cleaned.contains(&entry) {
            cleaned.push(entry);
        }
    }
    *targets = cleaned;
}

pub(crate) fn handle_read_with_session(
    args: &BTreeMap<String, JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    framed: bool,
    seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Result<(), RpcErr> {
    let op = parse_read_op(args, cwd).map_err(|e| with_valid_keys(e, READ_VALID_KEYS))?;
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
