//! Step 31_01: Comprehensive Red -> Green -> Refactor real-data TDD + adversarial tests
//! covering all 12 core AICE bug & UX fixes (`F01/F02/F03/F05/F06/F08/F11/F12` +
//! `#02/#10/#21/#22/#24/#26/#47/#50/#51/#60`). Zero mocked production logic.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use aice_governance::{GLOBAL_GEMINI_RULES_MARKDOWN, JsonValue, parse_json};
use aice_telemetry::count_cl100k;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Ws {
    base: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    tel: PathBuf,
}

impl Ws {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("aice_s31_core_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let home = base.join("home");
        let tel = base.join("tel");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&tel).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let repo = base.join("repo");
        let home = base.join("home");
        let tel = base.join("tel");
        fs::write(repo.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { base, repo, home, tel }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.repo.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(&self.repo).args(args).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.name", "s31dev"]);
        self.git(&["config", "user.email", "s31@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn run_cli(&self, args: &[&str], env_extra: &[(&str, &str)]) -> Output {
        run_cli_in(&self.repo, &self.home, &self.tel, args, None, env_extra)
    }

    fn run_cli_stdin(&self, args: &[&str], stdin_data: &str, env_extra: &[(&str, &str)]) -> Output {
        run_cli_in(&self.repo, &self.home, &self.tel, args, Some(stdin_data), env_extra)
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("AICE_HOME", self.home.join(".aice"))
            .env("AICE_TELEMETRY_DIR", &self.tel)
            .env_remove("AICE_TELEMETRY_SUPPRESS")
            .env_remove("CI")
            .env_remove("GITHUB_ACTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().unwrap();
            writeln!(
                stdin,
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"s31","version":"1"}}}}}}"#
            )
            .unwrap();
            for r in reqs {
                writeln!(stdin, "{r}").unwrap();
            }
        }
        let out = child.wait_with_output().expect("wait aice mcp");
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.trim_start().starts_with('{'))
            .map(|l| parse_json(l).expect("valid mcp json"))
            .skip(1)
            .collect()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn run_cli_in(
    cwd: &Path,
    home: &Path,
    tel: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
    env_extra: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
    cmd.args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("AICE_HOME", home.join(".aice"))
        .env("AICE_TELEMETRY_DIR", tel)
        .env_remove("AICE_TELEMETRY_SUPPRESS")
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS");
    for (k, v) in env_extra {
        cmd.env(k, v);
    }
    if let Some(input) = stdin_data {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice cli");
        child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
        drop(child.stdin.take());
        child.wait_with_output().expect("wait aice cli")
    } else {
        cmd.output().expect("run aice cli")
    }
}

fn mcp_text(msg: &JsonValue) -> String {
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

fn mcp_is_err(msg: &JsonValue) -> bool {
    msg.as_object().is_some_and(|o| o.contains_key("error"))
        || msg
            .as_object()
            .and_then(|o| o.get("result"))
            .and_then(JsonValue::as_object)
            .and_then(|r| r.get("isError"))
            .and_then(JsonValue::as_bool)
            == Some(true)
}

fn read_jsonl(path: &Path) -> Vec<JsonValue> {
    if !path.is_file() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| parse_json(l).expect("valid jsonl"))
        .collect()
}

fn i64_f(row: &JsonValue, key: &str) -> i64 {
    row.as_object().and_then(|o| o.get(key)).and_then(JsonValue::as_i64).unwrap()
}

// ───────────────────── 1. F01 / #10: `aice search` 7.5s Hang & Budget ─────────────────────

#[test]
fn s31_01_f01_search_wall_budget_and_non_code_skip_stay_fast_on_large_repo() {
    let ws = Ws::new("f01_speed");
    ws.init_git();
    // Create 350 substantial Rust files so unbounded AST parsing would burn seconds of CPU
    for i in 0..350 {
        let mut body = format!("use std::collections::BTreeMap;\npub struct Module{i:03} {{ pub id: usize }}\nimpl Module{i:03} {{\n");
        for j in 0..8 {
            body.push_str(&format!(
                "    pub fn compute_{j}(&self, x: i64) -> i64 {{ let mut m = BTreeMap::new(); m.insert(self.id, x + {j}); *m.get(&self.id).unwrap_or(&0) }}\n"
            ));
        }
        body.push_str("}\n");
        ws.write(&format!("crates/pkg_{:02}/src/mod_{i:03}.rs", i / 25), &body);
    }
    ws.write("docs/notes.md", "# Release Notes\nTarget marker v0.9.64 ready.\n");
    ws.write("docs/styles.css", ".brand-mark { color: #112233; }\n");
    ws.commit_all("seed large workspace");

    // 1. Non-code Markdown search skips workspace AST parsing completely -> well under 500ms
    let t_md = Instant::now();
    let r_md = ws.run_cli(&["search", "v0\\.9\\.64", "docs/notes.md"], &[]);
    let md_ms = t_md.elapsed().as_millis();
    assert_eq!(r_md.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_md.stderr));
    assert!(String::from_utf8_lossy(&r_md.stdout).contains("v0.9.64"));
    assert!(md_ms < 500, "non-code markdown search took {md_ms}ms (expected < 500ms)");

    // 2. Non-code CSS search -> well under 500ms
    let t_css = Instant::now();
    let r_css = ws.run_cli(&["search", "brand-mark", "docs/styles.css"], &[]);
    let css_ms = t_css.elapsed().as_millis();
    assert_eq!(r_css.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&r_css.stdout).contains("brand-mark"));
    assert!(css_ms < 500, "CSS search took {css_ms}ms (expected < 500ms)");

    // 3. Code search (Rich tier & Compact tier 10 hits) on 350-file repo -> bounded <= 200ms enrich, total < 1000ms
    let t_rich = Instant::now();
    let r_rich = ws.run_cli(&["search", "Module007", "crates/pkg_00/src/mod_007.rs"], &[]);
    let rich_ms = t_rich.elapsed().as_millis();
    assert_eq!(r_rich.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&r_rich.stdout).contains("Module007"));
    assert!(rich_ms < 1_000, "Rich search on 350-file repo took {rich_ms}ms (deadline missed!)");

    let t_cmp = Instant::now();
    let r_cmp = ws.run_cli(&["search", "pub struct Module00", "crates/pkg_00/"], &[]);
    let cmp_ms = t_cmp.elapsed().as_millis();
    assert_eq!(r_cmp.status.code(), Some(0));
    assert!(cmp_ms < 1_000, "Compact search on 350-file repo took {cmp_ms}ms (deadline missed!)");
}

// ───────────────────── 2. F05: `aice search` Token Bloat & Churn Gate ─────────────────────

#[test]
fn s31_02_f05_search_gates_stale_git_and_prevents_tiny_hit_header_bloat() {
    let ws = Ws::new("f05_bloat");
    ws.init_git();
    ws.write("src/base.ts", "export class ScreenBase { public mount() {} }\n");
    // 10 screen files (Compact tier) with 1-line `public readonly id` + many test callers
    for i in 0..10 {
        ws.write(
            &format!("src/ui/screens/Screen{i:02}.ts"),
            &format!(
                "import {{ ScreenBase }} from '../../base';\nexport class Screen{i:02} extends ScreenBase {{\n  public readonly id: string = 'modal-screen-{i:02}';\n  public render() {{ return this.id; }}\n}}\n"
            ),
        );
        for t in 0..5 {
            ws.write(
                &format!("src/tests/AuditUiInputFixes{t}_Screen{i:02}.test.ts"),
                &format!("import {{ Screen{i:02} }} from '../ui/screens/Screen{i:02}';\nexport const s = new Screen{i:02}();\n"),
            );
        }
    }
    ws.commit_all("initial stale commit 3 months ago");

    // 1. Clean 1-commit Compact search for non-identifier `"public readonly id"`:
    //    - ZERO stale `// git:` banners
    //    - NOT bloated 3x by verbose uses/used-by/also-in headers!
    let r_clean = ws.run_cli(&["search", "public readonly id", "src/ui/screens/"], &[]);
    assert_eq!(r_clean.status.code(), Some(0));
    let out_clean = String::from_utf8_lossy(&r_clean.stdout);
    assert!(!out_clean.contains("// git:"), "clean 1-commit search leaked stale // git::\n{out_clean}");
    assert!(!out_clean.contains("// used-by:"), "tiny 1-line non-ident search bloated with // used-by::\n{out_clean}");
    assert!(!out_clean.contains("// also-in"), "tiny 1-line non-ident search bloated with // also-in:\n{out_clean}");
    let gains = read_jsonl(&ws.tel.join("gains.jsonl"));
    let row = gains.last().expect("gain row");
    let a1 = i64_f(row, "a1");
    let rn = i64_f(row, "rn");
    assert!(a1 <= rn * 2, "tiny search hit still bloated >2x! a1={a1} vs rn={rn}\n{out_clean}");

    // 2. Clean 1-commit Rich search (2 files) for regex `"modal-screen-00|modal-screen-01"`:
    //    - ZERO stale `// git:` and ZERO bloated boilerplate headers
    let r_rich = ws.run_cli(&["search", "modal-screen-00|modal-screen-01", "src/ui/screens/"], &[]);
    assert_eq!(r_rich.status.code(), Some(0));
    let out_rich = String::from_utf8_lossy(&r_rich.stdout);
    assert!(!out_rich.contains("// git:"), "rich 1-commit clean leaked // git::\n{out_rich}");
    assert!(!out_rich.contains("// used-by:"), "tiny rich non-ident leaked // used-by::\n{out_rich}");

    // 3. High-churn (>= 2 commits) AND dirty files MUST still emit `// git:` on search!
    ws.write(
        "src/ui/screens/Screen00.ts",
        "import { ScreenBase } from '../../base';\nexport class Screen00 extends ScreenBase {\n  public readonly id: string = 'modal-screen-00-v2';\n  public render() { return this.id; }\n}\n",
    );
    ws.commit_all("second commit on Screen00");
    let r_hot = ws.run_cli(&["search", "modal-screen-00-v2", "src/ui/screens/Screen00.ts"], &[]);
    assert_eq!(r_hot.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&r_hot.stdout).contains("// git:"),
        "2-commit high-churn search must emit // git::\n{}",
        String::from_utf8_lossy(&r_hot.stdout)
    );

    ws.write(
        "src/ui/screens/Screen01.ts",
        "import { ScreenBase } from '../../base';\nexport class Screen01 extends ScreenBase {\n  public readonly id: string = 'modal-screen-01-dirty';\n  public render() { return this.id; }\n}\n",
    );
    let r_dirty = ws.run_cli(&["search", "modal-screen-01-dirty", "src/ui/screens/Screen01.ts"], &[]);
    assert_eq!(r_dirty.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&r_dirty.stdout).contains("// git:"),
        "dirty file search must emit // git::\n{}",
        String::from_utf8_lossy(&r_dirty.stdout)
    );
}

// ───────────────────── 3. F02: `aice read <dir>/:<sel>` ─────────────────────

#[test]
fn s31_03_f02_dir_selectors_alias_files_and_fast_fail_unsupported() {
    let ws = Ws::new("f02_dir_sel");
    for i in 0..60 {
        ws.write(&format!("src/mod_{i:02}.rs"), &format!("pub fn f_{i}(x: i32) -> i32 {{ x + {i} }}\n"));
    }
    ws.write("tiny/a.rs", "pub fn alpha() -> i32 { 1 }\npub fn beta() -> i32 { 2 }\n");

    // 1. CLI `src/:files` aliases cleanly to fast discovery (rc=0, no empty `// ...` stubs!)
    let t0 = Instant::now();
    let r_files = ws.run_cli(&["read", "src/:files"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_files.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_files.stderr));
    let out_files = String::from_utf8_lossy(&r_files.stdout);
    assert!(t0.elapsed().as_millis() < 1_000, "src/:files was slow");
    assert!(out_files.contains("mod_00.rs"), "src/:files did not list files:\n{out_files}");
    assert!(!out_files.contains("[compacted to :outline"), "src/:files expanded files into stubs:\n{out_files}");

    // 2. MCP `{"path": "src/:files"}` also routes cleanly to files discovery
    let [m_files] = ws
        .run_mcp(&[r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/:files"}}}"#])
        .try_into()
        .unwrap();
    assert!(!mcp_is_err(&m_files), "MCP src/:files failed: {}", m_files.to_compact_string());
    assert!(mcp_text(&m_files).contains("mod_00.rs"), "{}", mcp_text(&m_files));

    // 3. `tiny/:outline` propagates outline cleanly (does not dump raw bodies)
    let r_ol = ws.run_cli(&["read", "tiny/:outline"], &[]);
    assert_eq!(r_ol.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_ol.stderr));
    let out_ol = String::from_utf8_lossy(&r_ol.stdout);
    assert!(out_ol.contains("alpha") && out_ol.contains("beta"), "tiny/:outline missing symbols:\n{out_ol}");

    // 4. Unsupported selectors on directories MUST fast-fail rc=1 with explicit hint (CLI + MCP)!
    for bad in ["src/:foo", "src/:L1-L10", "src/:/fn/"] {
        let r_bad = ws.run_cli(&["read", bad], &[]);
        assert_eq!(r_bad.status.code(), Some(1), "expected rc=1 for `{bad}`");
        let err = String::from_utf8_lossy(&r_bad.stderr);
        assert!(
            err.contains("Cannot apply selector") && err.contains("directory"),
            "missing directory selector hint for `{bad}`: {err}"
        );
        assert!(r_bad.stdout.is_empty(), "failed dir selector must not emit stdout for `{bad}`");
    }
    let [m_bad] = ws
        .run_mcp(&[r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/:foo"}}}"#])
        .try_into()
        .unwrap();
    assert!(mcp_is_err(&m_bad), "MCP src/:foo must return isError:true");
    assert!(mcp_text(&m_bad).contains("directory"), "{}", mcp_text(&m_bad));
}

// ───────────────────── 4. #02: Mixed-Batch Realistic Native Baseline ─────────────────────

#[test]
fn s31_04_mixed_batch_realistic_native_never_drops_full_file_baselines() {
    let ws = Ws::new("p02_mixed_rn");
    ws.write("src/tiny.rs", "pub fn a() -> i32 { 1 }\npub fn b() -> i32 { 2 }\n");
    for i in 0..15 {
        let mut body = format!("// Full module {i}\n");
        for j in 0..25 {
            body.push_str(&format!("pub fn worker_{i}_{j}(v: i64) -> i64 {{ (v + {j}) * ({i} + 3) }}\n"));
        }
        ws.write(&format!("src/full_{i:02}.rs"), &body);
    }

    // 1. Non-truncated mixed batch: 1 small slice (`src/tiny.rs:L1-L1`) + 1 full file (`src/full_00.rs`)
    let r_mix = ws.run_cli(&["read", "src/tiny.rs:L1-L1", "src/full_00.rs"], &[]);
    assert_eq!(r_mix.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_mix.stderr));
    let gains1 = read_jsonl(&ws.tel.join("gains.jsonl"));
    let row1 = gains1.last().unwrap();
    let rn1 = i64_f(row1, "rn");
    let a1_1 = i64_f(row1, "a1");
    assert!(
        rn1 > 100,
        "mixed batch dropped full_00.rs baseline and collapsed rn={rn1} (a1={a1_1})!"
    );

    // 2. Truncated mixed batch: 1 tiny symbol (`src/tiny.rs:a`) + 15 full files under 8.8KB cap
    let mut args = vec!["read", "src/tiny.rs:a"];
    let names: Vec<String> = (0..15).map(|i| format!("src/full_{i:02}.rs")).collect();
    for n in &names {
        args.push(n.as_str());
    }
    let r_trunc = ws.run_cli(&args, &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_trunc.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_trunc.stderr));
    let gains2 = read_jsonl(&ws.tel.join("gains.jsonl"));
    let row2 = gains2.last().unwrap();
    let rn2 = i64_f(row2, "rn");
    let a1_2 = i64_f(row2, "a1");
    let rs2 = i64_f(row2, "rs");
    assert!(
        rn2 > 100 && rn2 <= a1_2 && rs2 <= 0,
        "truncated mixed batch collapsed rn={rn2} vs a1={a1_2} rs={rs2} (expected delivered baseline, not 4t!)"
    );
}

// ───────────────────── 5. F03: Empty Output & Case-Insensitive Glob ─────────────────────

#[test]
fn s31_05_f03_never_empty_output_and_case_insensitive_glob_fallback() {
    let ws = Ws::new("f03_empty_glob");
    fs::create_dir_all(ws.repo.join("empty_dir")).unwrap();
    ws.write("src/SoundSynthesizer.kt", "class SoundSynthesizer { fun play() {} }\n");
    ws.write("src/AudioMix.kt", "class AudioMix {}\n");

    // 1. MCP workspace-wide search with 0 matches (omitting `path`!) MUST NOT return ""
    // 2. MCP empty directory discovery MUST NOT return ""
    // 3. MCP 0-match glob MUST NOT return ""
    // 4. MCP case-insensitive glob `*sound*` finds `SoundSynthesizer.kt`!
    let msgs = ws.run_mcp(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"DefinitelyAbsentSymbol999"}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"empty_dir"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*no_such_file_xyz*"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*sound*"}}}"#,
    ]);
    assert_eq!(msgs.len(), 4);
    for (idx, m) in msgs.iter().enumerate() {
        assert!(!mcp_is_err(m), "call #{idx} errored: {}", m.to_compact_string());
        assert!(!mcp_text(m).trim().is_empty(), "call #{idx} returned empty string!");
    }
    assert!(mcp_text(&msgs[0]).contains("No matches"), "msg0={}", mcp_text(&msgs[0]));
    assert!(mcp_text(&msgs[1]).contains("No files"), "msg1={}", mcp_text(&msgs[1]));
    assert!(mcp_text(&msgs[2]).contains("No files"), "msg2={}", mcp_text(&msgs[2]));
    assert!(mcp_text(&msgs[3]).contains("SoundSynthesizer.kt"), "CI glob missed SoundSynthesizer.kt: {}", mcp_text(&msgs[3]));

    // 5. CLI `search`, `read --glob`, and `read empty_dir/` 0-matches also emit diagnostic text (never "")
    let cli_s0 = ws.run_cli(&["search", "DefinitelyAbsentSymbol999"], &[]);
    assert_eq!(cli_s0.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_s0.stdout).contains("No matches"));
    let cli_g0 = ws.run_cli(&["read", "--glob", "*no_such_file_xyz*"], &[]);
    assert_eq!(cli_g0.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_g0.stdout).contains("No files"));
    let cli_e0 = ws.run_cli(&["read", "empty_dir/"], &[]);
    assert_eq!(cli_e0.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_e0.stdout).contains("No files"));

    // 6. CLI `read --glob "*sound*"` and positional glob `read "src/*sound*"` find SoundSynthesizer.kt
    let cli_g = ws.run_cli(&["read", "--glob", "*sound*"], &[]);
    assert_eq!(cli_g.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_g.stdout).contains("SoundSynthesizer.kt"));
    let cli_pg = ws.run_cli(&["read", "src/*sound*"], &[]);
    assert_eq!(cli_pg.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_pg.stdout).contains("SoundSynthesizer.kt"));

    // 7. Negative control: when an EXACT case match exists, preserve exact match ONLY!
    ws.write("src/sound.kt", "class LowerSound {}\n");
    let [m_exact] = ws
        .run_mcp(&[r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"glob":"*sound*"}}}"#])
        .try_into()
        .unwrap();
    let exact_txt = mcp_text(&m_exact);
    assert!(exact_txt.contains("sound.kt"), "missing exact sound.kt: {exact_txt}");
    assert!(!exact_txt.contains("SoundSynthesizer.kt"), "CI fallback fired when exact match existed: {exact_txt}");
}

// ───────────────────── 6. F08: Multi-File Short-File Compaction ─────────────────────

#[test]
fn s31_06_f08_short_files_up_to_80l_never_collapse_to_1line_outline_stubs() {
    let ws = Ws::new("f08_short");
    let mut doc37 = String::from("# Step 13_04: Pixel 6 Dark Mode QA\n");
    for i in 2..=37 {
        doc37.push_str(&format!("- Dark mode check {i:02}: verify contrast ratio and readable HUD text on line {i}.\n"));
    }
    let mut doc73 = String::from("# Step 09: Pixel 6 USB Hardware QA\n## Setup\n");
    for i in 3..=73 {
        doc73.push_str(&format!("- Hardware check {i:02}: adb device capture and frame-time telemetry verification row {i}.\n"));
    }
    let mut doc30 = String::from("# Step 20: QR Adversary Referee\n");
    for i in 2..=30 {
        doc30.push_str(&format!("- QR assertion {i:02}: deterministic verification rule for payload check {i}.\n"));
    }
    ws.write("steps/13_04_dark.md", &doc37);
    ws.write("steps/09_usb.md", &doc73);
    ws.write("steps/20_qr.md", &doc30);

    // MCP multi-file read of 37L + 73L + 30L markdown docs (exact 901d6202 repro!)
    let [msg] = ws
        .run_mcp(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["steps/09_usb.md","steps/13_04_dark.md","steps/20_qr.md"]}}}"#,
        ])
        .try_into()
        .unwrap();
    assert!(!mcp_is_err(&msg));
    let out = mcp_text(&msg);
    assert!(out.len() <= 8_800, "MCP cap exceeded: {}B", out.len());
    assert!(!out.contains("[compacted to :outline"), "short <=80L docs collapsed to outline:\n{out}");
    assert!(out.contains("Dark mode check 10:"), "37L doc lost body:\n{out}");
    assert!(out.contains("Hardware check 10:"), "73L doc lost body:\n{out}");
    assert!(out.contains("QR assertion 10:"), "30L doc lost body:\n{out}");

    // Also verify tight token budget (`--max-tokens 900`) trims cleanly instead of 1-line outline
    let cli_tight = ws.run_cli(&["read", "--max-tokens", "900", "steps/09_usb.md", "steps/13_04_dark.md"], &[]);
    assert_eq!(cli_tight.status.code(), Some(0));
    let out_tight = String::from_utf8_lossy(&cli_tight.stdout);
    assert!(!out_tight.contains("[compacted to :outline"), "short <=80L docs compacted under token budget:\n{out_tight}");
    assert!(out_tight.contains("Dark mode check 02:"), "37L doc lost content:\n{out_tight}");
}

// ───────────────────── 7. #47: Nonexistent In-Repo Regex Target ─────────────────────

#[test]
fn s31_07_nonexistent_in_repo_regex_returns_file_not_found_while_blocking_escapes() {
    let ws = Ws::new("p47_notfound");
    ws.write("src/paperStore.ts", "export function reconcileBatcherSettlement() {}\n");

    // 1. Nonexistent file INSIDE repo with :/regex/ -> File not found (NOT Path outside allowed roots!)
    let r_miss = ws.run_cli(&["read", "src/does_not_exist.rs:/foo/"], &[]);
    assert_eq!(r_miss.status.code(), Some(1));
    let err_miss = String::from_utf8_lossy(&r_miss.stderr);
    assert!(err_miss.contains("File not found"), "expected File not found, got: {err_miss}");
    assert!(!err_miss.contains("Path outside allowed project roots"), "falsely blamed path escape: {err_miss}");

    // 2. Hostile negative security gates: real escapes & blocked system paths MUST STILL be rejected!
    for bad in ["../outside.rs:/foo/", "/etc/passwd:/root/", "safe:/etc/gi", "c:/etc/gi"] {
        let r_bad = ws.run_cli(&["read", bad], &[]);
        assert_eq!(r_bad.status.code(), Some(1));
        let err = String::from_utf8_lossy(&r_bad.stderr);
        assert!(
            err.contains("Path outside allowed project roots"),
            "security regression on `{bad}`: {err}"
        );
    }

    #[cfg(unix)]
    {
        let outside = ws.base.join("outside_secret.rs");
        fs::write(&outside, "pub fn secret() {}\n").unwrap();
        std::os::unix::fs::symlink(&outside, ws.repo.join("src/escape_link.rs")).unwrap();
        let r_sym = ws.run_cli(&["read", "src/escape_link.rs:/secret/"], &[]);
        assert_eq!(r_sym.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&r_sym.stderr).contains("Path outside allowed project roots"),
            "symlink escape must remain blocked"
        );
    }
}

// ───────────────────── 8. #22: `--glob` Value Flag & Read Hints ─────────────────────

#[test]
fn s31_08_read_glob_flag_takes_value_and_legacy_flags_give_hints() {
    let ws = Ws::new("p22_flags");
    ws.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\n");

    // 1. `aice read --glob --help src/` MUST treat `--help` as glob value (NOT print help!)
    let r_gh = ws.run_cli(&["read", "--glob", "--help", "src/"], &[]);
    assert_eq!(r_gh.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_gh.stderr));
    let out_gh = String::from_utf8_lossy(&r_gh.stdout);
    assert!(!out_gh.contains("Usage: aice read"), "--glob --help wrongly printed CLI help:\n{out_gh}");
    assert!(out_gh.contains("No files"), "expected 0-match diagnostic for --help glob:\n{out_gh}");

    // 2. Normal `aice read --glob *.rs src/` works cleanly
    let r_ok = ws.run_cli(&["read", "--glob", "*.rs", "src/"], &[]);
    assert_eq!(r_ok.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&r_ok.stdout).contains("src/a.rs"));

    // 3. Legacy/hallucinated flags emit helpful hints pointing to `:L1-L80` / `--lines` / `--full`
    for (flag, val, expect_hint) in [
        ("--start", Some("10"), "--lines"),
        ("--max-lines", Some("20"), "--lines"),
        ("--no-outline", None, "--full"),
    ] {
        let mut args = vec!["read", "src/a.rs", flag];
        if let Some(v) = val {
            args.push(v);
        }
        let r = ws.run_cli(&args, &[]);
        assert_eq!(r.status.code(), Some(1));
        let err = String::from_utf8_lossy(&r.stderr);
        assert!(err.contains("unknown option") && err.contains(expect_hint), "flag={flag} err={err}");
    }
}

// ───────────────────── 9. F06: Chained CLI Spill Prevention Rule ─────────────────────

#[test]
fn s31_09_f06_global_rule_card_prevents_chained_cli_spills_within_300_bpe() {
    assert!(
        GLOBAL_GEMINI_RULES_MARKDOWN.contains("1 aice/shell; never chain && ; newlines"),
        "missing chained CLI spill prevention rule:\n{GLOBAL_GEMINI_RULES_MARKDOWN}"
    );
    let bpe = count_cl100k(GLOBAL_GEMINI_RULES_MARKDOWN);
    assert!(bpe <= 300, "GLOBAL_GEMINI_RULES_MARKDOWN exceeded 300 BPE: {bpe}");
}

// ───────────────────── 10. F11: MCP Full-File `:delete` Diagnostics ─────────────────────

#[test]
fn s31_10_f11_mcp_full_file_delete_diagnostic_is_honest_without_cli_flag_leak() {
    let ws = Ws::new("f11_del");
    ws.write("src/IssueStore.php", "<?php\nclass IssueStore { public function list() { return []; } }\n");

    let [msg] = ws
        .run_mcp(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_splice","arguments":{"code":"=== src/IssueStore.php:delete ==="}}}"#,
        ])
        .try_into()
        .unwrap();
    assert!(mcp_is_err(&msg), "bare :delete on MCP must fail");
    let txt = mcp_text(&msg);
    assert!(txt.contains("Cannot delete without a target"), "txt={txt}");
    assert!(!txt.contains("--delete"), "MCP error leaked CLI --delete flag: {txt}");
    assert!(!txt.contains("truncate the file"), "MCP error still advised truncating file: {txt}");
    assert!(txt.contains(":<symbol>:delete") && txt.contains("rm"), "MCP error missing honest guidance: {txt}");
}

// ───────────────────── 11. F12: Hook Routing `cross_repo_read` Precision ─────────────────────

#[test]
fn s31_11_f12_hook_routing_classifies_gemini_skills_and_worktree_parent_as_external() {
    let ws = Ws::new("f12_hook");
    let routing_log = ws.base.join("routing.jsonl");

    // 1. Create a real parent git repo + a git worktree inside `~/.gemini/antigravity-cli/worktrees/...`
    let parent_repo = ws.base.join("parent_repo");
    fs::create_dir_all(parent_repo.join("benchmarks")).unwrap();
    fs::write(parent_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(parent_repo.join("benchmarks/summary.md"), "# Summary\n").unwrap();
    let wt_dir = ws.home.join(".gemini/antigravity-cli/worktrees/conv-1/swarm-w1");
    fs::create_dir_all(wt_dir.join("src")).unwrap();
    fs::write(wt_dir.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(wt_dir.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    // Real git worktree metadata pointing to parent_repo/.git/worktrees/swarm-w1
    fs::create_dir_all(parent_repo.join(".git/worktrees/swarm-w1")).unwrap();
    fs::write(
        wt_dir.join(".git"),
        format!("gitdir: {}\n", parent_repo.join(".git/worktrees/swarm-w1").display()),
    )
    .unwrap();

    // 2. Create a `~/.gemini/config/plugins/.../SKILL.md` with its own `.git` dir!
    let skill_dir = ws.home.join(".gemini/config/plugins/android-bot/skills/qa");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::create_dir_all(ws.home.join(".gemini/config/plugins/android-bot/.git")).unwrap();
    let skill_md = skill_dir.join("SKILL.md");
    fs::write(&skill_md, "# Skill doc\n").unwrap();

    // 3. Create an UNRELATED second git repo for negative control (`cross_repo_read` MUST still fire!)
    let other_repo = ws.base.join("other_repo");
    fs::create_dir_all(other_repo.join("src")).unwrap();
    fs::create_dir_all(other_repo.join(".git")).unwrap();
    fs::write(other_repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    let other_file = other_repo.join("src/other.rs");
    fs::write(&other_file, "pub fn other() {}\n").unwrap();

    let run_hook = |cwd: &Path, target: &Path| {
        let mut p_json = String::new();
        aice_governance::escape_json_str(&target.display().to_string(), &mut p_json);
        let payload = format!(r#"{{"toolCall":{{"name":"read_file","args":{{"Path":{p_json}}}}}}}"#);
        let out = run_cli_in(
            cwd,
            &ws.home,
            &ws.tel,
            &["agents", "hook", "--hook=active", "--agent=agy"],
            Some(&payload),
            &[("AICE_ROUTING_TELEMETRY_PATH", routing_log.to_str().unwrap())],
        );
        assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
        parse_json(String::from_utf8_lossy(&out.stdout).trim()).expect("hook json")
    };

    let d1 = run_hook(&wt_dir, &skill_md);
    assert_eq!(d1.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));
    let d2 = run_hook(&wt_dir, &parent_repo.join("benchmarks/summary.md"));
    assert_eq!(d2.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));
    let d3 = run_hook(&wt_dir, &other_file);
    assert_eq!(d3.as_object().unwrap().get("decision").and_then(JsonValue::as_str), Some("allow"));

    let rows = read_jsonl(&routing_log);
    assert_eq!(rows.len(), 3, "expected 3 routing rows, got {rows:?}");
    let reason = |i: usize| rows[i].as_object().unwrap().get("reason").and_then(JsonValue::as_str).unwrap();
    assert_eq!(reason(0), "external_path", "~/.gemini SKILL.md must be external_path: {:?}", rows[0]);
    assert_eq!(reason(1), "external_path", "worktree parent repo read must be external_path: {:?}", rows[1]);
    assert_eq!(reason(2), "cross_repo_read", "unrelated repo read must remain cross_repo_read: {:?}", rows[2]);
}

// ───────────────────── 12. #21, #24, #26, #50, #51, #60: CLI / Selector / Cap UX ─────────────────────

#[test]
fn s31_12_cli_selector_cap_and_stdin_ux_fixes() {
    let ws = Ws::new("ux_bundle");
    ws.write(
        "src/lib.rs",
        "pub struct Foo;\nimpl Foo {\n    pub fn bar() -> i32 { 1 }\n}\npub fn parse_args() -> i32 { 2 }\n",
    );

    // #21: `aice search` unknown single-token option starting with `-` gives `--` hint
    let r21 = ws.run_cli(&["search", "--chain-flag", "src/"], &[]);
    assert_eq!(r21.status.code(), Some(1));
    let e21 = String::from_utf8_lossy(&r21.stderr);
    assert!(e21.contains("unknown option") && e21.contains("Use '--' before patterns starting with '-'"), "e21={e21}");

    // #24 & #60 + Step 33_01/02: invalid chained / malformed ranged-outline selectors emit clear
    // syntax hints (never `Symbol ... not found (ambiguous)`), while valid `:L1-L5:outline` succeeds!
    for bad in [
        "src/lib.rs:L10-L5:outline",
        "src/lib.rs:L10:outline",
        "src/lib.rs:L1-L5:outline:raw",
        "src/lib.rs:parse_args:L1-L5",
        "src/lib.rs:search:parse_args",
    ] {
        let r = ws.run_cli(&["read", bad], &[]);
        assert_eq!(r.status.code(), Some(1), "expected rc=1 for `{bad}`");
        let err = String::from_utf8_lossy(&r.stderr);
        assert!(!err.contains("(ambiguous)"), "bad ambiguous error for `{bad}`: {err}");
        assert!(
            err.contains("Invalid")
                && (err.contains("chained") || err.contains("ranged outline") || err.contains("aice search")),
            "missing hint for `{bad}`: {err}"
        );
    }
    // Positive controls: valid ranged outline, `::` qualified symbol, and comma multi-range work!
    let r_rol = ws.run_cli(&["read", "src/lib.rs:L1-L5:outline"], &[]);
    assert_eq!(r_rol.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_rol.stderr));
    let out_rol = String::from_utf8_lossy(&r_rol.stdout);
    assert!(out_rol.contains("Foo") && out_rol.contains("bar"), "ranged outline missing symbols:\n{out_rol}");
    let r_qual = ws.run_cli(&["read", "src/lib.rs:Foo::bar"], &[]);
    assert_eq!(r_qual.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_qual.stderr));
    let r_comma = ws.run_cli(&["read", "src/lib.rs:L1-L2,L4-L5"], &[]);
    assert_eq!(r_comma.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r_comma.stderr));

    // #26 + Step 32 C3: Single <= 300L file exceeding 8,800 B on non-agent CLI includes `, or pass --full]`,
    // while coding-agent CLI (`ANTIGRAVITY_AGENT=1`) and MCP suppress `--full` spill bait!
    let mut dense_240 = String::from("# Dense 240-line doc\n");
    for i in 2..=240 {
        dense_240.push_str(&format!(
            "LINE-{i:03} — Deterministic verification payload row {i} carrying enough bytes to exceed 8800B cap.\n"
        ));
    }
    ws.write("docs/dense240.md", &dense_240);
    let r26_agent = ws.run_cli(&["read", "docs/dense240.md"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r26_agent.status.code(), Some(0));
    let out26_agent = String::from_utf8_lossy(&r26_agent.stdout);
    assert!(out26_agent.len() <= 8_800, "len={}", out26_agent.len());
    assert!(!out26_agent.contains("--full"), "agent CLI cap must suppress --full bait:\n{out26_agent}");

    let mut non_agent_cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
    for (k, _) in std::env::vars() {
        if k.starts_with("ANTIGRAVITY_") || k.starts_with("CLAUDE") || k.starts_with("CODEX")
            || matches!(k.as_str(), "AICE_CALLER_AGENT" | "AICE_HOOK_ROUTED")
        {
            non_agent_cmd.env_remove(&k);
        }
    }
    let r26_cli = non_agent_cmd
        .args(["read", "docs/dense240.md"])
        .current_dir(&ws.repo)
        .env("HOME", &ws.home)
        .env("AICE_HOME", ws.home.join(".aice"))
        .env("AICE_TELEMETRY_DIR", &ws.tel)
        .output()
        .expect("run non-agent cli");
    assert_eq!(r26_cli.status.code(), Some(0));
    let out26_cli = String::from_utf8_lossy(&r26_cli.stdout);
    assert!(out26_cli.len() <= 8_800, "len={}", out26_cli.len());
    assert!(out26_cli.contains(", or pass --full]"), "non-agent CLI single <=300L cap missing --full hint:\n{out26_cli}");

    let [m26] = ws
        .run_mcp(&[r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"docs/dense240.md"}}}"#])
        .try_into()
        .unwrap();
    let out26_mcp = mcp_text(&m26);
    assert!(out26_mcp.contains("capped at inline limit"), "expected MCP cap:\n{out26_mcp}");
    assert!(!out26_mcp.contains("--full"), "MCP must NEVER leak --full hint:\n{out26_mcp}");

    // #50: `--from -` and `--from /dev/stdin` succeed cleanly; `--from /etc/passwd` STILL blocked!
    let r50_dash = ws.run_cli_stdin(&["splice", "--create", "src/from_dash.rs", "--from", "-"], "pub fn dash() -> i32 { 1 }\n", &[]);
    assert_eq!(r50_dash.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r50_dash.stderr));
    assert_eq!(fs::read_to_string(ws.repo.join("src/from_dash.rs")).unwrap(), "pub fn dash() -> i32 { 1 }\n");

    let r50_dev = ws.run_cli_stdin(&["splice", "--create", "src/from_dev.rs", "--from", "/dev/stdin"], "pub fn dev() -> i32 { 2 }\n", &[]);
    assert_eq!(r50_dev.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r50_dev.stderr));
    assert_eq!(fs::read_to_string(ws.repo.join("src/from_dev.rs")).unwrap(), "pub fn dev() -> i32 { 2 }\n");

    let r50_evil = ws.run_cli(&["splice", "--create", "src/evil.rs", "--from", "/etc/passwd"], &[]);
    assert_ne!(r50_evil.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&r50_evil.stderr).contains("Path outside allowed project roots"));

    // #51: Unterminated regex selector `/foo` emits closing-`/` hint
    let r51 = ws.run_cli(&["read", "src/lib.rs:/foo"], &[]);
    assert_eq!(r51.status.code(), Some(1));
    let e51 = String::from_utf8_lossy(&r51.stderr);
    assert!(
        e51.contains("Invalid regex selector '/foo'") && e51.contains("closing '/'"),
        "missing closing '/' hint: {e51}"
    );
}
