![AICE — AI Context Engine](assets/aice-banner.jpg)

# AICE: 100% Rust AI Co-Engine & Atomic Multi-Language AST Splicer

[![Version: 0.9.60](https://img.shields.io/badge/Version-0.9.60-00bcd4.svg)](https://github.com/forart82/aice/releases)
[![Author: @forart82](https://img.shields.io/badge/Author-%40forart82-181717.svg?logo=github)](https://github.com/forart82)
[![GitHub Stars](https://img.shields.io/github/stars/forart82/aice?style=social)](https://github.com/forart82/aice/stargazers)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Rust Edition 2024](https://img.shields.io/badge/Rust-Edition_2024-orange?logo=rust)](Cargo.toml)
[![Tests Passing](https://img.shields.io/badge/Tests-832_Rust_%7C_81%2F81_Golden_%7C_228%2F228_E2E-brightgreen)](tests/)

> **Turn-First & Intent-First AICE (`v0.9.60`, verified on `ddb53a1`) — a zero-runtime-dependency, zero-`python3`, 100% pure-Rust native Linux binary with a unified 4-question context frame (location + read-only Hybrid Git, cross-language bridges, universal per-block `<= 1.10x` BPE-guarded AICE IR with `--raw` escape hatch, and `also-in` siblings), density-adaptive smart-case search, zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` + universal `ERR <file>:<line>:<col>`, auto-stdin partial-commit splices (`0`/`1`/`2`), opt-in project idioms (`.aice-idioms.json`), pure-Rust opt-in active hooks (`aice agents hook --hook=active`) with Hard-Block governed shell-write guards, 3-tier priority `aice verify` (`8 KB` / `2 MiB` RAM cap / `$TMPDIR` spill), honest `bpe-openai` telemetry, and strictly 14 CLI commands / slim 2-tool MCP (`6 + 6` keys, `659B`).**

![How AICE Works](assets/aice-workflow.svg)

---

## ⚡ What Is AICE? (In 30 Seconds)

AI coding agents burn most of their token quota in two invisible ways:
1. **Context Bloat**: Stuffing entire 1,000-line files into chat history — where every wasted line gets **replayed across subsequent turns** and pushes your session into the compaction wall early.
2. **Edit Repetition**: Re-emitting unchanged `Target` blocks or rewriting large files during edits, burning **4x-priced output tokens** and risking silent off-by-one line deletions.

**AICE (AI Co-Engine)** gives autonomous agents **strictly 2 MCP tools** (`aice_read` and `aice_splice`, `6 + 6` keys, `659B` canonical schema) and **14 canonical CLI subcommands** (`read`, `search`, `find`, `splice`, `verify`, `doctor`, `enable`, `disable`, `config`, `agents`, `gain`, `analyze`, `mcp`, `benchmark`) backed by one compile-time type-state pipeline (`Raw -> Governed -> Executed -> MeteredOutput -> StdoutWriter`). Every `search` (including top-5 `Compact` `6–20` file hits) and `read` answers all 4 Turn-First questions in one call (**Q1** ranked location & enclosing symbol + automatic read-only Hybrid Git metadata, **Q2** cross-language bridges such as Symfony PHP<->Twig, Prisma, SQL & GraphQL, **Q3** compact default **AICE IR** with universal per-block exact `cl100k_base` BPE `<= 1.10x` fallback and `--raw` verbatim escape hatch, **Q4** `also-in` sibling locations), and every native-code write passes an unbypassable in-memory **`SyntaxFirewall`** (32 languages + `.aice` + zero-dep `.vue`/`.svelte`/`.astro` SFCs, with `[PlainText: binary/size checked; no AST grammar]` disclosure on PlainText commits and universal `ERR <file>:<line>:<col> - <reason>` errors) with per-file atomic **partial-commit** (`0` all written / `1` partial / `2` zero written) and **zero `.aice` files generated on disk**.

```mermaid
flowchart LR
    subgraph NoAICE["Without AICE (Multi-Turn Context Bloat)"]
        direction LR
        N1["Dump whole files + grep/git chains"] --> N2["Re-emit Target blocks + all-or-nothing retries"]
        N2 --> N3["Early compaction + broken writes"]
    end
    subgraph WithAICE["With Turn-First AICE v0.9.60 (1-Turn Surgical Pipeline)"]
        direction LR
        A1["aice search / read (4Q frame, Hybrid Git, default IR, --raw)"] --> A2["aice splice (native + $idiom expand, partial-commit 0/1/2)"]
        A2 --> A3["32-lang + .aice SyntaxFirewall & aice verify"]
    end
    NoAICE -. "Switch to Turn-First AICE" .-> WithAICE
```

---

> **Opt-In Project Idioms (`.aice-idioms.json`, `crates/aice-idioms`)**: Project idioms are **opt-in by default** (`idiomsEnabled: false` unless `.aice-idioms.json` or config enables them) and fold repeated multi-line boilerplate under 4 strict cost-reducing rules: **(1)** exact & fuzzy `file:Symbol` target lines are never folded while surrounding boilerplate folds with `# [Lstart-Lend]` anchors; **(2)** real `cl100k_base` BPE break-even rejects non-saving folds ($k \cdot (R - c) \le D$); **(3)** Tier-A `pinned` idioms sync into `AGENTS.md` via `aice enable` and MCP `InitializeResult.instructions` (`<= 150` BPE tokens, zero repeat legends), while Tier-B `local` idioms track `seen_idioms` per MCP session (emit legend once, re-emit on hash change or compaction); **(4)** `$idiom(...)` calls inside `aice splice` auto-expand to exact native code before `SyntaxFirewall`. Discover repeated multi-line boilerplate candidates with `aice analyze` (`"idiomCandidates"` in `--json`).

---

## 🧭 The 5 Main Pillars & 12 Rules of AICE (KISS Edition — Verified 1:1 on `ddb53a1`)

> Audited 1:1 against compiled commit `ddb53a1` (`SPEC.md` §2.1 & §4 Step 20). Encodes all **5 Locked Decisions** and all **3 Honest Physical Boundaries** verbatim.

### The 5 Main Pillars of AICE
1. **Cut Turns First, Not Just Bytes:** Every extra turn replays prior context (`0.1×` cache read) and burns `4×`-priced output tokens; optimize turn reduction, batching, and 1-step error recovery ahead of raw byte shaving.
2. **Plain Code on Disk, Shorthand Only in Memory (When It Saves):** Zero `.aice` mirror files on disk; read-only AICE IR runs on the fly only where each block stays `<= 1.10x` exact `cl100k_base` BPE tokens vs native code (`ir_quality_guard_with`), and writes accept native syntax only.
3. **Whole-Picture Search & Read in One Call:** Return location/symbol + read-only Hybrid Git, cross-language `uses`/`used-by`, guarded code (or `--raw`), and `also-in` siblings in one call across `read`, `Full` (`1–5` files) search, and top-5 `Compact` (`6–20` files) search inside `8,800 B` / `5,000` tokens.
4. **Unbypassable Write Safety & Honest Enforcement:** Broken syntax never touches disk for 32 AST languages + `.aice` + `.vue`/`.svelte`/`.astro` SFCs (`--force` never skips `SyntaxFirewall`); multi-file splices commit valid files atomically per file (`0`/`1`/`2`); opt-in pure-Rust hooks (`--hook=active`) Hard-Block (`deny`) governed shell writes while allowing tricky read pipelines and build/cache cleanups.
5. **One Zero-Dep Standalone Binary & Radical Honesty:** `11` crates, `14` CLI commands, `2` MCP tools (`6+6`, `659B`), `625/625` production `.rs` files `<= 300L`, `0` `unsafe`, `0` `python3` runtime dependency, `StdoutWriter`-only stdout, strictly `2` audited `Command::new` files, and zero spin — report only fresh verified numbers, worst individual holdouts, and `NOT RUN` / `UNVERIFIED` gaps.

### The 12 Rules (KISS Edition)
1. **Cut turns first, not bytes:** Prioritize fewer turns (`ΔTurns`), 1st-try verify reliability, and immediate single-turn recovery over raw byte trimming.
2. **AI says WHAT, AICE does HOW:** Strictly **`14` CLI commands** (`hook` lives under `aice agents hook`) and **`2` MCP tools** (`aice_read`, `aice_splice`, exact `6+6` keys, `659B` byte-exact, strict `-32602` with exact valid-key hints).
3. **Plain code on disk — zero `.aice` twin files:** AICE never creates `.aice` files on disk; reads project IR in memory (`[ir:read-only]` header only when IR is emitted) and writes accept native syntax only.
4. **Universal per-block `<= 1.10x` BPE IR guard *(Locked Decision #1)*:** Exact `cl100k_base` BPE `<= 1.10x` guard via dep-free `ir_quality_guard_with` (`aice-aice-ir` stays dep-free) drops any bloated block or assembled output to verbatim native code while compact sibling blocks stay in IR.
5. **Opt-in break-even idioms that never hide target lines *(Locked Decision #2)*:** Idioms default to **opt-in** (`idiomsEnabled: false` unless `.aice-idioms.json`/config enables them), target lines on exact & fuzzy `file:Symbol` reads are **never** folded, and `$idiom(...)` expands before `SyntaxFirewall`.
6. **One call answers the whole picture inside budget:** `read` and `search` (including top `5` hits in `Compact` `6–20` file search) return `// git:`, `// uses:`/`used-by:`, guarded code, and `// also-in:` inside `8,800 B` / `5,000` tokens, shedding optional metadata before snippets or paths (zero git spawns outside git repos).
7. **Broken syntax never touches disk + universal `ERR <file>:<line>:<col>` *(Honest Physical Boundary #2)*:** Zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` validates `<script>` (`ts`/`tsx`/`js`), plain `<style>` (`css`), Vue `<template>` (`html`), and Astro `---` frontmatter (`ts`) with exact remapped `file:line:col` and unbypassable `--force`; preprocessor dialects (`scss`/`sass`/`less`/`pug`) and Svelte/Astro template control flow are skipped safely to avoid false positives; non-AST plain-text files (`.txt`, `.env`, etc.) emit `[PlainText: binary/size checked; no AST grammar]`; ALL pre-tx & tx splice errors use `ERR <file>:<line>:<col> - <reason>`.
8. **Zero `python3` runtime dependency *(Locked Decision #5)*:** Pure-Rust `aice agents hook --hook=active|off` (sub-action under canonical `agents`, preserving `14` CLI commands) replaces `pre_tool_use.py` with payload/env role fields first + pure-Rust zero-dep zero-unsafe read-only SQLite v3 (+ WAL) reader for AGY `conversation_summaries.db`.
9. **Strict modularity & airtight boundaries *(Honest Physical Boundary #3)*:** `<= 300L` per Rust file is strictly enforced across all `625` production files in `crates/*/src/**/*.rs` (excluding test fixture suites); `0` `unsafe`, `11` crates, `14` CLI commands, `2` MCP tools (`6+6`, `659B` byte-exact), `StdoutWriter`-only stdout, strictly `2` audited `Command::new` files (`git_meta.rs` + `cmd_verify.rs`).
10. **Opt-in active hooks with Hard-Block governed shell writes *(Locked Decisions #3 & #4)*:** Hooks are **opt-in** (`--hook=off` default, enabled via `aice agents setup --hook=active`); `cli` mode silently rewrites simple `cat`/`grep` reads, `mode="mcp"` blocks translatable `cat`/`grep` shell reads so MCP sessions use `aice_read`, tricky read pipelines (`cat | jq`, `awk`, etc.) pass through cleanly, and governed shell writes (`>`, `>>`, `>|`, `&>>`, `tee`, `sed -i`/`-Ei`/`-ri`, `awk -i`, `perl -i`, `cp`, `mv`, `rm`, `dd of=`, `truncate`, `install`, `python -c`/`node -e`) are **Hard-Blocked (`deny`)** with safe build/cache/temp exemptions (`target/`, `build/`, `dist/`, `node_modules/`, `__pycache__/`, `.pytest_cache/`, `*.tmp`, `*.o`, `/tmp/`, `$TMPDIR`).
11. **Priority error preservation + loud `$TMPDIR` spill in `aice verify` *(Honest Physical Boundary #1)*:** `aice verify` trims passing/compiler-echo/stack noise and preserves 100% of error signatures inside `8 KB` (`8,000 B`) / `2 MiB` RAM cap / `60s` idle kill; whenever errors or stream capture still overflow, it spills the full stripped log to `$TMPDIR/aice-verify-<uid>/last-fail.log` (`0700`/`0600`, symlink-safe) and emits a loud `[TRUNCATED: showing N/M error lines (8 KB cap) — full log: <path> or re-run aice verify --raw]` banner.
12. **Radical empirical honesty (Zero Spin):** Report only fresh verified numbers from clean commits with real denominators, coached/RTK controls, worst individual holdouts verbatim, and `NOT RUN` / `UNVERIFIED` tags for untested platforms/models.

### Verified Benchmark Snapshot (`ddb53a1`, `HO16–HO26`, `5` Arms × `N = 3` = `165` Runs)
- **Deterministic & Integrity Gates (`ddb53a1`):** `625/625 <= 300L`, `0` strict Clippy warnings, `7/7` `anti_bypass_audit`, `2/2` `modularity_gate`, `832/832` Rust tests (`831` `--release` + `walker_perf` dbg), `228/228` E2E, `41/41` runner hardening, `124/124` `HOLDOUT_LOCK.sha256`, `3/3` Tier A (`A01–A03`), `aice benchmark` `cl100k 507 -> 495 (+2.4%)` (`0/12 > 1.10x`), and independent read-only `auditor` `VERDICT: PASS ddb53a1`.
- **Live Tier C (`gemini-4-hydrogen-medium` / `agy 1.5.32`, `benchmarks/results/step20_clean_proof/REPORT.md`):**
  - `gemini_aice_cli`: `32/33` Pass (`33/33` Oracle, `1` `FAIL_RUNNER`), **`+8.1%` ΔMed Q vs `gemini_native`** (`p=0.1025`, `Cost/Pass 179.4K` beating Native `184.1K`), **`-21.5` turns** (`141.5` vs `163.0`, `p=0.0645`), **#1 1st-try verify (`87.9%`)**, `AICE Err` cut `-66.7%` vs Step 19 (`30 -> 10`); trails `gemini_native_coached` (`167.3K` / `115.5T`, `-9.0%` `p=0.0342`); worst holdouts `HO26 -19.4%` (`+2.5T`), `HO22 -12.7%` (best: `HO24 +32.5%`, `HO23 +18.4%`, `HO17 +17.5%`).
  - `gemini_aice_mcp`: **`33/33` Pass & Parity (`0` Viol, `0` corruptions)**, `+0.4%` ΔMed Q vs `gemini_native` (`p=0.9463`, mean `-0.9%`, `Cost/Pass 185.8K`), `-8.0` turns (`p=0.5273`), `AICE Err` cut `-37.5%` vs Step 19 (`24 -> 15` + `2` host); trails `gemini_native_coached` (`-18.2%`, `p=0.0010`); worst holdouts `HO22 -57.1%` (`+2.0T`), `HO19 -23.9%` (`+5.0T`), `HO16 -20.0%` (best: `HO25 +17.0%`, `HO17 +16.4%`).
- **Honest Limits (full breakdown in [`SPEC.md`](SPEC.md)):** `HO16–HO26` were previously inspected during Step 19/20 error analyses (clean-commit progression, not untouched OOS); live runs exposed 2 real bugs (`aice analyze` misses `$(aice ...)` subshells in `HO26 r2` CLI; batch-splice `:delete` collides with methods literally named `delete` in `HO19 r2` MCP); `Claude Code`, `Codex`, `GPT`, `macOS`, `Windows`, physical `WSL2 9p`, `glibc 2.35`, and untouched `HO27+` are **`NOT RUN` / `UNVERIFIED`**.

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
- `aice agents setup` configures the strict 2-tool **`aice mcp`** stdio server across supported CLI coding agents (`claude`, `agy`/`gemini`, `codex`, `opencode`, `aider`, plus detected `goose`/`cursor`) and regenerates MCP tool schemas (`aice mcp --generate-schemas`).
- Optionally refreshes single-file `AGENTS.md` rules across opted-in projects when `--sync-projects [dir]` is passed (strictly respecting `"enabled": false` and skipping the AICE source repository).
- Optionally adds the **`aice-cheat`** 80-column startup cheatsheet box to `~/.zshrc` (skip anytime with `--no-cheatsheet`).

| CLI Coding Agent | Auto-Configured MCP / Config Path | Project Rule Footprint |
| :--- | :--- | :--- |
| **Claude Code (`claude`)** | `~/.claude.json` (`mcpServers.aice`, absolute binary path; respects `CLAUDE_CONFIG_DIR` & auto-heals legacy `settings.json`) | `AGENTS.md` *(+ existing `CLAUDE.md`)* |
| **Antigravity / Gemini CLI (`agy` / `gemini`)** | `~/.gemini/config/mcp_config.json` & `~/.gemini/settings.json` | `AGENTS.md` *(purges legacy duplicates)* |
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

### 2. Turn AICE On or Off Per Project

AICE is configurable per workspace via a lean `aice.config.json` (`enabled`, `mode: "cli"|"mcp"|"both"`, `allowedReadRoots`; legacy keys like `isolated`/`watermark`/`targetLanguage`/`sourceDir`/`outDir` are safely tolerated on load and stripped cleanly by `aice enable`/`disable`) and maintains a single compact **`AGENTS.md`** (`<= 300` BPE tokens) instruction card with optional Tier-A pinned idioms (`<= 150` BPE tokens, automatically stripping legacy duplicate `GEMINI.md` / `.agents/rules/aice.md` blocks):

```bash
aice enable ~/dev/my-project    # Writes "enabled": true in aice.config.json + <=300-tok AGENTS.md
aice disable ~/dev/my-project   # Sets "enabled": false and strips AICE blocks cleanly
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

# 2. Default AICE IR reads with Turn-First 4Q frame + Hybrid Git (--raw for verbatim native + 0 git)
aice read src/app.ts                          # Compact AICE IR if <=120L (ir_quality_guard safe), else X-Ray outline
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

- **Turn-First 4-Question Output & Automatic Hybrid Git**: Every `aice search` (including top-5 `Compact` `6–20` file hits) and `aice read` returns ranked location & enclosing AST symbol (`Q1`), cross-language bridges (`[symfony-twig:$var]`, `[symfony-render]`, `[twig-extends]`, `[prisma-client]`, `[sql-query]`, `[graphql]`, `Q2`), compact default AICE IR guarded per block at `<= 1.10x` exact `cl100k_base` BPE tokens (`ir_quality_guard_with`) with `--raw` verbatim escape hatch (`Q3`), and `// also-in (N):` siblings (`Q4`). Inside git repos, an audited read-only `git_meta` boundary adds 1-line blame + churn on search and 3–5 line history on high-churn single-symbol reads (`0` git lines on `--raw`; zero spawns outside git repos).
- **Pre-Write `SyntaxFirewall` (32 Langs + `.aice` + `.vue`/`.svelte`/`.astro` SFCs) & Partial-Commit Multi-File Splice (`0`/`1`/`2`)**: Every write target is verified in memory against native `tree-sitter`, strict Rust RD parsers, or zero-dep SFC block validators (`<script>`, plain `<style>`, Vue `<template>`, Astro `---` frontmatter; preprocessors & Svelte/Astro control flow skipped safely) before any disk write (`--force` authorizes `> 25L` overwrites or empty truncation only, NEVER bypassing `SyntaxFirewall`). Non-AST plain-text commits disclose `[PlainText: binary/size checked; no AST grammar]`, and ALL pre-tx & tx splice errors format uniformly as `ERR <file>:<line>:<col> - <reason>`. Multi-file batches commit valid files atomically per file and leave broken files untouched on disk with locked exit codes (**`0`** all written, **`1`** partial commit + `PARTIAL K/N written` + `OK`/`ERR <file>:<line>:<col>` + JSON `writtenFiles`/`failedFiles` + MCP `isError: true`, **`2`** zero written), native-only write enforcement (with opt-in `$idiom(...)` auto-expansion), per-UID `0700` bounded `try_lock()` locks, half-open `:Lstart-Lend` protection, block-aligned mismatch diagnostics (`hunk_mismatch.rs`), and multi-tier + Tier 8 structural `<<< === >>>` hunk recovery.
- **Pure-Rust Zero-`python3` Opt-In Hooks (`aice agents hook --hook=active`) & Priority `aice verify`**: Hooks default to `--hook=off` and enable via `aice agents setup --hook=active` (executing pure-Rust `aice agents hook --hook=active`, `< 15ms` with zero `python3` runtime dep, plus pure-Rust read-only SQLite v3 + WAL AGY subagent detection). Simple `cat`/`grep` reads rewrite silently in `cli` mode (and block in `mode="mcp"` so MCP uses `aice_read`), tricky read pipelines (`cat | jq`, `awk`, `grep -v`/`--glob`, `head -c`, `find -exec`) pass through cleanly, and governed shell writes (`>`, `>>`, `>|`, `&>>`, `tee`, `sed -i`/`-Ei`/`-ri`, `awk -i`, `perl -i`, `cp`, `mv`, `rm`, `dd of=`, `truncate`, `install`, `python -c`/`node -e`) are Hard-Blocked (`deny`) with safe build/cache/temp exemptions (`target/`, `build/`, `dist/`, `node_modules/`, `__pycache__/`, `.pytest_cache/`, `*.tmp`, `*.o`, `/tmp/`, `$TMPDIR`). `aice verify` strips passing/compiler-echo/stack noise and preserves priority error signatures inside `8 KB` (`8,000 B`) / `2 MiB` RAM cap / `60s` idle kill, spilling any overflow to `$TMPDIR/aice-verify-<uid>/last-fail.log` (`0700`/`0600`) with a loud `[TRUNCATED: ...]` banner. `aice doctor` runs `< 50ms` via tail sampling on `> 256 KiB` ledgers.
- **100% Honest `bpe-openai` Telemetry (`v0.9.60`)**: Computes exact `cl100k_base` & `o200k_base` token counts comparing actual raw inputs against **100% of emitted stdout** (negative deltas preserved verbatim) into `~/.aice/telemetry/gains.jsonl` (overrideable via `AICE_TELEMETRY_DIR` / `AICE_TELEMETRY_PATH` / `AICE_HOME`).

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
├── Cargo.toml                  # Rust Edition 2024 workspace manifest (11 crates, 625 production src files <= 300L)
├── crates/
│   ├── aice-governance/        # aice.config.json/.aicerc/.aice-idioms.json, pure-Rust hook_rt* + SQLite/WAL reader, path/binary guard, AGENTS.md sync
│   ├── aice-lang-registry/     # LanguageId (23 R5 + 9 R6 + Aice + PlainText), bridge DTOs & core traits
│   ├── aice-idioms/            # Pure-Rust (std + bpe-openai) opt-in project idioms (Rules 1-4), MCP seen_idioms & boilerplate scanner
│   ├── aice-ast-engine/        # 25 tree-sitter grammars, RD parsers, zero-dep SFC SyntaxFirewall, audited git_meta, bridges & ElementIndex
│   ├── aice-aice-ir/           # Dep-free read-only AICE IR lexer, parser, printer_guard, ir_quality_guard_with & decompile
│   ├── aice-find-engine/       # Parallel ignore-aware walker & trigram + AST symbol fuzzy guesser
│   ├── aice-telemetry/         # Honest bpe-openai cl100k/o200k metering, tail-sampled gains/routing ledgers & gain/analyze
│   ├── aice-batch-read/        # Turn-First 4Q frame, transpile_guard (cl100k <= 1.10x), target-protected selectors & Compact top-5 search
│   ├── aice-batch-write/       # Canonical heredoc/JSON manifest, native-only + $idiom expand, hunk_mismatch + Tier 8 structural & partial-commit (0/1/2)
│   ├── aice-pipeline/          # Compile-time type-state PipelineExecutor, hook_flow, sealed verify/output, StdoutWriter & guarded benchmark
│   └── aice-cli/               # Thin pure-std CLI parser (14 commands, verify_fail_compact + verify_spill) + slim 6+6 2-tool MCP stdio server
├── tests/
│   ├── golden/                 # Frozen Wave 0 baseline (01_governance..09_anti_bypass)
│   ├── e2e/                    # Opaque-box E2E test suite (Tiers 1–4, 228 cases incl. Turn-First & Step 20 T4-S20-01..06)
│   └── integration/            # Workspace parity, modularity (<=300L production), clippy & anti-bypass audits (7/7)
├── tools/                      # check_line_limits.py (<=300L modularity gate)
├── docs/                       # Rust architecture & formal language specs
├── install.sh / uninstall.sh   # Pure-Rust POSIX Linux installer & uninstaller
└── AGENTS.md / aice.config.json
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
  version      = {0.9.60},
  publisher    = {GitHub},
  url          = {https://github.com/forart82/aice},
  license      = {Apache-2.0}
}
```

Licensed under the [Apache License 2.0](LICENSE) (see also [NOTICE](NOTICE) and [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)).
Copyright (c) 2026 [forart82](https://github.com/forart82).
