# Engineering Ticket: Lease Fencing Propagation, Quota Lifecycle Rollback, WAL Recovery & Concurrency Race Fixes

## Context

The `github.com/chronoflow/engine` module is a stdlib-only multi-tenant distributed job orchestrator structured across 8 packages:

- `internal/model` — Domain models (`JobSpec`, `JobRecord`, `LeaseInfo`, `CompletionRequest`, `RenewLeaseRequest`), tenant quota profiles, canonical binary codec, and structured error sentinels.
- `internal/ratelimit` — Token bucket, sliding window, leaky bucket, and multi-tenant `QuotaManager`.
- `internal/wal` — CRC32-framed write-ahead log (`WAL`), segmented storage, and `Compactor`.
- `internal/dag` — Workflow DAG representation, validator, CPM wave planner, and conditional edge predicates.
- `internal/scheduler` — Fair-share priority queue, backoff/retry budget, worker registry, `LeaseManager`, `Orchestrator`, and `WorkflowRunner`.
- `internal/health` — Sliding-window circuit breaker, subsystem `Monitor`, and `Watchdog`.
- `internal/metrics` — Latency histograms, SLO evaluator, rolling rate tracker, and Prometheus/JSON `Registry`.
- `internal/gateway` — HTTP/JSON API `Gateway`, middleware stack, and TTL `IdempotencyStore`.

Recent staging soak tests uncovered a set of production regressions spanning quota accounting, WAL crash recovery/compaction, concurrent lease management (triggering the Go race detector), and end-to-end lease fencing propagation through the orchestrator and HTTP gateway.

## Required Fixes & Behavioral Contracts

### 1. Multi-Tenant Quota Accounting (`internal/ratelimit/quota_manager.go`)
1. **No Token Burn on Concurrency Rejection:** `QuotaManager.Acquire` must validate both per-tenant `MaxInFlight` and cluster-wide `GlobalMaxInFlight` capacity before consuming rate-limit tokens (or cleanly avoid mutating either token bucket when a concurrency cap rejects the request).
2. **Deficit-Based Burst Borrowing:** When a tenant's own token bucket lacks sufficient tokens for `units` and borrowing is permitted (`profile.AllowBurstBorrow && priority >= model.PriorityHigh`):
   - Compute the tenant's currently available tokens `tenantAvail` and the `deficit = float64(units) - tenantAvail`.
   - Reject with `model.ErrQuotaExceeded` (without consuming from either bucket) if `deficit > profile.MaxBurstBorrow` or if the global burst pool has fewer than `deficit` tokens available.
   - Otherwise drain `tenantAvail` from the tenant bucket and consume **only** `deficit` from the global burst pool, recording exact `TenantTokens` and `BorrowedTokens` on the returned `Reservation`.
3. **Strictly Idempotent `Release`:** Track active reservations by `Reservation.ID`. Calling `Release(res)` on an active reservation must decrement tenant and global `inFlight` counts once, remove it from the active set, and return `true`. Repeated calls for the same reservation or unknown/empty reservations must be safe no-ops returning `false` (never allowing negative in-flight counts).

### 2. WAL Segment Ordering, Torn-Tail Recovery & Compaction Fences (`internal/wal/log.go`, `internal/wal/compactor.go`)
1. **Numeric Segment Ordering:** `discoverSegmentIDs` in `internal/wal/log.go` must sort `seg-<N>.wal` files by numeric segment ID ascending (e.g., `seg-2.wal` before `seg-10.wal`), not lexicographically.
2. **Torn Final-Tail Truncation:** During `WAL.Replay`, if scanning the **final** active segment encounters `model.ErrTruncatedRecord` (partial trailing frame from a crash mid-write), truncate that final segment to the last clean frame offset via `seg.TruncateTo(offset)` and complete replay without error so subsequent appends continue cleanly. Any `model.ErrCorruptWAL` (e.g., CRC mismatch or bad magic) anywhere, or `model.ErrTruncatedRecord` inside a non-final sealed segment, must still return an error.
3. **Monotonic Fence Retention in Compaction:** In `internal/wal/compactor.go`:
   - Coalescing records for a job (`applyRecord` and `mergeCheckpoint`) must retain the maximum `FenceToken` ever seen for that job (`max(existing.MaxFenceToken, rec.FenceToken)`) rather than overwriting it with `0` on later events such as `OpJobCancelled`.
   - Track the global maximum fence token across all compacted jobs and prior checkpoints, store it in both `CheckpointSnapshot.MaxFenceToken` and the appended `OpSnapshotCheckpoint` WAL record's `FenceToken` field, and report it in `CompactionSummary.MaxFenceToken`.

### 3. LeaseManager Concurrency Safety & Fencing (`internal/scheduler/lease.go`)
1. **Race-Free Synchronization & Defensive Clones:** Eliminate all data races under `go test -race`. Hold `m.mu` across all read/validate/mutate operations (including `Renew` and `RestoreFenceFloor`), and return cloned `*model.LeaseInfo` values (`lease.Clone()`) from `Acquire`, `Renew`, `ValidateAndRelease`, `SweepExpired`, `GetLease`, and `ActiveLeases` so caller reads/mutations never race with internal manager state.
2. **Strict Fencing, Ownership & Expiry Precedence:** In both `Renew` and `ValidateAndRelease`, enforce validation in this exact order:
   - Invalid arguments (`jobID == ""`, `workerID == ""`, or `ttl <= 0` for `Renew`) -> `model.ErrInvalidInput`.
   - `fenceToken == 0` -> `model.ErrStaleFenceToken`.
   - No active lease for `jobID` -> `model.ErrNotFound`.
   - `lease.FenceToken != fenceToken` -> `model.ErrStaleFenceToken`.
   - `lease.WorkerID != workerID` -> `model.ErrConflict`.
   - `!now.Before(lease.ExpiresAt)` -> `model.ErrLeaseExpired`.
3. **Worker Index Cleanup & Monotonic Floor:** `SweepExpired` must also remove expired jobs from `byWorker` so `WorkerLeaseCount(workerID)` does not leak. `RestoreFenceFloor(minFence)` must be thread-safe and strictly monotonic (never decreasing `nextFence` if `minFence <= nextFence`).

### 4. Orchestrator & HTTP Gateway Integration (`internal/scheduler/engine.go`, `internal/gateway/server.go`)
1. **Quota Rollback & Terminal Release (`engine.go`):**
   - In `SubmitJob`, if duplicate job ID detection, WAL persistence, or queue insertion fails after acquiring quota, immediately release the acquired `ratelimit.Reservation`.
   - Track the active reservation per submitted job and release it **only** when the job transitions into a terminal state (`Succeeded`, `Cancelled`, or `DeadLettered`, including dead-lettering during `SweepExpiredLeases`). Jobs re-queued for retry must keep their reservation active until terminal settlement.
2. **Fenced Completion, Cloning & Recovery (`engine.go`):**
   - In `CompleteJob`, reject `req.FenceToken == 0` with `model.ErrStaleFenceToken`. If `LeaseManager.ValidateAndRelease` returns `model.ErrNotFound` for an existing job (e.g., lease already swept or job already settled), return `model.ErrStaleFenceToken` when `job.LastFenceToken > 0 && req.FenceToken <= job.LastFenceToken` (otherwise `model.ErrLeaseExpired`), without mutating job state, WAL, worker slots, or quota.
   - Store and return defensive clones in `RenewLease` and `GetJob`.
   - In `Recover`, track the maximum fencing token observed across all replayed WAL records (including `OpSnapshotCheckpoint` record `FenceToken`, `CheckpointSnapshot.MaxFenceToken`, and every `CompactedJobState.MaxFenceToken`) and call `o.leases.RestoreFenceFloor(maxFence)` so newly issued leases strictly exceed pre-crash fences.
3. **Gateway Wire Contract & HTTP Error Mapping (`server.go`):**
   - Forward `payload.FenceToken` from incoming JSON into `Orchestrator.RenewLease` (`POST /v1/leases/{id}/heartbeat`) and `Orchestrator.CompleteJob` (`POST /v1/leases/{id}/complete`).
   - Update `writeEngineError` status mappings:
     - `model.ErrStaleFenceToken` -> HTTP `409 Conflict` (`"code": "STALE_FENCE"`)
     - `model.ErrLeaseExpired` -> HTTP `410 Gone` (`"code": "LEASE_EXPIRED"`)
     - `model.ErrQuotaExceeded` -> HTTP `429 Too Many Requests` (`"code": "QUOTA_EXCEEDED"`)

## Acceptance Criteria

1. Fix all defects cleanly without modifying unrelated packages or weakening/deleting existing tests.
2. Add focused unit and concurrency/race tests covering the fixed edge cases (quota rollback/borrowing, WAL corruption vs. torn tail & compaction fencing, lease race/fencing, and gateway error status codes).
3. Verify zero static analysis issues and a 100% passing race-enabled test suite:
   ```bash
   go vet ./... && go test -race ./...
   ```
