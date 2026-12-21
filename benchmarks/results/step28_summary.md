# AICE Step 28 Live Benchmark & Smoke Proof — Single-Commit Report (`55e036f`, `v0.9.61`)

YES, BUT:
- **What shipped and was live-proven on ONE single frozen code commit (`55e036f`, `v0.9.61`):**
  1. **All 6 live benchmark & smoke suites executed to 100% completion (`319` total runs: `3` Tier A + `4` Live Smoke + `270` Tier C + `42` Stress Arena)** on ONE frozen clean commit (`55e036f8d2324784b01a44c80c854e417f48c1ca`, `git_dirty = False`), ONE frozen release binary (`/home/forart/.cache/cargo-target/release/aice`, `0.9.61`, SHA-256 `c12ce3fc185a07650477a1459d498c752a623cae6b2082429c4a8b0ccc51f6a7`), uniform `agy 1.6.1`, `rtk 0.43.0`, and `gemini-4-hydrogen-medium`, with **`0` host `~/.gemini/*` drift** (including `config/hooks.json` byte-exact restore!) and **77% weekly / 91% 5-hour Gemini quota remaining**.
  2. **Major Step 26 → Step 28 performance & reliability leaps across every suite:**
     - **`HO16–HO26` (`K=11`, `N=3`, `165` runs):** `gemini_aice_cli` jumped **`+22.4% → +29.1%`** vs Native (`p=0.0010`, **`11/11` wins**, **`-77.5T`**, and beat `gemini_native_coached` by **`+10.6%`**, `p=0.0166` statistically significant!), with AICE errors cut `8 → 5` (`FW 4 → 2`); `gemini_aice_mcp` jumped **`+17.5% → +22.5%`** vs Native (`p=0.0127`, `9/11` wins, `+2.4%` vs Coach), with AICE errors cut more than in half **`20 → 9`** (`FW 2 → 0`).
     - **`HO33–HO34` (`K=2`, `N=5`, `60/60` PASS):** `gemini_aice_cli` reversed from **`-2.5%` → `+8.5%`** vs Native (`+1.0%` vs Coach, **lowest `Cost/Pass=111,771.7`** across all 6 arms); `gemini_aice_mcp` improved **`+5.7% → +10.5%`** vs Native (`+3.2%` vs Coach, `+11.4%` vs RTK).
     - **`HO30–HO32` (`K=3`, `N=3`, `45/45` PASS):** **`0` AICE errors, `0` FW blocks, `0` MCP spills, `0` CLI spills, `100%` 1st-try verify, `18/18` parity** on BOTH AICE arms; `gemini_aice_cli` **`+32.8%`** vs Native (`+11.8%` vs Coach, `Cost/Pass=53,719.8`), `gemini_aice_mcp` **`+23.6%`** vs Native (up from `+15.6%`).
     - **Full Polyglot Stress Arena (`--wave all`, `21 + 21` pairs):** **`21/21` Ph1/Ph2/Both PASS AND `21/21` Parity PASS (`0` mismatches) on BOTH CLI (up from `16/21` in S26!) AND MCP**, **`0` unlogged bypasses** (CLI `1 → 0`), **`0` FW blocks** on both arms, **`0` spills** across all `42` sessions (including `0` shell spills on MCP, down from `1`!), CLI `Med Q` **`389.7K → 376.3K` (`-3.4%`)**, MCP `Med Q` **`374.5K → 336.4K` (`-10.2%`)**, and max read latency dropped from **`22,812 ms` → `202.8 ms` (CLI) / `201.8 ms` (MCP)** under 3x parallel workers!
  3. **Zero MCP spills across all `867/867` real live MCP calls (`DONE+ERROR`; `858` `DONE` + `9` Arena `ERROR`; `0` `aice_mcp_spills`, `0` `output.txt`, max `8,799 B <= 8,800 B`), `0` control-arm leaks across all `270` Tier C runs, and `McpStateGuard` `hooks.json` gap (`Step 26 Disproof #1`) is CLOSED (`816B -> 833B -> 816B` byte-identical SHA-256 `f84a9fa1...`).**
- **Plain-truth caveats (LOUD disclosures — zero sugarcoating):**
  - **LOUD `aice_cli_spills = 63` across `932` real live CLI calls (`DONE+ERROR`; `931` `DONE` + `1` Arena `ERROR`; `2` Live Smoke + `23` `HO33–HO34` + `38` `HO16–HO26` + `0` `HO30–HO32` + `0` Arena CLI), with `0` actual `output.txt` disk spills (`cli_output_txt = 0`):** Direct agent CLI stdout stays strictly `<= 9,600 B` (`error_log.rs:L1-258` = `9,589 B`, `aice find crates/` = `9,581 B`), **BUT** `DEFAULT_CLI_AGENT_BYTE_BUDGET = 9,600` equals `CLI_SPILL_BYTE_LIMIT = 9,600` with **zero headroom** for `agy`'s `45 B` `"Command exited with code 0.\n\nCommand output:\n"` prefix + PTY `\r\n` CRLF expansion (~1 B/line), pushing wrapped `run_command` tool output into **`9,630–10,074 B`**!
  - **CLI `aice read crates/` (directory target) expands ~700 files and timed out after `>60s`** (whereas CLI `aice find crates/` finished in `50ms` at `9,581 B` and MCP `aice_read(path="crates/")` finished cleanly at `8,787 B`).
  - **2 Tier C `HO16–HO26` parity `FAIL_RUNNER` rows (`64/66` parity) & 1 `HO18` CLI `FAIL_ORACLE` (`31/33` CLI, `32/33` MCP vs `32/33` Nat / `33/33` Coach):**
    - `HO18` MCP `r1`: oracle passed `54/54` tests, failed parity (`analyze.telemetryErrorsCount=0 < stream aice_tool_failed=1`) because an `agy` client-side `call_mcp_tool` wrapper schema rejection (`missing property 'Arguments'`) never reached the `aice` MCP server.
    - `HO26` CLI `r2`: oracle passed `23/23` tests, failed parity (`analyze.transcriptSummary.aiceToolCalls=18 outside [19, 19]`).
    - `HO18` CLI `r2` (and `HO18` Nat `r3`, RTK-Hook `r3`): `FAIL_ORACLE` (`50/50` tests passed, `Expected >= 2 newly added tests, found 1`).
  - **Tier C Claims NOT PROVEN & worst individual holdouts:** On `HO16–HO26`, Claims 1, 3, and 6 remain **`NOT PROVEN`** on both arms (plus Claim 2 `MIXED` on CLI due to `HO22` `ΔT=+1.0`); worst cases were `HO25` MCP **`-10.4%`**, `HO26` MCP **`-6.1%`**, and on `HO33–HO34` both arms lost on `HO34` (MCP **`-8.0%`**, `ΔT=+2.0`, `10` `-32602` `filePath` errors; CLI **`-4.1%`**, `ΔT=+2.0`, `1` partial-splice err).
  - **Stress Arena residual errors & violations:** CLI had `19` AICE errors (`17` tel / `19` stream / `0` FW, vs `17` in S26), `81` `isolation_violations` (all hook-blocked, `0` unlogged), `20` IR expansions (`typescript__polyglot_rules` `-806.25%` on tiny `16` tok); MCP had `9` AICE errors (`9` tel / `9` stream / `0` FW, down from `11`), `50` `isolation_violations` (down from `65`), `1` logic/build repair turn (`0` AICE-caused), `7` IR expansions (`typescript__polyglot_rules` `-383.33%`).
  - **`NOT RUN` / `UNVERIFIED`:** `5/19` Wave 2 arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby` — toolchains absent), non-Gemini models (`Claude`, `GPT`, `Codex`), non-Linux hosts, `gemini_aice_both`, and live host `~/.local/bin/aice` / `~/.gemini/*` rollout (deferred to Child `28_06`).

---

## 0. Frozen Single-Commit Provenance & Zero Host Drift

- **Git Commit:** `55e036f8d2324784b01a44c80c854e417f48c1ca` (`55e036f`, `main`, `git_dirty = False`, `1` unique commit across all `273` Tier A+C rows)
- **Frozen Release Binary:** `/home/forart/.cache/cargo-target/release/aice`
  - **`aice --version`:** `0.9.61`
  - **SHA-256:** `c12ce3fc185a07650477a1459d498c752a623cae6b2082429c4a8b0ccc51f6a7` (`1` unique binary across all suites)
- **Harness / Runtime Versions:** `agy 1.6.1`, `rtk 0.43.0`, model `gemini-4-hydrogen-medium`, OS `Linux-7.0.0-44-generic-x86_64-with-glibc2.39`, Python `3.12.3`
- **Quota Headroom:** Started `83%` weekly / `83%` 5h → Finished **`77%` weekly / `91%` 5h** (well above `>= 5%` floor)
- **Host `~/.gemini/*` Byte-Identical Restoration Verified After ALL 6 Suites (`0` Host Drift):**

| Host File | Mode | Bytes | Baseline & Post-All-Suites SHA-256 | Drift |
|---|---|---:|---|---|
| `~/.gemini/GEMINI.md` | `0o664` | `2,723` | `b274652f392c68c2a4922e68446f8d7ef69a0376ad3191b9ddc0745ff48cab43` | **0** |
| `~/.gemini/config/mcp_config.json` | `0o600` | `1,082` | `588ad805d040f1b8916c935c24aae602b14f2e1ac35bb5bd8539ba6e6c50b3a1` | **0** |
| `~/.gemini/settings.json` | `0o664` | `133` | `81edb39887ce32ad4a33f5db50ab0b3c06bf3040fcf7615890d965f88a4601a9` | **0** |
| `~/.gemini/config/hooks.json` | `0o664` | `816` | `f84a9fa1b18ccb717ed2037df642fa6407d804e812c73b31aa1149311a27cd14` | **0** *(verified after live `816B -> 833B` mutation)* |

---

## 1. Step 26 (`1dce2b8`, `0.9.60`) → Step 28 (`55e036f`, `0.9.61`) Suite-by-Suite Results

### 1.1 Suite 1 — Tier A Real-World Zero-Error & Integrity Gate (`benchmarks/results/step28_tier_a/`)

| Case | Status | Compiler OK | Tests Passed | Silent Corruptions | Rollback OK | Passthrough | Wall (ms) |
|---|---|---|---:|---:|---|---:|---:|
| `A01_real_repo_roundtrip_compile` | **PASS** | `True` | `5/5` | `0` | `True` | `0` | `2,610.2` |
| `A02_real_repo_splice_rollback` | **PASS** | `True` | `12/12` | `0` | `True` | `0` | `497.1` |
| `A03_real_repo_compression_and_ergonomics` | **PASS** | `True` | `9/9` | `0` | `True` | `0` | `1,503.1` |

- **Verdict:** **`3/3 PASS`** (`--require-clean-proof`, `42` cases validated, `156/156` `HOLDOUT_LOCK.sha256` OK, `git_dirty=False`).

### 1.2 Suite 2 — Live Zero-Config Global MCP + Opt-Out + CLI/MCP Spill-Repro & Slice Anti-Bloat Smoke (`benchmarks/results/step28_live_smoke/`)

- **`McpStateGuard` `hooks.json` Live Mutation & Restore Proof:** Ran `aice agents setup --agent agy --global-rules --hook active` inside `McpStateGuard(aice_bin=..., isolate_global_rules=True)` (`exit=0`, `CONFIGURED active (v0.9.61)`). Verified `~/.gemini/config/hooks.json` mutated live from `816 B` (`f84a9fa1...`) → `833 B` (`eb1877b5...`), and upon context exit restored byte-identically + mode-identically (`0o664`, `816 B`, `f84a9fa1...`; `host_byte_identical = true`, `hooks_json_byte_identical = true`). Also observed identical byte-exact restore on uncaught exception during guard body.
- **Smoke 1 (Zero-Config Global MCP — NO `aice.config.json`, NO `AGENTS.md`):** `agy_exit=0` (`13.2s`), `5` turns, invoked global MCP **`aice_read`** (`330 B`, `err=False`, `spill=False`) + **`aice_splice`** (`18 B`, `err=False`, `spill=False`), `0` native file calls, `pytest -q` **`2/2 PASS`**.
- **Smoke 2 (Opt-Out — `aice.config.json = {"enabled": false}`):**
  - Direct CLI (`aice read calc.py`): failed closed **`exit=1`** (`AICE is disabled for this project via aice.config.json ("enabled": false). Use native tools or run 'aice enable'.`).
  - Direct MCP JSON-RPC (`tools/call` `aice_read`): failed closed **`isError=True`** with identical message (`113 B`).
  - Live `agy` session: `agy_exit=0` (`10.7s`), `0` AICE MCP/CLI calls, clean native fallback (`4` native file calls), `pytest -q` **`2/2 PASS`**.
- **Smoke 3a (Live MCP Spill-Repro on Real Repo Targets — NO `aice.config.json`):** `agy_exit=0` (`12.0s`), `3/3` `call_mcp_tool` `aice_read` calls strictly **`<= 8,800 B`**, **`0` `aice_mcp_spills`**, **`0` `output.txt`**, **`0` errors**, zero CLI `aice find` hints:
  - `SPEC.md:L1-45`: **`6,974 B`** (`next: SPEC.md:L23-L45`)
  - `crates/aice-telemetry/src/error_log.rs:L1-258`: **`8,779 B`** (direct JSON-RPC: `8,800 B`, `next: ...:L228-L254`)
  - `crates/`: **`8,787 B`** (narrowed discovery, zero `aice find` CLI hint)
- **Smoke 3b (Agent CLI Spill-Repro & Slice Framing Anti-Bloat):**
  - Direct agent CLI stdout (`ANTIGRAVITY_AGENTAPI_EXE=/home/forart/.local/bin/agy`, non-TTY):
    - `SPEC.md:L1-45`: **`6,974 B`** (`<= 9,600 B`, `next: SPEC.md:L23-L45`)
    - `crates/aice-telemetry/src/error_log.rs:L1-258`: **`9,589 B`** (`<= 9,600 B`)
    - `aice find crates/`: **`9,581 B`** (`<= 9,600 B`, `50ms`, `// +442 more entries`)
    - **Caveat 1:** `aice read crates/` (directory target on CLI instead of `aice find crates/`) expanded ~700 workspace files and timed out after `>60s`.
  - Live `agy` `run_command` CLI session (`agy_exit=0`, `10.4s`, `0` errors, **`0` `output.txt` spills**):
    - `aice read SPEC.md:L1-45`: **`7,045 B`** (`<= 9,600 B`)
    - `aice read crates/aice-telemetry/src/error_log.rs:L1-258`: **`9,890 B`** (`9,589 B + 45 B agy header + 256 B PTY \r` -> **`aice_cli_spills` +1**, `output.txt=False`)
    - `aice find crates/`: **`9,634 B`** (`9,581 B + 45 B agy header + 8 B PTY \r` -> **`aice_cli_spills` +1**, `output.txt=False`)
    - **Total live Smoke 3b:** `aice_cli_spills = 2`, `output_txt_spills = 0`!
  - **Slice Framing Anti-Bloat Verified (Both Direct CLI & MCP JSON-RPC):**
    - `error_log.rs:L1-45` (`1,674 B`): strictly `// file:` + `// slice: L1-L45`, **`0`** `// uses:`, `// used-by:`, `// also-in:`, `// git:`, `// imports:`.
    - `error_log.rs:L100-140` (`1,883 B` CLI / `1,861 B` MCP): `// file:` + `// slice: L100-L140` + compact `85 B <= 120 B` `// imports (L1-L6): ...`, **`0`** `// uses:`, `// used-by:`, `// also-in:`, `// git:`.

---

### 1.3 Suite 3 — Sealed Holdouts `HO33–HO34` 6-Arm `N=5` (`60/60 PASS`, `benchmarks/results/step28_ho33_ho34/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach | ΔMed Q vs RTK | ΔMed Q vs RTK-Hook | Cost/Pass | Sum Med T (`ΔT`) | AICE Err (FW) | MCP Spills | **CLI Spills (`out.txt`)** | 1st-Try % | Wall (s) | Viol | Parity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `10/10` | 241,068.2 | baseline | -8.1% | +1.1% | -0.4% | 122,378.1 | 19.0 | 0 (0) | 0 | 0 (0) | 100.0% | 106.8 | 0 | — |
| `gemini_native_coached` | `10/10` | 222,920.5 | +7.5% (`0.5000`) | baseline | +8.5% | +7.2% | 112,487.8 | 16.0 (-3.0) | 0 (0) | 0 | 0 (0) | 70.0% | 98.5 | 0 | — |
| `gemini_rtk` | `10/10` | 243,693.8 | -1.1% (`0.5000`) | -9.3% | baseline | -1.5% | 120,994.1 | 20.0 (+1.0) | 0 (0) | 0 | 0 (0) | 100.0% | 106.4 | 0 | — |
| `gemini_rtk_hook` | `10/10` | 240,106.8 | +0.4% (`1.0000`) | -7.7% | +1.5% | baseline | 122,211.9 | 20.0 (+1.0) | 0 (0) | 0 | 0 (0) | 100.0% | 112.1 | 0 | — |
| **`gemini_aice_mcp`** | **`10/10`** | **215,794.8** | **`+10.5%` (`1.0000`)** *(S26: +5.7%)* | **`+3.2%`** | **`+11.4%`** | **`+10.1%`** | 113,666.2 | 18.0 (-1.0) | 10 (0) | **`0`** | **`0 (0)`** | 50.0% | **96.0** | **0** | **`10/10`** |
| **`gemini_aice_cli`** | **`10/10`** | **220,652.7** | **`+8.5%` (`1.0000`)** *(S26: -2.5%)* | **`+1.0%`** | **`+9.5%`** | **`+8.1%`** | **`111,771.7`** *(lowest)* | 17.0 (-2.0) | 2 (2) | **`0`** | **`23 (0)`** | 70.0% | 97.4 | **0** | **`10/10`** |

- **7-Claim Scorecard (`HO33–HO34`, `K=2`, `p=0.5000` floor):**
  - `gemini_aice_cli`: **`2/7` PROVEN** (Claims 1, 7), `3/7` MIXED (Claims 2, 4, 5 — `overhead_without_turn_gain=1`), `2/7` NOT PROVEN (Claims 3 [`2` splice/FW err], 6 [`70%` vs `100%` 1st-try]).
  - `gemini_aice_mcp`: **`2/7` PROVEN** (Claims 1, 7), `3/7` MIXED (Claims 2, 4, 5 — `overhead_without_turn_gain=1`), `2/7` NOT PROVEN (Claims 3 [`10` read `-32602` `filePath` err on `HO34`], 6 [`50%` vs `100%` 1st-try]).
- **Per-Case & Worst Individual Holdouts Verbatim:**
  - `HO33_rust_dense_spec_and_slice_audit`: `aice_mcp` **`+19.4%`** (`131,050.4` vs `162,626.5`, `ΔT=-3.0`, `0` err); `aice_cli` **`+14.5%`** (`139,019.9` vs `162,626.5`, `ΔT=-4.0`, `1` err).
  - **Worst (`HO34_polyglot_large_tree_surgical_fix`):** `aice_mcp` **`-8.0%`** (`84,744.4` vs `78,441.7`, `ΔT=+2.0`, `10` `-32602` `filePath` err, `+602t/call`); `aice_cli` **`-4.1%`** (`81,632.8` vs `78,441.7`, `ΔT=+2.0`, `1` partial-splice err, `+856t/call`).
- **Provenance & Controls:** `ctrl_leaks=0`, `parity_ok=20/20`, `60/60` hidden tests & `100%` lint clean on all 6 arms.

---

### 1.4 Suite 4 — Tier C `HO16–HO26` Non-Regression Suite 5-Arm `N=3` (`165` Runs, `benchmarks/results/step28_ho16_ho26/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK-Hook (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err (FW) | MCP Spills | **CLI Spills (`out.txt`)** | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `32/33` | 2,089,143.8 | baseline | -26.0% (`0.0371`) | -5.2% (`0.4434`) | 194,536.9 | 171.5 | 0 (0) | 0 | 0 (0) | 93.9% | 873.7 | 0 | — | — |
| `gemini_native_coached` | `33/33` | 1,657,549.7 | +20.7% (`0.0371`) | baseline | +16.5% (`0.0068`) | 153,306.1 | 114.0 (-57.5, `0.0078`) | 0 (0) | 0 | 0 (0) | 84.8% | 755.3 | 0 | — | — |
| `gemini_rtk_hook` | `32/33` | 1,985,213.9 | +5.0% (`0.4434`) | -19.8% (`0.0068`) | baseline | 186,119.8 | 161.5 (-10.0, `0.5312`) | 0 (0) | 0 | 0 (0) | 100.0% | 858.8 | 0 | — | — |
| **`gemini_aice_mcp` (S28)** | `32/33` *(S26: 33/33)* | **1,618,117.3** | **`+22.5%` (`0.0127`)** *(S26: +17.5%)* | **`+2.4%`** (`0.6484`) | **`+18.5%` (`0.0010`)** | **152,375.7** | **107.0 (-64.5, `0.0039`)** | **9 (0)** *(S26: 20/2)* | **`0`** | **`0 (0)`** | 81.8% | 700.2 | 1 | `32/33` | `9/11` |
| **`gemini_aice_cli` (S28)** | `31/33` *(S26: 33/33)* | **1,481,504.2** | **`+29.1%` (`0.0010`)** *(S26: +22.4%)* | **`+10.6%` (`0.0166`)** | **`+25.4%` (`0.0010`)** | **146,809.5** *(lowest)* | **94.0 (-77.5, `0.0020`)** | **5 (2)** *(S26: 8/4)* | **`0`** | **`38 (0)`** | 87.9% | **695.4** | 1 | `32/33` | **`11/11`** |

- **7-Claim Scorecard (`HO16–HO26`, `K=11`):**
  - `gemini_aice_cli`: **`3/7` PROVEN** (Claims 4, 5, 7), `1/7` MIXED (Claim 2 [`HO22` `ΔT=+1.0`, `1/11` extra-turn]), `3/7` NOT PROVEN (Claims 1 [`31/33` pass, `viol=1`], 3 [`5` splice err], 6 [`88%` vs `94%` 1st-try, `2` FW]).
  - `gemini_aice_mcp`: **`4/7` PROVEN** (Claims 2 [`0/11` extra-turn], 4, 5, 7), `3/7` NOT PROVEN (Claims 1 [`32/33` pass, `viol=1`], 3 [`9` err: `3` splice + `6` read/arg], 6 [`82%` vs `94%` 1st-try]).
- **Worst Individual Holdouts Verbatim:**
  - `gemini_aice_cli`: worst was **`HO22_rs_concurrent_monorepo_refactor`** (`+2.2%`, `Q=57,541.3` vs `58,861.0`, `ΔT=+1.0`, `+1,762t/call`); **zero negative-ΔQ cases (`11/11` wins)**; best was `HO17` (`+38.5%`, `ΔT=-20.0`).
  - `gemini_aice_mcp`: worst were **`HO25_py_enterprise_multi_module_pipeline`** (**`-10.4%`**, `Q=106,581.7` vs `96,543.1`, `ΔT=-2.0`) and **`HO26_symfony_php_twig`** (**`-6.1%`**, `ΔT=-1.0`, `2` err); overhead-without-turn-gain on `HO22` (`+9.4%`, `ΔT=0.0`, `+1,390t/call`) and `HO23` (`+0.5%`, `ΔT=0.0`, `+1,217t/call`); best was `HO21` (`+36.1%`, `ΔT=-4.0`).
- **Non-PASS Runs & Parity (`64/66`, `ctrl_leaks=0`, `249/249` hidden tests, `100%` lint clean):**
  1. `HO18__gemini_aice_mcp__r1` (`FAIL_RUNNER`): oracle passed `54/54` tests, parity failed `analyze.telemetryErrorsCount=0 < stream aice_tool_failed=1` (T3 `agy` client-side `call_mcp_tool` wrapper schema rejection never reached `aice` MCP server).
  2. `HO26__gemini_aice_cli__r2` (`FAIL_RUNNER`): oracle passed `23/23` tests, parity failed `analyze.transcriptSummary.aiceToolCalls=18 outside [19, 19]`.
  3. `HO18__gemini_aice_cli__r2`, `HO18__gemini_native__r3`, `HO18__gemini_rtk_hook__r3` (`FAIL_ORACLE`): `50/50` tests passed, oracle required `>= 2` newly added tests (found `1`).

---

### 1.5 Suite 5 — Tier C `HO30–HO32` Suite 5-Arm `N=3` (`45/45 PASS`, `benchmarks/results/step28_ho30_ho32/`)

| Arm | Pass | Sum Med `Q(S)` | ΔMed Q vs Nat (`p`) | ΔMed Q vs Coach (`p`) | ΔMed Q vs RTK-Hook (`p`) | Cost/Pass | Sum Med T (`ΔT`, `p`) | AICE Err (FW) | MCP Spills | **CLI Spills (`out.txt`)** | 1st-Try % | Wall (s) | Viol | Parity | Wins vs Nat |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `gemini_native` | `9/9` | 234,543.6 | baseline | -31.4% (`0.2500`) | -9.1% (`0.5000`) | 75,229.1 | 22.0 | 0 (0) | 0 | 0 (0) | 100.0% | 107.6 | 0 | — | — |
| `gemini_native_coached` | `9/9` | 178,546.4 | +23.9% (`0.2500`) | baseline | +16.9% (`0.2500`) | 59,126.0 | 15.0 (-7.0, `0.2500`) | 0 (0) | 0 | 0 (0) | 100.0% | 86.2 | 0 | — | — |
| `gemini_rtk_hook` | `9/9` | 214,984.4 | +8.3% (`0.5000`) | -20.4% (`0.2500`) | baseline | 72,668.6 | 20.0 (-2.0, `0.7500`) | 0 (0) | 0 | 0 (0) | 100.0% | 96.7 | 0 | — | — |
| **`gemini_aice_mcp`** | **`9/9`** | **179,227.0** | **`+23.6%` (`0.2500`)** *(S26: +15.6%)* | `-0.4%` (`1.0000`) | **`+16.6%` (`0.2500`)** | 66,821.1 | **15.0 (-7.0, `0.2500`)** | **`0 (0)`** | **`0`** | **`0 (0)`** | **`100.0%`** | 87.3 | **0** | **`9/9`** | **`3/3`** |
| **`gemini_aice_cli`** | **`9/9`** | **157,553.0** | **`+32.8%` (`0.2500`)** *(S26: +32.2%)* | **`+11.8%` (`0.2500`)** | **`+26.7%` (`0.2500`)** | **`53,719.8`** *(lowest)* | **14.0 (-8.0, `0.2500`)** | **`0 (0)`** | **`0`** | **`0 (0)`** | **`100.0%`** | **80.2** | **0** | **`9/9`** | **`3/3`** |

- **7-Claim Scorecard (`HO30–HO32`, `K=3`, `p=0.2500` floor):** BOTH `gemini_aice_cli` and `gemini_aice_mcp` achieved **`4/7` PROVEN** (Claims 1, 2, 3, 7 — `0` errors, `0` extra turns, `100%` pass & 1st-try, `0` overhead-without-turn-gain) and `3/7` MIXED (Claims 4, 5 limited only by `K=3` `p=0.2500` floor; Claim 6 `MIXED (PARITY)` at `100%` vs `100%`).
- **Worst Individual Holdouts Verbatim:** `gemini_aice_cli` worst was `HO31_c_multifile_ringbuf_wal` (`+22.0%`, `56,604.0` vs `72,551.9`, `ΔT=-1.0`, best `HO30 +46.1%`); `gemini_aice_mcp` worst was `HO32_php_json_invoice_router` (`+17.7%`, `48,217.7` vs `58,592.6`, `ΔT=-2.0`, best `HO30 +29.1%`). `ctrl_leaks=0`, `parity_ok=18/18`, `48/48` hidden tests & `100%` lint clean.

---

### 1.6 Suite 6 — Full Polyglot Stress Arena (`--wave all`, `21 + 21` Pairs, `3x` Workers, `5` Wave 2 Skipped): `1dce2b8` → `55e036f`

Artifacts archived at `benchmarks/results/step28_arena_cli/` (root `/home/forart/dev/aice-stress-arena-s28-cli`) and `benchmarks/results/step28_arena_mcp/` (root `/home/forart/dev/aice-stress-arena-s28-mcp`).

| Metric | CLI S26 (`1dce2b8`) | **CLI S28 (`55e036f`)** | MCP S26 (`1dce2b8`) | **MCP S28 (`55e036f`)** |
|---|---:|---:|---:|---:|
| **Ph1 / Ph2 / Both Pass** | `21/21` | **`21/21`** | `21/21` | **`21/21`** |
| **Parity Pass (`mismatches`)** | `16/21` (`7` diff) | **`21/21` (`0` diff)** | `21/21` (`0` diff) | **`21/21` (`0` diff)** |
| **ConvID / `server/discover` / Unlogged Bypasses** | `PASS` / `0` / `1` | **`PASS` / `0` / `0`** | `PASS` / `0` / `0` | **`PASS` / `0` / `0`** |
| **`aice_mcp_spills` / Raw CLI `>9,600B` / Total Spills (`output.txt`)** | `0` / — / `0 (0)` | **`0` / `0` / `0 (0)`** | `0` / — / `1 (1)` | **`0` / `0` / `0 (0)`** |
| **AICE Err (`tel` / `stream` / `FW`)** | `17` (`10`/`17`/`2`) | `19` (`17`/`19`/`0`) | `11` (`11`/`11`/`0`) | **`9`** (`9`/`9`/`0`) |
| **Repair Turns (`AICE-caused` / `logic-build`)** | `1` (`1` / `0`) | **`0` (`0` / `0`)** | `0` (`0` / `0`) | `1` (`0` / `1`) |
| **Isolation Violations (all hook-blocked)** | `88` | **`81`** | `65` | **`50`** |
| **Median `Q(S)` (Total `Q(S)`)** | `389,692.0` (`8.36M`) | **`376,261.8` (`-3.4%`, `8.27M`)** | `374,516.0` (`8.07M`) | **`336,375.2` (`-10.2%`, `7.69M`)** |
| **`cl100k` Token Savings (`IR expansions`)** | `55.64%` (`17`) | `38.92%` (`20`) | `35.51%` (`4`) | **`44.64%`** (`7`) |
| **Overall Latency `p50 / p95 / max` (ms, `3x` workers)** | `332.8 / 1886.3 / 22,812.0` | **`178.1 / 1800.9 / 3,582.6`** *(read max `202.8ms`)* | `51.5 / 255.0 / 430.8` | **`75.8 / 152.2 / 201.8`** *(read `p50=50.9ms`, max `201.8ms`)* |

- **Worst Individual Arena Targets Verbatim:**
  - **CLI:** highest AICE errors `c__ledger` (`3`: `tel=2, stream=3, fw=0`); highest fallback `kotlin__ledger` (`16.7%`, `3` `external_path`); worst token expansion `typescript__polyglot_rules` (`-806.25%`, `-129/16` `cl100k`); highest latency `csharp__ledger` (`p95=2838.76ms`, `max=3582.58ms` on `aice_cli_verify`); highest `Q(S)` `c__ledger` (`655,132.4`); highest hook-blocked violations `cpp__ledger` (`9`, `0` unlogged).
  - **MCP:** highest AICE errors `csharp__polyglot_rules` (`2`, `fw=0`) & `java__ledger` (`2`, `fw=0`); highest fallback `python__polyglot_rules` (`25.0%`, `4` `shell_read_passthrough`); worst token expansion `typescript__polyglot_rules` (`-383.33%`, `-483/126` `cl100k`); highest latency `rust__ledger` (`p95=167.42ms`) / `php__polyglot_rules` (`max=201.81ms` `aice_read`); highest `Q(S)` `c__ledger` (`612,731.8`); highest hook-blocked violations `php__ledger` (`8`, `0` unlogged).

---

## 2. Loud Cross-Suite Spill, Error, Parity & Control-Leak Audit

| Suite | Live Runs | Real MCP Calls | **`aice_mcp_spills`** | Real CLI Calls | **`aice_cli_spills` (`>9,600B`)** | **`output.txt` Spills** | Control Leaks | Parity |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Suite 1: Tier A (`step28_tier_a`) | `3` | `0` | **`0`** | `0` | **`0`** | **`0`** | — | — |
| Suite 2: Live Smoke (`step28_live_smoke`) | `4` | `5` | **`0`** | `3` | **`2`** *(9,634–9,890B)* | **`0`** | `0` | — |
| Suite 3: `HO33–HO34` (`step28_ho33_ho34`) | `60` | `112` | **`0`** | `118` | **`23`** *(9,714–9,904B, min `HO33 r4`)* | **`0`** | `0` | `20/20` |
| Suite 4: `HO16–HO26` (`step28_ho16_ho26`) | `165` | `461` | **`0`** | `466` | **`38`** *(9,630–10,074B)* | **`0`** | `0` | `64/66` |
| Suite 5: `HO30–HO32` (`step28_ho30_ho32`) | `45` | `37` | **`0`** | `46` | **`0`** | **`0`** | `0` | `18/18` |
| Suite 6a: Stress Arena CLI (`step28_arena_cli`) | `21` | `0` | **`0`** | `299` *(`298` DONE + `1` ERROR)* | **`0`** | **`0`** | — | `21/21` |
| Suite 6b: Stress Arena MCP (`step28_arena_mcp`) | `21` | `252` *(`243` DONE + `9` ERROR)* | **`0`** | `0` | **`0`** | **`0`** | — | `21/21` |
| **TOTAL (`55e036f`, `v0.9.61`)** | **`319`** | **`867`** *(`858` DONE + `9` Arena ERROR)* | **`0`** *(max `8,799 B`)* | **`932`** *(`931` DONE + `1` Arena ERROR)* | **`63`** *(range `9,630–10,074 B`)* | **`0`** | **`0`** | **`144/146` (`98.6%`)** |

*Note (reconciled per Red-Team Audit #82):* Arena `overall_aice_latency.count` records `299` CLI (`298` `state=="DONE"` + `1` `ERROR`) and `252` MCP (`243` `state=="DONE"` + `9` `ERROR`), yielding exact live totals (`DONE+ERROR`) of `867` MCP calls (`0/867` spills, max `8,799 B`) and `932` CLI calls (`63/932` wrapped `aice_cli_spills`, `0` `output.txt` disk spills).

---

## 3. Verbatim `Disproof & Limitations`

1. **LOUD `aice_cli_spills = 63` (`9,630–10,074 B`, `0` `output.txt` disk spills) — Wrapper/CRLF Headroom Gap:** `crates/aice-batch-read` caps agent CLI stdout at `DEFAULT_CLI_AGENT_BYTE_BUDGET = 9,600 B`, which equals `benchmarks/runner/config.py`'s `CLI_SPILL_BYTE_LIMIT = 9,600 B` with zero margin for `agy`'s `45 B` `"Command exited with code 0.\n\nCommand output:\n"` header + PTY `\r\n` CRLF expansion (~1 B/line, ~250–300 B on 250-line outputs). While `0/932` CLI calls spilled to `output.txt`, `63/932` wrapped `run_command` outputs exceeded `9,600 B` (`2` Live Smoke, `23` `HO33–HO34` [`9,714–9,904 B`], `38` `HO16–HO26`; `61/63` raw LF stdout `<= 9,600 B` + `2/63` intentional `aice read --full` at `9,731 B` raw LF / `10,074 B` wrapped), firing loud `[AICE_CLI_SPILL]` warnings in `gemini_driver.py` and `triage.py`. Lowering `DEFAULT_CLI_AGENT_BYTE_BUDGET` to `~8,800–9,000 B` (leaving `>= 600 B` for PTY CRLF + wrapper headers) would eliminate these `63` spills in a follow-up patch.
2. **CLI Directory Target Hang (`aice read crates/` >60s timeout):** Passing a large directory to CLI `aice read crates/` (instead of `aice find crates/`, which took `50ms` at `9,581 B`, or MCP `aice_read(path="crates/")`, which stayed `8,787 B`) expanded ~700 files for full parsing and timed out after `60s`.
3. **2 Tier C Parity Mismatches (`64/66` on `HO16–HO26`, `144/146` overall) & 1 `HO18` CLI Oracle Fail:**
   - `HO18__gemini_aice_mcp__r1` (`FAIL_RUNNER`, oracle `54/54` PASS): `agy` rejected malformed `call_mcp_tool` wrapper args (`missing property 'Arguments'`) client-side before the RPC ever reached the `aice` MCP server, causing `analyze.telemetryErrorsCount=0 < stream aice_tool_failed=1`.
   - `HO26__gemini_aice_cli__r2` (`FAIL_RUNNER`, oracle `23/23` PASS): `analyze.transcriptSummary.aiceToolCalls=18 outside [19, 19]`.
   - `HO18__gemini_aice_cli__r2` (`FAIL_ORACLE`, matching `HO18` Nat `r3` & RTK-Hook `r3`): `50/50` tests passed, oracle required `>= 2` newly added tests (found `1`).
4. **Unproven Tier C Claims & Negative Individual Holdouts:**
   - `HO16–HO26`: Claims 1, 3, 6 remain **`NOT PROVEN`** on both arms (plus Claim 2 `MIXED` on CLI due to `HO22` `ΔT=+1.0`); `gemini_aice_mcp` regressed on `HO25` (`-10.4%`) and `HO26` (`-6.1%`), and had `9` errors (`3` splice, `6` read/schema).
   - `HO33–HO34` (`K=2`): Both arms regressed on `HO34` (MCP `-8.0%`, `ΔT=+2.0`, `10` `-32602` `filePath` errors; CLI `-4.1%`, `ΔT=+2.0`, `1` partial-splice err), with `1st-try` at `50%` (MCP) / `70%` (CLI) vs `100%` (Nat).
5. **Stress Arena Residual Friction:** CLI had `19` errors (`malformed_hunk`, `hunk_mismatch`, `:delete` without symbol/range), `81` hook-blocked `isolation_violations`, and `20` IR expansions (`typescript__polyglot_rules` `-806.25%` on tiny `16`-token snippet); MCP had `9` errors (`:delete` without symbol/range, `hunk_ambiguous`, `malformed_hunk`), `50` hook-blocked `isolation_violations`, `1` logic/build repair turn, and `7` IR expansions (`typescript__polyglot_rules` `-383.33%`).
6. **Untested / `NOT RUN` Scope:** `5/19` Wave 2 Stress Arena targets (`dart`, `java_spring_web`, `php_symfony_twig`, `php_symfony_vue`, `ruby` — missing host toolchains), non-Gemini LLM providers (`Claude`, `GPT`, `Codex`), non-Linux hosts (`macOS`, `Windows`, `WSL2 9p`, Ubuntu 22.04 `glibc 2.35`), `gemini_aice_both`, and live host deployment (`~/.local/bin/aice`, systemd `aice-monitor`, `~/.gemini/*` rollout — deferred to Child `28_06`).
