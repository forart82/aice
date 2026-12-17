use aice_aice_ir::ir::{AiceItem, FnBody, Stmt};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice;
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn decompile_and_reparse(lang: LanguageId, src: &str) -> String {
    let reg = EngineRegistry::default();
    let transpiler = DefaultAiceTranspiler;
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap_or_else(|e| panic!("CST {lang:?}: {e:?}"));
    let TranspileOutcome::Transpiled(m) = transpiler.to_aice(&tree, src, &TranspileOpts::default()).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let aice = print_aice(&m);
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("parse_aice {lang:?}: {e}\n--- AICE ---\n{aice}"));
    assert!(!print_aice(&reparsed).is_empty());
    aice
}

#[test]
fn defect1_twig_utf8_valid_and_malformed_zero_panics() {
    let aice1 = decompile_and_reparse(LanguageId::Twig, "<div>Café</div>");
    assert!(aice1.contains("Café"), "Twig lost Café:\n{aice1}");

    let aice2 = decompile_and_reparse(LanguageId::Twig, "<div>Café 🦀</div>");
    assert!(aice2.contains("Café 🦀"), "Twig lost Café 🦀:\n{aice2}");

    let reg = EngineRegistry::default();
    let transpiler = DefaultAiceTranspiler;
    let adapter = reg.adapter(LanguageId::Twig).unwrap();
    for bad in ["{ [ ( <<< >>> \"unclosed\n\0🦀 fn (((", "<!-- Café 🦀", "{% 🦀", "{{ 🦀"] {
        let tree = adapter.parse_cst(bad).expect("CST");
        let _ = transpiler.to_aice(&tree, bad, &TranspileOpts::default());
    }
}

#[test]
fn defect2_sql_block_comments_preserve_utf8() {
    let sql = "SELECT 'Café 🦀'; /* Café 🦀 */";
    for lang in [LanguageId::PostgreSql, LanguageId::MySql] {
        let aice = decompile_and_reparse(lang, sql);
        assert!(aice.contains("Café 🦀"), "{lang:?} AICE corrupted UTF-8:\n{aice}");
    }
}

fn fn_body_stmts(aice_src: &str) -> Vec<Stmt> {
    let m = parse_aice(aice_src).unwrap_or_else(|e| panic!("parse failed: {e}\n{aice_src}"));
    let AiceItem::Fn(fd) = &m.items[0] else { panic!("expected Fn"); };
    let FnBody::Block(stmts) = &fd.body else { panic!("expected Block"); };
    stmts.clone()
}

#[test]
fn defect3_lexer_stmt_block_classification_edge_cases() {
    let case_a = "module m\nfn f(ok:bool) -> int: {\n  if ok:\n    x := 1\n    ret x\n  ret 0\n}\n";
    let stmts_a = fn_body_stmts(case_a);
    assert_eq!(stmts_a.len(), 2, "expected 2 stmts in fn(): {{ ... }}, got {stmts_a:?}");
    let Stmt::If { then_body, .. } = &stmts_a[0] else { panic!("expected If"); };
    assert_eq!(then_body.len(), 2, "expected 2 stmts in then_body, got {then_body:?}");

    let case_b = "module m\nfn f[T](ok:bool) -> int {\n  if ok:\n    x := 1\n    ret x\n  ret 0\n}\n";
    let stmts_b = fn_body_stmts(case_b);
    assert_eq!(stmts_b.len(), 2, "expected 2 stmts in fn[T]() {{ ... }}, got {stmts_b:?}");
    let Stmt::If { then_body, .. } = &stmts_b[0] else { panic!("expected If"); };
    assert_eq!(then_body.len(), 2, "expected 2 stmts in then_body, got {then_body:?}");

    let case_c1 = "module m\nfn f(x:any, ok:bool) -> int:\n  if x == { a: 1 }: {\n    if ok:\n      y := 1\n      ret y\n    ret 0\n  }\n  ret 1\n";
    let stmts_c1 = fn_body_stmts(case_c1);
    assert_eq!(stmts_c1.len(), 2);
    let Stmt::If { then_body: outer_then, .. } = &stmts_c1[0] else { panic!("expected outer If"); };
    assert_eq!(outer_then.len(), 2, "outer_then corrupted: {outer_then:?}");
    let Stmt::If { then_body: inner_then, .. } = &outer_then[0] else { panic!("expected inner If"); };
    assert_eq!(inner_then.len(), 2, "inner_then corrupted: {inner_then:?}");

    let case_c2 = "module m\nfn f(x:any) -> int:\n  if x == { a: 1 }: {\n    y := g\n    (1 + 2)\n  }\n  ret 0\n";
    let stmts_c2 = fn_body_stmts(case_c2);
    let Stmt::If { then_body: then_c2, .. } = &stmts_c2[0] else { panic!("expected If"); };
    assert_eq!(then_c2.len(), 2, "y := g and (1 + 2) merged into call: {then_c2:?}");
}

#[test]
fn polish_dart_typed_map_and_kotlin_complex_range() {
    let dart_map = "class Store {\n  void init() {\n    var emptyMap = const <String, int>{};\n  }\n}\n";
    let aice_d = decompile_and_reparse(LanguageId::Dart, dart_map);
    assert!(!aice_d.contains("<String, int>"), "Dart typed map leaked generics:\n{aice_d}");

    let kt_rng = "fun check(x: Int, n: Int): String {\n  return when (x) {\n    in 1 until n - 1 -> \"in\"\n    else -> \"out\"\n  }\n}\n";
    let aice_kt = decompile_and_reparse(LanguageId::Kotlin, kt_rng);
    assert!(aice_kt.contains("n - 1"), "Kotlin complex range bound lost:\n{aice_kt}");
}
