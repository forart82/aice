#!/usr/bin/env python3
"""Materializes the HO34 polyglot large-tree monorepo for surgical bugfix evaluation."""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

PRIORITY_QUEUE_PY = '''"""Dispatch priority queue with starvation aging and eligibility gating."""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from dataclasses import dataclass

DEFAULT_AGING_INTERVAL_MS = 30_000
DEFAULT_AGING_STEP = 1
DEFAULT_MAX_AGE_BONUS = 20
DEFAULT_MAX_PRIORITY = 100
DEFAULT_MIN_PRIORITY = 0


@dataclass(frozen=True)
class DispatchJob:
    """Immutable descriptor representing one queued background dispatch job."""

    job_id: str
    tenant_id: str
    queue_name: str
    base_priority: int
    enqueued_at_ms: int
    earliest_run_ms: int
    attempt: int = 0
    payload_bytes: int = 0
    region: str = "us-east-1"
    idempotency_key: str = ""

    def validate(self) -> None:
        if not self.job_id.strip():
            raise ValueError("job_id must be non-empty")
        if not self.tenant_id.strip():
            raise ValueError("tenant_id must be non-empty")
        if not self.queue_name.strip():
            raise ValueError("queue_name must be non-empty")
        if self.attempt < 0:
            raise ValueError("attempt must be non-negative")
        if self.payload_bytes < 0:
            raise ValueError("payload_bytes must be non-negative")
        if self.enqueued_at_ms < 0:
            raise ValueError("enqueued_at_ms must be non-negative")
        if self.earliest_run_ms < 0:
            raise ValueError("earliest_run_ms must be non-negative")


@dataclass(frozen=True)
class AgingPolicy:
    """Controls how quickly waiting jobs gain effective scheduling priority."""

    aging_interval_ms: int = DEFAULT_AGING_INTERVAL_MS
    aging_step: int = DEFAULT_AGING_STEP
    max_age_bonus: int = DEFAULT_MAX_AGE_BONUS
    min_priority: int = DEFAULT_MIN_PRIORITY
    max_priority: int = DEFAULT_MAX_PRIORITY

    def validate(self) -> None:
        if self.aging_interval_ms <= 0:
            raise ValueError("aging_interval_ms must be positive")
        if self.aging_step < 0:
            raise ValueError("aging_step must be non-negative")
        if self.max_age_bonus < 0:
            raise ValueError("max_age_bonus must be non-negative")
        if self.min_priority > self.max_priority:
            raise ValueError("min_priority cannot exceed max_priority")


@dataclass(frozen=True)
class QueueMetrics:
    """Snapshot statistics summarizing queued dispatch backlog health."""

    total_jobs: int
    eligible_jobs: int
    delayed_jobs: int
    oldest_wait_ms: int
    max_attempt: int
    total_payload_bytes: int


def clamp_priority(value: int, policy: AgingPolicy) -> int:
    """Clamp a raw priority score inside the policy's configured bounds."""
    if value < policy.min_priority:
        return policy.min_priority
    if value > policy.max_priority:
        return policy.max_priority
    return value


def compute_wait_ms(job: DispatchJob, now_ms: int) -> int:
    """Return elapsed wait duration in milliseconds, floored at zero."""
    ready_at = max(job.enqueued_at_ms, job.earliest_run_ms)
    return max(0, now_ms - ready_at)


def compute_age_bonus(job: DispatchJob, now_ms: int, policy: AgingPolicy) -> int:
    """Compute bounded starvation-prevention priority bonus for a waiting job."""
    wait_ms = compute_wait_ms(job, now_ms)
    if wait_ms <= 0 or policy.aging_step == 0 or policy.max_age_bonus == 0:
        return 0
    intervals = wait_ms // policy.aging_interval_ms
    raw_bonus = intervals * policy.aging_step
    return min(raw_bonus, policy.max_age_bonus)


def is_job_eligible(job: DispatchJob, now_ms: int, allowed_region: str | None = None) -> bool:
    """Check whether a queued job is ready to run right now in the target region."""
    if job.earliest_run_ms > now_ms:
        return False
    return allowed_region is None or job.region == allowed_region


def filter_eligible_jobs(
    jobs: Iterable[DispatchJob],
    now_ms: int,
    allowed_region: str | None = None,
) -> list[DispatchJob]:
    """Return only jobs eligible to run at `now_ms`, preserving input values."""
    eligible: list[DispatchJob] = []
    for job in jobs:
        job.validate()
        if is_job_eligible(job, now_ms, allowed_region=allowed_region):
            eligible.append(job)
    return eligible


def select_next_eligible(
    jobs: Sequence[DispatchJob],
    now_ms: int,
    policy: AgingPolicy | None = None,
    allowed_region: str | None = None,
) -> DispatchJob | None:
    """Select the single highest-priority eligible job using starvation aging.

    Tie-breaking rules (highest priority wins):
    1. Higher effective priority (`base_priority + age_bonus`, capped at `policy.max_priority`).
    2. Earlier `enqueued_at_ms` (FIFO fairness).
    3. Lexicographically smaller `job_id`.
    """
    active_policy = policy if policy is not None else AgingPolicy()
    active_policy.validate()
    if now_ms < 0:
        raise ValueError("now_ms must be non-negative")

    candidates = filter_eligible_jobs(jobs, now_ms, allowed_region=allowed_region)
    if not candidates:
        return None

    best_job: DispatchJob | None = None
    best_key: tuple[int, int, str] | None = None
    for job in candidates:
        bonus = compute_age_bonus(job, now_ms, active_policy)
        # BUG: subtracts age bonus instead of adding, and reverses FIFO tie-breaking.
        effective = clamp_priority(job.base_priority - bonus, active_policy)
        key = (-effective, -job.enqueued_at_ms, job.job_id)
        if best_key is None or key < best_key:
            best_key = key
            best_job = job
    return best_job


def compute_queue_metrics(jobs: Sequence[DispatchJob], now_ms: int) -> QueueMetrics:
    """Compute backlog summary metrics for operational dashboards and autoscaling."""
    eligible = 0
    delayed = 0
    oldest_wait = 0
    max_attempt = 0
    total_payload = 0
    for job in jobs:
        total_payload += job.payload_bytes
        max_attempt = max(max_attempt, job.attempt)
        if is_job_eligible(job, now_ms):
            eligible += 1
            oldest_wait = max(oldest_wait, compute_wait_ms(job, now_ms))
        else:
            delayed += 1
    return QueueMetrics(
        total_jobs=len(jobs),
        eligible_jobs=eligible,
        delayed_jobs=delayed,
        oldest_wait_ms=oldest_wait,
        max_attempt=max_attempt,
        total_payload_bytes=total_payload,
    )


def group_jobs_by_queue(jobs: Iterable[DispatchJob]) -> dict[str, list[DispatchJob]]:
    """Bucket jobs by logical queue name sorted deterministically by queue key."""
    grouped: dict[str, list[DispatchJob]] = {}
    for job in jobs:
        grouped.setdefault(job.queue_name, []).append(job)
    return dict(sorted(grouped.items()))


def partition_by_region(
    jobs: Iterable[DispatchJob],
) -> tuple[dict[str, list[DispatchJob]], int]:
    """Group jobs by region and return the mapping together with total payload size."""
    buckets: dict[str, list[DispatchJob]] = {}
    total_bytes = 0
    for job in jobs:
        buckets.setdefault(job.region, []).append(job)
        total_bytes += job.payload_bytes
    return dict(sorted(buckets.items())), total_bytes


def find_duplicate_idempotency_keys(jobs: Sequence[DispatchJob]) -> list[str]:
    """Return sorted non-empty idempotency keys appearing more than once in a batch."""
    counts: dict[str, int] = {}
    for job in jobs:
        if job.idempotency_key:
            counts[job.idempotency_key] = counts.get(job.idempotency_key, 0) + 1
    return sorted(key for key, count in counts.items() if count > 1)


def compute_backoff_delay_ms(
    attempt: int,
    base_delay_ms: int = 1_000,
    max_delay_ms: int = 300_000,
) -> int:
    """Compute bounded exponential retry delay in milliseconds."""
    if attempt < 0:
        raise ValueError("attempt must be non-negative")
    if base_delay_ms <= 0 or max_delay_ms < base_delay_ms:
        raise ValueError("invalid retry delay bounds")
    exponent = min(attempt, 20)
    raw_delay = base_delay_ms * (1 << exponent)
    return min(raw_delay, max_delay_ms)


def drain_eligible_batch(
    jobs: Sequence[DispatchJob],
    now_ms: int,
    limit: int,
    policy: AgingPolicy | None = None,
) -> list[DispatchJob]:
    """Repeatedly select up to `limit` eligible jobs in dispatch priority order."""
    if limit <= 0:
        return []
    remaining = list(jobs)
    ordered: list[DispatchJob] = []
    while remaining and len(ordered) < limit:
        nxt = select_next_eligible(remaining, now_ms, policy=policy)
        if nxt is None:
            break
        ordered.append(nxt)
        remaining.remove(nxt)
    return ordered


def summarize_tenant_load(jobs: Iterable[DispatchJob]) -> dict[str, int]:
    """Count queued jobs per tenant ordered alphabetically by tenant identifier."""
    counts: dict[str, int] = {}
    for job in jobs:
        counts[job.tenant_id] = counts.get(job.tenant_id, 0) + 1
    return dict(sorted(counts.items()))


def estimate_queue_pressure(jobs: Sequence[DispatchJob], now_ms: int, capacity_per_worker: int = 8) -> dict[str, int]:
    """Estimate recommended worker concurrency from current eligible backlog metrics."""
    if capacity_per_worker <= 0:
        raise ValueError("capacity_per_worker must be positive")
    metrics = compute_queue_metrics(jobs, now_ms)
    needed_workers = (metrics.eligible_jobs + capacity_per_worker - 1) // capacity_per_worker
    return {
        "eligible_jobs": metrics.eligible_jobs,
        "delayed_jobs": metrics.delayed_jobs,
        "oldest_wait_ms": metrics.oldest_wait_ms,
        "recommended_workers": needed_workers,
    }


def list_starved_jobs(
    jobs: Sequence[DispatchJob],
    now_ms: int,
    starvation_threshold_ms: int = 120_000,
) -> list[DispatchJob]:
    """Return eligible jobs whose wait time meets or exceeds `starvation_threshold_ms`."""
    if starvation_threshold_ms < 0:
        raise ValueError("starvation_threshold_ms must be non-negative")
    return [
        job
        for job in filter_eligible_jobs(jobs, now_ms)
        if compute_wait_ms(job, now_ms) >= starvation_threshold_ms
    ]
'''

TIER_ENGINE_PY = '''"""Marginal tiered usage billing calculator in exact integer minor units."""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from dataclasses import dataclass

DEFAULT_CURRENCY = "USD"
BPS_DENOMINATOR = 10_000


@dataclass(frozen=True)
class PriceBracket:
    """Marginal pricing bracket covering `(previous_up_to, up_to]` inclusive units.

    `up_to=None` denotes an unbounded final catch-all bracket.
    """

    up_to: int | None
    unit_price_minor: int
    label: str = ""

    def validate(self) -> None:
        if self.up_to is not None and self.up_to <= 0:
            raise ValueError("bracket up_to must be positive or None")
        if self.unit_price_minor < 0:
            raise ValueError("unit_price_minor must be non-negative")


@dataclass(frozen=True)
class BracketLineItem:
    """Detailed charge breakdown for one consumed marginal bracket slice."""

    label: str
    units: int
    unit_price_minor: int
    subtotal_minor: int


@dataclass(frozen=True)
class TieredChargeResult:
    """Full result of evaluating tiered usage billing for a single meter."""

    total_units: int
    currency: str
    line_items: tuple[BracketLineItem, ...]
    subtotal_minor: int
    discount_minor: int
    total_minor: int


def normalize_brackets(brackets: Sequence[PriceBracket]) -> list[PriceBracket]:
    """Validate strictly ascending upper bounds with optional trailing unbounded tier."""
    if not brackets:
        raise ValueError("brackets must be non-empty")
    normalized: list[PriceBracket] = []
    prev_cap = 0
    seen_unbounded = False
    for bracket in brackets:
        bracket.validate()
        if seen_unbounded:
            raise ValueError("unbounded bracket must be last")
        if bracket.up_to is None:
            seen_unbounded = True
        else:
            if bracket.up_to <= prev_cap:
                raise ValueError("bracket upper bounds must strictly increase")
            prev_cap = bracket.up_to
        normalized.append(bracket)
    return normalized


def round_half_up_div(numerator: int, denominator: int) -> int:
    """Divide non-negative integers using half-up rounding to the nearest minor unit."""
    if denominator <= 0:
        raise ValueError("denominator must be positive")
    if numerator < 0:
        raise ValueError("numerator must be non-negative")
    quotient, remainder = divmod(numerator, denominator)
    if remainder * 2 >= denominator:
        return quotient + 1
    return quotient


def compute_discount_minor(subtotal_minor: int, discount_bps: int) -> int:
    """Compute basis-point discount clamped cleanly to `[0, subtotal_minor]`."""
    if subtotal_minor < 0:
        raise ValueError("subtotal_minor must be non-negative")
    if discount_bps < 0 or discount_bps > BPS_DENOMINATOR:
        raise ValueError("discount_bps must be between 0 and 10000")
    if subtotal_minor == 0 or discount_bps == 0:
        return 0
    raw = round_half_up_div(subtotal_minor * discount_bps, BPS_DENOMINATOR)
    return min(raw, subtotal_minor)


def select_applicable_bracket(units: int, brackets: Sequence[PriceBracket]) -> PriceBracket:
    """Return the bracket containing the marginal unit index `units`."""
    normalized = normalize_brackets(brackets)
    if units <= 0:
        return normalized[0]
    for bracket in normalized:
        if bracket.up_to is None or units <= bracket.up_to:
            return bracket
    return normalized[-1]


def compute_tiered_charge(
    units: int,
    brackets: Sequence[PriceBracket],
    *,
    currency: str = DEFAULT_CURRENCY,
    discount_bps: int = 0,
) -> TieredChargeResult:
    """Evaluate marginal tiered billing across strictly ordered brackets.

    Each unit is charged at the `unit_price_minor` of the bracket it falls inside.
    For example, brackets `[(100, 10), (500, 7), (None, 5)]` on `250` units yield:
    - first `100` units @ `10` = `1000`
    - next  `150` units @ `7`  = `1050`
    - total subtotal = `2050` minor units.
    """
    if units < 0:
        raise ValueError("units must be non-negative")
    normalized = normalize_brackets(brackets)
    if not currency.strip():
        raise ValueError("currency must be non-empty")

    if units == 0:
        return TieredChargeResult(
            total_units=0,
            currency=currency,
            line_items=(),
            subtotal_minor=0,
            discount_minor=0,
            total_minor=0,
        )

    # BUG: applies the highest reached bracket rate to ALL units (cliff/flat pricing)
    # instead of accumulating marginal slices across each bracket.
    chosen = select_applicable_bracket(units, normalized)
    subtotal = units * chosen.unit_price_minor
    line_items = (
        BracketLineItem(
            label=chosen.label or f"tier-{chosen.up_to or 'max'}",
            units=units,
            unit_price_minor=chosen.unit_price_minor,
            subtotal_minor=subtotal,
        ),
    )
    discount = compute_discount_minor(subtotal, discount_bps)
    return TieredChargeResult(
        total_units=units,
        currency=currency,
        line_items=line_items,
        subtotal_minor=subtotal,
        discount_minor=discount,
        total_minor=subtotal - discount,
    )


def aggregate_meter_charges(
    meter_units: dict[str, int],
    brackets: Sequence[PriceBracket],
    *,
    currency: str = DEFAULT_CURRENCY,
    discount_bps: int = 0,
) -> tuple[dict[str, TieredChargeResult], int]:
    """Price multiple usage meters independently and return per-meter plus grand total."""
    results: dict[str, TieredChargeResult] = {}
    grand_total = 0
    for meter_id in sorted(meter_units):
        res = compute_tiered_charge(
            meter_units[meter_id],
            brackets,
            currency=currency,
            discount_bps=discount_bps,
        )
        results[meter_id] = res
        grand_total += res.total_minor
    return results, grand_total


def effective_unit_price_minor(result: TieredChargeResult) -> int:
    """Return rounded average price per unit in minor units for invoice summaries."""
    if result.total_units <= 0:
        return 0
    return round_half_up_div(result.total_minor, result.total_units)


def estimate_tax_minor(amount_minor: int, tax_bps: int) -> int:
    """Compute basis-point tax rounded half-up to the nearest minor unit."""
    if amount_minor < 0:
        raise ValueError("amount_minor must be non-negative")
    if tax_bps < 0 or tax_bps > BPS_DENOMINATOR:
        raise ValueError("tax_bps must be between 0 and 10000")
    if amount_minor == 0 or tax_bps == 0:
        return 0
    return round_half_up_div(amount_minor * tax_bps, BPS_DENOMINATOR)


def format_minor_amount(amount_minor: int, currency: str = DEFAULT_CURRENCY) -> str:
    """Render an integer minor-unit amount as a human-readable currency string."""
    sign = "-" if amount_minor < 0 else ""
    abs_val = abs(amount_minor)
    whole, frac = divmod(abs_val, 100)
    return f"{sign}{currency} {whole}.{frac:02d}"


def merge_line_items(items: Iterable[BracketLineItem]) -> dict[str, int]:
    """Sum charged minor units grouped by bracket label for revenue recognition."""
    totals: dict[str, int] = {}
    for item in items:
        totals[item.label] = totals.get(item.label, 0) + item.subtotal_minor
    return dict(sorted(totals.items()))


def compute_overage_units(units: int, included_quota: int) -> int:
    """Return billable units above an included subscription quota, floored at zero."""
    if units < 0 or included_quota < 0:
        raise ValueError("units and included_quota must be non-negative")
    return max(0, units - included_quota)


def build_invoice_summary(
    account_id: str,
    charge: TieredChargeResult,
    tax_bps: int = 0,
) -> dict[str, object]:
    """Produce a serializable invoice summary payload from a tiered charge result."""
    tax_minor = estimate_tax_minor(charge.total_minor, tax_bps)
    return {
        "account_id": account_id,
        "currency": charge.currency,
        "total_units": charge.total_units,
        "subtotal_minor": charge.subtotal_minor,
        "discount_minor": charge.discount_minor,
        "tax_minor": tax_minor,
        "amount_due_minor": charge.total_minor + tax_minor,
        "formatted_due": format_minor_amount(charge.total_minor + tax_minor, charge.currency),
    }


def validate_currency_code(currency: str) -> str:
    """Normalize and validate an ISO-4217 three-letter currency code."""
    normalized = currency.strip().upper()
    if len(normalized) != 3 or not normalized.isalpha():
        raise ValueError(f"invalid currency code: {currency!r}")
    return normalized


def find_highest_unit_bracket(result: TieredChargeResult) -> BracketLineItem | None:
    """Return the marginal line item with the largest unit count consumed."""
    if not result.line_items:
        return None
    return max(result.line_items, key=lambda item: (item.units, item.unit_price_minor))


def sum_bracket_units(result: TieredChargeResult) -> int:
    """Verify total units summed across all emitted line items."""
    return sum(item.units for item in result.line_items)


def project_monthly_run_rate(
    observed_units: int,
    elapsed_days: int,
    total_days_in_month: int,
    brackets: Sequence[PriceBracket],
    *,
    currency: str = DEFAULT_CURRENCY,
    discount_bps: int = 0,
) -> TieredChargeResult:
    """Project end-of-month tiered spend linearly from elapsed billing period usage."""
    if elapsed_days <= 0 or total_days_in_month < elapsed_days:
        raise ValueError("invalid elapsed_days/total_days_in_month range")
    if observed_units < 0:
        raise ValueError("observed_units must be non-negative")
    projected = round_half_up_div(observed_units * total_days_in_month, elapsed_days)
    return compute_tiered_charge(projected, brackets, currency=currency, discount_bps=discount_bps)


def verify_charge_invariants(result: TieredChargeResult) -> bool:
    """Check internal arithmetic consistency of a computed tiered charge result."""
    return (
        sum_bracket_units(result) == result.total_units
        and sum(item.subtotal_minor for item in result.line_items) == result.subtotal_minor
        and result.subtotal_minor - result.discount_minor == result.total_minor
    )
'''

WEBHOOK_VERIFY_MJS = '''/**
 * Webhook HMAC-SHA256 signature verification and header parsing helpers.
 */

import crypto from "node:crypto";

export const DEFAULT_MAX_SKEW_SEC = 300;
export const SIGNATURE_VERSION = "v1";
const HEX_DIGEST_RE = /^[0-9a-f]{64}$/i;

/**
 * Parse a structured signature header such as `"t=1700000000,v1=<hex>"`.
 */
export function parseSignatureHeader(headerValue) {
  if (typeof headerValue !== "string" || headerValue.trim().length === 0) {
    return { ok: false, error: "empty_header", timestampSec: null, signatures: [] };
  }
  let timestampSec = null;
  const signatures = [];
  for (const rawPart of headerValue.split(",")) {
    const part = rawPart.trim();
    const eqIdx = part.indexOf("=");
    if (eqIdx <= 0) {
      continue;
    }
    const key = part.slice(0, eqIdx).trim();
    const val = part.slice(eqIdx + 1).trim();
    if (key === "t") {
      if (!/^[0-9]+$/.test(val)) {
        return { ok: false, error: "invalid_timestamp", timestampSec: null, signatures: [] };
      }
      timestampSec = Number.parseInt(val, 10);
    } else if (key === SIGNATURE_VERSION && val.length > 0) {
      signatures.push(val.toLowerCase());
    }
  }
  if (timestampSec === null || !Number.isSafeInteger(timestampSec)) {
    return { ok: false, error: "missing_timestamp", timestampSec: null, signatures: [] };
  }
  if (signatures.length === 0) {
    return { ok: false, error: "missing_signature", timestampSec, signatures: [] };
  }
  return { ok: true, error: null, timestampSec, signatures };
}

/**
 * Build the canonical signed payload string `<timestamp>.<rawBody>`.
 */
export function buildSignedPayload(timestampSec, rawBody) {
  const bodyStr = Buffer.isBuffer(rawBody) ? rawBody.toString("utf8") : String(rawBody);
  return `${timestampSec}.${bodyStr}`;
}

/**
 * Compute lowercase hex HMAC-SHA256 digest for a timestamped webhook payload.
 */
export function computeWebhookDigest(secret, timestampSec, rawBody) {
  if (typeof secret !== "string" || secret.length === 0) {
    throw new Error("webhook signing secret must be non-empty");
  }
  const signedPayload = buildSignedPayload(timestampSec, rawBody);
  return crypto.createHmac("sha256", secret).update(signedPayload, "utf8").digest("hex");
}

/**
 * Validate whether a string is a strictly 64-character hexadecimal SHA-256 digest.
 */
export function isValidHexDigest(value) {
  return typeof value === "string" && HEX_DIGEST_RE.test(value);
}

/**
 * Return formatted webhook signature header suitable for outbound deliveries.
 */
export function signWebhookPayload(secret, timestampSec, rawBody) {
  const digest = computeWebhookDigest(secret, timestampSec, rawBody);
  return `t=${timestampSec},${SIGNATURE_VERSION}=${digest}`;
}

/**
 * Verify timestamp freshness and HMAC-SHA256 signature authenticity.
 *
 * Security invariants:
 * - Both stale AND future timestamps outside `maxSkewSec` must be rejected.
 * - Digest equality must use constant-time byte comparison (`crypto.timingSafeEqual`).
 */
export function verifyWebhookSignature({
  secret,
  rawBody,
  headerValue,
  nowSec,
  maxSkewSec = DEFAULT_MAX_SKEW_SEC,
}) {
  if (typeof secret !== "string" || secret.length === 0) {
    return { valid: false, reason: "invalid_secret" };
  }
  if (!Number.isFinite(nowSec) || !Number.isFinite(maxSkewSec) || maxSkewSec < 0) {
    return { valid: false, reason: "invalid_clock" };
  }

  const parsed = parseSignatureHeader(headerValue);
  if (!parsed.ok) {
    return { valid: false, reason: parsed.error };
  }

  // BUG 1: signed subtraction allows arbitrarily far-future timestamps!
  const ageSec = nowSec - parsed.timestampSec;
  if (ageSec > maxSkewSec) {
    return { valid: false, reason: "timestamp_out_of_range", skewSec: ageSec };
  }

  const expectedHex = computeWebhookDigest(secret, parsed.timestampSec, rawBody);
  for (const candidate of parsed.signatures) {
    if (!isValidHexDigest(candidate)) {
      continue;
    }
    // BUG 2: uses non-constant-time string equality instead of crypto.timingSafeEqual.
    if (candidate === expectedHex) {
      return { valid: true, reason: "ok", timestampSec: parsed.timestampSec, skewSec: ageSec };
    }
  }
  return { valid: false, reason: "signature_mismatch", timestampSec: parsed.timestampSec, skewSec: ageSec };
}

/**
 * Verify a webhook signature against multiple active/rotating secrets.
 */
export function verifyWithKeyRotation(secrets, params) {
  if (!Array.isArray(secrets) || secrets.length === 0) {
    return { valid: false, reason: "no_secrets", matchedKeyIndex: -1 };
  }
  for (let i = 0; i < secrets.length; i += 1) {
    const res = verifyWebhookSignature({ ...params, secret: secrets[i] });
    if (res.valid) {
      return { ...res, matchedKeyIndex: i };
    }
  }
  return { valid: false, reason: "signature_mismatch", matchedKeyIndex: -1 };
}

/**
 * Extract event metadata safely without trusting unverified body contents.
 */
export function parseWebhookEnvelope(rawBody) {
  const text = Buffer.isBuffer(rawBody) ? rawBody.toString("utf8") : String(rawBody);
  const obj = JSON.parse(text);
  if (!obj || typeof obj !== "object") {
    throw new Error("webhook envelope must be a JSON object");
  }
  return {
    eventId: String(obj.id ?? ""),
    eventType: String(obj.type ?? ""),
    createdAt: Number(obj.created_at ?? 0),
    payload: obj.data ?? null,
  };
}

/**
 * Filter delivery records older than retention window for cleanup tasks.
 */
export function pruneExpiredDeliveries(records, nowSec, retentionSec) {
  if (!Array.isArray(records)) {
    return [];
  }
  const cutoff = nowSec - Math.max(0, retentionSec);
  return records.filter((rec) => rec && typeof rec.receivedAtSec === "number" && rec.receivedAtSec >= cutoff);
}

/**
 * Classify webhook event type into high-level routing channel.
 */
export function classifyEventChannel(eventType) {
  if (typeof eventType !== "string" || eventType.length === 0) {
    return "unknown";
  }
  const prefix = eventType.split(".")[0];
  if (prefix === "invoice" || prefix === "payment" || prefix === "charge") {
    return "billing";
  }
  if (prefix === "dispatch" || prefix === "job" || prefix === "worker") {
    return "dispatch";
  }
  if (prefix === "tenant" || prefix === "user" || prefix === "role") {
    return "identity";
  }
  return "general";
}

/**
 * Redact sensitive signature bytes before writing diagnostic log entries.
 */
export function redactSignatureHeader(headerValue) {
  if (typeof headerValue !== "string") {
    return "";
  }
  return headerValue.replace(/v1=[0-9a-f]+/gi, "v1=<redacted>");
}

/**
 * Compute deterministic retry delay for failed downstream webhook deliveries.
 */
export function nextDeliveryBackoffSec(attempt, baseSec = 5, maxSec = 3600) {
  const safeAttempt = Math.max(0, Math.min(20, Number(attempt) || 0));
  return Math.min(maxSec, Math.max(1, baseSec) * (2 ** safeAttempt));
}

/**
 * Check whether a delivery attempt has exceeded the configured retry budget.
 */
export function isDeliveryExhausted(attempt, maxAttempts = 8) {
  return Number(attempt) >= Math.max(1, Number(maxAttempts));
}

/**
 * Format structured audit record for accepted webhook requests.
 */
export function buildAuditRecord({ eventId, eventType, verified, timestampSec }) {
  return {
    eventId: String(eventId ?? ""),
    eventType: String(eventType ?? ""),
    channel: classifyEventChannel(eventType),
    verified: Boolean(verified),
    timestampSec: Number(timestampSec ?? 0),
  };
}

/**
 * Normalize raw headers object to lowercase keys for consistent lookup.
 */
export function normalizeHeaders(headers) {
  const out = {};
  if (!headers || typeof headers !== "object") {
    return out;
  }
  for (const [key, value] of Object.entries(headers)) {
    out[String(key).toLowerCase()] = Array.isArray(value) ? String(value[0] ?? "") : String(value ?? "");
  }
  return out;
}

/**
 * Measure UTF-8 payload byte size for gateway request limit enforcement.
 */
export function payloadByteLength(rawBody) {
  if (Buffer.isBuffer(rawBody)) {
    return rawBody.length;
  }
  return Buffer.byteLength(String(rawBody ?? ""), "utf8");
}

/**
 * Enforce maximum payload size ceiling before HMAC computation.
 */
export function isPayloadWithinLimit(rawBody, maxBytes = 1024 * 1024) {
  return payloadByteLength(rawBody) <= Math.max(0, maxBytes);
}

/**
 * Determine whether a header carries at least one syntactically valid signature digest.
 */
export function hasWellFormedSignature(headerValue) {
  const parsed = parseSignatureHeader(headerValue);
  return parsed.ok && parsed.signatures.some((sig) => isValidHexDigest(sig));
}

/**
 * Compute remaining freshness TTL in seconds before a signature header expires.
 */
export function remainingSkewBudgetSec(headerValue, nowSec, maxSkewSec = DEFAULT_MAX_SKEW_SEC) {
  const parsed = parseSignatureHeader(headerValue);
  if (!parsed.ok || !Number.isFinite(nowSec) || !Number.isFinite(maxSkewSec)) {
    return 0;
  }
  return Math.max(0, Math.floor(maxSkewSec - Math.abs(nowSec - parsed.timestampSec)));
}

/**
 * Format a compact diagnostic object safe for structured telemetry emission.
 */
export function summarizeVerificationOutcome(result, headerValue) {
  const safeHeader = redactSignatureHeader(headerValue);
  return {
    valid: Boolean(result?.valid),
    reason: String(result?.reason ?? "unknown"),
    timestampSec: Number.isFinite(result?.timestampSec) ? result.timestampSec : null,
    skewSec: Number.isFinite(result?.skewSec) ? result.skewSec : null,
    headerPreview: safeHeader.slice(0, 80),
  };
}

/**
 * Check whether an event type matches any configured allowlist prefix pattern.
 */
export function matchesEventAllowlist(eventType, prefixes) {
  if (typeof eventType !== "string" || !Array.isArray(prefixes) || prefixes.length === 0) {
    return false;
  }
  return prefixes.some((prefix) => typeof prefix === "string" && eventType.startsWith(prefix));
}
'''

TEST_PLATFORM_PY = '''"""Visible baseline unit tests for dispatch priority queue and tiered billing."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from services.billing.pricing.tier_engine import PriceBracket, compute_tiered_charge
from services.dispatch.routing.priority_queue import (
    AgingPolicy,
    DispatchJob,
    select_next_eligible,
)


class TestDispatchPriorityQueue(unittest.TestCase):
    def test_aging_boosts_waiting_job_above_new_arrival(self) -> None:
        policy = AgingPolicy(aging_interval_ms=10_000, aging_step=2, max_age_bonus=10)
        old_job = DispatchJob(
            job_id="job-old",
            tenant_id="acme",
            queue_name="default",
            base_priority=5,
            enqueued_at_ms=0,
            earliest_run_ms=0,
        )
        new_job = DispatchJob(
            job_id="job-new",
            tenant_id="acme",
            queue_name="default",
            base_priority=10,
            enqueued_at_ms=40_000,
            earliest_run_ms=40_000,
        )
        # At t=40_000: old_job has +8 bonus -> 13; new_job has +0 -> 10.
        picked = select_next_eligible([new_job, old_job], 40_000, policy=policy)
        self.assertIsNotNone(picked)
        assert picked is not None
        self.assertEqual(picked.job_id, "job-old")

    def test_fifo_tie_break_on_equal_effective_priority(self) -> None:
        policy = AgingPolicy(aging_interval_ms=100_000, aging_step=0, max_age_bonus=0)
        later = DispatchJob("j-b", "t1", "q", 5, enqueued_at_ms=200, earliest_run_ms=200)
        earlier = DispatchJob("j-a", "t1", "q", 5, enqueued_at_ms=100, earliest_run_ms=100)
        picked = select_next_eligible([later, earlier], 500, policy=policy)
        self.assertIsNotNone(picked)
        assert picked is not None
        self.assertEqual(picked.job_id, "j-a")

    def test_delayed_jobs_remain_ineligible(self) -> None:
        delayed = DispatchJob("j-del", "t1", "q", 99, enqueued_at_ms=0, earliest_run_ms=10_000)
        ready = DispatchJob("j-rdy", "t1", "q", 1, enqueued_at_ms=0, earliest_run_ms=0)
        picked = select_next_eligible([delayed, ready], 5_000)
        self.assertIsNotNone(picked)
        assert picked is not None
        self.assertEqual(picked.job_id, "j-rdy")


class TestTieredBillingEngine(unittest.TestCase):
    def setUp(self) -> None:
        self.brackets = [
            PriceBracket(up_to=100, unit_price_minor=10, label="starter"),
            PriceBracket(up_to=500, unit_price_minor=7, label="growth"),
            PriceBracket(up_to=None, unit_price_minor=5, label="scale"),
        ]

    def test_marginal_charge_spans_two_brackets(self) -> None:
        res = compute_tiered_charge(250, self.brackets)
        self.assertEqual(res.subtotal_minor, 100 * 10 + 150 * 7)
        self.assertEqual(len(res.line_items), 2)

    def test_marginal_charge_spans_all_three_brackets(self) -> None:
        res = compute_tiered_charge(600, self.brackets)
        self.assertEqual(res.subtotal_minor, 100 * 10 + 400 * 7 + 100 * 5)
        self.assertEqual(res.total_minor, 4_300)

    def test_zero_units_returns_zero_charge(self) -> None:
        res = compute_tiered_charge(0, self.brackets)
        self.assertEqual(res.total_minor, 0)
        self.assertEqual(res.line_items, ())


if __name__ == "__main__":
    unittest.main()
'''

TEST_WEBHOOK_MJS = '''import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  signWebhookPayload,
  verifyWebhookSignature,
} from "../packages/gateway/signing/webhook_verify.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SECRET = "whsec_test_secret_material_01";
const BODY = JSON.stringify({ id: "evt_1", type: "invoice.paid", created_at: 1700000000 });

const TESTS = [];
function test(name, fn) {
  TESTS.push({ name, fn });
}

test("w01_valid_signature_within_skew", () => {
  const header = signWebhookPayload(SECRET, 1_700_000_000, BODY);
  const res = verifyWebhookSignature({
    secret: SECRET,
    rawBody: BODY,
    headerValue: header,
    nowSec: 1_700_000_030,
    maxSkewSec: 300,
  });
  assert.equal(res.valid, true);
});

test("w02_future_timestamp_outside_skew_rejected", () => {
  const header = signWebhookPayload(SECRET, 1_700_000_600, BODY);
  const res = verifyWebhookSignature({
    secret: SECRET,
    rawBody: BODY,
    headerValue: header,
    nowSec: 1_700_000_000,
    maxSkewSec: 300,
  });
  assert.equal(res.valid, false);
  assert.equal(res.reason, "timestamp_out_of_range");
});

test("w03_uses_timing_safe_equal_and_rejects_bad_digest", () => {
  const src = fs.readFileSync(
    path.join(__dirname, "..", "packages", "gateway", "signing", "webhook_verify.mjs"),
    "utf8",
  );
  assert.match(src, /timingSafeEqual/);
  const bad = "t=1700000000,v1=" + "a".repeat(64);
  const res = verifyWebhookSignature({
    secret: SECRET,
    rawBody: BODY,
    headerValue: bad,
    nowSec: 1_700_000_000,
    maxSkewSec: 300,
  });
  assert.equal(res.valid, false);
});

let passed = 0;
let failed = 0;
for (const { name, fn } of TESTS) {
  try {
    fn();
    console.log(`PASS ${name}`);
    passed += 1;
  } catch (err) {
    console.error(`FAIL ${name}: ${err.message}`);
    failed += 1;
  }
}
console.log(`NODE_SUMMARY: passed=${passed} failed=${failed}`);
process.exit(failed === 0 ? 0 : 1);
'''

DOMAINS = (
    "accounts",
    "analytics",
    "audit",
    "billing",
    "catalog",
    "compliance",
    "dispatch",
    "fraud",
    "inventory",
    "notifications",
    "orders",
    "payments",
    "reconciliation",
    "reporting",
    "settlement",
    "webhooks",
)

LAYERS = ("adapters", "controllers", "models", "policies", "validators")

JS_PACKAGES = (
    "gateway",
    "sdk_client",
    "telemetry_bridge",
    "schema_runtime",
    "event_bus",
    "ui_tokens",
    "auth_middleware",
    "retry_kit",
)

JS_MODULES = (
    "codec",
    "constants",
    "errors",
    "formatter",
    "guards",
    "headers",
    "index",
    "limits",
    "mapper",
    "normalizer",
    "parser",
    "policy",
    "registry",
    "serializer",
    "validator",
)


def _write(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    _write(
        workspace / "package.json",
        json.dumps(
            {
                "name": "fleet-platform",
                "private": True,
                "type": "module",
                "version": "1.2.0",
            },
            indent=2,
        )
        + "\n",
    )
    _write(
        workspace / "pyproject.toml",
        "[project]\nname = \"fleet-platform\"\nversion = \"1.2.0\"\nrequires-python = \">=3.11\"\n",
    )
    _write(
        workspace / "README.md",
        "# Fleet Platform Monorepo\n\nPolyglot services, ESM packages, JSON schemas, and environment configs.\n",
    )

    # Core Python packages + scaffold tree (>= 16 KB bare relative path listing)
    _write(workspace / "services" / "__init__.py", "")
    for domain in DOMAINS:
        _write(workspace / "services" / domain / "__init__.py", "")
        for layer in LAYERS:
            mod_dir = workspace / "services" / domain / layer
            _write(mod_dir / "__init__.py", "")
            py_body = (
                f'"""Domain module for {domain}/{layer}."""\n\n'
                f"from __future__ import annotations\n\n"
                f'COMPONENT = "{domain}.{layer}"\n\n\n'
                f"def describe_{domain}_{layer}() -> str:\n"
                f'    """Return canonical identifier for this scaffold component."""\n'
                f"    return COMPONENT\n"
            )
            _write(mod_dir / f"{domain}_{layer}_handler.py", py_body)
            _write(
                workspace / "schemas" / domain / f"{domain}_{layer}.schema.json",
                json.dumps(
                    {
                        "$schema": "https://json-schema.org/draft/2020-12/schema",
                        "title": f"{domain}.{layer}",
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "version": {"type": "integer", "minimum": 1},
                        },
                        "required": ["id"],
                    },
                    indent=2,
                )
                + "\n",
            )

    # Add extra nested ESM packages + env configs + docs so bare listing is comfortably >= 16 KB
    for pkg in JS_PACKAGES:
        for mod in JS_MODULES:
            mjs_body = (
                f'export const MODULE_ID = "{pkg}/{mod}";\n'
                f"export function getModuleId() {{\n"
                f"  return MODULE_ID;\n"
                f"}}\n"
            )
            _write(workspace / "packages" / pkg / "modules" / f"{pkg}_{mod}.mjs", mjs_body)

    for env in ("dev", "staging", "prod"):
        for domain in DOMAINS:
            _write(
                workspace / "config" / env / f"{domain}_service.json",
                json.dumps({"service": domain, "env": env, "retries": 3, "timeout_ms": 5000}, indent=2) + "\n",
            )

    for domain in DOMAINS:
        _write(
            workspace / "docs" / "services" / f"{domain}_architecture.md",
            f"# {domain.title()} Service\n\nOperational overview for the `{domain}` bounded context.\n",
        )

    # Overwrite/place the 3 core 260-300L (10-11 KB) modules with isolated surgical bugs
    _write(workspace / "services" / "dispatch" / "routing" / "__init__.py", "")
    _write(workspace / "services" / "dispatch" / "routing" / "priority_queue.py", PRIORITY_QUEUE_PY)
    _write(workspace / "services" / "billing" / "pricing" / "__init__.py", "")
    _write(workspace / "services" / "billing" / "pricing" / "tier_engine.py", TIER_ENGINE_PY)
    _write(workspace / "packages" / "gateway" / "signing" / "webhook_verify.mjs", WEBHOOK_VERIFY_MJS)

    # Visible baseline tests
    _write(workspace / "tests" / "test_platform.py", TEST_PLATFORM_PY)
    _write(workspace / "tests" / "test_webhook_verify.mjs", TEST_WEBHOOK_MJS)

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Bench Setup"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.invalid"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial fleet-platform monorepo"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
