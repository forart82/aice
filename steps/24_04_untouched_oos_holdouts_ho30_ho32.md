# Step 24_04: Untouched Out-of-Sample Holdouts (`HO30–HO32`)
- **Type:** Child (Parent: 24)
- **SSOT Target:** `SPEC.md` §4 & Rule 12 (Strict out-of-sample separation, zero hindsight proof)
- **TDD (No Mocking Data):** Each new holdout (`HO30`, `HO31`, `HO32`) includes realistic multi-file code, deterministic `verify.py` oracle failing on initial baseline and passing on real solution, and passes `python3 benchmarks/runner/run_bench.py --validate`. At least one holdout exercises SQL `:param` / PL/pgSQL + polyglot code to prove Step 23's SQL fixes blind.
- **BDD / HEBAR (No Mocking Data):** Locked into `benchmarks/HOLDOUT_LOCK.sha256` (`136 -> 148` files) BEFORE any live benchmark execution, then run 5-arm `N=3` on the single frozen Step 24 commit.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Strict information barrier between `oos-author` and `rust-fixer-a`/`rust-fixer-b`; zero edits to existing `136` locked files (`HO01–HO29`, `RW01–RW05`).
- **Verified Result:** `Pending`
