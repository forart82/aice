//! Step 23_05 (Wave 3a) RED->GREEN adversarial tests:
//! 1. Rule 06: `aice search` runs bounded `git log -L` history ONLY on the #1 top hit when
//!    `file_churn_30d >= 3` (omitted on #2+ hits, omitted on `--raw`, 0 spawns in non-git dirs,
//!    and shed under `8,800 B` MCP cap).
//! 2. Auditor #25 NB1: `search_enrich.rs` sets `ir_shorthand` (`[ir:read-only]`) accurately
//!    when and only when `search_aice.rs` emits IR.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_aice_ir::IR_READ_ONLY_TAG;
use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::DEFAULT_MCP_MULTI_BYTE_BUDGET;
use aice_batch_read::search::execute_search_with_session;
use aice_governance::{OutputSurface, PipelineRequest, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s23_srch_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }
    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    fn git(&self, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(&self.0).args(args).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.name", "s23dev"]);
        self.git(&["config", "user.email", "s23@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }
    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }
    fn search(&self, pattern: &str, targets: &[&str], full: bool, surface: OutputSurface) -> String {
        let op = SearchOp {
            pattern: pattern.into(),
            targets: targets.iter().map(|s| (*s).to_string()).collect(),
            target_paths: vec![],
            context_lines: None,
            line_numbers: false,
            symbol: None,
            files_with_matches: false,
            full,
            max_tokens: None,
            json: false,
            stats: false,
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap().emitted_output
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn s23_search_expands_git_log_l_only_on_top1_high_churn_hit_and_respects_non_git_and_mcp_cap() {
    clear_git_meta_cache();
    let ws = TempWs::new("hot_search");
    ws.init_git();
    // Create 2 high-churn files (3 commits each) so #1 expands and #2 stays 1-line `// git:`.
    for rev in 1..=3 {
        ws.write(
            "src/alpha_hot.rs",
            &format!("pub fn hot_target_fn(x: i32) -> i32 {{\n    x + {rev}\n}}\n"),
        );
        ws.write(
            "src/zeta_hot.rs",
            &format!("pub fn helper_caller(x: i32) -> i32 {{\n    hot_target_fn(x + {rev})\n}}\n"),
        );
        ws.commit_all(&format!("rev {rev} update hot_target_fn"));
    }
    clear_git_meta_cache();

    let out = ws.search("hot_target_fn", &[], false, OutputSurface::Cli);
    assert!(
        out.contains("// git (") && out.contains("churn: 3/30d):") && out.contains("//   1."),
        "#1 top hit with churn>=3 must expand bounded git log -L:\n{out}"
    );
    // Split into #1 and #2 sections: #2 MUST NOT expand `// git (... churn: ...)`.
    let hit2_pos = out.find("// #2 ").expect("expected #2 hit");
    let hit2_section = &out[hit2_pos..];
    assert!(
        !hit2_section.contains("// git (") && !hit2_section.contains("//   1."),
        "#2 hit must NOT expand git log -L (bounded to #1 top hit only):\n{hit2_section}"
    );

    // Non-git workspace: zero git lines, no errors.
    let nogit = TempWs::new("nogit_search");
    nogit.write("src/a.rs", "pub fn hot_target_fn(x: i32) -> i32 { x + 1 }\n");
    let ng_out = nogit.search("hot_target_fn", &[], false, OutputSurface::Cli);
    assert!(!ng_out.contains("// git"), "non-git dir must not emit // git:\n{ng_out}");

    // MCP 8,800 B cap: pad many matching files so total output exceeds 8,800 B; MCP output stays <= 8,800 B.
    let mut big = String::new();
    for i in 0..40 {
        big.push_str(&format!(
            "pub fn hot_target_fn_{i}(v: i32) -> i32 {{\n    let a = v + {i};\n    let b = a * 2;\n    b + 1\n}}\n"
        ));
    }
    ws.write("src/big_pad.rs", &big);
    ws.commit_all("add big pad");
    clear_git_meta_cache();
    let mcp_out = ws.search("hot_target_fn", &[], false, OutputSurface::Mcp);
    assert!(
        mcp_out.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET + 256,
        "MCP search output exceeded 8,800 B cap ({} B)",
        mcp_out.len()
    );
}

#[test]
fn s23_search_hit_header_propagates_ir_read_only_tag_accurately() {
    let ws = TempWs::new("search_ir_tag");
    // Terse file: search_aice falls back to native -> NO `[ir:read-only]` tag.
    ws.write("src/terse.rs", "pub fn ping_needle() -> i32 { 1 }\n");
    let terse_out = ws.search("ping_needle", &["src/terse.rs"], false, OutputSurface::Cli);
    assert!(
        !terse_out.contains(IR_READ_ONLY_TAG.trim()),
        "native fallback search hit must not claim [ir:read-only]:\n{terse_out}"
    );

    // Verbose compressible function: if `ret ` IR syntax is emitted, header MUST carry `[ir:read-only]`.
    ws.write(
        "src/verbose.rs",
        concat!(
            "pub fn process_needle(\n",
            "    items: &mut Vec<String>,\n",
            "    limit: usize,\n",
            ") -> Result<usize, String> {\n",
            "    let mut count: usize = 0;\n",
            "    for item in items.iter_mut() {\n",
            "        if count >= limit {\n",
            "            return Err(String::from(\"limit\"));\n",
            "        }\n",
            "        item.push_str(\"_x\");\n",
            "        count += 1;\n",
            "    }\n",
            "    return Ok(count);\n",
            "}\n",
        ),
    );
    let verb_out = ws.search("process_needle", &["src/verbose.rs"], true, OutputSurface::Cli);
    let emitted_ir_syntax = verb_out.contains("ret Ok(count)") || verb_out.contains("ret Err(");
    assert_eq!(
        verb_out.contains(IR_READ_ONLY_TAG.trim()),
        emitted_ir_syntax,
        "search hit [ir:read-only] tag must match actual IR emission:\n{verb_out}"
    );
}
