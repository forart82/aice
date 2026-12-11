use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Tw(PathBuf);

impl Tw {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_step06_verify_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(&self.0)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run aice")
    }
}

impl Drop for Tw {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn verify_compacts_noisy_passing_cargo_and_go_and_preserves_warnings() {
    let tw = Tw::new();
    let py_script = r#"
for i in range(60):
    print(f"   Compiling crate_{i} v0.1.0 (/tmp/ws/c{i})")
print("warning: unused variable: `x`")
print("  --> src/lib.rs:14:9")
print("running 50 tests")
for i in range(50):
    print(f"test suite::case_{i} ... ok")
print("test result: ok. 50 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s")
"#;
    let out = tw.run(&["verify", "python3", "-c", py_script]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.len() < 800, "expected heavy compaction of 115 passing lines, got {}B:\n{stdout}", stdout.len());
    assert!(stdout.contains("50 passed"), "must keep pass count: {stdout}");
    assert!(stdout.contains("unused variable"), "must preserve compiler warnings even on pass: {stdout}");
    assert!(!stdout.contains("Compiling crate_10"), "must strip Compiling noise: {stdout}");
    assert!(!stdout.contains("case_25 ... ok"), "must strip individual passing test lines: {stdout}");
}

#[test]
fn verify_preserves_exact_nonzero_exit_code_and_100pct_failure_diagnostics() {
    let tw = Tw::new();
    // Simulate noisy Go race + build error (where rtk historically hid failures)
    let py_fail = r#"
import sys
for i in range(30):
    print(f"=== RUN   TestPass_{i}")
    print(f"--- PASS: TestPass_{i} (0.00s)")
print("=== RUN   TestConcurrentLease")
print("WARNING: DATA RACE")
print("Write at 0x00c0001234 by goroutine 9:")
print("  pkg/lease/coord.go:114 +0x88")
print("--- FAIL: TestConcurrentLease (0.02s)")
print("FAIL\tpkg/lease\t0.14s")
sys.exit(2)
"#;
    let out = tw.run(&["verify", "python3", "-c", py_fail]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "must preserve exact exit code 2");
    assert!(stdout.contains("WARNING: DATA RACE"), "must preserve DATA RACE: {stdout}");
    assert!(stdout.contains("pkg/lease/coord.go:114"), "must preserve exact file:line: {stdout}");
    assert!(stdout.contains("--- FAIL: TestConcurrentLease"), "must preserve failing test name: {stdout}");
    assert!(!stdout.contains("--- PASS: TestPass_15"), "must strip passing Go tests: {stdout}");
}

#[test]
fn verify_supports_shell_compound_raw_cap_and_hostile_edge_cases() {
    let tw = Tw::new();
    // 1. Compound shell string with &&
    let r_shell = tw.run(&["verify", "echo step_one && echo step_two"]);
    let s_shell = String::from_utf8_lossy(&r_shell.stdout);
    assert_eq!(r_shell.status.code(), Some(0));
    assert!(s_shell.contains("step_one") && s_shell.contains("step_two"), "s={s_shell}");

    // 2. --raw bypasses compaction verbatim
    let raw_py = "for i in range(40): print(f'   Compiling dep_{i} v0.1.0')";
    let r_raw = tw.run(&["verify", "--raw", "python3", "-c", raw_py]);
    let s_raw = String::from_utf8_lossy(&r_raw.stdout);
    assert_eq!(r_raw.status.code(), Some(0));
    assert!(s_raw.contains("Compiling dep_39"), "--raw must preserve verbatim output: {s_raw}");

    // 3. Huge 25KB compiler error dump caps cleanly <= 8,500B keeping root head + tail summary
    let huge_py = r#"
import sys
print("src/root_bug.cpp:12:5: error: invalid conversion from 'int' to 'const char*'")
for i in range(400):
    print(f"note: template instantiation candidate #{i} with long padding xxxxxxxxxxxxxxxxxxxxxxxxxxxxx")
print("FINAL SUMMARY: 1 error generated in src/root_bug.cpp")
sys.exit(1)
"#;
    let r_huge = tw.run(&["verify", "python3", "-c", huge_py]);
    let s_huge = String::from_utf8_lossy(&r_huge.stdout);
    assert_eq!(r_huge.status.code(), Some(1));
    assert!(s_huge.len() <= 8_500, "huge dump must cap <= 8500B, got {}", s_huge.len());
    assert!(s_huge.contains("src/root_bug.cpp:12:5: error:"), "must keep root head error: {s_huge}");
    assert!(s_huge.contains("FINAL SUMMARY: 1 error generated"), "must keep tail summary: {s_huge}");

    // 4. Nonexistent executable exits 127 cleanly
    let r_missing = tw.run(&["verify", "nonexistent_binary_xyz_99999"]);
    assert_eq!(r_missing.status.code(), Some(127));

    // 5. Missing command args fails cleanly; --help exits 0
    let r_empty = tw.run(&["verify"]);
    assert_ne!(r_empty.status.code(), Some(0));
    let r_help = tw.run(&["verify", "--help"]);
    assert_eq!(r_help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&r_help.stdout).contains("aice verify"));
}
