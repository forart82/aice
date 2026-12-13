# Enterprise Clearinghouse Pipeline Bugfix & Verification

This repository implements `clearinghouse`, a multi-module Python payment clearing, FX conversion, fee pricing, tax withholding, refund allocation, settlement batching, and bank reconciliation pipeline.

## Requirements
1. Inspect the modules under `src/clearinghouse/` and the failing tests in `tests/test_clearinghouse.py`.
2. Fix the defects across the 5 affected modules while keeping all untouched modules and public APIs intact:
   - `src/clearinghouse/pricing.py`:
     - Compute variable fee using integer half-even (`Decimal` `ROUND_HALF_EVEN` or exact integer half-even) on `amount_minor * bps / 10_000`, add `fixed_fee_minor`, and THEN clamp the total fee against `[min_fee_minor, max_fee_minor]` (when `max_fee_minor > 0`).
   - `src/clearinghouse/tax.py`:
     - Treat `exempt_categories` case-insensitively (strip + lowercase comparison), and calculate withholding tax on `max(0, gross_minor - refunded_minor)` rather than unadjusted gross.
   - `src/clearinghouse/refunds.py`:
     - Reject any refund request where `already_refunded_minor + request.amount_minor > original_minor` (raising `ClearingError("ERR_OVER_REFUND", ...)`), and prorate fee rebate cleanly with half-even rounding.
   - `src/clearinghouse/batching.py`:
     - Group settled entries per `(merchant_id, currency)` into deterministic batches, enforcing `len(batch) <= max_batch_items` (currently off-by-one) and `batch_total_minor <= max_batch_minor`, and flushing active batches cleanly on merchant/currency transitions.
   - `src/clearinghouse/reconcile.py`:
     - Emit `"ERR_MISSING_IN_BANK"` for expected settlements absent from bank statements, `"ERR_UNEXPECTED_BANK_LINE"` for bank lines absent from expected settlements, and `"ERR_AMOUNT_MISMATCH"` when amounts differ, sorted deterministically by `(ref_id, code)`.
3. Preserve all 23 existing baseline tests in `tests/` and add at least 4 new unit tests covering fee clamping order, case-insensitive tax exemption after partial refunds, cumulative over-refund rejection, batch size boundaries, and unexpected bank lines.
4. Ensure `python3 -m unittest discover -s tests -v` and `ruff check src tests` pass with zero warnings.
