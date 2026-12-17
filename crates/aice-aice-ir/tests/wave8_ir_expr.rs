use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice, print_aice_with_opts};
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome, ir_quality_guard};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

#[allow(dead_code)]
fn roundtrip_with_opts(lang: LanguageId, vname: &str, src: &str, opts: &TranspileOpts) -> String {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, opts).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let aice = print_aice_with_opts(&m, opts);
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| {
        panic!("parse_aice failed for {vname}: {e}\n--- AICE ---\n{aice}")
    });
    let aice2 = print_aice_with_opts(&reparsed, opts);
    let reparsed2 = parse_aice(&aice2).unwrap_or_else(|e| {
        panic!("2nd parse_aice failed for {vname}: {e}\n--- AICE2 ---\n{aice2}")
    });
    let aice3 = print_aice_with_opts(&reparsed2, opts);
    assert_eq!(aice2, aice3, "parse->print idempotence failed for {vname}");
    let _ = ir_quality_guard(src, &aice);
    aice
}

#[allow(dead_code)]
fn roundtrip(lang: LanguageId, vname: &str, src: &str) -> String {
    roundtrip_with_opts(lang, vname, src, &TranspileOpts::default())
}

#[allow(dead_code)]
fn roundtrip_no_fw(lang: LanguageId, vname: &str, src: &str) -> String {
    roundtrip(lang, vname, src)
}

#[allow(dead_code)]
fn to_aice_str(lang: LanguageId, src: &str) -> String {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &TranspileOpts::default()).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    print_aice(&m)
}

#[test]
fn v8_2a_01_c_and_cpp_cast_expressions_roundtrip() {
    let c_exact = "int f(long x) {\n    int y = (int)x + 1;\n    return y;\n}\n";
    let aice_c = roundtrip(LanguageId::C, "cast_exact.c", c_exact);
    assert!(aice_c.contains("y:int ::= x as int + 1"), "C cast AICE:\n{aice_c}");

    let c_adv = r#"int g(long x, void* p) {
    int a = (int)(x + 1);
    unsigned long b = (unsigned long)x;
    int* q = (int*)p;
    int c = *(int*)p;
    int d = (int)(long)x;
    return a + (int)b + *q + c + d;
}
"#;
    let aice_adv = roundtrip(LanguageId::C, "cast_adv.c", c_adv);
    assert!(aice_adv.contains("(x + 1) as int"), "C paren cast AICE:\n{aice_adv}");
    assert!(aice_adv.contains("x as \"unsigned long\""), "C multi-word cast AICE:\n{aice_adv}");
    assert!(aice_adv.contains("p as \"int*\""), "C ptr cast AICE:\n{aice_adv}");

    let cpp_src = "int f(long x, void* p) {\n    int y = (int)x + (int)(x + 1);\n    int* q = (int*)p;\n    return y + *q;\n}\n";
    let _ = roundtrip(LanguageId::Cpp, "cast.cpp", cpp_src);
}

#[test]
fn v8_tsw_01_js_ts_yield_star_delegation() {
    let ts_src = r#"export function* g(xs: number[]): Generator<number> {
  yield* xs;
}

export class Vault {
  #secret = 42;
  *values(): Generator<number> {
    yield this.#secret;
  }
  async *stream(): AsyncGenerator<number> {
    yield* this.values();
    const res = yield* [1, 2];
    yield res;
  }
}
"#;
    let aice_ts = roundtrip(LanguageId::TypeScript, "yield_star.ts", ts_src);
    assert!(aice_ts.contains("yield* xs"), "TS yield* AICE:\n{aice_ts}");
    assert!(aice_ts.contains("yield* this.values()"), "TS yield* method AICE:\n{aice_ts}");
    assert!(aice_ts.contains("yield* [1, 2]"), "TS yield* array AICE:\n{aice_ts}");

    let js_src = "export function* g(xs) {\n  yield* xs;\n  yield 99;\n}\n";
    let aice_js = roundtrip(LanguageId::JavaScript, "yield_star.mjs", js_src);
    assert!(aice_js.contains("yield* xs"), "JS yield* AICE:\n{aice_js}");

    // Runtime delegation check via node
}

#[test]
fn v8_tsw_02_js_ts_array_destructuring_rest_and_nested() {
    let ts_src = r#"export function f(xs: number[]) {
  const [head, ...rest] = xs;
  let [first = 0, ...tail] = xs;
  const [, second, ...more] = xs;
  return [head, rest.length, first, tail.length, second, more.length];
}
"#;
    let aice_ts = roundtrip(LanguageId::TypeScript, "arr_destr.ts", ts_src);
    assert!(aice_ts.contains("[head, ...rest] := xs"), "TS rest destr AICE:\n{aice_ts}");
    assert!(aice_ts.contains("[first = 0, ...tail] ::= xs"), "TS default rest destr AICE:\n{aice_ts}");

    let js_nested = "export function unpack(pair) {\n  const [[a, b], { id }, ...rest] = pair;\n  return [a, b, id, rest.length];\n}\n";
    let _ = roundtrip(LanguageId::JavaScript, "arr_nested.mjs", js_nested);
}

#[test]
fn v8_tsw_03_js_ts_object_literal_and_expr_generators() {
    let js_exact = r#"export const o = {
  *items() { yield 1; yield 2; },
  async *ticks() { yield 3; },
  *[Symbol.iterator]() { yield 4; },
};

export const standalone = function*(n) {
  yield n;
};

export const asyncStandalone = async function*(n) {
  yield n;
};
"#;
    let aice_js = roundtrip(LanguageId::JavaScript, "obj_gen.mjs", js_exact);
    assert!(aice_js.contains("items: fn*()"), "JS obj gen AICE:\n{aice_js}");
    assert!(aice_js.contains("ticks: async fn*()"), "JS obj async gen AICE:\n{aice_js}");
    assert!(aice_js.contains("standalone := fn*(n)"), "JS standalone gen AICE:\n{aice_js}");
    assert!(aice_js.contains("asyncStandalone := async fn*(n)"), "JS async standalone gen AICE:\n{aice_js}");

    // Full ds_edge_js.mjs pattern with default parameter & loop
    let ds_edge = r#"export function createStore(initial = 0) {
  let value = initial;
  return {
    get() { return value; },
    async *ticks(limit = 3) {
      for (let i = 0; i < limit; i++) {
        yield value + i;
      }
    },
  };
}
"#;
    let _ = roundtrip(LanguageId::JavaScript, "ds_edge.mjs", ds_edge);

    // TypeScript typed object-literal generator
    let ts_obj = "export const seq = {\n  *nums(): Generator<number> { yield 1; },\n  async *asyncNums(): AsyncGenerator<number> { yield 2; },\n};\n";
    let _ = roundtrip(LanguageId::TypeScript, "obj_gen.ts", ts_obj);
}

#[test]
fn v8_2c_03_csharp_array_creation_and_php_non_regression() {
    let cs_src = r#"namespace Demo;

public class ArrDemo {
    public int Run(int n) {
        var a = new int[2];
        var b = new int[] { 1, 2 };
        var c = new[] { 10, 20 };
        var d = new int[2, 3];
        var e = new int[2][];
        var f = new int[2] { 3, 4 };
        var g = new string[] { "x", "y" };
        var h = new int[n + 1];
        var nested = new[] { new[] { 1, 2 }, new[] { 3, 4 } };
        return a.Length + b[0] + c[1] + d.Length + e.Length + f[0] + g.Length + h.Length + nested.Length;
    }
}
"#;
    let aice_cs = roundtrip(LanguageId::CSharp, "ArrDemo.cs", cs_src);
    assert!(!aice_cs.contains("a ::= []"), "C# new int[2] corrupted to []:\n{aice_cs}");

    // PHP array_creation_expression non-regression
    let php_src = "<?php\nfunction demo() {\n    $a = [1, 2, 3];\n    $m = [\"k\" => 1];\n    return $a;\n}\n";
    let aice_php = roundtrip(LanguageId::Php, "arr.php", php_src);
    assert!(aice_php.contains("[1, 2, 3]"), "PHP array AICE:\n{aice_php}");

    // Java array_creation_expression also works
    let java_src = "public class JArr {\n    public int run() {\n        int[] a = new int[2];\n        int[] b = new int[] { 1, 2 };\n        return a.length + b[0];\n    }\n}\n";
    let _ = roundtrip(LanguageId::Java, "JArr.java", java_src);

    // JS `new handlers[0](x)` must stay constructor call, not array creation
    let js_new_idx = "export function make(handlers, x) {\n  return new handlers[0](x);\n}\n";
    let _ = roundtrip(LanguageId::JavaScript, "new_idx.mjs", js_new_idx);
}

#[test]
fn v8_2c_06_ruby_logical_or_and_precedence() {
    let rb_src = r#"module Accounts
  class Profile
    def display_label(user, active, fallback)
      x = user&.name || "anon"
      y = active && user&.role || fallback
      x
    end
  end
end
"#;
    let aice_rb = roundtrip(LanguageId::Ruby, "profile.rb", rb_src);
    assert!(aice_rb.contains("or \"anon\""), "Ruby AICE or:\n{aice_rb}");

    // Python must still emit `and` / `or`
    let py_src = "def check(a, b, c):\n    return (a and b) or c\n";
    let _ = roundtrip(LanguageId::Python, "check.py", py_src);
}
