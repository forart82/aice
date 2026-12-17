use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

#[test]
fn aice_firewall_accepts_valid_modules_and_plaintext_passthrough() {
    let fw = DefaultSyntaxFirewall;

    let valid_aice = r#"# Order service in AICE IR
module app/orders

from ./tax import computeVat

pub struct Order:
  id: i64
  type: str
  class: str
  subtotal: i64
  country: str

pub async fn show(order: Order) -> Response:
  // Calculate VAT and render template
  totalAmount := computeVat(
    order.subtotal,
    order.country,
  )
  ch := '€'
  note := """
    multi-line
    string with (unbalanced paren inside string
  """
  if totalAmount > 0:
    ret render("order/show.html.twig", {order, totalAmount})
  else:
    ret err("empty")

pub async fn stream_orders(ctx: Ctx):
  async with ctx as session:
    async for row in session.rows():
      yield row
  fut := async move {
    compute(ctx)
  }
  async move {
    finish(ctx)
  }
  async {
    log("done")
  }

sql: """
SELECT id FROM orders WHERE total > 0
"""
"#;
    assert_eq!(
        fw.verify(valid_aice, Path::new("orders.aice"), LanguageId::Aice),
        FirewallVerdict::Valid
    );

    // Empty and comment-only .aice files are valid
    assert_eq!(
        fw.verify("# comment only\n\n", Path::new("empty.aice"), LanguageId::Aice),
        FirewallVerdict::Valid
    );

    // PlainText MUST remain passthrough even with arbitrary punctuation
    assert_eq!(
        fw.verify("unclosed ( \" {{{ [[[\n=== broken", Path::new("notes.txt"), LanguageId::PlainText),
        FirewallVerdict::Valid
    );
}

#[test]
fn aice_firewall_rejects_broken_aice_syntax_with_exact_lines() {
    let fw = DefaultSyntaxFirewall;
    let p = Path::new("broken.aice");

    let cases: &[(&str, &str, usize)] = &[
        (
            "unclosed paren",
            "module app\npub fn broken(x: i64 -> i64:\n  ret x\n",
            2,
        ),
        (
            "unmatched closing brace",
            "module app\npub fn foo():\n  ret 1\n}\n",
            4,
        ),
        (
            "unterminated string",
            "module app\npub fn foo():\n  s := \"hello\n  ret s\n",
            3,
        ),
        (
            "unterminated triple string",
            "module app\ns := \"\"\"\nunclosed\n",
            2,
        ),
        (
            "inconsistent dedent",
            "module app\npub fn foo():\n    x := 1\n  y := 2\n",
            4,
        ),
        (
            "empty indented block after colon",
            "module app\npub fn empty_body():\npub fn next():\n  ret 1\n",
            2,
        ),
        (
            "missing module name",
            "module\npub fn ok():\n  ret 1\n",
            1,
        ),
        (
            "missing fn name or parens",
            "module app\npub fn :\n  ret 1\n",
            2,
        ),
        (
            "dangling async without fn",
            "module app\npub async struct Bad:\n  x: i32\n",
            2,
        ),
        (
            "conflict marker",
            "module app\n<<<<<<< HEAD\npub fn a():\n  ret 1\n",
            2,
        ),
    ];

    for (label, src, expect_line) in cases {
        let verdict = fw.verify(src, p, LanguageId::Aice);
        match verdict {
            FirewallVerdict::Invalid { diagnostics } => {
                assert!(!diagnostics.is_empty(), "empty diagnostics for {label}");
                assert!(
                    diagnostics.iter().any(|d| d.line == *expect_line),
                    "expected diagnostic on line {expect_line} for '{label}', got: {diagnostics:?}"
                );
            }
            FirewallVerdict::Valid => {
                panic!("aice firewall falsely accepted broken syntax case '{label}':\n{src}");
            }
        }
    }
}

#[test]
fn aice_firewall_incremental_verify_catches_newly_introduced_error() {
    let fw = DefaultSyntaxFirewall;
    let p = Path::new("mod.aice");
    let base = "module app\npub fn calc(x: i64) -> i64:\n  ret x + 1\n";
    let broken = "module app\npub fn calc(x: i64) -> i64:\n  ret (x + 1\n";
    assert_eq!(fw.verify(base, p, LanguageId::Aice), FirewallVerdict::Valid);
    assert!(
        !fw.verify_incremental(Some(base), broken, p, LanguageId::Aice).is_valid(),
        "incremental verify failed to reject broken .aice edit"
    );
}
