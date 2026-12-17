use std::fs;
use std::path::{Path, PathBuf};

use aice_ast_engine::{DefaultSyntaxFirewall, EngineRegistry};
use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};
use aice_lang_registry::{AdapterLookup, FirewallVerdict, LanguageId, SyntaxFirewall};

fn empty_op() -> WriteOp {
    WriteOp {
        path: None,
        symbol: None,
        code: None,
        template: None,
        body: None,
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create: false,
        overwrite: false,
        force: false,
        in_place: true,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: Vec::new(),
    }
}

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aice_c2_bw_{tag}_{}_{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn run_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        let mut op = empty_op();
        op.code = Some(stream.to_string());
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Mcp)).unwrap();
        execute_batch_write(gov.state(), &op).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn p01_cpp_template_class_indented_const_methods_and_out_of_line_aice_ir_batch() {
    let ws = TempWs::new("p01_cpp");
    ws.write(
        "include/ring_buffer.hpp",
        concat!(
            "#pragma once\n",
            "#include <vector>\n\n",
            "template <typename T>\n",
            "class RingBuffer {\n",
            "public:\n",
            "    explicit RingBuffer(size_t cap) : buf_(cap), cap_(cap) {}\n",
            "    void push(const T& v) {\n",
            "        buf_[head_] = v;\n",
            "        head_ = (head_ + 1) % cap_;\n",
            "    }\n",
            "    std::vector<T> snapshot() const {\n",
            "        return buf_;\n",
            "    }\n",
            "private:\n",
            "    std::vector<T> buf_;\n",
            "    size_t cap_;\n",
            "    size_t head_ = 0;\n",
            "};\n",
        ),
    );
    ws.write(
        "src/agg.cpp",
        concat!(
            "#include <vector>\n\n",
            "class LatencyAggregator {\n",
            "public:\n",
            "    double mean() const;\n",
            "    double p95() const;\n",
            "};\n\n",
            "double LatencyAggregator::mean() const {\n",
            "    return 0.0;\n",
            "}\n\n",
            "double LatencyAggregator::p95() const {\n",
            "    return 0.0;\n",
            "}\n",
        ),
    );

    let ir_stream = concat!(
        "=== include/ring_buffer.hpp:RingBuffer::push ===\n",
        "  pub fn push(v: const T&) -> void:\n",
        "    buf_[head_] = v\n",
        "    head_ = (head_ + 1) % cap_\n",
        "=== src/agg.cpp:LatencyAggregator::mean ===\n",
        "fn LatencyAggregator::mean() const -> f64:\n",
        "  ret 42.5\n",
    );
    let ir_rep = ws.run_stream(ir_stream);
    assert_eq!(ir_rep.exit_code, 2, "AICE IR C++ splice must fail native-only: {}", ir_rep.emitted_output);
    assert!(ir_rep.emitted_output.contains("Native-only"), "out={}", ir_rep.emitted_output);

    let native_stream = concat!(
        "=== include/ring_buffer.hpp:RingBuffer::push ===\n",
        "    void push(const T& v) {\n",
        "        buf_[head_] = v;\n",
        "        head_ = (head_ + 1) % cap_;\n",
        "    }\n",
        "=== include/ring_buffer.hpp:RingBuffer::snapshot ===\n",
        "    std::vector<T> snapshot() const {\n",
        "        return buf_;\n",
        "    }\n",
        "=== src/agg.cpp:LatencyAggregator::mean ===\n",
        "double LatencyAggregator::mean() const {\n",
        "    return 42.5;\n",
        "}\n",
        "=== src/agg.cpp:LatencyAggregator::p95 ===\n",
        "double LatencyAggregator::p95() const {\n",
        "    return 95.0;\n",
        "}\n",
    );
    let rep = ws.run_stream(native_stream);
    assert_eq!(rep.exit_code, 0, "err: {}", rep.emitted_output);
    let rb = ws.read("include/ring_buffer.hpp");
    assert!(rb.contains("std::vector<T> snapshot() const"), "rb:\n{rb}");
    assert!(!rb.contains("pub fn"), "raw IR leaked into rb:\n{rb}");
    let agg = ws.read("src/agg.cpp");
    assert!(agg.contains("LatencyAggregator::mean() const"), "agg:\n{agg}");
    assert!(agg.contains("return 95.0;"), "agg:\n{agg}");

    let fw = DefaultSyntaxFirewall;
    assert!(matches!(fw.verify(&rb, Path::new("ring_buffer.hpp"), LanguageId::Cpp), FirewallVerdict::Valid));
    assert!(matches!(fw.verify(&agg, Path::new("agg.cpp"), LanguageId::Cpp), FirewallVerdict::Valid));
}

#[test]
fn p01_rust_js_indented_aice_ir_line_range_and_broken_ir_no_vfs_corruption() {
    let ws = TempWs::new("p01_rs_js");
    ws.write(
        "src/ledger.rs",
        concat!(
            "pub struct Ledger {\n",
            "    settled: i64,\n",
            "    refunded: i64,\n",
            "}\n\n",
            "impl Ledger {\n",
            "    pub fn net_settled_cents(&self) -> i64 {\n",
            "        self.settled\n",
            "    }\n",
            "    pub fn gross_cents(&self) -> i64 {\n",
            "        self.settled\n",
            "    }\n",
            "}\n",
        ),
    );
    ws.write(
        "src/queue.js",
        concat!(
            "class Queue {\n",
            "  constructor() { this.items = []; }\n",
            "  enqueue(item) {\n",
            "    this.items.push(item);\n",
            "  }\n",
            "}\n",
        ),
    );

    let ir_stream = concat!(
        "=== src/ledger.rs:Ledger::net_settled_cents ===\n",
        "  # Compute net settled amount\n",
        "  pub fn net_settled_cents(&self) -> i64:\n",
        "    ret self.settled - self.refunded\n",
        "=== src/queue.js:Queue.enqueue ===\n",
        "  pub fn enqueue(item):\n",
        "    this.items.push(item)\n",
        "    ret this.items.length\n",
    );
    let ir_rep = ws.run_stream(ir_stream);
    assert_eq!(ir_rep.exit_code, 2, "IR must fail native-only: {}", ir_rep.emitted_output);
    assert!(ir_rep.emitted_output.contains("Native-only"), "out={}", ir_rep.emitted_output);

    let ok_stream = concat!(
        "=== src/ledger.rs:Ledger::net_settled_cents ===\n",
        "    // Compute net settled amount\n",
        "    pub fn net_settled_cents(&self) -> i64 {\n",
        "        self.settled - self.refunded\n",
        "    }\n",
        "=== src/queue.js:Queue.enqueue ===\n",
        "  enqueue(item) {\n",
        "    this.items.push(item);\n",
        "    return this.items.length;\n",
        "  }\n",
    );
    let rep = ws.run_stream(ok_stream);
    assert_eq!(rep.exit_code, 0, "err: {}", rep.emitted_output);
    let rs = ws.read("src/ledger.rs");
    assert!(rs.contains("// Compute net settled amount") && rs.contains("self.settled - self.refunded"), "rs:\n{rs}");
    let js = ws.read("src/queue.js");
    assert!(js.contains("return this.items.length;") && !js.contains("export function"), "js:\n{js}");

    // Line-range indented AICE IR inside impl block rejected with native-only guidance
    let lr_stream = concat!(
        "=== src/ledger.rs:L10-L12 ===\n",
        "  pub fn gross_cents(&self) -> i64:\n",
        "    ret self.settled + 1\n",
    );
    let lr_rep = ws.run_stream(lr_stream);
    assert_eq!(lr_rep.exit_code, 2, "lr IR must fail native-only: {}", lr_rep.emitted_output);
    assert!(lr_rep.emitted_output.contains("Native-only"), "lr={}", lr_rep.emitted_output);

    // Broken AICE IR in item 1 MUST fail explicitly (NOT corrupt VFS and report 'gross_cents not found')
    let before = ws.read("src/ledger.rs");
    let bad_batch = concat!(
        "=== src/ledger.rs:Ledger::net_settled_cents ===\n",
        "  pub fn net_settled_cents(&self -> ???:\n",
        "    ret 0\n",
        "=== src/ledger.rs:Ledger::gross_cents ===\n",
        "  pub fn gross_cents(&self) -> i64 {\n",
        "      self.settled\n",
        "  }\n",
    );
    let bad_rep = ws.run_stream(bad_batch);
    assert_eq!(bad_rep.exit_code, 2);
    assert!(
        bad_rep.emitted_output.contains("Native-only"),
        "expected explicit native-only AICE IR error, got: {}",
        bad_rep.emitted_output
    );
    assert!(!bad_rep.emitted_output.contains("not found"), "must not report bogus symbol not found: {}", bad_rep.emitted_output);
    assert_eq!(ws.read("src/ledger.rs"), before, "failed batch must leave disk untouched");
}

#[test]
fn p02_malformed_hunk_without_separator_rejected_clearly_and_fenced_md_allowed() {
    let ws = TempWs::new("p02_hunk");
    ws.write(
        "src/queue.js",
        "function enqueue(x) {\n  return x;\n}\n",
    );
    let bad_sym = concat!(
        "=== src/queue.js:enqueue ===\n",
        "<<<\n",
        "function enqueue(x) {\n",
        "  return x + 1;\n",
        "}\n",
        ">>>\n",
    );
    let rep = ws.run_stream(bad_sym);
    assert_eq!(rep.exit_code, 2);
    assert!(
        rep.emitted_output.contains("Malformed hunk: missing '===' separator"),
        "expected malformed hunk error, got: {}",
        rep.emitted_output
    );
    assert!(!ws.read("src/queue.js").contains("<<<"));

    let bad_bare = "=== src/queue.js ===\n<<<\nfunction enqueue(x) { return 2; }\n>>>\n";
    let rep2 = ws.run_stream(bad_bare);
    assert_eq!(rep2.exit_code, 2);
    assert!(rep2.emitted_output.contains("Malformed hunk: missing '===' separator"), "{}", rep2.emitted_output);

    // Markdown file containing fenced <<< ... >>> example creates cleanly
    let md_stream = "=== docs/guide.md ===\n# Hunks\n```text\n<<<\nold\n>>>\n```\n";
    let rep3 = ws.run_stream(md_stream);
    assert_eq!(rep3.exit_code, 0, "md err: {}", rep3.emitted_output);
    assert!(ws.read("docs/guide.md").contains("<<<"));
}

#[test]
fn p03_go_single_spec_spans_include_keyword_and_cpp_template_ref_methods() {
    let ws = TempWs::new("p03_go_cpp");
    ws.write(
        "store.go",
        concat!(
            "package store\n\n",
            "import \"errors\"\n\n",
            "var ErrNotFound = errors.New(\"not found\")\n\n",
            "const MaxItems = 10\n\n",
            "type Store struct {\n",
            "\tcount int\n",
            "}\n\n",
            "var (\n",
            "\tGroupedA = 1\n",
            "\tGroupedB = 2\n",
            ")\n",
        ),
    );
    let go_stream = concat!(
        "=== store.go:ErrNotFound ===\n",
        "var ErrNotFound = errors.New(\"missing\")\n",
        "=== store.go:MaxItems ===\n",
        "const MaxItems = 20\n",
        "=== store.go:Store ===\n",
        "type Store struct {\n",
        "\tcount int\n",
        "\tlimit int\n",
        "}\n",
        "=== store.go:GroupedA ===\n",
        "GroupedA = 99\n",
    );
    let rep = ws.run_stream(go_stream);
    assert_eq!(rep.exit_code, 0, "go err: {}", rep.emitted_output);
    let go_after = ws.read("store.go");
    assert!(!go_after.contains("var var ") && !go_after.contains("type type ") && !go_after.contains("const const "), "go:\n{go_after}");
    assert!(go_after.contains("var ErrNotFound = errors.New(\"missing\")") && go_after.contains("const MaxItems = 20") && go_after.contains("limit int") && go_after.contains("GroupedA = 99"), "go:\n{go_after}");

    // C++ template class span + reference_declarator method extraction
    let reg = EngineRegistry::new();
    let adapter = reg.adapter(LanguageId::Cpp).unwrap();
    let cpp = concat!(
        "template <typename T>\n",
        "class RingBuffer {\n",
        "public:\n",
        "    const T& front() const { return data_[0]; }\n",
        "    ~RingBuffer() {}\n",
        "};\n\n",
        "template <typename T>\n",
        "int RingBuffer<T>::size() const { return 0; }\n",
    );
    let tree = adapter.parse_cst(cpp).unwrap();
    let syms = adapter.extract_symbols(&tree, cpp);
    let rb = syms.iter().find(|s| s.qualified_name == "RingBuffer").expect("RingBuffer");
    assert_eq!(rb.start_line, 1, "RingBuffer span must include template header");
    assert!(syms.iter().any(|s| s.qualified_name == "RingBuffer::front"), "missing ref-return front(): {syms:?}");
    assert!(syms.iter().any(|s| s.qualified_name == "RingBuffer::~RingBuffer"), "missing destructor: {syms:?}");
    assert!(syms.iter().any(|s| s.qualified_name == "RingBuffer::size"), "missing out-of-line template method: {syms:?}");
}

#[test]
fn c31_heredoc_force_overwrite_create_modifiers_never_create_literal_flag_files() {
    let ws = TempWs::new("c31_force");
    let mut big_go = String::from("package service\n\n");
    for i in 1..=30 {
        big_go.push_str(&format!("const C{i} = {i}\n"));
    }
    ws.write("pkg/service/profile.go", &big_go);
    ws.write("pkg/service/profile_test.go", &big_go);

    // Without --force, >25L overwrite rejects and mentions === file --force ===
    let no_force = ws.run_stream("=== pkg/service/profile.go ===\npackage service\n\nconst Updated = 1\n");
    assert_eq!(no_force.exit_code, 2);
    assert!(no_force.emitted_output.contains("--force"), "{}", no_force.emitted_output);

    // With === file --force === in heredoc stream, overwrites real files and NEVER creates bogus literal "--force" files
    let with_force = ws.run_stream(concat!(
        "=== pkg/service/profile.go --force ===\n",
        "package service\n\n",
        "const Updated = 42\n",
        "=== pkg/service/profile_test.go :overwrite --force ===\n",
        "package service\n\n",
        "const UpdatedTest = 99\n",
    ));
    assert_eq!(with_force.exit_code, 0, "err: {}", with_force.emitted_output);
    assert!(!ws.0.join("pkg/service/profile.go --force").exists(), "bogus literal --force file created!");
    assert!(!ws.0.join("pkg/service/profile_test.go :overwrite --force").exists(), "bogus literal :overwrite --force file created!");
    assert!(ws.read("pkg/service/profile.go").contains("const Updated = 42"));
    assert!(ws.read("pkg/service/profile_test.go").contains("const UpdatedTest = 99"));

    // === file :create === rejects existing file cleanly
    let bad_create = ws.run_stream("=== pkg/service/profile.go :create ===\npackage service\n");
    assert_eq!(bad_create.exit_code, 2);
    assert!(bad_create.emitted_output.contains("already exists"), "{}", bad_create.emitted_output);
    // Removed legacy --overwrite/--create also rejected cleanly without creating bogus files
    let legacy_ow = ws.run_stream("=== pkg/service/profile_test.go --overwrite --force ===\npackage service\n");
    assert_eq!(legacy_ow.exit_code, 2);
    assert!(!ws.0.join("pkg/service/profile_test.go --overwrite --force").exists());

    // Governance still blocks traversal even with --force modifier
    let mut esc_op = empty_op();
    esc_op.code = Some("=== ../escape.go --force ===\npackage x\n".to_string());
    assert!(authorize(PipelineRequest::new(esc_op, ws.0.clone(), OutputSurface::Mcp)).is_err());

    // Symbol named `force` (`=== physics.py:force ===`) MUST splice ONLY symbol `force`, NEVER wipe >25L file
    let mut py = String::new();
    for i in 0..20 {
        py.push_str(&format!("def helper_{i}(x):\n    return x + {i}\n\n"));
    }
    py.push_str("def force(m, a):\n    return m * a\n");
    ws.write("physics.py", &py);
    let sym_force = ws.run_stream("=== physics.py:force ===\ndef force(m, a):\n    return m * a * 2\n");
    assert_eq!(sym_force.exit_code, 0, "err: {}", sym_force.emitted_output);
    let py_after = ws.read("physics.py");
    assert!(py_after.contains("def helper_0(x):"), "file was wiped instead of splicing symbol 'force':\n{py_after}");
    assert!(py_after.contains("def helper_19(x):"), "file was truncated:\n{py_after}");
    assert!(py_after.contains("return m * a * 2"), "symbol 'force' not updated:\n{py_after}");
}

#[test]
fn c32_labeled_hunk_markers_accepted_and_symbol_not_found_lists_available() {
    let ws = TempWs::new("c32_hunk_labels");
    ws.write(
        "src/queue.js",
        "function enqueue(x) {\n  return x + 1;\n}\nfunction dequeue(arr) {\n  return arr.shift();\n}\n",
    );

    // <<< OLD ... === ... >>> and <<< SEARCH ... === REPLACE ... >>> END both work cleanly
    let labeled = concat!(
        "=== src/queue.js ===\n",
        "<<< OLD\n",
        "  return x + 1;\n",
        "===\n",
        "  return x + 2;\n",
        ">>>\n",
        "<<< SEARCH\n",
        "  return arr.shift();\n",
        "=== REPLACE\n",
        "  return arr.pop();\n",
        ">>> END\n",
    );
    let rep = ws.run_stream(labeled);
    assert_eq!(rep.exit_code, 0, "labeled hunk err: {}", rep.emitted_output);
    let js = ws.read("src/queue.js");
    assert!(js.contains("return x + 2;") && js.contains("return arr.pop();"), "js:\n{js}");

    // Malformed <<< OLD ... >>> END without === still rejected with actionable message
    let bad = "=== src/queue.js:enqueue ===\n<<< OLD\nfunction enqueue(x) { return 0; }\n>>> END\n";
    let bad_rep = ws.run_stream(bad);
    assert_eq!(bad_rep.exit_code, 2);
    assert!(bad_rep.emitted_output.contains("Malformed hunk: missing '===' separator"), "{}", bad_rep.emitted_output);

    // Missing symbol error lists available symbols + :imports hint
    let miss = ws.run_stream("=== src/queue.js:import foo ===\nconst x = 1;\n");
    assert_eq!(miss.exit_code, 2);
    assert!(
        miss.emitted_output.contains("Symbol 'import foo' not found")
            && miss.emitted_output.contains("available:")
            && miss.emitted_output.contains("enqueue")
            && miss.emitted_output.contains(":imports"),
        "expected available symbols + :imports hint, got: {}",
        miss.emitted_output
    );
}
