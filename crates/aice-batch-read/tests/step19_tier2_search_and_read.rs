use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_read::budget::DEFAULT_MCP_MULTI_BYTE_BUDGET;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_s19_br_{tag}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn search(&self, op: SearchOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap()
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base_search(pattern: &str, targets: Vec<&str>) -> SearchOp {
    SearchOp {
        pattern: pattern.into(),
        targets: targets.into_iter().map(String::from).collect(),
        target_paths: vec![],
        context_lines: None,
        line_numbers: false,
        symbol: None,
        files_with_matches: false,
        full: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn base_read(targets: Vec<&str>, ir: bool) -> ReadOp {
    ReadOp {
        targets: targets.into_iter().map(String::from).collect(),
        target_paths: vec![],
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: false,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

#[test]
fn density_adaptive_search_switches_cleanly_across_1_5_and_6_20_and_gt_20_tiers() {
    // Tier 1: 3 matching files -> rich AST enclosing symbol header + snippet context
    let ws3 = TempWs::new("density_3");
    for i in 1..=3 {
        ws3.write(
            &format!("src/mod_{i}.rs"),
            &format!("pub fn handle_order_{i}(x: i32) -> i32 {{\n    let token_marker = x + {i};\n    token_marker\n}}\n"),
        );
    }
    let r3 = ws3.search(base_search("token_marker", vec![]), OutputSurface::Cli);
    assert_eq!(r3.exit_code, 0);
    assert_eq!(r3.multi_files.len(), 3);
    assert!(r3.emitted_output.contains("fn handle_order_1"), "tier 1-5 must include enclosing AST symbol:\n{}", r3.emitted_output);
    assert!(!r3.emitted_output.contains("showing ranked file list"), "tier 1-5 must not drop to file list:\n{}", r3.emitted_output);

    // Tier 2: 10 matching files -> compact ranked snippets with line numbers
    let ws10 = TempWs::new("density_10");
    for i in 1..=10 {
        ws10.write(
            &format!("src/svc_{i:02}.rs"),
            &format!("pub fn run_{i}(v: i32) -> i32 {{\n    let dense_needle = v + {i};\n    dense_needle\n}}\n"),
        );
    }
    let r10 = ws10.search(base_search("dense_needle", vec![]), OutputSurface::Mcp);
    assert_eq!(r10.exit_code, 0);
    assert_eq!(r10.multi_files.len(), 10);
    assert!(r10.emitted_output.contains("L2:"), "tier 6-20 must include line numbers:\n{}", r10.emitted_output);
    assert!(r10.emitted_output.contains("dense_needle"), "tier 6-20 must include snippet:\n{}", r10.emitted_output);
    assert!(
        r10.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "tier 6-20 exceeded 8.8KB cap: {} bytes",
        r10.emitted_output.len()
    );

    // Tier 3: 25 matching files -> automatic budgeted file list + hit counts + header note
    let ws25 = TempWs::new("density_25");
    for i in 1..=25 {
        let extra = if i % 5 == 0 { "\n    let b = broad_needle + 1;" } else { "" };
        ws25.write(
            &format!("src/pkg_{i:02}.rs"),
            &format!("pub fn f_{i}() -> i32 {{\n    let broad_needle = {i};{extra}\n    broad_needle\n}}\n"),
        );
    }
    let r25 = ws25.search(base_search("broad_needle", vec![]), OutputSurface::Cli);
    assert_eq!(r25.exit_code, 0);
    assert!(
        r25.emitted_output.contains("25 matching files") && r25.emitted_output.contains("hit"),
        "tier >20 must emit auto-selection header + hit counts:\n{}",
        r25.emitted_output
    );
    assert!(r25.emitted_output.contains("2 hits") || r25.emitted_output.contains("3 hits"), "expected multi-hit count:\n{}", r25.emitted_output);
    assert!(
        r25.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "tier >20 exceeded 8.8KB cap: {} bytes",
        r25.emitted_output.len()
    );

    // Explicit context_lines override on 25 files stays in snippet mode instead of auto file list
    let mut ov = base_search("broad_needle", vec![]);
    ov.context_lines = Some(1);
    let r25_ctx = ws25.search(ov, OutputSurface::Cli);
    assert!(!r25_ctx.emitted_output.contains("showing ranked file list"), "explicit -C override must not force file list:\n{}", r25_ctx.emitted_output);

    // Adversarial stress: 180 matching files with long paths must stay strictly <= 8.8KB
    let ws_big = TempWs::new("density_180");
    for i in 1..=180 {
        ws_big.write(
            &format!("packages/enterprise_domain_module_{i:03}/src/handlers/service_impl_{i:03}.rs"),
            &format!("pub fn exec_{i}() {{ let mega_hit = {i}; }}\n"),
        );
    }
    let r_big = ws_big.search(base_search("mega_hit", vec![]), OutputSurface::Mcp);
    assert_eq!(r_big.exit_code, 0);
    assert!(
        r_big.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "180-file adaptive summary exceeded 8.8KB cap: {} bytes",
        r_big.emitted_output.len()
    );
    assert!(r_big.emitted_output.contains("180 matching files"), "{}", r_big.emitted_output);
}

#[test]
fn smart_case_and_unclosed_slash_safe_literal_fallback() {
    let ws = TempWs::new("smart_case");
    ws.write(
        "src/tax.rs",
        concat!(
            "pub fn calcTax(v: i32) -> i32 { v }\n",
            "pub fn CALCTAX(v: i32) -> i32 { v }\n",
            "pub fn calctax(v: i32) -> i32 { v }\n",
            "pub const TAX_RATE: i32 = 5;\n",
            "pub const BAD_ROUTE: &str = \"/unclosed[\";\n",
            "pub const BAD_PAREN: &str = \"/unclosed(\";\n",
        ),
    );

    // All-lowercase query -> case-insensitive (matches all 3 variants)
    let low = ws.search(base_search("calctax", vec!["src/tax.rs"]), OutputSurface::Cli);
    assert_eq!(low.exit_code, 0);
    assert!(low.emitted_output.contains("calcTax") && low.emitted_output.contains("CALCTAX") && low.emitted_output.contains("calctax"), "smart-case lowercase failed:\n{}", low.emitted_output);

    // Query with uppercase char -> case-sensitive (matches ONLY calcTax)
    let mixed = ws.search(base_search("calcTax", vec!["src/tax.rs"]), OutputSurface::Cli);
    assert_eq!(mixed.exit_code, 0);
    assert!(mixed.emitted_output.contains("calcTax"), "{}", mixed.emitted_output);
    assert!(!mixed.emitted_output.contains("CALCTAX"), "uppercase query must be case-sensitive:\n{}", mixed.emitted_output);

    // Lowercase regex with uppercase shorthand \S remains case-insensitive
    let sh = ws.search(base_search(r"tax\Srate", vec!["src/tax.rs"]), OutputSurface::Cli);
    assert_eq!(sh.exit_code, 0);
    assert!(sh.emitted_output.contains("TAX_RATE"), "shorthand \\S must not break smart-case:\n{}", sh.emitted_output);

    // Unclosed leading '/' with regex metachars safely falls back to literal match
    for raw in ["/unclosed[", "/unclosed("] {
        let res = ws.search(base_search(raw, vec!["src/tax.rs"]), OutputSurface::Cli);
        assert_eq!(res.exit_code, 0, "unclosed '{raw}' must fall back to literal, stderr={}", res.stderr_output);
        assert!(res.emitted_output.contains(raw), "expected literal match for '{raw}':\n{}", res.emitted_output);
        assert!(res.stderr_output.contains("literal"), "expected literal fallback hint: {}", res.stderr_output);
    }

    // Negative gate: closed malformed slash regex STILL fails closed
    for bad in ["/[unclosed/", "//", "/(?=look)/"] {
        let res = ws.search(base_search(bad, vec!["src/tax.rs"]), OutputSurface::Cli);
        assert_eq!(res.exit_code, 1, "closed malformed slash regex '{bad}' must still fail");
        assert!(res.stderr_output.contains("Invalid regex"), "stderr={}", res.stderr_output);
    }
}

#[test]
fn escape_hatch_line_range_and_symbol_never_auto_outline_even_on_large_or_vue_files() {
    let ws = TempWs::new("escape_hatch");

    // 1. >300L Rust file (Step 22_01): bare read auto-outlines, but :L1-L25 and :target_fn ALWAYS return exact lines
    let mut rs = String::new();
    for i in 1..=55 {
        rs.push_str(&format!(
            "pub fn helper_{i}(x: i32) -> i32 {{\n    let a = x + {i};\n    let b = a * 2;\n    b - 1\n}}\n\n"
        ));
    }
    rs.push_str("pub fn target_fn(v: i32) -> i32 {\n    let exact_body_token = v + 777;\n    exact_body_token\n}\n");
    ws.write("src/big.rs", &rs);

    let bare = ws.read(base_read(vec!["src/big.rs"], false), OutputSurface::Cli);
    assert_eq!(bare.exit_code, 0);
    assert!(bare.emitted_output.contains("Auto-outlined"), "bare >300L file should auto-outline:\n{}", bare.emitted_output);

    for surface in [OutputSurface::Cli, OutputSurface::Mcp] {
        let lr = ws.read(base_read(vec!["src/big.rs:L1-L25"], false), surface);
        assert_eq!(lr.exit_code, 0);
        assert!(!lr.emitted_output.contains("Auto-outlined"), "L1-L25 must never auto-outline:\n{}", lr.emitted_output);
        assert!(!lr.emitted_output.contains("compacted to :outline"), "L1-L25 must never compact to outline:\n{}", lr.emitted_output);
        assert!(lr.emitted_output.contains("let a = x + 1;") && lr.emitted_output.contains("helper_4"), "L1-L25 missing exact lines:\n{}", lr.emitted_output);

        let sym = ws.read(base_read(vec!["src/big.rs:target_fn"], false), surface);
        assert_eq!(sym.exit_code, 0);
        assert!(!sym.emitted_output.contains("Auto-outlined"), "symbol read must never auto-outline");
        assert!(sym.emitted_output.contains("exact_body_token"), "symbol read missing exact body:\n{}", sym.emitted_output);
    }

    // 2. >120L unparsed .vue file: :L10-L30 returns exact verbatim lines on both CLI and MCP (even with ir=true)
    let mut vue = String::from("<template>\n  <div class=\"root\">\n");
    for i in 3..=150 {
        vue.push_str(&format!("    <p>VueRow_{i}</p>\n"));
    }
    vue.push_str("  </div>\n</template>\n");
    ws.write("src/App.vue", &vue);

    for (surface, ir) in [(OutputSurface::Cli, true), (OutputSurface::Mcp, true), (OutputSurface::Mcp, false)] {
        let v_lr = ws.read(base_read(vec!["src/App.vue:L10-L30"], ir), surface);
        assert_eq!(v_lr.exit_code, 0, "vue L10-L30 failed: {}", v_lr.stderr_output);
        assert!(v_lr.emitted_output.contains("VueRow_10") && v_lr.emitted_output.contains("VueRow_30"), "vue exact lines missing:\n{}", v_lr.emitted_output);
        assert!(!v_lr.emitted_output.contains("VueRow_31"), "vue slice leaked past L30:\n{}", v_lr.emitted_output);
    }
}
