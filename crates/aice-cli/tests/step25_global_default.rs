//! Step 25_01: zero-config global default (MCP root adoption, hooks, doctor).
//! Real binary, real temp repos, isolated HOME. Security negatives included.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("aice_s25_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::canonicalize(&d).unwrap()
}

fn run(args: &[&str], cwd: &Path, home: &Path, stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("AICE_HOME", home.join(".aice"))
        .env("AICE_AGENT_HOME", home)
        .env_remove("AICE_HOOK_DISABLED")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(stdin.as_bytes()).unwrap();
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

fn mcp_read(cwd: &Path, home: &Path, target: &str) -> String {
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"paths":["{target}"]}}}}}}"#
    );
    let out = run(&["mcp"], cwd, home, &format!("{init}\n{call}\n"));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn project(label: &str, marker: &str, cfg: Option<&str>) -> (PathBuf, PathBuf) {
    let root = fresh(label);
    let (home, repo) = (root.join("home"), root.join("repo"));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    if marker == ".git" {
        fs::create_dir_all(repo.join(".git")).unwrap();
    } else {
        fs::write(repo.join(marker), "[package]\nname=\"x\"\n").unwrap();
    }
    fs::write(repo.join("src/lib.rs"), "pub fn zero_config_marker_fn() -> i32 { 7 }\n").unwrap();
    if let Some(c) = cfg {
        fs::write(repo.join("aice.config.json"), c).unwrap();
    }
    (home, repo)
}

#[test]
fn global_mcp_from_neutral_cwd_adopts_marker_project_without_aice_config() {
    for marker in [".git", "Cargo.toml", "go.mod", "pyproject.toml", "composer.json"] {
        let (home, repo) = project("adopt", marker, None);
        let target = repo.join("src/lib.rs");
        let txt = mcp_read(&home, &home, target.to_str().unwrap());
        assert!(txt.contains("zero_config_marker_fn"), "{marker}: {txt}");
    }
}

#[test]
fn opt_out_config_fails_closed_for_mcp_cli_and_active_hook() {
    let (home, repo) = project("optout", ".git", Some("{\"enabled\": false}\n"));
    let target = repo.join("src/lib.rs");
    let txt = mcp_read(&home, &home, target.to_str().unwrap());
    assert!(!txt.contains("zero_config_marker_fn"), "{txt}");
    let cli = run(&["read", "src/lib.rs"], &repo, &home, "");
    assert!(!String::from_utf8_lossy(&cli.stdout).contains("zero_config_marker_fn"));
    assert!(!cli.status.success());
    let payload = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"cat {}\"}}}}}}",
        target.display()
    );
    let hook = run(&["agents", "hook", "--hook=active"], &repo, &home, &payload);
    let h = String::from_utf8_lossy(&hook.stdout);
    assert!(!h.contains("deny") && !h.contains("overwrite"), "opt-out must pass through: {h}");
}

#[test]
fn active_hook_governs_marker_project_but_never_neutral_roots() {
    let (home, repo) = project("hook", ".git", None);
    let payload = |p: &Path| {
        format!(
            "{{\"toolCall\":{{\"name\":\"read_file\",\"args\":{{\"AbsolutePath\":\"{}\"}}}}}}",
            p.display()
        )
    };
    let inside = run(&["agents", "hook", "--hook=active"], &repo, &home, &payload(&repo.join("src/lib.rs")));
    let h = String::from_utf8_lossy(&inside.stdout);
    assert!(h.contains("deny") || h.contains("overwrite"), "marker project must be governed: {h}");
    let off = run(&["agents", "hook", "--hook=off"], &repo, &home, &payload(&repo.join("src/lib.rs")));
    assert!(!String::from_utf8_lossy(&off.stdout).contains("deny"));
    let loose = fresh("loose");
    fs::write(loose.join("n.txt"), "x").unwrap();
    let outside = run(&["agents", "hook", "--hook=active"], &loose, &home, &payload(&loose.join("n.txt")));
    assert!(!String::from_utf8_lossy(&outside.stdout).contains("deny"));
}

#[test]
fn global_mcp_blocks_system_roots_traversal_and_symlink_escape() {
    let (home, repo) = project("neg", ".git", None);
    let secret = fresh("secret");
    fs::write(secret.join("s.txt"), "TOP_SECRET_CONTENT").unwrap();
    std::os::unix::fs::symlink(&secret, repo.join("link")).unwrap();
    let trav = format!("{}/src/../../../{}/s.txt", repo.display(), secret.strip_prefix("/").unwrap().display());
    let link = repo.join("link/s.txt");
    for t in ["/etc/passwd", "/", home.to_str().unwrap(), "/tmp", "/usr/bin", "/proc/self/environ", trav.as_str(), link.to_str().unwrap()] {
        let txt = mcp_read(&home, &home, t);
        assert!(!txt.contains("TOP_SECRET_CONTENT") && !txt.contains("root:x:"), "{t}: {txt}");
        assert!(txt.contains("isError") || txt.contains("error"), "{t} must be an error: {txt}");
    }
}

#[test]
fn doctor_passes_without_project_config_or_agents_md() {
    let (home, repo) = project("doctor", ".git", None);
    let out = run(&["doctor", "--json"], &repo, &home, "");
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    for id in ["workspace_config", "agents_rules"] {
        let i = s.find(id).unwrap_or_else(|| panic!("{id} missing: {s}"));
        let tail = &s[i..];
        let end = tail.find("},{").unwrap_or(tail.len());
        assert!(tail[..end].contains("\"pass\"") || tail[..end].contains("\"PASS\"") || tail[..end].contains("Pass"), "{id}: {}", &tail[..end]);
    }
}
