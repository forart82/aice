//! Step 30_01: Producer-side honest telemetry metering & workspace project-root resolution.
//! Authentic end-to-end TDD + adversarial tests against the real `aice` binary, real temp
//! workspaces, real isolated `gains.jsonl`/`errors.jsonl`, and live repo paths (zero mocks).
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::{JsonValue, find_project_root, parse_json};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s30_prod_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        Self(fs::canonicalize(&dir).expect("canon"))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(p, body).expect("write");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn aice_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_aice"))
}

fn run_cli(args: &[&str], cwd: &Path, tel: &Path, home: Option<&Path>) -> Output {
    let mut cmd = Command::new(aice_bin());
    cmd.args(args)
        .current_dir(cwd)
        .env("AICE_TELEMETRY_DIR", tel)
        .env("AICE_AGENT", "antigravity")
        .env_remove("AICE_NO_TELEMETRY")
        .env_remove("AICE_DISABLE_TELEMETRY")
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS");
    if let Some(h) = home {
        cmd.env("HOME", h).env("AICE_HOME", h.join(".aice"));
    }
    cmd.output().expect("run aice cli")
}

fn run_mcp(calls: &[String], cwd: &Path, tel: &Path) -> (Output, Vec<JsonValue>) {
    let mut stdin_buf = String::from(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n",
    );
    for c in calls {
        stdin_buf.push_str(c);
        stdin_buf.push('\n');
    }
    let mut child = Command::new(aice_bin())
        .arg("mcp")
        .current_dir(cwd)
        .env("AICE_TELEMETRY_DIR", tel)
        .env_remove("AICE_NO_TELEMETRY")
        .env_remove("AICE_DISABLE_TELEMETRY")
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aice mcp");
    child.stdin.as_mut().unwrap().write_all(stdin_buf.as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("wait aice mcp");
    let frames = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| parse_json(l).ok())
        .collect();
    (out, frames)
}

fn read_jsonl(path: &Path) -> Vec<JsonValue> {
    if !path.is_file() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .expect("read jsonl")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| parse_json(l).expect("valid jsonl row"))
        .collect()
}

fn flags_of(row: &JsonValue) -> Vec<String> {
    row.as_object()
        .and_then(|o| o.get("fl"))
        .and_then(JsonValue::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn i64_field(row: &JsonValue, key: &str) -> i64 {
    row.as_object()
        .and_then(|o| o.get(key))
        .and_then(JsonValue::as_i64)
        .unwrap_or_else(|| panic!("missing integer field '{key}' in {row:?}"))
}

fn opt_u64_field(row: &JsonValue, key: &str) -> Option<u64> {
    row.as_object().and_then(|o| o.get(key)).and_then(JsonValue::as_u64)
}

fn large_ts_file(fn_count: usize) -> String {
    let mut out = String::from("// Realistic large batch renderer fixture\n");
    for i in 0..fn_count {
        out.push_str(&format!(
            "export function renderVertexBatch_{i:03}(a: number, b: number, c: number): number {{\n  const stride = (a * {i} + b * 17) ^ (c + 31);\n  return stride + {i} * 3;\n}}\n\n"
        ));
    }
    out
}

fn large_markdown_doc(sections: usize) -> String {
    let mut out = String::from("# Production Architecture Specification\n\n");
    for i in 1..=sections {
        out.push_str(&format!(
            "## Section {i:02}: Deterministic Pipeline Invariant {i}\n\n- Requirement {i}.A: Preserve exact byte boundaries across ledger writers, canonical roots, and bounded inline caps without fabricating savings.\n- Requirement {i}.B: Record realistic native baselines strictly matching delivered output content when truncation occurs on section {i}.\n\n"
        ));
    }
    out
}

#[test]
fn s30_read_selector_error_never_bills_unsent_whole_file_tokens() {
    let ws = TempDir::new("err_wasted");
    let tel = TempDir::new("err_wasted_tel");
    ws.write("aice.config.json", "{\"enabled\":true}\n");
    let big_src = large_ts_file(350);
    assert!(big_src.len() > 40_000, "fixture too small: {}B", big_src.len());
    ws.write("src/GLBatch.ts", &big_src);

    // 1. CLI missing symbol on 40KB+ file
    let cli_sym = run_cli(&["read", "src/GLBatch.ts:nonexistent_symbol"], ws.path(), tel.path(), None);
    assert!(!cli_sym.status.success(), "missing symbol must fail");
    assert!(String::from_utf8_lossy(&cli_sym.stderr).contains("not found"));

    // 2. CLI inverted line range on 40KB+ file
    let cli_inv = run_cli(&["read", "src/GLBatch.ts:L50-L10"], ws.path(), tel.path(), None);
    assert!(!cli_inv.status.success(), "inverted range must fail");

    // 3. MCP missing symbol on 40KB+ file
    let mcp_call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/GLBatch.ts","symbol":"missing_symbol_xyz"}}}"#.to_string();
    let (_out, frames) = run_mcp(&[mcp_call], ws.path(), tel.path());
    assert!(frames.len() >= 2, "expected mcp response frame");

    let errors = read_jsonl(&tel.path().join("errors.jsonl"));
    assert_eq!(errors.len(), 3, "expected 3 error rows, got {}", errors.len());
    for ev in &errors {
        let wasted = opt_u64_field(ev, "wastedInputTokens").unwrap_or(0);
        assert!(
            wasted < 100,
            "selector error billed unsent file bytes! wastedInputTokens={wasted} in {ev:?}"
        );
    }

    let gains = read_jsonl(&tel.path().join("gains.jsonl"));
    assert_eq!(gains.len(), 3, "expected 3 <cli-error> rows in gains.jsonl");
    for ev in &gains {
        let wasted = opt_u64_field(ev, "wastedInputTokens").unwrap_or(0);
        assert!(
            wasted < 100,
            "gains.jsonl <cli-error> billed unsent file bytes! wastedInputTokens={wasted} in {ev:?}"
        );
        let a1 = i64_field(ev, "a1");
        assert!(a1 < 250, "error payload tokens unexpectedly huge: a1={a1}");
    }
}

#[test]
fn s30_truncated_reads_discovery_and_search_never_book_omitted_bytes_as_savings() {
    let ws = TempDir::new("trunc_honest");
    let tel = TempDir::new("trunc_honest_tel");
    ws.write("aice.config.json", "{\"enabled\":true}\n");
    ws.write("docs/SPEC.md", &large_markdown_doc(85));
    // Verbatim <=300L >13KB Markdown doc (does NOT auto-outline; exercises pure verbatim truncation + continuation)
    let mut dense_md = String::from("# Dense Verbatim Specification\n");
    for i in 2..=180 {
        dense_md.push_str(&format!(
            "ROW-{i:03} — Verbatim protocol invariant payload line {i} sized to trigger 8800B cap cleanly.\n"
        ));
    }
    ws.write("docs/DENSE.md", &dense_md);

    // Realistic 14KB+ Rust file for explicit-slice truncation
    let mut ledger = String::new();
    for i in 0..240 {
        ledger.push_str(&format!(
            "pub fn reconcile_entry_{i:03}(x: i64, y: i64) -> i64 {{ let acc = x.wrapping_mul({i} + 7) + y; acc ^ 0x55 }}\n"
        ));
    }
    ws.write("src/ledger.rs", &ledger);

    // 1a. Truncated >300L auto-outline read via CLI -> emits `next: docs/SPEC.md:L...-L...:outline`
    //     + follow-up ranged-outline continuation (compresses tail prose honestly with slice `rn`)
    let cli_md = run_cli(&["read", "docs/SPEC.md"], ws.path(), tel.path(), None);
    assert!(cli_md.status.success());
    let cli_md_out = String::from_utf8_lossy(&cli_md.stdout);
    assert!(cli_md_out.contains("capped at inline limit"), "expected CLI cap:\n{cli_md_out}");
    let next_target = cli_md_out
        .lines()
        .find_map(|l| l.split("next: ").nth(1))
        .map(|s| s.trim_end_matches(']').trim().to_string())
        .expect("missing next: cursor on truncated read");
    assert!(
        next_target.ends_with(":outline"),
        "capped auto-outline must emit ranged :outline cursor, got {next_target:?}"
    );
    let cli_md_part2 = run_cli(&["read", &next_target], ws.path(), tel.path(), None);
    assert!(
        cli_md_part2.status.success(),
        "ranged outline continuation `{next_target}` failed: {}",
        String::from_utf8_lossy(&cli_md_part2.stderr)
    );

    // 1a-ii. Verbatim capped <=300L doc + verbatim slice continuation (zero fake savings across both turns!)
    let cli_dense = run_cli(&["read", "docs/DENSE.md"], ws.path(), tel.path(), None);
    assert!(cli_dense.status.success());
    let cli_dense_out = String::from_utf8_lossy(&cli_dense.stdout);
    assert!(cli_dense_out.contains("capped at inline limit"), "expected CLI cap on DENSE.md:\n{cli_dense_out}");
    let dense_next = cli_dense_out
        .lines()
        .find_map(|l| l.split("next: ").nth(1))
        .map(|s| s.trim_end_matches(']').trim().to_string())
        .expect("missing next: cursor on truncated verbatim read");
    assert!(!dense_next.ends_with(":outline"), "verbatim capped doc must not emit :outline cursor: {dense_next:?}");
    let cli_dense_part2 = run_cli(&["read", &dense_next], ws.path(), tel.path(), None);
    assert!(cli_dense_part2.status.success());

    let mcp_md = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"docs/SPEC.md"}}}"#.to_string();
    let mcp_slice = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/ledger.rs","lines":"1-240"}}}"#.to_string();
    let (_out, _frames) = run_mcp(&[mcp_md, mcp_slice], ws.path(), tel.path());

    // 1b. Truncated discovery (`aice find` CLI capped + `--max-tokens 120` + MCP dir read)
    let tree_ws = TempDir::new("trunc_find");
    tree_ws.write("aice.config.json", "{\"enabled\":true}\n");
    for d in 0..16 {
        for f in 0..20 {
            tree_ws.write(
                &format!("services/domain_module_{d:02}/component_handler_{f:02}.rs"),
                "pub fn ok() -> usize { 1 }\n",
            );
        }
    }
    let cli_find = run_cli(&["find"], tree_ws.path(), tel.path(), None);
    assert!(cli_find.status.success());
    assert!(
        String::from_utf8_lossy(&cli_find.stdout).contains("more entries"),
        "expected truncated CLI find"
    );
    let cli_find_mt = run_cli(&["find", "--max-tokens", "120"], tree_ws.path(), tel.path(), None);
    assert!(cli_find_mt.status.success());
    let cli_find_tiny = run_cli(&["find", "--max-tokens", "15"], tree_ws.path(), tel.path(), None);
    assert!(cli_find_tiny.status.success());
    let mcp_find = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"."}}}"#.to_string();
    let (_out, _frames) = run_mcp(&[mcp_find], tree_ws.path(), tel.path());

    // 1c. Truncated search: Compact tier (10 files x 25 matches -> `.. (+21 more matches)`)
    //     AND Rich tier capped at 8.8 KB (4 files x 80 matches).
    let search_compact_ws = TempDir::new("trunc_search_compact");
    search_compact_ws.write("aice.config.json", "{\"enabled\":true}\n");
    for i in 0..10 {
        let mut body = String::new();
        for j in 0..25 {
            body.push_str(&format!(
                "pub fn settle_compact_{i:02}_{j:02}() -> &'static str {{ \"settlement_contract_token_alpha_{i}_{j}\" }}\n"
            ));
        }
        search_compact_ws.write(&format!("src/mod_{i:02}.rs"), &body);
    }
    let cli_sc = run_cli(&["search", "settlement_contract_token_alpha"], search_compact_ws.path(), tel.path(), None);
    assert!(cli_sc.status.success());
    assert!(String::from_utf8_lossy(&cli_sc.stdout).contains("more matches"));

    let search_cap_ws = TempDir::new("trunc_search_cap");
    search_cap_ws.write("aice.config.json", "{\"enabled\":true}\n");
    for i in 0..4 {
        let mut body = String::new();
        for j in 0..90 {
            body.push_str(&format!(
                "pub fn settle_rich_{i:02}_{j:02}() -> &'static str {{ \"settlement_cap_payload_omega_{i}_{j}_padding_extra_words_here\" }}\n"
            ));
        }
        search_cap_ws.write(&format!("src/rich_{i:02}.rs"), &body);
    }
    let mcp_sr = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"search":"settlement_cap_payload_omega"}}}"#.to_string();
    let (_out, _frames) = run_mcp(&[mcp_sr], search_cap_ws.path(), tel.path());

    let gains = read_jsonl(&tel.path().join("gains.jsonl"));
    assert_eq!(
        gains.len(),
        12,
        "expected 12 telemetry rows (10 truncated + 1 ranged-outline cont + 1 verbatim cont), got {}",
        gains.len()
    );
    // Ranged-outline continuation (idx=1) compresses only the requested tail slice L358-L427 honestly:
    // rn MUST reflect the tail slice (strictly < full-file n1) and compress prose to headings (rs > 0).
    let g1_n1 = i64_field(&gains[1], "n1");
    let g1_rn = i64_field(&gains[1], "rn");
    let g1_rs = i64_field(&gains[1], "rs");
    assert!(
        g1_rn > 0 && g1_rn < g1_n1 && g1_rs > 0 && !flags_of(&gains[1]).iter().any(|f| f == "truncated"),
        "ranged-outline continuation must bill honest tail slice rn < n1 with real compression: {:?}",
        gains[1]
    );
    // Verbatim capped doc (idx=2) + verbatim continuation (idx=3): combined part1 + part2 rs <= 0!
    assert!(
        i64_field(&gains[2], "rs") + i64_field(&gains[3], "rs") <= 0,
        "2-turn truncated verbatim read + continuation must not net positive fake savings"
    );
    // Tiny --max-tokens 15 find (idx=8) delivers 0 entries -> rn must be 0
    assert_eq!(i64_field(&gains[8], "rn"), 0, "footer-only find must have rn=0: {:?}", gains[8]);
    for (idx, row) in gains.iter().enumerate() {
        if idx == 1 {
            continue;
        }
        let fl = flags_of(row);
        let n1 = i64_field(row, "n1");
        let rn = i64_field(row, "rn");
        let a1 = i64_field(row, "a1");
        let rs = i64_field(row, "rs");
        if idx != 3 {
            assert!(
                fl.iter().any(|f| f == "truncated"),
                "row #{idx} missing 'truncated' flag: fl={fl:?} row={row:?}"
            );
        }
        assert!(
            rn <= a1 && rs <= 0,
            "row #{idx} booked omitted bytes as saved tokens! n1={n1} rn={rn} a1={a1} rs={rs} fl={fl:?}"
        );
    }

    // 2. Non-truncated negative control: small grouped find & >300L auto-outline STILL book real savings!
    let ok_ws = TempDir::new("non_trunc_ok");
    let ok_tel = TempDir::new("non_trunc_ok_tel");
    ok_ws.write("aice.config.json", "{\"enabled\":true}\n");
    for f in 0..12 {
        ok_ws.write(
            &format!("packages/deep_nested_workspace_module/sub_handlers/item_{f:02}.rs"),
            "pub fn ok() -> usize { 1 }\n",
        );
    }
    ok_ws.write("src/big_code.ts", &large_ts_file(70));

    let ok_find = run_cli(&["find"], ok_ws.path(), ok_tel.path(), None);
    assert!(ok_find.status.success());
    let ok_auto = run_cli(&["read", "src/big_code.ts"], ok_ws.path(), ok_tel.path(), None);
    assert!(ok_auto.status.success());
    let ok_rows = read_jsonl(&ok_tel.path().join("gains.jsonl"));
    assert_eq!(ok_rows.len(), 2);
    assert!(
        !flags_of(&ok_rows[0]).iter().any(|f| f == "truncated"),
        "non-truncated find must not set truncated: {:?}",
        flags_of(&ok_rows[0])
    );
    assert!(i64_field(&ok_rows[0], "rs") > 0, "non-truncated grouped find lost genuine savings: {:?}", ok_rows[0]);
    assert!(
        flags_of(&ok_rows[1]).iter().any(|f| f == "auto_outlined")
            && !flags_of(&ok_rows[1]).iter().any(|f| f == "truncated"),
        "auto-outline flags broken: {:?}",
        flags_of(&ok_rows[1])
    );
    assert!(i64_field(&ok_rows[1], "rs") > 0, "auto-outline lost genuine savings: {:?}", ok_rows[1]);
}

#[test]
fn s30_mcp_and_cli_selector_flags_emit_exact_selector_kind_never_sel_full_on_slices() {
    let ws = TempDir::new("sel_flags");
    let tel = TempDir::new("sel_flags_tel");
    ws.write("aice.config.json", "{\"enabled\":true}\n");

    let mut script = String::from("#!/usr/bin/env bash\nset -euo pipefail\n");
    for i in 1..=120 {
        script.push_str(&format!("echo \"swap check step {i:03} validating meminfo\"\n"));
    }
    ws.write("scripts/resize-swap-live.sh", &script);
    ws.write(
        "src/calc.rs",
        "use std::collections::BTreeMap;\nuse std::path::PathBuf;\n\npub fn compute_total(xs: &[i64]) -> i64 {\n    xs.iter().sum()\n}\n\npub fn helper_other(a: i64, b: i64) -> i64 {\n    a * 2 + b\n}\n",
    );

    let calls = vec![
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"scripts/resize-swap-live.sh","lines":"1-40"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"scripts/resize-swap-live.sh","lines":[41,80]}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.rs","symbol":"compute_total"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.rs:outline"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.rs:imports"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.rs"}}}"#.to_string(),
    ];
    let (out, frames) = run_mcp(&calls, ws.path(), tel.path());
    assert!(out.status.success(), "mcp failed: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(frames.len(), 7, "expected init + 6 tool responses");

    // Also test CLI `--symbol` flag (which routes through op.symbol just like MCP!)
    let cli_sym = run_cli(&["read", "src/calc.rs", "--symbol", "compute_total"], ws.path(), tel.path(), None);
    assert!(cli_sym.status.success());

    let gains = read_jsonl(&tel.path().join("gains.jsonl"));
    assert_eq!(gains.len(), 7, "expected 7 gain rows, got {}", gains.len());

    let expected = [
        ("sel:lines", true),
        ("sel:lines", true),
        ("sel:symbol", true),
        ("sel:outline", false),
        ("sel:imports", true),
        ("sel:full", false),
        ("sel:symbol", true),
    ];
    for (idx, (want_flag, expect_rn_lt_n1)) in expected.iter().enumerate() {
        let fl = flags_of(&gains[idx]);
        assert!(
            fl.iter().any(|f| f == want_flag),
            "call #{idx}: expected '{want_flag}' in {fl:?}"
        );
        if *want_flag != "sel:full" {
            assert!(
                !fl.iter().any(|f| f == "sel:full"),
                "call #{idx}: must not leak 'sel:full' in {fl:?}"
            );
        }
        if *expect_rn_lt_n1 {
            let rn = i64_field(&gains[idx], "rn");
            let n1 = i64_field(&gains[idx], "n1");
            assert!(
                rn > 0 && rn < n1,
                "call #{idx}: sliced read must keep 0 < rn < n1 for is_ranged_sliced_read (rn={rn}, n1={n1})"
            );
        }
    }
}

#[test]
fn s30_find_project_root_prefers_git_and_workspace_and_rejects_junk_roots() {
    // 1. Real live workspace check: sub-crates AND standalone tools/aice-monitor resolve to repo root!
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert_eq!(
        find_project_root(&repo_root.join("crates/aice-telemetry/src/lib.rs")),
        repo_root,
        "sub-crate must resolve to enclosing git workspace root"
    );
    assert_eq!(
        find_project_root(&repo_root.join("crates/aice-batch-read/src/renderer.rs")),
        repo_root
    );
    assert_eq!(
        find_project_root(&repo_root.join("tools/aice-monitor/src/main.rs")),
        repo_root,
        "standalone nested Cargo.toml with empty [workspace] inside .git repo must resolve to .git root"
    );

    // 2. Git repo with nested Cargo member, nested package.json, node_modules, and tests/.../fixtures
    let git_mono = TempDir::new("git_mono");
    fs::create_dir_all(git_mono.path().join(".git")).unwrap();
    git_mono.write("crates/member/Cargo.toml", "[package]\nname=\"member\"\n");
    git_mono.write("crates/member/src/lib.rs", "pub fn x() {}\n");
    git_mono.write("site/src/games/hollow/package.json", "{\"name\":\"hollow\"}\n");
    git_mono.write("site/src/games/hollow/src/app.ts", "export const ok = 1;\n");
    git_mono.write("node_modules/playwright/package.json", "{\"name\":\"playwright\"}\n");
    git_mono.write("node_modules/playwright/lib/index.js", "module.exports = {};\n");
    git_mono.write("tests/e2e_suite/fixtures/js_pkg_fixture/package.json", "{\"name\":\"fix\"}\n");
    git_mono.write("tests/e2e_suite/fixtures/js_pkg_fixture/index.js", "module.exports = {};\n");
    assert_eq!(find_project_root(&git_mono.path().join("crates/member/src/lib.rs")), git_mono.path());
    assert_eq!(find_project_root(&git_mono.path().join("site/src/games/hollow/src/app.ts")), git_mono.path());
    assert_eq!(find_project_root(&git_mono.path().join("node_modules/playwright/lib/index.js")), git_mono.path());
    assert_eq!(find_project_root(&git_mono.path().join("tests/e2e_suite/fixtures/js_pkg_fixture/index.js")), git_mono.path());

    // 3. Git worktree (.git FILE, not directory!) + nested sub-crate
    let wt = TempDir::new("git_worktree");
    wt.write(".git", "gitdir: /tmp/fake_main/.git/worktrees/wt1\n");
    wt.write("crates/sub/Cargo.toml", "[package]\nname=\"sub\"\n");
    wt.write("crates/sub/src/lib.rs", "pub fn wt() {}\n");
    assert_eq!(find_project_root(&wt.path().join("crates/sub/src/lib.rs")), wt.path());

    // 4. Non-git Cargo [workspace] root + nested member crate + nested standalone tool
    let cargo_ws = TempDir::new("cargo_ws");
    cargo_ws.write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    cargo_ws.write("crates/core/Cargo.toml", "[package]\nname=\"core\"\n");
    cargo_ws.write("crates/core/src/lib.rs", "pub fn c() {}\n");
    cargo_ws.write("tools/extra/Cargo.toml", "[package]\nname=\"extra\"\n[workspace]\n");
    cargo_ws.write("tools/extra/src/main.rs", "fn main() {}\n");
    assert_eq!(find_project_root(&cargo_ws.path().join("crates/core/src/lib.rs")), cargo_ws.path());
    assert_eq!(find_project_root(&cargo_ws.path().join("tools/extra/src/main.rs")), cargo_ws.path());

    // 5. Explicit aice.config.json opt-out inside a .git monorepo STILL keeps highest precedence!
    let opt_out = git_mono.path().join("packages/disabled_sub");
    git_mono.write("packages/disabled_sub/aice.config.json", "{\"enabled\":false}\n");
    git_mono.write("packages/disabled_sub/src/index.ts", "export const n = 0;\n");
    assert_eq!(find_project_root(&opt_out.join("src/index.ts")), opt_out);

    // 6. Non-git repo: node_modules & tests/*/fixtures manifests never shadow enclosing package.json
    let js_repo = TempDir::new("js_nogit");
    js_repo.write("package.json", "{\"name\":\"root\"}\n");
    js_repo.write("node_modules/playwright/package.json", "{\"name\":\"pw\"}\n");
    js_repo.write("node_modules/playwright/index.js", "1;\n");
    js_repo.write("tests/e2e/fixtures/pkg/package.json", "{\"name\":\"fx\"}\n");
    js_repo.write("tests/e2e/fixtures/pkg/index.js", "1;\n");
    assert_eq!(find_project_root(&js_repo.path().join("node_modules/playwright/index.js")), js_repo.path());
    assert_eq!(find_project_root(&js_repo.path().join("tests/e2e/fixtures/pkg/index.js")), js_repo.path());

    // 7. Unmarked scratch dir with node_modules never returns a path inside /node_modules/
    let loose = TempDir::new("loose_nm");
    loose.write("node_modules/dep/index.js", "1;\n");
    let loose_root = find_project_root(&loose.path().join("node_modules/dep/index.js"));
    assert_eq!(loose_root, loose.path(), "must strip /node_modules/ fallback: {loose_root:?}");
    assert!(!loose_root.to_string_lossy().contains("node_modules"));

    // 8. Isolated subprocess with stray markers on $HOME: never resolves fallback project root to bare $HOME
    let fake_home = TempDir::new("fake_home");
    let home_tel = TempDir::new("fake_home_tel");
    fake_home.write(".git/HEAD", "ref: refs/heads/main\n");
    fake_home.write("package.json", "{\"name\":\"home-stray\"}\n");
    fake_home.write("src/note.rs", "pub fn home_sub() -> i32 { 1 }\n");
    fake_home.write("tests/t.rs", "pub fn t() {}\n");
    let out = run_cli(&["read", "note.rs"], &fake_home.path().join("src"), home_tel.path(), Some(fake_home.path()));
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let rows = read_jsonl(&home_tel.path().join("gains.jsonl"));
    assert_eq!(rows.len(), 1);
    let logged_root = rows[0]
        .as_object()
        .and_then(|o| o.get("projectRoot"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    assert_ne!(
        Path::new(logged_root),
        fake_home.path(),
        "must never resolve fallback project root to bare $HOME: logged_root={logged_root}"
    );
}
