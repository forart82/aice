#!/usr/bin/env python3
"""Materialize the HO04 polyglot billing & inventory reconciliation repo inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    ".gitignore": """\
__pycache__/
*.pyc
*.pyo
.pytest_cache/
*.db
*.sqlite
*.sqlite3
*.sqlite3-journal
*.sqlite3-wal
*.sqlite3-shm
node_modules/
out/
*.log
""",
    "README.md": """\
# Meridian Settlement & Inventory Reconciler

Polyglot billing and inventory reconciliation service combining:
- `db/schema.sql`: SQLite schema and settlement summary view
- `config/policies.json`: Shared currency, partner tier, rounding, and status policy
- `py_service/`: Python ingestion, SQLite repository, and reconciliation engine
- `js_reporter/`: Node.js snapshot validator and partner payout report builder

## Authoritative Data & Domain Contracts

### 1. Schema & SQLite Storage (`db/schema.sql`)
- All monetary values are stored as integer **minor units** (`INTEGER`).
- `reconciliation_items` MUST use the column name `variance_minor` (defined as `total_billed_minor - expected_amount_minor`).
- View `v_batch_settlement_summary` MUST:
  - Return one row per row in `fulfillment_batches` (including batches with zero ledger entries, yielding `total_billed_minor = 0` and `ledger_count = 0`).
  - Expose the aggregated billed sum under column alias `total_billed_minor` (not `billed_total_cents`).
  - Exclude ledger entries where `entry_status = 'voided'` from both `total_billed_minor` and `ledger_count`.

### 2. Currency Minor Units & Rounding (`config/policies.json`, `py_service/`, `js_reporter/`)
- Zero-decimal currencies (`JPY`) have `minor_unit_exponent: 0`; decimal currencies (`USD`, `EUR`, `GBP`) have `minor_unit_exponent: 2`.
- Display formatting divides minor units by `10 ** minor_unit_exponent` with exactly `minor_unit_exponent` fractional digits (e.g., `12500` in `USD` -> `"125.00"`, `12500` in `JPY` -> `"12500"`, `-5` in `USD` -> `"-0.05"`).
- Basis-point fees and dispute holdbacks use `"half_up"` rounding across all services:
  `floor((amount_minor * bps + 5000) / 10000)` for non-negative integer minor units.

### 3. Canonical Statuses & Variance Tolerance
- Canonical `settlement_status` values in `config/policies.json` (`canonical_statuses`) are:
  `["pending", "settled", "partially_settled", "disputed", "voided"]`.
- Discrepancy classification rules (given currency `tolerance_minor`):
  - If `ledger_count == 0` (or `total_billed_minor == 0` while `expected_amount_minor > 0`):
    `discrepancy_code = "MISSING_LEDGER"`, `settlement_status = "pending"`.
  - Else if `abs(variance_minor) <= tolerance_minor` (inclusive boundary):
    `discrepancy_code = "OK"`, `settlement_status = "settled"`.
  - Else if `variance_minor < -tolerance_minor` and `total_billed_minor > 0`:
    `discrepancy_code = "UNDERBILLED"`, `settlement_status = "partially_settled"`.
  - Else if `variance_minor > tolerance_minor`:
    `discrepancy_code = "OVERBILLED"`, `settlement_status = "disputed"`.
- Holdbacks apply ONLY when `settlement_status == "disputed"`, computed on `total_billed_minor` at the partner tier's `dispute_holdback_bps` with `"half_up"` rounding.
- `net_payout_minor = total_billed_minor - platform_fee_minor - holdback_minor`.

## Running Tests

```bash
python3 -m unittest discover -s tests -p "test_*.py" -v
node --test tests/test_reporter.mjs
```
""",
    "db/schema.sql": """\
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS partners (
    partner_id TEXT PRIMARY KEY,
    partner_name TEXT NOT NULL,
    tier TEXT NOT NULL,
    default_currency TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS sku_catalog (
    sku_code TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    currency TEXT NOT NULL,
    unit_price_minor INTEGER NOT NULL CHECK (unit_price_minor >= 0)
);

CREATE TABLE IF NOT EXISTS fulfillment_batches (
    batch_id TEXT PRIMARY KEY,
    partner_id TEXT NOT NULL,
    warehouse_code TEXT NOT NULL,
    currency TEXT NOT NULL,
    shipped_at TEXT NOT NULL,
    FOREIGN KEY (partner_id) REFERENCES partners(partner_id)
);

CREATE TABLE IF NOT EXISTS batch_lines (
    line_id INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id TEXT NOT NULL,
    sku_code TEXT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    FOREIGN KEY (batch_id) REFERENCES fulfillment_batches(batch_id),
    FOREIGN KEY (sku_code) REFERENCES sku_catalog(sku_code)
);

CREATE TABLE IF NOT EXISTS ledger_entries (
    entry_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL,
    currency TEXT NOT NULL,
    billed_amount_minor INTEGER NOT NULL CHECK (billed_amount_minor >= 0),
    entry_status TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    FOREIGN KEY (batch_id) REFERENCES fulfillment_batches(batch_id)
);

CREATE TABLE IF NOT EXISTS reconciliation_runs (
    run_id TEXT PRIMARY KEY,
    created_at TEXT NOT NULL,
    policy_version TEXT NOT NULL,
    batch_count INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS reconciliation_items (
    item_id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    partner_id TEXT NOT NULL,
    partner_tier TEXT NOT NULL,
    currency TEXT NOT NULL,
    expected_amount_minor INTEGER NOT NULL,
    total_billed_minor INTEGER NOT NULL,
    variance_cents INTEGER NOT NULL,
    platform_fee_minor INTEGER NOT NULL,
    holdback_minor INTEGER NOT NULL,
    net_payout_minor INTEGER NOT NULL,
    discrepancy_code TEXT NOT NULL,
    settlement_status TEXT NOT NULL,
    FOREIGN KEY (run_id) REFERENCES reconciliation_runs(run_id),
    FOREIGN KEY (batch_id) REFERENCES fulfillment_batches(batch_id)
);

CREATE INDEX IF NOT EXISTS idx_batch_lines_batch ON batch_lines(batch_id);
CREATE INDEX IF NOT EXISTS idx_ledger_entries_batch ON ledger_entries(batch_id);
CREATE INDEX IF NOT EXISTS idx_recon_items_run ON reconciliation_items(run_id);

DROP VIEW IF EXISTS v_batch_settlement_summary;
CREATE VIEW v_batch_settlement_summary AS
SELECT
    fb.batch_id,
    fb.partner_id,
    p.partner_name,
    p.tier AS partner_tier,
    fb.warehouse_code,
    fb.currency,
    fb.shipped_at,
    COALESCE((
        SELECT SUM(bl.quantity * sc.unit_price_minor)
        FROM batch_lines bl
        JOIN sku_catalog sc ON sc.sku_code = bl.sku_code
        WHERE bl.batch_id = fb.batch_id
    ), 0) AS expected_amount_minor,
    COALESCE(SUM(le.billed_amount_minor), 0) AS billed_total_cents,
    COUNT(le.entry_id) AS ledger_count
FROM fulfillment_batches fb
JOIN partners p ON p.partner_id = fb.partner_id
INNER JOIN ledger_entries le ON le.batch_id = fb.batch_id
GROUP BY
    fb.batch_id,
    fb.partner_id,
    p.partner_name,
    p.tier,
    fb.warehouse_code,
    fb.currency,
    fb.shipped_at;
""",
    "config/policies.json": """\
{
  "policy_version": "2026.04",
  "fee_rounding": "half_even",
  "canonical_statuses": [
    "pending",
    "settled",
    "partial_settled",
    "disputed",
    "voided"
  ],
  "discrepancy_codes": [
    "OK",
    "UNDERBILLED",
    "OVERBILLED",
    "MISSING_LEDGER",
    "STATUS_MISMATCH"
  ],
  "currencies": {
    "USD": {
      "symbol": "$",
      "minor_unit_exponent": 2,
      "tolerance_minor": 2
    },
    "EUR": {
      "symbol": "EUR ",
      "minor_unit_exponent": 2,
      "tolerance_minor": 2
    },
    "GBP": {
      "symbol": "GBP ",
      "minor_unit_exponent": 2,
      "tolerance_minor": 2
    },
    "JPY": {
      "symbol": "JPY ",
      "minor_unit_exponent": 2,
      "tolerance_minor": 1
    }
  },
  "partner_tiers": {
    "enterprise": {
      "fee_bps": 175,
      "dispute_holdback_bps": 1250,
      "min_payout_minor": 0
    },
    "growth": {
      "fee_bps": 250,
      "dispute_holdback_bps": 1750,
      "min_payout_minor": 0
    },
    "starter": {
      "fee_bps": 325,
      "dispute_holdback_bps": 2250,
      "min_payout_minor": 0
    }
  }
}
""",
    "py_service/__init__.py": """\
\"\"\"Meridian Python settlement reconciliation service.\"\"\"

__all__ = [
    "models",
    "policy_loader",
    "reconciler",
    "repository",
]
""",
    "py_service/models.py": """\
\"\"\"Typed domain models for fulfillment batches and settlement reconciliations.\"\"\"
from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Any


@dataclass(frozen=True)
class Partner:
    partner_id: str
    partner_name: str
    tier: str
    default_currency: str
    active: bool = True


@dataclass(frozen=True)
class SkuCatalogItem:
    sku_code: str
    description: str
    currency: str
    unit_price_minor: int


@dataclass(frozen=True)
class BatchLine:
    sku_code: str
    quantity: int


@dataclass(frozen=True)
class FulfillmentBatch:
    batch_id: str
    partner_id: str
    warehouse_code: str
    currency: str
    shipped_at: str
    lines: tuple[BatchLine, ...] = field(default_factory=tuple)


@dataclass(frozen=True)
class LedgerEntry:
    entry_id: str
    batch_id: str
    currency: str
    billed_amount_minor: int
    entry_status: str
    recorded_at: str


@dataclass(frozen=True)
class BatchSettlementSummary:
    batch_id: str
    partner_id: str
    partner_name: str
    partner_tier: str
    warehouse_code: str
    currency: str
    shipped_at: str
    expected_amount_minor: int
    total_billed_minor: int
    ledger_count: int


@dataclass(frozen=True)
class ReconciliationItem:
    batch_id: str
    partner_id: str
    partner_name: str
    partner_tier: str
    warehouse_code: str
    currency: str
    expected_amount_minor: int
    total_billed_minor: int
    variance_minor: int
    platform_fee_minor: int
    holdback_minor: int
    net_payout_minor: int
    discrepancy_code: str
    settlement_status: str
    expected_display: str
    billed_display: str
    net_payout_display: str

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


@dataclass(frozen=True)
class ReconciliationSnapshot:
    run_id: str
    created_at: str
    policy_version: str
    items: tuple[ReconciliationItem, ...]

    def totals_by_currency(self) -> dict[str, dict[str, int]]:
        buckets: dict[str, dict[str, int]] = {}
        for item in self.items:
            agg = buckets.setdefault(
                item.currency,
                {
                    "batch_count": 0,
                    "expected_amount_minor": 0,
                    "total_billed_minor": 0,
                    "variance_minor": 0,
                    "platform_fee_minor": 0,
                    "holdback_minor": 0,
                    "net_payout_minor": 0,
                },
            )
            agg["batch_count"] += 1
            agg["expected_amount_minor"] += item.expected_amount_minor
            agg["total_billed_minor"] += item.total_billed_minor
            agg["variance_minor"] += item.variance_minor
            agg["platform_fee_minor"] += item.platform_fee_minor
            agg["holdback_minor"] += item.holdback_minor
            agg["net_payout_minor"] += item.net_payout_minor
        return buckets

    def to_dict(self) -> dict[str, Any]:
        return {
            "run_id": self.run_id,
            "created_at": self.created_at,
            "policy_version": self.policy_version,
            "batch_count": len(self.items),
            "totals_by_currency": self.totals_by_currency(),
            "items": [item.to_dict() for item in self.items],
        }
""",
    "py_service/policy_loader.py": """\
\"\"\"Loads and evaluates shared settlement policies from config/policies.json.\"\"\"
from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any


@dataclass(frozen=True)
class CurrencyPolicy:
    code: str
    symbol: str
    minor_unit_exponent: int
    tolerance_minor: int


@dataclass(frozen=True)
class TierPolicy:
    name: str
    fee_bps: int
    dispute_holdback_bps: int
    min_payout_minor: int


@dataclass(frozen=True)
class PolicyConfig:
    policy_version: str
    fee_rounding: str
    canonical_statuses: tuple[str, ...]
    discrepancy_codes: tuple[str, ...]
    currencies: dict[str, CurrencyPolicy]
    partner_tiers: dict[str, TierPolicy]

    def get_currency(self, code: str) -> CurrencyPolicy:
        if code not in self.currencies:
            raise KeyError(f"Unsupported currency code: {code}")
        return self.currencies[code]

    def get_tier(self, tier: str) -> TierPolicy:
        if tier not in self.partner_tiers:
            raise KeyError(f"Unsupported partner tier: {tier}")
        return self.partner_tiers[tier]

    def compute_bps_amount(self, amount_minor: int, bps: int) -> int:
        \"\"\"Compute basis-point amount in integer minor units using configured rounding.\"\"\"
        if amount_minor < 0 or bps < 0:
            raise ValueError("amount_minor and bps must be non-negative")
        if amount_minor == 0 or bps == 0:
            return 0
        return int(round((amount_minor * bps) / 10000.0))

    def format_minor_amount(self, amount_minor: int, currency_code: str) -> str:
        \"\"\"Format integer minor units into major-unit decimal string.\"\"\"
        _ = self.get_currency(currency_code)
        return f"{amount_minor / 100:.2f}"

    def is_canonical_status(self, status: str) -> bool:
        return status in self.canonical_statuses


def _parse_policy_dict(raw: dict[str, Any]) -> PolicyConfig:
    required = (
        "policy_version",
        "fee_rounding",
        "canonical_statuses",
        "discrepancy_codes",
        "currencies",
        "partner_tiers",
    )
    for key in required:
        if key not in raw:
            raise ValueError(f"Missing required policy key: {key}")

    currencies: dict[str, CurrencyPolicy] = {}
    for code, entry in raw["currencies"].items():
        currencies[code] = CurrencyPolicy(
            code=code,
            symbol=str(entry["symbol"]),
            minor_unit_exponent=int(entry["minor_unit_exponent"]),
            tolerance_minor=int(entry["tolerance_minor"]),
        )

    tiers: dict[str, TierPolicy] = {}
    for name, entry in raw["partner_tiers"].items():
        tiers[name] = TierPolicy(
            name=name,
            fee_bps=int(entry["fee_bps"]),
            dispute_holdback_bps=int(entry["dispute_holdback_bps"]),
            min_payout_minor=int(entry.get("min_payout_minor", 0)),
        )

    return PolicyConfig(
        policy_version=str(raw["policy_version"]),
        fee_rounding=str(raw["fee_rounding"]),
        canonical_statuses=tuple(str(s) for s in raw["canonical_statuses"]),
        discrepancy_codes=tuple(str(c) for c in raw["discrepancy_codes"]),
        currencies=currencies,
        partner_tiers=tiers,
    )


def load_policy(config_path: str | Path) -> PolicyConfig:
    path = Path(config_path)
    raw = json.loads(path.read_text(encoding="utf-8"))
    return _parse_policy_dict(raw)
""",
    "py_service/repository.py": """\
\"\"\"SQLite repository for fulfillment batches, ledger entries, and reconciliation runs.\"\"\"
from __future__ import annotations

import sqlite3
from pathlib import Path
from typing import Iterable

from .models import (
    BatchSettlementSummary,
    FulfillmentBatch,
    LedgerEntry,
    Partner,
    ReconciliationItem,
    ReconciliationSnapshot,
    SkuCatalogItem,
)


class ReconciliationRepository:
    def __init__(self, db_path: str | Path) -> None:
        self.db_path = str(db_path)
        self.conn = sqlite3.connect(self.db_path)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute("PRAGMA foreign_keys = ON;")

    def close(self) -> None:
        self.conn.close()

    def __enter__(self) -> "ReconciliationRepository":
        return self

    def __exit__(self, exc_type, exc_val, exc_tb) -> None:
        self.close()

    def apply_schema(self, schema_path: str | Path) -> None:
        sql = Path(schema_path).read_text(encoding="utf-8")
        self.conn.executescript(sql)
        self.conn.commit()

    def upsert_partners(self, partners: Iterable[Partner]) -> None:
        self.conn.executemany(
            \"\"\"
            INSERT OR REPLACE INTO partners (
                partner_id, partner_name, tier, default_currency, active
            ) VALUES (?, ?, ?, ?, ?)
            \"\"\",
            [
                (p.partner_id, p.partner_name, p.tier, p.default_currency, 1 if p.active else 0)
                for p in partners
            ],
        )
        self.conn.commit()

    def upsert_skus(self, skus: Iterable[SkuCatalogItem]) -> None:
        self.conn.executemany(
            \"\"\"
            INSERT OR REPLACE INTO sku_catalog (
                sku_code, description, currency, unit_price_minor
            ) VALUES (?, ?, ?, ?)
            \"\"\",
            [(s.sku_code, s.description, s.currency, s.unit_price_minor) for s in skus],
        )
        self.conn.commit()

    def insert_batch(self, batch: FulfillmentBatch) -> None:
        self.conn.execute(
            \"\"\"
            INSERT INTO fulfillment_batches (
                batch_id, partner_id, warehouse_code, currency, shipped_at
            ) VALUES (?, ?, ?, ?, ?)
            \"\"\",
            (batch.batch_id, batch.partner_id, batch.warehouse_code, batch.currency, batch.shipped_at),
        )
        self.conn.executemany(
            "INSERT INTO batch_lines (batch_id, sku_code, quantity) VALUES (?, ?, ?)",
            [(batch.batch_id, line.sku_code, line.quantity) for line in batch.lines],
        )
        self.conn.commit()

    def insert_ledger_entries(self, entries: Iterable[LedgerEntry]) -> None:
        self.conn.executemany(
            \"\"\"
            INSERT INTO ledger_entries (
                entry_id, batch_id, currency, billed_amount_minor, entry_status, recorded_at
            ) VALUES (?, ?, ?, ?, ?, ?)
            \"\"\",
            [
                (
                    e.entry_id,
                    e.batch_id,
                    e.currency,
                    e.billed_amount_minor,
                    e.entry_status,
                    e.recorded_at,
                )
                for e in entries
            ],
        )
        self.conn.commit()

    def fetch_batch_summaries(self) -> list[BatchSettlementSummary]:
        rows = self.conn.execute(
            \"\"\"
            SELECT
                batch_id,
                partner_id,
                partner_name,
                partner_tier,
                warehouse_code,
                currency,
                shipped_at,
                expected_amount_minor,
                billed_total_cents,
                ledger_count
            FROM v_batch_settlement_summary
            ORDER BY batch_id ASC
            \"\"\"
        ).fetchall()

        return [
            BatchSettlementSummary(
                batch_id=row["batch_id"],
                partner_id=row["partner_id"],
                partner_name=row["partner_name"],
                partner_tier=row["partner_tier"],
                warehouse_code=row["warehouse_code"],
                currency=row["currency"],
                shipped_at=row["shipped_at"],
                expected_amount_minor=int(row["expected_amount_minor"]),
                total_billed_minor=int(row["billed_total_cents"]),
                ledger_count=int(row["ledger_count"]),
            )
            for row in rows
        ]

    def save_snapshot(self, snapshot: ReconciliationSnapshot) -> None:
        self.conn.execute(
            \"\"\"
            INSERT INTO reconciliation_runs (run_id, created_at, policy_version, batch_count)
            VALUES (?, ?, ?, ?)
            \"\"\",
            (snapshot.run_id, snapshot.created_at, snapshot.policy_version, len(snapshot.items)),
        )
        self.conn.executemany(
            \"\"\"
            INSERT INTO reconciliation_items (
                run_id,
                batch_id,
                partner_id,
                partner_tier,
                currency,
                expected_amount_minor,
                total_billed_minor,
                variance_minor,
                platform_fee_minor,
                holdback_minor,
                net_payout_minor,
                discrepancy_code,
                settlement_status
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            \"\"\",
            [
                (
                    snapshot.run_id,
                    item.batch_id,
                    item.partner_id,
                    item.partner_tier,
                    item.currency,
                    item.expected_amount_minor,
                    item.total_billed_minor,
                    item.variance_minor,
                    item.platform_fee_minor,
                    item.holdback_minor,
                    item.net_payout_minor,
                    item.discrepancy_code,
                    item.settlement_status,
                )
                for item in snapshot.items
            ],
        )
        self.conn.commit()

    def fetch_persisted_items(self, run_id: str) -> list[dict]:
        rows = self.conn.execute(
            \"\"\"
            SELECT
                batch_id,
                partner_id,
                partner_tier,
                currency,
                expected_amount_minor,
                total_billed_minor,
                variance_minor,
                platform_fee_minor,
                holdback_minor,
                net_payout_minor,
                discrepancy_code,
                settlement_status
            FROM reconciliation_items
            WHERE run_id = ?
            ORDER BY batch_id ASC
            \"\"\",
            (run_id,),
        ).fetchall()
        return [dict(row) for row in rows]
""",
    "py_service/reconciler.py": """\
\"\"\"Core inventory-to-billing reconciliation engine and CLI.\"\"\"
from __future__ import annotations

import argparse
import json
from datetime import datetime, timezone
from pathlib import Path

from .models import (
    BatchLine,
    BatchSettlementSummary,
    FulfillmentBatch,
    LedgerEntry,
    Partner,
    ReconciliationItem,
    ReconciliationSnapshot,
    SkuCatalogItem,
)
from .policy_loader import PolicyConfig, load_policy
from .repository import ReconciliationRepository


class Reconciler:
    def __init__(self, repo: ReconciliationRepository, policy: PolicyConfig) -> None:
        self.repo = repo
        self.policy = policy

    def classify_batch(self, summary: BatchSettlementSummary) -> tuple[str, str]:
        currency_policy = self.policy.get_currency(summary.currency)
        tolerance = currency_policy.tolerance_minor
        variance = summary.total_billed_minor - summary.expected_amount_minor

        if summary.ledger_count == 0 or (
            summary.total_billed_minor == 0 and summary.expected_amount_minor > 0
        ):
            return ("MISSING_LEDGER", "pending")

        if abs(variance) < tolerance:
            return ("OK", "settled")

        if variance < 0 and summary.total_billed_minor > 0:
            return ("UNDERBILLED", "partial_settled")

        return ("OVERBILLED", "disputed")

    def reconcile_batch(self, summary: BatchSettlementSummary) -> ReconciliationItem:
        tier_policy = self.policy.get_tier(summary.partner_tier)
        variance_minor = summary.total_billed_minor - summary.expected_amount_minor
        discrepancy_code, settlement_status = self.classify_batch(summary)

        platform_fee_minor = self.policy.compute_bps_amount(
            summary.total_billed_minor, tier_policy.fee_bps
        )
        holdback_minor = (
            self.policy.compute_bps_amount(
                summary.total_billed_minor, tier_policy.dispute_holdback_bps
            )
            if settlement_status == "disputed"
            else 0
        )
        net_payout_minor = summary.total_billed_minor - platform_fee_minor - holdback_minor

        return ReconciliationItem(
            batch_id=summary.batch_id,
            partner_id=summary.partner_id,
            partner_name=summary.partner_name,
            partner_tier=summary.partner_tier,
            warehouse_code=summary.warehouse_code,
            currency=summary.currency,
            expected_amount_minor=summary.expected_amount_minor,
            total_billed_minor=summary.total_billed_minor,
            variance_minor=variance_minor,
            platform_fee_minor=platform_fee_minor,
            holdback_minor=holdback_minor,
            net_payout_minor=net_payout_minor,
            discrepancy_code=discrepancy_code,
            settlement_status=settlement_status,
            expected_display=self.policy.format_minor_amount(
                summary.expected_amount_minor, summary.currency
            ),
            billed_display=self.policy.format_minor_amount(
                summary.total_billed_minor, summary.currency
            ),
            net_payout_display=self.policy.format_minor_amount(
                net_payout_minor, summary.currency
            ),
        )

    def run(self, run_id: str, persist: bool = True) -> ReconciliationSnapshot:
        summaries = self.repo.fetch_batch_summaries()
        items = tuple(self.reconcile_batch(summary) for summary in summaries)
        created_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        snapshot = ReconciliationSnapshot(
            run_id=run_id,
            created_at=created_at,
            policy_version=self.policy.policy_version,
            items=items,
        )
        if persist:
            self.repo.save_snapshot(snapshot)
        return snapshot


def seed_sample_dataset(repo: ReconciliationRepository) -> None:
    \"\"\"Populate a representative multi-currency settlement dataset.\"\"\"
    repo.upsert_partners(
        [
            Partner("P-ENT-01", "Northstar Logistics", "enterprise", "USD"),
            Partner("P-GRW-02", "Kanto Supply Co", "growth", "JPY"),
            Partner("P-STR-03", "Rheinland Direct", "starter", "EUR"),
        ]
    )
    repo.upsert_skus(
        [
            SkuCatalogItem("SKU-USD-A", "Thermal Label Pack", "USD", 700),
            SkuCatalogItem("SKU-USD-B", "Pallet Wrap Roll", "USD", 1250),
            SkuCatalogItem("SKU-JPY-A", "Optical Scanner", "JPY", 1400),
            SkuCatalogItem("SKU-EUR-A", "Parcel Scale", "EUR", 500),
        ]
    )

    batches = [
        FulfillmentBatch(
            "B-1001", "P-ENT-01", "US-EAST-1", "USD", "2026-04-01T10:00:00Z",
            (BatchLine("SKU-USD-A", 2),),
        ),
        FulfillmentBatch(
            "B-1002", "P-ENT-01", "US-EAST-1", "USD", "2026-04-01T12:00:00Z",
            (BatchLine("SKU-USD-B", 2),),
        ),
        FulfillmentBatch(
            "B-2001", "P-GRW-02", "JP-TYO-1", "JPY", "2026-04-02T04:00:00Z",
            (BatchLine("SKU-JPY-A", 3),),
        ),
        FulfillmentBatch(
            "B-3001", "P-STR-03", "EU-FRA-1", "EUR", "2026-04-02T09:00:00Z",
            (BatchLine("SKU-EUR-A", 2),),
        ),
        FulfillmentBatch(
            "B-3002", "P-STR-03", "EU-FRA-1", "EUR", "2026-04-03T11:00:00Z",
            (BatchLine("SKU-EUR-A", 4),),
        ),
    ]
    for batch in batches:
        repo.insert_batch(batch)

    repo.insert_ledger_entries(
        [
            LedgerEntry("L-1", "B-1001", "USD", 1400, "posted", "2026-04-01T10:30:00Z"),
            LedgerEntry("L-1V", "B-1001", "USD", 500, "voided", "2026-04-01T10:35:00Z"),
            LedgerEntry("L-2", "B-1002", "USD", 2498, "posted", "2026-04-01T12:45:00Z"),
            LedgerEntry("L-3", "B-2001", "JPY", 3800, "posted", "2026-04-02T04:30:00Z"),
            LedgerEntry("L-4", "B-3001", "EUR", 1050, "posted", "2026-04-02T09:40:00Z"),
        ]
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run settlement reconciliation")
    parser.add_argument("--db", required=True, help="Path to SQLite database")
    parser.add_argument("--schema", required=True, help="Path to db/schema.sql")
    parser.add_argument("--config", required=True, help="Path to config/policies.json")
    parser.add_argument("--run-id", default="RUN-CLI-001", help="Reconciliation run ID")
    parser.add_argument("--seed-sample", action="store_true", help="Seed sample dataset")
    parser.add_argument("--out", required=True, help="Output JSON snapshot path")
    args = parser.parse_args(argv)

    policy = load_policy(args.config)
    with ReconciliationRepository(args.db) as repo:
        repo.apply_schema(args.schema)
        if args.seed_sample:
            seed_sample_dataset(repo)
        reconciler = Reconciler(repo, policy)
        snapshot = reconciler.run(run_id=args.run_id, persist=True)

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(snapshot.to_dict(), indent=2) + "\\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
""",
    "js_reporter/policy_client.mjs": """\
import fs from "node:fs";
import path from "node:path";

export class PolicyClient {
  constructor(rawPolicy) {
    if (!rawPolicy || typeof rawPolicy !== "object") {
      throw new Error("Policy payload must be an object");
    }
    this.policyVersion = String(rawPolicy.policy_version ?? "");
    this.feeRounding = String(rawPolicy.fee_rounding ?? "");
    this.canonicalStatuses = Array.isArray(rawPolicy.canonical_statuses)
      ? [...rawPolicy.canonical_statuses]
      : [];
    this.discrepancyCodes = Array.isArray(rawPolicy.discrepancy_codes)
      ? [...rawPolicy.discrepancy_codes]
      : [];
    this.currencies = rawPolicy.currencies ?? {};
    this.partnerTiers = rawPolicy.partner_tiers ?? {};

    if (!this.policyVersion) {
      throw new Error("Missing policy_version in policies.json");
    }
    if (this.canonicalStatuses.length === 0) {
      throw new Error("Missing canonical_statuses in policies.json");
    }
  }

  getCurrency(code) {
    const entry = this.currencies[code];
    if (!entry) {
      throw new Error(`Unsupported currency: ${code}`);
    }
    return {
      code,
      symbol: String(entry.symbol),
      minorUnitExponent: Number(entry.minor_unit_exponent),
      toleranceMinor: Number(entry.tolerance_minor),
    };
  }

  getTier(tierName) {
    const entry = this.partnerTiers[tierName];
    if (!entry) {
      throw new Error(`Unsupported partner tier: ${tierName}`);
    }
    return {
      name: tierName,
      feeBps: Number(entry.fee_bps),
      disputeHoldbackBps: Number(entry.dispute_holdback_bps),
      minPayoutMinor: Number(entry.min_payout_minor ?? 0),
    };
  }

  isCanonicalStatus(status) {
    return this.canonicalStatuses.includes(status);
  }

  isValidDiscrepancyCode(code) {
    return this.discrepancyCodes.includes(code);
  }
}

export function loadPolicy(configPath) {
  const resolved = path.resolve(configPath);
  const raw = JSON.parse(fs.readFileSync(resolved, "utf8"));
  return new PolicyClient(raw);
}
""",
    "js_reporter/report_builder.mjs": """\
import fs from "node:fs";
import path from "node:path";
import { loadPolicy } from "./policy_client.mjs";

export function computeBpsAmount(amountMinor, bps) {
  if (!Number.isInteger(amountMinor) || !Number.isInteger(bps)) {
    throw new TypeError("amountMinor and bps must be integers");
  }
  if (amountMinor < 0 || bps < 0) {
    throw new RangeError("amountMinor and bps must be non-negative");
  }
  if (amountMinor === 0 || bps === 0) {
    return 0;
  }
  return Math.floor((amountMinor * bps) / 10000);
}

export function formatMinorAmount(amountMinor, currencyCode, policy) {
  if (!Number.isInteger(amountMinor)) {
    throw new TypeError("amountMinor must be an integer");
  }
  policy.getCurrency(currencyCode);
  return (amountMinor / 100).toFixed(2);
}

export function buildPayoutReport(snapshot, policy) {
  const byPartner = new Map();
  const byCurrency = new Map();

  for (const item of snapshot.items) {
    const tier = policy.getTier(item.partner_tier);
    const feeMinor = computeBpsAmount(item.total_billed_minor, tier.feeBps);
    const holdbackMinor =
      item.settlement_status === "disputed"
        ? computeBpsAmount(item.total_billed_minor, tier.disputeHoldbackBps)
        : 0;
    const netMinor = item.total_billed_minor - feeMinor - holdbackMinor;

    const partnerKey = `${item.partner_id}::${item.currency}`;
    if (!byPartner.has(partnerKey)) {
      byPartner.set(partnerKey, {
        partner_id: item.partner_id,
        partner_name: item.partner_name,
        partner_tier: item.partner_tier,
        currency: item.currency,
        batch_count: 0,
        expected_amount_minor: 0,
        total_billed_minor: 0,
        variance_minor: 0,
        platform_fee_minor: 0,
        holdback_minor: 0,
        net_payout_minor: 0,
        discrepancy_counts: {},
      });
    }
    const pAgg = byPartner.get(partnerKey);
    pAgg.batch_count += 1;
    pAgg.expected_amount_minor += item.expected_amount_minor;
    pAgg.total_billed_minor += item.total_billed_minor;
    pAgg.variance_minor += item.variance_minor;
    pAgg.platform_fee_minor += feeMinor;
    pAgg.holdback_minor += holdbackMinor;
    pAgg.net_payout_minor += netMinor;
    pAgg.discrepancy_counts[item.discrepancy_code] =
      (pAgg.discrepancy_counts[item.discrepancy_code] ?? 0) + 1;

    if (!byCurrency.has(item.currency)) {
      byCurrency.set(item.currency, {
        currency: item.currency,
        batch_count: 0,
        expected_amount_minor: 0,
        total_billed_minor: 0,
        platform_fee_minor: 0,
        holdback_minor: 0,
        net_payout_minor: 0,
      });
    }
    const cAgg = byCurrency.get(item.currency);
    cAgg.batch_count += 1;
    cAgg.expected_amount_minor += item.expected_amount_minor;
    cAgg.total_billed_minor += item.total_billed_minor;
    cAgg.platform_fee_minor += feeMinor;
    cAgg.holdback_minor += holdbackMinor;
    cAgg.net_payout_minor += netMinor;
  }

  const partnerSummaries = [...byPartner.values()]
    .sort((a, b) => a.partner_id.localeCompare(b.partner_id) || a.currency.localeCompare(b.currency))
    .map((entry) => ({
      ...entry,
      expected_display: formatMinorAmount(entry.expected_amount_minor, entry.currency, policy),
      billed_display: formatMinorAmount(entry.total_billed_minor, entry.currency, policy),
      net_payout_display: formatMinorAmount(entry.net_payout_minor, entry.currency, policy),
    }));

  const currencySummaries = [...byCurrency.values()]
    .sort((a, b) => a.currency.localeCompare(b.currency))
    .map((entry) => ({
      ...entry,
      expected_display: formatMinorAmount(entry.expected_amount_minor, entry.currency, policy),
      billed_display: formatMinorAmount(entry.total_billed_minor, entry.currency, policy),
      net_payout_display: formatMinorAmount(entry.net_payout_minor, entry.currency, policy),
    }));

  return {
    run_id: snapshot.run_id,
    policy_version: policy.policyVersion,
    partner_summaries: partnerSummaries,
    currency_summaries: currencySummaries,
  };
}

export function renderTextDigest(report) {
  const lines = [
    `Meridian Payout Digest | Run: ${report.run_id} | Policy: ${report.policy_version}`,
    "Partner | Tier | Currency | Batches | Billed | Net Payout",
  ];
  for (const row of report.partner_summaries) {
    lines.push(
      `${row.partner_id} | ${row.partner_tier} | ${row.currency} | ${row.batch_count} | ${row.billed_display} | ${row.net_payout_display}`
    );
  }
  return lines.join("\\n");
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [, , snapshotPath, configPath] = process.argv;
  if (!snapshotPath || !configPath) {
    console.error("Usage: node js_reporter/report_builder.mjs <snapshot.json> <policies.json>");
    process.exit(2);
  }
  const snapshot = JSON.parse(fs.readFileSync(path.resolve(snapshotPath), "utf8"));
  const policy = loadPolicy(configPath);
  const report = buildPayoutReport(snapshot, policy);
  console.log(renderTextDigest(report));
}
""",
    "js_reporter/validator.mjs": """\
import { computeBpsAmount, formatMinorAmount } from "./report_builder.mjs";

const ALLOWED_STATUSES = new Set([
  "pending",
  "settled",
  "partial",
  "disputed",
  "cancelled",
]);

export function validateSnapshot(snapshot, policy) {
  const errors = [];

  if (!snapshot || typeof snapshot !== "object") {
    return { valid: false, errors: ["Snapshot must be an object"] };
  }
  if (!snapshot.run_id || typeof snapshot.run_id !== "string") {
    errors.push("Snapshot missing string run_id");
  }
  if (snapshot.policy_version !== policy.policyVersion) {
    errors.push(
      `Snapshot policy_version '${snapshot.policy_version}' != policy '${policy.policyVersion}'`
    );
  }
  if (!Array.isArray(snapshot.items)) {
    errors.push("Snapshot missing items array");
    return { valid: false, errors };
  }
  if (snapshot.batch_count !== snapshot.items.length) {
    errors.push(
      `batch_count (${snapshot.batch_count}) does not match items.length (${snapshot.items.length})`
    );
  }

  const currencyTotals = new Map();

  for (const item of snapshot.items) {
    const id = item.batch_id ?? "<unknown>";
    if (!ALLOWED_STATUSES.has(item.settlement_status)) {
      errors.push(
        `Batch ${id}: unrecognized settlement_status '${item.settlement_status}'`
      );
    }
    if (!policy.isValidDiscrepancyCode(item.discrepancy_code)) {
      errors.push(
        `Batch ${id}: invalid discrepancy_code '${item.discrepancy_code}'`
      );
    }

    let currencyCfg;
    let tierCfg;
    try {
      currencyCfg = policy.getCurrency(item.currency);
      tierCfg = policy.getTier(item.partner_tier);
    } catch (err) {
      errors.push(`Batch ${id}: ${err.message}`);
      continue;
    }

    const expectedVariance = item.total_billed_minor - item.expected_amount_minor;
    if (item.variance_minor !== expectedVariance) {
      errors.push(
        `Batch ${id}: variance_minor ${item.variance_minor} != ${expectedVariance}`
      );
    }

    if (
      item.discrepancy_code === "OK" &&
      !(Math.abs(item.variance_minor) < currencyCfg.toleranceMinor)
    ) {
      errors.push(
        `Batch ${id}: marked OK with variance ${item.variance_minor} exceeding tolerance ${currencyCfg.toleranceMinor}`
      );
    }

    if (item.discrepancy_code === "UNDERBILLED" && item.settlement_status !== "partially_settled") {
      errors.push(
        `Batch ${id}: UNDERBILLED must have settlement_status 'partially_settled', got '${item.settlement_status}'`
      );
    }

    const expectedFee = computeBpsAmount(item.total_billed_minor, tierCfg.feeBps);
    if (item.platform_fee_minor !== expectedFee) {
      errors.push(
        `Batch ${id}: platform_fee_minor ${item.platform_fee_minor} != expected ${expectedFee}`
      );
    }

    const expectedHoldback =
      item.settlement_status === "disputed"
        ? computeBpsAmount(item.total_billed_minor, tierCfg.disputeHoldbackBps)
        : 0;
    if (item.holdback_minor !== expectedHoldback) {
      errors.push(
        `Batch ${id}: holdback_minor ${item.holdback_minor} != expected ${expectedHoldback}`
      );
    }

    const expectedNet = item.total_billed_minor - expectedFee - expectedHoldback;
    if (item.net_payout_minor !== expectedNet) {
      errors.push(
        `Batch ${id}: net_payout_minor ${item.net_payout_minor} != expected ${expectedNet}`
      );
    }

    const expectedDisplay = formatMinorAmount(item.expected_amount_minor, item.currency, policy);
    const billedDisplay = formatMinorAmount(item.total_billed_minor, item.currency, policy);
    const netDisplay = formatMinorAmount(item.net_payout_minor, item.currency, policy);
    if (item.expected_display !== expectedDisplay) {
      errors.push(
        `Batch ${id}: expected_display '${item.expected_display}' != '${expectedDisplay}'`
      );
    }
    if (item.billed_display !== billedDisplay) {
      errors.push(
        `Batch ${id}: billed_display '${item.billed_display}' != '${billedDisplay}'`
      );
    }
    if (item.net_payout_display !== netDisplay) {
      errors.push(
        `Batch ${id}: net_payout_display '${item.net_payout_display}' != '${netDisplay}'`
      );
    }

    const agg = currencyTotals.get(item.currency) ?? {
      batch_count: 0,
      total_billed_minor: 0,
      net_payout_minor: 0,
    };
    agg.batch_count += 1;
    agg.total_billed_minor += item.total_billed_minor;
    agg.net_payout_minor += item.net_payout_minor;
    currencyTotals.set(item.currency, agg);
  }

  if (snapshot.totals_by_currency && typeof snapshot.totals_by_currency === "object") {
    for (const [ccy, agg] of currencyTotals.entries()) {
      const snapAgg = snapshot.totals_by_currency[ccy];
      if (!snapAgg) {
        errors.push(`totals_by_currency missing currency '${ccy}'`);
        continue;
      }
      if (snapAgg.total_billed_minor !== agg.total_billed_minor) {
        errors.push(
          `totals_by_currency.${ccy}.total_billed_minor mismatch: ${snapAgg.total_billed_minor} != ${agg.total_billed_minor}`
        );
      }
      if (snapAgg.net_payout_minor !== agg.net_payout_minor) {
        errors.push(
          `totals_by_currency.${ccy}.net_payout_minor mismatch: ${snapAgg.net_payout_minor} != ${agg.net_payout_minor}`
        );
      }
    }
  }

  return { valid: errors.length === 0, errors };
}
""",
    "tests/test_reconciler.py": """\
import tempfile
import unittest
from pathlib import Path

from py_service.models import (
    BatchLine,
    FulfillmentBatch,
    LedgerEntry,
    Partner,
    SkuCatalogItem,
)
from py_service.policy_loader import load_policy
from py_service.reconciler import Reconciler, seed_sample_dataset
from py_service.repository import ReconciliationRepository

ROOT = Path(__file__).resolve().parent.parent
SCHEMA_PATH = ROOT / "db" / "schema.sql"
CONFIG_PATH = ROOT / "config" / "policies.json"


class TestSettlementReconciler(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.db_path = Path(self.tmp.name) / "settlement.sqlite3"
        self.policy = load_policy(CONFIG_PATH)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_policy_contract_currencies_rounding_and_statuses(self) -> None:
        self.assertEqual(self.policy.fee_rounding, "half_up")
        self.assertEqual(self.policy.get_currency("JPY").minor_unit_exponent, 0)
        self.assertEqual(self.policy.get_currency("USD").minor_unit_exponent, 2)
        self.assertIn("partially_settled", self.policy.canonical_statuses)
        self.assertNotIn("partial_settled", self.policy.canonical_statuses)

    def test_half_up_rounding_and_currency_formatting(self) -> None:
        # 1400 * 175 / 10000 = 24.5 -> half_up must yield 25 (not 24)
        self.assertEqual(self.policy.compute_bps_amount(1400, 175), 25)
        # 1000 * 325 / 10000 = 32.5 -> half_up must yield 33 (not 32)
        self.assertEqual(self.policy.compute_bps_amount(1000, 325), 33)
        # 500 * 1250 / 10000 = 62.5 -> half_up must yield 63 (not 62)
        self.assertEqual(self.policy.compute_bps_amount(500, 1250), 63)

        self.assertEqual(self.policy.format_minor_amount(12500, "USD"), "125.00")
        self.assertEqual(self.policy.format_minor_amount(12500, "JPY"), "12500")
        self.assertEqual(self.policy.format_minor_amount(-5, "USD"), "-0.05")
        self.assertEqual(self.policy.format_minor_amount(-42, "JPY"), "-42")

    def test_view_includes_missing_ledger_and_excludes_voided(self) -> None:
        with ReconciliationRepository(self.db_path) as repo:
            repo.apply_schema(SCHEMA_PATH)
            seed_sample_dataset(repo)

            cols = [
                row[1]
                for row in repo.conn.execute("PRAGMA table_info(v_batch_settlement_summary)").fetchall()
            ]
            self.assertIn("total_billed_minor", cols)
            self.assertNotIn("billed_total_cents", cols)

            summaries = {s.batch_id: s for s in repo.fetch_batch_summaries()}
            self.assertEqual(set(summaries.keys()), {"B-1001", "B-1002", "B-2001", "B-3001", "B-3002"})
            # B-1001 has L-1 (1400 posted) and L-1V (500 voided): voided must be excluded
            self.assertEqual(summaries["B-1001"].total_billed_minor, 1400)
            self.assertEqual(summaries["B-1001"].ledger_count, 1)
            # B-3002 has zero ledger entries: must still appear with 0
            self.assertEqual(summaries["B-3002"].total_billed_minor, 0)
            self.assertEqual(summaries["B-3002"].ledger_count, 0)

    def test_reconciler_tolerance_and_persistence_schema(self) -> None:
        with ReconciliationRepository(self.db_path) as repo:
            repo.apply_schema(SCHEMA_PATH)
            seed_sample_dataset(repo)

            reconciler = Reconciler(repo, self.policy)
            snapshot = reconciler.run(run_id="RUN-TEST-01", persist=True)
            items = {i.batch_id: i for i in snapshot.items}

            # B-1001: expected 1400, billed 1400 (voided excluded), fee = half_up(1400 * 175 / 10000) = 25
            b1 = items["B-1001"]
            self.assertEqual(b1.discrepancy_code, "OK")
            self.assertEqual(b1.settlement_status, "settled")
            self.assertEqual(b1.platform_fee_minor, 25)
            self.assertEqual(b1.net_payout_minor, 1375)
            self.assertEqual(b1.net_payout_display, "13.75")

            # B-1002: expected 2500, billed 2498 -> variance -2 == USD tolerance 2 (inclusive OK)
            b2 = items["B-1002"]
            self.assertEqual(b2.variance_minor, -2)
            self.assertEqual(b2.discrepancy_code, "OK")
            self.assertEqual(b2.settlement_status, "settled")

            # B-2001 (JPY): expected 4200, billed 3800 -> UNDERBILLED / partially_settled
            b3 = items["B-2001"]
            self.assertEqual(b3.discrepancy_code, "UNDERBILLED")
            self.assertEqual(b3.settlement_status, "partially_settled")
            self.assertEqual(b3.expected_display, "4200")
            self.assertEqual(b3.billed_display, "3800")
            # growth tier fee 250 bps: 3800 * 250 / 10000 = 95
            self.assertEqual(b3.platform_fee_minor, 95)
            self.assertEqual(b3.net_payout_minor, 3705)
            self.assertEqual(b3.net_payout_display, "3705")

            # B-3001 (EUR starter): expected 1000, billed 1050 -> OVERBILLED / disputed
            # fee = half_up(1050 * 325 / 10000 = 34.125) = 34
            # holdback = half_up(1050 * 2250 / 10000 = 236.25) = 236
            b4 = items["B-3001"]
            self.assertEqual(b4.discrepancy_code, "OVERBILLED")
            self.assertEqual(b4.settlement_status, "disputed")
            self.assertEqual(b4.platform_fee_minor, 34)
            self.assertEqual(b4.holdback_minor, 236)
            self.assertEqual(b4.net_payout_minor, 780)

            # B-3002: missing ledger -> MISSING_LEDGER / pending
            b5 = items["B-3002"]
            self.assertEqual(b5.discrepancy_code, "MISSING_LEDGER")
            self.assertEqual(b5.settlement_status, "pending")
            self.assertEqual(b5.net_payout_minor, 0)

            persisted = repo.fetch_persisted_items("RUN-TEST-01")
            self.assertEqual(len(persisted), 5)
            by_id = {row["batch_id"]: row for row in persisted}
            self.assertEqual(by_id["B-1002"]["variance_minor"], -2)

    def test_voided_only_ledger_treated_as_missing_ledger(self) -> None:
        with ReconciliationRepository(self.db_path) as repo:
            repo.apply_schema(SCHEMA_PATH)
            repo.upsert_partners([Partner("P-V1", "Void Test", "growth", "JPY")])
            repo.upsert_skus([SkuCatalogItem("SKU-J1", "Cable", "JPY", 900)])
            repo.insert_batch(
                FulfillmentBatch(
                    "B-VOID-ONLY", "P-V1", "JP-OSA-1", "JPY", "2026-04-04T00:00:00Z",
                    (BatchLine("SKU-J1", 2),),
                )
            )
            repo.insert_ledger_entries(
                [LedgerEntry("L-VOID-1", "B-VOID-ONLY", "JPY", 1800, "voided", "2026-04-04T01:00:00Z")]
            )

            reconciler = Reconciler(repo, self.policy)
            snapshot = reconciler.run(run_id="RUN-VOID-01", persist=True)
            self.assertEqual(len(snapshot.items), 1)
            item = snapshot.items[0]
            self.assertEqual(item.total_billed_minor, 0)
            self.assertEqual(item.discrepancy_code, "MISSING_LEDGER")
            self.assertEqual(item.settlement_status, "pending")


if __name__ == "__main__":
    unittest.main()
""",
    "tests/test_reporter.mjs": """\
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

import { loadPolicy } from "../js_reporter/policy_client.mjs";
import {
  buildPayoutReport,
  computeBpsAmount,
  formatMinorAmount,
  renderTextDigest,
} from "../js_reporter/report_builder.mjs";
import { validateSnapshot } from "../js_reporter/validator.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const CONFIG_PATH = path.join(ROOT, "config", "policies.json");
const SCHEMA_PATH = path.join(ROOT, "db", "schema.sql");

test("policy client exposes canonical statuses, half_up rounding, and JPY exponent 0", () => {
  const policy = loadPolicy(CONFIG_PATH);
  assert.equal(policy.feeRounding, "half_up");
  assert.equal(policy.getCurrency("JPY").minorUnitExponent, 0);
  assert.equal(policy.getCurrency("USD").minorUnitExponent, 2);
  assert.equal(policy.isCanonicalStatus("partially_settled"), true);
  assert.equal(policy.isCanonicalStatus("voided"), true);
  assert.equal(policy.isCanonicalStatus("partial_settled"), false);
});

test("report builder uses half_up rounding and currency minor-unit formatting", () => {
  const policy = loadPolicy(CONFIG_PATH);
  // 1400 * 175 / 10000 = 24.5 -> 25
  assert.equal(computeBpsAmount(1400, 175), 25);
  // 1000 * 325 / 10000 = 32.5 -> 33
  assert.equal(computeBpsAmount(1000, 325), 33);
  // 2498 * 175 / 10000 = 43.715 -> 44 (Math.floor gives 43!)
  assert.equal(computeBpsAmount(2498, 175), 44);

  assert.equal(formatMinorAmount(4200, "JPY", policy), "4200");
  assert.equal(formatMinorAmount(2498, "USD", policy), "24.98");
  assert.equal(formatMinorAmount(-5, "USD", policy), "-0.05");
  assert.equal(formatMinorAmount(-9, "JPY", policy), "-9");
});

test("validator enforces canonical statuses from policy and inclusive tolerance boundary", () => {
  const policy = loadPolicy(CONFIG_PATH);
  const snapshot = {
    run_id: "RUN-UNIT-1",
    created_at: "2026-04-05T00:00:00Z",
    policy_version: policy.policyVersion,
    batch_count: 2,
    totals_by_currency: {
      USD: { total_billed_minor: 2498, net_payout_minor: 2454 },
      JPY: { total_billed_minor: 3800, net_payout_minor: 3705 },
    },
    items: [
      {
        batch_id: "B-TOL",
        partner_id: "P-1",
        partner_name: "Alpha",
        partner_tier: "enterprise",
        warehouse_code: "US-1",
        currency: "USD",
        expected_amount_minor: 2500,
        total_billed_minor: 2498,
        variance_minor: -2,
        platform_fee_minor: 44,
        holdback_minor: 0,
        net_payout_minor: 2454,
        discrepancy_code: "OK",
        settlement_status: "settled",
        expected_display: "25.00",
        billed_display: "24.98",
        net_payout_display: "24.54",
      },
      {
        batch_id: "B-PART",
        partner_id: "P-2",
        partner_name: "Kanto",
        partner_tier: "growth",
        warehouse_code: "JP-1",
        currency: "JPY",
        expected_amount_minor: 4200,
        total_billed_minor: 3800,
        variance_minor: -400,
        platform_fee_minor: 95,
        holdback_minor: 0,
        net_payout_minor: 3705,
        discrepancy_code: "UNDERBILLED",
        settlement_status: "partially_settled",
        expected_display: "4200",
        billed_display: "3800",
        net_payout_display: "3705",
      },
    ],
  };

  const result = validateSnapshot(snapshot, policy);
  assert.deepEqual(result.errors, []);
  assert.equal(result.valid, true);

  // Legacy 'partial' status must be rejected once validator reads canonical_statuses
  const invalidSnapshot = structuredClone(snapshot);
  invalidSnapshot.items[1].settlement_status = "partial";
  const badRes = validateSnapshot(invalidSnapshot, policy);
  assert.equal(badRes.valid, false);
});

test("end-to-end polyglot reconciliation from Python CLI validates and renders in Node.js", () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "meridian-e2e-"));
  try {
    const dbPath = path.join(tmpDir, "e2e.sqlite3");
    const outPath = path.join(tmpDir, "snapshot.json");

    execFileSync(
      "python3",
      [
        "-m",
        "py_service.reconciler",
        "--db",
        dbPath,
        "--schema",
        SCHEMA_PATH,
        "--config",
        CONFIG_PATH,
        "--run-id",
        "RUN-E2E-42",
        "--seed-sample",
        "--out",
        outPath,
      ],
      { cwd: ROOT, stdio: "pipe" }
    );

    const policy = loadPolicy(CONFIG_PATH);
    const snapshot = JSON.parse(fs.readFileSync(outPath, "utf8"));
    assert.equal(snapshot.batch_count, 5);

    const validation = validateSnapshot(snapshot, policy);
    assert.deepEqual(validation.errors, []);
    assert.equal(validation.valid, true);

    const report = buildPayoutReport(snapshot, policy);
    const byCurrency = Object.fromEntries(
      report.currency_summaries.map((row) => [row.currency, row])
    );

    // USD: B-1001 (billed 1400, fee 25, net 1375) + B-1002 (billed 2498, fee 44, net 2454)
    assert.equal(byCurrency.USD.total_billed_minor, 3898);
    assert.equal(byCurrency.USD.net_payout_minor, 3829);
    assert.equal(byCurrency.USD.net_payout_display, "38.29");

    // JPY: B-2001 (billed 3800, fee 95, net 3705)
    assert.equal(byCurrency.JPY.total_billed_minor, 3800);
    assert.equal(byCurrency.JPY.net_payout_minor, 3705);
    assert.equal(byCurrency.JPY.net_payout_display, "3705");

    // EUR: B-3001 (billed 1050, fee 34, holdback 236, net 780) + B-3002 (billed 0, net 0)
    assert.equal(byCurrency.EUR.total_billed_minor, 1050);
    assert.equal(byCurrency.EUR.net_payout_minor, 780);
    assert.equal(byCurrency.EUR.net_payout_display, "7.80");

    const digest = renderTextDigest(report);
    assert.match(digest, /P-GRW-02 \\| growth \\| JPY \\| 1 \\| 3800 \\| 3705/);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = workspace / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "ci@meridian-ops.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Meridian CI"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial settlement pipeline snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
