//! Opt-in `aice verify` compact test & build runner.
//!
//! Architectural invariant (`SPEC.md`): this is the SOLE module in `crates/*/src/**`
//! permitted to invoke `std::process::Command`, strictly opt-in via `aice verify`
//! and never reachable from `read`, `search`, `find`, `splice`, or `mcp`.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use aice_governance::find_project_root;
use aice_pipeline::{StdoutWriter, seal_verify_output};

use crate::cli::CliParseError;
use crate::verify_fmt::compact_verify_output;

pub const DEFAULT_VERIFY_TIMEOUT_SECS: u64 = 60;
pub const MAX_VERIFY_WALL_SECS: u64 = 600;
const TIMEOUT_EXIT_CODE: i32 = 124;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogVerdict { Running, IdleTimedOut, WallCeilingTimedOut }

pub fn check_watchdog_deadline(
    elapsed_ms: u64,
    last_activity_ms: u64,
    idle_limit: Duration,
    wall_limit: Duration,
) -> WatchdogVerdict {
    if Duration::from_millis(elapsed_ms.saturating_sub(last_activity_ms)) >= idle_limit {
        WatchdogVerdict::IdleTimedOut
    } else if Duration::from_millis(elapsed_ms) >= wall_limit {
        WatchdogVerdict::WallCeilingTimedOut
    } else {
        WatchdogVerdict::Running
    }
}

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
    let (mut raw, mut timeout_secs, mut shell_cmd, mut i) = (false, None, None, 0);
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--" => { i += 1; break; }
            "--raw" => { raw = true; i += 1; }
            "--timeout" | "-t" => {
                let val = args.get(i + 1).ok_or_else(|| CliParseError::Message("missing seconds value for --timeout".into()))?;
                timeout_secs = Some(parse_timeout_val(val)?);
                i += 2;
            }
            _ if arg.starts_with("--timeout=") => {
                timeout_secs = Some(parse_timeout_val(&arg["--timeout=".len()..])?);
                i += 1;
            }
            "-c" | "--command" => {
                let val = args.get(i + 1).ok_or_else(|| CliParseError::Message("missing command string for -c/--command".into()))?;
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
    arg.contains([' ', '\t', ';', '|', '>', '<', '$']) || arg.contains("&&") || arg.contains("||")
}

fn starts_with_env_assignment(cmd: &str) -> bool {
    let Some(tok) = cmd.split_whitespace().next() else { return false };
    let Some((name, _)) = tok.split_once('=') else { return false };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_simple_shell_command(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() || t.starts_with("exec ") || starts_with_env_assignment(t) { return false; }
    let (bytes, mut i, mut in_sq, mut in_dq) = (t.as_bytes(), 0usize, false, false);
    while i < bytes.len() {
        let b = bytes[i];
        if in_sq {
            if b == b'\'' { in_sq = false; }
            i += 1;
            continue;
        }
        if in_dq {
            if b == b'\\' { i += 2; continue; }
            if b == b'"' { in_dq = false; }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_sq = true,
            b'"' => in_dq = true,
            b'\\' => { i += 2; continue; }
            b';' | b'|' | b'&' | b'(' | b')' | b'\n' | b'\r' => return false,
            _ => {}
        }
        i += 1;
    }
    !in_sq && !in_dq
}

fn build_shell_command(cmd: &str, cwd: &Path) -> Command {
    #[cfg(windows)]
    let (prog, args) = ("cmd", vec!["/C".to_string(), cmd.to_string()]);
    #[cfg(not(windows))]
    let (prog, args) = {
        let eff = if is_simple_shell_command(cmd) { format!("exec {}", cmd.trim()) } else { cmd.to_string() };
        ("sh", vec!["-c".to_string(), eff])
    };
    let mut c = Command::new(prog);
    c.args(&args).current_dir(cwd);
    c
}

fn effective_timeout(explicit: Option<u64>) -> Option<Duration> {
    let secs = explicit
        .or_else(|| std::env::var("AICE_VERIFY_TIMEOUT_SECS").ok().and_then(|v| v.trim().parse().ok()))
        .unwrap_or(DEFAULT_VERIFY_TIMEOUT_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

struct ExecResult {
    exit_code: i32,
    timeout_verdict: WatchdogVerdict,
    idle_secs: u64,
    wall_secs: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

type PipeCapture = (Arc<Mutex<Vec<u8>>>, thread::JoinHandle<()>);

fn elapsed_millis_u64(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    start: Instant,
    last_activity_ms: Arc<AtomicU64>,
) -> PipeCapture {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let shared = Arc::clone(&buf);
    let handle = thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    last_activity_ms.fetch_max(elapsed_millis_u64(start), Ordering::Relaxed);
                    if let Ok(mut guard) = shared.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        }
    });
    (buf, handle)
}

fn execute_command(mut cmd: Command, idle_timeout: Option<Duration>) -> Result<ExecResult, std::io::Error> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let last_activity_ms = Arc::new(AtomicU64::new(0));
    let out_pipe = child.stdout.take().map(|r| spawn_pipe_reader(r, start, Arc::clone(&last_activity_ms)));
    let err_pipe = child.stderr.take().map(|r| spawn_pipe_reader(r, start, Arc::clone(&last_activity_ms)));
    let wall_limit = idle_timeout.map(|d| Duration::from_secs(MAX_VERIFY_WALL_SECS.max(d.as_secs())));

    let mut timeout_verdict = WatchdogVerdict::Running;
    let exit_code = loop {
        match child.try_wait()? {
            Some(status) => break status.code().unwrap_or(1),
            None => {
                if let (Some(idle_lim), Some(wall_lim)) = (idle_timeout, wall_limit) {
                    let verdict = check_watchdog_deadline(
                        elapsed_millis_u64(start),
                        last_activity_ms.load(Ordering::Relaxed),
                        idle_lim,
                        wall_lim,
                    );
                    if verdict != WatchdogVerdict::Running {
                        timeout_verdict = verdict;
                        let _ = child.kill();
                        let _ = child.wait();
                        break TIMEOUT_EXIT_CODE;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let timed_out = timeout_verdict != WatchdogVerdict::Running;
    if timed_out {
        thread::sleep(Duration::from_millis(50));
    }
    let collect = |pipe: Option<PipeCapture>| -> Vec<u8> {
        let Some((buf, handle)) = pipe else { return Vec::new(); };
        if !timed_out { let _ = handle.join(); }
        buf.lock().map(|g| g.clone()).unwrap_or_default()
    };

    Ok(ExecResult {
        exit_code,
        timeout_verdict,
        idle_secs: idle_timeout.map_or(0, |d| d.as_secs()),
        wall_secs: wall_limit.map_or(0, |d| d.as_secs()),
        stdout: collect(out_pipe),
        stderr: collect(err_pipe),
    })
}

pub fn run_verify(op: VerifyOp, cwd: &Path) -> i32 {
    let (cmd_label, cmd) = if let Some(ref sh_cmd) = op.shell_cmd {
        (sh_cmd.clone(), build_shell_command(sh_cmd, cwd))
    } else if op.argv.len() == 1 && needs_shell_single_arg(&op.argv[0]) {
        (op.argv[0].clone(), build_shell_command(&op.argv[0], cwd))
    } else {
        let mut c = Command::new(&op.argv[0]);
        c.args(&op.argv[1..]).current_dir(cwd);
        (op.argv.join(" "), c)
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
        if !combined.is_empty() && !combined.ends_with('\n') { combined.push('\n'); }
        combined.push_str(&stderr_txt);
    }

    let short_label: String = cmd_label.chars().take(60).collect();
    let compacted = match res.timeout_verdict {
        WatchdogVerdict::Running => compact_verify_output(&combined, res.exit_code, op.raw, &short_label),
        verdict => {
            let mut msg = match verdict {
                WatchdogVerdict::WallCeilingTimedOut => format!("[aice verify: timed out after {}s max wall-clock ceiling]\n", res.wall_secs),
                _ => format!("[aice verify: timed out after {}s with no output — check for unclosed timers/handles or infinite loops]\n", res.idle_secs),
            };
            if !combined.trim().is_empty() {
                msg.push_str(&compact_verify_output(&combined, res.exit_code, op.raw, &short_label));
            }
            msg
        }
    };
    let root = find_project_root(cwd);
    let sealed = seal_verify_output(&root, &short_label, &combined, compacted, String::new(), res.exit_code);
    StdoutWriter::emit(sealed)
}
