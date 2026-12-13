# Monorepo Task Lease, Atomic Journal, and Web Codec Fix

This repository is a monorepo with 3 Rust crates (`crates/task-model`, `crates/task-queue`, `crates/task-store`) and a Node.js frontend helper package (`packages/web`).

## Requirements
1. Inspect the crates and `packages/web` to understand the lease epoch fencing, priority scheduling, atomic batch commit, and status codec contracts.
2. Fix the bugs across all four modules:
   - `crates/task-model/src/task.rs`:
     - `TaskPriority::weight()` must return `Low=1`, `Normal=2`, `High=3`, `Critical=4`.
     - `TaskLease::is_expired(now_ms)` must treat `now_ms >= self.expires_at_ms` as expired.
   - `crates/task-queue/src/scheduler.rs`:
     - Order ready tasks by descending `priority.weight()`, then ascending `created_at_ms`, then ascending `seq` (FIFO tie-breaker).
     - `complete(task_id, epoch, now_ms)` must fence stale epochs (`epoch != active_lease.epoch` -> `Err(QueueError::StaleLeaseEpoch)`), and reject expired leases (`active_lease.is_expired(now_ms)` -> `Err(QueueError::LeaseExpired)`).
   - `crates/task-store/src/journal.rs`:
     - `AtomicJournal::commit_batch(batch_id, idempotency_key, ops)` must validate ALL operations before mutating state (all-or-nothing rollback: a validation failure must leave `records` and `idempotency_index` completely unchanged).
     - Repeating the same non-empty `idempotency_key` must return the original `CommitReceipt` without appending duplicate records (while rejecting a conflicting payload under the same key with `StoreError::IdempotencyConflict`).
   - `packages/web/src/status_codec.js`:
     - Map `"LEASE_EXPIRED"` -> `"expired"` and `"LEASE_FENCED"` -> `"fenced"` cleanly alongside existing statuses.
3. Preserve all existing baseline tests and add at least 3 new Rust `#[test]` functions covering boundary expiry, stale epoch fencing, and atomic batch rollback/idempotency.
4. Ensure `cargo test --workspace --offline`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, and `node --test packages/web/test/status_codec.test.js` pass with zero warnings.
