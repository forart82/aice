use aice_aice_ir::ir::{AiceItem, Expr, FnBody, Stmt};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice;

fn assert_if_not_escaped(stmts: &[Stmt], label: &str) {
    assert_eq!(stmts.len(), 2, "{label}: expected 2 stmts, got {stmts:?}");
    let Stmt::If { then_body, .. } = &stmts[0] else {
        panic!("{label}: expected Stmt::If at [0], got {:?}", stmts[0]);
    };
    assert_eq!(then_body.len(), 2, "{label}: then_body escaped if: {then_body:?}");
}

#[test]
fn iter8_colon_return_type_class_methods_and_map_guards() {
    let src = "\
module m
class C:
  val: int = 0
  get prop() -> int: {
    if true:
      x := 1
      ret x
    ret 0
  }
  get propRec() -> { a: int }: {
    if true:
      x := 1
      ret x
    ret 0
  }
  static get count() -> int: {
    if true:
      x := 1
      ret x
    ret 0
  }
  set prop(v:int) -> void: {
    if v > 0:
      this.val = v
      ret
    this.val = 0
  }
  constructor(v:int) -> void: {
    if v > 0:
      this.val = v
      ret
    this.val = 0
  }
";
    let m = parse_aice(src).unwrap_or_else(|e| panic!("class colon+ret failed: {e}"));
    let AiceItem::Class(cd) = &m.items[0] else { panic!("expected Class"); };
    assert_eq!(cd.methods.len(), 5, "expected 5 methods, got {:?}", cd.methods);
    for meth in &cd.methods {
        let FnBody::Block(stmts) = &meth.body else {
            panic!("method {} expected Block, got {:?}", meth.name, meth.body);
        };
        assert_if_not_escaped(stmts, &meth.name);
    }
    let printed = print_aice(&m);
    assert!(parse_aice(&printed).is_ok(), "reparse failed:\n{printed}");

    let map_guard_src = "\
module m
fn check(x:any) -> any:
  rec := {
    a: { b: 1 }
  }
  if x == { a: 1 }: {
    y := 2
    ret y
  }
  ret rec
";
    let mg = parse_aice(map_guard_src).unwrap_or_else(|e| panic!("map guard failed: {e}"));
    let AiceItem::Fn(fd) = &mg.items[0] else { panic!("expected Fn"); };
    let FnBody::Block(stmts) = &fd.body else { panic!("expected Block"); };
    assert_eq!(stmts.len(), 3, "expected 3 stmts, got {stmts:?}");
    assert!(matches!(&stmts[0], Stmt::Let { init: Some(Expr::Record(_)), .. }));
    let Stmt::If { then_body, .. } = &stmts[1] else { panic!("expected Stmt::If"); };
    assert_eq!(then_body.len(), 2, "if x == {{ a: 1 }} escaped: {then_body:?}");
}
