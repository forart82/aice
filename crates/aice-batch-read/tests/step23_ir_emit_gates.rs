//! Step 23_02 RED->GREEN adversarial tests:
//! 1. Rule 04: `:imports` and `@block` intra-transpile paths enforce `ir_emit_gate_with` (`<= 0.85x`)
//!    with clean `1.00x` verbatim native fallback and honest `[ir:read-only]` header tagging.
//! 2. Rule 04 static audit: ZERO unguarded `print_aice_with_opts` read paths remain in `aice-batch-read/src/`.
//! 3. Rule 06 residual bound: untracked 0-commit explicit `:L` and single-symbol reads emit `// git:`.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_aice_ir::IR_READ_ONLY_TAG;
use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::count_cl100k_exact;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s23_br_{tag}_{}_{id}", std::process::id()));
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
    fn git(&self, args: &[&str]) {
        let out = Command::new("git").arg("-C").arg(&self.0).args(args).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    fn init_git(&self) {
        self.git(&["init", "-q"]);
        self.git(&["config", "user.name", "s23dev"]);
        self.git(&["config", "user.email", "s23@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }
    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }
    fn read(&self, targets: &[&str]) -> BatchReadPack {
        let op = ReadOp {
            targets: targets.iter().map(|s| (*s).to_string()).collect(),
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
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn body_after_header(out: &str) -> &str {
    let mut off = 0usize;
    for line in out.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("// file:") || t.starts_with("// git") || t.starts_with("//   ")
            || t.starts_with("// uses:") || t.starts_with("// used-by:")
            || t.starts_with("// also-in") || t.starts_with("// idioms:")
        {
            off += line.len();
        } else {
            break;
        }
    }
    &out[off..]
}

#[test]
fn s23_imports_selector_enforces_ir_emit_gate_and_verbatim_native_fallback() {
    let ws = TempWs::new("imports_gate");
    // Terse native Rust imports: AICE IR ("use std::fs\nuse std::io\n" + module/header) cannot
    // compress to <= 0.85x cl100k tokens, so :imports MUST emit 1.00x verbatim native without IR tag.
    let src = "use std::fs;\nuse std::io;\n\npub fn run() -> i32 { 1 }\n";
    ws.write("src/terse_imp.rs", src);
    let pack = ws.read(&["src/terse_imp.rs:imports"]);
    let out = &pack.emitted_output;
    assert!(
        !out.contains(IR_READ_ONLY_TAG.trim()),
        "terse :imports exceeded 0.85x gate but header claims IR:\n{out}"
    );
    assert!(
        out.contains("use std::fs;") && out.contains("use std::io;"),
        "terse :imports must fall back to 1.00x verbatim native:\n{out}"
    );
    assert!(
        !out.contains("module rust"),
        "native fallback must not emit 'module rust':\n{out}"
    );

    // Verbose TS imports: if IR is emitted, it MUST honestly satisfy <= 0.85x cl100k incl. tag.
    let ts_src = concat!(
        "import { alphaOne, alphaTwo, alphaThree } from './alpha';\n",
        "import { betaOne, betaTwo, betaThree } from './beta';\n",
        "import { gammaOne, gammaTwo, gammaThree } from './gamma';\n",
        "export function run() { return 1; }\n",
    );
    ws.write("src/imp.ts", ts_src);
    let ts_pack = ws.read(&["src/imp.ts:imports"]);
    let ts_out = &ts_pack.emitted_output;
    let body = body_after_header(ts_out).trim_end();
    let raw_imports = ts_pack.realistic_native_payload.as_deref().expect("realistic native imports").trim_end();
    if ts_out.contains(IR_READ_ONLY_TAG.trim()) {
        let ir_cost = count_cl100k_exact(body) + count_cl100k_exact(IR_READ_ONLY_TAG);
        let nat_cost = count_cl100k_exact(raw_imports);
        assert!(
            ir_cost * 100 <= nat_cost * 85,
            ":imports emitted IR at {ir_cost}/{nat_cost} (> 0.85x):\n{ts_out}"
        );
    } else {
        assert!(
            body.contains("import { alphaOne"),
            ":imports fallback must be verbatim native:\n{ts_out}"
        );
    }
}

#[test]
fn s23_intra_block_selector_enforces_ir_emit_gate_and_verbatim_native_fallback() {
    let ws = TempWs::new("intra_gate");
    // Terse Rust function with an inner branch where AICE IR cannot compress to <= 0.85x.
    let src = concat!(
        "pub fn decide(x: i32) -> i32 {\n",
        "    let a = x + 1;\n",
        "    let b = a + 2;\n",
        "    let c = b + 3;\n",
        "    let d = c + 4;\n",
        "    if d > 10 {\n",
        "        return d * 2;\n",
        "    }\n",
        "    d\n",
        "}\n",
    );
    ws.write("src/decide.rs", src);
    let pack = ws.read(&["src/decide.rs:decide@d > 10"]);
    let out = &pack.emitted_output;
    let body = body_after_header(out).trim_end();
    let raw_slice = pack.realistic_native_payload.as_deref().expect("realistic native @block").trim_end();
    if out.contains(IR_READ_ONLY_TAG.trim()) {
        let ir_cost = count_cl100k_exact(body) + count_cl100k_exact(IR_READ_ONLY_TAG);
        let nat_cost = count_cl100k_exact(raw_slice);
        assert!(
            ir_cost * 100 <= nat_cost * 85,
            "@block emitted IR at {ir_cost}/{nat_cost} (> 0.85x):\n{out}"
        );
    } else {
        assert!(
            body.contains("return d * 2;"),
            "@block fallback must be 1.00x verbatim native (not unguarded IR):\n{out}"
        );
        assert!(
            !body.contains("module rust"),
            "@block native fallback must not emit 'module rust':\n{out}"
        );
    }
}

#[test]
fn s23_static_audit_zero_unguarded_print_aice_with_opts_in_batch_read() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations = Vec::new();
    for entry in fs::read_dir(&src_dir).expect("read src dir") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let text = fs::read_to_string(&path).unwrap();
        let calls: Vec<usize> = text
            .lines()
            .enumerate()
            .filter_map(|(idx, line)| {
                let t = line.trim();
                if !t.starts_with("use ") && !t.starts_with("//") && t.contains("print_aice_with_opts(") {
                    Some(idx + 1)
                } else {
                    None
                }
            })
            .collect();
        if calls.is_empty() {
            continue;
        }
        // Only non-emitting predicate (`aice_project_slice.rs`) or files that explicitly enforce
        // `ir_emit_gate_with` / `ir_emit_gate_assembled_with` are allowed to invoke `print_aice_with_opts`.
        let is_predicate_only = name == "aice_project_slice.rs";
        let has_emit_gate = text.contains("ir_emit_gate_with(") || text.contains("ir_emit_gate_assembled_with(");
        if !is_predicate_only && !has_emit_gate {
            violations.push(format!("{name}: lines {calls:?} call print_aice_with_opts without ir_emit_gate"));
        }
    }
    assert!(
        violations.is_empty(),
        "Unguarded print_aice_with_opts read paths found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn s23_untracked_zero_commit_line_and_symbol_reads_emit_git_meta() {
    clear_git_meta_cache();
    let ws = TempWs::new("untracked_git");
    ws.init_git();
    ws.write("src/tracked.rs", "pub fn clean_fn() -> i32 {\n    42\n}\n");
    ws.commit_all("init");

    // Untracked 0-commit file:
    ws.write(
        "src/brand_new.rs",
        "pub fn alpha(x: i32) -> i32 {\n    x + 1\n}\n\npub fn beta(y: i32) -> i32 {\n    y * 2\n}\n",
    );

    // 1. Step 28_01 minimal framing gate: explicit :L range omits // git:, while whole-file untracked read emits // git:
    let line_pack = ws.read(&["src/brand_new.rs:L1-L3"]);
    assert!(
        !line_pack.emitted_output.contains("// git:"),
        "explicit :L slice must omit // git: under Step 28 minimal framing:\n{}",
        line_pack.emitted_output
    );
    let whole_pack = ws.read(&["src/brand_new.rs"]);
    assert!(
        whole_pack.emitted_output.contains("// git:"),
        "whole-file read on untracked 0-commit file omitted // git::\n{}",
        whole_pack.emitted_output
    );

    // 2. Focused single-symbol read on untracked file MUST emit `// git:` (dirty/uncommitted)
    let sym_pack = ws.read(&["src/brand_new.rs:alpha"]);
    assert!(
        sym_pack.emitted_output.contains("// git:"),
        "single-symbol read on untracked 0-commit file omitted // git::\n{}",
        sym_pack.emitted_output
    );

    // 3. Untracked 0-commit file in `aice search` MUST also emit `// git:`
    let sop = SearchOp {
        pattern: "alpha".into(),
        targets: vec!["src/brand_new.rs".into()],
        target_paths: vec![],
        context_lines: None,
        line_numbers: false,
        symbol: None,
        files_with_matches: false,
        full: false,
        max_tokens: None,
        json: false,
        stats: false,
    };
    let sgov = authorize(PipelineRequest::new(sop.clone(), ws.0.clone(), OutputSurface::Cli)).unwrap();
    let spack = execute_search_with_session(sgov.state(), &sop, None).unwrap();
    assert!(
        spack.emitted_output.contains("// git:"),
        "search on untracked 0-commit file omitted // git::\n{}",
        spack.emitted_output
    );

    // 4. Negative gate: 1-commit clean tracked file MUST still suppress `// git:` on :L and :Sym
    let clean_line = ws.read(&["src/tracked.rs:L1-L3"]);
    assert!(
        !clean_line.emitted_output.contains("// git:"),
        "1-commit clean :L should stay quiet:\n{}",
        clean_line.emitted_output
    );
    let clean_sym = ws.read(&["src/tracked.rs:clean_fn"]);
    assert!(
        !clean_sym.emitted_output.contains("// git:"),
        "1-commit clean :Sym should stay quiet:\n{}",
        clean_sym.emitted_output
    );
}
