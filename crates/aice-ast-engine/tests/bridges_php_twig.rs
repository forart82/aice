use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_ast_engine::EngineRegistry;
use aice_ast_engine::dep_graph::{FileDepInput, find_workspace_callers};
use aice_ast_engine::dep_resolve::{ResolveOutcome, WorkspaceIndex, resolve_dep_edge};
use aice_lang_registry::{AdapterLookup, DepKind, detect_language};

fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("aice_php_twig_{tag}_{}_{ns}", std::process::id()));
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
fn symfony_php_twig_psr4_and_bidirectional_bridges() {
    let dir = temp_dir("symfony");
    write_file(
        &dir,
        "composer.json",
        r#"{
  "autoload": {
    "psr-4": {
      "App\\": "src/",
      "Acme\\Billing\\": ["packages/billing/src/"]
    }
  },
  "autoload-dev": {
    "psr-4": {
      "App\\Tests\\": "tests/"
    }
  }
}"#,
    );

    write_file(
        &dir,
        "src/Service/TaxCalc.php",
        r#"<?php
namespace App\Service;

class TaxCalc {
    public function computeVat(int $subtotal, string $country): int {
        return (int) round($subtotal * 0.20);
    }
}
"#,
    );

    write_file(
        &dir,
        "packages/billing/src/CurrencyFormatter.php",
        r#"<?php
namespace Acme\Billing;

class CurrencyFormatter {
    public function formatEur(int $cents): string {
        return number_format($cents / 100, 2);
    }
}
"#,
    );

    write_file(
        &dir,
        "src/Controller/OrderController.php",
        r#"<?php
namespace App\Controller;

use App\Service\TaxCalc;
use Acme\Billing\CurrencyFormatter;
use Symfony\Bridge\Twig\Attribute\Template;
use Symfony\Component\Routing\Attribute\Route;

class OrderController {
    #[Route('/orders/{id}', name: 'app_order_show')]
    public function show(Order $order): Response {
        $totalAmount = $this->taxCalc->computeVat($order->subtotal, $order->country);
        return $this->render('order/show.html.twig', [
            'order' => $order,
            'totalAmount' => $totalAmount,
        ]);
    }

    #[Route('/orders/{id}/invoice', name: 'app_order_invoice')]
    #[Template('order/invoice.html.twig')]
    public function invoice(Order $order): array {
        $totalAmount = $this->taxCalc->computeVat($order->subtotal, $order->country);
        return ['order' => $order, 'totalAmount' => $totalAmount];
    }

    public function preview($twig, Order $order): string {
        $html = $this->renderView('@Admin/order/audit.html.twig', ['order' => $order]);
        return $twig->render('order/show.html.twig', ['totalAmount' => 42]) . $html;
    }

    public function blockOnly(Order $order): string {
        return $this->renderBlock('order/show.html.twig', 'body', ['order' => $order]);
    }
}
"#,
    );

    write_file(
        &dir,
        "templates/base.html.twig",
        "<!doctype html><html><body>{% block body %}{% endblock %}</body></html>\n",
    );

    write_file(
        &dir,
        "templates/order/show.html.twig",
        r#"{% extends 'base.html.twig' %}
{% block body %}
  {% if order %}
    {% for item in order.items %}
      <span>{{ item.name }}</span>
    {% endfor %}
    <div class="total">{{ totalAmount|format_currency('EUR') }}</div>
    <a href="{{ path('app_order_invoice', {'id': order.id}) }}">Invoice</a>
    <a href="{{ url('app_order_show', {'id': order.id}) }}">Self</a>
    {{ render(controller('App\\Controller\\OrderController::invoice')) }}
  {% endif %}
{% endblock %}
"#,
    );

    write_file(
        &dir,
        "templates/order/invoice.html.twig",
        r#"{% extends 'base.html.twig' %}
{% block body %}
  <h1>Invoice {{ totalAmount }}</h1>
{% endblock %}
"#,
    );

    write_file(
        &dir,
        "templates/bundles/AdminBundle/order/audit.html.twig",
        "<div>Audit {{ order.id }}</div>\n",
    );

    let ws = parse_workspace(
        &dir,
        &[
            "src/Service/TaxCalc.php",
            "packages/billing/src/CurrencyFormatter.php",
            "src/Controller/OrderController.php",
            "templates/base.html.twig",
            "templates/order/show.html.twig",
            "templates/order/invoice.html.twig",
            "templates/bundles/AdminBundle/order/audit.html.twig",
        ],
    );
    let idx = WorkspaceIndex::build(&ws, &dir);

    // 1. PSR-4 composer.json autoload resolution (both App\\ and multi-dir Acme\\Billing\\)
    let ctrl = &ws[2];
    let tax_edge = ctrl
        .edges
        .iter()
        .find(|e| e.kind == DepKind::Import && e.target.contains("TaxCalc"))
        .expect("TaxCalc import");
    assert_eq!(
        resolve_dep_edge(2, ctrl, tax_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("src/Service/TaxCalc.php".into())
    );
    let fmt_edge = ctrl
        .edges
        .iter()
        .find(|e| e.kind == DepKind::Import && e.target.contains("CurrencyFormatter"))
        .expect("CurrencyFormatter import");
    assert_eq!(
        resolve_dep_edge(2, ctrl, fmt_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("packages/billing/src/CurrencyFormatter.php".into())
    );

    // 2. PHP -> Twig TemplateRender edges ($this->render, #[Template], renderView @Admin, $twig->render, renderBlock)
    let render_edges: Vec<_> = ctrl
        .edges
        .iter()
        .filter(|e| e.kind == DepKind::TemplateRender)
        .collect();
    assert!(
        render_edges.iter().any(|e| {
            e.target == "templates/order/show.html.twig"
                && e.bridge_tool == Some("symfony-twig")
                && e.imported_symbols.contains(&"totalAmount".to_string())
                && e.imported_symbols.contains(&"order".to_string())
        }),
        "missing $this->render edge: {render_edges:?}"
    );
    assert!(
        render_edges.iter().any(|e| {
            e.target == "templates/order/invoice.html.twig"
                && e.bridge_tool == Some("symfony-twig")
                && e.imported_symbols.contains(&"totalAmount".to_string())
        }),
        "missing #[Template] edge: {render_edges:?}"
    );
    let bundle_edge = render_edges
        .iter()
        .find(|e| e.target.starts_with("@Admin/"))
        .expect("@Admin bundle renderView edge");
    assert_eq!(
        resolve_dep_edge(2, ctrl, bundle_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("templates/bundles/AdminBundle/order/audit.html.twig".into())
    );

    // 3. Twig variable extraction (order & totalAmount extracted; loop-local `item` NOT leaked!)
    let show_twig = &ws[4];
    let twig_vars: Vec<_> = show_twig
        .edges
        .iter()
        .filter(|e| e.kind == DepKind::TemplateVar)
        .map(|e| e.target.as_str())
        .collect();
    assert!(twig_vars.contains(&"totalAmount"), "missing totalAmount var: {twig_vars:?}");
    assert!(twig_vars.contains(&"order"), "missing order var: {twig_vars:?}");
    assert!(!twig_vars.contains(&"item"), "loop-local `item` leaked as template var: {twig_vars:?}");

    // 4. Twig Symfony path()/url()/controller() routes resolve to OrderController.php
    let route_edges: Vec<_> = show_twig
        .edges
        .iter()
        .filter(|e| e.kind == DepKind::RouteRef)
        .collect();
    assert!(route_edges.iter().any(|e| e.target == "app_order_invoice" && e.bridge_tool == Some("symfony-route")));
    assert!(route_edges.iter().any(|e| e.target == "app_order_show" && e.bridge_tool == Some("symfony-route")));
    let ctrl_edge = route_edges
        .iter()
        .find(|e| e.bridge_tool == Some("symfony-controller"))
        .expect("symfony-controller edge");
    assert_eq!(
        resolve_dep_edge(4, show_twig, ctrl_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("src/Controller/OrderController.php".into())
    );
    let inv_route = route_edges
        .iter()
        .find(|e| e.target == "app_order_invoice")
        .expect("invoice route edge");
    assert_eq!(
        resolve_dep_edge(4, show_twig, inv_route, &idx, &dir),
        ResolveOutcome::WorkspaceFile("src/Controller/OrderController.php".into())
    );

    // 5. Twig extends bridge tag
    let ext_edge = show_twig
        .edges
        .iter()
        .find(|e| e.kind == DepKind::Import && e.target == "base.html.twig")
        .expect("twig extends edge");
    assert_eq!(ext_edge.bridge_tool, Some("twig-extends"));
    assert_eq!(
        resolve_dep_edge(4, show_twig, ext_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("templates/base.html.twig".into())
    );

    // 6. Bidirectional callers:
    //    (a) Who renders templates/order/show.html.twig? -> OrderController.php
    let tpl_callers = find_workspace_callers("templates/order/show.html.twig", None, &ws, &dir);
    assert!(
        tpl_callers
            .iter()
            .any(|c| c.caller_path == "src/Controller/OrderController.php" && !c.call_lines.is_empty()),
        "OrderController missing from show.html.twig callers: {tpl_callers:?}"
    );
    //    (b) Who consumes $totalAmount from OrderController.php? -> show.html.twig & invoice.html.twig
    let var_consumers =
        find_workspace_callers("src/Controller/OrderController.php", Some("totalAmount"), &ws, &dir);
    assert!(
        var_consumers
            .iter()
            .any(|c| c.caller_path == "templates/order/show.html.twig" && c.call_lines.contains(&7)),
        "show.html.twig missing from OrderController::totalAmount consumers: {var_consumers:?}"
    );
    assert!(
        var_consumers
            .iter()
            .any(|c| c.caller_path == "templates/order/invoice.html.twig" && c.call_lines.contains(&3)),
        "invoice.html.twig missing from OrderController::totalAmount consumers: {var_consumers:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn php_twig_adversarial_comments_locals_and_malformed_composer() {
    let dir = temp_dir("adv");
    write_file(&dir, "composer.json", "{ broken json without closing brace");
    write_file(
        &dir,
        "src/SafeController.php",
        r#"<?php
class SafeController {
    public function noop($tpl) {
        // $this->render('ghost/commented.html.twig', ['secret' => 1]);
        return $tpl->renderBlock('body', ['local' => 1]);
    }
}
"#,
    );
    write_file(
        &dir,
        "templates/safe.html.twig",
        r#"{# {{ ghostVar }} {{ path('ghost_route') }} #}
{% set tempSum = realTotal + 1 %}
<p>{{ tempSum }}</p>
"#,
    );

    let ws = parse_workspace(&dir, &["src/SafeController.php", "templates/safe.html.twig"]);
    let _idx = WorkspaceIndex::build(&ws, &dir);

    // Malformed composer.json must not panic; commented render & bare renderBlock('body', ...) must not emit TemplateRender
    assert!(
        ws[0].edges.iter().all(|e| e.kind != DepKind::TemplateRender),
        "unexpected TemplateRender edges: {:?}",
        ws[0].edges
    );

    // Commented Twig ghostVar/ghost_route & local {% set tempSum %} must not leak
    let vars: Vec<_> = ws[1]
        .edges
        .iter()
        .filter(|e| e.kind == DepKind::TemplateVar)
        .map(|e| e.target.as_str())
        .collect();
    assert!(vars.contains(&"realTotal"), "realTotal missing: {vars:?}");
    assert!(!vars.contains(&"ghostVar"), "commented ghostVar leaked: {vars:?}");
    assert!(!vars.contains(&"tempSum"), "local set var tempSum leaked: {vars:?}");
    assert!(
        ws[1].edges.iter().all(|e| e.kind != DepKind::RouteRef),
        "commented route leaked: {:?}",
        ws[1].edges
    );

    let _ = fs::remove_dir_all(&dir);
}
