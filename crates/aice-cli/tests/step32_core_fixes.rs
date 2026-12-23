//! Step 32_01: Red -> Green -> Refactor real-data & adversarial TDD suite
//! covering all 5 Core AICE fixes (C1–C5). Zero mocked production logic.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{
    ALWAYS_ON_AICE_RULE_FILE, GLOBAL_GEMINI_RULES_MARKDOWN, JsonValue,
    MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN,
    MANDATORY_AGENT_RULES_MCP_MARKDOWN, estimate_markdown_tokens, parse_json,
};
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
        let base = std::env::temp_dir().join(format!("aice_s32_core_{tag}_{}_{id}", std::process::id()));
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
        self.git(&["config", "user.name", "s32dev"]);
        self.git(&["config", "user.email", "s32@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Runs `aice` CLI with inherited coding-agent env vars stripped by default
    /// so `env_extra` deterministically controls agent vs non-agent CLI mode.
    fn run_cli(&self, args: &[&str], env_extra: &[(&str, &str)]) -> Output {
        run_cli_clean(&self.repo, &self.home, &self.tel, args, env_extra)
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
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"s32","version":"1"}}}}}}"#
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

fn run_cli_clean(
    cwd: &Path,
    home: &Path,
    tel: &Path,
    args: &[&str],
    env_extra: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
    for (k, _) in std::env::vars() {
        if k.starts_with("ANTIGRAVITY_")
            || k.starts_with("CLAUDE")
            || k.starts_with("CODEX")
            || matches!(k.as_str(), "AICE_CALLER_AGENT" | "AICE_HOOK_ROUTED")
        {
            cmd.env_remove(&k);
        }
    }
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
    cmd.output().expect("run aice cli")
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

fn parse_continuation_ranges(output: &str, rel_path: &str) -> Vec<(usize, usize)> {
    let footer = output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .expect("missing inline cap footer");
    let prefix = format!("{rel_path}:L");
    let mut ranges = Vec::new();
    let mut rest = footer;
    while let Some(pos) = rest.find(&prefix) {
        rest = &rest[pos + prefix.len()..];
        let start_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after_start = &rest[start_str.len()..];
        if let Some(after_dash) = after_start.strip_prefix("-L") {
            let end_str: String = after_dash.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let (Ok(s), Ok(e)) = (start_str.parse::<usize>(), end_str.parse::<usize>()) {
                ranges.push((s, e));
            }
            rest = &after_dash[end_str.len()..];
        }
    }
    ranges
}

// ───────────────────── 1. C1: PlainText `// git:` Bloat ─────────────────────

#[test]
fn s32_01_c1_plaintext_omits_git_bloat_while_code_keeps_git() {
    let ws = Ws::new("c1_plaintext_git");
    ws.init_git();

    let srt_v1 = "\
1\n00:00:00,000 --> 00:00:03,200\nWelcome to Ouroboros Galaxy.\n\n\
2\n00:00:03,300 --> 00:00:07,000\nSlither across neon starfields and grow your cosmic trail.\n\n\
3\n00:00:07,200 --> 00:00:11,500\nOutmaneuver rival serpents in zero-gravity arenas.\n\n\
4\n00:00:11,700 --> 00:00:15,400\nUnlock prismatic skins and chain combo boosts.\n";
    let srt_v2 = format!("{srt_v1}\n5\n00:00:15,600 --> 00:00:19,000\nPlay offline anywhere on Android and desktop.\n");
    let props_v1 = "\
org.gradle.jvmargs=-Xmx2048m -Dfile.encoding=UTF-8\n\
org.gradle.parallel=true\n\
android.useAndroidX=true\n\
android.nonTransitiveRClass=true\n\
kotlin.code.style=official\n";
    let props_v2 = format!("{props_v1}org.gradle.caching=true\norg.gradle.configuration-cache=true\n");
    let txt_v2 = "Release notes draft:\n- Fixed audio pooling latency\n- Verified offline replay checksums\n";
    let rs_v1 = "pub fn calc_score(combo: i64) -> i64 {\n    combo * 10\n}\n";
    let rs_v2 = "pub fn calc_score(combo: i64) -> i64 {\n    combo * 15 + 5\n}\n";
    let ts_v1 = "export function formatTimer(sec: number): string {\n  return `${sec}s`;\n}\n";
    let ts_v2 = "export function formatTimer(sec: number): string {\n  const m = Math.floor(sec / 60);\n  return `${m}:${sec % 60}`;\n}\n";

    ws.write("docs/ouroboros-galaxy-promo-en.srt", srt_v1);
    ws.write("android/gradle.properties", props_v1);
    ws.write("notes/release.txt", "Release notes draft:\n- Initial cut\n");
    ws.write("src/engine.rs", rs_v1);
    ws.write("src/view.ts", ts_v1);
    ws.commit_all("seed files");

    ws.write("docs/ouroboros-galaxy-promo-en.srt", &srt_v2);
    ws.write("android/gradle.properties", &props_v2);
    ws.write("notes/release.txt", txt_v2);
    ws.write("src/engine.rs", rs_v2);
    ws.write("src/view.ts", ts_v2);
    ws.commit_all("update subtitles, properties, and code");

    // Even when dirty (worst case), PlainText must stay free of `// git:` bloat!
    let srt_dirty = format!("{srt_v2}\n6\n00:00:19,200 --> 00:00:22,000\nDownload today.\n");
    ws.write("docs/ouroboros-galaxy-promo-en.srt", &srt_dirty);

    for (rel, raw) in [
        ("docs/ouroboros-galaxy-promo-en.srt", srt_dirty.as_str()),
        ("android/gradle.properties", props_v2.as_str()),
        ("notes/release.txt", txt_v2),
    ] {
        let cli = ws.run_cli(&["read", rel], &[("ANTIGRAVITY_AGENT", "1")]);
        assert_eq!(cli.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli.stderr));
        let cli_out = String::from_utf8_lossy(&cli.stdout);
        assert!(!cli_out.contains("// git"), "CLI PlainText `{rel}` bloated with // git:\n{cli_out}");
        let delta_cli = count_cl100k(&cli_out).saturating_sub(count_cl100k(raw));
        assert!(delta_cli < 30, "CLI PlainText `{rel}` token delta {delta_cli} >= 30:\n{cli_out}");

        let req = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"path":"{rel}"}}}}}}"#
        );
        let [mcp_msg] = ws.run_mcp(&[&req]).try_into().unwrap();
        let mcp_out = mcp_text(&mcp_msg);
        assert!(!mcp_out.contains("// git"), "MCP PlainText `{rel}` bloated with // git:\n{mcp_out}");
        let delta_mcp = count_cl100k(&mcp_out).saturating_sub(count_cl100k(raw));
        assert!(delta_mcp < 30, "MCP PlainText `{rel}` token delta {delta_mcp} >= 30:\n{mcp_out}");
    }

    // Negative control: 2-commit code files (.rs & .ts) MUST STILL emit `// git:`!
    for code_rel in ["src/engine.rs", "src/view.ts"] {
        let cli = ws.run_cli(&["read", code_rel], &[("ANTIGRAVITY_AGENT", "1")]);
        assert_eq!(cli.status.code(), Some(0));
        let out = String::from_utf8_lossy(&cli.stdout);
        assert!(out.contains("// git:"), "code file `{code_rel}` lost // git: framing:\n{out}");
    }
}

// ───────────────────── 2. C2: Qualified-Path Exact-Basename Fuzzy Ranking ─────────────────────

#[test]
fn s32_02_c2_qualified_path_exact_basename_auto_resolves_and_guards_ties_and_missing() {
    let ws = Ws::new("c2_fuzzy_path");
    let pkg = "app/src/test/java/com/forart/headitup";
    ws.write(
        &format!("{pkg}/ScaffoldContractTest.kt"),
        "package com.forart.headitup\nclass ScaffoldContractTest { fun verifyScaffold() = true }\n",
    );
    ws.write(
        &format!("{pkg}/BuildConfigContractTest.kt"),
        "package com.forart.headitup\nclass BuildConfigContractTest { fun verifyBuild() = true }\n",
    );
    ws.write(
        &format!("{pkg}/remote/QrCodeEncoderTest.kt"),
        "package com.forart.headitup.remote\nclass QrCodeEncoderTest {\n    fun encodesPayload() = \"QR_OK_MARKER\"\n}\n",
    );

    // (a) Unique exact basename 1 subdir deeper auto-resolves on CLI `aice read`!
    let r_ok = ws.run_cli(&["read", &format!("{pkg}/QrCodeEncoderTest.kt:L1-L220")], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(
        r_ok.status.code(),
        Some(0),
        "expected fuzzy auto-resolve to remote/QrCodeEncoderTest.kt, stderr={}",
        String::from_utf8_lossy(&r_ok.stderr)
    );
    let out_ok = String::from_utf8_lossy(&r_ok.stdout);
    assert!(out_ok.contains("// [fuzzy-resolved"), "missing fuzzy-resolved note:\n{out_ok}");
    assert!(out_ok.contains("remote/QrCodeEncoderTest.kt"), "resolved wrong path:\n{out_ok}");
    assert!(out_ok.contains("QR_OK_MARKER"), "missing real file body:\n{out_ok}");

    // (c) Hostile nonexistent basename MUST fail with rc=1 and NEVER auto-resolve sibling!
    let r_miss = ws.run_cli(&["read", &format!("{pkg}/DoesNotExist.kt")], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_miss.status.code(), Some(1), "nonexistent basename must fail");
    let err_miss = String::from_utf8_lossy(&r_miss.stderr);
    assert!(err_miss.contains("File not found"), "err={err_miss}");
    assert!(!err_miss.contains("ScaffoldContractTest.kt"), "unrelated sibling leaked into Did you mean: {err_miss}");

    // (b) Hostile genuine tie (a/QrCodeEncoderTest.kt + b/QrCodeEncoderTest.kt) MUST fail Ambiguous
    //     with BOTH exact basenames ranked #1/#2 strictly ahead of same-package siblings!
    let ws_tie = Ws::new("c2_fuzzy_tie");
    ws_tie.write(&format!("{pkg}/ScaffoldContractTest.kt"), "class ScaffoldContractTest {}\n");
    ws_tie.write(&format!("{pkg}/BuildConfigContractTest.kt"), "class BuildConfigContractTest {}\n");
    ws_tie.write(&format!("{pkg}/a/QrCodeEncoderTest.kt"), "class QrCodeEncoderTestA {}\n");
    ws_tie.write(&format!("{pkg}/b/QrCodeEncoderTest.kt"), "class QrCodeEncoderTestB {}\n");

    let r_tie = ws_tie.run_cli(&["read", &format!("{pkg}/QrCodeEncoderTest.kt")], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_tie.status.code(), Some(1), "genuine tie must NOT silently pick one");
    let err_tie = String::from_utf8_lossy(&r_tie.stderr);
    assert!(err_tie.contains("Did you mean:"), "tie missing Did you mean:\n{err_tie}");
    let did_you_mean = err_tie.split("Did you mean:").nth(1).unwrap_or("");
    let pos_a = did_you_mean.find("a/QrCodeEncoderTest.kt").expect("missing a/QrCodeEncoderTest.kt");
    let pos_b = did_you_mean.find("b/QrCodeEncoderTest.kt").expect("missing b/QrCodeEncoderTest.kt");
    if let Some(pos_sib) = did_you_mean.find("ScaffoldContractTest.kt") {
        assert!(pos_a < pos_sib && pos_b < pos_sib, "exact basenames must rank ahead of sibling:\n{err_tie}");
    }
}

// ───────────────────── 3. C3: Stop Agent `--full` Spill Bait & `8,800 B` Small-Batch Cap ─────────────────────

#[test]
fn s32_03_c3_suppress_agent_full_bait_and_enforce_8800b_small_batch_cap() {
    let ws = Ws::new("c3_no_full_bait");

    // (a) 747L TSX file auto-outlines with `:L1-L150` / `aice search` and ZERO `--full` hint!
    let mut tsx = String::from("import React from 'react';\n\n");
    for i in 0..124 {
        tsx.push_str(&format!(
            "export function TriageStep{i}(props: {{ id: number }}) {{\n\
             \x20 const label = `Step {i} - ${{props.id}}`;\n\
             \x20 const urgent = props.id % 2 === 0;\n\
             \x20 return <section data-urgent={{urgent}}>{{label}}</section>;\n\
             }}\n\n"
        ));
    }
    assert!(tsx.lines().count() > 700, "lines={}", tsx.lines().count());
    ws.write("src/views/TriageView.tsx", &tsx);

    let r_auto = ws.run_cli(&["read", "src/views/TriageView.tsx"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_auto.status.code(), Some(0));
    let out_auto = String::from_utf8_lossy(&r_auto.stdout);
    assert!(out_auto.contains("Auto-outlined src/views/TriageView.tsx"), "out={out_auto}");
    assert!(out_auto.contains(":L1-L150"), "auto-outline must guide to :L1-L150:\n{out_auto}");
    assert!(!out_auto.contains("--full"), "auto-outline must NOT bait agents with --full:\n{out_auto}");

    // (b) Dense 240L doc: agent shell suppresses `--full` hint; non-agent CLI retains `, or pass --full]`;
    //     explicit `--full` escape hatch still delivers full file!
    let mut dense = String::from("# Dense Triage Spec\n");
    for i in 2..=240 {
        dense.push_str(&format!(
            "ROW-{i:03} — Deterministic clinical triage guidance row {i} with enough payload bytes to exceed 8800B.\n"
        ));
    }
    ws.write("docs/dense240.md", &dense);

    for (k, v) in [("ANTIGRAVITY_AGENT", "1"), ("CLAUDECODE", "1"), ("CODEX_CI", "1")] {
        let r_ag = ws.run_cli(&["read", "docs/dense240.md"], &[(k, v)]);
        assert_eq!(r_ag.status.code(), Some(0));
        let out_ag = String::from_utf8_lossy(&r_ag.stdout);
        assert!(out_ag.len() <= 8_800, "agent read spilled: {}B", out_ag.len());
        assert!(out_ag.contains("capped at inline limit"), "out={out_ag}");
        assert!(!out_ag.contains("--full"), "agent `{k}={v}` must NOT receive --full bait:\n{out_ag}");
    }

    let r_human = ws.run_cli(&["read", "docs/dense240.md"], &[]);
    assert_eq!(r_human.status.code(), Some(0));
    let out_human = String::from_utf8_lossy(&r_human.stdout);
    assert!(out_human.len() <= 8_800, "non-agent non-TTY read spilled: {}B", out_human.len());
    assert!(out_human.contains(", or pass --full]"), "non-agent CLI lost --full hint:\n{out_human}");

    let r_explicit_full = ws.run_cli(&["read", "--full", "docs/dense240.md"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(r_explicit_full.status.code(), Some(0));
    let out_full = String::from_utf8_lossy(&r_explicit_full.stdout);
    assert!(out_full.len() > 8_800 && !out_full.contains("capped at inline limit"), "explicit --full broken");

    // (c) Search cap: agent shell suppresses `--full` hint; non-agent CLI retains `or pass --full`!
    // Use <= 5 files (3 files x 60 matches) so Rich tier emits full snippets (> 15KB) and hits the 8.8KB cap.
    for f in 0..3 {
        let mut body = String::new();
        for l in 0..60 {
            body.push_str(&format!(
                "pub const TRIAGE_NEEDLE_{f:02}_{l:02}: &str = \"needle_payload_value_{f:02}_{l:02}_padding_text\";\n"
            ));
        }
        ws.write(&format!("src/mod_{f:02}.rs"), &body);
    }
    let s_ag = ws.run_cli(&["search", "TRIAGE_NEEDLE_", "src/"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(s_ag.status.code(), Some(0));
    let s_ag_out = String::from_utf8_lossy(&s_ag.stdout);
    assert!(s_ag_out.len() <= 8_800, "agent search spilled: {}B", s_ag_out.len());
    assert!(s_ag_out.contains("search capped at 8.8KB"), "expected search cap:\n{s_ag_out}");
    assert!(!s_ag_out.contains("--full"), "agent search must NOT receive --full bait:\n{s_ag_out}");

    let s_human = ws.run_cli(&["search", "TRIAGE_NEEDLE_", "src/"], &[]);
    assert_eq!(s_human.status.code(), Some(0));
    let s_human_out = String::from_utf8_lossy(&s_human.stdout);
    assert!(s_human_out.len() <= 8_800, "human search spilled: {}B", s_human_out.len());
    assert!(s_human_out.contains("or pass --full]"), "non-agent search lost --full hint:\n{s_human_out}");

    // (d) 2-file CLI small-batch cap lowered 9_600 -> 8_800 (even with `--full` bare multi-file!)
    let make_plain = |tag: &str| {
        let mut s = String::new();
        for i in 1..=52 {
            s.push_str(&format!("{tag}-LINE-{i:02}: deterministic payload bytes to total ~4.6KB per file.\n"));
        }
        s
    };
    ws.write("docs/batch_a.txt", &make_plain("ALPHA"));
    ws.write("docs/batch_b.txt", &make_plain("BETA"));
    let r_pair = ws.run_cli(&["read", "--full", "docs/batch_a.txt", "docs/batch_b.txt"], &[]);
    assert_eq!(r_pair.status.code(), Some(0));
    let pair_len = r_pair.stdout.len();
    assert!(pair_len <= 8_800, "2-file CLI small batch exceeded 8,800 B (still 9,600?): {pair_len}B");
}

// ───────────────────── 4. C4: Parallel Continuation Chunks on Inline Caps ─────────────────────

#[test]
fn s32_04_c4_parallel_continuation_chunks_fit_8800b_with_zero_cascading_caps() {
    let ws = Ws::new("c4_parallel_chunks");

    // 32KB dense markdown (~80L x ~400B/line, mirroring real SPEC.md ~360B/line)
    let make_dense = |lines: usize, prefix: &str| {
        let mut out = format!("# {prefix} Dense Specification\n");
        for i in 2..=lines {
            out.push_str(&format!(
                "SPEC-{prefix}-{i:03} | Section invariant {i}: verifies deterministic state transitions, \
                 atomic write ordering, checksum validation, replay horizon boundaries, backpressure limits, \
                 and multi-shard reconciliation digests without losing audit traceability across rolling upgrades \
                 under realistic production contention level {i:03} and telemetry verification checks.\n"
            ));
        }
        out
    };

    let md_32k = make_dense(95, "D32");
    assert!(md_32k.len() >= 30_000, "len={}", md_32k.len());
    ws.write("docs/SPEC_DENSE.md", &md_32k);

    let md_65k = make_dense(190, "D65");
    assert!(md_65k.len() >= 60_000, "len={}", md_65k.len());
    ws.write("docs/SPEC_HUGE.md", &md_65k);

    // ~12KB markdown where only 1 remaining chunk exists -> NO `| parallel:` emitted!
    let md_12k = make_dense(36, "D12");
    assert!(md_12k.len() > 10_500 && md_12k.len() < 15_000, "len={}", md_12k.len());
    ws.write("docs/SPEC_TWO.md", &md_12k);

    // 32KB PlainText (no `[L1-LN]` header) must ALSO compute exact non-overlapping parallel chunks!
    ws.write("docs/dense.txt", &md_32k);

    // Hostile single 10KB minified line (must never panic or infinite-loop)
    ws.write("docs/one_huge_line.txt", &format!("{{\"blob\":\"{}\"}}\n", "x".repeat(10_500)));

    // Verify 32KB dense markdown on BOTH CLI and MCP:
    let cli_32 = ws.run_cli(&["read", "docs/SPEC_DENSE.md"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_32.status.code(), Some(0));
    let cli_32_out = String::from_utf8_lossy(&cli_32.stdout);
    assert!(cli_32_out.len() <= 8_800, "CLI initial cap spilled: {}B", cli_32_out.len());
    assert!(cli_32_out.contains("next: docs/SPEC_DENSE.md:L"), "missing next: compat:\n{cli_32_out}");
    assert!(cli_32_out.contains(" | parallel: docs/SPEC_DENSE.md:L"), "missing parallel chunks:\n{cli_32_out}");

    let cli_ranges = parse_continuation_ranges(&cli_32_out, "docs/SPEC_DENSE.md");
    assert!(cli_ranges.len() >= 2 && cli_ranges.len() <= 4, "expected 2..=4 chunks, got {cli_ranges:?}\n{cli_32_out}");
    for w in cli_ranges.windows(2) {
        assert_eq!(w[1].0, w[0].1 + 1, "chunks must be contiguous & non-overlapping: {cli_ranges:?}");
    }
    // Every single listed chunk MUST fit <= 8,800 B with ZERO cascading truncation when read directly!
    for &(s, e) in &cli_ranges {
        assert!(s <= e, "invalid range L{s}-L{e}");
        let sel = format!("docs/SPEC_DENSE.md:L{s}-L{e}");
        let r_chunk = ws.run_cli(&["read", &sel], &[("ANTIGRAVITY_AGENT", "1")]);
        assert_eq!(r_chunk.status.code(), Some(0));
        let out_c = String::from_utf8_lossy(&r_chunk.stdout);
        assert!(out_c.len() <= 8_800, "CLI chunk {sel} exceeded 8,800 B: {}B", out_c.len());
        assert!(!out_c.contains("capped at inline limit"), "CLI chunk {sel} cascaded cap:\n{out_c}");
        assert!(out_c.contains(&format!("SPEC-D32-{s:03}")), "chunk {sel} missing start line {s}");
        assert!(out_c.contains(&format!("SPEC-D32-{e:03}")), "chunk {sel} missing end line {e}");

        // Direct MCP read of the same chunk also fits <= 8,800 B without cascading truncation!
        let mcp_req = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"paths":["{sel}"]}}}}}}"#
        );
        let [m_chunk] = ws.run_mcp(&[&mcp_req]).try_into().unwrap();
        let m_out = mcp_text(&m_chunk);
        assert!(m_out.len() <= 8_800, "MCP chunk {sel} exceeded 8,800 B: {}B", m_out.len());
        assert!(!m_out.contains("capped at inline limit"), "MCP chunk {sel} cascaded cap:\n{m_out}");
    }

    // MCP initial read of 65KB huge doc: capped <= 8,800 B, emits 4 total chunks (1 next + 3 parallel), all fit <= 8,800 B!
    let [m_huge] = ws
        .run_mcp(&[r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"docs/SPEC_HUGE.md"}}}"#])
        .try_into()
        .unwrap();
    let m_huge_out = mcp_text(&m_huge);
    assert!(m_huge_out.len() <= 8_800, "MCP huge cap spilled: {}B", m_huge_out.len());
    let huge_ranges = parse_continuation_ranges(&m_huge_out, "docs/SPEC_HUGE.md");
    assert_eq!(huge_ranges.len(), 4, "huge doc should emit exactly 4 chunks (1 next + 3 parallel): {huge_ranges:?}\n{m_huge_out}");
    for &(s, e) in &huge_ranges {
        let sel = format!("docs/SPEC_HUGE.md:L{s}-L{e}");
        let req = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"aice_read","arguments":{{"paths":["{sel}"]}}}}}}"#
        );
        let [mc] = ws.run_mcp(&[&req]).try_into().unwrap();
        let mo = mcp_text(&mc);
        assert!(mo.len() <= 8_800 && !mo.contains("capped at inline limit"), "MCP huge chunk {sel} spilled/cascaded ({}B)", mo.len());
    }

    // PlainText 32KB file also emits exact parallel chunks that fit <= 8,800 B directly!
    let cli_txt = ws.run_cli(&["read", "docs/dense.txt"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_txt.status.code(), Some(0));
    let txt_out = String::from_utf8_lossy(&cli_txt.stdout);
    let txt_ranges = parse_continuation_ranges(&txt_out, "docs/dense.txt");
    assert!(txt_ranges.len() >= 2 && txt_ranges.len() <= 4, "PlainText parallel chunks: {txt_ranges:?}\n{txt_out}");
    for &(s, e) in &txt_ranges {
        let sel = format!("docs/dense.txt:L{s}-L{e}");
        let r_c = ws.run_cli(&["read", &sel], &[("ANTIGRAVITY_AGENT", "1")]);
        let o_c = String::from_utf8_lossy(&r_c.stdout);
        assert!(o_c.len() <= 8_800 && !o_c.contains("capped at inline limit"), "PlainText chunk {sel} failed");
    }

    // Negative control: 12KB doc with only 1 remaining chunk omits `| parallel:`!
    let cli_two = ws.run_cli(&["read", "docs/SPEC_TWO.md"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_two.status.code(), Some(0));
    let two_out = String::from_utf8_lossy(&cli_two.stdout);
    assert!(two_out.contains("next: docs/SPEC_TWO.md:L"), "missing next: on 2-chunk doc:\n{two_out}");
    assert!(!two_out.contains("| parallel:"), "1 remaining chunk must NOT emit | parallel:\n{two_out}");

    // Non-L1 dense slice (mirrors real `SPEC.md:L620-L756` pagination repro): exact non-L1 parallel chunks <= 8,800 B!
    let cli_slice = ws.run_cli(&["read", "docs/SPEC_HUGE.md:L50-L190"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_slice.status.code(), Some(0));
    let slice_out = String::from_utf8_lossy(&cli_slice.stdout);
    assert!(slice_out.len() <= 8_800, "non-L1 slice cap spilled: {}B", slice_out.len());
    let slice_ranges = parse_continuation_ranges(&slice_out, "docs/SPEC_HUGE.md");
    assert_eq!(slice_ranges.len(), 4, "non-L1 dense slice should emit 4 parallel chunks: {slice_ranges:?}\n{slice_out}");
    assert!(slice_ranges[0].0 > 50 && slice_ranges.last().unwrap().1 <= 190, "ranges={slice_ranges:?}");
    for w in slice_ranges.windows(2) {
        assert_eq!(w[1].0, w[0].1 + 1, "non-L1 chunks must be contiguous: {slice_ranges:?}");
    }
    for &(s, e) in &slice_ranges {
        let sel = format!("docs/SPEC_HUGE.md:L{s}-L{e}");
        let rc = ws.run_cli(&["read", &sel], &[("ANTIGRAVITY_AGENT", "1")]);
        let oc = String::from_utf8_lossy(&rc.stdout);
        assert!(oc.len() <= 8_800 && !oc.contains("capped at inline limit"), "non-L1 chunk {sel} spilled/cascaded ({}B)", oc.len());
    }

    // Hostile single 10KB line stays <= 8,800 B without panicking or looping!
    let cli_huge_line = ws.run_cli(&["read", "docs/one_huge_line.txt"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(cli_huge_line.status.code(), Some(0));
    assert!(cli_huge_line.stdout.len() <= 8_800, "huge line spilled: {}B", cli_huge_line.stdout.len());
}

// ───────────────────── 5. C5: Close `;` & `\n` Chaining Rule Gap (`<= 300` BPE) ─────────────────────

#[test]
fn s32_05_c5_rule_cards_forbid_semicolon_and_newline_chaining_within_300_bpe() {
    let cards = [
        ("global_gemini", GLOBAL_GEMINI_RULES_MARKDOWN),
        ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("mcp", MANDATORY_AGENT_RULES_MCP_MARKDOWN),
        ("both", MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", ALWAYS_ON_AICE_RULE_FILE),
    ];
    for (name, card) in cards {
        let exact_bpe = count_cl100k(card);
        let est_toks = estimate_markdown_tokens(card);
        eprintln!("s32_rule_card[{name}]: exact_bpe={exact_bpe} est_toks={est_toks} bytes={}", card.len());
        assert!(exact_bpe <= 300, "card `{name}` exceeded 300 exact cl100k_base BPE: {exact_bpe}\n{card}");
        assert!(est_toks <= 300, "card `{name}` exceeded 300 estimated tokens: {est_toks}\n{card}");
        if name != "global_gemini" {
            assert!(card.len() <= 900, "card `{name}` exceeded 900 bytes: {}B\n{card}", card.len());
        }
    }

    // GLOBAL_GEMINI_RULES_MARKDOWN explicitly forbids &&, ;, and newline chaining + enforces parallel tool calls & multi-hunk batching
    let g = GLOBAL_GEMINI_RULES_MARKDOWN;
    assert!(g.contains("1 aice") && g.contains("shell"), "global card missing 1 aice cmd/shell rule:\n{g}");
    assert!(g.contains("&&") && g.contains(";") && g.to_ascii_lowercase().contains("newline"), "global card must forbid &&, ;, and newline chaining:\n{g}");
    assert!(g.to_ascii_lowercase().contains("parallel"), "global card must direct parallel tool calls:\n{g}");
    assert!(g.to_ascii_lowercase().contains("hunk"), "global card must remind batching all hunks/file:\n{g}");

    // CLI, Both, and AlwaysOn cards also close the && / ; / newline chaining gap and multi-hunk batching
    for (name, card) in [
        ("cli", MANDATORY_AGENT_RULES_CLI_MARKDOWN),
        ("both", MANDATORY_AGENT_RULES_MARKDOWN),
        ("always_on", ALWAYS_ON_AICE_RULE_FILE),
    ] {
        assert!(
            card.contains("&&") && card.contains(";") && card.to_ascii_lowercase().contains("newline"),
            "card `{name}` must forbid &&, ;, and newline chaining:\n{card}"
        );
        assert!(
            card.to_ascii_lowercase().contains("hunk"),
            "card `{name}` must remind batching all hunks/file:\n{card}"
        );
    }
}
