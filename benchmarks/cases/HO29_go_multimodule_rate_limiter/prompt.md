# Go Multi-Package Quota Broker, Race-Safe Sliding Window & Audit Bugfix

This repository implements `quotabroker`, a multi-package Go rate-limiting and quota-enforcement engine with per-tenant/endpoint policies (`internal/policy`), fractional token buckets (`internal/bucket`), sliding-window counters (`internal/window`), admission broker (`internal/broker`), audit CSV exporter (`internal/audit`), and CLI entrypoint (`cmd/quotactl`).

## Requirements
1. Inspect the packages under `internal/`, `cmd/quotactl/main.go`, and the test files `internal/**/*_test.go`.
2. Fix the defects across the 5 internal packages while preserving existing public APIs:
   - `internal/policy/policy.go`:
     - `Rule.Validate()` must reject `Burst <= 0`, `RefillPerSec <= 0`, `WindowMs <= 0`, or `WindowMax <= 0` for **all** tiers (currently skips `Burst` and `RefillPerSec` checks for `"standard"`).
     - `Registry.Resolve(tenant, endpoint)` must check for an exact `(tenant, endpoint)` override first before falling back to the tenant default (`endpoint == "*"`).
   - `internal/bucket/bucket.go`:
     - `Bucket.AllowN(nowMs, cost)` must:
       1. Refill tokens proportionally using elapsed milliseconds (`float64(elapsedMs) * refillPerSec / 1000.0`) clamped to `Burst` (not `Burst - 1` and not truncating sub-second ticks).
       2. Reject `cost <= 0` as invalid (`AllowN` returns `allowed=false, retryAfterMs=0` without mutating state).
       3. When `tokens < float64(cost)`, leave `tokens` **unchanged** (no partial drain!) and compute `retryAfterMs = int64(math.Ceil((float64(cost) - tokens) * 1000.0 / refillPerSec))`.
   - `internal/window/sliding.go`:
     - Fix the data race on concurrent `Count`, `Record`, and `Prune` calls by protecting shared map/slice state with `sync.Mutex`.
     - Retain timestamps within the inclusive boundary `nowMs - ts <= windowMs` (pruning only strictly older events where `nowMs - ts > windowMs`).
   - `internal/broker/broker.go`:
     - `Broker.Evaluate(req)` must check **both** sliding-window capacity (`currentCount + 1 <= rule.WindowMax`) and token-bucket availability **without** polluting the sliding window when a request is denied by the token bucket (only record the timestamp in the sliding window when the request is actually allowed!).
     - Populate `Decision.RetryAfterMs` with the bucket's `retryAfterMs` when denied by token bucket, or `max(1, oldestTs + rule.WindowMs - req.NowMs + 1)` when denied by sliding window.
   - `internal/audit/export.go`:
     - `FormatSummaryCSV(stats)` must emit header `tenant_id,allowed_count,denied_count,deny_rate_bps` with rows sorted deterministically by ascending `tenant_id`, and with `allowed_count` and `denied_count` in the right columns (currently swapped and unsorted).
3. Preserve all 12 baseline tests across `internal/` and add at least **4 new Go tests** (`func Test...`) covering:
   - concurrent `Broker.Evaluate` / `SlidingWindow` calls under `-race`,
   - fractional sub-second token refill + zero partial drain on denial + `RetryAfterMs` calculation,
   - sliding-window non-pollution when token bucket denies,
   - deterministic CSV audit sorting and column accuracy.
4. Ensure `go vet ./...` and `go test -race ./...` pass with zero warnings.
