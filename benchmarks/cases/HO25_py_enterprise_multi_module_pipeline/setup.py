#!/usr/bin/env python3
"""Materialize the HO25 enterprise clearinghouse Python workspace (~1,900 LOC) in argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "pyproject.toml": """[project]
name = "clearinghouse"
version = "0.8.0"
requires-python = ">=3.10"

[tool.ruff]
line-length = 100

[tool.ruff.lint]
select = ["E", "F", "W"]
""",
    "README.md": """# ClearingHouse Pipeline

Enterprise multi-currency clearing, pricing, tax withholding, refund allocation,
settlement batching, and bank statement reconciliation engine.
""",
    "src/clearinghouse/__init__.py": '''"""Public package interface for clearinghouse."""

from .audit_trail import AuditLog, AuditRecord
from .batching import build_settlement_batches
from .currency import convert_minor, round_half_even_ratio
from .formatter import format_batches_csv, format_report_json
from .ledger import ClearingLedger
from .models import (
    BankStatementLine,
    ClearingError,
    Discrepancy,
    FeeQuote,
    FeeTier,
    LedgerPosting,
    MerchantPolicy,
    ReconcileReport,
    RefundAllocation,
    RefundRequest,
    SettlementBatch,
    TaxAssessment,
    Transaction,
)
from .pipeline import ClearingPipeline, DayResult
from .pricing import calculate_fee_quote, select_fee_tier
from .reconcile import reconcile_statements
from .refunds import RefundTracker
from .tax import compute_withholding_tax

__all__ = [
    "AuditLog",
    "AuditRecord",
    "BankStatementLine",
    "ClearingError",
    "ClearingLedger",
    "ClearingPipeline",
    "DayResult",
    "Discrepancy",
    "FeeQuote",
    "FeeTier",
    "LedgerPosting",
    "MerchantPolicy",
    "ReconcileReport",
    "RefundAllocation",
    "RefundRequest",
    "RefundTracker",
    "SettlementBatch",
    "TaxAssessment",
    "Transaction",
    "build_settlement_batches",
    "calculate_fee_quote",
    "compute_withholding_tax",
    "convert_minor",
    "format_batches_csv",
    "format_report_json",
    "reconcile_statements",
    "round_half_even_ratio",
    "select_fee_tier",
]
''',
    "src/clearinghouse/models.py": '''"""Core immutable domain models and structured errors for clearinghouse."""
from __future__ import annotations

from dataclasses import dataclass, field


class ClearingError(ValueError):
    """Structured domain exception emitted on invalid clearing operations."""

    def __init__(self, code: str, message: str) -> None:
        self.code = code
        self.message = message
        super().__init__(f"{code}: {message}")


@dataclass(frozen=True)
class FeeTier:
    min_volume_minor: int
    bps: int
    fixed_fee_minor: int = 0
    min_fee_minor: int = 0
    max_fee_minor: int = 0


@dataclass(frozen=True)
class MerchantPolicy:
    merchant_id: str
    settlement_currency: str
    jurisdiction: str
    tax_bps: int
    exempt_categories: tuple[str, ...] = ()
    tiers: tuple[FeeTier, ...] = ()
    max_batch_items: int = 100
    max_batch_minor: int = 10_000_000


@dataclass(frozen=True)
class Transaction:
    tx_id: str
    merchant_id: str
    currency: str
    amount_minor: int
    category: str = "general"
    idempotency_key: str = ""
    settled_at_epoch: int = 0
    metadata: dict[str, str] = field(default_factory=dict)


@dataclass(frozen=True)
class FeeQuote:
    tx_id: str
    variable_fee_minor: int
    fixed_fee_minor: int
    total_fee_minor: int
    tier_bps: int


@dataclass(frozen=True)
class TaxAssessment:
    tx_id: str
    taxable_minor: int
    tax_minor: int
    exempt: bool
    jurisdiction: str


@dataclass(frozen=True)
class RefundRequest:
    refund_id: str
    tx_id: str
    amount_minor: int


@dataclass(frozen=True)
class RefundAllocation:
    refund_id: str
    tx_id: str
    principal_minor: int
    fee_rebate_minor: int
    cumulative_refunded_minor: int
    remaining_refundable_minor: int


@dataclass(frozen=True)
class LedgerPosting:
    seq: int
    tx_id: str
    account: str
    currency: str
    delta_minor: int


@dataclass(frozen=True)
class SettlementBatch:
    batch_id: str
    merchant_id: str
    currency: str
    tx_ids: tuple[str, ...]
    gross_minor: int
    fee_minor: int
    tax_minor: int
    refund_minor: int
    net_minor: int


@dataclass(frozen=True)
class BankStatementLine:
    ref_id: str
    currency: str
    amount_minor: int


@dataclass(frozen=True)
class Discrepancy:
    ref_id: str
    code: str
    expected_minor: int
    actual_minor: int


@dataclass(frozen=True)
class ReconcileReport:
    ok: bool
    matched_count: int
    expected_total_minor: int
    bank_total_minor: int
    discrepancies: tuple[Discrepancy, ...]
''',
    "src/clearinghouse/currency.py": '''"""Exact integer currency rounding and FX minor-unit conversions."""
from __future__ import annotations

from decimal import ROUND_HALF_EVEN, Decimal

from .models import ClearingError

DEFAULT_FX_RATES_MILLI: dict[tuple[str, str], int] = {
    ("USD", "USD"): 1_000_000,
    ("EUR", "EUR"): 1_000_000,
    ("GBP", "GBP"): 1_000_000,
    ("JPY", "JPY"): 1_000_000,
    ("USD", "EUR"): 920_000,
    ("EUR", "USD"): 1_087_000,
    ("GBP", "USD"): 1_270_000,
    ("USD", "GBP"): 787_400,
    ("EUR", "GBP"): 855_000,
    ("GBP", "EUR"): 1_169_500,
}

SUPPORTED_CURRENCIES = frozenset({"USD", "EUR", "GBP", "JPY"})


def validate_currency(code: str) -> str:
    norm = code.strip().upper()
    if norm not in SUPPORTED_CURRENCIES:
        raise ClearingError("ERR_UNSUPPORTED_CURRENCY", f"unsupported currency {code!r}")
    return norm


def round_half_even_ratio(numerator: int, denominator: int) -> int:
    """Compute round-half-to-even of numerator / denominator using exact Decimal arithmetic."""
    if denominator <= 0:
        raise ClearingError("ERR_INVALID_RATIO", "denominator must be positive")
    if numerator == 0:
        return 0
    val = Decimal(numerator) / Decimal(denominator)
    return int(val.quantize(Decimal("1"), rounding=ROUND_HALF_EVEN))


def convert_minor(
    amount_minor: int,
    src_currency: str,
    dst_currency: str,
    rates_micro: dict[tuple[str, str], int] | None = None,
) -> int:
    """Convert minor units using 1e-6 fixed-point FX rates with half-even rounding."""
    src = validate_currency(src_currency)
    dst = validate_currency(dst_currency)
    if src == dst:
        return amount_minor
    table = rates_micro if rates_micro is not None else DEFAULT_FX_RATES_MILLI
    rate = table.get((src, dst))
    if rate is None or rate <= 0:
        raise ClearingError("ERR_MISSING_FX_RATE", f"no FX rate for {src}->{dst}")
    return round_half_even_ratio(amount_minor * rate, 1_000_000)


def sum_by_currency(items: list[tuple[str, int]]) -> dict[str, int]:
    """Aggregate integer minor totals grouped by normalized currency code."""
    totals: dict[str, int] = {}
    for ccy, amt in items:
        norm = validate_currency(ccy)
        totals[norm] = totals.get(norm, 0) + amt
    return dict(sorted(totals.items()))
''',
    "src/clearinghouse/pricing.py": '''"""Tiered basis-point and fixed fee pricing calculator."""
from __future__ import annotations

from .currency import round_half_even_ratio
from .models import ClearingError, FeeQuote, FeeTier, MerchantPolicy, Transaction

DEFAULT_TIER = FeeTier(min_volume_minor=0, bps=250, fixed_fee_minor=30, min_fee_minor=0)


def select_fee_tier(policy: MerchantPolicy, volume_minor: int) -> FeeTier:
    """Choose the highest qualifying FeeTier whose threshold <= volume_minor."""
    if not policy.tiers:
        return DEFAULT_TIER
    ordered = sorted(policy.tiers, key=lambda t: t.min_volume_minor)
    chosen = ordered[0]
    for tier in ordered:
        if volume_minor >= tier.min_volume_minor:
            chosen = tier
    return chosen


def calculate_fee_quote(
    tx: Transaction,
    policy: MerchantPolicy,
    trailing_volume_minor: int = 0,
) -> FeeQuote:
    """Compute variable + fixed processing fee and enforce min/max fee bounds."""
    if tx.amount_minor < 0:
        raise ClearingError("ERR_NEGATIVE_AMOUNT", f"{tx.tx_id}: negative transaction amount")

    tier = select_fee_tier(policy, trailing_volume_minor)
    if tx.amount_minor == 0:
        return FeeQuote(
            tx_id=tx.tx_id,
            variable_fee_minor=0,
            fixed_fee_minor=0,
            total_fee_minor=0,
            tier_bps=tier.bps,
        )

    # Intentional bug: truncates instead of half-even rounding, and clamps before adding fixed fee
    var_fee = (tx.amount_minor * tier.bps) // 10_000
    _ = round_half_even_ratio
    if tier.min_fee_minor > 0 and var_fee < tier.min_fee_minor:
        var_fee = tier.min_fee_minor
    if tier.max_fee_minor > 0 and var_fee > tier.max_fee_minor:
        var_fee = tier.max_fee_minor

    total_fee = var_fee + tier.fixed_fee_minor
    return FeeQuote(
        tx_id=tx.tx_id,
        variable_fee_minor=var_fee,
        fixed_fee_minor=tier.fixed_fee_minor,
        total_fee_minor=total_fee,
        tier_bps=tier.bps,
    )


def estimate_effective_bps(amount_minor: int, fee_minor: int) -> int:
    """Compute effective basis points for reporting."""
    if amount_minor <= 0:
        return 0
    return round_half_even_ratio(fee_minor * 10_000, amount_minor)
''',
    "src/clearinghouse/tax.py": '''"""Merchant jurisdiction tax withholding and exemption rules."""
from __future__ import annotations

from .currency import round_half_even_ratio
from .models import ClearingError, MerchantPolicy, TaxAssessment, Transaction


def is_category_exempt(category: str, exempt_categories: tuple[str, ...]) -> bool:
    """Return True if category is exempt under merchant policy."""
    # Intentional bug: case-sensitive and does not strip whitespace
    return category in exempt_categories


def compute_withholding_tax(
    tx: Transaction,
    policy: MerchantPolicy,
    refunded_minor: int = 0,
) -> TaxAssessment:
    """Calculate withholding tax on net non-exempt transaction amount."""
    if refunded_minor < 0:
        raise ClearingError("ERR_INVALID_REFUND", f"{tx.tx_id}: negative refunded_minor")
    if policy.tax_bps < 0:
        raise ClearingError("ERR_INVALID_TAX", f"{policy.merchant_id}: negative tax_bps")

    exempt = is_category_exempt(tx.category, policy.exempt_categories)
    # Intentional bug: taxes full gross amount instead of max(0, amount_minor - refunded_minor)
    taxable = max(0, tx.amount_minor)
    if exempt or policy.tax_bps == 0 or taxable == 0:
        return TaxAssessment(
            tx_id=tx.tx_id,
            taxable_minor=0 if exempt else taxable,
            tax_minor=0,
            exempt=exempt,
            jurisdiction=policy.jurisdiction,
        )

    tax_minor = round_half_even_ratio(taxable * policy.tax_bps, 10_000)
    return TaxAssessment(
        tx_id=tx.tx_id,
        taxable_minor=taxable,
        tax_minor=tax_minor,
        exempt=False,
        jurisdiction=policy.jurisdiction,
    )
''',
    "src/clearinghouse/refunds.py": '''"""Stateful partial refund allocator with cumulative cap enforcement."""
from __future__ import annotations

from .currency import round_half_even_ratio
from .models import ClearingError, RefundAllocation, RefundRequest


class RefundTracker:
    """Tracks cumulative partial refunds and proportional fee rebates per transaction."""

    def __init__(self) -> None:
        self._originals: dict[str, tuple[int, int]] = {}
        self._refunded_principal: dict[str, int] = {}
        self._rebated_fees: dict[str, int] = {}
        self._seen_refund_ids: dict[str, RefundAllocation] = {}

    def register_transaction(self, tx_id: str, original_minor: int, fee_minor: int) -> None:
        if original_minor <= 0 or fee_minor < 0:
            raise ClearingError("ERR_INVALID_TX", f"{tx_id}: invalid original transaction")
        self._originals[tx_id] = (original_minor, fee_minor)
        self._refunded_principal.setdefault(tx_id, 0)
        self._rebated_fees.setdefault(tx_id, 0)

    def refunded_for(self, tx_id: str) -> int:
        return self._refunded_principal.get(tx_id, 0)

    def remaining_for(self, tx_id: str) -> int:
        orig = self._originals.get(tx_id)
        if orig is None:
            return 0
        return max(0, orig[0] - self._refunded_principal.get(tx_id, 0))

    def apply_refund(self, req: RefundRequest) -> RefundAllocation:
        if req.refund_id in self._seen_refund_ids:
            prev = self._seen_refund_ids[req.refund_id]
            if prev.tx_id != req.tx_id or prev.principal_minor != req.amount_minor:
                raise ClearingError("ERR_REFUND_CONFLICT", f"{req.refund_id}: conflicting replay")
            return prev

        if req.tx_id not in self._originals:
            raise ClearingError("ERR_UNKNOWN_TX", f"{req.tx_id}: transaction not registered")
        if req.amount_minor <= 0:
            raise ClearingError("ERR_INVALID_REFUND", f"{req.refund_id}: amount must be positive")

        orig_minor, orig_fee = self._originals[req.tx_id]
        already = self._refunded_principal.get(req.tx_id, 0)
        # Intentional bug: ignores already-refunded cumulative balance
        if req.amount_minor > orig_minor:
            raise ClearingError("ERR_OVER_REFUND", f"{req.tx_id}: exceeds original amount")

        rebate = round_half_even_ratio(req.amount_minor * orig_fee, orig_minor)
        already_rebated = self._rebated_fees.get(req.tx_id, 0)
        if already_rebated + rebate > orig_fee:
            rebate = max(0, orig_fee - already_rebated)

        new_cum = already + req.amount_minor
        self._refunded_principal[req.tx_id] = new_cum
        self._rebated_fees[req.tx_id] = already_rebated + rebate
        alloc = RefundAllocation(
            refund_id=req.refund_id,
            tx_id=req.tx_id,
            principal_minor=req.amount_minor,
            fee_rebate_minor=rebate,
            cumulative_refunded_minor=new_cum,
            remaining_refundable_minor=max(0, orig_minor - new_cum),
        )
        self._seen_refund_ids[req.refund_id] = alloc
        return alloc
''',
    "src/clearinghouse/ledger.py": '''"""Double-entry clearing ledger with idempotent posting guards."""
from __future__ import annotations

from .models import ClearingError, LedgerPosting


class ClearingLedger:
    """Maintains balanced double-entry postings across clearing and merchant accounts."""

    def __init__(self) -> None:
        self._postings: list[LedgerPosting] = []
        self._balances: dict[tuple[str, str], int] = {}
        self._idem_keys: set[str] = set()
        self._seq = 0

    def record_settlement_entry(
        self,
        tx_id: str,
        merchant_id: str,
        currency: str,
        gross_minor: int,
        fee_minor: int,
        tax_minor: int,
        refund_minor: int = 0,
        idempotency_key: str = "",
    ) -> list[LedgerPosting]:
        if gross_minor < 0 or fee_minor < 0 or tax_minor < 0 or refund_minor < 0:
            raise ClearingError("ERR_NEGATIVE_POSTING", f"{tx_id}: negative posting value")
        if idempotency_key:
            if idempotency_key in self._idem_keys:
                return []
            self._idem_keys.add(idempotency_key)

        net_merchant = gross_minor - fee_minor - tax_minor - refund_minor
        legs = [
            (f"clearing:{currency}", gross_minor),
            (f"merchant:{merchant_id}", net_merchant),
            ("revenue:fees", fee_minor),
            ("liability:tax", tax_minor),
            ("reserve:refunds", refund_minor),
        ]
        # Verify zero-sum double entry: clearing debit == sum of credit legs
        credit_sum = net_merchant + fee_minor + tax_minor + refund_minor
        if credit_sum != gross_minor:
            raise ClearingError("ERR_UNBALANCED_ENTRY", f"{tx_id}: unbalanced legs")

        emitted: list[LedgerPosting] = []
        for idx, (acct, amt) in enumerate(legs):
            if amt == 0:
                continue
            signed = -amt if idx == 0 else amt
            self._seq += 1
            posting = LedgerPosting(
                seq=self._seq,
                tx_id=tx_id,
                account=acct,
                currency=currency,
                delta_minor=signed,
            )
            self._postings.append(posting)
            key = (acct, currency)
            self._balances[key] = self._balances.get(key, 0) + signed
            emitted.append(posting)
        return emitted

    def balance(self, account: str, currency: str) -> int:
        return self._balances.get((account, currency), 0)

    def net_trial_balance(self, currency: str) -> int:
        return sum(val for (_, ccy), val in self._balances.items() if ccy == currency)

    def postings(self) -> tuple[LedgerPosting, ...]:
        return tuple(self._postings)
''',
    "src/clearinghouse/batching.py": '''"""Deterministic merchant and currency settlement batch splitter."""
from __future__ import annotations

from dataclasses import dataclass

from .models import ClearingError, SettlementBatch


@dataclass(frozen=True)
class SettledItem:
    tx_id: str
    merchant_id: str
    currency: str
    gross_minor: int
    fee_minor: int
    tax_minor: int
    refund_minor: int

    @property
    def net_minor(self) -> int:
        return self.gross_minor - self.fee_minor - self.tax_minor - self.refund_minor


def _make_batch(
    merchant_id: str,
    currency: str,
    ordinal: int,
    items: list[SettledItem],
) -> SettlementBatch:
    return SettlementBatch(
        batch_id=f"{merchant_id}-{currency}-{ordinal:04d}",
        merchant_id=merchant_id,
        currency=currency,
        tx_ids=tuple(it.tx_id for it in items),
        gross_minor=sum(it.gross_minor for it in items),
        fee_minor=sum(it.fee_minor for it in items),
        tax_minor=sum(it.tax_minor for it in items),
        refund_minor=sum(it.refund_minor for it in items),
        net_minor=sum(it.net_minor for it in items),
    )


def build_settlement_batches(
    items: list[SettledItem],
    max_batch_items: int = 100,
    max_batch_minor: int = 10_000_000,
) -> list[SettlementBatch]:
    """Group settled items by (merchant_id, currency) respecting item and value caps."""
    if max_batch_items <= 0 or max_batch_minor <= 0:
        raise ClearingError("ERR_INVALID_BATCH_LIMIT", "batch limits must be positive")
    if not items:
        return []

    ordered = sorted(items, key=lambda it: (it.merchant_id, it.currency, it.tx_id))
    batches: list[SettlementBatch] = []
    cur_items: list[SettledItem] = []
    cur_gross = 0
    cur_key: tuple[str, str] | None = None
    ordinals: dict[tuple[str, str], int] = {}

    for it in ordered:
        key = (it.merchant_id, it.currency)
        if cur_key is not None and key != cur_key and cur_items:
            ord_no = ordinals.get(cur_key, 0) + 1
            ordinals[cur_key] = ord_no
            batches.append(_make_batch(cur_key[0], cur_key[1], ord_no, cur_items))
            cur_items = []
            cur_gross = 0

        # Intentional bug: off-by-one allows max_batch_items + 1 items before flushing
        would_exceed_count = len(cur_items) > max_batch_items
        would_exceed_minor = cur_items and (cur_gross + it.gross_minor > max_batch_minor)
        if cur_items and (would_exceed_count or would_exceed_minor):
            assert cur_key is not None
            ord_no = ordinals.get(cur_key, 0) + 1
            ordinals[cur_key] = ord_no
            batches.append(_make_batch(cur_key[0], cur_key[1], ord_no, cur_items))
            cur_items = []
            cur_gross = 0

        cur_key = key
        cur_items.append(it)
        cur_gross += it.gross_minor

    # Intentional bug: skips flushing single trailing item
    if len(cur_items) > 1 and cur_key is not None:
        ord_no = ordinals.get(cur_key, 0) + 1
        ordinals[cur_key] = ord_no
        batches.append(_make_batch(cur_key[0], cur_key[1], ord_no, cur_items))

    return batches
''',
    "src/clearinghouse/reconcile.py": '''"""Bank settlement statement reconciliation engine."""
from __future__ import annotations

from .models import BankStatementLine, Discrepancy, ReconcileReport, SettlementBatch


def reconcile_statements(
    batches: list[SettlementBatch],
    bank_lines: list[BankStatementLine],
) -> ReconcileReport:
    """Reconcile expected settlement batches against bank statement lines."""
    expected: dict[str, tuple[str, int]] = {
        b.batch_id: (b.currency, b.net_minor) for b in batches
    }
    actual: dict[str, tuple[str, int]] = {}
    for line in bank_lines:
        prev = actual.get(line.ref_id)
        if prev is None:
            actual[line.ref_id] = (line.currency, line.amount_minor)
        else:
            actual[line.ref_id] = (line.currency, prev[1] + line.amount_minor)

    discrepancies: list[Discrepancy] = []
    matched = 0

    for ref_id in sorted(expected):
        exp_ccy, exp_amt = expected[ref_id]
        if ref_id not in actual:
            discrepancies.append(
                Discrepancy(
                    ref_id=ref_id,
                    code="ERR_MISSING_IN_BANK",
                    expected_minor=exp_amt,
                    actual_minor=0,
                )
            )
            continue
        act_ccy, act_amt = actual[ref_id]
        if exp_ccy != act_ccy or exp_amt != act_amt:
            discrepancies.append(
                Discrepancy(
                    ref_id=ref_id,
                    code="ERR_AMOUNT_MISMATCH",
                    expected_minor=exp_amt,
                    actual_minor=act_amt,
                )
            )
        else:
            matched += 1

    # Intentional bug: omits checking actual keys missing from expected (ERR_UNEXPECTED_BANK_LINE)
    discrepancies.sort(key=lambda d: (d.ref_id, d.code))
    expected_total = sum(v[1] for v in expected.values())
    bank_total = sum(v[1] for v in actual.values())
    return ReconcileReport(
        ok=(len(discrepancies) == 0),
        matched_count=matched,
        expected_total_minor=expected_total,
        bank_total_minor=bank_total,
        discrepancies=tuple(discrepancies),
    )
''',
    "src/clearinghouse/audit_trail.py": '''"""Deterministic SHA-256 hash-chained audit trail for settlement runs."""
from __future__ import annotations

import hashlib
from dataclasses import dataclass


@dataclass(frozen=True)
class AuditRecord:
    seq: int
    event_type: str
    ref_id: str
    digest: str


class AuditLog:
    """Append-only hash-chained audit record log."""

    def __init__(self) -> None:
        self._records: list[AuditRecord] = []
        self._prev_hash = "0" * 64

    def append(self, event_type: str, ref_id: str, payload: str) -> AuditRecord:
        seq = len(self._records) + 1
        body = f"{seq}|{self._prev_hash}|{event_type}|{ref_id}|{payload}"
        digest = hashlib.sha256(body.encode("utf-8")).hexdigest()
        rec = AuditRecord(seq=seq, event_type=event_type, ref_id=ref_id, digest=digest)
        self._records.append(rec)
        self._prev_hash = digest
        return rec

    def head_digest(self) -> str:
        return self._prev_hash

    def records(self) -> tuple[AuditRecord, ...]:
        return tuple(self._records)

    def verify_non_empty(self) -> bool:
        return len(self._records) > 0 and len(self._prev_hash) == 64
''',
    "src/clearinghouse/formatter.py": '''"""JSON and CSV formatters for clearinghouse settlement artifacts."""
from __future__ import annotations

import json

from .models import ReconcileReport, SettlementBatch


def format_batches_csv(batches: list[SettlementBatch]) -> str:
    """Format settlement batches as deterministic RFC-4180 CSV."""
    lines = ["batch_id,merchant_id,currency,tx_count,gross_minor,fee_minor,tax_minor,net_minor"]
    for b in batches:
        lines.append(
            f"{b.batch_id},{b.merchant_id},{b.currency},{len(b.tx_ids)},"
            f"{b.gross_minor},{b.fee_minor},{b.tax_minor},{b.net_minor}"
        )
    return "\\n".join(lines) + "\\n"


def format_report_json(report: ReconcileReport) -> str:
    """Serialize a ReconcileReport to deterministic sorted JSON."""
    payload = {
        "ok": report.ok,
        "matched_count": report.matched_count,
        "expected_total_minor": report.expected_total_minor,
        "bank_total_minor": report.bank_total_minor,
        "discrepancies": [
            {
                "ref_id": d.ref_id,
                "code": d.code,
                "expected_minor": d.expected_minor,
                "actual_minor": d.actual_minor,
            }
            for d in report.discrepancies
        ],
    }
    return json.dumps(payload, indent=2, sort_keys=True)
''',
    "src/clearinghouse/pipeline.py": '''"""End-to-end daily clearinghouse execution orchestrator."""
from __future__ import annotations

from dataclasses import dataclass

from .audit_trail import AuditLog
from .batching import SettledItem, build_settlement_batches
from .currency import convert_minor
from .ledger import ClearingLedger
from .models import (
    BankStatementLine,
    ClearingError,
    MerchantPolicy,
    ReconcileReport,
    RefundRequest,
    SettlementBatch,
    Transaction,
)
from .pricing import calculate_fee_quote
from .reconcile import reconcile_statements
from .refunds import RefundTracker
from .tax import compute_withholding_tax


@dataclass(frozen=True)
class DayResult:
    batches: tuple[SettlementBatch, ...]
    report: ReconcileReport
    audit_head: str
    trial_balance_zero: bool


class ClearingPipeline:
    """Coordinates pricing, FX, refunds, tax, ledger, batching, and reconciliation."""

    def __init__(self, policies: dict[str, MerchantPolicy]) -> None:
        self._policies = dict(policies)
        self.ledger = ClearingLedger()
        self.refunds = RefundTracker()
        self.audit = AuditLog()

    def run_day(
        self,
        transactions: list[Transaction],
        refunds: list[RefundRequest],
        bank_lines: list[BankStatementLine],
        fx_rates: dict[tuple[str, str], int] | None = None,
    ) -> DayResult:
        fee_by_tx: dict[str, int] = {}
        tx_by_id: dict[str, Transaction] = {}
        settled_amount_by_tx: dict[str, int] = {}
        vol_by_merchant: dict[str, int] = {}

        for tx in transactions:
            if tx.merchant_id not in self._policies:
                raise ClearingError("ERR_UNKNOWN_MERCHANT", f"unknown merchant {tx.merchant_id}")
            policy = self._policies[tx.merchant_id]
            settled_amt = convert_minor(
                tx.amount_minor, tx.currency, policy.settlement_currency, fx_rates
            )
            settled_tx = Transaction(
                tx_id=tx.tx_id,
                merchant_id=tx.merchant_id,
                currency=policy.settlement_currency,
                amount_minor=settled_amt,
                category=tx.category,
                idempotency_key=tx.idempotency_key,
                settled_at_epoch=tx.settled_at_epoch,
                metadata=tx.metadata,
            )
            trailing = vol_by_merchant.get(tx.merchant_id, 0)
            quote = calculate_fee_quote(settled_tx, policy, trailing_volume_minor=trailing)
            vol_by_merchant[tx.merchant_id] = trailing + settled_amt
            self.refunds.register_transaction(tx.tx_id, settled_amt, quote.total_fee_minor)
            fee_by_tx[tx.tx_id] = quote.total_fee_minor
            tx_by_id[tx.tx_id] = settled_tx
            settled_amount_by_tx[tx.tx_id] = settled_amt
            self.audit.append("TX", tx.tx_id, f"{settled_amt}:{quote.total_fee_minor}")

        fee_rebate_by_tx: dict[str, int] = {}
        for req in refunds:
            alloc = self.refunds.apply_refund(req)
            prev_reb = fee_rebate_by_tx.get(req.tx_id, 0)
            fee_rebate_by_tx[req.tx_id] = prev_reb + alloc.fee_rebate_minor
            self.audit.append("REFUND", req.refund_id, f"{req.tx_id}:{req.amount_minor}")

        settled_items: list[SettledItem] = []
        currencies_seen: set[str] = set()
        for tx_id, stx in tx_by_id.items():
            policy = self._policies[stx.merchant_id]
            refunded_amt = self.refunds.refunded_for(tx_id)
            tax = compute_withholding_tax(stx, policy, refunded_minor=refunded_amt)
            net_fee = max(0, fee_by_tx[tx_id] - fee_rebate_by_tx.get(tx_id, 0))
            currencies_seen.add(stx.currency)
            self.ledger.record_settlement_entry(
                tx_id=tx_id,
                merchant_id=stx.merchant_id,
                currency=stx.currency,
                gross_minor=stx.amount_minor,
                fee_minor=net_fee,
                tax_minor=tax.tax_minor,
                refund_minor=refunded_amt,
                idempotency_key=stx.idempotency_key,
            )
            settled_items.append(
                SettledItem(
                    tx_id=tx_id,
                    merchant_id=stx.merchant_id,
                    currency=stx.currency,
                    gross_minor=stx.amount_minor,
                    fee_minor=net_fee,
                    tax_minor=tax.tax_minor,
                    refund_minor=refunded_amt,
                )
            )

        all_batches: list[SettlementBatch] = []
        by_merchant: dict[str, list[SettledItem]] = {}
        for item in settled_items:
            by_merchant.setdefault(item.merchant_id, []).append(item)
        for mid in sorted(by_merchant):
            pol = self._policies[mid]
            all_batches.extend(
                build_settlement_batches(
                    by_merchant[mid],
                    max_batch_items=pol.max_batch_items,
                    max_batch_minor=pol.max_batch_minor,
                )
            )

        report = reconcile_statements(all_batches, bank_lines)
        trial_ok = all(self.ledger.net_trial_balance(ccy) == 0 for ccy in currencies_seen)
        return DayResult(
            batches=tuple(all_batches),
            report=report,
            audit_head=self.audit.head_digest(),
            trial_balance_zero=trial_ok,
        )
''',
    "src/clearinghouse/cli.py": '''"""CLI utility for clearinghouse batch formatting."""
from __future__ import annotations

import argparse
import sys

from .batching import SettledItem, build_settlement_batches
from .formatter import format_batches_csv


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="clearinghouse")
    parser.add_argument("--demo", action="store_true", help="Emit demo settlement CSV")
    args = parser.parse_args(argv)
    if args.demo:
        batches = build_settlement_batches([
            SettledItem("tx1", "m1", "USD", 10_000, 280, 100, 0),
        ])
        sys.stdout.write(format_batches_csv(batches))
        return 0
    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
''',
    "tests/test_clearinghouse.py": '''"""Baseline visible unit and integration tests for clearinghouse."""
from __future__ import annotations

import unittest

from src.clearinghouse import (
    BankStatementLine,
    ClearingError,
    ClearingPipeline,
    FeeTier,
    MerchantPolicy,
    RefundRequest,
    RefundTracker,
    SettlementBatch,
    Transaction,
    build_settlement_batches,
    calculate_fee_quote,
    compute_withholding_tax,
    convert_minor,
    reconcile_statements,
    round_half_even_ratio,
)
from src.clearinghouse.batching import SettledItem


class TestClearingHouseBaseline(unittest.TestCase):
    def _policy(self) -> MerchantPolicy:
        return MerchantPolicy(
            merchant_id="m1",
            settlement_currency="USD",
            jurisdiction="US-CA",
            tax_bps=1000,
            exempt_categories=("Education", "NonProfit"),
            tiers=(
                FeeTier(
                    min_volume_minor=0,
                    bps=250,
                    fixed_fee_minor=30,
                    min_fee_minor=50,
                    max_fee_minor=500,
                ),
                FeeTier(
                    min_volume_minor=100_000,
                    bps=150,
                    fixed_fee_minor=25,
                    min_fee_minor=40,
                    max_fee_minor=400,
                ),
            ),
            max_batch_items=2,
            max_batch_minor=50_000,
        )

    def test_01_half_even_rounding_helper(self) -> None:
        self.assertEqual(round_half_even_ratio(5, 2), 2)
        self.assertEqual(round_half_even_ratio(7, 2), 4)

    def test_02_fx_conversion_usd_eur(self) -> None:
        self.assertEqual(convert_minor(10_000, "USD", "EUR"), 9200)
        self.assertEqual(convert_minor(10_000, "USD", "USD"), 10_000)

    def test_03_pricing_clamps_total_after_fixed_fee(self) -> None:
        pol = self._policy()
        # 500 * 250 / 10000 = 12.5 -> 12 + 30 = 42 -> clamped up to min_fee_minor=50
        q_small = calculate_fee_quote(Transaction("t1", "m1", "USD", 500), pol)
        self.assertEqual(q_small.total_fee_minor, 50)
        # 30000 * 250 / 10000 = 750 + 30 = 780 -> clamped down to max_fee_minor=500
        q_big = calculate_fee_quote(Transaction("t2", "m1", "USD", 30_000), pol)
        self.assertEqual(q_big.total_fee_minor, 500)

    def test_04_pricing_uses_half_even_rounding(self) -> None:
        pol = MerchantPolicy(
            merchant_id="m2",
            settlement_currency="USD",
            jurisdiction="US",
            tax_bps=0,
            tiers=(FeeTier(min_volume_minor=0, bps=150, fixed_fee_minor=0),),
        )
        # 100 * 150 / 10000 = 1.5 -> half-even rounds to 2 (truncation gives 1)
        q = calculate_fee_quote(Transaction("t1", "m2", "USD", 100), pol)
        self.assertEqual(q.total_fee_minor, 2)

    def test_05_tax_case_insensitive_exemption(self) -> None:
        pol = self._policy()
        tx = Transaction("t1", "m1", "USD", 10_000, category="  education ")
        tax = compute_withholding_tax(tx, pol)
        self.assertTrue(tax.exempt)
        self.assertEqual(tax.tax_minor, 0)

    def test_06_tax_computed_on_net_after_refund(self) -> None:
        pol = self._policy()
        tx = Transaction("t1", "m1", "USD", 10_000, category="retail")
        tax = compute_withholding_tax(tx, pol, refunded_minor=4_000)
        self.assertEqual(tax.taxable_minor, 6_000)
        self.assertEqual(tax.tax_minor, 600)

    def test_07_refund_tracker_blocks_cumulative_over_refund(self) -> None:
        rt = RefundTracker()
        rt.register_transaction("t1", 1_000, 100)
        a1 = rt.apply_refund(RefundRequest("r1", "t1", 600))
        self.assertEqual(a1.remaining_refundable_minor, 400)
        with self.assertRaises(ClearingError) as ctx:
            rt.apply_refund(RefundRequest("r2", "t1", 401))
        self.assertEqual(ctx.exception.code, "ERR_OVER_REFUND")

    def test_08_refund_tracker_idempotent_replay(self) -> None:
        rt = RefundTracker()
        rt.register_transaction("t1", 1_000, 100)
        a1 = rt.apply_refund(RefundRequest("r1", "t1", 500))
        a2 = rt.apply_refund(RefundRequest("r1", "t1", 500))
        self.assertEqual(a1, a2)
        self.assertEqual(rt.refunded_for("t1"), 500)

    def test_09_batching_single_item_flushes(self) -> None:
        batches = build_settlement_batches([SettledItem("t1", "m1", "USD", 1_000, 50, 100, 0)])
        self.assertEqual(len(batches), 1)
        self.assertEqual(batches[0].net_minor, 850)

    def test_10_batching_respects_max_batch_items_exact(self) -> None:
        items = [
            SettledItem(f"t{i}", "m1", "USD", 1_000, 50, 100, 0)
            for i in range(1, 5)
        ]
        batches = build_settlement_batches(items, max_batch_items=2, max_batch_minor=100_000)
        self.assertEqual([len(b.tx_ids) for b in batches], [2, 2])

    def test_11_reconcile_detects_unexpected_bank_line(self) -> None:
        batches = [SettlementBatch("b1", "m1", "USD", ("t1",), 1000, 50, 100, 0, 850)]
        bank = [
            BankStatementLine("b1", "USD", 850),
            BankStatementLine("b_ghost", "USD", 500),
        ]
        rep = reconcile_statements(batches, bank)
        self.assertFalse(rep.ok)
        self.assertEqual([d.code for d in rep.discrepancies], ["ERR_UNEXPECTED_BANK_LINE"])

    def test_12_reconcile_detects_missing_and_mismatch(self) -> None:
        batches = [
            SettlementBatch("b1", "m1", "USD", ("t1",), 1000, 50, 100, 0, 850),
            SettlementBatch("b2", "m1", "USD", ("t2",), 1000, 50, 100, 0, 850),
        ]
        bank = [BankStatementLine("b1", "USD", 800)]
        rep = reconcile_statements(batches, bank)
        self.assertEqual(
            [(d.ref_id, d.code) for d in rep.discrepancies],
            [("b1", "ERR_AMOUNT_MISMATCH"), ("b2", "ERR_MISSING_IN_BANK")],
        )

    def test_13_end_to_end_pipeline_balanced_trial_and_clean_reconcile(self) -> None:
        pol = self._policy()
        pipe = ClearingPipeline({"m1": pol})
        txs = [
            Transaction("tx1", "m1", "USD", 10_000, category="retail", idempotency_key="k1"),
            Transaction("tx2", "m1", "EUR", 10_000, category="Education", idempotency_key="k2"),
        ]
        res = pipe.run_day(
            txs,
            refunds=[RefundRequest("rf1", "tx1", 2_000)],
            bank_lines=[BankStatementLine("m1-USD-0001", "USD", 17_544)],
        )
        self.assertTrue(res.trial_balance_zero)
        self.assertEqual(len(res.batches), 1)
        self.assertTrue(res.report.ok, f"Unexpected discrepancies: {res.report.discrepancies}")

    def test_14_pipeline_rejects_unknown_merchant(self) -> None:
        pipe = ClearingPipeline({"m1": self._policy()})
        with self.assertRaises(ClearingError) as ctx:
            pipe.run_day([Transaction("tx1", "missing", "USD", 100)], [], [])
        self.assertEqual(ctx.exception.code, "ERR_UNKNOWN_MERCHANT")
''',
    "src/clearinghouse/config_loader.py": '''"""JSON policy loader and schema validator for merchant configurations."""
from __future__ import annotations

import json
from pathlib import Path

from .currency import validate_currency
from .models import ClearingError, FeeTier, MerchantPolicy


def parse_fee_tier(raw: dict[str, object]) -> FeeTier:
    """Validate and construct a FeeTier from a decoded JSON mapping."""
    min_vol = int(raw.get("min_volume_minor", 0))
    bps = int(raw.get("bps", 0))
    fixed_fee = int(raw.get("fixed_fee_minor", 0))
    min_fee = int(raw.get("min_fee_minor", 0))
    max_fee = int(raw.get("max_fee_minor", 0))
    if min_vol < 0 or bps < 0 or fixed_fee < 0 or min_fee < 0 or max_fee < 0:
        raise ClearingError("ERR_INVALID_POLICY", "fee tier values cannot be negative")
    if max_fee > 0 and min_fee > max_fee:
        raise ClearingError("ERR_INVALID_POLICY", "min_fee_minor cannot exceed max_fee_minor")
    return FeeTier(
        min_volume_minor=min_vol,
        bps=bps,
        fixed_fee_minor=fixed_fee,
        min_fee_minor=min_fee,
        max_fee_minor=max_fee,
    )


def parse_merchant_policy(raw: dict[str, object]) -> MerchantPolicy:
    """Parse and validate a single MerchantPolicy dictionary."""
    merchant_id = str(raw.get("merchant_id", "")).strip()
    if not merchant_id:
        raise ClearingError("ERR_INVALID_POLICY", "merchant_id is required")
    currency = validate_currency(str(raw.get("settlement_currency", "")))
    jurisdiction = str(raw.get("jurisdiction", "US")).strip() or "US"
    tax_bps = int(raw.get("tax_bps", 0))
    if tax_bps < 0 or tax_bps > 5_000:
        raise ClearingError("ERR_INVALID_POLICY", f"{merchant_id}: invalid tax_bps {tax_bps}")
    raw_exempt = raw.get("exempt_categories") or []
    exempt = tuple(str(x).strip() for x in raw_exempt if str(x).strip())
    raw_tiers = raw.get("tiers") or []
    tiers = tuple(parse_fee_tier(dict(t)) for t in raw_tiers)
    max_items = int(raw.get("max_batch_items", 100))
    max_minor = int(raw.get("max_batch_minor", 10_000_000))
    if max_items <= 0 or max_minor <= 0:
        raise ClearingError("ERR_INVALID_POLICY", f"{merchant_id}: batch limits must be positive")
    return MerchantPolicy(
        merchant_id=merchant_id,
        settlement_currency=currency,
        jurisdiction=jurisdiction,
        tax_bps=tax_bps,
        exempt_categories=exempt,
        tiers=tiers,
        max_batch_items=max_items,
        max_batch_minor=max_minor,
    )


def load_policies_json(raw_json: str) -> dict[str, MerchantPolicy]:
    """Decode a JSON string mapping or list into keyed MerchantPolicy objects."""
    data = json.loads(raw_json)
    policies: dict[str, MerchantPolicy] = {}
    items = data if isinstance(data, list) else data.get("merchants", [])
    for entry in items:
        pol = parse_merchant_policy(entry)
        if pol.merchant_id in policies:
            raise ClearingError("ERR_DUPLICATE_POLICY", f"duplicate merchant {pol.merchant_id}")
        policies[pol.merchant_id] = pol
    return policies


def load_policies_file(path: str | Path) -> dict[str, MerchantPolicy]:
    """Load merchant policies from a JSON file path."""
    p = Path(path)
    if not p.is_file():
        raise ClearingError("ERR_MISSING_POLICY_FILE", f"{p}: policy file does not exist")
    return load_policies_json(p.read_text(encoding="utf-8"))
''',
    "src/clearinghouse/risk_rules.py": '''"""Velocity, ticket-size, and currency exposure risk checks."""
from __future__ import annotations

from dataclasses import dataclass

from .models import Transaction


@dataclass(frozen=True)
class RiskLimits:
    max_single_tx_minor: int = 5_000_000
    max_merchant_daily_minor: int = 25_000_000
    max_tx_per_window: int = 500
    window_seconds: int = 3600


@dataclass(frozen=True)
class RiskFinding:
    tx_id: str
    merchant_id: str
    rule_code: str
    detail: str


class VelocityRiskMonitor:
    """Evaluates per-transaction and sliding-window velocity limits."""

    def __init__(self, limits: RiskLimits | None = None) -> None:
        self._limits = limits or RiskLimits()
        self._merchant_totals: dict[str, int] = {}
        self._merchant_epochs: dict[str, list[int]] = {}

    def evaluate(self, tx: Transaction) -> tuple[RiskFinding, ...]:
        """Inspect a transaction and return sorted triggered RiskFinding entries."""
        findings: list[RiskFinding] = []
        if tx.amount_minor > self._limits.max_single_tx_minor:
            findings.append(
                RiskFinding(
                    tx_id=tx.tx_id,
                    merchant_id=tx.merchant_id,
                    rule_code="RISK_MAX_SINGLE_TX",
                    detail=f"{tx.amount_minor}>{self._limits.max_single_tx_minor}",
                )
            )

        new_total = self._merchant_totals.get(tx.merchant_id, 0) + tx.amount_minor
        self._merchant_totals[tx.merchant_id] = new_total
        if new_total > self._limits.max_merchant_daily_minor:
            findings.append(
                RiskFinding(
                    tx_id=tx.tx_id,
                    merchant_id=tx.merchant_id,
                    rule_code="RISK_DAILY_CAP",
                    detail=f"{new_total}>{self._limits.max_merchant_daily_minor}",
                )
            )

        cutoff = tx.settled_at_epoch - self._limits.window_seconds
        epochs = [
            ep for ep in self._merchant_epochs.get(tx.merchant_id, []) if ep >= cutoff
        ]
        epochs.append(tx.settled_at_epoch)
        self._merchant_epochs[tx.merchant_id] = epochs
        if len(epochs) > self._limits.max_tx_per_window:
            findings.append(
                RiskFinding(
                    tx_id=tx.tx_id,
                    merchant_id=tx.merchant_id,
                    rule_code="RISK_VELOCITY_SPIKE",
                    detail=f"{len(epochs)}>{self._limits.max_tx_per_window}",
                )
            )

        findings.sort(key=lambda f: f.rule_code)
        return tuple(findings)

    def merchant_volume(self, merchant_id: str) -> int:
        return self._merchant_totals.get(merchant_id, 0)
''',
    "src/clearinghouse/settlement_calendar.py": '''"""Settlement business-day and cutoff window scheduler."""
from __future__ import annotations

from datetime import date, timedelta

WEEKEND_DAYS = frozenset({5, 6})


def is_business_day(day: date, holidays: frozenset[date] = frozenset()) -> bool:
    """Return True when day is Monday-Friday and not in holidays."""
    return day.weekday() not in WEEKEND_DAYS and day not in holidays


def next_business_day(day: date, holidays: frozenset[date] = frozenset()) -> date:
    """Advance forward to the next valid settlement business day."""
    cur = day
    while not is_business_day(cur, holidays):
        cur += timedelta(days=1)
    return cur


def add_settlement_days(
    start_day: date,
    business_days: int,
    holidays: frozenset[date] = frozenset(),
) -> date:
    """Compute target settlement date T+N skipping weekends and holidays."""
    if business_days < 0:
        raise ValueError("business_days must be non-negative")
    cur = next_business_day(start_day, holidays)
    remaining = business_days
    while remaining > 0:
        cur += timedelta(days=1)
        if is_business_day(cur, holidays):
            remaining -= 1
    return cur


def settlement_date_for_epoch(
    epoch_seconds: int,
    cutoff_hour_utc: int = 21,
    settlement_lag_days: int = 1,
    holidays: frozenset[date] = frozenset(),
) -> date:
    """Map a UTC timestamp to its effective T+N settlement date."""
    from datetime import datetime, timezone

    dt = datetime.fromtimestamp(epoch_seconds, tz=timezone.utc)
    base_day = dt.date()
    if dt.hour >= cutoff_hour_utc:
        base_day += timedelta(days=1)
    return add_settlement_days(base_day, settlement_lag_days, holidays)
''',
    "src/clearinghouse/analytics.py": '''"""Merchant settlement KPI and effective take-rate analytics."""
from __future__ import annotations

from dataclasses import dataclass

from .models import SettlementBatch
from .pricing import estimate_effective_bps


@dataclass(frozen=True)
class MerchantAnalytics:
    merchant_id: str
    batch_count: int
    tx_count: int
    gross_minor: int
    fee_minor: int
    tax_minor: int
    refund_minor: int
    net_minor: int
    effective_fee_bps: int


def summarize_merchant_batches(batches: list[SettlementBatch]) -> list[MerchantAnalytics]:
    """Aggregate settlement batches per merchant sorted deterministically."""
    grouped: dict[str, list[SettlementBatch]] = {}
    for batch in batches:
        grouped.setdefault(batch.merchant_id, []).append(batch)

    results: list[MerchantAnalytics] = []
    for mid in sorted(grouped):
        items = grouped[mid]
        gross = sum(b.gross_minor for b in items)
        fee = sum(b.fee_minor for b in items)
        tax = sum(b.tax_minor for b in items)
        refund = sum(b.refund_minor for b in items)
        net = sum(b.net_minor for b in items)
        tx_cnt = sum(len(b.tx_ids) for b in items)
        results.append(
            MerchantAnalytics(
                merchant_id=mid,
                batch_count=len(items),
                tx_count=tx_cnt,
                gross_minor=gross,
                fee_minor=fee,
                tax_minor=tax,
                refund_minor=refund,
                net_minor=net,
                effective_fee_bps=estimate_effective_bps(gross, fee),
            )
        )
    return results


def total_net_settlement_by_currency(batches: list[SettlementBatch]) -> dict[str, int]:
    """Sum net settlement payouts grouped by ISO currency code."""
    totals: dict[str, int] = {}
    for batch in batches:
        totals[batch.currency] = totals.get(batch.currency, 0) + batch.net_minor
    return dict(sorted(totals.items()))
''',
    "tests/test_enterprise_helpers.py": '''"""Baseline visible tests for policy loading, risk rules, calendar, and analytics."""
from __future__ import annotations

import json
import unittest
from datetime import date

from src.clearinghouse.analytics import (
    summarize_merchant_batches,
    total_net_settlement_by_currency,
)
from src.clearinghouse.config_loader import load_policies_json
from src.clearinghouse.models import SettlementBatch, Transaction
from src.clearinghouse.risk_rules import RiskLimits, VelocityRiskMonitor
from src.clearinghouse.settlement_calendar import add_settlement_days, settlement_date_for_epoch


class TestEnterpriseHelpers(unittest.TestCase):
    def test_15_load_policies_json_validates_and_parses(self) -> None:
        raw = json.dumps({
            "merchants": [
                {
                    "merchant_id": "m_alpha",
                    "settlement_currency": "eur",
                    "jurisdiction": "DE",
                    "tax_bps": 700,
                    "exempt_categories": ["Books"],
                    "tiers": [{"min_volume_minor": 0, "bps": 120, "fixed_fee_minor": 15}],
                    "max_batch_items": 10,
                    "max_batch_minor": 500_000,
                }
            ]
        })
        policies = load_policies_json(raw)
        self.assertEqual(policies["m_alpha"].settlement_currency, "EUR")
        self.assertEqual(policies["m_alpha"].tiers[0].bps, 120)

    def test_16_velocity_risk_monitor_flags_large_tx_and_daily_cap(self) -> None:
        mon = VelocityRiskMonitor(
            RiskLimits(max_single_tx_minor=1000, max_merchant_daily_minor=1500, max_tx_per_window=2)
        )
        f1 = mon.evaluate(Transaction("t1", "m1", "USD", 900, settled_at_epoch=100))
        self.assertEqual(f1, ())
        f2 = mon.evaluate(Transaction("t2", "m1", "USD", 1100, settled_at_epoch=110))
        self.assertEqual([x.rule_code for x in f2], ["RISK_DAILY_CAP", "RISK_MAX_SINGLE_TX"])

    def test_17_settlement_calendar_skips_weekends_and_holidays(self) -> None:
        friday = date(2026, 4, 3)
        holidays = frozenset({date(2026, 4, 6)})
        settled = add_settlement_days(friday, 1, holidays=holidays)
        self.assertEqual(settled, date(2026, 4, 7))
        dt = settlement_date_for_epoch(1775253600, cutoff_hour_utc=21, settlement_lag_days=1)
        self.assertTrue(dt.weekday() < 5)

    def test_18_analytics_summarizes_batches_and_currencies(self) -> None:
        batches = [
            SettlementBatch("b1", "m1", "USD", ("t1", "t2"), 10_000, 200, 100, 0, 9_700),
            SettlementBatch("b2", "m1", "EUR", ("t3",), 5_000, 50, 0, 0, 4_950),
        ]
        summary = summarize_merchant_batches(batches)
        self.assertEqual(len(summary), 1)
        self.assertEqual(summary[0].tx_count, 3)
        self.assertEqual(summary[0].effective_fee_bps, 167)
        self.assertEqual(total_net_settlement_by_currency(batches), {"EUR": 4_950, "USD": 9_700})
''',
    "src/clearinghouse/disputes.py": '''"""Chargeback and dispute reserve lifecycle state machine."""
from __future__ import annotations

from dataclasses import dataclass

from .models import ClearingError

VALID_TRANSITIONS: dict[str, frozenset[str]] = {
    "OPEN": frozenset({"EVIDENCE_SUBMITTED", "WON", "LOST"}),
    "EVIDENCE_SUBMITTED": frozenset({"WON", "LOST"}),
    "WON": frozenset(),
    "LOST": frozenset(),
}


@dataclass(frozen=True)
class DisputeCase:
    dispute_id: str
    tx_id: str
    merchant_id: str
    currency: str
    amount_minor: int
    reason_code: str
    state: str = "OPEN"


class DisputeManager:
    """Tracks open chargebacks, held reserves, and valid state transitions."""

    def __init__(self) -> None:
        self._cases: dict[str, DisputeCase] = {}
        self._reserves: dict[tuple[str, str], int] = {}

    def open_dispute(
        self,
        dispute_id: str,
        tx_id: str,
        merchant_id: str,
        currency: str,
        amount_minor: int,
        reason_code: str,
    ) -> DisputeCase:
        if dispute_id in self._cases:
            raise ClearingError("ERR_DUPLICATE_DISPUTE", f"{dispute_id}: already exists")
        if amount_minor <= 0:
            raise ClearingError("ERR_INVALID_DISPUTE", f"{dispute_id}: amount must be positive")
        case = DisputeCase(
            dispute_id=dispute_id,
            tx_id=tx_id,
            merchant_id=merchant_id,
            currency=currency,
            amount_minor=amount_minor,
            reason_code=reason_code,
            state="OPEN",
        )
        self._cases[dispute_id] = case
        key = (merchant_id, currency)
        self._reserves[key] = self._reserves.get(key, 0) + amount_minor
        return case

    def transition(self, dispute_id: str, next_state: str) -> DisputeCase:
        case = self._cases.get(dispute_id)
        if case is None:
            raise ClearingError("ERR_UNKNOWN_DISPUTE", f"{dispute_id}: not found")
        allowed = VALID_TRANSITIONS.get(case.state, frozenset())
        if next_state not in allowed:
            raise ClearingError(
                "ERR_INVALID_DISPUTE_STATE",
                f"{dispute_id}: cannot transition {case.state} -> {next_state}",
            )
        updated = DisputeCase(
            dispute_id=case.dispute_id,
            tx_id=case.tx_id,
            merchant_id=case.merchant_id,
            currency=case.currency,
            amount_minor=case.amount_minor,
            reason_code=case.reason_code,
            state=next_state,
        )
        self._cases[dispute_id] = updated
        if next_state in ("WON", "LOST"):
            key = (case.merchant_id, case.currency)
            self._reserves[key] = max(0, self._reserves.get(key, 0) - case.amount_minor)
        return updated

    def held_reserve(self, merchant_id: str, currency: str) -> int:
        return self._reserves.get((merchant_id, currency), 0)

    def open_cases(self) -> tuple[DisputeCase, ...]:
        return tuple(
            c for c in sorted(self._cases.values(), key=lambda x: x.dispute_id)
            if c.state in ("OPEN", "EVIDENCE_SUBMITTED")
        )
''',
    "src/clearinghouse/fx_quotes.py": '''"""Time-bounded FX rate quote registry and spread calculator."""
from __future__ import annotations

from dataclasses import dataclass

from .currency import round_half_even_ratio, validate_currency
from .models import ClearingError


@dataclass(frozen=True)
class FxQuote:
    quote_id: str
    src_currency: str
    dst_currency: str
    mid_rate_micro: int
    spread_bps: int
    expires_at_epoch: int

    @property
    def effective_rate_micro(self) -> int:
        if self.spread_bps <= 0:
            return self.mid_rate_micro
        haircut = round_half_even_ratio(self.mid_rate_micro * self.spread_bps, 10_000)
        return max(1, self.mid_rate_micro - haircut)


class FxQuoteBook:
    """Stores active FX rate quotes and resolves non-expired conversions."""

    def __init__(self) -> None:
        self._quotes: dict[str, FxQuote] = {}

    def register(self, quote: FxQuote) -> None:
        src = validate_currency(quote.src_currency)
        dst = validate_currency(quote.dst_currency)
        if quote.mid_rate_micro <= 0:
            raise ClearingError("ERR_INVALID_FX_QUOTE", f"{quote.quote_id}: non-positive rate")
        normalized = FxQuote(
            quote_id=quote.quote_id,
            src_currency=src,
            dst_currency=dst,
            mid_rate_micro=quote.mid_rate_micro,
            spread_bps=quote.spread_bps,
            expires_at_epoch=quote.expires_at_epoch,
        )
        self._quotes[quote.quote_id] = normalized

    def convert_with_quote(
        self,
        quote_id: str,
        amount_minor: int,
        now_epoch: int,
    ) -> int:
        quote = self._quotes.get(quote_id)
        if quote is None:
            raise ClearingError("ERR_UNKNOWN_FX_QUOTE", f"{quote_id}: quote not found")
        if now_epoch >= quote.expires_at_epoch:
            raise ClearingError("ERR_EXPIRED_FX_QUOTE", f"{quote_id}: expired at {now_epoch}")
        return round_half_even_ratio(amount_minor * quote.effective_rate_micro, 1_000_000)
''',
    "src/clearinghouse/payout_export.py": '''"""Payout instruction builder and deterministic instruction checksum."""
from __future__ import annotations

import hashlib
from dataclasses import dataclass

from .models import SettlementBatch


@dataclass(frozen=True)
class PayoutInstruction:
    instruction_id: str
    batch_id: str
    merchant_id: str
    currency: str
    net_minor: int
    checksum: str


def build_payout_instructions(batches: list[SettlementBatch]) -> list[PayoutInstruction]:
    """Build positive-net payout instructions sorted deterministically by batch_id."""
    out: list[PayoutInstruction] = []
    for batch in sorted(batches, key=lambda b: b.batch_id):
        if batch.net_minor <= 0:
            continue
        raw = f"{batch.batch_id}|{batch.merchant_id}|{batch.currency}|{batch.net_minor}"
        digest = hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]
        out.append(
            PayoutInstruction(
                instruction_id=f"pay-{batch.batch_id}",
                batch_id=batch.batch_id,
                merchant_id=batch.merchant_id,
                currency=batch.currency,
                net_minor=batch.net_minor,
                checksum=digest,
            )
        )
    return out
''',
    "src/clearinghouse/reserve_policy.py": '''"""Rolling reserve holdback and maturity release engine."""
from __future__ import annotations

from dataclasses import dataclass

from .currency import round_half_even_ratio
from .models import ClearingError


@dataclass(frozen=True)
class ReserveRule:
    merchant_id: str
    holdback_bps: int
    hold_days: int
    minimum_release_minor: int = 0


@dataclass(frozen=True)
class ReserveTranche:
    tranche_id: str
    merchant_id: str
    currency: str
    held_minor: int
    created_day: int
    release_day: int
    released: bool = False


class RollingReserveBook:
    """Tracks rolling reserve holdbacks and releases matured tranches."""

    def __init__(self) -> None:
        self._rules: dict[str, ReserveRule] = {}
        self._tranches: list[ReserveTranche] = []
        self._seq = 0

    def set_rule(self, rule: ReserveRule) -> None:
        if rule.holdback_bps < 0 or rule.holdback_bps > 5_000:
            raise ClearingError(
                "ERR_INVALID_RESERVE",
                f"{rule.merchant_id}: holdback_bps {rule.holdback_bps} out of range",
            )
        if rule.hold_days < 0:
            raise ClearingError(
                "ERR_INVALID_RESERVE",
                f"{rule.merchant_id}: hold_days must be non-negative",
            )
        self._rules[rule.merchant_id] = rule

    def apply_holdback(
        self,
        merchant_id: str,
        currency: str,
        net_minor: int,
        current_day: int,
    ) -> int:
        """Hold back configured basis points from net settlement and record tranche."""
        if net_minor <= 0:
            return 0
        rule = self._rules.get(merchant_id)
        if rule is None or rule.holdback_bps == 0:
            return 0
        held = round_half_even_ratio(net_minor * rule.holdback_bps, 10_000)
        if held <= 0:
            return 0
        self._seq += 1
        self._tranches.append(
            ReserveTranche(
                tranche_id=f"res-{merchant_id}-{self._seq:05d}",
                merchant_id=merchant_id,
                currency=currency,
                held_minor=held,
                created_day=current_day,
                release_day=current_day + rule.hold_days,
                released=False,
            )
        )
        return held

    def release_matured(self, merchant_id: str, currency: str, current_day: int) -> int:
        """Release all unreleased tranches whose release_day <= current_day."""
        rule = self._rules.get(merchant_id)
        min_rel = rule.minimum_release_minor if rule is not None else 0
        candidates: list[int] = []
        total = 0
        for idx, tr in enumerate(self._tranches):
            if (
                not tr.released
                and tr.merchant_id == merchant_id
                and tr.currency == currency
                and tr.release_day <= current_day
            ):
                candidates.append(idx)
                total += tr.held_minor
        if total == 0 or total < min_rel:
            return 0
        for idx in candidates:
            tr = self._tranches[idx]
            self._tranches[idx] = ReserveTranche(
                tranche_id=tr.tranche_id,
                merchant_id=tr.merchant_id,
                currency=tr.currency,
                held_minor=tr.held_minor,
                created_day=tr.created_day,
                release_day=tr.release_day,
                released=True,
            )
        return total

    def active_held_balance(self, merchant_id: str, currency: str) -> int:
        """Return total unreleased reserve held for merchant in currency."""
        return sum(
            tr.held_minor
            for tr in self._tranches
            if not tr.released and tr.merchant_id == merchant_id and tr.currency == currency
        )

    def list_tranches(self, merchant_id: str) -> tuple[ReserveTranche, ...]:
        """Return immutable snapshot of all reserve tranches for merchant."""
        return tuple(tr for tr in self._tranches if tr.merchant_id == merchant_id)

    def active_tranche_count(self, merchant_id: str) -> int:
        """Count unreleased tranches for merchant."""
        return sum(1 for tr in self._tranches if not tr.released and tr.merchant_id == merchant_id)

    def released_total(self, merchant_id: str, currency: str) -> int:
        """Return total reserve funds already released to merchant in currency."""
        return sum(
            tr.held_minor
            for tr in self._tranches
            if tr.released and tr.merchant_id == merchant_id and tr.currency == currency
        )
''',
    "src/clearinghouse/statement_index.py": '''"""Indexed lookup and duplicate-detection helper for bank statements."""
from __future__ import annotations

from dataclasses import dataclass

from .models import BankStatementLine


@dataclass(frozen=True)
class StatementSummary:
    line_count: int
    unique_refs: int
    totals_by_currency: dict[str, int]
    duplicate_refs: tuple[str, ...]


class StatementIndex:
    """Indexes incoming bank statement lines by reference and currency."""

    def __init__(self, lines: list[BankStatementLine]) -> None:
        self._lines = list(lines)
        self._by_ref: dict[str, list[BankStatementLine]] = {}
        for line in self._lines:
            self._by_ref.setdefault(line.ref_id, []).append(line)

    def lines_for_ref(self, ref_id: str) -> tuple[BankStatementLine, ...]:
        return tuple(self._by_ref.get(ref_id, ()))

    def sum_for_ref(self, ref_id: str) -> int:
        return sum(ln.amount_minor for ln in self._by_ref.get(ref_id, ()))

    def summarize(self) -> StatementSummary:
        totals: dict[str, int] = {}
        dups: list[str] = []
        for ref_id, grp in sorted(self._by_ref.items()):
            if len(grp) > 1:
                dups.append(ref_id)
            for ln in grp:
                totals[ln.currency] = totals.get(ln.currency, 0) + ln.amount_minor
        return StatementSummary(
            line_count=len(self._lines),
            unique_refs=len(self._by_ref),
            totals_by_currency=dict(sorted(totals.items())),
            duplicate_refs=tuple(dups),
        )
''',
    "tests/test_disputes_and_fx.py": '''"""Baseline visible tests for dispute reserve lifecycle, FX quotes, and payout export."""
from __future__ import annotations

import unittest

from src.clearinghouse.disputes import DisputeManager
from src.clearinghouse.fx_quotes import FxQuote, FxQuoteBook
from src.clearinghouse.models import ClearingError, SettlementBatch
from src.clearinghouse.payout_export import build_payout_instructions


class TestDisputesFxAndPayouts(unittest.TestCase):
    def test_19_dispute_lifecycle_releases_reserve_on_close(self) -> None:
        mgr = DisputeManager()
        mgr.open_dispute("d1", "tx1", "m1", "USD", 2_500, "fraud")
        self.assertEqual(mgr.held_reserve("m1", "USD"), 2_500)
        mgr.transition("d1", "EVIDENCE_SUBMITTED")
        self.assertEqual(len(mgr.open_cases()), 1)
        mgr.transition("d1", "WON")
        self.assertEqual(mgr.held_reserve("m1", "USD"), 0)
        self.assertEqual(len(mgr.open_cases()), 0)

    def test_20_fx_quote_book_applies_spread_and_rejects_expired(self) -> None:
        book = FxQuoteBook()
        book.register(FxQuote("q1", "EUR", "USD", 1_100_000, spread_bps=100, expires_at_epoch=500))
        converted = book.convert_with_quote("q1", 10_000, now_epoch=499)
        self.assertEqual(converted, 10_890)
        with self.assertRaises(ClearingError) as ctx:
            book.convert_with_quote("q1", 10_000, now_epoch=500)
        self.assertEqual(ctx.exception.code, "ERR_EXPIRED_FX_QUOTE")

    def test_21_payout_instructions_skip_zero_net_and_compute_checksum(self) -> None:
        batches = [
            SettlementBatch("b2", "m1", "USD", ("t2",), 0, 0, 0, 0, 0),
            SettlementBatch("b1", "m1", "USD", ("t1",), 5_000, 100, 0, 0, 4_900),
        ]
        payouts = build_payout_instructions(batches)
        self.assertEqual(len(payouts), 1)
        self.assertEqual(payouts[0].batch_id, "b1")
        self.assertEqual(len(payouts[0].checksum), 16)

    def test_22_rolling_reserve_holdback_and_release(self) -> None:
        from src.clearinghouse.reserve_policy import ReserveRule, RollingReserveBook

        book = RollingReserveBook()
        book.set_rule(ReserveRule("m1", holdback_bps=1000, hold_days=7, minimum_release_minor=50))
        held = book.apply_holdback("m1", "USD", 5_000, current_day=10)
        self.assertEqual(held, 500)
        self.assertEqual(book.active_held_balance("m1", "USD"), 500)
        self.assertEqual(book.release_matured("m1", "USD", current_day=16), 0)
        self.assertEqual(book.release_matured("m1", "USD", current_day=17), 500)
        self.assertEqual(book.released_total("m1", "USD"), 500)

    def test_23_statement_index_detects_duplicate_refs(self) -> None:
        from src.clearinghouse.models import BankStatementLine
        from src.clearinghouse.statement_index import StatementIndex

        idx = StatementIndex([
            BankStatementLine("b1", "USD", 400),
            BankStatementLine("b1", "USD", 600),
            BankStatementLine("b2", "EUR", 250),
        ])
        summary = idx.summarize()
        self.assertEqual(summary.duplicate_refs, ("b1",))
        self.assertEqual(idx.sum_for_ref("b1"), 1_000)
''',
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
