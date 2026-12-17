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
     -> aice_pipeline::meter_and_seal (or seal_verify_output(&AdminGoverned))
   MeteredOutput
     -> aice_pipeline::StdoutWriter::emit
   ```
   `StdoutWriter::emit` (`crates/aice-pipeline/src/writer.rs`) is the **sole** stdout sink in the workspace.
2. **Intent-First Philosophy**: AI states *what* it needs; AICE owns *how*, token budgets, density adaptation, formatting, and unbypassable safety. Dead switches, fake toggles, and micromanagement flags are removed rather than left dormant.
3. **Default AICE IR on Read, Native-Only on Write**: All 32 AST-parsed languages and database dialects transform to compact AICE IR on read (`ir_quality_guard` auto-falls back to native if `raw "`/`directive "` overhead exceeds `1.10x`; `--raw` provides a verbatim native + zero-git escape hatch). `LanguageId::PlainText` yields `TranspileOutcome::UnsupportedPassthrough` while still traversing governance, line/range/search slicing, batch framing, and honest BPE telemetry. All writes are **100% native-only** (auto-expanding active `$idiom(...)` macros before `SyntaxFirewall`); legacy IR-to-native compilation (`compile/`, `hybrid_lower*`, `to_native`) is eliminated.
4. **Zero Prohibited Dependencies & Enforced MSRV (`1.89`)**: Strictly Rust `std` + `tree-sitter = "0.27.2"` + `tree-sitter-language = "0.1.9"` + 25 pure-C `tree-sitter-*` grammar crates + `bpe-openai = "0.3.2"`. Zero `clap`, `serde`, `serde_json`, `sqlparser`, `pg_query`, `graphql-parser`, `regex`, `ignore`, `toml`, or `tiktoken-rs` (`tests/integration/anti_bypass_audit.rs`). All 11 crates inherit `rust-version = "1.89"` and Rust Edition `2024`.
5. **Hard Modularity Gate (`<= 300` Lines)**: Every `.rs` source file under `crates/*/src/**` across all 11 crates MUST stay `<= 300` lines, enforced by `tools/check_line_limits.py` and `tests/integration/modularity_gate.rs`.
6. **Two Audited Subprocess Boundaries**: Only two modules in the workspace may invoke `std::process::Command` (`tests/integration/anti_bypass_audit.rs`):
   - `crates/aice-cli/src/cmd_verify.rs` — opt-in `aice verify` build/test runner (never reachable from `read`/`search`/`find`/`splice`/`mcp`, bounded to `2 MiB` RAM capture + idle-output watchdog).
   - `crates/aice-ast-engine/src/git_meta.rs` — read-only literal `Command::new("git")` + `"--no-pager"` (zero shells, zero spawns outside git repos, `150ms`/`350ms` timeout with kill).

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
| `read` | `context`, `ctx` | `<targets...>` | Turn-First 4Q context frame (`Q1` rank/symbol + Hybrid Git, `Q2` cross-lang bridges, `Q3` default AICE IR + `ir_quality_guard`, `Q4` `also-in` siblings). Bare files `<= 120L` inline; `> 120L` auto-outline; explicit `file:Lstart-Lend` & `file:Symbol` ALWAYS return exact source lines. Bare `dir/` auto-lists tree. Core flags: `-s`/`--symbol <SEL>`, `--lines`/`--range <R>`, `--json`. Human/diagnostic overrides: `--outline`, `--outline-target`, `--full`, `--raw`, `--ir`, `--compact`/`--no-compact`, `--no-types`, `--deps`/`--no-deps`, `--callers`/`--no-callers`, `-d`/`--depth <N>`, `-C`/`--context <N>`, `--max-tokens <N>`, `--stats`. (`--search` and `--files`/`--filesOnly` are retired on `read` — use `aice search` / `aice find`.) |
| `search` | `grep` | `<pattern> [targets...]` | 4-tier ranked **smart-case** search (all-lowercase = case-insensitive, any uppercase = case-sensitive; invalid regex safely falls back to literal match) with **density-adaptive output** (`1–5` files: enclosing AST symbol + rich snippet; `6–20` files: compact ranked snippets with line numbers; `>20` files: budgeted file list + hit counts + auto-selection header) capped to `8.8 KB`. Core flags: `-f`/`--file <TARGET>`, `-s`/`--symbol <SEL>`, `-e`/`--regexp`/`-p`/`--pattern`/`--search <PAT>`, `--json` (human overrides: `--full`, `--max-tokens <N>`, `--stats`). Common reflexive `grep` habit flags (`-n`, `-r`/`-R`, `-E`, `-H`, `-i`, `-F`, `-l`, `-C`, `-A`, `-B`) are silently absorbed/translated without advertising them to AI. |
| `find` | `tree` | `[pattern] [targets...]` | Parallel ignore-aware walker + binary probe + trigram/AST fuzzy ranking. Supports `-d`/`--depth <N>`, `-e`/`--ext <EXT>`, `-type`/`--type`/`--kind <d\|f>`, `-p`/`--pattern`/`--name`/`--glob <PAT>`, `--path <TARGET>`, `--search <PAT>`, `--full`, `--max-tokens <N>`, `--json`. |
| `splice` | `write` | `[path] [symbol]` | **Auto-stdin** via `std::io::stdin().is_terminal()` (piped/heredoc `aice splice << 'EOF'` works automatically; interactive TTY with no payload errors cleanly; hidden `--stdin` silently tolerated). Unified intent-first auto-create & auto-doc-preservation. Native-only writes with `$idiom(...)` expansion before unbypassable `SyntaxFirewall` + per-file atomic **partial-commit** (`0`/`1`/`2`). Flags: `-f`/`--file <PATH>`, `-s`/`--symbol <SEL>`, `-c`/`--code <CODE>`, `--from <FILE>`, `-d`/`--delete [SEL]`, `--insert-after <SEL>`, `--insert-before <SEL>`, `--edits <JSON_OR_FILE>`, `--batch <JSON_OR_FILE>`, `--create`, `--overwrite`, `--force` (`>25L` overwrite/truncation only; NEVER bypasses `SyntaxFirewall`), `--dry-run`, `--diff`, `--json` (human override: `--no-preserve-docs`, prefer `@replace-docs` in heredoc). Retired: `--in-place`, `-t`/`--template`, `-b`/`--body`. |
| `verify` | — | `[--] <cmd...>` | Opt-in lossless-on-failure build/test runner: preserves exact child exit code & failure diagnostics (`8,000 B` head-first), compacts noisy passing output, bounds RAM capture to `2 MiB` (head + rolling tail), idle-output watchdog (`-t`/`--timeout <SEC>`, default `60s`, exit `124`), `-c`/`--command <CMD>`, `--raw` verbatim pass-through. |
| `doctor` | — | `[dir]` | `< 50ms` read-only, zero-subprocess 6-check health diagnostics (`binary_path`, `mcp_smoke`, `workspace_config`, `agents_rules`, `agent_setup` incl. stale `--hook=nudge\|strict` warnings, `telemetry_ledger` tail-sampled at `64 KiB` on `> 256 KiB` ledgers). Supports `--json`. |
| `enable` | — | `[dir]` | Writes `"enabled": true` + surface `mode` (`--mode cli\|mcp\|both`, default `cli`) in `aice.config.json`, strips legacy ghost keys, and syncs `<= 300`-token `AGENTS.md` (incl. Tier-A pinned idioms `<= 150` BPE tokens; `-f`/`--force` for `> 22 KB` files; `--claude-md` opt-in, `--json`). |
| `disable` | — | `[dir]` | Sets `"enabled": false`, strips legacy ghost keys, and cleanly removes AICE rule blocks (`--json`). |
| `config` | `status` | `[dir]` | Strictly **read-only** project config & governance inspection (`--json`). Duplicate `--enable`/`--disable`/`--force` flags are retired (use `aice enable`/`disable`). |
| `agents` | — | `<status\|setup\|remove>` | Wires strict 2-tool MCP + optional `PreToolUse` active-hook script (`--hook=off\|active`; legacy `--hook=nudge\|strict` CLI values retired while `setup` auto-migrates existing legacy hook strings to `active`). Flags: `-a, --agent <NAME>`, `--all`, `--global-rules`, `--no-global-rules`, `--hook <off\|active>`, `--json`. |
| `gain` | `gains`, `stats`, `telemetry` | `[project]` | Honest signed `bpe-openai` telemetry dashboard, rule break-even, repeat-read audit, and routing stats (`-p <PROJ>`, `--unique`, `--all`, `--json`, `--reset -y`). Misleading `-i`/`--interactive` flag retired. |
| `analyze` | — | `[project]` | Post-session transcript reconciliation, Context Replay Token Tax audit, symlink-escape-protected root scan, and multi-line boilerplate `"idiomCandidates"` discovery (`-p <PROJ>`, `--transcripts-dir <DIR>`, `--json`). |
| `mcp` | — | — | Persistent stdio JSON-RPC 2.0 server exposing strictly `aice_read` and `aice_splice` (`--generate-schemas [DIR]`). |
| `benchmark` | `bench` | — | In-process multi-language AICE IR & BPE benchmark suite (`--json`, `--markdown`). |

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
- **Canonical modifiers ONLY** (enforced in lockstep by `aice-governance/src/heredoc_targets.rs` and `aice-batch-write/src/stream_header.rs`):
  - Target modes: `:delete`, `:overwrite`, `:create`, `:eof`
  - Directives: `@replace-docs` (disables auto-doc-preservation), `@clone(<sym>)`, `--force`
  - **Removed legacy aliases** (rejected cleanly): `(delete)`, `-d`, `--delete`, `(overwrite)`, `--overwrite`, `(create)`, `--create`, `(force)`, `@strip-docs`, `@drop-docs`, `(clone <sym>)`.
- **Non-header guards**: Lines of `>= 7` `=` (`=======`) are literal dividers; indented `=== ... ===` lines remain literal body text when unindented headers exist; header scanning suspends inside Markdown code fences, `<<< ... >>>` hunks, and triple-quoted strings.

### 4.2 Contextual Hunks (`<<< ... === ... >>>`) & 5-Tier Matching
- Line-anchored `<<<` starts search block, `===` switches to replacement block, `>>>` closes hunk; automatic gutter stripping removes `N│ ` and `L?N: ` prefixes while preserving first line-number hint for exact-line tiebreaking.
- 5 ordered matching tiers within target scope: (1) exact line slice, (2) unique inline single-line match, (3) base-indentation-stripped (`dedent`) with blank-line parity, (4) line-trimmed match, (5) unique multi-line / interior whitespace normalized (`SyntaxFirewall`-gated for single-line inline collapse). Ambiguous (`> 1`) or `0` matches abort cleanly with closest context.

### 4.3 Native-Only Enforcement, `$idiom(...)` Expansion & Partial-Commit (`0`/`1`/`2`)
- **Native-only writes**: Full AICE IR payloads on write are explicitly rejected with native-only guidance; active `$idiom(...)` macros from `.aice-idioms.json` auto-expand to native code before `SyntaxFirewall`.
- **Half-open `:L` guard**: Rejects inclusive `:Lstart-Lend` off-by-one replacements that would silently delete `Lend`.
- **Per-file atomic partial-commit**:
  1. Resolve & patch all targets in memory; expand `$idiom(...)`; run `SyntaxFirewall::verify` (or `verify_incremental`) on every candidate buffer (`--force` NEVER bypasses `SyntaxFirewall` or binary guard).
  2. Commit each valid file independently via mode-preserving `O_CREAT|O_EXCL` sibling `.tmp -> rename` under per-UID `0700` private lock dirs with bounded `try_lock()` (`5s` timeout); leave invalid/failing files byte-identical on disk.
  3. **Locked exit codes**:
     - `0`: All target files written (`OK N/N (±Xt)`).
     - `1`: Partial commit (`>= 1` valid file written, `>= 1` rejected) — emits `PARTIAL K/N written`, per-file `OK` / `ERR <file>:<line>:<col>` + `│` context, JSON `writtenFiles`/`failedFiles`, meters written files, and sets MCP `isError: true`.
     - `2`: Zero files written (all targets failed or single-file rejection).

---

## 5. Honest `bpe-openai` Telemetry Schema (`aice-telemetry`)

- **Ledgers**: `gains.jsonl`, `errors.jsonl`, and `routing.jsonl` under `${AICE_HOME:-~/.aice}/telemetry/` (overrideable via `AICE_TELEMETRY_PATH`, `AICE_TELEMETRY_DIR`, `AICE_TELEMETRY_ERRORS_PATH`, `AICE_ROUTING_TELEMETRY_PATH`). Ephemeral temp roots (`/tmp`, `/var/tmp`, `swarm-*`) without explicit env overrides never pollute global telemetry.
- **Exact BPE counting**: `n1`/`a1` use `bpe_openai::cl100k_base().count(...)`; `n2`/`a2` use `bpe_openai::o200k_base().count(...)`. Zero `chars/4` heuristics, zero clamping of negative deltas, and 100% of emitted `MeteredOutput` stdout is metered.
- **Cold-start & large-ledger bounds**: Admin/help/version paths never initialize `bpe-openai` (`< 3 ms`); `aice doctor` tail-samples the trailing `64 KiB` on ledgers `> 256 KiB` (`< 50 ms`, zero writes).

---

## 6. Clean Config Contract, Active Hooks & Slim 2-Tool MCP (`aice-governance`, `aice-cli`)

### 6.1 Configuration Discovery & Lean Schema (`aice.config.json`)
- Discovery walks upward checking `aice.config.json`, `.aicerc`, `.aice-build`, `package.json`, `composer.json`, `Cargo.toml`, `go.mod`, `pyproject.toml`, `.git`, stopping at `$HOME`, system temp dirs, or blocked system roots (`/`, `/etc`, `/mnt/<drive>`, `/mnt/<drive>/Windows`).
- Precedence: `aice.config.json` -> `.aicerc` -> `package.json#aice` (JSONC comments stripped). Project idioms load from `.aice-idioms.json` (plus legacy `"idioms"` / `"idiomsEnabled"` compatibility).
- Active `AiceConfig` struct fields: `enabled: bool` (default `true`), `surface_mode: AiceSurfaceMode` (JSON key `"mode": "cli" | "mcp" | "both"`, default `"cli"`), `idioms_enabled: bool` (default `false`), `idioms_config_path: Option<PathBuf>`, `allowed_read_roots: Vec<PathBuf>` (JSON key `"allowedReadRoots": [...]`), `extra_fields: BTreeMap<String, JsonValue>`.
- **Retired config ghosts**: `AiceMode` (`"side-by-side"`, `"isolated"`, `"twinless"`), `isolated`, `targetLanguage`, `watermark`, `sourceDir`, `outDir` are removed from `AiceConfig`. Legacy user JSON files containing them remain safely tolerated on load via `extra_fields` and are stripped cleanly by `strip_legacy_keys` during `aice enable`/`disable`. `.aice-build` stays in `DEFAULT_IGNORED_DIRS`.
- **Binary guard**: `BINARY_EXTENSIONS` + `8,192 B` NUL/UTF-8 probe + `2 MiB` max text size (streaming bounded read on `> 512 KiB` files; writes fail closed).

### 6.2 Safe Active-Hook Pass-Through (`--hook=active`)
- `aice agents setup --hook=active` installs mode-`0755` zero-dep `<agent_home>/.aice/hooks/pre_tool_use.py` into `~/.gemini/config/hooks.json` (`aice-guard`) and `~/.claude/settings.json` (never writing `mcpServers` into `~/.claude/settings.json`).
- Routes simple governed reads/searches to AICE (silently translating reflexive `grep` habit flags), allows untranslatable read-only pipes/redirects/filters (`cat | jq`, `awk`, `grep -v`/`--glob`, `head -c`, `find -exec`, read-only `python3 -c`) and external/binary/disabled paths with `routing.jsonl` fallback telemetry, and denies governed shell write redirects (`echo bad > governed.rs`).

### 6.3 Strict Slim 2-Tool MCP Contract (`aice mcp`)
- JSON-RPC 2.0 over NDJSON + `Content-Length` stdio framing (`initialize` negotiating `2024-11-05`..`2025-11-25` + `InitializeResult.instructions` with Tier-A pinned idioms `<= 150` BPE tokens, `notifications/initialized`, `tools/list`, `tools/call`), persistent `McpSessionState.seen_idioms` for Tier-B emit-once legends, and panic isolation via `catch_unwind`.
- `tools/list` exposes strictly `["aice_read", "aice_splice"]` with slim 1:1 **6 + 6** intent-first schemas (`aice_read`: `glob`, `lines`, `path`, `paths`, `search`, `symbol` — bare dir `path: "src/"`/`"."`/`{}` or bare `glob` routes to `find`, `search`+`glob` scopes search, `lines`/`symbol` slice verbatim; `aice_splice`: `code`, `delete`, `diff`, `dryRun`, `filePath`, `symbol` — overwrite via `=== file:overwrite ===` in `code`, bare new `filePath`+`code` auto-creates), synced byte-for-byte across `mcp_schemas.rs`, `economics_reconcile.rs`, and `benchmarks/runner/arms.py`.
- Both `aice_read` and `aice_splice` enforce 1:1 strict JSON-RPC `-32602` rejection on unknown keys.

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
3. `AiceTranspiler` (`aice-aice-ir`): read-only `to_aice()` (`decompile` + `printer` + `parser` + `ir_quality_guard`, returning `TranspileOutcome::UnsupportedPassthrough` ONLY for `LanguageId::PlainText`). `to_native()`, `compile/`, and `hybrid_lower*`/`hybrid_lex*` are removed.
4. `SyntaxFirewall` (`aice-lang-registry`): `verify()` and `verify_incremental()` (covering all 32 languages + `LanguageId::Aice`) — **zero `force` parameter** at the trait signature level.
5. `PipelineExecutor` (`aice-pipeline`): `execute_read`, `execute_write`, `execute_find`, `execute_search`, `execute_admin`.

### 7.3 Compile-Time Type-State Seals
- `Governed` and `AdminGoverned` (`aice-governance::typestate`) have private `_sealed: ()`, private fields, and are `!Clone`.
- `Executed` (`aice-pipeline::state`) and `MeteredOutput` (`aice-pipeline::seal`) have private `_sealed: ()` and zero `pub` fields; `meter_and_seal` accepts solely `PipelineResult<Executed>`, and `seal_verify_output` requires `&AdminGoverned`.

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
| Fallback | `PlainText` | None (`LanguageId::PlainText`) | `TranspileOutcome::UnsupportedPassthrough` (still governed, sliced, and metered) |
