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
- **Verified Result:** In progress — bumping workspace to `v0.9.55` and executing deterministic gates.
