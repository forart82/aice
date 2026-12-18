#!/usr/bin/env python3
"""Setup script for HO27_py_sql_inventory_ledger: realistic Python + SQLite warehouse inventory service."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """__pycache__/
*.pyc
*.db
.pytest_cache/
""",
    "pyproject.toml": """[project]
name = "stockd"
version = "0.8.2"
requires-python = ">=3.11"

[tool.ruff]
line-length = 110
target-version = "py312"
""",
    "README.md": """# stockd — Warehouse Inventory Reservation & Ledger Service

SQLite-backed inventory reservation, fulfillment ledger, and cycle-count reconciliation engine.

## Layout
- `migrations/001_schema.sql` — Core tables (`skus`, `reservations`, `ledger_entries`).
- `migrations/002_views_and_triggers.sql` — Availability view and ledger audit trigger.
- `sql/queries.sql` — Named SQL queries loaded by `src/stockd/db.py`.
- `src/stockd/` — Domain models, DB loader, reservation manager, ledger, reconciliation, and facade service.
- `tests/test_stockd.py` — Unit and integration tests (`python3 -m unittest discover -s tests -v`).
""",
    "migrations/001_schema.sql": """-- Migration 001: Core warehouse tables
CREATE TABLE IF NOT EXISTS skus (
    sku TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    warehouse_zone TEXT NOT NULL DEFAULT 'A1',
    on_hand_qty INTEGER NOT NULL DEFAULT 0 CHECK (on_hand_qty >= 0),
    reorder_point INTEGER NOT NULL DEFAULT 10 CHECK (reorder_point >= 0),
    updated_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS reservations (
    id TEXT PRIMARY KEY,
    sku TEXT NOT NULL REFERENCES skus(sku),
    order_ref TEXT NOT NULL,
    -- BUG: allows qty = 0 instead of enforcing qty > 0
    qty INTEGER NOT NULL CHECK (qty >= 0),
    status TEXT NOT NULL CHECK (status IN ('ACTIVE', 'COMMITTED', 'EXPIRED', 'RELEASED')),
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    CHECK (expires_at_ms > created_at_ms)
);

CREATE INDEX IF NOT EXISTS idx_reservations_sku_status
    ON reservations(sku, status, expires_at_ms);

CREATE TABLE IF NOT EXISTS ledger_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sku TEXT NOT NULL REFERENCES skus(sku),
    entry_type TEXT NOT NULL CHECK (entry_type IN ('INBOUND', 'OUTBOUND', 'ADJUSTMENT')),
    delta_qty INTEGER NOT NULL,
    reference_id TEXT NOT NULL,
    idempotency_key TEXT UNIQUE,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ledger_sku_created
    ON ledger_entries(sku, created_at_ms);
""",
    "migrations/002_views_and_triggers.sql": """-- Migration 002: Availability view and audit log table/trigger
CREATE TABLE IF NOT EXISTS stock_audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sku TEXT NOT NULL,
    action TEXT NOT NULL,
    delta_qty INTEGER NOT NULL,
    logged_at_ms INTEGER NOT NULL
);

CREATE TRIGGER IF NOT EXISTS trg_ledger_audit_insert
AFTER INSERT ON ledger_entries
BEGIN
    INSERT INTO stock_audit_log (sku, action, delta_qty, logged_at_ms)
    VALUES (NEW.sku, NEW.entry_type, NEW.delta_qty, NEW.created_at_ms);
END;

DROP VIEW IF EXISTS v_sku_availability;
CREATE VIEW v_sku_availability AS
SELECT
    s.sku AS sku,
    s.name AS name,
    s.warehouse_zone AS warehouse_zone,
    s.on_hand_qty AS on_hand_qty,
    -- BUG: includes EXPIRED reservations in reserved_qty instead of only ACTIVE
    COALESCE(
        (
            SELECT SUM(r.qty)
            FROM reservations r
            WHERE r.sku = s.sku
              AND r.status IN ('ACTIVE', 'EXPIRED')
        ),
        0
    ) AS reserved_qty,
    s.on_hand_qty - COALESCE(
        (
            SELECT SUM(r.qty)
            FROM reservations r
            WHERE r.sku = s.sku
              AND r.status IN ('ACTIVE', 'EXPIRED')
        ),
        0
    ) AS available_qty
FROM skus s;
""",
    "sql/queries.sql": """-- Named SQL queries for stockd

-- name: get_sku_availability
SELECT sku, name, warehouse_zone, on_hand_qty, reserved_qty, available_qty
FROM v_sku_availability
WHERE sku = :sku;

-- name: list_low_stock_skus
SELECT s.sku, s.name, v.available_qty, s.reorder_point
FROM skus s
JOIN v_sku_availability v ON v.sku = s.sku
WHERE v.available_qty <= s.reorder_point
ORDER BY v.available_qty ASC, s.sku ASC;

-- name: list_active_reservations
-- BUG: does not filter out reservations with expires_at_ms <= :now_ms
SELECT id, sku, order_ref, qty, status, created_at_ms, expires_at_ms
FROM reservations
WHERE status = 'ACTIVE'
ORDER BY created_at_ms ASC, id ASC;

-- name: sku_ledger_net
-- BUG: ignores ADJUSTMENT entries when computing ledger net quantity
SELECT COALESCE(SUM(delta_qty), 0) AS net_qty
FROM ledger_entries
WHERE sku = :sku
  AND entry_type IN ('INBOUND', 'OUTBOUND');

-- name: list_all_skus
SELECT sku, name, warehouse_zone, on_hand_qty, reorder_point, updated_at_ms
FROM skus
ORDER BY sku ASC;
""",
    "src/__init__.py": """""",
    "src/stockd/__init__.py": """\"\"\"Warehouse inventory reservation, ledger, and reconciliation package.\"\"\"
from src.stockd.db import load_named_queries, open_database
from src.stockd.ledger import commit_reservation, record_adjustment, record_inbound
from src.stockd.models import (
    Discrepancy,
    LedgerEntry,
    ReconcileReport,
    Reservation,
    SkuAvailability,
    SkuRecord,
    StockError,
)
from src.stockd.reconcile import reconcile_warehouse
from src.stockd.reservations import (
    expire_stale,
    list_active_reservations,
    release_reservation,
    reserve_stock,
)
from src.stockd.service import InventoryService

__all__ = [
    "Discrepancy",
    "InventoryService",
    "LedgerEntry",
    "ReconcileReport",
    "Reservation",
    "SkuAvailability",
    "SkuRecord",
    "StockError",
    "commit_reservation",
    "expire_stale",
    "list_active_reservations",
    "load_named_queries",
    "open_database",
    "reconcile_warehouse",
    "record_adjustment",
    "record_inbound",
    "release_reservation",
    "reserve_stock",
]
""",
    "src/stockd/models.py": """\"\"\"Domain value objects and exception types for stockd.\"\"\"
from __future__ import annotations

from dataclasses import dataclass


class StockError(Exception):
    \"\"\"Typed domain error carrying a stable machine-readable error code.\"\"\"

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


@dataclass(frozen=True)
class SkuRecord:
    sku: str
    name: str
    warehouse_zone: str
    on_hand_qty: int
    reorder_point: int
    updated_at_ms: int


@dataclass(frozen=True)
class SkuAvailability:
    sku: str
    name: str
    warehouse_zone: str
    on_hand_qty: int
    reserved_qty: int
    available_qty: int


@dataclass(frozen=True)
class Reservation:
    id: str
    sku: str
    order_ref: str
    qty: int
    status: str
    created_at_ms: int
    expires_at_ms: int


@dataclass(frozen=True)
class LedgerEntry:
    id: int
    sku: str
    entry_type: str
    delta_qty: int
    reference_id: str
    idempotency_key: str | None
    created_at_ms: int


@dataclass(frozen=True)
class Discrepancy:
    sku: str
    code: str
    expected_qty: int
    actual_qty: int
    detail: str


@dataclass(frozen=True)
class ReconcileReport:
    checked_skus: int
    discrepancies: tuple[Discrepancy, ...]

    @property
    def ok(self) -> bool:
        return len(self.discrepancies) == 0
""",
    "src/stockd/db.py": """\"\"\"SQLite connection bootstrap, migration runner, and named SQL query loader.\"\"\"
from __future__ import annotations

import re
import sqlite3
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[2]
MIGRATIONS_DIR = PROJECT_ROOT / "migrations"
QUERIES_FILE = PROJECT_ROOT / "sql" / "queries.sql"


def load_named_queries(sql_path: Path | None = None) -> dict[str, str]:
    \"\"\"Parse `-- name: <query_name>` blocks from sql/queries.sql.\"\"\"
    path = sql_path or QUERIES_FILE
    queries: dict[str, str] = {}
    current_name: str | None = None
    buffer: list[str] = []

    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.match(r"^--\\s*name:\\s*([a-zA-Z0-9_]+)\\s*$", line.strip())
        if match:
            if current_name is not None:
                queries[current_name] = "\\n".join(buffer).strip()
            current_name = match.group(1)
            buffer = []
        elif current_name is not None:
            if not line.strip().startswith("--"):
                buffer.append(line)

    if current_name is not None:
        queries[current_name] = "\\n".join(buffer).strip()
    return queries


def apply_migrations(conn: sqlite3.Connection, migrations_dir: Path | None = None) -> list[str]:
    \"\"\"Execute all *.sql migration scripts in lexical order.\"\"\"
    mdir = migrations_dir or MIGRATIONS_DIR
    applied: list[str] = []
    for sql_file in sorted(mdir.glob("*.sql")):
        conn.executescript(sql_file.read_text(encoding="utf-8"))
        applied.append(sql_file.name)
    return applied


def open_database(
    db_path: str | Path = ":memory:",
    migrations_dir: Path | None = None,
) -> sqlite3.Connection:
    \"\"\"Open a SQLite connection with foreign keys enabled and migrations applied.\"\"\"
    conn = sqlite3.connect(str(db_path))
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA foreign_keys = ON;")
    apply_migrations(conn, migrations_dir=migrations_dir)
    return conn
""",
    "src/stockd/reservations.py": """\"\"\"Reservation lifecycle: reserve, expire stale holds, release, and list active holds.\"\"\"
from __future__ import annotations

import sqlite3

from src.stockd.db import load_named_queries
from src.stockd.models import Reservation, StockError


def _row_to_reservation(row: sqlite3.Row) -> Reservation:
    return Reservation(
        id=str(row["id"]),
        sku=str(row["sku"]),
        order_ref=str(row["order_ref"]),
        qty=int(row["qty"]),
        status=str(row["status"]),
        created_at_ms=int(row["created_at_ms"]),
        expires_at_ms=int(row["expires_at_ms"]),
    )


def expire_stale(conn: sqlite3.Connection, now_ms: int) -> int:
    \"\"\"Transition active reservations past their expiry timestamp to EXPIRED.\"\"\"
    # BUG: uses strict `<` instead of `<=`, missing exact boundary now_ms == expires_at_ms
    cur = conn.execute(
        \"\"\"
        UPDATE reservations
        SET status = 'EXPIRED'
        WHERE status = 'ACTIVE'
          AND expires_at_ms < ?
        \"\"\",
        (now_ms,),
    )
    conn.commit()
    return int(cur.rowcount)


def reserve_stock(
    conn: sqlite3.Connection,
    reservation_id: str,
    sku: str,
    order_ref: str,
    qty: int,
    now_ms: int,
    ttl_ms: int,
) -> Reservation:
    \"\"\"Reserve stock for an order if sufficient available inventory exists.\"\"\"
    if ttl_ms <= 0:
        raise StockError("ERR_INVALID_TTL", f"ttl_ms must be positive, got {ttl_ms}")
    if qty < 0:
        raise StockError("ERR_INVALID_QTY", f"qty must be positive, got {qty}")

    expire_stale(conn, now_ms)

    row = conn.execute(
        "SELECT sku, on_hand_qty FROM skus WHERE sku = ?",
        (sku,),
    ).fetchone()
    if row is None:
        raise StockError("ERR_SKU_NOT_FOUND", f"SKU '{sku}' does not exist")

    # BUG: checks raw on_hand_qty instead of available_qty (on_hand - active unexpired reserved)
    on_hand_qty = int(row["on_hand_qty"])
    if on_hand_qty < qty:
        raise StockError(
            "ERR_INSUFFICIENT_STOCK",
            f"SKU '{sku}' has {on_hand_qty} on hand, requested {qty}",
        )

    expires_at_ms = now_ms + ttl_ms
    try:
        conn.execute(
            \"\"\"
            INSERT INTO reservations (id, sku, order_ref, qty, status, created_at_ms, expires_at_ms)
            VALUES (?, ?, ?, ?, 'ACTIVE', ?, ?)
            \"\"\",
            (reservation_id, sku, order_ref, qty, now_ms, expires_at_ms),
        )
        conn.commit()
    except sqlite3.IntegrityError as exc:
        conn.rollback()
        raise StockError("ERR_RESERVATION_CONFLICT", str(exc)) from exc

    return Reservation(
        id=reservation_id,
        sku=sku,
        order_ref=order_ref,
        qty=qty,
        status="ACTIVE",
        created_at_ms=now_ms,
        expires_at_ms=expires_at_ms,
    )


def release_reservation(conn: sqlite3.Connection, reservation_id: str) -> Reservation:
    \"\"\"Release an ACTIVE reservation back to the available pool.\"\"\"
    row = conn.execute(
        "SELECT id, sku, order_ref, qty, status, created_at_ms, expires_at_ms FROM reservations WHERE id = ?",
        (reservation_id,),
    ).fetchone()
    if row is None:
        raise StockError("ERR_RESERVATION_NOT_FOUND", f"Reservation '{reservation_id}' not found")
    if row["status"] != "ACTIVE":
        raise StockError(
            "ERR_INVALID_STATE",
            f"Cannot release reservation '{reservation_id}' in state {row['status']}",
        )
    conn.execute("UPDATE reservations SET status = 'RELEASED' WHERE id = ?", (reservation_id,))
    conn.commit()
    updated = conn.execute(
        "SELECT id, sku, order_ref, qty, status, created_at_ms, expires_at_ms FROM reservations WHERE id = ?",
        (reservation_id,),
    ).fetchone()
    return _row_to_reservation(updated)


def list_active_reservations(conn: sqlite3.Connection, now_ms: int) -> list[Reservation]:
    \"\"\"Return active unexpired reservations ordered by creation time and id.\"\"\"
    queries = load_named_queries()
    rows = conn.execute(queries["list_active_reservations"], {"now_ms": now_ms}).fetchall()
    return [_row_to_reservation(r) for r in rows]
""",
    "src/stockd/ledger.py": """\"\"\"Stock ledger mutations: inbound receiving, cycle adjustments, and reservation commits.\"\"\"
from __future__ import annotations

import sqlite3

from src.stockd.models import LedgerEntry, StockError


def _row_to_entry(row: sqlite3.Row) -> LedgerEntry:
    return LedgerEntry(
        id=int(row["id"]),
        sku=str(row["sku"]),
        entry_type=str(row["entry_type"]),
        delta_qty=int(row["delta_qty"]),
        reference_id=str(row["reference_id"]),
        idempotency_key=row["idempotency_key"],
        created_at_ms=int(row["created_at_ms"]),
    )


def record_inbound(
    conn: sqlite3.Connection,
    sku: str,
    qty: int,
    reference_id: str,
    now_ms: int,
    idempotency_key: str | None = None,
) -> LedgerEntry:
    \"\"\"Receive positive inbound inventory into a SKU and append an INBOUND ledger entry.\"\"\"
    if qty <= 0:
        raise StockError("ERR_INVALID_QTY", f"inbound qty must be positive, got {qty}")
    sku_row = conn.execute("SELECT sku FROM skus WHERE sku = ?", (sku,)).fetchone()
    if sku_row is None:
        raise StockError("ERR_SKU_NOT_FOUND", f"SKU '{sku}' does not exist")

    if idempotency_key:
        existing = conn.execute(
            "SELECT * FROM ledger_entries WHERE idempotency_key = ?",
            (idempotency_key,),
        ).fetchone()
        if existing is not None:
            if existing["sku"] != sku or existing["reference_id"] != reference_id:
                raise StockError(
                    "ERR_IDEMPOTENCY_CONFLICT",
                    f"Key '{idempotency_key}' already bound to {existing['reference_id']}",
                )
            return _row_to_entry(existing)

    cur = conn.execute(
        \"\"\"
        INSERT INTO ledger_entries (sku, entry_type, delta_qty, reference_id, idempotency_key, created_at_ms)
        VALUES (?, 'INBOUND', ?, ?, ?, ?)
        \"\"\",
        (sku, qty, reference_id, idempotency_key, now_ms),
    )
    conn.execute(
        "UPDATE skus SET on_hand_qty = on_hand_qty + ?, updated_at_ms = ? WHERE sku = ?",
        (qty, now_ms, sku),
    )
    conn.commit()
    row = conn.execute("SELECT * FROM ledger_entries WHERE id = ?", (cur.lastrowid,)).fetchone()
    return _row_to_entry(row)


def record_adjustment(
    conn: sqlite3.Connection,
    sku: str,
    delta_qty: int,
    reference_id: str,
    now_ms: int,
) -> LedgerEntry:
    \"\"\"Record a signed cycle-count inventory adjustment.\"\"\"
    if delta_qty == 0:
        raise StockError("ERR_INVALID_QTY", "adjustment delta_qty must be non-zero")
    sku_row = conn.execute("SELECT on_hand_qty FROM skus WHERE sku = ?", (sku,)).fetchone()
    if sku_row is None:
        raise StockError("ERR_SKU_NOT_FOUND", f"SKU '{sku}' does not exist")
    new_on_hand = int(sku_row["on_hand_qty"]) + delta_qty
    if new_on_hand < 0:
        raise StockError("ERR_INSUFFICIENT_STOCK", f"adjustment would make '{sku}' negative")

    cur = conn.execute(
        \"\"\"
        INSERT INTO ledger_entries (sku, entry_type, delta_qty, reference_id, idempotency_key, created_at_ms)
        VALUES (?, 'ADJUSTMENT', ?, ?, NULL, ?)
        \"\"\",
        (sku, delta_qty, reference_id, now_ms),
    )
    conn.execute(
        "UPDATE skus SET on_hand_qty = ?, updated_at_ms = ? WHERE sku = ?",
        (new_on_hand, now_ms, sku),
    )
    conn.commit()
    row = conn.execute("SELECT * FROM ledger_entries WHERE id = ?", (cur.lastrowid,)).fetchone()
    return _row_to_entry(row)


def commit_reservation(
    conn: sqlite3.Connection,
    reservation_id: str,
    now_ms: int,
    idempotency_key: str | None = None,
) -> LedgerEntry:
    \"\"\"Fulfill an active reservation into an OUTBOUND ledger deduction.\"\"\"
    row = conn.execute(
        "SELECT id, sku, order_ref, qty, status, created_at_ms, expires_at_ms FROM reservations WHERE id = ?",
        (reservation_id,),
    ).fetchone()
    if row is None:
        raise StockError("ERR_RESERVATION_NOT_FOUND", f"Reservation '{reservation_id}' not found")

    # BUG: skips idempotency replay/conflict check, skips non-ACTIVE state check,
    # and skips expiry check (now_ms >= expires_at_ms).
    sku = str(row["sku"])
    qty = int(row["qty"])
    cur = conn.execute(
        \"\"\"
        INSERT INTO ledger_entries (sku, entry_type, delta_qty, reference_id, idempotency_key, created_at_ms)
        VALUES (?, 'OUTBOUND', ?, ?, NULL, ?)
        \"\"\",
        (sku, -qty, reservation_id, now_ms),
    )
    conn.execute("UPDATE reservations SET status = 'COMMITTED' WHERE id = ?", (reservation_id,))
    conn.execute(
        "UPDATE skus SET on_hand_qty = on_hand_qty - ?, updated_at_ms = ? WHERE sku = ?",
        (qty, now_ms, sku),
    )
    conn.commit()
    entry_row = conn.execute("SELECT * FROM ledger_entries WHERE id = ?", (cur.lastrowid,)).fetchone()
    return _row_to_entry(entry_row)
""",
    "src/stockd/reconcile.py": """\"\"\"Warehouse cycle-count and ledger reconciliation engine.\"\"\"
from __future__ import annotations

import sqlite3

from src.stockd.db import load_named_queries
from src.stockd.models import Discrepancy, ReconcileReport


def reconcile_warehouse(
    conn: sqlite3.Connection,
    physical_counts: dict[str, int],
) -> ReconcileReport:
    \"\"\"Compare physical shelf counts against skus.on_hand_qty and ledger net totals.\"\"\"
    queries = load_named_queries()
    sku_rows = conn.execute(queries["list_all_skus"]).fetchall()
    known_skus: dict[str, int] = {str(r["sku"]): int(r["on_hand_qty"]) for r in sku_rows}

    discrepancies: list[Discrepancy] = []

    for sku, on_hand in known_skus.items():
        ledger_row = conn.execute(queries["sku_ledger_net"], {"sku": sku}).fetchone()
        ledger_net = int(ledger_row["net_qty"]) if ledger_row is not None else 0
        if on_hand != ledger_net:
            discrepancies.append(
                Discrepancy(
                    sku=sku,
                    code="ERR_LEDGER_DRIFT",
                    expected_qty=ledger_net,
                    actual_qty=on_hand,
                    detail=f"on_hand={on_hand} != ledger_net={ledger_net}",
                )
            )
        if sku in physical_counts:
            counted = int(physical_counts[sku])
            if counted != on_hand:
                discrepancies.append(
                    Discrepancy(
                        sku=sku,
                        code="ERR_COUNT_MISMATCH",
                        expected_qty=on_hand,
                        actual_qty=counted,
                        detail=f"counted={counted} != on_hand={on_hand}",
                    )
                )

    # BUG: omits ERR_UNKNOWN_SKU for physical_counts keys absent from known_skus,
    # and sorts by abs(delta) instead of deterministic (sku, code).
    discrepancies.sort(key=lambda d: abs(d.actual_qty - d.expected_qty), reverse=True)
    return ReconcileReport(checked_skus=len(known_skus), discrepancies=tuple(discrepancies))
""",
    "src/stockd/service.py": """\"\"\"High-level InventoryService facade combining SQL views, reservations, ledger, and reconciliation.\"\"\"
from __future__ import annotations

import sqlite3
from pathlib import Path

from src.stockd.db import load_named_queries, open_database
from src.stockd.ledger import commit_reservation, record_adjustment, record_inbound
from src.stockd.models import LedgerEntry, ReconcileReport, Reservation, SkuAvailability, StockError
from src.stockd.reconcile import reconcile_warehouse
from src.stockd.reservations import (
    expire_stale,
    list_active_reservations,
    release_reservation,
    reserve_stock,
)


class InventoryService:
    \"\"\"Facade over a SQLite inventory database.\"\"\"

    def __init__(self, db_path: str | Path = ":memory:") -> None:
        self.conn: sqlite3.Connection = open_database(db_path)
        self._queries = load_named_queries()

    def close(self) -> None:
        self.conn.close()

    def register_sku(
        self,
        sku: str,
        name: str,
        warehouse_zone: str = "A1",
        reorder_point: int = 10,
        now_ms: int = 0,
    ) -> None:
        self.conn.execute(
            \"\"\"
            INSERT INTO skus (sku, name, warehouse_zone, on_hand_qty, reorder_point, updated_at_ms)
            VALUES (?, ?, ?, 0, ?, ?)
            \"\"\",
            (sku, name, warehouse_zone, reorder_point, now_ms),
        )
        self.conn.commit()

    def receive(
        self,
        sku: str,
        qty: int,
        reference_id: str,
        now_ms: int,
        idempotency_key: str | None = None,
    ) -> LedgerEntry:
        return record_inbound(self.conn, sku, qty, reference_id, now_ms, idempotency_key)

    def adjust(self, sku: str, delta_qty: int, reference_id: str, now_ms: int) -> LedgerEntry:
        return record_adjustment(self.conn, sku, delta_qty, reference_id, now_ms)

    def availability(self, sku: str, now_ms: int | None = None) -> SkuAvailability:
        if now_ms is not None:
            expire_stale(self.conn, now_ms)
        row = self.conn.execute(self._queries["get_sku_availability"], {"sku": sku}).fetchone()
        if row is None:
            raise StockError("ERR_SKU_NOT_FOUND", f"SKU '{sku}' does not exist")
        return SkuAvailability(
            sku=str(row["sku"]),
            name=str(row["name"]),
            warehouse_zone=str(row["warehouse_zone"]),
            on_hand_qty=int(row["on_hand_qty"]),
            reserved_qty=int(row["reserved_qty"]),
            available_qty=int(row["available_qty"]),
        )

    def low_stock_skus(self, now_ms: int | None = None) -> list[tuple[str, int, int]]:
        if now_ms is not None:
            expire_stale(self.conn, now_ms)
        rows = self.conn.execute(self._queries["list_low_stock_skus"]).fetchall()
        return [(str(r["sku"]), int(r["available_qty"]), int(r["reorder_point"])) for r in rows]

    def reserve(
        self,
        reservation_id: str,
        sku: str,
        order_ref: str,
        qty: int,
        now_ms: int,
        ttl_ms: int,
    ) -> Reservation:
        return reserve_stock(self.conn, reservation_id, sku, order_ref, qty, now_ms, ttl_ms)

    def release(self, reservation_id: str) -> Reservation:
        return release_reservation(self.conn, reservation_id)

    def commit(
        self,
        reservation_id: str,
        now_ms: int,
        idempotency_key: str | None = None,
    ) -> LedgerEntry:
        return commit_reservation(self.conn, reservation_id, now_ms, idempotency_key)

    def active_reservations(self, now_ms: int) -> list[Reservation]:
        return list_active_reservations(self.conn, now_ms)

    def reconcile(self, physical_counts: dict[str, int]) -> ReconcileReport:
        return reconcile_warehouse(self.conn, physical_counts)
""",
    "tests/__init__.py": """""",
    "tests/test_stockd.py": """\"\"\"Baseline test suite for stockd inventory reservation and ledger service.\"\"\"
from __future__ import annotations

import sqlite3
import unittest

from src.stockd import InventoryService, StockError


class StockdBaselineTests(unittest.TestCase):
    def setUp(self) -> None:
        self.svc = InventoryService(":memory:")
        self.svc.register_sku("WIDGET-1", "Precision Widget", warehouse_zone="A1", reorder_point=5)
        self.svc.register_sku("BOLT-9", "Titanium Bolt Pack", warehouse_zone="B2", reorder_point=10)
        self.svc.receive("WIDGET-1", 50, "PO-100", now_ms=1_000)
        self.svc.receive("BOLT-9", 20, "PO-101", now_ms=1_000)

    def tearDown(self) -> None:
        self.svc.close()

    def test_01_inbound_updates_on_hand_and_audit_trigger(self) -> None:
        avail = self.svc.availability("WIDGET-1")
        self.assertEqual(avail.on_hand_qty, 50)
        self.assertEqual(avail.available_qty, 50)
        audit_cnt = self.svc.conn.execute("SELECT COUNT(*) FROM stock_audit_log").fetchone()[0]
        self.assertEqual(audit_cnt, 2)

    def test_02_inbound_idempotency_returns_original_entry(self) -> None:
        e1 = self.svc.receive("WIDGET-1", 10, "PO-200", now_ms=2_000, idempotency_key="in-200")
        e2 = self.svc.receive("WIDGET-1", 10, "PO-200", now_ms=2_500, idempotency_key="in-200")
        self.assertEqual(e1.id, e2.id)
        self.assertEqual(self.svc.availability("WIDGET-1").on_hand_qty, 60)

    def test_03_release_reservation_restores_availability(self) -> None:
        self.svc.reserve("RES-1", "WIDGET-1", "ORD-1", qty=15, now_ms=2_000, ttl_ms=5_000)
        self.assertEqual(self.svc.availability("WIDGET-1").available_qty, 35)
        rel = self.svc.release("RES-1")
        self.assertEqual(rel.status, "RELEASED")
        self.assertEqual(self.svc.availability("WIDGET-1").available_qty, 50)

    def test_04_reserve_prevents_overselling_across_active_holds(self) -> None:
        self.svc.reserve("RES-A", "BOLT-9", "ORD-A", qty=14, now_ms=2_000, ttl_ms=10_000)
        with self.assertRaises(StockError) as ctx:
            self.svc.reserve("RES-B", "BOLT-9", "ORD-B", qty=7, now_ms=2_100, ttl_ms=10_000)
        self.assertEqual(ctx.exception.code, "ERR_INSUFFICIENT_STOCK")

    def test_05_expired_reservations_do_not_reduce_availability_view(self) -> None:
        self.svc.reserve("RES-EXP", "BOLT-9", "ORD-E", qty=12, now_ms=2_000, ttl_ms=3_000)
        avail = self.svc.availability("BOLT-9", now_ms=5_000)
        self.assertEqual(avail.reserved_qty, 0)
        self.assertEqual(avail.available_qty, 20)

    def test_06_list_active_reservations_filters_expired_boundary(self) -> None:
        self.svc.reserve("RES-1", "WIDGET-1", "ORD-1", qty=5, now_ms=1_000, ttl_ms=2_000)
        self.svc.reserve("RES-2", "WIDGET-1", "ORD-2", qty=5, now_ms=1_500, ttl_ms=4_000)
        active = self.svc.active_reservations(now_ms=3_000)
        self.assertEqual([r.id for r in active], ["RES-2"])

    def test_07_zero_qty_reservation_rejected_in_service_and_db(self) -> None:
        with self.assertRaises(StockError) as ctx:
            self.svc.reserve("RES-ZERO", "WIDGET-1", "ORD-Z", qty=0, now_ms=2_000, ttl_ms=5_000)
        self.assertEqual(ctx.exception.code, "ERR_INVALID_QTY")
        with self.assertRaises(sqlite3.IntegrityError):
            self.svc.conn.execute(
                \"\"\"
                INSERT INTO reservations (id, sku, order_ref, qty, status, created_at_ms, expires_at_ms)
                VALUES ('RAW-Z', 'WIDGET-1', 'ORD-Z', 0, 'ACTIVE', 1000, 2000)
                \"\"\"
            )

    def test_08_commit_reservation_deducts_stock_and_is_idempotent(self) -> None:
        self.svc.reserve("RES-C1", "WIDGET-1", "ORD-C1", qty=10, now_ms=2_000, ttl_ms=5_000)
        e1 = self.svc.commit("RES-C1", now_ms=3_000, idempotency_key="commit-c1")
        e2 = self.svc.commit("RES-C1", now_ms=3_500, idempotency_key="commit-c1")
        self.assertEqual(e1.id, e2.id)
        self.assertEqual(e1.delta_qty, -10)
        self.assertEqual(self.svc.availability("WIDGET-1").on_hand_qty, 40)

    def test_09_commit_rejects_expired_and_released_reservations(self) -> None:
        self.svc.reserve("RES-EXP2", "WIDGET-1", "ORD-E2", qty=4, now_ms=2_000, ttl_ms=1_000)
        with self.assertRaises(StockError) as ctx:
            self.svc.commit("RES-EXP2", now_ms=3_000, idempotency_key="k-exp")
        self.assertEqual(ctx.exception.code, "ERR_RESERVATION_EXPIRED")

        self.svc.reserve("RES-REL", "WIDGET-1", "ORD-R", qty=4, now_ms=2_000, ttl_ms=5_000)
        self.svc.release("RES-REL")
        with self.assertRaises(StockError) as ctx2:
            self.svc.commit("RES-REL", now_ms=3_000, idempotency_key="k-rel")
        self.assertEqual(ctx2.exception.code, "ERR_INVALID_STATE")

    def test_10_adjustment_included_in_ledger_net_reconciliation(self) -> None:
        self.svc.adjust("WIDGET-1", -3, "CYCLE-1", now_ms=4_000)
        report = self.svc.reconcile({"WIDGET-1": 47, "BOLT-9": 20})
        self.assertTrue(report.ok, f"Unexpected discrepancies: {report.discrepancies}")

    def test_11_reconcile_reports_unknown_sku_and_deterministic_order(self) -> None:
        report = self.svc.reconcile({"WIDGET-1": 48, "BOLT-9": 25, "GHOST-0": 3})
        self.assertFalse(report.ok)
        self.assertEqual(
            [(d.sku, d.code) for d in report.discrepancies],
            [
                ("BOLT-9", "ERR_COUNT_MISMATCH"),
                ("GHOST-0", "ERR_UNKNOWN_SKU"),
                ("WIDGET-1", "ERR_COUNT_MISMATCH"),
            ],
        )

    def test_12_low_stock_skus_uses_available_qty(self) -> None:
        self.svc.reserve("RES-LOW", "BOLT-9", "ORD-L", qty=11, now_ms=2_000, ttl_ms=5_000)
        low = self.svc.low_stock_skus(now_ms=2_500)
        self.assertEqual(low, [("BOLT-9", 9, 10)])


if __name__ == "__main__":
    unittest.main()
""",
}


def _write_files(workspace: Path, mapping: dict[str, str]) -> None:
    for rel, content in mapping.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")


def _git_commit(workspace: Path, message: str, author: str, email: str, iso_date: str) -> None:
    env = dict(os.environ)
    env["GIT_AUTHOR_NAME"] = author
    env["GIT_AUTHOR_EMAIL"] = email
    env["GIT_COMMITTER_NAME"] = author
    env["GIT_COMMITTER_EMAIL"] = email
    env["GIT_AUTHOR_DATE"] = iso_date
    env["GIT_COMMITTER_DATE"] = iso_date
    subprocess.run(["git", "add", "."], cwd=workspace, check=True, env=env)
    subprocess.run(["git", "commit", "-q", "-m", message], cwd=workspace, check=True, env=env)


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)

    # Commit 1: initial schema & models
    c1 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            ".gitignore",
            "pyproject.toml",
            "README.md",
            "migrations/001_schema.sql",
            "src/__init__.py",
            "src/stockd/models.py",
            "src/stockd/db.py",
        )
    }
    _write_files(workspace, c1)
    _git_commit(
        workspace,
        "feat(stockd): scaffold SQLite schema, domain models, and migration loader",
        "Elena Vance",
        "elena@stockd.local",
        "2026-09-02T10:15:00Z",
    )

    # Commit 2: views, queries, reservations, ledger
    c2 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            "migrations/002_views_and_triggers.sql",
            "sql/queries.sql",
            "src/stockd/reservations.py",
            "src/stockd/ledger.py",
        )
    }
    _write_files(workspace, c2)
    _git_commit(
        workspace,
        "feat(stockd): add availability view, reservation manager, and fulfillment ledger",
        "Marcus Chen",
        "marcus@stockd.local",
        "2026-09-05T14:30:00Z",
    )

    # Commit 3: reconciliation and service facade
    c3 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            "src/stockd/reconcile.py",
            "src/stockd/service.py",
            "src/stockd/__init__.py",
        )
    }
    _write_files(workspace, c3)
    _git_commit(
        workspace,
        "feat(stockd): wire cycle-count reconciliation and InventoryService facade",
        "Elena Vance",
        "elena@stockd.local",
        "2026-09-08T09:45:00Z",
    )

    # Commit 4: baseline regression tests exposing defects
    c4 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in ("tests/__init__.py", "tests/test_stockd.py")
    }
    _write_files(workspace, c4)
    _git_commit(
        workspace,
        "test(stockd): add regression suite for reservation, ledger idempotency, and SQL views",
        "Priya Nair",
        "priya@stockd.local",
        "2026-09-12T16:20:00Z",
    )


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
