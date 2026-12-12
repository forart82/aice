use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_write::execute_batch_write;
use aice_batch_write::hunk::extract_hunk_blocks;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_s08_splice_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir temp ws");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(&p, content).expect("write fixture");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).expect("read fixture")
    }

    fn exists(&self, rel: &str) -> bool {
        self.0.join(rel).exists()
    }

    fn splice_stream(&self, stream: &str) -> aice_batch_write::BatchWriteReport {
        let op = WriteOp {
            path: None,
            symbol: None,
            code: Some(stream.to_string()),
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
            in_place: false,
            dry_run: false,
            diff: false,
            json: false,
            preserve_docs: true,
            target_paths: vec![],
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Mcp))
            .expect("authorize stream");
        execute_batch_write(gov.state(), &op).expect("execute_batch_write")
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn d1_leading_empty_fence_noise_stripped_on_overwrite_and_create_with_firewall_intact() {
    let ws = TempWs::new("d1_leading_noise");
    let big_rs: String = (1..=30).map(|i| format!("pub const C_{i}: i32 = {i};\n")).collect();
    ws.write("src/c.rs", &big_rs);

    // 1. New file via :overwrite with stray leading `<<<\n>>>`
    let r1 = ws.splice_stream("=== src/a.ts:overwrite ===\n<<<\n>>>\nexport const a = 1;\n");
    assert_eq!(r1.exit_code, 0, "leading <<< >>> on :overwrite failed: {}", r1.emitted_output);
    let a = ws.read("src/a.ts");
    assert_eq!(a.trim(), "export const a = 1;");
    assert!(!a.contains("<<<") && !a.contains(">>>"), "stray fence leaked: {a}");

    // 2. New file via :create with stray leading `<<<\n\n===\n\n` and trailing `>>>`
    let r2 = ws.splice_stream(
        "=== src/b.py:create ===\n<<<\n\n===\n\ndef ok():\n    return 2\n>>>\n",
    );
    assert_eq!(r2.exit_code, 0, "leading <<< === on :create failed: {}", r2.emitted_output);
    let b = ws.read("src/b.py");
    assert!(b.contains("def ok():") && !b.contains("<<<") && !b.contains("===") && !b.contains(">>>"), "b={b}");

    // 3. Existing >25L file via :overwrite with stray leading `<<<\n===` (no trailing >>>)
    let r3 = ws.splice_stream("=== src/c.rs:overwrite ===\n<<<\n===\npub fn c() -> i32 { 3 }\n");
    assert_eq!(r3.exit_code, 0, "leading <<< === on existing :overwrite failed: {}", r3.emitted_output);
    let c = ws.read("src/c.rs");
    assert!(c.contains("pub fn c() -> i32 { 3 }") && !c.contains("<<<") && !c.contains("==="), "c={c}");

    // 4. Multi-file batch: leading `<<<\n===` on first :overwrite followed by second :overwrite
    let r4 = ws.splice_stream(concat!(
        "=== src/m1.py:overwrite ===\n",
        "<<<\n",
        "===\n",
        "def m1():\n    return 1\n",
        "=== src/m2.py:overwrite ===\n",
        "<<<\n",
        ">>>\n",
        "def m2():\n    return 2\n",
    ));
    assert_eq!(r4.exit_code, 0, "multi-file leading noise failed: {}", r4.emitted_output);
    assert!(ws.read("src/m1.py").contains("def m1():") && !ws.read("src/m1.py").contains("<<<"));
    assert!(ws.read("src/m2.py").contains("def m2():") && !ws.read("src/m2.py").contains("<<<"));

    // 5. Bare new file with leading `<<<\n>>>`
    let r5 = ws.splice_stream("=== src/d.ts ===\n<<<\n>>>\nexport const d = 4;\n");
    assert_eq!(r5.exit_code, 0, "bare new file leading <<< >>> failed: {}", r5.emitted_output);
    assert_eq!(ws.read("src/d.ts").trim(), "export const d = 4;");

    // Hostile 1: broken syntax AFTER stripping `<<<\n>>>` MUST still fail SyntaxFirewall!
    let bad1 = ws.splice_stream("=== src/bad1.ts:overwrite ===\n<<<\n>>>\nexport const broken = (\n");
    assert_eq!(bad1.exit_code, 1, "broken syntax after <<< >>> must fail");
    assert!(bad1.emitted_output.contains("SyntaxFirewall"), "bad1={}", bad1.emitted_output);
    assert!(!ws.exists("src/bad1.ts"), "rejected file must not exist");

    // Hostile 2: broken syntax AFTER stripping `<<<\n\n===` MUST still fail SyntaxFirewall!
    let bad2 = ws.splice_stream("=== src/bad2.py:create ===\n<<<\n\n===\ndef bad(:\n>>>\n");
    assert_eq!(bad2.exit_code, 1, "broken syntax after <<< === must fail");
    assert!(bad2.emitted_output.contains("SyntaxFirewall"), "bad2={}", bad2.emitted_output);
    assert!(!ws.exists("src/bad2.py"), "rejected file must not exist");

    // Hostile 3: fence-only payload (`<<<\n>>>` or `<<<\n===\n>>>`) MUST NOT silently truncate existing file!
    let before_c = ws.read("src/c.rs");
    let bad3 = ws.splice_stream("=== src/c.rs:overwrite ===\n<<<\n>>>\n");
    assert_eq!(bad3.exit_code, 1, "fence-only <<< >>> must not silently truncate existing file");
    assert_eq!(ws.read("src/c.rs"), before_c, "existing file must remain intact");

    let bad4 = ws.splice_stream("=== src/c.rs:overwrite ===\n<<<\n===\n>>>\n");
    assert_eq!(bad4.exit_code, 1, "fence-only <<< === >>> must not silently truncate existing file");
    assert_eq!(ws.read("src/c.rs"), before_c, "existing file must remain intact");

    // Hostile 4: Markdown file preserves literal fence documentation
    let md = ws.splice_stream("=== docs/note.md:overwrite ===\n<<<\n>>>\n# Title\n");
    assert_eq!(md.exit_code, 0, "md err: {}", md.emitted_output);
    assert!(ws.read("docs/note.md").contains("<<<\n>>>"), "markdown must stay literal");
}

#[test]
fn d2_three_fence_hunk_recovery_and_hostile_malformed_rejections() {
    let ws = TempWs::new("d2_three_fence");
    ws.write(
        "src/lib.rs",
        concat!(
            "pub fn alpha() -> i32 {\n",
            "    1\n",
            "}\n",
            "pub fn beta() -> i32 {\n",
            "    2\n",
            "}\n",
            "pub fn gamma() -> i32 {\n",
            "    3\n",
            "}\n",
        ),
    );

    // 1. Single unambiguous 3-fence hunk `<<<\nold\n>>>\nnew\n>>>`
    let r1 = ws.splice_stream(concat!(
        "=== src/lib.rs ===\n",
        "<<<\n",
        "pub fn alpha() -> i32 {\n",
        "    1\n",
        "}\n",
        ">>>\n",
        "pub fn alpha() -> i32 {\n",
        "    10\n",
        "}\n",
        ">>>\n",
    ));
    assert_eq!(r1.exit_code, 0, "3-fence hunk failed: {}", r1.emitted_output);
    assert!(ws.read("src/lib.rs").contains("10"), "alpha not updated: {}", ws.read("src/lib.rs"));

    // 2. Multi-hunk mix: 3-fence hunk #1 followed by standard `===` hunk #2
    let r2 = ws.splice_stream(concat!(
        "=== src/lib.rs ===\n",
        "<<<\n",
        "pub fn beta() -> i32 {\n",
        "    2\n",
        "}\n",
        ">>>\n",
        "pub fn beta() -> i32 {\n",
        "    20\n",
        "}\n",
        ">>>\n",
        "<<<\n",
        "pub fn gamma() -> i32 {\n",
        "    3\n",
        "}\n",
        "===\n",
        "pub fn gamma() -> i32 {\n",
        "    30\n",
        "}\n",
        ">>>\n",
    ));
    assert_eq!(r2.exit_code, 0, "mixed 3-fence + standard multi-hunk failed: {}", r2.emitted_output);
    let body = ws.read("src/lib.rs");
    assert!(body.contains("20") && body.contains("30"), "body={body}");

    // 3. 3-fence inside symbol-scoped splice
    let r3 = ws.splice_stream(concat!(
        "=== src/lib.rs:alpha ===\n",
        "<<<\n",
        "    10\n",
        ">>>\n",
        "    11\n",
        ">>>\n",
    ));
    assert_eq!(r3.exit_code, 0, "symbol-scoped 3-fence failed: {}", r3.emitted_output);
    assert!(ws.read("src/lib.rs").contains("11"));

    let snap = ws.read("src/lib.rs");

    // Hostile 1: single->>> malformed hunk MUST still fail with missing '===' separator
    let h1 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n>>>\n");
    assert_eq!(h1.exit_code, 1, "single->>> malformed hunk must fail");
    assert!(h1.emitted_output.contains("Malformed hunk: missing '===' separator"), "h1={}", h1.emitted_output);

    // Hostile 2: two consecutive single->>> malformed hunks MUST still fail
    let h2 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n>>>\n<<<\n    20\n>>>\n");
    assert_eq!(h2.exit_code, 1, "consecutive single->>> malformed hunks must fail");

    // Hostile 3: unclosed 3-fence at EOF (missing closing >>>) MUST fail
    let h3 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n>>>\n    99\n");
    assert_eq!(h3.exit_code, 1, "unclosed 3-fence at EOF must fail");

    // Hostile 4: unclosed standard hunk at EOF MUST still fail
    let h4 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n===\n    99\n");
    assert_eq!(h4.exit_code, 1, "unclosed standard hunk at EOF must fail");

    // Hostile 5: 3-fence with empty replacement (`<<<\nold\n>>>\n\n>>>`) MUST fail
    let h5 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n>>>\n\n>>>\n");
    assert_eq!(h5.exit_code, 1, "3-fence with empty replacement must fail");

    // Hostile 6: 3-fence with empty search on existing file MUST fail
    let h6 = ws.splice_stream("=== src/lib.rs ===\n<<<\n\n>>>\n    99\n>>>\n");
    assert_eq!(h6.exit_code, 1, "3-fence with empty search on existing file must fail");

    // Hostile 7: bare empty-search hunk on existing file MUST still fail
    let h7 = ws.splice_stream("=== src/lib.rs ===\n<<<\n===\npub fn extra() {}\n>>>\n");
    assert_eq!(h7.exit_code, 1, "bare empty-search hunk on existing file must fail");
    assert!(h7.emitted_output.contains("empty search block"), "h7={}", h7.emitted_output);

    // Hostile 8: 3-fence hunk producing invalid syntax MUST fail SyntaxFirewall
    let h8 = ws.splice_stream("=== src/lib.rs ===\n<<<\n    11\n>>>\n    let broken =\n>>>\n");
    assert_eq!(h8.exit_code, 1, "3-fence with broken syntax must fail SyntaxFirewall");
    assert!(h8.emitted_output.contains("SyntaxFirewall"), "h8={}", h8.emitted_output);

    assert_eq!(ws.read("src/lib.rs"), snap, "all hostile attempts must leave disk untouched");
}

#[test]
fn d3a_hint_line_disambiguates_exact_and_trimmed_duplicates_without_weakening_ambiguity() {
    let ws = TempWs::new("d3a_hint_line");
    ws.write(
        "src/dup.rs",
        concat!(
            "pub fn first() -> i32 {\n",   // L1
            "    let v = 1;\n",            // L2
            "    return v;\n",             // L3
            "}\n",                         // L4
            "\n",                          // L5
            "pub fn second() -> i32 {\n",  // L6
            "    let v = 1;\n",            // L7
            "    return v;\n",             // L8
            "}\n",                         // L9
        ),
    );

    // Hostile 1: unnumbered duplicate MUST still fail as ambiguous
    let amb1 = ws.splice_stream(concat!(
        "=== src/dup.rs ===\n",
        "<<<\n",
        "    let v = 1;\n",
        "    return v;\n",
        "===\n",
        "    let v = 2;\n",
        "    return v;\n",
        ">>>\n",
    ));
    assert_eq!(amb1.exit_code, 1, "unnumbered duplicate must fail");
    assert!(amb1.emitted_output.contains("Ambiguous hunk matched 2 locations"), "amb1={}", amb1.emitted_output);

    // Hostile 2: wrong hint_line (off-by-one L6 or distant L99) MUST still fail as ambiguous!
    let amb2 = ws.splice_stream(concat!(
        "=== src/dup.rs ===\n",
        "<<<\n",
        "6│     let v = 1;\n",
        "7│     return v;\n",
        "===\n",
        "    let v = 2;\n",
        "    return v;\n",
        ">>>\n",
    ));
    assert_eq!(amb2.exit_code, 1, "off-by-one hint_line must NOT guess nearest match");
    assert!(amb2.emitted_output.contains("Ambiguous hunk matched 2 locations"), "amb2={}", amb2.emitted_output);

    // 1. Exact pipe-gutter hint_line (`7│`) selects ONLY second() at L7, leaving first() at L2 untouched
    let ok1 = ws.splice_stream(concat!(
        "=== src/dup.rs ===\n",
        "<<<\n",
        "7│     let v = 1;\n",
        "8│     return v;\n",
        "===\n",
        "    let v = 20;\n",
        "    return v;\n",
        ">>>\n",
    ));
    assert_eq!(ok1.exit_code, 0, "pipe hint_line tiebreaker failed: {}", ok1.emitted_output);
    let after1 = ws.read("src/dup.rs");
    assert!(after1.contains("first() -> i32 {\n    let v = 1;\n"), "first() must stay untouched:\n{after1}");
    assert!(after1.contains("second() -> i32 {\n    let v = 20;\n"), "second() must be updated:\n{after1}");

    // 2. Colon-gutter hint_line (`7:`) with different indentation (trimmed tier) selects ONLY L7
    ws.write(
        "src/dup2.ts",
        concat!(
            "function a() {\n",      // L1
            "    return 1;\n",       // L2
            "}\n",                   // L3
            "function b() {\n",      // L4
            "  if (true) {\n",       // L5
            "        return 1;\n",   // L6
            "  }\n",                 // L7
            "}\n",                   // L8
        ),
    );
    let ok2 = ws.splice_stream(concat!(
        "=== src/dup2.ts ===\n",
        "<<<\n",
        "6: return 1;\n",
        "===\n",
        "return 99;\n",
        ">>>\n",
    ));
    assert_eq!(ok2.exit_code, 0, "colon hint_line trimmed tiebreaker failed: {}", ok2.emitted_output);
    let after2 = ws.read("src/dup2.ts");
    assert!(after2.contains("function a() {\n    return 1;\n"), "a() must remain 1:\n{after2}");
    assert!(after2.contains("        return 99;\n"), "b() L6 must become 99:\n{after2}");

    // 3. Multi-hunk line shift safety: Hunk #1 adds 2 lines at L1, Hunk #2 targets original L6 (`6│`)
    ws.write(
        "src/shift.rs",
        concat!(
            "pub const HDR: i32 = 0;\n", // L1
            "pub fn f1() -> i32 {\n",    // L2
            "    return 5;\n",           // L3
            "}\n",                       // L4
            "pub fn f2() -> i32 {\n",    // L5
            "    return 5;\n",           // L6
            "}\n",                       // L7
        ),
    );
    let ok3 = ws.splice_stream(concat!(
        "=== src/shift.rs ===\n",
        "<<<\n",
        "pub const HDR: i32 = 0;\n",
        "===\n",
        "pub const HDR: i32 = 1;\n",
        "pub const EXTRA1: i32 = 2;\n",
        "pub const EXTRA2: i32 = 3;\n",
        ">>>\n",
        "<<<\n",
        "6│     return 5;\n",
        "===\n",
        "    return 55;\n",
        ">>>\n",
    ));
    assert_eq!(ok3.exit_code, 0, "multi-hunk shifted hint_line failed: {}", ok3.emitted_output);
    let after3 = ws.read("src/shift.rs");
    assert!(after3.contains("f1() -> i32 {\n    return 5;\n"), "f1 must remain 5:\n{after3}");
    assert!(after3.contains("f2() -> i32 {\n    return 55;\n"), "f2 must become 55:\n{after3}");

    // Hostile 3: same-line duplicate (`2│ val`) MUST STILL fail as ambiguous!
    ws.write("src/same.ts", "export const a = 1;\nexport const x = val + val;\n");
    let amb3 = ws.splice_stream("=== src/same.ts ===\n<<<\n2│ val\n===\nother\n>>>\n");
    assert_eq!(amb3.exit_code, 1, "same-line duplicate must still fail even with hint_line");
    assert!(amb3.emitted_output.contains("Ambiguous hunk matched 2 locations"), "amb3={}", amb3.emitted_output);

    // 4. Leading blank gutter line (`5│ \n6│     return 5;`) must anchor to first non-blank line (L6)
    ws.write(
        "src/blank_lead.rs",
        concat!(
            "pub fn f1() -> i32 {\n", // L1
            "    return 5;\n",        // L2
            "}\n",                    // L3
            "pub fn f2() -> i32 {\n", // L4
            "\n",                     // L5
            "    return 5;\n",        // L6
            "}\n",                    // L7
        ),
    );
    let ok4 = ws.splice_stream(concat!(
        "=== src/blank_lead.rs ===\n",
        "<<<\n",
        "5│ \n",
        "6│     return 5;\n",
        "===\n",
        "    return 66;\n",
        ">>>\n",
    ));
    assert_eq!(ok4.exit_code, 0, "leading blank gutter hint_line failed: {}", ok4.emitted_output);
    let after4 = ws.read("src/blank_lead.rs");
    assert!(after4.contains("f1() -> i32 {\n    return 5;\n"), "f1 untouched:\n{after4}");
    assert!(after4.contains("f2() -> i32 {\n\n    return 66;\n"), "f2 updated:\n{after4}");

    // 5. Direct HunkBlock.hint_line assertions
    let b_pipe = extract_hunk_blocks("<<<\n42│ let x = 1;\n43│ return x;\n===\nlet x = 2;\nreturn x;\n>>>").unwrap();
    assert_eq!(b_pipe[0].hint_line, Some(42));
    let b_colon = extract_hunk_blocks("<<<\n15: return 1;\n===\nreturn 2;\n>>>").unwrap();
    assert_eq!(b_colon[0].hint_line, Some(15));
    let b_lcolon = extract_hunk_blocks("<<<\nL19: return 1;\n===\nreturn 2;\n>>>").unwrap();
    assert_eq!(b_lcolon[0].hint_line, Some(19));
    let b_none = extract_hunk_blocks("<<<\nreturn 1;\n===\nreturn 2;\n>>>").unwrap();
    assert_eq!(b_none[0].hint_line, None);
    let b_json = extract_hunk_blocks("<<<\n123: 456\n===\n123: 789\n>>>").unwrap();
    assert_eq!(b_json[0].hint_line, None);
}

#[test]
fn d3b_single_line_inline_collapse_ws_gated_on_syntax_firewall() {
    let ws = TempWs::new("d3b_inline_cws");
    ws.write(
        "src/cfg.ts",
        concat!(
            "export const cfg = { timeout:  5000,\tretries: 3, mode: \"fast\" };\n",
            "export const msg = \"α,   β,   γ\";\n",
            "export const ok = calc(a, b);\n",
        ),
    );

    // 1. Single-line inline substring with extra spaces + tab on disk
    let r1 = ws.splice_stream(concat!(
        "=== src/cfg.ts ===\n",
        "<<<\n",
        "timeout: 5000, retries: 3\n",
        "===\n",
        "timeout: 10000, retries: 5\n",
        ">>>\n",
    ));
    assert_eq!(r1.exit_code, 0, "inline collapse_ws failed: {}", r1.emitted_output);
    let after1 = ws.read("src/cfg.ts");
    assert!(
        after1.contains("export const cfg = { timeout: 10000, retries: 5, mode: \"fast\" };"),
        "after1={after1}"
    );

    // 2. Single-line inline collapse_ws with multi-byte UTF-8 chars
    let r2 = ws.splice_stream(concat!(
        "=== src/cfg.ts ===\n",
        "<<<\n",
        "\"α, β,\n",
        "===\n",
        "\"α, δ,\n",
        ">>>\n",
    ));
    assert_eq!(r2.exit_code, 0, "utf8 inline collapse_ws failed: {}", r2.emitted_output);
    assert!(ws.read("src/cfg.ts").contains("export const msg = \"α, δ,   γ\";"), "after2={}", ws.read("src/cfg.ts"));

    // 3. Single-line inline collapse_ws with extra spaces in hunk vs single space on disk
    let r3 = ws.splice_stream(concat!(
        "=== src/cfg.ts ===\n",
        "<<<\n",
        "calc(a,   b)\n",
        "===\n",
        "calc(a, b, 1)\n",
        ">>>\n",
    ));
    assert_eq!(r3.exit_code, 0, "hunk-extra-ws inline collapse_ws failed: {}", r3.emitted_output);
    assert!(ws.read("src/cfg.ts").contains("export const ok = calc(a, b, 1);"));

    // Hostile 1: broken syntax replacement MUST be blocked by SyntaxFirewall gate!
    let snap = ws.read("src/cfg.ts");
    let bad_syn = ws.splice_stream(concat!(
        "=== src/cfg.ts ===\n",
        "<<<\n",
        "\"α, δ, γ\"\n",
        "===\n",
        "\"unclosed_str\n",
        ">>>\n",
    ));
    assert_eq!(bad_syn.exit_code, 1, "broken syntax via inline collapse_ws must fail");
    assert_eq!(ws.read("src/cfg.ts"), snap, "disk must stay untouched on firewall rejection");

    // Hostile 2: ambiguous inline collapse_ws across 2 lines MUST fail!
    ws.write(
        "src/amb.ts",
        "export const x = foo(a,  b);\nexport const y = foo(a,   b);\n",
    );
    let amb_lines = ws.splice_stream("=== src/amb.ts ===\n<<<\nfoo(a, b)\n===\nbar(a, b)\n>>>\n");
    assert_eq!(amb_lines.exit_code, 1, "multi-line ambiguous inline collapse_ws must fail");
    assert!(amb_lines.emitted_output.contains("Ambiguous hunk matched 2 locations"), "out={}", amb_lines.emitted_output);

    // Hostile 3: ambiguous inline collapse_ws twice on SAME line MUST fail!
    ws.write("src/amb_same.ts", "export const z = foo(a,  b) + foo(a,   b);\n");
    let amb_same = ws.splice_stream("=== src/amb_same.ts ===\n<<<\nfoo(a, b)\n===\nbar(a, b)\n>>>\n");
    assert_eq!(amb_same.exit_code, 1, "same-line ambiguous inline collapse_ws must fail");
    assert!(amb_same.emitted_output.contains("Ambiguous hunk matched 2 locations"), "out={}", amb_same.emitted_output);
}

#[test]
fn d4_empty_eof_hunk_gives_actionable_eof_diagnostic_not_missing_search_context() {
    let ws = TempWs::new("d4_empty_eof");
    let orig = "package app\n\nfunc A() int {\n\treturn 1\n}\n";
    ws.write("src/app.go", orig);

    // 1. Exact repro: `=== f:eof ===\n<<<\n===\n\n>>>`
    let r1 = ws.splice_stream("=== src/app.go:eof ===\n<<<\n===\n\n>>>\n");
    assert_eq!(r1.exit_code, 1, "empty :eof hunk must fail");
    assert!(
        r1.emitted_output.contains(":eof") && r1.emitted_output.to_ascii_lowercase().contains("empty"),
        "expected crisp :eof empty diagnostic, got: {}",
        r1.emitted_output
    );
    assert!(
        !r1.emitted_output.contains("empty search block") && !r1.emitted_output.contains("context line"),
        "must NOT claim missing search context on :eof, got: {}",
        r1.emitted_output
    );
    assert_eq!(ws.read("src/app.go"), orig, "existing file must stay untouched");

    // 2. Variants: `<<<\n===\n>>>` and `<<<\n>>>` on :eof
    let r2 = ws.splice_stream("=== src/app.go:eof ===\n<<<\n===\n>>>\n");
    assert_eq!(r2.exit_code, 1);
    assert!(r2.emitted_output.contains(":eof") && !r2.emitted_output.contains("empty search block"), "r2={}", r2.emitted_output);

    let r3 = ws.splice_stream("=== src/app.go:eof ===\n<<<\n>>>\n");
    assert_eq!(r3.exit_code, 1);
    assert!(r3.emitted_output.contains(":eof") && !r3.emitted_output.contains("missing '==='"), "r3={}", r3.emitted_output);

    // 3. Nonexistent file with empty `:eof` hunk must give :eof diagnostic and NOT create empty file
    let r4 = ws.splice_stream("=== src/new_empty.go:eof ===\n<<<\n===\n\n>>>\n");
    assert_eq!(r4.exit_code, 1);
    assert!(r4.emitted_output.contains(":eof") && !r4.emitted_output.contains("Source file not found"), "r4={}", r4.emitted_output);
    assert!(!ws.exists("src/new_empty.go"), "must not create empty file");

    // 4. Regression checks: valid `:eof` empty-search hunk with body STILL appends cleanly
    let ok_eof = ws.splice_stream("=== src/app.go:eof ===\n<<<\n===\nfunc B() int {\n\treturn 2\n}\n>>>\n");
    assert_eq!(ok_eof.exit_code, 0, "valid :eof empty-search hunk regressed: {}", ok_eof.emitted_output);
    assert!(ws.read("src/app.go").contains("func B() int"));

    // 5. Bare empty-search hunk WITHOUT `:eof` on existing file MUST STILL claim empty search block
    let bare = ws.splice_stream("=== src/app.go ===\n<<<\n===\nfunc C() int { return 3 }\n>>>\n");
    assert_eq!(bare.exit_code, 1);
    assert!(bare.emitted_output.contains("empty search block"), "bare={}", bare.emitted_output);
    let _ = Path::new("src/app.go");
}
