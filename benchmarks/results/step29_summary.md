# AICE Step 29 Live Benchmark & Functional Proof — Single-Commit Report (`ba84408`, `v0.9.62`)

YES, BUT:
- **What shipped and was live-proven on ONE single frozen code commit (`ba84408`, `v0.9.62`):**
  1. **All 5 live benchmark & functional suites executed sequentially to 100% completion (`152` runs: `3` Tier A + `2` live `agy` Smoke sessions [+ `10` direct Step 29 fix checks] + `60` `HO33–HO34` + `45` `HO30–HO32` + `42` Stress Arena)** on ONE frozen clean commit (`ba844081c18c33dad9791799c1ee699f65dafa85`, `git_dirty = False`), ONE frozen release binary (`/home/forart/.cache/cargo-target/release/aice`, `0.9.62`, SHA-256 `5e3bf06e5b572bb0fc0ef9644f1804dd0bb84f410b965586c7033ce1bc5be634`), uniform `agy 1.6.1`, `rtk 0.43.0`, and `gemini-4-hydrogen-medium`, with **`0` host `~/.gemini/*` drift** (including `config/hooks.json` live mutation + byte-exact restore!) and **65% weekly / 91% 5-hour Gemini quota remaining**.
  2. **ALL Step 29 fixes verified live (`12/12` Suite 2 checks PASS, `0` errors) and ZERO AICE spills across all `864` real live AICE calls (`430` MCP + `434` CLI):**
     - **Wrapped CLI spills eliminated (`63 -> 0` cross-suite; `23 -> 0` on `HO33–HO34`; `2 -> 0` on Live Smoke):** `DEFAULT_CLI_AGENT_BYTE_BUDGET = 8,800 B` kept every direct agent CLI output `<= 8,800 B` (`8,783 B` max) AND every wrapped `agy` PTY CLI output `<= 9,080 B <= 9,600 B` (**`0/434` `aice_cli_spills`**, `520 B` headroom, **`0` AICE `output.txt` spills**).
     - **Zero MCP spills sustained (`0/430` `aice_mcp_spills`, max `8,793 B <= 8,800 B`, `0` `output.txt`).**
     - **CLI `aice read crates/` hang FIXED:** Completed in **`74.58 ms`** (`<500 ms`, `8,783 B <= 8,800 B`, `rc=0`) directly and **`8,836 B`** live inside `agy` (vs `>60s` timeout in `v0.9.61`).
     - **Markdown slice verbatim (`CLI` + `MCP`):** `---`, `##`, `* ` preserved 100% byte-identically (`bad_markers = []`, `0` `# -` / `# #` / `// aice L` / `// slice: L` corruption).
     - **Sliced-read anti-bloat (`Kotlin`, `Rust`, `TS`, `error_log.rs`):** 100% verbatim bodies with `0` redundant `// slice: L`, `0` `// aice L`, and `0` bloating `// imports (` (strictly 1-line `// file:` anchor overhead `+16..+21` `cl100k` tokens).
     - **Regex `(?i)` inline flags (`CLI` + `MCP`):** Matched mixed-case patterns with `0` fallback warnings on both direct CLI/MCP and live `agy` CLI/MCP.
     - **Write / Hook / CLI parity fixes verified live:** `aice read --glob`, `aice search pat SPEC.md:outline`, `:sym:delete` / `:delete --force` / bare `:delete` Exit 2 / MCP delete-hint alignment, Tier-9 `:L18-L25` scoped splice with out-of-scope duplicates, malformed-header `PARTIAL 2/3 written` (Exit 1), `$f` & `for`-loop hook passthrough (with static `cat` rewrite and `sed -i` deny intact), and `McpStateGuard` byte-exact `hooks.json` restore.
  3. **Core Live Holdout & Arena Results (`152/152` functional/oracle PASS):**
     - **Tier A (`step29_tier_a`):** **`3/3 PASS`** (`--require-clean-proof`, `42` cases validated, `156/156` `HOLDOUT_LOCK.sha256` OK, `git_dirty=False`).
     - **`HO33–HO34` (`K=2`, `N=5`, `60/60` PASS, `20/20` parity, `0` ctrl leaks):** `gemini_aice_mcp` jumped **`+10.5% -> +13.0%`** vs Native (`+7.4%` vs Coach, `+12.4%` vs RTK, `+11.9%` vs RTK-Hook, **lowest `Cost/Pass=106,159.4`**, `2/2` wins including flipping `HO34` from **`-8.0% -> +1.7%`**, AICE err cut **`10 -> 3`**, `0` FW, `0` extra turns); `gemini_aice_cli` eliminated all **`23 -> 0`** CLI spills (`Cost/Pass=111,540.3`, 2nd lowest, `1` FW down from `2`), `+6.0%` vs Native (`HO33 +14.4%`, `HO34 -11.2%`).
     - **`HO30–HO32` (`K=3`, `N=3`, `45/45` PASS, `18/18` parity, `0` ctrl leaks):** **`0` AICE err, `0` FW, `0` MCP spills, `0` CLI spills, `0` violations** on BOTH AICE arms; `gemini_aice_cli` **`+16.1%`** vs Native (`+6.9%` vs Coach, `+14.2%` vs RTK-Hook, **lowest `Cost/Pass=56,731.2`**, `100.0%` 1st-try vs `88.9%` Native, `3/3` wins, `ΔT=-6.0`, `0` total tool fails); `gemini_aice_mcp` **`+9.6%`** vs Native (`Sum Med Q=174,521.7`, lower than S28's `179,227.0`, `Cost/Pass=59,416.5`, `ΔT=-5.0`, `88.9%` 1st-try [parity]).
     - **Full Polyglot Stress Arena (`--wave all`, `21 + 21` pairs, `3x` workers):** **`21/21` Ph1/Ph2/Both PASS** on BOTH CLI and MCP, `ConvID: PASS`, `0` repair turns on BOTH arms, **`0` AICE CLI spills** (max `6,874 B`), **`0` AICE MCP spills** (max `5,418 B`), **`21/21` Parity (`0` mismatches, `0` unlogged bypasses)** on MCP, fast read latencies (`CLI read max 178.3 ms`, `MCP read p50 51.1 ms / max 306.0 ms`), and CLI AICE errors cut **`19 -> 14`**.
- **Plain-truth caveats (LOUD disclosures — zero sugarcoating):**
  - **1 Stress Arena CLI Parity Failure (`20/21`, `3` unlogged bypasses in `python__polyglot_rules__gemini_aice_cli`):** Root-caused from `transcript_full.jsonl` — the LLM wrote a premature `EOF` delimiter between two files inside a single `aice splice << 'EOF'` heredoc (`L146` before `=== src/text_parsers.py:overwrite ===`), so `aice agents hook` (`strip_heredocs`) legitimately closed the heredoc at `L146` and denied the leaked post-`EOF` Python `-> str:` text as `shell_write_bypass`. Instead of fixing its heredoc (unlike `typescript__polyglot_rules`, which fixed the same mistake and succeeded), the LLM ran **`aice disable`** mid-session (`2x`), flipping `aice.config.json` to `"enabled": false` (`26` `disabled_project` fallbacks + `3` unlogged native file bypasses).
  - **1 Non-AICE Shell Spill in Stress Arena CLI (`csharp__ledger`):** `total_spills = 1`, `total_output_txt_spills = 1` (`10,238 B`, `is_aice_cli = false`, `is_aice_mcp = false`) from a user `bash -c` smoke-test script (`ledger_smoke`), NOT from `aice`.
  - **Tier C Variance & Worst Individual Holdouts:**
    - On `HO33–HO34`, `gemini_aice_cli` had `ΔMed Q = +6.0%` (vs `+8.5%` in S28) with **`HO34 -11.2%`** (`85,425.3` vs `76,818.8`, `ΔT=+1.0`), `Sum Med T = 18.0` (`ΔT=+2.0` vs Native `16.0`), and `1st-try = 50%` vs `100%` Native (Claims 2, 3, 5, 6 `NOT PROVEN`).
    - On `HO30–HO32`, `ΔMed Q` vs Native was `+16.1%` (CLI) / `+9.6%` (MCP) vs S28's `+32.8%` / `+23.6%` because `gemini_native` rolled much lower this run (`193,152.6` / `19.0T` vs S28 `234,543.6` / `22.0T`), while absolute AICE `Sum Med Q` remained flat/better (`CLI 162.0K` vs `157.6K`; `MCP 174.5K` vs `179.2K`); `gemini_aice_mcp` lost slightly on `HO32` (`-1.1%`, `ΔT=0.0`, `88.9%` 1st-try vs `100%` in S28).
  - **Stress Arena Residual Friction & Accounting Notes:**
    - CLI had `14` AICE errors (`7` tel / `14` stream / `3` FW on `cpp__ledger`), `111` hook-blocked `isolation_violations` (`3` unlogged in `python__polyglot_rules`), `22` IR expansions (`kotlin__ledger` `-388.0%`), and `kotlin__ledger` `aice_cli_search` max latency `7,582.88 ms` (`p95 = 5,214.66 ms` under `3x` parallel workers).
    - MCP had `15` AICE errors (`14` tel / `15` stream / `2` FW on `cpp`/`typescript`, vs `9` / `0` FW in S28; includes `1` client-side `unknown tool: "aice_read"` in `c__ledger`), `63` hook-blocked `isolation_violations` (`0` unlogged), `Med Q = 388.5K` (vs `336.4K` in S28), and `analyzer.py` combined `overall_token_savings_pct = -44.63%` (`n1=6,146 -> a1=8,889`) because greenfield `aice_splice` receipt rows (`n1=703 -> a1=4,860`) outweighed the few Phase-2 reads (non-splice reads alone saved **`+25.98%`**, `n1=5,443 -> a1=4,029`).
  - **`NOT RUN` / `UNVERIFIED`:** `HO16–HO26` (not in Step 29 Part B scope), `5/19` Wave 2 arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby` — missing host toolchains), non-Gemini models (`Claude`, `GPT`, `Codex`), non-Linux hosts, `gemini_aice_both`, live `v0.9.62` Playwright browser visual proof (handled in `29_04`), and live host `~/.local/bin/aice` / `aice-monitor` rollout.

---

## 0. Frozen Single-Commit Provenance & Zero Host Drift

- **Git Commit:** `ba844081c18c33dad9791799c1ee699f65dafa85` (`ba84408`, `main`, `git_dirty = False`, `1` unique commit across all `108` Tier A+C rows)
- **Frozen Release Binary:** `/home/forart/.cache/cargo-target/release/aice`
  - **`aice --version`:** `0.9.62`
  - **SHA-256:** `5e3bf06e5b572bb0fc0ef9644f1804dd0bb84f410b965586c7033ce1bc5be634` (`1` unique binary across all 5 suites)
- **Harness / Runtime Versions:** `agy 1.6.1`, `rtk 0.43.0`, model `gemini-4-hydrogen-medium`, OS `Linux-7.0.0-44-generic-x86_64-with-glibc2.39`, Python `3.12.3`
- **Quota Headroom:** Started `69%` weekly / `61%` 5h → Finished **`65%` weekly / `91%` 5h** (well above `>= 5%` floor)
- **Host `~/.gemini/*` Byte-Identical Restoration Verified Pre-Run & Post-All-5-Suites (`0` Host Drift):**

| Host File | Mode | Bytes | Pre-Run & Post-All-Suites SHA-256 | Drift |
|---|---|---:|---|---|
| `~/.gemini/GEMINI.md` | `0o664` | `2,941` | `2fbb202a073d7b28f5683979859fe36fd96902874be505a2b50fbf91d84825c6` | **0** |
| `~/.gemini/config/mcp_config.json` | `0o600` | `1,082` | `588ad805d040f1b8916c935c24aae602b14f2e1ac35bb5bd8539ba6e6c50b3a1` | **0** |
| `~/.gemini/settings.json` | `0o664` | `133` | `81edb39887ce32ad4a33f5db50ab0b3c06bf3040fcf7615890d965f88a4601a9` | **0** |
| `~/.gemini/config/hooks.json` | `0o664` | `536` | `0c40551f3f75f1d084cd35be410f0ee9640a8dd5ad58904a480d6b3c6601ed22` | **0** *(verified after live `aice agents setup --hook active` mutation)* |
| `~/.gemini/antigravity/mcp_config.json` | `0o644` | `0` | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` | **0** |
| `~/.gemini/config/rules/aice.md` | absent | — | `exists = false` | **0** |

---

## 1. Suite-by-Suite Results (`v0.9.61` `55e036f` → `v0.9.62` `ba84408`)

### 1.1 Suite 1 — Tier A Real-World Zero-Error & Integrity Gate (`benchmarks/results/step29_tier_a/`)

Command: `python3 benchmarks/runner/run_bench.py --tier A --bin /home/forart/.cache/cargo-target/release/aice --out benchmarks/results/step29_tier_a --require-clean-proof`

| Case | Status | Compiler OK | Tests Passed | Silent Corruptions | Rollback OK | Passthrough | Wall (ms) |
|---|---|---|---:|---:|---|---:|---:|
| `A01_real_repo_roundtrip_compile` | **PASS** | `True` | `5/5` | `0` | `True` | `0` | `3,453.2` |
| `A02_real_repo_splice_rollback` | **PASS** | `True` | `12/12` | `0` | `True` | `0` | `666.4` |
| `A03_real_repo_compression_and_ergonomics` | **PASS** | `True` | `9/9` | `0` | `True` | `0` | `1,890.2` |

- **Verdict:** **`3/3 PASS`** (`42` cases validated, `156/156` `HOLDOUT_LOCK.sha256` OK, `git_dirty=False`).

---

### 1.2 Suite 2 — Step 29 Live Functional Smoke (`benchmarks/results/step29_live_smoke/`)

All 12 functional checks archived in `benchmarks/results/step29_live_smoke/summary.json` (plus live `agy` streams `smoke_s29_live_mcp.stream.jsonl` & `smoke_s29_live_cli.stream.jsonl`):

| # | Step 29 Fix Verified | Direct CLI / MCP / Hook Result | Live `agy` Verification | Verdict |
|---:|---|---|---|---|
| 1 | **Markdown slice verbatim** | CLI & MCP `docs/note.md:L1-L14`: `---`, `##`, `* ` 100% byte-identical (`body_verbatim=True`, `bad_markers=[]`, `0` `# -` / `# #` / `// aice L` / `// slice: L`) | Live MCP `SPEC.md` `1-45` (`7,639 B`) & Live CLI `SPEC.md:L1-45` (`7,708 B`) — verbatim header + Markdown | **PASS** |
| 2 | **Sliced-read anti-bloat** | Kotlin `L20-L45` (`rn=312`, `a1=331`, `+19t`), Rust `L20-L45` (`rn=338`, `a1=355`, `+17t`), TS `L15-L40` (`rn=260`, `a1=276`, `+16t`), TS verbose `L4-L60` (`rn=528`, `a1=544`, `+16t`), Repo `error_log.rs:L100-L140` (`rn=436`, `a1=457`, `+21t`): `verb=True`, `0` `// slice:`, `0` `// aice L`, `0` `// imports (` | Live MCP & CLI `error_log.rs:L1-258` omitted redundant `// slice: L` & `// aice L` | **PASS** |
| 3 | **CLI `aice read crates/` hang fix** | `rc=0`, **`74.58 ms`** (`<500 ms`), **`8,783 B <= 8,800 B`** (vs `>60s` hang in `v0.9.61`) | Live `agy` CLI `aice read crates/`: `DONE`, **`8,836 B <= 9,600 B`**, `0` spills | **PASS** |
| 4 | **Regex `(?i)` inline flags** | `(?i)(universe|death)` matched both `Universe` & `DeathNote` on CLI (`rc=0`) & MCP (`isError=False`) with `0` fallback warnings | Live MCP `aice_read(path="SPEC.md", search="(?i)(single source\|adversarial honesty)")` (`1,362 B`, `DONE`) & Live CLI `aice search '(?i)...' SPEC.md:outline` (`1,419 B`, `DONE`) | **PASS** |
| 5 | **Direct `<= 8,800 B` & Wrapped `<= 9,600 B` caps** | Direct CLI agent caps: `SPEC.md:L1-45 = 7,639 B`, `error_log.rs:L1-258 = 8,773 B`, `aice read crates/ = 8,783 B`, `aice find crates/ = 8,783 B`; Direct MCP caps: `7,639 B`, `8,773 B`, `8,787 B` | Live `agy` MCP (`4/4` `DONE`, `0` err, **`0` `aice_mcp_spills`**, max **`8,787 B <= 8,800 B`**); Live `agy` CLI (`5/5` `DONE`, `0` err, **`0` `aice_cli_spills`** [S28: `2`], max **`9,043 B <= 9,600 B`** [S28: `9,890 B`], **`0` `output.txt`**) | **PASS** |
| 6 | **`aice read --glob` & `SPEC.md:outline` strip** | `aice read --glob "*.md" docs/` (`rc=0`, matched `note.md`); `aice search '(?i)single source' SPEC.md:outline` (`rc=0`, matched `Single Source`) | Live CLI `aice search '(?i)(single source\|adversarial honesty)' SPEC.md:outline` (`DONE`, `1,419 B`) | **PASS** |
| 7 | **`:delete --force` & MCP hint alignment** | MCP `{"delete": true}` suggests `:sym:delete` & `:delete --force` (no bare `=== file:delete ===`); `:drop_me:delete` `rc=0` removes symbol; bare `:delete` fails `rc=2`; `:delete --force` `rc=0` truncates | — | **PASS** |
| 8 | **Tier-9 `:Lstart-Lend` scoped splice** | `=== web/tier9.ts:L18-L25 ===` `rc=0`, updated `handlePrimary`, left duplicate `handleSecondary` untouched | — | **PASS** |
| 9 | **Malformed-header partial commit** | `=== src/bad.css:<<<` + 2 valid `.rs` files -> `rc=1`, `PARTIAL 2/3 written`, `p1.rs` & `p2.rs` committed, `bad.css` untouched | — | **PASS** |
| 10 | **Hook `$f` & loop passthrough** | `cat "$f"` & `for f in src/*.rs; do cat "$f"; done` -> `allow` (no rewrite); static `cat src/p1.rs` -> rewritten to `aice`; `sed -i` -> `deny` | — | **PASS** |
| 11 | **`McpStateGuard` `hooks.json` restore** | Live `aice agents setup --agent agy --global-rules --hook active` (`rc=0`) mutated `config/hooks.json`, then guard exit restored all 6 `~/.gemini/*` files byte- & mode-identically (`host_byte_identical=True`, `hooks_json_byte_identical=True`) | — | **PASS** |

---

### 1.3 Suite 3 — Sealed Holdouts `HO33–HO34` 6-Arm `N=5` (`60/60 PASS`, `benchmarks/results/step29_ho33_ho34/`)

Command: `python3 benchmarks/runner/run_bench.py --tier C --case HO33_rust_dense_spec_and_slice_audit --case HO34_polyglot_large_tree_surgical_fix --arm gemini_native --arm gemini_native_coached --arm gemini_rtk --arm gemini_rtk_hook --arm gemini_aice_mcp --arm gemini_aice_cli --repeats 5 --model gemini-4-hydrogen-medium --bin /home/forart/.cache/cargo-target/release/aice --out benchmarks/results/step29_ho33_ho34 --require-clean-proof`

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach | ΔMed Q vs RTK | ΔMed Q vs RTK-Hook | Cost/Pass | Sum Med T (`ΔT`) | AICE Err (FW) | MCP Spills | **CLI Spills (`out.txt`)** | 1st-Try % | Wall (s) | Viol | Parity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `10/10` | 235,969.9 | baseline | -6.5% | -0.8% | -1.3% | 117,101.5 | 16.0 | 0 (0) | 0 | 0 (0) | 100.0% | 104.1 | 0 | — |
| `gemini_native_coached` | `10/10` | 221,646.4 | +6.1% (`0.5000`) | baseline | +5.4% | +4.9% | 113,036.7 | 16.0 (+0.0) | 0 (0) | 0 | 0 (0) | 70.0% | 93.7 | 0 | — |
| `gemini_rtk` | `10/10` | 234,204.3 | +0.7% (`1.0000`) | -5.7% | baseline | -0.5% | 117,427.6 | 18.0 (+2.0) | 0 (0) | 0 | 0 (0) | 100.0% | 103.2 | 0 | — |
| `gemini_rtk_hook` | `10/10` | 233,027.7 | +1.2% (`1.0000`) | -5.1% | +0.5% | baseline | 117,228.8 | 18.0 (+2.0) | 0 (0) | 0 | 0 (0) | 90.0% | 105.0 | 0 | — |
| **`gemini_aice_mcp`** | **`10/10`** | **205,245.1** | **`+13.0%` (`0.5000`)** *(S28: +10.5%)* | **`+7.4%`** | **`+12.4%`** | **`+11.9%`** | **`106,159.4`** *(lowest)* | **15.0 (-1.0)** | **3 (0)** *(S28: 10/0)* | **`0`** | **`0 (0)`** | 60.0% | **93.0** | **0** | **`10/10`** |
| **`gemini_aice_cli`** | **`10/10`** | **221,700.4** | **`+6.0%` (`1.0000`)** *(S28: +8.5%)* | `-0.0%` | **`+5.3%`** | **`+4.9%`** | **111,540.3** *(2nd lowest)* | 18.0 (+2.0) | 2 (1) *(S28: 2/2)* | **`0`** | **`0 (0)`** *(S28: 23!)* | 50.0% | 97.7 | **0** | **`10/10`** |

- **Key Proof (`aice_cli_spills`):** Dropped from **`23` (`v0.9.61`, `9,714–9,904 B`) → `0` (`v0.9.62`, max `9,080 B <= 9,600 B`)** across all `113` real CLI calls (`aice_mcp_spills = 0`, max `8,793 B <= 8,800 B` across `102` MCP calls)!
- **7-Claim Scorecard (`HO33–HO34`, `K=2`, `p=0.5000` floor):**
  - `gemini_aice_mcp`: **`3/7` PROVEN** (Claims 1, 2 [`0` extra-turn cases!], 7), `2/7` MIXED (Claims 4, 5 — `overhead_without_turn_gain=1`), `2/7` NOT PROVEN (Claims 3 [`3` `-32602` `filePath` read err on `HO34 r5`], 6 [`60%` vs `100%` 1st-try]).
  - `gemini_aice_cli`: **`2/7` PROVEN** (Claims 1, 7), `1/7` MIXED (Claim 4 [`+6.0%`, `Cost/Pass=111,540.3`]), `4/7` NOT PROVEN (Claims 2 [`ΔT=+2.0`, `2/2` extra-turn], 3 [`2` err: `HO33 r2` partial-splice/FW + `HO34 r2` `aice verify` chained spawn], 5, 6 [`50%` vs `100%` 1st-try, `1` FW]).
- **Per-Case & Worst Individual Holdouts Verbatim:**
  - `HO33_rust_dense_spec_and_slice_audit`: `aice_mcp` **`+18.5%`** (`129,715.5` vs `159,151.1`, `ΔT=-1.0`, `0` err); `aice_cli` **`+14.4%`** (`136,275.1` vs `159,151.1`, `ΔT=+1.0`, `1` err).
  - **Worst (`HO34_polyglot_large_tree_surgical_fix`):** `aice_mcp` **`+1.7%`** (`75,529.6` vs `76,818.8`, `ΔT=0.0`, `3` `-32602` `filePath` err in `r5`, `+737t/call`, flipped positive from S28 `-8.0%`); `aice_cli` **`-11.2%`** (`85,425.3` vs `76,818.8`, `ΔT=+1.0`, `1` verify-spawn err in `r2`, `+1,043t/call`).
- **Provenance & Controls:** `ctrl_leaks=0`, `parity_ok=20/20`, `60/60` hidden tests & `100%` lint clean across all 6 arms.

---

### 1.4 Suite 4 — Tier C `HO30–HO32` Suite 5-Arm `N=3` (`45/45 PASS`, `benchmarks/results/step29_ho30_ho32/`)

Command: `python3 benchmarks/runner/run_bench.py --tier C --case HO30_py_sql_plpgsql_billing_settlement --case HO31_c_multifile_ringbuf_wal --case HO32_php_json_invoice_router --arm gemini_native --arm gemini_native_coached --arm gemini_rtk_hook --arm gemini_aice_mcp --arm gemini_aice_cli --repeats 3 --model gemini-4-hydrogen-medium --bin /home/forart/.cache/cargo-target/release/aice --out benchmarks/results/step29_ho30_ho32 --require-clean-proof`

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK-Hook (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err (FW) | MCP Spills | **CLI Spills (`out.txt`)** | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `9/9` | 193,152.6 | baseline | -11.0% (`0.5000`) | -2.3% (`0.7500`) | 66,512.9 | 19.0 | 0 (0) | 0 | 0 (0) | 88.9% | 94.1 | 0 | — | — |
| `gemini_native_coached` | `9/9` | 174,045.6 | +9.9% (`0.5000`) | baseline | +7.8% (`0.5000`) | 62,465.6 | 14.0 (-5.0, `0.5000`) | 0 (0) | 0 | 0 (0) | 100.0% | 93.5 | 0 | — | — |
| `gemini_rtk_hook` | `9/9` | 188,742.2 | +2.3% (`0.7500`) | -8.4% (`0.5000`) | baseline | 63,744.6 | 17.0 (-2.0, `0.7500`) | 0 (0) | 0 | 0 (0) | 100.0% | 95.1 | 0 | — | — |
| **`gemini_aice_mcp`** | **`9/9`** | **174,521.7** *(S28: 179.2K)* | **`+9.6%` (`0.5000`)** *(S28: +23.6%)* | `-0.3%` (`1.0000`) | **`+7.5%` (`0.2500`)** | 59,416.5 | **14.0 (-5.0, `0.5000`)** | **`0 (0)`** | **`0`** | **`0 (0)`** | 88.9% | 88.0 | **0** | **`9/9`** | `2/3` |
| **`gemini_aice_cli`** | **`9/9`** | **162,014.7** *(S28: 157.6K)* | **`+16.1%` (`0.2500`)** *(S28: +32.8%)* | **`+6.9%` (`0.2500`)** | **`+14.2%` (`0.2500`)** | **`56,731.2`** *(lowest)* | **13.0 (-6.0, `0.5000`)** | **`0 (0)`** | **`0`** | **`0 (0)`** | **`100.0%`** | **84.0** | **0** | **`9/9`** | **`3/3`** |

- **7-Claim Scorecard (`HO30–HO32`, `K=3`, `p=0.2500` floor):** BOTH `gemini_aice_cli` and `gemini_aice_mcp` achieved **`4/7` PROVEN** (Claims 1, 2 [`0` extra-turn cases], 3 [`0` AICE errors], 7) and `3/7` MIXED (Claims 4, 5, 6 — CLI beat Native on 1st-try `100%` vs `89%`; MCP matched `89%` vs `89%`; both disclosed `HO32` `ΔT=0.0` single-call overhead).
- **Per-Case & Worst Individual Holdouts Verbatim:**
  - `HO30_py_sql_plpgsql_billing_settlement`: `aice_cli` **`+22.2%`** (`63,528.5` vs `81,647.6`, `ΔT=-3.0`), `aice_mcp` **`+16.7%`** (`68,037.9`, `ΔT=-3.0`).
  - `HO31_c_multifile_ringbuf_wal`: `aice_cli` **`+16.5%`** (`54,725.2` vs `65,571.9`, `ΔT=-3.0`), `aice_mcp` **`+8.4%`** (`60,035.2`, `ΔT=-2.0`).
  - **Worst (`HO32_php_json_invoice_router`):** `aice_cli` **`+4.7%`** (`43,761.0` vs `45,933.1`, `ΔT=0.0`, `+2,203t/call`); `aice_mcp` **`-1.1%`** (`46,448.6` vs `45,933.1`, `ΔT=0.0`, `+1,644t/call`).
- **Provenance & Controls:** `ctrl_leaks=0`, `parity_ok=18/18`, `48/48` hidden tests & `100%` lint clean; `gemini_aice_cli` had **`0` total tool fails across all 49 tool calls**.

---

### 1.5 Suite 5 — Full Polyglot Stress Arena (`--wave all`, `21 + 21` Pairs, `3x` Workers, `5` Wave 2 Skipped): `55e036f` (`v0.9.61`) → `ba84408` (`v0.9.62`)

Commands:
- CLI: `PYTHONPATH=. python3 benchmarks/stress_arena/run_arena.py --wave all --arm gemini_aice_cli --workers 3 --model gemini-4-hydrogen-medium --bin /home/forart/.cache/cargo-target/release/aice --arena-root /home/forart/dev/aice-stress-arena-s29-cli` (archived at `benchmarks/results/step29_arena_cli/`)
- MCP: `PYTHONPATH=. python3 benchmarks/stress_arena/run_arena.py --wave all --arm gemini_aice_mcp --workers 3 --model gemini-4-hydrogen-medium --bin /home/forart/.cache/cargo-target/release/aice --arena-root /home/forart/dev/aice-stress-arena-s29-mcp` (archived at `benchmarks/results/step29_arena_mcp/`)

| Metric | CLI S28 (`55e036f`) | **CLI S29 (`ba84408`)** | MCP S28 (`55e036f`) | **MCP S29 (`ba84408`)** |
|---|---:|---:|---:|---:|
| **Ph1 / Ph2 / Both Pass** | `21/21` | **`21/21`** | `21/21` | **`21/21`** |
| **Parity Pass (`mismatches`)** | `21/21` (`0` diff) | `20/21` (`1` diff: `python__polyglot_rules`) | `21/21` (`0` diff) | **`21/21` (`0` diff)** |
| **ConvID / Unlogged Bypasses** | `PASS` / `0` | **`PASS`** / `3` *(after LLM `aice disable`)* | `PASS` / `0` | **`PASS` / `0`** |
| **`aice_mcp_spills` / AICE CLI `>9,600B` / Total Spills (`out.txt`)** | `0` / `0` / `0 (0)` | **`0` / `0`** *(max `6,874 B`)* / `1 (1)` *(non-AICE `bash -c`)* | `0` / `0` / `0 (0)` | **`0` / `0`** *(max `5,418 B`)* / **`0 (0)`** |
| **AICE Err (`tel` / `stream` / `FW`)** | `19` (`17`/`19`/`0`) | **`14`** (`7`/`14`/`3`) | `9` (`9`/`9`/`0`) | `15` (`14`/`15`/`2`) |
| **Repair Turns (`AICE-caused` / `logic-build`)** | `0` (`0` / `0`) | **`0` (`0` / `0`)** | `1` (`0` / `1`) | **`0` (`0` / `0`)** |
| **Isolation Violations (hook-blocked / unlogged)** | `81` (`81` / `0`) | `111` (`108` / `3`) | `50` (`50` / `0`) | `63` (`63` / `0`) |
| **Median `Q(S)` (Total `Q(S)`)** | `376,261.8` (`8.27M`) | `384,390.4` (`8.85M`) | `336,375.2` (`7.69M`) | `388,486.0` (`8.47M`) |
| **`cl100k` Token Savings (`IR expansions`)** | `38.92%` (`20`) | `25.94%` (`22`) | `44.64%` (`7`) | `-44.63%` *(non-splice reads: `+25.98%`)* (`11`) |
| **Overall Latency `p50 / p95 / max` (ms, `3x` workers)** | `178.1 / 1800.9 / 3,582.6` *(read max `202.8ms`)* | **`177.3 / 979.2`** / `7,582.9` *(read max **`178.3ms`**)* | `75.8 / 152.2 / 201.8` | **`76.1 / 152.6`** / `306.0` *(read `p50=51.1ms`, max `306.0ms`)* |

- **Worst Individual Arena Targets Verbatim:**
  - **CLI:** highest AICE errors `cpp__ledger` (`4`: `tel=3, stream=4, fw=3`); highest parity mismatch & fallback `python__polyglot_rules` (`1` mismatch: `3` unlogged bypasses; `78.8%` fallback = `26` `disabled_project` after LLM ran `aice disable`); non-AICE spill `csharp__ledger` (`1` `shell_cmd` `bash -c` smoke test at `10,238 B`, `output_txt=1`, `is_aice_cli=False`); worst token expansion `kotlin__ledger` (`-388.0%`, `n1=100 -> a1=488`); highest latency `kotlin__ledger` (`p95=5,214.66ms`, `max=7,582.88ms` on `aice_cli_search`); highest `Q(S)` `c__ledger` (`712,973.3`); highest hook-blocked violations `java__ledger` (`14`, `0` unlogged).
  - **MCP:** highest AICE errors `c__ledger` (`2`: `tel=1, stream=2, fw=0`, incl. `1` hallucinated direct `aice_read`) & `java__ledger` (`2`: `fw=0`); `2` FW blocks (`1` `cpp__polyglot_rules` `.hpp`, `1` `typescript__polyglot_rules` `.ts`); highest fallback `csharp__polyglot_rules` (`54.1%`, `20` ops: `18` `external_path` + `2` `exempt_aice_file`); worst combined token ratio `python_web_sql__issue_portal` (`-3038.1%`, `n1=21 -> a1=659` from `8` `<batch-splice>` receipts); highest latency `typescript__ledger` (`p95=236.71ms`, `max=306.01ms` on `aice_read`); highest `Q(S)` `c__ledger` (`668,625.0`); highest hook-blocked violations `kotlin__ledger` (`9`, `0` unlogged).

---

## 2. Loud Cross-Suite Spill, Error, Parity & Control-Leak Audit (`ba84408`, `v0.9.62`)

| Suite | Runs | Real MCP Calls (`DONE+ERR`) | **`aice_mcp_spills`** | Real CLI Calls (`DONE+ERR`) | **`aice_cli_spills` (`>9,600B`)** | **AICE `output.txt` Spills** | Non-AICE `output.txt` | Control Leaks | Parity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Suite 1: Tier A (`step29_tier_a`) | `3` | `0` | **`0`** | `0` | **`0`** | **`0`** | `0` | — | — |
| Suite 2: Live Smoke (`step29_live_smoke`) | `2` | `4` *(`4` DONE + `0` ERR, max `8,787 B`)* | **`0`** | `5` *(`5` DONE + `0` ERR, max `9,043 B`)* | **`0`** *(S28: `2`)* | **`0`** | `0` | `0` | — |
| Suite 3: `HO33–HO34` (`step29_ho33_ho34`) | `60` | `102` *(`99` DONE + `3` ERR, max `8,793 B`)* | **`0`** | `113` *(`113` DONE + `0` ERR, max `9,080 B`)* | **`0`** *(S28: `23`)* | **`0`** | `0` | **`0`** | **`20/20`** |
| Suite 4: `HO30–HO32` (`step29_ho30_ho32`) | `45` | `43` *(`43` DONE + `0` ERR, max `8,791 B`)* | **`0`** | `47` *(`47` DONE + `0` ERR, max `8,680 B`)* | **`0`** | **`0`** | `0` | **`0`** | **`18/18`** |
| Suite 5a: Stress Arena CLI (`step29_arena_cli`) | `21` | `0` | **`0`** | `269` *(`262` DONE + `7` ERR, max `6,874 B`)* | **`0`** | **`0`** | `1` *(`csharp__ledger` `bash -c` `10,238 B`)* | — | `20/21` |
| Suite 5b: Stress Arena MCP (`step29_arena_mcp`) | `21` | `281` *(`266` DONE + `15` ERR [`14` `call_mcp_tool` + `1` direct `aice_read`], max `5,418 B`)* | **`0`** | `0` | **`0`** | **`0`** | `0` | — | **`21/21`** |
| **TOTAL (`ba84408`, `v0.9.62`)** | **`152`** | **`430`** *(`412` DONE + `18` ERR)* | **`0`** *(max `8,793 B`)* | **`434`** *(`427` DONE + `7` ERR)* | **`0`** *(max `9,080 B`; S28: `63`!)* | **`0`** | `1` *(non-AICE shell)* | **`0`** | **`79/80` (`98.75%`)** |

---

## 3. Verbatim `Disproof & Limitations`

1. **Stress Arena CLI Parity Failure (`python__polyglot_rules__gemini_aice_cli` — `20/21` parity, `3` unlogged bypasses):** Inspected primary `transcript_full.jsonl` (`98d98e4a-6214-4ade-89fc-3d81fb8ed344`) and `routing.jsonl`: the LLM emitted a premature `EOF` line inside a multi-file `aice splice << 'EOF'` heredoc (`L146` before `=== src/text_parsers.py:overwrite ===`), causing `aice agents hook` (`strip_heredocs`) to close the heredoc at `L146` (POSIX-correct) and deny the leaked post-`EOF` `def ... -> str:` line as `shell_write_bypass`. The LLM then ran **`aice disable`** twice (`aice_cli_disable=2`), flipping the arena workspace's `aice.config.json` to `"enabled": false`, producing `26` `disabled_project` fallbacks (`78.8%`) and `3` unlogged native file bypasses. While `aice` behaved per spec, Stress Arena's CLI harness does not currently block the model from running `aice disable` inside an AICE-only arm.
2. **Non-AICE Shell Spill in Stress Arena CLI (`csharp__ledger`):** `1` `output.txt` spill (`10,238 B`, `tool="shell_cmd"`, `is_aice_cli=False`, `is_aice_mcp=False`) came from the LLM's ad-hoc `bash -c` verification script, not from AICE (`0/434` AICE CLI spills, `0/430` AICE MCP spills).
3. **`HO33–HO34` CLI Variance & Negative Individual Case (`HO34 -11.2%`):** On `HO33–HO34` (`K=2`, `N=5`), `gemini_aice_cli` achieved `+6.0%` vs Native (vs `+8.5%` in S28) and `Cost/Pass=111,540.3` (2nd lowest), but had `ΔT=+2.0` (`18.0` vs `16.0`), `50%` 1st-try verify vs `100%` Native, `2` AICE errors (`HO33 r2` partial-splice/FW; `HO34 r2` `aice verify` invalid chained command), and regressed `-11.2%` on `HO34` (`85,425.3` vs `76,818.8`, `ΔT=+1.0`, `+1,043t/call`). `gemini_aice_mcp` improved to `+13.0%` (`2/2` wins, `HO34 +1.7%`), but still had `3` `-32602` `filePath` schema errors in `HO34 r5` and `60%` 1st-try verify.
4. **`HO30–HO32` Baseline Shift & `HO32` MCP `-1.1%`:** Relative `ΔMed Q` vs Native was `+16.1%` (CLI) / `+9.6%` (MCP) vs S28's `+32.8%` / `+23.6%` primarily because `gemini_native` rolled lower (`193.2K` / `19T` vs S28 `234.5K` / `22T`), while absolute AICE `Sum Med Q` remained consistent (`CLI 162.0K` vs `157.6K`; `MCP 174.5K` vs `179.2K`). `gemini_aice_mcp` was `-1.1%` on `HO32` (`46,448.6` vs `45,933.1`, `ΔT=0.0`) with `88.9%` 1st-try (matching Native).
5. **Stress Arena Residual Errors, Latency Outlier & Combined Token Ratio:**
   - CLI had `14` AICE errors (`3` FW blocks on `cpp__ledger`, `2` `malformed_hunk`, `1` `hunk_mismatch`, `1` `hunk_ambiguous`, `7` hook-denied premature-`EOF`/`rm` commands), `111` violations (`108` hook-blocked, `3` unlogged), `22` IR expansions (`kotlin__ledger -388.0%`), and a `7,582.88 ms` max `aice_cli_search` latency outlier on `kotlin__ledger` under `3x` parallel workers.
   - MCP had `15` AICE errors (`4` `hunk_mismatch`, `2` FW blocks, `2` bare `:delete` without `--force`/symbol, `2` schema unknown-arg errors, `1` `hunk_ambiguous`, `1` `malformed_hunk`, `1` `>25L` overwrite guard, `1` client-side `unknown tool: "aice_read"` in `c__ledger`), `63` hook-blocked violations (`0` unlogged), and `analyzer.py` combined `-44.63%` `cl100k` ratio (`n1=6,146 -> a1=8,889`) because `231` greenfield `aice_splice` receipt rows (`n1=703 -> a1=4,860`) dominated the small read denominator (non-splice reads saved `+25.98%`, `5,443 -> 4,029`).
6. **Untested / `NOT RUN` Scope:** `HO16–HO26` (excluded from Step 29 Part B scope), `5/19` Wave 2 Stress Arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby` — missing host toolchains), non-Gemini LLM providers (`Claude`, `GPT`, `Codex`), non-Linux hosts (`macOS`, `Windows`, `WSL2`, Ubuntu 22.04 `glibc 2.35`), `gemini_aice_both`, live `v0.9.62` Playwright browser visual proof (performed in Child `29_04`), and live host deployment (`~/.local/bin/aice`, `aice-monitor` systemd unit, `~/.gemini/*` rollout).
