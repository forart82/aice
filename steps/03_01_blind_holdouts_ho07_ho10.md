# Step 03_01: Blind Sealed Holdout Suite `HO07–HO10`
- **Type:** Child (Parent: 03)
- **SSOT Target:** `benchmarks/PROTOCOL.md` (strict out-of-sample separation after `HO01–HO06` inspection; all new holdouts authored blindly and SHA-256 locked before any Option-1 code edits)
- **TDD (No Mocking Data):**
  - `python3 benchmarks/runner/run_bench.py --validate`: `Validation OK: 18 benchmark case(s) conform to PROTOCOL.md`.
  - All 4 cases (`HO07–HO10`) offline-verified in isolated `/tmp` dirs (pre-fix `verify.py` exits `1`, authentic post-fix `verify.py` exits `0`, zero solution leakage).
- **BDD / HEBAR (No Mocking Data):** Sealed untouched — reserved strictly for Stage `03_03` first-try Proof Run.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Two independent `blind-holdout-author-v2` subagents authored `HO07–HO08` and `HO09–HO10` without reading `crates/`, `benchmarks/results/`, `RW*`, `HO01–HO06`, `steps/`, or `SPEC.md`. Includes hostile negative control `HO10` (`91` LOC Rust).
- **Verified Result:** `✅ Verified` — `60/60` files locked in `benchmarks/HOLDOUT_LOCK.sha256` and committed before any Option-1 edits.
