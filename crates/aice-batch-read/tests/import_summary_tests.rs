use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_read::execute_batch_read_with_session;
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s24_imp_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }
    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    fn read_text(&self, spec: &str) -> String {
        let op = ReadOp {
            targets: vec![spec.to_string()],
            target_paths: vec![],
            outline: false,
            outline_target: false,
            full: false,
            raw: false,
            ir: true,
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
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli))
            .expect("authorize");
        execute_batch_read_with_session(gov.state(), &op, None)
            .expect("read")
            .emitted_output
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn outline_and_non_l1_slices_include_compact_import_summary_for_go() {
    let ws = TempWs::new("go");
    let mut go_src = String::from(
        "package scheduler\n\nimport (\n\t\"context\"\n\t\"errors\"\n\t\"fmt\"\n\t\"sync\"\n)\n\n",
    );
    for i in 0..320 {
        go_src.push_str(&format!("// padding line {i}\n"));
    }
    go_src.push_str("func Run(ctx context.Context) error {\n\tif ctx == nil {\n\t\treturn errors.New(\"nil\")\n\t}\n\treturn fmt.Errorf(\"ok\")\n}\n");
    ws.write("engine.go", &go_src);

    // 1. Outline hides L3-L8 imports -> MUST prepend compact summary
    let outline = ws.read_text("engine.go:outline");
    assert!(
        outline.contains("// imports (L3-L8):"),
        "expected compact import summary on Go outline, got:\n{outline}"
    );
    assert!(outline.contains("errors"), "expected 'errors' in summary:\n{outline}");
    let imp_line = outline.lines().find(|l| l.starts_with("// imports (")).unwrap();
    assert!(imp_line.len() < 160, "summary exceeded 160B: {} bytes", imp_line.len() + 1);

    // 2. Non-L1 :Symbol read hides L3-L8 imports -> MUST prepend compact summary;
    //    verbatim LineRange omits bloating // imports so a1 never balloons above rn (Step 29_01).
    let sym = ws.read_text("engine.go:Run");
    assert!(
        sym.contains("// imports (L3-L8):"),
        "expected compact import summary on non-L1 Go :Symbol, got:\n{sym}"
    );
    let slice = ws.read_text("engine.go:L320-L335");
    assert!(
        !slice.contains("// imports ("),
        "verbatim LineRange must not bloat with // imports:\n{slice}"
    );

    // 3. L1 slice already includes L3-L8 imports -> MUST emit ZERO summary lines
    let l1_slice = ws.read_text("engine.go:L1-L20");
    assert!(
        !l1_slice.contains("// imports ("),
        "must NOT emit duplicate import summary when L1 is already shown:\n{l1_slice}"
    );
}

#[test]
fn small_file_full_read_emits_zero_import_summary_overhead() {
    let ws = TempWs::new("small_ts");
    let ts_src = "import { z } from 'zod';\nimport { parse } from './parser';\nexport const ok = (s: string) => parse(z.string().parse(s));\n";
    ws.write("small.ts", ts_src);

    let full = ws.read_text("small.ts");
    assert!(
        !full.contains("// imports ("),
        "small full read must emit zero import summary overhead:\n{full}"
    );
}

#[test]
fn non_l1_slices_support_rust_python_js_php_c_and_cap_at_160_bytes() {
    let ws = TempWs::new("poly");
    let cases = [
        (
            "lib.rs",
            "use std::collections::BTreeMap;\nuse std::path::PathBuf;\n\n\n\n\npub fn run() {}\n",
            "lib.rs:run",
            "lib.rs:L6-L7",
            "std::collections::BTreeMap",
        ),
        (
            "app.py",
            "import os\nfrom pathlib import Path\n\n\n\n\ndef run():\n    return 1\n",
            "app.py:run",
            "app.py:L6-L8",
            "pathlib",
        ),
        (
            "mod.js",
            "import fs from 'node:fs';\nimport path from 'node:path';\n\n\n\n\nexport function run() {}\n",
            "mod.js:run",
            "mod.js:L6-L7",
            "node:fs",
        ),
        (
            "calc.php",
            "<?php\ndeclare(strict_types=1);\nnamespace App;\nuse App\\Model\\Invoice;\nuse DateTimeImmutable;\n\n\nfunction run() {}\n",
            "calc.php:run",
            "calc.php:L7-L8",
            "Invoice",
        ),
        (
            "wal.c",
            "#include <stdio.h>\n#include \"wal.h\"\n\n\n\n\nint run(void) { return 0; }\n",
            "wal.c:run",
            "wal.c:L6-L7",
            "wal.h",
        ),
    ];

    for (name, content, sym_spec, line_spec, expected_tok) in cases {
        ws.write(name, content);
        let out = ws.read_text(sym_spec);
        let imp_line = out
            .lines()
            .find(|l| l.starts_with("// imports ("))
            .unwrap_or_else(|| panic!("missing import summary for {name} :Symbol:\n{out}"));
        assert!(
            imp_line.contains(expected_tok),
            "expected '{expected_tok}' in summary for {name}: {imp_line}"
        );
        assert!(imp_line.len() < 160, "summary exceeded 160B for {name}");
        // Step 29_01 anti-bloat gate: tiny verbatim LineRange slices omit // imports
        let line_out = ws.read_text(line_spec);
        assert!(
            !line_out.contains("// imports ("),
            "tiny verbatim LineRange must omit // imports for {name}:\n{line_out}"
        );
    }
}
