# Fix Scheduler Ordering/Cancellation Bugs & Add Per-Queue Dead-Letter Routing

We have two production bugs in our `chronoflow` Node.js job scheduler plus a new feature requirement for per-queue dead-letter routing and summary metrics. All tests run with Node's built-in test runner (`node --test`) and zero external dependencies.

## Part 1: Bug Fixes

### Bug 1 — Equal-Priority FIFO Tie-Breaking & Retry Backoff Calculation
1. **Priority queue FIFO tie-breaking (`src/priorityQueue.js` / `src/queue.js` / `src/scheduler.js`):**
   - Higher numeric `priority` runs first. When two jobs have the same `priority` and same `createdAt` timestamp (for instance during bursts or under `FakeClock`), they must execute in strict FIFO insertion order.
   - Currently, equal-priority jobs enqueued at the same millisecond tie-break lexicographically by `job.id`, causing `job-10` to jump ahead of `job-2`. Assign and compare a monotonic insertion sequence (`enqueueSeq`) for equal-priority tie-breaking.
2. **Retry backoff formula & cap (`src/retryPolicy.js`):**
   - `computeBackoffMs(attempt, policy, rng)` receives a 1-based failed `attempt` count (`attempt === 1` after the first failed attempt).
   - The base exponential delay must be:
     ```js
     raw = baseDelayMs * Math.pow(backoffFactor, Math.max(0, attempt - 1))
     ```
     (so the first retry waits `baseDelayMs`, the second waits `baseDelayMs * backoffFactor`, etc.).
   - If `jitterRatio > 0`, apply symmetric jitter around `raw`:
     `jittered = raw + (rng() * 2 - 1) * jitterRatio * raw`.
   - Always clamp the final integer delay (`Math.round`) to `[0, maxDelayMs]` **after** applying jitter so returned delays never exceed `maxDelayMs` or drop below `0`.

### Bug 2 — Concurrency Slot Leak & Stale Retry Timer on Job Cancellation
1. **Idempotent concurrency slot tracking (`src/concurrency.js`):**
   - `ConcurrencyLimiter` must track active job IDs per queue so `release(queueName, jobId)` is idempotent (releasing an already-released or unknown `jobId` is a safe no-op returning `false`, never decrementing counters below `0`).
2. **Slot release and retry timer cleanup on cancel (`src/scheduler.js`):**
   - Cancelling a `RUNNING` job must ensure its global and per-queue concurrency slots are always released when the running job settles (whether it resolves or rejects) and trigger scheduling of waiting jobs. Cancelling `N >= concurrency` running jobs must never deadlock the queue.
   - Cancelling a `SCHEDULED` (retry-waiting) job must clear its pending retry timer so advancing the clock never re-enqueues or re-executes the cancelled job.

## Part 2: New Feature — Per-Queue Dead-Letter Routing & Summary Metrics

### 1. Dead-Letter Queue Configuration (`createQueue`)
Extend `scheduler.createQueue(name, options)` to accept an optional `deadLetter` configuration object:
```js
{
  enabled: false,       // boolean (default false)
  maxEntries: Infinity, // optional positive integer cap; evict oldest (FIFO) when exceeded
  sink: null,           // optional function (entry) => void invoked on each dead-lettered job
}
```

### 2. Routing Behavior on Terminal Failure
- When a job fails and will **not** be retried (either `job.attempts >= job.maxAttempts` or `shouldRetry` returns `false`, such as for `NonRetryableError`):
  - If the queue has `deadLetter.enabled === true`:
    - Transition `job.state` to `JOB_STATE.DEAD_LETTERED` (`'dead_lettered'`).
    - Construct and store a dead-letter entry:
      ```js
      {
        jobId: job.id,
        queue: job.queue,
        payload: job.payload,
        priority: job.priority,
        attempts: job.attempts,
        maxAttempts: job.maxAttempts,
        reason: err?.message || String(err),
        errorName: err?.name || 'Error',
        failedAt: clock.now(),
        deadLetteredAt: clock.now(),
      }
      ```
    - Enforce `maxEntries` using FIFO eviction (drop oldest stored entries when exceeding the cap).
    - If `deadLetter.sink` is a function, invoke `deadLetter.sink(entry)`. Wrap the invocation in `try/catch` so a throwing sink never crashes the scheduler; instead emit `EVENTS.DEAD_LETTER_SINK_ERROR` (`'dead_letter:sink_error'`) with `{ queue: job.queue, jobId: job.id, error }`.
    - Emit `EVENTS.JOB_DEAD_LETTERED` (`'job:dead_lettered'`) with `{ job, entry }`.
    - Increment per-queue and global `deadLettered` metrics.
  - If `deadLetter.enabled` is false (default), preserve existing `JOB_STATE.FAILED` behavior.
- Cancelled jobs must **never** be routed to the dead-letter store.
- Update `WorkflowRunner` (`src/workflow.js`) so that if a workflow step transitions to `JOB_STATE.DEAD_LETTERED`, the workflow treats it as a terminal step failure (cancelling/failing downstream dependent steps instead of hanging).

### 3. Dead-Letter Inspection, Requeue & Purge API (`Scheduler`)
Add the following methods to `Scheduler`:
- `getDeadLetters(queueName)`: returns an array of shallow-copied dead-letter entries (oldest first) for `queueName`. Throws `QueueNotFoundError` if `queueName` does not exist.
- `requeueDeadLetter(queueName, jobId, overrides = {})`: removes `jobId` from `queueName`'s dead-letter store, resets the job (`attempts = 0`, `lastError = null`, `state = JOB_STATE.PENDING`, applying optional `overrides.priority`, `overrides.maxAttempts`, `overrides.payload`), assigns a fresh `enqueueSeq`, re-enqueues it on `queueName`, increments `deadLetterRequeued` metrics, emits `EVENTS.JOB_REQUEUED` (`'job:requeued'`) with `{ job }`, triggers dispatch, and returns the job. Throws `QueueNotFoundError` if queue is missing or `JobNotFoundError` if `jobId` is not in that queue's dead-letter store.
- `purgeDeadLetters(queueName)`: removes all dead-letter entries for `queueName` and returns the count of purged entries. Throws `QueueNotFoundError` if `queueName` does not exist.

### 4. Summary Metrics (`Scheduler` & `MetricsCollector`)
Add `scheduler.getMetricsSummary()` returning:
```js
{
  totals: {
    enqueued, started, completed, failed, retried, cancelled,
    deadLettered, deadLetterRequeued,
  },
  queues: {
    [queueName]: {
      enqueued, started, completed, failed, retried, cancelled,
      deadLettered, deadLetterRequeued,
      pending,        // current waiting jobs in queue
      active,         // current running jobs in queue
      deadLetterSize, // current stored dead-letter entries in queue
    },
  },
}
```

## Verification
Add comprehensive unit tests under `test/` covering both bug fixes, dead-letter routing/eviction/sink isolation/requeue/purge, workflow dead-letter propagation, and metrics summaries. Confirm `node --test test/*.test.js` passes cleanly.
