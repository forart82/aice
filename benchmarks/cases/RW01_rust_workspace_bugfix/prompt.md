# Fix Billing Calculation Bugs Across the Rust Workspace

This Rust workspace contains `crates/billing-core` and `crates/billing-cli`. Several unit and integration tests are currently failing due to calculation bugs across proration, invoice discounts, and refund ledger entries.

## Requirements
1. Run `cargo test --offline` to identify all failing tests and inspect the relevant modules in `crates/billing-core` and `crates/billing-cli`.
2. Fix all root causes without breaking passing behavior or changing public function signatures:
   - Proration must handle zero-length billing periods safely (returning `0`) and round half-up on integer cents rather than truncating.
   - Invoice totals must apply percentage discounts before fixed-cent coupons, clamp subtotal at `0` (never negative), and compute tax on the post-discount subtotal.
   - Ledger refund entries must reduce the net settled balance rather than adding to it.
3. Add regression tests in `crates/billing-core` covering: a `0`-day billing period, a coupon exceeding the discounted subtotal (clamped to `0`), and a partial refund.
4. Ensure `cargo test --offline` compiles without warnings and passes all tests before finishing.
