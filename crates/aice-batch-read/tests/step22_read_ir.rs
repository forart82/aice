//! Step 22 (22_01 + 22_02) adversarial real-data tests: auto-outline `> 300L` cutoff,
//! honest disk-line inline-cap cursors, unconditional MCP zero-spill cap (CLI exempt),
//! metadata-first shedding, Rule 6 hybrid git parity, and the `<= 0.85x` IR emit gate.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_aice_ir::{IR_READ_ONLY_TAG, ir_emit_gate_with, ir_quality_guard_with};
use aice_ast_engine::git_meta::clear_git_meta_cache;
use aice_batch_read::budget::{
    DEFAULT_CLI_AGENT_BYTE_BUDGET, DEFAULT_MCP_MULTI_BYTE_BUDGET, count_cl100k_exact,
};
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_governance::{OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s22_{tag}_{}_{id}", std::process::id()));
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
        self.git(&["config", "user.name", "s22dev"]);
        self.git(&["config", "user.email", "s22@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
    }
    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }
    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }
    fn search(&self, op: SearchOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap()
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: &[&str]) -> ReadOp {
    ReadOp {
        targets: targets.iter().map(|s| s.to_string()).collect(),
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
    }
}

fn search_op(pattern: &str, targets: &[&str]) -> SearchOp {
    SearchOp {
        pattern: pattern.into(),
        targets: targets.iter().map(|s| s.to_string()).collect(),
        target_paths: vec![],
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

/// Real multi-symbol Rust module padded with doc comments to EXACTLY `lines` disk lines.
fn rust_module_exact_lines(lines: usize) -> String {
    let mut out = String::new();
    let mut n = 0usize;
    let mut i = 0usize;
    while n + 6 <= lines.saturating_sub(1) {
        out.push_str(&format!(
            "pub fn step_{i}(x: i64) -> i64 {{\n    let a = x * {i};\n    let b = a + {i};\n    let c = b - 1;\n    c\n}}\n"
        ));
        n += 6;
        i += 1;
    }
    while n < lines {
        out.push_str(&format!("// pad line {n}\n"));
        n += 1;
    }
    assert_eq!(out.lines().count(), lines);
    out
}

#[test]
fn s22_auto_outline_cutoff_full_up_to_300l_and_outlines_at_301l() {
    let ws = TempWs::new("outline_cut");
    for n in [121usize, 250, 300, 301] {
        ws.write(&format!("src/m{n}.rs"), &rust_module_exact_lines(n));
    }
    for n in [121usize, 250, 300] {
        let p = ws.read(read_op(&[&format!("src/m{n}.rs")]), OutputSurface::Cli);
        assert_eq!(p.exit_code, 0, "{}", p.stderr_output);
        assert!(!p.emitted_output.contains("Auto-outlined"), "{n}L must be delivered in full:\n{}", p.emitted_output);
        assert!(!p.emitted_output.contains("[compacted to :outline"), "{n}L compacted:\n{}", p.emitted_output);
        let last = (n - 1) / 6 - 1;
        assert!(p.emitted_output.contains(&format!("step_{last}(")), "{n}L lost last fn step_{last}:\n{}", p.emitted_output);
    }
    let p301 = ws.read(read_op(&["src/m301.rs"]), OutputSurface::Cli);
    assert_eq!(p301.exit_code, 0);
    assert!(p301.emitted_output.contains("Auto-outlined src/m301.rs (301L)"), "301L must auto-outline:\n{}", p301.emitted_output);
    // `--full` escape hatch stays honored above the cutoff.
    let mut full = read_op(&["src/m301.rs"]);
    full.full = true;
    let pf = ws.read(full, OutputSurface::Cli);
    assert!(!pf.emitted_output.contains("Auto-outlined"), "{}", pf.emitted_output);
}

/// Real Rust file whose tagged statement lines carry their own disk line number in the identifier,
/// with doc comments, multi-line signatures and multi-line if/else blocks that IR compresses away.
fn line_tagged_rust(fns: usize) -> String {
    let mut out = String::new();
    let mut ln = 0usize;
    let push = |out: &mut String, ln: &mut usize, s: String| {
        *ln += 1;
        out.push_str(&s);
        out.push('\n');
    };
    for f in 0..fns {
        push(&mut out, &mut ln, format!("/// Handler {f}."));
        push(&mut out, &mut ln, format!("pub fn handler_{f}("));
        push(&mut out, &mut ln, "    seed: i64,".into());
        push(&mut out, &mut ln, ") -> i64 {".into());
        for _ in 0..3 {
            let l = ln + 1;
            push(&mut out, &mut ln, format!("    let mut v{l}: i64 = seed.wrapping_mul({l}).wrapping_add(seed).rotate_left(3);"));
            push(&mut out, &mut ln, format!("    if v{l} > seed.wrapping_add({l}) {{"));
            push(&mut out, &mut ln, format!("        if v{l} < seed.wrapping_mul({l}) {{"));
            push(&mut out, &mut ln, format!("            if v{l} != seed.rotate_left({l}) {{"));
            push(&mut out, &mut ln, format!("                return v{l};"));
            push(&mut out, &mut ln, "            }".into());
            push(&mut out, &mut ln, "        }".into());
            push(&mut out, &mut ln, "    }".into());
        }
        push(&mut out, &mut ln, "    seed".into());
        push(&mut out, &mut ln, "}".into());
        push(&mut out, &mut ln, String::new());
    }
    out
}

fn last_tag_line(text: &str) -> Option<usize> {
    let mut best = None;
    for line in text.lines() {
        let t = line.trim_start();
        let t = t.strip_prefix("let mut ").unwrap_or(t);
        if let Some(rest) = t.strip_prefix('v') {
            let d: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !d.is_empty() && rest[d.len()..].starts_with([':', ' ']) {
                best = d.parse().ok();
            }
        }
    }
    best
}

fn parse_next_cursor(out: &str, rel: &str) -> Option<(usize, usize)> {
    let key = format!("next: {rel}:L");
    let idx = out.find(&key)?;
    let rest = &out[idx + key.len()..];
    let (a, b) = rest.split_once("-L")?;
    let b: String = b.chars().take_while(char::is_ascii_digit).collect();
    Some((a.parse().ok()?, b.parse().ok()?))
}

#[test]
fn s22_capped_cursor_tracks_real_disk_lines_never_ir_lines() {
    let ws = TempWs::new("cursor");
    let big = line_tagged_rust(9);
    assert!(big.lines().count() <= 300, "b.rs must stay <= 300L (full, not auto-outlined)");
    ws.write("src/b.rs", &big);
    // Precondition: b.rs genuinely renders as IR (so IR lines != disk lines).
    let mut alone = read_op(&["src/b.rs"]);
    alone.max_tokens = Some(1_000_000);
    let solo = ws.read(alone, OutputSurface::Cli).emitted_output;
    assert!(solo.contains(IR_READ_ONLY_TAG.trim()), "fixture must emit IR:\n{solo}");
    assert!(solo.lines().count() < big.lines().count(), "IR must compress line count");
    // a.rs: terse native constants sized (real data search) so b.rs is line-trimmed, never outlined.
    let mut found = None;
    for n in (10..240).step_by(5) {
        let small: String = (0..n).map(|i| format!("pub const LABEL_{i}: &str = \"label value text number {i} for the cursor fixture\";\n")).collect();
        ws.write("src/a.rs", &small);
        let p = ws.read(read_op(&["src/a.rs", "src/b.rs"]), OutputSurface::Mcp);
        assert_eq!(p.exit_code, 0, "{}", p.stderr_output);
        if !p.emitted_output.contains("[compacted to :outline") && p.emitted_output.contains("next: src/b.rs:L") {
            found = Some(p.emitted_output);
            break;
        }
    }
    let out = &found.expect("no a.rs size produced a line-trimmed b.rs");
    assert!(out.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", out.len());
    let (next_start, next_end) = parse_next_cursor(out, "src/b.rs").unwrap_or_else(|| panic!("no b.rs cursor:\n{out}"));
    let b_section = &out[out.find("// file: src/b.rs").expect("b.rs header")..];
    let shown_last = last_tag_line(b_section).expect("some b.rs statement shown");
    let disk: Vec<&str> = big.lines().collect();
    assert_eq!(next_end, disk.len(), "cursor end must be the real last disk line");
    assert!(next_start > shown_last, "cursor L{next_start} re-points at shown disk line {shown_last}:\n{out}");
    // Zero lost lines: every disk line between the last shown statement and the cursor is non-code.
    for l in shown_last + 1..next_start {
        let t = disk[l - 1].trim();
        assert!(!t.starts_with("let mut v"), "cursor skipped tagged statement at disk L{l}: {t:?}\n{out}");
        assert!(t.is_empty() || t.starts_with("if ") || t == "seed" || t.starts_with('}') || t.starts_with("return") || t.starts_with("///") || t.starts_with("pub fn") || t.ends_with(',') || t.starts_with(')'),
            "cursor skipped real code at disk L{l}: {t:?}\n{out}");
    }
    assert!(next_start <= shown_last + 11, "cursor L{next_start} skipped beyond last shown L{shown_last}");
    // Exact: the last emitted line before the footer IS disk line `next_start - 1` (zero lost / duplicated).
    let before_footer = b_section.lines().take_while(|l| !l.contains("capped at inline limit")).last().expect("line before footer");
    assert_eq!(before_footer.trim(), disk[next_start - 2].trim(), "cursor L{next_start} is not the line right after the last shown line:\n{out}");
    // Re-reading the cursor recovers the very next statement.
    let rr = ws.read(read_op(&[&format!("src/b.rs:L{next_start}-L{next_end}")]), OutputSurface::Cli);
    let first_tag = (next_start..=next_end).find(|&l| disk[l - 1].contains(&format!("v{l}:"))).expect("tag after cursor");
    assert!(rr.emitted_output.contains(&format!("v{first_tag}")), "re-read lost v{first_tag}:\n{}", rr.emitted_output);
}

fn big_router(fns: usize) -> String {
    let mut s = String::from("pub struct BigRouter;\nimpl BigRouter {\n");
    for i in 0..fns {
        s.push_str(&format!(
            "    pub fn route_handler_{i}(req: &str, tenant: &str) -> String {{\n        let norm_req = req.trim();\n        let norm_tenant = tenant.trim();\n        if norm_req.is_empty() {{ return format!(\"empty:{i}\"); }}\n        let mut out = String::with_capacity(norm_req.len() + norm_tenant.len() + 16);\n        out.push_str(norm_tenant);\n        out.push_str(norm_req);\n        out\n    }}\n"
        ));
    }
    s.push_str("}\n");
    s
}

#[test]
fn s22_single_file_explicit_selector_caps_on_mcp_and_stays_exempt_on_cli() {
    let ws = TempWs::new("explicit");
    ws.write("src/big.rs", &big_router(40));
    ws.write("src/small.rs", "pub fn tiny() -> i32 {\n    7\n}\n");
    // Step 26: single-file explicit `:L1-L260` and `:Symbol` slices on MCP obey the 8,800 B cap
    // with authentic continuation cursors, while CLI retains its explicit-selector exemption.
    let single = ws.read(read_op(&["src/big.rs:L1-L260"]), OutputSurface::Mcp);
    assert_eq!(single.exit_code, 0);
    assert!(single.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "mcp slice spilled: {}B", single.emitted_output.len());
    assert!(single.emitted_output.contains("next: src/big.rs:L"), "{}", single.emitted_output);
    let sym = ws.read(read_op(&["src/big.rs:BigRouter"]), OutputSurface::Mcp);
    assert!(sym.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "mcp sym spilled: {}B", sym.emitted_output.len());
    assert!(sym.emitted_output.contains("pub struct BigRouter;"), "{}", sym.emitted_output);
    // Step 28_01: default agent/non-TTY CLI caps explicit slices at <= 9,600 B with next: cursor,
    // while explicit --full preserves full uncapped output.
    let cli_single = ws.read(read_op(&["src/big.rs:L1-L260"]), OutputSurface::Cli);
    assert!(cli_single.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET, "agent CLI slice spilled: {}B", cli_single.emitted_output.len());
    assert!(cli_single.emitted_output.contains("next: src/big.rs:L"), "{}", cli_single.emitted_output);
    let mut cli_single_full_op = read_op(&["src/big.rs:L1-L260"]);
    cli_single_full_op.full = true;
    let cli_single_full = ws.read(cli_single_full_op, OutputSurface::Cli);
    assert!(cli_single_full.emitted_output.len() > DEFAULT_MCP_MULTI_BYTE_BUDGET, "cli --full slice capped: {}B", cli_single_full.emitted_output.len());
    assert!(!cli_single_full.emitted_output.contains("capped at inline limit"), "{}", cli_single_full.emitted_output);
    assert!(cli_single_full.emitted_output.contains("route_handler_28("), "lost tail of CLI --full explicit slice");
    let cli_sym = ws.read(read_op(&["src/big.rs:BigRouter"]), OutputSurface::Cli);
    assert!(cli_sym.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET, "agent CLI sym spilled: {}B", cli_sym.emitted_output.len());
    let mut cli_sym_full_op = read_op(&["src/big.rs:BigRouter"]);
    cli_sym_full_op.full = true;
    let cli_sym_full = ws.read(cli_sym_full_op, OutputSurface::Cli);
    assert!(!cli_sym_full.emitted_output.contains("capped at inline limit"), "{}", cli_sym_full.emitted_output);
    // Negative gate: 2-file explicit batch stays <= 8,800 B.
    let multi = ws.read(read_op(&["src/big.rs:L1-L260", "src/small.rs:L1-L3"]), OutputSurface::Mcp);
    assert!(multi.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "multi len={}", multi.emitted_output.len());
    // Negative gate: same-file NON-adjacent multi-slice batch (agy >10KB multi-slice risk) stays capped.
    // (Adjacent ranges coalesce into one explicit slice, which is exactly a single `:L1-L362` read.)
    let pair = ws.read(read_op(&["src/big.rs:L1-L150", "src/big.rs:L170-L362"]), OutputSurface::Mcp);
    assert!(pair.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "pair len={}", pair.emitted_output.len());
    // Negative gate: single-file MCP `full:true` stays capped.
    let mut full = read_op(&["src/big.rs"]);
    full.full = true;
    let f = ws.read(full, OutputSurface::Mcp);
    assert!(f.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "full len={}", f.emitted_output.len());
}

fn meta_kinds(out: &str) -> (bool, bool, bool) {
    let has = |p: &str| out.lines().any(|l| l.starts_with(p));
    (has("// git"), has("// also-in"), has("// uses:") || has("// used-by:"))
}

const SHED_FILLERS: usize = 40;

fn billing_src(pad: usize, rev: usize) -> String {
    let mut s = format!("pub fn compute_total(sub: i64, rate: i64) -> i64 {{\n    sub * rate / 100 + {rev}\n}}\n");
    s.push_str(&format!("pub const BILLING_NOTE: &str = \"{}\";\n", "n".repeat(pad)));
    for i in 0..SHED_FILLERS {
        s.push_str(&format!(
            "pub fn fill_{i}(amount: i64, discount: i64) -> i64 {{\n    let adjusted_amount_value = amount.saturating_sub(discount) + {i};\n    adjusted_amount_value.saturating_mul(2)\n}}\n"
        ));
    }
    s
}

#[test]
fn s22_metadata_shed_git_then_also_in_then_uses_before_code() {
    clear_git_meta_cache();
    let ws = TempWs::new("shed");
    ws.init_git();
    let orders = "use crate::billing::compute_total;\n\npub fn order_total(sub: i64) -> i64 {\n    compute_total(sub, 20)\n}\n";
    ws.write("src/orders.rs", orders);
    ws.write("src/legacy.rs", "pub fn compute_total(sub: i64, rate: i64) -> i64 {\n    sub * rate\n}\n");
    ws.write("src/billing.rs", &billing_src(0, 0));
    ws.commit_all("billing v0");
    ws.write("src/orders.rs", &orders.replace("20)", "21)"));
    ws.commit_all("orders v1");
    let mut chosen = None;
    for pad in (0..6000).step_by(8) {
        ws.write("src/billing.rs", &billing_src(pad, 1));
        clear_git_meta_cache();
        let mut uncapped = read_op(&["src/billing.rs", "src/orders.rs"]);
        uncapped.max_tokens = Some(1_000_000);
        let u = ws.read(uncapped, OutputSurface::Mcp);
        let meta_bytes: usize = u.emitted_output.lines()
            .filter(|l| l.starts_with("// git") || l.starts_with("//   ") || l.starts_with("// also-in") || l.starts_with("// uses:") || l.starts_with("// used-by:"))
            .map(|l| l.len() + 1).sum();
        let len = u.emitted_output.len();
        if len > DEFAULT_MCP_MULTI_BYTE_BUDGET + 20 {
            assert!(len < DEFAULT_MCP_MULTI_BYTE_BUDGET + meta_bytes.saturating_sub(20), "overflow {len} vs meta {meta_bytes}");
            chosen = Some((pad, u.emitted_output.clone()));
            break;
        }
    }
    let (pad, uncapped) = chosen.expect("fixture never overflowed 8,800 B");
    let (g, a, u) = meta_kinds(&uncapped);
    assert!(g && (a || u), "fixture must carry git + relation metadata:\n{uncapped}");
    clear_git_meta_cache();
    let capped = ws.read(read_op(&["src/billing.rs", "src/orders.rs"]), OutputSurface::Mcp).emitted_output;
    assert!(capped.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", capped.len());
    assert!(!capped.contains("capped at inline limit") && !capped.contains("[compacted to :outline"),
        "code truncated before metadata was shed (pad={pad}):\n{capped}");
    assert!(capped.contains(&format!("fill_{}(", SHED_FILLERS - 1)) && capped.contains("order_total("), "lost code");
    let (cg, ca, cu) = meta_kinds(&capped);
    assert!(!cg, "`// git:` must be shed first:\n{capped}");
    assert!(!ca || cu || !u, "`// also-in` survived while `// uses:` was shed (wrong order):\n{capped}");
    // Hard overflow (metadata alone cannot fit): code trims cleanly inside 8,800 B.
    ws.write("src/billing.rs", &billing_src(pad + 3000, 1));
    let hard = ws.read(read_op(&["src/billing.rs", "src/orders.rs"]), OutputSurface::Mcp).emitted_output;
    assert!(hard.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "hard len={}", hard.len());
    assert!(!meta_kinds(&hard).0, "git must be shed before code is trimmed:\n{hard}");
}

#[test]
fn s22_rule6_read_git_only_on_churn_ge_2_or_dirty_search_always() {
    clear_git_meta_cache();
    let ws = TempWs::new("git6");
    ws.init_git();
    ws.write("src/quiet.rs", "pub fn quiet_rate(sub: i64) -> i64 {\n    sub * 7\n}\n");
    ws.write("src/dirty.rs", "pub fn dirty_rate(sub: i64) -> i64 {\n    sub * 8\n}\n");
    ws.write("src/hot.rs", "pub fn hot_rate(sub: i64) -> i64 {\n    sub * 9\n}\n");
    ws.write("src/tax.rs", "pub fn helper() -> i32 { 1 }\n\npub fn compute_vat(sub: i32) -> i32 {\n    sub * 15 / 100\n}\n");
    ws.commit_all("init");
    ws.write("src/hot.rs", "pub fn hot_rate(sub: i64) -> i64 {\n    sub * 10\n}\n");
    for v in 16..18 {
        ws.write("src/tax.rs", &format!("pub fn helper() -> i32 {{ 1 }}\n\npub fn compute_vat(sub: i32) -> i32 {{\n    sub * {v} / 100\n}}\n"));
        ws.commit_all(&format!("vat {v}"));
    }
    ws.write("src/dirty.rs", "pub fn dirty_rate(sub: i64) -> i64 {\n    sub * 80\n}\n");

    // (a) 1-commit clean file: both read and search omit stale `// git:` noise (Step 31 F05).
    let q = ws.read(read_op(&["src/quiet.rs"]), OutputSurface::Cli).emitted_output;
    assert!(!q.contains("// git"), "1-commit clean read leaked git noise:\n{q}");
    let qs = ws.search(search_op("quiet_rate", &["src/quiet.rs"]), OutputSurface::Cli).emitted_output;
    assert!(!qs.contains("// git:"), "1-commit clean search leaked stale `// git:`:\n{qs}");
    // (b) 1-commit dirty file: both read and search emit `// git:`.
    let d = ws.read(read_op(&["src/dirty.rs"]), OutputSurface::Cli).emitted_output;
    assert!(d.contains("// git: dirty") || d.contains("// git:"), "dirty read must emit git:\n{d}");
    let ds = ws.search(search_op("dirty_rate", &["src/dirty.rs"]), OutputSurface::Cli).emitted_output;
    assert!(ds.contains("// git:"), "dirty search must emit git:\n{ds}");
    // (c) 2-commit file: both read and search emit `// git:`.
    let h = ws.read(read_op(&["src/hot.rs"]), OutputSurface::Cli).emitted_output;
    assert!(h.contains("// git:"), "2-commit read must emit git:\n{h}");
    let hs = ws.search(search_op("hot_rate", &["src/hot.rs"]), OutputSurface::Cli).emitted_output;
    assert!(hs.contains("// git:"), "2-commit search must emit git:\n{hs}");
    // (d) >= 3-commit focused symbol expands history.
    let t = ws.read(read_op(&["src/tax.rs:compute_vat"]), OutputSurface::Cli).emitted_output;
    assert!(t.contains("// git (L3-L5, churn: 3/30d):") && t.contains("//   3. "), "expanded history missing:\n{t}");
    // 1-commit clean explicit line slice: also no git noise.
    let ql = ws.read(read_op(&["src/quiet.rs:L1-L2"]), OutputSurface::Cli).emitted_output;
    assert!(!ql.contains("// git"), "{ql}");
    // (e) non-git workspace: zero git lines, zero errors.
    let ng = TempWs::new("nogit6");
    ng.write("src/plain.rs", "pub fn ping() -> i32 { 7 }\n");
    let n = ng.read(read_op(&["src/plain.rs"]), OutputSurface::Cli);
    assert!(n.stderr_output.is_empty() && !n.emitted_output.contains("// git"), "{}", n.emitted_output);
    let ns = ng.search(search_op("ping", &["src/plain.rs"]), OutputSurface::Cli);
    assert!(!ns.emitted_output.contains("// git"), "{}", ns.emitted_output);
}

fn body_after_header(out: &str) -> &str {
    let mut off = 0usize;
    for line in out.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("// file:") || t.starts_with("// git") || t.starts_with("//   ") || t.starts_with("// uses:")
            || t.starts_with("// used-by:") || t.starts_with("// also-in") || t.starts_with("// idioms:")
        {
            off += line.len();
        } else {
            break;
        }
    }
    &out[off..]
}

#[test]
fn s22_cl100k_emit_gate_boundaries_084_085_086_105_115() {
    // Real cl100k_base counts: " alpha" is 1 token per repetition after the first.
    let native = " alpha".repeat(100);
    let n = count_cl100k_exact(&native);
    assert_eq!(n, 100, "precondition: native = 100 cl100k tokens");
    for (k, emit, ceiling) in [(84usize, true, true), (85, true, true), (86, false, true), (105, false, true), (110, false, true), (115, false, false)] {
        let ir = " alpha".repeat(k);
        assert_eq!(count_cl100k_exact(&ir), k);
        assert_eq!(ir_emit_gate_with(&native, &ir, count_cl100k_exact), emit, "emit gate at {k}/100");
        assert_eq!(ir_quality_guard_with(&native, &ir, count_cl100k_exact), ceiling, "1.10x ceiling at {k}/100");
    }
}

#[test]
fn s22_header_honest_when_no_block_compresses_and_ir_never_above_085() {
    let ws = TempWs::new("hdr");
    // Already-terse native Rust: IR cannot reach 0.85x of these tokens.
    ws.write("src/terse.rs", "use std::fs;\nuse std::io;\n\npub fn a() -> i32 { 1 }\npub fn b() -> i32 { 2 }\n");
    let p = ws.read(read_op(&["src/terse.rs"]), OutputSurface::Cli);
    assert!(!p.emitted_output.contains(IR_READ_ONLY_TAG.trim()), "ir_blocks==0 but header claims IR:\n{}", p.emitted_output);
    assert!(p.emitted_output.contains("pub fn a() -> i32 { 1 }"), "must be verbatim native:\n{}", p.emitted_output);
    // Verbose, compressible module: whenever IR is emitted it must honestly be <= 0.85x incl. tag.
    let mut verbose = String::new();
    for i in 0..12 {
        verbose.push_str(&format!(
            "pub fn process_{i}(\n    items: &mut Vec<String>,\n    limit: usize,\n) -> Result<usize, String> {{\n    let mut count: usize = 0;\n    for item in items.iter_mut() {{\n        if count >= limit {{\n            return Err(String::from(\"limit\"));\n        }}\n        item.push_str(\"_{i}\");\n        count += 1;\n    }}\n    return Ok(count);\n}}\n\n"
        ));
    }
    ws.write("src/verbose.rs", &verbose);
    let v = ws.read(read_op(&["src/verbose.rs"]), OutputSurface::Cli).emitted_output;
    if v.contains(IR_READ_ONLY_TAG.trim()) {
        let body = body_after_header(&v);
        let ir_cost = count_cl100k_exact(body) + count_cl100k_exact(IR_READ_ONLY_TAG);
        let native_cost = count_cl100k_exact(&verbose);
        assert!(ir_cost * 100 <= native_cost * 85, "IR emitted at {ir_cost}/{native_cost} > 0.85x:\n{v}");
    } else {
        assert!(v.contains("pub fn process_0(\n"), "fallback must be verbatim native:\n{v}");
    }
}

#[test]
fn s22_cpp_const_auto_ref_survives_read_ir() {
    let ws = TempWs::new("cpp");
    let mut cpp = String::from("#include <vector>\n#include <string>\n\n");
    for i in 0..6 {
        cpp.push_str(&format!(
            "int sum_{i}(const std::vector<int>& items) {{\n    int total = 0;\n    for (const auto& item : items) {{\n        total += item * {i};\n    }}\n    const auto& first = items.front();\n    return total + first;\n}}\n\n"
        ));
    }
    ws.write("src/sum.cpp", &cpp);
    let out = ws.read(read_op(&["src/sum.cpp"]), OutputSurface::Cli).emitted_output;
    let loops = out.matches("const auto&").count();
    assert!(loops >= 12, "edit-critical `const auto&` lost in read (found {loops}/12):\n{out}");
}

#[test]
fn s22_zero_aice_files_on_disk_after_reads() {
    let ws = TempWs::new("noaice");
    ws.write("src/m.rs", &rust_module_exact_lines(200));
    let _ = ws.read(read_op(&["src/m.rs"]), OutputSurface::Mcp);
    let mut stack = vec![ws.0.clone()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { stack.push(p); } else { assert!(p.extension().is_none_or(|x| x != "aice"), "{p:?}"); }
        }
    }
}


#[test]
fn s22_outline_preserves_multiline_signatures_and_anchors_across_rust_py_go_cpp() {
    let ws = TempWs::new("ml_sig");
    ws.write(
        "src/store.rs",
        "pub fn evict_entries(\n    store: &mut Vec<String>,\n    limit: usize,\n) -> Result<usize, String> {\n    Ok(limit)\n}\n",
    );
    ws.write(
        "src/cache.py",
        "def evict_to_fit(\n    self,\n    needed: int,\n    strict: bool = False,\n) -> list[str]:\n    return []\n",
    );
    ws.write(
        "src/proc.go",
        "package main\n\nfunc ProcessBatch(\n\titems []string,\n\tsep string,\n) (string, error) {\n\treturn sep, nil\n}\n",
    );
    ws.write(
        "src/grid.cpp",
        "int sum_grid(\n    const std::vector<int>& items,\n    int* out\n) {\n    return 0;\n}\n",
    );
    for (file, needle) in [
        ("src/store.rs:outline", "(&mut Vec<String>, limit: usize) -> Result<usize, String>"),
        ("src/cache.py:outline", "(self, needed: int, strict: bool = False) -> list[str]"),
        ("src/proc.go:outline", "(items []string, sep string) (string, error)"),
        ("src/grid.cpp:outline", "(const std::vector<int>& items, int* out)"),
    ] {
        let out = ws.read(read_op(&[file]), OutputSurface::Cli).emitted_output;
        let expect = if file.contains("store.rs") { "store: &mut Vec<String>, limit: usize) -> Result<usize, String>" } else { needle };
        assert!(out.contains(expect), "{file} lost multi-line signature ({expect}):\n{out}");
        assert!(out.contains("# [L"), "{file} lost line anchor:\n{out}");
    }
}

// ───────────────────── Audit B2, B3, NB4 regressions ────────────────────

#[test]
fn b2_bare_single_file_mcp_over_8800_is_capped() {
    let ws = TempWs::new("b2_bare_mcp");
    let mut ts = String::new();
    for i in 0..295 {
        ts.push_str(&format!("export const ENTRY_{i}: string = \"payload_value_for_entry_{i:03}\";\n"));
    }
    assert!(ts.len() > DEFAULT_MCP_MULTI_BYTE_BUDGET, "ts len={}", ts.len());
    ws.write("src/f295.ts", &ts);
    let r_ts = ws.read(read_op(&["src/f295.ts"]), OutputSurface::Mcp);
    assert_eq!(r_ts.exit_code, 0);
    assert!(
        r_ts.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "bare single-file TS MCP read bypassed 8800B cap: {}B",
        r_ts.emitted_output.len()
    );

    let mut log = String::new();
    for i in 0..400 {
        log.push_str(&format!("2026-12-18T00:00:{:02}Z INFO worker={} status=ok detail=line_{i}\n", i % 60, i % 8));
    }
    assert!(log.len() > 12_000);
    ws.write("logs/big.txt", &log);
    let r_txt = ws.read(read_op(&["logs/big.txt"]), OutputSurface::Mcp);
    assert_eq!(r_txt.exit_code, 0);
    assert!(
        r_txt.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "bare single-file PlainText MCP read bypassed 8800B cap: {}B",
        r_txt.emitted_output.len()
    );
}

#[test]
fn b3_untracked_staged_new_and_bracket_route_git_parity() {
    clear_git_meta_cache();
    let ws = TempWs::new("b3_git");
    ws.init_git();
    ws.write("routes/[id]/page.ts", "export function loadPage(id: string) { return id; }\n");
    ws.write("routes/i/page.ts", "export function loadI() { return 'i'; }\n");
    ws.commit_all("init routes");

    ws.write("routes/i/page.ts", "export function loadI() { return 'modified'; }\n");
    ws.write("src/untracked.rs", "pub fn brand_new() -> i32 { 1 }\n");
    ws.write("src/staged_new.rs", "pub fn staged_only() -> i32 { 2 }\n");
    ws.git(&["add", "src/staged_new.rs"]);
    clear_git_meta_cache();

    let r_bracket = ws.read(read_op(&["routes/[id]/page.ts"]), OutputSurface::Cli).emitted_output;
    assert!(!r_bracket.contains("// git"), "clean [id] route falsely marked dirty:\n{r_bracket}");

    let r_untracked = ws.read(read_op(&["src/untracked.rs"]), OutputSurface::Cli).emitted_output;
    assert!(r_untracked.contains("// git: dirty"), "untracked file omitted // git: dirty:\n{r_untracked}");

    let r_staged = ws.read(read_op(&["src/staged_new.rs"]), OutputSurface::Cli).emitted_output;
    assert!(r_staged.contains("// git: dirty"), "staged-new file omitted // git: dirty:\n{r_staged}");
}

#[test]
fn nb4_compacted_outline_strips_ir_tag_and_native_alt_strips_idioms_line() {
    let ws = TempWs::new("nb4_hdr");
    let big_ir = line_tagged_rust(9);
    ws.write("src/a.rs", &big_ir);
    ws.write("src/b.rs", &big_ir);
    let p = ws.read(read_op(&["src/a.rs", "src/b.rs"]), OutputSurface::Mcp).emitted_output;
    assert!(p.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", p.len());
    let mut saw_compacted = false;
    for section in p.split("// file: ").skip(1) {
        if section.contains("// [compacted to :outline") {
            saw_compacted = true;
            let first = section.lines().next().unwrap_or("");
            assert!(!first.contains("[ir:read-only]"), "compacted outline kept [ir:read-only]: {first}");
        }
    }
    assert!(saw_compacted, "expected at least one IR file compacted to outline:\n{p}");
}
