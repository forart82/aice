# Add Task Priority Support Across the Node.js API and Python Worker

This repository contains a Node.js ESM API service (`api/`) and a Python background worker (`worker/`). Tasks currently have `id`, `kind`, and `payload`, and are processed in FIFO order.

## Requirements
1. Add optional `priority` support (`"low"`, `"normal"`, `"high"`, `"critical"`; default `"normal"`) across both services:
   - **`api/src/validator.js`**: Validate `input.priority` (defaulting to `"normal"` when omitted; rejecting any unknown string with an `Error` containing `"invalid priority"`).
   - **`api/src/queue.js`**: Store `priority` on enqueued task records and expose `listByPriority(minPriority)` returning tasks whose priority rank is `>= minPriority` (`low=0, normal=1, high=2, critical=3`).
   - **`api/src/service.js`**: Forward `priority` through `createTask(input)` and expose `getUrgentTasks()` returning tasks with priority `>= "high"`.
   - **`worker/models.py`**: Add `priority: str = "normal"` to `TaskItem` (validating it is one of `"low"`, `"normal"`, `"high"`, `"critical"`, raising `ValueError` otherwise).
   - **`worker/dispatcher.py`**: Update `Dispatcher.next_batch(limit)` so tasks are ordered by descending priority (`critical > high > normal > low`), breaking ties by original submission order (FIFO).
2. Add unit tests in both `api/test/service.test.js` and `worker/tests/test_dispatcher.py` covering defaults, validation errors, `getUrgentTasks()`, and priority ordering with FIFO tie-breaking.
3. Ensure both `node --test` (in `api/`) and `PYTHONPATH=. python3 -m unittest discover -s tests` (in `worker/`) pass completely.
