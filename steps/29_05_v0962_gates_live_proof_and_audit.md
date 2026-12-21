# Step 29_05: Version `0.9.62` Bump, Combined 15/15 Deterministic Gate Lock, Live Proof & Red-Team Audit
- **Type:** Child (Parent: 29)
- **SSOT Target:** Workspace release metadata (`Cargo.toml`, `Cargo.lock`, `tools/aice-monitor/Cargo.toml`, `tools/aice-monitor/Cargo.lock`, `install.sh`), Zero-Config Repo Root (`aice.config.json` absent), Combined 15/15 Deterministic Quality Gates on merged `main` (`e096e59`), plus Part B Live Proof & Independent Red-Team Audit (`v0.9.62`)
- **TDD (No Mocking Data):**
  - Version bump `0.9.61 -> 0.9.62` across `[workspace.package]` in `Cargo.toml` (`L6`), `tools/aice-monitor/Cargo.toml` (`L3`), fallback version strings in `install.sh` (`L523`, `L526`), and clean Cargo lockfile refreshes (`Cargo.lock` 11 workspace crates, `tools/aice-monitor/Cargo.lock` 3 crates, zero external dependency churn).
  - Live-version test audit: confirmed zero workspace/monitor/E2E tests fail after bumping `0.9.61 -> 0.9.62` (all live version assertions use `env!("CARGO_PKG_VERSION")` or semver patterns; historical version fixtures in `step27_centralized_telemetry.rs`, `step28_telemetry_hardening.rs`, `step29_telemetry_fixes.rs`, `http_server_tests.rs`, `step29_monitor_fixes.rs`, and `verify_parity.py` preserved intact).
  - Zero-config repo root verified: `aice.config.json` absent at repo root; `/home/forart/.cache/cargo-target/release/aice config --json` returns `"enabled": true, "mode": "cli"`.
  - All `15/15` deterministic gates GREEN on first run post-merge (`1007/1007` workspace `--release` tests across `175` binaries + `17/17` monitor `--release` tests + `262/262` opaque-box E2E + `58/58` runnable runner hardening tests [`1` pre-existing skip] + `2/2` QS parity + `35/35` Stress Arena pytest + `42` valid benchmark cases + `156/156` holdout SHA-256 + `12/12` built-in benchmark + `4/4` CLI-vs-Web monitor parity phases + `3/3` shell syntax checks).
- **BDD / HEBAR (No Mocking Data):**
  - **Part A (Deterministic Gate Lock — `✅ Verified`):** Real compiled release binaries (`aice 0.9.62`, `aice-monitor 0.9.62`) verified opaque-box via `tests/e2e/run_e2e.py --tier all` (`262/262`), `tools/aice-monitor/scripts/verify_parity.py` against an isolated real copy of `~/.aice/telemetry/*.jsonl` (Phases `A`, `B1`, `B2`, `C`), and `aice benchmark --markdown` (`12/12` `+0.0%`, `0/12 > 1.10x`).
  - **Part B (Live Proof & Red-Team Audit — `Pending`):** Reserved for live CLI/MCP/Monitor end-to-end verification and independent Red-Team audit against the frozen Part A `v0.9.62` commit and binary SHA-256.
- **Visual Proof (No Mocking Data):**
  - **Part A:** `N/A — Part A is release version bump & deterministic headless/CLI/API gate lock` (monitor UI static contract re-verified via `e2e_playwright.py --check-static-only`: `PASS`, `0` `innerHTML`/inline scripts/styles/handlers, `node --check` OK).
  - **Part B:** `Pending` (live Playwright visual proof on `v0.9.62` `aice-monitor`).
- **Adversarial Honesty / Disproof & Limitations:**
  - **Pre-existing skip in Gate 7 (`test_runner_hardening.py`):** `59` ran (`58` passed, `1` skipped, `0` failed): `test_triage_runs_on_cycle4_artifacts` skipped because local historical archive `cycle_4_hydrogen_medium` is absent; all `58/58` runnable tests passed.
  - **Exact repo script paths:** Protocol validator is at `benchmarks/runner/run_bench.py`, holdout lockfile is at `benchmarks/HOLDOUT_LOCK.sha256`, Stress Arena tests are at `benchmarks/stress_arena/tests/test_stress_arena.py`, and monitor parity harness is at `tools/aice-monitor/scripts/verify_parity.py`.
  - **Rust `unsafe` audit note:** `0` Rust `unsafe` keywords exist in `crates/*/src/**` or `tools/aice-monitor/src/**`; the only literal substring occurrences (`7`) are inside string literals (lexer keyword lists, lockfile error messages, and CSP `'unsafe-inline'`).
  - **NOT RUN in Part A (explicitly deferred to Part B / rollout):** Live LLM / live host proof runs, live `v0.9.62` Playwright browser screenshots, independent Red-Team audit, `SPEC.md` / `README.md` / `steps/29_v0962_audit_fixes_and_dashboard_precision.md` SSOT finalization, and host `~/.local/bin/aice` + `aice-monitor` systemd rollout.
- **Verified Result:** `Part A ✅ Verified (15/15 deterministic gates GREEN on v0.9.62, base e096e59)` | `Part B Pending`

## Part A Deterministic Gate Matrix (`v0.9.62`, base `e096e59`)

| # | Gate | Command / Scope | Observed Result |
|---:|---|---|---|
| 1 | Line limits & zero `unsafe` | `python3 tools/check_line_limits.py` + `tools/aice-monitor/src/*.rs` + Rust `unsafe` audit (`crates/*/src/**`, `tools/aice-monitor/src/**`) | **PASS** — `660` workspace files checked, max `300L` (limit `300L`); `11` monitor files, max `298L` (`http.rs`, total `1,592L`); `0` Rust `unsafe` in prod `src/` |
| 2 | Workspace strict Clippy | `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` | **PASS** — `0` warnings (`15.27s`) |
| 3 | Monitor strict Clippy | `cargo clippy --manifest-path tools/aice-monitor/Cargo.toml --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` | **PASS** — `0` warnings (`1.87s`) |
| 4 | Workspace release tests | `cargo test --workspace --release` | **PASS** — `1007` passed, `0` failed, `0` ignored (`175` binaries; `anti_bypass_audit` `8/8`, `modularity_gate` `2/2`, `step22_gov_rules` `7/7`, `walker_perf` `1/1` [`0.04s`], `step29_read_fixes` `6/6`, `step29_write_and_hooks` `6/6`, `step29_telemetry_fixes` `7/7`, `step27_centralized_telemetry` `6/6`, `step28_telemetry_hardening` `7/7`) |
| 5 | Monitor release tests | `cargo test --manifest-path tools/aice-monitor/Cargo.toml --release` | **PASS** — `17` passed, `0` failed, `0` ignored (`5` binaries: `1` unit `api_bulk`, `11` `http_server_tests`, `5` `step29_monitor_fixes`) |
| 6 | Opaque-box E2E suite | `python3 tests/e2e/run_e2e.py --tier all --bin /home/forart/.cache/cargo-target/release/aice` | **PASS** — `262/262` passed, `0` failed, `0` errors, `0` skipped (`29469.5ms`, tiers `[1, 2, 3, 4]`) |
| 7 | Benchmark runner hardening | `python3 benchmarks/runner/test_runner_hardening.py` | **PASS** — `59` ran (`58` passed, `1` pre-existing skip `test_triage_runs_on_cycle4_artifacts`, `0` failed, `15.932s`) |
| 8 | QS parity tests | `PYTHONPATH=. python3 benchmarks/runner/test_qs_parity.py` | **PASS** — `2/2` OK (`0.002s`) |
| 9 | Stress Arena unit tests | `pytest -q benchmarks/stress_arena/tests/test_stress_arena.py` | **PASS** — `35` passed (`16.90s`) |
| 10 | Benchmark protocol validation | `python3 benchmarks/runner/run_bench.py --validate` | **PASS** — `42` benchmark case(s) conform to `PROTOCOL.md` |
| 11 | Holdout lock SHA-256 | `LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` | **PASS** — `156/156 OK` |
| 12 | Built-in benchmark | `/home/forart/.cache/cargo-target/release/aice benchmark --markdown` | **PASS** — `12/12` langs `+0.0%` (`0/12 > 1.10x`, `1834 -> 1834` B, `507 -> 507` `cl100k`, `509 -> 509` `o200k`, `90.28ms`) |
| 13 | CLI-vs-Web monitor parity | `python3 tools/aice-monitor/scripts/verify_parity.py --aice-bin /home/forart/.cache/cargo-target/release/aice --monitor-bin /home/forart/.cache/cargo-target/release/aice-monitor` | **PASS** — `4/4` phases (`A`, `B1`, `B2`, `C`, isolated temp copy; `version: 0.9.62`, `global.open=52`, `projects=605`, `project(/home/forart/dev/aice).open=24`, PATCH solved `51`/`23`, auto-reopen `52`/`24` `regressed=1`, `gain --reset --yes` byte-exact `problems_state.json` preservation) |
| 14 | Shell script syntax | `bash -n install.sh && bash -n uninstall.sh && bash -n tools/aice-monitor/install-service.sh` | **PASS** — `3/3` |
| 15 | Version, zero-config & binary SHA-256 | `/home/forart/.cache/cargo-target/release/aice --version` & `config --json` & `sha256sum` | **PASS** — `0.9.62`; `aice.config.json` absent (`enabled: true`, `mode: "cli"`); `aice` SHA-256 `5e3bf06e5b572bb0fc0ef9644f1804dd0bb84f410b965586c7033ce1bc5be634`; `aice-monitor` SHA-256 `63f60487234c19d599207a3e49e6346915849406380488836704859fd48d3ed3` |

- **Supplemental Monitor UI Static Check:** `python3 tools/aice-monitor/tests/e2e_playwright.py --check-static-only` -> **PASS** (`no innerHTML, no inline scripts/styles/handlers, node --check OK`).
- **Release Binary Provenance:**
  - `aice`: `/home/forart/.cache/cargo-target/release/aice` (`0.9.62`, SHA-256 `5e3bf06e5b572bb0fc0ef9644f1804dd0bb84f410b965586c7033ce1bc5be634`)
  - `aice-monitor`: `/home/forart/.cache/cargo-target/release/aice-monitor` (`0.9.62`, SHA-256 `63f60487234c19d599207a3e49e6346915849406380488836704859fd48d3ed3`)

## Part B Live Proof & Red-Team Audit (`v0.9.62` — Pending)

- **Status:** Pending execution on frozen Part A `v0.9.62` commit & binary SHA-256 (`5e3bf06e5b572bb0fc0ef9644f1804dd0bb84f410b965586c7033ce1bc5be634`).
- **Planned Scope:**
  - Live CLI / MCP / Monitor end-to-end proof (real telemetry + Playwright Visual Proof on frozen `v0.9.62`).
  - Independent hostile Red-Team audit covering all 12 Rules, Step 29 fixes (`29_01`..`29_04`), and Disproof & Limitations.
  - Final SSOT (`SPEC.md`, `README.md`, `steps/29_v0962_audit_fixes_and_dashboard_precision.md`) sync & host rollout after Red-Team PASS.
