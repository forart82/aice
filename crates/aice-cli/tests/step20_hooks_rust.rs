use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use aice_governance::{JsonValue, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step20_hook_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn aice_bin() -> &'static str {
    env!("CARGO_BIN_EXE_aice")
}

fn run_hook_no_python(
    args: &[&str],
    cwd: &Path,
    envs: &[(&str, &str)],
    stdin_json: &str,
) -> (Output, std::time::Duration) {
    let start = Instant::now();
    let mut cmd = Command::new(aice_bin());
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", "")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("AICE_HOOK_DISABLED")
        .env_remove("AICE_CALLER_TOOLS")
        .env_remove("ANTIGRAVITY_AGENT_NAME")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("AICE_AGENT_ROLE")
        .env_remove("CLAUDE_AGENT_NAME")
        .env_remove("AICE_CONVERSATION_DB");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aice agents hook");
    child.stdin.as_mut().unwrap().write_all(stdin_json.as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait aice agents hook");
    (out, start.elapsed())
}

fn hook_json_no_python(args: &[&str], cwd: &Path, envs: &[(&str, &str)], stdin_json: &str) -> JsonValue {
    let (out, _) = run_hook_no_python(args, cwd, envs, stdin_json);
    assert_eq!(
        out.status.code(),
        Some(0),
        "hook must exit 0; args={args:?}; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_json(raw.trim()).unwrap_or_else(|e| panic!("invalid hook JSON: {e}\nstdout={raw}"))
}

fn agy_shell(cmd: &str) -> String {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{esc}\"}}}}}}")
}

fn claude_shell(cmd: &str, cwd: &Path) -> String {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{esc}\"}},\"cwd\":\"{}\"}}",
        cwd.display()
    )
}

fn agy_decision(val: &JsonValue) -> Option<&str> {
    val.as_object()?.get("decision")?.as_str()
}

fn agy_overwrite_cmd(val: &JsonValue) -> Option<&str> {
    val.as_object()?.get("overwrite")?.as_object()?.get("CommandLine")?.as_str()
}

fn claude_decision(val: &JsonValue) -> Option<&str> {
    val.as_object()?
        .get("hookSpecificOutput")?
        .as_object()?
        .get("permissionDecision")?
        .as_str()
}

fn claude_updated_cmd(val: &JsonValue) -> Option<&str> {
    val.as_object()?
        .get("hookSpecificOutput")?
        .as_object()?
        .get("updatedInput")?
        .as_object()?
        .get("command")?
        .as_str()
}

#[test]
fn pure_rust_hook_zero_python_latency_routing_and_closed_write_guards() {
    let root = fresh_dir("routing_guards");
    let home = root.join("home");
    let repo = root.join("repo");
    let ext_tmp = root.join("ext_tmpdir");
    for d in [
        home.join(".gemini/config"),
        repo.join("src"),
        repo.join("target"),
        repo.join("build"),
        repo.join("dist"),
        repo.join("node_modules/pkg"),
        repo.join("__pycache__"),
        repo.join(".pytest_cache"),
        ext_tmp.clone(),
    ] {
        fs::create_dir_all(&d).unwrap();
    }
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn answer() -> i32 { 42 }\n").unwrap();
    fs::write(repo.join("a.rs"), "pub fn a() {}\n").unwrap();
    fs::write(repo.join("tmp.rs"), "pub fn tmp() {}\n").unwrap();
    fs::write(repo.join("data.json"), "{\"k\":1}\n").unwrap();
    fs::write(repo.join("out.o"), b"\x7fELF").unwrap();
    fs::write(repo.join("foo.tmp"), "temp\n").unwrap();

    let rlog = root.join("routing.jsonl");
    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
        ("TMPDIR", ext_tmp.to_str().unwrap()),
    ];
    let hook_args = ["agents", "hook", "--hook=active"];

    // 1. Warmup + latency check (< 15ms median wall time) with PATH="" (zero python3!)
    let _ = hook_json_no_python(&hook_args, &repo, &envs, &agy_shell("cat src/lib.rs"));
    let mut times_ms = Vec::new();
    for _ in 0..7 {
        let (out, elapsed) = run_hook_no_python(&hook_args, &repo, &envs, &agy_shell("cat src/lib.rs"));
        assert_eq!(out.status.code(), Some(0));
        times_ms.push(elapsed.as_secs_f64() * 1000.0);
    }
    times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_ms = times_ms[times_ms.len() / 2];
    assert!(
        median_ms < 15.0,
        "pure-Rust hook median wall time must be < 15ms, got {median_ms:.2}ms ({times_ms:?})"
    );

    // 2. --hook=off always allows even governed write, and --agent=agy|claude works on malformed stdin
    let off_agy = hook_json_no_python(&["agents", "hook", "--hook=off"], &repo, &envs, &agy_shell("sed -i 's/42/0/' src/lib.rs"));
    assert_eq!(agy_decision(&off_agy), Some("allow"));
    let off_cl = hook_json_no_python(&["agents", "hook", "--hook=off"], &repo, &envs, &claude_shell("sed -i 's/42/0/' src/lib.rs", &repo));
    assert!(off_cl.as_object().unwrap().is_empty());
    let mal_agy = hook_json_no_python(&["agents", "hook", "--hook=active", "--agent=agy"], &repo, &envs, "{bad json");
    assert_eq!(agy_decision(&mal_agy), Some("allow"));
    let mal_cl = hook_json_no_python(&["agents", "hook", "--hook=active", "--agent=claude"], &repo, &envs, "{bad json");
    assert!(mal_cl.as_object().unwrap().is_empty());

    // 3. CLI mode: simple reads (>80L slices & whole files) silently rewrite; tricky/small reads pass through cleanly
    for (cmd_in, expect_rew) in [
        ("cat src/lib.rs", "AICE_HOOK_ROUTED=1 aice read --full src/lib.rs"),
        ("grep -rn answer src/", "AICE_HOOK_ROUTED=1 aice search -n answer src/"),
        ("head -n 100 src/lib.rs", "AICE_HOOK_ROUTED=1 aice read src/lib.rs:L1-L100"),
    ] {
        let a_res = hook_json_no_python(&hook_args, &repo, &envs, &agy_shell(cmd_in));
        assert_eq!(agy_decision(&a_res), Some("allow"), "agy {cmd_in}");
        assert_eq!(agy_overwrite_cmd(&a_res), Some(expect_rew), "agy rewrite {cmd_in}");

        let c_res = hook_json_no_python(&hook_args, &repo, &envs, &claude_shell(cmd_in, &repo));
        assert_eq!(claude_decision(&c_res), Some("allow"), "claude {cmd_in}");
        assert_eq!(claude_updated_cmd(&c_res), Some(expect_rew), "claude rewrite {cmd_in}");
    }
    for tricky in [
        "cat data.json | jq .",
        "awk '{print $1}' src/lib.rs",
        "grep -v other src/lib.rs",
        "head -c 10 src/lib.rs",
    ] {
        let a_res = hook_json_no_python(&hook_args, &repo, &envs, &agy_shell(tricky));
        assert_eq!(agy_decision(&a_res), Some("allow"), "tricky {tricky}");
        assert!(agy_overwrite_cmd(&a_res).is_none(), "must not rewrite {tricky}");
    }

    // 4. Closed governed shell-write guards (Rule 10 / Pillar 4 / Locked Decision #4; Step 33_01:
    // pure `rm` unlinks pass through so agents can delete whole files as guided by `aice_splice`,
    // while `rm > file`, `rm | tee`, `rm && sed -i`, and all content-mutating shell writes MUST deny)
    for bad_write in [
        "sed -i 's/42/0/' src/lib.rs",
        "echo x > src/lib.rs",
        "echo x >> src/lib.rs",
        "tee src/lib.rs",
        "perl -pi -e 's/42/0/' src/lib.rs",
        "cp a.rs src/lib.rs",
        "cp -f a.rs src/lib.rs",
        "cp -t src a.rs",
        "mv tmp.rs src/lib.rs",
        "mv src/lib.rs /tmp/aice_escaped.rs",
        "mv -t /tmp src/lib.rs",
        "rm src/lib.rs > src/out.rs",
        "rm src/lib.rs | tee src/lib.rs",
        "rm -f src/lib.rs && sed -i 's/42/0/' src/lib.rs",
        "dd if=a.rs of=src/lib.rs",
        "truncate -s 0 src/lib.rs",
        "install a.rs src/lib.rs",
        "install -m 644 a.rs src/lib.rs",
        "install -t src a.rs",
        "sh -c \"mv tmp.rs src/lib.rs\"",
        "cp a.rs target/../src/lib.rs",
    ] {
        let a_res = hook_json_no_python(&hook_args, &repo, &envs, &agy_shell(bad_write));
        assert_eq!(
            agy_decision(&a_res),
            Some("deny"),
            "governed shell write MUST hard-deny (agy): `{bad_write}`, got {a_res:?}"
        );
        let c_res = hook_json_no_python(&hook_args, &repo, &envs, &claude_shell(bad_write, &repo));
        assert_eq!(
            claude_decision(&c_res),
            Some("deny"),
            "governed shell write MUST hard-deny (claude): `{bad_write}`, got {c_res:?}"
        );
    }

    // 5. Build/cache/temp exemptions & Step 33_01 pure `rm` unlink passthrough -> ALL allowed cleanly
    for safe_cmd in [
        "rm src/lib.rs",
        "rm -f src/lib.rs",
        "rm -rf target/",
        "rm -rf build/ dist/",
        "rm -rf node_modules/ __pycache__/ .pytest_cache/",
        "mv out.o target/out.o",
        "rm -f foo.tmp",
        "cp src/lib.rs /tmp/aice_hook_safe_bar",
        "cp src/lib.rs $TMPDIR/aice_hook_safe_bar",
        "cp src/lib.rs target/backup.rs",
        "dd if=/dev/zero of=target/blob.bin bs=1k count=1",
        "truncate -s 0 build/cache.tmp",
        "install -m 755 target/app /tmp/aice_hook_safe_app",
        "cargo clean",
        "make clean",
    ] {
        let a_res = hook_json_no_python(&hook_args, &repo, &envs, &agy_shell(safe_cmd));
        assert_eq!(
            agy_decision(&a_res),
            Some("allow"),
            "safe/rm command MUST pass untouched (agy): `{safe_cmd}`, got {a_res:?}"
        );
        assert!(agy_overwrite_cmd(&a_res).is_none(), "must not rewrite `{safe_cmd}`");
        let c_res = hook_json_no_python(&hook_args, &repo, &envs, &claude_shell(safe_cmd, &repo));
        assert!(
            c_res.as_object().unwrap().is_empty(),
            "safe/rm command MUST pass untouched (claude): `{safe_cmd}`, got {c_res:?}"
        );
    }

    // 6. mode="mcp" (Locked Decision #3): block translatable cat/grep, pass through tricky reads & pure rm, deny writes
    let mcp_repo = root.join("mcp_repo");
    fs::create_dir_all(mcp_repo.join("src")).unwrap();
    fs::write(mcp_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"mcp\"}\n").unwrap();
    fs::write(mcp_repo.join("src/lib.rs"), "pub fn m() {}\n").unwrap();
    fs::write(mcp_repo.join("data.json"), "{\"a\":1}\n").unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    for blocked in [
        "cat src/lib.rs",
        "grep m src/lib.rs",
        "rm src/lib.rs && sed -i 's/m/n/' src/lib.rs",
        "rm src/lib.rs > src/out.rs",
        "cp src/lib.rs src/dup.rs",
    ] {
        let res = hook_json_no_python(&hook_args, &mcp_repo, &envs, &agy_shell(blocked));
        assert_eq!(agy_decision(&res), Some("deny"), "mode=mcp must deny `{blocked}`");
    }
    for ok_mcp in [
        "cat data.json | jq .",
        "awk '{print $1}' src/lib.rs",
        "cargo test | grep FAILED",
        "rm src/lib.rs",
        "rm -rf target/",
    ] {
        let res = hook_json_no_python(&hook_args, &mcp_repo, &envs, &agy_shell(ok_mcp));
        assert_eq!(agy_decision(&res), Some("allow"), "mode=mcp must allow `{ok_mcp}`");
    }

    // 7. Negative gate: retired/unapproved hook modes MUST be rejected (Locked Decision #4)
    for bad_mode in ["--hook=remind", "--hook=nudge", "--hook=strict"] {
        let (out, _) = run_hook_no_python(&["agents", "hook", bad_mode], &repo, &envs, "{}");
        assert_ne!(out.status.code(), Some(0), "hook mode `{bad_mode}` must be rejected");
    }

    // 8. Routing telemetry log populated via aice-telemetry
    let log_txt = fs::read_to_string(&rlog).expect("routing.jsonl created");
    assert!(log_txt.contains("\"routing\":\"hook_routed\""));
    assert!(log_txt.contains("\"routing\":\"hook_blocked\""));
    assert!(log_txt.contains("\"routing\":\"fallback\""));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn pure_rust_sqlite_subagent_reader_real_btree_overflow_wal_and_hostile_inputs() {
    let root = fresh_dir("sqlite_subagent");
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    let src_file = repo.join("src/app.rs");
    fs::write(&src_file, "pub fn main() {}\n").unwrap();

    // Build a real multi-page SQLite v3 DB (with interior + leaf + overflow pages) using sqlite3 in test setup ONLY
    let db_path = root.join("db#subagent?.db");
    let py_build = format!(
        "import sqlite3\n\
c = sqlite3.connect({:?})\n\
c.execute('CREATE TABLE padding(id INTEGER PRIMARY KEY, blob TEXT)')\n\
c.execute('CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, notes TEXT, agent_name TEXT, nesting_depth INTEGER)')\n\
rows = [(f'conv-pad-{{i:04d}}', 'x'*600, 'main', 0) for i in range(180)]\n\
rows.append(('conv-overflow-ro', 'Y'*9000, 'fast-scout', 1))\n\
rows.append(('conv-leaf-ro', 'ok', 'teamwork_interviewer', 1))\n\
rows.append(('conv-main', 'ok', 'main', 0))\n\
c.executemany('INSERT INTO conversation_summaries VALUES (?,?,?,?)', rows)\n\
c.commit(); c.close()\n",
        db_path.to_str().unwrap()
    );
    let st = Command::new("python3").args(["-c", &py_build]).status().expect("create real sqlite fixture");
    assert!(st.success(), "sqlite fixture creation failed");
    assert!(fs::metadata(&db_path).unwrap().len() > 65536, "fixture must span multiple B-tree pages");

    let rlog = root.join("routing.jsonl");
    let hook_args = ["agents", "hook", "--hook=active"];
    let mk_read = |conv_id: &str| {
        format!(
            "{{\"conversationId\":\"{conv_id}\",\"workspacePaths\":[\"{}\"],\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
            repo.display(),
            src_file.display()
        )
    };

    let envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", db_path.to_str().unwrap()),
    ];

    // Real SQLite lookup with ZERO python3 on PATH:
    let r_leaf = hook_json_no_python(&hook_args, &repo, &envs, &mk_read("conv-leaf-ro"));
    assert_eq!(agy_decision(&r_leaf), Some("allow"), "leaf row read-only subagent must fallback");
    let r_over = hook_json_no_python(&hook_args, &repo, &envs, &mk_read("conv-overflow-ro"));
    assert_eq!(agy_decision(&r_over), Some("allow"), "overflow-page row read-only subagent must fallback");
    let r_main = hook_json_no_python(&hook_args, &repo, &envs, &mk_read("conv-main"));
    assert_eq!(agy_decision(&r_main), Some("deny"), "main agent row must stay governed");
    let r_miss = hook_json_no_python(&hook_args, &repo, &envs, &mk_read("conv-missing"));
    assert_eq!(agy_decision(&r_miss), Some("deny"), "unknown conversationId must stay governed");

    // Live uncheckpointed WAL row test: keep SQLite WAL connection open so new row lives ONLY in -wal!
    let wal_db = root.join("live_wal.db");
    let wal_ready = root.join("wal_ready");
    let wal_done = root.join("wal_done");
    let py_wal = format!(
        "import sqlite3, time, pathlib\n\
c = sqlite3.connect({:?})\n\
c.execute('PRAGMA journal_mode=WAL')\n\
c.execute('PRAGMA wal_autocheckpoint=0')\n\
c.execute('CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, agent_name TEXT, nesting_depth INTEGER)')\n\
c.commit()\n\
c.execute(\"INSERT INTO conversation_summaries VALUES ('conv-wal-ro', 'researcher', 1)\")\n\
c.commit()\n\
pathlib.Path({:?}).write_text('ready')\n\
deadline = time.time() + 10\n\
while not pathlib.Path({:?}).exists() and time.time() < deadline: time.sleep(0.02)\n\
c.close()\n",
        wal_db.to_str().unwrap(),
        wal_ready.to_str().unwrap(),
        wal_done.to_str().unwrap()
    );
    let mut wal_writer = Command::new("python3").args(["-c", &py_wal]).spawn().expect("spawn wal writer");
    for _ in 0..200 {
        if wal_ready.is_file() { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(wal_ready.is_file(), "wal writer did not become ready");
    assert!(root.join("live_wal.db-wal").is_file(), "expected live -wal sidecar file");
    let wal_envs = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", wal_db.to_str().unwrap()),
    ];
    let r_wal = hook_json_no_python(&hook_args, &repo, &wal_envs, &mk_read("conv-wal-ro"));
    let _ = fs::write(&wal_done, "done");
    let _ = wal_writer.wait();
    assert_eq!(agy_decision(&r_wal), Some("allow"), "live uncheckpointed WAL row must be read natively");

    // Payload/env role fields short-circuit BEFORE disk DB (even when DB is corrupt!)
    let corrupt_db = root.join("corrupt.db");
    fs::write(&corrupt_db, b"NOT_A_SQLITE_FILE_AT_ALL").unwrap();
    let envs_corrupt = [
        ("HOME", home.to_str().unwrap()),
        ("AICE_AGENT_HOME", home.to_str().unwrap()),
        ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
        ("AICE_CONVERSATION_DB", corrupt_db.to_str().unwrap()),
    ];
    let payload_role = format!(
        "{{\"agent_name\":\"fast-scout\",\"conversationId\":\"conv-main\",\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"Path\":\"{}\"}}}}}}",
        src_file.display()
    );
    let r_role = hook_json_no_python(&hook_args, &repo, &envs_corrupt, &payload_role);
    assert_eq!(agy_decision(&r_role), Some("allow"), "payload role must short-circuit before DB");

    let mut envs_env_role = envs_corrupt.to_vec();
    envs_env_role.push(("ANTIGRAVITY_AGENT_NAME", "qa"));
    let r_env = hook_json_no_python(&hook_args, &repo, &envs_env_role, &mk_read("conv-main"));
    assert_eq!(agy_decision(&r_env), Some("allow"), "env role must short-circuit before DB");

    // Hostile/corrupt DB inputs: empty, truncated header, bad magic, oversized varints, cyclic interior page pointers!
    let mut cyclic_db = vec![0u8; 4096 * 2];
    cyclic_db[..16].copy_from_slice(b"SQLite format 3\0");
    cyclic_db[16..18].copy_from_slice(&4096u16.to_be_bytes());
    cyclic_db[18] = 1;
    cyclic_db[19] = 1;
    cyclic_db[21] = 64;
    cyclic_db[22] = 32;
    cyclic_db[23] = 32;
    cyclic_db[56..60].copy_from_slice(&1u32.to_be_bytes());
    // Page 1 interior table B-tree at offset 100 pointing to page 2
    cyclic_db[100] = 0x05; // interior table
    cyclic_db[103..105].copy_from_slice(&1u16.to_be_bytes()); // 1 cell
    cyclic_db[108..112].copy_from_slice(&2u32.to_be_bytes()); // rightmost = page 2
    cyclic_db[112..114].copy_from_slice(&200u16.to_be_bytes()); // cell ptr -> 200
    cyclic_db[200..204].copy_from_slice(&2u32.to_be_bytes()); // left child = page 2
    cyclic_db[204] = 1; // rowid=1
    // Page 2 interior table B-tree pointing cyclically back to page 2 and page 1!
    let p2 = 4096;
    cyclic_db[p2] = 0x05;
    cyclic_db[p2 + 3..p2 + 5].copy_from_slice(&1u16.to_be_bytes());
    cyclic_db[p2 + 8..p2 + 12].copy_from_slice(&2u32.to_be_bytes());
    cyclic_db[p2 + 12..p2 + 14].copy_from_slice(&100u16.to_be_bytes());
    cyclic_db[p2 + 100..p2 + 104].copy_from_slice(&1u32.to_be_bytes());
    cyclic_db[p2 + 104..p2 + 113].copy_from_slice(&[0xff; 9]); // max varint

    for (name, bytes) in [
        ("empty.db", Vec::new()),
        ("trunc.db", b"SQLite format 3\0short".to_vec()),
        ("magic.db", b"NotSQLiteFormat3\0\x10\x00".to_vec()),
        ("cyclic.db", cyclic_db),
    ] {
        let p = root.join(name);
        fs::write(&p, &bytes).unwrap();
        let h_envs = [
            ("HOME", home.to_str().unwrap()),
            ("AICE_AGENT_HOME", home.to_str().unwrap()),
            ("AICE_ROUTING_TELEMETRY_PATH", rlog.to_str().unwrap()),
            ("AICE_CONVERSATION_DB", p.to_str().unwrap()),
        ];
        let (out, elapsed) = run_hook_no_python(&hook_args, &repo, &h_envs, &mk_read("conv-leaf-ro"));
        assert_eq!(out.status.code(), Some(0), "hostile DB `{name}` must not crash");
        assert!(elapsed.as_millis() < 500, "hostile DB `{name}` must not loop");
        let parsed = parse_json(String::from_utf8_lossy(&out.stdout).trim()).expect("valid json");
        assert_eq!(agy_decision(&parsed), Some("deny"), "hostile DB `{name}` must fail safe to false (deny)");
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn native_hook_setup_legacy_migration_doctor_and_uninstall_lifecycle() {
    let root = fresh_dir("setup_migration");
    let home = root.join("home");
    let ws = root.join("ws");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(home.join(".aice/hooks")).unwrap();
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(home.join(".claude.json"), "{}\n").unwrap();
    fs::write(ws.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();

    let run_cli = |args: &[&str]| -> Output {
        Command::new(aice_bin())
            .args(args)
            .current_dir(&ws)
            .env("HOME", &home)
            .env("AICE_AGENT_HOME", &home)
            .env("AICE_HOME", home.join(".aice_state"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .expect("run aice")
    };

    // 1. Default setup (no --hook) keeps hooks off and writes ZERO pre_tool_use.py (Locked Decision #3)
    let off_setup = run_cli(&["agents", "setup", "-a", "agy"]);
    assert_eq!(off_setup.status.code(), Some(0));
    assert!(!home.join(".gemini/config/hooks.json").exists());
    assert!(!home.join(".aice/hooks/pre_tool_use.py").exists());

    // 2. Seed legacy python3 pre_tool_use.py hook entries + stale script file -> doctor warns!
    let legacy_py = home.join(".aice/hooks/pre_tool_use.py");
    fs::write(&legacy_py, "# aice-pre-tool-use-hook v0.9.59 default=active\n").unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        "{\"hooks\":{\"PreToolUse\":[{\"matcher\":\"Bash\",\"hooks\":[{\"type\":\"command\",\"command\":\"echo user-claude\"}]},{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 ~/.aice/hooks/pre_tool_use.py --hook=active\"}]}]}}\n",
    )
    .unwrap();
    fs::write(
        home.join(".gemini/config/hooks.json"),
        "{\"user-hook\":{},\"aice-guard\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 ~/.aice/hooks/pre_tool_use.py --hook=nudge\",\"timeout\":5}]}]}}\n",
    )
    .unwrap();

    let doc_legacy = parse_json(&String::from_utf8_lossy(&run_cli(&["doctor", "--json"]).stdout)).unwrap();
    let ag_legacy = doc_legacy
        .as_object().unwrap().get("checks").unwrap().as_array().unwrap()
        .iter().find(|c| c.as_object().unwrap().get("id").and_then(JsonValue::as_str) == Some("agent_setup"))
        .unwrap().as_object().unwrap();
    assert_eq!(ag_legacy.get("status").and_then(JsonValue::as_str), Some("WARN"), "legacy python3 hook must WARN: {ag_legacy:?}");

    // 3. `aice agents setup --hook=active` auto-migrates BOTH configs to native binary with ZERO python3 and deletes legacy pre_tool_use.py!
    let mig = run_cli(&["agents", "setup", "--hook=active"]);
    assert_eq!(mig.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&mig.stderr));
    let claude_set = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let agy_hooks = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(!claude_set.contains("python3") && !claude_set.contains("pre_tool_use.py"), "claude still legacy: {claude_set}");
    assert!(claude_set.contains("agents hook --hook=active") && claude_set.contains("echo user-claude"), "claude bad: {claude_set}");
    assert!(!agy_hooks.contains("python3") && !agy_hooks.contains("pre_tool_use.py"), "agy still legacy: {agy_hooks}");
    assert!(agy_hooks.contains("agents hook --hook=active") && agy_hooks.contains("user-hook"), "agy bad: {agy_hooks}");
    assert!(!legacy_py.exists(), "stale legacy pre_tool_use.py must be deleted after migration");

    // 3b. Doctor now reports agent_setup PASS with ZERO pre_tool_use.py on disk!
    let doc_native = parse_json(&String::from_utf8_lossy(
        &Command::new(aice_bin())
            .args(["doctor", "--json"])
            .current_dir(&ws)
            .env("HOME", &home)
            .env("AICE_AGENT_HOME", &home)
            .env("AICE_HOME", home.join(".aice_state"))
            .env("PATH", "/usr/bin:/bin")
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .expect("doctor native")
            .stdout,
    ))
    .unwrap();
    let ag_native = doc_native
        .as_object().unwrap().get("checks").unwrap().as_array().unwrap()
        .iter().find(|c| c.as_object().unwrap().get("id").and_then(JsonValue::as_str) == Some("agent_setup"))
        .unwrap().as_object().unwrap();
    assert_eq!(ag_native.get("status").and_then(JsonValue::as_str), Some("PASS"), "native hook without pre_tool_use.py must PASS doctor: {ag_native:?}");

    // 4. `aice agents remove` cleanly strips native hook entries while preserving user hooks, then re-setup for uninstall.sh test!
    let rem = run_cli(&["agents", "remove"]);
    assert_eq!(rem.status.code(), Some(0));
    let cl_rem = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let ag_rem = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(cl_rem.contains("echo user-claude") && !cl_rem.contains("agents hook"), "agents remove failed claude: {cl_rem}");
    assert!(ag_rem.contains("user-hook") && !ag_rem.contains("aice-guard"), "agents remove failed agy: {ag_rem}");
    assert_eq!(run_cli(&["agents", "setup", "--hook=active"]).status.code(), Some(0));

    // 5. uninstall.sh fallback (no aice on PATH) cleanly strips native `aice agents hook` entries while preserving user hooks!
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let un = Command::new("bash")
        .arg(repo_root.join("uninstall.sh"))
        .args(["-y", "--keep-telemetry", "--keep-project-configs"])
        .env("HOME", &home)
        .env("AICE_AGENT_HOME", &home)
        .env("AICE_HOME", home.join(".aice_state"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run uninstall.sh");
    assert!(un.status.success(), "uninstall stderr={}", String::from_utf8_lossy(&un.stderr));
    let claude_after = fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let agy_after = fs::read_to_string(home.join(".gemini/config/hooks.json")).unwrap();
    assert!(claude_after.contains("echo user-claude") && !claude_after.contains("agents hook"), "claude not cleaned: {claude_after}");
    assert!(agy_after.contains("user-hook") && !agy_after.contains("aice-guard") && !agy_after.contains("agents hook"), "agy not cleaned: {agy_after}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn concurrent_pure_rust_hook_routing_jsonl_atomic_no_corruption() {
    let root = fresh_dir("concurrent_rlog");
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/w.rs"), "pub fn w() {}\n").unwrap();
    let rlog = root.join("routing.jsonl");

    let n = 16usize;
    let mut children = Vec::with_capacity(n);
    for i in 0..n {
        let payload = agy_shell(&format!("awk '{{print $1}}' src/w.rs # worker-{i}"));
        let mut child = Command::new(aice_bin())
            .args(["agents", "hook", "--hook=active"])
            .current_dir(&repo)
            .env("PATH", "")
            .env("HOME", &home)
            .env("AICE_AGENT_HOME", &home)
            .env("AICE_ROUTING_TELEMETRY_PATH", &rlog)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn worker");
        child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
        drop(child.stdin.take());
        children.push(child);
    }
    for child in children {
        let out = child.wait_with_output().expect("wait worker");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    }
    let content = fs::read_to_string(&rlog).expect("read routing.jsonl");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), n, "expected {n} routing lines, got {}", lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let parsed = parse_json(line).unwrap_or_else(|e| panic!("corrupt line #{idx}: {e}\n{line}"));
        let obj = parsed.as_object().unwrap();
        assert_eq!(obj.get("routing").and_then(JsonValue::as_str), Some("fallback"));
        assert_eq!(obj.get("reason").and_then(JsonValue::as_str), Some("shell_read_passthrough"));
    }

    let _ = fs::remove_dir_all(&root);
}
