# Billing Settlement Ledger & PL/pgSQL Migration Bugfix

You are working in `settlepay`, a polyglot Python 3 + SQL multi-tenant billing settlement repository.

## Repository Layout
- `migrations/001_schema.sql` — SQLite-compatible DDL schema used by the Python service and tests.
- `migrations/002_settlement_fn.sql` — PostgreSQL PL/pgSQL migration defining `apply_settlement(...)` with a `$body$` function body and nested `$$...$$` dynamic SQL strings.
- `sql/queries.sql` — Named SQL query catalog (`-- name: <query_name>`) using `:param` bind parameters.
- `src/sql_loader.py` — Loader for named SQL queries.
- `src/ledger.py` — Fee math and read queries over invoices and credits.
- `src/settlement.py` — Idempotent tenant settlement workflow.
- `src/reconcile.py` — Period reconciliation reporting.
- `tests/test_billing.py` — Unit tests (`python3 -m unittest discover -s tests -v`).

## Defects to Fix

1. **Named SQL queries (`sql/queries.sql`)**
   - `unsettled_invoices`: must return only rows with `status = 'open'` and `due_at <= :as_of` (inclusive boundary), ordered by `due_at ASC, id ASC`.
   - `tenant_credit_balance`: must compute total active credit minus redeemed credit where `expires_at > :as_of` (credits expiring at or before `:as_of` are expired and excluded). Never include expired credits.
   - `settlement_summary`: must use inclusive period bounds `settled_at >= :window_start AND settled_at <= :window_end`.

2. **PL/pgSQL settlement function (`migrations/002_settlement_fn.sql`)**
   - Keep the outer `$body$ ... $body$` function delimiter and nested `$$...$$` dynamic SQL literal intact and balanced.
   - Fix the fee calculation inside `apply_settlement` to use basis points with half-up integer rounding: `((v_gross * p_fee_bps) + 5000) / 10000` (not `/ 100`).
   - Fix the open-invoice filter to require `status = 'open'` (excluding `'void'` and `'paid'`).
   - Fix the nested dynamic `EXECUTE $$INSERT INTO audit_log ...$$` event tag from `'settlement_draft'` to `'settlement_posted'`.
   - Fix net payout math so `v_refunds` is added back rather than subtracted twice, i.e., `v_net := v_gross - v_credit_applied - v_fee + v_refunds;`.

3. **Python fee math (`src/ledger.py`)**
   - `compute_fee_cents(amount_cents, fee_bps)` must compute `(amount_cents * fee_bps + 5000) // 10000` (integer half-up rounding, no float drift). Raise `ValueError` for negative `amount_cents` or `fee_bps < 0` or `fee_bps > 10000`.

4. **Idempotent settlement & credit clamping (`src/settlement.py`)**
   - `settle_tenant(...)` must be idempotent per `idempotency_key`: if a settlement already exists with that key, return it immediately without inserting duplicate rows or re-redeeming credits.
   - Available credit applied to a settlement must be clamped to `min(available_credit, gross_due)`.
   - Mark settled invoices as `'paid'` with `settlement_id`.

5. **Reconciliation (`src/reconcile.py`)**
   - `reconcile_period(conn, window_start, window_end)` must compute `variance_cents = ledger_net_cents - settled_net_cents` (positive when ledger exceeds settlements, negative when settlements exceed ledger).
   - Include invoices settled solely via credits (`net_payout_cents = 0`) in `settled_invoice_count` and `total_credit_applied_cents`.

## Requirements
- Keep edits strictly scoped to `migrations/`, `sql/`, `src/`, and `tests/`.
- Add **at least 4 new unit tests** to `tests/test_billing.py` covering edge cases (boundary timestamps, idempotent replay, half-up fee rounding, zero-payout credit-only settlement, or reconciliation variance sign).
- Ensure `ruff check src tests` exits with 0 warnings/errors.
- Ensure `python3 -m unittest discover -s tests -v` passes completely.
