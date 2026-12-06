# Step 02_06: Lever 5 — Mixed Hunk+Append, `:eof` Hunk Auto-Routing, Stray `===` Guard, Explicit `:overwrite` & Rule Restoration
- **Type:** Child (Parent: 02)
- **SSOT Target:** `SPEC.md` §1–§2 & `benchmarks/PROTOCOL.md` (zero AICE-induced splice failures across real-world benchmarks while keeping SyntaxFirewall + rollback unbypassable)
- **TDD (No Mocking Data):**
  - `crates/aice-batch-write/tests/lever5_splice_ergonomics.rs`: real Rust/Python/JS files proving (1) mixed `<<< ... === ... >>>` hunk + trailing appended lines in `=== file ===`, (2) `=== file:eof ===` with `<<< ... === ... >>>` auto-routes cleanly through hunk matcher instead of pasting raw `<<<`, (3) `=== file:eof ===` strips stray trailing `===` delimiter on code files, (4) explicit `=== file:overwrite ===` on `>25L` succeeds without extra `--force` while bare `=== file ===` and `--overwrite` still enforce `--force`, and (5) `SyntaxFirewall` remains unbypassable on broken mixed hunk+append.
  - Tier A `A01`, `A02`, AND `A03` (`9/9`) ALL PASS `100%`.
- **BDD / HEBAR (No Mocking Data):** Full clean-commit 5-arm `N = 3` Dev Checkpoint (`RW01..RW05`, 75 sessions) + `triage.py` audit against Cycle 4.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Keeps `<= 300L` modularity, 0 warnings under `clippy -D warnings`, 0 subprocess spawns; tests hostile malformed hunks and broken syntax in mixed hunk+append to prove zero SyntaxFirewall weakening.
- **Verified Result:** *In progress.*
