use std::fs;
use std::path::PathBuf;

use aice_batch_read::budget::DEFAULT_MCP_MULTI_BYTE_BUDGET;
use aice_batch_read::discovery::format_find_pack;
use aice_batch_read::execute_batch_read;
use aice_batch_read::search::execute_search;
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("aice_m3a_p2_{tag}_{}_{nanos}", std::process::id()));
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

    fn write_bytes(&self, rel: &str, bytes: &[u8]) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, bytes).unwrap();
    }

    fn read_in(&self, cwd: PathBuf, op: ReadOp, surface: OutputSurface) -> aice_batch_read::BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), cwd, surface)).unwrap();
        execute_batch_read(gov.state(), &op).unwrap()
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> aice_batch_read::BatchReadPack {
        self.read_in(self.0.clone(), op, surface)
    }

    fn search_in(&self, cwd: PathBuf, op: SearchOp, surface: OutputSurface) -> aice_batch_read::BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), cwd, surface)).unwrap();
        execute_search(gov.state(), &op).unwrap()
    }

    fn search(&self, op: SearchOp) -> aice_batch_read::BatchReadPack {
        self.search_in(self.0.clone(), op, OutputSurface::Cli)
    }

    fn find(&self, op: FindOp) -> aice_batch_read::BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli)).unwrap();
        let opts = FindWalkOpts {
            max_depth: op.depth,
            dirs_only: op.dirs_only,
            include_hidden: op.full,
            skip_lockfiles: true,
            include_binary: false,
            probe_binary: true,
            measure_lines: true,
            query: op.pattern.clone().or_else(|| op.search.clone()),
            explicit_targets: op.targets.clone(),
            walk_project_root_if_untargeted: op.targets.is_empty(),
        };
        let walk = walk_governed_with_opts(gov.state(), &opts).unwrap();
        format_find_pack(gov.state(), walk, &op)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base_read(targets: Vec<&str>) -> ReadOp {
    ReadOp {
        targets: targets.into_iter().map(str::to_string).collect(),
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

fn base_search(pattern: &str, targets: Vec<&str>) -> SearchOp {
    SearchOp {
        pattern: pattern.to_string(),
        targets: targets.into_iter().map(str::to_string).collect(),
        target_paths: Vec::new(),
        context_lines: None,
        line_numbers: false,
        symbol: None,
        files_with_matches: false,
        full: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

#[test]
fn d1_find_dirs_only_formats_directories_and_respects_gitignore() {
    let ws = TempWs::new("dirs_only");
    ws.write(".gitignore", "ignored_dir/\n");
    ws.write("src/core/mod.rs", "pub fn ok() {}\n");
    ws.write("src/util/helper.rs", "pub fn help() {}\n");
    ws.write("ignored_dir/secret.rs", "pub fn hidden() {}\n");

    let pack = ws.find(FindOp {
        pattern: None,
        targets: Vec::new(),
        target_paths: Vec::new(),
        depth: None,
        dirs_only: true,
        search: None,
        full: false,
        max_tokens: None,
        json: false,
    });
    assert_eq!(pack.exit_code, 0, "{}", pack.stderr_output);
    assert!(pack.emitted_output.contains("src/"), "{}", pack.emitted_output);
    assert!(pack.emitted_output.contains("core/"), "{}", pack.emitted_output);
    assert!(!pack.emitted_output.contains("(0L)"), "dirs must not print (0L): {}", pack.emitted_output);
    assert!(!pack.emitted_output.contains("mod.rs"), "files must not appear: {}", pack.emitted_output);
    assert!(!pack.emitted_output.contains("ignored_dir"), "gitignored dir leaked: {}", pack.emitted_output);

    let win = ws.find(FindOp {
        pattern: None,
        targets: vec![".\\src\\".into()],
        target_paths: Vec::new(),
        depth: None,
        dirs_only: true,
        search: None,
        full: false,
        max_tokens: None,
        json: false,
    });
    assert_eq!(win.exit_code, 0);
    assert!(win.emitted_output.contains("core/"), "{}", win.emitted_output);
}

#[test]
fn d2_selectors_outline_numeric_dots_and_colon_hash_filenames() {
    let ws = TempWs::new("selectors");
    let mut lines = String::new();
    for i in 1..=25 {
        lines.push_str(&format!("pub fn f_{i}() -> usize {{ {i} }}\n"));
    }
    ws.write("src/app.rs", &lines);
    ws.write("src/v1:config.rs", "pub const A: i32 = 1;\npub const B: i32 = 2;\npub const C: i32 = 3;\n");
    ws.write("src/notes#1.rs", "pub fn alpha() {}\npub fn beta() {}\n");

    for sel in ["src/app.rs:--outline", "src/app.rs:outline"] {
        let p = ws.read(base_read(vec![sel]), OutputSurface::Cli);
        assert_eq!(p.exit_code, 0, "{sel}: {}", p.stderr_output);
        assert!(p.emitted_output.contains("fn f_1"), "{sel}:\n{}", p.emitted_output);
        assert!(p.emitted_output.contains("fn f_25"), "{sel}:\n{}", p.emitted_output);
        assert!(!p.emitted_output.contains("{ 1 }"), "{sel} leaked body:\n{}", p.emitted_output);
    }

    let bare_line = ws.read(base_read(vec!["src/app.rs:10"]), OutputSurface::Cli);
    assert_eq!(bare_line.exit_code, 0, "{}", bare_line.stderr_output);
    assert!(bare_line.emitted_output.contains("[L10-L10]"), "{}", bare_line.emitted_output);
    assert!(bare_line.emitted_output.contains("f_10"), "{}", bare_line.emitted_output);
    assert!(!bare_line.emitted_output.contains("f_11"), "{}", bare_line.emitted_output);

    for rng in ["src/app.rs:10..12", "src/app.rs:L10..L12", "src/app.rs:L10..12", "src/app.rs:10..L12"] {
        let p = ws.read(base_read(vec![rng]), OutputSurface::Cli);
        assert_eq!(p.exit_code, 0, "{rng}: {}", p.stderr_output);
        assert!(p.emitted_output.contains("[L10-L12]"), "{rng}:\n{}", p.emitted_output);
        assert!(p.emitted_output.contains("f_10") && p.emitted_output.contains("f_12"), "{rng}:\n{}", p.emitted_output);
    }

    let inv = ws.read(base_read(vec!["src/app.rs:20..10"]), OutputSurface::Cli);
    assert_eq!(inv.exit_code, 1);

    let colon_full = ws.read(base_read(vec!["src/v1:config.rs"]), OutputSurface::Cli);
    assert_eq!(colon_full.exit_code, 0, "{}", colon_full.stderr_output);
    assert!(colon_full.emitted_output.contains("A: i32 = 1"), "{}", colon_full.emitted_output);

    let colon_rng = ws.read(base_read(vec!["src/v1:config.rs:2-3"]), OutputSurface::Cli);
    assert_eq!(colon_rng.exit_code, 0, "{}", colon_rng.stderr_output);
    assert!(colon_rng.emitted_output.contains("B: i32 = 2") && !colon_rng.emitted_output.contains("A: i32 = 1"), "{}", colon_rng.emitted_output);

    let colon_single = ws.read(base_read(vec!["src/v1:config.rs:2"]), OutputSurface::Cli);
    assert_eq!(colon_single.exit_code, 0, "{}", colon_single.stderr_output);
    assert!(colon_single.emitted_output.contains("B: i32 = 2") && !colon_single.emitted_output.contains("C: i32 = 3"), "{}", colon_single.emitted_output);

    let hash_out = ws.read(base_read(vec!["src/notes#1.rs:--outline"]), OutputSurface::Cli);
    assert_eq!(hash_out.exit_code, 0, "{}", hash_out.stderr_output);
    assert!(hash_out.emitted_output.contains("fn alpha") && hash_out.emitted_output.contains("fn beta"), "{}", hash_out.emitted_output);
}

#[test]
fn d2_over_2mib_utf8_allows_bounded_selectors_and_rejects_late_binary_bytes() {
    let ws = TempWs::new("large_utf8");
    let mut big_md = String::with_capacity(2_300_000);
    big_md.push_str("# Top Architecture\nIntro line\n");
    for i in 3..=34_000 {
        if i == 25_000 {
            big_md.push_str("## Deep Section 25000\nUNIQUE_NEEDLE_25000\n");
        } else {
            big_md.push_str(&format!("Row {i:05}: deterministic payload alpha_beta_gamma_delta_epsilon\n"));
        }
    }
    assert!(big_md.len() > 2 * 1024 * 1024);
    ws.write("docs/big.md", &big_md);

    // 1. Streaming /regex/ on >2 MiB UTF-8
    let rx = ws.read(base_read(vec!["docs/big.md:/UNIQUE_NEEDLE_25000/"]), OutputSurface::Cli);
    assert_eq!(rx.exit_code, 0, "{}", rx.stderr_output);
    assert!(rx.emitted_output.contains("UNIQUE_NEEDLE_25000"), "{}", rx.emitted_output);

    // 2. --outline and :--outline on >2 MiB UTF-8
    let mut out_op = base_read(vec!["docs/big.md"]);
    out_op.outline = true;
    let out_pack = ws.read(out_op, OutputSurface::Cli);
    assert_eq!(out_pack.exit_code, 0, "{}", out_pack.stderr_output);
    assert!(out_pack.emitted_output.contains("# Top Architecture"), "{}", out_pack.emitted_output);
    assert!(out_pack.emitted_output.contains("## Deep Section 25000"), "{}", out_pack.emitted_output);

    let sel_out = ws.read(base_read(vec!["docs/big.md:--outline"]), OutputSurface::Cli);
    assert_eq!(sel_out.exit_code, 0, "{}", sel_out.stderr_output);
    assert!(sel_out.emitted_output.contains("## Deep Section 25000"), "{}", sel_out.emitted_output);

    // 3. --max-tokens bounded read on >2 MiB UTF-8
    let mut mt_op = base_read(vec!["docs/big.md"]);
    mt_op.max_tokens = Some(80);
    let mt_pack = ws.read(mt_op, OutputSurface::Cli);
    assert_eq!(mt_pack.exit_code, 0, "{}", mt_pack.stderr_output);
    assert!(mt_pack.emitted_output.contains("# Top Architecture"), "{}", mt_pack.emitted_output);

    // 4. Adversarial: >2 MiB file with valid UTF-8 prefix (>8 KiB) but NUL byte at 120 KiB -> rejected as binary!
    let mut poisoned = vec![b'a'; 2 * 1024 * 1024 + 500];
    for i in (80..poisoned.len()).step_by(80) {
        poisoned[i] = b'\n';
    }
    poisoned[120_000] = 0;
    ws.write_bytes("docs/poisoned.txt", &poisoned);
    let pois_rx = ws.read(base_read(vec!["docs/poisoned.txt:/aaaa/"]), OutputSurface::Cli);
    assert_eq!(pois_rx.exit_code, 0);
    assert!(pois_rx.emitted_output.contains("binary file skipped"), "{}", pois_rx.emitted_output);
}

#[test]
fn d3_inline_cap_next_offsets_are_exact_across_slices_symbols_and_headers() {
    let ws = TempWs::new("inline_offsets");
    let mut src = String::from("pub struct Engine {\n    pub id: usize,\n}\nimpl Engine {\n");
    for i in 5..=320 {
        src.push_str(&format!("    pub fn step_{i:03}(&self, x: i64) -> i64 {{ let tmp = x * {i}; tmp + 1 }}\n"));
    }
    src.push_str("    pub fn run_all(&self, x: i64) -> i64 {\n        let mut acc = x;\n");
    for i in 1..=260 {
        src.push_str(&format!("        acc = acc.wrapping_add(self.step_{:03}(acc + {i})); // stmt_{i:03}\n", 5 + (i % 300)));
    }
    src.push_str("        acc\n    }\n}\n");
    ws.write("src/engine_long_module.rs", &src);
    ws.write("src/tiny_companion.rs", "pub fn tiny() -> i32 { 1 }\n");

    // 1. Multi-file batch with explicit :L20-L300 slice capped at MCP inline budget (Step 26: single-file explicit MCP is also capped)
    let p1 = ws.read(base_read(vec!["src/engine_long_module.rs:L20-L300", "src/tiny_companion.rs"]), OutputSurface::Mcp);
    assert_eq!(p1.exit_code, 0, "{}", p1.stderr_output);
    assert!(p1.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let footer_line = p1.emitted_output.lines().rfind(|l| l.contains("next: src/engine_long_module.rs:L")).expect("missing next hint");
    let last_kept = p1
        .emitted_output
        .lines()
        .rfind(|l| l.trim_start().starts_with("pub fn step_"))
        .expect("kept body");
    let last_num: usize = last_kept
        .split("step_")
        .nth(1)
        .unwrap()
        .split('(')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let expected_next = last_num + 1;
    assert!(
        footer_line.contains(&format!("next: src/engine_long_module.rs:L{expected_next}-L"))
            && footer_line.contains("-L300]"),
        "expected next L{expected_next}..L300 after `{last_kept}`, got: {footer_line}"
    );

    // 2. Multi-file batch with fuzzy symbol + fuzzy file resolution accounts for all metadata headers
    let p2 = ws.read(base_read(vec!["engine_long_module:run_al", "src/tiny_companion.rs"]), OutputSurface::Mcp);
    assert_eq!(p2.exit_code, 0, "{}", p2.stderr_output);
    assert!(p2.emitted_output.contains("// [fuzzy-resolved "), "{}", p2.emitted_output);
    assert!(p2.emitted_output.contains("// [fuzzy-symbol "), "{}", p2.emitted_output);
    let f2 = p2.emitted_output.lines().rfind(|l| l.contains("next: src/engine_long_module.rs:L")).expect("missing symbol next hint");
    let sym_body_last = p2
        .emitted_output
        .lines()
        .rfind(|l| l.contains("// stmt_"))
        .expect("kept sym body");
    let stmt_num: usize = sym_body_last.split("// stmt_").nth(1).unwrap().trim().parse().unwrap();
    let expected_sym_next = 322 + 1 + stmt_num; // run_all opens at 321, acc=x at 322, stmt_1 at 323
    assert!(
        f2.contains(&format!("next: src/engine_long_module.rs:L{expected_sym_next}-L"))
            && f2.contains("-L584]"),
        "symbol next offset mismatch after `{sym_body_last}`, got: {f2}"
    );

    // 3. Coalesced multi-slice (L5-L12 + L50-L300) truncated in 2nd slice points into L50..L300, NOT L13..
    let p3 = ws.read(
        base_read(vec!["src/engine_long_module.rs:L5-L12", "src/engine_long_module.rs:L50-L300"]),
        OutputSurface::Mcp,
    );
    assert_eq!(p3.exit_code, 0, "{}", p3.stderr_output);
    let f3 = p3.emitted_output.lines().rfind(|l| l.contains("next: src/engine_long_module.rs:L")).expect("missing multi-slice next hint");
    let last3 = p3
        .emitted_output
        .lines()
        .rfind(|l| l.trim_start().starts_with("pub fn step_"))
        .expect("kept slice2 body");
    let num3: usize = last3
        .split("step_")
        .nth(1)
        .unwrap()
        .split('(')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(num3 >= 50, "expected truncation in 2nd slice, got {last3}");
    assert!(
        f3.contains(&format!("next: src/engine_long_module.rs:L{}-L", num3 + 1))
            && f3.contains("-L300]"),
        "coalesced multi-slice next offset wrong after `{last3}`, got: {f3}"
    );
}

#[test]
fn d4_search_glob_ext_build_targets_and_mini_regex_warnings() {
    let ws = TempWs::new("search_glob_warn");
    ws.write(".gitignore", "build/\n");
    ws.write("src/alpha.rs", "pub fn target_token() -> i32 { 1 }\n");
    ws.write("src/alpha.ts", "export function target_token() { return 2; }\n");
    ws.write("crates/sub/beta.rs", "pub fn target_token() -> i32 { 3 }\n");
    ws.write("build/foo.py", "def build_hook():\n    return 'target_token'\n");
    ws.write("notes.txt", "literal (?=lookahead) and (dup)\\1 and [a+b]*(c?) and (a+)+\n");

    // 1. Glob / ext targets in SearchOp & ReadOp --search
    let rs_only = ws.search(base_search("target_token", vec!["*.rs"]));
    assert_eq!(rs_only.exit_code, 0, "{}", rs_only.stderr_output);
    assert!(rs_only.multi_files.iter().any(|f| f == "src/alpha.rs"), "{:?}", rs_only.multi_files);
    assert!(rs_only.multi_files.iter().any(|f| f == "crates/sub/beta.rs"), "{:?}", rs_only.multi_files);
    assert!(!rs_only.multi_files.iter().any(|f| f == "src/alpha.ts"), "{:?}", rs_only.multi_files);

    let dir_plus_glob = ws.search(base_search("target_token", vec!["src", "*.ts"]));
    assert_eq!(dir_plus_glob.exit_code, 0);
    assert!(dir_plus_glob.multi_files.iter().any(|f| f == "src/alpha.ts"), "{:?}", dir_plus_glob.multi_files);
    assert!(!dir_plus_glob.multi_files.iter().any(|f| f == "src/alpha.rs"), "{:?}", dir_plus_glob.multi_files);

    let mut read_search = base_read(vec!["crates/**/*.rs"]);
    read_search.search = Some("target_token".into());
    let rs_read = ws.read(read_search, OutputSurface::Mcp);
    assert_eq!(rs_read.exit_code, 0);
    assert!(rs_read.multi_files.iter().any(|f| f == "crates/sub/beta.rs"), "{:?}", rs_read.multi_files);
    assert!(!rs_read.multi_files.iter().any(|f| f == "src/alpha.rs"), "{:?}", rs_read.multi_files);

    // 2. Adversarial: nonexistent prefixed glob yields 0 hits (never scans whole repo)
    let miss_glob = ws.search(base_search("target_token", vec!["no_such_dir/*.rs"]));
    assert_eq!(miss_glob.exit_code, 0);
    assert!(miss_glob.multi_files.is_empty() && miss_glob.emitted_output.starts_with("// No matches found"), "{}", miss_glob.emitted_output);

    // 3. Explicit build/ target works despite DEFAULT_IGNORED_DIRS and .gitignore; untargeted still skips build/
    let untargeted = ws.search(base_search("build_hook", vec![]));
    assert!(!untargeted.emitted_output.contains("build/foo.py"), "{}", untargeted.emitted_output);

    let build_file = ws.search(base_search("build_hook", vec!["build/foo.py"]));
    assert_eq!(build_file.exit_code, 0, "{}", build_file.stderr_output);
    assert!(build_file.emitted_output.contains("build/foo.py"), "{}", build_file.emitted_output);

    let build_glob = ws.search(base_search("build_hook", vec!["build/*.py"]));
    assert_eq!(build_glob.exit_code, 0, "{}", build_glob.stderr_output);
    assert!(build_glob.emitted_output.contains("build/foo.py"), "{}", build_glob.emitted_output);

    // Subdirectory cwd explicit build/ target
    let sub_cwd = ws.0.join("sub");
    ws.write("sub/build/local.py", "def sub_build_fn(): pass\n");
    ws.write(".gitignore", "build/\nsub/build/\n");
    let sub_hit = ws.search_in(sub_cwd, base_search("sub_build_fn", vec!["build/local.py"]), OutputSurface::Cli);
    assert_eq!(sub_hit.exit_code, 0, "{}", sub_hit.stderr_output);
    assert!(sub_hit.emitted_output.contains("sub/build/local.py"), "{}", sub_hit.emitted_output);

    // 4. Mini-regex fallback warnings on unsupported constructs / literal fallback
    for pat in ["(?=lookahead)", r"(dup)\1", "[a+b]*(c?)", "(a+)+"] {
        let res = ws.search(base_search(pat, vec!["notes.txt"]));
        assert_eq!(res.exit_code, 0, "pat={pat} stderr={}", res.stderr_output);
        assert!(res.emitted_output.contains(pat), "pat={pat} out={}", res.emitted_output);
        assert!(
            res.stderr_output.contains("Warning:") && res.stderr_output.contains("literal matching"),
            "missing fallback warning for {pat}: {:?}",
            res.stderr_output
        );
    }

    // Slash regex with unsupported lookahead / backref / ReDoS fails closed instead of silent match
    for bad_slash in ["/(?=lookahead)/", r"/(dup)\1/", "/(a+)+/"] {
        let bad = ws.search(base_search(bad_slash, vec!["notes.txt"]));
        assert_eq!(bad.exit_code, 1, "expected rc=1 for {bad_slash}");
        assert!(bad.stderr_output.contains("Invalid regex"), "{bad_slash}: {}", bad.stderr_output);
    }
}

#[test]
fn governance_rejects_mismatched_cross_op_and_empty_targets() {
    let ws = TempWs::new("gov_reject");
    ws.write("src/lib.rs", "pub fn foo() {}\n");

    let empty_gov = authorize(PipelineRequest::new(
        base_search("foo", vec![]),
        ws.0.clone(),
        OutputSurface::Cli,
    ))
    .expect("empty search authorized");
    assert!(execute_batch_read(empty_gov.state(), &base_read(vec!["/etc/shadow"])).is_err());
    assert!(execute_search(empty_gov.state(), &base_search("foo", vec!["/etc/shadow"])).is_err());

    let find_op = FindOp {
        pattern: None,
        targets: vec!["src/lib.rs".into()],
        target_paths: vec![],
        depth: None,
        dirs_only: false,
        search: None,
        full: false,
        max_tokens: None,
        json: false,
    };
    let find_gov = authorize(PipelineRequest::new(find_op, ws.0.clone(), OutputSurface::Cli))
        .expect("find authorized");
    assert!(execute_batch_read(find_gov.state(), &base_read(vec!["src/lib.rs"])).is_err());
    assert!(execute_search(find_gov.state(), &base_search("foo", vec!["src/lib.rs"])).is_err());

    let read_gov = authorize(PipelineRequest::new(
        base_read(vec!["src/lib.rs"]),
        ws.0.clone(),
        OutputSurface::Cli,
    ))
    .expect("read authorized");
    assert!(execute_batch_read(read_gov.state(), &base_read(vec!["lib.rs"])).is_err());
    assert!(execute_batch_read(read_gov.state(), &base_read(vec![""])).is_err());

    let search_gov = authorize(PipelineRequest::new(
        base_search("foo", vec!["src/lib.rs"]),
        ws.0.clone(),
        OutputSurface::Cli,
    ))
    .expect("search authorized");
    assert!(execute_search(search_gov.state(), &base_search("foo", vec!["lib.rs"])).is_err());
    assert!(execute_search(search_gov.state(), &base_search("foo", vec![""])).is_err());
}

#[test]
fn d2_over_2mib_lf_line_stripping_preserves_dollar_anchor_exact_line_numbers_and_single_newlines() {
    let ws = TempWs::new("large_lf_lines");
    let mut big_rs = String::with_capacity(2_350_000);
    big_rs.push_str("pub fn first_fn() -> usize { 1 }\n");
    let mut ln = 2usize;
    for b in 0..200 {
        big_rs.push_str(&format!("pub fn block_{b:03}() -> usize {{\n"));
        ln += 1;
        for s in 0..168 {
            if ln == 25_000 {
                big_rs.push_str("    let marker = 25000; // NEEDLE_END\n");
            } else {
                big_rs.push_str(&format!("    let v_{s} = {s}; // padding_payload_content_0123456789abcdef\n"));
            }
            ln += 1;
        }
        big_rs.push_str("    0\n}\n");
        ln += 2;
        if ln == 25_000 {
            big_rs.push_str("pub fn late_anchor_fn(x: usize) -> usize {\n    x + 25000 // NEEDLE_END\n}\n");
            ln += 3;
        }
    }
    // Ensure a multi-line top-level late_anchor_fn exists near line 25000 if loop stepped past it
    if !big_rs.contains("late_anchor_fn") {
        big_rs.push_str("pub fn late_anchor_fn(x: usize) -> usize {\n    x + 1 // NEEDLE_END\n}\n");
    }
    let anchor_line = big_rs
        .lines()
        .position(|l| l.contains("pub fn late_anchor_fn("))
        .expect("late_anchor_fn line")
        + 1;
    let total_expected_lines = big_rs.lines().count();
    assert!(big_rs.len() > 2 * 1024 * 1024);
    assert!(!big_rs.contains('\r'));
    ws.write("src/big_code.rs", &big_rs);

    // 1. $-anchored /regex$/ matches LF line cleanly and never emits doubled \n\n
    let rx = ws.read(base_read(vec!["src/big_code.rs:/NEEDLE_END$/"]), OutputSurface::Cli);
    assert_eq!(rx.exit_code, 0, "{}", rx.stderr_output);
    assert!(rx.emitted_output.contains("NEEDLE_END"), "{}", rx.emitted_output);
    assert!(
        !rx.emitted_output.contains("\n\n"),
        "LF streaming emitted doubled newlines:\n{}",
        rx.emitted_output
    );

    // 2. :outline --full on 2..8 MiB LF code file preserves exact line numbers (never doubled)
    let mut out_op = base_read(vec!["src/big_code.rs:--outline"]);
    out_op.full = true;
    let out = ws.read(out_op, OutputSurface::Cli);
    assert_eq!(out.exit_code, 0, "{}", out.stderr_output);
    assert!(
        out.emitted_output.contains(&format!("// file: src/big_code.rs [L1-L{total_expected_lines}]")),
        "wrong total_lines in header:\n{}",
        out.emitted_output.lines().take(5).collect::<Vec<_>>().join("\n")
    );
    assert!(
        out.emitted_output.contains(&format!("fn late_anchor_fn # [L{anchor_line}-L{}] : (x: usize) -> usize", anchor_line + 2)),
        "missing exact L{anchor_line} symbol line in outline:\n{}",
        out.emitted_output
    );

    // 3. :L<anchor>..<anchor> aligns 1:1 with :outline L<anchor>
    let sliced = ws.read(
        base_read(vec![&format!("src/big_code.rs:{anchor_line}..{anchor_line}")]),
        OutputSurface::Cli,
    );
    assert_eq!(sliced.exit_code, 0, "{}", sliced.stderr_output);
    assert!(sliced.emitted_output.contains("pub fn late_anchor_fn("), "{}", sliced.emitted_output);

    // 4. --max-tokens prefix stream on LF file has no doubled \n\n
    let mut mt_op = base_read(vec!["src/big_code.rs"]);
    mt_op.max_tokens = Some(80);
    let mt_pack = ws.read(mt_op, OutputSurface::Cli);
    assert_eq!(mt_pack.exit_code, 0, "{}", mt_pack.stderr_output);
    assert!(mt_pack.emitted_output.contains("first_fn"), "{}", mt_pack.emitted_output);
    assert!(!mt_pack.emitted_output.contains("\n\n"), "{}", mt_pack.emitted_output);
}

#[test]
fn d4_search_streams_over_2mib_utf8_logs_with_exact_line_numbers_and_skips_binary() {
    let ws = TempWs::new("search_large_log");
    let mut log = String::with_capacity(2_350_000);
    for i in 1..=35_000 {
        if i == 28_432 {
            log.push_str("2026-12-13T10:00:00Z WARN policy=ALERT_RULE_OVERRIDE source=edge\n");
        } else {
            log.push_str(&format!(
                "2026-12-13T09:00:00Z INFO seq={i:05} msg=normal_event_payload_stream_entry\n"
            ));
        }
    }
    assert!(log.len() > 2 * 1024 * 1024);
    ws.write("data/events_stream.log", &log);

    let mut nul_bin = vec![b'A'; 2 * 1024 * 1024 + 500];
    nul_bin[100] = 0;
    ws.write_bytes("data/binary.dat", &nul_bin);

    let mut late_nul = vec![b'B'; 2 * 1024 * 1024 + 500];
    for i in (70..late_nul.len()).step_by(70) {
        late_nul[i] = b'\n';
    }
    late_nul[120_000] = 0;
    ws.write_bytes("data/late_nul.log", &late_nul);

    // 1. Explicit >2 MiB log file target
    let explicit = ws.search(base_search("ALERT_RULE_OVERRIDE", vec!["data/events_stream.log"]));
    assert_eq!(explicit.exit_code, 0, "{}", explicit.stderr_output);
    assert!(
        explicit.emitted_output.contains("data/events_stream.log")
            && explicit.emitted_output.contains("L28432:")
            && explicit.emitted_output.contains("ALERT_RULE_OVERRIDE"),
        "explicit >2 MiB search failed:\n{}",
        explicit.emitted_output
    );

    // 2. Directory target + context lines
    let mut ctx_op = base_search("ALERT_RULE_OVERRIDE", vec!["data"]);
    ctx_op.context_lines = Some(1);
    let dir_res = ws.search(ctx_op);
    assert_eq!(dir_res.exit_code, 0, "{}", dir_res.stderr_output);
    assert!(
        dir_res.emitted_output.contains("L28431:")
            && dir_res.emitted_output.contains("L28432:")
            && dir_res.emitted_output.contains("L28433:"),
        "dir >2 MiB search with context failed:\n{}",
        dir_res.emitted_output
    );

    // 3. Binary files (early NUL and late NUL) must NOT match
    let bin_res = ws.search(base_search("AAAA", vec!["data/binary.dat"]));
    assert_eq!(bin_res.exit_code, 0);
    assert!(bin_res.multi_files.is_empty() && bin_res.emitted_output.starts_with("// No matches found"), "{}", bin_res.emitted_output);

    let late_res = ws.search(base_search("BBBB", vec!["data/late_nul.log"]));
    assert_eq!(late_res.exit_code, 0);
    assert!(late_res.multi_files.is_empty() && late_res.emitted_output.starts_with("// No matches found"), "{}", late_res.emitted_output);
}

#[test]
fn d2_cpp_pipe_and_slash_operator_selectors_and_regex_alternation_preserved() {
    use aice_batch_read::selector::{TargetSelector, parse_target_spec};
    use aice_lang_registry::SymbolSelector;

    let ws = TempWs::new("cpp_operator_pipe");
    ws.write(
        "crates/ledger-cli-api/src/router.rs",
        concat!(
            "pub struct ApiRouter;\n",
            "impl ApiRouter {\n",
            "    pub fn extract_tenant(&self) -> &'static str { \"tenant_a\" }\n",
            "    pub fn extract_scope(&self) -> &'static str { \"scope_b\" }\n",
            "    pub fn unrelated_fn(&self) -> usize { 99 }\n",
            "}\n",
        ),
    );
    ws.write(
        "src/flags.cpp",
        concat!(
            "struct Flags {\n",
            "    int bits;\n",
            "};\n",
            "Flags operator|(Flags a, Flags b) {\n",
            "    return Flags{a.bits | b.bits};\n",
            "}\n",
            "bool operator||(Flags a, Flags b) {\n",
            "    return (a.bits != 0) || (b.bits != 0);\n",
            "}\n",
            "Flags operator/(Flags a, int d) {\n",
            "    return Flags{a.bits / d};\n",
            "}\n",
        ),
    );

    // 1. C++ `operator|` and `operator||` MUST remain single symbol selectors (never split on '|'),
    //    and mid-token '/' in `split_comma_selectors` must NOT start a regex (line 90 guard kept!)
    for op_sym in ["operator|", "operator||"] {
        let spec = parse_target_spec(&format!("src/flags.cpp:{op_sym}"));
        assert_eq!(
            spec.selectors,
            vec![TargetSelector::Symbol(SymbolSelector {
                name: op_sym.to_string(),
                ordinal: None,
            })],
            "selector corrupted for {op_sym}"
        );
    }
    assert_eq!(
        aice_batch_read::selector::split_comma_selectors("operator/,operator|"),
        vec!["operator/".to_string(), "operator|".to_string()]
    );

    // 2. Comma-separated multi-symbols (including C++ operator| + operator||) still split cleanly on ','
    let multi_cpp = parse_target_spec("src/flags.cpp:operator|,operator||");
    assert_eq!(multi_cpp.selectors.len(), 2, "comma multi-selector failed: {:?}", multi_cpp.selectors);
    let inline_comma = ws.read(
        base_read(vec!["crates/ledger-cli-api/src/router.rs:extract_tenant,extract_scope"]),
        OutputSurface::Mcp,
    );
    assert_eq!(inline_comma.exit_code, 0, "{}", inline_comma.stderr_output);
    assert!(inline_comma.emitted_output.contains("extract_tenant"), "{}", inline_comma.emitted_output);
    assert!(inline_comma.emitted_output.contains("extract_scope"), "{}", inline_comma.emitted_output);
    assert!(!inline_comma.emitted_output.contains("unrelated_fn"), "{}", inline_comma.emitted_output);

    // 3. Real end-to-end C++ read for `operator|` resolves the function cleanly
    let cpp_pipe_read = ws.read(
        base_read(vec!["src/flags.cpp:operator|"]),
        OutputSurface::Cli,
    );
    assert_eq!(cpp_pipe_read.exit_code, 0, "{}", cpp_pipe_read.stderr_output);
    assert!(cpp_pipe_read.emitted_output.contains("operator|"), "{}", cpp_pipe_read.emitted_output);
    assert!(cpp_pipe_read.emitted_output.contains("a.bits | b.bits"), "{}", cpp_pipe_read.emitted_output);

    // 4. Negative: /foo|bar/ regex alternation MUST remain a single Regex selector, never split on '|'
    let rx_spec = parse_target_spec("crates/ledger-cli-api/src/router.rs:/extract_tenant|extract_scope/");
    assert_eq!(
        rx_spec.selectors,
        vec![TargetSelector::Regex("/extract_tenant|extract_scope/".into())]
    );
    let rx_read = ws.read(
        base_read(vec!["crates/ledger-cli-api/src/router.rs:/tenant_a|scope_b/"]),
        OutputSurface::Mcp,
    );
    assert_eq!(rx_read.exit_code, 0, "{}", rx_read.stderr_output);
    assert!(rx_read.emitted_output.contains("tenant_a") && rx_read.emitted_output.contains("scope_b"), "{}", rx_read.emitted_output);
}
