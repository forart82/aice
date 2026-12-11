//! Opt-in `aice verify` compact test & build runner.
//!
//! Architectural invariant (`SPEC.md`): this is the SOLE module in `crates/*/src/**`
//! permitted to invoke `std::process::Command`, strictly opt-in via `aice verify`
//! and never reachable from `read`, `search`, `find`, `splice`, or `mcp`.

use std::path::Path;
use std::process::{Command, Stdio};

use aice_governance::find_project_root;
use aice_pipeline::{StdoutWriter, seal_verify_output};

use crate::cli::CliParseError;
use crate::verify_fmt::compact_verify_output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyOp {
    pub raw: bool,
    pub shell_cmd: Option<String>,
    pub argv: Vec<String>,
}

pub fn parse_verify_args(args: &[String]) -> Result<VerifyOp, CliParseError> {
    let mut raw = false;
    let mut shell_cmd = None;
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--" => {
                i += 1;
                break;
            }
            "--raw" => {
                raw = true;
                i += 1;
            }
            "-c" | "--command" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliParseError::Message("missing command string for -c/--command".into()))?;
                shell_cmd = Some(val.clone());
                i += 2;
                break;
            }
            _ => break,
        }
    }

    let argv: Vec<String> = args[i..].to_vec();
    if shell_cmd.is_none() && argv.is_empty() {
        return Err(CliParseError::Message(
            "verify requires a command (e.g. `aice verify cargo test` or `aice verify \"go vet ./... && go test ./...\"`)".into(),
        ));
    }
    Ok(VerifyOp { raw, shell_cmd, argv })
}

fn needs_shell_single_arg(arg: &str) -> bool {
    arg.contains(' ')
        || arg.contains('\t')
        || arg.contains("&&")
        || arg.contains("||")
        || arg.contains(';')
        || arg.contains('|')
        || arg.contains('>')
        || arg.contains('<')
        || arg.contains('$')
}

fn spawn_shell(cmd: &str, cwd: &Path) -> Result<std::process::Output, std::io::Error> {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", cmd])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
    }
    #[cfg(not(windows))]
    {
        Command::new("sh")
            .args(["-c", cmd])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
    }
}

pub fn run_verify(op: VerifyOp, cwd: &Path) -> i32 {
    let (cmd_label, output_res) = if let Some(ref sh_cmd) = op.shell_cmd {
        (sh_cmd.clone(), spawn_shell(sh_cmd, cwd))
    } else if op.argv.len() == 1 && needs_shell_single_arg(&op.argv[0]) {
        let sh_cmd = op.argv[0].clone();
        (sh_cmd.clone(), spawn_shell(&sh_cmd, cwd))
    } else {
        let prog = &op.argv[0];
        let rest = &op.argv[1..];
        let label = op.argv.join(" ");
        let res = Command::new(prog)
            .args(rest)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output();
        (label, res)
    };

    let output = match output_res {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: aice verify failed to spawn '{cmd_label}': {e}");
            return 127;
        }
    };

    let exit_code = output.status.code().unwrap_or(1);
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr_txt = String::from_utf8_lossy(&output.stderr);
    if !stderr_txt.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_txt);
    }

    let short_label: String = cmd_label.chars().take(60).collect();
    let compacted = compact_verify_output(&combined, exit_code, op.raw, &short_label);
    let root = find_project_root(cwd);
    let sealed = seal_verify_output(&root, &short_label, &combined, compacted, String::new(), exit_code);
    StdoutWriter::emit(sealed)
}
