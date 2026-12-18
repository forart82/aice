# Step 22_07: Integration, Red-Team Audit, Full Live Benchmark Proof & SSOT Sync
- **Type:** Child (Parent: 22)
- **SSOT Target:** `SPEC.md` §§1–4, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, `steps/22_*.md` (Rule 12 Radical Empirical Honesty — single clean audited commit proof, full comparative tables, verbatim 7-Claim Scorecard, mandatory `Disproof & Limitations`, and explicit `NOT RUN`/`UNVERIFIED` tags)
- **Scope & Ordered Execution Gates:**
  1. **Wave 1 Merge & Opaque-Box E2E Coverage (`tests/e2e/suites/`):**
     - Integrate `22_01`..`22_06` cleanly onto `main` with zero conflict residue and `0` new external Cargo dependencies.
     - Add opaque-box compiled-binary E2E tests `T4-S22-*` covering: `> 300L` auto-outline cutoff, honest IR-line `next: Lx-Ly` cursor + metadata-first shedding + single-file explicit selector MCP read, selective `<= 0.85x` IR fallback (zero `[ir:read-only]` when native), Tier-9 IR-assisted `<<< old >>>` splice + native-only `=== new >>>` rejection + unbypassable `SyntaxFirewall`, `:delete` / `::delete` / `:eof` symbol-collision splice, updated Turn-First rule cards, and `aice analyze` `$(aice find)` + `do aice read` subshell counting.
  2. **All 10 Deterministic Gates (Fresh Post-Final-Edit Runs Only):**
     1. `python3 tools/check_line_limits.py` — `100%` of `crates/*/src/**/*.rs <= 300L`.
     2. `bash -n install.sh && bash -n uninstall.sh` — exit `0`.
     3. `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` — `0` warnings.
     4. `cargo test --test anti_bypass_audit` — `100%` PASS (`11` crates, `14` CLI commands, `2` MCP tools `6+6` `659B`, `0` `unsafe`, `StdoutWriter`-only stdout, strictly `2` `Command::new` files).
     5. `cargo test --test modularity_gate` — `100%` PASS.
     6. `cargo test --workspace --release --no-fail-fast -- --skip parallel_walk_performance_under_target` + `cargo test -p aice-find-engine --test walker_perf` — `0` fail, `0` ignored.
     7. `python3 tests/e2e/run_e2e.py --bin "$BIN" --tier all` — `100%` PASS (including `T4-S22-*`).
     8. `python3 -m unittest benchmarks/runner/test_runner_hardening.py` + `python3 -m pytest benchmarks/stress_arena/tests/test_stress_arena.py -v` + `python3 benchmarks/runner/run_bench.py --validate` (`34/34`).
     9. `LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` — **`124/124 OK`** (strictly immutable).
     10. Live CLI/MCP/hook sanity: `aice --version`, `aice doctor --json`, `aice mcp` `tools/list` byte-exact `659B` `6+6`, and `PATH="" aice agents hook --hook=active` zero-`python3` probe.
  3. **Independent Hostile Red-Team Audit (Mandatory Pre-Benchmark Gate):**
     - Independent read-only `auditor` inspects full diff `42b5fa1..HEAD`, checks every Manifesto Rule (1–12), every anti-bypass/modularity/security invariant, and every adversarial test.
     - MUST achieve **`VERDICT: PASS`** on the exact clean proof commit (`git_dirty=False`) BEFORE launching any live LLM benchmark.
  4. **Sequential Live Benchmark Proof on ONE Clean Audited Commit (`git_dirty=False`, single release binary SHA-256, `McpStateGuard` host file SHA-256 & `HOLDOUT_LOCK.sha256` `124/124 OK` verified pre/post):**
     1. **`aice benchmark`** (`--markdown` / exact `cl100k_base` & `o200k_base`, verifying `0/12 > 1.10x`, honest native fallback ratio).
     2. **Tier A Clean Proof (`A01–A03`, `--require-clean-proof`):** Deterministic `0` corruptions, Rollback OK, `0` passthrough.
     3. **Tier C Primary 5-Arm `N=3` (`HO16–HO26`, `K=11`, `165` runs):** `gemini_native`, `gemini_native_coached`, `gemini_rtk_hook`, `gemini_aice_cli`, `gemini_aice_mcp` under `PINNED_MODEL`.
     4. **Tier C Legacy & Dev 5-Arm `N=1` (`HO01–HO15` + `RW01–RW05`, `K=20`, `100` runs):** Full 5-arm comparative regression check across legacy holdouts and dev repos.
     5. **Polyglot Stress Arena (`--wave all` for `gemini_aice_cli` and `gemini_aice_mcp` + `--analyze-only`):** Runs all host-available Wave 1 targets on both CLI & MCP surfaces in removable `/home/forart/dev/aice-stress-arena` (preflight-skipping missing Wave 2 toolchains explicitly without modifying `crates/*` or `benchmarks/HOLDOUT_LOCK.sha256`) and generates `summary.json`, `bottleneck_heatmap.md`, and `aice_bug_candidates.md`.
  5. **Post-Proof SSOT & Docs Sync (ONLY AFTER ALL PROOFS COMPLETE):**
     - Update `SPEC.md`, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, and `steps/22_*.md` with:
       - Full comparative tables vs `v0.9.59` (`d13f61a`), Step 19 (`7aac1e2`), and Step 20 (`ddb53a1`) — showing BOTH gains and any regressions.
       - Verbatim 7-Claim Honesty Scorecard (`gemini_aice_cli` and `gemini_aice_mcp`).
       - Worst and best individual holdouts (`HO16–HO26` and `HO01–HO15`/`RW01–RW05`) and Stress Arena worst targets without hiding failures behind averages.
       - Mandatory `Disproof & Limitations` block (explicitly recording `HO16–HO26` and `HO01–HO15`/`RW01–RW05` non-untouched-OOS provenance, residual error counts, any net-of-coaching `p >= 0.05` or losing cases, and `NOT RUN`/`UNVERIFIED` platforms/models).
- **TDD (No Mocking Data):**
  - All 10 deterministic gates executed freshly after the final code edit (`0` stale logs, `0` skipped gates, `0` weakened assertions).
- **BDD / HEBAR (No Mocking Data):**
  - Full E2E (`tests/e2e/run_e2e.py --tier all`), `aice benchmark`, Tier A (`A01–A03`), Tier C Primary (`165` live runs), Tier C Legacy & Dev (`100` live runs), and Polyglot Stress Arena (`--wave all` CLI + MCP + `--analyze-only`) on one clean audited commit with pre/post `McpStateGuard` & `HOLDOUT_LOCK.sha256` verification.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Non-Untouched-OOS Provenance:** `HO16–HO26` and `HO01–HO15`/`RW01–RW05` were inspected during earlier steps (Steps 02–20); Step 22 live benchmarks prove single-commit regression & fair-control recovery on `HEAD`, NOT untouched out-of-sample generalization (`HO27+` remains `NOT RUN`).
  - **Legacy/Dev `N=1` Variance:** `HO01–HO15` + `RW01–RW05` runs at `N=1` carry single-repeat LLM/KV-cache variance and must be explicitly labeled `N=1` separately from Primary `N=3` `HO16–HO26`.
  - **Environment & Toolchain Gaps (`NOT RUN` / `UNVERIFIED`):** `Claude Code`, `Codex`, `GPT`, `macOS`, `Windows`, physical `WSL2 9p /mnt/c`, Ubuntu 22.04 `glibc 2.35`, and Stress Arena Wave 2 targets lacking host toolchains (`composer`, `mvn|gradle`, `ruby`, `dart`) remain explicitly stamped `NOT RUN` / `UNVERIFIED`.
  - **Zero Pre-Commit or Unaudited Benchmarks:** Live benchmarks are forbidden while `git_dirty=True` or prior to `auditor` `VERDICT: PASS`.
- **Verified Result:** `Planned / In Progress` — specification authored at `42b5fa1`; awaiting Wave 1 merge, red-team audit, and live proofs.
