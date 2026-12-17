use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use aice_aice_ir::lexer::lex;
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice;
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn assert_lex_err_bounded(input: &'static str) {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(lex(input));
    });
    let res = rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_else(|_| panic!("lex hung (>1s) on input: {input:?}"));
    assert!(res.is_err(), "expected Err on {input:?}, got {res:?}");
}

#[test]
fn group_a_lexer_terminates_on_non_ascii_symbols() {
    assert_lex_err_bounded("🚀");
    assert_lex_err_bounded("x := 1 — 2");
    assert_lex_err_bounded("•");
    let ok = lex("café := \"🚀 — ok\"\n");
    assert!(ok.is_ok(), "non-ASCII alphabetic ident & string should lex: {ok:?}");
}

#[test]
fn group_a_expr_match_and_block_closure_parse_print_idempotence() {
    let aice = "module cf\npub fn demo(x:int) -> int:\n  y := match x:\n    0 => 1\n    _ => 2\n  g := fn(b:int) -> int {\n    if b > 0:\n      ret b\n    ret 0\n  }\n  ret y + g(x)\n";
    let parsed = parse_aice(aice).expect("parse initial");
    let printed = print_aice(&parsed);
    assert!(!printed.contains("pass;"), "closure dropped if to pass:\n{printed}");
    let reparsed = parse_aice(&printed).unwrap_or_else(|e| panic!("reparse failed: {e}\n{printed}"));
    assert_eq!(print_aice(&reparsed), printed);
}

#[test]
fn group_a_css_url_and_keyframes_decompile_parse_roundtrip() {
    let css = "body {\n  background-image: url(https://example.com/a.png);\n  content: \"hello\";\n}\n@keyframes pulse {\n  0% { opacity: 0.4; }\n  100% { opacity: 1; }\n}\n";
    let reg = EngineRegistry::default();
    let tree = reg.adapter(LanguageId::Css).unwrap().parse_cst(css).unwrap();
    let TranspileOutcome::Transpiled(m) =
        DefaultAiceTranspiler.to_aice(&tree, css, &TranspileOpts::default()).unwrap()
    else {
        panic!("expected Transpiled");
    };
    let aice = print_aice(&m);
    assert!(aice.contains("url(https://example.com/a.png)"), "CSS url truncated:\n{aice}");
    assert!(aice.contains("0%") && aice.contains("100%"), "CSS keyframes lost selectors:\n{aice}");
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("parse_aice css: {e}\n{aice}"));
    assert_eq!(print_aice(&reparsed), aice);
}

#[test]
fn group_a_subjectless_when_and_deref_as_precedence() {
    let reg = EngineRegistry::default();
    let transpiler = DefaultAiceTranspiler;

    let kt_src = "fun classify(n: Int): Int {\n  when {\n    n < 0 -> return -1\n    n == 0 -> return 0\n    else -> return 1\n  }\n}\n";
    let kt_tree = reg.adapter(LanguageId::Kotlin).unwrap().parse_cst(kt_src).unwrap();
    let TranspileOutcome::Transpiled(m) =
        transpiler.to_aice(&kt_tree, kt_src, &TranspileOpts::default()).unwrap()
    else {
        panic!("expected Transpiled");
    };
    let aice = print_aice(&m);
    assert!(!aice.contains("\"return -1\""), "Kotlin jump_expression leaked as Ident:\n{aice}");
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("parse_aice kt: {e}\n{aice}"));
    assert!(!print_aice(&reparsed).is_empty());

    let prec_aice = "module pr\npub fn f(seq:int) -> int = *seq as int\n";
    let prec_mod = parse_aice(prec_aice).unwrap();
    if let aice_aice_ir::ir::AiceItem::Fn(fd) = &prec_mod.items[0]
        && let aice_aice_ir::ir_code::FnBody::Expr(aice_aice_ir::ir_code::Expr::Binary {
            op,
            left,
            ..
        }) = &fd.body
    {
        assert_eq!(*op, aice_aice_ir::ir_code::BinaryOp::As);
        assert!(matches!(
            left.as_ref(),
            aice_aice_ir::ir_code::Expr::Unary {
                op: aice_aice_ir::ir_code::UnaryOp::Deref,
                ..
            }
        ));
    } else {
        panic!("Unexpected AST for *seq as int: {:?}", prec_mod.items);
    }
}
