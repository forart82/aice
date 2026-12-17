use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use aice_cli::cmd_write::parse_write_args_with_stdin_mode;
use aice_governance::{JsonValue, parse_json};

struct Step19Ws(PathBuf);

impl Step19Ws {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aice_step19_{tag}_{}_{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn run(&self, args: &[&str], stdin_bytes: Option<&[u8]>) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.0)
            .env("HOME", self.0.join(".home"))
            .env("AICE_HOME", self.0.join(".aice_home"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(bytes) = stdin_bytes {
            cmd.stdin(Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            child.stdin.as_mut().unwrap().write_all(bytes).unwrap();
            drop(child.stdin.take());
            child.wait_with_output().unwrap()
        } else {
            cmd.stdin(Stdio::null());
            cmd.output().unwrap()
        }
    }

    fn mcp(&self, lines: &[&str]) -> Vec<JsonValue> {
        let mut payload = String::new();
        for l in lines {
            payload.push_str(l);
            payload.push('\n');
        }
        let out = self.run(&["mcp"], Some(payload.as_bytes()));
        assert_eq!(out.status.code(), Some(0), "mcp stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| parse_json(l).unwrap_or_else(|e| panic!("bad mcp json {e}: {l}")))
            .collect()
    }
}

impl Drop for Step19Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn step19_tier1_hard_rejects_all_removed_dead_and_duplicate_switches() {
    let ws = Step19Ws::new("tier1_reject");
    ws.write("src/lib.rs", "pub fn alpha() -> i32 { 1 }\n");

    let cases: &[(&[&str], &str)] = &[
        (&["--color", "read", "src/lib.rs"], "--color"),
        (&["--no-color", "find"], "--no-color"),
        (&["read", "--color", "src/lib.rs"], "read --color"),
        (&["splice", "--in-place", "src/lib.rs", "-s", "alpha", "-c", "pub fn alpha() -> i32 { 2 }"], "--in-place"),
        (&["splice", "--inPlace", "src/lib.rs", "-s", "alpha", "-c", "pub fn alpha() -> i32 { 2 }"], "--inPlace"),
        (&["splice", "src/lib.rs", "-s", "alpha", "-t", "pub fn alpha() -> i32 { 2 }"], "splice -t"),
        (&["splice", "src/lib.rs", "-s", "alpha", "--template", "pub fn alpha() -> i32 { 2 }"], "splice --template"),
        (&["splice", "src/lib.rs", "-s", "alpha", "-b", "pub fn alpha() -> i32 { 2 }"], "splice -b"),
        (&["splice", "src/lib.rs", "-s", "alpha", "--body", "pub fn alpha() -> i32 { 2 }"], "splice --body"),
        (&["config", "--enable"], "config --enable"),
        (&["config", "--disable"], "config --disable"),
        (&["config", "--force"], "config --force"),
        (&["gain", "-i"], "gain -i"),
        (&["gain", "--interactive"], "gain --interactive"),
        (&["read", "--search", "alpha", "src"], "read --search"),
        (&["read", "--search=alpha", "src"], "read --search="),
        (&["read", "--files"], "read --files"),
        (&["read", "--filesOnly"], "read --filesOnly"),
        (&["agents", "setup", "--hook=nudge"], "--hook=nudge"),
        (&["agents", "setup", "--hook=strict"], "--hook=strict"),
    ];

    for (args, label) in cases {
        let out = ws.run(args, None);
        assert_eq!(
            out.status.code(),
            Some(1),
            "removed switch '{label}' MUST exit 1, stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn step19_tier2_auto_stdin_splice_works_without_flag_and_never_hangs_on_tty() {
    let ws = Step19Ws::new("auto_stdin");
    ws.write("src/app.rs", "pub fn greet() -> i32 { 1 }\n");

    // 1. Real piped heredoc without `--stdin` commits cleanly
    let stream = b"=== src/app.rs:greet ===\npub fn greet() -> i32 { 42 }\n";
    let out = ws.run(&["splice"], Some(stream));
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    assert!(fs::read_to_string(ws.0.join("src/app.rs")).unwrap().contains("42"));

    // 2. Hidden legacy `--stdin` compatibility still works without advertising
    let stream2 = b"=== src/app.rs:greet ===\npub fn greet() -> i32 { 99 }\n";
    let out2 = ws.run(&["splice", "--stdin"], Some(stream2));
    assert_eq!(out2.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out2.stderr));
    assert!(fs::read_to_string(ws.0.join("src/app.rs")).unwrap().contains("99"));

    // 3. Empty piped stdin (/dev/null) with no target fails cleanly with exit 1
    let empty_out = ws.run(&["splice"], None);
    assert_eq!(empty_out.status.code(), Some(1), "empty stdin splice must fail cleanly");

    // 4. Interactive TTY (stdin_is_tty=true) NEVER reads stdin and returns parse error cleanly
    let tty_err = parse_write_args_with_stdin_mode(&[], Path::new("."), true, || {
        panic!("TTY splice without --stdin MUST NOT block reading stdin!");
    });
    assert!(tty_err.is_err(), "TTY splice with no target/payload must return Err");

    // 5. Piped unit check (stdin_is_tty=false) reads stdin automatically into batch
    let piped_op = parse_write_args_with_stdin_mode(&[], Path::new("."), false, || {
        Ok("=== src/app.rs:greet ===\npub fn greet() -> i32 { 7 }\n".to_string())
    })
    .expect("piped auto-stdin should parse");
    assert!(piped_op.from_stdin);
    assert!(piped_op.batch.as_deref().unwrap_or("").contains("src/app.rs:greet"));
}

#[test]
fn step19_tier2_silent_grep_habit_absorption_hidden_from_help_and_rules() {
    let ws = Step19Ws::new("grep_habits");
    ws.write("src/lib.rs", "pub fn FindToken() -> bool { true }\n");

    // Silently absorbs common grep muscle-memory flags (-rnH, -i, -F, -l, -C 2)
    let out = ws.run(&["search", "-rnH", "-i", "-F", "findtoken", "src"], None);
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("FindToken"));

    let out_l = ws.run(&["search", "-l", "-C", "2", "FindToken", "src"], None);
    assert_eq!(out_l.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out_l.stderr));
    assert!(String::from_utf8_lossy(&out_l.stdout).contains("src/lib.rs"));

    // Help screens expose ZERO grep flags and ZERO removed switches
    let sh = String::from_utf8_lossy(&ws.run(&["search", "--help"], None).stdout).into_owned();
    for hidden in ["-n,", "-l,", "-i,", "-F,", "-C,", "-A,", "-B,", "-r,"] {
        assert!(!sh.contains(hidden), "search --help must NOT advertise '{hidden}':\n{sh}");
    }
    let sph = String::from_utf8_lossy(&ws.run(&["splice", "--help"], None).stdout).into_owned();
    for dead in ["--stdin", "--in-place", "--template", "--body", "=== --delete"] {
        assert!(!sph.contains(dead), "splice --help must NOT advertise '{dead}':\n{sph}");
    }
    let ch = String::from_utf8_lossy(&ws.run(&["config", "--help"], None).stdout).into_owned();
    for dead in ["--enable", "--disable", "--force"] {
        assert!(!ch.contains(dead), "config --help must NOT advertise '{dead}':\n{ch}");
    }
    let gh = String::from_utf8_lossy(&ws.run(&["gain", "--help"], None).stdout).into_owned();
    assert!(!gh.contains("--interactive") && !gh.contains("-i,"), "gain --help leaked -i:\n{gh}");
}

#[test]
fn step19_tier2_slim_6x6_mcp_routing_and_strict_unknown_key_rejection() {
    let ws = Step19Ws::new("mcp_6x6");
    ws.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\n");
    ws.write("src/b.py", "def beta():\n    return 2\n");

    let frames = ws.mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        // Bare dir path -> routes to find
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/"}}}"#,
        // Bare glob -> routes to find filtered by glob
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*.rs"}}}"#,
        // Pruned aice_read keys MUST return -32602
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.rs","full":true}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.rs","maxTokens":500}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"filesOnly":true}}}"#,
        // Pruned aice_splice keys MUST return -32602
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","code":"pub fn alpha() -> i32 { 2 }","preserveDocs":false}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_splice","arguments":{"edits":[{"filePath":"src/a.rs","code":"x"}]}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/a.rs","newAiceCode":"x"}}}"#,
        // Valid auto-create via 6-key aice_splice
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/created.rs","code":"pub fn created() -> i32 { 7 }\n"}}}"#,
    ]);

    assert_eq!(frames.len(), 11);
    let tools = frames[1].as_object().unwrap().get("result").unwrap().as_object().unwrap().get("tools").unwrap().as_array().unwrap();
    let r_keys: Vec<&str> = tools[0].as_object().unwrap().get("inputSchema").unwrap().as_object().unwrap().get("properties").unwrap().as_object().unwrap().keys().map(String::as_str).collect();
    let s_keys: Vec<&str> = tools[1].as_object().unwrap().get("inputSchema").unwrap().as_object().unwrap().get("properties").unwrap().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(r_keys, vec!["glob", "lines", "path", "paths", "search", "symbol"]);
    assert_eq!(s_keys, vec!["code", "delete", "diff", "dryRun", "filePath", "symbol"]);

    let text_of = |f: &JsonValue| -> String {
        f.as_object()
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
    };
    let dir_txt = text_of(&frames[2]);
    assert!(dir_txt.contains("src/a.rs") && dir_txt.contains("src/b.py"), "dir list failed:\n{dir_txt}");
    let glob_txt = text_of(&frames[3]);
    assert!(glob_txt.contains("src/a.rs") && !glob_txt.contains("src/b.py"), "glob find failed:\n{glob_txt}");

    for (idx, frame) in frames.iter().enumerate().take(10).skip(4) {
        let code = frame.as_object().and_then(|o| o.get("error")).and_then(JsonValue::as_object).and_then(|e| e.get("code")).and_then(JsonValue::as_f64);
        assert_eq!(code, Some(-32602.0), "frames[{idx}] must return -32602: {frame:?}");
    }
    assert!(ws.0.join("src/created.rs").is_file(), "6-key aice_splice auto-create failed: {:?}", frames[10]);
}
