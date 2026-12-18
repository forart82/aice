use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    AdminAction, AdminOp, HookMode, OutputSurface, PipelineRequest, authorize_admin,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, PipelineResult, execute_hook_from_str,
    meter_and_seal, run_hook_from_str,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn make_temp_project(tag: &str, config_json: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_step23_r08_{tag}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp project");
    fs::write(dir.join("aice.config.json"), config_json).expect("write config");
    dir
}

fn aice_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_aice"))
}

#[test]
fn rule08_dedicated_admin_actions_seal_through_executed_to_metered_output() {
    let dir = make_temp_project("spine_api", r#"{"enabled":true}"#);

    let verify_gov = authorize_admin(PipelineRequest::new(
        AdminOp {
            action: AdminAction::Verify,
        },
        dir.clone(),
        OutputSurface::Cli,
    ))
    .expect("authorize verify");
    let verify_exec = PipelineResult::seal_verify_executed(
        verify_gov.state(),
        "echo ok".to_string(),
        "ok\n".to_string(),
        "PASS (echo ok)\n".to_string(),
        String::new(),
        0,
    );
    let verify_metered = meter_and_seal(verify_exec);
    assert_eq!(verify_metered.exit_code(), 0);
    assert_eq!(verify_metered.payload(), "PASS (echo ok)\n");
    assert!(verify_metered.summary().aice_chars > 0);

    // Negative gate: execute_admin rejects Verify and Doctor (must run via CLI entrypoints).
    let verify_gov2 = authorize_admin(PipelineRequest::new(
        AdminOp {
            action: AdminAction::Verify,
        },
        dir.clone(),
        OutputSurface::Cli,
    ))
    .expect("authorize verify2");
    assert!(DefaultPipelineExecutor.execute_admin(verify_gov2).is_err());

    let doctor_gov = authorize_admin(PipelineRequest::new(
        AdminOp {
            action: AdminAction::Doctor,
        },
        dir.clone(),
        OutputSurface::Cli,
    ))
    .expect("authorize doctor");
    let doctor_exec = PipelineResult::seal_doctor_executed(
        doctor_gov.state(),
        "{\"checks\":[]}\n".to_string(),
        String::new(),
        0,
    );
    let doctor_metered = meter_and_seal(doctor_exec);
    assert_eq!(doctor_metered.exit_code(), 0);
    assert_eq!(doctor_metered.payload(), "{\"checks\":[]}\n");

    let doctor_gov2 = authorize_admin(PipelineRequest::new(
        AdminOp {
            action: AdminAction::Doctor,
        },
        dir.clone(),
        OutputSurface::Cli,
    ))
    .expect("authorize doctor2");
    assert!(DefaultPipelineExecutor.execute_admin(doctor_gov2).is_err());

    // Negative gate: execute_hook_from_str rejects non-Hook AdminAction.
    let wrong_gov = authorize_admin(PipelineRequest::new(
        AdminOp {
            action: AdminAction::Doctor,
        },
        dir.clone(),
        OutputSurface::Cli,
    ))
    .expect("authorize wrong");
    assert!(execute_hook_from_str(wrong_gov, "{}").is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule08_hook_spine_byte_identical_json_output_and_exit_zero() {
    let dir = make_temp_project("hook_spine", r#"{"enabled":true}"#);
    fs::create_dir_all(dir.join("src")).expect("mkdir src");
    fs::write(dir.join("src/lib.rs"), "pub fn alpha() -> i32 { 42 }\n").expect("write lib.rs");

    let cases = [
        r#"{"tool_name":"Read","tool_input":{"file_path":"src/lib.rs"}}"#,
        r#"{"tool_name":"UnknownTool","tool_input":{}}"#,
        "",
    ];

    for payload in cases {
        let mut expected = run_hook_from_str(payload, &dir, HookMode::Active, Some("claude"));
        if !expected.ends_with('\n') {
            expected.push('\n');
        }

        // Direct spine API check
        let gov = authorize_admin(PipelineRequest::new(
            AdminOp {
                action: AdminAction::Hook {
                    mode: HookMode::Active,
                    agent: Some("claude".to_string()),
                },
            },
            dir.clone(),
            OutputSurface::Cli,
        ))
        .expect("authorize hook");
        let exec = execute_hook_from_str(gov, payload).expect("execute hook");
        let metered = meter_and_seal(exec);
        assert_eq!(metered.exit_code(), 0);
        assert_eq!(
            metered.payload().as_bytes(),
            expected.as_bytes(),
            "spine hook output must be byte-identical to run_hook_from_str + newline"
        );

        // Live CLI `aice agents hook` process check
        let mut child = Command::new(aice_bin())
            .args(["agents", "hook", "--agent", "claude"])
            .current_dir(&dir)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice agents hook");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(payload.as_bytes())
            .expect("write stdin");
        let out = child.wait_with_output().expect("wait hook");
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(
            out.stdout,
            expected.as_bytes(),
            "CLI `aice agents hook` stdout must be byte-identical to spine output"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rule08_verify_preserves_caps_exit_codes_disabled_gate_and_spill_file() {
    let dir = make_temp_project("verify_ok", r#"{"enabled":true}"#);
    let tmp_spill = dir.join("spill_tmp");
    fs::create_dir_all(&tmp_spill).expect("mkdir spill_tmp");

    // 1. Passing verify
    let ok = Command::new(aice_bin())
        .args(["verify", "--", "sh", "-c", "echo verify_pass_ok"])
        .current_dir(&dir)
        .env("AICE_TELEMETRY_SUPPRESS", "1")
        .output()
        .expect("run verify ok");
    assert_eq!(ok.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("verify_pass_ok"));

    // 2. Failing verify with large output -> preserves non-zero exit code & spill file
    let fail = Command::new(aice_bin())
        .args([
            "verify",
            "--",
            "sh",
            "-c",
            "i=0; while [ $i -lt 400 ]; do echo \"FAIL line $i: assertion mismatch padding 0123456789abcdef\"; i=$((i+1)); done; exit 7",
        ])
        .current_dir(&dir)
        .env("TMPDIR", &tmp_spill)
        .env("AICE_TELEMETRY_SUPPRESS", "1")
        .output()
        .expect("run verify fail");
    assert_eq!(fail.status.code(), Some(7));
    let fail_out = String::from_utf8_lossy(&fail.stdout);
    assert!(
        fail_out.contains("last-fail.log"),
        "overflow verify failure should reference spill file, got:\n{fail_out}"
    );

    // 3. Disabled project must fail with exit 1 before running command
    let disabled_dir = make_temp_project("verify_disabled", r#"{"enabled":false}"#);
    let marker = disabled_dir.join("should_not_exist.txt");
    let dis = Command::new(aice_bin())
        .args([
            "verify",
            "--",
            "sh",
            "-c",
            &format!("touch {}", marker.display()),
        ])
        .current_dir(&disabled_dir)
        .env("AICE_TELEMETRY_SUPPRESS", "1")
        .output()
        .expect("run verify disabled");
    assert_eq!(dis.status.code(), Some(1));
    assert!(
        !marker.exists(),
        "disabled project must not execute verify command"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&disabled_dir);
}

#[test]
fn rule08_doctor_runs_through_spine_and_renders_valid_json() {
    let dir = make_temp_project("doctor_spine", r#"{"enabled":true}"#);
    let out = Command::new(aice_bin())
        .args(["doctor", "--json"])
        .current_dir(&dir)
        .env("AICE_TELEMETRY_SUPPRESS", "1")
        .output()
        .expect("run doctor --json");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.trim_start().starts_with('{') && stdout.contains("\"checks\""),
        "doctor --json must emit valid JSON report, got:\n{stdout}"
    );
    let _ = fs::remove_dir_all(&dir);
}
