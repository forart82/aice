//! Opt-in `aice verify` compact test & build runner.
//!
//! Architectural invariant (`SPEC.md`): one of strictly two audited `std::process::Command`
//! boundaries (`cmd_verify.rs` opt-in runner and read-only `git_meta.rs`), never reachable
//! from `read`, `search`, `find`, `splice`, or `mcp`.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use aice_governance::{
    AdminAction, AdminOp, GovernanceError, OutputSurface, PipelineRequest, authorize_admin,
    load_config_checked,
};
use aice_pipeline::{PipelineResult, StdoutWriter, meter_and_seal};
use aice_telemetry::{RecordTelemetryErrorInput, record_error_event};

pub use crate::cmd_verify_args::{
    DEFAULT_VERIFY_TIMEOUT_SECS, MAX_VERIFY_WALL_SECS, VerifyOp, WatchdogVerdict,
    check_watchdog_deadline, parse_verify_args,
};
use crate::cmd_verify_args::{
    command_needs_bash, effective_timeout, is_simple_shell_command, needs_shell_single_arg,
};
pub use crate::cmd_verify_pipe::{
    BoundedPipeBuffer, MAX_PIPE_CAPTURE_BYTES, MAX_VERIFY_CAPTURE_BYTES,
};
use crate::cmd_verify_pipe::{PipeCapture, elapsed_millis_u64, spawn_pipe_reader, wait_pipes_bounded};
use crate::verify_fmt::compact_verify_output;

const TIMEOUT_EXIT_CODE: i32 = 124;

#[cfg(not(windows))]
fn has_bash_in_path() -> bool {
    std::env::var_os("PATH").is_some_and(|pv| {
        std::env::split_paths(&pv).any(|d| d.join("bash").is_file())
    })
}

fn build_shell_command(cmd: &str, cwd: &Path) -> Command {
    #[cfg(windows)]
    let (prog, args) = ("cmd", vec!["/C".to_string(), cmd.to_string()]);
    #[cfg(not(windows))]
    let (prog, args) = {
        let eff = if is_simple_shell_command(cmd) {
            format!("exec {}", cmd.trim())
        } else {
            cmd.to_string()
        };
        let shell = if command_needs_bash(cmd) && has_bash_in_path() {
            "bash"
        } else {
            "sh"
        };
        (shell, vec!["-c".to_string(), eff])
    };
    let mut c = Command::new(prog);
    c.args(&args).current_dir(cwd);
    c
}

struct ExecResult {
    exit_code: i32,
    timeout_verdict: WatchdogVerdict,
    idle_secs: u64,
    wall_secs: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    capture_dropped_bytes: u64,
}

fn terminate_child_process_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = child.id();
        if pgid > 0 {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{pgid}")])
                .stdin(Stdio::null())
                .output();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn execute_command(
    mut cmd: Command,
    idle_timeout: Option<Duration>,
) -> Result<ExecResult, std::io::Error> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let last_activity_ms = Arc::new(AtomicU64::new(0));
    let out_pipe = child
        .stdout
        .take()
        .map(|r| spawn_pipe_reader(r, start, Arc::clone(&last_activity_ms)));
    let err_pipe = child
        .stderr
        .take()
        .map(|r| spawn_pipe_reader(r, start, Arc::clone(&last_activity_ms)));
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
                        terminate_child_process_group(&mut child);
                        break TIMEOUT_EXIT_CODE;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    };

    wait_pipes_bounded(out_pipe.as_ref(), err_pipe.as_ref());
    let collect = |pipe: Option<PipeCapture>| -> (Vec<u8>, u64) {
        let Some(cap) = pipe else {
            return (Vec::new(), 0);
        };
        if cap.done.load(Ordering::Acquire) {
            let _ = cap.handle.join();
        }
        cap.buf
            .lock()
            .map(|g| (g.finalize(), g.dropped_bytes()))
            .unwrap_or_default()
    };
    let (stdout, out_dropped) = collect(out_pipe);
    let (stderr, err_dropped) = collect(err_pipe);

    Ok(ExecResult {
        exit_code,
        timeout_verdict,
        idle_secs: idle_timeout.map_or(0, |d| d.as_secs()),
        wall_secs: wall_limit.map_or(0, |d| d.as_secs()),
        stdout,
        stderr,
        capture_dropped_bytes: out_dropped.saturating_add(err_dropped),
    })
}

pub(crate) fn run_verify(op: VerifyOp, cwd: &Path) -> i32 {
    let gov_req = PipelineRequest::new(
        AdminOp { action: AdminAction::Verify },
        cwd.to_path_buf(),
        OutputSurface::Cli,
    );
    let gov = match authorize_admin(gov_req) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let root = gov.state().project_root();
    match load_config_checked(root) {
        Ok(cfg) if !cfg.enabled => {
            eprintln!("{}", GovernanceError::Disabled);
            return 1;
        }
        Ok(_) => {}
        Err(msg) => {
            eprintln!("error: {msg}");
            return 1;
        }
    }

    let (cmd_label, cmd) = if let Some(ref sh_cmd) = op.shell_cmd {
        (sh_cmd.clone(), build_shell_command(sh_cmd, cwd))
    } else if op.argv.len() == 1 && needs_shell_single_arg(&op.argv[0]) {
        (op.argv[0].clone(), build_shell_command(&op.argv[0], cwd))
    } else {
        let mut c = Command::new(&op.argv[0]);
        c.args(&op.argv[1..]).current_dir(cwd);
        (op.argv.join(" "), c)
    };

    let short_label: String = cmd_label.chars().take(60).collect();
    let res = match execute_command(cmd, effective_timeout(op.timeout_secs)) {
        Ok(r) => r,
        Err(e) => {
            let err_msg = format!("aice verify failed to spawn '{cmd_label}': {e}");
            eprintln!("error: {err_msg}");
            record_error_event(&RecordTelemetryErrorInput {
                target_path: None,
                project_root: Some(root),
                file_path: Some(&short_label),
                operation: "verify",
                surface: "cli",
                agent: None,
                error_message: &err_msg,
                wasted_input_tokens: None,
                explicit_telemetry_path: None,
            });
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

    let compacted = match res.timeout_verdict {
        WatchdogVerdict::Running => compact_verify_output(
            &combined,
            res.exit_code,
            op.raw,
            &short_label,
            res.capture_dropped_bytes,
        ),
        verdict => {
            let mut msg = match verdict {
                WatchdogVerdict::WallCeilingTimedOut => format!(
                    "[aice verify: timed out after {}s max wall-clock ceiling]\n",
                    res.wall_secs
                ),
                _ => format!(
                    "[aice verify: timed out after {}s with no output — check for unclosed timers/handles or infinite loops]\n",
                    res.idle_secs
                ),
            };
            if !combined.trim().is_empty() {
                msg.push_str(&compact_verify_output(
                    &combined,
                    res.exit_code,
                    op.raw,
                    &short_label,
                    res.capture_dropped_bytes,
                ));
            }
            msg
        }
    };
    let executed = PipelineResult::seal_verify_executed(
        gov.state(),
        short_label,
        combined,
        compacted,
        String::new(),
        res.exit_code,
    );
    StdoutWriter::emit(meter_and_seal(executed))
}
