use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_ast_engine::EngineRegistry;
use aice_ast_engine::dep_graph::FileDepInput;
use aice_ast_engine::element_index::{DEFAULT_SIBLING_CAP, ElementIndex, normalize_element_name};
use aice_lang_registry::{AdapterLookup, LanguageId, RelationKind, SiblingHit, SymbolKind, detect_language};

fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("aice_elem_idx_{tag}_{}_{ns}", std::process::id()));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

fn parse_workspace(root: &Path, rels: &[&str]) -> Vec<FileDepInput> {
    let reg = EngineRegistry::new();
    rels.iter()
        .map(|rel| {
            let abs = root.join(rel);
            let src = fs::read_to_string(&abs).unwrap();
            let lang = detect_language(&abs, &src);
            let adapter = reg.adapter(lang).expect("adapter");
            let tree = adapter.parse_cst(&src).expect("parse_cst");
            FileDepInput {
                path: (*rel).to_string(),
                lang,
                symbols: adapter.extract_symbols(&tree, &src),
                edges: adapter.extract_dependencies(&tree, &src),
            }
        })
        .collect()
}

#[test]
fn element_index_classifies_ranks_and_caps_siblings_with_overflow() {
    assert_eq!(normalize_element_name("$totalAmount"), "totalamount");
    assert_eq!(normalize_element_name("total_amount"), "totalamount");
    assert_eq!(normalize_element_name("OrderController::show"), "show");

    let dir = temp_dir("siblings");

    write_file(
        &dir,
        "src/Controller/OrderController.php",
        r#"<?php
class OrderController {
    public function show($order) {
        return $this->render('order/show.html.twig', ['totalAmount' => $order->total]);
    }
}
"#,
    );
    write_file(
        &dir,
        "src/Controller/AdminOrderController.php",
        r#"<?php
class AdminOrderController {
    public function show($order) {
        return $this->render('order/invoice.html.twig', ['totalAmount' => $order->total]);
    }
}
"#,
    );
    write_file(
        &dir,
        "templates/order/show.html.twig",
        "<div>\n  <span>{{ totalAmount }}</span>\n</div>\n",
    );
    write_file(
        &dir,
        "templates/order/invoice.html.twig",
        "<h1>Invoice</h1>\n<p>{{ totalAmount }}</p>\n",
    );
    write_file(
        &dir,
        "prisma/schema.prisma",
        "model OrderSummary {\n  id Int @id\n}\n",
    );
    write_file(
        &dir,
        "src/Dto/OrderSummary.ts",
        "export interface OrderSummary { id: number; }\n",
    );
    write_file(
        &dir,
        "tests/OrderControllerTest.php",
        r#"<?php
class OrderControllerTest {
    public function show() {
        return true;
    }
}
"#,
    );
    // Add 5 more controllers with `show` to verify top-5 cap + exact overflow count
    for n in 1..=5 {
        write_file(
            &dir,
            &format!("src/Controller/Extra{n}Controller.php"),
            &format!("<?php\nclass Extra{n}Controller {{\n    public function show() {{ return {n}; }}\n}}\n"),
        );
    }

    let ws = parse_workspace(
        &dir,
        &[
            "src/Controller/OrderController.php",
            "src/Controller/AdminOrderController.php",
            "templates/order/show.html.twig",
            "templates/order/invoice.html.twig",
            "prisma/schema.prisma",
            "src/Dto/OrderSummary.ts",
            "tests/OrderControllerTest.php",
            "src/Controller/Extra1Controller.php",
            "src/Controller/Extra2Controller.php",
            "src/Controller/Extra3Controller.php",
            "src/Controller/Extra4Controller.php",
            "src/Controller/Extra5Controller.php",
        ],
    );

    let mut idx = ElementIndex::build(&ws);

    // 1. Focal file itself MUST be excluded; top-5 capped + overflow count accurate (7 other files -> 5 + 2 overflow)
    let show_res = idx.query(
        "src/Controller/OrderController.php",
        LanguageId::Php,
        Some(SymbolKind::Method),
        "OrderController::show",
        DEFAULT_SIBLING_CAP,
    );
    assert_eq!(show_res.hits.len(), 5);
    assert_eq!(show_res.overflow, 2);
    assert!(
        show_res.hits.iter().all(|h| h.path != "src/Controller/OrderController.php"),
        "focal file leaked into siblings"
    );
    assert!(
        show_res.hits.iter().any(|h| h.path == "src/Controller/AdminOrderController.php" && h.kind == RelationKind::DupSymbol),
        "AdminOrderController missing dup-symbol: {:?}",
        show_res.hits
    );

    // 2. Uncapped query finds test file classified as RelationKind::Test
    let all_show = idx.query(
        "src/Controller/OrderController.php",
        LanguageId::Php,
        Some(SymbolKind::Method),
        "show",
        20,
    );
    assert_eq!(all_show.overflow, 0);
    assert!(
        all_show.hits.iter().any(|h| h.path == "tests/OrderControllerTest.php" && h.kind == RelationKind::Test),
        "test file missing Test classification: {:?}",
        all_show.hits
    );

    // 3. Query `$totalAmount` from OrderController finds Twig templates classified as `twig-var:$totalAmount` with exact lines!
    let var_res = idx.query(
        "src/Controller/OrderController.php",
        LanguageId::Php,
        None,
        "$totalAmount",
        DEFAULT_SIBLING_CAP,
    );
    assert!(
        var_res.hits.iter().any(|h| {
            h.path == "templates/order/show.html.twig"
                && h.line == 2
                && h.kind == RelationKind::TwigVar
                && h.format_tag() == "twig-var:$totalAmount"
        }),
        "show.html.twig twig-var hit missing: {:?}",
        var_res.hits
    );
    assert!(
        var_res.hits.iter().any(|h| {
            h.path == "templates/order/invoice.html.twig"
                && h.line == 2
                && h.kind == RelationKind::TwigVar
        }),
        "invoice.html.twig twig-var hit missing: {:?}",
        var_res.hits
    );

    // 4. Mirror implementation: TS interface OrderSummary <-> Prisma model OrderSummary
    let mirror_res = idx.query(
        "src/Dto/OrderSummary.ts",
        LanguageId::TypeScript,
        Some(SymbolKind::Interface),
        "OrderSummary",
        DEFAULT_SIBLING_CAP,
    );
    assert!(
        mirror_res.hits.iter().any(|h| h.path == "prisma/schema.prisma" && h.kind == RelationKind::MirrorImpl),
        "Prisma mirror-impl missing: {:?}",
        mirror_res.hits
    );

    // 5. register_extra feeds custom occurrences (e.g. idioms) cleanly
    idx.register_extra(
        "authGuard",
        SiblingHit {
            path: "src/Controller/BillingController.php".into(),
            line: 18,
            symbol: "authGuard".into(),
            kind: RelationKind::SameName,
            detail: Some("idiom".into()),
            score: 85,
        },
    );
    let extra = idx.query("src/Controller/OrderController.php", LanguageId::Php, None, "authGuard", 5);
    assert_eq!(extra.hits.len(), 1);
    assert_eq!(extra.hits[0].format_tag(), "same-name:idiom");

    // 6. Adversarial edge cases: empty / noise / focal-only symbol return 0 hits and 0 overflow
    let empty_q = idx.query("src/Controller/OrderController.php", LanguageId::Php, None, "", 5);
    assert!(empty_q.hits.is_empty() && empty_q.overflow == 0);
    let unique_q = idx.query("src/Controller/OrderController.php", LanguageId::Php, None, "OrderController", 5);
    assert!(unique_q.hits.is_empty() && unique_q.overflow == 0);

    let _ = fs::remove_dir_all(&dir);
}
