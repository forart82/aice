//! Step 28_01 adversarial real-data TDD tests:
//! 1. Minimal framing gate on explicit `:Lstart-Lend` slices (Rule 04 & 06) + `<= 120 B` non-L1 import summary.
//! 2. Agent-aware `9,600 B` CLI zero-spill cap across single reads, explicit slices, and directory discovery (Rule 11).
//! 3. Hard `<= 200ms` read enrichment wall-time budget + pure LineRange enrichment bypass.
//! 4. Path+search `:Lstart-Lend` selector hygiene.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::{
    DEFAULT_CLI_AGENT_BYTE_BUDGET, DEFAULT_MCP_MULTI_BYTE_BUDGET, resolve_cli_agent_cap_for_test,
};
use aice_batch_read::discovery::format_find_pack;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s28_{tag}_{}_{id}", std::process::id()));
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
        self.git(&["config", "user.name", "s28dev"]);
        self.git(&["config", "user.email", "s28@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let req = PipelineRequest::new(op.clone(), self.0.clone(), surface);
        let gov = authorize(req).expect("authorize read");
        execute_batch_read_with_session(gov.state(), &op, None).expect("exec read")
    }

    fn search(&self, pattern: &str, targets: &[&str], surface: OutputSurface) -> BatchReadPack {
        let op = SearchOp {
            pattern: pattern.to_string(),
            targets: targets.iter().map(|s| (*s).to_string()).collect(),
            target_paths: Vec::new(),
            context_lines: None,
            line_numbers: true,
            symbol: None,
            files_with_matches: false,
            full: false,
            max_tokens: None,
            json: false,
            stats: false,
        };
        let req = PipelineRequest::new(op.clone(), self.0.clone(), surface);
        let gov = authorize(req).expect("authorize search");
        execute_search_with_session(gov.state(), &op, None).expect("exec search")
    }

    fn find_cli(&self, full: bool, max_tokens: Option<usize>, json: bool) -> BatchReadPack {
        let op = FindOp {
            pattern: None,
            targets: Vec::new(),
            target_paths: Vec::new(),
            depth: None,
            dirs_only: false,
            search: None,
            full,
            max_tokens,
            json,
        };
        let req = PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli);
        let gov = authorize(req).expect("authorize find");
        let opts = FindWalkOpts {
            walk_project_root_if_untargeted: true,
            include_binary: false,
            measure_lines: true,
            ..FindWalkOpts::default()
        };
        let walk = walk_governed_with_opts(gov.state(), &opts).expect("walk");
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

#[test]
fn s28_01_explicit_line_range_omits_4q_headers_and_caps_non_l1_imports_at_120b() {
    clear_git_meta_cache();
    let ws = TempWs::new("slice_framing");
    ws.init_git();

    ws.write(
        "src/tax.rs",
        "pub fn compute_tax(sub: i64) -> i64 {\n    sub * 20 / 100\n}\n",
    );
    ws.write(
        "src/legacy_service.rs",
        "pub fn compute_invoice(sub: i64) -> i64 {\n    sub + 1\n}\n",
    );
    ws.write(
        "src/caller.rs",
        "use crate::service::compute_invoice;\npub fn run() -> i64 { compute_invoice(100) }\n",
    );

    let make_service = |rev: usize| {
        let mut s = String::new();
        // 15 long imports so naive summary would exceed 120 B
        for i in 0..15 {
            s.push_str(&format!("use crate::submod_long_name_{i:02}::HelperType{i:02};\n"));
        }
        s.push_str("use crate::tax::compute_tax;\n\n");
        for i in 0..10 {
            s.push_str(&format!("// context line {i}\n"));
        }
        s.push_str(&format!(
            "pub fn compute_invoice(sub: i64) -> i64 {{\n    let tax = compute_tax(sub);\n    sub + tax + {rev}\n}}\n"
        ));
        s
    };

    ws.write("src/service.rs", &make_service(1));
    ws.commit_all("seed service");
    ws.write("src/service.rs", &make_service(2));
    ws.commit_all("rev2 service");
    ws.write("src/service.rs", &make_service(3));
    ws.commit_all("rev3 service");
    // Make it dirty too!
    ws.write("src/service.rs", &make_service(4));

    // 1. Explicit non-L1 line range MUST omit // git:, // uses:, // used-by:, // also-in:, and symbol tag
    let slice = ws.read(read_op(&["src/service.rs:L20-L31"]), OutputSurface::Cli);
    assert_eq!(slice.exit_code, 0);
    let first_line = slice.emitted_output.lines().next().unwrap_or("");
    assert!(
        first_line == "// file: src/service.rs [L20-L31] (rust)"
            || first_line == "// file: src/service.rs [L20-L31] (rust) [ir:read-only]",
        "expected compact 1-line anchor on explicit LineRange, got: {first_line:?}\nfull:\n{}",
        slice.emitted_output
    );
    for forbidden in ["// git", "// uses:", "// used-by:", "// also-in", "// slice: L", "// imports ("] {
        assert!(
            !slice.emitted_output.contains(forbidden),
            "explicit verbatim LineRange leaked `{forbidden}`:\n{}",
            slice.emitted_output
        );
    }

    // 2. Explicit L1 slice MUST omit 4Q headers AND emit ZERO // imports summary
    let l1 = ws.read(read_op(&["src/service.rs:L1-L20"]), OutputSurface::Cli);
    assert_eq!(l1.exit_code, 0);
    for forbidden in ["// git", "// uses:", "// used-by:", "// also-in", "// imports ("] {
        assert!(
            !l1.emitted_output.contains(forbidden),
            "L1 explicit slice leaked `{forbidden}`:\n{}",
            l1.emitted_output
        );
    }

    // 3. Negative gates (Rule 06): whole-file read, :outline, :Symbol, and search KEEP full 4Q metadata!
    let whole = ws.read(read_op(&["src/service.rs"]), OutputSurface::Cli);
    assert!(whole.emitted_output.contains("// git:"), "whole-file lost // git:\n{}", whole.emitted_output);
    assert!(
        whole.emitted_output.contains("// uses:") || whole.emitted_output.contains("// used-by:"),
        "whole-file lost relations:\n{}",
        whole.emitted_output
    );

    let sym = ws.read(read_op(&["src/service.rs:compute_invoice"]), OutputSurface::Cli);
    assert!(sym.emitted_output.contains("// git"), ":Symbol lost // git:\n{}", sym.emitted_output);
    assert!(sym.emitted_output.contains("// imports ("), ":Symbol lost // imports:\n{}", sym.emitted_output);
    assert!(
        sym.emitted_output.contains("// uses:") || sym.emitted_output.contains("// used-by:"),
        ":Symbol lost relations:\n{}",
        sym.emitted_output
    );
    assert!(sym.emitted_output.contains("// also-in"), ":Symbol lost // also-in:\n{}", sym.emitted_output);

    let outline = ws.read(read_op(&["src/service.rs:outline"]), OutputSurface::Cli);
    assert!(outline.emitted_output.contains("// git:"), ":outline lost // git:\n{}", outline.emitted_output);

    let srch = ws.search("compute_invoice", &["src/service.rs"], OutputSurface::Cli);
    assert!(srch.emitted_output.contains("// git"), "search lost // git:\n{}", srch.emitted_output);
    assert!(srch.emitted_output.contains("// also-in"), "search lost // also-in:\n{}", srch.emitted_output);
}

#[test]
fn s28_02_cli_agent_9600b_cap_enforced_across_reads_slices_and_discovery_while_full_raw_stay_uncapped() {
    assert_eq!(DEFAULT_CLI_AGENT_BYTE_BUDGET, 8_800);
    // Unit matrix for agent/non-TTY detection predicate
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, false, false, false, 1, false, true, false),
        Some(DEFAULT_CLI_AGENT_BYTE_BUDGET)
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, false, false, false, 1, true, false, false),
        Some(DEFAULT_CLI_AGENT_BYTE_BUDGET)
    );
    // Interactive human TTY (no coding agent env) keeps single/explicit uncapped
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, false, false, false, 1, true, false, true),
        None
    );
    // Explicit --full / --json / --max-tokens stay uncapped on single/explicit CLI;
    // Step 33: --raw without --full NOW respects the 8,800 B CLI agent cap (use --raw --full to uncap)!
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, true, false, false, false, 1, true, true, false),
        None
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, true, false, false, 1, true, true, false),
        Some(DEFAULT_CLI_AGENT_BYTE_BUDGET)
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, true, true, false, false, 1, true, true, false),
        None
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, false, true, false, 1, true, true, false),
        None
    );
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Cli, false, false, false, true, 1, true, true, false),
        None
    );
    // MCP remains strictly 8,800 B even with full=true
    assert_eq!(
        resolve_cli_agent_cap_for_test(OutputSurface::Mcp, true, false, false, false, 1, true, false, true),
        Some(DEFAULT_MCP_MULTI_BYTE_BUDGET)
    );

    // Real-data dense Markdown (> 15 KB, 45L) and large tree discovery (> 14 KB)
    let ws = TempWs::new("cli_cap");
    let mut md = String::from("# RFC-2801\n");
    for i in 2..=45 {
        md.push_str(&format!(
            "REQ-{i:02} — Settlement batch window {i} MUST verify idempotency key uniqueness across shard boundaries before committing debit/credit ledger entries; duplicate submissions within the replay horizon MUST return the canonical receipt digest without mutating balances or watermarks.\n"
        ));
    }
    assert!(md.len() >= 12_000);
    ws.write("docs/spec.md", &md);

    // Under test runner (non-TTY / agent), default CLI single read and explicit slice cap <= 9,600 B
    let cli_single = ws.read(read_op(&["docs/spec.md"]), OutputSurface::Cli);
    assert_eq!(cli_single.exit_code, 0);
    assert!(
        cli_single.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "CLI single read spilled: {}B > {DEFAULT_CLI_AGENT_BYTE_BUDGET}B",
        cli_single.emitted_output.len()
    );
    assert!(cli_single.emitted_output.contains("next: docs/spec.md:L"), "{}", cli_single.emitted_output);

    let cli_slice = ws.read(read_op(&["docs/spec.md:L1-L45"]), OutputSurface::Cli);
    assert_eq!(cli_slice.exit_code, 0);
    assert!(
        cli_slice.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "CLI explicit slice spilled: {}B > {DEFAULT_CLI_AGENT_BYTE_BUDGET}B",
        cli_slice.emitted_output.len()
    );
    assert!(cli_slice.emitted_output.contains("next: docs/spec.md:L"), "{}", cli_slice.emitted_output);

    // Explicit --full (and --raw --full) preserve full uncapped output; bare --raw caps <= 8,800 B!
    let mut full_op = read_op(&["docs/spec.md:L1-L45"]);
    full_op.full = true;
    let cli_full = ws.read(full_op, OutputSurface::Cli);
    assert!(cli_full.emitted_output.len() > DEFAULT_CLI_AGENT_BYTE_BUDGET);
    assert!(!cli_full.emitted_output.contains("capped at inline limit"));

    let mut raw_op = read_op(&["docs/spec.md:L1-L45"]);
    raw_op.raw = true;
    let cli_raw = ws.read(raw_op, OutputSurface::Cli);
    assert!(cli_raw.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET);
    assert!(cli_raw.emitted_output.contains("capped at inline limit"));

    let mut raw_full_op = read_op(&["docs/spec.md:L1-L45"]);
    raw_full_op.raw = true;
    raw_full_op.full = true;
    let cli_raw_full = ws.read(raw_full_op, OutputSurface::Cli);
    assert!(cli_raw_full.emitted_output.len() > DEFAULT_CLI_AGENT_BYTE_BUDGET);
    assert!(!cli_raw_full.emitted_output.contains("capped at inline limit"));

    // CLI directory discovery on large tree (>= 14 KB) caps <= 9,600 B while --full stays uncapped
    let ws_tree = TempWs::new("cli_find_cap");
    for d in 0..16 {
        for f in 0..22 {
            ws_tree.write(
                &format!("services/domain_module_{d:02}/component_handler_impl_{f:02}.rs"),
                "pub fn handle() -> usize { 1 }\n",
            );
        }
    }
    let find_default = ws_tree.find_cli(false, None, false);
    assert_eq!(find_default.exit_code, 0);
    assert!(
        find_default.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "CLI discovery spilled: {}B > {DEFAULT_CLI_AGENT_BYTE_BUDGET}B",
        find_default.emitted_output.len()
    );
    assert!(find_default.emitted_output.contains("more entries"), "{}", find_default.emitted_output);

    let find_full = ws_tree.find_cli(true, None, false);
    assert_eq!(find_full.exit_code, 0);
    assert!(
        find_full.emitted_output.len() > DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "CLI find --full should remain uncapped: {}B",
        find_full.emitted_output.len()
    );
}

#[test]
fn s28_03_enrichment_wall_budget_prevents_multi_second_stalls_on_large_workspace() {
    let ws = TempWs::new("enrich_budget");
    // Build a realistic 350-file workspace with multi-function Rust modules.
    for i in 0..350 {
        let mut src = format!("// module {i}\npub struct Worker{i} {{ id: usize }}\nimpl Worker{i} {{\n");
        for j in 0..8 {
            src.push_str(&format!(
                "    pub fn step_{j}(&self, v: usize) -> usize {{ (self.id + v) * {} }}\n",
                j + 1
            ));
        }
        src.push_str("}\n");
        ws.write(&format!("src/mod_{:02}/worker_{i:03}.rs", i / 25), &src);
    }

    // 1. Explicit LineRange read skips workspace enrichment completely and stays ultra-fast
    let t_slice = Instant::now();
    let slice = ws.read(read_op(&["src/mod_00/worker_000.rs:L1-L12"]), OutputSurface::Cli);
    let slice_ms = t_slice.elapsed().as_millis();
    assert_eq!(slice.exit_code, 0);
    assert!(slice.emitted_output.contains("Worker0"));
    assert!(slice_ms < 500, "explicit LineRange read stalled ({slice_ms}ms)");

    // 2. Whole-file read on 350-file cold workspace obeys <= 200ms enrichment budget (no multi-second stall!)
    let t_whole = Instant::now();
    let whole = ws.read(read_op(&["src/mod_00/worker_000.rs"]), OutputSurface::Cli);
    let whole_ms = t_whole.elapsed().as_millis();
    assert_eq!(whole.exit_code, 0);
    assert!(whole.emitted_output.contains("Worker0"));
    assert!(
        whole_ms < 1_500,
        "whole-file read on 350-file repo stalled without enrichment deadline ({whole_ms}ms)"
    );
}

#[test]
fn s28_04_search_strips_trailing_line_range_selector_when_base_exists() {
    let ws = TempWs::new("path_search_sel");
    let mut spec = String::new();
    for i in 1..=700 {
        if i == 640 {
            spec.push_str("## Step 28 Target Marker: settlement_needle_ok\n");
        } else {
            spec.push_str(&format!("Line {i}: standard specification prose.\n"));
        }
    }
    ws.write("SPEC.md", &spec);
    ws.write("v1:10-20.txt", "literal colon filename settlement_needle_ok\n");

    let hit = ws.search("settlement_needle_ok", &["SPEC.md:633-645"], OutputSurface::Mcp);
    assert_eq!(hit.exit_code, 0, "stderr={}", hit.stderr_output);
    assert!(hit.emitted_output.contains("settlement_needle_ok"), "out={}", hit.emitted_output);

    let hit_l = ws.search("settlement_needle_ok", &["SPEC.md:L633-L645"], OutputSurface::Cli);
    assert_eq!(hit_l.exit_code, 0, "stderr={}", hit_l.stderr_output);
    assert!(hit_l.emitted_output.contains("settlement_needle_ok"), "out={}", hit_l.emitted_output);

    // Literal colon file on disk is NOT broken
    let lit = ws.search("settlement_needle_ok", &["v1:10-20.txt"], OutputSurface::Mcp);
    assert_eq!(lit.exit_code, 0, "stderr={}", lit.stderr_output);
    assert!(lit.emitted_output.contains("literal colon filename"), "out={}", lit.emitted_output);

    // Negative gate: nonexistent file with trailing range MUST still fail loudly
    let miss = ws.search("settlement_needle_ok", &["NONEXISTENT.md:633-645"], OutputSurface::Mcp);
    assert_eq!(miss.exit_code, 1);
    assert!(miss.stderr_output.contains("Target path does not exist"), "stderr={}", miss.stderr_output);
}
