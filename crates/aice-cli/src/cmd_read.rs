use std::path::Path;

use aice_governance::{
    GovernanceError, OutputSurface, PipelineRequest, ReadOp, authorize, split_target_selector,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, StdoutWriter, meter_and_seal, record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::cli::CliParseError;
use crate::cli_flags::{parse_usize_opt, take_opt_val};
use crate::cmd_write_quotes::unquote_target_spec;
use crate::mcp_read_targets::{
    all_targets_are_bare_dirs, extract_glob_dir_prefix, normalize_dir_files_targets,
};

fn parse_symbol_opt(args: &[String], i: &mut usize, flag: &str) -> Result<String, CliParseError> {
    let v = take_opt_val(args, i, flag)?;
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CliParseError::Message(format!(
            "invalid symbol '{v}' for {flag} (use --lines/--range or file:L{v} for line numbers)"
        )));
    }
    Ok(v)
}

fn parse_cli_line_range(raw: &str) -> Result<Option<String>, CliParseError> {
    let s = raw.trim();
    if s.is_empty() { return Err(CliParseError::Message("empty line range for --lines/--range".into())); }
    let norm = s.replace("..", "-").replace(':', "-");
    if let Some((a_raw, b_raw)) = norm.split_once('-') {
        let a = a_raw.trim().trim_start_matches(['L', 'l']);
        let b = b_raw.trim().trim_start_matches(['L', 'l']);
        if !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()) {
            let start = a.parse::<usize>().map_err(|_| CliParseError::Message(format!("line range overflow '{s}'")))?;
            let end = b.parse::<usize>().map_err(|_| CliParseError::Message(format!("line range overflow '{s}'")))?;
            if start == 0 || end < start {
                return Err(CliParseError::Message(format!("invalid line range '{s}' (expected 1-based start <= end)")));
            }
            return Ok(Some(format!("L{start}-L{end}")));
        }
    }
    let single = s.trim_start_matches(['L', 'l']);
    if !single.is_empty() && single.bytes().all(|c| c.is_ascii_digit()) {
        let line = single.parse::<usize>().map_err(|_| CliParseError::Message(format!("line number overflow '{s}'")))?;
        if line == 0 { return Err(CliParseError::Message(format!("invalid line number '{s}' (expected >= 1)"))); }
        return Ok(Some(format!("L{line}")));
    }
    Ok(None)
}

fn apply_range_or_target_arg(
    raw: String,
    flag: &str,
    pending_range: &mut Option<String>,
    targets: &mut Vec<String>,
) -> Result<(), CliParseError> {
    if let Some(norm) = parse_cli_line_range(&raw)? {
        *pending_range = Some(norm);
        return Ok(());
    }
    let (base, sel) = split_target_selector(&raw);
    if !base.is_empty() && sel.is_some() {
        targets.push(raw);
        return Ok(());
    }
    Err(CliParseError::Message(format!(
        "invalid value '{raw}' for {flag} (expected e.g. 45:68, 45-68, 45..68, or file:45-68)"
    )))
}

pub fn parse_read_args(args: &[String]) -> Result<ReadOp, CliParseError> {
    let mut op = ReadOp {
        targets: Vec::new(),
        target_paths: Vec::new(),
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: true,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    };
    let mut explicit_deps: Option<bool> = None;
    let mut explicit_callers: Option<bool> = None;
    let mut pending_range: Option<String> = None;
    let mut glob_pat: Option<String> = None;
    let (mut i, mut past_dd) = (0, false);
    while i < args.len() {
        let arg = args[i].as_str();
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg {
                "--outline" => op.outline = true,
                "--outline-target" => op.outline_target = true,
                "--full" => op.full = true,
                "--files" | "--filesOnly" | "--files-only" | "--files=true" => {
                    return Err(CliParseError::Message(
                        "unknown option '--files' for 'read' (use 'aice find [pattern] [targets]' instead)".to_string(),
                    ));
                }
                "--compact" => op.compact = true,
                "--no-compact" => op.compact = false,
                "--no-types" => op.include_types = false,
                "--deps" => explicit_deps = Some(true),
                "--no-deps" => explicit_deps = Some(false),
                "--callers" => explicit_callers = Some(true),
                "--no-callers" => explicit_callers = Some(false),
                "--json" => op.json = true,
                "--stats" => op.stats = true,
                "-d" | "--depth" => op.depth = Some(parse_usize_opt(args, &mut i, "-d/--depth")?),
                "-C" | "--context" => op.context_lines = Some(parse_usize_opt(args, &mut i, "-C/--context")?),
                "--max-tokens" => op.max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                "-s" | "--symbol" => op.symbol = Some(parse_symbol_opt(args, &mut i, "-s/--symbol")?),
                "--search" => {
                    return Err(CliParseError::Message(
                        "unknown option '--search' for 'read' (use 'aice search <pattern> [targets]' instead)".to_string(),
                    ));
                }
                "--lines" | "--range" => {
                    let v = take_opt_val(args, &mut i, arg)?;
                    apply_range_or_target_arg(v, arg, &mut pending_range, &mut op.targets)?;
                }
                "--glob" => glob_pat = Some(take_opt_val(args, &mut i, "--glob")?),
                _ if arg.starts_with("--depth=") => op.depth = Some(parse_usize_opt(args, &mut i, "--depth")?),
                _ if arg.starts_with("--context=") => op.context_lines = Some(parse_usize_opt(args, &mut i, "--context")?),
                _ if arg.starts_with("--max-tokens=") => op.max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                _ if arg.starts_with("--symbol=") => op.symbol = Some(parse_symbol_opt(args, &mut i, "--symbol")?),
                _ if arg.starts_with("--glob=") => glob_pat = Some(take_opt_val(args, &mut i, "--glob")?),
                _ if arg.starts_with("--search=") => {
                    return Err(CliParseError::Message(
                        "unknown option '--search' for 'read' (use 'aice search <pattern> [targets]' instead)".to_string(),
                    ));
                }
                _ if arg.starts_with("--lines=") || arg.starts_with("--range=") => {
                    let flag = if arg.starts_with("--lines=") { "--lines" } else { "--range" };
                    let v = take_opt_val(args, &mut i, flag)?;
                    apply_range_or_target_arg(v, flag, &mut pending_range, &mut op.targets)?;
                }
                "--raw" => op.raw = true,
                "--ir" => op.ir = true,
                "--start" | "--end" | "--max-lines" | "--maxLines" | "--start-line" | "--end-line" => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'read' (use file:Lstart-Lend or --lines 1-80)"
                    )));
                }
                _ if arg.starts_with("--start=") || arg.starts_with("--end=") || arg.starts_with("--max-lines=") || arg.starts_with("--maxLines=") => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'read' (use file:Lstart-Lend or --lines 1-80)"
                    )));
                }
                "--no-outline" | "--noOutline" => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'read' (use --full to disable auto-outline)"
                    )));
                }
                _ => return Err(CliParseError::Message(format!("unknown option '{arg}' for 'read'"))),
            }
        } else {
            op.targets.push(arg.to_string());
        }
        i += 1;
    }
    if let Some(rng) = pending_range {
        for t in &mut op.targets {
            if split_target_selector(t).1.is_none() { *t = format!("{t}:{rng}"); }
        }
    }
    if let Some(g) = glob_pat {
        let trimmed = g.trim();
        if trimmed.is_empty() {
            return Err(CliParseError::Message("empty pattern for --glob".to_string()));
        }
        op.files_only = true;
        op.search = Some(trimmed.to_string());
    }
    if op.targets.is_empty() && !op.files_only {
        return Err(CliParseError::Message("read requires at least one <target>".to_string()));
    }
    op.include_deps = explicit_deps
        .unwrap_or_else(|| !op.outline && !op.outline_target && op.depth.is_some_and(|d| d > 0));
    op.include_callers = explicit_callers.unwrap_or(false);
    Ok(op)
}

pub(crate) fn run_read(mut op: ReadOp, cwd: &Path) -> i32 {
    for t in &mut op.targets {
        if !cwd.join(t.as_str()).exists() {
            let unq = unquote_target_spec(t);
            if unq != *t { *t = unq; }
        }
    }
    if op.files_only && op.targets.is_empty()
        && let Some(ref g) = op.search
        && let Some(prefix) = extract_glob_dir_prefix(g, cwd)
    {
        op.targets.push(prefix);
    }
    if !op.files_only
        && op.symbol.is_none()
        && op.search.is_none()
        && (normalize_dir_files_targets(&mut op.targets, cwd)
            || (!op.full
                && !op.raw
                && !op.outline
                && !op.outline_target
                && all_targets_are_bare_dirs(&op.targets, cwd)))
    {
        op.files_only = true;
    }
    let op_kind = if op.outline || (op.outline_target && !op.include_deps && !op.include_callers && op.targets.len() <= 1) {
        TelemetryOpKind::Outline
    } else if op.files_only || op.targets.len() > 1 || op.include_deps || op.include_callers {
        TelemetryOpKind::Context
    } else {
        TelemetryOpKind::Read
    };
    let label = op
        .targets
        .first()
        .or(op.search.as_ref())
        .cloned()
        .unwrap_or_else(|| "<read>".to_string());
    let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Cli);
    match authorize(req) {
        Ok(gov) => match DefaultPipelineExecutor.execute_read(gov) {
            Ok(res) => StdoutWriter::emit(meter_and_seal(res)),
            Err(e) => {
                let msg = e.to_string();
                eprintln!("{msg}");
                record_failure_for_cli(cwd, op_kind, OutputSurface::Cli, &label, &msg, None, false);
                1
            }
        },
        Err(e) => {
            let is_disabled = matches!(e, GovernanceError::Disabled);
            let msg = e.to_string();
            eprintln!("{msg}");
            record_failure_for_cli(cwd, op_kind, OutputSurface::Cli, &label, &msg, None, is_disabled);
            1
        }
    }
}
