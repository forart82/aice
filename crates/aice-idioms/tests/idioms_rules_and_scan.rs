use std::collections::HashMap;
use std::path::PathBuf;

use aice_idioms::{
    COMPACTION_REEMIT_BYTES, FoldOpts, IdiomSet, IdiomTier, ScanConfig, count_bpe_tokens,
    expand_idioms, find_sibling_idiom_occurrences, fold_text, format_pinned_idiom_table,
    index_idiom_occurrences, load_project_idioms, merge_idiom_sets, parse_idioms_json,
    parse_legacy_config_idioms, scan_boilerplate_candidates,
};

fn php_auth_guard_template() -> &'static str {
    concat!(
        "if (!$req->isGranted($role)) {\n",
        "    $this->auditLogger->warning('access_denied', ['role' => $role, 'path' => $req->getPathInfo()]);\n",
        "    $this->metrics->increment('auth.denied', ['role' => $role]);\n",
        "    throw new AccessDeniedHttpException('Missing permission: ' . $role);\n",
        "}",
    )
}

fn php_controller_sample() -> String {
    "<?php\nclass OrderController {\n    public function show(Request $req, Order $order): Response {\n        if (!$req->isGranted('ORDER_VIEW')) {\n            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_VIEW', 'path' => $req->getPathInfo()]);\n            $this->metrics->increment('auth.denied', ['role' => 'ORDER_VIEW']);\n            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_VIEW');\n        }\n        $totalAmount = $this->taxCalc->computeVat($order->subtotal);\n        return $this->render('order/show.html.twig', ['totalAmount' => $totalAmount]);\n    }\n    public function edit(Request $req, Order $order): Response {\n        if (!$req->isGranted('ORDER_EDIT')) {\n            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_EDIT', 'path' => $req->getPathInfo()]);\n            $this->metrics->increment('auth.denied', ['role' => 'ORDER_EDIT']);\n            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_EDIT');\n        }\n        return $this->render('order/edit.html.twig', ['order' => $order]);\n    }\n    public function delete(Request $req, Order $order): Response {\n        if (!$req->isGranted('ORDER_DELETE')) {\n            $this->auditLogger->warning('access_denied', ['role' => 'ORDER_DELETE', 'path' => $req->getPathInfo()]);\n            $this->metrics->increment('auth.denied', ['role' => 'ORDER_DELETE']);\n            throw new AccessDeniedHttpException('Missing permission: ' . 'ORDER_DELETE');\n        }\n        return $this->redirectToRoute('order_index');\n    }\n}\n".to_string()
}

fn make_auth_set(tier: &str) -> IdiomSet {
    let tpl_json = php_auth_guard_template().replace('\n', "\\n");
    let raw = format!(
        r#"{{
  // JSONC comment supported
  "enabled": true,
  "idioms": {{
    "authGuard": {{
      "params": [{{ "name": "req", "type": "Request" }}, "role"],
      "template": "{tpl_json}",
      "tier": "{tier}",
      "languages": ["php"],
      "description": "Deny unauthorized requests with audit log + metric",
      "occurrences": 8,
      "tokensPerOccurrenceSaved": 48,
      "netTokenSavings": 384
    }}
  }}
}}"#
    );
    parse_idioms_json(&raw).expect("parse authGuard idioms")
}

#[test]
fn schema_parses_full_shorthand_legacy_and_disk_merge() {
    // 1. Shorthand signature key + positional $0/$1 + named {x}
    let shorthand = r#"{
        "$guard(req, role)": "if (!{req}.ok({role})) {\n  throw new Error({role});\n}",
        "logErr": "if err != nil {\n  log.Printf($0, $1)\n  return $1\n}"
    }"#;
    let set = parse_idioms_json(shorthand).expect("parse shorthand");
    assert!(set.enabled);
    assert_eq!(set.idioms.len(), 2);
    let g = set.get("guard").expect("$guard");
    assert_eq!(g.name, "$guard");
    assert_eq!(g.params.len(), 2);
    assert_eq!(g.params[0].name, "req");
    let le = set.get("$logErr").expect("$logErr");
    assert_eq!(le.params.len(), 2);
    assert_eq!(le.params[0].name, "$0");

    // 2. Legacy aice.config.json idiomsEnabled: false disables idioms
    let legacy_off = r#"{ "enabled": true, "idiomsEnabled": false, "idioms": { "a": "x\ny\nz" } }"#;
    let off_set = parse_legacy_config_idioms(legacy_off).expect("parse legacy off");
    assert!(!off_set.enabled);

    // 3. Merge overlay + read-only disk load on temp dir
    let dir: PathBuf = std::env::temp_dir().join(format!("aice_idioms_schema_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("aice.config.json"),
        r#"{ "idiomsEnabled": true, "idioms": { "baseOne": "line1\nline2\nline3" } }"#,
    )
    .unwrap();
    std::fs::write(
        dir.join(".aice-idioms.json"),
        r#"{ "idioms": { "overlayTwo": { "template": "a\nb\nc", "tier": "pinned" } } }"#,
    )
    .unwrap();
    let loaded = load_project_idioms(&dir).expect("load_project_idioms");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(loaded.enabled);
    assert!(loaded.get("$baseOne").is_some());
    assert_eq!(loaded.get("$overlayTwo").unwrap().tier, IdiomTier::Pinned);

    // 4. Malformed JSON returns Err (never panics)
    assert!(parse_idioms_json("{ broken json").is_err());

    // 5. Merge override replaces same-name definition
    let merged = merge_idiom_sets(make_auth_set("local"), make_auth_set("pinned"));
    assert_eq!(merged.get("$authGuard").unwrap().tier, IdiomTier::Pinned);
}

#[test]
fn rule1_never_folds_protected_active_targets_and_emits_exact_line_anchors() {
    let set = make_auth_set("pinned");
    let src = php_controller_sample();

    // First authGuard is at L4-L8, second is at L13-L17, third is at L21-L25.
    // Protect line 6 (inside first authGuard) and line 25 (exact boundary end of third authGuard).
    let protected = [(6usize, 6usize), (25usize, 25usize)];
    let mut opts = FoldOpts::stateless(Some("php"), &protected);
    let res = fold_text(&src, &set, &mut opts);

    assert_eq!(res.folded_count, 1, "only middle unprotected guard should fold:\n{}", res.text);
    assert!(res.text.contains("Missing permission: ' . 'ORDER_VIEW'"), "protected block 1 was folded!\n{}", res.text);
    assert!(res.text.contains("Missing permission: ' . 'ORDER_DELETE'"), "boundary-protected block 3 was folded!\n{}", res.text);
    assert!(
        res.text.contains("        $authGuard($req, 'ORDER_EDIT')  # [L13-L17]"),
        "missing exact anchor on folded block 2:\n{}",
        res.text
    );
    assert!(res.legend_line.is_none(), "Tier-A pinned must not emit legend");

    // Non-1 base_line shifts anchors accurately (e.g., slice starting at L40).
    let mut slice_opts = FoldOpts::stateless(Some("php"), &[(45, 45)]);
    slice_opts.base_line = 40;
    let slice_res = fold_text(&src, &set, &mut slice_opts);
    // Block 1 at L43-L47 overlaps protected (45,45) -> stays expanded; Block 2 at L52-L56 folds!
    assert!(slice_res.text.contains("# [L52-L56]"), "shifted anchor wrong:\n{}", slice_res.text);
    assert!(slice_res.text.contains("ORDER_VIEW"), "shifted protected block was folded!\n{}", slice_res.text);
}

#[test]
fn rule2_bpe_breakeven_rejects_tiny_1liners_and_single_stateless_local() {
    // Adversarial 1-liner: even as Tier-A pinned (D=0), `$clamp(x, 0, 100)  # [L2]` loses to BPE `$` splitting.
    let tiny = parse_idioms_json(
        r#"{ "idioms": { "clamp": { "params": ["x", "lo", "hi"], "template": "{x}.clamp({lo}, {hi})", "tier": "pinned" } } }"#,
    )
    .unwrap();
    let rs = "fn f(x: i32) -> i32 {\n    x.clamp(0, 100)\n}\n";
    let mut opts = FoldOpts::stateless(Some("rust"), &[]);
    let res = fold_text(rs, &tiny, &mut opts);
    assert_eq!(res.folded_count, 0, "tiny 1-liner should be rejected by BPE gate:\n{}", res.text);
    assert_eq!(res.text, rs);

    // Stateless CLI (session_seen=None) with k=1 Tier-B Local idiom MUST be rejected (R - c <= D).
    let local_set = make_auth_set("local");
    let single_occ = format!(
        "<?php\nfunction onlyOne(Request $req): void {{\n    {}\n}}\n",
        php_auth_guard_template().replace("$role", "'ORDER_VIEW'").replace('\n', "\n    ")
    );
    let mut cli_one = FoldOpts::stateless(Some("php"), &[]);
    let res_one = fold_text(&single_occ, &local_set, &mut cli_one);
    assert_eq!(res_one.folded_count, 0, "k=1 stateless Tier-B must fail break-even:\n{}", res_one.text);
    assert!(res_one.legend_line.is_none());

    // Stateless CLI with k=3 occurrences of the same Tier-B Local idiom beats D -> folds with net savings!
    let full = php_controller_sample();
    let mut cli_three = FoldOpts::stateless(Some("php"), &[]);
    let res_three = fold_text(&full, &local_set, &mut cli_three);
    assert_eq!(res_three.folded_count, 3, "k=3 stateless Tier-B should fold:\n{}", res_three.text);
    assert!(res_three.legend_line.as_deref().is_some_and(|l| l.starts_with("// idioms: $authGuard(")));
    assert!(res_three.net_tokens_saved > 0, "expected real BPE savings, got {}", res_three.net_tokens_saved);
}

#[test]
fn rule3_tier_a_prefix_table_and_tier_b_mcp_session_hash_and_compaction() {
    // Tier-A pinned table respects 150-token cap.
    let pinned_set = make_auth_set("pinned");
    let table = format_pinned_idiom_table(&pinned_set, 150).expect("pinned table");
    assert!(table.contains("$authGuard(req, role)"), "{table}");
    assert!(count_bpe_tokens(&table) <= 150, "table exceeded 150 BPE tokens: {}", count_bpe_tokens(&table));

    // Tier-B MCP session tracking: emit legend once, omit on later calls, re-emit on hash change or >= 120 KB.
    let local_set = make_auth_set("local");
    let full = php_controller_sample();
    let single = format!(
        "<?php\nfunction singleCall(Request $req): void {{\n    {}\n}}\n",
        php_auth_guard_template().replace("$role", "'VIEW'").replace('\n', "\n    ")
    );
    let mut seen: HashMap<String, (u64, usize)> = HashMap::new();

    // Call 1 (3 occurrences -> pays D, emits legend once, records hash in seen)
    let mut o1 = FoldOpts {
        lang: Some("php"),
        protected_lines: &[],
        base_line: 1,
        emit_line_anchors: true,
        session_seen: Some(&mut seen),
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let r1 = fold_text(&full, &local_set, &mut o1);
    assert_eq!(r1.folded_count, 3);
    assert!(r1.legend_line.is_some(), "Call 1 must emit Tier-B legend");
    assert!(seen.contains_key("$authGuard"));

    // Call 2 (only 1 occurrence -> already seen in session, so D=0 -> folds with NO repeat legend!)
    let mut o2 = FoldOpts {
        lang: Some("php"),
        protected_lines: &[],
        base_line: 1,
        emit_line_anchors: true,
        session_seen: Some(&mut seen),
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let r2 = fold_text(&single, &local_set, &mut o2);
    assert_eq!(r2.folded_count, 1, "already-seen Tier-B should fold k=1 with D=0");
    assert!(r2.legend_line.is_none(), "Call 2 must NOT repeat Tier-B legend");

    // Call 3: simulate >= 120 KB emitted session output (compaction threshold) -> must re-emit legend!
    if let Some(entry) = seen.get_mut("$authGuard") {
        entry.1 = COMPACTION_REEMIT_BYTES + 1;
    }
    let mut o3 = FoldOpts {
        lang: Some("php"),
        protected_lines: &[],
        base_line: 1,
        emit_line_anchors: true,
        session_seen: Some(&mut seen),
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let r3 = fold_text(&full, &local_set, &mut o3);
    assert_eq!(r3.folded_count, 3);
    assert!(r3.legend_line.is_some(), "compaction threshold >= 120KB must re-emit legend");
    assert_eq!(seen.get("$authGuard").unwrap().1, 0, "counter resets after re-emit");

    // Call 4: hash change (definition edited) must also trigger re-emission!
    if let Some(entry) = seen.get_mut("$authGuard") {
        entry.0 ^= 0xDEAD_BEEF;
    }
    let mut o4 = FoldOpts {
        lang: Some("php"),
        protected_lines: &[],
        base_line: 1,
        emit_line_anchors: true,
        session_seen: Some(&mut seen),
        compaction_threshold_bytes: COMPACTION_REEMIT_BYTES,
    };
    let r4 = fold_text(&full, &local_set, &mut o4);
    assert!(r4.legend_line.is_some(), "hash change must re-emit legend");
    assert_eq!(seen.get("$authGuard").unwrap().0, local_set.get("$authGuard").unwrap().content_hash);
}

#[test]
fn rule4_expand_restores_exact_native_code_and_protects_strings_comments_and_php_vars() {
    let set = make_auth_set("pinned");
    let orig = php_controller_sample();

    // Roundtrip: fold -> expand must restore byte-for-byte identical native PHP!
    let mut opts = FoldOpts::stateless(Some("php"), &[]);
    let folded = fold_text(&orig, &set, &mut opts);
    assert_eq!(folded.folded_count, 3);
    assert!(folded.text.contains("$authGuard($req, 'ORDER_VIEW')  # [L4-L8]"));

    let expanded = expand_idioms(&folded.text, &set, Some("php"));
    assert_eq!(expanded.expanded_count, 3);
    assert_eq!(expanded.text, orig, "fold -> expand did not restore exact native code!");

    // Adversarial safety: strings, comments, PHP vars, arity mismatch, and nested commas in args.
    let hostile = concat!(
        "<?php\n",
        "// Do not expand $authGuard($req, 'COMMENT_ROLE') here\n",
        "$msg = \"literal $authGuard($req, 'STRING_ROLE') stays\";\n",
        "$user = $this->findUser($id);\n",
        "$badArity = $authGuard($req);\n",
        "    $authGuard($req, 'ROLE_ADMIN,SUPER')  # [L10-L14]\n",
    );
    let exp = expand_idioms(hostile, &set, Some("php"));
    assert_eq!(exp.expanded_count, 1, "only the 1 real call should expand:\n{}", exp.text);
    assert!(exp.text.contains("// Do not expand $authGuard($req, 'COMMENT_ROLE') here"));
    assert!(exp.text.contains("\"literal $authGuard($req, 'STRING_ROLE') stays\""));
    assert!(exp.text.contains("$user = $this->findUser($id);"));
    assert!(exp.text.contains("$badArity = $authGuard($req);"));
    assert!(exp.text.contains("'ROLE_ADMIN,SUPER'"), "quoted comma inside arg mangled:\n{}", exp.text);
    assert!(!exp.text.contains("# [L10-L14]"), "copied line anchor leaked into native code:\n{}", exp.text);
}

#[test]
fn scanner_discovers_multiline_boilerplate_and_occurrence_index_feeds_also_in() {
    let f1 = r#"func handleOrder(ctx context.Context, req *Request) error {
    span := trace.Start(ctx, "order.handle")
    defer span.End()
    if !req.IsAuthenticated() {
        logger.Warn("unauthorized_request", "route", "order.handle")
        metrics.Inc("auth.denied", "order.handle")
        return ErrUnauthorized
    }
    return processOrder(req)
}
"#;
    let f2 = r#"func handleInvoice(ctx context.Context, req *Request) error {
    span := trace.Start(ctx, "invoice.handle")
    defer span.End()
    if !req.IsAuthenticated() {
        logger.Warn("unauthorized_request", "route", "invoice.handle")
        metrics.Inc("auth.denied", "invoice.handle")
        return ErrUnauthorized
    }
    return processInvoice(req)
}
"#;
    let f3 = r#"func handleAdmin(ctx context.Context, req *Request) error {
    span := trace.Start(ctx, "admin.handle")
    defer span.End()
    if !req.IsAuthenticated() {
        logger.Warn("unauthorized_request", "route", "admin.handle")
        metrics.Inc("auth.denied", "admin.handle")
        return ErrUnauthorized
    }
    return processAdmin(req)
}
"#;
    // Tiny 2-line repeated block must be ignored (< 5 lines).
    let tiny_noise = "x := 1\ny := 2\nx := 1\ny := 2\nx := 1\ny := 2\n";
    let files = [
        ("internal/order.go", f1),
        ("internal/invoice.go", f2),
        ("internal/admin.go", f3),
        ("internal/noise.go", tiny_noise),
    ];

    let cands = scan_boilerplate_candidates(&files, &ScanConfig::default());
    assert!(!cands.is_empty(), "scanner should discover 7-line Go auth/trace boilerplate");
    let top = &cands[0];
    assert!((5..=25).contains(&top.line_count), "line_count={}", top.line_count);
    assert_eq!(top.occurrences, 3);
    assert!(top.tokens_saved_per_occ >= 15, "saved={}", top.tokens_saved_per_occ);
    assert_eq!(top.params, vec!["p0".to_string()], "varying route string should become {{p0}}: {:?}", top.params);
    assert!(top.template.contains("{p0}"), "{}", top.template);

    // Occurrence index feeds `also-in` siblings with cap + overflow.
    let set = make_auth_set("pinned");
    let ctrl_a = php_controller_sample();
    let ctrl_b = php_controller_sample();
    let ws_files = [
        ("src/Controller/OrderController.php", ctrl_a.as_str()),
        ("src/Controller/AdminOrderController.php", ctrl_b.as_str()),
    ];
    let idx = index_idiom_occurrences(&ws_files, &set);
    assert_eq!(idx.get("$authGuard").map(Vec::len), Some(6));
    let (siblings, overflow) = find_sibling_idiom_occurrences(
        &idx,
        "$authGuard",
        "src/Controller/OrderController.php",
        Some((4, 8)),
        3,
    );
    assert_eq!(siblings.len(), 3);
    assert_eq!(overflow, 2, "5 other occurrences capped at 3 -> overflow=2");
    assert!(siblings.iter().all(|s| !(s.file == "src/Controller/OrderController.php" && s.start_line == 4)));
}

#[test]
fn multilang_rust_ts_python_roundtrip_and_adversarial_recursion_and_boundary_hygiene() {
    // Rust, TypeScript, and Python real boilerplate idioms fold & expand cleanly with language filtering.
    let raw = r#"{
  "enabled": true,
  "idioms": {
    "rsRetry": {
      "params": ["op", "label"],
      "template": "for attempt in 0..3 {\n    match {op} {\n        Ok(val) => return Ok(val),\n        Err(err) if attempt == 2 => return Err(format!(\"{}: {}\", {label}, err)),\n        Err(_) => continue,\n    }\n}",
      "tier": "pinned",
      "languages": ["rust"]
    },
    "tsValidate": {
      "params": ["schema", "payload"],
      "template": "const parsed = {schema}.safeParse({payload});\nif (!parsed.success) {\n  logger.warn('validation_failed', { issues: parsed.error.issues });\n  return NextResponse.json({ error: parsed.error.flatten() }, { status: 400 });\n}",
      "tier": "pinned",
      "languages": ["typescript"]
    },
    "pyTx": {
      "params": ["session", "op"],
      "template": "try:\n    {session}.begin()\n    result = {op}\n    {session}.commit()\nexcept Exception as exc:\n    {session}.rollback()\n    raise exc",
      "tier": "pinned",
      "languages": ["python"]
    },
    "selfLoop": {
      "params": ["x"],
      "template": "$selfLoop({x})",
      "tier": "pinned"
    }
  }
}"#;
    let set = parse_idioms_json(raw).unwrap();

    // Rust fold + expand
    let rs = "fn fetch(url: &str) -> Result<String, String> {\n    for attempt in 0..3 {\n        match http_get(url) {\n            Ok(val) => return Ok(val),\n            Err(err) if attempt == 2 => return Err(format!(\"{}: {}\", \"fetch_user\", err)),\n            Err(_) => continue,\n        }\n    }\n    unreachable!()\n}\n";
    let mut rs_opts = FoldOpts::stateless(Some("rust"), &[]);
    let rs_folded = fold_text(rs, &set, &mut rs_opts);
    assert_eq!(rs_folded.folded_count, 1, "{}", rs_folded.text);
    assert!(rs_folded.text.contains("$rsRetry(http_get(url), \"fetch_user\")  # [L2-L8]"), "{}", rs_folded.text);
    assert!(rs_folded.net_tokens_saved > 0);
    // Language filter: folding Rust code as TypeScript must NOT trigger $rsRetry.
    let mut wrong_lang = FoldOpts::stateless(Some("typescript"), &[]);
    assert_eq!(fold_text(rs, &set, &mut wrong_lang).folded_count, 0);
    assert_eq!(expand_idioms(&rs_folded.text, &set, Some("rust")).text, rs);

    // TypeScript fold + expand
    let ts = "export async function POST(req: Request) {\n  const body = await req.json();\n  const parsed = OrderSchema.safeParse(body);\n  if (!parsed.success) {\n    logger.warn('validation_failed', { issues: parsed.error.issues });\n    return NextResponse.json({ error: parsed.error.flatten() }, { status: 400 });\n  }\n  return NextResponse.json({ ok: true });\n}\n";
    let mut ts_opts = FoldOpts::stateless(Some("typescript"), &[]);
    let ts_folded = fold_text(ts, &set, &mut ts_opts);
    assert_eq!(ts_folded.folded_count, 1, "{}", ts_folded.text);
    assert!(ts_folded.text.contains("$tsValidate(OrderSchema, body)  # [L3-L7]"), "{}", ts_folded.text);
    assert_eq!(expand_idioms(&ts_folded.text, &set, Some("typescript")).text, ts);

    // Python fold + expand
    let py = "def save(db, row):\n    try:\n        db.begin()\n        result = db.insert(row)\n        db.commit()\n    except Exception as exc:\n        db.rollback()\n        raise exc\n    return result\n";
    let mut py_opts = FoldOpts::stateless(Some("python"), &[]);
    let py_folded = fold_text(py, &set, &mut py_opts);
    assert_eq!(py_folded.folded_count, 1, "{}", py_folded.text);
    assert!(py_folded.text.contains("$pyTx(db, db.insert(row))  # [L2-L8]"), "{}", py_folded.text);
    assert_eq!(expand_idioms(&py_folded.text, &set, Some("python")).text, py);

    // Hostile self-referential macro must terminate cleanly (no infinite loop / OOM).
    let loop_res = expand_idioms("let a = $selfLoop(1);\n", &set, None);
    assert_eq!(loop_res.text, "let a = $selfLoop(1);\n");
    assert!(loop_res.expanded_count <= 4);

    // Red-team: triple-quoted Python docstring must NOT expand, and non-anchor comment ending with `]` must survive.
    let py_doc = concat!(
        "def doc_example():\n",
        "    \"\"\"\n",
        "    Example: $pyTx(db, db.insert(row))\n",
        "    \"\"\"\n",
        "    $pyTx(db, db.insert(row))  # keep [note]\n",
    );
    let doc_exp = expand_idioms(py_doc, &set, Some("python"));
    assert_eq!(doc_exp.expanded_count, 1, "{}", doc_exp.text);
    assert!(doc_exp.text.contains("Example: $pyTx(db, db.insert(row))"), "docstring corrupted:\n{}", doc_exp.text);
    assert!(doc_exp.text.contains("# keep [note]"), "non-anchor comment stripped:\n{}", doc_exp.text);

    // Red-team: rejected outer Local idiom (k=1) must NOT shadow a valid inner Pinned idiom.
    let shadow_json = r#"{
  "enabled": true,
  "idioms": {
    "outerLocal": {
      "params": ["x"],
      "template": "// banner start\nif !{x}.ok() {\n    log_warn({x});\n    record_metric(\"fail\", {x});\n    return Err(\"denied\");\n}\n// banner end",
      "tier": "local"
    },
    "innerPinned": {
      "params": ["x"],
      "template": "if !{x}.ok() {\n    log_warn({x});\n    record_metric(\"fail\", {x});\n    return Err(\"denied\");\n}",
      "tier": "pinned"
    }
  }
}"#;
    let shadow_set = parse_idioms_json(shadow_json).unwrap();
    let sample = "// banner start\nif !req.ok() {\n    log_warn(req);\n    record_metric(\"fail\", req);\n    return Err(\"denied\");\n}\n// banner end\n";
    let mut sh_opts = FoldOpts::stateless(Some("rust"), &[(99, 90)]);
    sh_opts.base_line = 0; // clamped safely to 1
    let sh_res = fold_text(sample, &shadow_set, &mut sh_opts);
    assert_eq!(sh_res.folded_count, 1, "rejected outer Local shadowed valid inner Pinned:\n{}", sh_res.text);
    assert!(sh_res.text.contains("$innerPinned(req)  # [L2-L6]"), "{}", sh_res.text);

    // Crate hygiene self-audit: zero stdout, zero disk writes, zero subprocesses, every src/*.rs <= 260 lines.
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&src_dir).unwrap().flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("rs") { continue; }
        let content = std::fs::read_to_string(&p).unwrap();
        let line_cnt = content.lines().count();
        assert!(line_cnt <= 260, "{} has {line_cnt} lines (> 260)", p.display());
        for banned in [
            "println!", "print!", "io::stdout", "Stdout", "from_raw_fd",
            "fs::write", "OpenOptions", "File::create", "File::options",
            "fs::copy", "fs::rename", "fs::remove_file", "fs::create_dir",
            "process::Command",
        ] {
            assert!(!content.contains(banned), "Forbidden '{banned}' in {}", p.display());
        }
    }
}

#[test]
fn redteam_pinned_cap_rust_lifetimes_and_opt_out_precedence() {
    // 1. Hostile >200-token single pinned idiom must NEVER exceed max_bpe_tokens (150).
    let long_desc = "verifies session authorization permissions audit telemetry retry backoff and structured error reporting ".repeat(25);
    let huge_json = format!(
        r#"{{ "enabled": true, "idioms": {{ "hugeGuard": {{ "params": ["req"], "template": "a\nb\nc\nd\ne", "tier": "pinned", "description": "{long_desc}" }} }} }}"#
    );
    let huge_set = parse_idioms_json(&huge_json).unwrap();
    let tbl = format_pinned_idiom_table(&huge_set, 150).expect("truncated pinned table");
    assert!(count_bpe_tokens(&tbl) <= 150, "table exceeded 150 BPE tokens: {}", count_bpe_tokens(&tbl));
    assert!(tbl.contains("$hugeGuard(req)"), "{tbl}");
    assert!(format_pinned_idiom_table(&huge_set, 5).is_none(), "tiny cap must return None instead of overflowing");

    // 2. Real Rust lifetimes (`'a`, `'static`) in both fold_text and expand_idioms.
    let rs_set = parse_idioms_json(r#"{
  "enabled": true,
  "idioms": {
    "rsRetry": {
      "params": ["op", "label"],
      "template": "for attempt in 0..3 {\n    match {op} {\n        Ok(val) => return Ok(val),\n        Err(err) if attempt == 2 => return Err(format!(\"{}: {}\", {label}, err)),\n        Err(_) => continue,\n    }\n}",
      "tier": "pinned",
      "languages": ["rust"]
    }
  }
}"#).unwrap();

    // Expand on same line after `&'a Request` AND with `&'a req` inside call arguments AND char literal `'x'`.
    let rs_inline_lt = "fn f<'a>(req: &'a Request) -> Result<String, String> { let _ = 'x'; $rsRetry(fetch(&'a req), \"x\") }\n";
    let exp_lt = expand_idioms(rs_inline_lt, &rs_set, Some("rust"));
    assert_eq!(exp_lt.expanded_count, 1, "Rust lifetime swallowed $rsRetry:\n{}", exp_lt.text);
    assert!(exp_lt.text.contains("match fetch(&'a req)"), "{}", exp_lt.text);
    // Also works when `lang` is None (language-agnostic caller).
    let exp_lt_none = expand_idioms(rs_inline_lt, &rs_set, None);
    assert_eq!(exp_lt_none.expanded_count, 1, "lang=None trapped on &'a:\n{}", exp_lt_none.text);
    assert_eq!(expand_idioms("    $authGuard($req, 'ROLE_ADMIN,SUPER')\n", &make_auth_set("pinned"), None).expanded_count, 1);

    // Fold a Rust block whose argument expression contains `&'a` lifetime annotation (`fetch::<&'a str>(req)`).
    let rs_fold_lt = "fn load<'a>(req: &'a Request) -> Result<String, String> {\n    for attempt in 0..3 {\n        match fetch::<&'a str>(req) {\n            Ok(val) => return Ok(val),\n            Err(err) if attempt == 2 => return Err(format!(\"{}: {}\", \"load\", err)),\n            Err(_) => continue,\n        }\n    }\n    unreachable!()\n}\n";
    let mut fopts = FoldOpts::stateless(Some("rust"), &[]);
    let folded_lt = fold_text(rs_fold_lt, &rs_set, &mut fopts);
    assert_eq!(folded_lt.folded_count, 1, "fold_text trapped on &'a:\n{}", folded_lt.text);
    assert!(folded_lt.text.contains("$rsRetry(fetch::<&'a str>(req), \"load\")  # [L2-L8]"), "{}", folded_lt.text);
    assert_eq!(expand_idioms(&folded_lt.text, &rs_set, Some("rust")).text, rs_fold_lt);

    // 3. Config opt-out precedence: primary `idiomsEnabled: false` preserved when `.aice-idioms.json` omits flag.
    let dir: PathBuf = std::env::temp_dir().join(format!("aice_idioms_optout_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("aice.config.json"), r#"{ "enabled": true, "idiomsEnabled": false }"#).unwrap();
    std::fs::write(
        dir.join(".aice-idioms.json"),
        r#"{ "idioms": { "guard": { "template": "a\nb\nc\nd\ne", "tier": "pinned" } } }"#,
    ).unwrap();
    let optout = load_project_idioms(&dir).expect("load opt-out");
    assert!(!optout.enabled, "primary idiomsEnabled: false must stay false when companion omits flag");
    assert!(optout.get("$guard").is_some(), "definitions still parsed");

    // Explicit companion `"enabled": true` re-enables cleanly.
    std::fs::write(
        dir.join(".aice-idioms.json"),
        r#"{ "enabled": true, "idioms": { "guard": { "template": "a\nb\nc\nd\ne", "tier": "pinned" } } }"#,
    ).unwrap();
    let reenabled = load_project_idioms(&dir).expect("load re-enabled");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(reenabled.enabled);
}
