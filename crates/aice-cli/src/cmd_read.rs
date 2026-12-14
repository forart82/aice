use std::path::Path;

use aice_governance::{
    GovernanceError, OutputSurface, PipelineRequest, ReadOp, authorize, split_target_selector,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, StdoutWriter, meter_and_seal, record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::cli::CliParseError;
use crate::cmd_write_quotes::unquote_target_spec;

fn take_opt_val(args: &[String], i: &mut usize, flag: &str) -> Result<String, CliParseError> {
    if let Some((_, val)) = args[*i].split_once('=') {
        return Ok(val.to_string());
    }
    let next = args
        .get(*i + 1)
        .ok_or_else(|| CliParseError::Message(format!("missing value for {flag}")))?;
    *i += 1;
    Ok(next.clone())
}

fn parse_usize_opt(args: &[String], i: &mut usize, flag: &str) -> Result<usize, CliParseError> {
    let raw = take_opt_val(args, i, flag)?;
    raw.parse::<usize>()
        .map_err(|_| CliParseError::Message(format!("invalid integer '{raw}' for {flag}")))
}

fn parse_pos_line_opt(args: &[String], i: &mut usize, flag: &str) -> Result<usize, CliParseError> {
    let n = parse_usize_opt(args, i, flag)?;
    if n == 0 {
        return Err(CliParseError::Message(format!("invalid line number '0' for {flag} (expected >= 1)")));
    }
    Ok(n)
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
        ir: false,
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
    let (mut start_line, mut end_line): (Option<usize>, Option<usize>) = (None, None);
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
                "--files" => op.files_only = true,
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
                "-s" => {
                    let v = take_opt_val(args, &mut i, "-s/--symbol")?;
                    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
                        let n = v.parse::<usize>().map_err(|_| CliParseError::Message(format!("line number overflow '{v}' for -s")))?;
                        if n == 0 { return Err(CliParseError::Message("invalid start line '0' for -s (expected >= 1)".into())); }
                        start_line = Some(n);
                    } else {
                        op.symbol = Some(v);
                    }
                }
                "--symbol" => op.symbol = Some(take_opt_val(args, &mut i, "--symbol")?),
                "--start" | "--start-line" | "--startLine" => start_line = Some(parse_pos_line_opt(args, &mut i, arg)?),
                "-e" | "--end" | "--end-line" | "--endLine" => end_line = Some(parse_pos_line_opt(args, &mut i, arg)?),
                "--search" => op.search = Some(take_opt_val(args, &mut i, "--search")?),
                "-l" | "--lines" | "-r" | "--range" => {
                    let v = take_opt_val(args, &mut i, arg)?;
                    apply_range_or_target_arg(v, arg, &mut pending_range, &mut op.targets)?;
                }
                _ if arg.starts_with("--depth=") => op.depth = Some(parse_usize_opt(args, &mut i, "--depth")?),
                _ if arg.starts_with("--context=") => op.context_lines = Some(parse_usize_opt(args, &mut i, "--context")?),
                _ if arg.starts_with("--max-tokens=") => op.max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                _ if arg.starts_with("--symbol=") => op.symbol = Some(take_opt_val(args, &mut i, "--symbol")?),
                _ if arg.starts_with("--start=") || arg.starts_with("--start-line=") || arg.starts_with("--startLine=") => {
                    start_line = Some(parse_pos_line_opt(args, &mut i, "--start")?);
                }
                _ if arg.starts_with("--end=") || arg.starts_with("--end-line=") || arg.starts_with("--endLine=") || arg.starts_with("-e=") => {
                    end_line = Some(parse_pos_line_opt(args, &mut i, "--end")?);
                }
                _ if arg.starts_with("--search=") => op.search = Some(take_opt_val(args, &mut i, "--search")?),
                _ if arg.starts_with("--lines=") || arg.starts_with("--range=") => {
                    let flag = if arg.starts_with("--lines=") { "--lines" } else { "--range" };
                    let v = take_opt_val(args, &mut i, flag)?;
                    apply_range_or_target_arg(v, flag, &mut pending_range, &mut op.targets)?;
                }
                "--raw" => op.raw = true,
                "--ir" => op.ir = true,
                _ => return Err(CliParseError::Message(format!("unknown option '{arg}' for 'read'"))),
            }
        } else {
            op.targets.push(arg.to_string());
        }
        i += 1;
    }
    if op.symbol.is_some() && (start_line.is_some() || end_line.is_some()) {
        return Err(CliParseError::Message("cannot combine --symbol with --start/-e/--end".into()));
    }
    if pending_range.is_some() && (start_line.is_some() || end_line.is_some()) {
        return Err(CliParseError::Message("cannot combine --lines/--range with --start/-e/--end".into()));
    }
    match (start_line, end_line) {
        (Some(s), Some(e)) if e < s => return Err(CliParseError::Message(format!("invalid line range: start {s} > end {e}"))),
        (Some(s), Some(e)) => pending_range = Some(format!("L{s}-L{e}")),
        (Some(s), None) => pending_range = Some(format!("L{s}")),
        (None, Some(e)) => pending_range = Some(format!("L1-L{e}")),
        (None, None) => {}
    }
    if let Some(rng) = pending_range {
        for t in &mut op.targets {
            if split_target_selector(t).1.is_none() { *t = format!("{t}:{rng}"); }
        }
    }
    if op.targets.is_empty() && !op.files_only && op.search.is_none() {
        return Err(CliParseError::Message("read requires at least one <target>".to_string()));
    }
    op.include_deps = explicit_deps
        .unwrap_or_else(|| !op.outline && !op.outline_target && op.depth.is_some_and(|d| d > 0));
    op.include_callers = explicit_callers.unwrap_or(false);
    Ok(op)
}

fn extract_files_only_filter(op: &mut ReadOp, cwd: &Path) {
    if !op.files_only || op.search.is_some() || op.targets.is_empty() {
        return;
    }
    if op.targets.len() >= 2 {
        let first_exists = cwd.join(&op.targets[0]).exists();
        let second = &op.targets[1];
        if first_exists && !second.contains("..") && !Path::new(second).is_absolute() && !cwd.join(second).exists() {
            op.search = Some(op.targets.remove(1));
            return;
        }
    }
    if op.targets.len() == 1 {
        let raw = op.targets[0].clone();
        if raw.contains("..") || Path::new(&raw).is_absolute() || cwd.join(&raw).exists() {
            return;
        }
        if !raw.contains('/') && !raw.contains('\\') {
            op.targets.clear();
            op.search = Some(raw);
        } else if has_glob_magic(&raw)
            && let Some(prefix) = existing_glob_prefix(&raw, cwd)
        {
            op.targets.clear();
            if prefix != "." {
                op.targets.push(prefix);
            }
            op.search = Some(raw);
        }
    }
}

fn has_glob_magic(s: &str) -> bool {
    s.contains('*') || s.contains('?') || s.contains('[')
}

fn existing_glob_prefix(raw: &str, cwd: &Path) -> Option<String> {
    let norm = raw.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').take_while(|s| !has_glob_magic(s)).collect();
    if parts.is_empty() { return Some(".".to_string()); }
    let candidate = parts.join("/");
    cwd.join(&candidate).is_dir().then_some(candidate)
}

pub fn run_read(mut op: ReadOp, cwd: &Path) -> i32 {
    for t in &mut op.targets {
        if !cwd.join(t.as_str()).exists() {
            let unq = unquote_target_spec(t);
            if unq != *t { *t = unq; }
        }
    }
    extract_files_only_filter(&mut op, cwd);
    let op_kind = if op.outline || (op.outline_target && !op.include_deps && !op.include_callers && op.targets.len() <= 1) {
        TelemetryOpKind::Outline
    } else if op.files_only || op.search.is_some() || op.targets.len() > 1 || op.include_deps || op.include_callers {
        TelemetryOpKind::Context
    } else {
        TelemetryOpKind::Read
    };
    let label = op.targets.first().cloned().unwrap_or_else(|| "<read>".to_string());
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
