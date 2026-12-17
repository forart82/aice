use std::path::Path;

use aice_governance::{
    AdminAction, AdminOp, AiceSurfaceMode, HookMode, OutputSurface, PipelineRequest,
    authorize_admin,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, StdoutWriter, meter_and_seal, run_agents_hook,
};

use crate::cli::CliParseError;
use crate::cli_flags::take_opt_val;
use crate::cmd_admin_parse::{
    parse_agents, parse_analyze, parse_benchmark, parse_gain, resolve_arg_path,
};

pub(crate) fn parse_admin_subcommand(
    cmd: &str,
    args: &[String],
    cwd: &Path,
) -> Result<AdminOp, CliParseError> {
    match cmd {
        "enable" => parse_enable(args, cwd),
        "disable" => parse_disable(args, cwd),
        "config" | "status" => parse_config(args, cwd),
        "agents" => parse_agents(args),
        "gain" | "gains" | "stats" | "telemetry" => parse_gain(args),
        "analyze" => parse_analyze(args, cwd),
        _ => parse_benchmark(args),
    }
}

fn parse_enable(args: &[String], cwd: &Path) -> Result<AdminOp, CliParseError> {
    let (mut dir, mut mode, mut force, mut create_claude_md, mut json) =
        (None, None, false, false, false);
    let (mut i, mut past_dd) = (0, false);
    while i < args.len() {
        let arg = args[i].as_str();
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && (arg == "--mode" || arg.starts_with("--mode=")) {
            let val = take_opt_val(args, &mut i, "--mode")?;
            let parsed = AiceSurfaceMode::parse(&val).ok_or_else(|| {
                CliParseError::Message(format!(
                    "invalid mode '{val}' for 'enable' (expected: cli, mcp, both)"
                ))
            })?;
            mode = Some(parsed);
        } else if !past_dd && arg.starts_with('-') {
            match arg {
                "-f" | "--force" => force = true,
                "--claude-md" => create_claude_md = true,
                "--json" => json = true,
                _ => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'enable'"
                    )));
                }
            }
        } else if dir.is_none() {
            dir = Some(resolve_arg_path(arg, cwd));
        } else {
            return Err(CliParseError::Message(format!(
                "unexpected argument '{arg}' for 'enable'"
            )));
        }
        i += 1;
    }
    Ok(AdminOp {
        action: AdminAction::Enable {
            dir: dir.unwrap_or_else(|| cwd.to_path_buf()),
            mode,
            force,
            create_claude_md,
            json,
        },
    })
}

fn parse_disable(args: &[String], cwd: &Path) -> Result<AdminOp, CliParseError> {
    let (mut dir, mut json, mut past_dd) = (None, false, false);
    for arg in args {
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg.as_str() {
                "--json" => json = true,
                _ => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'disable'"
                    )));
                }
            }
        } else if dir.is_none() {
            dir = Some(resolve_arg_path(arg, cwd));
        } else {
            return Err(CliParseError::Message(format!(
                "unexpected argument '{arg}' for 'disable'"
            )));
        }
    }
    Ok(AdminOp {
        action: AdminAction::Disable {
            dir: dir.unwrap_or_else(|| cwd.to_path_buf()),
            json,
        },
    })
}

fn parse_config(args: &[String], cwd: &Path) -> Result<AdminOp, CliParseError> {
    let (mut dir, mut json, mut past_dd) = (None, false, false);
    for arg in args {
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg.as_str() {
                "--json" => json = true,
                "--enable" => {
                    return Err(CliParseError::Message(
                        "unknown option '--enable' for 'config' (use 'aice enable' instead)".into(),
                    ));
                }
                "--disable" => {
                    return Err(CliParseError::Message(
                        "unknown option '--disable' for 'config' (use 'aice disable' instead)".into(),
                    ));
                }
                "-f" | "--force" => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'config' (use 'aice enable --force' instead)"
                    )));
                }
                _ => {
                    return Err(CliParseError::Message(format!(
                        "unknown option '{arg}' for 'config'"
                    )));
                }
            }
        } else if dir.is_none() {
            dir = Some(resolve_arg_path(arg, cwd));
        } else {
            return Err(CliParseError::Message(format!(
                "unexpected argument '{arg}' for 'config'"
            )));
        }
    }
    Ok(AdminOp {
        action: AdminAction::Config {
            dir: dir.unwrap_or_else(|| cwd.to_path_buf()),
            json,
        },
    })
}

pub(crate) fn run_version(cwd: &Path) -> i32 {
    run_admin(
        AdminOp {
            action: AdminAction::Version,
        },
        cwd,
    )
}

pub(crate) fn run_help(topic: Option<&str>, cwd: &Path) -> i32 {
    let action = match topic {
        Some(cmd) => AdminAction::HelpTopic(cmd.to_string()),
        None => AdminAction::Help,
    };
    run_admin(AdminOp { action }, cwd)
}

pub(crate) fn run_admin(op: AdminOp, cwd: &Path) -> i32 {
    if let AdminAction::Agents { action, agent, hook, .. } = &op.action
        && action == "hook"
    {
        return run_agents_hook(cwd, hook.unwrap_or(HookMode::Active), agent.as_deref());
    }
    let req = PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Cli);
    match authorize_admin(req) {
        Ok(gov) => match DefaultPipelineExecutor.execute_admin(gov) {
            Ok(res) => StdoutWriter::emit(meter_and_seal(res)),
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
