use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice, print_aice_with_opts};
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

#[test]
fn iter10_trailing_comments_decompile_parse_and_preserve_docs_toggle() {
    let reg = EngineRegistry::default();
    let transpiler = DefaultAiceTranspiler;
    let cases: &[(LanguageId, &str, &str)] = &[
        (
            LanguageId::TypeScript,
            "export function f(): number {\n  return 1; // last_stmt_tail\n}\n",
            "last_stmt_tail",
        ),
        (LanguageId::Html, "<div>hi</div> <!-- html_single -->\n", "html_single"),
        (LanguageId::Yaml, "a: 1 # yaml_single\n", "yaml_single"),
        (LanguageId::Toml, "a = 1 # toml_single\nb = 2\n", "toml_single"),
    ];

    for (lang, src, marker) in cases {
        let tree = reg.adapter(*lang).unwrap().parse_cst(src).unwrap();
        let TranspileOutcome::Transpiled(m) = transpiler
            .to_aice(&tree, src, &TranspileOpts::default())
            .unwrap()
        else {
            panic!("expected Transpiled for {lang:?}");
        };
        let aice = print_aice(&m);
        assert!(aice.contains(marker), "{lang:?} missing {marker:?} in AICE:\n{aice}");

        let reparsed = parse_aice(&aice)
            .unwrap_or_else(|e| panic!("reparse failed for {lang:?}: {e}\n{aice}"));
        let reprinted = print_aice(&reparsed);
        assert!(
            reprinted.contains(marker),
            "{lang:?} lost {marker:?} after parse_aice -> print_aice:\n{reprinted}"
        );

        let no_docs = print_aice_with_opts(
            &m,
            &TranspileOpts {
                compact: true,
                include_types: true,
                preserve_docs: false,
                ..TranspileOpts::default()
            },
        );
        assert!(
            !no_docs.contains(marker),
            "{lang:?} emitted {marker:?} with preserve_docs=false:\n{no_docs}"
        );
    }
}

#[test]
fn iter10_trailing_comments_in_cf_blocks_domain_and_db_roundtrip() {
    let aice = "\
module mixed_trail
pub fn flow(x: int) -> int: # fn_tail
  if x > 0: # if_tail
    ret 1 # ret_tail
  for i in [1, 2]: # for_tail
    pass
  while x > 10: # while_tail
    break
  try: # try_tail
    ret 0
  catch e: # catch_tail
    ret -1
  match x: # match_tail
    1 => 2
    _ => 3
style \".btn\": # rule_tail
  color: red # prop_tail
data toml: # data_tail
  section \"pkg\": # sec_tail
    name: \"demo\" # scalar_tail
table \"users\": # tbl_tail
  col \"id\": \"INT\" # col_tail
";
    let parsed = parse_aice(aice).expect("parse mixed_trail");
    let printed = print_aice(&parsed);
    for marker in [
        "fn_tail", "if_tail", "ret_tail", "for_tail", "while_tail", "try_tail", "catch_tail",
        "match_tail", "rule_tail", "prop_tail", "data_tail", "sec_tail", "scalar_tail",
        "tbl_tail", "col_tail",
    ] {
        assert!(printed.contains(marker), "missing {marker} in:\n{printed}");
    }
    let reparsed = parse_aice(&printed).expect("reparse mixed_trail");
    assert_eq!(parsed.items.len(), reparsed.items.len());
}
