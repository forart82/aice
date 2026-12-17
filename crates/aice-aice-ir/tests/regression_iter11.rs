use aice_aice_ir::ir::{
    AiceItem, AiceModule, FnBody, FnDecl, Span, Stmt, TranspileOpts, Trivia, TriviaComment,
    TriviaKind, Visibility,
};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice, print_aice_with_opts};
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOutcome};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

#[test]
fn iter11_multiline_and_cf_comments_parse_print_idempotence() {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let ml_cases: &[(LanguageId, &str, &[&str])] = &[
        (
            LanguageId::TypeScript,
            "/* lead1\nlead2 */\nexport const x = 1; /* tail1\ntail2 */\n",
            &["lead1", "lead2", "tail1", "tail2"],
        ),
        (LanguageId::Css, "/* css\nmulti */\n.a {\n  color: red; /* c_tail */\n}\n", &["css", "multi", "c_tail"]),
        (LanguageId::Rust, "/* rs_l1\nrs_l2 */\npub fn f() -> i64 { 1 }\n", &["rs_l1", "rs_l2"]),
        (LanguageId::Html, "<!-- html_lead1\nhtml_lead2 -->\n<div>hi</div>\n", &["html_lead1", "html_lead2"]),
        (LanguageId::Xml, "<!-- x1\nx2 -->\n<root><item>1</item></root>\n", &["x1", "x2"]),
    ];
    for (lang, src, markers) in ml_cases {
        let tree = reg.adapter(*lang).unwrap().parse_cst(src).unwrap();
        let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &TranspileOpts::default()).unwrap() else {
            panic!();
        };
        let aice = print_aice(&m);
        for mk in *markers {
            assert!(aice.contains(mk), "{lang:?} missing {mk:?} in:\n{aice}");
        }
        let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("{lang:?} parse_aice failed: {e}\n{aice}"));
        let reprinted = print_aice(&reparsed);
        for mk in *markers {
            assert!(reprinted.contains(mk), "{lang:?} lost {mk:?} after reparse:\n{reprinted}");
        }
    }

    let mut sc_mod = AiceModule::new(LanguageId::Aice, "sc");
    sc_mod.items.push(AiceItem::Fn(FnDecl {
        vis: Visibility::Public,
        is_async: false,
        is_static: false,
        decorators: Vec::new(),
        name: "f".into(),
        type_params: Vec::new(),
        params: Vec::new(),
        return_type: None,
        body: FnBody::Block(vec![Stmt::Comment(Trivia {
            leading: vec![TriviaComment { kind: TriviaKind::Line, text: "ld1\nld2".into() }],
            trailing: Some("sc_line1\nsc_line2".into()),
            blank_lines_before: 0,
        })]),
        trivia: Trivia::default(),
        span: Span::empty(),
    }));
    let sc_aice = print_aice(&sc_mod);
    assert!(sc_aice.contains("# ld1\n  # ld2") && sc_aice.contains("# sc_line1\n  # sc_line2"), "{sc_aice}");
    assert!(parse_aice(&sc_aice).is_ok(), "Stmt::Comment multi-line broke parse_aice:\n{sc_aice}");
    let sc_nodocs = print_aice_with_opts(
        &sc_mod,
        &TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() },
    );
    assert!(!sc_nodocs.contains("sc_line1"), "{sc_nodocs}");

    let cf_aice = "\
module cf_all
pub fn flow(x: int) -> int:
  if x > 0: # if_tail
    ret 1
  elif x == 0: # elif_tail
    ret 0
  else: # else_tail
    ret -1
  try: # try_tail
    throw \"boom\"
  catch e: # catch_tail
    ret -2
  finally: # finally_tail
    pass
  match x: # match_tail
    1 => 2 # arm_tail
    2 => { ret 3 } # arm_blk_tail
    _ => pass # arm_pass_tail
";
    let p1 = parse_aice(cf_aice).unwrap();
    let out1 = print_aice(&p1);
    for mk in [
        "if_tail", "elif_tail", "else_tail", "try_tail", "catch_tail", "finally_tail",
        "match_tail", "arm_tail", "arm_blk_tail", "arm_pass_tail",
    ] {
        assert!(out1.contains(mk), "missing {mk} in:\n{out1}");
    }
    let out2 = print_aice(&parse_aice(&out1).unwrap());
    assert_eq!(out1, out2);
}

#[test]
fn iter11_native_trailing_comments_xml_sql_prisma_gql_py_rust() {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let cases = [
        (LanguageId::Xml, "<root><item>1</item> <!-- xml_tail --></root>\n", "xml_tail"),
        (LanguageId::AnsiSql, "CREATE TABLE t (id INT); -- sql_tbl_tail\n", "sql_tbl_tail"),
        (LanguageId::AnsiSql, "CREATE TABLE t (\n  id INT -- sql_col_tail\n);\n", "sql_col_tail"),
        (LanguageId::PostgreSql, "SELECT 1; -- pg_sel_tail\n", "pg_sel_tail"),
        (LanguageId::PostgreSql, "SELECT 1; /* pg_blk_tail */\n", "pg_blk_tail"),
        (LanguageId::Prisma, "model User {\n  id Int @id // prisma_field_tail\n}\n", "prisma_field_tail"),
        (LanguageId::GraphQl, "type User {\n  id: ID! # gql_field_tail\n}\n", "gql_field_tail"),
        (LanguageId::Python, "def f(x, items):\n    while x > 0: # py_while_tail\n        x -= 1\n    for i in items: # py_for_tail\n        x += i\n", "py_while_tail"),
        (LanguageId::Python, "def f(x, items):\n    for i in items: # py_for_tail\n        x += i\n", "py_for_tail"),
        (LanguageId::Rust, "pub fn f(x: i64) -> i64 {\n    match x { // rs_match_tail\n        1 => 2,\n        _ => 3,\n    }\n}\n", "rs_match_tail"),
    ];
    for (lang, src, marker) in cases {
        let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
        let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &TranspileOpts::default()).unwrap() else {
            panic!();
        };
        let aice = print_aice(&m);
        assert_eq!(aice.matches(marker).count(), 1, "{lang:?} expected 1 occurrence of {marker:?} in:\n{aice}");
        let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("{lang:?}: {e}\n{aice}"));
        assert!(print_aice(&reparsed).contains(marker), "{lang:?} lost {marker:?} after reparse");
        let nodocs = print_aice_with_opts(
            &m,
            &TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() },
        );
        assert!(!nodocs.contains(marker), "{lang:?} leaked {marker:?} when preserve_docs=false:\n{nodocs}");
    }
}
