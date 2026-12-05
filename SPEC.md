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
2. **Zero Prohibited Dependencies & Enforced Rust MSRV (`1.89`):** Strictly Rust `std` + `tree-sitter` + 25 pure-C grammar crates + `bpe-openai`; zero `clap`, `serde`, `serde_json`, `sqlparser`, `pg_query`, `graphql-parser`, `regex`, `ignore`, `toml`, or `tiktoken-rs` (`tests/integration/anti_bypass_audit.rs`). All 10 workspace crates inherit `rust-version = "1.89"`.
3. **Hard Modularity Gate (`<= 300` Lines):** Every `.rs` source file under `crates/*/src/**` MUST stay `<= 300` lines (`tools/check_line_limits.py`, `tests/integration/modularity_gate.rs`).
4. **Stdout & Disk-Write Bypass Guards:** Only `crates/aice-pipeline/src/writer.rs` touches `stdout`. Only `crates/aice-batch-write/src/`, `crates/aice-telemetry/src/{ledger,error_log}.rs`, and `crates/aice-governance/src/{config,rules_sync}.rs` write to disk (`tests/integration/anti_bypass_audit.rs`).
5. **Unbypassable `SyntaxFirewall`, Atomic Commits & Rollback Safety:** `--force` never bypasses `SyntaxFirewall` or binary guards; multi-file commits stage `O_CREAT|O_EXCL` mode-preserving temps with bounded rename retry, tolerate 9p `sync_all` `Unsupported`/`InvalidInput`, restore read-only modes after batch commit, roll back only committed files without leaking `0600` secrets, and preserve POSIX hardlinks (`nlink >= 2`) while deduplicating single-link case aliases.
6. **Strict 2-Tool MCP Surface & Claude CLI Compatibility:** `aice mcp` exposes strictly `["aice_read", "aice_splice"]` over NDJSON + `Content-Length` stdio framing with zero stdout pollution, negotiates MCP `protocolVersion` (`2024-11-05`..`2025-11-25`), emits `InitializeResult.instructions`, isolates panics via `catch_unwind` without double responses, and registers an absolute `aice` binary path strictly in `~/.claude.json` (never polluting `~/.claude/settings.json`, auto-healing legacy entries, preserving `0600`, honoring `CLAUDE_CONFIG_DIR` / `AICE_AGENT_HOME`).
7. **Tiny Skeleton 7-Pillar Governance (`AGENTS.md`):** SSOT (`SPEC.md`), SDD (Mother/Child steps permanently kept in `steps/`), TDD (No Mocking Data + Adversarial Disproof), HEBAR BDD, Visual Proof (`N/A — non-visual / CLI / headless`), Adversarial Honesty (mandatory `Disproof & Limitations`), and Verified Response (fresh post-edit evidence before every claim).

---

## 3. Verified Steps (SDD)

| Step | File | TDD | BDD | VP | AH | Status |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| 00 | `—` | `—` | `—` | `N/A — non-visual / CLI / headless` | `—` | Initialized (tiny skeleton imported) |
| 01 | `steps/01_wsl_ubuntu_claude_cli.md` | 707/707 Rust (`0` fail) + 16 new WSL/Claude tests | 215/215 E2E + shell/MCP/analyze HEBAR | `N/A — non-visual / CLI / headless` | 2 independent red-team passes; all critical/high/medium fixes verified | `✅ Verified` |

---

## 4. Proven Behaviors, Visual Proof & Disproof Log

### Step 01 — WSL (Ubuntu) & Claude CLI Compatibility Hardening (`✅ Verified`)
- **Proven Behaviors:**
  - **Claude CLI config integrity (`01_01`):** `aice agents setup -a claude` writes resolved absolute `aice` command path solely into `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`, with `AICE_AGENT_HOME` precedence), auto-heals legacy `mcpServers.aice` out of `settings.json` (pruning empty `mcpServers`), preserves `0600` permissions without world-readable temp windows, fails closed without wiping unreadable/non-UTF-8 files, safely merges Node.js lone UTF-16 surrogates without weakening strict RFC 8259 `parse_json`, propagates setup/remove errors with exit code `1`, quotes Goose YAML/Codex TOML commands, and excludes `/mnt/<drive>` DrvFs paths on WSL `PATH` checks.
  - **MCP & root discovery (`01_02`):** `aice mcp` negotiates `protocolVersion` (`2024-11-05` / `2025-03-26` / `2025-06-18` / `2025-11-25`), emits `InitializeResult.instructions`, isolates panics cleanly, translates WSL UNC/drive URIs, blocks `/` + `/mnt/<drive>` + `/mnt/<drive>/Windows`, and discovers parent repo `aice.config.json` when launched from subdirectories while stopping at `$HOME` / `/tmp` / `/mnt/<drive>` / `/`.
  - **Claude Code transcript analysis (`01_03`):** `aice analyze` parses real streaming Claude Code JSONL (`message.id` turn deduplication, parallel read non-penalization, `mcp__aice__*`, native Claude tools, compound/quoted/env-prefixed `Bash` commands, object/`tool_result` errors, case-insensitive/Windows workspace matching, per-dir fair scan + mtime-descending top-512) and exposes `transcriptSummary` in `--json`.
  - **CRLF/BOM & DrvFs commit resilience (`01_04`, `01_05`):** `:eof` and `rules_sync` preserve CRLF and UTF-8 BOM cleanly while `:overwrite` preserves its verbatim contract (`batch_write_specs.rs:1457`) and updates `vf.eol`; `tx_fs.rs` + `tx_rollback.rs` provide bounded rename retry, tolerant `sync_all`, read-only `0444` handling with zero temp orphans, `0600`-safe rollback of only committed files, single-link case-alias dedup without breaking ext4 hardlinks (`nlink >= 2`), and `(dev, ino)` directory containment.
  - **WSL Ubuntu packaging & installer (`01_06`):** `.gitattributes` locks LF endings; all 10 crates enforce `rust-version = "1.89"`; `install.sh` smoke-tests downloaded binaries (auto-falling back to source build on glibc mismatch), verifies `rustc >= 1.89` honoring `CARGO_HOME`, and wires `~/.profile` + `~/.bash_profile` + active shell rc; `uninstall.sh` provides a symlink/BOM/JSONC/mode-safe fallback when `aice` is absent.
- **Verification Basis:** `python3 tools/check_line_limits.py` (`577 files, max 300 lines`), `cargo metadata` (`10/10` crates `rust_version == "1.89"`), `cargo clippy --workspace --all-targets -- -D warnings` (`0` warnings), `cargo test --workspace --no-fail-fast` (`117 suites, 707 passed, 0 failed, 0 ignored`), `cargo build --release --bin aice`, `tests/e2e/run_e2e.py` (`215/215 passed, 0 failed, 0 skipped`), `bash -n install.sh uninstall.sh`, and hardened shell HEBAR matrix.
- **Disproof & Limitations:**
  - All tests executed on native Ubuntu Linux ext4 (`glibc 2.39`), **NOT** on a physical Windows host with live WSL2 9p `/mnt/c` kernel locks, Windows Defender handles, Ubuntu 22.04 `glibc 2.35` dynamic linker, or a live Anthropic `claude` binary.
  - Server-initiated MCP `roots/list` is intentionally omitted to prevent deadlocking synchronous clients that lack server-request handlers.
  - Existing `:overwrite` contract (`batch_write_specs.rs:1457`) intentionally writes caller payloads verbatim (does not auto-inject BOM/CRLF); surgical selectors (`:sym`, `:L`, `:hunk`, `:imports`, `:eof`) preserve BOM/CRLF automatically.
