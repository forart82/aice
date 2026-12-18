use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_read::execute_batch_read;
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_lever2_{tag}_{}_{}",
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

    fn run(&self, op: ReadOp, surface: OutputSurface) -> String {
        let req = PipelineRequest::new(op, self.0.clone(), surface);
        let gov = authorize(req).expect("authorize");
        let pack = execute_batch_read(gov.state(), gov.op()).expect("read");
        assert_eq!(pack.exit_code, 0, "err: {}", pack.stderr_output);
        pack.emitted_output
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: Vec<&str>) -> ReadOp {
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
fn native_reads_emit_disk_line_anchors_for_files_and_symbols() {
    let ws = TempWs::new("anchors");
    ws.write(
        "src/calc.rs",
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn sub(a: i32, b: i32) -> i32 {\n    a - b\n}\n",
    );
    let full = ws.run(read_op(vec!["src/calc.rs"]), OutputSurface::Mcp);
    assert!(full.contains("// file: src/calc.rs [L1-L7] (rust)\n"), "full={full}");

    let sym = ws.run(read_op(vec!["src/calc.rs:sub"]), OutputSurface::Mcp);
    assert!(sym.contains("// [L5-L7]\n"), "sym={sym}");
}

#[test]
fn explicit_and_auto_outlines_pack_short_functions_compactly() {
    let ws = TempWs::new("pack_fns");
    let mut js = String::new();
    for i in 1..=40 {
        js.push_str(&format!("export function metricSlot{i}(n) {{ return n + {i}; }}\n"));
    }
    js.push_str("export class Queue {\n  push(x) {\n    return x;\n  }\n}\n");
    ws.write("src/queue.js", &js);

    let mut op = read_op(vec!["src/queue.js"]);
    op.outline = true;
    let out = ws.run(op, OutputSurface::Mcp);
    assert!(
        out.len() < js.len() / 2,
        "expected packed outline < 50% of raw ({}B vs {}B):\n{out}",
        out.len(),
        js.len()
    );
    assert!(out.contains("metricSlot1, metricSlot2"), "expected packed fn line:\n{out}");
}

#[test]
fn multi_file_full_enforces_8800b_inline_cap_and_mcp_auto_outline_omits_cli_hint() {
    let ws = TempWs::new("cap_and_hint");
    let mut paths = Vec::new();
    for i in 1..=6 {
        let mut src = format!("export const M{i} = {i};\n");
        for j in 1..=80 { // Step 22_01: > 300L auto-outline cutoff
            src.push_str(&format!(
                "export function compute_{i}_{j}(v) {{\n  const x = v * 2 + {j};\n  return x > 0 ? x : 0;\n}}\n"
            ));
        }
        let rel = format!("src/mod_{i}.js");
        ws.write(&rel, &src);
        paths.push(rel);
    }

    let mut full_op = read_op(paths.iter().map(String::as_str).collect());
    full_op.full = true;
    let mcp_full = ws.run(full_op.clone(), OutputSurface::Mcp);
    assert!(
        mcp_full.len() <= 8_800,
        "MCP multi-file full exceeded 8,800B: {}B",
        mcp_full.len()
    );
    let cli_full = ws.run(full_op, OutputSurface::Cli);
    assert!(
        cli_full.len() <= 8_800,
        "CLI multi-file full exceeded 8,800B: {}B",
        cli_full.len()
    );

    let auto_mcp = ws.run(read_op(vec!["src/mod_1.js"]), OutputSurface::Mcp);
    assert!(auto_mcp.contains("Auto-outlined"), "auto_mcp={auto_mcp}");
    assert!(!auto_mcp.contains("aice read "), "MCP auto-outline leaked CLI hint:\n{auto_mcp}");
    assert!(auto_mcp.contains("aice_read"), "MCP auto-outline missing MCP hint:\n{auto_mcp}");
}
