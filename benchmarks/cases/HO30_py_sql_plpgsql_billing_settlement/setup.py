#!/usr/bin/env python3
"""Setup script for HO30_py_sql_plpgsql_billing_settlement."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """__pycache__/
*.pyc
.ruff_cache/
""",
    "pyproject.toml": """[tool.ruff]
line-length = 100
target-version = "py312"

[tool.ruff.lint]
select = ["E", "F", "I", "W"]
""",
    "README.md": """# settlepay

Polyglot Python 3 + SQL multi-tenant billing settlement engine.
""",
    "migrations/001_schema.sql": """CREATE TABLE IF NOT EXISTS invoices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id TEXT NOT NULL,
    amount_cents INTEGER NOT NULL CHECK (amount_cents >= 0),
    status TEXT NOT NULL CHECK (status IN ('open', 'paid', 'void')),
    due_at TEXT NOT NULL,
    settlement_id INTEGER
);

CREATE TABLE IF NOT EXISTS credits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id TEXT NOT NULL,
    amount_cents INTEGER NOT NULL CHECK (amount_cents >= 0),
    redeemed_cents INTEGER NOT NULL DEFAULT 0 CHECK (redeemed_cents >= 0),
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settlements (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    gross_cents INTEGER NOT NULL,
    credit_applied_cents INTEGER NOT NULL,
    fee_cents INTEGER NOT NULL,
    net_payout_cents INTEGER NOT NULL,
    invoice_count INTEGER NOT NULL,
    settled_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    payload TEXT NOT NULL,
    created_at TEXT NOT NULL
);
""",
    "migrations/002_settlement_fn.sql": """-- PostgreSQL PL/pgSQL settlement procedure with nested dollar-quoted dynamic SQL.
CREATE OR REPLACE FUNCTION apply_settlement(
    p_tenant_id TEXT,
    p_as_of TIMESTAMPTZ,
    p_fee_bps INTEGER,
    p_refunds BIGINT DEFAULT 0
) RETURNS BIGINT
LANGUAGE plpgsql
AS $body$
DECLARE
    v_gross BIGINT := 0;
    v_credit_applied BIGINT := 0;
    v_fee BIGINT := 0;
    v_refunds BIGINT := COALESCE(p_refunds, 0);
    v_net BIGINT := 0;
    v_settlement_id BIGINT;
BEGIN
    SELECT COALESCE(SUM(amount_cents), 0)
      INTO v_gross
      FROM invoices
     WHERE tenant_id = p_tenant_id
       AND due_at <= p_as_of;

    -- BUG: divides by 100 instead of 10000 and lacks half-up rounding
    v_fee := (v_gross * p_fee_bps) / 100;

    -- BUG: subtracts refunds instead of adding them back
    v_net := v_gross - v_credit_applied - v_fee - v_refunds;

    INSERT INTO settlements (
        tenant_id, idempotency_key, gross_cents, credit_applied_cents,
        fee_cents, net_payout_cents, invoice_count, settled_at
    ) VALUES (
        p_tenant_id, p_tenant_id || ':' || p_as_of::TEXT, v_gross, v_credit_applied,
        v_fee, v_net, 0, p_as_of
    ) RETURNING id INTO v_settlement_id;

    -- BUG: wrong event tag inside nested dollar-quoted SQL literal
    EXECUTE $$INSERT INTO audit_log (tenant_id, event_type, payload, created_at)
              VALUES ($1, 'settlement_draft', $2, $3)$$
      USING p_tenant_id, v_settlement_id::TEXT, p_as_of;

    RETURN v_settlement_id;
END;
$body$;
""",
    "sql/queries.sql": """-- name: unsettled_invoices
SELECT id, tenant_id, amount_cents, status, due_at
FROM invoices
WHERE tenant_id = :tenant_id
  AND due_at < :as_of
ORDER BY due_at ASC, id ASC;

-- name: tenant_credit_balance
SELECT COALESCE(SUM(amount_cents), 0) AS available_cents
FROM credits
WHERE tenant_id = :tenant_id
  AND expires_at >= :as_of;

-- name: settlement_summary
SELECT
    COUNT(*) AS settlement_count,
    COALESCE(SUM(gross_cents), 0) AS total_gross_cents,
    COALESCE(SUM(credit_applied_cents), 0) AS total_credit_applied_cents,
    COALESCE(SUM(fee_cents), 0) AS total_fee_cents,
    COALESCE(SUM(net_payout_cents), 0) AS total_net_payout_cents,
    COALESCE(SUM(invoice_count), 0) AS settled_invoice_count
FROM settlements
WHERE settled_at >= :window_start
  AND settled_at < :window_end;

-- name: fetch_settlement_by_key
SELECT
    id,
    tenant_id,
    idempotency_key,
    gross_cents,
    credit_applied_cents,
    fee_cents,
    net_payout_cents,
    invoice_count,
    settled_at
FROM settlements
WHERE idempotency_key = :idempotency_key;
""",
    "src/__init__.py": """from src.ledger import compute_fee_cents, get_available_credit, get_unsettled_invoices
from src.reconcile import ReconciliationReport, reconcile_period
from src.settlement import SettlementResult, settle_tenant
from src.sql_loader import load_queries

__all__ = [
    "ReconciliationReport",
    "SettlementResult",
    "compute_fee_cents",
    "get_available_credit",
    "get_unsettled_invoices",
    "load_queries",
    "reconcile_period",
    "settle_tenant",
]
""",
    "src/sql_loader.py": """from __future__ import annotations

from pathlib import Path

DEFAULT_QUERIES_PATH = Path(__file__).resolve().parent.parent / "sql" / "queries.sql"


def load_queries(path: Path | None = None) -> dict[str, str]:
    target = path or DEFAULT_QUERIES_PATH
    queries: dict[str, str] = {}
    current_name: str | None = None
    buffer: list[str] = []

    for raw_line in target.read_text(encoding="utf-8").splitlines():
        if raw_line.startswith("-- name:"):
            if current_name is not None:
                queries[current_name] = "\\n".join(buffer).strip()
            current_name = raw_line.split(":", 1)[1].strip()
            buffer = []
        elif current_name is not None:
            buffer.append(raw_line)

    if current_name is not None:
        queries[current_name] = "\\n".join(buffer).strip()

    return queries
""",
    "src/ledger.py": """from __future__ import annotations

import sqlite3
from typing import Any

from src.sql_loader import load_queries


def compute_fee_cents(amount_cents: int, fee_bps: int) -> int:
    if amount_cents < 0:
        raise ValueError("amount_cents must be non-negative")
    if fee_bps < 0 or fee_bps > 10000:
        raise ValueError("fee_bps must be between 0 and 10000")
    # BUG: divides by 100 using float instead of half-up bps math
    return int(amount_cents * (fee_bps / 100.0))


def get_unsettled_invoices(
    conn: sqlite3.Connection,
    tenant_id: str,
    as_of: str,
) -> list[dict[str, Any]]:
    queries = load_queries()
    cur = conn.execute(
        queries["unsettled_invoices"],
        {"tenant_id": tenant_id, "as_of": as_of},
    )
    cols = [d[0] for d in cur.description]
    return [dict(zip(cols, row, strict=True)) for row in cur.fetchall()]


def get_available_credit(
    conn: sqlite3.Connection,
    tenant_id: str,
    as_of: str,
) -> int:
    queries = load_queries()
    row = conn.execute(
        queries["tenant_credit_balance"],
        {"tenant_id": tenant_id, "as_of": as_of},
    ).fetchone()
    return int(row[0] if row and row[0] is not None else 0)
""",
    "src/settlement.py": """from __future__ import annotations

import sqlite3
from dataclasses import dataclass

from src.ledger import compute_fee_cents, get_available_credit, get_unsettled_invoices
from src.sql_loader import load_queries


@dataclass(frozen=True)
class SettlementResult:
    id: int
    tenant_id: str
    idempotency_key: str
    gross_cents: int
    credit_applied_cents: int
    fee_cents: int
    net_payout_cents: int
    invoice_count: int
    settled_at: str


def _row_to_result(row: tuple[object, ...]) -> SettlementResult:
    return SettlementResult(
        id=int(row[0]),  # type: ignore[arg-type]
        tenant_id=str(row[1]),
        idempotency_key=str(row[2]),
        gross_cents=int(row[3]),  # type: ignore[arg-type]
        credit_applied_cents=int(row[4]),  # type: ignore[arg-type]
        fee_cents=int(row[5]),  # type: ignore[arg-type]
        net_payout_cents=int(row[6]),  # type: ignore[arg-type]
        invoice_count=int(row[7]),  # type: ignore[arg-type]
        settled_at=str(row[8]),
    )


def _consume_credits(
    conn: sqlite3.Connection,
    tenant_id: str,
    as_of: str,
    amount_to_apply: int,
) -> None:
    remaining = amount_to_apply
    rows = conn.execute(
        \"\"\"SELECT id, amount_cents - redeemed_cents AS avail
             FROM credits
            WHERE tenant_id = :tenant_id
              AND expires_at > :as_of
              AND amount_cents > redeemed_cents
            ORDER BY expires_at ASC, id ASC\"\"\",
        {"tenant_id": tenant_id, "as_of": as_of},
    ).fetchall()
    for credit_id, avail in rows:
        if remaining <= 0:
            break
        take = min(int(avail), remaining)
        conn.execute(
            "UPDATE credits SET redeemed_cents = redeemed_cents + :take WHERE id = :id",
            {"take": take, "id": credit_id},
        )
        remaining -= take


def settle_tenant(
    conn: sqlite3.Connection,
    tenant_id: str,
    as_of: str,
    fee_bps: int,
    idempotency_key: str,
) -> SettlementResult:
    queries = load_queries()
    # BUG: missing idempotency check before creating settlement
    invoices = get_unsettled_invoices(conn, tenant_id, as_of)
    gross_cents = sum(int(inv["amount_cents"]) for inv in invoices)
    available_credit = get_available_credit(conn, tenant_id, as_of)
    # BUG: does not clamp credit applied to gross_cents
    credit_applied = available_credit
    fee_cents = compute_fee_cents(gross_cents, fee_bps)
    net_payout_cents = max(0, gross_cents - credit_applied - fee_cents)

    cur = conn.execute(
        \"\"\"INSERT INTO settlements (
                tenant_id, idempotency_key, gross_cents, credit_applied_cents,
                fee_cents, net_payout_cents, invoice_count, settled_at
            ) VALUES (
                :tenant_id, :idempotency_key, :gross_cents, :credit_applied_cents,
                :fee_cents, :net_payout_cents, :invoice_count, :settled_at
            )\"\"\",
        {
            "tenant_id": tenant_id,
            "idempotency_key": idempotency_key,
            "gross_cents": gross_cents,
            "credit_applied_cents": credit_applied,
            "fee_cents": fee_cents,
            "net_payout_cents": net_payout_cents,
            "invoice_count": len(invoices),
            "settled_at": as_of,
        },
    )
    settlement_id = int(cur.lastrowid or 0)
    if credit_applied > 0:
        _consume_credits(conn, tenant_id, as_of, credit_applied)
    for inv in invoices:
        conn.execute(
            "UPDATE invoices SET status = 'paid', settlement_id = :sid WHERE id = :id",
            {"sid": settlement_id, "id": inv["id"]},
        )
    conn.execute(
        \"\"\"INSERT INTO audit_log (tenant_id, event_type, payload, created_at)
            VALUES (:tenant_id, :event_type, :payload, :created_at)\"\"\",
        {
            "tenant_id": tenant_id,
            "event_type": "settlement_posted",
            "payload": f"settlement_id={settlement_id}",
            "created_at": as_of,
        },
    )
    conn.commit()
    row = conn.execute(
        queries["fetch_settlement_by_key"],
        {"idempotency_key": idempotency_key},
    ).fetchone()
    assert row is not None
    return _row_to_result(row)
""",
    "src/reconcile.py": """from __future__ import annotations

import sqlite3
from dataclasses import dataclass

from src.sql_loader import load_queries


@dataclass(frozen=True)
class ReconciliationReport:
    settlement_count: int
    settled_invoice_count: int
    total_gross_cents: int
    total_credit_applied_cents: int
    total_fee_cents: int
    total_net_payout_cents: int
    ledger_net_cents: int
    variance_cents: int


def reconcile_period(
    conn: sqlite3.Connection,
    window_start: str,
    window_end: str,
) -> ReconciliationReport:
    queries = load_queries()
    row = conn.execute(
        queries["settlement_summary"],
        {"window_start": window_start, "window_end": window_end},
    ).fetchone()
    assert row is not None
    settlement_count = int(row[0])
    total_gross = int(row[1])
    total_credit = int(row[2])
    total_fee = int(row[3])
    total_net = int(row[4])
    settled_invoice_count = int(row[5])

    ledger_row = conn.execute(
        \"\"\"SELECT COALESCE(SUM(amount_cents), 0)
             FROM invoices
            WHERE status = 'paid'
              AND settlement_id IN (
                  SELECT id FROM settlements
                   WHERE settled_at >= :window_start
                     AND settled_at <= :window_end
              )\"\"\",
        {"window_start": window_start, "window_end": window_end},
    ).fetchone()
    ledger_gross = int(ledger_row[0] if ledger_row and ledger_row[0] is not None else 0)
    ledger_net = max(0, ledger_gross - total_credit - total_fee)
    # BUG: inverted variance sign
    variance = total_net - ledger_net

    return ReconciliationReport(
        settlement_count=settlement_count,
        settled_invoice_count=settled_invoice_count,
        total_gross_cents=total_gross,
        total_credit_applied_cents=total_credit,
        total_fee_cents=total_fee,
        total_net_payout_cents=total_net,
        ledger_net_cents=ledger_net,
        variance_cents=variance,
    )
""",
    "tests/test_billing.py": """from __future__ import annotations

import sqlite3
import unittest
from pathlib import Path

from src.ledger import compute_fee_cents, get_available_credit, get_unsettled_invoices
from src.reconcile import reconcile_period
from src.settlement import settle_tenant
from src.sql_loader import load_queries

ROOT = Path(__file__).resolve().parent.parent


def _make_conn() -> sqlite3.Connection:
    conn = sqlite3.connect(":memory:")
    schema = (ROOT / "migrations" / "001_schema.sql").read_text(encoding="utf-8")
    conn.executescript(schema)
    return conn


class BillingSettlementTests(unittest.TestCase):
    def test_load_queries_contains_expected_names(self) -> None:
        queries = load_queries()
        self.assertIn("unsettled_invoices", queries)
        self.assertIn("tenant_credit_balance", queries)
        self.assertIn("settlement_summary", queries)
        self.assertIn("fetch_settlement_by_key", queries)

    def test_fee_cents_half_up_bps(self) -> None:
        self.assertEqual(compute_fee_cents(10000, 250), 250)
        self.assertEqual(compute_fee_cents(1000, 255), 26)
        self.assertEqual(compute_fee_cents(1000, 254), 25)
        self.assertEqual(compute_fee_cents(0, 500), 0)

    def test_fee_cents_validation(self) -> None:
        with self.assertRaises(ValueError):
            compute_fee_cents(-1, 100)
        with self.assertRaises(ValueError):
            compute_fee_cents(100, -1)
        with self.assertRaises(ValueError):
            compute_fee_cents(100, 10001)

    def test_unsettled_invoices_filters_open_and_inclusive_due_date(self) -> None:
        conn = _make_conn()
        conn.executemany(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at) VALUES (?, ?, ?, ?)",
            [
                ("t1", 500, "open", "2026-01-01T00:00:00Z"),
                ("t1", 600, "open", "2026-01-10T00:00:00Z"),
                ("t1", 700, "void", "2026-01-05T00:00:00Z"),
                ("t1", 800, "paid", "2026-01-02T00:00:00Z"),
                ("t1", 900, "open", "2026-01-11T00:00:00Z"),
            ],
        )
        rows = get_unsettled_invoices(conn, "t1", "2026-01-10T00:00:00Z")
        self.assertEqual([r["amount_cents"] for r in rows], [500, 600])

    def test_credit_balance_excludes_expired_and_redeemed(self) -> None:
        conn = _make_conn()
        conn.executemany(
            "INSERT INTO credits (tenant_id, amount_cents, redeemed_cents, expires_at)"
            " VALUES (?, ?, ?, ?)",
            [
                ("t1", 1000, 400, "2026-02-01T00:00:00Z"),
                ("t1", 500, 0, "2026-01-10T00:00:00Z"),
                ("t1", 300, 0, "2026-01-05T00:00:00Z"),
            ],
        )
        self.assertEqual(get_available_credit(conn, "t1", "2026-01-10T00:00:00Z"), 600)

    def test_settle_tenant_clamps_credit_to_gross(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at)"
            " VALUES ('t1', 1200, 'open', '2026-01-05T00:00:00Z')"
        )
        conn.execute(
            "INSERT INTO credits (tenant_id, amount_cents, redeemed_cents, expires_at)"
            " VALUES ('t1', 5000, 0, '2026-06-01T00:00:00Z')"
        )
        res = settle_tenant(conn, "t1", "2026-01-10T00:00:00Z", 250, "idem-1")
        self.assertEqual(res.gross_cents, 1200)
        self.assertEqual(res.credit_applied_cents, 1200)
        self.assertEqual(res.net_payout_cents, 0)
        self.assertEqual(get_available_credit(conn, "t1", "2026-01-10T00:00:00Z"), 3800)

    def test_settle_tenant_is_idempotent(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at)"
            " VALUES ('t1', 1000, 'open', '2026-01-05T00:00:00Z')"
        )
        first = settle_tenant(conn, "t1", "2026-01-10T00:00:00Z", 200, "idem-dup")
        second = settle_tenant(conn, "t1", "2026-01-10T00:00:00Z", 200, "idem-dup")
        self.assertEqual(first.id, second.id)
        count = conn.execute("SELECT COUNT(*) FROM settlements").fetchone()[0]
        self.assertEqual(count, 1)

    def test_reconcile_period_inclusive_window(self) -> None:
        conn = _make_conn()
        conn.execute(
            "INSERT INTO invoices (tenant_id, amount_cents, status, due_at)"
            " VALUES ('t1', 2000, 'open', '2026-01-10T00:00:00Z')"
        )
        settle_tenant(conn, "t1", "2026-01-10T00:00:00Z", 100, "idem-end")
        report = reconcile_period(conn, "2026-01-01T00:00:00Z", "2026-01-10T00:00:00Z")
        self.assertEqual(report.settlement_count, 1)
        self.assertEqual(report.settled_invoice_count, 1)
        self.assertEqual(report.total_fee_cents, 20)
        self.assertEqual(report.variance_cents, 0)


if __name__ == "__main__":
    unittest.main()
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in BASE_FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.com"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "baseline"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
