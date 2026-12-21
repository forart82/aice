# Step 28_05: Version `0.9.61` Bump, Zero-Config `aice.config.json` Removal, Combined Deterministic Gate Lock & Live Benchmarks
- **Type:** Child (Parent: 28)
- **SSOT Target:** Workspace release metadata (`Cargo.toml`, `Cargo.lock`, `tools/aice-monitor/Cargo.toml`, `tools/aice-monitor/Cargo.lock`, `install.sh`), Zero-Config Repo Root (`aice.config.json` removed per User Decision #3), Combined Deterministic Quality Gates across merged Wave 1 + Stage 2 (`1e7dc00`), and Live Benchmark Verification (Part B, pending `bench-runner`)
- **TDD (No Mocking Data):**
  - Version bump `0.9.60 -> 0.9.61` across `[workspace.package]` in `Cargo.toml`, `tools/aice-monitor/Cargo.toml`, fallback version strings in `install.sh` (`L523`, `L526`), and clean Cargo lockfile refreshes (`Cargo.lock` 11 workspace crates, `tools/aice-monitor/Cargo.lock` 3 crates, zero external dependency churn).
  - Live-version test audit: confirmed zero unit/E2E tests hardcode `"0.9.60"` for the live binary version (all assert `env!("CARGO_PKG_VERSION")` or semantic-version regex); historical version fixtures (`step27_centralized_telemetry.rs`, `step28_telemetry_hardening.rs`, `http_server_tests.rs`, `verify_parity.py`, `test_runner_hardening.py`) preserved intact.
  - Zero-config removal (`git rm aice.config.json`): verified `aice config --json` on repo root reports `"enabled": true` and `aice read Cargo.toml:L1-L10` succeeds cleanly without `aice.config.json`.
  - Full workspace & monitor Rust release suites (`988/988` workspace across `172` binaries + `11/11` `aice-monitor`), full opaque-box E2E (`262/262`), benchmark hardening (`58/59` + `1` pre-existing skip), QS parity (`2/2`), Stress Arena pytest (`35/35`), holdout protocol/checksum integrity (`42` cases / `156/156` SHA-256), CLI-vs-Web monitor parity (`verify_parity.py` Phases `A`/`B1`/`B2`/`C`), and shell syntax checks (`3/3`).
- **BDD / HEBAR (No Mocking Data):**
  - **Part A (Deterministic Gate Lock — Complete):** Real release binaries (`aice 0.9.61`, `aice-monitor 0.9.61`) exercised opaque-box through `tests/e2e/run_e2e.py --tier all` (`262/262`), `tools/aice-monitor/scripts/verify_parity.py` (real copied `~/.aice/telemetry/*.jsonl`, Phases `A`, `B1`, `B2`, `C`), and `aice benchmark --markdown` (`12/12` `+0.0%`, `0/12 > 1.10x`).
  - **Part B (Live Benchmarks — Pending `bench-runner`):** Holdout & Stress Arena live runs on this frozen `0.9.61` commit will be appended after `bench-runner` completes.
- **Visual Proof (No Mocking Data):** `N/A — non-visual release bump & deterministic CLI/test gate lock` (Monitor UI Playwright Visual Proof completed in Child `28_04` / `1e7dc00`).
- **Adversarial Honesty / Disproof & Limitations:**
  - **Part B NOT RUN here:** Live LLM benchmark runs (`bench-runner` Holdout & Stress Arena runs on this frozen `0.9.61` commit) have not yet run and must be appended before Mother Step `28` closure.
  - **Pre-existing skip in `test_runner_hardening.py`:** `1/59` test (`test_triage_runs_on_cycle4_artifacts`, `L117`) skipped because optional local historical directory `cycle_4_hydrogen_medium` is absent; `58/58` runnable tests passed.
  - **Stress Arena test path:** The suite resides at `benchmarks/stress_arena/tests/test_stress_arena.py` (`35/35` passed), not `benchmarks/stress_arena/test_stress_arena.py`.
  - **Host rollout & SSOT docs NOT RUN here:** Updating live `~/.local/bin/aice`, restarting the host `aice-monitor` systemd service, live `~/.gemini/*` hook/rule rollout, and updating `SPEC.md` / `README.md` / `CITATION.cff` are deferred to `28_06` after live benchmarks.
  - **Zero-config hook verification:** Removing `aice.config.json` immediately activated zero-config governance on this repo root (verified live by `aice config --json` returning `"enabled": true`, `aice read Cargo.toml:L1-L10`, and the active pre-tool hook enforcing AICE tools).
- **Verified Result (Part A — Post-Edit, Isolated `CARGO_TARGET_DIR`):** `✅ Part A Verified` (Part B live benchmarks pending `bench-runner`)

## Part A Deterministic Gate Matrix (`v0.9.61`, base `1e7dc00`)

| # | Gate | Command / Scope | Observed Result |
|---:|---|---|---|
| 1 | Rust line limits (`crates/*/src/**`) | `python3 tools/check_line_limits.py` | **PASS** — `654` files checked, max `300L` (limit `300L`) |
| 2 | Monitor line limits & `unsafe` audit | `tools/aice-monitor/src/*.rs` + prod `crates/*/src/**` | **PASS** — `10` files, max `298L` (`http.rs`), `0` Rust `unsafe` in prod `src/` |
| 3 | Workspace strict Clippy | `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` | **PASS** — `0` warnings |
| 4 | Monitor strict Clippy | `cargo clippy --manifest-path tools/aice-monitor/Cargo.toml --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` | **PASS** — `0` warnings |
| 5 | Release builds | `cargo build --release --bin aice` & `cargo build --release --manifest-path tools/aice-monitor/Cargo.toml` | **PASS** — `aice` `0.9.61`, `aice-monitor` `0.9.61` |
| 6 | Workspace release tests | `cargo test --workspace --release` | **PASS** — `988` passed, `0` failed, `0` ignored (`172` binaries; `anti_bypass_audit` `8/8`, `modularity_gate` `2/2`, `walker_perf` `1/1`, `step27_centralized_telemetry` `6/6`, `step28_telemetry_hardening` `7/7`) |
| 7 | Monitor release tests | `cargo test --manifest-path tools/aice-monitor/Cargo.toml --release` | **PASS** — `11` passed, `0` failed, `0` ignored (`2.62s`) |
| 8 | Opaque-box E2E suite | `python3 tests/e2e/run_e2e.py --tier all --bin <release_aice>` | **PASS** — `262/262` passed, `0` failed, `0` errors, `0` skipped (`23114.9ms`) |
| 9 | Benchmark runner hardening | `python3 benchmarks/runner/test_runner_hardening.py` | **PASS** — `59` ran (`58` passed, `1` pre-existing skip, `0` failed, `48.396s`) |
| 10 | QS parity tests | `PYTHONPATH=. python3 benchmarks/runner/test_qs_parity.py` | **PASS** — `2/2` OK (`0.002s`) |
| 11 | Stress Arena unit tests | `pytest -q benchmarks/stress_arena/tests/test_stress_arena.py` | **PASS** — `35` passed (`27.05s`) |
| 12 | Benchmark protocol & holdout lock | `python3 benchmarks/runner/run_bench.py --validate && sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` | **PASS** — `42` cases valid, `156/156` SHA-256 OK |
| 13 | Version & built-in benchmark | `<release_aice> --version` & `<release_aice> benchmark --markdown` | **PASS** — `0.9.61`; `12/12` `+0.0%` (`0/12 > 1.10x`, `507 -> 507` `cl100k`, `509 -> 509` `o200k`, `42.83ms`) |
| 14 | CLI-vs-Web monitor parity | `python3 tools/aice-monitor/scripts/verify_parity.py --aice-bin <release_aice> --monitor-bin <release_monitor>` | **PASS** — Phases `A`, `B1`, `B2`, `C` (`version: 0.9.61`, `open=71`, `projects=588`, PATCH solved, auto-reopen, `gain --reset --yes` byte-exact preservation) |
| 15 | Shell script syntax | `bash -n install.sh && bash -n uninstall.sh && bash -n tools/aice-monitor/install-service.sh` | **PASS** — `3/3` |

## Part B Live Benchmark Results
- *Pending `bench-runner` execution on this frozen `v0.9.61` commit.*
