![AICE — AI Context Engine](assets/aice-banner.jpg)

# AICE: 100% Rust AI Co-Engine & Atomic Multi-Language AST Splicer

[![Version: 0.9.65](https://img.shields.io/badge/Version-0.9.65-00bcd4.svg)](https://github.com/forart82/aice/releases)
[![Author: @forart82](https://img.shields.io/badge/Author-%40forart82-181717.svg?logo=github)](https://github.com/forart82)
[![GitHub Stars](https://img.shields.io/github/stars/forart82/aice?style=social)](https://github.com/forart82/aice/stargazers)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Rust Edition 2024](https://img.shields.io/badge/Rust-Edition_2024-orange?logo=rust)](Cargo.toml)
[![Tests Passing](https://img.shields.io/badge/Tests-1055_Rust_%7C_26_Monitor_%7C_262%2F262_E2E-brightgreen)](tests/)

> **Turn-First & Intent-First AICE (`v0.9.65`, verified on `5c46872` + preserved `v0.9.62` `ba84408` live proof) — a zero-runtime-dependency, zero-`python3`, 100% pure-Rust native Linux binary with zero-config global activation (`aice.config.json` opt-out only), a unified 4-question context frame with `<= 200ms` enrichment deadline on BOTH `read` and `search` (skipping AST indexing on non-code hits, skipping `// git:` on `PlainText` reads, & gating `// git:` to `>= 2`-commit/dirty code files), qualified-path exact-basename & ordered segment-subsequence fuzzy path resolution, verbatim Markdown slices & minimal `:Lstart-Lend` framing, selective per-block `<= 0.85x` exact `cl100k_base` BPE-guarded edit-transparent AICE IR inside a hard `<= 1.10x` ceiling, `> 300L` auto-outline with `<= 80L` short-file compaction guard, unconditional `8,800 B` MCP cap + `8,800 B` agent CLI & small-batch cap (zero `--full` spill bait in coding-agent envs, parallel `<= quota` continuation chunks `next: ... | parallel: ...`, `--full`/`--raw` uncapped), CLI bare-directory & `<dir>/:files` discovery, non-empty 0-match MCP/CLI diagnostics + case-insensitive glob fallback, pure-Rust `(?i)`/`(?m)` regex & `--glob`/`:outline` parity, zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` + universal `ERR <file>:<line>:<col>`, auto-stdin (`--from -`/`/dev/stdin`) partial-commit splices (`0`/`1`/`2`, incl. malformed headers) with `:L`-scoped Tier-9 RAM-only IR-assisted `<<< old >>>` matching & surface-aware `:sym:delete`/`:delete --force`, opt-in project idioms, Rule 10 `--hook=off` default with opt-in pure-Rust self-teaching hooks (`<= 80L` slice & `$f`/read-only loop passthrough, expected-external routing precision, swarm no-MCP fallback, Hard-Block shell-write guards incl. single-line loops), priority `aice verify` (`8 KB` / `2 MiB` RAM cap), honest zero-fabrication `bpe-openai` additive telemetry (`0`-diff CLI-vs-Web reconciliation, `.git`/workspace root rollup, ephemeral routing guard, detector precision D1–D8 + persistent full-history transcript index `transcript_index.v1.jsonl` `v:3`, zero-hiding Complete-Log engine & exports with 100% HTTP 200 problem links) + optional standalone pure-Rust `tools/aice-monitor/` 3-tab dashboard (`127.0.0.1:3131`, Complete Log tab with filter-stable badge, explicit `Regressed (Subset of Open)` & open-only KPI clarity, scoped `benignErrors` parity, zero-hiding drawer/stats, safe scoped bulk-solve, `< 20ms` project stats & detail, vivid violet ECG pulse SVG+ICO favicon), and strictly 14 CLI commands / slim 2-tool MCP (`6 + 6` keys, `659B`).**

![How AICE Works](assets/aice-workflow.svg)

---

## ⚡ What Is AICE? (In 30 Seconds)

AI coding agents burn most of their token quota in two invisible ways:
1. **Context Bloat**: Stuffing entire 1,000-line files into chat history — where every wasted line gets **replayed across subsequent turns** and pushes your session into the compaction wall early.
2. **Edit Repetition**: Re-emitting unchanged `Target` blocks or rewriting large files during edits, burning **4x-priced output tokens** and risking silent off-by-one line deletions.

**AICE (AI Co-Engine)** gives autonomous agents **strictly 2 MCP tools** (`aice_read` and `aice_splice`, `6 + 6` keys, `659B` canonical schema) and **14 canonical CLI subcommands** (`read`, `search`, `find`, `splice`, `verify`, `doctor`, `enable`, `disable`, `config`, `agents`, `gain`, `analyze`, `mcp`, `benchmark`) backed by one compile-time type-state pipeline (`Raw -> Governed -> Executed -> MeteredOutput -> StdoutWriter`). Every `search` (including top-5 `Compact` `6–20` file hits, bounded to `<= 200ms` enrichment) and `read` (`<= 300L` inline, `> 300L` auto-outline) answers all 4 Turn-First questions in one call (**Q1** ranked location & enclosing symbol + automatic read-only Hybrid Git metadata for `>= 2`-commit/dirty files on `read` and `search`, **Q2** cross-language bridges such as Symfony PHP<->Twig, Prisma, SQL & GraphQL, **Q3** selective edit-transparent **AICE IR** emitted per-block ONLY when exact `cl100k_base` BPE compression reaches `<= 0.85x` inside the hard `<= 1.10x` ceiling, else clean `1.00x` verbatim native, plus `--raw` escape hatch, **Q4** `also-in` sibling locations), and every native-code write passes Tier-9 RAM-only IR-assisted `<<< old >>>` matching (`hunk_ir.rs`) and an unbypassable in-memory **`SyntaxFirewall`** (32 languages + `.aice` + zero-dep `.vue`/`.svelte`/`.astro` SFCs, with `[PlainText: binary/size checked; no AST grammar]` disclosure on PlainText commits and universal `ERR <file>:<line>:<col> - <reason>` errors) with per-file atomic **partial-commit** (`0` all written / `1` partial / `2` zero written) and **zero `.aice` files generated on disk**.

```mermaid
flowchart LR
    subgraph NoAICE["Without AICE (Multi-Turn Context Bloat)"]
        direction LR
        N1["Dump whole files + grep/git chains"] --> N2["Re-emit Target blocks + all-or-nothing retries"]
        N2 --> N3["Early compaction + broken writes"]
    end
    subgraph WithAICE["With Turn-First AICE v0.9.65 (1-Turn Surgical Pipeline)"]
        direction LR
        A1["aice search / read (4Q frame, Hybrid Git, selective <=0.85x IR, --raw)"] --> A2["aice splice (native + Tier-9 IR match + $idiom, partial-commit 0/1/2)"]
        A2 --> A3["32-lang + .aice SyntaxFirewall & aice verify"]
    end
    NoAICE -. "Switch to Turn-First AICE" .-> WithAICE
```

---

> **Opt-In Project Idioms (`.aice-idioms.json`, `crates/aice-idioms`)**: Project idioms are **opt-in by default** (`idiomsEnabled: false` unless `.aice-idioms.json` or config enables them) and fold repeated multi-line boilerplate under 4 strict cost-reducing rules: **(1)** exact & fuzzy `file:Symbol` target lines are never folded while surrounding boilerplate folds with `# [Lstart-Lend]` anchors; **(2)** real `cl100k_base` BPE break-even rejects non-saving folds ($k \cdot (R - c) \le D$); **(3)** Tier-A `pinned` idioms sync into `AGENTS.md` via `aice enable` and MCP `InitializeResult.instructions` (`<= 150` BPE tokens, zero repeat legends), while Tier-B `local` idioms track `seen_idioms` per MCP session (emit legend once, re-emit on hash change or compaction); **(4)** `$idiom(...)` calls inside `aice splice` auto-expand to exact native code before `SyntaxFirewall`. Discover repeated multi-line boilerplate candidates with `aice analyze` (`"idiomCandidates"` in `--json`).

---

## 🧭 The 5 Main Pillars & 12 Rules of AICE (KISS Edition — Verified 1:1 on `5c46872` + `ba84408`)

> Audited 1:1 against verified `v0.9.65` commit `5c46872` (`SPEC.md` §2.1 & §4 Step 32, `12/12` Rules `PASS`, `v0965-auditor VERDICT: PASS #18`) + preserved frozen `v0.9.62` 5-suite live LLM benchmark commit `ba84408` (`152/152` PASS, **`0/430` MCP spills**, **`0/434` CLI spills [down from `63`]** — not re-run on `5c46872`). Encodes all **5 Locked Decisions** and all **3 Honest Physical Boundaries** verbatim.

### The 5 Main Pillars of AICE
1. **Cut Turns First, Not Just Bytes:** Every extra turn replays prior context (`0.1×` cache read) and burns `4×`-priced output tokens; optimize turn reduction (`> 300L` auto-outline with `<= 80L` short-file guard, Turn-First rule cards with single multi-target `aice read f1 f2`, minimal `:L` slices), batching, and 1-step error recovery ahead of raw byte shaving.
2. **Plain Code on Disk, Shorthand Only in Memory (When It Truly Saves):** Zero `.aice` mirror files on disk; Markdown slices fall back 100% verbatim; edit-transparent read-only AICE IR runs on the fly ONLY where each block (and assembled output incl. `[ir:read-only]`) genuinely compresses to `<= 0.85x` exact `cl100k_base` BPE tokens inside the hard `<= 1.10x` ceiling (`ir_emit_gate_with` / `ir_emit_gate_assembled_with`), else `1.00x` native; writes accept native syntax only (with `:Lstart-Lend`-scoped RAM-only Tier-9 IR-assisted `<<< old >>>` matching in `hunk_ir.rs`).
3. **Whole-Picture Search & Read Inside Budget:** Return location/symbol + read-only Hybrid Git (for `>= 2`-commit or dirty files on BOTH `read` and `search`, pure-Rust `(?i)`/`(?m)` regex flags; omitted on minimal `:L` slices; bare-dir & `<dir>/:files` CLI discovery), cross-language `uses`/`used-by`, selective IR (or `--raw`), and `also-in` siblings within a hard `<= 200ms` enrichment deadline on BOTH `read` and `search` and dual **`8,800 B`** caps (`8,800 B` unconditional MCP cap; `8,800 B` agent CLI cap with `>= 800 B` PTY headroom and `--full`/`--raw` preserved).
4. **Unbypassable Write Safety & Honest Enforcement:** Broken syntax never touches disk for 32 AST languages + `.aice` + `.vue`/`.svelte`/`.astro` SFCs (`--force` never skips `SyntaxFirewall`); multi-file splices commit valid files atomically per file (`0`/`1`/`2`, incl. malformed headers & unclosed-hunk rejection) with surface-aware `:sym:delete`/`:delete --force` alignment and `::`/PascalCase symbol-collision protection; Rule 10 hooks default to `--hook=off` and opt-in `--hook=active` Hard-Blocks (`deny`) governed shell writes (including single-line `for`/`if`/`elif`/`else`/`while`/`!` loops) with 1-line self-teaching hints while allowing `<= 80L` shell slices, `$f`/read-only loops, expected external paths (`~/.gemini`, `SKILL.md`, worktree parents), swarm no-MCP fallbacks, tricky read pipelines, and build/cache cleanups.
5. **One Zero-Dep Standalone Binary & Radical Honesty:** `11` crates, `14` CLI commands, `2` MCP tools (`6+6`, `659B`), `675/675` production `.rs` files `<= 300L` (plus standalone `tools/aice-monitor/` `13` files max `298L`), `0` `unsafe`, `0` `python3` runtime dependency, `StdoutWriter`-only stdout, strictly `2` audited `Command::new` files, and zero spin — report only fresh verified numbers, zero-hiding Complete Log parity, exact `0`-diff additive economics, worst individual holdouts, and `NOT RUN` / `UNVERIFIED` gaps.

### The 12 Rules (KISS Edition)
1. **Cut turns first, not bytes:** Prioritize fewer turns (`ΔTurns`), `> 300L` auto-outline, Turn-First rule cards (incl. `1 aice/shell; never chain && ; newlines, parallel calls` & batching all hunks per file in 1 splice), parallel `<= quota` inline-cap continuation chunks, 1st-try verify reliability, and immediate single-turn recovery over raw byte trimming.
2. **AI says WHAT, AICE does HOW:** Strictly **`14` CLI commands** (`hook` lives under `aice agents hook`, with CLI bare-dir & `<dir>/:files` discovery, `--glob`/`:outline` parity + CI glob fallback, `--from -`/`/dev/stdin`) and **`2` MCP tools** (`aice_read`, `aice_splice`, exact `6+6` keys, `659B` byte-exact, strict `-32602` with exact valid-key hints and non-empty 0-match diagnostics).
3. **Plain code on disk — zero `.aice` twin files:** AICE never creates `.aice` files on disk; Markdown slices fall back 100% verbatim; reads project IR in memory (`[ir:read-only]` header only when IR is emitted); writes accept native syntax only (with `:Lstart-Lend`-scoped RAM-only Tier-9 `hunk_ir.rs` search matching).
4. **Universal per-block `<= 0.85x` BPE IR emit gate inside hard `<= 1.10x` ceiling *(Locked Decision #1)*:** Exact `cl100k_base` BPE guard via dep-free `ir_emit_gate_with` / `ir_emit_gate_assembled_with` (`IR_EMIT_PCT=85`, `IR_CEILING_PCT=110`) drops blocks above `0.85x` to clean `1.00x` verbatim native; single verbatim `:Lstart-Lend` slices omit redundant `// slice: L` and bloating `// imports (` (`+0` body bloat beyond the 1-line `// file:` anchor), and short files (`<= 80L` / `<= 300L`) are protected from redundant `:outline` compaction.
5. **Opt-in break-even idioms that never hide target lines *(Locked Decision #2)*:** Idioms default to **opt-in** (`idiomsEnabled: false` unless `.aice-idioms.json`/config enables them), target lines on exact & fuzzy `file:Symbol` reads are **never** folded, and `$idiom(...)` expands before `SyntaxFirewall`.
6. **One call answers the whole picture inside budget:** `search` (including top `5` hits in `Compact` `6–20` file search, pure-Rust `(?i)`/`(?m)` inline regex flags, `:outline`/`:L` target stripping, and non-empty 0-match diagnostics) and `read` (bare-dir & `<dir>/:files` discovery) both enforce a hard `<= 200ms` enrichment deadline (skipping AST indexing on non-code hits) and emit `// git:` ONLY for high-churn (`>= 2` commits) or dirty/untracked/staged files (zero git spawns outside git repos; `:L` slices skip enrichment).
7. **Broken syntax never touches disk + universal `ERR <file>:<line>:<col>` *(Honest Physical Boundary #2)*:** Zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` + 32 AST languages + `.aice` firewall with unbypassable `--force`, surface-aware `:sym:delete`/`:delete --force` contract, unclosed-hunk rejection, and malformed-header Rule 07 partial-commit (`PARTIAL K/N written`, exit `1`); non-AST plain-text files emit `[PlainText: binary/size checked; no AST grammar]`; ALL pre-tx & tx splice errors use `ERR <file>:<line>:<col> - <reason>`.
8. **Zero `python3` runtime dependency *(Locked Decision #5)*:** Pure-Rust `aice agents hook --hook=active|off` authorizes through `AdminAction::Hook -> PipelineResult<Executed> -> meter_and_seal -> StdoutWriter::emit` with payload/env role fields + page-level WAL-aware SQLite v3 B-tree reader for `> 160 MiB` `conversation_summaries.db`.
9. **Strict modularity & airtight boundaries *(Honest Physical Boundary #3)*:** `<= 300L` per Rust file enforced across all `675/675` production files in `crates/*/src/**/*.rs` (and `13/13` files max `298L` in standalone `tools/aice-monitor/src/`); `0` `unsafe`, `11` crates, `14` CLI commands, `2` MCP tools (`6+6`, `659B`), `StdoutWriter`-only stdout, strictly `2` audited `Command::new` files (`git_meta.rs` + `cmd_verify.rs`).
10. **Opt-in active hooks with Hard-Block governed shell writes *(Locked Decisions #3 & #4)*:** Hooks default to **`--hook=off`** (cleanly pruning `aice-guard` while keeping unrelated hooks); opt-in `--hook=active` rewrites simple static `cat`/`grep` in `cli` mode, blocks them in `mcp` mode with 1-line self-teaching denials, passes through `<= 80L` shell slices (`sed -n`/`head -n`/`tail -n`), `$f` variables, read-only loops, expected external paths (`~/.gemini`, `SKILL.md`, worktree parents), swarm no-MCP fallbacks (`subagent_no_aice`), and tricky read pipelines, and Hard-Blocks (`deny`) governed shell writes (including single-line `for`/`if`/`elif`/`else`/`while`/`!` loops) with safe build/cache/temp exemptions.
11. **Priority `aice verify` + dual-surface `8,800 B` zero-spill inline caps *(Honest Physical Boundary #1)*:** `aice verify` preserves priority error signatures inside `8,000 B` / `2 MiB` RAM cap / `60s` idle kill with `$TMPDIR` spill. MCP `aice_read` enforces an **unconditional `8,800 B` cap** across ALL paths; agent CLI & small-batch reads enforce **`8,800 B`** (`>= 800 B` PTY/CRLF headroom, suppressing `--full` spill bait in coding-agent envs while keeping `--full`/`--raw`/`--json`/TTY uncapped), shedding metadata before code truncation and emitting exact parallel `<= quota` continuation chunks (`next: <file>:Lx-Ly | parallel: ...`).
12. **Radical empirical honesty (Zero Spin):** Enforce the Target Design vs Verified Evidence Wall (`SPEC.md` §2.1), zero-hiding Complete Log access (100% HTTP `200` cluster links), `HonestDistributionStats` (median/p75/losing-call %/outlier share), explicit `Regressed (Subset of Open)` KPI clarity, AICE-gated detector precision, loud spill accounting, worst individual holdouts verbatim, and `NOT RUN` / `UNVERIFIED` tags.

### Verified Benchmark Snapshot (`5c46872` + `ba84408`, `v0.9.65` — `15/15` Gates + `#18` `VERDICT: PASS` + Live Rollout + Preserved `152` Live Runs)
- **Deterministic & Red-Team Gates (`5c46872`, `v0.9.65`):** `675/675 <= 300L`, `13/13` monitor files max `298L` (`1,902L` total), `0` strict Clippy warnings, `0` `unsafe`, `8/8` `anti_bypass_audit`, `2/2` `modularity_gate`, `7/7` `step22_gov_rules`, **`1,055/1,055` workspace `--release` + `26/26` debug & release monitor Rust tests** (`step32_core_fixes` `5/5`, `step32_telemetry_fixes` `9/9`, `step31_core_fixes` `12/12`, `step31_telemetry_and_logs` `6/6`, `step31_complete_log` `4/4`, `step30_*` `17/17`, `walker_perf` `1/1` [`0.01s`, `5/5` repeats]), **`262/262` E2E**, `59/59` runner + `2/2` `Q(S)`, `35/35` arena pytest, `42/42` validate, `156/156` `HOLDOUT_LOCK.sha256`, `12/12` `aice benchmark` `+0.0%` (`39.19ms`), `verify_parity.py` (`4/4` phases) PASS, and independent `v0965-auditor` **`VERDICT: PASS #18`**.
- **Step 32 Core C1–C5, Telemetry D1–D8 & Monitor M1–M4 (`5c46872`, `#16` + `#18` + Live `v0.9.65` Rollout):**
  - **Core Precision (`C1–C5`):** PlainText reads (`.srt`/`.properties`/`.txt`) omit `// git:` on CLI & MCP (code files retain `// git:`); qualified-path exact-basename + ordered segment-subsequence fuzzy ranking auto-resolves moved files (rejecting ties & nonexistent paths); coding-agent `--full` spill bait suppressed + `DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET` lowered `9,600 -> 8,800 B`; inline caps emit up to 4 parallel `<= 8,800 B` continuation chunks (`8/8` verified `0` cascading caps); all 5 rule cards `<= 300` exact `cl100k_base` BPE (`global_gemini=270`) forbidding `&&`, `;`, and newlines.
  - **Telemetry `v:3`, Monitor Clarity & Live Host Proofs (`D1–D8`, `M1–M4`):** Detector precision D1–D8 cut `version=0.9.64` false alerts `16 open / 47 occs -> 12 open / 36 occs` while preserving real overlaps/bypasses; live host `v0.9.65` rebuilt `~/.aice/telemetry/transcript_index.v1.jsonl` cleanly to **`v:3` (`4,600/4,600`, `0` stale `v:2`)** with **`4,599/4,599` real sessions `100% indexed`** (`14.71s`), **`0.0000%` 3.000s idle CPU**, `VmRSS=161.9 MiB`, warm `/api/logs?limit=100` **`11.65–14.76ms`** (med `12.68ms`), `/api/stats?project=aice` **`14.94–18.46ms`** (med `17.21ms`), `/api/projects/detail(ada)` **`13.29–14.68ms`** (med `13.90ms`), **`0`-diff CLI-vs-Web** (`67/67` scalars + `15/15` dist, `SUM(projects, 32) == 36,550`), `100%` zero-hiding Complete Log row parity (`69,946`, `0` dropped), **M1 `34/34` error `problemId`s HTTP `200` (`0` 404s, `err:448 -> p_bb4968c860f382c2`)**, **M2/M2b/M3** explicit `Regressed (Subset of Open)`, open-only `kpiOpenSub`, filter-stable `#tab-logs-count`, **M4** scoped `benignErrors` parity (`0==0`, `4==4`, `6==6`), vivid violet ECG pulse `/favicon.svg` + `/favicon.ico`, and live read-only Playwright VP `11/11` screenshots `0` errors.
- **Preserved Live Tier C, Functional Smoke & Stress Arena (`152/152` PASS on frozen `v0.9.62` `ba84408`, NOT re-run on `5c46872`; `benchmarks/results/step29_summary.md`):**
  - **Zero AICE Spills Across `864` Real AICE Calls:** **`0/430` `aice_mcp_spills`** (max `8,793 B <= 8,800 B`), **`0/434` `aice_cli_spills`** (**down from `63` in `v0.9.61`**, max wrapped `9,080 B <= 9,600 B`, `520 B` headroom), and **`0` AICE `output.txt` spills**.
  - **`HO33–HO34` (`6` Arms × `N=5`, `60/60` PASS, `20/20` parity):** MCP **`+13.0%`** vs Nat (`+7.4%` Coach, `+12.4%` RTK, lowest `Cost/Pass 106.2K`, `2/2` wins); CLI **`+6.0%`** vs Nat (`111.5K`, `HO33 +14.4%`, `HO34 -11.2%`).
  - **`HO30–HO32` (`5` Arms × `N=3`, `45/45` PASS, `18/18` parity):** BOTH AICE arms **`0` err, `0` FW, `0` spills**; CLI **`+16.1%`** vs Nat (`+6.9%` Coach, `56.7K`, `3/3` wins), MCP **`+9.6%`** vs Nat (`59.4K`). *(Prior `v0.9.61` `55e036f` `HO16–HO26` `165`-run baseline: CLI `+29.1%` `p=0.0010` / `+10.6%` Coach `p=0.0166`, MCP `+22.5%` `p=0.0127`.)*
  - **Polyglot Stress Arena (`--wave all`, `21 + 21` pairs, `5` Wave 2 skipped):** **`21/21` Pass BOTH CLI & MCP**, **`21/21` MCP Parity (`0` diff)**, `0` repair turns, **`0` AICE spills**, CLI read max `178.3ms`, MCP read `p50=51.1ms`.
- **Disproof & Limitations (full verbatim list in [`SPEC.md`](SPEC.md) §4 Steps 29–32):** (1) The 152 live LLM runs ran on `v0.9.62` `ba84408` and were **NOT re-run** on `v0.9.65` `5c46872`; (2) non-blocking P2 CSRF note (`POST /api/problems` & `PATCH /api/problems/:id` check loopback host only, unlike exact-origin `bulk-solve`), `/tmp` skips persisting `transcript_index.v1.jsonl` (live `~/.aice/telemetry/` persists `v:3` `4,600/4,600`), `ef1eadef` now has `1` genuine `v0.9.64` anomaly, absolute-path `aice` invocation gets recorded as target in `truncation_pagination_chain`, `pat:cli_output_spill:read` title still reads `> 9.6KB`, and `Linger=no` defers monitor startup to user login; (3) preserved `ba84408` caveats include Arena CLI `20/21` parity & `1` non-AICE `bash -c` spill (`10,238 B`) plus worst holdouts `HO34` CLI `-11.2%` & `HO32` MCP `-1.1%`; (4) `HO16–HO26`, `5/19` Wave 2 arena targets, non-Gemini models, `gemini_aice_both`, and non-Linux hosts remain **`NOT RUN` / `UNVERIFIED`**.

---

## 🚀 60-Second Install & Easy Daily Guide (`./install.sh`)

### 1. Install (or Update) Globally

```bash
git clone https://github.com/forart82/aice.git && cd aice && ./install.sh

# Common update, non-interactive & uninstall flags:
./install.sh --update        # Pull origin/main & rebuild native binary, MCP schemas, agents & rules
./install.sh -y              # Auto-confirm prerequisites, git update & Zsh cheatsheet
./install.sh --dry-run       # Preview every step without mutating disk
./uninstall.sh               # Cleanly remove binary, MCP configs, Zsh block & optional project configs
```

**What `./install.sh` sets up automatically:**
- Detects your Linux / WSL Ubuntu package manager (`apt`, `dnf`/`yum`, `pacman`, `zypper`, `apk`), checks `git`, `curl`, `cc`/`gcc`, `cargo`, and `rustc >= 1.89`, compiles `target/release/aice` via `cargo build --release`, and installs **`~/.local/bin/aice`** (wiring `$HOME/.local/bin` into `~/.profile` as well as your active shell rc for WSL non-login compatibility).
- `aice agents setup` configures the strict 2-tool **`aice mcp`** stdio server (`0o600` atomic `~/.gemini/config/mcp_config.json` + `~/.gemini/settings.json`), defaults to `--hook=off` (cleanly pruning `aice-guard` while keeping unrelated hooks), and syncs the compact marker-bounded **`~/.gemini/GEMINI.md`** global Turn-First rule card (`267` exact `cl100k_base` tokens, zero per-project config required, incl. single multi-target `aice read f1 f2` no-chain rule) across supported CLI coding agents (`claude`, `agy`/`gemini`, `codex`, `opencode`, `aider`, plus detected `goose`/`cursor`), and regenerates MCP tool schemas (`aice mcp --generate-schemas`).
- Optionally refreshes single-file `AGENTS.md` rules across opted-in projects when `--sync-projects [dir]` is passed (strictly respecting `"enabled": false` and skipping the AICE source repository).
- Optionally adds the **`aice-cheat`** 80-column startup cheatsheet box to `~/.zshrc` (skip anytime with `--no-cheatsheet`).

| CLI Coding Agent | Auto-Configured MCP / Config Path | Project Rule Footprint |
| :--- | :--- | :--- |
| **Claude Code (`claude`)** | `~/.claude.json` (`mcpServers.aice`, absolute binary path; respects `CLAUDE_CONFIG_DIR` & auto-heals legacy `settings.json`) | `AGENTS.md` *(+ existing `CLAUDE.md`)* |
| **Antigravity / Gemini CLI (`agy` / `gemini`)** | `~/.gemini/config/mcp_config.json` (`0600`) & `~/.gemini/settings.json` | Global `~/.gemini/GEMINI.md` (`<= 300` BPE tokens, zero-config default; optional per-project `aice.config.json` opt-out) |
| **OpenAI Codex CLI (`codex`)** | `~/.codex/config.toml` (`[mcp_servers.aice]`) | `AGENTS.md` |
| **OpenCode (`opencode`)** | `~/.config/opencode/opencode.json` (`mcp.aice`) | `AGENTS.md` |
| **Aider (`aider`)** | `~/.aider.conf.yml` (`read:` conventions list) | `CONVENTIONS.md` |
| **Goose CLI (`goose`)** | `~/.config/goose/config.yaml` (`extensions.aice`) | MCP tool descriptions |
| **Cursor Agent (`cursor`)** | `~/.cursor/mcp.json` (`mcpServers.aice`) | MCP tool descriptions |

<details>
<summary>Alternative: manual release build & install</summary>

```bash
cargo build --release --offline
install -m 755 target/release/aice ~/.local/bin/aice
```

</details>

Verify installation & agent integration anytime:

```bash
aice --version && aice agents status
```

### 2. Zero-Config Global Default & Optional Per-Project Opt-Out

AICE MCP is **globally active by default** across any real project root (`.git`, `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`, `composer.json`, etc.) with **no `aice.config.json` required** (while strictly blocking system/neutral roots and path escapes). Per-project `aice.config.json` is strictly optional — use `aice disable` to opt out (`{"enabled": false}`), or `aice enable` only when overriding surface `mode` (`cli|mcp|both`), `idiomsEnabled`, or `allowedReadRoots`:

```bash
aice disable ~/dev/my-project   # Opt out per project: writes minimal {"enabled": false} in aice.config.json
aice enable ~/dev/my-project    # Optional explicit per-project override + <=300-tok AGENTS.md
aice config ~/dev/my-project    # Read-only inspection of active settings (alias: aice status)
```

### 3. How Your AI Agent Uses It (Everyday Cheat-Sheet)

Autonomous agents see **strictly 2 slim MCP tools** with exact **6 + 6** intent-first keys (`aice_read`: `path`, `paths`, `search`, `glob`, `lines`, `symbol`; `aice_splice`: `code`, `filePath`, `symbol`, `delete`, `dryRun`, `diff` — strict JSON-RPC `-32602` on unknown keys) — mirrored on the CLI by `aice read` (aliases `context`, `ctx`), `aice search` (`grep`), `aice find` (`tree`), and auto-stdin `aice splice` (`write`):

| Task | CLI Shortcut | Slim MCP Tool (`tools/list`: strictly 2, `6 + 6` keys) |
| :--- | :--- | :--- |
| **Fast parallel file & symbol discovery** | `aice find "*.rs" crates/` *(alias: `tree`)* | `aice_read({ path: "crates", glob: "*.rs" })` *(bare dir/glob auto-lists)* |
| **Density-adaptive smart-case search** | `aice search "validateToken" src` *(alias: `grep`)* | `aice_read({ path: "src", search: "validateToken" })` |
| **Universal AICE IR read / `#` / intra-AST** | `aice read src/engine.rs#Engine::step@if` | `aice_read({ path: "src/engine.rs#Engine::step@if" })` |
| **Exact line range or multi-file batch pack** | `aice read src/api.ts:L1-L80 src/types.ts` | `aice_read({ paths: ["src/api.ts", "src/types.ts"], lines: "1-80" })` |
| **Auto-stdin create & surgical splice** | `aice splice << 'EOF'` *(alias: `write`)* | `aice_splice({ code: "=== file:sym ===..." })` |

```bash
# 1. Parallel ignore-aware file list & density-adaptive smart-case AST search
aice find "*.rs" crates/ -d 2
aice search "validateToken" src               # 1-5 files: AST symbol; 6-20: compact snippets; >20: file list + counts

# 2. Selective AICE IR reads with Turn-First 4Q frame + Hybrid Git (--raw for verbatim native + 0 git)
aice read src/app.ts                          # Full file if <=300L (IR only if <=0.85x cl100k, else native), else X-Ray outline
aice read src/app.ts --raw                    # Verbatim native source escape hatch (0 IR, 0 git headers)
aice read src/monolith.rs:L1-L80              # Unconditional exact-source line-range escape hatch (never auto-outlined)
aice read src/monolith.rs:bigFn@if            # Intra-function AST branch/loop/CTE focus slice
aice read src/file.ts:fnA src/file.ts:fnB     # Batch symbols in 1 call (high-churn single-symbol read auto-adds 3-5L git log)
aice read src/a.rs#Mod::fn src/b.rs           # Auto 4Q frame: cross-lang bridges (PHP<->Twig, Prisma/SQL/GraphQL) + also-in

# 3. Auto-stdin native-only surgical edits & per-file partial-commit batches (exit 0 all / 1 partial / 2 zero written)
aice splice src/engine.ts -s GameEngine.step -c $'<<<\n  this.tick += 1;\n===\n  this.tick += BONUS;\n>>>'

aice splice << 'EOF'
=== src/new_helper.ts ===
export const BONUS = 2;
=== src/constants.ts:eof ===
export const MAX_RETRIES = 3;
=== src/engine.ts#GameEngine::step ===
<<<
  this.tick += 1;
===
  this.tick += BONUS;
>>>
=== tests/app.test.ts:TC-02 @clone(TC-01) ===
"old" -> "new"
=== src/app.ts:L35-L42 ===
const scaled = base * BONUS;
EOF
```

### 4. Built-In Guardrails & Honest BPE Telemetry (`aice gain`, `aice analyze`, `aice benchmark`)

- **Turn-First 4-Question Output, Verbatim Markdown & Minimal `:L` Slices, Regex `(?i)`/`(?m)` & Dual `8,800 B` Caps**: Every `aice search` (including top-5 `Compact` `6–20` file hits, pure-Rust `(?i)`/`(?m)` inline regex flags, `:outline`/`:L` selector stripping, non-empty 0-match diagnostics, and F05 `>= 2`/dirty git gating) and `aice read` (`<= 300L` inline with `<= 80L` short-file compaction guard across single & multi-file reads, `> 300L` auto-outline, PlainText `// git:` skip, qualified-path exact-basename fuzzy resolution, bare-dir & `<dir>/:files` CLI discovery, `--glob`/`--path` parity + case-insensitive glob fallback) returns ranked location & enclosing AST symbol (`Q1`), cross-language bridges (`Q2`), selective per-block `<= 0.85x` exact `cl100k_base` BPE-guarded AICE IR inside `<= 1.10x` with verbatim Markdown slice fidelity & `--raw` escape hatch (`Q3`), and `// also-in (N):` siblings (`Q4`), bounded by a hard **`<= 200ms`** enrichment deadline on BOTH `read` and `search` (skipping AST indexing on non-code hits). Single verbatim `:Lstart-Lend` slices bypass enrichment and emit minimal 1-line `// file:` framing (omitting redundant `// slice: L` and bloating `// imports (` while keeping `// imports (` on `:outline`/`:Symbol`). MCP `aice_read` enforces an **unconditional `8,800 B` cap** across ALL paths; agent CLI & small-batch reads enforce **`8,800 B`** (`>= 800 B` PTY headroom, suppressing `--full` spill bait in coding-agent envs while keeping `--full`/`--raw`/`--json`/TTY uncapped), shedding optional metadata (`// git:` -> `// also-in:` -> `// uses:`/`// used-by:`) before code trim and emitting exact parallel `<= quota` continuation chunks (`next: <file>:Lx-Ly | parallel: ...`).
- **Pre-Write `SyntaxFirewall` (32 Langs + `.aice` + `.vue`/`.svelte`/`.astro` SFCs) & Partial-Commit Multi-File Splice (`0`/`1`/`2`)**: Every write target is verified in memory against native `tree-sitter`, strict Rust RD parsers, or zero-dep SFC block validators before any disk write (`--force` authorizes `> 25L` overwrites or empty `:delete --force` truncation only, NEVER bypassing `SyntaxFirewall`). Non-AST plain-text commits disclose `[PlainText: binary/size checked; no AST grammar]`, and ALL pre-tx & tx splice errors format uniformly as `ERR <file>:<line>:<col> - <reason>`. Multi-file batches commit valid files atomically per file (including malformed-header Rule 07 partial commits, unclosed-hunk rejection before `SyntaxFirewall`, and `--from -`/`/dev/stdin` stdin routing) and leave broken files untouched on disk with locked exit codes (**`0`** all written, **`1`** partial commit + `PARTIAL K/N written` + `OK`/`ERR <file>:<line>:<col>` + JSON `writtenFiles`/`failedFiles` + MCP `isError: true`, **`2`** zero written), native-only write enforcement (with opt-in `$idiom(...)` auto-expansion), surface-aware `:sym:delete`/`:delete --force` + `:eof`/`:overwrite`/`:create` + `::` + PascalCase symbol collision protection, per-UID `0700` bounded `try_lock()` locks, half-open `:Lstart-Lend` protection, block-aligned mismatch diagnostics (`hunk_mismatch.rs`), and multi-tier + Tier 8 structural + **`:Lstart-Lend`-scoped Tier-9 RAM-only IR-assisted `<<< old >>>` matching** (`hunk_ir.rs`).
- **Rule 10 Pure-Rust Opt-In Hooks (`--hook=off` Default) & Priority `aice verify`**: Hooks default to **`--hook=off`** (cleanly pruning `aice-guard` while keeping unrelated hooks) and enable via `aice agents setup --hook=active` (`< 15ms`, zero `python3` dep, page-level WAL-aware SQLite v3 B-tree lookup on `> 160 MiB` `conversation_summaries.db`). Simple static `cat`/`grep` reads rewrite silently in `cli` mode (and block in `mode="mcp"` with 1-line self-teaching denials), `<= 80L` shell slices (`sed -n`/`head -n`/`tail -n`), `$f` variables / read-only `for`/`if`/`while` loops, expected external paths (`~/.gemini`, `SKILL.md`, worktree parents), swarm no-MCP fallbacks (`subagent_no_aice`), and tricky read pipelines pass through cleanly, while governed shell writes (including single-line `for`/`if`/`elif`/`else`/`while`/`!` loop writes) are Hard-Blocked (`deny`) with safe build/cache/temp exemptions. `aice verify` preserves priority error signatures inside `8,000 B` / `2 MiB` RAM cap / `60s` idle kill with `$TMPDIR` spill; `aice doctor` runs `< 50ms` and flags conflicting `GEMINI.md` 150-line rules non-mutatingly.
- **100% Honest Zero-Fabrication `bpe-openai` Telemetry (`v0.9.65`) & Zero-Hiding Standalone Companion Monitor (`tools/aice-monitor/`)**: Computes exact `cl100k_base` & `o200k_base` token deltas comparing raw inputs against **100% of emitted stdout** (negative deltas preserved verbatim, zero unread read-error waste, zero truncation savings inflation, mixed-batch `realistic_native` preservation, ephemeral routing guard & sandbox-safe writes, exact `sel:*` flags, `.git`/Cargo `[workspace]` project-root rollup), exact **`0`-diff CLI-vs-Web additive economics** (`realisticNative - realisticAice == realisticSaved`, `realisticSaved - systemicTax [measured + modeled 0.1× replay] == netEndToEndSaved`, `SUM(projects) == GLOBAL`, `SUM(byCommand) == GLOBAL`), and `HonestDistributionStats` in `aice gain --json`. The optional standalone pure-Rust companion dashboard (`tools/aice-monitor/`, outside `crates/*`, `127.0.0.1:3131`, installed via `tools/aice-monitor/install-service.sh`) provides blocking-`accept()` `0.0000%` idle CPU, detached instant-`SIGTERM` warmup + finite full-history transcript backfill (`transcript_index.v1.jsonl` `v:3`, `100%` real sessions indexed), `SharedTelemetryCache`, a 3-tab zero-hiding UI (`Problems & Patterns` with explicit `Regressed (Subset of Open)` & open-only KPI breakdown, `Complete Log` with filter-stable badge, 100% HTTP `200` cluster links, `/api/logs` + NDJSON/JSON/CSV exports & formula-injection neutralization, and uncapped `Telemetry & Gain`), scoped `benignErrors` parity, drawer occurrence search/sort/pagination + `legacyTruncated` disclosure, precision-hardened AICE-gated detectors (D1–D8, incl. `pat:chained_aice_cli_spill` & `pat:swarm_silent_native_bypass`), WAL-aware SQLite B-tree workspace resolution, `VersionTimeline` inference, full filter parity, safe scoped bulk-solve archival (global active-issue guard + project-exclusive filtering + auto-reopen on regression), `< 20ms` single-project stats & project detail, and vivid violet ECG pulse SVG+ICO favicon (`/favicon.svg`, `/favicon.ico`, zero blue `A`).

```bash
aice gain                  # Global dashboard, Rule Break-Even & repeat-read audit (aliases: gains, stats, telemetry)
aice gain my-project       # Per-project drill-down & last 15 operations
aice analyze .             # Post-session transcript reconciliation & Context Replay Tax report
aice benchmark --markdown  # In-process multi-language AICE IR & BPE benchmark suite (alias: bench)
aice gain --reset --yes
```

---

## 🌍 Supported Languages (32) & Universal UTF-8 Text Files

### R5 Languages, Markup, Data & R6 Database / Query Dialects (32 Total)

Powered by 25 native `tree-sitter` grammar crates (`tree-sitter 0.27.2`) plus strict original Rust recursive-descent/Pratt parsers (Twig, T-SQL, PL/pgSQL, Cypher, DB Migrations):

| Domain | Supported Targets & Capabilities |
| :--- | :--- |
| **Web & App (R5)** | TypeScript (`.ts`, `.tsx`, `.d.ts`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`), Java (`.java`), Kotlin (`.kt`, `.kts`), Dart (`.dart`), PHP (`.php`), C# (`.cs`), Ruby (`.rb`) |
| **Systems & Backend (R5)** | Rust (`.rs`), Go (`.go`), Python (`.py`, `.pyi`), C (`.c`, `.h`), C++ (`.cpp`, `.cc`, `.cxx`, `.hpp`) |
| **Markup & Styling (R5)** | HTML (`.html`, `.htm`), CSS (`.css`), XML / SVG (`.xml`, `.svg`), Twig (`.twig`), Markdown (`.md`, `.markdown`) |
| **Data, Config & Shell (R5)** | JSON (`.json`, `.jsonc`), YAML (`.yaml`, `.yml`), TOML (`.toml`), Shell / Bash (`.sh`, `.bash`, `.zsh`) |
| **Databases & Queries (R6)** | ANSI SQL (`.sql`), PostgreSQL / PL/pgSQL (`$$` bodies, triggers, views, CTEs), MySQL / MariaDB (`DELIMITER //`, procedures), SQLite (`PRAGMA`, `STRICT`, `WITHOUT ROWID`), T-SQL / SQL Server (`GO`, `[bracket]` idents, `TRY..CATCH`), DB Migrations (Flyway `V*__*.sql`, Goose, dbmate, Alembic), Prisma (`.prisma`), GraphQL (`.graphql`, `.gql`), Cypher (`.cypher`, `.cql`) |

### Universal UTF-8 Text Passthrough & Binary Guard (`crates/aice-governance/src/binary_probe.rs`)

- **Any UTF-8 Text File Works Out-of-the-Box (Law 3)**: `.vue`, `.svelte`, and `.astro` Single-File Components receive zero-dep block-level `SyntaxFirewall` validation (`<script>`, plain `<style>`, Vue `<template>`, Astro `---` frontmatter; preprocessors & Svelte/Astro template control flow skipped safely). Formats outside the 32 AST-parsed targets and SFCs (e.g., `.txt`, `.env`, `.ps1`, `.cmd`, `.bat`, `.aipl`, `.ini`, `.csv`, `.log`, `.tf`, `.rst`, `.mdx`, `Makefile`, dotfiles) are classified as `LanguageId::PlainText`: they traverse full governance, line/range/search slicing, batch framing, and honest BPE telemetry, and explicitly disclose `[PlainText: binary/size checked; no AST grammar]` on commit.
- **Fail-Closed Binary Guard & Atomic Rollback**: Known binary extensions (`.png`, `.wasm`, archives, fonts, executables) and NUL-byte / non-UTF-8 files (`8,192 B` probe, `2 MiB` max text cap) are skipped safely on read and blocked before disk mutation on write (`crates/aice-batch-write/`).

---

## 📚 Documentation & Workspace Layout

| Document | What It Covers |
| :--- | :--- |
| [`docs/RUST_ARCHITECTURE.md`](docs/RUST_ARCHITECTURE.md) | 14-command CLI, unified selectors, heredoc/hunk grammar, honest BPE schema, MCP contract, type-state pipeline & parser routing table. |
| [`docs/AICE_SPEC.md`](docs/AICE_SPEC.md) | Normative AICE EBNF grammar & lens specification. |
| [`docs/RESEARCH_SYNTHESIS.md`](docs/RESEARCH_SYNTHESIS.md) | BPE pre-tokenization economics, Dyck-$k$ theory & Symmetric Billable Quota Equation. |

### Project Layout (10 Library Crates + `aice-cli`)

```text
aice/
├── Cargo.toml                  # Rust Edition 2024 workspace manifest (11 crates, 675 production src files <= 300L)
├── crates/
│   ├── aice-governance/        # aice.config.json/.aicerc/.aice-idioms.json, pure-Rust hook_rt* + SQLite/WAL reader, :: heredoc guard, Turn-First rules_markdown
│   ├── aice-lang-registry/     # LanguageId (23 R5 + 9 R6 + Aice + PlainText), bridge DTOs & core traits
│   ├── aice-idioms/            # Pure-Rust (std + bpe-openai) opt-in project idioms (Rules 1-4), MCP seen_idioms & boilerplate scanner
│   ├── aice-ast-engine/        # 25 tree-sitter grammars, RD parsers, zero-dep SFC SyntaxFirewall, audited git_meta (is_file_dirty), bridges & ElementIndex
│   ├── aice-aice-ir/           # Dep-free read-only AICE IR lexer, parser, printer_guard + printer_guard_span, ir_emit_gate_with (<=0.85x / <=1.10x) & edit-transparent decompile
│   ├── aice-find-engine/       # Parallel ignore-aware walker & trigram + AST symbol fuzzy guesser
│   ├── aice-telemetry/         # Honest bpe-openai cl100k/o200k metering, tail-sampled ledgers & analyze_transcript_shell_lex (subshell/keyword)
│   ├── aice-batch-read/        # Turn-First 4Q frame, verbatim MD & minimal :L slices, 8,800B dual caps, pure-Rust (?i)/(?m) regex, >300L outline, transpile_guard & Hybrid Git
│   ├── aice-batch-write/       # Canonical heredoc/JSON manifest, :sym:delete/:delete --force, native-only + $idiom expand, hunk_mismatch + Tier 8 + :L-scoped Tier-9 hunk_ir & partial-commit (0/1/2)
│   ├── aice-pipeline/          # Compile-time type-state PipelineExecutor, hook_flow, sealed verify/output, StdoutWriter & guarded benchmark
│   └── aice-cli/               # Thin pure-std CLI parser (14 commands, bare-dir read, verify_fail_compact + verify_spill) + slim 6+6 2-tool MCP stdio server
├── tests/
│   ├── golden/                 # Frozen Wave 0 baseline (01_governance..09_anti_bypass)
│   ├── e2e/                    # Opaque-box E2E test suite (Tiers 1–4, 262 cases incl. T4-S28-01..05)
│   └── integration/            # Workspace parity, modularity (<=300L production), clippy & anti-bypass audits (8/8)
├── tools/
│   ├── check_line_limits.py    # <=300L modularity gate
│   └── aice-monitor/           # Standalone pure-Rust companion web dashboard (outside crates/*, 127.0.0.1:3131, 13 src files <=298L, Complete Log + full-history index + violet pulse favicon)
├── docs/                       # Rust architecture & formal language specs
├── install.sh / uninstall.sh   # Pure-Rust POSIX Linux installer & uninstaller
└── AGENTS.md                   # Zero-config global default (aice.config.json opt-out only)
```

---

## 👤 Author, Citation & License

- **Author**: Created and maintained by **[@forart82](https://github.com/forart82)**
- **Repository**: [https://github.com/forart82/aice](https://github.com/forart82/aice)
- **Support**: If AICE saves you tokens and turns across your coding agents, please star [**forart82/aice**](https://github.com/forart82/aice)!

### BibTeX Citation

```bibtex
@software{forart82_aice_2026,
  author       = {forart82},
  title        = {{AICE: 100\% Rust AI Co-Engine \& Atomic Multi-Language AST Splicer}},
  year         = {2026},
  version      = {0.9.65},
  publisher    = {GitHub},
  url          = {https://github.com/forart82/aice},
  license      = {Apache-2.0}
}
```

Licensed under the [Apache License 2.0](LICENSE) (see also [NOTICE](NOTICE) and [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)).
Copyright (c) 2026 [forart82](https://github.com/forart82).
