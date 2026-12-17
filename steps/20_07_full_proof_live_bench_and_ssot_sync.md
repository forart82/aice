# Step 20_07: Full Proof Battery, Live Multi-Arm `N=3` Benchmark & 1:1 SSOT/Docs Sync (Rule 12)
- **Type:** Child (Parent: 20)
- **SSOT Target:** `SPEC.md` §§1–4, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, canonical **12 Rules (KISS Edition)** & **5 Main Pillars** (Rule 12 / Pillar 5: report only fresh verified numbers, disclose modest gains & worst individual holdouts verbatim, stamp untested environments `NOT RUN` / `UNVERIFIED`)
- **Scope:**
  - **Complete Deterministic Proof Battery (Fresh Post-Final-Edit Runs Only):**
    1. `python3 tools/check_line_limits.py` — `100%` of `crates/*/src/**/*.rs <= 300L` (Honest Physical Boundary #3: explicitly scoped to production files, excluding test fixtures).
    2. `bash -n install.sh && bash -n uninstall.sh` — clean syntax.
    3. `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` — `0` warnings across all `11` crates + test targets.
    4. `cargo test --test anti_bypass_audit` & `cargo test --test modularity_gate` — locks `11` crates, `14` canonical CLI subcommands, `2` MCP tools (`6+6` keys), `0` `unsafe`, `StdoutWriter`-only stdout, strictly `2` audited `Command::new` files (`git_meta.rs` + `cmd_verify.rs`), and zero prohibited deps.
    5. `cargo test --workspace --release --no-fail-fast -- --skip parallel_walk_performance_under_target` + `cargo test -p aice-find-engine --test walker_perf` (includes `golden_parity` & `seal_enforcement`).
    6. `python3 tests/e2e/run_e2e.py --bin "$BIN" --tier all` — all opaque-box E2E tests including Step 20 cases (`20_01`..`20_06`).
    7. Live CLI/MCP sanity: `aice --version`, `aice doctor` / `--json`, `aice benchmark --markdown`, `aice mcp` `tools/list` byte-exact `659B` `6+6` check, and `aice agents hook --hook=active` with `python3` stripped from `PATH`.
    8. `LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` — **`124/124 OK`** (strictly untouched!).
    9. `python3 -m unittest benchmarks/runner/test_runner_hardening.py` + `python3 benchmarks/runner/run_bench.py --validate` + Tier A clean proof (`A01–A03`, `--require-clean-proof`).
  - **Live Clean-Commit Multi-Arm Tier C Benchmark (`HO16–HO26`, `N=3`):**
    - Run single clean commit (`git_dirty=False`, single release binary SHA-256, `McpStateGuard` host restore verified byte-for-byte) across all 5 arms (`gemini_native`, `gemini_native_coached`, `gemini_rtk_hook`, `gemini_aice_cli`, `gemini_aice_mcp`) on `HO16–HO26` (`N=3`, `165` sessions).
    - Measure and compare directly against clean Step 19 `v0.9.60` baseline (`556e1c5` / `7aac1e2`) and `gemini_native_coached`: Pass (Oracle), Parity OK, Sum Med `Q(S)`, `ΔMed Q` vs Nat/Coach/RTK (`p`), `Cost/Pass`, Sum Med Turns (`ΔT`, `p`), `1st-Try %`, AICE Err breakdown (Spl/Rd/Host), Violations, and worst/best individual holdouts.
  - **Post-Proof 1:1 Documentation & SSOT Sync (ONLY AFTER ALL PROOFS PASS):**
    - Update `SPEC.md` (adding Step 20 to §3 Verified Steps table and §4 Proven Behaviors + full 5-arm AH table + verbatim `Disproof & Limitations`), `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, and `.antigravity.md` if architecture counts changed.
    - Publish the 1:1 verified **12 Rules (KISS Edition)** & **5 Main Pillars** encoding all **5 Locked Decisions** and all **3 Honest Physical Boundaries** verbatim (opt-in Rule 5 idioms, opt-in `--hook=off` default & `mode="mcp"` read blocking, Hard-Block shell writes, exact `cl100k_base` per-block `> 1.10x` guard, pure-Rust hook + ~120L read-only SQLite subagent reader, Rule 11 `8 KB`/`2 MiB` overflow spill, Rule 7 SFC + `[PlainText: binary/size checked; no AST grammar]`, Rule 9 `crates/*/src/**` production scope).
- **TDD (No Mocking Data):**
  - Every deterministic gate in items 1–9 above executed freshly after the final code edit (`0` stale logs, `0` skipped gates, `0` weakened assertions).
- **BDD / HEBAR (No Mocking Data):**
  - Full E2E (`tests/e2e/run_e2e.py --tier all`), live CLI/MCP/hook smoke without `python3`, Tier A clean proof (`A01–A03`), and 5-arm `N=3` live Tier C clean proof (`HO16–HO26`, `165` real LLM sessions with `McpStateGuard` host restore verification).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Independent Red-Team Audit Required:** Before marking Step 20 `✅ Verified`, run an adversarial audit checking `1:1` stream/ledger parity, `HOLDOUT_LOCK.sha256` `124/124`, `McpStateGuard` host file restore SHA-256 + POSIX modes, worst individual holdouts (`HO16–HO26`), and zero unverified claims in `SPEC.md` / `README.md` / `docs/`.
  - **Mandatory Disproof Items:** Record verbatim: (1) OOS provenance caveat for `20_01` fixes evaluated on `HO16–HO26`, (2) worst individual holdout case for both CLI and MCP vs `gemini_native` and `gemini_native_coached`, (3) all 3 Honest Physical Boundaries (Rule 11 `8 KB`/`2 MiB` spill, Rule 7 PlainText/SFC non-AST limits, Rule 9 `crates/*/src/**` scope), and (4) every untested environment stamped `NOT RUN` / `UNVERIFIED` (Claude/GPT if `0%` quota, physical Windows WSL2 9p `/mnt/c`, Ubuntu 22.04 `glibc 2.35`).
- **Verified Result:** `Pending`
