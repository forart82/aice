# AICE — Single Source of Truth (SSOT)

> **Rule:** This file is updated **only after** a step in `steps/` is completed and proven working via **TDD**, **BDD** (for new functionality), **Visual Proof** (for visual functionality), and **Adversarial Honesty (AH)** (red-team disproof & limitations). Every agent response must also satisfy **Verified Response (VR)** — proven and verified against fresh evidence before sending.

---

## 1. Goal & Scope

- **Purpose:** AICE (AI Co-Engine) is a zero-runtime-dependency, 100% pure-Rust AI co-engine and atomic multi-language AST splicer that transforms supported source files into compact AICE IR on read across 32 languages/dialects, enforces pre-write `SyntaxFirewall` + atomic rollback on splice, meters honest `bpe-openai` token economics, and integrates with CLI coding agents (including Claude Code CLI) via a strict 2-tool MCP stdio server (`aice_read`, `aice_splice`) and 12 canonical CLI subcommands.
- **Target Interface / Platform:** Native Linux & WSL (Ubuntu) CLI binary (`aice`) and stdio JSON-RPC 2.0 MCP server (`aice mcp`). Visual Proof is `N/A — non-visual / CLI / headless`.
- **Out of Scope:** Windows-native `.exe` builds (non-WSL), background daemons, Unix domain sockets, SQLite caches, filesystem watchers (`inotify`), external CLI subprocess spawns (`rg`/`git`/`node`/`bash`), and prohibited third-party Rust crates.

---

## 2. Core Rules & Invariants

1. **Single Compile-Time Type-State Pipeline:** 100% of reads, searches, finds, splices, and MCP calls traverse `PipelineRequest<Raw, Op> -> Governed/AdminGoverned -> PipelineResult<Executed> -> MeteredOutput -> StdoutWriter::emit` (`docs/RUST_ARCHITECTURE.md`).
2. **Zero Prohibited Dependencies:** Strictly Rust `std` + `tree-sitter` + 25 pure-C grammar crates + `bpe-openai`. Zero `clap`, `serde`, `serde_json`, `sqlparser`, `pg_query`, `graphql-parser`, `regex`, `ignore`, `toml`, or `tiktoken-rs` (enforced by `tests/integration/anti_bypass_audit.rs`).
3. **Hard Modularity Gate (`<= 300` Lines):** Every `.rs` source file under `crates/*/src/**` MUST stay `<= 300` lines (enforced by `tools/check_line_limits.py` and `tests/integration/modularity_gate.rs`).
4. **Stdout & Disk-Write Bypass Guards:** Only `crates/aice-pipeline/src/writer.rs` may touch `stdout`. Only `crates/aice-batch-write/src/`, `crates/aice-telemetry/src/{ledger,error_log}.rs`, and `crates/aice-governance/src/{config,rules_sync}.rs` may write to disk (enforced by `tests/integration/anti_bypass_audit.rs`).
5. **Unbypassable `SyntaxFirewall` & Atomic Commits:** `--force` never bypasses `SyntaxFirewall` or binary guards; multi-file commits stage temp files and atomically rename with full rollback on error.
6. **Strict 2-Tool MCP Surface:** `aice mcp` exposes strictly `["aice_read", "aice_splice"]` over NDJSON and `Content-Length` stdio framing with zero stdout pollution.
7. **Tiny Skeleton 7-Pillar Governance (`AGENTS.md`):** SSOT (`SPEC.md`), SDD (Mother/Child steps permanently kept in `steps/`), TDD (No Mocking Data + Adversarial Disproof), HEBAR BDD, Visual Proof (`N/A — non-visual / CLI / headless`), Adversarial Honesty (mandatory `Disproof & Limitations`), and Verified Response (fresh post-edit evidence before every claim).

---

## 3. Verified Steps (SDD)

| Step | File | TDD | BDD | VP | AH | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 00 | `—` | `—` | `—` | `N/A — non-visual / CLI / headless` | `—` | Initialized (tiny skeleton imported) |

---

## 4. Proven Behaviors, Visual Proof & Disproof Log

<!-- Recorded as each step finishes and passes TDD + BDD + VP + AH (including explicit Disproof & Limitations). -->
