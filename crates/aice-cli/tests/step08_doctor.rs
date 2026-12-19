use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use aice_governance::{JsonValue, parse_json};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct DoctorEnv {
    root: PathBuf,
    ws: PathBuf,
    home: PathBuf,
    telemetry_path: PathBuf,
    bin_dir: PathBuf,
}

impl DoctorEnv {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "aice_s08_doc_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        let ws = root.join("workspace");
        let home = root.join("home");
        let telemetry_dir = root.join("telemetry");
        let bin_dir = PathBuf::from(env!("CARGO_BIN_EXE_aice"))
            .parent()
            .expect("aice bin parent")
            .to_path_buf();
        fs::create_dir_all(&ws).expect("mkdir ws");
        fs::create_dir_all(&home).expect("mkdir home");
        fs::create_dir_all(&telemetry_dir).expect("mkdir telemetry");
        Self {
            root,
            ws,
            home,
            telemetry_path: telemetry_dir.join("gains.jsonl"),
            bin_dir,
        }
    }

    fn write_ws(&self, rel: &str, body: &str) {
        let p = self.ws.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).expect("mkdir parent");
        }
        fs::write(p, body).expect("write ws file");
    }

    fn run_in(&self, cwd: &Path, args: &[&str], path_env: &str) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_aice"))
            .args(args)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("AICE_AGENT_HOME", &self.home)
            .env("AICE_TELEMETRY_PATH", &self.telemetry_path)
            .env("PATH", path_env)
            .output()
            .expect("spawn aice")
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        self.run_in(&self.ws, args, &self.bin_dir.display().to_string())
    }
}

impl Drop for DoctorEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn make_exec_file(path: &Path, body: &str) {
    if let Some(par) = path.parent() {
        fs::create_dir_all(par).expect("mkdir exec parent");
    }
    fs::write(path, body).expect("write exec");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod 755");
}

fn check_by_id<'a>(doc: &'a JsonValue, id: &str) -> &'a BTreeMap<String, JsonValue> {
    doc.as_object()
        .and_then(|o| o.get("checks"))
        .and_then(JsonValue::as_array)
        .expect("checks array")
        .iter()
        .filter_map(JsonValue::as_object)
        .find(|c| c.get("id").and_then(JsonValue::as_str) == Some(id))
        .unwrap_or_else(|| panic!("missing check '{id}' in {doc:?}"))
}

fn str_field<'a>(obj: &'a BTreeMap<String, JsonValue>, k: &str) -> &'a str {
    obj.get(k)
        .and_then(JsonValue::as_str)
        .unwrap_or_else(|| panic!("missing string field '{k}' in {obj:?}"))
}

#[test]
fn doctor_all_pass_clean_workspace_text_json_readonly_and_fast() {
    let env = DoctorEnv::new("all_pass");
    env.write_ws("src/lib.rs", "pub fn add(a: i32, b: i32) -> i32 { a + b }\n");

    let en = env.run(&["enable"]);
    assert_eq!(en.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&en.stderr));

    // Record 2 real telemetry ops via real `aice read`
    for _ in 0..2 {
        let rd = env.run(&["read", "src/lib.rs"]);
        assert_eq!(rd.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&rd.stderr));
    }

    let t0 = Instant::now();
    let txt_out = env.run(&["doctor"]);
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(
        txt_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&txt_out.stderr)
    );
    let txt = String::from_utf8_lossy(&txt_out.stdout);
    assert!(txt.contains("aice doctor"), "stdout={txt}");
    assert!(txt.contains("[PASS]"), "stdout={txt}");
    assert!(!txt.contains("[WARN]") && !txt.contains("[FAIL]"), "unexpected warn/fail:\n{txt}");
    assert!(txt.contains("2 recorded ops"), "expected 2 recorded ops:\n{txt}");
    assert!(txt.contains("aice_read") && txt.contains("aice_splice"), "stdout={txt}");
    assert!(elapsed_ms < 500, "doctor unexpectedly slow even in debug: {elapsed_ms}ms");

    let json_out = env.run(&["doctor", "--json"]);
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let doc = parse_json(&String::from_utf8_lossy(&json_out.stdout)).expect("valid doctor json");
    let root = doc.as_object().expect("json object");
    assert_eq!(str_field(root, "status"), "PASS");
    assert_eq!(str_field(root, "version"), env!("CARGO_PKG_VERSION"));
    assert_eq!(root.get("exitCode").and_then(JsonValue::as_i64), Some(0));

    let summary = root.get("summary").and_then(JsonValue::as_object).expect("summary");
    assert_eq!(summary.get("pass").and_then(JsonValue::as_i64), Some(6));
    assert_eq!(summary.get("warn").and_then(JsonValue::as_i64), Some(0));
    assert_eq!(summary.get("fail").and_then(JsonValue::as_i64), Some(0));
    assert_eq!(summary.get("total").and_then(JsonValue::as_i64), Some(6));

    for id in [
        "binary_path",
        "mcp_smoke",
        "workspace_config",
        "agents_rules",
        "agent_setup",
        "telemetry_ledger",
    ] {
        assert_eq!(str_field(check_by_id(&doc, id), "status"), "PASS", "check {id} must PASS");
    }

    // Running `aice doctor` twice MUST NOT pollute telemetry ledger (still 2 ops).
    let ledger = check_by_id(&doc, "telemetry_ledger");
    assert!(
        str_field(ledger, "summary").contains("2 recorded ops"),
        "doctor must not write to telemetry ledger: {ledger:?}"
    );
}

#[test]
fn doctor_binary_path_shadow_nonexec_duplicate_and_empty_path() {
    let env = DoctorEnv::new("path_hygiene");
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");

    let shadow_dir = env.root.join("shadow_bin");
    let shadow_bin = shadow_dir.join("aice");
    make_exec_file(&shadow_bin, "#!/bin/sh\necho shadow\n");

    // 1. Two distinct executable `aice` binaries on PATH -> WARN listing both exact paths
    let path_shadow = format!("{}:{}", env.bin_dir.display(), shadow_dir.display());
    let out = env.run_in(&env.ws, &["doctor", "--json"], &path_shadow);
    assert_eq!(out.status.code(), Some(0));
    let doc = parse_json(&String::from_utf8_lossy(&out.stdout)).expect("valid json");
    let bp = check_by_id(&doc, "binary_path");
    assert_eq!(str_field(bp, "status"), "WARN", "shadow copy must WARN: {bp:?}");
    let details: Vec<&str> = bp
        .get("details")
        .and_then(JsonValue::as_array)
        .expect("details")
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    assert!(
        details.iter().any(|d| d.contains(&shadow_bin.display().to_string())),
        "missing shadow path in details: {details:?}"
    );
    assert!(
        details.iter().any(|d| d.contains(env!("CARGO_BIN_EXE_aice"))),
        "missing real bin path in details: {details:?}"
    );

    // 2. Hostile: non-executable file named `aice` + directory named `aice` + duplicate dir -> PASS
    let noise1 = env.root.join("noise_nonexec");
    fs::create_dir_all(&noise1).expect("mkdir noise1");
    fs::write(noise1.join("aice"), "not executable").expect("write nonexec");
    fs::set_permissions(noise1.join("aice"), fs::Permissions::from_mode(0o644)).expect("chmod 644");

    let noise2 = env.root.join("noise_dir");
    fs::create_dir_all(noise2.join("aice")).expect("mkdir dir named aice");

    let clean_path = format!(
        "{}:{}:{}:{}",
        env.bin_dir.display(),
        env.bin_dir.display(),
        noise1.display(),
        noise2.display()
    );
    let out_clean = env.run_in(&env.ws, &["doctor", "--json"], &clean_path);
    assert_eq!(out_clean.status.code(), Some(0));
    let doc_clean = parse_json(&String::from_utf8_lossy(&out_clean.stdout)).expect("valid json");
    assert_eq!(
        str_field(check_by_id(&doc_clean, "binary_path"), "status"),
        "PASS",
        "non-exec / dir / duplicate PATH must not false-warn: {doc_clean:?}"
    );

    // 3. Hostile: empty PATH -> WARN
    let out_empty = env.run_in(&env.ws, &["doctor", "--json"], "");
    assert_eq!(out_empty.status.code(), Some(0));
    let doc_empty = parse_json(&String::from_utf8_lossy(&out_empty.stdout)).expect("valid json");
    assert_eq!(str_field(check_by_id(&doc_empty, "binary_path"), "status"), "WARN");
}

#[test]
fn doctor_workspace_config_missing_disabled_symlink_and_corrupt_fail() {
    let env = DoctorEnv::new("ws_cfg");

    // 1. Missing aice.config.json -> PASS (Step 25 zero-config global default active)
    let out_miss = env.run(&["doctor", "--json"]);
    assert_eq!(out_miss.status.code(), Some(0));
    let doc_miss = parse_json(&String::from_utf8_lossy(&out_miss.stdout)).expect("json");
    let cfg_miss = check_by_id(&doc_miss, "workspace_config");
    assert_eq!(str_field(cfg_miss, "status"), "PASS");
    assert!(str_field(cfg_miss, "summary").contains("global default active"));

    // 2. Disabled aice.config.json -> WARN + fix `aice enable` + exit 0
    env.write_ws("aice.config.json", "{\"enabled\": false}\n");
    let out_dis = env.run(&["doctor", "--json"]);
    assert_eq!(out_dis.status.code(), Some(0));
    let doc_dis = parse_json(&String::from_utf8_lossy(&out_dis.stdout)).expect("json");
    let cfg_dis = check_by_id(&doc_dis, "workspace_config");
    assert_eq!(str_field(cfg_dis, "status"), "WARN");
    assert!(str_field(cfg_dis, "summary").contains("false"));
    assert!(str_field(cfg_dis, "fix").contains("aice enable"));

    // 3. Enabled workspace opened via real Unix symlink (both shell PWD and direct cwd) -> WARN
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");
    let link_ws = env.root.join("ws_link");
    std::os::unix::fs::symlink(&env.ws, &link_ws).expect("create symlink");
    let out_link = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["doctor", "--json"])
        .current_dir(&link_ws)
        .env("PWD", &link_ws)
        .env("HOME", &env.home)
        .env("AICE_AGENT_HOME", &env.home)
        .env("AICE_TELEMETRY_PATH", &env.telemetry_path)
        .env("PATH", &env.bin_dir)
        .output()
        .expect("spawn aice in symlink");
    assert_eq!(out_link.status.code(), Some(0));
    let doc_link = parse_json(&String::from_utf8_lossy(&out_link.stdout)).expect("json");
    let cfg_link = check_by_id(&doc_link, "workspace_config");
    assert_eq!(str_field(cfg_link, "status"), "WARN", "linked root must WARN: {cfg_link:?}");
    assert!(
        str_field(cfg_link, "summary").to_ascii_lowercase().contains("link"),
        "expected link warning in summary: {cfg_link:?}"
    );
    let direct_rep = aice_cli::cmd_doctor::collect_doctor_report(&link_ws);
    let direct_cfg = direct_rep.checks.iter().find(|c| c.id == "workspace_config").unwrap();
    assert_eq!(direct_cfg.status, aice_cli::cmd_doctor::CheckStatus::Warn);

    // 3b. Hostile: stale PWD pointing to another symlink must NOT falsely warn on canonical cwd!
    let other_ws = env.root.join("other_ws");
    let other_link = env.root.join("other_link");
    fs::create_dir_all(&other_ws).expect("mkdir other");
    std::os::unix::fs::symlink(&other_ws, &other_link).expect("symlink other");
    let out_stale_pwd = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["doctor", "--json"])
        .current_dir(&env.ws)
        .env("PWD", &other_link)
        .env("HOME", &env.home)
        .env("AICE_AGENT_HOME", &env.home)
        .env("AICE_TELEMETRY_PATH", &env.telemetry_path)
        .env("PATH", &env.bin_dir)
        .output()
        .expect("spawn aice with stale PWD");
    assert_eq!(out_stale_pwd.status.code(), Some(0));
    let doc_stale = parse_json(&String::from_utf8_lossy(&out_stale_pwd.stdout)).expect("json");
    assert_eq!(
        str_field(check_by_id(&doc_stale, "workspace_config"), "status"),
        "PASS",
        "stale unrelated PWD must not cause false link warning: {doc_stale:?}"
    );

    // 4. Hostile falsification: corrupted aice.config.json -> FAIL + exit code 1!
    env.write_ws("aice.config.json", "{ \"enabled\": BROKEN ");
    let out_bad = env.run(&["doctor", "--json"]);
    assert_eq!(
        out_bad.status.code(),
        Some(1),
        "corrupt aice.config.json MUST fail with exit code 1"
    );
    let doc_bad = parse_json(&String::from_utf8_lossy(&out_bad.stdout)).expect("json");
    let root_bad = doc_bad.as_object().expect("obj");
    assert_eq!(str_field(root_bad, "status"), "FAIL");
    assert_eq!(root_bad.get("exitCode").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(str_field(check_by_id(&doc_bad, "workspace_config"), "status"), "FAIL");
}

#[test]
fn doctor_agents_md_missing_stale_fenced_and_synced() {
    let env = DoctorEnv::new("agents_md");
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");

    // 1. Missing AGENTS.md -> PASS (Step 25 global MCP + ~/.gemini/GEMINI.md rules active by default)
    let doc1 = parse_json(&String::from_utf8_lossy(&env.run(&["doctor", "--json"]).stdout)).unwrap();
    let r1 = check_by_id(&doc1, "agents_rules");
    assert_eq!(str_field(r1, "status"), "PASS");
    assert!(str_field(r1, "summary").contains("no project AGENTS.md needed"));

    // 2. Stale AGENTS.md -> WARN + mentions old version + fix `aice enable`
    env.write_ws("AGENTS.md", "<!-- AICE:START v0.9.10 -->\nold\n<!-- AICE:END -->\n");
    let doc2 = parse_json(&String::from_utf8_lossy(&env.run(&["doctor", "--json"]).stdout)).unwrap();
    let r2 = check_by_id(&doc2, "agents_rules");
    assert_eq!(str_field(r2, "status"), "WARN");
    assert!(str_field(r2, "summary").contains("0.9.10"));
    assert!(str_field(r2, "fix").contains("aice enable"));

    // 3. Hostile: current marker ONLY inside fenced code block -> MUST still WARN!
    let ver = env!("CARGO_PKG_VERSION");
    env.write_ws(
        "AGENTS.md",
        &format!("# Notes\n```markdown\n<!-- AICE:START v{ver} -->\n<!-- AICE:END -->\n```\n"),
    );
    let doc3 = parse_json(&String::from_utf8_lossy(&env.run(&["doctor", "--json"]).stdout)).unwrap();
    assert_eq!(
        str_field(check_by_id(&doc3, "agents_rules"), "status"),
        "WARN",
        "fenced marker must not satisfy AGENTS.md sync check"
    );

    // 4. Real `aice enable` syncs AGENTS.md -> PASS
    assert_eq!(env.run(&["enable"]).status.code(), Some(0));
    let doc4 = parse_json(&String::from_utf8_lossy(&env.run(&["doctor", "--json"]).stdout)).unwrap();
    assert_eq!(str_field(check_by_id(&doc4, "agents_rules"), "status"), "PASS");
}

#[test]
fn doctor_detects_unconfigured_agent_and_clears_after_setup() {
    let env = DoctorEnv::new("agent_setup");
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");

    let fake_bin = env.root.join("fake_agents");
    make_exec_file(&fake_bin.join("claude"), "#!/bin/sh\nexit 0\n");
    let path_env = format!("{}:{}", env.bin_dir.display(), fake_bin.display());

    let out1 = env.run_in(&env.ws, &["doctor", "--json"], &path_env);
    assert_eq!(out1.status.code(), Some(0));
    let doc1 = parse_json(&String::from_utf8_lossy(&out1.stdout)).expect("json");
    let ag1 = check_by_id(&doc1, "agent_setup");
    assert_eq!(str_field(ag1, "status"), "WARN", "unconfigured claude must WARN: {ag1:?}");
    assert!(str_field(ag1, "summary").contains("claude"));
    assert!(str_field(ag1, "fix").contains("aice agents setup"));

    // Configure claude via real `aice agents setup -a claude --hook=active` (legacy --hook=nudge rejected)
    assert_eq!(env.run_in(&env.ws, &["agents", "setup", "-a", "claude", "--hook=nudge"], &path_env).status.code(), Some(1));
    let setup = env.run_in(&env.ws, &["agents", "setup", "-a", "claude", "--hook=active"], &path_env);
    assert_eq!(setup.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&setup.stderr));

    let out2 = env.run_in(&env.ws, &["doctor", "--json"], &path_env);
    assert_eq!(out2.status.code(), Some(0));
    let doc2 = parse_json(&String::from_utf8_lossy(&out2.stdout)).expect("json");
    let ag2 = check_by_id(&doc2, "agent_setup");
    assert_eq!(str_field(ag2, "status"), "PASS");
    assert!(str_field(ag2, "summary").contains("claude=active"), "expected hook status in doctor summary: {ag2:?}");
    let ws2 = check_by_id(&doc2, "workspace_config");
    assert!(str_field(ws2, "summary").contains("mode: cli"), "expected surface mode in doctor summary: {ws2:?}");
}

#[test]
fn doctor_telemetry_readonly_and_nonexistent_is_strictly_readonly() {
    let env = DoctorEnv::new("telemetry_ro");
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");

    // 1. Absent ledger inside writable dir -> PASS and MUST NOT create gains.jsonl
    assert!(!env.telemetry_path.exists());
    let out1 = env.run(&["doctor", "--json"]);
    assert_eq!(out1.status.code(), Some(0));
    let doc1 = parse_json(&String::from_utf8_lossy(&out1.stdout)).expect("json");
    assert_eq!(str_field(check_by_id(&doc1, "telemetry_ledger"), "status"), "PASS");
    assert!(
        !env.telemetry_path.exists(),
        "doctor must be strictly read-only and never create gains.jsonl"
    );

    // 2. Hostile: read-only telemetry directory (chmod 0555) -> WARN
    let ro_dir = env.root.join("ro_telemetry");
    fs::create_dir_all(&ro_dir).expect("mkdir ro_dir");
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).expect("chmod 555");
    let out_ro = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["doctor", "--json"])
        .current_dir(&env.ws)
        .env("HOME", &env.home)
        .env("AICE_AGENT_HOME", &env.home)
        .env("AICE_TELEMETRY_DIR", &ro_dir)
        .env("PATH", &env.bin_dir)
        .output()
        .expect("spawn aice");
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).expect("restore 755");
    assert_eq!(out_ro.status.code(), Some(0));
    let doc_ro = parse_json(&String::from_utf8_lossy(&out_ro.stdout)).expect("json");
    assert_eq!(
        str_field(check_by_id(&doc_ro, "telemetry_ledger"), "status"),
        "WARN",
        "read-only telemetry dir must WARN: {doc_ro:?}"
    );

    // 3. Hostile: AICE_TELEMETRY_PATH pointing to a directory -> WARN
    let out_dir = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["doctor", "--json"])
        .current_dir(&env.ws)
        .env("HOME", &env.home)
        .env("AICE_AGENT_HOME", &env.home)
        .env("AICE_TELEMETRY_PATH", &ro_dir)
        .env("PATH", &env.bin_dir)
        .output()
        .expect("spawn aice");
    assert_eq!(out_dir.status.code(), Some(0));
    let doc_dir = parse_json(&String::from_utf8_lossy(&out_dir.stdout)).expect("json");
    assert_eq!(str_field(check_by_id(&doc_dir, "telemetry_ledger"), "status"), "WARN");
}

#[test]
fn doctor_mcp_smoke_hostile_falsification_and_cli_help_flags() {
    // 1. Hostile unit-level falsification of MCP smoke validator
    let ver = env!("CARGO_PKG_VERSION");
    let valid_init = parse_json(&format!(
        r#"{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2024-11-05","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"aice-mcp","version":"{ver}"}}}}}}"#
    ))
    .unwrap();
    let valid_tools = parse_json(
        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"aice_read","description":"read","inputSchema":{"type":"object"}},{"name":"aice_splice","description":"splice","inputSchema":{"type":"object"}}]}}"#,
    )
    .unwrap();
    assert!(aice_cli::cmd_doctor::validate_mcp_smoke_responses(&valid_init, &valid_tools).is_ok());

    let bad_ver = parse_json(
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"aice-mcp","version":"0.0.0"}}}"#,
    )
    .unwrap();
    assert!(aice_cli::cmd_doctor::validate_mcp_smoke_responses(&bad_ver, &valid_tools).is_err());

    let extra_tool = parse_json(
        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"aice_read","description":"r","inputSchema":{"type":"object"}},{"name":"aice_splice","description":"s","inputSchema":{"type":"object"}},{"name":"aice_extra","description":"x","inputSchema":{"type":"object"}}]}}"#,
    )
    .unwrap();
    assert!(aice_cli::cmd_doctor::validate_mcp_smoke_responses(&valid_init, &extra_tool).is_err());

    let missing_tool = parse_json(
        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"aice_read","description":"r","inputSchema":{"type":"object"}}]}}"#,
    )
    .unwrap();
    assert!(aice_cli::cmd_doctor::validate_mcp_smoke_responses(&valid_init, &missing_tool).is_err());

    let bad_rpc = parse_json(&format!(
        r#"{{"jsonrpc":"1.0","id":1,"result":{{"protocolVersion":"2024-11-05","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"aice-mcp","version":"{ver}"}}}}}}"#
    ))
    .unwrap();
    assert!(aice_cli::cmd_doctor::validate_mcp_smoke_responses(&bad_rpc, &valid_tools).is_err());

    // 2. Help & unknown-flag hygiene
    let env = DoctorEnv::new("help_flags");
    let help = env.run(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("doctor"));

    for flag in ["--help", "-h"] {
        let dh = env.run(&["doctor", flag]);
        assert_eq!(dh.status.code(), Some(0));
        let txt = String::from_utf8_lossy(&dh.stdout);
        assert!(txt.contains("aice doctor") && txt.contains("--json"), "txt={txt}");
        assert!(txt.contains("ALL COMMANDS:") && txt.contains("doctor"), "txt={txt}");
    }

    for bad in [&["doctor", "--bogus"][..], &["doctor", "extra-arg"][..]] {
        let r = env.run(bad);
        assert_eq!(r.status.code(), Some(1), "bad args {bad:?} must exit 1");
        assert!(r.stdout.is_empty(), "bad args must not emit stdout");
        assert!(!r.stderr.is_empty(), "bad args must emit stderr diagnostic");
    }
}

#[test]
fn doctor_m4_hook_parity_workspace_formats_disabled_agents_and_routing_health() {
    let env = DoctorEnv::new("m4_checks");
    let path_env = format!("{}:/usr/bin:/bin", env.bin_dir.display());
    env.write_ws("src/lib.rs", "pub fn ok() -> i32 { 1 }\n");

    // 1. Disabled workspace with missing AGENTS.md -> agents_rules MUST PASS
    env.write_ws("aice.config.json", "{\"enabled\": false}\n");
    let dis_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    let ar = check_by_id(&dis_doc, "agents_rules");
    assert_eq!(str_field(ar, "status"), "PASS", "disabled ws missing AGENTS.md should PASS: {ar:?}");

    // 2. `.aicerc` recognition without aice.config.json -> workspace_config PASS (no false missing WARN)
    fs::remove_file(env.ws.join("aice.config.json")).unwrap();
    env.write_ws(".aicerc", "{\"enabled\": true, \"mode\": \"cli\"}\n");
    env.write_ws("AGENTS.md", aice_governance::rules_markdown::MANDATORY_AGENT_RULES_MARKDOWN);
    let rc_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    assert_eq!(str_field(check_by_id(&rc_doc, "workspace_config"), "status"), "PASS");
    fs::remove_file(env.ws.join(".aicerc")).unwrap();

    // 3. `package.json["aice"]` recognition -> workspace_config PASS
    env.write_ws("package.json", "{\"name\":\"demo\",\"aice\":{\"enabled\":true,\"mode\":\"cli\"}}\n");
    let pkg_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    assert_eq!(str_field(check_by_id(&pkg_doc, "workspace_config"), "status"), "PASS");
    fs::remove_file(env.ws.join("package.json")).unwrap();
    env.write_ws("aice.config.json", "{\"enabled\": true, \"mode\": \"cli\"}\n");

    // 4. Stale/mismatched pre_tool_use.py AND legacy --hook=nudge in settings.json -> WARN
    fs::create_dir_all(env.home.join(".claude")).unwrap();
    fs::write(env.home.join(".claude.json"), "{}\n").unwrap();
    let hook_dir = env.home.join(".aice/hooks");
    fs::create_dir_all(&hook_dir).unwrap();
    let hook_py = hook_dir.join("pre_tool_use.py");
    fs::write(&hook_py, "# aice-pre-tool-use-hook v0.0.0\nprint('stale')\n").unwrap();
    fs::set_permissions(&hook_py, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        env.home.join(".claude/settings.json"),
        format!(
            "{{\"hooks\":{{\"PreToolUse\":[{{\"matcher\":\"Read\",\"hooks\":[{{\"type\":\"command\",\"command\":\"python3 {} --hook=nudge\"}}]}}]}}}}\n",
            hook_py.display()
        ),
    )
    .unwrap();
    let stale_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    let ag_stale = check_by_id(&stale_doc, "agent_setup");
    assert_eq!(str_field(ag_stale, "status"), "WARN", "stale hook must WARN: {ag_stale:?}");
    let summary_stale = str_field(ag_stale, "summary");
    assert!(
        summary_stale.contains("stale") || summary_stale.contains("legacy"),
        "expected stale/legacy warning in summary: {summary_stale}"
    );

    // 5. Missing routing.jsonl -> PASS; valid routing.jsonl -> PASS + routingStats/Routing: line
    let tel_dir = env.telemetry_path.parent().unwrap();
    let routing_path = tel_dir.join("routing.jsonl");
    assert!(!routing_path.exists());
    let no_route_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    assert_eq!(str_field(check_by_id(&no_route_doc, "telemetry_ledger"), "status"), "PASS");
    assert_eq!(
        no_route_doc
            .as_object()
            .and_then(|o| o.get("routingLedger"))
            .and_then(JsonValue::as_object)
            .and_then(|v| v.get("exists"))
            .and_then(JsonValue::as_bool),
        Some(false)
    );

    fs::write(
        &routing_path,
        "{\"timestamp\":1,\"projectRoot\":\"/tmp/w\",\"projectName\":\"w\",\"agent\":\"claude\",\"tool\":\"Read\",\"target\":\"src/lib.rs\",\"routing\":\"hook_blocked\",\"reason\":\"native_file_tool\",\"voluntary\":false,\"surface\":\"hook\"}\n",
    )
    .unwrap();
    let route_json_out = env.run_in(&env.ws, &["doctor", "--json"], &path_env);
    let route_doc = parse_json(&String::from_utf8_lossy(&route_json_out.stdout)).expect("json");
    let route_stats = route_doc.as_object().and_then(|o| o.get("routingStats")).and_then(JsonValue::as_object);
    assert!(route_stats.is_some(), "expected routingStats in doctor --json: {route_doc:?}");
    assert_eq!(route_stats.unwrap().get("hookBlockedOps").and_then(JsonValue::as_f64), Some(1.0));
    let route_txt = String::from_utf8_lossy(&env.run_in(&env.ws, &["doctor"], &path_env).stdout).into_owned();
    assert!(route_txt.contains("Routing:"), "expected Routing summary line in doctor text: {route_txt}");

    // 6. Unwritable/directory routing.jsonl -> WARN on telemetry_ledger
    fs::remove_file(&routing_path).unwrap();
    fs::create_dir_all(&routing_path).unwrap();
    let bad_route_doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    assert_eq!(str_field(check_by_id(&bad_route_doc, "telemetry_ledger"), "status"), "WARN");
}

#[test]
fn doctor_missing_hook_script_warns_and_unconfigured_claude_does_not_mask_agy() {
    let env = DoctorEnv::new("hook_masking");
    env.write_ws("aice.config.json", "{\"enabled\": true, \"mode\": \"cli\"}\n");
    env.write_ws("AGENTS.md", aice_governance::rules_markdown::MANDATORY_AGENT_RULES_MARKDOWN);

    let fake_bins = env.root.join("fake_bins");
    make_exec_file(&fake_bins.join("claude"), "#!/bin/sh\nexit 0\n");
    let path_with_claude = format!("{}:{}:/usr/bin:/bin", env.bin_dir.display(), fake_bins.display());

    // Configure agy with native pure-Rust hook wired (no pre_tool_use.py created!)
    let setup_agy = env.run_in(&env.ws, &["agents", "setup", "-a", "agy", "--hook=active"], &path_with_claude);
    assert_eq!(setup_agy.status.code(), Some(0));
    let hook_py = env.home.join(".aice/hooks/pre_tool_use.py");
    assert!(!hook_py.exists(), "native pure-Rust hook setup must NOT create legacy pre_tool_use.py");
    let hooks_json_path = env.home.join(".gemini/config/hooks.json");
    let native_hooks_raw = fs::read_to_string(&hooks_json_path).unwrap();
    assert!(
        native_hooks_raw.contains("agents hook --hook=active"),
        "expected native agents hook in hooks.json: {native_hooks_raw}"
    );

    // 1. Point hooks.json to a missing native binary AND legacy --hook=nudge flag;
    //    unconfigured `claude` on PATH MUST NOT mask `agy` missing-binary / legacy-flag warnings.
    let broken_native = "{\n  \"aice-guard\": {\n    \"PreToolUse\": [\n      {\"matcher\": \"run_command\", \"hooks\": [{\"type\": \"command\", \"command\": \"/nonexistent/aice agents hook --hook=nudge\", \"timeout\": 5}]}\n    ]\n  }\n}\n";
    fs::write(&hooks_json_path, broken_native).unwrap();
    let doc_native = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_with_claude).stdout,
    ))
    .expect("json");
    let ag_native = check_by_id(&doc_native, "agent_setup");
    assert_eq!(str_field(ag_native, "status"), "WARN", "got {ag_native:?}");
    let sum_native = str_field(ag_native, "summary");
    assert!(sum_native.contains("unconfigured FOUND: claude"), "missing unconfigured claude: {sum_native}");
    assert!(
        sum_native.contains("binary missing") && sum_native.contains("legacy"),
        "claude masked native agy warnings: {sum_native}"
    );

    // 2. Legacy python3 pre_tool_use.py entry with missing script & legacy --hook=nudge MUST WARN
    //    (both with unconfigured claude AND alone), then auto-migrate cleanly on `agents setup --hook=active`!
    let legacy_hooks = format!(
        "{{\n  \"aice-guard\": {{\n    \"PreToolUse\": [\n      {{\"matcher\": \"run_command\", \"hooks\": [{{\"type\": \"command\", \"command\": \"python3 {} --hook=nudge\", \"timeout\": 5}}]}}\n    ]\n  }}\n}}\n",
        hook_py.display()
    );
    fs::write(&hooks_json_path, legacy_hooks).unwrap();
    let doc = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_with_claude).stdout,
    ))
    .expect("json");
    let ag = check_by_id(&doc, "agent_setup");
    assert_eq!(str_field(ag, "status"), "WARN", "got {ag:?}");
    let summary = str_field(ag, "summary");
    assert!(summary.contains("unconfigured FOUND: claude"), "missing unconfigured claude: {summary}");
    assert!(
        summary.contains("legacy python3 hook") && summary.contains("script missing") && summary.contains("legacy hook mode"),
        "claude masked legacy agy warnings: {summary}"
    );

    let path_no_claude = format!("{}:/usr/bin:/bin", env.bin_dir.display());
    let doc2 = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_no_claude).stdout,
    ))
    .expect("json");
    let ag2 = check_by_id(&doc2, "agent_setup");
    assert_eq!(str_field(ag2, "status"), "WARN", "missing pre_tool_use.py must WARN: {ag2:?}");
    assert!(str_field(ag2, "summary").contains("script missing"), "got {ag2:?}");

    // 3. Re-running `agents setup -a agy --hook=active` auto-migrates legacy entry to native hook
    //    and deletes any stale pre_tool_use.py so doctor returns PASS.
    fs::create_dir_all(hook_py.parent().unwrap()).unwrap();
    fs::write(&hook_py, "#!/usr/bin/env python3\n").unwrap();
    let migrate = env.run_in(&env.ws, &["agents", "setup", "-a", "agy", "--hook=active"], &path_no_claude);
    assert_eq!(migrate.status.code(), Some(0));
    assert!(!hook_py.exists(), "auto-migration must delete stale pre_tool_use.py");
    let migrated_raw = fs::read_to_string(&hooks_json_path).unwrap();
    assert!(
        migrated_raw.contains("agents hook --hook=active") && !migrated_raw.contains("pre_tool_use.py"),
        "expected migrated native hook in hooks.json: {migrated_raw}"
    );
    let doc3 = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_no_claude).stdout,
    ))
    .expect("json");
    let ag3 = check_by_id(&doc3, "agent_setup");
    assert_eq!(str_field(ag3, "status"), "PASS", "migrated native hook must PASS doctor: {ag3:?}");
}

#[test]
fn doctor_agents_md_disabled_clean_stale_and_over_22kb_cap() {
    let env = DoctorEnv::new("step12_doctor_agents");
    let path_env = format!("{}:/usr/bin:/bin", env.bin_dir.display());

    // 1. Disabled repo with clean existing AGENTS.md (no AICE marker) -> PASS
    env.write_ws("aice.config.json", "{\"enabled\": false}\n");
    env.write_ws("AGENTS.md", "# Project Rules\n\nKeep code clean.\n");
    let doc1 = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    assert_eq!(
        str_field(check_by_id(&doc1, "agents_rules"), "status"),
        "PASS",
        "disabled repo with clean AGENTS.md must PASS: {doc1:?}"
    );

    // 2. Disabled repo with stale AICE:START marker -> WARN + fix `aice disable`
    env.write_ws(
        "AGENTS.md",
        "# Project Rules\n\n<!-- AICE:START v0.9.58 -->\nold\n<!-- AICE:END -->\n",
    );
    let doc2 = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    let ar2 = check_by_id(&doc2, "agents_rules");
    assert_eq!(str_field(ar2, "status"), "WARN");
    assert!(str_field(ar2, "fix").contains("aice disable"), "stale disabled marker must suggest aice disable: {ar2:?}");

    // 3. Enabled repo with >22KB AGENTS.md missing directive -> WARN + fix `aice enable --force`
    env.write_ws("aice.config.json", "{\"enabled\": true}\n");
    env.write_ws("AGENTS.md", &format!("# Large\n\n{}\n", "x".repeat(23_000)));
    let doc3 = parse_json(&String::from_utf8_lossy(
        &env.run_in(&env.ws, &["doctor", "--json"], &path_env).stdout,
    ))
    .expect("json");
    let ar3 = check_by_id(&doc3, "agents_rules");
    assert_eq!(str_field(ar3, "status"), "WARN");
    assert!(
        str_field(ar3, "fix").contains("aice enable --force"),
        "over-22KB enabled AGENTS.md must suggest aice enable --force: {ar3:?}"
    );
}
