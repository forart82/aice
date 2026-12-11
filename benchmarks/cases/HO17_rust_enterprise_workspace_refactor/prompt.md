# Engineering Ticket: Multi-Tenant Effective-Date Contract Refactor & Policy/FX/Reconciliation Fixes

## Workspace Overview

This repository is a 5-crate Rust workspace implementing **Meridian Ledger**, an enterprise multi-tenant double-entry accounting, policy, FX, and statement reconciliation platform:

- `crates/ledger-model` — Core domain types (`Currency`, `Money`, `Account`, `TenantId`, `JournalEntry`, `QueryScope`, `TimeBasis`, `ExchangeRate`, `PolicyRule`, `QuotaLimit`, `LedgerError`).
- `crates/ledger-policy` — Declarative policy DSL parser, fee schedules, rolling quota registry, compliance screening, audit trail, and `PolicyEvaluator` implementation.
- `crates/ledger-storage` — `LedgerStore` repository trait, `InMemoryLedgerStore`, CRC-32 WAL codec, snapshots, secondary indices, and structured query planner.
- `crates/ledger-engine` — `FxConverter`, `PostingEngine`, `ReconciliationEngine`, `TrialBalanceEngine`, `AgingEngine`, `PeriodCloseManager`, `NettingEngine`, and `LedgerService`.
- `crates/ledger-cli-api` — JSON/CSV codecs, batch importers, report formatters, CLI dispatcher, HTTP-style `ApiRouter`, and workspace integration tests.

Running `cargo test --workspace` currently compiles cleanly with zero clippy warnings, but 5 integration contract tests in `crates/ledger-cli-api/tests/workspace_integration.rs` fail due to an incomplete multi-tenant `LedgerStore` contract and production defects across policy evaluation, FX conversion/allocation, posting idempotency/dry-run handling, bank reconciliation, and API scope parsing.

---

## Required Changes

### 1. Cross-Crate `LedgerStore` Contract Refactor (`ledger-storage` & callers in `ledger-engine`)

Update the `LedgerStore` trait in `crates/ledger-storage/src/store.rs` so read and idempotency operations enforce strict tenant isolation and accounting time-basis semantics (`TimeBasis::EffectiveAt` vs `TimeBasis::PostedAt`). Change these three trait method signatures to:

```rust
fn list_entries(
    &self,
    scope: &QueryScope,
    account_id: Option<&AccountId>,
) -> Result<Vec<JournalEntry>, LedgerError>;

fn account_balance(
    &self,
    scope: &QueryScope,
    account_id: &AccountId,
    currency: Currency,
) -> Result<Money, LedgerError>;

fn find_by_idempotency_key(
    &self,
    tenant_id: &TenantId,
    key: &str,
) -> Result<Option<JournalEntry>, LedgerError>;
```

Update `InMemoryLedgerStore` (`crates/ledger-storage/src/memory.rs`) and all workspace callers:
- Index idempotency keys by `(TenantId, String)` instead of bare `String` (both on `append_entry` and when replaying WAL records in `InMemoryLedgerStore::from_wal_records`).
- In `list_entries(scope, account_id)`, include only entries where `scope.matches_entry(entry)` is true (and `entry.touches_account(acct)` when `account_id` is `Some`). Sort returned entries deterministically by `(entry.timestamp_for(scope.time_basis), entry.sequence_no, entry.id)`.
- In `account_balance(scope, account_id, currency)`, compute the checked sum of `entry.net_effect_for_account(account_id, currency)` across entries matching `scope` and `Some(account_id)`.
- Update `PostingEngine` (`crates/ledger-engine/src/posting.rs`) and `ReconciliationEngine` (`crates/ledger-engine/src/reconcile.rs`) to pass `&QueryScope` and `&TenantId` through the refactored trait methods.

### 2. Policy Rule Precedence, Fee Stacking, and Rolling Quota Isolation (`crates/ledger-policy/src/evaluator.rs`)

Fix `RuleBasedPolicyEvaluator` so evaluation obeys these exact invariants:
- **Deterministic priority ordering:** Filter matching rules via `rule.matches(ctx)` and sort by **descending** `priority`, breaking ties by `rule.id` lexicographically ascending. Record matched rule IDs in that sorted order.
- **Outcome precedence:**
  - If any matched rule is `PolicyAction::Deny { reason }`, the outcome is `DecisionOutcome::Denied { reason }` using the highest-priority `Deny` rule's reason. Lower-priority `Allow` or `RequireApproval` rules must never override a `Deny`.
  - Otherwise, if any matched rule is `PolicyAction::RequireApproval { reason }`, the outcome is `DecisionOutcome::PendingApproval { reason }` using the highest-priority `RequireApproval` rule's reason.
  - Otherwise, the outcome is `DecisionOutcome::Approved`.
- **Fee stacking:** Calculate each matched `PolicyAction::ApplyFee` rule's fee via `compute_rule_fee_minor(ctx.gross_minor, bps, flat_minor)?`. If any matched fee rule has `FeeStacking::Exclusive`, `fee_minor` equals ONLY the highest-priority exclusive rule's fee. Otherwise, `fee_minor` is the checked sum of all matched `FeeStacking::Additive` rules' fees.
- **Tenant-scoped rolling quotas & non-mutation:**
  - Isolate quota event storage by `(TenantId, AccountId, Currency)` (e.g., `QuotaKey`) in both `evaluate` and `recorded_quota_usage`.
  - Use a strict half-open rolling window `(effective_at - window_secs, effective_at]`: include prior events with `ev.timestamp <= ctx.effective_at` and `ctx.effective_at.as_secs().saturating_sub(ev.timestamp.as_secs()) < limit.window_secs`. Events strictly in the future (`ev.timestamp > ctx.effective_at`) or at/older than `effective_at - window_secs` do not count toward the window.
  - Evaluate enabled matching `QuotaLimit`s in deterministic `limit.id` ascending order. Track `quota_used_minor` and the tightest `quota_limit_minor`. If `used.checked_add(ctx.gross_minor.abs()) > limit.max_minor`, append `limit.id` to `matched_rule_ids` and, if the outcome is not already `Denied`, set `outcome = DecisionOutcome::Denied { reason: format!("quota exceeded for rule {}", limit.id) }`.
  - **Non-mutation invariant:** Record a `QuotaEvent` into the bucket **only** when `matches!(outcome, DecisionOutcome::Approved) && !ctx.dry_run`. Denied postings, pending-approval postings, and dry-run evaluations must never mutate quota state.

### 3. Exact FX Rounding, Split Conservation, Idempotency Conflicts & Dry-Run (`crates/ledger-engine/src/fx.rs`, `crates/ledger-engine/src/posting.rs`)

- **`FxConverter::convert_amount`:** Replace floating-point truncation with exact `i128` scaled arithmetic (`amount.minor() * rate.rate_micros() / RATE_SCALE`) using symmetric **Half-to-Even (Banker's) rounding** (round magnitude with ties-to-even, reapply sign, and return `LedgerError::ArithmeticOverflow` on `i64` overflow).
- **`FxConverter::allocate_converted_splits`:** Implement **Largest-Remainder (Hamilton) allocation** in `i128` so allocated legs always sum to `total_target.minor()` for both positive and negative amounts:
  - Compute `base_i = (total * weight_i) / total_weight` (truncating toward zero) and remainder magnitude `rem_i = ((total * weight_i) % total_weight).abs()`.
  - Distribute `residual = total - sum(base_i)` in units of `residual.signum()` (`+1` or `-1`), one unit each to the `|residual|` legs with the largest `rem_i`, breaking ties by smallest original index `i`.
- **`PostingEngine::post_entry`:**
  - Perform tenant-scoped idempotency lookup (`store.find_by_idempotency_key(&cmd.tenant_id, key)`). If an existing entry is found:
    - If `existing.payload_fingerprint == cmd.canonical_fingerprint()`, return `Ok(PostOutcome::Deduplicated(existing))` without re-evaluating/mutating quota or appending to storage.
    - If fingerprints differ, return `Err(LedgerError::IdempotencyConflict { tenant_id: cmd.tenant_id.clone(), key: key.clone() })`.
  - When `cmd.dry_run` is `true`, run full validation and policy evaluation (with `dry_run: true`) and return `Ok(PostOutcome::DryRun(entry))` **without** appending to `LedgerStore`.

### 4. Two-Pass Non-Reusing Reconciliation (`crates/ledger-engine/src/reconcile.rs`)

Fix `ReconciliationEngine::reconcile`:
- Query internal entries via `self.store.list_entries(&req.scope, Some(&req.clearing_account))?`.
- Enforce strict 1-to-1 matching: once an internal clearing line is matched, it cannot be reused by any subsequent external line.
- Execute two deterministic passes over external lines (in input order):
  - **Pass 1 (`MatchKind::ExactReference`):** For external lines with non-empty `reference`, find unmatched internal lines with matching `currency`, exact `signed_minor`, exact `reference`, and `value_date.abs_diff(effective_at) <= req.max_date_skew_secs` (inclusive boundary). Break ties by `(date_skew_secs, effective_at, entry_id, line_index)` ascending.
  - **Pass 2 (`MatchKind::AmountAndWindow`):** For still-unmatched external lines, find unmatched internal lines with matching `currency`, exact `signed_minor`, `value_date.abs_diff(effective_at) <= req.max_date_skew_secs` (inclusive), **and** at least one of `ext.reference` or `internal.reference` is empty (never auto-match two non-empty conflicting references). Break ties identically by `(date_skew_secs, effective_at, entry_id, line_index)` ascending.
- Order `report.matched` deterministically by the external line's original input index.
- Compute `net_discrepancy_by_currency` using signed minor amounts (not `.abs()`): for every unmatched external line add `+ext.signed_minor`, and for every unmatched internal line subtract `-internal.signed_minor`.

### 5. API Scope Validation & Time-Basis Propagation (`crates/ledger-cli-api/src/router.rs`)

- Require an explicit, non-empty tenant identifier via header `x-tenant-id` or query parameter `tenant_id` on tenant-scoped endpoints. If missing or blank, return HTTP `400 Bad Request` (`ApiError::bad_request`) rather than falling back to `"default"`.
- Parse optional query parameter `time_basis` using `TimeBasis::parse_label`: default to `TimeBasis::EffectiveAt` when omitted/blank, accept `"effective"` / `"posted"`, and return HTTP `400 Bad Request` for any invalid value.

---

## Testing & Verification Requirements

1. Do not delete or weaken any existing tests.
2. Add focused unit and/or integration tests covering the refactored `LedgerStore` contract, policy precedence & quota window boundaries, FX rounding & negative split conservation, idempotency conflicts & dry-run isolation, reconciliation edge cases, and API scope validation.
3. Verify the full workspace compiles, passes all tests, and has zero static analysis warnings using:

```bash
cargo test --workspace && cargo clippy --workspace --all-targets --offline -- -D warnings
```
