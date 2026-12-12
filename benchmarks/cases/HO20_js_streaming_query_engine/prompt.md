# Task: Streaming Query Engine Consistency Fixes & Drain/Health APIs (`streamql`)

You are working on `streamql`, a zero-dependency Node.js ESM (`"type": "module"`) stateful streaming query engine (`src/`) with event schema validation, event-time watermark tracking, tumbling and sliding window aggregation, bounded keyed stream joins, per-partition credit backpressure, and SHA-256 verified checkpointing.

The baseline `node --test` suite passes for happy-path flows, but soak testing uncovered **4 interrelated streaming correctness bugs** and one missing **drain & health reporting** contract across `src/watermark.js`, `src/windows.js`, `src/backpressure.js`, `src/checkpoint.js`, and `src/pipeline.js`.

## Requirements

### 1. Per-Partition Watermark Tracking, Boundary-Equal Acceptance & Late-Event Side-Output (`src/watermark.js`, `src/pipeline.js`)
- `WatermarkTracker`:
  - Track `maxTs` independently per partition (`partitionMaxTs`). Each partition's watermark is `partitionMaxTs.get(p) - maxOutOfOrdernessMs`.
  - Compute `globalWatermark` as the minimum partition watermark across all active (non-idle) partitions, never moving backward (monotonic: `prev === null ? candidate : Math.max(prev, candidate)`).
  - If explicit `partitions` were pre-registered in the constructor, keep `globalWatermark === null` until every pre-registered non-idle partition has observed at least one event (or been marked idle via `markIdle(partition)`). If no partitions were pre-registered, compute across all observed non-idle partitions.
  - `classifyEvent(ts)`:
    - Return `"on_time"` when `globalWatermark === null` OR `ts >= globalWatermark`.
    - Return `"late"` **only** when `globalWatermark !== null && ts < globalWatermark`. Boundary-equal events (`ts === globalWatermark`) MUST be classified `"on_time"` and MUST NOT be dropped or routed as late!
- `StreamingPipeline.ingest(rawEvent)`:
  - Classify `event.ts` **before** updating windows or advancing the watermark.
  - When classified `"late"` (`event.ts < globalWatermark`):
    - Do NOT add the event to `WindowAggregator` and do NOT advance `WatermarkTracker`.
    - Record `{ event, watermark: this.watermark.getGlobalWatermark(), reason: "late_watermark" }` into the late side-output buffer (accessible via `getLateEvents()`), invoke `onLateEvent(lateRecord)` if configured, increment `metrics.lateEvents`, record `event.id` in `processedEventIds`, and return `{ status: "late_side_output", event, emittedWindows: [] }`.

### 2. Sliding & Tumbling Window Assignment and Exact Numeric Statistics (`src/windows.js`)
- `computeWindowStats(values)`:
  - If `values.length === 0`, return `{ count: 0, sum: 0, min: null, max: null, mean: null, p50: null, p95: null }`.
  - MUST preserve `0` and negative numbers (normalize `-0` sum to `0`).
  - Sort a copy of `values` numerically ascending (`(a, b) => a - b`).
  - Compute exact `count`, `sum`, `min = sorted[0]`, `max = sorted[count - 1]`, `mean = sum / count`.
  - Compute `p50` and `p95` using the exact nearest-rank formula on the numerically sorted array:
    - `idx = Math.min(n - 1, Math.max(0, Math.ceil((p / 100) * n) - 1))` and return `sorted[idx]`.
- `WindowAggregator`:
  - For `"sliding"` windows (`sizeMs`, `slideMs`), assign an event with timestamp `ts` to **every** overlapping window `[start, start + sizeMs)` where `start = k * slideMs` (`k >= 0`, integer) satisfies `start <= ts && ts < start + sizeMs`, in ascending `start` order.
  - Ready condition: emit any open window `[start, end)` when `globalWatermark !== null && globalWatermark >= end`, sorted deterministically by `(end ASC, start ASC, key ASC)`.
  - Track emitted window keys (`"${key}|${start}|${end}"`) in `emittedWindowKeys`: never re-open or re-emit a window key that has already been emitted!

### 3. Per-Partition Backpressure Credit Release on Sink Error, Ack & Drain (`src/backpressure.js`, `src/pipeline.js`)
- `CreditController`:
  - `resumeThreshold = Math.max(1, Math.ceil(maxCreditsPerPartition * lowWatermarkRatio))`.
  - `release(partition, count = 1, { isError = false } = {})`:
    - Validate `Number.isInteger(count) && count >= 1` (else throw `BackpressureError`).
    - Clamp `inFlight = Math.max(0, inFlight - count)` and `available = Math.min(maxCreditsPerPartition, available + count)`.
    - Increment `totalReleased += count` (and `totalErrorReleases += count` when `isError === true`).
    - Clear `paused = false` once `available >= resumeThreshold`.
  - `drain(partition)`:
    - Add any remaining `inFlight` to `totalReleased`, set `inFlight = 0`, `available = maxCreditsPerPartition`, and `paused = false`.
  - `drainAll()`: drain every registered partition and return the sorted ascending array of drained partition numbers.
- `StreamingPipeline`:
  - On accepted on-time `ingest(rawEvent)`: acquire 1 credit for `event.partition`; if unavailable, throw `BackpressureError` without mutating watermark, windows, or `processedEventIds`.
  - Sink delivery convention:
    - If a `sink` callback is configured, call `sink(windowResult)` for each newly emitted window.
    - If `sink` throws an error: increment `metrics.sinkErrors`, release the partition's credit via `credits.release(event.partition, 1, { isError: true })` (preventing any credit leak!), and re-throw the error.
    - If all `sink` calls succeed and none return `false` (or no windows were emitted): release the credit via `credits.release(event.partition, 1)`.
    - If any `sink` call explicitly returns `false` (downstream busy / deferred ack): keep the credit `inFlight` until `pipeline.ack(partition, count)` or `pipeline.drain()` is called.
  - Expose `pipeline.ack(partition, count = 1)` delegating to `credits.release(partition, count)`.

### 4. Deterministic Checkpoint / Restore Preventing Duplicate Emissions on Replay (`src/checkpoint.js`, `src/windows.js`, `src/pipeline.js`)
- `canonicalStringify(value)` in `src/checkpoint.js`:
  - Recursively sort plain object keys lexicographically (preserving array order) so identical state always produces byte-identical JSON and identical SHA-256 `checksum`.
- `CheckpointManager.verifyCheckpoint(serialized)`:
  - Parse JSON, assert `schemaVersion === 1`, recompute SHA-256 over `canonicalStringify(parsed.state)`, and throw `CheckpointError` on any JSON error, schema mismatch, or checksum tampering.
- `StreamingPipeline.checkpoint()` and `StreamingPipeline.restore(serialized)` / `StreamingPipeline.fromCheckpoint(serialized, options)`:
  - Persist and restore complete state: `watermark`, `windows` (BOTH `openWindows` AND sorted `emittedWindowKeys`), `joiner`, sorted `processedEventIds`, and `metrics`.
  - On restore + replay:
    - Replayed events whose `id` is already in `processedEventIds` MUST be deduplicated: increment `metrics.duplicateEvents`, do NOT modify windows/watermark/lateSideOutput, and return `{ status: "duplicate", event, emittedWindows: [] }`.
    - Windows already in `emittedWindowKeys` MUST NEVER be emitted a second time, even if new events fall into those past window intervals.
  - A failed/tampered `restore(serialized)` MUST throw `CheckpointError` without mutating the pipeline's existing state.

### 5. Drain & Health Reporting Contract (`src/pipeline.js`)
- Implement `pipeline.drain({ forceCloseOpen = false } = {})`:
  - Flush ready windows via `flushReadyWindows()`.
  - When `forceCloseOpen === true`, also close and emit all remaining open windows in deterministic `(end ASC, start ASC, key ASC)` order (passing each through `sink` if configured and recording them in `emittedWindowKeys` and emitted results).
  - Call `credits.drainAll()` so all partitions recover to full credits and `paused = false`.
  - Return `{ flushedWindows, drainedPartitions }`.
- Implement read-only `pipeline.getHealthReport()` returning:
  - `globalWatermark` (`number | null`)
  - `openWindowCount` (`number`)
  - `emittedWindowCount` (`number`)
  - `lateEventCount` (`number`)
  - `duplicateEventCount` (`number`)
  - `sinkErrorCount` (`number`)
  - `pausedPartitions` (`number[]`, sorted ascending)
  - `creditsByPartition` (snapshot from `credits.snapshot()`)
  - `checkpointChecksum` (`string`, deterministic SHA-256 hex digest of the current canonical checkpoint state)

## Testing & Code Quality Constraints
- Keep all existing baseline tests passing without deleting or weakening them.
- Add **at least 4 new tests** under `tests/` using `node:test` and `node:assert/strict` covering:
  1. Per-partition watermark tracking, boundary-equal acceptance (`ts === watermark`), and late-event side-output routing.
  2. Sliding window multi-bucket assignment and numeric `computeWindowStats` (negative values, zeros, p95 sort order, empty window).
  3. Per-partition backpressure credit release on sink errors, deferred ack pause/resume, and `drain()`.
  4. Deterministic checkpoint/restore preventing duplicate window emissions and duplicate event counting on replay, plus `getHealthReport()`.
- Run `node --test` and confirm all tests pass with zero skips.
- Confirm every `.js` file under `src/` and `tests/` passes `node --check` cleanly with zero syntax issues (stdlib only, no npm dependencies).
- Restrict edits to `src/**` and `tests/**`.
