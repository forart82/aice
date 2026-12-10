# Engineering Task: Fix Cross-Crate Concurrency and Accounting Invariants in `jobgrid`

The `jobgrid` Rust workspace implements a sharded, rate-limited job lease coordinator across four crates (`jobgrid-types`, `jobgrid-quota`, `jobgrid-lease`, and `jobgrid-coord`). Several integration and unit tests are currently failing due to four cross-crate concurrency and state-invariant bugs.

## Required Behavioral Contracts

### 1. Monotonic Fencing Tokens & Strict Lease Validation (`jobgrid-lease`, `jobgrid-coord`)
- Each job must have a strictly monotonic `FencingToken` sequence starting at `1` (`1, 2, 3, ...`) across its entire lifetime. Re-issuing a lease after expiration or retry must never reset the job's fencing token back to `1`.
- Lease operations (`renew_lease`, `ack_complete`, `nack_retry`) must validate the active lease in this exact order:
  1. If no active lease exists for `job_id`, return `Err(GridError::NoActiveLease(job_id))`.
  2. If `token != lease.fencing_token`, return `Err(GridError::StaleFencingToken { job_id, expected, got })`.
  3. If `worker_id != lease.worker_id`, return `Err(GridError::WorkerMismatch { job_id, expected, got })`.
  4. If `now >= lease.expires_at`, return `Err(GridError::LeaseExpired { job_id, expired_at, now })` without mutating the lease, job state, or tenant quota.
- `renew_lease` must clamp the requested TTL to `1..=max_ttl_ticks` (rejecting `0` with `GridError::InvalidInput`) and set `expires_at = now.saturating_add(clamped_ttl)`.

### 2. Exact In-Flight Quota Accounting (`jobgrid-quota`, `jobgrid-coord`)
- `ShardedRateLimiter::try_acquire(tenant, now)` must check `in_flight < max_in_flight` **before** consuming a rate-limit token so concurrency-capped calls never waste bucket tokens.
- `ShardedRateLimiter::release_in_flight(tenant)` must return `Err(GridError::InvariantViolation(...))` if `in_flight` is already `0`, rather than silently saturating to `0`.
- An in-flight permit is acquired exclusively on `claim_next` (transition `Queued -> Leased`) and released **exactly once** on any transition out of `Leased`:
  - `ack_complete`
  - `nack_retry` (both when requeued for retry **and** when moved to `DeadLetter`)
  - `reap_expired` (both when requeued for retry **and** when moved to `DeadLetter`)
  - `cancel_job` when the cancelled job was `Leased` (and its active lease must also be removed from `LeaseTable`)
- Calling `cancel_job` on a `Queued` job must **not** decrement tenant `in_flight`.
- `JobCoordinator::audit_invariants()` must report zero violations after any sequence of valid operations.

### 3. Fractional Token Bucket Refill & Boundary Safety (`jobgrid-quota`)
- `TokenBucket::refill(now)` must preserve fractional token accumulation across small tick increments (e.g., `3` tokens per `10` ticks polled every `1` tick must still refill `3` tokens after `10` ticks).
- If `now <= last_refill_tick`, `refill(now)` must be a safe no-op without integer underflow.
- When `tokens` reaches `burst_capacity`, any fractional carry remainder must be reset to `0` so idle buckets cannot hoard fractional credit above `burst_capacity`.
- `TokenBucket::ticks_until_available(cost)` must compute the exact minimum number of ticks required (accounting for current tokens and fractional carry) to reach `cost`.

### 4. Deadlock-Free Work Stealing & Routing Consistency (`jobgrid-lease`, `jobgrid-coord`)
- `JobCoordinator::steal_work(from_shard, to_shard, max_count)` must acquire shard locks in canonical ascending shard index order (`min` then `max`) so concurrent steals in opposite directions (`0 -> 1` and `1 -> 0`) never deadlock.
- When `from_shard == to_shard` or `max_count == 0`, `steal_work` must validate shard bounds and return an empty `StealReport` without deadlocking.
- `ShardQueue::pop_stealable(max_count, now)` must steal only `Queued` jobs that are ready (`ready_at <= now`), in dispatch priority order (highest `priority` first, then earliest `submitted_at`, then lowest `id`), and accurately decrement `queued_count`.
- Stolen jobs must have their `shard_id` updated to `to_shard` and the coordinator's `job_shards` routing table updated atomically so subsequent `claim_next`, `ack_complete`, `nack_retry`, and `cancel_job` work seamlessly and `audit_invariants()` remains clean.

## Requirements
1. Diagnose and fix all four bugs cleanly across the affected workspace crates without altering public signatures or weakening/deleting existing tests.
2. Add at least 3 targeted new unit/integration tests covering concurrent opposing `steal_work` calls, fencing/expiry races, quota conservation, and fractional token refill edge cases.
3. Ensure `cargo test --workspace --offline` passes completely and `cargo clippy --workspace --all-targets --offline -- -D warnings` passes with zero warnings.
