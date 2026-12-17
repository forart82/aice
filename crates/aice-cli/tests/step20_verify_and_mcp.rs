use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Tw {
    dir: PathBuf,
    tmpdir: PathBuf,
}

impl Tw {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("aice_step20_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("ws");
        let tmpdir = base.join("tmp");
        fs::create_dir_all(&dir).expect("mkdir ws");
        fs::create_dir_all(&tmpdir).expect("mkdir tmpdir");
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").expect("write config");
        Self { dir, tmpdir }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(p, body).expect("write fixture");
    }

    fn run_verify(&self, args: &[&str], custom_tmp: Option<&Path>) -> Output {
        let tmp = custom_tmp.unwrap_or(&self.tmpdir);
        Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(&self.dir)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .env("TMPDIR", tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run aice verify")
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.dir)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().expect("stdin");
            writeln!(
                stdin,
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"step20","version":"1"}}}}}}"#
            )
            .expect("write init");
            for req in reqs {
                writeln!(stdin, "{req}").expect("write req");
            }
        }
        let out = child.wait_with_output().expect("wait mcp");
        assert_eq!(out.status.code(), Some(0), "mcp stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.trim_start().starts_with('{'))
            .map(|l| parse_json(l).expect("valid json rpc response"))
            .skip(1)
            .collect()
    }
}

impl Drop for Tw {
    fn drop(&mut self) {
        if let Some(root) = self.dir.parent() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&self.tmpdir, fs::Permissions::from_mode(0o700));
            }
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn rpc_err(msg: &JsonValue) -> (i64, String) {
    let err = msg
        .as_object()
        .and_then(|o| o.get("error"))
        .and_then(JsonValue::as_object)
        .unwrap_or_else(|| panic!("expected JSON-RPC error, got: {}", msg.to_compact_string()));
    let code = err.get("code").and_then(JsonValue::as_i64).expect("error.code");
    let message = err.get("message").and_then(JsonValue::as_str).expect("error.message").to_string();
    (code, message)
}

fn resp_text(msg: &JsonValue) -> String {
    msg.as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|a| a.first())
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string()
}

fn extract_spill_path(stdout: &str) -> PathBuf {
    let marker = "full log: ";
    let idx = stdout.find(marker).unwrap_or_else(|| panic!("missing '{marker}' in:\n{stdout}"));
    let rest = &stdout[idx + marker.len()..];
    let end = rest.find(" or re-run").unwrap_or_else(|| panic!("missing ' or re-run' in:\n{stdout}"));
    PathBuf::from(rest[..end].trim())
}

#[test]
fn verify_tier1_strips_compiler_echoes_and_multi_framework_passing_noise_losslessly() {
    let tw = Tw::new("tier1");
    let py = r#"
import sys
print("g++ -O2 -Wall -Werror -c src/core.cpp -o build/core.o")
print("gcc -c src/util.c -o build/util.o")
print("clang++ -std=c++20 -c src/net.cpp -o build/net.o")
print("cc -O2 -c src/hash.c -o build/hash.o")
print("javac -d out src/Main.java")
print("rustc --crate-name demo src/lib.rs")
print("   Compiling demo v0.1.0 (/tmp/demo)")
print("running 40 tests")
print("Doc-tests demo")
print("test suite::test_error_handling ... ok")
for i in range(40):
    print(f"test suite::test_ok_{i} ... ok")
print("test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
print("test_alpha (tests.test_math.TestMath) ... ok")
print("test_beta (tests.test_math.TestMath) ... skipped 'slow'")
print("...............................................................  63 / 63 (100%)")
print("...F...E...  11 / 11 (100%)")
print("src/core.cpp:42:11: error: unused parameter 'ctx' [-Werror=unused-parameter]")
print("g++: error: unrecognized command-line option '-fnotreal'")
print("test suite::test_bad ... FAILED")
print("FAIL: test_divide_by_zero (tests.test_math.TestMath)")
print("AssertionError: expected 42, got 0")
sys.exit(1)
"#;
    let out = tw.run_verify(&["verify", "python3", "-c", py], None);
    assert_eq!(out.status.code(), Some(1), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);

    for stripped in [
        "g++ -O2 -Wall -Werror",
        "gcc -c src/util.c",
        "clang++ -std=c++20",
        "cc -O2 -c src/hash.c",
        "javac -d out",
        "rustc --crate-name demo",
        "Compiling demo",
        "running 40 tests",
        "Doc-tests demo",
        "test_error_handling ... ok",
        "test_ok_20 ... ok",
        "test_alpha (tests.test_math.TestMath) ... ok",
        "63 / 63 (100%)",
    ] {
        assert!(!stdout.contains(stripped), "Tier 1 must strip '{stripped}', got:\n{stdout}");
    }

    for preserved in [
        "...F...E...  11 / 11 (100%)",
        "src/core.cpp:42:11: error: unused parameter 'ctx' [-Werror=unused-parameter]",
        "g++: error: unrecognized command-line option '-fnotreal'",
        "test suite::test_bad ... FAILED",
        "FAIL: test_divide_by_zero (tests.test_math.TestMath)",
        "AssertionError: expected 42, got 0",
    ] {
        assert!(stdout.contains(preserved), "Tier 1 must preserve '{preserved}', got:\n{stdout}");
    }
    assert!(!stdout.contains("[TRUNCATED:"), "Tier 1 fitting <= 8KB must not truncate:\n{stdout}");
    assert!(stdout.len() <= 8_000, "stdout exceeded 8KB: {}", stdout.len());
}

#[test]
fn verify_tier2_strips_20kb_noise_and_30kb_stacks_preserving_all_50_assertions_under_8kb() {
    let tw = Tw::new("tier2");
    let py = r#"
import sys
# > 20 KB of compiler echoes + multi-framework passing test chatter
for i in range(120):
    print(f"g++ -O2 -Wall -Wextra -Iinclude/module_{i:03} -c src/components/unit_{i:03}.cpp -o build/unit_{i:03}.o")
print("running 80 tests")
print("Doc-tests workspace_pkg")
for i in range(80):
    print(f"test suite::passing_case_{i:03} ... ok")
for i in range(40):
    print(f"test_py_ok_{i:03} (tests.test_suite.TestSuite) ... ok")
for i in range(10):
    print("...............................................................  63 / 630 ( 10%)")

# 50 failing assertions + > 30 KB of repetitive stack traces & notes
for i in range(1, 51):
    print(f"src/mod_{i:02}.ts:{i * 3}:5: AssertionError: FAIL_ASSERT_{i:02} expected {i} got {i + 1}")
    print("stack backtrace:")
    for f in range(8):
        print(f"    at node:internal/modules/cjs/loader:{1000 + f}:14 (internal_frame_padding_{i:02}_{f})")
    print(f"   0: std::panicking::begin_panic_handler")
    print(f"             at /rustc/deadbeef/library/std/src/panicking.rs:645:5")
    print(f"   1: core::panicking::panic_fmt")
    print(f"             at /rustc/deadbeef/library/core/src/panicking.rs:72:14")
    print("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace")
    print("= note: duplicate verbose trait obligation hint repeated across calls")
    print("= help: duplicate verbose help suggestion repeated across calls")
print("test result: FAILED. 80 passed; 50 failed; 0 ignored")
sys.exit(1)
"#;
    let out = tw.run_verify(&["verify", "python3", "-c", py], None);
    assert_eq!(out.status.code(), Some(1), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.len() <= 8_000, "Tier 2 output must fit <= 8000B, got {}B:\n{stdout}", stdout.len());
    for i in 1..=50 {
        let sig = format!("FAIL_ASSERT_{i:02}");
        assert!(stdout.contains(&sig), "Tier 2 lost failure signature {sig} (len={}):\n{stdout}", stdout.len());
    }
    assert!(stdout.contains("test result: FAILED."), "must keep final FAILED summary:\n{stdout}");
    for stripped in [
        "g++ -O2 -Wall",
        "passing_case_040 ... ok",
        "test_py_ok_020",
        "node:internal/modules/cjs/loader",
        "stack backtrace:",
        "RUST_BACKTRACE=1",
        "63 / 630",
    ] {
        assert!(!stdout.contains(stripped), "Tier 2 must strip noise '{stripped}':\n{stdout}");
    }
    assert!(!stdout.contains("[TRUNCATED:"), "50 concise errors must fit Tier 2 without spill:\n{stdout}");
}

#[test]
fn verify_tier3_overflow_spill_writes_private_log_and_emits_loud_banner() {
    let tw = Tw::new("tier3_spill");
    let py = r#"
import sys
# > 25 KB of pure unique error signatures (300 x ~95B each)
for i in range(300):
    print(f"src/pkg/mod_{i:03}.rs:{i + 1}:9: error[E0308]: UNIQUE_ERR_{i:03} mismatched types expected u64 found &str")
print("FINAL_FAIL_SUMMARY: 300 errors emitted")
sys.exit(2)
"#;
    let out = tw.run_verify(&["verify", "python3", "-c", py], None);
    assert_eq!(out.status.code(), Some(2), "must preserve exit code 2");
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.len() <= 8_000, "Tier 3 stdout must stay <= 8000B, got {}B:\n{stdout}", stdout.len());
    assert!(stdout.contains("[TRUNCATED: showing "), "must emit loud [TRUNCATED: ...] banner:\n{stdout}");
    assert!(stdout.contains("error lines (8 KB cap)"), "banner must cite 8 KB cap:\n{stdout}");
    assert!(stdout.contains("aice verify --raw"), "banner must mention --raw escape hatch:\n{stdout}");
    assert!(stdout.contains("UNIQUE_ERR_000"), "must preserve head error:\n{stdout}");
    assert!(stdout.contains("FINAL_FAIL_SUMMARY: 300 errors emitted"), "must preserve tail summary:\n{stdout}");

    let spill_path = extract_spill_path(&stdout);
    assert!(
        spill_path.starts_with(&tw.tmpdir),
        "spill path {} must be under TMPDIR {}",
        spill_path.display(),
        tw.tmpdir.display()
    );
    assert_eq!(
        spill_path.file_name().and_then(|n| n.to_str()),
        Some("last-fail.log"),
        "expected deterministic last-fail.log filename: {}",
        spill_path.display()
    );
    let spill_dir = spill_path.parent().expect("spill parent dir");
    let dir_name = spill_dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    assert!(dir_name.starts_with("aice-verify-"), "expected aice-verify-<uid> dir, got {dir_name}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(spill_dir).expect("stat spill dir").permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "spill dir perms must be 0700, got {:o}", dir_mode);
        let file_mode = fs::metadata(&spill_path).expect("stat spill file").permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600, "spill file perms must be 0600, got {:o}", file_mode);
    }

    let full_log = fs::read_to_string(&spill_path).expect("read spill log");
    assert!(full_log.len() > 25_000, "spill log must hold full >25KB errors, got {}B", full_log.len());
    for i in [0usize, 149, 299] {
        let needle = format!("UNIQUE_ERR_{i:03}");
        assert!(full_log.contains(&needle), "spill log missing {needle}");
    }
}

#[test]
fn verify_tier3_2mib_ram_capture_cap_and_raw_and_zero_output_and_readonly_spill_fallback() {
    let tw = Tw::new("tier3_2mib");

    // 1. Failing command exceeding 2 MiB RAM capture cap (non-raw) -> spill + loud 2 MiB cap banner
    let py_flood = r#"
import sys
sys.stdout.write("src/head_bug.rs:1:1: error[E0001]: HEAD_OVERFLOW_ERR\n")
filler = "test suite::ok_filler_" + ("x" * 980) + " ... ok\n"
for _ in range(3200):
    sys.stdout.write(filler)
sys.stdout.write("src/tail_bug.rs:99:1: error[E0002]: TAIL_OVERFLOW_ERR\n")
sys.exit(1)
"#;
    let out_flood = tw.run_verify(&["verify", "python3", "-c", py_flood], None);
    assert_eq!(out_flood.status.code(), Some(1));
    let s_flood = String::from_utf8_lossy(&out_flood.stdout);
    assert!(s_flood.len() <= 8_000, "2 MiB flood stdout must stay <= 8000B, got {}", s_flood.len());
    assert!(s_flood.contains("[TRUNCATED:"), "2 MiB cap hit MUST emit [TRUNCATED: banner:\n{s_flood}");
    assert!(s_flood.contains("2 MiB"), "banner MUST explicitly disclose 2 MiB capture cap:\n{s_flood}");
    assert!(s_flood.contains("HEAD_OVERFLOW_ERR") && s_flood.contains("TAIL_OVERFLOW_ERR"), "must keep head/tail errs:\n{s_flood}");
    let flood_spill = extract_spill_path(&s_flood);
    assert!(flood_spill.is_file(), "2 MiB capture-cap spill log must exist: {}", flood_spill.display());

    // 2. Zero-output nonzero exit -> non-empty explicit FAIL line
    let out_zero = tw.run_verify(&["verify", "python3", "-c", "import sys; sys.exit(7)"], None);
    assert_eq!(out_zero.status.code(), Some(7));
    let s_zero = String::from_utf8_lossy(&out_zero.stdout);
    assert!(s_zero.contains("FAIL") && s_zero.contains("7"), "zero-output nonzero must emit FAIL(7): {s_zero}");

    // 3. --raw escape hatch stays untouched on failure
    let out_raw = tw.run_verify(
        &["verify", "--raw", "python3", "-c", "import sys; print('g++ -c raw_echo.cpp'); print('err'); sys.exit(1)"],
        None,
    );
    assert_eq!(out_raw.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out_raw.stdout).contains("g++ -c raw_echo.cpp"),
        "--raw must bypass Tier 1 stripping verbatim"
    );

    // 4. Best-effort spill failure when TMPDIR is unwritable (file instead of directory)
    let bad_tmp = tw.dir.join("not_a_dir_tmp");
    fs::write(&bad_tmp, "blocker").expect("write blocker file");
    let py_big = r#"
import sys
for i in range(260):
    print(f"src/ro_{i:03}.rs:{i + 1}:1: error: READONLY_SPILL_ERR_{i:03} failed validation check padding")
sys.exit(3)
"#;
    let out_ro = tw.run_verify(&["verify", "python3", "-c", py_big], Some(&bad_tmp));
    assert_eq!(out_ro.status.code(), Some(3), "spill failure must NOT mask exit code 3");
    let s_ro = String::from_utf8_lossy(&out_ro.stdout);
    assert!(s_ro.len() <= 8_000, "readonly fallback stdout must stay <= 8000B, got {}", s_ro.len());
    assert!(s_ro.contains("READONLY_SPILL_ERR_000"), "must still emit priority errors:\n{s_ro}");
    assert!(s_ro.contains("[TRUNCATED:") && s_ro.contains("spill write failed"), "must disclose spill write failure:\n{s_ro}");

    // 5. Single gigantic 12KB multi-byte UTF-8 error line stays valid UTF-8 <= 8000B and spills full line
    let py_utf8 = "import sys; print('src/u.rs:1:1: error: ' + ('🔥' * 3000)); sys.exit(4)";
    let out_utf8 = tw.run_verify(&["verify", "python3", "-c", py_utf8], None);
    assert_eq!(out_utf8.status.code(), Some(4));
    let s_utf8 = std::str::from_utf8(&out_utf8.stdout).expect("valid UTF-8 after truncation");
    assert!(s_utf8.len() <= 8_000, "UTF-8 single-line overflow exceeded 8000B: {}", s_utf8.len());
    assert!(s_utf8.contains("[TRUNCATED:"), "expected [TRUNCATED: banner:\n{s_utf8}");
    let utf8_spill = extract_spill_path(s_utf8);
    let utf8_full = fs::read_to_string(&utf8_spill).expect("read utf8 spill");
    assert!(utf8_full.matches('🔥').count() == 3000, "full 3000 emojis must be intact in spill file");

    // 6. Unix symlink-attack resistance: symlinked last-fail.log must NEVER overwrite victim target
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_tmp = tw.tmpdir.join("sym_attack");
        fs::create_dir_all(&sym_tmp).expect("mkdir sym_tmp");
        let victim = tw.dir.join("victim.txt");
        fs::write(&victim, "UNTOUCHED_VICTIM").expect("write victim");
        // Discover uid dir name from prior spill path
        let uid_dir_name = utf8_spill
            .parent()
            .and_then(|p| p.file_name())
            .expect("aice-verify-<uid> dir name");
        let planted_dir = sym_tmp.join(uid_dir_name);
        fs::create_dir_all(&planted_dir).expect("mkdir planted dir");
        symlink(&victim, planted_dir.join("last-fail.log")).expect("plant symlink");

        let out_sym = tw.run_verify(&["verify", "python3", "-c", py_big], Some(&sym_tmp));
        assert_eq!(out_sym.status.code(), Some(3), "symlink refusal must preserve exit code 3");
        let s_sym = String::from_utf8_lossy(&out_sym.stdout);
        assert!(s_sym.contains("spill write failed"), "must disclose symlink refusal:\n{s_sym}");
        assert_eq!(
            fs::read_to_string(&victim).expect("read victim"),
            "UNTOUCHED_VICTIM",
            "symlink attack MUST NOT overwrite victim file"
        );
    }
}

#[test]
fn mcp_32602_unknown_keys_missing_required_conflicts_and_schema_lock() {
    let tw = Tw::new("mcp_32602");
    tw.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\n");
    tw.write("src/b.rs", "pub fn beta() -> i32 { 2 }\n");

    let msgs = tw.run_mcp(&[
        // 0: tools/list schema lock
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        // 1: aice_read unknown key "f" (Step 19 top friction driver)
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"f":"src/a.rs"}}}"#,
        // 2: aice_read unknown key "file"
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"file":"src/a.rs"}}}"#,
        // 3: aice_read unknown key "files"
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"files":["src/a.rs"]}}}"#,
        // 4: aice_read unknown key inside paths object [{"f": "src/a.rs"}]
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":[{"f":"src/a.rs"}]}}}"#,
        // 5: aice_read missing target for lines
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"lines":"1-5"}}}"#,
        // 6: aice_read missing target for symbol
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"symbol":"alpha"}}}"#,
        // 7: aice_read conflicting symbol + lines
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.rs","symbol":"alpha","lines":"1-5"}}}"#,
        // 8: aice_read type mismatch
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":123}}}"#,
        // 9: aice_splice unknown key "f"
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_splice","arguments":{"f":"src/a.rs","code":"pub fn alpha() -> i32 { 9 }"}}}"#,
        // 10: aice_splice unknown key "file"
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_splice","arguments":{"file":"src/a.rs","code":"pub fn alpha() -> i32 { 9 }"}}}"#,
        // 11: aice_splice unknown key "path"
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"aice_splice","arguments":{"path":"src/a.rs","code":"pub fn alpha() -> i32 { 9 }"}}}"#,
        // 12: aice_splice missing required code/delete (empty {})
        r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"aice_splice","arguments":{}}}"#,
        // 13: aice_splice missing code/delete with filePath
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs"}}}"#,
        // 14: aice_splice delete without filePath
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"aice_splice","arguments":{"delete":true}}}"#,
        // 15: aice_splice conflicting code + delete
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","code":"pub fn alpha() -> i32 { 9 }","delete":true}}}"#,
        // 16: aice_splice type mismatch
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":42,"code":"x"}}}"#,
        // 17: Positive control aice_read batch
        r#"{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/a.rs","src/b.rs"]}}}"#,
        // 18: Positive control aice_splice
        r#"{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","code":"pub fn alpha() -> i32 { 99 }"}}}"#,
    ]);
    assert_eq!(msgs.len(), 19);

    // 0: Strictly 2 tools, 6+6 properties, byte-exact CANONICAL_MCP_TOOLS_JSON (659B)
    let tools_val = msgs[0].as_object().unwrap().get("result").unwrap().as_object().unwrap().get("tools").unwrap();
    let tools = tools_val.as_array().unwrap();
    assert_eq!(tools.len(), 2, "must expose strictly 2 MCP tools");
    let read_props: Vec<&str> = tools[0].as_object().unwrap()["inputSchema"].as_object().unwrap()["properties"]
        .as_object().unwrap().keys().map(String::as_str).collect();
    let splice_props: Vec<&str> = tools[1].as_object().unwrap()["inputSchema"].as_object().unwrap()["properties"]
        .as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(read_props, vec!["glob", "lines", "path", "paths", "search", "symbol"]);
    assert_eq!(splice_props, vec!["code", "delete", "diff", "dryRun", "filePath", "symbol"]);
    assert_eq!(
        tools_val.to_compact_string(),
        aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON,
        "tools/list must stay byte-exact with CANONICAL_MCP_TOOLS_JSON"
    );

    let read_valid = "Valid keys: path, paths, search, glob, lines, symbol.";
    let splice_valid = "Valid keys: code, filePath, symbol, delete, dryRun, diff.";

    // 1..=8: Every aice_read -32602 error lists exact valid keys + unambiguous hints
    for (idx, frame) in msgs.iter().enumerate().take(9).skip(1) {
        let (code, msg) = rpc_err(frame);
        assert_eq!(code, -32602, "msgs[{idx}] must be -32602: {msg}");
        assert!(msg.contains(read_valid), "msgs[{idx}] missing valid keys: {msg}");
    }
    assert!(rpc_err(&msgs[1]).1.contains("\"f\"") && rpc_err(&msgs[1]).1.contains("use 'path'"), "msg1={}", rpc_err(&msgs[1]).1);
    assert!(rpc_err(&msgs[2]).1.contains("\"file\"") && rpc_err(&msgs[2]).1.contains("use 'path'"), "msg2={}", rpc_err(&msgs[2]).1);
    assert!(rpc_err(&msgs[3]).1.contains("\"files\"") && rpc_err(&msgs[3]).1.contains("use 'paths'"), "msg3={}", rpc_err(&msgs[3]).1);
    assert!(rpc_err(&msgs[4]).1.contains("\"f\"") && rpc_err(&msgs[4]).1.contains("use 'path'"), "msg4={}", rpc_err(&msgs[4]).1);

    // 9..=16: Every aice_splice -32602 error lists exact valid keys + unambiguous hints
    for (idx, frame) in msgs.iter().enumerate().take(17).skip(9) {
        let (code, msg) = rpc_err(frame);
        assert_eq!(code, -32602, "msgs[{idx}] must be -32602: {msg}");
        assert!(msg.contains(splice_valid), "msgs[{idx}] missing valid keys: {msg}");
    }
    assert!(rpc_err(&msgs[9]).1.contains("\"f\"") && rpc_err(&msgs[9]).1.contains("use 'filePath'"), "msg9={}", rpc_err(&msgs[9]).1);
    assert!(rpc_err(&msgs[10]).1.contains("\"file\"") && rpc_err(&msgs[10]).1.contains("use 'filePath'"), "msg10={}", rpc_err(&msgs[10]).1);
    assert!(rpc_err(&msgs[11]).1.contains("\"path\"") && rpc_err(&msgs[11]).1.contains("use 'filePath'"), "msg11={}", rpc_err(&msgs[11]).1);

    // Positive controls succeeded and bad splices never mutated disk before positive control
    let read_out = resp_text(&msgs[17]);
    assert!(read_out.contains("alpha") && read_out.contains("beta"), "read_out={read_out}");
    assert_eq!(fs::read_to_string(tw.dir.join("src/a.rs")).unwrap(), "pub fn alpha() -> i32 { 99 }\n");
}

#[test]
fn blocker2_verify_stage2b_never_silently_drops_error_details_under_8kb() {
    let tw = Tw::new("blocker2_stage2b");
    let py = r#"
import sys
print("FAIL: billing_edge_check (12 schema mismatches)")
for i in range(150):
    print(f"diff[{i:03}]: field_alpha_{i:03} got=old_value_{i:03} want=new_value_{i:03}_extra_padding")
sys.exit(1)
"#;
    let out = tw.run_verify(&["verify", "python3", "-c", py], None);
    assert_eq!(out.status.code(), Some(1), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(stdout.len() <= 8_000, "stdout exceeded 8KB: {}", stdout.len());
    assert!(
        stdout.contains("FAIL: billing_edge_check (12 schema mismatches)"),
        "must preserve priority FAIL line:\n{stdout}"
    );
    assert!(
        stdout.contains("[TRUNCATED: showing 1/151 "),
        "stage2b drop MUST emit loud [TRUNCATED: showing 1/151 ...] banner (never silent drop):\n{stdout}"
    );
    let spill_path = extract_spill_path(&stdout);
    assert!(spill_path.is_file(), "stage2b drop MUST write spill log at {}", spill_path.display());
    let full_log = fs::read_to_string(&spill_path).expect("read spill log");
    assert!(full_log.contains("diff[000]:") && full_log.contains("diff[149]:"), "spill log must retain all 150 diff lines");
}

#[test]
fn blocker4_benchmark_enforces_rule4_bpe_guard_and_help_reflects_rule11() {
    let tw = Tw::new("blocker4_bench_help");

    // 1. `aice benchmark --json` uses Rule 4 per-block <= 1.10x BPE guard + emit_module_header: false
    let bench = tw.run_verify(&["benchmark", "--json"], None);
    assert_eq!(bench.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&bench.stderr));
    let raw_json = String::from_utf8_lossy(&bench.stdout);
    let doc = parse_json(raw_json.trim()).expect("benchmark --json valid");
    let root = doc.as_object().expect("json object");
    assert_eq!(root.get("status").and_then(JsonValue::as_str), Some("ok"));
    let totals = root.get("totals").and_then(JsonValue::as_object).expect("totals");
    assert_eq!(totals.get("passthroughCases").and_then(JsonValue::as_i64), Some(0));
    let saved_cl100k = totals.get("savedCl100k").and_then(JsonValue::as_i64).expect("savedCl100k");
    assert!(
        saved_cl100k >= 0,
        "Rule 4 guarded benchmark totals must not show net cl100k bloat, got savedCl100k={saved_cl100k}:\n{raw_json}"
    );
    let cases = root.get("cases").and_then(JsonValue::as_array).expect("cases");
    assert_eq!(cases.len(), 12);
    for c in cases {
        let obj = c.as_object().unwrap();
        let name = obj["name"].as_str().unwrap();
        let raw_t = obj["rawCl100k"].as_i64().unwrap();
        let aice_t = obj["aiceCl100k"].as_i64().unwrap();
        assert!(
            aice_t * 100 <= raw_t * 110,
            "benchmark case {name} exceeded Rule 4 1.10x BPE guard: {raw_t} -> {aice_t}"
        );
    }

    // 2. Help text reflects Rule 11 Honest Physical Boundary #1 (not stale `(lossless on failure)`)
    for help_args in [&["--help"][..], &["verify", "--help"][..]] {
        let out = tw.run_verify(help_args, None);
        assert_eq!(out.status.code(), Some(0));
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(
            !txt.contains("lossless on failure"),
            "help {help_args:?} still contains stale 'lossless on failure':\n{txt}"
        );
    }
}
