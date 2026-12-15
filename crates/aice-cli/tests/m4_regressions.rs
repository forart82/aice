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

    // With `-i` interactive flag, returns valid text including routing/command summary without hanging
    let g_i = run_aice(dir.path(), &["gain", "-i"], &[]);
    assert_eq!(g_i.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&g_i.stderr));
    let txt_i = String::from_utf8_lossy(&g_i.stdout);
    assert!(txt_i.contains("Routing") || txt_i.contains("routing") || txt_i.contains("AICE"), "got: {txt_i}");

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

    // 3. MCP: glob+search, ext+search, spaced paths[], and parse/dispatch errors logged to errors.jsonl
    let tel_path = dir.path().join("tel/gains.jsonl");
    let err_path = dir.path().join("tel/errors.jsonl");
    let tel_str = tel_path.to_string_lossy().into_owned();
    let (code, frames, _) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"alpha_hit","glob":"*.rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"alpha_hit","ext":"ts"}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/my file.rs","src/other file.ts"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"unknown_mcp_method"}"#,
            r#"{invalid json frame"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#,
        ],
        &[("AICE_TELEMETRY_PATH", &tel_str)],
    );
    assert_eq!(code, 0);
    assert_eq!(frames.len(), 6);
    assert!(!resp_is_error(&frames[0]) && resp_text(&frames[0]).contains("my file.rs") && !resp_text(&frames[0]).contains("other file.ts"));
    assert!(!resp_is_error(&frames[1]) && resp_text(&frames[1]).contains("other file.ts") && !resp_text(&frames[1]).contains("my file.rs"));
    assert!(!resp_is_error(&frames[2]) && resp_text(&frames[2]).contains("appended_fn") && resp_text(&frames[2]).contains("alpha_hit"));
    assert!(frames[3].as_object().and_then(|o| o.get("error")).is_some());
    assert!(frames[4].as_object().and_then(|o| o.get("error")).is_some());

    let errs = fs::read_to_string(&err_path).expect("MCP errors must log to errors.jsonl");
    assert!(
        errs.contains("\"operation\":\"mcp\"") && errs.contains("Method not found") && errs.contains("Parse error"),
        "got errors.jsonl: {errs}"
    );

    // 4. Schema cl100k token budget <= 450 tokens and full M4 parameter exposure
    let tools_res = frames[5].as_object().and_then(|o| o.get("result")).expect("tools/list result");
    let tools_arr = tools_res.as_object().and_then(|o| o.get("tools")).expect("tools array");
    let tools_json = tools_arr.to_compact_string();
    let tokens = count_cl100k(&tools_json);
    assert!(tokens <= 450, "MCP tools schema exceeded 450 cl100k tokens: {tokens}");
    for param in ["filesOnly", "filesWithMatches", "maxTokens", "contextLines", "preserveDocs", "dryRun"] {
        assert!(tools_json.contains(param), "missing MCP schema param `{param}` in {tools_json}");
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
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"match_tok","glob":"src/*alpha*","ext":"rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"match_tok","glob":"*.ts","ext":"rs"}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"ext":"rs","filesWithMatches":true}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 6);

    // 1. diff:false overrides dryRun default diff; json:true returns parseable JSON
    assert!(!resp_is_error(&frames[0]), "{:?}", frames[0]);
    assert!(!resp_text(&frames[0]).contains("--- a/app.rs"), "diff:false should suppress unified diff: {}", resp_text(&frames[0]));
    assert!(!resp_is_error(&frames[1]), "{:?}", frames[1]);
    assert!(parse_json(resp_text(&frames[1])).is_ok(), "json:true splice must return valid JSON: {}", resp_text(&frames[1]));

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

    // 3. glob + ext with search applies BOTH constraints
    assert!(!resp_is_error(&frames[3]), "{:?}", frames[3]);
    let t3 = resp_text(&frames[3]);
    assert!(t3.contains("alpha.rs"), "expected alpha.rs: {t3}");
    assert!(!t3.contains("alpha.ts") && !t3.contains("beta.rs"), "glob+ext leaked unfiltered file: {t3}");

    // Disjoint glob + ext matches nothing cleanly
    let t4 = resp_text(&frames[4]);
    assert!(!t4.contains("alpha.rs") && !t4.contains("alpha.ts"), "disjoint glob+ext should match zero files: {t4}");

    // ext + filesWithMatches without search routes to file discovery, not literal "*.rs" content search
    assert!(!resp_is_error(&frames[5]), "{:?}", frames[5]);
    let t5 = resp_text(&frames[5]);
    assert!(t5.contains("alpha.rs") && t5.contains("beta.rs") && !t5.contains("alpha.ts"), "ext+filesWithMatches failed: {t5}");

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

    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","code":"<<<\npub fn cfg() -> i32 { 1 }\n===\npub fn cfg() -> i32 { 2 }\n>>>","diff":true,"json":true}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","code":"<<<\npub fn cfg() -> i32 { 2 }\n===\npub fn cfg() -> i32 { 3 }\n>>>","diff":true}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"v1:config.rs","code":"<<<\npub fn cfg() -> i32 { 3 }\n===\npub fn cfg() -> i32 { 99 }\n>>>","dryRun":true,"diff":true,"json":true}}}"#,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 3);

    // 1. diff:true + json:true without dryRun modifies disk, emits real diff + clean snippets (no raw <<<===>>>)
    assert!(!resp_is_error(&frames[0]), "{:?}", frames[0]);
    let j0 = parse_json(resp_text(&frames[0])).expect("valid splice json");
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

    // 2. diff:true text without dryRun modifies disk and MUST NOT print `[Dry Run]`
    assert!(!resp_is_error(&frames[1]), "{:?}", frames[1]);
    let txt1 = resp_text(&frames[1]);
    assert!(!txt1.contains("[Dry Run]"), "live diff=true splice must NOT print [Dry Run]: {txt1}");
    assert!(txt1.contains("+pub fn cfg() -> i32 { 3 }") && txt1.contains("Successfully spliced"), "txt1={txt1}");
    assert!(fs::read_to_string(dir.path().join("v1:config.rs")).unwrap().contains("{ 3 }"));

    // 3. dryRun:true + diff:true + json:true leaves disk unchanged at { 3 } and emits dryRun:true + diff
    assert!(!resp_is_error(&frames[2]), "{:?}", frames[2]);
    let j2 = parse_json(resp_text(&frames[2])).expect("valid dryRun json");
    let obj2 = j2.as_object().expect("json obj2");
    assert_eq!(obj2.get("dryRun").and_then(JsonValue::as_bool), Some(true));
    assert!(obj2.get("diff").and_then(JsonValue::as_str).unwrap_or("").contains("+pub fn cfg() -> i32 { 99 }"));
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
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[145,169]]}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[2,4],[170,172]]}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":["10-12"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":[[145,169]]}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[null]}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[145]]}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[1,2,3]]}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[0,10]]}}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["tests/test_clearinghouse.py"],"ranges":[[169,145]]}}}"#,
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
        (5, "1-int array"),
        (6, "3-int array"),
        (7, "start == 0"),
        (8, "end < start"),
    ] {
        let err_obj = frames[idx].as_object().and_then(|o| o.get("error"));
        assert!(err_obj.is_some(), "invalid ranges ({label}) must fail with -32602: {:?}", frames[idx]);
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
fn cli_read_minus_l_find_path_kind_and_mcp_single_object_ranges() {
    let dir = TempDir::new("ho_ergonomics");
    dir.write("aice.config.json", "{\"enabled\": true}\n");
    let mut big = String::new();
    for i in 1..=220 {
        big.push_str(&format!("def item_{i}():\n    return {i}\n"));
    }
    dir.write("src/pkg/mod_a.py", &big);
    dir.write("src/pkg/sub/mod_b.rs", "pub fn sub_fn() {}\n");
    dir.write("other/ignore.txt", "skip\n");

    // 1. `aice read -l 1-200 <file>` works while `aice search -l` stays files-with-matches
    let rd_l = run_aice(dir.path(), &["read", "-l", "1-200", "src/pkg/mod_a.py"], &[]);
    assert_eq!(rd_l.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&rd_l.stderr));
    let rd_out = String::from_utf8_lossy(&rd_l.stdout);
    assert!(rd_out.contains("item_1(") && rd_out.contains("item_100(") && !rd_out.contains("item_101("), "rd_out={rd_out}");

    let sr_l = run_aice(dir.path(), &["search", "-l", "sub_fn", "src"], &[]);
    assert_eq!(sr_l.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&sr_l.stderr));
    let sr_out = String::from_utf8_lossy(&sr_l.stdout);
    assert!(sr_out.contains("mod_b.rs") && !sr_out.contains("pub fn sub_fn"), "search -l regressed: {sr_out}");

    // 2. `aice find --path <dir>` & `aice find --kind <d|f>` (and `--path=` / `--kind=`)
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

    assert_eq!(run_aice(dir.path(), &["find", "--kind", "bogus", "src"], &[]).status.code(), Some(1));

    // 3. MCP `aice_read` single-object `ranges: {"start": 120, "end": 139}` and invalid-object rejections
    let (code, frames, stderr) = run_mcp(
        dir.path(),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{"start":120,"end":139}}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{"startLine":10,"endLine":13}}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{"start":0,"end":10}}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{"start":139,"end":120}}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/pkg/mod_a.py"],"ranges":{}}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{"start":120,"end":139}}}}"#,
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
fn cli_read_minus_r_mcp_lines_bool_neg_prefix_and_file_keyed_ranges() {
    let tmp = TempDir::new("sweep4");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    let lines: Vec<String> = (1..=150).map(|i| format!("let line_{i} = {i};")).collect();
    tmp.write("src/watermark.js", &format!("{}\n", lines.join("\n")));

    // 1a. CLI: `aice read -r 1-20 <file>`
    let cli_r = run_aice(tmp.path(), &["read", "-r", "1-20", "src/watermark.js"], &[]);
    assert!(
        cli_r.status.success(),
        "aice read -r 1-20 must succeed: stderr={}",
        String::from_utf8_lossy(&cli_r.stderr)
    );
    let cli_out = String::from_utf8_lossy(&cli_r.stdout);
    assert!(cli_out.contains("let line_1 = 1;") && cli_out.contains("let line_20 = 20;"), "got:\n{cli_out}");
    assert!(!cli_out.contains("let line_21 = 21;"), "unexpected line 21:\n{cli_out}");

    // 1b. CLI: `aice search -r "line_149" src` keeps `-r` as regex on search
    let cli_sr = run_aice(tmp.path(), &["search", "-r", "line_14[89]", "src"], &[]);
    assert!(
        cli_sr.status.success(),
        "aice search -r must keep working: stderr={}",
        String::from_utf8_lossy(&cli_sr.stderr)
    );
    assert!(
        String::from_utf8_lossy(&cli_sr.stdout).contains("line_149"),
        "search -r output missing match"
    );

    // 2-4. MCP positive + negative cases
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let inited = r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#;
    let c_lines_bool = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"lines":true}}}"#;
    let c_lnums_bool = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js:L1-L5"],"lineNumbers":true}}}"#;
    let c_lines_bool_nopath = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"lines":true}}}"#;
    let c_range_bool = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"range":true}}}"#;
    let c_lines_neg = r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"lines":"-120"}}}"#;
    let c_ranges_neg = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"ranges":["-120"]}}}"#;
    let c_lines_neg0 = r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"lines":"-0"}}}"#;
    let c_ranges_neg_abc = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/watermark.js"],"ranges":["-abc"]}}}"#;
    let c_file_map = r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{"src/watermark.js":[115,139]}}}}"#;
    let c_empty_map = r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{}}}}"#;
    let c_bad_map = r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":{"src/watermark.js":[139,115]}}}}"#;

    let (code, frames, stderr) = run_mcp(
        tmp.path(),
        &[
            init,
            inited,
            c_lines_bool,
            c_lnums_bool,
            c_lines_bool_nopath,
            c_range_bool,
            c_lines_neg,
            c_ranges_neg,
            c_lines_neg0,
            c_ranges_neg_abc,
            c_file_map,
            c_empty_map,
            c_bad_map,
        ],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 12, "frames={frames:?}");

    // id 2 & 3: lines:true / lineNumbers:true with valid paths succeed
    for idx in [1, 2] {
        assert!(!resp_is_error(&frames[idx]), "idx {idx} failed: {:?}", frames[idx]);
        let txt = resp_text(&frames[idx]);
        assert!(txt.contains("let line_1 = 1;") && txt.contains("let line_5 = 5;"), "idx {idx} txt:\n{txt}");
        assert!(!txt.contains("let line_6 = 6;"), "idx {idx} leaked line 6");
    }

    // id 4 & 5: lines:true without path/paths and range:true MUST fail with -32602
    for idx in [3, 4] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "idx {idx} must return -32602: {:?}",
            frames[idx]
        );
    }

    // id 6 & 7: "-120" -> L1-L120
    for idx in [5, 6] {
        assert!(!resp_is_error(&frames[idx]), "idx {idx} failed: {:?}", frames[idx]);
        let txt = resp_text(&frames[idx]);
        assert!(txt.contains("let line_1 = 1;") && txt.contains("let line_120 = 120;"), "idx {idx} txt:\n{txt}");
        assert!(!txt.contains("let line_121 = 121;"), "idx {idx} leaked line 121");
    }

    // id 8 & 9: "-0" and "-abc" MUST fail with -32602
    for idx in [7, 8] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "idx {idx} must return -32602: {:?}",
            frames[idx]
        );
    }

    // id 10: file-keyed ranges {"src/watermark.js": [115, 139]}
    assert!(!resp_is_error(&frames[9]), "file-keyed ranges failed: {:?}", frames[9]);
    let txt10 = resp_text(&frames[9]);
    assert!(txt10.contains("let line_115 = 115;") && txt10.contains("let line_139 = 139;"), "txt10:\n{txt10}");
    assert!(!txt10.contains("let line_114 = 114;") && !txt10.contains("let line_140 = 140;"), "txt10 bounds leaked:\n{txt10}");

    // id 11 & 12: {} and inverted [139, 115] MUST fail with -32602
    for idx in [10, 11] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "idx {idx} must return -32602: {:?}",
            frames[idx]
        );
    }
}

#[test]
fn cli_read_start_end_and_numeric_s_flags() {
    let tmp = TempDir::new("read_start_end");
    tmp.write("aice.config.json", "{\"enabled\": true}\n");
    let mut lines: Vec<String> = (1..=295).map(|i| format!("val_{i} = {i}")).collect();
    lines[49] = "def my_symbol():".to_string();
    lines[50] = "    return 42".to_string();
    tmp.write("file.py", &format!("{}\n", lines.join("\n")));

    // 1. `aice read file.py -s 205 -e 276`
    let se = run_aice(tmp.path(), &["read", "file.py", "-s", "205", "-e", "276"], &[]);
    assert!(se.status.success(), "stderr={}", String::from_utf8_lossy(&se.stderr));
    let se_out = String::from_utf8_lossy(&se.stdout);
    assert!(se_out.contains("val_205 = 205") && se_out.contains("val_276 = 276"), "got:\n{se_out}");
    assert!(!se_out.contains("val_204 = 204") && !se_out.contains("val_277 = 277"), "leaked bounds:\n{se_out}");

    // 2. `--start 10 --end 20` and camelCase/kebab variants + one-sided `--start` / `-e`
    let long_se = run_aice(tmp.path(), &["read", "--start", "10", "--end", "20", "file.py"], &[]);
    assert!(long_se.status.success(), "stderr={}", String::from_utf8_lossy(&long_se.stderr));
    let long_out = String::from_utf8_lossy(&long_se.stdout);
    assert!(long_out.contains("val_10 = 10") && long_out.contains("val_20 = 20"), "got:\n{long_out}");
    assert!(!long_out.contains("val_9 = 9") && !long_out.contains("val_21 = 21"), "leaked bounds:\n{long_out}");

    let eq_se = run_aice(tmp.path(), &["read", "--startLine=10", "--end-line=12", "file.py"], &[]);
    assert!(eq_se.status.success(), "stderr={}", String::from_utf8_lossy(&eq_se.stderr));
    let eq_out = String::from_utf8_lossy(&eq_se.stdout);
    assert!(eq_out.contains("val_10 = 10") && eq_out.contains("val_12 = 12") && !eq_out.contains("val_13 = 13"));

    let only_end = run_aice(tmp.path(), &["read", "-e", "5", "file.py"], &[]);
    assert!(only_end.status.success(), "stderr={}", String::from_utf8_lossy(&only_end.stderr));
    let end_out = String::from_utf8_lossy(&only_end.stdout);
    assert!(end_out.contains("val_1 = 1") && end_out.contains("val_5 = 5") && !end_out.contains("val_6 = 6"));

    let only_start = run_aice(tmp.path(), &["read", "--start", "290", "file.py"], &[]);
    assert!(only_start.status.success(), "stderr={}", String::from_utf8_lossy(&only_start.stderr));
    assert!(String::from_utf8_lossy(&only_start.stdout).contains("val_290 = 290"));

    // 3. `-s my_symbol` stays symbol lookup; `search -e pat` stays regex
    let sym = run_aice(tmp.path(), &["read", "-s", "my_symbol", "file.py"], &[]);
    assert!(sym.status.success(), "stderr={}", String::from_utf8_lossy(&sym.stderr));
    let sym_out = String::from_utf8_lossy(&sym.stdout);
    assert!(sym_out.contains("def my_symbol():") && sym_out.contains("return 42"), "sym_out:\n{sym_out}");

    let srch = run_aice(tmp.path(), &["search", "-e", "my_symbol", "file.py"], &[]);
    assert!(srch.status.success(), "search -e stderr={}", String::from_utf8_lossy(&srch.stderr));
    assert!(String::from_utf8_lossy(&srch.stdout).contains("my_symbol"));

    // 4. Invalid bounds and symbol+end conflicts MUST fail cleanly
    for bad in [
        &["read", "file.py", "-s", "205", "-e", "100"][..],
        &["read", "file.py", "-e", "0"][..],
        &["read", "file.py", "-s", "my_symbol", "-e", "10"][..],
        &["read", "file.py", "-s", "0"][..],
        &["read", "file.py", "--start", "10", "-s", "my_symbol"][..],
    ] {
        let res = run_aice(tmp.path(), bad, &[]);
        assert!(!res.status.success(), "expected failure for {bad:?}, got stdout={}", String::from_utf8_lossy(&res.stdout));
    }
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
    let c_ranges = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["main.go"],"ranges":["230:380"]}}}"#;
    let c_bad_alpha = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"abc:def"}}}"#;
    let c_bad_neg = r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"-5:10"}}}"#;
    let c_bad_l = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"main.go","lines":"L5:abc"}}}"#;

    let (code, frames, stderr) = run_mcp(
        tmp.path(),
        &[init, inited, c_single, c_multi, c_ranges, c_bad_alpha, c_bad_neg, c_bad_l],
        &[],
    );
    assert_eq!(code, 0, "stderr={stderr}");
    assert_eq!(frames.len(), 7, "frames={frames:?}");

    // id 2 & 4: "230:380"
    for idx in [1, 3] {
        assert!(!resp_is_error(&frames[idx]), "idx {idx} failed: {:?}", frames[idx]);
        let txt = resp_text(&frames[idx]);
        assert!(txt.contains("var line230 = 230") && txt.contains("var line379 = 379"), "idx {idx} txt:\n{txt}");
        assert!(!txt.contains("var line228 = 228") && !txt.contains("var line380 = 380"), "idx {idx} bounds leaked");
    }

    // id 3: "1:5,10:15"
    assert!(!resp_is_error(&frames[2]), "multi colon lines failed: {:?}", frames[2]);
    let txt3 = resp_text(&frames[2]);
    assert!(txt3.contains("package main") && txt3.contains("var line4 = 4"), "txt3:\n{txt3}");
    assert!(txt3.contains("var line9 = 9") && txt3.contains("var line14 = 14"), "txt3:\n{txt3}");
    assert!(!txt3.contains("var line6 = 6") && !txt3.contains("var line15 = 15"), "txt3 bounds leaked:\n{txt3}");

    // id 5, 6, 7: malformed colon tokens MUST return -32602
    for idx in [4, 5, 6] {
        assert!(
            frames[idx].as_object().and_then(|o| o.get("error")).is_some(),
            "idx {idx} must return -32602: {:?}",
            frames[idx]
        );
    }
}
