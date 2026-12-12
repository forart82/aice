//! Opt-in `aice verify` compact test & build runner.
//!
//! Architectural invariant (`SPEC.md`): this is the SOLE module in `crates/*/src/**`
//! permitted to invoke `std::process::Command`, strictly opt-in via `aice verify`
//! and never reachable from `read`, `search`, `find`, `splice`, or `mcp`.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use aice_governance::find_project_root;
use aice_pipeline::{StdoutWriter, seal_verify_output};

use crate::cli::CliParseError;
use crate::verify_fmt::compact_verify_output;

const DEFAULT_VERIFY_TIMEOUT_SECS: u64 = 60;
const TIMEOUT_EXIT_CODE: i32 = 124;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyOp {
    pub raw: bool,
    pub timeout_secs: Option<u64>,
    pub shell_cmd: Option<String>,
    pub argv: Vec<String>,
}

fn parse_timeout_val(val: &str) -> Result<u64, CliParseError> {
    val.trim()
        .parse::<u64>()
        .map_err(|_| CliParseError::Message(format!("invalid timeout seconds '{val}' for --timeout")))
}

pub fn parse_verify_args(args: &[String]) -> Result<VerifyOp, CliParseError> {
    let mut raw = false;
    let mut timeout_secs = None;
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
            "--timeout" | "-t" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliParseError::Message("missing seconds value for --timeout".into()))?;
                timeout_secs = Some(parse_timeout_val(val)?);
                i += 2;
            }
            _ if arg.starts_with("--timeout=") => {
                let val = &arg["--timeout=".len()..];
                timeout_secs = Some(parse_timeout_val(val)?);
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
    Ok(VerifyOp { raw, timeout_secs, shell_cmd, argv })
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

fn is_simple_shell_command(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() || t.starts_with("exec ") {
        return false;
    }
    let bytes = t.as_bytes();
    let (mut i, mut in_sq, mut in_dq) = (0usize, false, false);
    while i < bytes.len() {
        let b = bytes[i];
        if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
            i += 1;
            continue;
        }
        if in_dq {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_dq = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_sq = true,
            b'"' => in_dq = true,
            b'\\' => {
                i += 2;
                continue;
            }
            b';' | b'|' | b'&' | b'(' | b')' | b'\n' | b'\r' => return false,
            _ => {}
        }
        i += 1;
    }
    !in_sq && !in_dq
}

fn build_shell_command(cmd: &str, cwd: &Path) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]).current_dir(cwd);
        c
    }
    #[cfg(not(windows))]
    {
        let effective = if is_simple_shell_command(cmd) {
            format!("exec {}", cmd.trim())
        } else {
            cmd.to_string()
        };
        let mut c = Command::new("sh");
        c.args(["-c", &effective]).current_dir(cwd);
        c
    }
}

fn effective_timeout(explicit: Option<u64>) -> Option<Duration> {
    let secs = explicit
        .or_else(|| {
            std::env::var("AICE_VERIFY_TIMEOUT_SECS")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
        })
        .unwrap_or(DEFAULT_VERIFY_TIMEOUT_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

struct ExecResult {
    exit_code: i32,
    timed_out: bool,
    timeout_secs: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

type PipeCapture = (Arc<Mutex<Vec<u8>>>, thread::JoinHandle<()>);

fn spawn_pipe_reader<R: Read + Send + 'static>(mut reader: R) -> PipeCapture {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let shared = Arc::clone(&buf);
    let handle = thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = shared.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        }
    });
    (buf, handle)
}

fn execute_command(mut cmd: Command, timeout: Option<Duration>) -> Result<ExecResult, std::io::Error> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let out_pipe = child.stdout.take().map(spawn_pipe_reader);
    let err_pipe = child.stderr.take().map(spawn_pipe_reader);

    let start = Instant::now();
    let mut timed_out = false;
    let exit_code = loop {
        match child.try_wait()? {
            Some(status) => break status.code().unwrap_or(1),
            None => {
                if let Some(limit) = timeout
                    && start.elapsed() >= limit
                {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break TIMEOUT_EXIT_CODE;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    };

    if timed_out {
        thread::sleep(Duration::from_millis(50));
    }
    let collect = |pipe: Option<PipeCapture>| -> Vec<u8> {
        let Some((buf, handle)) = pipe else {
            return Vec::new();
        };
        if !timed_out {
            let _ = handle.join();
        }
        buf.lock().map(|g| g.clone()).unwrap_or_default()
    };

    Ok(ExecResult {
        exit_code,
        timed_out,
        timeout_secs: timeout.map_or(0, |d| d.as_secs()),
        stdout: collect(out_pipe),
        stderr: collect(err_pipe),
    })
}

pub fn run_verify(op: VerifyOp, cwd: &Path) -> i32 {
    let (cmd_label, cmd) = if let Some(ref sh_cmd) = op.shell_cmd {
        (sh_cmd.clone(), build_shell_command(sh_cmd, cwd))
    } else if op.argv.len() == 1 && needs_shell_single_arg(&op.argv[0]) {
        let sh_cmd = op.argv[0].clone();
        (sh_cmd.clone(), build_shell_command(&sh_cmd, cwd))
    } else {
        let prog = &op.argv[0];
        let rest = &op.argv[1..];
        let label = op.argv.join(" ");
        let mut c = Command::new(prog);
        c.args(rest).current_dir(cwd);
        (label, c)
    };

    let res = match execute_command(cmd, effective_timeout(op.timeout_secs)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: aice verify failed to spawn '{cmd_label}': {e}");
            return 127;
        }
    };

    let mut combined = String::from_utf8_lossy(&res.stdout).into_owned();
    let stderr_txt = String::from_utf8_lossy(&res.stderr);
    if !stderr_txt.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_txt);
    }

    let short_label: String = cmd_label.chars().take(60).collect();
    let compacted = if res.timed_out {
        let mut msg = format!(
            "[aice verify: timed out after {}s — check for unclosed timers/handles or infinite loops]\n",
            res.timeout_secs
        );
        if !combined.trim().is_empty() {
            msg.push_str(&compact_verify_output(&combined, res.exit_code, op.raw, &short_label));
        }
        msg
    } else {
        compact_verify_output(&combined, res.exit_code, op.raw, &short_label)
    };
    let root = find_project_root(cwd);
    let sealed = seal_verify_output(&root, &short_label, &combined, compacted, String::new(), res.exit_code);
    StdoutWriter::emit(sealed)
}
