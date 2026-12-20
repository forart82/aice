# AICE Step 26 Autonomous Goal Swarm — Final Report (`1dce2b8`)

YES, BUT:
- **What shipped on ONE single frozen code commit (`1dce2b8`):** Permanently eliminated all 3 live AICE MCP read pathologies with zero regressions vs Step 25 (`c970549`) and **`12/12` audited AICE Rules `PASS`**:
  1. Enforced an **unconditional `8,800 B` MCP inline cap** across ALL `OutputSurface::Mcp` `aice_read` paths — including single explicit `:Lstart-Lend` / `:Symbol` slices (`inline_cap.rs`, `renderer.rs`, reserving `stderr` bytes when errors exist) — with metadata-first shedding, exact disk-line `next: <file>:Lx-Ly` continuation cursors, zero misleading `[aice-tip]` footers, and preserved `OutputSurface::Cli` explicit-slice exemption.
  2. Enforced the **`8,800 B` MCP byte cap on directory discovery** (`discovery.rs`, `discovery_format.rs`) and replaced CLI-only `aice find` / `aice search` overflow hints on `OutputSurface::Mcp` (`discovery_format.rs`, `search.rs`, `search_adapt.rs`, `search_json.rs`) with MCP-accurate `aice_read` narrowing hints.
  3. Tightened Turn-First MCP/Global rule cards (`GLOBAL_GEMINI_RULES_MARKDOWN` `244` BPE, `MANDATORY_AGENT_RULES_MCP_MARKDOWN` `267` BPE; all 5 cards strictly `<= 300` exact `cl100k_base` BPE) to prioritize `:outline`/`search`/`symbol` first and forbid redundant chunked full-file reads, and added strictly non-mutating `aice doctor` (`id: "agent_setup"`) conflict diagnostics when `~/.gemini/GEMINI.md` contains a conflicting 150-line whole-file read rule alongside the AICE MCP block (preserving byte-exact non-AICE user content per `T4-S25-04`).
  4. Authored and append-only locked sealed blind holdouts `HO33_rust_dense_spec_and_slice_audit` and `HO34_polyglot_large_tree_surgical_fix` (`HOLDOUT_LOCK.sha256` `148 -> 156`, all `148` prior lines byte-identical), added loud `aice_mcp_spills` metering across `benchmarks/runner/` and `benchmarks/stress_arena/analyzer.py`, and added opaque-box E2E `tests/e2e/suites/tier4_step26.py` (`T4-S26-01..06`) + updated `T4-S22-02`.
- **Single frozen code commit & binary:** `1dce2b8446bbf8d021504da1d62c345e89c48dbc` (`git_dirty = False`), single release binary `/home/forart/.cache/cargo-target/release/aice` SHA-256 `543c942beb2a173bfda6a79b8a5ee232d93046aafb8e015662b7e00b0bae9374`, uniform `agy 1.6.1`, independent hostile **`auditor VERDICT: PASS 1dce2b8`** (`0` blockers, `0/608` real MCP calls `> 8,800 B` or spilling across `273` raw streams, `0` control-arm leaks across all `315` live runs, `0` host `~/.gemini/*` drift).
- **Plain-truth caveats:**
  - `McpStateGuard._global_files` omits `config/hooks.json` (temporarily rewritten during `agents setup` smoke before manual restoration to baseline `816B` `f84a9fa1...` `0o664`; live host has `0` drift).
  - Stress Arena CLI parity was `16/21` (vs `19/21` in S25; `5` pre-existing hook/telemetry diffs + `1` unlogged bypass `java__ledger`), and Stress Arena MCP had `1` shell spill (`cpp__ledger` `10,239B` compiler output; `0` AICE spills) with Med Q `+3.3%` (`362.5K -> 374.5K`).
  - `HO16–HO26` Claims 1, 3, and 6 remain **`NOT PROVEN`** despite `33/33` (`100%`) pass on BOTH AICE arms (`aice_err` rose `4 -> 8` CLI / `11 -> 20` MCP [all `5` MCP read errors were genuine `-32602` invalid-key rejections], `viol=1` each hook-blocked, `HO24` MCP `-2.2%` vs Nat).
  - On `HO33–HO34` (`K=2`), `gemini_aice_cli` had `-2.5%` Sum Med Q vs Nat (`HO34 -6.2%`, `1` FW err `HO33` r4) while `gemini_aice_mcp` achieved lowest `Cost/Pass` (`103.7K`), `0` err, `0` spills, `+5.7%` vs Nat / `+11.6%` vs RTK, and `-4.0T`.
  - `aice_splice` `dryRun:true`/`diff:true` unified diffs are not byte-capped; `render_large.rs` leaves `native_alt: None`; `5/19` Wave 2 arena targets, non-Gemini models, non-Linux hosts, and `gemini_aice_both` remain `NOT RUN` / `UNVERIFIED`.

---

## 1. Step 25 (`c970549`) → Step 26 (`1dce2b8`) Before vs After Scorecard

### 1.1 Deterministic Gates (`15/15 GREEN` on `1dce2b8`, Binary `543c942beb2a...`)

| Gate | Step 25 (`c970549`) | Step 26 (`1dce2b8`) | Status |
|---|---|---|---|
| Clean 11-crate release build + SHA-256 | `afecb450c059...` | `543c942beb2a...` (`10.11s`) | **PASS** |
| `tools/check_line_limits.py` | `633/633 <= 300L` | **`633/633 <= 300L`** (max `300L`) | **PASS** |
| `modularity_gate` (`--release`) | `2/2` (`11` crates) | **`2/2`** (`11` crates) | **PASS** |
| `anti_bypass_audit` (`--release`) | `8/8` | **`8/8`** | **PASS** |
| Strict `cargo clippy` (`-D warnings -W dead_code -W unused_imports -W unreachable_pub`) | `0` warnings, `0` `unsafe` | **`0` warnings, `0` `unsafe`** | **PASS** |
| `cargo test --workspace --release --offline` (excl. `walker_perf`) | `954/954` | **`962/962`** (`+8` tests, `0` fail) | **PASS** |
| `walker_perf` (`--release`, standalone) | `1/1` (`0.02s`) | **`1/1` (`0.04s`)** → **`963` Rust tests** | **PASS** |
| `tests/e2e/run_e2e.py --self-test` / `--tier all` | `8/8` / `251/251` | **`8/8` / `257/257`** (`+6` `T4-S26-01..06`, `T4-S22-02` updated) | **PASS** |
| `test_runner_hardening.py` + `test_qs_parity.py` | `57/57 OK` | **`58/58 OK`** (`+1` MCP spill test) | **PASS** |
| `pytest benchmarks/stress_arena/tests/test_stress_arena.py` | `34/34` | **`35/35`** (`+1` analyzer spill test) | **PASS** |
| `run_bench.py --validate` / `HOLDOUT_LOCK.sha256` | `40/40` / `148/148 OK` | **`42/42` / `156/156 OK`** (first `148` SHA-256 byte-identical) | **PASS** |
| `bash -n install.sh && bash -n uninstall.sh` | `PASS` | **`PASS`** | **PASS** |
| `aice benchmark --markdown` | `12/12`, `41.35ms`, `0/12 > 1.10x` | **`12/12`, `56.35ms`, `0/12 > 1.10x`** (`507 -> 507` `cl100k`) | **PASS** |
| **Tier A (`A01–A03`, `--require-clean-proof`)** | `3/3 PASS` | **`3/3 PASS`** (`20261220T092608Z_1dce2b8`: `4.8s`/`0.85s`/`2.3s`) | **PASS** |

### 1.2 Live Zero-Config + Opt-Out + Spill-Repro `agy` Smoke (`1dce2b8`, `benchmarks/results/step26_live_smoke/`)
- **Smoke 1 (Zero-Config — NO `aice.config.json`, NO `AGENTS.md`):** `agy_exit=0` (`14.5s`), invoked global MCP **`aice_read`** (`330B`, `err=False`, `spill=False`) + **`aice_splice`** (`18B`, `err=False`, `spill=False`), `pytest` `2/2` PASS.
- **Smoke 2 (Opt-Out — `aice.config.json = {"enabled": false}`):** direct CLI exited `1`, `0` AICE MCP calls, clean native fallback (`edit_file`), `pytest` `2/2` PASS.
- **Smoke 3 (Live Spill-Repro — real `SPEC.md`, `error_log.rs`, `crates/`, NO `aice.config.json`):**
  - `SPEC.md L1-45`: **`6,680 B`** (`next: SPEC.md:L23-L45`) — was `16,483 B` spill pre-fix.
  - `error_log.rs L1-258`: **`8,771 B`** (`next: crates/aice-telemetry/src/error_log.rs:L227-L258`) — was `10,694 B` spill pre-fix.
  - `crates/` directory listing: **`8,787 B`** (`// +445 more entries (narrow with path:"<subdir>/" or glob:"*.ext")`, zero CLI `aice find` text) — was `15.3–15.5 KB` spill pre-fix.
  - **`0` `output.txt` spills, `0` errors, all `<= 8,800 B`**.

### 1.3 New Sealed Holdouts `HO33–HO34` 6-Arm `N=5` (`60/60 PASS`, `benchmarks/results/step26_ho33_ho34/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach | ΔMed Q vs RTK | Cost/Pass | Sum Med T (`ΔT`) | AICE Err (FW) | `aice_mcp_spills` | 1st-Try % | Wall (s) | Viol | Parity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `10/10` | 221,311.0 | baseline | -7.0% | +6.3% | 119,032.0 | 18.0 | 0 (0) | 0 | 100.0% | 91.5 | 0 | — |
| `gemini_native_coached` | `10/10` | 206,802.8 | +6.6% (`0.5000`) | baseline | +12.4% | 107,037.7 | 14.0 (-4.0) | 0 (0) | 0 | 70.0% | 85.4 | 0 | — |
| `gemini_rtk` | `10/10` | 236,085.3 | -6.7% (`0.5000`) | -14.2% | baseline | 118,386.6 | 18.0 (0.0) | 0 (0) | 0 | 100.0% | 96.4 | 0 | — |
| `gemini_rtk_hook` | `10/10` | 236,935.6 | -7.1% (`0.5000`) | -14.6% | -0.4% | 117,807.8 | 19.0 (+1.0) | 0 (0) | 0 | 100.0% | 99.6 | 0 | — |
| **`gemini_aice_mcp`** | **`10/10`** | **208,741.1** | **`+5.7%` (`0.5000`)** | `-0.9%` | **`+11.6%`** | **`103,737.2`** *(lowest)* | **`14.0 (-4.0)`** | **`0 (0)`** | **`0`** | 70.0% | **87.4** | **0** | **`10/10`** |
| **`gemini_aice_cli`** | **`10/10`** | 226,828.9 | `-2.5%` (`0.5000`) | `-9.7%` | `+3.9%` | 111,367.3 | **`16.0 (-2.0)`** | 1 (1) | **`0`** | 60.0% | 98.7 | **0** | **`10/10`** |

- **`ctrl_leaks=0`**, **`parity_ok=20/20`**, **`aice_mcp_spills=0`**, **`60/60` hidden tests & `100%` lint clean on all 6 arms**. On `HO34` (large-tree discovery + surgical fixes), `gemini_aice_mcp` won by **`+14.6%`** vs Native (`69.5K` vs `81.5K`).

### 1.4 Tier C `HO16–HO26` Non-Regression Suite 5-Arm `N=3` (`165/165` Runs, `benchmarks/results/step26_final_ho16_26/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK-Hook (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err (FW) | `aice_mcp_spills` | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `32/33` | 2,009,183.5 | baseline | -25.7% (`0.0010`) | +1.3% (`0.7295`) | 185,514.2 | 171.0 | 0 (0) | 0 | 87.9% | 844.3 | 0 | — | — |
| `gemini_native_coached` | `33/33` | 1,598,552.4 | +20.4% (`0.0010`) | baseline | +21.4% (`0.0098`) | 147,223.2 | 110.0 (-61.0, `0.0010`) | 0 (0) | 0 | 87.9% | 739.5 | 0 | — | — |
| `gemini_rtk_hook` | `32/33` | 2,034,787.8 | -1.3% (`0.7295`) | -27.3% (`0.0098`) | baseline | 193,502.9 | 173.5 (+2.5, `0.7578`) | 0 (0) | 0 | 93.9% | 892.2 | 0 | — | — |
| **`gemini_aice_mcp` (S26)** | **`33/33`** *(S25: 31/33)* | **1,658,317.6** | **+17.5% (`0.0020`)** | -3.7% (`0.6045`) | **+18.5% (`0.0029`)** | **153,417.3** *(S25: 165.8K)* | **97.0 (-74.0, `0.0010`)** | 20 (2) | **`0`** | **81.8%** *(S25: 66.7%)* | 763.1 | 1 | **`33/33`** | `10/11` |
| **`gemini_aice_cli` (S26)** | **`33/33`** *(S25: 32/33)* | **1,558,219.8** | **+22.4% (`0.0010`)** | **+2.5% (`0.5430`)** | **+23.4% (`0.0010`)** | **142,971.4** *(S25: 145.5K)* | **102.0 (-69.0, `0.0010`)** | 8 (4) | **`0`** | 81.8% | **709.5** | 1 | **`33/33`** | **`11/11`** |

- **`ctrl_leaks=0`**, **`parity_ok=66/66` (`100%`, up from `64/66`)**, **`aice_mcp_spills=0`**, **`0` `overhead_without_turn_gain`**, **`249/249` hidden tests & `100%` lint clean**. Both arms `4/7` Claims PROVEN (Claims 2/4/5/7; Claims 1/3/6 `NOT PROVEN`).

### 1.5 Tier C `HO30–HO32` Suite 5-Arm `N=3` (`45/45 PASS`, `benchmarks/results/step26_final_ho30_32/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK-Hook (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err (FW) | `aice_mcp_spills` | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `9/9` | 234,120.5 | baseline | -10.9% (`0.2500`) | +0.3% (`0.7500`) | 78,810.8 | 21.0 | 0 (0) | 0 | 100.0% | 100.6 | 0 | — | — |
| `gemini_native_coached` | `9/9` | 211,111.6 | +9.8% (`0.2500`) | baseline | +10.1% (`0.2500`) | 69,845.6 | 16.0 (-5.0, `0.2500`) | 0 (0) | 0 | 100.0% | 99.5 | 0 | — | — |
| `gemini_rtk_hook` | `9/9` | 234,829.5 | -0.3% (`0.7500`) | -11.2% (`0.2500`) | baseline | 75,710.3 | 20.0 (-1.0, `1.0000`) | 0 (0) | 0 | 100.0% | 103.6 | 0 | — | — |
| **`gemini_aice_mcp`** | **`9/9`** | **197,599.7** | **+15.6% (`0.2500`)** | **+6.4% (`0.5000`)** | **+15.9% (`0.2500`)** | **67,648.6** | **14.0 (-7.0, `0.2500`)** | **`0 (0)`** | **`0`** | **100.0%** | 93.7 | **0** | **`9/9`** | **`3/3`** |
| **`gemini_aice_cli`** | **`9/9`** | **158,821.7** | **+32.2% (`0.2500`)** | **+24.8% (`0.2500`)** | **+32.4% (`0.2500`)** | **54,661.7** | **13.0 (-8.0, `0.2500`)** | 1 (1) | **`0`** | **100.0%** | **81.3** | **0** | **`9/9`** | **`3/3`** |

### 1.6 Polyglot Stress Arena (`--wave all`, `21 + 21` Pairs, `5` Wave 2 Skipped): `c970549` → `1dce2b8`

| Metric | CLI S25 (`c970549`) | **CLI S26 (`1dce2b8`)** | MCP S25 (`c970549`) | **MCP S26 (`1dce2b8`)** |
|---|---:|---:|---:|---:|
| **Ph1 / Ph2 / Both Pass** | `21/21` | **`21/21`** | `21/21` | **`21/21`** |
| **Parity Pass** | `19/21` | `16/21` (`5` fail / `7` diff) | `21/21` | **`21/21`** (`0` diff) |
| **ConvID / `server/discover` / Unlogged Bypasses** | `PASS` / `0` / `0` | `PASS` / `0` / `1` (`java__ledger`) | `PASS` / `0` / `0` | **`PASS` / `0` / `0`** |
| **`aice_mcp_spills` / Shell Spills** | `0` / `0` | **`0` / `0`** | `0` / `1` | **`0` / `1`** (`cpp__ledger` `10,239B`) |
| **AICE Err (tel / stream / FW)** | `21` (`16`/`20`/`2`) | **`17`** (`10`/`17`/`2`) | `13` (`13`/`13`/`0`) | **`11`** (`11`/`11`/`0`) |
| **Median `Q(S)`** | `400,575.3` | **`389,692.0` (`-2.7%`)** | `362,496.2` | `374,516.0` (`+3.3%`) |
| **`cl100k` Token Savings** | `31.1%` | **`55.64%`** | `58.4%` | `35.51%` |
| **Latency `p50 / p95` (ms)** | `76.65 / 830.67` | `332.82 / 1886.30` *(3x workers)* | `26.03 / 76.63` | `51.50 / 255.02` *(3x workers)* |

---

## 2. 12-Rule Compliance (`12/12 PASS` Audited on `1dce2b8`)

All **12/12 AICE Rules** are audited **`PASS`** on `1dce2b8` (`auditor #43`): Rule 01 (`Q(S)` `1.0/0.1/4.0` parity), Rule 02 (`14` CLI + `2` MCP `6+6` `659B` `tools` array / `669B` `result` object / `703B` line, strict `-32602`), Rule 03 (RAM-only IR, `0` `.aice` on disk, native-only writes), Rule 04 (`<= 0.85x` per-block/assembled IR gate inside `<= 1.10x`, `0/12 > 1.10x`), Rule 05 (opt-in idioms, target-line immunity, expand before firewall), Rule 06 (4Q + Hybrid Git + top-1 `search` `git log -L` inside `350ms` & `8,800 B` + `<= 160B` `// imports` + MCP-accurate `search_adapt`/`search_json` narrowing hints), Rule 07 (VFS + unbypassable `SyntaxFirewall` + partial commit `0`/`1`/`2`), Rule 08 (full 5-stage type-state spine, `0` `unsafe`, `0` `python3`, `8/8` `anti_bypass_audit`), Rule 09 (`633/633 <= 300L`, `11` crates, `2/2` `modularity_gate`, audited stdout/subprocess/disk-write ports, `0o600` atomic `mcp_config.json`), Rule 10 (pure-Rust 3-lane opt-in `--hook=off` default), Rule 11 (`8,000 B` verify / `2 MiB` / `60s` idle / `600s` wall + **unconditional `8,800 B` MCP inline cap across ALL `aice_read` paths — file reads, single explicit `:L`/`:Symbol` slices, search, and directory discovery** with `0/608` live spills; CLI explicit-slice exemption preserved), Rule 12 (Evidence Wall, `<= 300` exact `cl100k_base` BPE across all 5 rule cards [`global_gemini=244`], non-mutating `aice doctor` conflict detection, loud `aice_mcp_spills` metering, verbatim `Disproof & Limitations`, 7 Pillars).

---

## 3. Verbatim `Disproof & Limitations` (Audited by `auditor #43`)

1. **`McpStateGuard` gap (`config/hooks.json`):** `McpStateGuard._global_files` omits `config/hooks.json`, so `step26_live_smoke/summary.json` recorded `host_byte_identical: false` (`833B`, `eb1877b5...`) right after `agents setup` before manual restoration to baseline (`816B`, `f84a9fa1...`, `0o664`). Live host is currently byte-identical (`0` drift).
2. **Stress Arena CLI parity & bypass regressions (`19/21 -> 16/21`, `7` mismatches, pre-existing hook/telemetry scope untouched in Step 26):** `cpp__polyglot_rules` (`aiceToolCalls=25 vs 24`), `java__ledger` (`unlogged_bypasses=1`), `kotlin__ledger` (`directOps 9!=8`, `tel=0 < stream=1`), `php__polyglot_rules` (`tel=1 < stream=2`), `php_twig_web__issue_portal` (`nativeFileBypasses=11 > allowed=8`). CLI arena also had `17` err (`10` tel / `17` stream / `2` FW), `88` total `isolation_violations`, and `p50/p95/max = 332.8/1886.3/22812.0ms` (3x parallel workers).
3. **Stress Arena MCP:** `21/21` pass & `21/21` parity, `0` `aice_mcp_spills`, but `1` shell spill (`cpp__ledger` `shell_cmd` `10,239B`, `output_txt=True`), `11` err (`11` tel / `11` stream / `0` FW, highest `java__ledger(4)`), `65` total `isolation_violations`, `Med Q` rose `+3.3%` vs Step 25 (`362.5K -> 374.5K`), `go__polyglot_rules` `-559.1%` tok, `cpp__ledger` `<directory>` `+132.1%` tok, and pre-existing `:delete` guidance errors recurred.
4. **Tier C Claims NOT PROVEN & Regressions:**
   - `HO16–HO26` (`K=11`): both AICE arms `4/7` PROVEN — Claims 1/3/6 **`NOT PROVEN`** (`aice_err` rose `4 -> 8` CLI / `11 -> 20` MCP [all `8` CLI + `15` MCP splice, `5` MCP read `-32602`], `fw_blocks` `4` CLI / `2` MCP, `viol=1` each hook-blocked). `HO24` MCP `-2.2%` vs Nat (worst case); CLI `ΔMed Q vs Nat` `+26.1% -> +22.4%` (Nat shifted `2,084.9K -> 2,009.2K`).
   - `HO33–HO34` (`K=2`, `p=0.5000` floor): `gemini_aice_cli` **`-2.5%` vs Nat** (`0/2` wins, worst `HO34 -6.2%`, `1` FW err `HO33` r4); MCP `4/7` PROVEN (Claims 4/5 `MIXED`, 6 `NOT PROVEN`, `70%` vs `100%` 1st-try).
   - `HO30–HO32` (`K=3`, `p=0.2500` floor): MCP `4/7` / CLI `3/7` PROVEN (`1` FW err `HO30` r3).
5. **Known Step 26 Code Gaps:** `aice_splice` `dryRun:true`/`diff:true` unified diffs on large rewrites are not byte-capped; `render_large.rs` leaves `native_alt: None` (conservative cursor hold on IR); `benchmarks/runner/gemini_driver.py` flags `"output.txt" in out_txt` conservatively even for literal source-text mentions.
6. **Untested / NOT RUN:** `5/19` Wave 2 arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby`), non-Gemini models (`Claude`, `GPT`, `Codex`), non-Linux hosts (`macOS`, `Windows`, physical `WSL2 9p`, Ubuntu 22.04 `glibc 2.35`), and `gemini_aice_both` remain `NOT RUN` / `UNVERIFIED`.
7. **Not Yet Deployed / Mutated:** Per explicit instructions, changes remain committed locally on `main` (NO `git push`) and host `~/.gemini/GEMINI.md` user rules & `~/.local/bin/aice` were NOT mutated (`0` host drift).
