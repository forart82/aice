//! Step 33_02: Red -> Green -> Refactor real-data & adversarial TDD suite
//! covering all 6 `aice-batch-read` fix clusters (zero mocked production logic):
//! 1. Multi-dir & mixed `file + dir/` read explosion + zero 0-line cap stubs
//! 2. Ranged `:outline` (`:Lstart-Lend:outline` & `:outline:Lstart-Lend`), explicit `:outline`
//!    anchor line tracking, `:outline` cap footer, standalone chunk sizing, & multi-slice continuation
//! 3. `aice search` proportional enrichment cap, XML/non-code shedding, & Rich->Compact downgrade
//! 4. Directory discovery footer removes hallucinated `--search <pat>` bait
//! 5. `--raw` respects `8,800 B` CLI agent cap (`--full` escape hatch) + small-file enrichment ceiling
//! 6. Missing explicit directory `Did you mean:` sibling suggestions (with security/noise negative gates)
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::{
    DEFAULT_CLI_AGENT_BYTE_BUDGET, DEFAULT_MCP_MULTI_BYTE_BUDGET, count_cl100k_exact,
    resolve_cli_agent_cap_for_test,
};
use aice_batch_read::discovery::format_find_pack;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::selector::{TargetSelector, parse_target_spec};
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s33_br_{tag}_{}_{id}", std::process::id()));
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

    fn git(&self, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(&self.0).args(args).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.name", "s33dev"]);
        self.git(&["config", "user.email", "s33@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }

    /// Authorizes base file path(s) cleanly so `aice-batch-read` can test `OutlineRange`
    /// selectors independently before `aice-governance` Child 33_01 is merged.
    fn read_with_base_auth(&self, base_targets: &[&str], op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let auth_op = read_op(base_targets);
        let gov = authorize(PipelineRequest::new(auth_op, self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }

    fn search(&self, op: SearchOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap()
    }

    fn find(&self, targets: &[&str], surface: OutputSurface, max_tokens: Option<usize>) -> BatchReadPack {
        let op = FindOp {
            pattern: None,
            targets: targets.iter().map(|s| (*s).to_string()).collect(),
            target_paths: Vec::new(),
            depth: None,
            dirs_only: false,
            search: None,
            full: false,
            max_tokens,
            json: false,
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        let opts = FindWalkOpts {
            explicit_targets: op.targets.clone(),
            walk_project_root_if_untargeted: op.targets.is_empty(),
            include_binary: false,
            measure_lines: true,
            ..FindWalkOpts::default()
        };
        let walk = walk_governed_with_opts(gov.state(), &opts).unwrap_or_default();
        format_find_pack(gov.state(), walk, &op)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: &[&str]) -> ReadOp {
    ReadOp {
        targets: targets.iter().map(|s| (*s).to_string()).collect(),
        target_paths: Vec::new(),
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: true,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn search_op(pattern: &str, targets: &[&str]) -> SearchOp {
    SearchOp {
        pattern: pattern.to_string(),
        targets: targets.iter().map(|s| (*s).to_string()).collect(),
        target_paths: Vec::new(),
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

fn has_zero_line_stub(bundle: &str) -> bool {
    let lines: Vec<&str> = bundle.lines().collect();
    for i in 0..lines.len() {
        if lines[i].starts_with("// file: ") {
            let mut j = i + 1;
            let mut saw_real_content = false;
            while j < lines.len() && !lines[j].starts_with("// file: ") && !lines[j].starts_with("// dir: ") {
                let t = lines[j].trim();
                if t.starts_with("// ... [capped at inline limit") {
                    if !saw_real_content {
                        return true;
                    }
                    break;
                }
                if !t.is_empty()
                    && !t.starts_with("// [compacted to :outline")
                    && !t.starts_with("// Auto-outlined ")
                    && !t.starts_with("// git")
                    && !t.starts_with("//   ")
                    && !t.starts_with("// uses:")
                    && !t.starts_with("// used-by:")
                    && !t.starts_with("// also-in")
                    && !t.starts_with("// idioms:")
                    && !t.starts_with("// imports (")
                    && !t.starts_with("// slice: L")
                    && !t.starts_with("// [L")
                {
                    saw_real_content = true;
                }
                j += 1;
            }
        }
    }
    false
}

fn parse_cap_ranges(footer: &str, rel_path: &str) -> Vec<(usize, usize, bool)> {
    let prefix = format!("{rel_path}:L");
    let mut out = Vec::new();
    let mut rest = footer;
    while let Some(pos) = rest.find(&prefix) {
        rest = &rest[pos + prefix.len()..];
        let s_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after_s = &rest[s_str.len()..];
        if let Some(after_dash) = after_s.strip_prefix("-L") {
            let e_str: String = after_dash.chars().take_while(|c| c.is_ascii_digit()).collect();
            let tail = &after_dash[e_str.len()..];
            let is_outline = tail.starts_with(":outline");
            if let (Ok(s), Ok(e)) = (s_str.parse::<usize>(), e_str.parse::<usize>()) {
                out.push((s, e, is_outline));
            }
            rest = tail;
        }
    }
    out
}

// ───────── Cluster 1: Multi-dir / Mixed `file + dir/` + Zero 0-line Cap Stubs ─────────

#[test]
fn s33_01_multi_dir_and_mixed_file_dir_no_stub_explosion() {
    let ws = TempWs::new("multi_dir");
    // Build 2 dirs x 20 Rust files (40 files total) + 1 explicit 320L target file.
    for d in ["crates/mod_alpha/src", "crates/mod_beta/src"] {
        for i in 0..20 {
            let mut src = format!("// module {d}/item_{i:02}.rs\n");
            for f in 0..10 {
                src.push_str(&format!(
                    "pub fn compute_{i:02}_{f:02}(val: i64) -> i64 {{\n    let step = val * {} + {f};\n    step.saturating_add({i})\n}}\n",
                    f + 2
                ));
            }
            ws.write(&format!("{d}/item_{i:02}.rs"), &src);
        }
    }
    let mut target_rs = String::new();
    for ln in 1..=320 {
        target_rs.push_str(&format!(
            "pub fn search_line_{ln:03}(x: usize) -> usize {{ x + {ln} }}\n"
        ));
    }
    ws.write("crates/core/src/search.rs", &target_rs);

    // 1. Multi-dir bare read MUST render compact directory listing (ZERO 0-line stubs, ZERO compaction!)
    let multi_dir = ws.read(
        read_op(&["crates/mod_alpha/src/", "crates/mod_beta/src/"]),
        OutputSurface::Cli,
    );
    assert_eq!(multi_dir.exit_code, 0, "stderr={}", multi_dir.stderr_output);
    assert!(multi_dir.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET);
    assert!(
        multi_dir.emitted_output.contains("item_00.rs")
            && multi_dir.emitted_output.contains("crates/mod_alpha/src/")
            && multi_dir.emitted_output.contains("crates/mod_beta/src/"),
        "multi-dir read missing compact dir listing:\n{}",
        multi_dir.emitted_output
    );
    assert!(
        !multi_dir.emitted_output.contains("[compacted to :outline"),
        "multi-dir read exploded into compacted file outlines:\n{}",
        multi_dir.emitted_output
    );
    assert!(
        !has_zero_line_stub(&multi_dir.emitted_output),
        "multi-dir read emitted 0-line stubs:\n{}",
        multi_dir.emitted_output
    );

    // 2. Mixed explicit slice + bare dir MUST preserve explicit slice verbatim (NEVER compacted)
    //    and render bare dir as compact listing!
    let mixed = ws.read(
        read_op(&["crates/core/src/search.rs:L180-L215", "crates/mod_beta/src/"]),
        OutputSurface::Cli,
    );
    assert_eq!(mixed.exit_code, 0, "stderr={}", mixed.stderr_output);
    assert!(mixed.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET);
    assert!(
        mixed.emitted_output.contains("search_line_180(")
            && mixed.emitted_output.contains("search_line_215("),
        "mixed read destroyed explicit :L180-L215 slice:\n{}",
        mixed.emitted_output
    );
    assert!(
        !mixed.emitted_output.contains("[compacted to :outline"),
        "mixed read compacted explicit slice or exploded dir:\n{}",
        mixed.emitted_output
    );
    assert!(
        mixed.emitted_output.contains("item_00.rs"),
        "mixed read missing compact dir listing:\n{}",
        mixed.emitted_output
    );
    assert!(
        !has_zero_line_stub(&mixed.emitted_output),
        "mixed read emitted 0-line stubs:\n{}",
        mixed.emitted_output
    );

    // 3. Explicit recursive glob STILL expands files, AND under 8.8KB inline cap emits ZERO 0-line stubs!
    let glob_pack = ws.read(read_op(&["crates/mod_alpha/src/**/*.rs"]), OutputSurface::Mcp);
    assert_eq!(glob_pack.exit_code, 0, "stderr={}", glob_pack.stderr_output);
    assert!(
        glob_pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "glob read spilled: {}B",
        glob_pack.emitted_output.len()
    );
    assert!(
        glob_pack.emitted_output.contains("// file: crates/mod_alpha/src/"),
        "explicit recursive glob failed to expand files:\n{}",
        glob_pack.emitted_output
    );
    assert!(
        !has_zero_line_stub(&glob_pack.emitted_output),
        "explicit recursive glob emitted 0-line stubs under inline cap:\n{}",
        glob_pack.emitted_output
    );

    // 4. Negative control: `--full` on small dir still expands file contents
    ws.write("tiny/a.rs", "pub fn tiny_alpha() -> i32 { 42 }\n");
    let mut full_dir = read_op(&["tiny/"]);
    full_dir.full = true;
    let full_pack = ws.read(full_dir, OutputSurface::Cli);
    assert!(
        full_pack.emitted_output.contains("tiny_alpha()"),
        "--full on bare dir lost contents:\n{}",
        full_pack.emitted_output
    );
}

// ───────── Cluster 2: Ranged Outline, Explicit `:outline` Line Tracking, & Chunk Sizing ─────────

#[test]
fn s33_02_ranged_outline_explicit_outline_cursor_and_standalone_chunk_sizing() {
    // 1. Selector parser unit + hostile negative gates
    assert_eq!(
        parse_target_spec("orchestrator.rs:L1343-L4279:outline").selectors,
        vec![TargetSelector::OutlineRange { start: 1343, end: 4279 }]
    );
    assert_eq!(
        parse_target_spec("orchestrator.rs:outline:L1343-L4279").selectors,
        vec![TargetSelector::OutlineRange { start: 1343, end: 4279 }]
    );
    assert_eq!(
        parse_target_spec("orchestrator.rs:L50-L10:outline").selectors,
        vec![TargetSelector::InvertedLineRange { start: 50, end: 10 }]
    );
    assert_eq!(
        parse_target_spec("orchestrator.rs:L0-L10:outline").selectors,
        vec![TargetSelector::InvertedLineRange { start: 0, end: 10 }]
    );
    assert!(
        !matches!(
            parse_target_spec("orchestrator.rs:L10:outline").selectors.first(),
            Some(TargetSelector::OutlineRange { .. })
        ),
        "single-line :L10:outline must not parse as OutlineRange (parity with governance)"
    );
    assert!(
        !matches!(
            parse_target_spec("orchestrator.rs:L10-L20:outline:extra").selectors.first(),
            Some(TargetSelector::OutlineRange { .. })
        ),
        "3-colon chained selector must not parse as OutlineRange"
    );

    // 2. Giant 4,200L Rust file: explicit `:outline` caps <= 8.8KB with authentic line anchors
    //    AND emits `:outline` on `next:` / `parallel:` chunks (NEVER bogus L2-L3!)
    let ws = TempWs::new("ranged_outline");
    let mut big = String::new();
    for i in 1..=260 {
        big.push_str(&format!(
            "pub fn orchestrate_pipeline_stage_{i:03}(\n\
             \x20   workspace_root: &str,\n\
             \x20   artifact_bundle_id: u64,\n\
             \x20   retry_budget_ms: u32,\n\
             ) -> Result<usize, String> {{\n\
             \x20   let acc = workspace_root.len() + (artifact_bundle_id as usize) + (retry_budget_ms as usize) + {i};\n\
             \x20   let h1 = acc.wrapping_mul(31);\n\
             \x20   let h2 = h1 ^ 0x55aa;\n\
             \x20   let h3 = h2.saturating_add({i} * 7);\n\
             \x20   let h4 = h3.saturating_sub(3);\n\
             \x20   let h5 = h4 + 11;\n\
             \x20   let h6 = h5 + 13;\n\
             \x20   let h7 = h6 + 17;\n\
             \x20   let h8 = h7 + 19;\n\
             \x20   Ok(h8)\n\
             }}\n\n"
        ));
    }
    let total_lines = big.lines().count();
    assert!(total_lines >= 4_000, "lines={total_lines}");
    ws.write("src/orchestrator.rs", &big);

    let ol = ws.read(read_op(&["src/orchestrator.rs:outline"]), OutputSurface::Mcp);
    assert_eq!(ol.exit_code, 0, "stderr={}", ol.stderr_output);
    assert!(ol.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", ol.emitted_output.len());
    let footer = ol
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("expected capped outline footer:\n{}", ol.emitted_output));
    let ranges = parse_cap_ranges(footer, "src/orchestrator.rs");
    assert!(!ranges.is_empty(), "missing ranges in outline footer: {footer}");
    // Must track real disk line numbers (>> 200, NOT bogus +1 line counts like L2-L3!)
    assert!(
        ranges[0].0 > 200,
        "explicit :outline tracked bogus line numbers instead of # [Lstart-Lend]: {ranges:?}\n{footer}"
    );
    for &(s, e, is_ol) in &ranges {
        assert!(is_ol, "capped :outline continuation dropped `:outline` suffix: {footer}");
        assert!(s <= e && e <= total_lines, "invalid outline range L{s}-L{e} (total={total_lines})");

        // Following each emitted `:L<s>-L<e>:outline` cursor succeeds <= 8.8KB with ZERO cascading cap!
        let sel = format!("src/orchestrator.rs:L{s}-L{e}:outline");
        let cont = ws.read_with_base_auth(&["src/orchestrator.rs"], read_op(&[&sel]), OutputSurface::Mcp);
        assert_eq!(cont.exit_code, 0, "stderr={}", cont.stderr_output);
        assert!(
            cont.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
            "ranged outline chunk {sel} spilled: {}B",
            cont.emitted_output.len()
        );
        assert!(
            !cont.emitted_output.contains("capped at inline limit"),
            "ranged outline chunk {sel} cascaded cap:\n{}",
            cont.emitted_output
        );
        assert!(
            cont.emitted_output.contains("orchestrate_pipeline_stage_"),
            "ranged outline chunk {sel} missing symbols:\n{}",
            cont.emitted_output
        );
    }

    // Both selector orders (`:outline:Lstart-Lend`) produce matching ranged outline,
    // and an empty range cleanly emits an empty-range notice (never whole-file dump!).
    let rev_sel = format!("src/orchestrator.rs:outline:L{}-L{}", ranges[0].0, ranges[0].1);
    let rev_pack = ws.read_with_base_auth(&["src/orchestrator.rs"], read_op(&[&rev_sel]), OutputSurface::Mcp);
    assert_eq!(rev_pack.exit_code, 0);
    assert!(rev_pack.emitted_output.contains("orchestrate_pipeline_stage_"));

    let empty_sel = format!("src/orchestrator.rs:L{}-L{}:outline", total_lines + 50, total_lines + 100);
    let empty_pack = ws.read_with_base_auth(&["src/orchestrator.rs"], read_op(&[&empty_sel]), OutputSurface::Mcp);
    assert_eq!(empty_pack.exit_code, 0);
    assert!(
        !empty_pack.emitted_output.contains("orchestrate_pipeline_stage_001"),
        "empty outline range leaked unrelated symbols:\n{}",
        empty_pack.emitted_output
    );

    // Hostile nested container (`impl GiantEngine` L1-L3600 with 200 methods):
    // capped `:outline` cursor MUST advance to next omitted method (NEVER jump past L3600!)
    let mut nested = String::from("pub struct GiantEngine;\nimpl GiantEngine {\n");
    for m in 1..=200 {
        nested.push_str(&format!(
            "    pub fn engine_method_{m:03}(&self, input_value: usize, multiplier: usize) -> usize {{\n\
             \x20       let a = input_value.wrapping_add({m});\n\
             \x20       let b = a.wrapping_mul(multiplier + 1);\n\
             \x20       let c = b ^ 0x1234;\n\
             \x20       let d = c.saturating_add(7);\n\
             \x20       let e = d.saturating_sub(2);\n\
             \x20       let f = e + {m};\n\
             \x20       let g = f + 3;\n\
             \x20       let h = g + 5;\n\
             \x20       let i = h + 9;\n\
             \x20       let j = i + 11;\n\
             \x20       let k = j + 13;\n\
             \x20       let l = k + 17;\n\
             \x20       let n = l + 19;\n\
             \x20       let o = n + 23;\n\
             \x20       o + 1\n\
             \x20   }}\n"
        ));
    }
    nested.push_str("}\n");
    let nested_lines = nested.lines().count();
    ws.write("src/giant_engine.rs", &nested);
    let nested_ol = ws.read(read_op(&["src/giant_engine.rs:outline"]), OutputSurface::Mcp);
    assert_eq!(nested_ol.exit_code, 0);
    assert!(nested_ol.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let nested_footer = nested_ol
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("expected capped nested outline:\n{}", nested_ol.emitted_output));
    let nested_ranges = parse_cap_ranges(nested_footer, "src/giant_engine.rs");
    assert!(!nested_ranges.is_empty(), "nested_footer={nested_footer}");
    assert!(
        nested_ranges[0].2 && nested_ranges[0].0 < nested_lines && nested_ranges[0].0 > 100,
        "nested impl outline jumped past container or tracked bogus line: {nested_ranges:?}\n{nested_footer}"
    );
    let nested_next = format!(
        "src/giant_engine.rs:L{}-L{}:outline",
        nested_ranges[0].0, nested_ranges[0].1
    );
    let nested_cont = ws.read_with_base_auth(
        &["src/giant_engine.rs"],
        read_op(&[&nested_next]),
        OutputSurface::Mcp,
    );
    assert!(
        nested_cont.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET
            && !nested_cont.emitted_output.contains("capped at inline limit")
            && nested_cont.emitted_output.contains("engine_method_"),
        "nested impl ranged outline failed:\n{}",
        nested_cont.emitted_output
    );

    // 3. Multi-file batch continuation chunk sizing uses standalone 8,800 B (NOT tiny 2.9KB per-slot quota!)
    let make_mod = |tag: &str| {
        let mut s = String::new();
        for ln in 1..=260 {
            s.push_str(&format!(
                "pub fn {tag}_line_{ln:03}(a: usize) -> usize {{ a.wrapping_add({ln}) }} // payload_padding_for_density\n"
            ));
        }
        s
    };
    ws.write("src/m1.rs", &make_mod("m1"));
    ws.write("src/m2.rs", &make_mod("m2"));
    ws.write("src/m3.rs", &make_mod("m3"));
    let batch3 = ws.read(
        read_op(&["src/m1.rs:L1-L260", "src/m2.rs:L1-L260", "src/m3.rs:L1-L260"]),
        OutputSurface::Mcp,
    );
    assert_eq!(batch3.exit_code, 0);
    assert!(batch3.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let m1_footer = batch3
        .emitted_output
        .lines()
        .find(|l| l.contains("next: src/m1.rs:L"))
        .unwrap_or_else(|| panic!("missing m1 continuation footer:\n{}", batch3.emitted_output));
    let m1_ranges = parse_cap_ranges(m1_footer, "src/m1.rs");
    assert!(!m1_ranges.is_empty(), "m1_footer={m1_footer}");
    // Each line is ~103 B -> 8,800 B holds ~80 lines, whereas divided 2.9 KB quota only holds ~25 lines!
    let first_span = m1_ranges[0].1.saturating_sub(m1_ranges[0].0) + 1;
    assert!(
        first_span >= 55,
        "multi-file continuation chunk was a tiny divided-quota sliver ({first_span}L): {m1_footer}"
    );
    let follow = ws.read(
        read_op(&[&format!("src/m1.rs:L{}-L{}", m1_ranges[0].0, m1_ranges[0].1)]),
        OutputSurface::Mcp,
    );
    assert!(
        follow.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET
            && !follow.emitted_output.contains("capped at inline limit"),
        "standalone continuation chunk spilled/cascaded ({}B):\n{}",
        follow.emitted_output.len(),
        follow.emitted_output
    );

    // 4. Merged multi-slice headers (`SPEC.md:L20-L114` + `SPEC.md:L705-L756`) plan across both slices cleanly!
    let mut spec = String::new();
    for ln in 1..=780 {
        spec.push_str(&format!(
            "SPEC-L{ln:03} | Normative invariant {ln}: deterministic ledger checkpointing, \
             zero-spill byte enforcement, authentic cursor pagination, and cryptographic replay digest verification.\n"
        ));
    }
    ws.write("SPEC.md", &spec);
    let multi_slice = ws.read(
        read_op(&["SPEC.md:L20-L114", "SPEC.md:L705-L756"]),
        OutputSurface::Mcp,
    );
    assert_eq!(multi_slice.exit_code, 0);
    assert!(multi_slice.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let spec_footer = multi_slice
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("expected cap footer on merged multi-slice:\n{}", multi_slice.emitted_output));
    let spec_ranges = parse_cap_ranges(spec_footer, "SPEC.md");
    assert!(
        spec_ranges.iter().any(|&(s, e, _)| s >= 705 && e <= 756),
        "merged multi-slice continuation stalled before L705-L756 slice: {spec_ranges:?}\n{spec_footer}"
    );
    assert!(
        !spec_ranges.iter().any(|&(s, e, _)| s < 115 && e > 114),
        "merged multi-slice continuation bridged across disjoint gap L114..L705: {spec_ranges:?}"
    );
}

// ───────── Cluster 3: `aice search` Proportional Enrichment Cap & Rich->Compact Downgrade ─────────

#[test]
fn s33_03_search_enrichment_proportional_cap_xml_and_rich_to_compact_downgrade() {
    clear_git_meta_cache();
    let ws = TempWs::new("search_bloat");
    ws.init_git();

    // 1. XML data files (mirrors `Lost_Idler` 450 XML bloat) with 3-commit git churn
    for rev in 1..=3 {
        for i in 0..4 {
            ws.write(
                &format!("res/values/strings_module_{i:02}.xml"),
                &format!(
                    "<resources>\n\
                     \x20 <string name=\"hero_skill_{i}_a\">Cast flame bolt rank {rev}</string>\n\
                     \x20 <string name=\"hero_skill_{i}_b\">Passive mana regen tier {rev}</string>\n\
                     \x20 <string name=\"hero_skill_{i}_c\">Bonus gold multiplier {i}</string>\n\
                     </resources>\n"
                ),
            );
        }
        ws.commit_all(&format!("xml strings update revision {rev} with long commit message for git noise"));
    }
    clear_git_meta_cache();

    let xml_res = ws.search(search_op("hero_skill", &["res/values/"]), OutputSurface::Cli);
    assert_eq!(xml_res.exit_code, 0);
    assert!(
        !xml_res.emitted_output.contains("// git"),
        "XML search bloated with // git:\n{}",
        xml_res.emitted_output
    );
    let xml_a1 = count_cl100k_exact(&xml_res.emitted_output);
    let xml_rg = count_cl100k_exact(&xml_res.raw_baseline);
    assert!(
        xml_a1 <= (xml_rg * 3) / 2 + 20,
        "XML search bloated over rg baseline: a1={xml_a1} vs rg={xml_rg}\n{}",
        xml_res.emitted_output
    );

    // 2. Multi-pattern regex alternation on high-churn code files with many callers/deps
    ws.write("src/shared/defs.ts", "export const BASE_RATE = 1;\nexport const MAX_STACK = 9;\n");
    for rev in 1..=4 {
        for i in 0..4 {
            ws.write(
                &format!("src/systems/combat_engine_{i:02}.ts"),
                &format!(
                    "import {{ BASE_RATE, MAX_STACK }} from '../shared/defs';\n\
                     export class CombatEngine{i:02} {{\n\
                     \x20 public alpha_state = BASE_RATE + {rev};\n\
                     \x20 public beta_state = MAX_STACK + {i};\n\
                     \x20 public gamma_state = {i} * {rev};\n\
                     \x20 public step() {{ return this.alpha_state + this.beta_state + this.gamma_state; }}\n\
                     }}\n"
                ),
            );
            for c in 0..5 {
                ws.write(
                    &format!("src/callers/caller_{i:02}_{c:02}.ts"),
                    &format!(
                        "import {{ CombatEngine{i:02} }} from '../systems/combat_engine_{i:02}';\n\
                         export const run_{i}_{c} = () => new CombatEngine{i:02}().step();\n"
                    ),
                );
            }
        }
        ws.commit_all(&format!("combat tuning iteration {rev} balancing alpha beta gamma states across shards"));
    }
    clear_git_meta_cache();

    let alt_res = ws.search(
        search_op("alpha_state|beta_state|gamma_state", &["src/systems/"]),
        OutputSurface::Cli,
    );
    assert_eq!(alt_res.exit_code, 0);
    let alt_a1 = count_cl100k_exact(&alt_res.emitted_output);
    let alt_rg = count_cl100k_exact(&alt_res.raw_baseline);
    assert!(
        alt_a1 <= alt_rg * 2,
        "multi-pattern regex search bloated >2x over rg baseline: a1={alt_a1} vs rg={alt_rg}\n{}",
        alt_res.emitted_output
    );
    assert!(
        !alt_res.emitted_output.contains("// git ("),
        "multi-pattern regex search expanded 5-commit git history:\n{}",
        alt_res.emitted_output
    );

    // 3. Rich-to-Compact downgrade when 4 files x 18 matches + enrichment would bloat >2x
    for i in 0..4 {
        let mut dense = format!(
            "import {{ BASE_RATE }} from '../shared/defs';\nexport function runDense{i:02}() {{\n"
        );
        for m in 0..18 {
            dense.push_str(&format!(
                "  const metric_{m:02} = compute_dense_metric_token(BASE_RATE + {m});\n"
            ));
        }
        dense.push_str("  return metric_00;\n}\n");
        ws.write(&format!("src/dense/mod_{i:02}.ts"), &dense);
    }
    ws.commit_all("add dense search fixture v1");
    ws.write("src/dense/mod_00.ts", &fs::read_to_string(ws.0.join("src/dense/mod_00.ts")).unwrap().replace("BASE_RATE + 0", "BASE_RATE + 100"));
    ws.commit_all("add dense search fixture v2");
    ws.write("src/dense/mod_00.ts", &fs::read_to_string(ws.0.join("src/dense/mod_00.ts")).unwrap().replace("BASE_RATE + 100", "BASE_RATE + 200"));
    ws.commit_all("add dense search fixture v3");
    clear_git_meta_cache();

    let dense_res = ws.search(
        search_op("compute_dense_metric_token", &["src/dense/"]),
        OutputSurface::Mcp,
    );
    assert_eq!(dense_res.exit_code, 0);
    assert!(dense_res.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let d_a1 = count_cl100k_exact(&dense_res.emitted_output);
    let d_rg = count_cl100k_exact(&dense_res.raw_baseline);
    assert!(
        d_a1 <= d_rg * 2,
        "Rich search on dense matches bloated >2x over rg: a1={d_a1} vs rg={d_rg}\n{}",
        dense_res.emitted_output
    );
}

// ───────── Cluster 4: Directory Footer Removes `--search <pat>` Bait ─────────

#[test]
fn s33_04_discovery_footer_omits_hallucinated_search_flag_bait() {
    let ws = TempWs::new("dir_footer");
    for d in 0..16 {
        for f in 0..20 {
            ws.write(
                &format!("crates/pkg_{d:02}/src/component_{f:02}.rs"),
                "pub fn ok() -> usize { 1 }\n",
            );
        }
    }
    let pack = ws.find(&["."], OutputSurface::Cli, Some(500));
    assert_eq!(pack.exit_code, 0);
    assert!(
        pack.emitted_output.contains("use aice find <subdir> or aice search <pat> <dir>"),
        "CLI discovery footer missing corrected search hint:\n{}",
        pack.emitted_output
    );
    assert!(
        !pack.emitted_output.contains("--search <pat>"),
        "CLI discovery footer still baits hallucinated --search flag:\n{}",
        pack.emitted_output
    );
}

// ───────── Cluster 5: `--raw` Respects `8,800 B` CLI Agent Cap + Small-File Enrichment Ceiling ─────────

#[test]
fn s33_05_raw_respects_cli_agent_cap_and_small_file_enrichment_ceiling() {
    clear_git_meta_cache();
    // 1. Unit matrix: `--raw` without `--full` MUST cap in CLI agent/non-TTY mode; `--raw --full` stays uncapped!
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, true, false, false, 1, true, true, false),
        Some(DEFAULT_CLI_AGENT_BYTE_BUDGET)
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, true, false, false, 1, true, false, false),
        Some(DEFAULT_CLI_AGENT_BYTE_BUDGET)
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, true, true, false, false, 1, true, true, false),
        None
    );

    let ws = TempWs::new("raw_and_barrel");
    ws.init_git();

    // 2. Real >12 KB file read with `--raw` (without `--full`) caps <= 8,800 B; `--raw --full` stays uncapped!
    let mut big_md = String::from("# Big Spec\n");
    for i in 2..=95 {
        big_md.push_str(&format!(
            "LINE-{i:03}: deterministic raw payload content exceeding 8800 bytes total across ninety five structured rows for CLI agent spill verification.\n"
        ));
    }
    assert!(big_md.len() > 10_000, "len={}", big_md.len());
    ws.write("docs/big.md", &big_md);

    let mut raw_only = read_op(&["docs/big.md:L1-L95"]);
    raw_only.raw = true;
    let raw_capped = ws.read(raw_only, OutputSurface::Cli);
    assert_eq!(raw_capped.exit_code, 0);
    assert!(
        raw_capped.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "`--raw` bypassed 8,800 B CLI agent cap: {}B",
        raw_capped.emitted_output.len()
    );

    let mut raw_full = read_op(&["docs/big.md:L1-L95"]);
    raw_full.raw = true;
    raw_full.full = true;
    let raw_uncapped = ws.read(raw_full, OutputSurface::Cli);
    assert!(
        raw_uncapped.emitted_output.len() > DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "`--raw --full` escape hatch should remain uncapped: {}B",
        raw_uncapped.emitted_output.len()
    );

    // Search `--raw` also respects 8,800 B CLI agent cap unless `--full`!
    let mut raw_search = read_op(&["docs/big.md"]);
    raw_search.search = Some("deterministic raw payload".into());
    raw_search.raw = true;
    let raw_s_pack = ws.read(raw_search, OutputSurface::Cli);
    assert_eq!(raw_s_pack.exit_code, 0);
    assert!(
        raw_s_pack.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "`read --search --raw` bypassed 8,800 B CLI agent cap: {}B",
        raw_s_pack.emitted_output.len()
    );

    // 3. Small barrel file (`crates/apb-browser/src/lib.rs`, 22L / ~750B) with many workspace uses/callers + 2 commits:
    //    MUST stay <= +45 tokens over native AND STILL preserve `// git:` (Step 32 C1 control)!
    let barrel_v1 = "\
pub mod auth_session;\n\
pub mod cookie_jar;\n\
pub mod dom_driver;\n\
pub mod download_guard;\n\
pub mod navigation;\n\
pub mod page_pool;\n\
pub mod profile_lock;\n\
pub mod screenshot;\n\
pub mod selector_wait;\n\
pub mod upload_bridge;\n\
\n\
pub use auth_session::BrowserAuthSession;\n\
pub use cookie_jar::CookieJar;\n\
pub use dom_driver::DomDriver;\n\
pub use navigation::Navigator;\n\
pub use page_pool::PagePool;\n\
pub use profile_lock::ProfileLock;\n\
pub use screenshot::ScreenshotCapture;\n\
pub use selector_wait::SelectorWaiter;\n\
pub use upload_bridge::UploadBridge;\n\
\n\
pub fn default_headless_flag() -> bool { true }\n";
    let barrel_v2 = barrel_v1.replace("true }", "false }");
    ws.write("crates/apb-browser/src/lib.rs", barrel_v1);
    for m in [
        "auth_session", "cookie_jar", "dom_driver", "download_guard", "navigation",
        "page_pool", "profile_lock", "screenshot", "selector_wait", "upload_bridge",
    ] {
        ws.write(&format!("crates/apb-browser/src/{m}.rs"), &format!("pub struct Placeholder_{m};\n"));
    }
    for c in 0..8 {
        ws.write(
            &format!("crates/apb-consumer-{c:02}/src/runner_service_handler_{c:02}.rs"),
            "use apb_browser::default_headless_flag;\npub fn run() -> bool { default_headless_flag() }\n",
        );
    }
    ws.write("src/c1_control.rs", "pub fn calc(v: i64) -> i64 { v + 1 }\n");
    ws.commit_all("seed browser barrel and consumers with a long descriptive commit message");
    ws.write("crates/apb-browser/src/lib.rs", &barrel_v2);
    ws.write("src/c1_control.rs", "pub fn calc(v: i64) -> i64 { v + 2 }\n");
    ws.commit_all("update default headless flag and control file with another long message");
    clear_git_meta_cache();

    let barrel_pack = ws.read(read_op(&["crates/apb-browser/src/lib.rs"]), OutputSurface::Cli);
    assert_eq!(barrel_pack.exit_code, 0);
    let b_a1 = count_cl100k_exact(&barrel_pack.emitted_output);
    let b_n1 = count_cl100k_exact(&barrel_v2);
    let b_overhead = b_a1.saturating_sub(b_n1);
    assert!(
        b_overhead <= 45,
        "small barrel file overhead bloated: a1={b_a1} vs n1={b_n1} (+{b_overhead}t)\n{}",
        barrel_pack.emitted_output
    );
    assert!(
        barrel_pack.emitted_output.contains("// git:"),
        "2-commit Rust barrel file lost // git: (Step 32 C1 control):\n{}",
        barrel_pack.emitted_output
    );
    for line in barrel_pack.emitted_output.lines() {
        if line.starts_with("// uses:") || line.starts_with("// used-by:") {
            assert!(
                line.chars().count() <= 180,
                "relations line exceeded 180 chars ({}): {line}",
                line.chars().count()
            );
        }
    }

    // Step 32 C1 negative control: tiny 2-commit `.rs` file MUST still emit `// git:`!
    let ctrl = ws.read(read_op(&["src/c1_control.rs"]), OutputSurface::Cli);
    assert!(ctrl.emitted_output.contains("// git:"), "C1 control lost // git::\n{}", ctrl.emitted_output);

    // Non-barrel ~850t verbatim file with heavy workspace callers/siblings stays <= 50t overhead!
    let mut router_src = String::from("use crate::c1_control::calc;\n");
    for i in 0..28 {
        router_src.push_str(&format!(
            "pub fn dispatch_route_{i:02}(req_id: i64, shard: i64) -> i64 {{\n\
             \x20   let base = calc(req_id + {i});\n\
             \x20   base.saturating_mul(shard + 1)\n\
             }}\n"
        ));
    }
    ws.write("tools/aice-monitor/src/router.rs", &router_src);
    for c in 0..6 {
        ws.write(
            &format!("tools/aice-monitor/src/endpoints/endpoint_handler_long_name_{c:02}.rs"),
            "use crate::router::dispatch_route_00;\npub fn hit() -> i64 { dispatch_route_00(1, 2) }\n",
        );
    }
    ws.commit_all("seed router and endpoint handlers");
    let router_v2 = router_src.replace("shard + 1", "shard + 2");
    ws.write("tools/aice-monitor/src/router.rs", &router_v2);
    ws.commit_all("tune router shard offset with a very long descriptive commit message");
    clear_git_meta_cache();

    let r_pack = ws.read(read_op(&["tools/aice-monitor/src/router.rs"]), OutputSurface::Cli);
    assert_eq!(r_pack.exit_code, 0);
    let r_a1 = count_cl100k_exact(&r_pack.emitted_output);
    let r_n1 = count_cl100k_exact(&router_v2);
    let r_over = r_a1.saturating_sub(r_n1);
    assert!(
        r_over <= 50.max(r_n1 / 20),
        "non-barrel router.rs bloated over telemetry threshold: a1={r_a1} vs n1={r_n1} (+{r_over}t)\n{}",
        r_pack.emitted_output
    );
}

// ───────── Cluster 6: Missing Explicit Directory `Did you mean:` Sibling Suggestions ─────────

#[test]
fn s33_06_missing_explicit_dir_suggests_closest_siblings() {
    let ws = TempWs::new("missing_dir_suggest");
    ws.write("crates/apb-l10n-media/src/lib.rs", "pub fn locale() -> &'static str { \"en\" }\n");
    ws.write("crates/apb-browser/src/lib.rs", "pub fn browse() {}\n");
    ws.write("crates/apb-google-api/src/lib.rs", "pub fn upload() {}\n");
    ws.write("crates/apb-store/src/lib.rs", "pub fn save() {}\n");
    ws.write("src/main.rs", "fn main() {}\n");

    // 1. Missing explicit dir in `files_only` read (mirrors `aice_read(path:"crates/apb-l10n", glob:"**/*")`)
    let mut files_op = read_op(&["crates/apb-l10n"]);
    files_op.files_only = true;
    files_op.search = Some("**/*".into());
    let miss_files = ws.read(files_op, OutputSurface::Mcp);
    assert_eq!(miss_files.exit_code, 1);
    assert!(
        miss_files.stderr_output.contains("Target path does not exist: crates/apb-l10n"),
        "stderr={}",
        miss_files.stderr_output
    );
    assert!(
        miss_files.stderr_output.contains("Did you mean:")
            && miss_files.stderr_output.contains("crates/apb-l10n-media"),
        "missing Did you mean sibling suggestion for crates/apb-l10n:\n{}",
        miss_files.stderr_output
    );

    // 2. Missing explicit dir in `search` (`crates/apb-media` -> `crates/apb-l10n-media`)
    let miss_search = ws.search(search_op("locale", &["crates/apb-media"]), OutputSurface::Cli);
    assert_eq!(miss_search.exit_code, 1);
    assert!(
        miss_search.stderr_output.contains("Did you mean:")
            && miss_search.stderr_output.contains("crates/apb-l10n-media"),
        "search missing Did you mean for crates/apb-media:\n{}",
        miss_search.stderr_output
    );

    // 3. Missing explicit dir in `find` (`crates/apb-l10n/`)
    let miss_find = ws.find(&["crates/apb-l10n/"], OutputSurface::Cli, None);
    assert_eq!(miss_find.exit_code, 1);
    assert!(
        miss_find.stderr_output.contains("Did you mean:")
            && miss_find.stderr_output.contains("crates/apb-l10n-media"),
        "find missing Did you mean for crates/apb-l10n/:\n{}",
        miss_find.stderr_output
    );

    // 4. Hostile negative gate: completely unrelated missing dir MUST NOT leak unrelated siblings!
    let miss_junk = ws.search(search_op("locale", &["zzzz_nonexistent_999"]), OutputSurface::Cli);
    assert_eq!(miss_junk.exit_code, 1);
    assert!(miss_junk.stderr_output.contains("Target path does not exist"));
    assert!(
        !miss_junk.stderr_output.contains("Did you mean:"),
        "unrelated missing path leaked noise into Did you mean:\n{}",
        miss_junk.stderr_output
    );

    // 5. Hostile nested nonexistent parent fails cleanly without panicking or leaking noise,
    //    and a missing file with matching extension (.kt) does NOT match unrelated siblings by extension!
    ws.write("pkg/ScaffoldContractTest.kt", "class ScaffoldContractTest {}\n");
    let miss_ext = ws.search(search_op("class", &["pkg/DoesNotExist.kt"]), OutputSurface::Cli);
    assert_eq!(miss_ext.exit_code, 1);
    assert!(
        !miss_ext.stderr_output.contains("ScaffoldContractTest.kt"),
        "extension-only match leaked unrelated sibling:\n{}",
        miss_ext.stderr_output
    );
    let miss_nested = ws.search(search_op("locale", &["crates/nonexistent_parent/child"]), OutputSurface::Cli);
    assert_eq!(miss_nested.exit_code, 1);
    assert!(miss_nested.stderr_output.contains("Target path does not exist"));
}

// ───────── Rework Regression Gates (Board #20 P1 Bugs 1-4 + Omitted Order) ─────────

#[test]
fn s33_07_rework_dir_isolation_cap_hint_dir_selectors_and_outline_range_rn() {
    let ws = TempWs::new("rework_p1_bugs");
    ws.write("dirA/a1.rs", "pub fn alpha_one() -> i32 { 1 }\n");
    ws.write("dirA/a2.rs", "pub fn alpha_two() -> i32 { 2 }\n");
    ws.write("dirB/b1.rs", "pub fn beta_one() -> i32 { 10 }\n");
    ws.write("dirB/b2.rs", "pub fn beta_two() -> i32 { 20 }\n");
    ws.write("src/core.rs", "pub fn core_root() -> i32 { 42 }\npub fn core_tail() -> i32 { 99 }\n");

    // 1. Bug #1: Multi-dir + file MUST NOT leak cross-target entries across `// dir:` sections.
    let mix = ws.read(read_op(&["dirA/", "dirB/", "src/core.rs:L1-L1"]), OutputSurface::Cli);
    assert_eq!(mix.exit_code, 0, "stderr={}", mix.stderr_output);
    let out = &mix.emitted_output;
    let slice_section = |hdr: &str| -> &str {
        let start = out.find(hdr).unwrap_or_else(|| panic!("missing {hdr}:\n{out}"));
        let rest = &out[start + hdr.len()..];
        let next = rest
            .find("\n// dir: ")
            .into_iter()
            .chain(rest.find("\n// file: "))
            .min()
            .unwrap_or(rest.len());
        &out[start..start + hdr.len() + next]
    };
    assert!(out.contains("// file: src/core.rs"), "missing core.rs header:\n{out}");
    let sec_a = slice_section("// dir: dirA/");
    let sec_b = slice_section("// dir: dirB/");
    assert!(sec_a.contains("a1.rs") && sec_a.contains("a2.rs"), "dirA missing own files:\n{sec_a}");
    assert!(
        !sec_a.contains("dirB") && !sec_a.contains("b1.rs") && !sec_a.contains("core.rs"),
        "dirA leaked cross-target files:\n{sec_a}"
    );
    assert!(sec_b.contains("b1.rs") && sec_b.contains("b2.rs"), "dirB missing own files:\n{sec_b}");
    assert!(
        !sec_b.contains("dirA") && !sec_b.contains("a1.rs") && !sec_b.contains("core.rs"),
        "dirB leaked cross-target files:\n{sec_b}"
    );
    assert_eq!(out.matches("a1.rs").count(), 1, "a1.rs duplicated:\n{out}");
    assert_eq!(out.matches("b1.rs").count(), 1, "b1.rs duplicated:\n{out}");

    // 2. Bug #3: `dirA/:files dirB/:L1-L5` MUST reject `:L1-L5` (rc=1), NEVER silently swallow it;
    //    and `dirA/:files dirB/:outline` MUST list dirA/ AND outline ONLY dirB/'s symbols.
    let bad_sel = ws.read(read_op(&["dirA/:files", "dirB/:L1-L5"]), OutputSurface::Cli);
    assert_eq!(bad_sel.exit_code, 1, "expected rc=1, stdout={}", bad_sel.emitted_output);
    assert!(
        bad_sel.stderr_output.contains("Cannot apply selector ':L1-L5' to directory 'dirB/'"),
        "missing dir selector error:\n{}",
        bad_sel.stderr_output
    );
    assert!(bad_sel.emitted_output.is_empty(), "failed dir selector must not emit stdout");

    let bad_sym = ws.read(read_op(&["dirA/:files", "dirB/:bogus"]), OutputSurface::Cli);
    assert_eq!(bad_sym.exit_code, 1, "expected rc=1 for dirB/:bogus");
    assert!(bad_sym.stderr_output.contains("Cannot apply selector ':bogus' to directory 'dirB/'"));

    let mixed_ol = ws.read(read_op(&["dirA/:files", "dirB/:outline"]), OutputSurface::Cli);
    assert_eq!(mixed_ol.exit_code, 0, "stderr={}", mixed_ol.stderr_output);
    assert!(mixed_ol.emitted_output.contains("// dir: dirA/"), "missing dirA listing:\n{}", mixed_ol.emitted_output);
    assert!(mixed_ol.emitted_output.contains("beta_one") && mixed_ol.emitted_output.contains("beta_two"), "dirB/:outline was swallowed:\n{}", mixed_ol.emitted_output);
    assert!(!mixed_ol.emitted_output.contains("// file: dirA/"), "dirB/:outline leaked dirA files:\n{}", mixed_ol.emitted_output);

    // 3. Bug #2: Capped `// dir:` slot MUST NEVER emit `:Lx-Ly` cursors (CLI & MCP),
    //    MUST emit valid discovery narrow hints, and `delivered_body_for_truncated_read` skips `// dir: `.
    let big_ws = TempWs::new("rework_big_dir_cap");
    for d in 0..24 {
        for f in 0..18 {
            big_ws.write(
                &format!("big_dir/sub_module_{d:02}/component_file_{f:02}.rs"),
                &format!("pub fn f_{d}_{f}() -> i32 {{ {} }}\n", d * 100 + f),
            );
        }
    }
    let mut main_src = String::new();
    for i in 0..70 {
        main_src.push_str(&format!(
            "pub fn main_worker_{i:02}(v: i64) -> i64 {{ v.wrapping_add({i}) }} // keep_explicit_slice_bytes_{i:02}\n"
        ));
    }
    big_ws.write("src/main.rs", &main_src);

    let cli_cap = big_ws.read(read_op(&["big_dir/", "src/main.rs:L1-L70"]), OutputSurface::Cli);
    assert_eq!(cli_cap.exit_code, 0, "stderr={}", cli_cap.stderr_output);
    assert!(cli_cap.emitted_output.len() <= 8_800, "CLI exceeded 8800B: {}", cli_cap.emitted_output.len());
    assert!(
        !cli_cap.emitted_output.contains("big_dir:L"),
        "CLI emitted self-poisoning :Lx-Ly cursor on dir slot:\n{}",
        cli_cap.emitted_output
    );
    assert!(
        cli_cap.emitted_output.contains("aice find big_dir/<subdir>")
            && cli_cap.emitted_output.contains("aice search <pat> big_dir/"),
        "CLI capped dir slot missing valid narrow hint:\n{}",
        cli_cap.emitted_output
    );
    let rn = cli_cap
        .realistic_native_payload
        .as_deref()
        .expect("capped mixed dir+file bundle MUST populate realistic_native_payload");
    assert!(!rn.contains("// dir: big_dir/"), "delivered rn leaked `// dir:` header:\n{rn}");
    assert!(!rn.contains("[capped at inline limit"), "delivered rn leaked cap footer:\n{rn}");

    let mcp_cap = big_ws.read(read_op(&["big_dir/", "src/main.rs:L1-L70"]), OutputSurface::Mcp);
    assert_eq!(mcp_cap.exit_code, 0, "stderr={}", mcp_cap.stderr_output);
    assert!(mcp_cap.emitted_output.len() <= 8_800, "MCP exceeded 8800B: {}", mcp_cap.emitted_output.len());
    assert!(
        !mcp_cap.emitted_output.contains("big_dir:L"),
        "MCP emitted self-poisoning :Lx-Ly cursor on dir slot:\n{}",
        mcp_cap.emitted_output
    );
    assert!(
        mcp_cap
            .emitted_output
            .contains("[capped at inline limit; narrow with path:\"big_dir/<subdir>/\" or glob:\"*.ext\"]"),
        "MCP capped dir slot missing valid narrow hint:\n{}",
        mcp_cap.emitted_output
    );

    // 4. Bug #4: Producer-truth `rn` on `OutlineRange` (direct selector AND `--outline` flag)
    //    MUST bill only `slice_lines(src, start, end)`, NEVER the entire file on every chunk.
    let mut huge = String::new();
    for i in 0..40 {
        huge.push_str(&format!("pub fn stage_{i:02}(input: i64) -> i64 {{\n"));
        for k in 0..27 {
            huge.push_str(&format!("    let acc_{k} = input.wrapping_mul({} + {k});\n", i + 1));
        }
        huge.push_str("    acc_26.wrapping_add(1)\n}\n");
    }
    ws.write("src/huge_mod.rs", &huge);
    let full_tok = count_cl100k_exact(&huge);
    let total_l = huge.lines().count();
    let ranges = [(1, 300), (301, 600), (601, 900), (901, total_l)];
    let mut sum_rn_tok = 0usize;
    for (s, e) in ranges {
        let target = format!("src/huge_mod.rs:L{s}-L{e}:outline");
        let p = ws.read_with_base_auth(&["src/huge_mod.rs"], read_op(&[&target]), OutputSurface::Cli);
        assert_eq!(p.exit_code, 0, "stderr={}", p.stderr_output);
        let rn = p.realistic_native_payload.as_deref().unwrap_or_else(|| {
            panic!("OutlineRange {target} MUST set realistic_native_payload (not fall back to full file)")
        });
        let rn_tok = count_cl100k_exact(rn);
        assert!(
            rn_tok * 100 <= full_tok * 35,
            "OutlineRange {target} inflated rn={rn_tok}t vs full_tok={full_tok}t"
        );
        sum_rn_tok += rn_tok;
    }
    assert!(
        sum_rn_tok <= full_tok + 20,
        "4 disjoint OutlineRange chunks inflated sum(rn)={sum_rn_tok}t vs full_tok={full_tok}t"
    );

    let mut flag_ol = read_op(&["src/huge_mod.rs:L1-L300"]);
    flag_ol.outline = true;
    let p_flag = ws.read(flag_ol, OutputSurface::Cli);
    assert_eq!(p_flag.exit_code, 0, "stderr={}", p_flag.stderr_output);
    let rn_flag = p_flag.realistic_native_payload.as_deref().unwrap_or_else(|| {
        panic!("--outline with LineRange MUST set realistic_native_payload to ranged slice")
    });
    let rn_flag_tok = count_cl100k_exact(rn_flag);
    assert!(
        rn_flag_tok * 100 <= full_tok * 35,
        "--outline src/huge_mod.rs:L1-L300 inflated rn={rn_flag_tok}t vs full_tok={full_tok}t"
    );

    // 5. Minor polish: omitted inline footer lists omitted files in natural target order.
    let ord_ws = TempWs::new("rework_omitted_order");
    let big_body = (0..12)
        .map(|i| format!("row_{i:02}: {}", "x".repeat(240)))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut targets = Vec::new();
    for i in 0..45 {
        let p = format!("docs/z_{i:02}.txt");
        ord_ws.write(&p, &big_body);
        targets.push(p);
    }
    let refs: Vec<&str> = targets.iter().map(String::as_str).collect();
    let mut tight_op = read_op(&refs);
    tight_op.raw = true;
    let ord_pack = ord_ws.read(tight_op, OutputSurface::Mcp);
    assert_eq!(ord_pack.exit_code, 0);
    let omit_line = ord_pack
        .emitted_output
        .lines()
        .find(|l| l.contains("omitted (inline limit):"))
        .unwrap_or_else(|| panic!("expected omitted (inline limit) footer:\n{}", ord_pack.emitted_output));
    let mut prev_pos: Option<usize> = None;
    let mut found = 0usize;
    for t in &targets {
        if let Some(pos) = omit_line.find(t.as_str()) {
            if let Some(pp) = prev_pos {
                assert!(pos > pp, "omitted files out of natural order in: {omit_line}");
            }
            prev_pos = Some(pos);
            found += 1;
        }
    }
    assert!(found >= 2, "expected >=2 named omitted files in footer: {omit_line}");
}
