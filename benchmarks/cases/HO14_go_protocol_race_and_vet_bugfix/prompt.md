# Fix Concurrency Races, Static Analysis Issues, and Protocol State-Machine Bugs in `fluxbroker`

This Go module (`example.com/fluxbroker`) implements a standard-library multiplexed topic broker with a wire frame protocol (`pkg/protocol`), a fencing-token lease coordinator (`pkg/lease`), a thread-safe metrics registry (`pkg/metrics`), and an integrated broker with wildcard routing and audit logging (`pkg/broker`).

The test suite currently fails under `go test -race ./...` and `go vet ./...` reports static analysis diagnostics. Several protocol, lease, routing, and concurrency invariants are violated across the packages.

## Required Behavioral Contracts

### 1. Protocol Session State Machine (`pkg/protocol`)
- **Draining semantics (`Session.HandleFrame`)**:
  - When a session is in `StateDraining`, receiving `FramePublish` MUST be rejected with `ErrSessionDraining` (incrementing `FramesRejected` in `SessionStats`).
  - While in `StateDraining`, `FrameAck`, `FrameHeartbeat`, and `FrameClose` MUST remain accepted (`FrameClose` transitions to `StateClosed`).
  - When in `StateClosed`, `FrameClose` is idempotent (`nil` error); all other frames MUST return `ErrSessionClosed`.
- **Idempotent ACK handling (`Session.RecordAck`)**:
  - If `seq == 0` or `seq > lastSentSeq`, return `(false, ErrUnknownSequence)`.
  - If `seq` is currently pending, remove it from pending, mark it acknowledged, advance `HighestContiguousAck` across all newly contiguous acknowledged sequence numbers (pruning acknowledged entries `<= HighestContiguousAck`), and return `(true, nil)`.
  - If `seq` was already acknowledged (`seq <= HighestContiguousAck` or already recorded in the acknowledged set), increment `DuplicateAcks` and return `(false, nil)` without error.
- **Concurrency safety**: All methods on `Session` (including `State()`, `Stats()`, `Transition()`, `NextSeq()`, `RecordAck()`, `HandleFrame()`, and `IsIdle()`) MUST be race-free under `go test -race`.

### 2. Fencing-Token Lease Coordinator (`pkg/lease`)
- **Expiry boundary (`Lease.IsExpired`)**: A lease with `ExpiresAt` is expired whenever `now` is equal to or after `ExpiresAt` (`!now.Before(l.ExpiresAt)`).
- **Monotonic fencing tokens (`Coordinator.Acquire`)**:
  - Every successful `Acquire` MUST allocate a strictly monotonically increasing global fencing token (`uint64`, starting at `1` across the entire coordinator), including when replacing an expired lease or re-acquiring a previously released resource.
  - If an active (non-expired) lease already exists for `resource` (even for the same owner), `Acquire` MUST return `ErrLeaseHeld`.
- **Renewal validation (`Coordinator.Renew`)**:
  - Must return `ErrInvalidTTL` if `ttl <= 0`, `ErrLeaseNotFound` if no lease record exists for `resource`, `ErrLeaseExpired` (removing the expired record) if the lease is already expired at `now`, and `ErrFencingTokenMismatch` if either `owner` or `token` does not match the active lease.
  - On success, extends `ExpiresAt = now.Add(ttl)` while preserving `Token`, `GrantedAt`, `Owner`, and `Resource`.
- **Concurrency safety**: `Acquire`, `Renew`, `Release`, `Validate`, `SweepExpired`, `ActiveLeases`, and `HighestToken` MUST be race-free under `go test -race` and return value copies (never exposing shared mutable pointers).

### 3. Metrics Registry & Static Analysis (`pkg/metrics`)
- Eliminate all `go vet ./...` diagnostics across the repository (including lock-value copies and `fmt.Sprintf` format mismatches).
- `Registry.FormatSummary()` MUST format exactly: `"registry=<name> counters=<counter_count> gauges=<gauge_count>"`.
- All `Registry` methods (`Inc`, `SetGauge`, `Counter`, `Gauge`, `Snapshot`, `FormatSummary`) MUST be race-free under `go test -race`.

### 4. Broker Routing, Lease Gating, Defensive Copies, and Cleanup (`pkg/broker`)
- **Topic matching (`MatchTopic(pattern, topic)`)**:
  - Dot-separated segments. Empty `pattern` or empty `topic` returns `false`.
  - `*` matches exactly one segment.
  - `#` is valid ONLY as the final segment of `pattern` (non-terminal `#` such as `"#.eu"` returns `false`) and matches **zero or more** trailing segments (for example, `"orders.#"` matches `"orders"`, `"orders.created"`, and `"orders.created.eu"`; `"#"` matches any non-empty topic).
- **Lease-gated publish (`Broker.Publish`)**:
  - Reject empty topics or topics containing `*` or `#` with `ErrInvalidTopic`.
  - Enforce session state (`StateDraining` -> `protocol.ErrSessionDraining`, `StateClosed` -> `protocol.ErrSessionClosed`, other non-active -> `protocol.ErrSessionNotActive`).
  - When `leaseResource != ""`, validate `(leaseResource, fencingToken)` via `Broker.Leases().Validate(...)` BEFORE delivering to any subscriber. If invalid, increment metric `"rejected_lease"` by `1`, record an audit event (`"publish_rejected_lease"`), and return `ErrInvalidLease`.
  - Deliver an independent defensive copy of `payload` to each matching subscriber so mutating the caller's buffer or one subscriber's received `Message.Payload` cannot corrupt other subscribers or race.
  - Non-blocking delivery: if a subscriber's buffer is full, do not block; increment `DroppedCount` in `PublishResult`, the subscriber's `Dropped()` count, and the `"dropped_messages"` metric.
- **Session cleanup & subscription concurrency (`Broker.CloseSession`, `Subscription`, `AuditLog`)**:
  - `CloseSession` MUST close and remove all subscriptions owned by that session so no further messages are delivered to them and concurrent `Publish`/`CloseSession`/`Unsubscribe` never races or panics with send-on-closed-channel.
  - `AuditLog.Record`, `AuditLog.Recent`, and `AuditLog.Count` MUST be race-free, and `Recent` MUST return an independent slice copy.

## Requirements
1. Keep all existing public package paths, types, method signatures, and sentinel error values intact.
2. Do not delete or weaken any existing baseline tests.
3. Add at least **3 new top-level Go unit tests** (`func Test...`) covering the fixed protocol, lease, routing, and concurrency edge cases.
4. Ensure both `go vet ./...` (zero warnings) and `go test -race -v -count=1 ./...` pass cleanly before finishing.
