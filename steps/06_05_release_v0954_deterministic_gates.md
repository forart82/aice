# Step 06_05: Version Bump (`v0.9.54`), Clean Proof Commit, Release Build, and Full Deterministic Gates
- **Type:** Child (Parent: 06)
- **SSOT Target:** `Cargo.toml`, `README.md`, `AGENTS.md`, `install.sh`, `benchmarks/runner/arms.py` (`v0.9.54` SSOT)
- **TDD (No Mocking Data):** Full deterministic gate sweep on clean `git_dirty == False` commit + freshly compiled `target/release/aice` (`0.9.54`):
  1. `python3 tools/check_line_limits.py` (every `.rs` in `crates/*/src/**` `<= 300L`)
  2. `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings)
  3. `cargo test --workspace --no-fail-fast` (100% PASS)
  4. `python3 tests/e2e/run_e2e.py --bin target/release/aice` (100% PASS)
  5. `python3 -m unittest benchmarks/runner/test_runner_hardening.py` (16/16 PASS)
  6. `python3 benchmarks/runner/run_bench.py --validate` (26/26 OK)
  7. `sha256sum -c --quiet benchmarks/HOLDOUT_LOCK.sha256` (92/92 OK)
  8. `python3 benchmarks/runner/run_bench.py --tier A --require-clean-proof` (`A01–A03` 100% PASS, 0 corruptions)
- **BDD / HEBAR (No Mocking Data):** Tier A deterministic verification + prepares clean binary for Child `06_06`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** All live proofs in Child `06_06` will run strictly against this single clean `v0.9.54` commit and binary SHA-256 (`git_dirty == False`).
- **Verified Result:** *(Pending execution)*
