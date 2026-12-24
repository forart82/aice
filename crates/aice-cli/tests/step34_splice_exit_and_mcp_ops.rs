//! Step 34_03 Red -> Green -> Refactor real-binary & adversarial TDD suite:
//! 1. `#r07` Exit code `0`/`1`/`2` contract on `aice splice` (0=all written, 1=PARTIAL, 2=0 written).
//! 2. `#r07` True POSIX hardlink preservation (`nlink >= 2`) E2E via CLI `aice splice`.
//! 3. `#39` Problems #5 & #6: MCP `aice_splice` `ops` alias, heredoc-in-`diff` adoption,
//!    strict `-32602` negative gates with `'code'` hint, cross-root workspace adoption,
//!    and `659B` `tools/list` schema lock.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_pipeline::build_tools_list_result;
use aice_telemetry::economics_reconcile::CANONICAL_MCP_TOOLS_JSON;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Ws {
    base: PathBuf,
    repo: PathBuf,
    outside: PathBuf,
    home: PathBuf,
    tel: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let raw = std::env::temp_dir().join(format!(
            "aice_s34_cli_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&raw);
        for sub in ["repo/src", "outside", "home", "tel"] {
            fs::create_dir_all(raw.join(sub)).unwrap();
        }
        let base = fs::canonicalize(&raw).unwrap();
        let repo = base.join("repo");
        let outside = base.join("outside");
        let home = base.join("home");
        let tel = base.join("tel");
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { base, repo, outside, home, tel }
    }

    fn write(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, body).unwrap();
        p
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.repo.join(rel)).unwrap()
    }

    fn run_cli(&self, args: &[&str], stdin_bytes: Option<&[u8]>) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin_bytes.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn aice cli");
        if let Some(bytes) = stdin_bytes {
            child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
        }
        child.wait_with_output().expect("wait aice cli")
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().unwrap();
            for line in reqs {
                writeln!(stdin, "{line}").unwrap();
            }
        }
        let out = child.wait_with_output().expect("wait aice mcp");
        assert_eq!(
            out.status.code(),
            Some(0),
            "aice mcp exited non-zero: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| parse_json(l).unwrap_or_else(|e| panic!("invalid JSON {l:?}: {e}")))
            .collect()
    }
}

#[cfg(unix)]
fn restore_writable_recursive(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                    restore_writable_recursive(&p);
                } else {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o644));
                }
            }
        }
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        #[cfg(unix)]
        restore_writable_recursive(&self.base);
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn rpc_err(frame: &JsonValue) -> Option<(i64, String)> {
    let err = frame.as_object()?.get("error")?.as_object()?;
    let code = err.get("code")?.as_i64()?;
    let msg = err.get("message")?.as_str()?.to_string();
    Some((code, msg))
}

fn resp_text(frame: &JsonValue) -> String {
    frame
        .as_object()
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

fn resp_is_tool_error(frame: &JsonValue) -> bool {
    frame
        .as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
}

#[test]
fn s34_01_cli_splice_exit_code_0_1_2_contract_and_all_zero_written_rejections() {
    let ws = Ws::new("exit_contract");
    ws.write("src/f1.rs", "pub fn f1() -> i32 { 1 }\n");
    ws.write("src/f2.rs", "pub fn f2() -> i32 { 2 }\n");
    fs::write(ws.repo.join("bad.png"), [0x89, b'P', b'N', b'G', 0x00, 0x01]).unwrap();
    fs::write(ws.repo.join("disguised.txt"), b"hello\x00world\n").unwrap();
    fs::write(ws.repo.join("bad_utf8.txt"), [0xff, 0xfe, 0xfd, 0x80]).unwrap();
    let victim = ws.outside.join("victim.rs");
    fs::write(&victim, "pub const SAFE: i32 = 1;\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim, ws.repo.join("src/escape_link.rs")).unwrap();

    // Exit 0: valid splice writes all files
    let ok = ws.run_cli(&["splice", "src/f1.rs:f1", "-c", "pub fn f1() -> i32 { 10 }"], None);
    assert_eq!(ok.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&ok.stderr));
    assert_eq!(ws.read("src/f1.rs"), "pub fn f1() -> i32 { 10 }\n");

    // Exit 1: PARTIAL commit (>=1 written, >=1 failed)
    let partial_stream = concat!(
        "=== src/f1.rs:f1 ===\n",
        "pub fn f1() -> i32 { 11 }\n",
        "=== src/f2.rs:f2 ===\n",
        "pub fn f2( -> i32 { let = ; }\n",
    );
    let partial = ws.run_cli(&["splice", "--stdin"], Some(partial_stream.as_bytes()));
    assert_eq!(
        partial.status.code(),
        Some(1),
        "PARTIAL commit must exit 1; stdout={} stderr={}",
        String::from_utf8_lossy(&partial.stdout),
        String::from_utf8_lossy(&partial.stderr)
    );
    assert_eq!(ws.read("src/f1.rs"), "pub fn f1() -> i32 { 11 }\n");
    assert_eq!(ws.read("src/f2.rs"), "pub fn f2() -> i32 { 2 }\n");
    let partial_out = String::from_utf8_lossy(&partial.stdout);
    assert!(partial_out.contains("PARTIAL 1/2 written"), "out={partial_out}");

    // Exit 2: EVERY 0-written rejection MUST return exit 2 (NEVER 1!)
    type ZeroWrittenCase<'a> = (&'a str, Vec<&'a str>, Option<&'a [u8]>);
    let zero_written_cases: Vec<ZeroWrittenCase<'_>> = vec![
        ("binary_ext_single", vec!["splice", "bad.png", "--overwrite", "-c", "text\n"], None),
        ("nul_byte_file", vec!["splice", "disguised.txt", "--overwrite", "-c", "clean\n"], None),
        ("invalid_utf8_file", vec!["splice", "bad_utf8.txt", "--overwrite", "-c", "clean\n"], None),
        (
            "nul_byte_payload",
            vec!["splice", "--stdin"],
            Some(b"=== src/f1.rs:overwrite ===\npub fn f1() { /* \x00 */ }\n"),
        ),
        ("path_traversal", vec!["splice", "../outside/pwned.rs", "--create", "-c", "pub fn x() {}\n"], None),
        (
            "mixed_valid_plus_binary",
            vec!["splice", "--stdin"],
            Some(b"=== src/f1.rs:f1 ===\npub fn f1() -> i32 { 99 }\n=== bad.png:overwrite ===\nnot png\n"),
        ),
        (
            "mixed_valid_plus_traversal",
            vec!["splice", "--stdin"],
            Some(b"=== src/f1.rs:f1 ===\npub fn f1() -> i32 { 99 }\n=== ../outside/pwned.rs:create ===\npub fn x() {}\n"),
        ),
        ("batch_manifest_outside", vec!["splice", "--batch", "../../etc/passwd"], None),
        ("malformed_batch_json", vec!["splice", "--batch", "{bad"], None),
        ("empty_batch_json", vec!["splice", "--batch", "[]"], None),
        ("malformed_edits_json", vec!["splice", "--edits", "{bad"], None),
        ("dry_run_regex_selector", vec!["splice", "--dry-run", "src/f1.rs:/evil/", "-c", "x"], None),
        (
            "all_broken_syntax_batch",
            vec!["splice", "--stdin"],
            Some(b"=== src/f1.rs:f1 ===\npub fn f1( {\n=== src/f2.rs:f2 ===\npub fn f2( {\n"),
        ),
    ];
    for (label, args, stdin) in zero_written_cases {
        let out = ws.run_cli(&args, stdin);
        assert_eq!(
            out.status.code(),
            Some(2),
            "case '{label}' wrote 0 files and MUST exit 2 (not 1!); stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("ERR "), "case '{label}' missing ERR diagnostic: {stderr}");
    }

    #[cfg(unix)]
    {
        let sym_out = ws.run_cli(&["splice", "src/escape_link.rs", "--overwrite", "-c", "pub const SAFE: i32 = 999;\n"], None);
        assert_eq!(
            sym_out.status.code(),
            Some(2),
            "symlink_escape wrote 0 files and MUST exit 2; stderr={}",
            String::from_utf8_lossy(&sym_out.stderr)
        );
        assert_eq!(fs::read_to_string(&victim).unwrap(), "pub const SAFE: i32 = 1;\n");
    }

    // Governance disabled -> 0 written -> MUST exit 2!
    let ws_dis = Ws::new("exit_disabled");
    fs::write(ws_dis.repo.join("aice.config.json"), "{\"enabled\":false}\n").unwrap();
    ws_dis.write("src/app.rs", "pub fn a() -> i32 { 1 }\n");
    let dis_out = ws_dis.run_cli(&["splice", "src/app.rs:a", "-c", "pub fn a() -> i32 { 2 }"], None);
    assert_eq!(
        dis_out.status.code(),
        Some(2),
        "governance disabled splice wrote 0 files and MUST exit 2; stderr={}",
        String::from_utf8_lossy(&dis_out.stderr)
    );
    assert_eq!(ws_dis.read("src/app.rs"), "pub fn a() -> i32 { 1 }\n");

    // Verify zero unauthorized/partial mutations occurred during all 0-written cases
    assert_eq!(ws.read("src/f1.rs"), "pub fn f1() -> i32 { 11 }\n");
    assert_eq!(ws.read("src/f2.rs"), "pub fn f2() -> i32 { 2 }\n");
    assert!(!ws.outside.join("pwned.rs").exists());
}

#[cfg(unix)]
#[test]
fn s34_02_cli_splice_posix_hardlink_e2e_preserves_inode_nlink_and_modes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let ws = Ws::new("cli_hardlink");
    for (idx, mode) in [0o755u32, 0o600, 0o444].into_iter().enumerate() {
        let rel_a = format!("src/hl_{idx}_a.rs");
        let rel_b = format!("src/hl_{idx}_b.rs");
        let a = ws.write(&rel_a, "pub fn h() -> i32 { 1 }\n");
        let b = ws.repo.join(&rel_b);
        fs::hard_link(&a, &b).unwrap();
        fs::set_permissions(&a, fs::Permissions::from_mode(mode)).unwrap();
        let orig_ino = fs::symlink_metadata(&a).unwrap().ino();

        let out = ws.run_cli(&["splice", &format!("{rel_a}:h"), "-c", "pub fn h() -> i32 { 2 }"], None);
        assert_eq!(out.status.code(), Some(0), "mode={mode:o} stderr={}", String::from_utf8_lossy(&out.stderr));
        let ma = fs::symlink_metadata(&a).unwrap();
        let mb = fs::symlink_metadata(&b).unwrap();
        assert_eq!(ma.ino(), orig_ino);
        assert_eq!(mb.ino(), orig_ino);
        assert_eq!(ma.nlink(), 2);
        assert_eq!(mb.nlink(), 2);
        assert_eq!(ma.permissions().mode() & 0o777, mode);
        assert_eq!(ws.read(&rel_a), "pub fn h() -> i32 { 2 }\n");
        assert_eq!(ws.read(&rel_b), "pub fn h() -> i32 { 2 }\n");
    }

    // nlink == 1 keeps atomic rename (new inode)
    let single = ws.write("src/single.rs", "pub fn s() -> i32 { 1 }\n");
    let single_ino = fs::symlink_metadata(&single).unwrap().ino();
    let out_s = ws.run_cli(&["splice", "src/single.rs:s", "-c", "pub fn s() -> i32 { 2 }"], None);
    assert_eq!(out_s.status.code(), Some(0));
    assert_ne!(fs::symlink_metadata(&single).unwrap().ino(), single_ino);

    // Zero .aice.tmp.* orphans
    let orphans: Vec<_> = fs::read_dir(ws.repo.join("src"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".aice.tmp."))
        .collect();
    assert!(orphans.is_empty(), "orphans={orphans:?}");
}

#[test]
fn s34_03_mcp_splice_ops_alias_heredoc_in_diff_hints_and_strict_negative_gates() {
    let ws = Ws::new("mcp_ops_diff");
    ws.write("gradle.properties", "VERSION_CODE=1\nVERSION_NAME=1.0.0\n");
    ws.write("app/build.gradle.kts", "android {\n    versionCode = 1\n}\n");
    ws.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\npub fn beta() -> i32 { 2 }\n");

    let frames = ws.run_mcp(&[
        // 0: Exact #39 Problem #6 repro: "ops" multi-file heredoc
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"ops":"=== gradle.properties ===\n<<<\nVERSION_CODE=1\n===\nVERSION_CODE=2\n>>>\n=== app/build.gradle.kts ===\n<<<\n    versionCode = 1\n===\n    versionCode = 2\n>>>"}}}"#,
        // 1: "ops" single-file symbol edit
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","ops":"pub fn alpha() -> i32 { 42 }"}}}"#,
        // 2: Exact #39 Problem #5 repro: heredoc-in-"diff" (adopted as code, diff=false)
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"=== gradle.properties ===\n<<<\nVERSION_CODE=2\n===\nVERSION_CODE=3\n>>>\n=== app/build.gradle.kts ===\n<<<\n    versionCode = 2\n===\n    versionCode = 3\n>>>"}}}"#,
        // 3: Hunk-fence-only in "diff" with filePath
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","diff":"<<<\npub fn alpha() -> i32 { 42 }\n===\npub fn alpha() -> i32 { 43 }\n>>>"}}}"#,
        // 4: Quoted heredoc header in "diff"
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"=== \"src/my file.rs\":overwrite ===\npub fn q() -> i32 { 7 }\n"}}}"#,
        // 5: Normal boolean diff:true + code still returns unified diff
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"beta","code":"pub fn beta() -> i32 { 20 }","diff":true}}}"#,
        // 6..21: Strict -32602 negative gates
        // 6: conflict code + ops
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","code":"pub fn alpha() -> i32 { 0 }","ops":"pub fn alpha() -> i32 { 0 }"}}}"#,
        // 7: conflict code:null + ops
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":null,"ops":"=== src/a.rs:overwrite ===\n"}}}"#,
        // 8: conflict patch + ops
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_splice","arguments":{"patch":"=== src/a.rs ===\n","ops":"=== src/a.rs ===\n"}}}"#,
        // 9: conflict ops + delete:true
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","ops":"pub fn alpha() -> i32 { 0 }","delete":true}}}"#,
        // 10: non-string ops
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_splice","arguments":{"ops":99}}}"#,
        // 11: diff:"true" -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","code":"pub fn alpha() -> i32 { 1 }","diff":"true"}}}"#,
        // 12: diff:"false" -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"false"}}}"#,
        // 13: diff:123 -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":123}}}"#,
        // 14: diff:"random string" -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"just some random text"}}}"#,
        // 15: heredoc-in-diff combined with code -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":"=== src/a.rs ===\n","diff":"=== src/a.rs ===\n<<<\na\n===\nb\n>>>"}}}"#,
        // 16: heredoc-in-diff combined with ops -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"aice_splice","arguments":{"ops":"=== src/a.rs ===\n","diff":"=== src/a.rs ===\n<<<\na\n===\nb\n>>>"}}}"#,
        // 17: heredoc-in-diff combined with delete:true -> strict -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","symbol":"alpha","delete":true,"diff":"=== src/a.rs ===\n<<<\na\n===\nb\n>>>"}}}"#,
        // 18..20: hinted unknown keys (hunks, stream, payload, script) -> -32602 with 'code' hint
        r#"{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"aice_splice","arguments":{"hunks":"=== src/a.rs ===\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"aice_splice","arguments":{"stream":"=== src/a.rs ===\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"aice_splice","arguments":{"payload":"=== src/a.rs ===\n"}}}"#,
        r#"{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"aice_splice","arguments":{"script":"=== src/a.rs ===\n"}}}"#,
        // 22..23: genuinely unknown keys -> -32602
        r#"{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"aice_splice","arguments":{"bogus":1}}}"#,
        r#"{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"aice_splice","arguments":{"command":"sed"}}}"#,
        // 24: tools/list strictly 659B
        r#"{"jsonrpc":"2.0","id":25,"method":"tools/list"}"#,
    ]);
    assert_eq!(frames.len(), 25);

    // Positive controls (0..=5)
    for (idx, frame) in frames.iter().enumerate().take(6) {
        assert!(rpc_err(frame).is_none(), "frames[{idx}] unexpected rpc err: {frame:?}");
        assert!(!resp_is_tool_error(frame), "frames[{idx}] tool err: {frame:?}");
    }
    assert_eq!(ws.read("gradle.properties"), "VERSION_CODE=3\nVERSION_NAME=1.0.0\n");
    assert_eq!(ws.read("app/build.gradle.kts"), "android {\n    versionCode = 3\n}\n");
    assert_eq!(ws.read("src/a.rs"), "pub fn alpha() -> i32 { 43 }\npub fn beta() -> i32 { 20 }\n");
    assert_eq!(ws.read("src/my file.rs"), "pub fn q() -> i32 { 7 }\n");
    // Heredoc-in-diff adopted as code must have diff=false (normal OK banner, not unified diff)
    assert!(resp_text(&frames[2]).starts_with("OK "), "frames[2]={}", resp_text(&frames[2]));
    assert!(resp_text(&frames[5]).contains("--- ") || resp_text(&frames[5]).contains("+++ "), "diff:true should emit unified diff: {}", resp_text(&frames[5]));

    // Strict -32602 negative gates (6..=23)
    let valid_keys = "Valid keys: code, filePath, symbol, delete, dryRun, diff.";
    for (idx, frame) in frames.iter().enumerate().take(24).skip(6) {
        let (code, msg) = rpc_err(frame)
            .unwrap_or_else(|| panic!("frames[{idx}] must return -32602: {frame:?}"));
        assert_eq!(code, -32602, "frames[{idx}] code={code} msg={msg}");
        assert!(msg.contains(valid_keys), "frames[{idx}] missing valid keys: {msg}");
    }
    assert!(rpc_err(&frames[6]).unwrap().1.contains("cannot combine 'code' and 'ops'"));
    assert!(rpc_err(&frames[7]).unwrap().1.contains("cannot combine 'code' and 'ops'"));
    assert!(rpc_err(&frames[8]).unwrap().1.contains("cannot combine 'patch' and 'ops'"));
    assert!(rpc_err(&frames[9]).unwrap().1.contains("delete"));
    assert!(rpc_err(&frames[10]).unwrap().1.contains("Expected string for 'ops'"));

    let expected_diff_hint = "Expected boolean for 'diff' (return unified diff). Hint: pass === file === / <<< === >>> hunks in 'code'.";
    for (idx, frame) in frames.iter().enumerate().take(18).skip(11) {
        let msg = &rpc_err(frame).unwrap().1;
        assert!(
            msg.contains(expected_diff_hint),
            "frames[{idx}] missing exact diff hint:\n  got: {msg}\n  exp: {expected_diff_hint}"
        );
    }
    for (idx, frame) in frames.iter().enumerate().take(22).skip(18) {
        let msg = &rpc_err(frame).unwrap().1;
        assert!(
            msg.contains("use 'code' (for === file === / <<< === >>> hunks)"),
            "frames[{idx}] missing expanded splice key hint: {msg}"
        );
    }

    // tools/list byte-exact 659B lock
    let tools = frames[24]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("tools")
        .unwrap()
        .to_compact_string();
    assert_eq!(tools.len(), 659);
    assert_eq!(tools, CANONICAL_MCP_TOOLS_JSON);
    assert_eq!(
        build_tools_list_result()
            .as_object()
            .unwrap()
            .get("tools")
            .unwrap()
            .to_compact_string(),
        CANONICAL_MCP_TOOLS_JSON
    );
}

#[test]
fn s34_04_mcp_splice_ops_and_heredoc_diff_cross_root_workspace_adoption() {
    let ws_a = Ws::new("mcp_s34_root_a");
    let ws_b = Ws::new("mcp_s34_root_b");
    let ws_dis = Ws::new("mcp_s34_root_dis");
    fs::write(ws_dis.repo.join("aice.config.json"), "{\"enabled\":false}\n").unwrap();

    let t_ops = ws_b.repo.join("src/via_ops.rs");
    let t_diff = ws_b.repo.join("src/via_diff.rs");
    let t_ops_dis = ws_dis.repo.join("src/blocked_ops.rs");
    let t_diff_dis = ws_dis.repo.join("src/blocked_diff.rs");

    let req_ops = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"ops\":\"=== {}:overwrite ===\\npub fn from_ops() -> i32 {{ 11 }}\\n\"}}}}}}",
        t_ops.display()
    );
    let req_diff = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"diff\":\"=== {}:overwrite ===\\npub fn from_diff() -> i32 {{ 22 }}\\n\"}}}}}}",
        t_diff.display()
    );
    let req_dis_ops = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"ops\":\"=== {}:overwrite ===\\npub fn nope() {{}}\\n\"}}}}}}",
        t_ops_dis.display()
    );
    let req_dis_diff = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{{\"name\":\"aice_splice\",\"arguments\":{{\"diff\":\"=== {}:overwrite ===\\npub fn nope() {{}}\\n\"}}}}}}",
        t_diff_dis.display()
    );
    let req_sys_ops = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_splice","arguments":{"ops":"=== /etc/shadow:overwrite ===\npwned\n"}}}"#;
    let req_sys_diff = r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_splice","arguments":{"diff":"=== /etc/shadow:overwrite ===\npwned\n"}}}"#;

    let frames = ws_a.run_mcp(&[&req_ops, &req_diff, &req_dis_ops, &req_dis_diff, req_sys_ops, req_sys_diff]);
    assert_eq!(frames.len(), 6);
    assert!(rpc_err(&frames[0]).is_none() && !resp_is_tool_error(&frames[0]), "ops cross-root failed: {:?}", frames[0]);
    assert!(rpc_err(&frames[1]).is_none() && !resp_is_tool_error(&frames[1]), "diff cross-root failed: {:?}", frames[1]);
    assert_eq!(fs::read_to_string(&t_ops).unwrap(), "pub fn from_ops() -> i32 { 11 }\n");
    assert_eq!(fs::read_to_string(&t_diff).unwrap(), "pub fn from_diff() -> i32 { 22 }\n");

    // Hostile negative gates: disabled repo & /etc/shadow MUST remain blocked!
    assert!(resp_is_tool_error(&frames[2]), "disabled repo via ops must fail: {:?}", frames[2]);
    assert!(resp_is_tool_error(&frames[3]), "disabled repo via diff must fail: {:?}", frames[3]);
    assert!(!t_ops_dis.exists() && !t_diff_dis.exists());
    assert!(rpc_err(&frames[4]).is_some() || resp_is_tool_error(&frames[4]), "/etc/shadow via ops must fail: {:?}", frames[4]);
    assert!(rpc_err(&frames[5]).is_some() || resp_is_tool_error(&frames[5]), "/etc/shadow via diff must fail: {:?}", frames[5]);
}
