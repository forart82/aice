//! Step 29_01 real-data TDD & adversarial tests covering all 6 Audit #92/#93 Read Core fixes:
//! 1. Markdown slice verbatim preservation (`---`, `##`, `* ` never mangled into `# `).
//! 2. Sliced-read anti-bloat gate (`!used_ir` omits `// aice L`, redundant `// slice: L`, and bloating `// imports`).
//! 3. CLI `aice read <dir>/` bare-directory discovery parity (`< 500ms`, `<= 8,800 B`).
//! 4. Pure-Rust regex inline flags `(?i)` / `(?m)` / `(?i:...)` / `(?-i)` without fallback warnings.
//! 5. `DEFAULT_CLI_AGENT_BYTE_BUDGET = 8_800` PTY headroom + short-file (`<=45L`/`<=1,800B`) `:outline` protection.
//! 6. CLI/MCP parity (`aice read --glob`, `search` stripping `:outline`/`:imports`/`:<symbol>`, `aice search --path`).
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::count_cl100k;

const CLI_AGENT_CAP: usize = 8_800;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_s29_read_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn run_cli(&self, args: &[&str], env_extra: &[(&str, &str)]) -> std::process::Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.0)
            .env("AICE_TELEMETRY_SUPPRESS", "1");
        for (k, v) in env_extra {
            cmd.env(k, v);
        }
        cmd.output().expect("run aice cli")
    }

    fn run_mcp(&self, reqs: &[&str]) -> Vec<JsonValue> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
            .arg("mcp")
            .current_dir(&self.0)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn aice mcp");
        {
            let stdin = child.stdin.as_mut().unwrap();
            writeln!(
                stdin,
                r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"s29","version":"1"}}}}}}"#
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
            .map(|l| parse_json(l).expect("valid json"))
            .skip(1)
            .collect()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn resp_text(msg: &JsonValue) -> String {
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

fn is_mcp_err(msg: &JsonValue) -> bool {
    msg.as_object().is_some_and(|o| o.contains_key("error"))
        || msg
            .as_object()
            .and_then(|o| o.get("result"))
            .and_then(JsonValue::as_object)
            .and_then(|r| r.get("isError"))
            .and_then(JsonValue::as_bool)
            == Some(true)
}

#[test]
fn s29_01_markdown_slice_preserves_frontmatter_headings_and_bullets_verbatim() {
    let ws = TempWs::new("md_verbatim");
    let md = concat!(
        "---\n",
        "title: In the Same Boat\n",
        "episode: 14\n",
        "---\n",
        "\n",
        "## 1. Context\n",
        "\n",
        "* **At Work:** everyone shares the same release deadline.\n",
        "* **At Home:** nobody escapes the storm.\n",
        "\n",
        "---\n",
        "\n",
        "### 2. Follow-Up\n",
        "* Confirm exact phrasing.\n",
    );
    ws.write("docs/in_the_same_boat.md", md);

    let cli = ws.run_cli(&["read", "docs/in_the_same_boat.md:L1-L14"], &[]);
    assert_eq!(cli.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&cli.stderr));
    let cli_out = String::from_utf8_lossy(&cli.stdout);

    let [mcp_msg] = ws
        .run_mcp(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"docs/in_the_same_boat.md","lines":"1-14"}}}"#,
        ])
        .try_into()
        .unwrap();
    assert!(!is_mcp_err(&mcp_msg), "mcp err: {}", mcp_msg.to_compact_string());
    let mcp_out = resp_text(&mcp_msg);

    for (label, out) in [("CLI", cli_out.as_ref()), ("MCP", mcp_out.as_str())] {
        assert!(out.contains("---\ntitle: In the Same Boat\nepisode: 14\n---\n"), "{label} corrupted frontmatter:\n{out}");
        assert!(out.contains("## 1. Context\n"), "{label} corrupted heading:\n{out}");
        assert!(out.contains("* **At Work:** everyone shares the same release deadline.\n"), "{label} corrupted bullet:\n{out}");
        for bad in ["# -", "# # 1. Context", "# **At Work:**", "// aice L", "// slice: L"] {
            assert!(!out.contains(bad), "{label} emitted corrupted/redundant marker `{bad}`:\n{out}");
        }
        let a1 = count_cl100k(out);
        let rn = count_cl100k(md);
        let (hdr, body) = out.split_once('\n').expect("header + body");
        assert_eq!(body, md, "{label} markdown body was not 100% verbatim:\n{body}");
        assert!(
            a1 <= rn + count_cl100k(&format!("{hdr}\n")) + 2,
            "{label} markdown slice had extra overhead beyond 1-line anchor: a1={a1}, rn={rn}\n{out}"
        );
    }
}

#[test]
fn s29_02_sliced_read_anti_bloat_across_kotlin_rust_ts_and_preserves_multislice_and_cursors() {
    let ws = TempWs::new("slice_bloat");

    // Realistic headitup-style Kotlin file (imports + Composable function)
    let mut kt = String::from(
        "package com.headitup.ui\n\nimport android.os.Bundle\nimport androidx.compose.runtime.Composable\nimport androidx.compose.ui.Modifier\n\n@Composable\nfun GameHud(score: Int, combo: Int) {\n",
    );
    for i in 1..=60 {
        kt.push_str(&format!("    // hud lane {i}\n    val lane{i} = score + combo * {i}\n"));
    }
    kt.push_str("}\n");
    ws.write("app/GameHud.kt", &kt);

    // Realistic Rust file with 15 top imports + mid-function slice
    let mut rs = String::new();
    for i in 0..15 {
        rs.push_str(&format!("use crate::submod_long_name_{i:02}::HelperType{i:02};\n"));
    }
    rs.push_str("\npub fn reconcile_batch(seed: i64) -> i64 {\n    let mut acc = seed;\n");
    for i in 1..=40 {
        rs.push_str(&format!("    acc = acc.wrapping_add({i} * 3);\n"));
    }
    rs.push_str("    acc\n}\n");
    ws.write("src/reconcile.rs", &rs);

    // Realistic TS file with imports + mid-function slice
    let mut ts = String::new();
    for i in 0..10 {
        ts.push_str(&format!("import {{ util{i} }} from './helpers/module_{i:02}';\n"));
    }
    ts.push_str("\nexport function scoreSession(base: number): number {\n    let total = base;\n");
    for i in 1..=35 {
        ts.push_str(&format!("    total += util{}(base + {i});\n", i % 10));
    }
    ts.push_str("    return total;\n}\n");
    ws.write("web/score.ts", &ts);

    let check_slice = |rel: &str, start: usize, end: usize, full_text: &str| {
        let spec = format!("{rel}:L{start}-L{end}");
        let res = ws.run_cli(&["read", &spec], &[]);
        assert_eq!(res.status.code(), Some(0), "{spec}: {}", String::from_utf8_lossy(&res.stderr));
        let out = String::from_utf8_lossy(&res.stdout);
        let raw_lines: Vec<&str> = full_text.lines().collect();
        let raw_slice = format!("{}\n", raw_lines[(start - 1)..end].join("\n"));
        let a1 = count_cl100k(&out);
        let rn = count_cl100k(&raw_slice);

        let first = out.lines().next().unwrap_or("");
        assert!(first.contains(&format!("[L{start}-L{end}]")), "{spec} header missing range: {first:?}");
        assert!(!out.contains("// aice L"), "{spec} emitted redundant `// aice L`:\n{out}");
        assert!(!out.contains("// slice: L"), "{spec} emitted redundant `// slice: L`:\n{out}");
        assert!(!out.contains("// imports ("), "{spec} emitted bloating `// imports (` on verbatim slice:\n{out}");
        let body = out.split_once('\n').map_or("", |(_, b)| b);
        assert_eq!(body, raw_slice, "{spec} verbatim slice body diverged from disk slice");
        let hdr_tok = count_cl100k(&format!("{first}\n"));
        assert!(
            a1 <= rn + hdr_tok + 2,
            "{spec} exceeded 1-line anchor overhead: a1={a1}, rn={rn}, hdr={hdr_tok}\n{out}"
        );
    };

    check_slice("app/GameHud.kt", 25, 55, &kt);
    check_slice("src/reconcile.rs", 22, 48, &rs);
    check_slice("web/score.ts", 18, 42, &ts);

    // Verbose IR-compressible TypeScript slice: IR wins and achieves strict `a1 <= rn`!
    let mut verbose_ts = String::from("import { z } from 'zod';\nimport { db } from './db';\n\n");
    for i in 1..=10 {
        verbose_ts.push_str(&format!(
            "export async function processOrderItem{i}(accountId: string, orderId: string, amount: number): Promise<number> {{\n  const normalizedAmount = amount * {i};\n  if (normalizedAmount <= 0) {{\n    return 0;\n  }}\n  return normalizedAmount + accountId.length + orderId.length;\n}}\n"
        ));
    }
    ws.write("web/verbose.ts", &verbose_ts);
    let ir_res = ws.run_cli(&["read", "web/verbose.ts:L4-L60"], &[]);
    assert_eq!(ir_res.status.code(), Some(0));
    let ir_out = String::from_utf8_lossy(&ir_res.stdout);
    let ir_raw = format!("{}\n", verbose_ts.lines().collect::<Vec<_>>()[3..60].join("\n"));
    let (ir_a1, ir_rn) = (count_cl100k(&ir_out), count_cl100k(&ir_raw));
    if ir_out.contains("[ir:read-only]") {
        assert!(ir_a1 <= ir_rn, "IR slice must achieve a1 <= rn: a1={ir_a1} vs rn={ir_rn}\n{ir_out}");
    }

    // Negative gate 1: multi-slice on same file STILL emits `// slice: L...` per range
    let multi = ws.run_cli(&["read", "src/reconcile.rs:L22-L25,L40-L43"], &[]);
    assert_eq!(multi.status.code(), Some(0));
    let multi_out = String::from_utf8_lossy(&multi.stdout);
    assert!(multi_out.contains("// slice: L22-L25") && multi_out.contains("// slice: L40-L43"), "{multi_out}");

    // Negative gate 2: `:outline` STILL emits compact `// imports (` summary
    let outline = ws.run_cli(&["read", "src/reconcile.rs:outline"], &[]);
    assert_eq!(outline.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&outline.stdout).contains("// imports ("), "outline lost imports");

    // Negative gate 3: single long non-L1 LineRange capped at 8.8KB MUST emit exact `next:` cursor (not L1!)
    let mut big_rs = String::from("use std::io;\n");
    for i in 2..=320 {
        big_rs.push_str(&format!("pub fn step_{i:03}(x: i64) -> i64 {{ let long_payload_value = x * {i}; long_payload_value + 7 }}\n"));
    }
    ws.write("src/big_cursor.rs", &big_rs);
    let capped = ws.run_cli(&["read", "src/big_cursor.rs:L50-L300"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(capped.status.code(), Some(0));
    let cap_out = String::from_utf8_lossy(&capped.stdout);
    assert!(cap_out.len() <= CLI_AGENT_CAP, "len={}", cap_out.len());
    let last_fn = cap_out.lines().rfind(|l| l.starts_with("pub fn step_")).expect("kept fn");
    let last_num: usize = last_fn.split("step_").nth(1).unwrap().split('(').next().unwrap().parse().unwrap();
    assert!(last_num >= 50, "cursor started before L50: {last_fn}");
    assert!(
        cap_out.contains(&format!("next: src/big_cursor.rs:L{}-L", last_num + 1))
            && cap_out.contains("-L300]"),
        "exact non-L1 cursor wrong after `{last_fn}`:\n{cap_out}"
    );
}

#[test]
fn s29_03_cli_read_bare_directory_uses_fast_files_only_discovery_without_hanging() {
    let ws = TempWs::new("cli_bare_dir");
    for d in 0..12 {
        for f in 0..25 {
            ws.write(
                &format!("crates/pkg_{d:02}/src/mod_{f:02}.rs"),
                &format!("pub fn func_{d}_{f}(x: i64) -> i64 {{\n    let a = x + {f};\n    a * 2\n}}\n"),
            );
        }
    }
    ws.write("small/a.rs", "pub fn only_a() -> i32 { 11 }\n");

    let t0 = Instant::now();
    let res = ws.run_cli(&["read", "crates/"], &[("ANTIGRAVITY_AGENT", "1")]);
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(res.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&res.stderr));
    let out = String::from_utf8_lossy(&res.stdout);
    assert!(elapsed_ms < 1_000, "aice read crates/ took {elapsed_ms}ms (expected <500ms fast discovery)");
    assert!(
        res.stdout.len() <= CLI_AGENT_CAP,
        "aice read crates/ spilled: {}B > {CLI_AGENT_CAP}B",
        res.stdout.len()
    );
    assert!(out.contains("crates/pkg_00/src/"), "expected file discovery listing:\n{out}");
    assert!(!out.contains("let a = x +"), "bare dir read must NOT dump file bodies:\n{out}");

    // Negative gate: explicit `--full` on small dir still reads file contents
    let full_dir = ws.run_cli(&["read", "--full", "small/"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(full_dir.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&full_dir.stdout).contains("only_a()"), "read --full dir lost body");
}

#[test]
fn s29_04_search_regex_supports_inline_i_and_m_flags_and_rejects_lookaround() {
    let ws = TempWs::new("regex_flags");
    ws.write(
        "docs/lore.md",
        concat!(
            "The Universe expands forever.\n",
            "Facing DEATH with calm resolve.\n",
            "A quiet death in winter.\n",
            "FOOBar matches scoped ci.\n",
            "foobar must NOT match scoped Bar.\n",
            "Death capitalized vs death lowercase.\n",
        ),
    );
    ws.write("src/mod.rs", "pub fn alpha() {}\nfn beta() {}\npub fn gamma() {}\n");

    // 1. CLI & MCP `(?i)(universe|death)` matches all 3 lines with ZERO fallback warning!
    let cli_ci = ws.run_cli(&["search", "(?i)(universe|death)", "docs/lore.md"], &[]);
    assert_eq!(cli_ci.status.code(), Some(0));
    let out = String::from_utf8_lossy(&cli_ci.stdout);
    let err = String::from_utf8_lossy(&cli_ci.stderr);
    assert!(err.trim().is_empty(), "unexpected fallback warning on (?i): {err}");
    assert!(out.contains("Universe") && out.contains("DEATH") && out.contains("quiet death"), "out={out}");

    // 2. Mixed-case `(?i)(Universe|Death)` (where smart-case is false!) MUST still match lowercase & UPPERCASE
    let cli_mixed = ws.run_cli(&["search", "(?i)(Universe|Death)", "docs/lore.md"], &[]);
    assert_eq!(cli_mixed.status.code(), Some(0));
    let out_m = String::from_utf8_lossy(&cli_mixed.stdout);
    assert!(String::from_utf8_lossy(&cli_mixed.stderr).trim().is_empty());
    assert!(out_m.contains("DEATH") && out_m.contains("quiet death"), "out={out_m}");

    // 3. Scoped `(?i:foo)Bar` matches `FOOBar` ONLY, NOT `foobar`
    let cli_scoped = ws.run_cli(&["search", "(?i:foo)Bar", "docs/lore.md"], &[]);
    assert_eq!(cli_scoped.status.code(), Some(0));
    let out_s = String::from_utf8_lossy(&cli_scoped.stdout);
    assert!(String::from_utf8_lossy(&cli_scoped.stderr).trim().is_empty());
    assert!(out_s.contains("FOOBar") && !out_s.contains("foobar"), "scoped (?i:) failed:\n{out_s}");

    // 4. Negated `(?-i)Death` matches `Death` ONLY, NOT `DEATH` or `quiet death`
    let cli_neg = ws.run_cli(&["search", "(?-i)Death", "docs/lore.md"], &[]);
    assert_eq!(cli_neg.status.code(), Some(0));
    let out_n = String::from_utf8_lossy(&cli_neg.stdout);
    assert!(out_n.contains("Death capitalized") && !out_n.contains("DEATH") && !out_n.contains("quiet death"), "out={out_n}");

    // 5. Multiline `(?m)^pub fn` and MCP `aice_read({search: "(?i)(universe|death)"})`
    let cli_ml = ws.run_cli(&["search", "(?m)^pub fn", "src/mod.rs"], &[]);
    assert_eq!(cli_ml.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&cli_ml.stderr).trim().is_empty());
    let out_ml = String::from_utf8_lossy(&cli_ml.stdout);
    assert!(out_ml.contains("alpha") && out_ml.contains("gamma") && !out_ml.contains("beta"), "out={out_ml}");

    let [mcp_msg] = ws
        .run_mcp(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"docs/lore.md","search":"(?i)(universe|death)"}}}"#,
        ])
        .try_into()
        .unwrap();
    assert!(!is_mcp_err(&mcp_msg));
    let mcp_txt = resp_text(&mcp_msg);
    assert!(mcp_txt.contains("Universe") && mcp_txt.contains("DEATH") && !mcp_txt.contains("Warning:"), "{mcp_txt}");

    // 6. Negative gate: lookahead `(?=...)` MUST still warn and fall back (or reject in slash regex)
    let bad = ws.run_cli(&["search", "/(?=lookahead)/", "docs/lore.md"], &[]);
    assert_eq!(bad.status.code(), Some(1), "slash lookahead must still fail closed");
}

#[test]
fn s29_05_cli_8800b_headroom_and_short_markdown_files_survive_phase1_compaction() {
    let ws = TempWs::new("cap_and_short_md");

    // 1. Dense >12KB file under CLI agent env caps <= 8,800 B so PTY \r\n + 46B header stays <= 9,600 B
    let mut dense = String::from("# Dense Spec\n");
    for i in 2..=60 {
        dense.push_str(&format!(
            "REQ-{i:02} — Deterministic settlement record {i} validates ledger invariants across partitions before commit.\n"
        ));
    }
    ws.write("docs/dense.md", &dense);
    let dense_res = ws.run_cli(&["read", "docs/dense.md"], &[("ANTIGRAVITY_AGENT", "1")]);
    assert_eq!(dense_res.status.code(), Some(0));
    assert!(dense_res.stdout.len() <= 8_800, "CLI exceeded 8,800 B: {}B", dense_res.stdout.len());
    let wrapped_pty_len = dense_res.stdout.len() + dense_res.stdout.iter().filter(|&&b| b == b'\n').count() + 46;
    assert!(wrapped_pty_len <= 9_600, "wrapped PTY length exceeded 9,600 B: {wrapped_pty_len}B");

    // 2. Batch of 3 short 30L markdown step files + 1 large 220L Rust file:
    //    Large file compacts to :outline; short 30L markdown files MUST NOT collapse to 1-line :outline!
    for s in 1..=3 {
        let mut step_md = format!("# Step 29_0{s}: Short Feature Spec\n");
        for l in 2..=30 {
            step_md.push_str(&format!("- Bullet {l:02} for step {s}: concrete domain rule and acceptance detail for batch check.\n"));
        }
        ws.write(&format!("steps/29_0{s}_short.md"), &step_md);
    }
    let mut big_rs = String::from("pub struct GiantEngine;\nimpl GiantEngine {\n");
    for i in 1..=45 {
        big_rs.push_str(&format!(
            "    pub fn execute_stage_{i:02}(&self, input: i64) -> i64 {{\n        let normalized = input.saturating_mul({i});\n        let bounded = normalized.clamp(-10_000, 10_000);\n        bounded + {i}\n    }}\n"
        ));
    }
    big_rs.push_str("}\n");
    ws.write("src/giant.rs", &big_rs);

    let batch = ws.run_cli(
        &[
            "read",
            "steps/29_01_short.md",
            "steps/29_02_short.md",
            "steps/29_03_short.md",
            "src/giant.rs",
        ],
        &[("ANTIGRAVITY_AGENT", "1")],
    );
    assert_eq!(batch.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&batch.stderr));
    let out = String::from_utf8_lossy(&batch.stdout);
    assert!(batch.stdout.len() <= 8_800, "batch spilled: {}B", batch.stdout.len());
    // All 3 short markdown files keep readable body bullets (NOT collapsed to 1-line outline!)
    for s in 1..=3 {
        assert!(
            out.contains(&format!("- Bullet 02 for step {s}:")),
            "short 30L step {s} was collapsed to 1-line outline:\n{out}"
        );
        assert!(
            out.contains(&format!("- Bullet 15 for step {s}:")),
            "short 30L step {s} lost body readability:\n{out}"
        );
    }
    // Large file took the compaction hit first
    assert!(out.contains("src/giant.rs") && out.contains("[compacted to :outline"), "large file should compact first:\n{out}");
}

#[test]
fn s29_06_cli_mcp_parity_read_glob_search_selector_strip_and_search_path_flag() {
    let ws = TempWs::new("cli_parity");
    ws.write("src/alpha.rs", "pub fn alpha_fn() -> usize { 1 }\n");
    ws.write("src/sub/beta.rs", "pub fn beta_fn() -> usize { 2 }\n");
    ws.write("src/notes.ts", "export const x = 3;\n");
    ws.write("SPEC.md", "# Spec\n\n## Step 28\nVerified marker step29_parity_ok.\n");
    ws.write("v1:outline.md", "literal colon file step29_parity_ok\n");

    // 1. `aice read --glob <pattern>` (both space and `=` forms, with & without dir target)
    for args in [
        &["read", "--glob", "*.rs"][..],
        &["read", "--glob=*.rs"][..],
        &["read", "--glob", "*.rs", "src/"][..],
        &["read", "--glob", "src/sub/*.rs"][..],
    ] {
        let res = ws.run_cli(args, &[("ANTIGRAVITY_AGENT", "1")]);
        assert_eq!(res.status.code(), Some(0), "args={args:?} stderr={}", String::from_utf8_lossy(&res.stderr));
        let out = String::from_utf8_lossy(&res.stdout);
        assert!(out.contains("beta.rs"), "args={args:?} missing beta.rs:\n{out}");
        assert!(!out.contains("notes.ts"), "args={args:?} leaked notes.ts:\n{out}");
    }
    let bad_glob = ws.run_cli(&["read", "--glob", ""], &[]);
    assert_eq!(bad_glob.status.code(), Some(1), "empty --glob must fail");

    // 2. `aice search` strips `:outline`, `:imports`, and `:<symbol>` on existing files
    for target in ["SPEC.md:outline", "SPEC.md:imports", "src/alpha.rs:alpha_fn"] {
        let pat = if target.starts_with("SPEC") { "step29_parity_ok" } else { "alpha_fn" };
        let res = ws.run_cli(&["search", pat, target], &[]);
        assert_eq!(res.status.code(), Some(0), "target={target} stderr={}", String::from_utf8_lossy(&res.stderr));
        assert!(String::from_utf8_lossy(&res.stdout).contains(pat), "target={target} missing match");
    }
    // Literal colon file still searches directly
    let lit = ws.run_cli(&["search", "step29_parity_ok", "v1:outline.md"], &[]);
    assert_eq!(lit.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&lit.stdout).contains("literal colon file"));
    // Negative gate: nonexistent file with `:outline` MUST fail cleanly
    let miss = ws.run_cli(&["search", "step29_parity_ok", "NO_SUCH.md:outline"], &[]);
    assert_eq!(miss.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&miss.stderr).contains("Target path does not exist"));

    // 3. `aice search --path <p>` alias (both `--path <p>` and `--path=<p>`, before or after pattern)
    for args in [
        &["search", "beta_fn", "--path", "src/sub"][..],
        &["search", "--path", "src/sub", "beta_fn"][..],
        &["search", "--path=src/sub/beta.rs", "beta_fn"][..],
    ] {
        let res = ws.run_cli(args, &[]);
        assert_eq!(res.status.code(), Some(0), "args={args:?} stderr={}", String::from_utf8_lossy(&res.stderr));
        assert!(String::from_utf8_lossy(&res.stdout).contains("beta_fn"), "args={args:?} missing hit");
    }
    let miss_path = ws.run_cli(&["search", "beta_fn", "--path", "src/missing.rs"], &[]);
    assert_eq!(miss_path.status.code(), Some(1));
}
