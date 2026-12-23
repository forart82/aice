use std::fs;
use std::path::PathBuf;

use aice_batch_read::budget::DEFAULT_MCP_MULTI_BYTE_BUDGET;
use aice_batch_read::execute_batch_read;
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, authorize};

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aice_c2_br_{tag}_{}_{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn run_read(&self, targets: Vec<&str>, surface: OutputSurface, full: bool) -> aice_batch_read::BatchReadPack {
        self.run_read_opts(targets, surface, full, false)
    }

    fn run_read_opts(
        &self,
        targets: Vec<&str>,
        surface: OutputSurface,
        full: bool,
        outline: bool,
    ) -> aice_batch_read::BatchReadPack {
        let op = ReadOp {
            targets: targets.into_iter().map(str::to_string).collect(),
            target_paths: Vec::new(),
            outline,
            outline_target: false,
            full,
            raw: false,
            ir: false,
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
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read(gov.state(), &op).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn p04_compact_outline_strips_inline_bodies_and_compresses_real_files() {
    let ws = TempWs::new("compact_outline");
    let mut rs = String::from("pub struct Invoice { pub cents: i64 }\nimpl Invoice {\n");
    rs.push_str(
        "    pub fn calc_summary(&self, factor: i64) -> i64 {\n        let base = self.cents * factor;\n        base + factor * 2\n    }\n",
    );
    for i in 1..=105 { // Step 22_01: > 300L auto-outline threshold
        rs.push_str(&format!(
            "    pub fn calc_metric_{i}(&self, factor: i64) -> i64 {{ let base = self.cents * factor + {i}; base + factor * 2 }}\n"
        ));
        rs.push_str("    // helper spacing line\n    // another detail line\n");
    }
    rs.push_str("}\n");
    ws.write("src/invoice.rs", &rs);

    let explicit_pack = ws.run_read_opts(vec!["src/invoice.rs"], OutputSurface::Cli, false, true);
    assert_eq!(explicit_pack.exit_code, 0);
    assert!(!explicit_pack.emitted_output.contains("base + factor * 2"), "inline body leaked into explicit outline:\n{}", explicit_pack.emitted_output);
    assert!(explicit_pack.emitted_output.contains("(&self, factor: i64) -> i64"), "explicit outline params missing:\n{}", explicit_pack.emitted_output);

    let auto_pack = ws.run_read(vec!["src/invoice.rs"], OutputSurface::Mcp, false);
    let full_pack = ws.run_read(vec!["src/invoice.rs"], OutputSurface::Mcp, true);
    assert_eq!(auto_pack.exit_code, 0);
    assert!(auto_pack.emitted_output.contains("Auto-outlined src/invoice.rs"), "{}", auto_pack.emitted_output);
    assert!(!auto_pack.emitted_output.contains("base + factor * 2"), "inline body leaked into outline:\n{}", auto_pack.emitted_output);
    assert!(auto_pack.emitted_output.contains("(&self, factor: i64) -> i64"), "multi-line auto-outline params missing:\n{}", auto_pack.emitted_output);
    assert!(
        auto_pack.emitted_output.len() * 100 < full_pack.emitted_output.len() * 70,
        "outline ({}B) should be significantly smaller than full AICE ({}B)",
        auto_pack.emitted_output.len(),
        full_pack.emitted_output.len()
    );
}

#[test]
fn c4_auto_outline_falls_back_to_full_aice_when_compression_under_20pct() {
    let ws = TempWs::new("auto_outline_gate");
    // 125L class-heavy Python module where qualified outline entries (>=80% of full AICE)
    // do not save >=20% vs full AICE, so AICE must emit full AICE directly instead of outlining.
    let mut py = String::from("class WorkerDispatchOrderEnvelope:\n");
    for i in 1..=31 {
        py.push_str(&format!(
            "    def get_metric_{i}(self, delta: int) -> int:\n        return delta + {i}\n\n\n"
        ));
    }
    ws.write("src/models.py", &py);

    let auto_pack = ws.run_read(vec!["src/models.py"], OutputSurface::Cli, false);
    let full_pack = ws.run_read(vec!["src/models.py"], OutputSurface::Cli, true);
    assert_eq!(auto_pack.exit_code, 0);
    assert!(
        !auto_pack.emitted_output.contains("Auto-outlined"),
        "outline did not save >=20% vs full AICE ({}B) and must emit full AICE directly:\n{}",
        full_pack.emitted_output.len(),
        auto_pack.emitted_output
    );
    assert_eq!(auto_pack.emitted_output, full_pack.emitted_output);
}

#[test]
fn c4_cli_multi_file_bare_read_caps_bytes_inline_like_mcp() {
    let ws = TempWs::new("cli_inline_cap");
    for fidx in 1..=5 {
        let mut src = format!("export class Worker{fidx} {{\n");
        for m in 1..=18 {
            src.push_str(&format!(
                "  public runStep{m}(input: number, scale: number): number {{\n    const v = input * scale + {m} * {fidx};\n    if (v > 100) {{ return v - 50; }}\n    return v + 7;\n  }}\n"
            ));
        }
        src.push_str("}\n");
        ws.write(&format!("src/worker_{fidx}.ts"), &src);
    }

    let targets = vec![
        "src/worker_1.ts",
        "src/worker_2.ts",
        "src/worker_3.ts",
        "src/worker_4.ts",
        "src/worker_5.ts",
    ];
    let full_pack = ws.run_read(targets.clone(), OutputSurface::Cli, true);
    assert!(full_pack.raw_baseline.len() > 11_000, "fixture must exceed 10KB raw: {}", full_pack.raw_baseline.len());
    assert!(
        full_pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "CLI multi-file --full spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        full_pack.emitted_output.len()
    );

    let cli_pack = ws.run_read(targets, OutputSurface::Cli, false);
    assert_eq!(cli_pack.exit_code, 0);
    assert!(
        cli_pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "CLI multi-file read spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        cli_pack.emitted_output.len()
    );
    assert!(cli_pack.emitted_output.contains("// file: src/worker_1.ts"));
    assert!(cli_pack.emitted_output.contains("// file: src/worker_5.ts"));
}

#[test]
fn p04_mcp_multi_file_bare_read_caps_bytes_inline_without_output_txt_spillover() {
    let ws = TempWs::new("mcp_inline_cap");
    for fidx in 1..=5 {
        let mut src = format!("export class Service{fidx} {{\n");
        for m in 1..=18 {
            src.push_str(&format!(
                "  public handleStep{m}(input: number, scale: number): number {{\n    const v = input * scale + {m} * {fidx};\n    if (v > 100) {{ return v - 50; }}\n    return v + 7;\n  }}\n"
            ));
        }
        src.push_str("}\n");
        ws.write(&format!("src/service_{fidx}.ts"), &src);
    }

    let targets = vec![
        "src/service_1.ts",
        "src/service_2.ts",
        "src/service_3.ts",
        "src/service_4.ts",
        "src/service_5.ts",
    ];
    let full_pack = ws.run_read(targets.clone(), OutputSurface::Mcp, true);
    assert!(full_pack.raw_baseline.len() > 11_000, "fixture must exceed 10KB raw: {}", full_pack.raw_baseline.len());
    assert!(
        full_pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP multi-file full:true spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        full_pack.emitted_output.len()
    );

    let mcp_pack = ws.run_read(targets, OutputSurface::Mcp, false);
    assert_eq!(mcp_pack.exit_code, 0);
    assert!(
        mcp_pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP multi-file read spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        mcp_pack.emitted_output.len()
    );
    assert!(mcp_pack.emitted_output.contains("// file: src/service_1.ts"));
    assert!(mcp_pack.emitted_output.contains("// file: src/service_5.ts"));
}

#[test]
fn mcp_multi_slice_explicit_reads_cap_below_inline_limit_without_downgrading_to_outline() {
    let ws = TempWs::new("mcp_multi_slice_cap");
    let mut codec = String::from("package veloxrpc\n\n");
    for i in 1..=90 {
        codec.push_str(&format!(
            "func DecodeBlock{i}(buf []byte, flags uint8) (int, error) {{\n\tval := int(flags) + {i}\n\tif len(buf) < val {{ return 0, nil }}\n\treturn val * 2, nil\n}}\n"
        ));
    }
    let mut eval = String::from("package veloxrpc\n\n");
    for i in 1..=35 {
        eval.push_str(&format!(
            "func EvalOp{i}(lhs int, rhs int) int {{\n\tif lhs > {i} {{ return lhs + rhs }}\n\treturn rhs - lhs\n}}\n"
        ));
    }
    ws.write("codec.go", &codec);
    ws.write("evaluator.go", &eval);

    // Exact Red-Team Bug #2 repro: multi-file multi-slice MCP batch > 10KB
    let multi = ws.run_read(
        vec!["codec.go:L3-L220", "codec.go:L225-L450", "evaluator.go:L3-L140"],
        OutputSurface::Mcp,
        false,
    );
    assert_eq!(multi.exit_code, 0);
    assert!(
        multi.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP multi-slice batch spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        multi.emitted_output.len()
    );
    assert!(multi.emitted_output.contains("// file: codec.go"), "missing codec.go");
    assert!(multi.emitted_output.contains("// file: evaluator.go"), "missing evaluator.go");
    assert!(multi.emitted_output.contains("func EvalOp1("), "smaller explicit slice must stay intact");
    assert!(
        !multi.emitted_output.contains("// [compacted to :outline"),
        "explicit :L slices must NOT be downgraded to whole-file :outline"
    );

    // Same-file multi-slice MCP batch > 10KB must also stay <= 8,800B
    let same_file = ws.run_read(
        vec!["codec.go:L3-L220", "codec.go:L225-L450"],
        OutputSurface::Mcp,
        false,
    );
    assert_eq!(same_file.exit_code, 0);
    assert!(
        same_file.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP same-file multi-slice batch spilled past {}B cap: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        same_file.emitted_output.len()
    );
    assert!(same_file.emitted_output.contains("func DecodeBlock1("));
    assert!(!same_file.emitted_output.contains("// [compacted to :outline"));
}

#[test]
fn step07_greedy_byte_budget_keeps_smaller_file_full_and_caps_single_mcp_full_without_0b_drop() {
    let ws = TempWs::new("s07_greedy_mcp");
    let mut small_rs = String::from("pub struct SmallLedger;\nimpl SmallLedger {\n");
    for i in 0..85 {
        small_rs.push_str(&format!("    pub fn compute_{i}(x: i64, y: i64) -> i64 {{ (x + {i}) * y }}\n"));
    }
    small_rs.push_str("}\n"); // ~5.6KB (reproduces HO17 reconcile.rs + router.rs)

    let mut big_rs = String::from("pub struct BigRouter;\nimpl BigRouter {\n");
    for i in 0..35 {
        big_rs.push_str(&format!(
            "    pub fn route_handler_{i}(req: &str, tenant: &str) -> String {{\n\
             \x20       let norm_req = req.trim();\n\
             \x20       let norm_tenant = tenant.trim();\n\
             \x20       if norm_req.is_empty() {{ return format!(\"empty:{i}\"); }}\n\
             \x20       if norm_tenant.is_empty() {{ return format!(\"anon:{{norm_req}}:{i}\"); }}\n\
             \x20       let mut out = String::with_capacity(norm_req.len() + norm_tenant.len() + 16);\n\
             \x20       out.push_str(norm_tenant);\n\
             \x20       out.push(':');\n\
             \x20       out.push_str(norm_req);\n\
             \x20       out.push_str(\":{i}\");\n\
             \x20       out\n\
             \x20   }}\n"
        ));
    }
    big_rs.push_str("}\n"); // ~18KB realistic multi-line methods (~1.4KB outline)
    ws.write("src/small.rs", &small_rs);
    ws.write("src/big.rs", &big_rs);

    // 1. Multi-file --full (small 5.6KB + big 22KB): ONLY big.rs should be compacted; small.rs MUST stay 100% FULL!
    let pair = ws.run_read(vec!["src/small.rs", "src/big.rs"], OutputSurface::Cli, true);
    assert_eq!(pair.exit_code, 0);
    assert!(pair.emitted_output.len() <= 9_600, "CLI bundle exceeded 9.6KB: {}B", pair.emitted_output.len());
    assert!(
        pair.emitted_output.contains("pub fn compute_84(x: i64, y: i64) -> i64 { (x + 84) * y }"),
        "greedy byte budget must keep smaller 5.6KB file 100% FULL instead of collapsing both to outlines:\n{}",
        pair.emitted_output
    );

    // 2. Single-file MCP full:true on 22KB code file MUST cap <= DEFAULT_MCP_MULTI_BYTE_BUDGET (zero agy 0B drops!)
    //    WITHOUT downgrading to :outline, and emit an exact continuation hint!
    let single_full = ws.run_read(vec!["src/big.rs"], OutputSurface::Mcp, true);
    assert_eq!(single_full.exit_code, 0);
    assert!(
        single_full.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "single-file MCP full:true exceeded inline safety cap {}: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        single_full.emitted_output.len()
    );
    assert!(single_full.emitted_output.contains("pub fn route_handler_0("), "must keep leading source lines");
    assert!(!single_full.emitted_output.contains("// [compacted to :outline"), "must NOT downgrade single full:true to outline");
    assert!(single_full.emitted_output.contains("src/big.rs:L"), "must include continuation line-range hint");

    // 3. Step 26: single-file explicit :L1-L220 slice on MCP MUST obey the 8,800 B zero-spill cap
    //    (without downgrading to :outline) and emit a continuation cursor; CLI stays exempt.
    let single_slice = ws.run_read(vec!["src/big.rs:L1-L220"], OutputSurface::Mcp, false);
    assert_eq!(single_slice.exit_code, 0);
    assert!(single_slice.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "mcp slice spilled: {}B", single_slice.emitted_output.len());
    assert!(single_slice.emitted_output.contains("pub fn route_handler_0("));
    assert!(!single_slice.emitted_output.contains("// [compacted to :outline"));
    assert!(single_slice.emitted_output.contains("next: src/big.rs:L"), "must include continuation cursor:\n{}", single_slice.emitted_output);
    let cli_slice_cap = ws.run_read(vec!["src/big.rs:L1-L220"], OutputSurface::Cli, false);
    assert_eq!(cli_slice_cap.exit_code, 0);
    assert!(cli_slice_cap.emitted_output.len() <= aice_batch_read::budget::DEFAULT_CLI_AGENT_BYTE_BUDGET);
    let cli_slice_full = ws.run_read(vec!["src/big.rs:L1-L220"], OutputSurface::Cli, true);
    assert_eq!(cli_slice_full.exit_code, 0);
    assert!(!cli_slice_full.emitted_output.contains("capped at inline limit"), "CLI --full explicit slice must stay exempt:\n{}", cli_slice_full.emitted_output);
    let multi_slice = ws.run_read(vec!["src/big.rs:L1-L220", "src/small.rs:L1-L40"], OutputSurface::Mcp, false);
    assert_eq!(multi_slice.exit_code, 0);
    assert!(
        multi_slice.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "multi-file MCP explicit batch exceeded inline safety cap {}: {}B",
        DEFAULT_MCP_MULTI_BYTE_BUDGET,
        multi_slice.emitted_output.len()
    );
}

#[test]
fn step07_c2_inline_cap_60pct_keep_prevents_over_compaction_and_allows_9600b_small_cli_batch() {
    let ws = TempWs::new("s07_c2_60pct");
    let make_rs = |name: &str, fns: usize| -> String {
        let mut s = format!("pub struct {name};\nimpl {name} {{\n");
        for i in 0..fns {
            s.push_str(&format!(
                "    pub fn op_{i}(val: i64, scale: i64) -> i64 {{\n\
                 \x20       let acc = val.saturating_mul(scale) + {i};\n\
                 \x20       if acc > 1000 {{ acc - 100 }} else {{ acc + 17 }}\n\
                 \x20   }}\n"
            ));
        }
        s.push_str("}\n");
        s
    };

    // 1. HO17 Claude MCP repro: 2 large files (~10.5KB + ~9.5KB). Must compact ONLY 1 file,
    //    keeping the second file's real source lines (>= 6,000B total, <= 8,800B) instead of collapsing both (~1.5KB).
    ws.write("src/posting.rs", &make_rs("Posting", 64));
    ws.write("src/reconcile.rs", &make_rs("Reconcile", 58));
    let ho17_pair = ws.run_read(vec!["src/posting.rs", "src/reconcile.rs"], OutputSurface::Mcp, true);
    assert_eq!(ho17_pair.exit_code, 0);
    assert!(ho17_pair.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", ho17_pair.emitted_output.len());
    assert!(
        ho17_pair.emitted_output.len() >= 6_500,
        "must not over-compact both files to tiny outlines (got {}B):\n{}",
        ho17_pair.emitted_output.len(),
        ho17_pair.emitted_output
    );
    assert!(
        ho17_pair.emitted_output.contains("let acc = val.saturating_mul(scale)"),
        "second file must retain real source code instead of collapsing to :outline"
    );

    // 2. HO11 Claude MCP repro: 3 files (~3.2KB + ~4.8KB + ~5.8KB). After compacting 5.8KB file to ~0.9KB,
    //    the 4.8KB file fits >= 80% in the remaining budget -> must NOT collapse to :outline!
    ws.write("src/bucket.rs", &make_rs("Bucket", 19));
    ws.write("src/limiter.rs", &make_rs("Limiter", 29));
    ws.write("src/store.rs", &make_rs("Store", 36));
    let ho11_trio = ws.run_read(
        vec!["src/bucket.rs", "src/limiter.rs", "src/store.rs"],
        OutputSurface::Mcp,
        true,
    );
    assert_eq!(ho11_trio.exit_code, 0);
    assert!(ho11_trio.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    assert!(
        ho11_trio.emitted_output.len() >= 7_200,
        "HO11 trio over-compacted to {}B instead of keeping Limiter source lines",
        ho11_trio.emitted_output.len()
    );
    assert!(ho11_trio.emitted_output.contains("pub fn op_20("), "Limiter source body must remain intact");

    // 3. Step 32 C3: small CLI batch cap lowered 9,600 -> 8,800 B so PTY CRLF + header never spills!
    //    A 9.1KB 3-file batch caps <= 8,800 B, while an ~8.1KB 3-file batch fits 100% FULL.
    ws.write("src/rw_lib.rs", &make_rs("RwLib", 12));
    ws.write("src/rw_pro.rs", &make_rs("RwPro", 20));
    ws.write("src/rw_inv.rs", &make_rs("RwInv", 26));
    let rw_trio_over = ws.run_read(
        vec!["src/rw_lib.rs", "src/rw_pro.rs", "src/rw_inv.rs"],
        OutputSurface::Cli,
        true,
    );
    assert_eq!(rw_trio_over.exit_code, 0);
    assert!(rw_trio_over.raw_baseline.len() > 8_800 && rw_trio_over.raw_baseline.len() < 9_500, "raw={}", rw_trio_over.raw_baseline.len());
    assert!(rw_trio_over.emitted_output.len() <= 8_800, "len={}", rw_trio_over.emitted_output.len());

    ws.write("src/rw_inv_fit.rs", &make_rs("RwInvFit", 19));
    let rw_trio_fit = ws.run_read(
        vec!["src/rw_lib.rs", "src/rw_pro.rs", "src/rw_inv_fit.rs"],
        OutputSurface::Cli,
        true,
    );
    assert_eq!(rw_trio_fit.exit_code, 0);
    assert!(rw_trio_fit.emitted_output.len() <= 8_800, "len={}", rw_trio_fit.emitted_output.len());
    assert!(
        !rw_trio_fit.emitted_output.contains("[compacted to :outline")
            && !rw_trio_fit.emitted_output.contains("[capped at inline limit"),
        "~8.1KB 3-file CLI batch must fit 100% FULL under 8,800 B cap:\n{}",
        rw_trio_fit.emitted_output
    );
}
