# AICE Rust Architecture Specification (Pure-Rust Turn-First & Intent-First Standard)

This document defines the authoritative architecture for the 100% pure-Rust **AICE (AI Co-Engine)**: the 14-command intent-first CLI, canonical multi-target batch/heredoc grammar, unified selector syntax, honest `bpe-openai` telemetry schema, lean `aice.config.json` contract, strict slim 2-tool MCP interface, 11-crate 5-layer acyclic DAG, compile-time type-state pipeline, and verified parser routing table.

---

## 1. Core Architectural Laws

1. **Single Compile-Time Type-State Pipeline**: 100% of file reads, multi-file reads, searches, `find` operations, `splice`/writes, `verify` outputs, and MCP calls traverse one compile-time type-state pipeline:
   ```text
   PipelineRequest<Raw, Op>
     -> aice_governance::authorize (NonAdminOp) / authorize_admin (AdminOp)
   PipelineRequest<Governed | AdminGoverned, Op>
     -> PipelineExecutor::execute_*
   PipelineResult<Executed>
     -> aice_pipeline::meter_and_seal (including `verify`, `doctor`, and `agents hook` via `AdminAction::{Verify,Doctor,Hook}` -> `PipelineResult<Executed>`)
   MeteredOutput
     -> aice_pipeline::StdoutWriter::emit
   ```
   `StdoutWriter` (`crates/aice-pipeline/src/writer.rs`: `emit`, `emit_mcp_frame`) is the **sole** stdout sink in the workspace (`emit_hook_json` removed in Step 23; locked by `anti_bypass_audit.rs` `8/8` PASS).
2. **Intent-First Philosophy**: AI states *what* it needs; AICE owns *how*, token budgets, density adaptation, formatting, and unbypassable safety. Dead switches, fake toggles, and micromanagement flags are removed rather than left dormant.
3. **Selective Per-Block `<= 0.85x` BPE-Guarded Edit-Transparent AICE IR on Read, Native-Only on Write (with Scoped Tier-9 RAM-Only IR Search Bridge)**: All 32 AST-parsed languages and database dialects can project to compact, edit-transparent AICE IR on read (preserving verbatim Markdown slices and C++ `const auto&` / `const` qualifiers in `decompile/iter_stmt_fin.rs`, `decompile/stmt_vars.rs`, `parser_iter.rs`), guarded per top-level `AiceItem` block (including `MergedClass`) and on final assembled output by dep-free `ir_emit_gate_with` / `ir_emit_gate_assembled_with` (`IR_EMIT_PCT = 85`, `IR_CEILING_PCT = 110`, honestly charging `IR_READ_ONLY_TAG`) + `printer_guard.rs` / `printer_guard_span.rs` using exact `cl100k_base` BPE token counting from `crates/aice-batch-read/src/transpile_guard.rs` (127L; `mid_slice_comparable_body` loophole removed, keeping `aice-aice-ir` dep-free). Any block or assembled output above `0.85x` native tokens emits clean `1.00x` verbatim native source (and omits `[ir:read-only]` when `ir_blocks == 0`); files with CST parse errors (e.g., JSONC trailing commas/comments) fall back losslessly to native source; `--raw` provides a verbatim native + zero-git escape hatch. `LanguageId::PlainText` yields `TranspileOutcome::UnsupportedPassthrough` while still traversing governance, line/range/search slicing, batch framing, and honest BPE telemetry (and `.vue`/`.svelte`/`.astro` SFCs receive zero-dep `SyntaxFirewall` block validation on write). All writes are **100% native-only** in replacements (auto-expanding opt-in `$idiom(...)` macros before `SyntaxFirewall`, with `:Lstart-Lend`-scoped RAM-only Tier-9 `hunk_ir.rs` assisting `<<< old >>>` search matching); legacy IR-to-native compilation (`compile/`, `hybrid_lower*`, `to_native`) is eliminated.
4. **Zero Prohibited Dependencies, Zero `python3` Runtime Dep, Zero `unsafe` & Enforced MSRV (`1.89`)**: Strictly Rust `std` + `tree-sitter = "0.27.2"` + `tree-sitter-language = "0.1.9"` + 25 pure-C `tree-sitter-*` grammar crates + `bpe-openai = "0.3.2"`. Zero `clap`, `serde`, `serde_json`, `sqlparser`, `pg_query`, `graphql-parser`, `regex`, `ignore`, `toml`, or `tiktoken-rs` (`tests/integration/anti_bypass_audit.rs`), `0` `unsafe` blocks, and zero `python3` runtime dependency (`aice agents hook` runs natively in pure Rust). All 11 crates inherit `rust-version = "1.89"` and Rust Edition `2024`.
5. **Hard Modularity Gate (`<= 300` Lines on Production Sources)**: Every production `.rs` source file under `crates/*/src/**/*.rs` across all 11 crates (`665/665` files on `0d3fcfd`, explicitly excluding test fixture suites — **Honest Physical Boundary #3**) MUST stay `<= 300` lines, enforced by `tools/check_line_limits.py` and `tests/integration/modularity_gate.rs`. The standalone companion binary under `tools/aice-monitor/src/*.rs` (outside `crates/*`) likewise stays strictly `<= 300L` (`12` files, max `298L`, `1,743L` total, `0` `unsafe`).
6. **Audited Disk-Write & Two-Module Subprocess Boundaries**:
   - **Authorized disk-write prefixes** (`tests/integration/anti_bypass_audit.rs`): strictly `crates/aice-batch-write/src/`, `crates/aice-telemetry/src/{ledger,error_log}.rs` (including atomic flock-protected `problems_state.json`), `crates/aice-governance/src/{config,rules_sync}.rs`, and the narrow temp-only `crates/aice-cli/src/verify_spill.rs` (single `pub(crate) fn write_verify_spill_log(content: &str)` accepting zero caller destination path, writing exclusively to `$TMPDIR/aice-verify-<uid>/last-fail.log` with `0700`/`0600` permissions and `symlink_metadata` refusal).
   - **Two audited `std::process::Command` modules**:
     - `crates/aice-cli/src/cmd_verify.rs` — opt-in `aice verify` build/test runner (never reachable from `read`/`search`/`find`/`splice`/`mcp`/`agents hook`, bounded to `2 MiB` RAM capture + `60s` idle-output watchdog / `600s` wall ceiling + `8,000 B` 3-tier priority compaction).
     - `crates/aice-ast-engine/src/git_meta.rs` (275L) — read-only literal `Command::new("git")` + `"--no-pager"` (zero shells, zero spawns outside git repos, `150ms`/`350ms` timeout with kill, cached `is_file_dirty` with `:(literal)` pathspec & `.git/index` stamp).

---

## 2. Clean 14-Command Intent-First Rust CLI

`aice-cli` uses an original pure-`std` CLI parser (`std::env::args_os()`) backed by a single unified flag table (`crates/aice-cli/src/cli_flags.rs`) and exposes **14 canonical subcommands** with zero hidden commands.

### 2.1 Global Flags
- `-V`, `--version` — Prints workspace version and exits `0` without initializing `bpe-openai` (`< 3 ms` startup).
- `-h`, `--help` — Prints concise CLI help matching the exact parser and exits `0`.
- Retired no-ops: `--color` and `--no-color` are removed and rejected as unknown options.

### 2.2 Canonical Subcommands (14)

| Command | Aliases | Positional Args | Core Behavior & Flags |
|---|---|---|---|
| `read` | `context`, `ctx` | `<targets...>` | Turn-First 4Q context frame (`Q1` rank/symbol + Hybrid Git emitting `// git:` on `read` ONLY for `>= 2`-commit or dirty/untracked/staged files via cached `is_file_dirty`, `Q2` cross-lang bridges, `Q3` selective edit-transparent AICE IR emitted per block ONLY at `<= 0.85x` exact `cl100k_base` BPE inside `<= 1.10x` ceiling via `transpile_guard.rs` + verbatim Markdown slices + `[ir:read-only]` header only when IR emitted + JSONC parse-error native fallback, `Q4` `also-in` siblings) with a hard **`<= 200ms`** read enrichment deadline (`READ_ENRICH_WALL_BUDGET_MS` in `enrich_ctx.rs`). Bare directories (`aice read crates/`) switch cleanly to `files_only = true` discovery (`< 500ms`, `<= 8,800 B`); bare files `<= 300L` (or `< 1,000 B` outline savings, plus short-file `:outline` compaction guard) inline; larger multi-symbol files (`> 300L`) auto-outline with joined multi-line signatures (`<= 12L`, `72` chars) & comma-batched symbol hints. Single verbatim `file:Lstart-Lend` slices bypass workspace enrichment and emit **minimal 1-line framing** (`// file: <path> [Ls-Le] (<lang>)`, omitting `// uses:`/`used-by:`/`also-in:`/`git:`, redundant `// slice: L`, and bloating `// imports (`; retaining `// imports (` on `:outline`/`:Symbol` and `// slice:` on multi-slice/PlainText reads); exact/fuzzy `file:Symbol` ALWAYS returns exact source lines and is NEVER folded by opt-in idioms. MCP `aice_read` enforces an **unconditional `8,800 B` cap** across ALL paths; agent CLI (`OutputSurface::Cli` under coding-agent env or non-TTY stdout) enforces **`DEFAULT_CLI_AGENT_BYTE_BUDGET = 8,800 B`** (`budget.rs`, `>= 800 B` PTY/CRLF headroom, preserving uncapped `--full`, `--raw`, `--json`, `--max-tokens`, and interactive TTY), shedding `// git:` -> `// also-in:` -> `// uses:`/`// used-by:` before code trim with exact disk-line cursors (`next: <file>:Lx-Ly`). Core flags: `-s`/`--symbol <SEL>`, `--lines`/`--range <R>`, `--glob <PAT>`, `--path <TARGET>`, `--json`. Human/diagnostic overrides: `--outline`, `--outline-target`, `--full`, `--raw`, `--ir`, `--compact`/`--no-compact`, `--no-types`, `--deps`/`--no-deps`, `--callers`/`--no-callers`, `-d`/`--depth <N>`, `-C`/`--context <N>`, `--max-tokens <N>`, `--stats`. (`--search` and `--files`/`--filesOnly` are retired on `read` — use `aice search` / `aice find`.) |
| `search` | `grep` | `<pattern> [targets...]` | 4-tier ranked **smart-case** search with pure-Rust inline `(?i)`/`(?m)` regex flags (`regex_parse.rs` [296L], `regex_compile.rs` [277L]; all-lowercase = case-insensitive, any uppercase = case-sensitive; invalid regex safely falls back to literal match) and `:Lstart-Lend`/`:outline` target selector stripping (`search_validate.rs` [296L]), with **density-adaptive output** (`1–5` files: enclosing AST symbol + rich 4Q frame; `6–20` files: `Compact` ranked snippets with top-`5` hit 1-line `// git:`, `// uses:`/`used-by:`, `// also-in:` metadata & 5-stage metadata-first shedding; `>20` files: budgeted `FileListSummary` + hit counts + top-`#1` git/narrowing cue) capped to `8,800 B` / `5,000` tokens (zero git spawns outside git repos). Core flags: `-f`/`--file <TARGET>`, `-s`/`--symbol <SEL>`, `-e`/`--regexp`/`-p`/`--pattern`/`--search <PAT>`, `--glob <PAT>`, `--json` (human overrides: `--full`, `--max-tokens <N>`, `--stats`). Common reflexive `grep` habit flags (`-n`, `-r`/`-R`, `-E`, `-H`, `-i`, `-F`, `-l`, `-C`, `-A`, `-B`) are silently absorbed/translated without advertising them to AI. |
| `find` | `tree` | `[pattern] [targets...]` | Parallel ignore-aware walker + binary probe + trigram/AST fuzzy ranking. Supports `-d`/`--depth <N>`, `-e`/`--ext <EXT>`, `-type`/`--type`/`--kind <d\|f>`, `-p`/`--pattern`/`--name`/`--glob <PAT>`, `--path <TARGET>`, `--search <PAT>`, `--full`, `--max-tokens <N>`, `--json`. |
| `splice` | `write` | `[path] [symbol]` | **Auto-stdin** via `std::io::stdin().is_terminal()` (piped/heredoc `aice splice << 'EOF'` works automatically; interactive TTY with no payload errors cleanly; hidden `--stdin` silently tolerated). Unified intent-first auto-create & auto-doc-preservation. Native-only writes with opt-in `$idiom(...)` expansion before unbypassable `SyntaxFirewall` (32 languages + `.aice` + zero-dep `.vue`/`.svelte`/`.astro` SFCs; `[PlainText: binary/size checked; no AST grammar]` disclosure on PlainText commits), universal `ERR <file>:<line>:<col> - <reason>` across all pre-tx & tx errors, aligned `:sym:delete`/`:delete --force` + lockstep `::`/PascalCase symbol-collision protection (`:delete`/`:eof`/`:overwrite`/`:create`), unclosed-hunk parse rejection before `SyntaxFirewall`, malformed-header Rule 07 partial-commit (`stream_parse.rs` [286L]), block-aligned `hunk_mismatch.rs` + widened `hunk_diag.rs` ambiguity hints + Tier 8 structural + **`:Lstart-Lend`-scoped Tier-9 RAM-only IR-assisted `<<< old >>>` matching (`hunk_ir.rs` [296L])**, and per-file atomic **partial-commit** (`0`/`1`/`2`). Flags: `-f`/`--file <PATH>`, `-s`/`--symbol <SEL>`, `-c`/`--code <CODE>`, `--from <FILE>`, `-d`/`--delete [SEL]`, `--insert-after <SEL>`, `--insert-before <SEL>`, `--edits <JSON_OR_FILE>`, `--batch <JSON_OR_FILE>`, `--create`, `--overwrite`, `--force` (`>25L` overwrite/truncation only; NEVER bypasses `SyntaxFirewall`), `--dry-run`, `--diff`, `--json` (human override: `--no-preserve-docs`, prefer `@replace-docs` in heredoc). Retired: `--in-place`, `-t`/`--template`, `-b`/`--body`. |
| `verify` | — | `[--] <cmd...>` | Opt-in priority-compacted build/test runner (`verify_fail_compact.rs` + `verify_spill.rs`): strips passing/compiler-echo/runner chatter on both pass & fail, strips runtime stack/note noise in Tier 2, preserves priority error signatures inside `8,000 B`, bounds RAM capture to `2 MiB` (head + rolling tail), idle-output watchdog (`-t`/`--timeout <SEC>`, default `60s`, exit `124`), and spills any `> 8 KB` / `> 2 MiB` overflow to `$TMPDIR/aice-verify-<uid>/last-fail.log` (`0700`/`0600`, symlink-safe) with loud `[TRUNCATED: showing N/M ...]` banner. Flags: `-c`/`--command <CMD>`, `--raw` verbatim pass-through. |
| `doctor` | — | `[dir]` | `< 50ms` read-only, zero-subprocess 6-check health diagnostics (`binary_path`, `mcp_smoke`, `workspace_config`, `agents_rules`, `agent_setup` validating native `aice agents hook` & warning on legacy `pre_tool_use.py` / `--hook=nudge\|strict`, `telemetry_ledger` tail-sampled at `64 KiB` on `> 256 KiB` ledgers). Supports `--json`. |
| `enable` | — | `[dir]` | Writes `"enabled": true` + surface `mode` (`--mode cli\|mcp\|both`, default `cli`) in `aice.config.json`, strips legacy ghost keys, and syncs `<= 300`-token `AGENTS.md` (incl. Tier-A pinned idioms `<= 150` BPE tokens; `-f`/`--force` for `> 22 KB` files; `--claude-md` opt-in, `--json`). |
| `disable` | — | `[dir]` | Sets `"enabled": false`, strips legacy ghost keys, and cleanly removes AICE rule blocks (`--json`). |
| `config` | `status` | `[dir]` | Strictly **read-only** project config & governance inspection (`--json`). Duplicate `--enable`/`--disable`/`--force` flags are retired (use `aice enable`/`disable`). |
| `agents` | — | `<status\|setup\|remove\|hook>` | Wires strict 2-tool MCP + optional pure-Rust `PreToolUse` hook (`--hook=off\|active`, opt-in `--hook=off` default; `aice agents hook --hook=active\|off` runs natively with zero `python3` dep while keeping strictly `14` CLI commands; `setup` auto-migrates & deletes stale `~/.aice/hooks/pre_tool_use.py`). Flags: `-a, --agent <NAME>`, `--all`, `--global-rules`, `--no-global-rules`, `--hook <off\|active>`, `--json`. |
| `gain` | `gains`, `stats`, `telemetry` | `[project]` | Honest signed `bpe-openai` telemetry dashboard, rule break-even, repeat-read audit, and routing stats (`-p <PROJ>`, `--unique`, `--all`, `--json`, `--reset -y`). Misleading `-i`/`--interactive` flag retired. |
| `analyze` | — | `[project]` | Post-session transcript reconciliation (with heap-stack `$(...)`/backtick subshell & shell control-flow keyword parsing in `analyze_transcript_shell_lex.rs`, depth cap `16`, backtick path extraction), Context Replay Token Tax audit, symlink-escape-protected root scan, and multi-line boilerplate `"idiomCandidates"` discovery (`-p <PROJ>`, `--transcripts-dir <DIR>`, `--json`). |
| `mcp` | — | — | Persistent stdio JSON-RPC 2.0 server exposing strictly `aice_read` and `aice_splice` (`--generate-schemas [DIR]`). |
| `benchmark` | `bench` | — | In-process multi-language selective AICE IR (`print_aice_guarded_items`, `cl100k_base <= 0.85x` emit inside `<= 1.10x` ceiling) & BPE benchmark suite (`--json`, `--markdown`). |

### 2.3 Retired Legacy Commands & Hidden Surfaces
- **Retired legacy commands**: `outline`, `create`, `new`, `tokens`, `verify-tokenomics`, `compile`, `compile-all`, `decompile`, `roundtrip`, `fix`, `fmt`, `diff`, `patch`, `idioms`.
- **Retired MCP aliases**: `tools/list` exposes strictly `["aice_read", "aice_splice"]`; `tools/call` rejects any other tool name with JSON-RPC `-32602`.

---

## 3. Unified Selector Syntax (`aice-batch-read` & `aice-batch-write`)

Both read and write paths share `split_target_selector` / `parse_target_spec`:
1. **Drive-letter guard**: Preserves `C:\` / `C:/` prefixes (`offset = 2`).
2. **Primary separator**: Splits `<filePath>` and `<selector>` on `:` or `#` without splitting internal `::` scope separators (`file.rs#Struct::method` and `file.rs:Struct.method` normalize identically). Trailing whitespace on `<filePath>` is trimmed unless an exact literal path exists on disk.
3. **Comma multi-selectors**: `file:sel1,sel2,L10-L45` splits outside quotes, `/regex/`, `[...]`, and `{...}`.
4. **Canonical selector forms**:
   - `Sym`, `Class.method`, `Struct::method`, `mod::fn`, Markdown headings, CSS selectors, test IDs.
   - `Sym@first`, `Sym@1` (1-based ordinal overload disambiguation) and `Sym@<block_or_pattern>` (intra-AST control-flow / CTE / focus slice).
   - `L10-L45`, `L10`, `10-45` (1-based inclusive line range; unconditional exact-source escape hatch on read, strict bounds + half-open guard on write).
   - `/regex/[gimsuy]*` (scoped regex search), `:outline`, `:imports` (read views), `:eof`, `:overwrite`, `:create`, `:delete` (splice targets).

---

## 4. Multi-Target Batch, Canonical Heredoc Grammar & Partial-Commit (`aice-batch-write`)

### 4.1 Canonical Heredoc Stream (Piped Stdin or Inline `=== ... ===`)
- **Header syntax**: `=== <target> [modifiers...] ===` (trailing modifiers outside `===` are retired).
- **Canonical modifiers ONLY** (enforced in lockstep by `aice-governance/src/heredoc_targets.rs` [297L] and `aice-batch-write/src/stream_header.rs` [244L], verified by `step22_modifier_parity.rs`):
  - Target modes: `:delete`, `:overwrite`, `:create`, `:eof`
  - **Symbol-collision protection (`::` + AST-aware + PascalCase):** Suffixes preceded by `:` (`Store::delete`, `Buf::eof`) are NEVER stripped as modifiers. Attached `:delete`/`:eof`/`:overwrite`/`:create` (preserving original casing in `attached_kw: Option<String>` so both lowercase `coordinator.py:delete` and Go/C# PascalCase `ops_big.go:Overwrite`/`Delete`/`Eof`/`Create` work across heredoc/CLI/JSON) route to matching AST symbols (`span_ops.rs::file_defines_symbol`) when a non-empty replacement body is present; space-separated ` :eof` / empty or `DELETE` body / explicit flags retain genuine file-mode modifiers.
  - Directives: `@replace-docs` (disables auto-doc-preservation), `@clone(<sym>)`, `--force`
  - **Removed legacy aliases** (rejected cleanly): `(delete)`, `-d`, `--delete`, `(overwrite)`, `--overwrite`, `(create)`, `--create`, `(force)`, `@strip-docs`, `@drop-docs`, `(clone <sym>)`.
- **Non-header guards**: Lines of `>= 7` `=` (`=======`) are literal dividers; indented `=== ... ===` lines remain literal body text when unindented headers exist; header scanning suspends inside Markdown code fences, `<<< ... >>>` hunks, and triple-quoted strings.

### 4.2 Contextual Hunks (`<<< ... === ... >>>`), Multi-Tier + Tier 8 Structural + Tier-9 IR Matching & Diagnostics
- Line-anchored `<<<` starts search block, `===` switches to replacement block, `>>>` closes hunk; automatic gutter stripping removes `N│ ` and `L?N: ` prefixes while preserving first line-number hint for exact-line tiebreaking. Malformed hunks report payload line + format hint + `Hunk payload` snippet instead of unrelated disk line 1.
- Ordered matching tiers within target scope (`hunk_match.rs`, `hunk_diag.rs`, `hunk_structural.rs`, `hunk_ir.rs` [296L], `line_splice.rs` [278L]): exact line slice, unique inline single-line match, base-indentation-stripped (`dedent`) with blank-line parity, line-trimmed match, blank-line-agnostic multi-line match, unique multi-line inline match, whitespace-collapsed match (`SyntaxFirewall`-gated, hint-line disambiguated), **Tier 8 structural-equivalence match** (`hunk_structural.rs`, strictly gated by uniqueness and `SyntaxFirewall` with preserved exact `SyntaxFirewall` line/col diagnostics), and **`:Lstart-Lend`-scoped Tier-9 RAM-only IR-assisted `<<< old >>>` matching** (`hunk_ir.rs`: invoked only after Tiers 1–8 fail; decompiles native target to IR strictly in RAM, filters candidate matches strictly via `Projection::in_scope` without `±40L` widening in `line_splice.rs`, aligns IR lines to native spans via monotone token DP at `>= 50%` token overlap with `canon_tok` [`ret`/`return`, `nil`/`null`/`none`/`nullptr`, ASCII lowercase] bounded at `8M` cells, accepts ONLY strictly unique matches mapping to exact native spans, applies strictly native `=== new >>>` replacement [`aice_lower.rs:77` untouched], and gates through unbypassable `SyntaxFirewall`). Unclosed `<<< ... ===` hunks fail at parse time before `SyntaxFirewall`, and single malformed headers in multi-file batches preserve Rule 07 partial-commit (`stream_parse.rs` [286L]).
- Ambiguous (`> 1`) matches widen before/after context (`±2` -> `±4` + nearest differing upper anchor) with disambiguation hints; `0` matches run block-aligned `hunk_mismatch.rs` pinpointing `First mismatch (disk L<d> vs search line <s>)` centered on the actual divergence, reporting `Hunk #k/N` and AICE-IR-in-search hints.

### 4.3 Native-Only Enforcement, SFC `SyntaxFirewall`, Universal `ERR` & Partial-Commit (`0`/`1`/`2`)
- **Native-only writes**: Full AICE IR payloads on write are explicitly rejected with native-only guidance (fixing Go raw backtick escapes and indented `module string` struct fields in `aice_unwrap.rs`/`aice_lower.rs`); opt-in `$idiom(...)` macros from `.aice-idioms.json` auto-expand to native code before `SyntaxFirewall`.
- **Zero-dep SFC `SyntaxFirewall` & PlainText honesty**: `crates/aice-ast-engine/src/{firewall_sfc,firewall_sfc_scan}.rs` validates `.vue`, `.svelte`, and `.astro` `<script>` (`ts`/`tsx`/`js`), plain `<style>` (`css`), Vue `<template>` (`html`), and Astro `---` frontmatter (`ts`) via bundled `ParserPool` with exact remapped `file:line:col` while safely skipping preprocessors (`scss`/`sass`/`less`/`pug`) and Svelte/Astro template control flow; unparsed PlainText commits emit `[PlainText: binary/size checked; no AST grammar]`.
- **Universal `ERR <file>:<line>:<col> - <reason>`**: All CLI and MCP pre-tx & tx splice errors (`cmd_write.rs`, `cmd_write_quotes.rs`, `write_guard.rs`, `write_flow.rs`, `mcp_map_write.rs`, `aice-batch-write`) emit uniformly as `ERR <file>:<line>:<col> - <reason>`.
- **Half-open `:L` guard**: Rejects inclusive `:Lstart-Lend` off-by-one replacements that would silently delete `Lend`.
- **Per-file atomic partial-commit**:
  1. Resolve & patch all targets in memory; expand opt-in `$idiom(...)`; run `SyntaxFirewall::verify` (or `verify_incremental`) on every candidate buffer (`--force` NEVER bypasses `SyntaxFirewall` or binary guard).
  2. Commit each valid file independently via mode-preserving `O_CREAT|O_EXCL` sibling `.tmp -> rename` under per-UID `0700` private lock dirs with bounded `try_lock()` (`5s` timeout); leave invalid/failing files byte-identical on disk.
  3. **Locked exit codes**:
     - `0`: All target files written (`OK N/N (±Xt)`, plus `[PlainText: binary/size checked; no AST grammar]` for unparsed PlainText files).
     - `1`: Partial commit (`>= 1` valid file written, `>= 1` rejected) — emits `PARTIAL K/N written`, per-file `OK` / `ERR <file>:<line>:<col> - <reason>` + `│` context, JSON `writtenFiles`/`failedFiles`, meters written files, and sets MCP `isError: true`.
     - `2`: Zero files written (all targets failed or single-file rejection).

---

## 5. Honest `bpe-openai` Telemetry & Centralized Triage Engine (`aice-telemetry`)

- **Ledgers & Triage Store**: `gains.jsonl` (enriched with `"v"`, `"fl"` flags), `errors.jsonl` (`"aiceVersion"`), `routing.jsonl` (auto-populated `"aiceVersion"`), and atomic flock-protected `problems_state.json` (preserved across `aice gain --reset`) under `${AICE_HOME:-~/.aice}/telemetry/` (overrideable via `AICE_TELEMETRY_PATH`, `AICE_TELEMETRY_DIR`, `AICE_TELEMETRY_ERRORS_PATH`, `AICE_ROUTING_TELEMETRY_PATH`). Ephemeral/benchmark roots (`/tmp`, `/var/tmp`, `aice_bench_`, `stress-arena`, `HO01..HO34`, `/worktrees/`, `swarm-`) are filtered before real-session budgeting and excluded from default clean stats (`hide_ephemeral=true`), while real swarm worktrees roll up to parent repos via `.git` `gitdir:` / `conversation_summaries.db` (`worktree_resolve.rs` [163L]).
- **Exact BPE Counting, Additive `0`-Diff Economics & `HonestDistributionStats` (`economics.rs`, `economics_reconcile.rs`, `economics_dist.rs`)**: `n1`/`a1` use `bpe_openai::cl100k_base().count(...)`; `n2`/`a2` use `bpe_openai::o200k_base().count(...)`. Zero `chars/4` heuristics, zero clamping of negative deltas, zero unread whole-file waste billing on read/selector errors (`render_single.rs`), zero truncation savings inflation across read/discovery/search (`rn <= a1`, `rs <= 0`), exact `sel:*` flags, and 100% of emitted `MeteredOutput` stdout is metered. All additive equations reconcile to **`0` diff** across all scopes (`realisticNative - realisticAice == realisticSaved`, `realisticSaved - (measuredSystemicTaxCl100k + modeledReplayTaxCl100k) == netEndToEndSaved`, `SUM(projects) == GLOBAL`, `SUM(byCommand) == GLOBAL`, `losingCallsCount == overheadCalls`). Both `aice gain --json` and `/api/stats` emit identical `HonestDistributionStats` (including `neutralCallsCount`, `truncatedCalls`, `legacyMixWarning`, `oldestScannedTranscriptMs`), actionable vs expected-bypass `routingStats` (aligned with `ROUTING_SESSION_GRACE_MS = 30m`), and unified non-contradictory verdicts (`OUTLIER-SKEWED (MAJORITY LOSING)` / `NET-POSITIVE (HIGH SPLICE ERR)`).
- **Direct-Probe Transcript Scanner, WAL SQLite B-Tree, `VersionTimeline` & `SharedTelemetryCache`**: `analyze_transcript_scan.rs` probes `<uuid>/.system_generated/logs/transcript.jsonl` directly (skipping `conversations/`, `steps/`, `scratch/`); `problems_transcripts.rs` selects recency-first `500` real transcripts and reports `totalRealTranscriptsFound` + `oldestScannedTranscriptMs`; `version_timeline.rs` [149L] infers `aiceVersion` for unversioned transcript & routing events from `gains.jsonl`; `sqlite_btree.rs` + `sqlite_wal.rs` traverse ONLY `sqlite_master` + `conversation_summaries` Table B-trees (`0x05`/`0x0d` + verified `-wal` overlay, skipping `conversations_fts_*`, zero `unsafe`, zero external crates); `problems_cache.rs`, `problems_shared.rs` (`SharedTelemetryCache`), and request-scoped memoized `ProjectFilterMatcher` (`project_filter.rs` [263L]) deliver `29–34ms` `/api/stats?project=...` and `24–31ms` `/api/projects/detail`.
- **Zero-Fabrication AICE-Gated Detectors, Full Filter Consistency & Safe Scoped Bulk-Solve**: `error_norm.rs`, `patterns.rs`, `patterns_extra.rs`, `patterns_transcript.rs` [296L], `patterns_transcript_util.rs`, `analyze_transcript_shell.rs`, `patterns_transcript_rules.rs` [269L], `patterns_transcript_v2.rs`, `problems_dedup.rs`, `problems_scope.rs` [268L], `problems_filter_ext.rs` [261L], `problems_stats_json.rs` [286L], and `system_health.rs` enforce `extra_turns == 0` on all ledger-only rows, per-turn dedup on transcripts, zero magic wasted-token constants, `pat:session_anomaly` Stats-only, `0` `pat:*` on `0`-AICE projects, exact `steps/<N>/output.txt` matching in `spill_recovery_turn`, 1-line boundary tolerance in `duplicate_file_read`, canonical `.git`/workspace project rollup, full `project`/`version`/`window`/`since_ms`/`category`/`hide_ephemeral` filtering, and unified `evaluate_bulk_solve_candidates` guarding global unscoped active issues and project-exclusive archival (`skippedSharedCrossProjectCount`, `0` cross-project wipeout, auto-reopen on regression).
- **Shell transcript lexer & cold-start bounds**: `analyze_transcript_shell.rs` + `analyze_transcript_shell_lex.rs` parse quotes, `$(...)`/backticks (depth cap `16`), and shell control-flow keywords. Admin/help/version paths never initialize `bpe-openai` (`< 3 ms`); `aice doctor` tail-samples the trailing `64 KiB` on ledgers `> 256 KiB` (`< 50 ms`, zero writes).

---

## 6. Clean Config Contract, Active Hooks & Slim 2-Tool MCP (`aice-governance`, `aice-cli`)

### 6.1 Configuration Discovery & Lean Schema (`aice.config.json` — Optional / Opt-Out)
- Zero-config global default: `AiceConfig::default()` is active (`enabled: true`) across CLI, MCP, and active hooks without requiring `aice.config.json` in any project; `aice.config.json` is strictly optional (primarily `{"enabled": false}` opt-out via `aice disable`, or explicit overrides).
- Discovery (`config_discovery.rs` [293L]) uses 4-pass precedence — explicit AICE markers (`aice.config.json`, `.aicerc`, `.aice-build`, where opt-out wins) -> enclosing `.git` directory or worktree file -> outermost Cargo `[workspace]` root -> innermost fallback manifest (`package.json`, `composer.json`, `Cargo.toml`, `go.mod`, `pyproject.toml`) outside `node_modules/` and `tests/*/fixtures/` — never matching bare `$HOME` as a marker root and stopping at blocked system roots (`/`, `$HOME`, `/home`, `/users`, `/tmp`, `/var/tmp`, `/etc`, `/mnt/<drive>`, `/mnt/<drive>/Windows`). Global `aice mcp` launched from `$HOME`/neutral cwd safely adopts real project roots for absolute targets while strictly rejecting blocked/neutral roots, traversal/symlink escapes, and `{"enabled": false}` repos.
- Precedence: `aice.config.json` -> `.aicerc` -> `package.json#aice` (JSONC comments stripped). Project idioms load from `.aice-idioms.json` (plus legacy `"idioms"` / `"idiomsEnabled"` compatibility).
- Active `AiceConfig` struct fields: `enabled: bool` (default `true`), `surface_mode: AiceSurfaceMode` (JSON key `"mode": "cli" | "mcp" | "both"`, default `"cli"`), `idioms_enabled: bool` (default `false`), `idioms_config_path: Option<PathBuf>`, `allowed_read_roots: Vec<PathBuf>` (JSON key `"allowedReadRoots": [...]`), `extra_fields: BTreeMap<String, JsonValue>`.
- **Retired config ghosts**: `AiceMode` (`"side-by-side"`, `"isolated"`, `"twinless"`), `isolated`, `targetLanguage`, `watermark`, `sourceDir`, `outDir` are removed from `AiceConfig`. Legacy user JSON files containing them remain safely tolerated on load via `extra_fields` and are stripped cleanly by `strip_legacy_keys` during `aice enable`/`disable`. `.aice-build` stays in `DEFAULT_IGNORED_DIRS`.
- **Binary guard**: `BINARY_EXTENSIONS` + `8,192 B` NUL/UTF-8 probe + `2 MiB` max text size (streaming bounded read on `> 512 KiB` files; writes fail closed).

### 6.2 Pure-Rust Opt-In Hooks (`aice agents hook --hook=active|off`) *(Locked Decisions #3, #4, #5)*
- **Zero `python3` runtime dependency & Rule 10 `--hook=off` default**: Hooks default to **`--hook=off`**. Running `aice agents setup --hook=off` cleanly prunes `aice-guard` entries from `~/.gemini/config/hooks.json` while preserving unrelated hooks (`rtk-token-optimizer`, `view-file-guard`). Opt-in `aice agents setup --hook=active` wires resolved `<aice-bin> agents hook --hook=active` into `~/.gemini/config/hooks.json` (`aice-guard`) and `~/.claude/settings.json` (never writing `mcpServers` into `~/.claude/settings.json`), auto-migrates and deletes stale `~/.aice/hooks/pre_tool_use.py`, and `uninstall.sh` cleans both native and legacy hook entries.
- **Pure-Rust runtime (`crates/aice-governance/src/hook_rt*.rs` + `crates/aice-pipeline/src/hook_flow.rs`)**: Zero `unsafe`, zero external deps, zero `Command::new`, `< 15ms` wall time with `PATH=""`, authorizing via `AdminAction::Hook -> PipelineResult<Executed> -> meter_and_seal -> StdoutWriter::emit` and appending `routing.jsonl` via `aice_telemetry::record_hook_routing_event`.
- **3-Lane Policy, `<= 80L` Slice Passthrough, Self-Teaching Denials & Swarm Fallback**:
  - `cli` mode silently rewrites simple governed `cat`/`grep` reads to `aice read`/`aice search`; `mode="mcp"` blocks translatable `cat`/`grep` shell reads (`mcp_mode_shell_io`) so MCP sessions use `aice_read`. Every opt-in `HookDecision::Deny` emits a compact 1-line self-teaching syntax cheat for the active mode (`Cli`/`Mcp`/`Both`) with zero hallucinated flags.
  - Break-even **`<= 80L` shell slices** (`sed -n 'A,Bp'`, `head -n N`, `tail -n N`, `cat f | head -n N` in `hook_rt_translate.rs` [297L]), unexpanded `$f` variables and read-only `for`/`if`/`while` loops (`hook_rt_shell.rs` [254L], `hook_rt_rewrite.rs` [264L]), tricky read-only pipelines/filters (`cat | jq`, `awk`, `grep -v`/`--glob`, `head -c`, `find -exec`, read-only `python3 -c`), and external/binary/disabled paths pass through cleanly (`allow` + `fallback` telemetry).
  - Swarm-safe `mode=mcp` fallback (`subagent_no_aice` in `hook_rt_subagent.rs`) lets subagents/swarm workers without MCP tools fall back cleanly to CLI/native paths while keeping main conversations and explicit MCP callers governed.
  - Governed raw shell writes (`>`, `>>`, `>|`, `&>>`, `tee`, `sed -i`/`-Ei`/`-ri`, `awk -i`, `perl -i`, `cp`, `mv`, `rm`, `dd of=`, `truncate`, `install`, `python -c`/`node -e`, incl. attached `-tDIR`, combined `-ft`/`-Dt` clusters, AND single-line `for`/`if`/`elif`/`else`/`while`/`!` loops via leading control-keyword stripping in `hook_rt_tokens.rs` [207L]) are **Hard-Blocked (`deny`)**, with traversal-hardened safe build/cache/temp exemptions (`target/`, `build/`, `dist/`, `node_modules/`, `__pycache__/`, `.pytest_cache/`, `*.tmp`, `*.o`, `/tmp/`, `$TMPDIR`).
- **Subagent detection (`hook_rt_subagent.rs`, `hook_rt_sqlite.rs`, `hook_rt_sqlite_wal.rs`)**: Inspects payload/env role fields first, then falls back to a pure-Rust zero-dep zero-unsafe read-only page-level SQLite v3 B-tree/overflow + committed `-wal` overlay reader for AGY `conversation_summaries.db` (no `160 MiB` file-size cap; traverses `conversation_summaries` rightmost-first up to `MAX_VISITED_PAGES = 16,384` skipping FTS tables; `WITHOUT ROWID`, encrypted/SQLCipher, or corrupt DBs fail safe to `false`).

### 6.3 Strict Slim 2-Tool MCP Contract (`aice mcp`)
- JSON-RPC 2.0 over NDJSON + `Content-Length` stdio framing (`initialize` negotiating `2024-11-05`..`2025-11-25` + `InitializeResult.instructions` with Tier-A pinned idioms `<= 150` BPE tokens, `notifications/initialized`, `tools/list`, `tools/call`), persistent `McpSessionState.seen_idioms` for Tier-B emit-once legends, and panic isolation via `catch_unwind`.
- `tools/list` exposes strictly `["aice_read", "aice_splice"]` with slim 1:1 **6 + 6** intent-first schemas (`659B` `CANONICAL_MCP_TOOLS_JSON` byte-exact with `build_tools_list_result()`; `aice_read`: `glob`, `lines`, `path`, `paths`, `search`, `symbol` — bare dir `path: "src/"`/`"."`/`{}` or bare `glob` routes to `find`, `search`+`glob` scopes search, `lines`/`symbol` slice verbatim; `aice_splice`: `code`, `delete`, `diff`, `dryRun`, `filePath`, `symbol` — `:sym:delete` / `:delete --force`, overwrite via `=== file:overwrite ===` in `code`, bare new `filePath`+`code` auto-creates), synced byte-for-byte across `mcp_schemas.rs` (`instructions.md` `<=300L`/`>300L`), `economics_reconcile.rs`, and `benchmarks/runner/arms.py`. `aice agents setup` registers `0o600` atomic `~/.gemini/config/mcp_config.json` + `~/.gemini/settings.json` and syncs the marker-bounded `GLOBAL_GEMINI_RULES_MARKDOWN` card (`256` exact `cl100k_base` BPE tokens, zero `Gate: aice.config.json`, prioritizing `:outline`/`search`/`symbol` + swarm CLI & opt-out fallbacks) into `~/.gemini/GEMINI.md` by default (deduplicating `~/.gemini/config/rules/aice.md`), alongside the 4 per-project Turn-First rule cards in `rules_markdown.rs` (all 5 cards strictly `<= 300` exact `cl100k_base` tokens: `cli=256`, `mcp=264`, `both=258`, `always_on=270`, `global_gemini=256`).
- Both `aice_read` and `aice_splice` enforce 1:1 strict JSON-RPC `-32602` rejection on unknown/conflicting/malformed keys, appending exact valid key lists and unambiguous hints (`"f"`/`"file"` -> `use 'path'` / `use 'filePath'`); MCP pre-tx governance/pipeline errors emit `ERR <file>:1:1 - <reason>`.

---

## 7. 11-Crate Acyclic DAG, Core Traits & Type-State Pipeline

### 7.1 5-Layer Acyclic Dependency Graph
Every dependency edge points strictly downward (`Layer k -> Layer < k`):

```text
Layer 4:  aice-cli             (-> pipeline, governance, telemetry)
Layer 3:  aice-pipeline        (-> all 9 other library crates)
Layer 2:  aice-batch-read      (-> governance, lang-registry, ast-engine, aice-ir, idioms, find-engine, telemetry)
          aice-batch-write     (-> governance, lang-registry, ast-engine, aice-ir, idioms)
Layer 1:  aice-find-engine     (-> governance, lang-registry)
          aice-telemetry       (-> governance, bpe-openai)
          aice-ast-engine      (-> lang-registry, tree-sitter, tree-sitter-language, 25 grammars)
          aice-aice-ir         (-> lang-registry, tree-sitter)
Layer 0:  aice-governance      (std only)
          aice-lang-registry   (std + core tree-sitter ABI only)
          aice-idioms          (std + bpe-openai only)
```

*(10 library crates + `aice-cli` = **11 workspace crates**. `aice-idioms` is audited by `idioms_crate_boundary_hygiene` for zero stdout, zero disk writes, zero subprocess spawns, and pure `std + bpe-openai` dependencies.)*

### 7.2 Core Trait Boundaries & Read-Only IR Scope
1. `LanguageAdapter` (`aice-lang-registry`): `id()`, `parse_cst()`, `extract_symbols()`, `extract_dependencies()`.
2. `AstSlicer` (`aice-lang-registry`): `slice_symbol()`, `slice_intra_block()`, `outline()`.
3. `AiceTranspiler` (`aice-aice-ir`): read-only `to_aice()` (`decompile` + `printer` + `printer_guard` [186L] + `printer_guard_span` [125L] [`print_aice_guarded_items`, `print_aice_guarded_detailed`] + `parser` + dep-free `ir_quality_guard_with` / `ir_emit_gate_with` / `ir_emit_gate_assembled_with` [`<= 0.85x` emit inside `<= 1.10x` ceiling], returning `TranspileOutcome::UnsupportedPassthrough` ONLY for `LanguageId::PlainText`). `to_native()`, `compile/`, and `hybrid_lower*`/`hybrid_lex*` are removed.
4. `SyntaxFirewall` (`aice-lang-registry`): `verify()` and `verify_incremental()` (covering all 32 languages + `LanguageId::Aice` + zero-dep `.vue`/`.svelte`/`.astro` SFCs via `firewall_sfc.rs`/`firewall_sfc_scan.rs`) — **zero `force` parameter** at the trait signature level.
5. `PipelineExecutor` (`aice-pipeline`): `execute_read`, `execute_write`, `execute_find`, `execute_search`, `execute_admin`, plus `hook_flow::run_agents_hook` authorizing via `AdminAction::Hook` and emitting exclusively through `PipelineResult<Executed> -> meter_and_seal -> StdoutWriter::emit`.

### 7.3 Compile-Time Type-State Seals
- `Governed` and `AdminGoverned` (`aice-governance::typestate`) have private `_sealed: ()`, private fields, and are `!Clone`.
- `Executed` (`aice-pipeline::state`) and `MeteredOutput` (`aice-pipeline::seal`) have private `_sealed: ()` and zero `pub` fields; `meter_and_seal` accepts solely `PipelineResult<Executed>`, and `seal_verify_output` requires `&AdminGoverned`.

### 7.4 Standalone Companion Dashboard (`tools/aice-monitor/`, Outside `crates/*`)
- **Strict Isolation from Core Workspace**: `tools/aice-monitor/` declares its own `[workspace]` and depends directly on `crates/aice-telemetry` + `crates/aice-governance` (zero duplicated parsing/storage, zero prohibited crates, zero `unsafe`, `11` `.rs` files max `298L`), keeping the core `aice` binary daemon-free and socket-free.
- **Zero-Idle-CPU HTTP/1.1 Server (`server.rs` [149L], `http.rs` [298L], `router.rs` [99L], `api.rs` [289L], `api_bulk.rs` [232L])**: Binds strictly to loopback `127.0.0.1:3131` by default (rejecting non-loopback without explicit opt-in), uses blocking `TcpListener::accept()` (`0.000%` idle CPU) with a 16-worker bounded pool (`64`-slot queue), detached read-only `aice-warmup` thread (`spawn_cache_warmup`, `3.22ms` mid-warmup `SIGTERM` shutdown), `SharedTelemetryCache` lock-free concurrent reads, DNS-rebinding `Host` & cross-origin `Origin`/`Referer` `403` guards, traversal `400` guards, body/header limits (`413`/`431`), and strict CSP + `nosniff`.
- **API & Zero-Build Embedded Web UI (`web/{index.html,styles.css,app.js}`, `0` `innerHTML`)**: Exposes `/api/health`, `/api/problems` (with `version`/`window`/`since_ms` filters), `/api/problems/<id>?offset=&limit=` (clamped `<= 500`, `hide_ephemeral=1` default + full filter forwarding), `/api/problems/<id>/brief.md` (1:1 filter parity, `0` `/tmp/` leaks), `PATCH`/`POST /api/problems`, `POST /api/problems/bulk-solve` (CSRF/method-guarded pre-version archival + auto-reopen on regression), `/api/projects`, `/api/projects/detail?root=` (`~14ms`), and slim `/api/stats` (`~46.6 KB`, `-75.3%`, `hide_ephemeral=1` default). Renders AICE-gated detectors + `client_mcp_error`, Honest Economics Distribution (`NET-POSITIVE (HIGH SPLICE ERR)`, 14/14 parity with `aice gain --json`), aligned project pills, `statsReqSeq`-guarded async loading, System Health & `500 / N` History Coverage banners, and Mini Turn Replays. Managed on Linux via `tools/aice-monitor/install-service.sh` (`systemd --user`, `MALLOC_ARENA_MAX=2`).

---

## 8. Verified Parser Routing Table (25 `tree-sitter` Crates -> 28 Active `LanguageFn` + Original Rust RD Parsers)

Empirically verified against `tree-sitter = "0.27.2"` + `tree-sitter-language = "0.1.9"` with zero C linker symbol collisions (dead `GrammarSlot::MarkdownInline` / `INLINE_LANGUAGE` removed):

| Domain | Language / Format | Crate / Parser Strategy | `LanguageFn` Symbol / RD Parser Scope |
|---|---|---|---|
| R5 | JSON / JSONC | `tree-sitter-json = "0.24.8"` | `tree_sitter_json::LANGUAGE` (+ JSONC trailing-comma/comment handling) |
| R5 | YAML | `tree-sitter-yaml = "0.7.2"` | `tree_sitter_yaml::LANGUAGE` |
| R5 | TOML | `tree-sitter-toml-ng = "0.7.0"` | `tree_sitter_toml_ng::LANGUAGE` |
| R5 | Markdown | `tree-sitter-md = "0.5.4"` | `tree_sitter_md::LANGUAGE` |
| R5 | HTML | `tree-sitter-html = "0.23.2"` | `tree_sitter_html::LANGUAGE` |
| R5 | CSS | `tree-sitter-css = "0.25.0"` | `tree_sitter_css::LANGUAGE` |
| R5 | XML / DTD / SVG | `tree-sitter-xml = "0.7.0"` | `tree_sitter_xml::LANGUAGE_XML`, `LANGUAGE_DTD` |
| R5 | Shell / Bash | `tree-sitter-bash = "0.25.1"` | `tree_sitter_bash::LANGUAGE` |
| R5 | Rust | `tree-sitter-rust = "0.24.2"` | `tree_sitter_rust::LANGUAGE` |
| R5 | TypeScript / TSX | `tree-sitter-typescript = "0.23.2"` | `LANGUAGE_TYPESCRIPT`, `LANGUAGE_TSX` |
| R5 | JavaScript | `tree-sitter-javascript = "0.25.0"` | `tree_sitter_javascript::LANGUAGE` |
| R5 | Python | `tree-sitter-python = "0.25.0"` | `tree_sitter_python::LANGUAGE` |
| R5 | Go | `tree-sitter-go = "0.25.0"` | `tree_sitter_go::LANGUAGE` |
| R5 | C | `tree-sitter-c = "0.24.2"` | `tree_sitter_c::LANGUAGE` |
| R5 | C++ | `tree-sitter-cpp = "0.23.4"` | `tree_sitter_cpp::LANGUAGE` |
| R5 | C# | `tree-sitter-c-sharp = "0.24.0"` | `tree_sitter_c_sharp::LANGUAGE` |
| R5 | Java | `tree-sitter-java = "0.23.5"` | `tree_sitter_java::LANGUAGE` |
| R5 | Kotlin | `tree-sitter-kotlin-ng = "1.1.0"` | `tree_sitter_kotlin_ng::LANGUAGE` |
| R5 | Dart | `tree-sitter-dart = "0.3.0"` | `tree_sitter_dart::LANGUAGE` |
| R5 | PHP | `tree-sitter-php = "0.25.2"` | `LANGUAGE_PHP`, `LANGUAGE_PHP_ONLY` |
| R5 | Ruby | `tree-sitter-ruby = "0.23.1"` | `tree_sitter_ruby::LANGUAGE` |
| R5 | Twig | Original Rust RD (`<= 300L`) | Full `{{ ... }}` / `{% ... %}` / `{# ... #}` tag/block balance + HTML inner parse |
| R6 | ANSI SQL | `tree-sitter-sequel = "0.3.13"` | `tree_sitter_sequel::LANGUAGE` |
| R6 | PostgreSQL / PL/pgSQL | `tree-sitter-sequel = "0.3.13"` + Rust RD | `$$` dollar-quoted bodies, `DECLARE..BEGIN..EXCEPTION..END`, triggers/views/CTEs |
| R6 | MySQL / MariaDB | `tree-sitter-sequel = "0.3.13"` + Rust RD | `DELIMITER //`, `CREATE PROCEDURE/EVENT`, backtick DDL |
| R6 | SQLite | `tree-sitter-sequel = "0.3.13"` + Rust RD | `PRAGMA`, `WITHOUT ROWID`, `STRICT`, `ON CONFLICT (...) DO UPDATE` |
| R6 | T-SQL / SQL Server | Original Rust RD/Pratt (`<= 300L`) | `GO` batches, `[bracket]` idents, `TOP`, `@vars`, `BEGIN TRY..CATCH`, `CREATE PROC` |
| R6 | DB Migrations | Original Rust RD splitter (`<= 300L`) | Flyway (`V*__*.sql`), Goose (`-- +goose Up/Down`), dbmate (`-- migrate:up/down`), Alembic |
| R6 | Prisma | `tree-sitter-prisma-io = "1.6.0"` | `tree_sitter_prisma_io::LANGUAGE` |
| R6 | GraphQL | `tree-sitter-graphql = "0.3.0"` | `tree_sitter_graphql::LANGUAGE` |
| R6 | Cypher | `tree-sitter-cypher = "0.2.6"` + Rust RD | `tree_sitter_cypher::LANGUAGE` + strict clause-order & pattern RD validator |
| IR | `.aice` | Original Rust structural firewall (`firewall_aice.rs`) | Lexical/structural pre-write validation for `.aice` files |
| SFC | `.vue`, `.svelte`, `.astro` | Zero-dep SFC block scanner (`firewall_sfc.rs`, `firewall_sfc_scan.rs`) + bundled `ParserPool` | Validates `<script>` (`ts`/`tsx`/`js`), plain `<style>` (`css`), Vue `<template>` (`html`), Astro `---` frontmatter (`ts`) with exact remapped `file:line:col`; skips preprocessors (`scss`/`sass`/`less`/`pug`) & Svelte/Astro template control flow |
| Fallback | `PlainText` | None (`LanguageId::PlainText`) | `TranspileOutcome::UnsupportedPassthrough` (still governed, sliced, metered; emits `[PlainText: binary/size checked; no AST grammar]` on commit) |

---

## 9. Step 30 Verified Module Delta & Proof Snapshot (`0d3fcfd`, `v0.9.63`)

All **665/665** production `.rs` files across the 11 workspace crates plus **12/12** standalone `tools/aice-monitor/src/*.rs` files stay strictly `<= 300L` (max `300L` workspace / `298L` monitor, `1,743L` monitor total, zero `unsafe`, zero prohibited deps, `0` strict Clippy warnings, **`1,021/1,021`** workspace `--release` + **`22/22`** debug & release monitor Rust tests, `8/8` `anti_bypass_audit`, `2/2` `modularity_gate`, `walker_perf` `10/10 <= 6.0ms`, `262/262` E2E, `156/156` `HOLDOUT_LOCK.sha256`, `4/4` `verify_parity.py`, `v0963-auditor VERDICT: PASS #162`). Key Step 30 modules:

| Module | Lines | Role |
|---|---:|---|
| `crates/aice-batch-read/src/render_single.rs` / `renderer.rs` / `inline_cap.rs` | `285` / `296` / `293` | Zero unread whole-file waste billing on read/selector errors, zero truncation savings inflation across read/discovery/search (`rn <= a1`, `rs <= 0`), exact `sel:*` flags (`working_specs`) |
| `crates/aice-governance/src/config_discovery.rs` | `293` | 4-pass `.git` / Cargo `[workspace]` project-root resolution rejecting `node_modules/`, `tests/*/fixtures/`, and bare `$HOME` marker roots |
| `crates/aice-telemetry/src/economics.rs` / `economics_reconcile.rs` / `version_timeline.rs` | `289` / `275` / `149` | Exact `0`-diff additive token economics (`measuredSystemicTaxCl100k` + `modeledReplayTaxCl100k`, `SUM(projects)==GLOBAL`, `SUM(byCommand)==GLOBAL`, `neutralCallsCount`), `VersionTimeline` inference from `gains.jsonl` |
| `crates/aice-telemetry/src/problems_scope.rs` / `problems_filter_ext.rs` / `project_filter.rs` / `problems_stats_json.rs` | `268` / `261` / `263` / `286` | Unified `evaluate_bulk_solve_candidates` (global active-issue guard + project-exclusive archival), `StatsFilterExt` / `ProblemQueryOptions`, memoized `ProjectFilterMatcher` (`29–34ms` `/api/stats?project=...`) |
| `crates/aice-telemetry/src/patterns_transcript.rs` / `patterns_transcript_rules.rs` | `296` / `269` | Zero-fabrication detector precision (`extra_turns == 0` on ledger rows, `pat:session_anomaly` Stats-only, `24h` `spill_recovery_turn` `2 -> 0`, `duplicate_file_read` `11 -> 8`) |
| `tools/aice-monitor/src/api.rs` / `api_bulk.rs` / `api_format.rs` / `api_preview.rs` / `static_assets.rs` | `283` / `264` / `207` / `54` / `37` | Full filter consistency across all endpoints, 1:1 scoped bulk-solve preview & apply (`skippedSharedCrossProjectCount`), embedded `/favicon.svg` (`762B`) + `/favicon.ico` (`1,139B`, `405` on non-GET/HEAD) |

- **Step 30 Truth & Monitor Headline (`0d3fcfd`, `v0.9.63`, `#158` + `#162 VERDICT: PASS`):** **`0`-diff additive economics** across all 6 scopes, `wasted_tokens` `-99.14%` / `extra_turns` `-91.71%` on live-copied telemetry, `0` `pat:*` on `11` `0`-AICE projects, canonical `.git`/workspace rollup (`aice` & `ovh` `1` project each), safe scoped bulk-solve (`0` cross-project wipeout), `/api/stats?project=aice` **`29.23–34.19ms`**, `/api/projects/detail(ada)` **`24.22–31.37ms`**, `0.0000%` idle CPU, `132 MiB` RSS, `3.29ms` mid-warmup `SIGTERM`, embedded SVG+ICO favicon, `412/412` modal->drawer pairs, `0` Playwright errors. *(Preserved `v0.9.62` `ba84408` live LLM proof: `152/152` PASS, `0/430` MCP spills, `0/434` CLI spills, `0` AICE `output.txt`, `HO33–HO34` MCP `+13.0%` / `HO30–HO32` CLI `+16.1%`, Stress Arena `21/21` Pass BOTH CLI & MCP — NOT re-run on `0d3fcfd`.)*
- **Disproof & Limitations (see [`SPEC.md`](../SPEC.md) §4 Step 28 verbatim):** `63/932` wrapped CLI calls exceeded `9,600 B` (`9,630–10,074 B`, `0` `output.txt`, zero wrapper/CRLF headroom); CLI `aice read crates/` times out `>60s` (use `aice find crates/`, `50ms`); without `MALLOC_ARENA_MAX=2` under concurrent telemetry writes `aice-monitor` RSS hit `472.6 MiB`; `HO16–HO26` had `64/66` parity, `HO18` CLI `r2` `FAIL_ORACLE`, Claims 1/3/6 `NOT PROVEN`, and negative holdouts `HO25` MCP `-10.4%`, `HO26` MCP `-6.1%`, `HO34` MCP `-8.0%` / CLI `-4.1%`; `5/19` Wave 2 targets, non-Gemini models, `gemini_aice_both`, non-Linux hosts, and `Linger=no` pre-login cold boot remain `NOT RUN` / `UNVERIFIED`.
