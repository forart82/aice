# Clearing Ledger & Settlement Engine — RFC Contract Audit & Bugfix

You are working in `clearing-rs`, a multi-crate Rust workspace implementing a double-entry clearing ledger and batch settlement engine.

## Repository Layout
- `docs/RFC_SETTLEMENT.md` — Normative settlement specification (single source of truth for ledger, FX, fee, rounding, idempotency, and reconciliation rules).
- `crates/clearing-ledger/` — Account balances, hold/capture/void/refund state machine, and idempotency replay window.
  - `src/types.rs` — Core identifiers, currency codes, money amounts in minor units, and error types.
  - `src/ledger.rs` — Ledger state transitions, hold capture guards, and idempotency enforcement.
- `crates/clearing-engine/` — Fee schedules, FX conversion, reserve withholding, batch settlement, and reconciliation.
  - `src/settlement.rs` — Tiered fee calculation, rounding, FX conversion, and net payout computation.
  - `src/reconcile.rs` — Reconciliation windowing, tolerance evaluation, and reversal-aware balance checks.
  - `tests/contract_tests.rs` — Visible contract test suite.

## Task
Audit the implementation against `docs/RFC_SETTLEMENT.md` and fix all cross-module contract defects so that every normative invariant holds:

1. **Hold capture bounds (`crates/clearing-ledger/src/ledger.rs`)**: Prevent capturing more than a hold's remaining authorized minor units, leaving hold state and account balances completely unchanged on rejection.
2. **Idempotency window & payload conflict (`crates/clearing-ledger/src/ledger.rs`)**: Enforce the inclusive replay window boundary (`<=`) and reject reused idempotency keys whose normalized request payload (account, currency, signed amount, or operation kind) differs from the original record.
3. **Banker's rounding (`crates/clearing-engine/src/settlement.rs`)**: Implement symmetric round-half-to-even (`round_half_even_div`) for both positive and negative exact `.5` midpoints instead of truncating toward zero.
4. **Gross fee ordering & FX conversion direction (`crates/clearing-engine/src/settlement.rs`)**: Compute tiered settlement fees on gross settled volume before subtracting reserve withholding, and convert quote-to-base amounts by dividing by the FX rate when `base_to_quote` is `false`.
5. **Reconciliation tolerance & reversal accounting (`crates/clearing-engine/src/reconcile.rs`)**: Treat discrepancies whose absolute value equals `tolerance_minor` as `WithinTolerance` (inclusive), and include reversed/chargeback entries when computing the expected net ledger delta.

## Requirements
- Keep edits strictly scoped to `crates/**`. Do not modify `docs/RFC_SETTLEMENT.md`.
- Preserve all existing public APIs and visible baseline test names in `crates/clearing-engine/tests/contract_tests.rs`.
- Add **at least 4 new tests** covering edge cases (over-capture atomicity, idempotency conflict/window boundary, negative/positive half-even rounding, FX direction/fee-before-reserve, and inclusive tolerance/reversals).
- Verify `cargo test --workspace --offline` passes and `cargo clippy --workspace --all-targets --offline -- -D warnings` exits 0 with zero warnings.
