use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use aice_cli::cmd_verify::{
    DEFAULT_VERIFY_TIMEOUT_SECS, MAX_VERIFY_WALL_SECS, WatchdogVerdict, check_watchdog_deadline,
};
use aice_cli::mcp_schemas::{is_blocked_system_root, resolve_workspace_root};
use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_s08_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir temp");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("mkdir parent");
        }
        fs::write(p, body).expect("write fixture");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn aice_bin() -> &'static str {
    env!("CARGO_BIN_EXE_aice")
}

fn run_aice(cwd: &Path, args: &[&str], env_extra: &[(&str, &str)]) -> std::process::Output {
    let home = cwd.join(".aice_test_home");
    let _ = fs::create_dir_all(&home);
    let mut cmd = Command::new(aice_bin());
    cmd.args(args)
        .current_dir(cwd)
        .env("HOME", &home)
        .env("AICE_HOME", home.join(".aice"));
    for (k, v) in env_extra {
        cmd.env(k, v);
    }
    cmd.output().expect("run aice")
}

fn run_mcp(cwd: &Path, home: &Path, lines: &[&str]) -> (i32, Vec<JsonValue>, String) {
    let mut input = lines.join("\n");
    input.push('\n');
    let mut child = Command::new(aice_bin())
        .arg("mcp")
        .current_dir(cwd)
        .env("HOME", home)
        .env("AICE_HOME", home.join(".aice"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aice mcp");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait aice mcp");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let mut frames = Vec::new();
    for line in stdout.lines() {
        let t = line.trim();
        if !t.is_empty() {
            frames.push(parse_json(t).unwrap_or_else(|e| panic!("bad JSON frame: {e}\n{t}")));
        }
    }
    (out.status.code().unwrap_or(-1), frames, stderr)
}

fn resp_text(resp: &JsonValue) -> &str {
    resp.as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|a| a.first())
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
}

fn resp_is_error(resp: &JsonValue) -> bool {
    resp.as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
}

#[test]
fn verify_idle_watchdog_resets_on_stderr_honors_env_and_zero_disables() {
    let ws = TempDir::new("verify_watchdog");
    ws.write("aice.config.json", "{\"enabled\": true}\n");

    // 1. Active stderr-only emitter every 0.4s for ~2.4s under --timeout 1 MUST succeed (exit 0)
    let err_active = run_aice(
        ws.path(),
        &[
            "verify",
            "--timeout",
            "1",
            "python3 -c 'import sys, time\nfor i in range(6):\n print(f\"err-{i}\", file=sys.stderr, flush=True)\n time.sleep(0.4)'",
        ],
        &[],
    );
    assert_eq!(
        err_active.status.code(),
        Some(0),
        "stderr activity must reset idle watchdog, stdout={}, stderr={}",
        String::from_utf8_lossy(&err_active.stdout),
        String::from_utf8_lossy(&err_active.stderr)
    );

    // 2. AICE_VERIFY_TIMEOUT_SECS=1 env var: active passes, silent sleep dies with exit 124
    let env_active = run_aice(
        ws.path(),
        &[
            "verify",
            "python3 -c 'import time\nfor i in range(6):\n print(i, flush=True)\n time.sleep(0.4)'",
        ],
        &[("AICE_VERIFY_TIMEOUT_SECS", "1")],
    );
    assert_eq!(env_active.status.code(), Some(0), "env timeout should allow active emitter");

    let t0 = Instant::now();
    let env_hung = run_aice(
        ws.path(),
        &["verify", "python3 -c 'import time; time.sleep(15)'"],
        &[("AICE_VERIFY_TIMEOUT_SECS", "1")],
    );
    assert_eq!(env_hung.status.code(), Some(124), "env timeout must kill silent sleep with 124");
    assert!(t0.elapsed().as_secs_f64() < 4.5);

    // 3. --timeout 0 disables timeout even when AICE_VERIFY_TIMEOUT_SECS=1 is set
    let disabled = run_aice(
        ws.path(),
        &[
            "verify",
            "--timeout",
            "0",
            "python3 -c 'import time; time.sleep(1.3); print(\"ZERO_OK\", flush=True)'",
        ],
        &[("AICE_VERIFY_TIMEOUT_SECS", "1")],
    );
    assert_eq!(
        disabled.status.code(),
        Some(0),
        "--timeout 0 must disable watchdog, stdout={}",
        String::from_utf8_lossy(&disabled.stdout)
    );
}

#[cfg(unix)]
#[test]
fn symlinked_workspace_cli_find_search_read_and_gitignore_block_escapes() {
    use std::os::unix::fs::symlink;

    let outer = TempDir::new("symlink_cli");
    let real_repo = outer.path().join("real_repo");
    let outside = outer.path().join("outside");
    let link_repo = outer.path().join("link_repo");
    fs::create_dir_all(real_repo.join("src")).unwrap();
    fs::create_dir_all(real_repo.join("ignored_dir")).unwrap();
    fs::create_dir_all(&outside).unwrap();

    fs::write(real_repo.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    fs::write(real_repo.join(".gitignore"), "ignored_dir/\n*.log\n").unwrap();
    fs::write(
        real_repo.join("src/main.rs"),
        "pub fn greet_symlink_workspace() -> &'static str { \"hello\" }\n",
    )
    .unwrap();
    fs::write(real_repo.join("ignored_dir/skip.rs"), "pub fn ignored_fn() {}\n").unwrap();
    fs::write(real_repo.join("debug.log"), "noisy_log_line\n").unwrap();
    fs::write(outside.join("secret.txt"), "TOP_SECRET_ESCAPE_PAYLOAD\n").unwrap();
    fs::write(outside.join("evil.gitignore"), "main.rs\n").unwrap();

    symlink(outside.join("secret.txt"), real_repo.join("src/leak_file.txt")).unwrap();
    symlink(&outside, real_repo.join("src/leak_dir")).unwrap();
    symlink(outside.join("evil.gitignore"), real_repo.join("src/.gitignore")).unwrap();
    symlink(&real_repo, &link_repo).unwrap();

    // 1. `aice find` inside symlinked root returns real files & respects .gitignore & skips escapes
    let find_out = run_aice(&link_repo, &["find"], &[]);
    assert_eq!(
        find_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&find_out.stderr)
    );
    let find_s = String::from_utf8_lossy(&find_out.stdout);
    assert!(find_s.contains("src/main.rs"), "expected src/main.rs in find output: {find_s}");
    assert!(!find_s.contains("skip.rs"), "ignored_dir must stay ignored: {find_s}");
    assert!(!find_s.contains("debug.log"), "*.log must stay ignored: {find_s}");
    assert!(!find_s.contains("secret.txt") && !find_s.contains("leak_"), "escapes leaked: {find_s}");

    // 2. `aice search` inside symlinked root finds code & never leaks outside secrets
    let search_out = run_aice(&link_repo, &["search", "greet_symlink_workspace"], &[]);
    assert_eq!(search_out.status.code(), Some(0));
    let search_s = String::from_utf8_lossy(&search_out.stdout);
    assert!(search_s.contains("greet_symlink_workspace"), "search_s={search_s}");

    let leak_search = run_aice(&link_repo, &["search", "TOP_SECRET_ESCAPE_PAYLOAD"], &[]);
    let leak_search_s = String::from_utf8_lossy(&leak_search.stdout);
    assert!(!leak_search_s.contains("TOP_SECRET_ESCAPE_PAYLOAD"), "leaked secret via search: {leak_search_s}");

    // 3. `aice read` inside symlinked root reads real file & blocks escaping symlink
    let read_out = run_aice(&link_repo, &["read", "src/main.rs"], &[]);
    assert_eq!(read_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&read_out.stdout).contains("greet_symlink_workspace"));

    let leak_read = run_aice(&link_repo, &["read", "src/leak_file.txt"], &[]);
    assert_ne!(leak_read.status.code(), Some(0), "escaping symlink read must fail");
    assert!(!String::from_utf8_lossy(&leak_read.stdout).contains("TOP_SECRET_ESCAPE_PAYLOAD"));

    let leak_find = run_aice(&link_repo, &["find", "src/leak_dir"], &[]);
    assert_ne!(leak_find.status.code(), Some(0), "escaping symlink dir find must fail");
}

#[cfg(unix)]
#[test]
fn mcp_workspace_root_neutral_symlink_disabled_and_system_root_guards() {
    use std::os::unix::fs::symlink;

    let outer = TempDir::new("mcp_root");
    let home = outer.path().join("fake_home");
    let real_en = outer.path().join("real_en");
    let link_en = outer.path().join("link_en");
    let ws_dis = outer.path().join("ws_dis");
    let link_dis = outer.path().join("link_dis");
    let link_etc = outer.path().join("link_etc");
    let outside = outer.path().join("outside");

    for d in [&home, &real_en.join("src"), &ws_dis.join("src"), &outside] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(home.join("stray.txt"), "home_stray\n").unwrap();
    fs::write(real_en.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    fs::write(real_en.join("src/lib.rs"), "pub fn mcp_symlink_ok() -> u32 { 42 }\n").unwrap();
    fs::write(ws_dis.join("aice.config.json"), "{\"enabled\": false}\n").unwrap();
    fs::write(ws_dis.join("src/dis.rs"), "pub fn disabled_fn() {}\n").unwrap();
    fs::write(outside.join("secret.txt"), "SECRET_OUTSIDE_MCP\n").unwrap();

    symlink(outside.join("secret.txt"), real_en.join("src/leak.txt")).unwrap();
    symlink(&real_en, &link_en).unwrap();
    symlink(&ws_dis, &link_dis).unwrap();
    symlink("/etc", &link_etc).unwrap();

    // 1. Neutral launch ($HOME) honors workspaceFolders pointing to a symlinked enabled repo
    let link_en_uri = format!("file://{}", link_en.display());
    let init_symlink = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2024-11-05","workspaceFolders":[{{"uri":"{link_en_uri}","name":"repo"}}]}}}}"#
    );
    let (code, frames, stderr) = run_mcp(
        &home,
        &home,
        &[
            &init_symlink,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["src/lib.rs"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"filesOnly":true,"path":"."}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["src/leak.txt"]}}}"#,
        ],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    // Strict 2-tool MCP check
    let tools = frames[1]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap();
    let tool_names: Vec<&str> = tools
        .iter()
        .map(|t| t.as_object().unwrap().get("name").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(tool_names, vec!["aice_read", "aice_splice"]);
    // Read + find in symlinked workspace work cleanly
    assert!(!resp_is_error(&frames[2]), "read in symlinked root failed: {:?}", frames[2]);
    assert!(resp_text(&frames[2]).contains("mcp_symlink_ok"));
    assert!(!resp_is_error(&frames[3]), "find in symlinked root failed: {:?}", frames[3]);
    assert!(resp_text(&frames[3]).contains("src/lib.rs"));
    assert!(!resp_text(&frames[3]).contains("leak.txt"));
    // Escaping symlink inside symlinked workspace MUST fail
    assert!(resp_is_error(&frames[4]), "escaping symlink in MCP must error: {:?}", frames[4]);
    assert!(!resp_text(&frames[4]).contains("SECRET_OUTSIDE_MCP"));

    // 2. Disabled launch_cwd + enabled workspaceFolders/rootUri:
    //    do NOT wedge the session! Relative targets fail closed with Disabled,
    //    while explicit targets inside the enabled session root succeed.
    let en_uri = format!("file://{}", real_en.display());
    let init_dis_launch = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"rootUri":"{en_uri}","workspaceFolders":[{{"uri":"{en_uri}"}}]}}}}"#
    );
    let explicit_en = real_en.join("src/lib.rs");
    let explicit_call = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"targets":["{}"]}}}}}}"#,
        explicit_en.display()
    );
    let (code_d, frames_d, _) = run_mcp(
        &ws_dis,
        &home,
        &[
            &init_dis_launch,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["src/lib.rs"]}}}"#,
            &explicit_call,
        ],
    );
    assert_eq!(code_d, 0);
    let init_instr = frames_d[0]
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("instructions")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert!(
        init_instr.contains("aice_read") && init_instr.contains("aice_splice"),
        "instructions must retain tool names: {init_instr}"
    );
    assert!(resp_is_error(&frames_d[1]), "relative target from disabled launch_cwd must fail closed: {:?}", frames_d[1]);
    let err_txt = resp_text(&frames_d[1]);
    assert!(
        err_txt.contains("enabled") && err_txt.contains("aice enable"),
        "disabled launch_cwd tool error should explain why & fix: {err_txt}"
    );
    assert!(!resp_is_error(&frames_d[2]), "explicit target inside enabled session root must NOT be wedged: {:?}", frames_d[2]);
    assert!(resp_text(&frames_d[2]).contains("mcp_symlink_ok"), "expected enabled file content: {}", resp_text(&frames_d[2]));

    // 3. Hostile falsification: neutral launch + disabled explicit root (direct & symlink) MUST be rejected/blocked
    for bad_dis in [&ws_dis, &link_dis] {
        let dis_uri = format!("file://{}", bad_dis.display());
        let params = parse_json(&format!(r#"{{"rootUri":"{dis_uri}"}}"#)).unwrap();
        assert_eq!(
            resolve_workspace_root(Some(&params), &home),
            None,
            "disabled explicit root must be rejected: {}",
            bad_dis.display()
        );
        let init_bad_dis = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"rootUri":"{dis_uri}"}}}}"#
        );
        let (c_bd, f_bd, _) = run_mcp(
            &home,
            &home,
            &[
                &init_bad_dis,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"targets":["stray.txt"]}}}"#,
            ],
        );
        assert_eq!(c_bd, 0);
        assert!(
            resp_is_error(&f_bd[1]) && resp_text(&f_bd[1]).contains("enabled"),
            "explicit disabled root from neutral dir must block tool calls cleanly: {:?}",
            f_bd[1]
        );
    }

    // 4. Hostile falsification: /, /etc, /var/log, /mnt/<drive>, /mnt/<drive>/Windows, symlink->/etc, nonexistent
    let link_etc_uri = format!("file://{}", link_etc.display());
    for bad_uri in [
        "file:///",
        "file:///etc",
        "file:///var/log",
        "file:///mnt/c",
        "file:///mnt/d/",
        "file:///mnt/c/Windows",
        "file:///mnt/c/Windows/System32",
        "file:///nonexistent_aice_step08_path_xyz",
        link_etc_uri.as_str(),
    ] {
        let params = parse_json(&format!(r#"{{"rootUri":"{bad_uri}"}}"#)).unwrap();
        assert_eq!(
            resolve_workspace_root(Some(&params), &home),
            None,
            "blocked/nonexistent root must return None: {bad_uri}"
        );
    }

    // 5. Direct hostile system-root guard checks (independent of whether /mnt/c exists on host)
    for blocked in [
        "/",
        "/etc",
        "/etc/ssh",
        "/var/log",
        "/VAR/LOG/syslog",
        "/mnt",
        "/mnt/wsl",
        "/mnt/c",
        "/mnt/d/",
        "/mnt/c/Windows",
        "/mnt/c/Windows/System32",
        "/mnt/Z/WINDOWS/system32",
    ] {
        assert!(is_blocked_system_root(Path::new(blocked)), "must block {blocked}");
    }
    assert!(
        !is_blocked_system_root(Path::new("/mnt/c/Users/dev/project")),
        "normal WSL workspace under /mnt/c/Users/... must be allowed"
    );
}

#[test]
fn verify_watchdog_defaults_and_wall_clock_ceiling_falsification() {
    assert_eq!(DEFAULT_VERIFY_TIMEOUT_SECS, 60);
    assert_eq!(MAX_VERIFY_WALL_SECS, 600);

    let idle = Duration::from_secs(60);
    let wall = Duration::from_secs(MAX_VERIFY_WALL_SECS);
    // Active at 599s with recent byte output at 598.5s -> still running
    assert_eq!(
        check_watchdog_deadline(599_000, 598_500, idle, wall),
        WatchdogVerdict::Running
    );
    // Continuous output reaching 600s wall-clock ceiling -> MUST kill with WallCeilingTimedOut
    assert_eq!(
        check_watchdog_deadline(600_000, 599_900, idle, wall),
        WatchdogVerdict::WallCeilingTimedOut
    );
    // 60s silence at 65s elapsed (last activity at 5s) -> IdleTimedOut
    assert_eq!(
        check_watchdog_deadline(65_000, 5_000, idle, wall),
        WatchdogVerdict::IdleTimedOut
    );
}

#[test]
fn mcp_nonblocking_roots_list_and_multi_root_routing() {
    let dir = TempDir::new("mcp_multi_roots");
    let home = dir.path().join("home");
    let neutral = dir.path().join("neutral");
    let root_a = dir.path().join("ws_a");
    let root_b = dir.path().join("ws_b");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&neutral).unwrap();
    fs::create_dir_all(root_a.join("src")).unwrap();
    fs::create_dir_all(root_b.join("src")).unwrap();
    fs::write(root_a.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    fs::write(root_b.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
    fs::write(root_a.join("src/a.rs"), "pub fn from_a() -> i32 { 1 }\n").unwrap();
    fs::write(root_b.join("src/b.rs"), "pub fn from_b() -> i32 { 2 }\n").unwrap();

    let uri_a = format!("file://{}", root_a.display());
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{"roots":{"listChanged":true}}}}"#;
    let initialized = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let roots_resp = format!(
        r#"{{"jsonrpc":"2.0","id":900001,"result":{{"roots":[{{"uri":"{uri_a}","name":"a"}}]}}}}"#
    );
    let read_a = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.rs"}}}"#;
    let uri_b = format!("file://{}", root_b.display());
    let roots_changed = r#"{"jsonrpc":"2.0","method":"notifications/roots/list_changed"}"#;
    let roots_resp2 = format!(
        r#"{{"jsonrpc":"2.0","id":900002,"result":{{"roots":[{{"uri":"{uri_a}"}},{{"uri":"{uri_b}"}}]}}}}"#
    );
    let read_b = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"path":"{}"}}}}}}"#,
        root_b.join("src/b.rs").display()
    );

    let (code, frames, _) = run_mcp(
        &neutral,
        &home,
        &[init, initialized, &roots_resp, read_a, roots_changed, &roots_resp2, &read_b],
    );
    assert_eq!(code, 0);
    // Should include: init resp(id=1), roots/list req(id="aice-roots-1"), read_a resp(id=2), roots/list req(id="aice-roots-2"), read_b resp(id=3)
    fn jstr<'a>(f: &'a JsonValue, k: &str) -> Option<&'a str> {
        f.as_object().and_then(|o| o.get(k)).and_then(JsonValue::as_str)
    }
    fn jfield<'a>(f: &'a JsonValue, k: &str) -> Option<&'a JsonValue> {
        f.as_object().and_then(|o| o.get(k))
    }
    assert!(frames.iter().any(|f| jstr(f, "method") == Some("roots/list")), "expected non-blocking roots/list request: {frames:?}");
    assert!(!frames.iter().any(|f| jfield(f, "error").is_some()), "roots/list response frames must NOT trigger -32600 errors: {frames:?}");
    let resp_a = frames.iter().find(|f| jfield(f, "id").and_then(JsonValue::as_i64) == Some(2)).expect("id=2");
    assert!(!resp_is_error(resp_a), "read_a failed: {resp_a:?}");
    assert!(resp_text(resp_a).contains("from_a"), "expected from_a in {resp_a:?}");
    let resp_b = frames.iter().find(|f| jfield(f, "id").and_then(JsonValue::as_i64) == Some(3)).expect("id=3");
    assert!(!resp_is_error(resp_b), "read_b failed: {resp_b:?}");
    assert!(resp_text(resp_b).contains("from_b"), "expected from_b in {resp_b:?}");
}

#[test]
fn verify_m4_disabled_guard_builtins_after_flags_fd_drain_and_failure_telemetry() {
    let dir = TempDir::new("verify_m4");
    dir.write("aice.config.json", "{\"enabled\": false}\n");
    let tel = dir.path().join("telemetry/gains.jsonl");
    let err_log = dir.path().join("telemetry/errors.jsonl");
    let tel_str = tel.to_string_lossy().into_owned();

    // 1. Disabled workspace MUST fail closed with exit 1 and NOT spawn child
    let dis_marker = dir.path().join("should_not_exist");
    let dis_cmd = format!("touch {}", dis_marker.display());
    let dis = run_aice(dir.path(), &["verify", "-c", &dis_cmd], &[("AICE_TELEMETRY_PATH", &tel_str)]);
    assert_eq!(dis.status.code(), Some(1));
    assert!(!dis_marker.exists(), "verify must NOT spawn child when enabled=false");

    // Enable workspace
    dir.write("aice.config.json", "{\"enabled\": true}\n");

    // 2. Builtin `cd` + `export` + `--raw` AFTER `-c` MUST work cleanly (no `exec cd` failure)
    let builtin_out = run_aice(
        dir.path(),
        &["verify", "-c", "cd /tmp && export AICE_B=ok && printf '%s' \"$AICE_B\"", "--raw", "--timeout", "10"],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(builtin_out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&builtin_out.stderr));
    assert_eq!(String::from_utf8_lossy(&builtin_out.stdout), "ok");

    // 3. Inherited FD background daemon MUST NOT hang verify
    let t0 = Instant::now();
    let daemon = run_aice(
        dir.path(),
        &["verify", "--raw", "-c", "(sleep 5) & echo daemon_done"],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    let elapsed = t0.elapsed();
    assert_eq!(daemon.status.code(), Some(0));
    assert!(elapsed < Duration::from_secs(3), "verify hung on inherited FD daemon: {elapsed:?}");
    assert!(String::from_utf8_lossy(&daemon.stdout).contains("daemon_done"));

    // 4. Failing command MUST NOT contaminate gains.jsonl with positive saved_tokens, and MUST log errors.jsonl
    let before_gains = fs::read_to_string(&tel).unwrap_or_default();
    let before_lines = before_gains.lines().count();
    let fail = run_aice(
        dir.path(),
        &["verify", "-c", "echo fail_msg && exit 2"],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(fail.status.code(), Some(2));
    let after_gains = fs::read_to_string(&tel).unwrap_or_default();
    assert_eq!(
        after_gains.lines().count(),
        before_lines,
        "failed verify must NOT append positive savings to gains.jsonl: {after_gains}"
    );
    let errs = fs::read_to_string(&err_log).expect("errors.jsonl must exist after verify failure");
    assert!(errs.contains("\"operation\":\"verify\""), "expected verify failure in errors.jsonl: {errs}");
}
