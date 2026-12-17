use aice_aice_ir::ir::{
    AiceItem, AiceModule, ComponentDecl, LayoutNode, Span, TranspileOpts, Trivia, Visibility,
};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice, print_aice_with_opts};
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOutcome};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn to_aice_str(lang: LanguageId, src: &str, opts: &TranspileOpts) -> (AiceModule, String) {
    let tree = EngineRegistry::default().adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = DefaultAiceTranspiler.to_aice(&tree, src, opts).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let s = print_aice_with_opts(&m, opts);
    (m, s)
}

#[test]
fn iter12_python_if_elif_else_preserves_branches_and_comments() {
    let py_comments = "\
def f(x):
    if x > 0: # if_t
        y = 1
    elif x == 0: # elif_t
        y = 2
    else: # else_t
        y = 3
    return y
";
    let (m, aice) = to_aice_str(LanguageId::Python, py_comments, &TranspileOpts::default());
    assert!(aice.contains("y = 3"), "lost else body in:\n{aice}");
    assert_eq!(aice.matches("# if_t").count(), 1, "{aice}");
    assert_eq!(aice.matches("# elif_t").count(), 1, "{aice}");
    assert_eq!(aice.matches("# else_t").count(), 1, "{aice}");
    let after_else = aice.split("else:").nth(1).expect("missing else:");
    assert!(!after_else.contains("x == 0"), "elif leaked into else:\n{aice}");
    let reparsed = parse_aice(&aice).unwrap();
    assert_eq!(print_aice(&reparsed), aice);
    let nodocs = print_aice_with_opts(
        &m,
        &TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() },
    );
    assert!(!nodocs.contains("if_t") && !nodocs.contains("elif_t") && !nodocs.contains("else_t"), "{nodocs}");

    let py_plain = "def g(x):\n    if x > 0:\n        return 1\n    elif x == 0:\n        return 0\n    else:\n        return -1\n";
    let (_, plain_aice) = to_aice_str(LanguageId::Python, py_plain, &TranspileOpts::default());
    assert!(plain_aice.contains("ret -1") && !plain_aice.split("else:").nth(1).unwrap().contains("x == 0"), "{plain_aice}");
}

#[test]
fn iter12_consecutive_siblings_no_trailing_comment_duplication() {
    let cases: &[(LanguageId, &str, &[&str])] = &[
        (LanguageId::TypeScript, "export const a = 1; // t_first\nexport const b = 2; // t_second\n", &["t_first", "t_second"]),
        (LanguageId::Rust, "pub fn f(x: i64) -> i64 {\n    match x {\n        1 => 2, // arm_a\n        _ => 3, // arm_b\n    }\n}\n", &["arm_a", "arm_b"]),
        (LanguageId::Python, "a = 1 # py_a\nb = 2 # py_b\n", &["py_a", "py_b"]),
        (LanguageId::Go, "package main\nfunc f() int {\n\ta := 1 // go_a\n\tb := 2 // go_b\n\treturn a + b\n}\n", &["go_a", "go_b"]),
        (LanguageId::Css, ".a {\n  color: red; /* css_a */\n  margin: 0; /* css_b */\n}\n", &["css_a", "css_b"]),
        (LanguageId::Yaml, "a: 1 # y_a\nb: 2 # y_b\n", &["y_a", "y_b"]),
        (LanguageId::Xml, "<root>\n  <a/> <!-- xml_a_tail -->\n  <b/> <!-- xml_b_tail -->\n</root>\n", &["xml_a_tail", "xml_b_tail"]),
        (LanguageId::Html, "<div>a</div> <!-- h_a -->\n<div>b</div> <!-- h_b -->\n", &["h_a", "h_b"]),
        (LanguageId::Prisma, "model User {\n  id Int @id // pr_a\n  name String // pr_b\n}\n", &["pr_a", "pr_b"]),
        (LanguageId::GraphQl, "type User {\n  id: ID! # g_a\n  name: String # g_b\n}\n", &["g_a", "g_b"]),
        (LanguageId::AnsiSql, "SELECT 1; -- sq_a\nSELECT 2; -- sq_b\n", &["sq_a", "sq_b"]),
        (LanguageId::AnsiSql, "CREATE TABLE t (\n  id INT, -- col_a\n  name TEXT -- col_b\n);\n", &["col_a", "col_b"]),
        (LanguageId::Bash, "A=1 # sh_a\nB=2 # sh_b\n", &["sh_a", "sh_b"]),
    ];
    for (lang, src, markers) in cases {
        let (m, aice) = to_aice_str(*lang, src, &TranspileOpts::default());
        for mk in *markers {
            assert_eq!(aice.matches(mk).count(), 1, "{lang:?} expected count 1 for {mk:?}:\n{aice}");
        }
        let reparsed = parse_aice(&aice).unwrap_or_else(|e| panic!("{lang:?}: {e}\n{aice}"));
        assert!(!print_aice(&reparsed).is_empty());
        let nodocs = print_aice_with_opts(
            &m,
            &TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() },
        );
        for mk in *markers {
            assert!(!nodocs.contains(mk), "{lang:?} leaked {mk:?} when preserve_docs=false:\n{nodocs}");
        }
    }
}

#[test]
fn iter12_graphql_enum_comments_rd_sql_layout_cr_and_cpp_default_param() {
    let gql = "enum Role {\n  ADMIN # gql_enum_tail\n  USER # gql_enum_user\n}\n";
    let (gm, gaice) = to_aice_str(LanguageId::GraphQl, gql, &TranspileOpts::default());
    assert!(gaice.contains("ADMIN # gql_enum_tail"), "{gaice}");
    assert!(!gaice.contains("field \"# gql_enum_tail\""), "phantom comment field:\n{gaice}");
    assert_eq!(gaice.matches("gql_enum_tail").count(), 1, "{gaice}");
    assert_eq!(gaice.matches("gql_enum_user").count(), 1, "{gaice}");
    let g_nodocs = print_aice_with_opts(
        &gm,
        &TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() },
    );
    assert!(!g_nodocs.contains("gql_enum_tail"), "{g_nodocs}");
    assert!(parse_aice(&gaice).is_ok());

    let pg_ml = "/* pg1\npg2 */\nSELECT 1; /* pg3\npg4 */\n";
    let (_, pg_aice) = to_aice_str(LanguageId::PostgreSql, pg_ml, &TranspileOpts::default());
    assert!(pg_aice.contains("query \"postgresql\" \"select\":"), "misclassified SELECT:\n{pg_aice}");
    assert!(!pg_aice.contains("ddl:"), "phantom ddl item:\n{pg_aice}");
    for mk in ["pg1", "pg2", "pg3", "pg4"] {
        assert_eq!(pg_aice.matches(mk).count(), 1, "expected 1 {mk} in:\n{pg_aice}");
    }
    let nodocs_opts = TranspileOpts { compact: true, include_types: true, preserve_docs: false, ..TranspileOpts::default() };
    let (_, pg_nodocs) = to_aice_str(LanguageId::PostgreSql, pg_ml, &nodocs_opts);
    assert!(pg_nodocs.contains("query \"postgresql\" \"select\":"), "{pg_nodocs}");
    assert!(!pg_nodocs.contains("pg1") && !pg_nodocs.contains("pg3") && !pg_nodocs.contains("ddl:"), "{pg_nodocs}");

    let pg_cols = "CREATE TABLE t (\n  id INT, -- pg_col_1\n  name TEXT /* pg_col_2 */\n);\n";
    let (_, col_aice) = to_aice_str(LanguageId::PostgreSql, pg_cols, &TranspileOpts::default());
    assert_eq!(col_aice.matches("pg_col_1").count(), 1, "{col_aice}");
    assert_eq!(col_aice.matches("pg_col_2").count(), 1, "{col_aice}");
    let (_, col_nodocs) = to_aice_str(LanguageId::PostgreSql, pg_cols, &nodocs_opts);
    assert!(!col_nodocs.contains("pg_col_1") && !col_nodocs.contains("pg_col_2"), "{col_nodocs}");
    let my_cols = "CREATE TABLE t (\n  id INT # my_col_1\n);\n";
    let (_, my_aice) = to_aice_str(LanguageId::MySql, my_cols, &TranspileOpts::default());
    assert_eq!(my_aice.matches("my_col_1").count(), 1, "{my_aice}");

    let mut lm = AiceModule::new(LanguageId::Aice, "lc");
    lm.items.push(AiceItem::Component(ComponentDecl {
        vis: Visibility::Public,
        name: "Page".into(),
        type_params: Vec::new(),
        params: Vec::new(),
        has_doctype: false,
        body_stmts: Vec::new(),
        layout: vec![LayoutNode::Comment("h_c1\r\n\nh_c2\rline3".into())],
        trivia: Trivia::default(),
        span: Span::empty(),
    }));
    let lc_aice = print_aice(&lm);
    assert!(!lc_aice.contains('\r'), "raw CR leaked:\n{lc_aice:?}");
    assert!(lc_aice.contains("# h_c1\n  #\n  # h_c2\n  # line3"), "{lc_aice}");
    assert!(parse_aice(&lc_aice).is_ok(), "{lc_aice}");

    let cpp_def = "int inc(int x = 1) { return x + 1; }\n";
    let (_, cpp_aice) = to_aice_str(LanguageId::Cpp, cpp_def, &TranspileOpts::default());
    assert!(cpp_aice.contains("inc(x:int = 1)"), "dropped optional param:\n{cpp_aice}");
    assert!(parse_aice(&cpp_aice).is_ok());
}
