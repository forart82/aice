use aice_aice_ir::ir::{AiceItem, AiceModule, FnBody, FnDecl, Span, Trivia, Visibility};
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice_guarded_items, print_aice_with_opts};
use aice_aice_ir::{
    AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome, ir_quality_guard,
    ir_quality_guard_with,
};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn transpile_and_roundtrip(lang: LanguageId, vname: &str, src: &str) -> String {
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
    let aice3 = print_aice_with_opts(&reparsed2, &opts);
    assert_eq!(aice2, aice3, "parse->print idempotence mismatch for {vname}:\n--- A2 ---\n{aice2}\n--- A3 ---\n{aice3}");
    aice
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
fn ir_quality_guard_is_universal_without_wrapper_bypass() {
    // Negative gate against old `has_wrapper` bypass: clean IR (ZERO `raw "` / `directive "`)
    // that expands > 1.10x MUST be rejected!
    assert!(!ir_quality_guard(
        "x",
        "fn long_clean_function_name(a: i32) -> i32:\n  ret a + 1\n"
    ));
    assert!(!ir_quality_guard_with(
        "use std::fs;",
        "import \"std::fs\"",
        |s| s.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).count() + s.matches('"').count()
    ));

    // Empty / zero-cost edge cases must never panic or divide by zero.
    assert!(ir_quality_guard("", ""));
    assert!(ir_quality_guard_with("", "", |_| 0));
    assert!(!ir_quality_guard_with("", "x", str::len));
    assert!(!ir_quality_guard_with("anything", "x", |s| if s == "x" { 1 } else { 0 }));

    // Exact 110% boundary via `ir_quality_guard_with`: 110/100 passes, 111/100 fails (zero wrappers).
    assert!(ir_quality_guard_with("n", "i", |s| if s == "n" { 100 } else { 110 }));
    assert!(!ir_quality_guard_with("n", "i", |s| if s == "n" { 100 } else { 111 }));
    assert!(ir_quality_guard_with("n", "i", |s| if s == "n" { 10 } else { 11 }));
    assert!(!ir_quality_guard_with("n", "i", |s| if s == "n" { 9 } else { 10 }));

    // Exact 110% threshold with byte length (both wrapped and unwrapped).
    let native_100 = "a".repeat(100);
    let clean_110 = "b".repeat(110);
    let clean_111 = "b".repeat(111);
    assert!(ir_quality_guard(&native_100, &clean_110));
    assert!(!ir_quality_guard(&native_100, &clean_111));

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

    // Multiline raw triple-quote wrapper exceeding 110% fails.
    let multi_raw = format!("raw \"\"\"\n{}\n\"\"\"", "z".repeat(110));
    assert!(!ir_quality_guard(&native_100, &multi_raw));

    // Hostile empty native with any non-empty IR fails.
    assert!(!ir_quality_guard("", "raw \"x\""));
    assert!(!ir_quality_guard("", "x := 1"));
}

#[test]
fn per_block_guarded_print_falls_back_bloated_non_wrapped_block_and_keeps_compact_sibling() {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    // Block 1 (compact_sum) compresses well below 1.0x in AICE IR (zero raw/directive wrappers).
    // Block 2 (`use std::io;`) expands > 1.10x (`import "std::io"`, 16 bytes vs 12 bytes = 1.33x)
    // WITHOUT any `raw "` or `directive "` wrapper!
    let src = concat!(
        "pub fn compact_sum(alpha: i32, beta: i32, gamma: i32) -> i32 {\n",
        "    let mut total = alpha + beta;\n",
        "    if total > gamma {\n",
        "        return total - gamma;\n",
        "    } else {\n",
        "        return total + gamma;\n",
        "    }\n",
        "}\n",
        "\n",
        "use std::io;\n",
        "\n",
        // Step 22 (Rule 4 `<= 0.85x` emit gate): a second, genuinely compressible block keeps the
        // assembled mixed output (incl. `// [L..]` anchor + `[ir:read-only]` tag) under 0.85x.
        "pub fn compact_gate(seed: i64) -> i64 {\n",
        "    if seed > 1 {\n",
        "        if seed < 100 {\n",
        "            if seed != 7 {\n",
        "                return seed;\n",
        "            }\n",
        "        }\n",
        "    }\n",
        "    seed\n",
        "}\n",
    );
    let tree = reg.adapter(LanguageId::Rust).unwrap().parse_cst(src).unwrap();
    let opts = TranspileOpts::default();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &opts).unwrap() else {
        panic!("expected Transpiled");
    };
    // Confirm the raw IR had zero `raw "`/`directive "` wrappers yet `use std::io;` expanded >1.10x.
    let raw_ir = print_aice_with_opts(&m, &opts);
    assert!(!raw_ir.contains("raw \"") && !raw_ir.contains("directive \""), "{raw_ir}");
    assert!(raw_ir.contains("import \"std::io\""), "{raw_ir}");

    let guarded = print_aice_guarded_items(&m, src, &opts, str::len);
    assert!(guarded.starts_with("module rust\n"), "header kept outside per-block ratio:\n{guarded}");
    assert!(guarded.contains("pub fn compact_sum(") && guarded.contains("ret total - gamma"), "compact sibling must stay in IR:\n{guarded}");
    assert!(guarded.contains("use std::io;"), "bloated non-wrapped block must fall back to verbatim native:\n{guarded}");
    assert!(!guarded.contains("import \"std::io\""), "bloated IR import must not leak:\n{guarded}");
    assert!(guarded.contains("// [L10-L10]"), "mixed fallback block after IR must preserve line anchor:\n{guarded}");
}

#[test]
fn per_block_guarded_print_fails_conservative_on_unanchored_item_and_stays_dep_free() {
    // 1. Crate dependency boundary: aice-aice-ir Cargo.toml must NOT pull bpe-openai or aice-telemetry.
    let cargo_toml = include_str!("../Cargo.toml");
    assert!(!cargo_toml.contains("bpe-openai"), "aice-aice-ir must stay dep-free (no bpe-openai)");
    assert!(!cargo_toml.contains("aice-telemetry"), "aice-aice-ir must stay dep-free (no aice-telemetry)");

    // 2. Unanchored / synthetic AiceItem (Span::empty()) must fail conservative to verbatim native.
    let native = "pub fn ok() -> i32 { 1 }\n";
    let mut m = AiceModule::new(LanguageId::Rust, "rust");
    m.items.push(AiceItem::Fn(FnDecl {
        vis: Visibility::Public,
        is_async: false,
        is_static: false,
        decorators: Vec::new(),
        name: "synthetic_bloated_fn_with_long_name_that_exceeds_native".into(),
        type_params: Vec::new(),
        params: Vec::new(),
        return_type: None,
        body: FnBody::Block(Vec::new()),
        trivia: Trivia::default(),
        span: Span::empty(),
    }));
    let out = print_aice_guarded_items(&m, native, &TranspileOpts::default(), str::len);
    assert_eq!(out, native, "unanchored synthetic item must fall back conservatively to verbatim native");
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
    let aice = transpile_and_roundtrip(LanguageId::Rust, "hygiene.rs", src);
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
    let maice = transpile_and_roundtrip(LanguageId::Rust, "multi.rs", multi_rs);
    assert!(!maice.contains("raw \""), "multi-line Rust emitted raw wrapper:\n{maice}");
    assert!(maice.contains("ret await task"), "{maice}");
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
    let aice = transpile_and_roundtrip(LanguageId::Php, "arrow.php", src);
    assert!(!aice.contains("raw \""), "PHP IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("fn($x) => $x * 2"), "{aice}");
    assert!(aice.contains("fn(int $x): int => $x + $scale"), "{aice}");
    assert!(aice.contains("static fn(?int $x = null): int => $x ?? 0"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "PHP IR failed quality guard:\n{aice}");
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
    let aice = transpile_and_roundtrip(LanguageId::Go, "comp.go", src);
    assert!(!aice.contains("raw \""), "Go IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("Order{ID: 7, Name: \"alpha\"}"), "{aice}");
    assert!(aice.contains("[]int{1, 2, 3}"), "{aice}");
    assert!(aice.contains("map[string]int{\"alice\": 10, \"bob\": 20}"), "{aice}");
    assert!(aice.contains("'k'"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "Go IR failed quality guard:\n{aice}");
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
    let aice = transpile_and_roundtrip(LanguageId::Python, "cfg.py", src);
    assert!(!aice.contains("raw \""), "Python IR emitted raw wrapper:\n{aice}");
    assert!(aice.contains("assert path, \"path required\""), "{aice}");
    assert!(aice.contains("with open(path) as handle:"), "{aice}");
    assert!(aice.contains("async with ctx as session:"), "{aice}");
    assert!(ir_quality_guard(src, &aice), "Python IR failed quality guard:\n{aice}");
}

#[test]
fn adversarial_assert_call_and_non_php_closures_remain_intact() {
    // JS `assert(x)` is a function call, NOT a Python `assert` statement.
    let js = "export function check(x) {\n  assert(x > 0);\n  return x;\n}\n";
    let js_aice = transpile_and_roundtrip(LanguageId::JavaScript, "chk.js", js);
    assert!(!js_aice.contains("raw \""), "{js_aice}");
    assert!(js_aice.contains("assert(x > 0)"), "{js_aice}");

    // Manual AICE non-PHP arrow closure `fn(x) => x + 1` must parse & print cleanly.
    let manual = "module typescript\npub fn demo():\n  f := fn(x) => x + 1\n  ret f(2)\n";
    let parsed = parse_aice(manual).expect("parse non-php arrow closure");
    let reprinted = print_aice_with_opts(&parsed, &TranspileOpts::default());
    assert!(reprinted.contains("fn(x) = x + 1"), "{reprinted}");
}
