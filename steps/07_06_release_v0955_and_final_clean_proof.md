# Step 07_06: Release Bump `v0.9.55` & Single Clean-Commit Final Proof Sweeps
- **Type:** Child (Parent: 07)
- **SSOT Target:** `SPEC.md` §1 (Clean-commit `v0.9.55` proof across Gemini Hydrogen, Gemini Neon, Claude Sonnet 5.5, and blind sealed `HO19–HO20`)
- **TDD (No Mocking Data):**
  - Full deterministic gate pass on `v0.9.55` binary: `tools/check_line_limits.py` (`<= 300L`), `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --release --no-fail-fast` + `walker_perf`, release binary atomic install to `~/.local/bin/aice`, `tests/e2e/run_e2e.py` (`215/215`), `benchmarks/runner/test_runner_hardening.py` (`18/18`), `HOLDOUT_LOCK.sha256` (`100/100 OK`), Tier A (`A01–A03`).
- **BDD / HEBAR (No Mocking Data):**
  - Single clean-commit (`--require-clean-proof`, `git_dirty == False`) live Tier C sweeps gated by `agy usage` (`>= 10%` weekly quota floor):
    1. Blind sealed `HO19–HO20` (`gemini-4-hydrogen-medium`, `N=3`, 3 arms = 18 runs).
    2. Gemini Hydrogen (`N=3`, 3 arms) across improved/sub-15% + control benchmarks (`HO02`, `HO03`, `HO04`, `HO07`, `HO09`, `HO11`, `HO12`, `HO13`, `HO17`, `RW01`, `RW03`, `RW04`, `HO06`).
    3. Gemini Neon (`gemini-4-neon-medium`) on blind sealed `HO19–HO20` (quota-gated).
    4. Claude Sonnet 5.5 (`claude-sonnet-5-5-medium`) paired clean-commit proof across `HO11–HO18` within the strict `>= 10%` weekly quota guardrail (clean pause if Claude approaches 10%).
- **Visual Proof (No Mocking Data):** N/A — non-visual / CLI / headless.
- **Adversarial Honesty / Disproof & Limitations:** Every single live run recorded raw in `raw_runs.jsonl` and audited by an independent read-only Red-Team subagent (Step 07_07); any quota-bounded repeats or sub-15% mathematical floors are explicitly disclosed.
- **Verified Result:** ✅ Verified with Quota Pause at `10%` Gemini / `0%` Claude (`c63919f`, binary SHA-256 `2dd38c8d...`): all deterministic gates 100% PASS (`583/583 <= 300L`, `0` clippy, full `--release` + `walker_perf`, `215/215` E2E, `18/18` runner hardening, `100/100` lockfile, Tier A `3/3`); `99/99` clean-commit `v0.9.55` Hydrogen `N=3` PASS (`100%` lint, `0` violations, `0` bypasses, `0` timeouts, `0` `0B` MCP drops): `aice_cli +22.8%` med / `+22.1%` mean (`p=0.0010`, `11/11` wins, `-89.0T`, sealed `HO19–20 +18.3%` med / `+20.1%` mean), `aice_mcp +15.5%` med / `+14.9%` mean (`p=0.0049`, `10/11` wins, `-72.0T`, sealed `HO19–20 +4.4%` med / `HO19 -9.2%`). Remaining sweeps paused cleanly at `10%` Gemini weekly and `0%` Claude weekly quota.
