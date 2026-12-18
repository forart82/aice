use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_read::execute_batch_read;
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, authorize};
use aice_telemetry::count_cl100k;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_lever1_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn run_read(&self, op: ReadOp) -> String {
        let req = PipelineRequest::new(op, self.0.clone(), OutputSurface::Cli);
        let gov = authorize(req).expect("authorize");
        let pack = execute_batch_read(gov.state(), gov.op()).expect("read_batch");
        assert_eq!(pack.exit_code, 0, "stderr/out: {}", pack.emitted_output);
        pack.emitted_output
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base_read_op(targets: Vec<&str>) -> ReadOp {
    ReadOp {
        targets: targets.into_iter().map(String::from).collect(),
        target_paths: Vec::new(),
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: false,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

#[test]
fn default_read_is_native_first_without_ir_expansion_or_artifacts() {
    let ws = TempWs::new("native_first");
    let go_src = concat!(
        "package store\n\n",
        "import \"context\"\n\n",
        "func Get(ctx context.Context, id string) (int, error) {\n",
        "\tif id == \"\" {\n",
        "\t\treturn 0, nil\n",
        "\t}\n",
        "\treturn 42, nil\n",
        "}\n",
    );
    ws.write("pkg/store.go", go_src);

    let out = ws.run_read(base_read_op(vec!["pkg/store.go"]));
    assert!(out.contains("func Get(ctx context.Context, id string) (int, error)"), "out={out}");
    assert!(out.contains("return 0, nil"), "out={out}");
    assert!(!out.contains("raw \""), "must not emit IR raw fallback: {out}");
    assert!(!out.contains("::="), "must not emit IR assignment: {out}");
    assert!(!out.contains("module store"), "default read must not emit IR module header: {out}");

    // Strip line 0 `// file: ...` and verify zero body cl100k token expansion
    let body = out.split_once('\n').map_or("", |(_, rest)| rest);
    assert!(
        count_cl100k(body) <= count_cl100k(go_src),
        "body expanded tokens: {} -> {}",
        count_cl100k(go_src),
        count_cl100k(body)
    );
}

#[test]
fn ir_opt_in_still_emits_full_aice_ir() {
    let ws = TempWs::new("ir_opt_in");
    // Step 22_02 (Rule 4 <= 0.85x emit gate): genuinely compressible TS file (>= 15% cl100k savings incl. header tag)
    ws.write(
        "src/math.ts",
        concat!(
            "export function add(\n  a: number,\n  b: number,\n): number {\n",
            "  if (a > 0) {\n    if (b > 0) {\n      return a + b;\n    }\n  }\n",
            "  return a + b;\n}\n",
            "export function sub(\n  a: number,\n  b: number,\n): number {\n",
            "  if (a > 0) {\n    if (b > 0) {\n      return a - b;\n    }\n  }\n",
            "  return a - b;\n}\n",
        ),
    );
    let mut op = base_read_op(vec!["src/math.ts"]);
    op.ir = true;
    let out = ws.run_read(op);
    assert!(out.contains("(typescript)"), "out={out}");
    assert!(!out.contains("module typescript"), "redundant module header should be omitted: out={out}");
    assert!(out.contains("pub fn add("), "out={out}");
}

#[test]
fn raw_flag_bypasses_auto_outline_and_emits_verbatim_disk_source() {
    let ws = TempWs::new("raw_bypass");
    let mut big = String::new();
    for i in 1..=140 {
        big.push_str(&format!("export function f{i}(x: number): number {{ return x + {i}; }}\n"));
    }
    ws.write("src/big.ts", &big);

    let mut op = base_read_op(vec!["src/big.ts"]);
    op.raw = true;
    let out = ws.run_read(op);
    assert!(!out.contains("Auto-outlined"), "raw must bypass auto-outline: {out}");
    assert!(out.contains("export function f140(x: number): number { return x + 140; }"), "out={out}");
}
