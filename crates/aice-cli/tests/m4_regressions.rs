use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::count_cl100k;

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_m4_reg_{tag}_{}_{}",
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

fn run_mcp(cwd: &Path, lines: &[&str], env_extra: &[(&str, &str)]) -> (i32, Vec<JsonValue>, String) {
    let home = cwd.join(".aice_test_home");
    let _ = fs::create_dir_all(&home);
    let mut input = lines.join("\n");
    input.push('\n');
    let mut cmd = Command::new(aice_bin());
    cmd.arg("mcp")
        .current_dir(cwd)
        .env("HOME", &home)
        .env("AICE_HOME", home.join(".aice"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env_extra {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn aice mcp");
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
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
fn cli_search_files_boolean_and_find_type_d_and_f() {
    let dir = TempDir::new("search_find");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/alpha/one.rs", "pub fn needle_sym() -> i32 { 1 }\n");
    dir.write("src/beta/two.ts", "export const needle_sym = 2;\n");
    dir.write("src/beta/plain.txt", "nothing here\n");

    // `aice search --files` acts as boolean `--files-with-matches`
    let s = run_aice(dir.path(), &["search", "--files", "needle_sym", "src"], &[]);
    assert_eq!(s.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&s.stderr));
    let s_out = String::from_utf8_lossy(&s.stdout);
    assert!(s_out.contains("one.rs") && s_out.contains("two.ts"), "got: {s_out}");
    assert!(!s_out.contains("plain.txt"), "got: {s_out}");
    assert!(!s_out.contains("pub fn needle_sym"), "--files should emit file list only, got: {s_out}");

    // `aice find -type d` lists directories only
    let fd = run_aice(dir.path(), &["find", "-type", "d", "src"], &[]);
    assert_eq!(fd.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&fd.stderr));
    let fd_out = String::from_utf8_lossy(&fd.stdout);
    assert!(fd_out.contains("alpha") && fd_out.contains("beta"), "expected dirs in: {fd_out}");
    assert!(!fd_out.contains("one.rs") && !fd_out.contains("two.ts"), "dirs-only must exclude files: {fd_out}");

    // `aice find --type=f` lists files only
    let ff = run_aice(dir.path(), &["find", "--type=f", "src"], &[]);
    assert_eq!(ff.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&ff.stderr));
    let ff_out = String::from_utf8_lossy(&ff.stdout);
    assert!(ff_out.contains("one.rs") && ff_out.contains("two.ts"), "expected files in: {ff_out}");
}

#[test]
fn cli_gain_interactive_all_reset_removed_routing_and_ephemeral_filtering() {
    let dir = TempDir::new("gain_m4");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/lib.rs", "pub fn x() {}\n");

    let home = dir.path().join(".aice_test_home");
    let tel_dir = home.join(".aice/telemetry");
    fs::create_dir_all(&tel_dir).unwrap();

    // Seed gains.jsonl using a real `aice read` event (under /tmp), plus a duplicated non-ephemeral /home/user/proj copy
    let rd = run_aice(dir.path(), &["read", "src/lib.rs"], &[]);
    assert_eq!(rd.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&rd.stderr));
    let gains = tel_dir.join("gains.jsonl");
    let routing = tel_dir.join("routing.jsonl");
    let real_line = fs::read_to_string(&gains).expect("real gains.jsonl").lines().next().expect("line").to_owned();
    let ws_str = dir.path().canonicalize().unwrap_or_else(|_| dir.path().to_path_buf());
    let non_ephem_line = real_line.replace(&ws_str.to_string_lossy().into_owned(), "/home/user/proj");
    fs::write(&gains, format!("{real_line}\n{non_ephem_line}\n")).unwrap();
    fs::write(
        &routing,
        "{\"timestamp\":1,\"agent\":\"claude\",\"tool\":\"Read\",\"action\":\"deny\",\"reason\":\"native\",\"workspace\":\"/home/user/proj\"}\n",
    )
    .unwrap();

    // Without AICE_HOME / AICE_TELEMETRY_PATH override and without --all, ephemeral /tmp workspace is dropped
    let g_def = Command::new(aice_bin())
        .args(["gain", "--json"])
        .current_dir(dir.path())
        .env("HOME", &home)
        .env_remove("AICE_HOME")
        .env_remove("AICE_TELEMETRY_PATH")
        .output()
        .expect("run aice gain");
    assert_eq!(g_def.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&g_def.stderr));
    let v_def = parse_json(&String::from_utf8_lossy(&g_def.stdout)).unwrap();
    let total_def = v_def
        .as_object()
        .and_then(|o| o.get("totalOperations"))
        .and_then(JsonValue::as_f64);
    assert_eq!(total_def, Some(1.0), "ephemeral /tmp record should be dropped by default: {v_def:?}");

    // With `--all`, ephemeral /tmp record IS included
    let g_all = Command::new(aice_bin())
        .args(["gain", "--all", "--json"])
        .current_dir(dir.path())
        .env("HOME", &home)
        .env_remove("AICE_HOME")
        .env_remove("AICE_TELEMETRY_PATH")
        .output()
        .expect("run aice gain --all");
    assert_eq!(g_all.status.code(), Some(0));
    let v_all = parse_json(&String::from_utf8_lossy(&g_all.stdout)).unwrap();
    let total_all = v_all
        .as_object()
        .and_then(|o| o.get("totalOperations"))
        .and_then(JsonValue::as_f64);
    assert_eq!(total_all, Some(2.0), "--all must include ephemeral records: {v_all:?}");

    // Retired `-i` / `--interactive` flag on `gain` MUST be hard-rejected (use `--all`)
    let g_i = run_aice(dir.path(), &["gain", "-i"], &[]);
    assert_eq!(g_i.status.code(), Some(1), "gain -i must fail cleanly");
    assert!(String::from_utf8_lossy(&g_i.stderr).contains("--all"));
    let g_all_txt = run_aice(dir.path(), &["gain", "--all"], &[]);
    assert_eq!(g_all_txt.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&g_all_txt.stderr));
    let txt_all = String::from_utf8_lossy(&g_all_txt.stdout);
    assert!(txt_all.contains("Routing") || txt_all.contains("routing") || txt_all.contains("AICE"), "got: {txt_all}");

    // `--reset -y --json` removes routing.jsonl too and reports removedRouting
    let g_rst = run_aice(dir.path(), &["gain", "--reset", "-y", "--json"], &[]);
    assert_eq!(g_rst.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&g_rst.stderr));
    let v_rst = parse_json(&String::from_utf8_lossy(&g_rst.stdout)).unwrap();
    assert_eq!(
        v_rst.as_object().and_then(|o| o.get("removedRouting")).and_then(JsonValue::as_bool),
        Some(true),
        "expected removedRouting: true in {v_rst:?}"
    );
    assert!(!routing.exists(), "routing.jsonl must be removed on reset");
}

#[test]
fn quoted_heredoc_headers_spaced_paths_mcp_glob_ext_search_errors_and_schema_tokens() {
    let dir = TempDir::new("quoted_mcp_m4");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("src/my file.rs", "pub fn alpha_hit() {}\n");
    dir.write("src/other file.ts", "export const alpha_hit = 1;\n");

    // 1. CLI splice with quoted heredoc header for spaced filename
    let splice_stream = "=== \"src/my file.rs\":eof ===\npub fn appended_fn() {}\n";
    let mut child = Command::new(aice_bin())
        .args(["splice", "--stdin"])
        .current_dir(dir.path())
        .env("HOME", dir.path().join(".aice_test_home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(splice_stream.as_bytes()).unwrap();
    drop(child.stdin.take());
    let sp_out = child.wait_with_output().unwrap();
    assert_eq!(sp_out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&sp_out.stderr));
    assert!(fs::read_to_string(dir.path().join("src/my file.rs")).unwrap().contains("appended_fn"));

    // 2. CLI read with quoted spaced target spec
    let rd_out = run_aice(dir.path(), &["read", "\"src/my file.rs\":appended_fn"], &[]);
    assert_eq!(rd_out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&rd_out.stderr));
    assert!(String::from_utf8_lossy(&rd_out.stdout).contains("appended_fn"));

    // 3. MCP: glob+search, spaced paths[], pruned `ext` rejection, and parse/dispatch errors logged to errors.jsonl
    let tel_path = dir.path().join("tel/gains.jsonl");
    let err_path = dir.path().join("tel/errors.jsonl");
    let tel_str = tel_path.to_string_lossy().into_owned();
    let (code, frames, _) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"alpha_hit","glob":"*.rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"alpha_hit","glob":"*.ts"}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/my file.rs","src/other file.ts"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"unknown_mcp_method"}"#,
            r#"{invalid json frame"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#,
        ],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(code, 0);
    assert_eq!(frames.len(), 6);
    assert!(!resp_is_error(&frames[0]) && resp_text(&frames[0]).contains("// #1") && resp_text(&frames[0]).contains("my file.rs") && !resp_text(&frames[0]).contains("// #2"));
    assert!(!resp_is_error(&frames[1]) && resp_text(&frames[1]).contains("// #1") && resp_text(&frames[1]).contains("other file.ts") && !resp_text(&frames[1]).contains("// #2"));
    assert!(!resp_is_error(&frames[2]) && resp_text(&frames[2]).contains("appended_fn") && resp_text(&frames[2]).contains("alpha_hit"));
    assert!(frames[3].as_object().and_then(|o| o.get("error")).is_some());
    assert!(frames[4].as_object().and_then(|o| o.get("error")).is_some());

    let errs = fs::read_to_string(&err_path).expect("MCP errors must log to errors.jsonl");
    assert!(
        errs.contains("\"operation\":\"mcp\"") && errs.contains("Method not found") && errs.contains("Parse error"),
        "got errors.jsonl: {errs}"
    );

    // 4. Slim 6+6 MCP schema stays tiny (<= 220 cl100k tokens) and exposes ONLY canonical intent keys
    let tools_res = frames[5].as_object().and_then(|o| o.get("result")).expect("tools/list result");
    let tools_arr = tools_res.as_object().and_then(|o| o.get("tools")).expect("tools array");
    let tools_json = tools_arr.to_compact_string();
    let tokens = count_cl100k(&tools_json);
    assert!(tokens <= 220, "slim MCP tools schema exceeded 220 cl100k tokens: {tokens}");
    for param in ["glob", "lines", "path", "paths", "search", "symbol", "code", "delete", "diff", "dryRun", "filePath"] {
        assert!(tools_json.contains(param), "missing slim MCP schema param `{param}` in {tools_json}");
    }
    for pruned in ["filesOnly", "filesWithMatches", "maxTokens", "contextLines", "preserveDocs"] {
        assert!(!tools_json.contains(pruned), "pruned param `{pruned}` leaked into {tools_json}");
    }
}

#[test]
fn verify_timeout_kills_pgid_grandchild_and_source_builtin_works() {
    let dir = TempDir::new("verify_pgid_source");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("helper.sh", "TEST_SRC_VAL=\"from_bash_source\"\n");

    // 1. `source ./helper.sh` works cleanly via bash fallback (not failing under dash)
    let src_out = run_aice(
        dir.path(),
        &["verify", "--raw", "source ./helper.sh && echo $TEST_SRC_VAL"],
        &[],
    );
    assert_eq!(
        src_out.status.code(),
        Some(0),
        "source builtin failed: stderr={}",
        String::from_utf8_lossy(&src_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&src_out.stdout).contains("from_bash_source"),
        "stdout={}",
        String::from_utf8_lossy(&src_out.stdout)
    );

    // 2. Timeout kill terminates entire process group (including grandchild process)
    let child_out = run_aice(
        dir.path(),
        &[
            "verify",
            "--timeout",
            "1",
            "python3 -c 'import subprocess, time; p = subprocess.Popen([\"sleep\", \"30\"]); print(f\"CHILD_PID={p.pid}\", flush=True); time.sleep(30)'",
        ],
        &[],
    );
    assert_eq!(child_out.status.code(), Some(124));
    let stdout = String::from_utf8_lossy(&child_out.stdout);
    let pid_line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("CHILD_PID="))
        .expect("expected CHILD_PID in verify stdout");
    let child_pid: u32 = pid_line.trim().parse().expect("numeric child pid");

    #[cfg(target_os = "linux")]
    {
        let proc_stat = PathBuf::from(format!("/proc/{child_pid}/stat"));
        let mut alive = true;
        for _ in 0..20 {
            match fs::read_to_string(&proc_stat) {
                Err(_) => {
                    alive = false;
                    break;
                }
                Ok(st) if st.contains(") Z ") => {
                    alive = false;
                    break;
                }
                Ok(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
            }
        }
        assert!(!alive, "grandchild PID {child_pid} survived PGID kill");
    }
}

#[test]
fn mcp_splice_diff_json_colon_filename_and_mcp_read_glob_ext_and_search_i_slash() {
    let dir = TempDir::new("gate2_m4");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("v1:config.rs", "pub fn port() -> u16 { 80 }\n");
    dir.write("app.rs", "pub fn val() -> i32 { 1 }\n");
    dir.write("src/alpha.rs", "pub fn match_tok() {}\n");
    dir.write("src/alpha.ts", "export const match_tok = 1;\n");
    dir.write("src/beta.rs", "pub fn match_tok() {}\n");
    dir.write(
        "src/routes.ts",
        "app.get('/api/v1/users', h1);\napp.get('/API/V1/Users', h2);\n",
    );

    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"app.rs","symbol":"val","code":"pub fn val() -> i32 { 2 }","dryRun":true,"diff":false}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"app.rs","symbol":"val","code":"pub fn val() -> i32 { 3 }","dryRun":true,"json":true}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","symbol":"port","code":"pub fn port() -> u16 { 443 }"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"match_tok","glob":"src/*alpha*.rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"match_tok","glob":"*.none"}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*.rs"}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 6);

    // 1. diff:false overrides dryRun default diff; pruned MCP `json` key returns -32602
    assert!(!resp_is_error(&frames[0]), "{:?}", frames[0]);
    assert!(!resp_text(&frames[0]).contains("--- a/app.rs"), "diff:false should suppress unified diff: {}", resp_text(&frames[0]));
    assert!(frames[1].as_object().and_then(|o| o.get("error")).is_some(), "pruned MCP json key must return -32602: {:?}", frames[1]);

    // 2. Existing colon filename `v1:config.rs` splices cleanly via MCP and CLI
    assert!(!resp_is_error(&frames[2]), "colon filename MCP splice failed: {:?}", frames[2]);
    assert!(fs::read_to_string(dir.path().join("v1:config.rs")).unwrap().contains("443"));
    let cli_colon = run_aice(
        dir.path(),
        &["splice", "v1:config.rs", "-s", "port", "-c", "pub fn port() -> u16 { 8080 }"],
        &[],
    );
    assert_eq!(cli_colon.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli_colon.stderr));
    assert!(fs::read_to_string(dir.path().join("v1:config.rs")).unwrap().contains("8080"));

    // 3. glob with search scopes matches cleanly
    assert!(!resp_is_error(&frames[3]), "{:?}", frames[3]);
    let t3 = resp_text(&frames[3]);
    assert!(t3.contains("// #1") && t3.contains("alpha.rs"), "expected alpha.rs: {t3}");
    assert!(!t3.contains("// #2"), "glob leaked extra search hit: {t3}");

    // Unmatched glob matches nothing cleanly
    let t4 = resp_text(&frames[4]);
    assert!(!t4.contains("alpha.rs") && !t4.contains("alpha.ts"), "disjoint glob should match zero files: {t4}");

    // Bare `glob: "*.rs"` without search routes to file discovery, not literal "*.rs" content search
    assert!(!resp_is_error(&frames[5]), "{:?}", frames[5]);
    let t5 = resp_text(&frames[5]);
    assert!(t5.contains("alpha.rs") && t5.contains("beta.rs") && !t5.contains("alpha.ts"), "glob find failed: {t5}");

    // 4. `aice search -i /api/v1/users` does not treat `/users` as regex flags
    let sr = run_aice(dir.path(), &["search", "-i", "/api/v1/users", "src"], &[]);
    assert_eq!(sr.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&sr.stderr));
    let sr_out = String::from_utf8_lossy(&sr.stdout);
    assert!(sr_out.contains("h1") && sr_out.contains("h2"), "expected both routes in: {sr_out}");

    let sr_rx = run_aice(dir.path(), &["search", "-i", "/api\\/v1\\/users/m", "src"], &[]);
    assert_eq!(sr_rx.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&sr_rx.stderr));
    let sr_rx_out = String::from_utf8_lossy(&sr_rx.stdout);
    assert!(sr_rx_out.contains("h1") && sr_rx_out.contains("h2"), "expected both routes for /regex/m in: {sr_rx_out}");
}

#[test]
fn splice_diff_without_dry_run_never_prints_dry_run_and_json_hunk_emits_real_diff() {
    let dir = TempDir::new("splice_diff_json");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    dir.write("v1:config.rs", "pub fn cfg() -> i32 { 1 }\n");
    dir.write("cli.rs", "pub fn c() -> i32 { 1 }\n");

    // 1. CLI --diff --json without --dry-run modifies disk, emits real diff + clean snippets (no raw <<<===>>>)
    let cli_j0 = run_aice(
        dir.path(),
        &["splice", "v1:config.rs", "--diff", "--json", "-c", "<<<\npub fn cfg() -> i32 { 1 }\n===\npub fn cfg() -> i32 { 2 }\n>>>"],
        &[],
    );
    assert_eq!(cli_j0.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli_j0.stderr));
    let j0 = parse_json(&String::from_utf8_lossy(&cli_j0.stdout)).expect("valid splice json");
    let obj0 = j0.as_object().expect("json obj");
    assert_eq!(obj0.get("dryRun").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(
        obj0.get("originalSnippet").and_then(JsonValue::as_str),
        Some("pub fn cfg() -> i32 { 1 }"),
        "raw obj={obj0:?}"
    );
    assert_eq!(
        obj0.get("newSnippet").and_then(JsonValue::as_str),
        Some("pub fn cfg() -> i32 { 2 }"),
        "raw obj={obj0:?}"
    );
    let diff0 = obj0.get("diff").and_then(JsonValue::as_str).unwrap_or("");
    assert!(diff0.contains("-pub fn cfg() -> i32 { 1 }") && diff0.contains("+pub fn cfg() -> i32 { 2 }"), "diff0={diff0}");

    // 2. MCP diff:true without dryRun modifies disk & MUST NOT print `[Dry Run]`; dryRun:true leaves disk unchanged
    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","code":"<<<\npub fn cfg() -> i32 { 2 }\n===\npub fn cfg() -> i32 { 3 }\n>>>","diff":true}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","code":"<<<\npub fn cfg() -> i32 { 3 }\n===\npub fn cfg() -> i32 { 99 }\n>>>","dryRun":true,"diff":true}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 2);
    assert!(!resp_is_error(&frames[0]), "{:?}", frames[0]);
    let txt1 = resp_text(&frames[0]);
    assert!(!txt1.contains("[Dry Run]"), "live diff=true splice must NOT print [Dry Run]: {txt1}");
    assert!(txt1.contains("+pub fn cfg() -> i32 { 3 }") && txt1.contains("Successfully spliced"), "txt1={txt1}");
    assert!(fs::read_to_string(dir.path().join("v1:config.rs")).unwrap().contains("{ 3 }"));

    assert!(!resp_is_error(&frames[1]), "{:?}", frames[1]);
    let txt2 = resp_text(&frames[1]);
    assert!(txt2.contains("+pub fn cfg() -> i32 { 99 }"), "txt2={txt2}");
    assert!(fs::read_to_string(dir.path().join("v1:config.rs")).unwrap().contains("{ 3 }"));

    // 4. CLI `aice splice --diff` (without `--dry-run`) writes disk and never prints `[Dry Run]`
    let cli_diff = run_aice(
        dir.path(),
        &["splice", "cli.rs", "--diff", "-c", "<<<\npub fn c() -> i32 { 1 }\n===\npub fn c() -> i32 { 7 }\n>>>"],
        &[],
    );
    assert_eq!(cli_diff.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli_diff.stderr));
    let cli_out = String::from_utf8_lossy(&cli_diff.stdout);
    assert!(!cli_out.contains("[Dry Run]"), "CLI --diff without --dry-run must NOT print [Dry Run]: {cli_out}");
    assert!(cli_out.contains("+pub fn c() -> i32 { 7 }"));
    assert!(fs::read_to_string(dir.path().join("cli.rs")).unwrap().contains("{ 7 }"));
}

#[test]
fn mcp_read_accepts_two_int_arrays_inside_ranges_and_rejects_invalid_shapes() {
    let dir = TempDir::new("mcp_ranges_2int");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    let mut lines = String::new();
    for i in 1..=180 {
        lines.push_str(&format!("pub fn row_{i}() -> usize {{ {i} }}\n"));
    }
    dir.write("tests/test_clearinghouse.py", &lines);

    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[[145,169]]}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[[2,4],[170,172]]}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":["10-12"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"lines":[[145,169]]}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[null]}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[[1,2,3]]}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[[0,10]]}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"lines":[[169,145]]}}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[145,169]]}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 9);

    assert!(!resp_is_error(&frames[0]), "id=1 failed: {:?}", frames[0]);
    let t0 = resp_text(&frames[0]);
    assert!(t0.contains("row_145") && t0.contains("row_169") && !t0.contains("row_144") && !t0.contains("row_170"), "t0={t0}");

    assert!(!resp_is_error(&frames[1]), "id=2 failed: {:?}", frames[1]);
    let t1 = resp_text(&frames[1]);
    assert!(t1.contains("row_2") && t1.contains("row_4") && t1.contains("row_170") && t1.contains("row_172"), "t1={t1}");

    assert!(!resp_is_error(&frames[2]), "id=3 failed: {:?}", frames[2]);
    let t2 = resp_text(&frames[2]);
    assert!(t2.contains("row_10") && t2.contains("row_12"), "t2={t2}");

    for (idx, label) in [
        (3, "missing path"),
        (4, "null element"),
        (5, "3-int array"),
        (6, "start == 0"),
        (7, "end < start"),
        (8, "pruned ranges key"),
    ] {
        let err_obj = frames[idx].as_object().and_then(|o| o.get("error"));
        assert!(err_obj.is_some(), "invalid lines ({label}) must fail with -32602: {:?}", frames[idx]);
    }
}

#[test]
fn cli_read_supports_lines_and_range_flags_and_rejects_unknown_flags() {
    let dir = TempDir::new("cli_read_lines_range");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    let mut body = String::new();
    for i in 1..=180 {
        body.push_str(&format!("def fn_{i}():\n    return {i}\n"));
    }
    dir.write("src/clearinghouse/refunds.py", &body);
    dir.write("tests/test_clearinghouse.py", &body);

    // 1. `aice read --lines 45:68 src/clearinghouse/refunds.py`
    let r1 = run_aice(
        dir.path(),
        &["read", "--lines", "45:68", "src/clearinghouse/refunds.py"],
        &[],
    );
    assert_eq!(r1.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r1.stderr));
    let out1 = String::from_utf8_lossy(&r1.stdout);
    assert!(out1.contains("fn_23") && out1.contains("fn_34") && !out1.contains("fn_1("), "out1={out1}");

    // 2. `aice read --range 119-169 tests/test_clearinghouse.py` (and `--lines=45..68`, single line `--lines 10`)
    let r2 = run_aice(
        dir.path(),
        &["read", "--range", "119-169", "tests/test_clearinghouse.py"],
        &[],
    );
    assert_eq!(r2.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r2.stderr));
    let out2 = String::from_utf8_lossy(&r2.stdout);
    assert!(out2.contains("fn_60") && out2.contains("fn_85") && !out2.contains("fn_1("), "out2={out2}");

    let r2b = run_aice(
        dir.path(),
        &["read", "--lines=45..68", "src/clearinghouse/refunds.py"],
        &[],
    );
    assert_eq!(r2b.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r2b.stderr));
    assert!(String::from_utf8_lossy(&r2b.stdout).contains("fn_23"));

    // 3. `aice read --range tests/test_clearinghouse.py:119-169` (target already carries selector)
    let r3 = run_aice(
        dir.path(),
        &["read", "--range", "tests/test_clearinghouse.py:119-169"],
        &[],
    );
    assert_eq!(r3.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r3.stderr));
    let out3 = String::from_utf8_lossy(&r3.stdout);
    assert!(out3.contains("fn_60") && out3.contains("fn_85") && !out3.contains("fn_1("), "out3={out3}");

    // 4. Unknown flags and invalid range shapes MUST still exit 1 cleanly
    for bad in [
        &["read", "--bogus", "tests/test_clearinghouse.py"][..],
        &["read", "--lines", "68:45", "src/clearinghouse/refunds.py"][..],
        &["read", "--range", "0-10", "tests/test_clearinghouse.py"][..],
        &["read", "--lines", "not_a_range", "src/clearinghouse/refunds.py"][..],
    ] {
        let rb = run_aice(dir.path(), bad, &[]);
        assert_eq!(rb.status.code(), Some(1), "bad args {bad:?} must exit 1");
        assert!(rb.stdout.is_empty(), "bad args {bad:?} must not emit stdout");
        assert!(!rb.stderr.is_empty(), "bad args {bad:?} must emit stderr");
    }
}

#[test]
fn cli_find_path_kind_and_mcp_single_object_ranges() {
    let dir = TempDir::new("ho_ergonomics");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    let mut big = String::new();
    for i in 1..=220 {
        big.push_str(&format!("def item_{i}():\n    return {i}\n"));
    }
    dir.write("src/pkg/mod_a.py", &big);
    dir.write("src/pkg/sub/mod_b.rs", "pub fn sub_fn() {}\n");
    dir.write("other/ignore.txt", "skip\n");

    // 1. Canonical `--lines` works on `aice read`, undocumented `-l` is rejected on `read`, while `aice search -l` stays files-with-matches
    let rd_lines = run_aice(dir.path(), &["read", "--lines", "1-200", "src/pkg/mod_a.py"], &[]);
    assert_eq!(rd_lines.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&rd_lines.stderr));
    let rd_out = String::from_utf8_lossy(&rd_lines.stdout);
    assert!(rd_out.contains("item_1(") && rd_out.contains("item_100(") && !rd_out.contains("item_101("), "rd_out={rd_out}");

    let rd_l = run_aice(dir.path(), &["read", "-l", "1-200", "src/pkg/mod_a.py"], &[]);
    assert_eq!(rd_l.status.code(), Some(1), "undocumented `read -l` must be rejected");

    let sr_l = run_aice(dir.path(), &["search", "-l", "sub_fn", "src"], &[]);
    assert_eq!(sr_l.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&sr_l.stderr));
    let sr_out = String::from_utf8_lossy(&sr_l.stdout);
    assert!(sr_out.contains("mod_b.rs") && !sr_out.contains("pub fn sub_fn"), "search -l regressed: {sr_out}");

    // 2. `aice find --path <dir>` & `aice find --kind <d|f>` (and `--path=` / `--kind=` / `-type directory`)
    let fd_path = run_aice(dir.path(), &["find", "--path", "src/pkg", "*.rs"], &[]);
    assert_eq!(fd_path.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&fd_path.stderr));
    let fp_out = String::from_utf8_lossy(&fd_path.stdout);
    assert!(fp_out.contains("mod_b.rs") && !fp_out.contains("mod_a.py") && !fp_out.contains("ignore.txt"), "fp_out={fp_out}");

    let fd_kind_d = run_aice(dir.path(), &["find", "--path=src/pkg", "--kind", "d"], &[]);
    assert_eq!(fd_kind_d.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&fd_kind_d.stderr));
    let kd_out = String::from_utf8_lossy(&fd_kind_d.stdout);
    assert!(kd_out.contains("sub") && !kd_out.contains("mod_a.py"), "kd_out={kd_out}");

    let fd_kind_f = run_aice(dir.path(), &["find", "--path", "src/pkg", "--kind=f"], &[]);
    assert_eq!(fd_kind_f.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&fd_kind_f.stderr));
    let kf_out = String::from_utf8_lossy(&fd_kind_f.stdout);
    assert!(kf_out.contains("mod_a.py") && kf_out.contains("mod_b.rs"), "kf_out={kf_out}");

    let fd_type_dir = run_aice(dir.path(), &["find", "-type", "directory", "src/pkg"], &[]);
    assert_eq!(fd_type_dir.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&fd_type_dir.stderr));
    assert!(String::from_utf8_lossy(&fd_type_dir.stdout).contains("sub"));

    assert_eq!(run_aice(dir.path(), &["find", "--kind", "bogus", "src"], &[]).status.code(), Some(1));

    // 3. MCP `aice_read` `lines: {"start": 120, "end": 139}` and `start >= 1` rejections
    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"lines":{"start":120,"end":139}}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"lines":{"startLine":10,"endLine":13}}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"lines":{"start":0,"end":10}}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"lines":{"start":139,"end":120}}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{"start":120,"end":139}}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"lines":{"start":120,"end":139}}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 6);

    assert!(!resp_is_error(&frames[0]), "id=1 failed: {:?}", frames[0]);
    let m0 = resp_text(&frames[0]);
    assert!(m0.contains("item_61(") && m0.contains("item_70(") && !m0.contains("item_59(") && !m0.contains("item_71("), "m0={m0}");

    assert!(!resp_is_error(&frames[1]), "id=2 failed: {:?}", frames[1]);
    let m1 = resp_text(&frames[1]);
    assert!(m1.contains("item_6(") && m1.contains("item_7("), "m1={m1}");

    for idx in [2, 3, 4, 5] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "invalid single-object ranges[{idx}] must return -32602: {:?}",
            frames[idx]
        );
    }
}

#[test]
fn cli_read_and_mcp_reject_removed_overfit_hacks_cleanly() {
    let tmp = TempDir::new("cleanup_overfits");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    let lines: Vec<String> = (1..=150).map(|i| format!("let line_{i} = {i};")).collect();
    tmp.write("src/watermark.js", &format!("{}\n", lines.join("\n")));

    // 1a. CLI: undocumented `-r` on `aice read` is rejected, while `aice read --range` and `aice search -r` work
    let cli_r = run_aice(tmp.path(), &["read", "-r", "1-20", "src/watermark.js"], &[]);
    assert_eq!(cli_r.status.code(), Some(1), "undocumented `aice read -r` must be rejected");

    let cli_range = run_aice(tmp.path(), &["read", "--range", "1-20", "src/watermark.js"], &[]);
    assert!(cli_range.status.success(), "stderr={}", String::from_utf8_lossy(&cli_range.stderr));
    let cli_out = String::from_utf8_lossy(&cli_range.stdout);
    assert!(cli_out.contains("line_1 ") && cli_out.contains("line_20 ") && !cli_out.contains("line_21"), "cli_out:\n{cli_out}");

    let cli_sr = run_aice(tmp.path(), &["search", "-r", "line_14[89]", "src"], &[]);
    assert!(cli_sr.status.success(), "aice search -r must keep working: stderr={}", String::from_utf8_lossy(&cli_sr.stderr));
    assert!(String::from_utf8_lossy(&cli_sr.stdout).contains("line_149"));

    // 2. MCP: reject `lines: true/false`, `lineNumbers`/`line_numbers`, `find: true`, `-120`, and file-keyed `ranges` dict
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let inited = r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#;
    let tools_list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
    let bad_calls = [
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"lines":true}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"lines":false}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"lineNumbers":true}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"line_numbers":true}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"find":true,"depth":2}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"lines":"-120"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"ranges":["-120"]}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{"src/watermark.js":[115,139]}}}}"#,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{}}}}"#,
    ];
    let good_dir_list = r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"."}}}"#;

    let mut reqs = vec![init, inited, tools_list];
    reqs.extend(bad_calls);
    reqs.push(good_dir_list);

    let (code, frames, stderr) = run_mcp(tmp.path(), &reqs, &[]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 12, "frames={frames:?}");

    // tools/list schema exposes exact 6 slim keys and does NOT advertise removed/legacy keys
    let read_props = frames[1]
        .as_object().unwrap()
        .get("result").unwrap().as_object().unwrap()
        .get("tools").unwrap().as_array().unwrap()[0]
        .as_object().unwrap()
        .get("inputSchema").unwrap().as_object().unwrap()
        .get("properties").unwrap().as_object().unwrap();
    assert_eq!(read_props.len(), 6, "aice_read schema must have exact 6 keys: {read_props:?}");
    for k in ["glob", "lines", "path", "paths", "search", "symbol"] {
        assert!(read_props.contains_key(k), "aice_read schema must advertise '{k}'");
    }
    for removed in ["find", "lineNumbers", "filesOnly", "depth", "raw", "full", "outline", "maxTokens"] {
        assert!(!read_props.contains_key(removed), "aice_read schema must NOT advertise '{removed}'");
    }

    // Every bad overfit call (ids 3..=11 -> frames[2..=10]) MUST return JSON-RPC -32602 error
    for (idx, frame) in frames.iter().enumerate().take(11).skip(2) {
        assert!(
            frame.as_object().and_then(|o| o.get("error")).is_some(),
            "overfit call frames[{idx}] must return -32602 error: {frame:?}"
        );
    }

    // Bare directory `{"path": "."}` routes cleanly to file listing
    assert!(!resp_is_error(&frames[11]), "dir list failed: {:?}", frames[11]);
    assert!(resp_text(&frames[11]).contains("watermark.js"));
}

#[test]
fn cli_read_minus_s_stays_strictly_symbol_and_unknown_subcommand_logs_error_telemetry() {
    let tmp = TempDir::new("read_strict_s");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    let mut lines: Vec<String> = (1..=295).map(|i| format!("val_{i} = {i}")).collect();
    lines[49] = "def my_symbol():".to_string();
    lines[50] = "    return 42".to_string();
    tmp.write("file.py", &format!("{}\n", lines.join("\n")));

    // 1. `-s my_symbol` works cleanly as symbol lookup; `search -e pat` stays regex
    let sym = run_aice(tmp.path(), &["read", "-s", "my_symbol", "file.py"], &[]);
    assert!(sym.status.success(), "stderr={}", String::from_utf8_lossy(&sym.stderr));
    let sym_out = String::from_utf8_lossy(&sym.stdout);
    assert!(sym_out.contains("my_symbol") && sym_out.contains("42"), "sym_out:\n{sym_out}");

    let srch = run_aice(tmp.path(), &["search", "-e", "my_symbol", "file.py"], &[]);
    assert!(srch.status.success(), "search -e stderr={}", String::from_utf8_lossy(&srch.stderr));
    assert!(String::from_utf8_lossy(&srch.stdout).contains("my_symbol"));

    // 2. Numeric `-s 205` / `-s 0` MUST be rejected (no silent line-number overload),
    //    and undocumented `-e` / `--start` / `--end` sprawl on `read` MUST be rejected
    for bad in [
        &["read", "file.py", "-s", "205"][..],
        &["read", "file.py", "--symbol", "205"][..],
        &["read", "file.py", "-s", "0"][..],
        &["read", "file.py", "-s", "205", "-e", "276"][..],
        &["read", "--start", "10", "--end", "20", "file.py"][..],
        &["read", "--startLine=10", "--end-line=12", "file.py"][..],
        &["read", "-e", "5", "file.py"][..],
    ] {
        let res = run_aice(tmp.path(), bad, &[]);
        assert!(
            !res.status.success(),
            "expected failure for {bad:?}, got stdout={}",
            String::from_utf8_lossy(&res.stdout)
        );
    }

    // 3. Unknown subcommand (`aice map`) logs honestly to errors.jsonl when project enabled
    let err_log = tmp.path().join(".aice_test_errors.jsonl");
    let gains_log = tmp.path().join(".aice_test_gains.jsonl");
    let map_res = run_aice(
        tmp.path(),
        &["map"],
        &[
            ("AICE_TELEMETRY_ERRORS_PATH", err_log.to_str().unwrap()),
            ("AICE_TELEMETRY_PATH", gains_log.to_str().unwrap()),
        ],
    );
    assert_eq!(map_res.status.code(), Some(1));
    let errs = std::fs::read_to_string(&err_log).unwrap_or_default();
    assert!(
        errs.contains("unknown subcommand 'map'"),
        "unknown subcommand must be logged honestly to errors.jsonl, got: {errs}"
    );
}

#[test]
fn cli_find_empty_positional_pattern_matches_all_while_empty_explicit_path_rejects() {
    let tmp = TempDir::new("find_empty_pat");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    tmp.write("src/app.py", "def main(): pass\n");
    tmp.write("tests/test_app.py", "def test_main(): pass\n");
    tmp.write("docs/notes.md", "notes\n");

    // 1. `aice find "" src tests` treats `""` as empty match-all pattern across src & tests
    let out_dirs = run_aice(tmp.path(), &["find", "", "src", "tests"], &[]);
    assert!(
        out_dirs.status.success(),
        "aice find \"\" src tests failed: stderr={}",
        String::from_utf8_lossy(&out_dirs.stderr)
    );
    let txt_dirs = String::from_utf8_lossy(&out_dirs.stdout);
    assert!(txt_dirs.contains("src/app.py") && txt_dirs.contains("tests/test_app.py"), "got:\n{txt_dirs}");
    assert!(!txt_dirs.contains("docs/notes.md"), "should scope to src & tests:\n{txt_dirs}");

    // 2. `aice find ""` lists all files across workspace root
    let out_root = run_aice(tmp.path(), &["find", ""], &[]);
    assert!(
        out_root.status.success(),
        "aice find \"\" failed: stderr={}",
        String::from_utf8_lossy(&out_root.stderr)
    );
    let txt_root = String::from_utf8_lossy(&out_root.stdout);
    assert!(
        txt_root.contains("src/app.py") && txt_root.contains("tests/test_app.py") && txt_root.contains("docs/notes.md"),
        "got:\n{txt_root}"
    );

    // 3. Explicit empty target `--path ""` MUST still fail cleanly
    let bad_path = run_aice(tmp.path(), &["find", "--path", ""], &[]);
    assert!(
        !bad_path.status.success(),
        "aice find --path \"\" must reject empty explicit target, got stdout={}",
        String::from_utf8_lossy(&bad_path.stdout)
    );
}

#[test]
fn mcp_read_accepts_colon_line_ranges_and_rejects_malformed_colon_tokens() {
    let tmp = TempDir::new("mcp_colon_ranges");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    let lines: Vec<String> = (1..=400).map(|i| format!("var line{i} = {i}")).collect();
    tmp.write("main.go", &format!("package main\n{}\n", lines.join("\n")));

    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let inited = r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#;
    let c_single = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"230:380"}}}"#;
    let c_multi = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"1:5,10:15"}}}"#;
    let c_arr = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["main.go"],"lines":["230:380"]}}}"#;
    let c_bad_alpha = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"abc:def"}}}"#;
    let c_bad_neg = r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"-5:10"}}}"#;
    let c_bad_l = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"L5:abc"}}}"#;

    let (code, frames, stderr) = run_mcp(
        tmp.path(),
        &[init, inited, c_single, c_multi, c_arr, c_bad_alpha, c_bad_neg, c_bad_l],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 7, "frames={frames:?}");

    // id 2 & 4: "230:380"
    for idx in [1, 3] {
        assert!(!resp_is_error(&frames[idx]), "idx {idx} failed: {:?}", frames[idx]);
        let txt = resp_text(&frames[idx]);
        assert!(txt.contains("line230") && txt.contains("line379"), "idx {idx} txt:\n{txt}");
        assert!(!txt.contains("line228") && !txt.contains("line380"), "idx {idx} bounds leaked");
    }

    // id 3: "1:5,10:15"
    assert!(!resp_is_error(&frames[2]), "multi colon lines failed: {:?}", frames[2]);
    let txt3 = resp_text(&frames[2]);
    assert!(txt3.contains("line4") && txt3.contains("line9") && txt3.contains("line14"), "txt3:\n{txt3}");
    assert!(!txt3.contains("line6") && !txt3.contains("line15"), "txt3 bounds leaked:\n{txt3}");

    // id 5, 6, 7: malformed colon tokens MUST return -32602
    for idx in [4, 5, 6] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "idx {idx} must return -32602: {:?}",
            frames[idx]
        );
    }
}
