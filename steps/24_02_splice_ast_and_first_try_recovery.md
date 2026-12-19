# Step 24_02: Splice, AST & First-Try Recovery Hardening
- **Type:** Child (Parent: 24)
- **SSOT Target:** `SPEC.md` Rules 02, 03, 05, 07, 09 (`crates/aice-ast-engine/`, `crates/aice-batch-write/`, `crates/aice-lang-registry/`)
- **TDD (No Mocking Data):** Failing real-data Rust unit & integration tests reproducing every verified write/splice/AST root cause from `24_01`, plus hostile negative tests proving `SyntaxFirewall`, ambiguous-hunk rejection, and partial-commit exit codes (`0`/`1`/`2`) remain strictly unbypassable.
- **BDD / HEBAR (No Mocking Data):** Full `cargo test --workspace --release`, `tests/e2e/run_e2e.py --tier all`, and live Step 24 proof on single frozen commit.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** No loosening of `SyntaxFirewall` or ambiguity safety; all modified files strictly `<= 300L`, `0` `unsafe`, `0` clippy warnings.
- **Verified Result:** `Pending`
