use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("aice_step27_cli_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("mkdir");
    d
}

fn aice_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_aice"))
}

#[test]
fn cli_emits_version_and_read_flags_and_gain_analyze_share_problem_counts() {
    let repo = temp_dir("repo");
    let tel = temp_dir("tel");
    let tr = temp_dir("tr");
    fs::write(repo.join("aice.config.json"), r#"{"enabled": true}"#).unwrap();
    fs::write(repo.join("sample.rs"), "pub fn alpha() -> usize {\n    42\n}\n").unwrap();

    let read_out = Command::new(aice_bin())
        .current_dir(&repo)
        .env("AICE_TELEMETRY_DIR", &tel)
        .env("AICE_TRANSCRIPTS_DIR", &tr)
        .args(["read", "sample.rs:L1-L3"])
        .output()
        .expect("run aice read");
    assert!(read_out.status.success(), "stderr: {}", String::from_utf8_lossy(&read_out.stderr));

    let gains_raw = fs::read_to_string(tel.join("gains.jsonl")).expect("gains.jsonl created");
    let first_line = gains_raw.lines().find(|l| !l.trim().is_empty()).expect("gain row");
    let parsed = parse_json(first_line).expect("valid gain jsonl");
    let obj = parsed.as_object().expect("object");
    assert_eq!(obj.get("v").and_then(JsonValue::as_str), Some(env!("CARGO_PKG_VERSION")));
    let fl = obj.get("fl").and_then(JsonValue::as_array).expect("fl emitted on read");
    assert!(fl.iter().any(|x| x.as_str() == Some("sel:lines")), "expected sel:lines in {fl:?}");

    // Seed an error row with aiceVersion and confirm gain --json + analyze --json agree 1:1
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let err_line = format!(
        r#"{{"timestamp":{now_ms},"projectRoot":"{}","projectName":"{}","filePath":"sample.rs","operation":"splice","surface":"cli","agent":"cli","aiceVersion":"{}","wastedInputTokens":180,"errorMessage":"Hunk search block did not match target scope."}}"#,
        repo.display(),
        repo.file_name().unwrap().to_string_lossy(),
        env!("CARGO_PKG_VERSION")
    );
    fs::write(tel.join("errors.jsonl"), format!("{err_line}\n")).unwrap();

    let gain_out = Command::new(aice_bin())
        .current_dir(&repo)
        .env("AICE_TELEMETRY_DIR", &tel)
        .env("AICE_TRANSCRIPTS_DIR", &tr)
        .args(["gain", "--json"])
        .output()
        .expect("run aice gain --json");
    assert!(gain_out.status.success());
    let g_val = parse_json(&String::from_utf8_lossy(&gain_out.stdout)).expect("gain json");
    let g_open = g_val
        .as_object()
        .unwrap()
        .get("problemCounts")
        .unwrap()
        .as_object()
        .unwrap()
        .get("open")
        .unwrap()
        .as_u64()
        .unwrap();
    assert_eq!(g_open, 1);

    let analyze_out = Command::new(aice_bin())
        .current_dir(&repo)
        .env("AICE_TELEMETRY_DIR", &tel)
        .env("AICE_TRANSCRIPTS_DIR", &tr)
        .args(["analyze", "--project", repo.to_str().unwrap(), "--json"])
        .output()
        .expect("run aice analyze --json");
    assert!(analyze_out.status.success());
    let a_val = parse_json(&String::from_utf8_lossy(&analyze_out.stdout)).expect("analyze json");
    let a_open = a_val
        .as_object()
        .unwrap()
        .get("problemCounts")
        .unwrap()
        .as_object()
        .unwrap()
        .get("open")
        .unwrap()
        .as_u64()
        .unwrap();
    assert_eq!(a_open, g_open);

    // Doctor reports problems_state status cleanly
    let doc_out = Command::new(aice_bin())
        .current_dir(&repo)
        .env("AICE_TELEMETRY_DIR", &tel)
        .env("AICE_TRANSCRIPTS_DIR", &tr)
        .args(["doctor"])
        .output()
        .expect("run aice doctor");
    assert!(String::from_utf8_lossy(&doc_out.stdout).contains("problems_state="));

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&tel);
    let _ = fs::remove_dir_all(&tr);
}
