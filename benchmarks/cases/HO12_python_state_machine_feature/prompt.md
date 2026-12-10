# Engineering Task: Implement Compensating Rollbacks, Timeout Expiry, and Audit Chaining in `sagaflow`

The `sagaflow` Python package implements a multi-module deployment and order-release saga state machine under `src/sagaflow/`. Forward execution and basic state transitions are already in place, and existing tests pass. You need to implement three integrated cross-module features across `transitions.py`, `audit.py`, `store.py`, `executor.py`, `orchestrator.py`, and `reporter.py`.

## Required Behavioral Contracts

### 1. State Machine Transition Updates (`transitions.py`)
Extend the transition tables so the state machine supports timeout expiry, explicit rollback of succeeded sagas, and resumable compensation retries:
- `SAGA_TRANSITIONS`:
  - `PENDING` may also transition to `TIMED_OUT`.
  - `RUNNING` may also transition to `TIMED_OUT`.
  - `SUCCEEDED` may transition to `COMPENSATING`.
  - `TIMED_OUT` may transition to `COMPENSATING`.
  - `COMPENSATION_FAILED` may transition to `COMPENSATING`.
- `STEP_TRANSITIONS`:
  - `COMPENSATION_FAILED` may transition to `COMPENSATING`.
- Keep all existing forbidden transitions rejected with `InvalidTransitionError`.

### 2. Idempotent & Resumable Compensating Rollbacks (`executor.py`, `store.py`, `orchestrator.py`)
- Implement `StepExecutor.execute_compensation(step_def, step_exec, context) -> tuple[bool, str | None]`:
  - Transitions `step_exec.status` to `StepStatus.COMPENSATING` (validated via `validate_step_transition`), sets `compensation_started_at = clock()`, invokes `step_def.compensate(context)`, sets `compensation_finished_at = clock()`.
  - On success: transitions step to `StepStatus.COMPENSATED`, clears `compensation_error = None`, returns `(True, None)`.
  - On exception: transitions step to `StepStatus.COMPENSATION_FAILED`, records `compensation_error = str(exc)`, returns `(False, str(exc))`.
- Implement the idempotency ledger in `InMemorySagaStore` (`get_idempotency(saga_id, key)` and `record_idempotency(saga_id, key, reason, recorded_at, result_status)`).
- Automatic rollback on forward failure inside `SagaOrchestrator.run(saga_id)`:
  - When a forward step raises an exception, mark that step `FAILED` (recording its error), mark all subsequent `PENDING` steps `SKIPPED`, transition the saga `RUNNING -> COMPENSATING`, and execute compensations over all prior `SUCCEEDED` steps in **strict reverse definition order**.
  - For each eligible step (`SUCCEEDED` or `COMPENSATION_FAILED`):
    - If `step_def.compensate is None`, keep the step `SUCCEEDED`, set `step_exec.compensation_note = "no_compensator"`, and record an audit event `"compensation_skipped"`.
    - Otherwise invoke `execute_compensation`. If a compensation handler fails, record the failure and **continue** compensating remaining earlier steps (best-effort complete rollback).
  - After processing all eligible steps, transition the saga to `COMPENSATION_FAILED` if any step is in `StepStatus.COMPENSATION_FAILED`, otherwise `COMPENSATED`.
  - If the first step fails (zero prior `SUCCEEDED` steps), the saga still transitions `RUNNING -> COMPENSATING -> COMPENSATED`.
- Explicit rollback via `SagaOrchestrator.compensate(saga_id: str, idempotency_key: str, reason: str = "manual_rollback") -> SagaRecord`:
  - Reject empty or whitespace-only `idempotency_key` with `ValueError`.
  - Raise `SagaNotFoundError` if `saga_id` does not exist.
  - Idempotency check on `(saga_id, idempotency_key)`:
    - If already recorded with a **different** `reason`, raise `IdempotencyConflictError`.
    - If already recorded with the **same** `reason`, return the current `SagaRecord` immediately without re-invoking any compensation handlers or appending duplicate audit events.
  - If the saga is already `COMPENSATED` (with a new `idempotency_key`), record the key in the idempotency ledger and return the `SagaRecord` without re-invoking any handlers.
  - If the saga status is not in `{SUCCEEDED, COMPENSATION_FAILED, TIMED_OUT}`, raise `InvalidTransitionError`.
  - Otherwise transition the saga to `COMPENSATING` and run rollback in strict reverse definition order ONLY for steps in `{SUCCEEDED, COMPENSATION_FAILED}` — **never** re-invoke handlers for steps already in `COMPENSATED`, `FAILED`, `SKIPPED`, or `PENDING`.
  - Record `(saga_id, idempotency_key, reason, clock(), saga.status)` in the store's idempotency ledger and return the updated `SagaRecord`.

### 3. Timeout Expiry Transitions (`orchestrator.py`)
- In `create_saga`, if `timeout_policy` is provided:
  - Validate that any non-`None` `saga_timeout_seconds` or `step_timeout_seconds` is strictly `> 0` (else raise `ValueError`).
  - If `saga_timeout_seconds is not None`, set `saga.deadline_at = saga.created_at + timeout_policy.saga_timeout_seconds`.
- During `SagaOrchestrator.run(saga_id)`:
  - Before starting execution and before starting each step, check whether `saga.deadline_at is not None and clock() >= saga.deadline_at`. If expired:
    - Mark remaining `PENDING` steps `SKIPPED`, set `saga.timed_out_at = now`, transition saga to `TIMED_OUT` (audit `"saga_timed_out"`).
    - If at least one already-`SUCCEEDED` step has a non-`None` `compensate` handler, automatically run compensating rollback (`TIMED_OUT -> COMPENSATING -> COMPENSATED | COMPENSATION_FAILED`) while keeping `saga.timed_out_at` set. Otherwise leave the saga in `TIMED_OUT`. Return the updated `SagaRecord`.
  - After a step handler finishes successfully, if `timeout_policy` has `step_timeout_seconds is not None` and `(step_exec.finished_at - step_exec.started_at) > timeout_policy.step_timeout_seconds`:
    - Mark that step `FAILED` with `error = "step_timeout"` (audit `"step_failed"`), mark remaining `PENDING` steps `SKIPPED`, set `saga.timed_out_at = step_exec.finished_at`, transition saga to `TIMED_OUT` (audit `"saga_timed_out"`).
    - Do **not** compensate the timed-out step itself. If any prior `SUCCEEDED` steps have non-`None` compensators, automatically run compensating rollback while keeping `saga.timed_out_at` set. Return the updated `SagaRecord`.
- Implement `SagaOrchestrator.sweep_expired(now: float | None = None) -> list[str]`:
  - Uses `check_now = self._clock() if now is None else now`.
  - Inspects all sagas in sorted `saga_id` order; for each saga in `{PENDING, RUNNING}` with `deadline_at is not None and check_now >= deadline_at`:
    - Marks any `RUNNING` step `FAILED` (`error = "saga_timeout"`) and any `PENDING` step `SKIPPED`.
    - Sets `saga.timed_out_at = check_now`, transitions saga to `TIMED_OUT` (audit `"saga_timed_out"`).
    - If any `SUCCEEDED` step has a non-`None` compensator, automatically runs compensating rollback (preserving `saga.timed_out_at`).
  - Returns the sorted list of saga IDs expired during this sweep.

### 4. Hash-Chained Audit Trail & Reporter Integration (`audit.py`, `orchestrator.py`, `reporter.py`)
- In `AuditTrail.record(...)`:
  - Assign contiguous per-saga `seq` starting at `1`.
  - Set `prev_hash = "0" * 64` for `seq == 1`, or the preceding event's `event_hash` for `seq > 1`.
  - Compute `event_hash = hashlib.sha256(canonical.encode("utf-8")).hexdigest()`, where `canonical` is `json.dumps({"seq": seq, "saga_id": saga_id, "timestamp": timestamp, "event_type": event_type, "from_status": from_status, "to_status": to_status, "step_name": step_name, "details": details, "prev_hash": prev_hash}, sort_keys=True, separators=(",", ":"))`.
- Implement `AuditTrail.verify_chain(saga_id: str) -> bool`:
  - Returns `True` if there are no events for `saga_id`, or if `seq` runs contiguously `1..N`, genesis `prev_hash == "0" * 64`, every link matches the prior `event_hash`, and every `event_hash` matches recomputation. Returns `False` on any mismatch or tampering.
- Emit structured audit events throughout the orchestrator lifecycle (`saga_created`, `saga_started`, `step_started`, `step_succeeded`, `step_failed`, `step_skipped`, `saga_timed_out`, `compensation_started`, `step_compensated`, `step_compensation_failed`, `compensation_skipped`, `saga_compensated`, `saga_compensation_failed`, `saga_succeeded`, `saga_cancelled`).
- Update `SagaReporter`:
  - `build_summary()` must return `{"total_sagas": int, "by_status": dict[str, int], "timed_out_sagas": list[str], "audit_integrity": dict[str, bool]}` where `timed_out_sagas` is the sorted list of all saga IDs with `timed_out_at is not None` (even if subsequently compensated) and `audit_integrity` maps every saga ID to `audit.verify_chain(saga_id)`.
  - Implement `compensation_report(saga_id: str) -> dict` returning:
    `{"saga_id": str, "status": str, "timed_out": bool, "compensated_steps": list[str], "failed_compensation_steps": list[str], "skipped_compensation_steps": list[str], "audit_valid": bool, "audit_event_count": int}`
    with all three step lists ordered in reverse step definition order (rollback execution order).

## Requirements
1. Implement all features cleanly across `src/sagaflow/` without breaking or weakening any existing baseline tests.
2. Add at least 3 targeted new unit tests under `tests/` covering idempotent/resumable compensations, timeout expiry & sweeping, and tamper-evident audit chain verification.
3. Ensure `python3 -m unittest discover -s tests -v` passes completely and `ruff check src tests` reports zero warnings.
