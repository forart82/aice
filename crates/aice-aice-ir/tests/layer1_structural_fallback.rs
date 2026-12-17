use aice_aice_ir::ir_code::{BinaryOp, Expr, FnBody, FnDecl, LiteralVal, Stmt};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice_with_opts;
use aice_aice_ir::{
    AiceItem, AiceModule, AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome,
    Visibility, ir_quality_guard,
};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn decompile_and_reparse(lang: LanguageId, vname: &str, src: &str) -> String {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let opts = TranspileOpts::default();
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &opts).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let aice = print_aice_with_opts(&m, &opts);
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| {
        panic!("parse_aice failed for {vname}: {e}\n--- AICE ---\n{aice}")
    });
    let aice2 = print_aice_with_opts(&reparsed, &opts);
    let reparsed2 = parse_aice(&aice2).unwrap_or_else(|e| {
        panic!("2nd parse_aice failed for {vname}: {e}\n--- AICE2 ---\n{aice2}")
    });
    assert_eq!(aice2, print_aice_with_opts(&reparsed2, &opts), "idempotence failed for {vname}");
    let _ = ir_quality_guard(src, &aice);
    aice
}

#[test]
fn layer1_raw_expr_and_stmt_quoting_roundtrip() {
    let cases = [
        ("single", "defer mu.Unlock()"),
        ("quoted", "static_assert(sizeof(int) >= 4, \"int32\");"),
        ("multiline", "do {\n  x += 1;\n} while (x < 3);"),
        ("triple_quote", "note(\"\"\"triple\"\"\");"),
        ("crlf", "a();\r\nb();"),
    ];
    for (tag, raw_text) in cases {
        let mut m = AiceModule::new(LanguageId::Cpp, "m");
        m.items.push(AiceItem::Fn(FnDecl {
            vis: Visibility::Public,
            is_async: false,
            is_static: false,
            name: format!("f_{tag}"),
            type_params: Vec::new(),
            params: Vec::new(),
            return_type: None,
            body: FnBody::Block(vec![
                Stmt::Raw { text: raw_text.to_string(), trivia: Default::default() },
                Stmt::Expr {
                    expr: Expr::Binary {
                        op: BinaryOp::Add,
                        left: Box::new(Expr::Raw("a::b<int>".into())),
                        right: Box::new(Expr::Literal(LiteralVal::Int("1".into()))),
                    },
                    trivia: Default::default(),
                },
            ]),
            decorators: Vec::new(),
            trivia: Default::default(),
            span: Default::default(),
        }));
        let aice = print_aice_with_opts(&m, &TranspileOpts::default());
        let parsed = parse_aice(&aice).unwrap_or_else(|e| panic!("{tag}: {e}\n{aice}"));
        let AiceItem::Fn(f) = &parsed.items[0] else { panic!("expected fn") };
        let FnBody::Block(stmts) = &f.body else { panic!("expected block") };
        assert!(matches!(&stmts[0], Stmt::Raw { text, .. } if text == raw_text), "{tag}: {stmts:?}");
        assert!(matches!(&stmts[1], Stmt::Expr { expr: Expr::Binary { .. }, .. }), "{tag}: {stmts:?}");
    }
}

#[test]
fn layer1_polyglot_structural_fallback_constructs_decompile_and_reparse() {
    let cases: &[(LanguageId, &str, &str)] = &[
        (
            LanguageId::CSharp,
            "Box.cs",
            "public delegate void Notify(string msg);\npublic class Box { public event Notify? Changed; public int this[int i] => i * 2; }\n",
        ),
        (
            LanguageId::Cpp,
            "fb.cpp",
            "struct Pair { int a; friend int sum(const Pair& p); };\nint run(int n) { static_assert(sizeof(int) >= 4, \"ok\"); int s = 0; do { s += n--; } while (n > 0); return s; }\n",
        ),
        (
            LanguageId::Rust,
            "fb.rs",
            "pub const LIMIT: usize = 64;\npub fn scan(opt: Option<i32>) -> i32 { let Some(v) = opt else { return 0; }; 'outer: loop { break 'outer; } v }\n",
        ),
        (
            LanguageId::Go,
            "fb.go",
            "package p\ntype ID = string\nfunc drain(ch chan int) int { select { case v := <-ch: return v default: return 0 } }\n",
        ),
        (
            LanguageId::Java,
            "Rec.java",
            "public record Pair(int a, int b) { public synchronized int sum() { return a + b; } }\n",
        ),
        (
            LanguageId::Kotlin,
            "fb.kt",
            "class Box(val n: Int) { companion object { const val MAX = 10 } fun loopDown(k: Int): Int { var x = k; do { x -= 1 } while (x > 0); return x } }\n",
        ),
        (
            LanguageId::Php,
            "fb.php",
            "<?php\ndeclare(strict_types=1);\ntrait Loggable { public function tag(): string { return 'ok'; } }\n",
        ),
        (
            LanguageId::Python,
            "fb.py",
            "def stream(items):\n    yield from items\n\ndef classify(v):\n    match v:\n        case 0:\n            return 'zero'\n        case _:\n            return 'other'\n",
        ),
        (
            LanguageId::Dart,
            "fb.dart",
            "mixin Logger { void log(String s) {} }\nclass Vec { final int x; const Vec(this.x); Vec operator +(Vec o) => Vec(x + o.x); }\n",
        ),
        (
            LanguageId::TypeScript,
            "fb.ts",
            "export namespace Core { export interface MapLike { [k: string]: number; } }\nexport class C { static { console.log(1); } }\n",
        ),
    ];

    for (lang, vname, src) in cases {
        let aice = decompile_and_reparse(*lang, vname, src);
        assert!(!aice.trim().is_empty(), "{vname} produced empty AICE");
    }
}
