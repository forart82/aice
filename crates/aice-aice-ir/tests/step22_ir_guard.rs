//! Step 22_02 adversarial real-fixture tests: Rule 4 `<= 0.85x` per-block emit gate inside the
//! hard `<= 1.10x` ceiling (MergedClass included), honest anchor/tag accounting, and
//! edit-transparent IR (C++ `const auto&` for-range bindings survive IR round-trips).
use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice_guarded_detailed, print_aice_with_opts};
use aice_aice_ir::{
    AiceTranspiler, DefaultAiceTranspiler, IR_READ_ONLY_TAG, TranspileOpts, TranspileOutcome,
    ir_emit_gate_assembled_with, ir_emit_gate_with, ir_quality_guard_with,
};
use aice_aice_ir::ir::AiceModule;
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn module(lang: LanguageId, src: &str, opts: &TranspileOpts) -> AiceModule {
    let reg = EngineRegistry::default();
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    match DefaultAiceTranspiler.to_aice(&tree, src, opts).unwrap() {
        TranspileOutcome::Transpiled(m) => m,
        TranspileOutcome::UnsupportedPassthrough { .. } => panic!("unexpected passthrough for {lang:?}"),
    }
}

fn no_hdr() -> TranspileOpts {
    TranspileOpts { emit_module_header: false, ..TranspileOpts::default() }
}

#[test]
fn emit_gate_boundaries_in_bytes_084_085_086_105_110_115() {
    let native = "x".repeat(100);
    for (k, emit, ceiling) in [(84, true, true), (85, true, true), (86, false, true), (105, false, true), (110, false, true), (111, false, false), (115, false, false)] {
        let ir = "y".repeat(k);
        assert_eq!(ir_emit_gate_with(&native, &ir, str::len), emit, "emit gate at {k}/100");
        assert_eq!(ir_quality_guard_with(&native, &ir, str::len), ceiling, "ceiling at {k}/100");
    }
    // Assembled gate charges the `[ir:read-only]` tag: 85 + tag bytes > 85 => no emit.
    assert!(!ir_emit_gate_assembled_with(&native, &"y".repeat(85), str::len));
    let fit = 85 - IR_READ_ONLY_TAG.len();
    assert!(ir_emit_gate_assembled_with(&native, &"y".repeat(fit), str::len));
    // Degenerate empty native never admits non-empty IR.
    assert!(!ir_emit_gate_with("", "a", str::len));
}

#[test]
fn guarded_print_never_emits_ir_above_085_and_header_free_fallback_is_verbatim() {
    let opts = no_hdr();
    // Terse native: every block is near 1.0x; nothing may be emitted as IR.
    let terse = "use std::fs;\nuse std::io;\n\npub fn a() -> i32 { 1 }\npub fn b() -> i32 { 2 }\n";
    let m = module(LanguageId::Rust, terse, &opts);
    let g = print_aice_guarded_detailed(&m, terse, &opts, str::len);
    assert_eq!(g.ir_blocks, 0, "terse blocks (> 0.85x) leaked IR:\n{}", g.text);
    assert_eq!(g.text, terse, "fallback must be 1.00x verbatim native");
    // Verbose compressible native: IR emitted only when the assembled text (+tag) is <= 0.85x.
    let mut verbose = String::new();
    for i in 0..6 {
        verbose.push_str(&format!(
            "pub fn process_{i}(\n    items: &mut Vec<String>,\n    limit: usize,\n) -> Result<usize, String> {{\n    let mut count: usize = 0;\n    for item in items.iter_mut() {{\n        if count >= limit {{\n            return Err(String::from(\"limit\"));\n        }}\n        item.push_str(\"_{i}\");\n        count += 1;\n    }}\n    return Ok(count);\n}}\n\n"
        ));
    }
    let m = module(LanguageId::Rust, &verbose, &opts);
    let g = print_aice_guarded_detailed(&m, &verbose, &opts, str::len);
    assert!(g.ir_blocks > 0, "verbose module should compress:\n{}", g.text);
    assert!(ir_emit_gate_assembled_with(&verbose, &g.text, str::len), "assembled IR above 0.85x:\n{}", g.text);
}

#[test]
fn mixed_module_falls_back_per_block_between_085_and_110() {
    let opts = no_hdr();
    // One verbose fn (IR << 0.85x) + terse one-liners (IR ~0.9-1.0x).
    let mut src = String::from("pub fn helper_one() -> i32 { 1 }\npub fn helper_two() -> i32 { 2 }\n\n");
    src.push_str("pub fn process(\n    items: &mut Vec<String>,\n    limit: usize,\n) -> Result<usize, String> {\n    let mut count: usize = 0;\n    for item in items.iter_mut() {\n        if count >= limit {\n            return Err(String::from(\"limit\"));\n        }\n        item.push_str(\"_x\");\n        count += 1;\n    }\n    return Ok(count);\n}\n");
    let m = module(LanguageId::Rust, &src, &opts);
    let g = print_aice_guarded_detailed(&m, &src, &opts, str::len);
    assert!(g.ir_blocks >= 1 && g.fallback_blocks >= 1, "expected mixed IR/native ({} ir, {} native):\n{}", g.ir_blocks, g.fallback_blocks, g.text);
    assert!(g.text.contains("pub fn helper_one() -> i32 { 1 }"), "terse block above 0.85x must stay native:\n{}", g.text);
    assert!(!g.text.contains("pub fn process(\n"), "verbose block must be IR:\n{}", g.text);
    assert!(ir_emit_gate_assembled_with(&src, &g.text, str::len), "{}", g.text);
}

#[test]
fn merged_class_between_085_and_110_falls_back_to_native() {
    let opts = no_hdr();
    // Rust struct + separate impl => MergedClass (impl methods external to the struct span).
    let src = "pub struct Q { pub a: u8, pub b: u8 }\nimpl Q { pub fn a(&self) -> u8 { self.a } }\n";
    let m = module(LanguageId::Rust, src, &opts);
    let ir = print_aice_with_opts(&m, &opts);
    let ratio_pct = ir.trim_end().len() * 100 / src.trim_end().len();
    assert!(ratio_pct > 85 && ratio_pct <= 110, "precondition: MergedClass IR must sit in (0.85x, 1.10x] bytes (got {ratio_pct}%):\n{ir}");
    let g = print_aice_guarded_detailed(&m, src, &opts, str::len);
    assert_eq!(g.ir_blocks, 0, "MergedClass at {ratio_pct}% must not emit IR:\n{}", g.text);
    assert_eq!(g.text, src);
}

fn cpp_ir(src: &str) -> String {
    let opts = TranspileOpts::default();
    print_aice_with_opts(&module(LanguageId::Cpp, src, &opts), &opts)
}

#[test]
fn cpp_for_range_const_auto_ref_survives_ir_round_trip() {
    let src = "int sum(const std::vector<int>& items, int* out) {\n    int total = 0;\n    for (const auto& item : items) {\n        total += item;\n    }\n    for (auto* p : ptrs) {\n        total += *p;\n    }\n    for (auto&& kv : map) {\n        total += kv.second;\n    }\n    for (auto v : items) {\n        total += v;\n    }\n    const auto& ref = items.front();\n    return total + ref;\n}\n";
    let ir = cpp_ir(src);
    assert!(ir.contains("for item:\"const auto&\" in items:"), "for-range `const auto&` lost:\n{ir}");
    assert!(ir.contains("for p:\"auto*\" in ptrs:"), "for-range `auto*` lost:\n{ir}");
    assert!(ir.contains("for kv:\"auto&&\" in map:"), "for-range `auto&&` lost:\n{ir}");
    assert!(ir.contains("for v in items:"), "plain `auto` should stay terse:\n{ir}");
    assert!(ir.contains("ref:\"const auto&\""), "{ir}");
    assert!(ir.contains("items:\"const std::vector<int>&\"") && ir.contains("out:\"int*\""), "param qualifiers lost:\n{ir}");
    let opts = TranspileOpts::default();
    let re = parse_aice(&ir).unwrap_or_else(|e| panic!("parse_aice failed: {e}\n{ir}"));
    let ir2 = print_aice_with_opts(&re, &opts);
    let re2 = parse_aice(&ir2).unwrap();
    assert_eq!(ir2, print_aice_with_opts(&re2, &opts), "round-trip not idempotent");
    assert!(ir2.contains("for item:\"const auto&\" in items:"), "round-trip dropped qualifier:\n{ir2}");
}

#[test]
fn rust_python_go_edit_critical_tokens_survive() {
    let opts = TranspileOpts::default();
    let rs = "impl Store {\n    pub fn evict(\n        &mut self,\n        limit: usize,\n    ) -> Result<Vec<u32>, String> {\n        Ok(Vec::new())\n    }\n}\n";
    let ir = print_aice_with_opts(&module(LanguageId::Rust, rs, &opts), &opts);
    assert!(ir.contains("&mut self"), "borrow marker lost:\n{ir}");
    let go = "package main\n\nfunc Process(items []string, sep *string) (string, error) {\n\tv := items[0]\n\treturn v, nil\n}\n";
    let ir = print_aice_with_opts(&module(LanguageId::Go, go, &opts), &opts);
    assert!(ir.contains("\"[]string\"") && ir.contains("\"*string\""), "Go slice/pointer types lost:\n{ir}");
    let py = "class Cache:\n    def evict_to_fit(self, needed: int, strict: bool = False) -> list[str]:\n        return []\n";
    let ir = print_aice_with_opts(&module(LanguageId::Python, py, &opts), &opts);
    assert!(ir.contains("evict_to_fit(self, needed:int"), "Python signature drift:\n{ir}");
}
