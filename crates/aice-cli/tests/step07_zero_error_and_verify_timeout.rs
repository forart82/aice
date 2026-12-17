use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_s07_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").expect("cfg");
        Self(dir)
    }
    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("mkdir parent");
        }
        fs::write(p, body).expect("write");
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .output()
            .expect("run aice")
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mcp_call(ws: &Path, calls: &[&str]) -> Vec<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
        .arg("mcp")
        .current_dir(ws)
        .env("HOME", ws)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aice mcp");
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#
        )
        .unwrap();
        for c in calls {
            writeln!(stdin, "{c}").unwrap();
        }
    }
    let out = child.wait_with_output().expect("wait mcp");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let reader = BufReader::new(out.stdout.as_slice());
    reader.lines().map(|l| l.unwrap()).skip(1).collect()
}

#[test]
fn search_accepts_p_pattern_and_tolerates_partial_missing_multi_targets() {
    let ws = TempWs::new("search_p_partial");
    ws.write("crates/a/src/lib.rs", "pub fn list_entries() -> usize { 1 }\n");
    ws.write("crates/b/src/lib.rs", "pub fn account_balance() -> i64 { 0 }\n");

    // 1. `aice search -p <pattern> <dir>`
    let out = ws.run(&["search", "-p", "list_entries|account_balance", "crates/"]);
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("list_entries") && stdout.contains("account_balance"), "stdout={stdout}");

    // 2. Multi-target with one missing dir + one existing dir -> exit 0 + results + note
    let out2 = ws.run(&["search", "account_balance", "crates/missing_dir", "crates/b/src"]);
    assert_eq!(out2.status.code(), Some(0), "partial missing multi-target must succeed, stderr={}", String::from_utf8_lossy(&out2.stderr));
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(stdout2.contains("account_balance"), "stdout2={stdout2}");
    assert!(stderr2.contains("missing_dir"), "expected skipped note on stderr, got: {stderr2}");

    // 3. Hostile falsification: single missing target MUST still exit 1
    let bad1 = ws.run(&["search", "account_balance", "crates/nope"]);
    assert_eq!(bad1.status.code(), Some(1), "single missing target must still fail");

    // 4. Hostile falsification: ALL targets missing MUST still exit 1
    let bad2 = ws.run(&["search", "account_balance", "crates/nope1", "crates/nope2"]);
    assert_eq!(bad2.status.code(), Some(1), "all missing targets must still fail");
}

#[test]
fn find_accepts_ext_and_gnu_find_aliases() {
    let ws = TempWs::new("find_ext");
    ws.write("crates/a/src/lib.rs", "pub fn a() {}\n");
    ws.write("crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
    ws.write("crates/b/notes.txt", "hi\n");

    let out = ws.run(&["find", "crates", "--ext", "rs"]);
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("crates/a/src/lib.rs"), "stdout={s}");
    assert!(!s.contains("Cargo.toml") && !s.contains("notes.txt"), "must filter to .rs only: {s}");

    let out2 = ws.run(&["find", "crates", "-e", ".rs,toml", "-type", "f"]);
    assert_eq!(out2.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out2.stderr));
    let s2 = String::from_utf8_lossy(&out2.stdout);
    assert!(s2.contains("lib.rs") && s2.contains("Cargo.toml") && !s2.contains("notes.txt"), "s2={s2}");
}

#[test]
fn mcp_read_accepts_mode_pattern_and_rejects_bogus_keys() {
    let ws = TempWs::new("mcp_mode_pat");
    ws.write("src/lib.rs", "pub fn find_by_idempotency_key() -> bool { true }\n");
    ws.write("src/other.py", "def helper():\n    return 1\n");

    let res = mcp_call(
        &ws.0,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"find_by_idempotency_key"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*.rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"mode":"search","pattern":"find_by_idempotency_key"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"bogus_unknown_xyz":123}}}"#,
        ],
    );
    assert_eq!(res.len(), 4);
    assert!(res[0].contains("find_by_idempotency_key") && !res[0].contains("-32602"), "res[0]={}", res[0]);
    assert!(res[1].contains("src/lib.rs") && !res[1].contains("other.py") && !res[1].contains("-32602"), "res[1]={}", res[1]);
    // Hostile falsification: pruned legacy keys and unknown bogus key MUST return -32602
    assert!(res[2].contains("-32602"), "pruned mode/pattern keys must error -32602: {}", res[2]);
    assert!(res[3].contains("-32602"), "bogus key must still error -32602: {}", res[3]);
}

#[test]
fn verify_timeout_guard_kills_hung_child_and_returns_124() {
    let ws = TempWs::new("verify_timeout");
    let t0 = Instant::now();
    let out = ws.run(&["verify", "--timeout", "1", "python3 -c 'import time, sys; print(\"started\", flush=True); time.sleep(15)'"]);
    let elapsed = t0.elapsed();
    assert_eq!(
        out.status.code(),
        Some(124),
        "expected exit 124 on timeout, got {:?}, stdout={}, stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(elapsed.as_secs_f64() < 4.5, "timeout guard took too long: {elapsed:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("timed out"), "expected timeout banner in stdout: {stdout}");
    assert!(stdout.contains("started"), "expected partial captured stdout: {stdout}");
}

#[test]
fn search_accepts_attached_grep_context_and_clustered_flags() {
    let ws = TempWs::new("search_grep_flags");
    ws.write(
        "internal/model/tenant.go",
        "package model\n\ntype QuotaProfile struct {\n\tBurst int\n\tRate  int\n}\n",
    );

    // 1. Exact HO18 Claude CLI step 38 repro: attached `-A14`
    let out_a = ws.run(&["search", "type QuotaProfile", "-A14", "internal/model/tenant.go"]);
    assert_eq!(out_a.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out_a.stderr));
    let sa = String::from_utf8_lossy(&out_a.stdout);
    assert!(sa.contains("QuotaProfile") && sa.contains("Rate"), "sa={sa}");

    // 2. Attached `-B2`, `-C=1`, and clustered GNU grep flags `-rnE` / `-in`
    let out_b = ws.run(&["search", "-rnE", "-B2", "Burst|Rate", "internal/model/tenant.go"]);
    assert_eq!(out_b.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out_b.stderr));
    assert!(String::from_utf8_lossy(&out_b.stdout).contains("Burst"));

    let out_c = ws.run(&["search", "-in", "-C=1", "quotaprofile", "internal/model/tenant.go"]);
    assert_eq!(out_c.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out_c.stderr));
    assert!(String::from_utf8_lossy(&out_c.stdout).contains("QuotaProfile"));

    // 3. Hostile falsification: unknown bogus option MUST still fail!
    let bad = ws.run(&["search", "-Z99", "QuotaProfile", "internal/model/tenant.go"]);
    assert_ne!(bad.status.code(), Some(0), "unknown flag -Z99 must still fail");
}

#[test]
fn verify_idle_watchdog_allows_active_output_and_kills_silent_sleep() {
    let ws = TempWs::new("verify_idle_watchdog");

    // 1. Active stdout process emitting every 0.4s for ~2.4s under --timeout 1 MUST succeed (exit 0)
    let ok = ws.run(&[
        "verify",
        "--timeout",
        "1",
        "python3 -c 'import time\nfor i in range(6):\n print(f\"tick-{i}\", flush=True)\n time.sleep(0.4)\nprint(\"DONE_ACTIVE\", flush=True)'",
    ]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "active output every 0.4s must reset idle watchdog, stdout={}, stderr={}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );

    // 2. Hostile check: silent sleep under --timeout 1 MUST still die in ~1s with exit 124
    let t0 = Instant::now();
    let hung = ws.run(&[
        "verify",
        "--timeout",
        "1",
        "python3 -c 'import time; time.sleep(15)'",
    ]);
    let elapsed = t0.elapsed();
    assert_eq!(
        hung.status.code(),
        Some(124),
        "silent sleep must still exit 124, stdout={}, stderr={}",
        String::from_utf8_lossy(&hung.stdout),
        String::from_utf8_lossy(&hung.stderr)
    );
    assert!(elapsed.as_secs_f64() < 4.5, "silent sleep kill took too long: {elapsed:?}");
    assert!(
        String::from_utf8_lossy(&hung.stdout).contains("timed out"),
        "expected timeout banner in stdout"
    );
}

#[test]
fn verify_executes_env_prefixed_single_string_command_cleanly() {
    let ws = TempWs::new("verify_env_prefix");
    let out = ws.run(&[
        "verify",
        "--raw",
        "AICE_TEST_ENV=hello_env_ok python3 -c 'import os; print(os.environ[\"AICE_TEST_ENV\"])'",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "env-prefixed single-string verify command failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("hello_env_ok"),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
}
