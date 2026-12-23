//! Step 26 adversarial real-data tests: unconditional 8,800 B zero-spill MCP cap across
//! explicit `:Lstart-Lend` / `:Symbol` slices, directory discovery (`files_only`),
//! removal of misleading `[aice-tip]` single-file footer, MCP-accurate discovery hints,
//! and audited large-file / search paths (while preserving CLI explicit-slice exemption).
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_read::budget::{DEFAULT_CLI_AGENT_BYTE_BUDGET, DEFAULT_MCP_MULTI_BYTE_BUDGET};
use aice_batch_read::discovery::format_find_pack;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s26_{tag}_{}_{id}", std::process::id()));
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

    fn init_git_with_history(&self, rel: &str) {
        let run = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&self.0).args(args).output().expect("git");
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "s26dev"]);
        run(&["config", "user.email", "s26@example.com"]);
        run(&["config", "commit.gpgsign", "false"]);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", &format!("seed {rel}")]);
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let req = PipelineRequest::new(op.clone(), self.0.clone(), surface);
        let gov = authorize(req).expect("authorize read");
        execute_batch_read_with_session(gov.state(), &op, None).expect("exec read")
    }

    fn search(&self, pattern: &str, surface: OutputSurface) -> BatchReadPack {
        let op = SearchOp {
            pattern: pattern.to_string(),
            targets: Vec::new(),
            target_paths: Vec::new(),
            context_lines: None,
            line_numbers: true,
            symbol: None,
            files_with_matches: false,
            full: false,
            max_tokens: None,
            json: false,
            stats: false,
        };
        let req = PipelineRequest::new(op.clone(), self.0.clone(), surface);
        let gov = authorize(req).expect("authorize search");
        execute_search_with_session(gov.state(), &op, None).expect("exec search")
    }

    fn find_cli(&self, max_tokens: Option<usize>) -> BatchReadPack {
        let op = FindOp {
            pattern: None,
            targets: Vec::new(),
            target_paths: Vec::new(),
            depth: None,
            dirs_only: false,
            search: None,
            full: false,
            max_tokens,
            json: false,
        };
        let req = PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli);
        let gov = authorize(req).expect("authorize find");
        let opts = FindWalkOpts {
            walk_project_root_if_untargeted: true,
            include_binary: false,
            measure_lines: true,
            ..FindWalkOpts::default()
        };
        let walk = walk_governed_with_opts(gov.state(), &opts).expect("walk");
        format_find_pack(gov.state(), walk, &op)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: &[&str]) -> ReadOp {
    ReadOp {
        targets: targets.iter().map(|s| (*s).to_string()).collect(),
        target_paths: Vec::new(),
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

/// Dense ~45-line Markdown RFC (>= 15 KB) with multi-byte UTF-8 punctuation.
fn dense_markdown_rfc() -> String {
    let mut lines = Vec::with_capacity(45);
    lines.push("# RFC-2601: Settlement & Idempotency Contract".to_string());
    for i in 2..=45 {
        lines.push(format!(
            "REQ-{i:02} §{i} — Settlement batch window {i} MUST verify idempotency key uniqueness across shard boundaries before committing debit/credit ledger entries; duplicate submissions within the replay horizon MUST return the original canonical receipt digest without mutating account balances, fee accumulators, or sequence watermarks, and partial failures MUST roll back atomically inside the active transaction scope."
        ));
    }
    let out = format!("{}\n", lines.join("\n"));
    assert!(out.len() >= 15_000, "fixture too small: {}B", out.len());
    assert_eq!(out.lines().count(), 45);
    out
}

/// ~10.7 KB Rust module (<= 300 lines) with one large function symbol > 8,800 B.
fn ledger_rs_10k() -> String {
    let mut s = String::from("pub fn giant_reconcile(debit: i64, credit: i64, fee_bps: i64) -> i64 {\n    let mut acc = credit.saturating_sub(debit);\n");
    for i in 0..70 {
        s.push_str(&format!(
            "    let bucket_{i:02}_fee = acc.abs().saturating_mul(fee_bps.max(0) + {i}) / 10_000;\n\
             \x20   acc = acc.saturating_sub(bucket_{i:02}_fee).saturating_add({i} * 3 + 1);\n"
        ));
    }
    s.push_str("    acc\n}\n");
    assert!(s.len() >= 10_500 && s.len() <= 13_000, "rust fixture size={}B", s.len());
    assert!(s.lines().count() <= 300, "rust fixture lines={}", s.lines().count());
    s
}

fn parse_next_cursor(out: &str, rel_path: &str) -> (usize, usize) {
    let needle = format!("next: {rel_path}:L");
    let pos = out.rfind(&needle).unwrap_or_else(|| panic!("missing `{needle}` in:\n{out}"));
    let rest = &out[pos + needle.len()..];
    let (a, b_raw) = rest.split_once("-L").expect("range -L");
    let b: String = b_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    (a.parse().expect("next start"), b.parse().expect("next end"))
}

#[test]
fn s26_mcp_explicit_md_range_caps_at_8800_with_authentic_cursor_and_no_tip() {
    let ws = TempWs::new("md_range");
    let md = dense_markdown_rfc();
    ws.write("docs/rfc.md", &md);
    let disk: Vec<&str> = md.lines().collect();

    let mcp = ws.read(read_op(&["docs/rfc.md:L1-L45"]), OutputSurface::Mcp);
    assert_eq!(mcp.exit_code, 0);
    assert!(
        mcp.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP dense Markdown explicit slice spilled: {}B > {DEFAULT_MCP_MULTI_BYTE_BUDGET}B",
        mcp.emitted_output.len()
    );
    assert!(
        !mcp.emitted_output.contains("[aice-tip]")
            && !mcp.emitted_output.contains("split 5+ targets"),
        "misleading single-file tip leaked into MCP output:\n{}",
        mcp.emitted_output
    );
    let (next_start, next_end) = parse_next_cursor(&mcp.emitted_output, "docs/rfc.md");
    assert!(
        next_end >= next_start && next_end <= 45 && mcp.emitted_output.contains("-L45]"),
        "cursor chunks must stay within L{next_start}..L45 and cover slice end: next_end={next_end}\n{}",
        mcp.emitted_output
    );
    assert!((2..=45).contains(&next_start), "invalid next_start={next_start}");
    let last_kept_marker = format!("REQ-{:02}", next_start - 1);
    let next_marker = format!("REQ-{next_start:02}");
    if next_start > 2 {
        assert!(
            mcp.emitted_output.contains(&last_kept_marker),
            "cursor skipped unread line {last_kept_marker}:\n{}",
            mcp.emitted_output
        );
    }
    assert!(
        !mcp.emitted_output.contains(&next_marker),
        "cursor rewound past already-emitted {next_marker}"
    );
    // Re-read starting from cursor must deliver authentic disk line verbatim.
    let cont = ws.read(
        read_op(&[&format!("docs/rfc.md:L{next_start}-L{next_end}")]),
        OutputSurface::Mcp,
    );
    assert!(cont.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    assert!(cont.emitted_output.contains(disk[next_start - 1]));

    // Step 28_01: default agent/non-TTY CLI caps at <= 9,600 B with next: cursor; --full stays uncapped.
    let cli_capped = ws.read(read_op(&["docs/rfc.md:L1-L45"]), OutputSurface::Cli);
    assert!(
        cli_capped.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET,
        "agent CLI explicit slice spilled: {}B",
        cli_capped.emitted_output.len()
    );
    assert!(cli_capped.emitted_output.contains("next: docs/rfc.md:L"));
    let mut cli_full_op = read_op(&["docs/rfc.md:L1-L45"]);
    cli_full_op.full = true;
    let cli = ws.read(cli_full_op, OutputSurface::Cli);
    assert!(
        cli.emitted_output.len() > DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "CLI --full explicit slice exemption broken: {}B",
        cli.emitted_output.len()
    );
    assert!(!cli.emitted_output.contains("capped at inline limit"));
}

#[test]
fn s26_mcp_explicit_rust_range_and_symbol_cap_at_8800_and_cli_stays_exempt() {
    let ws = TempWs::new("rust_slice");
    let src = ledger_rs_10k();
    let total_lines = src.lines().count();
    ws.write("src/ledger.rs", &src);
    ws.write(
        "src/caller.rs",
        "use crate::ledger::giant_reconcile;\npub fn run() -> i64 { giant_reconcile(1, 2, 3) }\n",
    );
    ws.init_git_with_history("src/ledger.rs");

    let range_spec = format!("src/ledger.rs:L1-L{total_lines}");
    let mcp_range = ws.read(read_op(&[&range_spec]), OutputSurface::Mcp);
    assert_eq!(mcp_range.exit_code, 0);
    assert!(
        mcp_range.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP explicit Rust line-range spilled: {}B",
        mcp_range.emitted_output.len()
    );
    assert!(
        !mcp_range.emitted_output.contains("[aice-tip]")
            && !mcp_range.emitted_output.contains("split 5+ targets"),
        "misleading single-file tip leaked:\n{}",
        mcp_range.emitted_output
    );
    let (ns, ne) = parse_next_cursor(&mcp_range.emitted_output, "src/ledger.rs");
    assert_eq!(ne, total_lines);
    assert!(ns >= 1 && ns <= total_lines);

    let mcp_sym = ws.read(read_op(&["src/ledger.rs:giant_reconcile"]), OutputSurface::Mcp);
    assert_eq!(mcp_sym.exit_code, 0);
    assert!(
        mcp_sym.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP explicit Rust :Symbol spilled: {}B",
        mcp_sym.emitted_output.len()
    );
    assert!(
        !mcp_sym.emitted_output.contains("[aice-tip]")
            && !mcp_sym.emitted_output.contains("split 5+ targets"),
        "misleading single-file tip leaked on :Symbol:\n{}",
        mcp_sym.emitted_output
    );
    let (ss, se) = parse_next_cursor(&mcp_sym.emitted_output, "src/ledger.rs");
    assert!(ss >= 1 && ss <= se && se <= total_lines);
    // Re-read from symbol cursor must never hit an invalid or empty slice.
    let cont = ws.read(read_op(&[&format!("src/ledger.rs:L{ss}-L{se}")]), OutputSurface::Mcp);
    assert_eq!(cont.exit_code, 0);
    assert!(cont.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);

    // Step 28_01: agent/non-TTY CLI caps at <= 9,600 B while explicit --full stays uncapped.
    let cli_range_cap = ws.read(read_op(&[&range_spec]), OutputSurface::Cli);
    assert!(cli_range_cap.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET);
    let mut cli_range_full = read_op(&[&range_spec]);
    cli_range_full.full = true;
    assert!(ws.read(cli_range_full, OutputSurface::Cli).emitted_output.len() > DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let cli_sym_cap = ws.read(read_op(&["src/ledger.rs:giant_reconcile"]), OutputSurface::Cli);
    assert!(cli_sym_cap.emitted_output.len() <= DEFAULT_CLI_AGENT_BYTE_BUDGET);
    let mut cli_sym_full = read_op(&["src/ledger.rs:giant_reconcile"]);
    cli_sym_full.full = true;
    assert!(ws.read(cli_sym_full, OutputSurface::Cli).emitted_output.len() > DEFAULT_MCP_MULTI_BYTE_BUDGET);
}

#[test]
fn s26_mcp_files_only_discovery_caps_at_8800_with_mcp_hint() {
    let ws = TempWs::new("discovery_cap");
    // Generate a realistic tree whose bare listing exceeds 14 KB.
    let mut raw_len = 0usize;
    for d in 0..16 {
        for f in 0..22 {
            let rel = format!("services/domain_module_{d:02}/component_handler_impl_{f:02}.rs");
            raw_len += rel.len() + 1;
            ws.write(&rel, "pub fn handle() -> usize { 1 }\n");
        }
    }
    assert!(raw_len >= 14_000, "tree listing too small: {raw_len}B");

    let mut op = read_op(&["."]);
    op.files_only = true;
    let mcp = ws.read(op, OutputSurface::Mcp);
    assert_eq!(mcp.exit_code, 0);
    assert!(
        mcp.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP files_only discovery spilled: {}B > {DEFAULT_MCP_MULTI_BYTE_BUDGET}B",
        mcp.emitted_output.len()
    );
    assert!(
        mcp.emitted_output.contains("more entries"),
        "missing truncation notice:\n{}",
        mcp.emitted_output
    );
    assert!(
        !mcp.emitted_output.contains("use aice find"),
        "CLI hint leaked into MCP discovery output:\n{}",
        mcp.emitted_output
    );
    assert!(
        mcp.emitted_output.contains("path:") || mcp.emitted_output.contains("glob:"),
        "missing MCP continuation hint:\n{}",
        mcp.emitted_output
    );

    // CLI find overflow hint preserves CLI wording when token-capped.
    let cli = ws.find_cli(Some(1_000));
    assert_eq!(cli.exit_code, 0);
    assert!(
        cli.emitted_output.contains("use aice find <subdir>"),
        "CLI find hint broken:\n{}",
        cli.emitted_output
    );
}

#[test]
fn s26_mcp_search_and_large_file_paths_stay_within_8800_bytes() {
    let ws = TempWs::new("audited_paths");
    // 1. Search with many large matching hits stays <= 8,800 B on MCP.
    for i in 0..30 {
        let mut content = format!("pub fn settle_invoice_{i}() -> i64 {{\n");
        for j in 0..10 {
            content.push_str(&format!(
                "    let target_token_{j} = \"settlement_contract_verification_payload_{i}_{j}\";\n"
            ));
        }
        content.push_str("    42\n}\n");
        ws.write(&format!("src/mod_{i:02}.rs"), &content);
    }
    let srch = ws.search("settlement_contract_verification_payload", OutputSurface::Mcp);
    assert_eq!(srch.exit_code, 0);
    assert!(
        srch.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP search spilled: {}B",
        srch.emitted_output.len()
    );

    // 2. Oversized (> 2 MiB) text file read via :L1-L300, /regex/, and :outline stays <= 8,800 B on MCP.
    let mut big = String::with_capacity(2_200_000);
    for i in 1..=12_000 {
        big.push_str(&format!(
            "line {i:05}: settlement_big_marker record payload padding to force oversized streaming path in batch read engine for verification\n"
        ));
    }
    // Wait: make sure > DEFAULT_MAX_TEXT_FILE_BYTES (2_097_152 B).
    while big.len() <= 2_150_000 {
        let n = big.lines().count() + 1;
        big.push_str(&format!(
            "line {n:05}: settlement_big_marker extra record payload padding to exceed two mebibytes cleanly\n"
        ));
    }
    ws.write("logs/huge.log", &big);

    for sel in ["logs/huge.log:L1-L300", "logs/huge.log:/settlement_big_marker/", "logs/huge.log:outline"] {
        let pack = ws.read(read_op(&[sel]), OutputSurface::Mcp);
        assert_eq!(pack.exit_code, 0, "sel={sel} err={}", pack.stderr_output);
        assert!(
            pack.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
            "MCP oversized read `{sel}` spilled: {}B",
            pack.emitted_output.len()
        );
    }

    // 3. Valid dense Markdown + missing peer on MCP keeps combined stdout + stderr <= 8,800 B.
    ws.write("docs/rfc.md", &dense_markdown_rfc());
    let mixed = ws.read(read_op(&["docs/rfc.md:L1-L45", "docs/missing_peer.md"]), OutputSurface::Mcp);
    assert_eq!(mixed.exit_code, 0);
    let combined = format!("{}\n{}", mixed.emitted_output.trim_end_matches(['\r', '\n']), mixed.stderr_output.trim());
    assert!(
        combined.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP combined stdout+stderr spilled: {}B",
        combined.len()
    );
}

#[test]
fn s26_mcp_search_overflow_hints_use_mcp_read_never_cli_aice_search() {
    let ws = TempWs::new("search_hints");
    // 1. >20 matching files triggers adaptive file-list summary cue (`narrow with path:...`).
    for i in 0..25 {
        ws.write(
            &format!("services/group_{:02}/worker_handler_{i:02}.rs", i / 5),
            &format!("pub fn handle_{i}() -> &'static str {{ \"needle_s26_hint_{i}\" }}\n"),
        );
    }
    let mcp_list = ws.search("needle_s26_hint", OutputSurface::Mcp);
    assert_eq!(mcp_list.exit_code, 0);
    assert!(mcp_list.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    assert!(
        !mcp_list.emitted_output.contains("aice search"),
        "CLI `aice search` hint leaked into MCP file-list search:\n{}",
        mcp_list.emitted_output
    );
    assert!(
        mcp_list.emitted_output.contains("narrow with path:\""),
        "missing MCP narrow hint:\n{}",
        mcp_list.emitted_output
    );
    let cli_list = ws.search("needle_s26_hint", OutputSurface::Cli);
    assert_eq!(cli_list.exit_code, 0);
    assert!(
        cli_list.emitted_output.contains("aice search \"needle_s26_hint\""),
        "CLI file-list search lost CLI hint:\n{}",
        cli_list.emitted_output
    );

    // 2. Compact tier (6..=20 matching files) overflowing 8.8KB emits MCP hint on MCP and CLI hint on CLI.
    let ws2 = TempWs::new("search_hints_compact");
    for i in 0..16 {
        let mut body = format!("pub fn run_compact_overflow_handler_{i:02}() {{\n");
        for j in 0..10 {
            body.push_str(&format!(
                "    let compact_payload_{j:02} = \"needle_compact_s26_{i:02}_{j:02}_padding_to_trigger_overflow_cap_cleanly\";\n"
            ));
        }
        body.push_str("}\n");
        ws2.write(&format!("pkg/domain_service_module_{i:02}_implementation.rs"), &body);
    }
    let mcp_cmp = ws2.search("needle_compact_s26", OutputSurface::Mcp);
    assert_eq!(mcp_cmp.exit_code, 0);
    assert!(mcp_cmp.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    assert!(
        !mcp_cmp.emitted_output.contains("aice search"),
        "CLI `aice search` hint leaked into MCP compact search:\n{}",
        mcp_cmp.emitted_output
    );
    // Also force tight budget on CLI/MCP to guarantee long overflow hint branch fires on both surfaces.
    let ws3 = TempWs::new("search_hints_long");
    for i in 0..12 {
        ws3.write(
            &format!("pkg/m{i:02}.rs"),
            &format!(
                "pub fn f{i}() {{\n    let a = \"needle_c26_{i}\";\n    let b = \"needle_c26_{i}_extra_padding_text\";\n    let c = \"needle_c26_{i}_more_padding_text\";\n    let _ = (a, b, c);\n}}\n"
            ),
        );
    }
    let mk_op = |max_tokens: Option<usize>| SearchOp {
        pattern: "needle_c26".to_string(),
        targets: Vec::new(),
        target_paths: Vec::new(),
        context_lines: None,
        line_numbers: true,
        symbol: None,
        files_with_matches: false,
        full: false,
        max_tokens,
        json: false,
        stats: false,
    };
    let mcp_tight_op = mk_op(Some(200));
    let mcp_tight_gov = authorize(PipelineRequest::new(mcp_tight_op.clone(), ws3.0.clone(), OutputSurface::Mcp)).unwrap();
    let mcp_tight = execute_search_with_session(mcp_tight_gov.state(), &mcp_tight_op, None).unwrap();
    assert!(!mcp_tight.emitted_output.contains("aice search"), "MCP tight overflow leaked CLI hint:\n{}", mcp_tight.emitted_output);
    assert!(mcp_tight.emitted_output.contains("narrow with path:\""), "MCP tight overflow missing MCP hint:\n{}", mcp_tight.emitted_output);
    let cli_tight_op = mk_op(Some(200));
    let cli_tight_gov = authorize(PipelineRequest::new(cli_tight_op.clone(), ws3.0.clone(), OutputSurface::Cli)).unwrap();
    let cli_tight = execute_search_with_session(cli_tight_gov.state(), &cli_tight_op, None).unwrap();
    assert!(cli_tight.emitted_output.contains("aice search \"needle_c26\""), "CLI tight overflow lost CLI hint:\n{}", cli_tight.emitted_output);
}
