# Engineering Task: Migrate `pulsebus` to Envelope v2 with Backpressure, Dead-Letter Routing, Replay, and Metrics Hooks

The `pulsebus` Node.js ESM package (`src/`) currently implements an Envelope v1 event-routing pipeline with passing baseline tests under `tests/`. You need to migrate the entire pipeline across `errors.js`, `envelope.js`, `metrics.js`, `store.js`, `publisher.js`, `router.js`, `replay.js`, `reporter.js`, `pipeline.js`, and `index.js` to the **Envelope v2 contract**, adding backpressure policies, retry + dead-letter routing, DLQ replay semantics, fault-isolated metrics hooks, and v2 operational reporting.

## Required Behavioral Contracts

### 1. Envelope v2 Schema & Legacy Upgrade (`src/envelope.js`, `src/errors.js`)
- Export `ENVELOPE_SCHEMA_VERSION = 2`.
- `createEnvelope({ id, topic, payload, partitionKey = "default", timestampMs, correlationId, attempt = 0, maxAttempts = 3, headers = {} })`:
  - Returns a v2 envelope object with exact fields:
    `{ schemaVersion: 2, id, topic, partitionKey, payload, timestampMs, correlationId, attempt, maxAttempts, headers }`.
  - Validation rules (throw `InvalidEnvelopeError` on violation):
    - `id`: non-empty string.
    - `topic`: non-empty string containing no whitespace.
    - `partitionKey`: non-empty string (defaults to `"default"` only when `undefined`; passing `""` or non-string throws `InvalidEnvelopeError`).
    - `timestampMs`: finite non-negative number (defaults to `Date.now()` when `undefined`).
    - `correlationId`: non-empty string (defaults to `id` when `undefined`; passing `""` or non-string throws `InvalidEnvelopeError`).
    - `attempt`: integer `>= 0`.
    - `maxAttempts`: integer `>= 1`.
    - `headers`: plain non-null non-array object (shallow-copied defensively).
    - `payload`: defensively cloned (`structuredClone`).
- `validateEnvelope(env)`: enforces strict v2 contract (`env.schemaVersion === 2` plus all field checks above), throwing `InvalidEnvelopeError` on any violation.
- `upgradeEnvelope(raw, defaults = {})`:
  - Throws `InvalidEnvelopeError` for non-objects or unsupported `schemaVersion` (anything other than `undefined`, `1`, or `2`).
  - If `raw.schemaVersion === 2`, validates and returns a defensive deep clone.
  - If `raw.schemaVersion === undefined` or `1` (legacy v1 `{ id, topic, payload, timestamp, headers }`), upgrades to v2 mapping `timestampMs = raw.timestampMs ?? raw.timestamp`, `partitionKey = raw.partitionKey ?? defaults.partitionKey ?? "default"`, `correlationId = raw.correlationId ?? raw.headers?.["x-correlation-id"] ?? raw.id`, `attempt = raw.attempt ?? 0`, `maxAttempts = raw.maxAttempts ?? defaults.maxAttempts ?? 3`, `headers = raw.headers ?? {}`, validates, and returns the cloned v2 envelope.
- `cloneEnvelope(env)`: returns an independent deep clone of a v2 envelope.

### 2. Fault-Isolated Metrics Hooks (`src/metrics.js`)
- Add `MetricsRegistry.subscribe(hookFn)` (throws `TypeError` if `hookFn` is not a function) returning an `unsubscribe()` function.
- Every `increment(name, by = 1)`, `gauge(name, value)`, and `observe(name, value)` call invokes all active hooks in registration order with `{ kind, name, value, total }`:
  - `increment`: `{ kind: "counter", name, value: by, total: newCounterValue }`
  - `gauge`: `{ kind: "gauge", name, value, total: value }`
  - `observe`: `{ kind: "observation", name, value, total: observationCount }`
- If a hook throws an error, catch and isolate it so subsequent hooks still run and pipeline operations are never disrupted; increment an internal `hookErrors` counter exposed in `snapshot()` as `{ counters, gauges, observations, hookErrors }`.

### 3. Partitioned EventStore & Dead-Letter Queue (`src/store.js`)
- `append(envelope)` validates the v2 envelope (`validateEnvelope`), stores a defensive clone at the next 0-based `offset` for `envelope.topic`, and returns `{ offset, envelope }`.
- Add `queryByCorrelation(correlationId)` returning defensively cloned envelopes across all topics matching `correlationId` in global insertion order.
- Add `queryByPartition(topic, partitionKey)` returning defensively cloned envelopes for `(topic, partitionKey)` in topic offset order.
- Add Dead-Letter Queue methods:
  - `appendDeadLetter({ envelope, reason, failedAtMs, routeName = null, originalTopic = null })`: upgrades/validates `envelope`, stores `{ envelope, reason, failedAtMs, routeName, originalTopic: originalTopic ?? envelope.topic }`. If a DLQ entry with the same `envelope.id` already exists, update it in place without creating duplicates.
  - `listDeadLetters(filter = {})`: supports optional filters `{ topic, reason, partitionKey, correlationId }` (matching `originalTopic` or `envelope.topic` for `topic`), returning cloned entries in insertion order.
  - `removeDeadLetter(envelopeId)`: removes entry by `envelope.id`, returning `true` if removed else `false`.
  - `deadLetterCount()`: returns count of active DLQ entries.

### 4. Backpressure-Aware Publisher (`src/publisher.js`)
- Support options `{ store, metrics, clock, maxPending = Infinity, backpressurePolicy = "reject", defaultMaxAttempts = 3 }`. Validate `backpressurePolicy` is one of `"reject"`, `"drop_oldest"`, `"dead_letter"` (else throw `PulseError`).
- `publish(...)` accepts either `(topic, payload, options = {})` or a single raw v1/v2 envelope object (`publish(rawEnvelope)`), producing a v2 envelope (assigning monotonic `msg-1`, `msg-2`, ... IDs when omitted and `clock()` for `timestampMs` when omitted).
- When `pendingCount() >= maxPending`:
  - `"reject"`: increment metric `"backpressure_rejected_total"` and throw `BackpressureError` without storing or enqueueing.
  - `"drop_oldest"`: evict oldest pending item (`shift()`), increment `"backpressure_dropped_total"`, append new envelope to `store`, enqueue it, update gauge `"pending_queue_depth"`, and return `{ accepted: true, status: "accepted_dropped_oldest", envelopeId, offset, partitionKey, droppedEnvelopeId, reason: "backpressure_drop_oldest" }`.
  - `"dead_letter"`: send overflow envelope to DLQ via `store.appendDeadLetter({ envelope, reason: "backpressure_overflow", failedAtMs: envelope.timestampMs, routeName: null, originalTopic: envelope.topic })`, increment `"backpressure_dead_lettered_total"` and `"dead_lettered_total"`, do not enqueue, and return `{ accepted: false, status: "dead_lettered", envelopeId, offset: null, partitionKey, reason: "backpressure_overflow" }`.
- On normal acceptance: append to `store`, push to pending queue, increment `"published_total"`, update gauge `"pending_queue_depth"`, and return `{ accepted: true, status: "accepted", envelopeId, offset, partitionKey, reason: null }`.
- `drain(router)` dispatches all currently pending envelopes in FIFO order, updating `"pending_queue_depth"`, and returns the array of dispatch outcomes.

### 5. Retry-Aware Router with Dead-Letter Routing (`src/router.js`)
- `addRoute(name, pattern, handler, options = {})` supports optional `maxAttempts` and `filter(envelope)` predicate.
- `dispatch(envelope)` upgrades/validates via `upgradeEnvelope(envelope)`:
  - If no route matches (pattern + filter): append to DLQ with `reason: "no_matching_route"`, `routeName: null`, `failedAtMs: clock()`, increment `"dead_lettered_total"` and `"unrouted_total"`, and return `{ envelopeId, status: "dead_lettered", matchedRoutes: [], deliveredRoutes: [], deadLetterReason: "no_matching_route", attempts: env.attempt }`.
  - For each matching route in registration order: retry up to `effectiveMaxAttempts = route.maxAttempts ?? env.maxAttempts`, incrementing `current.attempt` before each call to `route.handler(cloneEnvelope(current))`.
    - On success: increment `"routed_total"`, record route in `deliveredRoutes`, stop retrying this route.
    - On thrown error: increment `"handler_errors_total"`. If `current.attempt < effectiveMaxAttempts`, increment `"retried_total"` and retry; otherwise append `current` to DLQ with `reason: err.message || "handler_error"`, `routeName: route.name`, `failedAtMs: clock()`, and increment `"dead_lettered_total"`.
  - Return `{ envelopeId, status: anyFailed ? "dead_lettered" : "delivered", matchedRoutes, deliveredRoutes, deadLetterReason, attempts }`.

### 6. Replay Engine (`src/replay.js`)
- `replayTopic(topic, { fromOffset = 0, limit = Infinity } = {})`: upgrades each stored record via `upgradeEnvelope`, resets `attempt: 0`, sets header `"x-replayed-from": "topic"`, increments numeric string header `"x-replay-count"` (`"1"`, `"2"`, ...), dispatches through `router.dispatch`, increments `"replayed_total"`, and returns `{ attempted, succeeded, failed, skipped }`.
- `replayDeadLetters(filter = {})`: snapshots matching DLQ entries, upgrades each envelope while preserving `id`, `topic`, `partitionKey`, `correlationId`, `maxAttempts`, and `payload`, resets `attempt: 0`, sets header `"x-replayed-from": "dlq"` and increments string header `"x-replay-count"`, and dispatches through `router.dispatch`:
  - If `outcome.status === "delivered"`: remove entry from DLQ via `store.removeDeadLetter(id)`, increment `"dlq_replayed_succeeded_total"`, increment `succeeded`.
  - Otherwise: keep updated entry in DLQ (with updated `failedAtMs`, `reason`, and envelope), increment `"dlq_replayed_failed_total"`, increment `failed`.
  - Return `{ attempted, succeeded, failed, skipped }`.

### 7. Reporter & Pipeline Facade (`src/reporter.js`, `src/pipeline.js`, `src/index.js`)
- `PipelineReporter.buildReport()` returns:
  `{ schemaVersion: 2, totalEvents, v2CompliantCount, topics, deadLetters: { total, byReason }, backpressure: { rejected, dropped, deadLettered }, topPartitionKeys, metrics }`
  where `topPartitionKeys` is an array of `{ partitionKey, count }` sorted by `count` descending then `partitionKey` ascending.
- `PulsePipeline` wires all upgraded modules and exposes `onMetric(hookFn)`, `replayDeadLetters(filter)`, `publish(...)`, `drain()`, `addRoute(...)`, `dispatch(...)`, `replayTopic(...)`, and `report()`.
- Export `ENVELOPE_SCHEMA_VERSION`, `upgradeEnvelope`, and all error/component classes from `src/index.js`.

## Requirements
1. Migrate all source modules under `src/` and update existing tests under `tests/` to the v2 contract without deleting or skipping baseline test cases.
2. Add at least 3 targeted new tests covering Envelope v1->v2 upgrade, backpressure policies, retry/DLQ + replay, and metrics hook fault isolation.
3. Ensure `node --test tests/*.test.js` passes completely and `node --check` passes with zero errors on every `.js` file under `src/` and `tests/`.
