# Polyglot Python + SQLite Inventory Reservation & Ledger Bugfix

This repository implements `stockd`, a warehouse inventory reservation, fulfillment ledger, and cycle-count reconciliation service backed by SQLite migrations (`migrations/`), named SQL queries (`sql/queries.sql`), and Python modules (`src/stockd/`).

## Requirements
1. Inspect the SQL migrations under `migrations/`, named queries in `sql/queries.sql`, Python modules under `src/stockd/`, and tests in `tests/test_stockd.py`.
2. Fix the defects across the SQL and Python layers while preserving all existing public APIs and untouched helpers:
   - `migrations/001_schema.sql`:
     - Enforce `qty > 0` (currently `qty >= 0`) in the `reservations` table `CHECK` constraint so zero-quantity reservations are rejected at the database level.
   - `migrations/002_views_and_triggers.sql`:
     - Fix `v_sku_availability` so `reserved_qty` only sums reservations with `status = 'ACTIVE'` (excluding `'EXPIRED'`, `'COMMITTED'`, and `'RELEASED'`) and `available_qty = on_hand_qty - reserved_qty`.
   - `sql/queries.sql`:
     - Fix `-- name: list_active_reservations` to return only rows where `status = 'ACTIVE' AND expires_at_ms > :now_ms` (boundary `now_ms >= expires_at_ms` is expired), ordered by `created_at_ms ASC, id ASC`.
     - Fix `-- name: sku_ledger_net` to include `'INBOUND'`, `'OUTBOUND'`, and `'ADJUSTMENT'` ledger rows (currently omits `'ADJUSTMENT'`).
   - `src/stockd/reservations.py`:
     - `reserve_stock(...)` must check available stock (`on_hand - active_unexpired_reserved >= qty`) rather than raw `on_hand`, raising `StockError("ERR_INSUFFICIENT_STOCK", ...)` when insufficient, and must reject `qty <= 0` with `StockError("ERR_INVALID_QTY", ...)`.
     - `expire_stale(conn, now_ms)` must mark `'ACTIVE'` reservations with `expires_at_ms <= now_ms` as `'EXPIRED'` (boundary-inclusive `<=`).
   - `src/stockd/ledger.py`:
     - `commit_reservation(conn, reservation_id, now_ms, idempotency_key)` must:
       1. Return the original `LedgerEntry` without inserting duplicate rows if `idempotency_key` was already committed for the same `reservation_id` (and raise `StockError("ERR_IDEMPOTENCY_CONFLICT", ...)` if reused for a different `reservation_id`).
       2. Reject non-active reservations (`status != 'ACTIVE'`) with `StockError("ERR_INVALID_STATE", ...)`, and reject expired reservations (`now_ms >= expires_at_ms`) by marking them `'EXPIRED'` and raising `StockError("ERR_RESERVATION_EXPIRED", ...)`.
       3. Atomically mark the reservation `'COMMITTED'`, insert a negative `OUTBOUND` ledger entry (`-qty`), and decrement `skus.on_hand_qty`.
   - `src/stockd/reconcile.py`:
     - `reconcile_warehouse(conn, physical_counts)` must emit `"ERR_UNKNOWN_SKU"` for any SKU in `physical_counts` absent from the `skus` table, `"ERR_COUNT_MISMATCH"` when `counted != on_hand_qty`, and `"ERR_LEDGER_DRIFT"` when `on_hand_qty != ledger_net`, sorted deterministically by `(sku, code)`.
3. Preserve all 12 baseline tests in `tests/test_stockd.py` and add at least **4 new unit tests** covering:
   - zero-quantity DB check / `ERR_INVALID_QTY` rejection,
   - exact expiry boundary (`now_ms == expires_at_ms`) for both `expire_stale` and `commit_reservation`,
   - idempotent commit replay and idempotency key conflict across different reservations,
   - `ADJUSTMENT` ledger net calculation and `ERR_UNKNOWN_SKU` deterministic reconciliation ordering.
4. Verify that `python3 -m unittest discover -s tests -v` passes 100% and `ruff check src tests` reports zero warnings.
