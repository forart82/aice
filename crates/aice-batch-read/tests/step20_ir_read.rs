use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::{DEFAULT_MCP_MULTI_BYTE_BUDGET, count_cl100k_exact};
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s20_ir_{tag}_{}_{id}", std::process::id()));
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

    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.email", "s20@example.com"]);
        self.git(&["config", "user.name", "s20dev"]);
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }

    fn search(&self, op: SearchOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: Vec<&str>, ir: bool) -> ReadOp {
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
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn search_op(pattern: &str, targets: Vec<&str>) -> SearchOp {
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

fn find_aice_files(root: &Path, acc: &mut Vec<PathBuf>) {
    if let Ok(rd) = fs::read_dir(root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                find_aice_files(&p, acc);
            } else if p.extension().is_some_and(|e| e == "aice") {
                acc.push(p);
            }
        }
    }
}

#[test]
fn rule3_and_rule4_per_block_bpe_guard_readonly_tag_and_zero_aice_twins() {
    let ws = TempWs::new("r3_r4_bpe");
    // Mixed Rust file: genuinely compressible verbose Rust functions (<= 0.85x cl100k incl. `[ir:read-only]`
    // + native anchor) + unwrapped `use std::fs;` (>1.10x BPE: `use std::fs;` = 5 vs `import "std::fs"` = 6 = 1.20x).
    let mut mixed_rs = String::new();
    for idx in 0..4 {
        let name = if idx == 0 { "compute_total".to_string() } else { format!("compute_total_{idx}") };
        mixed_rs.push_str(&format!(
            "pub fn {name}(\n    alpha: i32,\n    beta: i32,\n    gamma: i32,\n) -> i32 {{\n                 let mut total: i32 = alpha + beta;\n\n                 if total > gamma {{\n                     if total > 10 {{\n                         if total > 20 {{\n                             return total - gamma;\n                         }}\n                     }}\n                 }}\n\n                 if alpha > beta {{\n                     if beta > gamma {{\n                         if gamma > 0 {{\n                             return total + gamma;\n                         }}\n                     }}\n                 }}\n\n                 return total;\n             }}\n\n"
        ));
    }
    let use_line = mixed_rs.lines().count() + 1;
    mixed_rs.push_str("use std::fs;\n");
    ws.write("src/mixed.rs", &mixed_rs);
    // Pure bloated unwrapped file: every block > 1.10x in cl100k tokens.
    let bloated_rs = "use std::fs;\nuse std::io;\n";
    ws.write("src/bloated.rs", bloated_rs);
    ws.write("src/mod.ts", "export function add(a: number, b: number): number {\n  return a + b;\n}\n");
    ws.write("src/util.py", "def double(x: int) -> int:\n    return x * 2\n");
    ws.write("src/main.go", "package main\n\nfunc inc(x int) int {\n\ty := x + 1\n\treturn y\n}\n");

    let mixed_out = ws.read(read_op(vec!["src/mixed.rs"], true), OutputSurface::Cli);
    assert_eq!(mixed_out.exit_code, 0, "stderr={}", mixed_out.stderr_output);
    assert!(
        mixed_out.emitted_output.contains("[ir:read-only]"),
        "mixed IR read must tag [ir:read-only]:\n{}",
        mixed_out.emitted_output
    );
    assert!(
        mixed_out.emitted_output.contains("ret total - gamma"),
        "compact sibling must stay in AICE IR:\n{}",
        mixed_out.emitted_output
    );
    assert!(
        mixed_out.emitted_output.contains("use std::fs;") && !mixed_out.emitted_output.contains("import \"std::fs\""),
        "bloated non-wrapped block (>1.10x BPE) must fall back to verbatim native:\n{}",
        mixed_out.emitted_output
    );
    assert!(
        mixed_out.emitted_output.contains(&format!("// [L{use_line}-L{use_line}]")),
        "mixed native fallback block must keep line anchor:\n{}",
        mixed_out.emitted_output
    );

    // Pure bloated file falls back 100% to native AND omits [ir:read-only] (no wasted --raw needed!)
    let bloated_out = ws.read(read_op(vec!["src/bloated.rs"], true), OutputSurface::Cli);
    assert_eq!(bloated_out.exit_code, 0);
    assert!(
        bloated_out.emitted_output.contains("use std::fs;\nuse std::io;"),
        "pure bloated file must emit verbatim native:\n{}",
        bloated_out.emitted_output
    );
    assert!(
        !bloated_out.emitted_output.contains("[ir:read-only]"),
        "100% native fallback must NOT claim [ir:read-only]:\n{}",
        bloated_out.emitted_output
    );

    // JSONC with comments and trailing commas (tree-sitter JSON has_error): must fall back
    // losslessly to verbatim native without dropping keys or claiming [ir:read-only]!
    let jsonc = "{\n  // compiler target\n  \"compilerOptions\": {\n    \"strict\": true,\n  },\n}\n";
    ws.write("tsconfig.json", jsonc);
    let jsonc_out = ws.read(read_op(vec!["tsconfig.json"], true), OutputSurface::Cli);
    assert_eq!(jsonc_out.exit_code, 0);
    assert!(
        jsonc_out.emitted_output.contains("// compiler target")
            && jsonc_out.emitted_output.contains("\"strict\": true,"),
        "JSONC read must preserve comments and trailing commas verbatim:\n{}",
        jsonc_out.emitted_output
    );
    assert!(
        !jsonc_out.emitted_output.contains("[ir:read-only]"),
        "verbatim JSONC fallback must NOT tag [ir:read-only]:\n{}",
        jsonc_out.emitted_output
    );

    // Go file with short `:=` vars where IR `::=` bloats >1.10x BPE falls back cleanly to native Go!
    let go_short = "package p\n\nfunc f(a int) int {\n\tx := a\n\treturn x\n}\n";
    ws.write("src/short.go", go_short);
    let go_out = ws.read(read_op(vec!["src/short.go"], true), OutputSurface::Cli);
    assert_eq!(go_out.exit_code, 0);
    if !go_out.emitted_output.contains("[ir:read-only]") {
        assert!(go_out.emitted_output.contains("x := a") && !go_out.emitted_output.contains("::="), "{}", go_out.emitted_output);
    } else {
        let body: String = go_out.emitted_output.lines().skip_while(|l| l.starts_with("// ")).collect::<Vec<_>>().join("\n");
        assert!(count_cl100k_exact(&body) * 100 <= count_cl100k_exact(go_short) * 110, "Go IR exceeded 1.10x BPE:\n{body}");
    }

    // Native / --raw read must NOT carry [ir:read-only].
    let mut raw_op = read_op(vec!["src/mixed.rs"], true);
    raw_op.raw = true;
    let raw_out = ws.read(raw_op, OutputSurface::Cli);
    assert!(!raw_out.emitted_output.contains("[ir:read-only]"), "{}", raw_out.emitted_output);

    // Search window overlapping only closing `}` of an earlier interface must not emit ghost
    // `pub type` header that inflates the window past 1.10x BPE.
    ws.write(
        "src/math_win.ts",
        "export interface CalcResult {\n  value: number;\n  label: string;\n}\n\nexport class Calculator {\n  private offset: number;\n  public add(a: number, b: number): CalcResult {\n    return { value: a + b + this.offset, label: \"sum\" };\n  }\n}\n",
    );
    let mut s_calc = search_op("Calculator", vec!["src/math_win.ts"]);
    s_calc.context_lines = Some(2);
    let s_out = ws.search(s_calc, OutputSurface::Cli);
    assert_eq!(s_out.exit_code, 0);
    assert!(
        (s_out.emitted_output.contains("pub class Calculator")
            || s_out.emitted_output.contains("export class Calculator"))
            && !s_out.emitted_output.contains("pub type CalcResult"),
        "closing-brace overlap must not emit ghost CalcResult header:\n{}",
        s_out.emitted_output
    );

    // Read TS/Py/Go and search across workspace, then verify Rule 3: ZERO *.aice twin files on disk!
    for f in ["src/mod.ts", "src/util.py", "src/main.go"] {
        let r = ws.read(read_op(vec![f], true), OutputSurface::Cli);
        assert_eq!(r.exit_code, 0);
    }
    let _ = ws.search(search_op("compute_total", vec![]), OutputSurface::Cli);
    let mut twins = Vec::new();
    find_aice_files(&ws.0, &mut twins);
    assert!(twins.is_empty(), "Rule 3 violation: .aice twin files created on disk: {twins:?}");
}

#[test]
fn step20_01_auto_outline_avoids_roundtrip_on_single_symbol_files_and_guides_raw_selector() {
    let ws = TempWs::new("auto_outline_ergo");
    // 1. Single-symbol 145L Python file (1 function, ~3KB): bare read must NOT auto-outline!
    let mut single_fn = String::from("def run_pipeline(items: list[int]) -> int:\n    total = 0\n");
    for i in 1..=141 {
        single_fn.push_str(&format!("    total += (items[0] if items else 0) + {i}\n"));
    }
    single_fn.push_str("    return total\n");
    ws.write("src/single_pipeline.py", &single_fn);

    let r_single = ws.read(read_op(vec!["src/single_pipeline.py"], true), OutputSurface::Cli);
    assert_eq!(r_single.exit_code, 0);
    assert!(
        !r_single.emitted_output.contains("Auto-outlined"),
        "single-symbol 145L file should emit directly without forcing extra outline round-trip:\n{}",
        r_single.emitted_output
    );
    assert!(r_single.emitted_output.contains("run_pipeline"), "{}", r_single.emitted_output);

    // 2. `:raw` selector slip gives explicit recovery hint, while genuine `fn raw()` still works!
    ws.write("src/no_raw.rs", "pub fn alpha(x: i32) -> i32 { x + 1 }\n");
    ws.write("src/has_raw.rs", "pub fn raw(x: i32) -> i32 { x * 2 }\n");

    let bad_raw = ws.read(read_op(vec!["src/no_raw.rs:raw"], true), OutputSurface::Cli);
    assert_eq!(bad_raw.exit_code, 1);
    assert!(
        bad_raw.stderr_output.contains("--raw") && bad_raw.stderr_output.contains("not a selector"),
        "missing :raw selector guidance:\n{}",
        bad_raw.stderr_output
    );

    let ok_raw = ws.read(read_op(vec!["src/has_raw.rs:raw"], true), OutputSurface::Cli);
    assert_eq!(ok_raw.exit_code, 0, "genuine symbol named `raw` must still resolve: {}", ok_raw.stderr_output);
    assert!(ok_raw.emitted_output.contains("x * 2"), "{}", ok_raw.emitted_output);
}

#[test]
fn rule5_exact_and_fuzzy_symbol_reads_never_fold_target_and_idioms_stay_opt_in() {
    let guard_tpl = concat!(
        "if (!$req->isGranted($role)) {\n",
        "    $this->auditLogger->warning('access_denied', ['role' => $role, 'path' => $req->getPathInfo()]);\n",
        "    $this->metrics->increment('auth.denied', ['role' => $role]);\n",
        "    throw new AccessDeniedHttpException('Missing permission: ' . $role);\n",
        "}",
    )
    .replace('\n', "\\n");

    let php_src = concat!(
        "<?php\n",
        "class OrderController {\n",
        "    public function inspectInvoice($req, $order) {\n",
        "        if (!$req->isGranted('ORDER_VIEW')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_VIEW', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'ORDER_VIEW']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_VIEW');\n",
        "        }\n",
        "        if (!$req->isGranted('INVOICE_AUDIT')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'INVOICE_AUDIT', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'INVOICE_AUDIT']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'INVOICE_AUDIT');\n",
        "        }\n",
        "        return $order->subtotal;\n",
        "    }\n",
        "    public function editOrder($req, $order) {\n",
        "        if (!$req->isGranted('ORDER_EDIT')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_EDIT', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'ORDER_EDIT']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_EDIT');\n",
        "        }\n",
        "        return $order;\n",
        "    }\n",
        "}\n",
    );

    // 1. Negative gate: without `.aice-idioms.json` (`idiomsEnabled: false` default), ZERO folding occurs.
    let ws_off = TempWs::new("r5_opt_in");
    ws_off.write("src/OrderController.php", php_src);
    let full_off = ws_off.read(read_op(vec!["src/OrderController.php"], true), OutputSurface::Cli);
    assert_eq!(full_off.exit_code, 0);
    assert!(!full_off.emitted_output.contains("$authGuard"), "idioms must stay opt-in:\n{}", full_off.emitted_output);
    assert!(full_off.emitted_output.contains("AccessDeniedHttpException"), "{}", full_off.emitted_output);

    // 2. With `.aice-idioms.json` enabled:
    let ws = TempWs::new("r5_sym_protect");
    ws.write(
        ".aice-idioms.json",
        &format!(
            r#"{{
  "enabled": true,
  "idioms": {{
    "authGuard": {{
      "params": ["req", "role"],
      "template": "{guard_tpl}",
      "tier": "local",
      "languages": ["php"]
    }}
  }}
}}"#
        ),
    );
    ws.write("src/OrderController.php", php_src);

    // Full-file read folds break-even boilerplate outside targeted symbol slices.
    let full_on = ws.read(read_op(vec!["src/OrderController.php"], true), OutputSurface::Cli);
    assert_eq!(full_on.exit_code, 0);
    assert!(
        full_on.emitted_output.contains("$authGuard($req, 'ORDER_VIEW')"),
        "full-file read should fold break-even boilerplate:\n{}",
        full_on.emitted_output
    );

    // Exact `file:Symbol` read MUST NOT fold target lines (both IR and native!).
    for ir in [true, false] {
        let exact = ws.read(
            read_op(vec!["src/OrderController.php:OrderController::inspectInvoice"], ir),
            OutputSurface::Cli,
        );
        assert_eq!(exact.exit_code, 0, "exact sym err: {}", exact.stderr_output);
        assert!(
            !exact.emitted_output.contains("$authGuard"),
            "exact file:Symbol (ir={ir}) wrongly folded target into $authGuard:\n{}",
            exact.emitted_output
        );
        assert!(
            exact.emitted_output.contains("AccessDeniedHttpException"),
            "exact file:Symbol (ir={ir}) missing full target body:\n{}",
            exact.emitted_output
        );
    }

    // Fuzzy `file:Symbol` read (`inspectInvoic` -> auto-resolves to `OrderController::inspectInvoice`)
    // MUST ALSO NOT fold target lines!
    for ir in [true, false] {
        let fuzzy = ws.read(
            read_op(vec!["src/OrderController.php:inspectInvoic"], ir),
            OutputSurface::Cli,
        );
        assert_eq!(fuzzy.exit_code, 0, "fuzzy sym err: {}", fuzzy.stderr_output);
        assert!(
            !fuzzy.emitted_output.contains("$authGuard"),
            "fuzzy file:Symbol (ir={ir}) wrongly folded target into $authGuard:\n{}",
            fuzzy.emitted_output
        );
        assert!(
            fuzzy.emitted_output.contains("AccessDeniedHttpException"),
            "fuzzy file:Symbol (ir={ir}) missing full target body:\n{}",
            fuzzy.emitted_output
        );
    }
}

#[test]
fn rule6_compact_search_enriches_top5_sheds_gracefully_and_handles_non_git_and_filelist() {
    clear_git_meta_cache();

    // 1. 12-file real git repo (`Compact` tier: 6-20 files) with cross-file callers + duplicated siblings.
    let ws12 = TempWs::new("r6_compact_12");
    ws12.init_git();
    ws12.write(
        "src/core/tax.ts",
        "export function computeLedgerFee(cents: number): number {\n  return Math.round(cents * 1.1);\n}\n",
    );
    for i in 1..=11 {
        ws12.write(
            &format!("src/services/svc_{i:02}.ts"),
            &format!(
                "import {{ computeLedgerFee }} from \"../core/tax\";\n\
                 export function handleLedger_{i:02}(amount: number): number {{\n\
                   return computeLedgerFee(amount + {i});\n\
                 }}\n\
                 export function sharedMirrorHelper(v: number): number {{\n\
                   return computeLedgerFee(v);\n\
                 }}\n"
            ),
        );
    }
    ws12.git(&["add", "."]);
    ws12.git(&["commit", "-q", "-m", "feat: add 12 ledger services"]);
    // Step 31 F05: 2nd commit on core/tax.ts satisfies >= 2 churn gate so top hit emits // git:
    ws12.write("src/core/tax.ts", "export function computeLedgerFee(cents: number): number {\n  return Math.round(cents * 0.025);\n}\n");
    ws12.git(&["add", "."]);
    ws12.git(&["commit", "-q", "-m", "chore: refine ledger fee rate"]);

    for surface in [OutputSurface::Cli, OutputSurface::Mcp] {
        let res = ws12.search(search_op("computeLedgerFee", vec![]), surface);
        assert_eq!(res.exit_code, 0, "stderr={}", res.stderr_output);
        assert_eq!(res.multi_files.len(), 12, "expected all 12 files:\n{}", res.emitted_output);
        assert!(
            res.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
            "12-file Compact exceeded 8,800B ({surface:?}): {}B",
            res.emitted_output.len()
        );
        assert!(
            count_cl100k_exact(&res.emitted_output) <= 5_000,
            "12-file Compact exceeded 5,000 tokens ({surface:?})"
        );
        assert!(
            res.emitted_output.contains("// git:"),
            "Compact top-5 hits missing // git: ({surface:?}):\n{}",
            res.emitted_output
        );
        assert!(
            res.emitted_output.contains("// uses:") || res.emitted_output.contains("// used-by:"),
            "Compact top-5 hits missing // uses: / // used-by: ({surface:?}):\n{}",
            res.emitted_output
        );
        assert!(
            res.emitted_output.contains("// also-in"),
            "Compact top-5 hits missing // also-in ({surface:?}):\n{}",
            res.emitted_output
        );
    }

    // 2. Stress test: 20 matching files with long paths & 4 match lines each pushing past 8,800B
    // -> optional metadata lines shed gracefully BEFORE truncating paths/snippets, staying <= 8,800B!
    let ws20 = TempWs::new("r6_stress_20");
    ws20.init_git();
    ws20.write("packages/shared_core_library/src/kernel.ts", "export function targetAnchorToken(v: number) { return v + 1; }\n");
    for i in 1..=19 {
        let rel = format!(
            "packages/enterprise_service_domain_module_{i:02}/src/handlers/billing_processor_{i:02}.ts"
        );
        ws20.write(
            &rel,
            &format!(
                "import {{ targetAnchorToken }} from \"../../../shared_core_library/src/kernel\";\n\
                 export function exec_{i:02}(x: number) {{\n\
                   const a = targetAnchorToken(x + 1000 + {i}); // verbose audit context payload alpha beta gamma\n\
                   const b = targetAnchorToken(a + 2000 + {i}); // verbose audit context payload delta epsilon zeta\n\
                   const c = targetAnchorToken(b + 3000 + {i}); // verbose audit context payload eta theta iota\n\
                   return c;\n\
                 }}\n"
            ),
        );
    }
    ws20.git(&["add", "."]);
    ws20.git(&["commit", "-q", "-m", "feat: 20 dense long-path services for budget stress"]);

    for surface in [OutputSurface::Cli, OutputSurface::Mcp] {
        let res = ws20.search(search_op("targetAnchorToken", vec![]), surface);
        assert_eq!(res.exit_code, 0);
        assert!(
            res.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
            "20-file stress exceeded 8,800B ({surface:?}): {}B",
            res.emitted_output.len()
        );
        assert!(
            count_cl100k_exact(&res.emitted_output) <= 5_000,
            "20-file stress exceeded 5,000 tokens ({surface:?})"
        );
        // All 20 matching files must survive via graceful metadata/snippet shedding!
        assert_eq!(
            res.multi_files.len(),
            20,
            "graceful shedding should preserve all 20 matching file paths ({surface:?}), got {}:\n{}",
            res.multi_files.len(),
            res.emitted_output
        );
    }

    // 3. Non-git workspace negative test: 12 files outside git repo -> zero // git: lines, zero errors.
    let ws_nogit = TempWs::new("r6_nogit_12");
    ws_nogit.write("src/base.ts", "export function nogitNeedle(x: number) { return x; }\n");
    for i in 1..=11 {
        ws_nogit.write(
            &format!("src/m_{i:02}.ts"),
            &format!("import {{ nogitNeedle }} from \"./base\";\nexport const r_{i} = nogitNeedle({i});\n"),
        );
    }
    let ng = ws_nogit.search(search_op("nogitNeedle", vec![]), OutputSurface::Cli);
    assert_eq!(ng.exit_code, 0, "stderr={}", ng.stderr_output);
    assert!(!ng.emitted_output.contains("// git:"), "non-git must emit zero // git: lines:\n{}", ng.emitted_output);
    assert!(
        ng.emitted_output.contains("// uses:") || ng.emitted_output.contains("// used-by:"),
        "non-git Compact search should still emit cross-ref uses/used-by:\n{}",
        ng.emitted_output
    );

    // 4. FileListSummary (>20 files in git repo): emits top-hit git/narrowing cue within 8,800B.
    let ws25 = TempWs::new("r6_flist_25");
    ws25.init_git();
    for i in 1..=25 {
        ws25.write(
            &format!("src/mod_{i:02}.rs"),
            &format!("pub fn f_{i}() -> i32 {{ let flist_needle = {i}; flist_needle }}\n"),
        );
    }
    ws25.git(&["add", "."]);
    ws25.git(&["commit", "-q", "-m", "feat: seed 25 files for summary"]);
    let fl = ws25.search(search_op("flist_needle", vec![]), OutputSurface::Cli);
    assert_eq!(fl.exit_code, 0);
    assert!(fl.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    assert!(count_cl100k_exact(&fl.emitted_output) <= 5_000);
    assert!(
        fl.emitted_output.contains("25 matching files") && fl.emitted_output.contains("// top #1"),
        "FileListSummary must include top-hit git/narrowing cue:\n{}",
        fl.emitted_output
    );
    assert!(fl.emitted_output.contains("git "), "git repo FileListSummary top-hit cue missing git:\n{}", fl.emitted_output);
}
