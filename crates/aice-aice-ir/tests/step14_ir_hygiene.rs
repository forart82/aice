use std::path::Path;

use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice_with_opts;
use aice_aice_ir::{
    AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome, ir_quality_guard,
};
use aice_ast_engine::{DefaultSyntaxFirewall, EngineRegistry};
use aice_lang_registry::{AdapterLookup, FirewallVerdict, LanguageId, SyntaxFirewall};

fn transpile_and_roundtrip(lang: LanguageId, vname: &str, src: &str) -> (String, String) {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let fw = DefaultSyntaxFirewall;
    let opts = TranspileOpts::default();
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &opts).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let aice = print_aice_with_opts(&m, &opts);
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| {
        panic!("parse_aice failed for {vname}: {e}\n--- AICE ---\n{aice}")
    });
    let native = tr.to_native(&reparsed, lang).unwrap_or_else(|e| {
        panic!("to_native failed for {vname}: {e}\n--- AICE ---\n{aice}")
    });
    let verdict = fw.verify(&native, Path::new(vname), lang);
    assert_eq!(
        verdict,
        FirewallVerdict::Valid,
        "firewall rejected {vname}:\n--- NATIVE ---\n{native}\n--- AICE ---\n{aice}"
    );
    // 2x idempotence check
    let tree2 = reg.adapter(lang).unwrap().parse_cst(&native).unwrap();
    let TranspileOutcome::Transpiled(m2) = tr.to_aice(&tree2, &native, &opts).unwrap() else {
        panic!("expected 2nd Transpiled for {lang:?}");
    };
    let aice2 = print_aice_with_opts(&m2, &opts);
    assert_eq!(aice, aice2, "2x AICE mismatch for {vname}:\n--- A1 ---\n{aice}\n--- A2 ---\n{aice2}");
    (aice, native)
}

#[test]
fn emit_module_header_default_true_and_opt_out() {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let src = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
    let tree = reg.adapter(LanguageId::Rust).unwrap().parse_cst(src).unwrap();

    let def = TranspileOpts::default();
    assert!(def.emit_module_header);
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &def).unwrap() else {
        panic!("expected Transpiled");
    };
    let with_hdr = print_aice_with_opts(&m, &def);
    assert!(with_hdr.starts_with("module "), "default must emit module header:\n{with_hdr}");

    let no_hdr_opts = TranspileOpts { emit_module_header: false, ..TranspileOpts::default() };
    let without_hdr = print_aice_with_opts(&m, &no_hdr_opts);
    assert!(
        !without_hdr.starts_with("module ") && !without_hdr.contains("\nmodule "),
        "emit_module_header=false leaked module header:\n{without_hdr}"
    );
    assert!(without_hdr.contains("pub fn add(a:i32, b:i32) -> i32"), "{without_hdr}");
}

#[test]
fn ir_quality_guard_enforces_raw_and_directive_size_limit() {
    // Clean IR (no raw/directive wrapper) always passes regardless of length.
    assert!(ir_quality_guard("x", "fn long_clean_function_name(a: i32) -> i32:\n  ret a + 1\n"));
    assert!(ir_quality_guard("", ""));

    // Exact 110% threshold with raw wrapper: 100 bytes native -> 110 allowed, 111 rejected.
    let native_100 = "a".repeat(100);
    let ir_110 = format!("raw \"{}\"", "x".repeat(104));
    assert_eq!(ir_110.len(), 110);
    assert!(ir_quality_guard(&native_100, &ir_110));

    let ir_111 = format!("raw \"{}\"", "x".repeat(105));
    assert_eq!(ir_111.len(), 111);
    assert!(!ir_quality_guard(&native_100, &ir_111));

    // Directive wrapper exceeding 110% is rejected; under 110% passes.
    let dir_big = format!("directive \"{}\"", "y".repeat(100));
    assert!(!ir_quality_guard(&native_100, &dir_big));
    let dir_small = "directive \"ok\"";
    assert!(ir_quality_guard(&native_100, dir_small));

    // Multiline raw triple-quote wrapper starts with `raw "` and must also trigger guard.
    let multi_raw = format!("raw \"\"\"\n{}\n\"\"\"", "z".repeat(110));
    assert!(!ir_quality_guard(&native_100, &multi_raw));

    // Hostile empty native with raw wrapper must fail.
    assert!(!ir_quality_guard("", "raw \"x\""));
}

#[test]
fn rust_ranges_let_else_async_and_chars_have_zero_raw_bloat() {
    let src = r#"pub async fn process(opt: Option<usize>, xs: &[i32], ch: char, b: u8) -> usize {
    let Some(n) = opt else { return 0; };
    let mut sum = 0usize;
    for i in 0..n {
        sum += i;
    }
    for j in 0..=n {
        sum += j;
    }
    let slice_len = xs[1..3].len() + xs[..2].len() + xs[1..].len();
    let total: usize = (0..n).sum();
    let fut = async { total + slice_len };
    let moved = async move { sum + 1 };
    let flag = ch == 'a' || ch == '\n' || b == b'z';
    if flag {
        fut.await + moved.await
    } else {
        0
    }
}
"#;
    let (aice, native) = transpile_and_roundtrip(LanguageId::Rust, "hygiene.rs", src);
    assert!(!aice.contains("raw \""), "Rust IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("let Some(n) = opt else { return 0; };"), "{aice}");
    assert!(aice.contains("for i in 0..n:"), "{aice}");
    assert!(aice.contains("for j in 0..=n:"), "{aice}");
    assert!(aice.contains("(0..n).sum()"), "{aice}");
    assert!(aice.contains("xs[1..3]"), "{aice}");
    assert!(aice.contains("async { total + slice_len }"), "{aice}");
    assert!(aice.contains("async move { sum + 1 }"), "{aice}");
    assert!(aice.contains("'a'") && aice.contains("'\\n'") && aice.contains("b'z'"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "Rust IR failed quality guard:\n{aice}");
    assert!(native.contains("let Some(n) = opt else { return 0; };"), "{native}");
    assert!(native.contains("0..=n") && native.contains("(0..n).sum()"), "{native}");

    // Multi-line let...else and multi-line async block also avoid raw wrappers and roundtrip 2x.
    let multi_rs = r#"pub async fn multi(opt: Option<i32>) -> i32 {
    let Some(v) = opt else {
        let fallback = 0;
        return fallback;
    };
    let task = async {
        let doubled = v * 2;
        doubled + 1
    };
    task.await
}
"#;
    let (maice, mnat) = transpile_and_roundtrip(LanguageId::Rust, "multi.rs", multi_rs);
    assert!(!maice.contains("raw \""), "multi-line Rust emitted raw wrapper:\n{maice}");
    assert!(mnat.contains("let Some(v) = opt else") && mnat.contains("task.await"), "{mnat}");
}

#[test]
fn php_arrow_functions_have_zero_raw_bloat() {
    let src = r#"<?php
function transform(array $items, int $scale): array {
    $double = fn($x) => $x * 2;
    $zeroArg = fn() => $scale;
    $typed = fn(int $x): int => $x + $scale;
    $nullable = static fn(?int $x = null): int => $x ?? 0;
    return array_map(fn($v) => $double($v) + $zeroArg() + $typed($v) + $nullable($v), $items);
}
"#;
    let (aice, native) = transpile_and_roundtrip(LanguageId::Php, "arrow.php", src);
    assert!(!aice.contains("raw \""), "PHP IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("fn($x) => $x * 2"), "{aice}");
    assert!(aice.contains("fn(int $x): int => $x + $scale"), "{aice}");
    assert!(aice.contains("static fn(?int $x = null): int => $x ?? 0"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "PHP IR failed quality guard:\n{aice}");
    assert!(native.contains("fn($x) => $x * 2"), "{native}");
    assert!(native.contains("static fn(?int $x = null): int => $x ?? 0"), "{native}");
}

#[test]
fn go_composite_literals_and_runes_have_zero_raw_bloat() {
    let src = r#"package demo

type Order struct {
	ID   int
	Name string
}

func build() (Order, []int, map[string]int, rune) {
	o := Order{ID: 7, Name: "alpha"}
	nums := []int{1, 2, 3}
	scores := map[string]int{"alice": 10, "bob": 20}
	r := 'k'
	return o, nums, scores, r
}
"#;
    let (aice, native) = transpile_and_roundtrip(LanguageId::Go, "comp.go", src);
    assert!(!aice.contains("raw \""), "Go IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("Order{ID: 7, Name: \"alpha\"}"), "{aice}");
    assert!(aice.contains("[]int{1, 2, 3}"), "{aice}");
    assert!(aice.contains("map[string]int{\"alice\": 10, \"bob\": 20}"), "{aice}");
    assert!(aice.contains("'k'"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "Go IR failed quality guard:\n{aice}");
    assert!(native.contains("map[string]int{\"alice\": 10, \"bob\": 20}"), "{native}");
}

#[test]
fn python_with_and_assert_have_zero_raw_bloat() {
    let src = r#"def load_config(path, ctx):
    assert path, "path required"
    assert ctx is not None
    if path:
        with open(path) as handle:
            data = handle.read()
            assert len(data) > 0, "empty file"
    return path

async def run_session(ctx):
    async with ctx as session:
        return session
"#;
    let (aice, native) = transpile_and_roundtrip(LanguageId::Python, "cfg.py", src);
    assert!(!aice.contains("raw \""), "Python IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("assert path, \"path required\""), "{aice}");
    assert!(aice.contains("with open(path) as handle:"), "{aice}");
    assert!(aice.contains("async with ctx as session:"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "Python IR failed quality guard:\n{aice}");
    assert!(native.contains("assert path, \"path required\""), "{native}");
    assert!(native.contains("with open(path) as handle:"), "{native}");
    assert!(native.contains("async with ctx as session:"), "{native}");
}

#[test]
fn adversarial_assert_call_and_non_php_closures_remain_intact() {
    // JS `assert(x)` is a function call, NOT a Python `assert` statement.
    let js = "export function check(x) {\n  assert(x > 0);\n  return x;\n}\n";
    let (js_aice, js_nat) = transpile_and_roundtrip(LanguageId::JavaScript, "chk.js", js);
    assert!(!js_aice.contains("raw \""), "{js_aice}");
    assert!(js_nat.contains("assert(x > 0);"), "{js_nat}");

    // Manual AICE non-PHP arrow closure `fn(x) => x + 1` must still parse and compile for TS.
    let manual = "module typescript\npub fn demo():\n  f := fn(x) => x + 1\n  ret f(2)\n";
    let parsed = parse_aice(manual).expect("parse non-php arrow closure");
    let ts_nat = DefaultAiceTranspiler.to_native(&parsed, LanguageId::TypeScript).unwrap();
    assert!(ts_nat.contains("(x) => x + 1"), "{ts_nat}");
}
