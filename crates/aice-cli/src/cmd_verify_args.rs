use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::cli::CliParseError;

pub const DEFAULT_VERIFY_TIMEOUT_SECS: u64 = 60;
pub const MAX_VERIFY_WALL_SECS: u64 = 600;
const PIPE_DRAIN_DEADLINE: Duration = Duration::from_millis(150);

const POSIX_SHELL_BUILTINS: &[&str] = &[
    "cd", "export", ".", "source", "unset", "set", "alias", "unalias", "eval", "readonly",
    "local", "shift", "trap", "umask", "ulimit", "wait", "jobs", "bg", "fg", "command",
    "builtin", "type", "hash", "declare", "typeset", "shopt",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogVerdict {
    Running,
    IdleTimedOut,
    WallCeilingTimedOut,
}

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
            "--" => {
                i += 1;
                break;
            }
            "--raw" => {
                raw = true;
                i += 1;
            }
            "--timeout" | "-t" => {
                let val = args.get(i + 1).ok_or_else(|| {
                    CliParseError::Message("missing seconds value for --timeout".into())
                })?;
                timeout_secs = Some(parse_timeout_val(val)?);
                i += 2;
            }
            _ if arg.starts_with("--timeout=") => {
                timeout_secs = Some(parse_timeout_val(&arg["--timeout=".len()..])?);
                i += 1;
            }
            "-c" | "--command" if shell_cmd.is_none() => {
                let val = args.get(i + 1).ok_or_else(|| {
                    CliParseError::Message("missing command string for -c/--command".into())
                })?;
                shell_cmd = Some(val.clone());
                i += 2;
            }
            _ if shell_cmd.is_some() => {
                return Err(CliParseError::Message(format!(
                    "unexpected argument '{arg}' after -c/--command"
                )));
            }
            _ => break,
        }
    }
    let argv: Vec<String> = if shell_cmd.is_some() {
        Vec::new()
    } else {
        args[i..].to_vec()
    };
    if shell_cmd.is_none() && argv.is_empty() {
        return Err(CliParseError::Message(
            "verify requires a command (e.g. `aice verify cargo test` or `aice verify \"go vet ./... && go test ./...\"`)"
                .into(),
        ));
    }
    Ok(VerifyOp {
        raw,
        timeout_secs,
        shell_cmd,
        argv,
    })
}

pub(crate) fn command_needs_bash(cmd: &str) -> bool {
    let mut seg_start = 0usize;
    let bytes = cmd.as_bytes();
    let (mut in_sq, mut in_dq, mut i) = (false, false, 0usize);
    let check_seg = |seg: &str| -> bool {
        for tok in seg.split_whitespace() {
            if let Some((k, _)) = tok.split_once('=')
                && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            return matches!(tok, "source" | "declare" | "typeset" | "shopt");
        }
        false
    };
    while i < bytes.len() {
        let b = bytes[i];
        if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
        } else if in_dq {
            if b == b'\\' {
                i += 1;
            } else if b == b'"' {
                in_dq = false;
            }
        } else if b == b'\'' {
            in_sq = true;
        } else if b == b'"' {
            in_dq = true;
        } else if b == b'\\' {
            i += 1;
        } else if matches!(b, b';' | b'|' | b'&' | b'\n' | b'\r') {
            if check_seg(&cmd[seg_start..i]) {
                return true;
            }
            seg_start = i + 1;
        }
        i += 1;
    }
    check_seg(&cmd[seg_start..])
}

pub(crate) fn needs_shell_single_arg(arg: &str) -> bool {
    arg.contains([' ', '\t', ';', '|', '>', '<', '$'])
        || arg.contains("&&")
        || arg.contains("||")
}

fn starts_with_env_assignment(cmd: &str) -> bool {
    let Some(tok) = cmd.split_whitespace().next() else {
        return false;
    };
    let Some((name, _)) = tok.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn is_simple_shell_command(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() || t.starts_with("exec ") || starts_with_env_assignment(t) {
        return false;
    }
    let first_tok = t.split_whitespace().next().unwrap_or("");
    if POSIX_SHELL_BUILTINS.contains(&first_tok) {
        return false;
    }
    let (bytes, mut i, mut in_sq, mut in_dq) = (t.as_bytes(), 0usize, false, false);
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

pub(crate) fn effective_timeout(explicit: Option<u64>) -> Option<Duration> {
    let secs = explicit
        .or_else(|| {
            std::env::var("AICE_VERIFY_TIMEOUT_SECS")
                .ok()
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(DEFAULT_VERIFY_TIMEOUT_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

pub(crate) struct PipeCapture {
    pub buf: Arc<Mutex<Vec<u8>>>,
    pub done: Arc<AtomicBool>,
    pub handle: thread::JoinHandle<()>,
}

struct DoneOnDrop(Arc<AtomicBool>);
impl Drop for DoneOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(crate) fn elapsed_millis_u64(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u64::MAX as u128) as u64
}

pub(crate) fn spawn_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    start: Instant,
    last_activity_ms: Arc<AtomicU64>,
) -> PipeCapture {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let done = Arc::new(AtomicBool::new(false));
    let shared = Arc::clone(&buf);
    let done_flag = Arc::clone(&done);
    let handle = thread::spawn(move || {
        let _guard = DoneOnDrop(done_flag);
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
    PipeCapture { buf, done, handle }
}

pub(crate) fn wait_pipes_bounded(out_pipe: Option<&PipeCapture>, err_pipe: Option<&PipeCapture>) {
    let deadline = Instant::now() + PIPE_DRAIN_DEADLINE;
    while Instant::now() < deadline {
        let out_done = out_pipe.is_none_or(|p| p.done.load(Ordering::Acquire));
        let err_done = err_pipe.is_none_or(|p| p.done.load(Ordering::Acquire));
        if out_done && err_done {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
}
