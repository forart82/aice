use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use aice_governance::{
    GovernanceError, OperationTargets, OutputSurface, PipelineRequest, WriteOp, authorize,
    has_regex_selector_part, split_target_selector_in_dir,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineError, PipelineExecutor, StdoutWriter, has_write_targets,
    is_disallowed_write_selector, meter_and_seal, validate_raw_write_target,
    validate_write_op_selectors,
};
use aice_telemetry::{TelemetryOpKind, with_suppressed_telemetry};

use crate::{record_batch_error_only, record_write_failure};

use crate::cli::CliParseError;
use crate::cli_flags::take_opt_val;
use crate::cmd_write_quotes::{
    format_governance_err, format_pre_tx_err, normalize_quoted_heredoc_headers, unquote_target_spec,
};
use crate::cmd_write_targets::{
    consume_stdin_flag, empty_write_op, has_pending_manifest_target, is_batch_write_op,
    populate_stdin_payload, read_stdin_payload, resolve_manifest_files, should_consume_delete_arg,
    stage_flag_payload, stage_from_flag,
};

pub(crate) fn parse_write_args(args: &[String], cwd: &Path) -> Result<WriteOp, CliParseError> {
    parse_write_args_with_stdin_mode(args, cwd, std::io::stdin().is_terminal(), read_stdin_payload)
}

pub fn parse_write_args_with_stdin<F>(
    args: &[String],
    cwd: &Path,
    read_stdin: F,
) -> Result<WriteOp, CliParseError>
where
    F: FnMut() -> Result<String, CliParseError>,
{
    parse_write_args_with_stdin_mode(args, cwd, true, read_stdin)
}

pub fn parse_write_args_with_stdin_mode<F>(
    args: &[String],
    cwd: &Path,
    stdin_is_tty: bool,
    read_stdin: F,
) -> Result<WriteOp, CliParseError>
where
    F: FnMut() -> Result<String, CliParseError>,
{
    let mut op = empty_write_op();
    let (mut i, mut past_dd, mut stdin_consumed) = (0, false, false);
    let (mut edits_stdin, mut batch_stdin) = (false, false);

    while i < args.len() {
        let arg = args[i].as_str();
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg {
                "--dry-run" => op.dry_run = true,
                "--create" => op.create = true,
                "--overwrite" => op.overwrite = true,
                "--force" => op.force = true,
                "--in-place" | "--inPlace" | "--inPlace=true" => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'splice' (splice always edits files in place)"
                    )));
                }
                "--diff" => op.diff = true,
                "--json" => op.json = true,
                "--no-preserve-docs" => op.preserve_docs = false,
                "--stdin" => {
                    consume_stdin_flag(&mut stdin_consumed)?;
                    op.from_stdin = true;
                }
                "-f" | "--file" => {
                    op.path = Some(PathBuf::from(take_opt_val(args, &mut i, "-f/--file")?));
                }
                "-s" | "--symbol" => op.symbol = Some(take_opt_val(args, &mut i, "-s/--symbol")?),
                "-c" | "--code" => op.code = Some(take_opt_val(args, &mut i, "-c/--code")?),
                "-t" | "--template" | "-b" | "--body" => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'splice' (use -c/--code or piped stdin)"
                    )));
                }
                "--from" => {
                    let v = take_opt_val(args, &mut i, "--from")?;
                    stage_from_flag(v, &mut op, &mut stdin_consumed)?;
                }
                "--insert-after" => {
                    op.insert_after = Some(take_opt_val(args, &mut i, "--insert-after")?);
                }
                "--insert-before" => {
                    op.insert_before = Some(take_opt_val(args, &mut i, "--insert-before")?);
                }
                "--edits" => {
                    let v = take_opt_val(args, &mut i, "--edits")?;
                    stage_flag_payload(v, &mut op.edits, &mut edits_stdin, &mut stdin_consumed)?;
                }
                "--batch" => {
                    let v = take_opt_val(args, &mut i, "--batch")?;
                    stage_flag_payload(v, &mut op.batch, &mut batch_stdin, &mut stdin_consumed)?;
                }
                "-d" | "--delete" => {
                    if should_consume_delete_arg(args, i, op.path.is_some()) {
                        op.delete = Some(args[i + 1].clone());
                        i += 1;
                    } else {
                        op.delete = Some(String::new());
                    }
                }
                _ if arg.starts_with("--file=") => {
                    op.path = Some(PathBuf::from(take_opt_val(args, &mut i, "--file")?));
                }
                _ if arg.starts_with("--symbol=") => {
                    op.symbol = Some(take_opt_val(args, &mut i, "--symbol")?);
                }
                _ if arg.starts_with("--code=") => {
                    op.code = Some(take_opt_val(args, &mut i, "--code")?);
                }
                _ if arg.starts_with("--template=") || arg.starts_with("--body=") => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'splice' (use -c/--code or piped stdin)"
                    )));
                }
                _ if arg.starts_with("--from=") => {
                    let v = take_opt_val(args, &mut i, "--from")?;
                    stage_from_flag(v, &mut op, &mut stdin_consumed)?;
                }
                _ if arg.starts_with("--delete=") => {
                    op.delete = Some(take_opt_val(args, &mut i, "--delete")?);
                }
                _ if arg.starts_with("--insert-after=") => {
                    op.insert_after = Some(take_opt_val(args, &mut i, "--insert-after")?);
                }
                _ if arg.starts_with("--insert-before=") => {
                    op.insert_before = Some(take_opt_val(args, &mut i, "--insert-before")?);
                }
                _ if arg.starts_with("--edits=") => {
                    let v = take_opt_val(args, &mut i, "--edits")?;
                    stage_flag_payload(v, &mut op.edits, &mut edits_stdin, &mut stdin_consumed)?;
                }
                _ if arg.starts_with("--batch=") => {
                    let v = take_opt_val(args, &mut i, "--batch")?;
                    stage_flag_payload(v, &mut op.batch, &mut batch_stdin, &mut stdin_consumed)?;
                }
                _ if arg == "--manifest" || arg.starts_with("--manifest=") => {
                    return Err(CliParseError::Message(
                        "unsupported option '--manifest' for 'splice' (use piped heredoc `<<< old === new >>>` or MCP `aice_splice`)".into(),
                    ));
                }
                _ => return Err(CliParseError::Message(format!("unknown option '{arg}' for 'splice'"))),
            }
        } else if op.path.is_none() {
            op.path = Some(PathBuf::from(arg));
        } else if op.symbol.is_none() {
            op.symbol = Some(arg.to_string());
        } else {
            return Err(CliParseError::Message(format!(
                "unexpected argument '{arg}' for 'splice'"
            )));
        }
        i += 1;
    }

    populate_stdin_payload(&mut op, edits_stdin, batch_stdin, stdin_consumed, stdin_is_tty, read_stdin)?;

    if let Some(ref mut c) = op.code {
        *c = normalize_quoted_heredoc_headers(c);
    }
    if let Some(ref mut b) = op.batch {
        *b = normalize_quoted_heredoc_headers(b);
    }

    if let Some(raw_path) = op.path.as_ref().and_then(|p| p.to_str()).map(str::to_string) {
        let raw_path = if cwd.join(&raw_path).exists() {
            raw_path
        } else {
            let unq = unquote_target_spec(&raw_path);
            if unq != raw_path {
                op.path = Some(PathBuf::from(&unq));
            }
            unq
        };
        if !op.dry_run {
            validate_raw_write_target(&raw_path, cwd).map_err(CliParseError::Message)?;
        }
        if let (file, Some(sel)) = split_target_selector_in_dir(&raw_path, cwd) {
            let loc = if file.is_empty() { raw_path.as_str() } else { file };
            if !op.dry_run && (has_regex_selector_part(sel) || is_disallowed_write_selector(sel)) {
                return Err(CliParseError::Message(format_pre_tx_err(
                    loc,
                    &format!("regex selector '{sel}' is not supported for splice target '{raw_path}'"),
                )));
            }
            if let Some(existing) = &op.symbol
                && existing != sel
            {
                return Err(CliParseError::Message(format_pre_tx_err(
                    loc,
                    &format!("conflicting symbol '{existing}' and selector '{sel}' on target '{raw_path}'"),
                )));
            }
            op.path = Some(PathBuf::from(file));
            if op.symbol.is_none() {
                op.symbol = Some(sel.to_string());
            }
        }
    }
    if op.symbol.is_none()
        && let Some(del) = &op.delete
        && !del.is_empty()
    {
        op.symbol = Some(del.clone());
    } else if op.delete.as_deref() == Some("")
        && let Some(sym) = &op.symbol
    {
        op.delete = Some(sym.clone());
    }
    if !op.dry_run
        && let Some(ref sym) = op.symbol
        && (has_regex_selector_part(sym) || is_disallowed_write_selector(sym))
    {
        let loc = op.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<splice>".into());
        return Err(CliParseError::Message(format_pre_tx_err(
            &loc,
            &format!("regex selector '{sym}' is not supported for splice"),
        )));
    }
    if !has_pending_manifest_target(&op) {
        if !is_batch_write_op(&op) && !op.dry_run {
            validate_write_op_selectors(cwd, &op).map_err(CliParseError::Message)?;
        }
        if !has_write_targets(&op) {
            return Err(CliParseError::Message(format_pre_tx_err(
                "<splice>",
                "splice requires a target file, --batch, --edits, or heredoc --code targets",
            )));
        }
    }
    op.target_paths = op.path.iter().cloned().collect();
    Ok(op)
}

pub(crate) fn run_write(mut op: WriteOp, cwd: &Path) -> i32 {
    let op_kind = if op.create { TelemetryOpKind::Create } else { TelemetryOpKind::Splice };
    let label = op.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "<batch-splice>".to_string());
    let mut is_batch = is_batch_write_op(&op);
    if let Err(e) = resolve_manifest_files(&mut op, cwd) {
        let is_disabled = matches!(e, GovernanceError::Disabled);
        let msg = format_governance_err(&e, &label, cwd);
        eprintln!("{msg}");
        record_write_failure(cwd, op_kind, OutputSurface::Cli, &label, &msg, None, op.dry_run, is_batch, is_disabled);
        return 2;
    }
    is_batch |= is_batch_write_op(&op);
    if let Err(msg) = validate_write_op_selectors(cwd, &op) {
        let msg = format_pre_tx_err(&label, &msg);
        eprintln!("{msg}");
        record_write_failure(cwd, op_kind, OutputSurface::Cli, &label, &msg, None, op.dry_run, is_batch, false);
        return 2;
    }
    let wasted = {
        let payloads = op.inline_payloads();
        (!payloads.is_empty()).then(|| payloads.join("\n"))
    };
    let dry_run = op.dry_run;
    let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Cli);
    match authorize(req) {
        Ok(gov) => match DefaultPipelineExecutor.execute_write(gov) {
            Ok(res) => {
                let metered = if dry_run { with_suppressed_telemetry(|| meter_and_seal(res)) } else { meter_and_seal(res) };
                if !dry_run && metered.exit_code() != 0 && metered.summary().ledger_path.is_none() {
                    let msg = if metered.stderr_payload().is_empty() { metered.payload() } else { metered.stderr_payload() };
                    record_batch_error_only(cwd, op_kind, OutputSurface::Cli, &label, msg, wasted.as_deref());
                }
                StdoutWriter::emit(metered)
            }
            Err(e) => {
                let raw = match &e { PipelineError::Execution(m) => m.as_str() };
                let msg = format_pre_tx_err(&label, raw);
                eprintln!("{msg}");
                record_write_failure(cwd, op_kind, OutputSurface::Cli, &label, &msg, wasted.as_deref(), dry_run, is_batch, false);
                2
            }
        },
        Err(e) => {
            let is_disabled = matches!(e, GovernanceError::Disabled);
            let msg = format_governance_err(&e, &label, cwd);
            eprintln!("{msg}");
            record_write_failure(cwd, op_kind, OutputSurface::Cli, &label, &msg, wasted.as_deref(), dry_run, is_batch, is_disabled);
            2
        }
    }
}
