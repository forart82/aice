use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct CliEnv {
    dir: PathBuf,
    home: PathBuf,
}

impl CliEnv {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "aice_step20_cli_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { dir, home }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn run(&self, args: &[&str], stdin_data: Option<&str>) -> (i32, String, String) {
        let bin = env!("CARGO_BIN_EXE_aice");
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .current_dir(&self.dir)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn aice");
        if let Some(data) = stdin_data
            && let Some(mut stdin) = child.stdin.take()
        {
            stdin.write_all(data.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().expect("wait aice");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for CliEnv {
    fn drop(&mut self) {
        if let Some(root) = self.dir.parent() {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn assert_has_uniform_err(stderr: &str, label: &str) {
    assert!(
        !stderr.lines().any(|l| l.starts_with("error: ERR ")),
        "case '{label}' must NOT double-prefix `error: ERR `, got stderr:\n{stderr}"
    );
    let has_err = stderr.lines().any(|line| {
        let Some(rest) = line.strip_prefix("ERR ") else {
            return false;
        };
        let Some((loc, reason)) = rest.split_once(" - ") else {
            return false;
        };
        let parts: Vec<&str> = loc.rsplitn(3, ':').collect();
        parts.len() == 3
            && !parts[2].is_empty()
            && parts[1].parse::<usize>().is_ok()
            && parts[0].parse::<usize>().is_ok()
            && !reason.trim().is_empty()
    });
    assert!(
        has_err,
        "case '{label}' must emit uniform `ERR <file>:<line>:<col> - <reason>`, got stderr:\n{stderr}"
    );
}

#[test]
fn universal_err_format_across_all_pre_tx_and_tx_splice_failures() {
    let env = CliEnv::new("universal_err");
    env.write("src/app.rs", "pub fn alpha() -> i32 { 1 }\n");
    fs::write(env.dir.join("img.png"), [0x89, b'P', b'N', b'G', 0x00, 0x01]).unwrap();

    // 1. Governance deny: outside project root
    let (code, _, stderr) = env.run(&["splice", "../escape.rs", "-c", "pub fn x() {}\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "governance outside root");

    // 2. Disallowed regex selector
    let (code, _, stderr) = env.run(&["splice", "src/app.rs:/alpha/", "-c", "pub fn alpha() -> i32 { 2 }\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "regex selector");

    // 3. Invalid selector
    let (code, _, stderr) = env.run(&["splice", "src/app.rs:Lbad-range!", "-c", "x\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "invalid selector");

    // 4. Malformed heredoc manifest (missing === file === header)
    let (code, _, stderr) = env.run(&["splice", "--stdin"], Some("just raw text without header\n"));
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "malformed heredoc manifest");

    // 5. Malformed JSON --batch manifest
    let (code, _, stderr) = env.run(&["splice", "--batch", "{not valid json"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "malformed json batch");

    // 6. Binary file guard (.png)
    let (code, _, stderr) = env.run(&["splice", "img.png", "--overwrite", "-c", "text\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "binary guard");

    // 7. Missing target file with symbol/hunk selector (without --create)
    let (code, _, stderr) = env.run(&["splice", "src/missing.rs", "-s", "missing_fn", "-c", "pub fn missing_fn() {}\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "missing file");

    // 8. Empty splice invocation (no target)
    let (code, _, stderr) = env.run(&["splice"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "missing target");

    // 9. Governance disabled
    let env_dis = CliEnv::new("disabled_err");
    fs::write(env_dis.dir.join("aice.config.json"), "{\"enabled\":false}\n").unwrap();
    env_dis.write("src/app.rs", "pub fn alpha() -> i32 { 1 }\n");
    let (code, _, stderr) = env_dis.run(&["splice", "src/app.rs", "-c", "<<<\n1\n===\n2\n>>>\n"], None);
    assert_ne!(code, 0);
    assert_has_uniform_err(&stderr, "governance disabled");

    // 10. Read-only directory (unwritable target) on Unix (non-root)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ro_dir = env.dir.join("ro_dir");
        fs::create_dir_all(&ro_dir).unwrap();
        let ro_file = ro_dir.join("locked.rs");
        fs::write(&ro_file, "pub fn locked() -> i32 { 1 }\n").unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let probe_writable = fs::write(ro_dir.join(".probe"), b"x").is_ok();
        if !probe_writable {
            let (code, _, stderr) = env.run(
                &["splice", "ro_dir/locked.rs", "-c", "<<<\n1\n===\n2\n>>>\n"],
                None,
            );
            assert_ne!(code, 0, "write to read-only dir must fail");
            assert_has_uniform_err(&stderr, "read-only directory");
        } else {
            let _ = fs::remove_file(ro_dir.join(".probe"));
        }
        let _ = fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn cli_and_mcp_enforce_sfc_firewall_unbypassably_and_disclose_plaintext() {
    let env = CliEnv::new("sfc_and_plaintext_cli");

    let mut vue_lines: Vec<String> = vec![
        "<template>".into(),
        "  <div class=\"box\">hello</div>".into(),
        "</template>".into(),
        "".into(),
        "<script lang=\"ts\">".into(),
    ];
    for i in 6..=17 {
        vue_lines.push(format!("const n{i}: number = {i};"));
    }
    vue_lines.push("const target: number = 18;".into());
    vue_lines.push("</script>".into());
    let valid_vue = vue_lines.join("\n") + "\n";
    env.write("src/App.vue", &valid_vue);
    env.write("src/Widget.svelte", "<script lang=\"ts\">\nexport let count: number = 0;\n</script>\n{#if count > 0}<p>{count}</p>{/if}\n<style>\np { color: blue; }\n</style>\n");
    env.write("src/Page.astro", "---\nconst title: string = 'Hi';\n---\n<h1>{title}</h1>\n<style lang=\"scss\">\n$c: #000;\nh1 { color: $c; }\n</style>\n");
    env.write("notes.txt", "hello\n");
    env.write(".env", "MODE=dev\n");

    // 1. Broken Vue <script lang="ts"> on line 18 MUST fail even with --force!
    let broken_vue = valid_vue.replace("const target: number = 18;", "const target: number = (18 + ;");
    let (code, _, stderr) = env.run(&["splice", "src/App.vue", "--overwrite", "--force", "-c", &broken_vue], None);
    assert_eq!(code, 2, "broken .vue under --force must exit 2, stderr={stderr}");
    assert!(stderr.contains("ERR src/App.vue:18:"), "must report exact line 18:\n{stderr}");
    assert_eq!(env.read("src/App.vue"), valid_vue, "disk .vue must stay byte-identical");

    // 2. Broken Svelte <style> CSS fails with exact remapped line
    let (code, _, stderr) = env.run(
        &[
            "splice",
            "src/Widget.svelte",
            "-c",
            "<<<\np { color: blue; }\n===\np {\n  color: blue\n  margin: 0;\n}\n>>>\n",
        ],
        None,
    );
    assert_eq!(code, 2, "broken .svelte CSS must fail, stderr={stderr}");
    assert_has_uniform_err(&stderr, "broken svelte css");
    assert!(stderr.contains("ERR src/Widget.svelte:7:") || stderr.contains("ERR src/Widget.svelte:8:"), "stderr={stderr}");

    // 3. Broken Astro frontmatter fails with exact remapped line 2
    let (code, _, stderr) = env.run(
        &[
            "splice",
            "src/Page.astro",
            "-c",
            "<<<\nconst title: string = 'Hi';\n===\nconst title: string = (;\n>>>\n",
        ],
        None,
    );
    assert_eq!(code, 2, "broken .astro frontmatter must fail, stderr={stderr}");
    assert!(stderr.contains("ERR src/Page.astro:2:"), "expected exact line 2:\n{stderr}");

    // 4. Valid edits to .vue, .svelte, .astro succeed with NO [PlainText:] tag
    let (code, stdout, stderr) = env.run(
        &[
            "splice",
            "--stdin",
        ],
        Some(concat!(
            "=== src/App.vue ===\n<<<\nconst target: number = 18;\n===\nconst target: number = 42;\n>>>\n",
            "=== src/Widget.svelte ===\n<<<\nexport let count: number = 0;\n===\nexport let count: number = 1;\n>>>\n",
            "=== src/Page.astro ===\n<<<\nconst title: string = 'Hi';\n===\nconst title: string = 'Hello';\n>>>\n",
        )),
    );
    assert_eq!(code, 0, "valid SFC batch must commit: stdout={stdout} stderr={stderr}");
    assert!(!stdout.contains("[PlainText:"), "SFC commit must not emit PlainText tag: {stdout}");

    // 5. Valid PlainText commits (.txt & .env) emit explicit PlainText honesty tag
    let (code, stdout, stderr) = env.run(&["splice", "notes.txt", "-c", "<<<\nhello\n===\nworld\n>>>\n"], None);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("[PlainText: binary/size checked; no AST grammar]"),
        "expected PlainText tag on .txt commit, got:\n{stdout}"
    );

    let (code, stdout, stderr) = env.run(&["splice", ".env", "-c", "<<<\nMODE=dev\n===\nMODE=prod\n>>>\n"], None);
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(
        stdout.contains("[PlainText: binary/size checked; no AST grammar]"),
        "expected PlainText tag on .env commit, got:\n{stdout}"
    );

    // 6. MCP aice_splice enforces SFC firewall, emits PlainText honesty tag, and formats pre-tx governance errors uniformly
    let mcp_input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/App.vue","code":"<<<\nconst target: number = 42;\n===\nconst target: number = (;\n>>>"}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"notes.txt","code":"<<<\nworld\n===\nmcp-world\n>>>"}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"../escape.rs","code":"pub fn x() {}\n"}}}"#, "\n",
    );
    let (code, stdout, stderr) = env.run(&["mcp"], Some(mcp_input));
    assert_eq!(code, 0, "mcp exited {code}, stderr={stderr}");
    let mcp_lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(mcp_lines.len() >= 4, "expected 4 MCP responses, got:\n{stdout}");
    assert!(
        mcp_lines[1].contains("\"isError\":true") && mcp_lines[1].contains("ERR src/App.vue:18:"),
        "MCP broken .vue must fail at exact line 18:\n{}",
        mcp_lines[1]
    );
    assert!(
        !mcp_lines[2].contains("\"isError\":true")
            && mcp_lines[2].contains("[PlainText: binary/size checked; no AST grammar]"),
        "MCP PlainText .txt commit must include honesty tag:\n{}",
        mcp_lines[2]
    );
    assert!(
        mcp_lines[3].contains("\"isError\":true") && mcp_lines[3].contains("ERR ") && mcp_lines[3].contains(":1:1 - "),
        "MCP pre-tx GovernanceError must emit uniform ERR <file>:1:1 - <reason>:\n{}",
        mcp_lines[3]
    );
}
