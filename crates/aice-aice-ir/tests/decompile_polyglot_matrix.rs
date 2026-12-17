use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::print_aice_with_opts;
use aice_aice_ir::{
    AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome, ir_quality_guard,
};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

fn check_pipeline(lang: LanguageId, vname: &str, src: &str) -> String {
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
fn polyglot_edge_cases_decompile_print_parse_and_quality_guard() {
    let rs_uninit = r#"pub fn f(b: bool) -> i32 {
    let x: i32;
    let mut y: i32;
    let z;
    if b { x = 1; y = 10; z = 100; } else { x = 2; y = 20; z = 200; }
    y += x;
    y + z
}
"#;
    let rs_aice = check_pipeline(LanguageId::Rust, "uninit.rs", rs_uninit);
    assert!(rs_aice.contains("let x:i32"), "{rs_aice}");
    assert!(rs_aice.contains("mut y:i32"), "{rs_aice}");
    assert!(rs_aice.contains("let z\n"), "{rs_aice}");

    let rs_turbo = "pub fn parse_it(s: &str) -> Result<Vec<i32>, std::num::ParseIntError> {\n    let v = s.parse::<i32>()?;\n    Ok(vec![v, v + 1])\n}\n";
    let turbo_aice = check_pipeline(LanguageId::Rust, "turbo.rs", rs_turbo);
    assert!(turbo_aice.contains("parse"), "{turbo_aice}");

    let cs_init = "public class Cfg { public string Name { get; set; } = \"\"; public int Count { get; set; } }\npublic class Factory { public Cfg Make(string n) => new Cfg { Name = $\"svc-{n}\", Count = 3 }; }\n";
    let cs_aice = check_pipeline(LanguageId::CSharp, "Cfg.cs", cs_init);
    assert!(cs_aice.contains("Factory") && cs_aice.contains("Make"), "{cs_aice}");

    let kt_kw = "fun compute(ret: Int, match: Int): Int {\n    val sum = ret + match\n    return if (sum > 0) sum else 0\n}\n";
    let kt_aice = check_pipeline(LanguageId::Kotlin, "Kw.kt", kt_kw);
    assert!(kt_aice.contains("compute"), "{kt_aice}");

    let py_dec = "class Svc:\n    @staticmethod\n    def run(*args, **kwargs):\n        val = None\n        return len(args) + len(kwargs) if val is None else 0\n";
    let py_aice = check_pipeline(LanguageId::Python, "svc.py", py_dec);
    assert!(py_aice.contains("run"), "{py_aice}");

    let java_arr = "public class Arr { public static int first(int[] xs, byte[][] grid) { return xs[0] + grid.length; } }\n";
    let java_aice = check_pipeline(LanguageId::Java, "Arr.java", java_arr);
    assert!(java_aice.contains("first"), "{java_aice}");

    let c_ptr = "struct Node { int val; struct Node* next; };\nint head_val(const struct Node* n) { return n ? n->val : 0; }\n";
    let c_aice = check_pipeline(LanguageId::C, "node.c", c_ptr);
    assert!(c_aice.contains("head_val"), "{c_aice}");

    let ts_nonnull = "export function len(s?: string): number { return s!.trim().length; }\n";
    let ts_aice = check_pipeline(LanguageId::TypeScript, "nn.ts", ts_nonnull);
    assert!(ts_aice.contains("len"), "{ts_aice}");
}
