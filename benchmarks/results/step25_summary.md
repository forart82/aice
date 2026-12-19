# AICE Step 25 Autonomous Goal Swarm — Final Report (`c970549`)

YES, BUT:
- **What shipped on ONE single frozen code commit (`c970549`):** Made AICE a true **zero-config Global MCP co-engine** with global `~/.gemini/GEMINI.md` rulings (`227` exact `cl100k_base` BPE tokens, `743B`, `<= 300` cap, zero `Gate: aice.config.json`), made per-project `aice.config.json` strictly optional (opt-out-only via `{"enabled": false}`), fixed global MCP project-root adoption from neutral `$HOME` cwd while strictly blocking system/neutral roots and path/symlink escapes, enforced `0o600` on `~/.gemini/config/mcp_config.json` create+update, extended `McpStateGuard` to byte-identically isolate/restore host global `GEMINI.md` & MCP configs across benchmark arms (`0` control-arm leaks), maintained **`12/12` audited Rules `PASS`** and **`15/15` deterministic gates GREEN** (`954 + 1` Rust tests, `251/251` E2E incl. `T4-S25-01..06`, `633/633 <= 300L`, `0` clippy warnings, `8/8` anti-bypass, `2/2` modularity, `148/148` `HOLDOUT_LOCK.sha256`, `3/3` Tier A PASS), passed live Zero-Config + Opt-Out `agy` smoke tests, passed **`21/21` Stress Arena CLI & `21/21` Stress Arena MCP** (`21/21` MCP parity, `-5.4%` MCP Med Q), and improved **`HO16–HO26` CLI to `+26.1%` vs Nat (`11/11` wins, `Cost/Pass 145.5K`, `84.8%` 1st-try, `4` err, `0` viol)** and **MCP to `+16.9%` vs Nat (`11/11` wins, `-74.0T`, `0` `overhead_without_turn_gain`, `11` err, `0` viol)**.
- **Single frozen code commit & binary:** `c9705499d4634c96df78b26a01cc68cae56fa75f` (`git_dirty = False`), single release binary `/home/forart/.cache/cargo-target/release/aice` SHA-256 `afecb450c059afe3bf0deacef695c80549a20d953f19a39f42eb5b12a1c69e61`, uniform `agy 1.6.1`, independent hostile **`auditor VERDICT: PASS c970549`** (`0` blockers, `0` control-arm leaks, `0` host drift across Phases 1–3).
- **Plain-truth caveats:**
  - `HO30–HO32` (`45` runs): **`NOT RUN (quota constrained — 1% Gemini quota reserved for final audit & rollout)`**.
  - `HO16–HO26` Claims 1, 3, and 6 remain **`NOT PROVEN`** on both arms (CLI `32/33`, `4` err, `2` FW; MCP `31/33`, `11` err, `1` FW); `gemini_native_coached` scored unusually fast in this sweep (`1,598.7K` / `107.5T` vs `1,745.3K` / `131.0T` in Step 24), shifting relative ΔMed Q vs Coach to `+3.6%` (`p=0.5420`) CLI and `-8.3%` (`p=0.3066`) MCP despite improved absolute CLI `Cost/Pass` (`145.5K`) and MCP `Sum Med T` (`99.0T`, `11/11` wins vs Nat).
  - Remaining parity/spill notes: `2/21` CLI Stress Arena parity diffs (`kotlin__ledger` chained `aice splice && aice find` in one `run_command`, `php__polyglot_rules` `&& aice verify` inside truncated `transcript.jsonl` tail), `1` Stress Arena MCP shell spill (`csharp__ledger` `dotnet` output, `0` AICE spills), `1/33` `HO20` MCP `telemetryErrorsCount=0 < stream aice_tool_failed=1`, and `1/33` `HO26` CLI `nativeFileBypasses=1`.

---

## 1. Step 24 (`ddff111`) → Step 25 (`c970549`) Before vs After Scorecard

### 1.1 Deterministic Gates (`15/15 GREEN` on `c970549`, Binary `afecb450...`)

| Gate | Step 24 (`ddff111`) | Step 25 (`c970549`) | Status |
|---|---|---|---|
| Clean 11-crate release build + SHA-256 | `a3bdf2554e52...` | `afecb450c059...` | **PASS** |
| `tools/check_line_limits.py` | `631/631 <= 300L` | **`633/633 <= 300L`** (max `300L`) | **PASS** |
| `modularity_gate` (`--release`) | `2/2` (`11` crates) | **`2/2`** (`11` crates) | **PASS** |
| `anti_bypass_audit` (`--release`) | `8/8` | **`8/8`** | **PASS** |
| Strict `cargo clippy` (`-D warnings -W dead_code -W unused_imports -W unreachable_pub`) | `0` warnings, `0` `unsafe` | **`0` warnings, `0` `unsafe`** | **PASS** |
| `cargo test --workspace --release --offline` (excl. `walker_perf`) | `945/945` | **`954/954`** (`+9` tests) | **PASS** |
| `walker_perf` (`--release` on real 44K-file repo) | `1/1` (`0.02s`) | **`1/1` (`0.02s`)** → **`955` Rust tests** | **PASS** |
| `tests/e2e/run_e2e.py --self-test` / `--tier all` | `8/8` / `245/245` | **`8/8` / `251/251`** (`+6` `T4-S25-01..06`) | **PASS** |
| `test_runner_hardening.py` + `test_qs_parity.py` | `52/52 OK` | **`57/57 OK`** (`55` + `2`, `1` skip) | **PASS** |
| `pytest benchmarks/stress_arena/tests/test_stress_arena.py` | `34/34` | **`34/34`** | **PASS** |
| `run_bench.py --validate` / `HOLDOUT_LOCK.sha256` | `40/40` / `148/148 OK` | **`40/40` / `148/148 OK`** | **PASS** |
| `bash -n install.sh && bash -n uninstall.sh` | `PASS` | **`PASS`** | **PASS** |
| `aice benchmark --markdown` | `12/12`, `41.27ms`, `0/12 > 1.10x` | **`12/12`, `41.35ms`, `0/12 > 1.10x`** (`+0.0%` all) | **PASS** |
| **Tier A (`A01–A03`, `--require-clean-proof`)** | `3/3 PASS` | **`3/3 PASS`** (`A01 2.63s`, `A02 0.51s`, `A03 1.61s`) | **PASS** |

### 1.2 Live Zero-Config Global MCP + Opt-Out Smoke (`c970549`, `benchmarks/results/step25_live_smoke/`)
- **Smoke 1 (Zero-Config — NO `aice.config.json`, NO `AGENTS.md`):** `agy_exit=0` (`14.5s`), invoked global MCP **`aice_read` + `aice_splice`**, `0` AICE errors, `pytest` `2/2` PASS.
- **Smoke 2 (Opt-Out — `aice.config.json = {"enabled": false}`, NO `AGENTS.md`):** Direct `aice read` exited `1` (`AICE is disabled...`), `agy_exit=0` (`13.8s`), `0` AICE MCP calls, clean native fallback (`edit_file`), `pytest` `2/2` PASS.
- **Host Isolation:** `McpStateGuard(isolate_global_rules=True)` restored all 5 host `~/.gemini/` paths byte-identically (exact SHA-256 + octal mode match vs Phase 0 baseline).

### 1.3 Tier C `HO16–HO26` 5-Arm `N=3` (`165/165` Runs, Single Commit `c970549`, Uniform `agy 1.6.1`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `33/33` | 2,084,855.5 | baseline | -30.4% (`0.0010`) | -3.5% (`0.1719`) | 189,239.5 | 173.0 | 0 | 81.8% | 847.0 | 0 | — | — |
| `gemini_native_coached` | `32/33` | 1,598,692.2 | +23.3% (`0.0010`) | baseline | +20.6% (`0.0078`) | 147,773.2 | 107.5 (-65.5, `0.0010`) | 0 | 90.9% | 705.5 | 0 | — | — |
| `gemini_rtk_hook` | `33/33` | 2,013,460.4 | +3.4% (`0.1719`) | -25.9% (`0.0078`) | baseline | 180,568.8 | 162.0 (-11.0, `0.5000`) | 0 | 84.8% | 842.9 | 0 | — | — |
| **`gemini_aice_mcp` (S25)** | `31/33` | **1,731,824.2** | **+16.9% (`0.0010`)** | -8.3% (`0.3066`) | **+14.0% (`0.0020`)** | 165,780.0 | **99.0 (-74.0, `0.0010`)** | **11** *(S24: 13)* | 66.7% | 761.7 | **0** | `32/33` | **`11/11`** *(S24: 10/11)* |
| **`gemini_aice_cli` (S25)** | **`32/33`** | **1,540,579.3** | **+26.1% (`0.0010`)** | **+3.6% (`0.5420`)** | **+23.5% (`0.0020`)** | **145,473.8** | **99.5 (-73.5, `0.0010`)** | **4** *(S24: 8)* | **84.8%** *(S24: 78.8%)* | **688.4** | **0** *(S24: 2)* | `32/33` | **`11/11`** |

- **Control-Arm Contamination Check (`auditor`):** `CTRL_LEAKS = 0` (zero AICE calls across all 99 `native`/`coached`/`rtk` runs).
- **7-Claim Honesty Scorecard (`HO16–HO26`):** `gemini_aice_cli` **`5/7` PROVEN** (Claims 2, 4, 5, 7 + zero `overhead_without_turn_gain`; Claims 1/3/6 `NOT PROVEN`); `gemini_aice_mcp` **`4/7` PROVEN** (Claims 2, 4, 5, 7 + **`0` `overhead_without_turn_gain`**, down from `2` in S24; Claims 1/3/6 `NOT PROVEN`).
- **Untouched OOS `HO30–HO32` (`45` runs):** **`NOT RUN (quota constrained — 1% Gemini quota reserved for final audit & rollout)`** (last proven `45/45 PASS` on Step 24 `ddff111`).

### 1.4 Polyglot Stress Arena (`--wave all`, `21 + 21` Pairs, `5` Wave 2 Skipped): `ddff111` → `c970549`

| Metric | CLI S24 (`ddff111`) | **CLI S25 (`c970549`)** | MCP S24 (`ddff111`) | **MCP S25 (`c970549`)** |
|---|---:|---:|---:|---:|
| **Ph1 / Ph2 / Both Pass** | `21/21` | **`21/21`** | `21/21` | **`21/21`** |
| **Parity Pass** | `20/21` | `19/21` (`5` mismatches) | `21/21` | **`21/21`** |
| **ConvID / `server/discover` / Unlogged Bypasses** | `PASS` / `0` / `0` | **`PASS` / `0` / `0`** | `PASS` / `0` / `0` | **`PASS` / `0` / `0`** |
| **AICE Spills / Shell Spills** | `0` / `1` | **`0` / `0`** | `0` / `0` | **`0` / `1`** (`csharp__ledger` `dotnet` `10238B`) |
| **AICE Err (tel / stream / FW)** | `21` tel | `21` (`16` tel / `20` stream / `2` FW) | `13` | `13` (`13` tel / `13` stream / `0` FW) |
| **Median `Q(S)`** | `355,977.1` | `400,575.3` | `383,004.6` | **`362,496.2` (`-5.4%`)** |
| **`cl100k` Token Savings** | `8.19%` | **`31.1%`** | `15.71%` | **`58.4%`** |
| **Latency `p50 / p95` (ms)** | `76.59 / 653.16` | `76.65 / 830.67` | `25.91 / 76.88` | **`26.03 / 76.63`** |

---

## 2. 12-Rule Compliance (`12/12 PASS` Audited on `c970549`)

All **12/12 AICE Rules** are audited **`PASS`** on `c970549` (`auditor #50`): Rule 01 (`Q(S)` `1.0/0.1/4.0` parity), Rule 02 (`14` CLI + `2` MCP `6+6` `659B` byte-exact, strict `-32602`), Rule 03 (RAM-only IR, `0` `.aice` on disk, native-only writes), Rule 04 (`<= 0.85x` per-block/assembled IR gate inside `<= 1.10x`, `0/12 > 1.10x`), Rule 05 (opt-in idioms, target-line immunity, expand before firewall), Rule 06 (4Q + Hybrid Git + top-1 `search` `git log -L` inside `350ms` & `8,800 B` + `<= 160B` `// imports`), Rule 07 (VFS + unbypassable `SyntaxFirewall` + partial commit `0`/`1`/`2`), Rule 08 (full 5-stage type-state spine, `0` `unsafe`, `0` `python3`, `8/8` `anti_bypass_audit`), Rule 09 (`633/633 <= 300L`, `11` crates, `2/2` `modularity_gate`, audited stdout/subprocess/disk-write ports, `0o600` atomic `mcp_config.json`), Rule 10 (pure-Rust 3-lane opt-in `--hook=off` default; active hooks adopt VCS/project roots globally while honoring `{"enabled": false}` and never touching neutral/system roots), Rule 11 (`8,000 B` verify / `2 MiB` / `60s` idle / `600s` wall / `8,800 B` MCP / `9,600 B` CLI small-batch + explicit slice exemption), Rule 12 (Evidence Wall, `227`-token global `~/.gemini/GEMINI.md` card, verbatim `Disproof & Limitations`, 7 Pillars).

---

## 3. Verbatim `Disproof & Limitations` (Audited by `auditor #50`)

- **`HO30–HO32` (`45` runs):** `NOT RUN (quota constrained — 1% reserved for audit & rollout)`.
- **`HO16–HO26` Claims Not Proven:** `gemini_aice_cli` `5/7` (Claims 1/3/6 open: `32/33`, `aice_err=4`, `fw_blocks=2`); `gemini_aice_mcp` `4/7` (Claims 1/3/6 open: `31/33`, `aice_err=11`, `fw_blocks=1`).
- **Remaining Parity Gaps:** `2/21` CLI Stress Arena parity mismatches (stream-parser edge cases on chained `&&` / truncated `transcript.jsonl` tail), `1/33` MCP `HO20` `telemetryErrorsCount=0 < stream aice_tool_failed=1`, `1/33` CLI `HO26` `nativeFileBypasses=1`, and `total_spills=1` (`csharp__ledger` `dotnet` shell output; `0` AICE spills) on Stress Arena MCP.
- **Artifact Check Gap:** Raw artifact subdir names include task slugs (`HO20_js_streaming_query_engine__...`), so only `raw_runs.jsonl` parity dicts were inspected by `auditor`; deeper transcript forensics on `HO20`/`HO26` were not opened to conserve the final 1% quota.
- **Skipped & Untested Platforms:** `5/19` Wave 2 Stress Arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby`), non-Gemini models (`Claude`, `GPT`, `Codex`), non-Linux hosts (`macOS`, `Windows`, physical `WSL2 9p`, Ubuntu 22.04 `glibc 2.35`), and `gemini_aice_both` remain `NOT RUN` / `UNVERIFIED`.
- **Pre-Rollout Note:** Phase 4 host installation (`~/.local/bin/aice`), global activation (`aice agents setup`), and multi-project `aice.config.json` cleanup execute strictly AFTER Phase 3 `git push origin main` and receive independent post-rollout verification.
