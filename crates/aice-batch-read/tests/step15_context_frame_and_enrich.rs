use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::context_frame::{
    ContextFrameData, FrameHeaderKind, RelationItem, render_context_frame_header,
};
use aice_batch_read::search::{execute_search, execute_search_with_session};
use aice_batch_read::{
    BatchReadPack, SeenIdiomsMap, execute_batch_read, execute_batch_read_with_session,
};
use aice_governance::{
    JsonValue, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize, parse_json,
};
use aice_lang_registry::{RelationKind, SiblingHit};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs {
    root: PathBuf,
}

impl TempWs {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "aice_step15_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("mkdir temp ws");
        fs::write(root.join("aice.config.json"), "{\"enabled\":true}\n").expect("write cfg");
        Self { root }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(p, content).expect("write file");
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.name", "alice"]);
        self.git(&["config", "user.email", "alice@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }

    fn run_read(&self, op: ReadOp) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(
            op.clone(),
            self.root.clone(),
            OutputSurface::Cli,
        ))
        .expect("authorize read");
        execute_batch_read(gov.state(), &op).expect("execute_batch_read")
    }

    fn run_read_session(&self, op: ReadOp, seen: &mut SeenIdiomsMap) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(
            op.clone(),
            self.root.clone(),
            OutputSurface::Mcp,
        ))
        .expect("authorize read session");
        execute_batch_read_with_session(gov.state(), &op, Some(seen))
            .expect("execute_batch_read_with_session")
    }

    fn run_search(&self, op: SearchOp) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(
            op.clone(),
            self.root.clone(),
            OutputSurface::Cli,
        ))
        .expect("authorize search");
        execute_search(gov.state(), &op).expect("execute_search")
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn base_read(targets: Vec<&str>) -> ReadOp {
    ReadOp {
        targets: targets.into_iter().map(String::from).collect(),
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

fn base_search(pattern: &str, targets: Vec<&str>) -> SearchOp {
    SearchOp {
        pattern: pattern.to_string(),
        targets: targets.into_iter().map(String::from).collect(),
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

fn write_symfony_fixture(ws: &TempWs) {
    ws.write(
        "composer.json",
        r#"{ "autoload": { "psr-4": { "App\\": "src/" } } }"#,
    );
    ws.write(
        "src/Service/TaxCalc.php",
        concat!(
            "<?php\n",
            "namespace App\\Service;\n",
            "class TaxCalc {\n",
            "    public function computeVat(float $subtotal, string $country): float {\n",
            "        return $country === 'DE' ? $subtotal * 1.19 : $subtotal * 1.20;\n",
            "    }\n",
            "}\n",
        ),
    );
    ws.write(
        "src/Controller/OrderController.php",
        concat!(
            "<?php\n",
            "namespace App\\Controller;\n",
            "use App\\Service\\TaxCalc;\n",
            "class OrderController {\n",
            "    private TaxCalc $taxCalc;\n",
            "    public function show(object $order): string {\n",
            "        $subtotal = $order->subtotal;\n",
            "        $totalAmount = $this->taxCalc->computeVat($subtotal, $order->country);\n",
            "        return $this->render('order/show.html.twig', [\n",
            "            'order' => $order,\n",
            "            'totalAmount' => $totalAmount,\n",
            "        ]);\n",
            "    }\n",
            "}\n",
        ),
    );
    ws.write(
        "src/Controller/AdminOrderController.php",
        concat!(
            "<?php\n",
            "namespace App\\Controller;\n",
            "class AdminOrderController {\n",
            "    public function show(object $order): string {\n",
            "        $totalAmount = $order->subtotal * 1.2;\n",
            "        return $this->render('order/invoice.html.twig', ['totalAmount' => $totalAmount]);\n",
            "    }\n",
            "}\n",
        ),
    );
    ws.write(
        "templates/base.html.twig",
        "<html><body>{% block body %}{% endblock %}</body></html>\n",
    );
    ws.write(
        "templates/order/show.html.twig",
        concat!(
            "{% extends 'base.html.twig' %}\n",
            "{% block body %}\n",
            "<div class=\"total\">{{ totalAmount|format_currency('EUR') }}</div>\n",
            "{% endblock %}\n",
        ),
    );
    ws.write(
        "templates/order/invoice.html.twig",
        concat!(
            "{% extends 'base.html.twig' %}\n",
            "{% block body %}\n",
            "<span>{{ totalAmount }}</span>\n",
            "{% endblock %}\n",
        ),
    );
}

#[test]
fn symfony_php_twig_4q_search_read_deps_and_json_parity() {
    let ws = TempWs::new("symfony_4q");
    write_symfony_fixture(&ws);

    // 1. -C 0 single-line search MUST still identify enclosing AST symbol + Q1-Q4 headers!
    let mut s_op = base_search("totalAmount", vec![]);
    s_op.context_lines = Some(0);
    let res = ws.run_search(s_op);
    assert_eq!(res.exit_code, 0, "stderr: {}", res.stderr_output);
    let out = &res.emitted_output;

    // Q1: ranked header with score, line span, lang, and enclosing symbol even at -C 0
    assert!(out.contains("// #1 [score="), "missing Q1 rank/score header:\n{out}");
    assert!(
        out.contains("src/Controller/OrderController.php") && out.contains("OrderController::show"),
        "missing enclosing AST symbol on -C 0 hit:\n{out}"
    );
    // Q2: cross-language PHP -> Service uses & PHP -> Twig used-by + reverse Twig -> PHP render
    assert!(
        out.contains("// uses:") && out.contains("src/Service/TaxCalc.php"),
        "missing Q2 uses header:\n{out}"
    );
    assert!(
        out.contains("used-by:") && out.contains("templates/order/show.html.twig") && out.contains("[symfony-twig:$totalAmount]"),
        "missing Q2 symfony-twig bridge tag:\n{out}"
    );
    assert!(
        out.contains("[symfony-render]") && out.contains("[twig-extends]"),
        "missing reverse symfony-render or twig-extends on Twig hit:\n{out}"
    );
    // Q4: also-in siblings (AdminOrderController & invoice.html.twig)
    assert!(
        out.contains("// also-in (")
            && (out.contains("AdminOrderController.php") || out.contains("invoice.html.twig")),
        "missing Q4 also-in siblings:\n{out}"
    );
    // Zero blank metadata lines / never prints "none"
    assert!(!out.contains("// uses: none") && !out.contains("// git: none"), "leaked blank metadata:\n{out}");

    // 2. -C 2 with -n / --line-number honored honestly
    let mut s_ln = base_search("totalAmount", vec!["src/Controller/OrderController.php"]);
    s_ln.context_lines = Some(2);
    s_ln.line_numbers = true;
    let res_ln = ws.run_search(s_ln);
    assert_eq!(res_ln.exit_code, 0);
    assert!(
        res_ln.emitted_output.contains("L8:") || res_ln.emitted_output.contains("# L8"),
        "expected line anchor for matched line 8 with -n:\n{}",
        res_ln.emitted_output
    );

    // 3. `aice read --search totalAmount --deps` preserves relation metadata instead of dropping it
    let mut rd_op = base_read(vec!["src/Controller/OrderController.php"]);
    rd_op.search = Some("totalAmount".to_string());
    rd_op.include_deps = true;
    let rd_res = ws.run_read(rd_op);
    assert_eq!(rd_res.exit_code, 0, "stderr: {}", rd_res.stderr_output);
    assert!(
        rd_res.emitted_output.contains("// uses:") && rd_res.emitted_output.contains("TaxCalc.php"),
        "read --search --deps dropped relation metadata:\n{}",
        rd_res.emitted_output
    );

    // 4. JSON parity: structured `hits` mirror rank, score, symbol, git, relations {uses, usedBy}, alsoIn, idioms, code
    let mut j_op = base_search("totalAmount", vec![]);
    j_op.json = true;
    let j_res = ws.run_search(j_op);
    assert_eq!(j_res.exit_code, 0);
    let parsed = parse_json(&j_res.emitted_output).expect("valid search JSON");
    let root_obj = parsed.as_object().expect("root object");
    let hits = root_obj.get("hits").and_then(JsonValue::as_array).expect("hits array");
    assert!(!hits.is_empty(), "hits empty: {}", j_res.emitted_output);
    let first = hits[0].as_object().expect("hit object");
    for key in ["rank", "score", "symbol", "git", "relations", "alsoIn", "idioms", "code"] {
        assert!(first.contains_key(key), "missing JSON key '{key}' in {}", j_res.emitted_output);
    }
    let rels = first.get("relations").and_then(JsonValue::as_object).expect("relations object");
    assert!(rels.contains_key("uses") && rels.contains_key("usedBy"), "missing uses/usedBy");
}

#[test]
fn hybrid_git_meta_blame_high_churn_raw_zero_git_and_non_git() {
    clear_git_meta_cache();
    let ws = TempWs::new("hybrid_git");
    ws.init_git();

    let make_src = |v: usize| {
        format!(
            concat!(
                "pub fn helper() -> i32 {{ 1 }}\n\n",
                "pub fn compute_vat(sub: i32) -> i32 {{\n",
                "    let rate = {};\n",
                "    sub * rate / 100\n",
                "}}\n",
            ),
            v
        )
    };

    let msgs = [
        "init tax calc",
        "adjust EU VAT rate",
        "revert EU VAT rate (broke B2B)",
        "round VAT per line item",
        "fix VAT rounding on discount with a very long commit subject exceeding fifty two characters",
    ];
    for (i, msg) in msgs.iter().enumerate() {
        ws.write("src/tax.rs", &make_src(15 + i));
        ws.git(&["add", "src/tax.rs"]);
        ws.git(&["commit", "-q", "-m", msg]);
    }

    // 1. Search #1 top hit with churn>=3 auto-expands bounded `// git (L..., churn:)` history,
    //    keeping subjects truncated <= 52 chars (Step 23_05 Rule 06 parity).
    let s_res = ws.run_search(base_search("rate", vec!["src/tax.rs"]));
    assert_eq!(s_res.exit_code, 0, "stderr: {}", s_res.stderr_output);
    assert!(
        (s_res.emitted_output.contains("// git (") || s_res.emitted_output.contains("// git:"))
            && s_res.emitted_output.contains("churn:"),
        "missing git blame+churn on search:\n{}",
        s_res.emitted_output
    );
    assert!(
        !s_res.emitted_output.contains("exceeding fifty two characters"),
        "git subject was not truncated at 52 chars:\n{}",
        s_res.emitted_output
    );

    // 2. High-churn focused single-symbol `read src/tax.rs:compute_vat` auto-expands 3-5 line history
    let sym_res = ws.run_read(base_read(vec!["src/tax.rs:compute_vat"]));
    assert_eq!(sym_res.exit_code, 0, "stderr: {}", sym_res.stderr_output);
    assert!(
        sym_res.emitted_output.contains("// git (L3-L6, churn:"),
        "missing auto-expanded high-churn git header:\n{}",
        sym_res.emitted_output
    );
    assert!(
        sym_res.emitted_output.contains("//   1. ") && sym_res.emitted_output.contains("//   3. "),
        "expected >= 3 expanded history commits:\n{}",
        sym_res.emitted_output
    );
    assert!(
        sym_res.emitted_output.contains("revert EU VAT rate"),
        "expected revert commit visible in high-churn auto-history:\n{}",
        sym_res.emitted_output
    );

    // 3. Dirty working-tree edit shows dirty indicator on search blame
    ws.write("src/tax.rs", &make_src(99));
    let dirty_res = ws.run_search(base_search("rate", vec!["src/tax.rs"]));
    assert!(
        dirty_res.emitted_output.contains("dirty") || dirty_res.emitted_output.contains("uncommitted"),
        "expected dirty status on uncommitted edit:\n{}",
        dirty_res.emitted_output
    );

    // 4. Existing `--raw` disables git metadata + IR completely
    let mut raw_op = base_read(vec!["src/tax.rs:compute_vat"]);
    raw_op.raw = true;
    let raw_res = ws.run_read(raw_op);
    assert_eq!(raw_res.exit_code, 0);
    assert!(!raw_res.emitted_output.contains("// git"), "--raw leaked git header:\n{}", raw_res.emitted_output);
    assert!(raw_res.emitted_output.contains("pub fn compute_vat("), "raw should be native:\n{}", raw_res.emitted_output);

    // 5. Non-git workspace: zero errors and omitted `// git:`
    let non_git = TempWs::new("no_git");
    non_git.write("src/plain.rs", "pub fn ping() -> i32 { 7 }\n");
    let ng_res = non_git.run_read(base_read(vec!["src/plain.rs:ping"]));
    assert_eq!(ng_res.exit_code, 0);
    assert!(ng_res.stderr_output.is_empty());
    assert!(!ng_res.emitted_output.contains("// git"), "non-git emitted git header:\n{}", ng_res.emitted_output);
}

#[test]
fn default_ir_hygiene_omits_redundant_module_header_and_guards_bloat() {
    let ws = TempWs::new("ir_hygiene");
    ws.write(
        "src/math.ts",
        "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
    );

    // Header already specifies (typescript), so `module typescript` MUST be omitted
    let res = ws.run_read(base_read(vec!["src/math.ts"]));
    assert_eq!(res.exit_code, 0);
    assert!(
        res.emitted_output.contains("// file: src/math.ts") && res.emitted_output.contains("(typescript)"),
        "missing language in unified // file: header:\n{}",
        res.emitted_output
    );
    assert!(
        !res.emitted_output.contains("module typescript"),
        "redundant module header leaked when // file: already specifies lang:\n{}",
        res.emitted_output
    );

    // Pathological file whose IR contains `raw "` bloat (>1.10x) triggers ir_quality_guard fallback to native
    let tricky_rs = concat!(
        "pub fn f(x: i32) -> i32 {\n",
        "    let y = async { match x { 1 => { let z = \"a\\\"b\"; z.len() as i32 }, _ => 0 } };\n",
        "    let _ = y;\n",
        "    x\n",
        "}\n",
    );
    ws.write("src/tricky.rs", tricky_rs);
    let guard_res = ws.run_read(base_read(vec!["src/tricky.rs"]));
    assert_eq!(guard_res.exit_code, 0);
    let body = guard_res
        .emitted_output
        .lines()
        .skip_while(|l| l.starts_with("// "))
        .collect::<Vec<_>>()
        .join("\n");
    if body.contains("raw \"") || body.contains("directive \"") {
        assert!(
            body.len() <= tricky_rs.len() * 110 / 100,
            "ir_quality_guard failed to block >1.10x raw bloat ({} vs {}):\n{}",
            body.len(),
            tricky_rs.len(),
            body
        );
    }
}

#[test]
fn idioms_protected_lines_session_seen_and_also_in_siblings() {
    let ws = TempWs::new("idioms_read_search");
    let guard_tpl = concat!(
        "if (!$req->isGranted($role)) {\n",
        "    $this->auditLogger->warning('access_denied', ['role' => $role, 'path' => $req->getPathInfo()]);\n",
        "    $this->metrics->increment('auth.denied', ['role' => $role]);\n",
        "    throw new AccessDeniedHttpException('Missing permission: ' . $role);\n",
        "}",
    )
    .replace('\n', "\\n");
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
    let ctrl_a = concat!(
        "<?php\n",
        "class OrderController {\n",
        "    public function show($req, $order) {\n",
        "        if (!$req->isGranted('ORDER_VIEW')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_VIEW', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'ORDER_VIEW']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_VIEW');\n",
        "        }\n",
        "        $totalAmount = $order->subtotal;\n",
        "        return $totalAmount;\n",
        "    }\n",
        "    public function edit($req, $order) {\n",
        "        if (!$req->isGranted('ORDER_EDIT')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_EDIT', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'ORDER_EDIT']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_EDIT');\n",
        "        }\n",
        "        return $order;\n",
        "    }\n",
        "}\n",
    );
    let ctrl_b = ctrl_a.replace("OrderController", "BillingController");
    ws.write("src/OrderController.php", ctrl_a);
    ws.write("src/BillingController.php", &ctrl_b);

    // 1. Explicitly sliced `:L4-L8` is protected -> MUST NOT fold!
    let mut slice_op = base_read(vec!["src/OrderController.php:L4-L8"]);
    slice_op.ir = false;
    let slice_res = ws.run_read(slice_op);
    assert_eq!(slice_res.exit_code, 0);
    assert!(
        slice_res.emitted_output.contains("AccessDeniedHttpException"),
        "explicit :L4-L8 slice was wrongly folded:\n{}",
        slice_res.emitted_output
    );

    // 2. Session Tier-B read folds both guards, emits `// idioms:` once, omits on 2nd call, surfaces sibling in also-in
    let mut seen: SeenIdiomsMap = SeenIdiomsMap::new();
    let mut read_a = base_read(vec!["src/OrderController.php"]);
    read_a.ir = true;
    let first = ws.run_read_session(read_a, &mut seen);
    assert_eq!(first.exit_code, 0);
    assert!(
        first.emitted_output.contains("$authGuard($req, 'ORDER_VIEW')")
            && first.emitted_output.contains("# [L4-L8]"),
        "first session read did not fold idiom with anchor:\n{}",
        first.emitted_output
    );
    assert!(
        first.emitted_output.contains("// idioms:"),
        "first Tier-B session read missing // idioms: legend:\n{}",
        first.emitted_output
    );
    assert!(
        first.emitted_output.contains("src/BillingController.php"),
        "expected sibling idiom occurrence in also-in:\n{}",
        first.emitted_output
    );

    // Second call in same session: legend omitted because hash unchanged & < 120 KB emitted!
    let read_b = base_read(vec!["src/BillingController.php"]);
    let second = ws.run_read_session(read_b, &mut seen);
    assert_eq!(second.exit_code, 0);
    assert!(
        second.emitted_output.contains("$authGuard($req, 'ORDER_VIEW')"),
        "second session read did not fold idiom:\n{}",
        second.emitted_output
    );
    assert!(
        !second.emitted_output.contains("// idioms:"),
        "second Tier-B session read redundantly re-emitted legend:\n{}",
        second.emitted_output
    );

    // 3. Search matching inside guard block (line 6): matched block MUST stay expanded (Rule 1)!
    let mut s_guard = base_search("auth.denied", vec!["src/OrderController.php"]);
    s_guard.context_lines = Some(3);
    let sg_res = ws.run_search(s_guard);
    assert_eq!(sg_res.exit_code, 0);
    assert!(
        sg_res.emitted_output.contains("auth.denied"),
        "matched search line inside idiom was folded away:\n{}",
        sg_res.emitted_output
    );
}

#[test]
fn render_large_discards_prefix_enforces_512k_line_guard_and_frame_caps() {
    // 1. Oversized (> 2 MiB) file with late slice `:L35000-L35003` works cleanly without buffering 1..34999
    let ws = TempWs::new("large_guard");
    let mut big = String::with_capacity(2_600_000);
    for i in 1..=36_000 {
        big.push_str(&format!("line_{i:05}_padding_for_over_two_megabytes_stream_test_abcdef0123456789\n"));
    }
    ws.write("logs/huge.txt", &big);
    let late = ws.run_read(base_read(vec!["logs/huge.txt:L35000-L35003"]));
    assert_eq!(late.exit_code, 0, "stderr: {}", late.stderr_output);
    assert!(late.emitted_output.contains("line_35000_"), "{}", late.emitted_output);
    assert!(late.emitted_output.contains("line_35003_"), "{}", late.emitted_output);
    assert!(!late.emitted_output.contains("line_34999_"), "{}", late.emitted_output);

    // 2. Single line exceeding 512 KiB inside > 2 MiB file triggers bounded guard cleanly
    let mut huge_line = "x".repeat(600 * 1024);
    huge_line.push('\n');
    for _ in 0..4 {
        huge_line.push_str(&"y".repeat(600 * 1024));
        huge_line.push('\n');
    }
    ws.write("logs/longline.txt", &huge_line);
    let bad = ws.run_read(base_read(vec!["logs/longline.txt:L1-L2"]));
    assert_ne!(bad.exit_code, 0, "expected >512KiB line guard error, got out len={}", bad.emitted_output.len());
    assert!(
        bad.stderr_output.to_ascii_lowercase().contains("512")
            || bad.stderr_output.to_ascii_lowercase().contains("line"),
        "unexpected stderr: {}",
        bad.stderr_output
    );

    // 3. ContextFrameData caps & zero-blank-metadata contract
    let mut frame = ContextFrameData {
        path: "src/app.rs".to_string(),
        line_range: Some((10, 20)),
        lang: Some("rust".to_string()),
        symbol: Some("fn run".to_string()),
        ..ContextFrameData::default()
    };
    let empty_hdr = render_context_frame_header(&frame, FrameHeaderKind::ReadTarget);
    assert_eq!(empty_hdr, "// file: src/app.rs [L10-L20] (rust, fn run)\n");
    assert!(!empty_hdr.contains("none"));

    for i in 1..=7 {
        frame.uses.push(RelationItem { target: format!("u{i}.rs"), tag: None });
        frame.used_by.push(RelationItem { target: format!("c{i}.rs:L{i}"), tag: None });
        frame.also_in.push(SiblingHit {
            path: format!("s{i}.rs"),
            line: i,
            symbol: "run".to_string(),
            kind: RelationKind::DupSymbol,
            detail: None,
            score: 100 - i as u32,
        });
    }
    let capped = render_context_frame_header(&frame, FrameHeaderKind::SearchHit { rank: 1, score: 1500 });
    assert!(capped.contains("// #1 [score=1500] src/app.rs [L10-L20] (rust, fn run)\n"), "{capped}");
    assert!(capped.contains("u4.rs") && !capped.contains("u5.rs") && capped.contains("(+3 more)"), "{capped}");
    assert!(capped.contains("c4.rs:L4") && !capped.contains("c5.rs:L5"), "{capped}");
    assert!(capped.contains("// also-in (7):") && capped.contains("s5.rs:L5") && !capped.contains("s6.rs:L6") && capped.contains("(+2 more)"), "{capped}");

    // 4. Multi-range disjoint late slice + out-of-range past EOF + regex >512KiB line guard
    let multi = ws.run_read(base_read(vec!["logs/huge.txt:L35000-L35001,L35010-L35011"]));
    assert_eq!(multi.exit_code, 0, "stderr: {}", multi.stderr_output);
    assert!(multi.emitted_output.contains("line_35000_") && multi.emitted_output.contains("line_35011_"), "{}", multi.emitted_output);
    assert!(!multi.emitted_output.contains("line_35005_"), "{}", multi.emitted_output);

    let past_eof = ws.run_read(base_read(vec!["logs/huge.txt:L999999-L1000005"]));
    assert_eq!(past_eof.exit_code, 0, "past-EOF should clamp cleanly: {}", past_eof.stderr_output);
    assert!(past_eof.emitted_output.contains("line_36000_"), "{}", past_eof.emitted_output);

    let bad_rx = ws.run_read(base_read(vec!["logs/longline.txt:/xxxx/"]));
    assert_ne!(bad_rx.exit_code, 0, "regex stream >512KiB line must fail cleanly");
}

#[test]
fn adversarial_data_bridges_low_churn_git_non_ascii_and_ir_guard_fallback() {
    clear_git_meta_cache();
    let ws = TempWs::new("adv_bridges_git");
    ws.init_git();

    // 1. Prisma + SQL + GraphQL cross-language bridges appear with tags in search & read
    ws.write(
        "prisma/schema.prisma",
        "model Invoice {\n  id Int @id\n  total Int\n  @@map(\"invoices\")\n}\n",
    );
    ws.write(
        "db/schema.sql",
        "CREATE TABLE audit_events (\n  id INT PRIMARY KEY,\n  payload TEXT\n);\n",
    );
    ws.write(
        "graphql/schema.graphql",
        "type OrderSummary {\n  id: ID!\n  total: Int!\n}\n",
    );
    ws.write(
        "src/repo.ts",
        concat!(
            "export async function loadInvoice(prisma: any, db: any) {\n",
            "  const inv = await prisma.invoice.findMany({ where: { total: 100 } });\n",
            "  const logs = await db.query(\"SELECT id FROM audit_events WHERE id = 1\");\n",
            "  const q = gql`fragment F on OrderSummary { id total }`;\n",
            "  return { inv, logs, q };\n",
            "}\n",
        ),
    );
    // Low churn (1 commit) with multi-byte UTF-8 subject > 52 chars
    ws.git(&["add", "."]);
    ws.git(&[
        "commit",
        "-q",
        "-m",
        "résumé café naïve — première révision très longue dépassant cinquante deux caractères 🚀",
    ]);

    let r_repo = ws.run_read(base_read(vec!["src/repo.ts:loadInvoice"]));
    assert_eq!(r_repo.exit_code, 0, "stderr: {}", r_repo.stderr_output);
    assert!(
        r_repo.emitted_output.contains("[prisma-client]"),
        "missing [prisma-client] bridge tag:\n{}",
        r_repo.emitted_output
    );
    assert!(
        r_repo.emitted_output.contains("[sql-query]"),
        "missing [sql-query] bridge tag:\n{}",
        r_repo.emitted_output
    );
    assert!(
        r_repo.emitted_output.contains("[graphql]"),
        "missing [graphql] bridge tag:\n{}",
        r_repo.emitted_output
    );
    // Step 31 F05: 1-commit clean `read` AND `search` omit stale `// git:` noise;
    // >= 2-commit (or dirty) files emit 1-line `// git:` with UTF-8 subject truncation.
    assert!(!r_repo.emitted_output.contains("// git"), "1-commit clean read must omit // git:\n{}", r_repo.emitted_output);
    assert!(!r_repo.emitted_output.contains("//   1. "), "low-churn wrongly expanded:\n{}", r_repo.emitted_output);
    let s_repo_quiet = ws.run_search(base_search("findMany", vec!["src/repo.ts"]));
    assert!(!s_repo_quiet.emitted_output.contains("// git"), "1-commit clean search must omit stale // git:\n{}", s_repo_quiet.emitted_output);
    ws.write(
        "src/repo.ts",
        concat!(
            "export async function loadInvoice(prisma: any, db: any) {\n",
            "  const inv = await prisma.invoice.findMany({ where: { total: 200 } });\n",
            "  const logs = await db.query(\"SELECT id FROM audit_events WHERE id = 1\");\n",
            "  const q = gql`fragment F on OrderSummary { id total }`;\n",
            "  return { inv, logs, q };\n",
            "}\n",
        ),
    );
    ws.git(&["add", "."]);
    ws.git(&[
        "commit",
        "-q",
        "-m",
        "résumé café naïve — deuxième révision très longue dépassant cinquante deux caractères 🚀",
    ]);
    let s_repo = ws.run_search(base_search("findMany", vec!["src/repo.ts"]));
    assert!(s_repo.emitted_output.contains("// git: "), "2-commit search must keep 1-line // git: with UTF-8 subject:\n{}", s_repo.emitted_output);

    // Search with `--raw` via `read --search --raw` suppresses git & relation headers
    let mut raw_search = base_read(vec!["src/repo.ts"]);
    raw_search.search = Some("findMany".to_string());
    raw_search.raw = true;
    let raw_s_res = ws.run_read(raw_search);
    assert_eq!(raw_s_res.exit_code, 0);
    assert!(!raw_s_res.emitted_output.contains("// git"), "{}", raw_s_res.emitted_output);
    assert!(!raw_s_res.emitted_output.contains("// uses:"), "{}", raw_s_res.emitted_output);

    // 2. Non-vacuous ir_quality_guard check: verify `ir_quality_guard` rejects bloated `raw "` output
    let bloated_native = "x";
    let bloated_ir = "raw \"xxxxxxxxxxxxxxxxxxxx\"";
    assert!(!aice_aice_ir::ir_quality_guard(bloated_native, bloated_ir));
    assert!(aice_aice_ir::ir_quality_guard("let x = 1;", "x := 1"));
}

#[test]
fn adversarial_idioms_tier_a_pinned_tier_b_compaction_hash_and_rule2_reject() {
    let ws = TempWs::new("adv_idioms");
    let guard_tpl = concat!(
        "if (!$req->isGranted($role)) {\n",
        "    $this->auditLogger->warning('access_denied', ['role' => $role, 'path' => $req->getPathInfo()]);\n",
        "    $this->metrics->increment('auth.denied', ['role' => $role]);\n",
        "    throw new AccessDeniedHttpException('Missing permission: ' . $role);\n",
        "}",
    )
    .replace('\n', "\\n");

    // Tier-A pinned + tiny 1-line anti-pattern (Rule 2 must reject tiny 1-liner!)
    ws.write(
        ".aice-idioms.json",
        &format!(
            r#"{{
  "enabled": true,
  "idioms": {{
    "authGuard": {{
      "params": ["req", "role"],
      "template": "{guard_tpl}",
      "tier": "pinned",
      "languages": ["php"]
    }},
    "tinyRet": {{
      "params": ["x"],
      "template": "return $x;",
      "tier": "local",
      "languages": ["php"]
    }}
  }}
}}"#
        ),
    );
    let php_src = concat!(
        "<?php\n",
        "class ApiController {\n",
        "    public function index($req) {\n",
        "        if (!$req->isGranted('API_READ')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'API_READ', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'API_READ']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'API_READ');\n",
        "        }\n",
        "        $out = 42;\n",
        "        return $out;\n",
        "    }\n",
        "}\n",
    );
    ws.write("src/ApiController.php", php_src);

    let mut seen: SeenIdiomsMap = SeenIdiomsMap::new();
    let gov = authorize(PipelineRequest::new(
        base_read(vec!["src/ApiController.php"]),
        ws.root.clone(),
        OutputSurface::Mcp,
    ))
    .expect("auth");
    let pinned_res =
        execute_batch_read_with_session(gov.state(), gov.op(), Some(&mut seen)).expect("read");
    assert_eq!(pinned_res.exit_code, 0);
    assert!(
        pinned_res.emitted_output.contains("$authGuard($req, 'API_READ')"),
        "Tier-A pinned failed to fold:\n{}",
        pinned_res.emitted_output
    );
    assert!(
        !pinned_res.emitted_output.contains("// idioms:"),
        "Tier-A pinned must emit ZERO legend:\n{}",
        pinned_res.emitted_output
    );
    assert!(
        !pinned_res.emitted_output.contains("$tinyRet("),
        "Rule 2 failed to reject tiny 1-line idiom:\n{}",
        pinned_res.emitted_output
    );

    // Search with -C 6 matching `$out = 42;` folds surrounding unprotected guard while preserving matched line!
    let mut s_op = base_search("42", vec!["src/ApiController.php"]);
    s_op.context_lines = Some(6);
    let s_gov = authorize(PipelineRequest::new(s_op.clone(), ws.root.clone(), OutputSurface::Mcp))
        .expect("auth search");
    let s_res = execute_search_with_session(s_gov.state(), &s_op, Some(&mut seen)).expect("search");
    assert_eq!(s_res.exit_code, 0);
    assert!(s_res.emitted_output.contains("42"), "matched line dropped:\n{}", s_res.emitted_output);
    assert!(
        s_res.emitted_output.contains("$authGuard($req, 'API_READ')"),
        "surrounding unprotected idiom did not fold on search:\n{}",
        s_res.emitted_output
    );

    // Tier-B break-even + session caching + compaction threshold (>120 KB) re-emission!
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
    let php_two_occ = concat!(
        "<?php\n",
        "class MultiController {\n",
        "    public function index($req) {\n",
        "        if (!$req->isGranted('API_READ')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'API_READ', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'API_READ']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'API_READ');\n",
        "        }\n",
        "        return 1;\n",
        "    }\n",
        "    public function create($req) {\n",
        "        if (!$req->isGranted('API_WRITE')) {\n",
        "            $this->auditLogger->warning('access_denied', ['role' => 'API_WRITE', 'path' => $req->getPathInfo()]);\n",
        "            $this->metrics->increment('auth.denied', ['role' => 'API_WRITE']);\n",
        "            throw new AccessDeniedHttpException('Missing permission: ' . 'API_WRITE');\n",
        "        }\n",
        "        return 2;\n",
        "    }\n",
        "}\n",
    );
    ws.write("src/MultiController.php", php_two_occ);

    let mut seen_b: SeenIdiomsMap = SeenIdiomsMap::new();
    // Cold 1-occurrence file honestly rejected by Rule 2 (1 * (R-c) <= D)
    let r_cold_one = ws.run_read_session(base_read(vec!["src/ApiController.php"]), &mut seen_b);
    assert!(!r_cold_one.emitted_output.contains("$authGuard("), "Rule 2 should reject cold k=1:\n{}", r_cold_one.emitted_output);

    // Cold 2-occurrence file passes Rule 2 (2 * (R-c) > D) and emits legend once
    let r1 = ws.run_read_session(base_read(vec!["src/MultiController.php"]), &mut seen_b);
    assert!(r1.emitted_output.contains("// idioms:"), "first Tier-B k=2 missing legend:\n{}", r1.emitted_output);
    assert!(r1.emitted_output.contains("$authGuard($req, 'API_READ')"), "{}", r1.emitted_output);

    // Warm 1-occurrence file now folds with D = 0 and ZERO repeat legend!
    let r2 = ws.run_read_session(base_read(vec!["src/ApiController.php"]), &mut seen_b);
    assert!(r2.emitted_output.contains("$authGuard($req, 'API_READ')"), "warm k=1 should fold:\n{}", r2.emitted_output);
    assert!(!r2.emitted_output.contains("// idioms:"), "warm Tier-B repeated legend:\n{}", r2.emitted_output);

    // Simulate > 120 KB emitted in session -> compaction safety MUST re-emit legend!
    for (_, bytes) in seen_b.values_mut() {
        *bytes = 130 * 1024;
    }
    let r3 = ws.run_read_session(base_read(vec!["src/MultiController.php"]), &mut seen_b);
    assert!(
        r3.emitted_output.contains("// idioms:"),
        "compaction threshold >= 120KB did not re-emit Tier-B legend:\n{}",
        r3.emitted_output
    );
}

#[test]
fn redteam_36_windowed_idiom_fallback_no_ghost_blanks_prefix_kept_exact_also_in_and_raw_search() {
    // 1. Class-scope/non-statement idiom in search MUST stay windowed (no full-file dump),
    //    must NOT emit ghost `L<n>: ` blanks, and single-line fn prefix must survive IR restoration.
    let ws = TempWs::new("rt36_idiom_search");
    let yaml_block = concat!(
        "  timeout: 30s\n",
        "  retries: 5\n",
        "  backoff: exponential\n",
        "  jitter: enabled",
    )
    .replace('\n', "\\n");
    let guard_tpl = concat!(
        "if (!$req->isGranted($role)) {\n",
        "    $this->auditLogger->warning('access_denied', ['role' => $role, 'path' => $req->getPathInfo()]);\n",
        "    $this->metrics->increment('auth.denied', ['role' => $role]);\n",
        "    throw new AccessDeniedHttpException('Missing permission: ' . $role);\n",
        "}",
    )
    .replace('\n', "\\n");
    ws.write(
        ".aice-idioms.json",
        &format!(
            r#"{{
  "enabled": true,
  "idioms": {{
    "retryPolicy": {{
      "params": [],
      "template": "{yaml_block}",
      "tier": "pinned",
      "languages": ["yaml"]
    }},
    "authGuard": {{
      "params": ["req", "role"],
      "template": "{guard_tpl}",
      "tier": "pinned",
      "languages": ["php"]
    }}
  }}
}}"#
        ),
    );
    let mut yml = String::from("service_a:\n  timeout: 30s\n  retries: 5\n  backoff: exponential\n  jitter: enabled\n  endpoint: MATCH_HERE\n");
    for i in 1..=30 {
        yml.push_str(&format!("tail_section_{i}:\n  unrelated_marker_{i}: value_{i}\n"));
    }
    ws.write("config/app.yaml", &yml);

    let mut s_yml = base_search("MATCH_HERE", vec!["config/app.yaml"]);
    s_yml.context_lines = Some(5);
    let yml_res = ws.run_search(s_yml);
    assert_eq!(yml_res.exit_code, 0, "stderr: {}", yml_res.stderr_output);
    assert!(yml_res.emitted_output.contains("MATCH_HERE"), "{}", yml_res.emitted_output);
    assert!(
        !yml_res.emitted_output.contains("unrelated_marker_25"),
        "search idiom fallback dumped entire unwindowed file:\n{}",
        yml_res.emitted_output
    );
    for ghost in ["  L3: \n", "  L4: \n", "  L5: \n"] {
        assert!(
            !yml_res.emitted_output.contains(ghost),
            "ghost blank line '{ghost}' leaked after folded idiom:\n{}",
            yml_res.emitted_output
        );
    }

    // Class-header PHP properties idiom (sentinel invalid at class member scope -> triggers windowed fallback!)
    let prop_tpl = concat!(
        "private LoggerInterface $logger;\n",
        "private MetricsClient $metrics;\n",
        "private FeatureFlags $flags;\n",
        "private ClockInterface $clock;",
    )
    .replace('\n', "\\n");
    ws.write(
        ".aice-idioms.json",
        &format!(
            r#"{{
  "enabled": true,
  "idioms": {{
    "retryPolicy": {{
      "params": [],
      "template": "{yaml_block}",
      "tier": "pinned",
      "languages": ["yaml"]
    }},
    "authGuard": {{
      "params": ["req", "role"],
      "template": "{guard_tpl}",
      "tier": "pinned",
      "languages": ["php"]
    }},
    "commonDeps": {{
      "params": [],
      "template": "{prop_tpl}",
      "tier": "pinned",
      "languages": ["php"]
    }}
  }}
}}"#
        ),
    );
    let mut php_cls = String::from(concat!(
        "<?php\n",
        "class HeavyService {\n",
        "    private LoggerInterface $logger;\n",
        "    private MetricsClient $metrics;\n",
        "    private FeatureFlags $flags;\n",
        "    private ClockInterface $clock;\n",
        "    public function needleTarget(): int { return 777; }\n",
    ));
    for i in 1..=30 {
        php_cls.push_str(&format!("    public function farMethod{i}(): int {{ return {i}; }}\n"));
    }
    php_cls.push_str("}\n");
    ws.write("src/HeavyService.php", &php_cls);

    let mut s_cls = base_search("needleTarget", vec!["src/HeavyService.php"]);
    s_cls.context_lines = Some(5);
    let cls_res = ws.run_search(s_cls);
    assert_eq!(cls_res.exit_code, 0);
    assert!(cls_res.emitted_output.contains("needleTarget"), "{}", cls_res.emitted_output);
    assert!(
        !cls_res.emitted_output.contains("farMethod25"),
        "class-scope idiom fallback dumped unwindowed file:\n{}",
        cls_res.emitted_output
    );

    // Single-statement PHP method whose ONLY body is the folded idiom must NOT delete `fn checkOnly`!
    ws.write(
        "src/GuardOnly.php",
        concat!(
            "<?php\n",
            "class GuardOnly {\n",
            "    public function checkOnly($req) {\n",
            "        if (!$req->isGranted('ADMIN')) {\n",
            "            $this->auditLogger->warning('access_denied', ['role' => 'ADMIN', 'path' => $req->getPathInfo()]);\n",
            "            $this->metrics->increment('auth.denied', ['role' => 'ADMIN']);\n",
            "            throw new AccessDeniedHttpException('Missing permission: ' . 'ADMIN');\n",
            "        }\n",
            "    }\n",
            "}\n",
        ),
    );
    let go_res = ws.run_read(base_read(vec!["src/GuardOnly.php"]));
    assert_eq!(go_res.exit_code, 0);
    assert!(
        go_res.emitted_output.contains("checkOnly"),
        "single-statement fn signature prefix was deleted during sentinel restore:\n{}",
        go_res.emitted_output
    );
    assert!(
        go_res.emitted_output.contains("$authGuard($req, 'ADMIN')"),
        "idiom not folded:\n{}",
        go_res.emitted_output
    );

    // 2. Exact `also-in` count across 14 duplicate-symbol files (zero double-counting!)
    let ws_dup = TempWs::new("rt36_exact_also_in");
    for i in 0..14 {
        ws_dup.write(
            &format!("src/mod_{i:02}.rs"),
            &format!("pub fn compute_vat(x: i32) -> i32 {{ x + {i} }}\n"),
        );
    }
    let dup_res = ws_dup.run_search(base_search("compute_vat", vec!["src/mod_00.rs"]));
    assert_eq!(dup_res.exit_code, 0);
    assert!(
        dup_res.emitted_output.contains("// also-in (13):"),
        "expected exact 13 siblings (not double-counted overflow):\n{}",
        dup_res.emitted_output
    );
    assert!(
        dup_res.emitted_output.contains("(+8 more)"),
        "expected exact (+8 more) for 13 - 5:\n{}",
        dup_res.emitted_output
    );

    // 3. `aice read --search <pat> --raw` MUST emit verbatim native syntax (no AICE IR transpilation!)
    let ws_raw = TempWs::new("rt36_raw_search");
    ws_raw.write(
        "src/calc.ts",
        "export function calcTax(price: number): number {\n  const rate = 0.2;\n  return price * rate;\n}\n",
    );
    let mut raw_op = base_read(vec!["src/calc.ts"]);
    raw_op.search = Some("calcTax".to_string());
    raw_op.context_lines = Some(2);
    raw_op.raw = true;
    let raw_res = ws_raw.run_read(raw_op);
    assert_eq!(raw_res.exit_code, 0);
    assert!(
        raw_res.emitted_output.contains("export function calcTax(price: number): number {"),
        "read --search --raw transpiled to AICE IR instead of raw native:\n{}",
        raw_res.emitted_output
    );
    assert!(
        !raw_res.emitted_output.contains("pub fn calcTax") && !raw_res.emitted_output.contains("rate :="),
        "AICE IR leaked into --raw search:\n{}",
        raw_res.emitted_output
    );
}
