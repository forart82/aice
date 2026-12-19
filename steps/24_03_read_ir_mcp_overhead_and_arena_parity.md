# Step 24_03: Read/IR Overhead, MCP Guidance & Stress Arena Parity
- **Type:** Child (Parent: 24)
- **SSOT Target:** `SPEC.md` Rules 01, 02, 04, 06, 08, 11 (`crates/aice-aice-ir/`, `crates/aice-batch-read/`, `crates/aice-idioms/`, `crates/aice-telemetry/`, `crates/aice-governance/`, `crates/aice-pipeline/`, `crates/aice-cli/`, `tests/`, `benchmarks/runner/`, `benchmarks/stress_arena/`)
- **TDD (No Mocking Data):** Failing real-data tests for `c__ledger` Ph2 `UnicodeDecodeError`, the 3 CLI `directOps ±1` parity diffs, CLI Stress Arena MCP probe isolation, `HO23`-class single-call metadata overhead, and read/IR/MCP clarity fixes — plus negative tests preserving `-32602` strictness, `659B` canonical MCP schema, `<= 0.85x` IR gate, and `8/8` `anti_bypass_audit`.
- **BDD / HEBAR (No Mocking Data):** `test_runner_hardening.py`, `test_qs_parity.py`, `test_stress_arena.py`, `run_e2e.py --tier all`, `aice benchmark --markdown` (`0/12 > 1.10x`), Tier A `3/3`, and Stress Arena CLI+MCP (`21/21` Pass & `21/21` Parity, `0` `server/discover`).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Zero softening of parity checks or oracle assertions; single-call metadata optimization must be general (never holdout-specific) and strictly preserve all 12 rules.
- **Verified Result:** `Pending`
