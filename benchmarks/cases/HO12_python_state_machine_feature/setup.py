#!/usr/bin/env python3
"""Materialize the self-contained stdlib-only Python `sagaflow` repository."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 13


FILES: dict[str, str] = {
    "pyproject.toml": """\
[project]
name = "sagaflow"
version = "0.6.0"
requires-python = ">=3.10"

[tool.ruff]
line-length = 100

[tool.ruff.lint]
select = ["E", "F", "W"]
""",
    "src/sagaflow/__init__.py": """\
\"\"\"Public API exports for the `sagaflow` saga orchestration package.\"\"\"
from __future__ import annotations

from .audit import AuditTrail
from .errors import (
    CompensationError,
    IdempotencyConflictError,
    InvalidTransitionError,
    SagaError,
    SagaNotFoundError,
    SagaTimeoutError,
    StepExecutionError,
)
from .executor import StepExecutor
from .models import (
    AuditEvent,
    IdempotencyRecord,
    SagaRecord,
    SagaStatus,
    StepDefinition,
    StepExecution,
    StepStatus,
    TimeoutPolicy,
)
from .orchestrator import SagaOrchestrator
from .planner import DeploymentPlanBuilder, PlanNode
from .reporter import SagaReporter
from .store import InMemorySagaStore
from .transitions import (
    SAGA_TRANSITIONS,
    STEP_TRANSITIONS,
    can_transition_saga,
    can_transition_step,
    validate_saga_transition,
    validate_step_transition,
)

__all__ = [
    "AuditEvent",
    "AuditTrail",
    "CompensationError",
    "DeploymentPlanBuilder",
    "IdempotencyConflictError",
    "IdempotencyRecord",
    "InvalidTransitionError",
    "InMemorySagaStore",
    "PlanNode",
    "SAGA_TRANSITIONS",
    "STEP_TRANSITIONS",
    "SagaError",
    "SagaNotFoundError",
    "SagaOrchestrator",
    "SagaRecord",
    "SagaReporter",
    "SagaStatus",
    "SagaTimeoutError",
    "StepDefinition",
    "StepExecution",
    "StepExecutionError",
    "StepExecutor",
    "StepStatus",
    "TimeoutPolicy",
    "can_transition_saga",
    "can_transition_step",
    "validate_saga_transition",
    "validate_step_transition",
]
""",
    "src/sagaflow/errors.py": """\
\"\"\"Domain exception hierarchy for `sagaflow`.\"\"\"
from __future__ import annotations


class SagaError(Exception):
    \"\"\"Base error for all saga orchestration failures.\"\"\"


class SagaNotFoundError(SagaError):
    \"\"\"Raised when a referenced saga ID does not exist in storage.\"\"\"

    def __init__(self, saga_id: str) -> None:
        self.saga_id = saga_id
        super().__init__(f"Saga '{saga_id}' not found")


class InvalidTransitionError(SagaError):
    \"\"\"Raised when an illegal saga or step state transition is attempted.\"\"\"

    def __init__(self, entity: str, current: str, target: str) -> None:
        self.entity = entity
        self.current = current
        self.target = target
        super().__init__(f"Invalid {entity} transition: {current} -> {target}")


class StepExecutionError(SagaError):
    \"\"\"Raised when a forward step encounters an unrecoverable error.\"\"\"

    def __init__(self, saga_id: str, step_name: str, message: str) -> None:
        self.saga_id = saga_id
        self.step_name = step_name
        super().__init__(f"Step '{step_name}' failed in saga '{saga_id}': {message}")


class CompensationError(SagaError):
    \"\"\"Raised when a compensation handler fails during rollback.\"\"\"

    def __init__(self, saga_id: str, step_name: str, message: str) -> None:
        self.saga_id = saga_id
        self.step_name = step_name
        super().__init__(f"Compensation for '{step_name}' failed in saga '{saga_id}': {message}")


class IdempotencyConflictError(SagaError):
    \"\"\"Raised when an idempotency key is reused with conflicting parameters.\"\"\"

    def __init__(self, saga_id: str, key: str, existing_reason: str, new_reason: str) -> None:
        self.saga_id = saga_id
        self.key = key
        self.existing_reason = existing_reason
        self.new_reason = new_reason
        super().__init__(
            f"Idempotency key '{key}' for saga '{saga_id}' conflicts: "
            f"existing reason '{existing_reason}' != '{new_reason}'"
        )


class SagaTimeoutError(SagaError):
    \"\"\"Raised when a saga or step exceeds its configured deadline.\"\"\"

    def __init__(self, saga_id: str, message: str) -> None:
        self.saga_id = saga_id
        super().__init__(f"Saga '{saga_id}' timed out: {message}")
""",
    "src/sagaflow/models.py": """\
\"\"\"Core data structures and status enums for `sagaflow`.\"\"\"
from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass, field
from enum import Enum
from typing import Any

StepHandler = Callable[[dict[str, Any]], Any]


class SagaStatus(str, Enum):
    \"\"\"Lifecycle state of an orchestrated saga.\"\"\"

    PENDING = "pending"
    RUNNING = "running"
    SUCCEEDED = "succeeded"
    COMPENSATING = "compensating"
    COMPENSATED = "compensated"
    COMPENSATION_FAILED = "compensation_failed"
    TIMED_OUT = "timed_out"
    CANCELLED = "cancelled"


class StepStatus(str, Enum):
    \"\"\"Lifecycle state of an individual step within a saga.\"\"\"

    PENDING = "pending"
    RUNNING = "running"
    SUCCEEDED = "succeeded"
    FAILED = "failed"
    COMPENSATING = "compensating"
    COMPENSATED = "compensated"
    COMPENSATION_FAILED = "compensation_failed"
    SKIPPED = "skipped"


@dataclass(frozen=True)
class TimeoutPolicy:
    \"\"\"Deadline constraints applied to saga and step execution.\"\"\"

    saga_timeout_seconds: float | None = None
    step_timeout_seconds: float | None = None

    def validate(self) -> None:
        \"\"\"Validate that any configured timeout durations are strictly positive.\"\"\"
        if self.saga_timeout_seconds is not None and self.saga_timeout_seconds <= 0:
            raise ValueError("saga_timeout_seconds must be > 0")
        if self.step_timeout_seconds is not None and self.step_timeout_seconds <= 0:
            raise ValueError("step_timeout_seconds must be > 0")


@dataclass(frozen=True)
class StepDefinition:
    \"\"\"Declarative step specification with forward action and optional compensator.\"\"\"

    name: str
    action: StepHandler
    compensate: StepHandler | None = None

    def __post_init__(self) -> None:
        if not self.name or not self.name.strip():
            raise ValueError("Step name must be non-empty")


@dataclass
class StepExecution:
    \"\"\"Mutable execution record for a single step in a saga instance.\"\"\"

    name: str
    status: StepStatus = StepStatus.PENDING
    started_at: float | None = None
    finished_at: float | None = None
    output: Any = None
    error: str | None = None
    compensation_started_at: float | None = None
    compensation_finished_at: float | None = None
    compensation_error: str | None = None
    compensation_note: str | None = None

    def duration(self) -> float | None:
        \"\"\"Return forward execution duration if both timestamps are recorded.\"\"\"
        if self.started_at is None or self.finished_at is None:
            return None
        return self.finished_at - self.started_at


@dataclass(frozen=True)
class IdempotencyRecord:
    \"\"\"Stored result of a previously processed idempotent compensation request.\"\"\"

    key: str
    reason: str
    recorded_at: float
    result_status: SagaStatus


@dataclass
class AuditEvent:
    \"\"\"Tamper-evident structured audit event emitted during saga execution.\"\"\"

    seq: int
    saga_id: str
    timestamp: float
    event_type: str
    from_status: str | None
    to_status: str | None
    step_name: str | None
    details: dict[str, Any] = field(default_factory=dict)
    prev_hash: str = ""
    event_hash: str = ""

    def to_dict(self) -> dict[str, Any]:
        \"\"\"Serialize event to a JSON-compatible dictionary.\"\"\"
        return {
            "seq": self.seq,
            "saga_id": self.saga_id,
            "timestamp": self.timestamp,
            "event_type": self.event_type,
            "from_status": self.from_status,
            "to_status": self.to_status,
            "step_name": self.step_name,
            "details": dict(self.details),
            "prev_hash": self.prev_hash,
            "event_hash": self.event_hash,
        }


@dataclass
class SagaRecord:
    \"\"\"Full state of a saga instance managed by the orchestrator.\"\"\"

    saga_id: str
    definitions: list[StepDefinition]
    steps: list[StepExecution]
    context: dict[str, Any] = field(default_factory=dict)
    status: SagaStatus = SagaStatus.PENDING
    timeout_policy: TimeoutPolicy | None = None
    created_at: float = 0.0
    started_at: float | None = None
    finished_at: float | None = None
    deadline_at: float | None = None
    timed_out_at: float | None = None

    def step_by_name(self, name: str) -> StepExecution:
        \"\"\"Look up a step execution record by name.\"\"\"
        for step in self.steps:
            if step.name == name:
                return step
        raise KeyError(f"Step '{name}' not found in saga '{self.saga_id}'")

    def definition_by_name(self, name: str) -> StepDefinition:
        \"\"\"Look up a step definition by name.\"\"\"
        for defn in self.definitions:
            if defn.name == name:
                return defn
        raise KeyError(f"Definition '{name}' not found in saga '{self.saga_id}'")

    def step_pairs(self) -> list[tuple[StepDefinition, StepExecution]]:
        \"\"\"Return ordered pairs of (StepDefinition, StepExecution).\"\"\"
        return list(zip(self.definitions, self.steps, strict=True))
""",
    "src/sagaflow/transitions.py": """\
\"\"\"Explicit finite-state-machine transition tables and guards for `sagaflow`.\"\"\"
from __future__ import annotations

from .errors import InvalidTransitionError
from .models import SagaStatus, StepStatus

SAGA_TRANSITIONS: dict[SagaStatus, frozenset[SagaStatus]] = {
    SagaStatus.PENDING: frozenset({SagaStatus.RUNNING, SagaStatus.CANCELLED}),
    SagaStatus.RUNNING: frozenset(
        {SagaStatus.SUCCEEDED, SagaStatus.COMPENSATING, SagaStatus.CANCELLED}
    ),
    SagaStatus.SUCCEEDED: frozenset(),
    SagaStatus.COMPENSATING: frozenset(
        {SagaStatus.COMPENSATED, SagaStatus.COMPENSATION_FAILED}
    ),
    SagaStatus.COMPENSATED: frozenset(),
    SagaStatus.COMPENSATION_FAILED: frozenset(),
    SagaStatus.TIMED_OUT: frozenset(),
    SagaStatus.CANCELLED: frozenset(),
}

STEP_TRANSITIONS: dict[StepStatus, frozenset[StepStatus]] = {
    StepStatus.PENDING: frozenset({StepStatus.RUNNING, StepStatus.SKIPPED}),
    StepStatus.RUNNING: frozenset({StepStatus.SUCCEEDED, StepStatus.FAILED}),
    StepStatus.SUCCEEDED: frozenset({StepStatus.COMPENSATING}),
    StepStatus.FAILED: frozenset(),
    StepStatus.COMPENSATING: frozenset(
        {StepStatus.COMPENSATED, StepStatus.COMPENSATION_FAILED}
    ),
    StepStatus.COMPENSATED: frozenset(),
    StepStatus.COMPENSATION_FAILED: frozenset(),
    StepStatus.SKIPPED: frozenset(),
}


def can_transition_saga(current: SagaStatus, target: SagaStatus) -> bool:
    \"\"\"Return True iff transitioning a saga from `current` to `target` is permitted.\"\"\"
    allowed = SAGA_TRANSITIONS.get(current, frozenset())
    return target in allowed


def validate_saga_transition(current: SagaStatus, target: SagaStatus) -> None:
    \"\"\"Validate a saga state transition or raise `InvalidTransitionError`.\"\"\"
    if not can_transition_saga(current, target):
        raise InvalidTransitionError("saga", current.value, target.value)


def can_transition_step(current: StepStatus, target: StepStatus) -> bool:
    \"\"\"Return True iff transitioning a step from `current` to `target` is permitted.\"\"\"
    allowed = STEP_TRANSITIONS.get(current, frozenset())
    return target in allowed


def validate_step_transition(current: StepStatus, target: StepStatus) -> None:
    \"\"\"Validate a step state transition or raise `InvalidTransitionError`.\"\"\"
    if not can_transition_step(current, target):
        raise InvalidTransitionError("step", current.value, target.value)


def is_terminal_saga_status(status: SagaStatus) -> bool:
    \"\"\"Return True if a saga status has no outgoing transitions.\"\"\"
    return len(SAGA_TRANSITIONS.get(status, frozenset())) == 0
""",
    "src/sagaflow/audit.py": """\
\"\"\"Append-only structured audit log for saga lifecycle transitions.\"\"\"
from __future__ import annotations

from typing import Any

from .models import AuditEvent

GENESIS_HASH = "0" * 64


class AuditTrail:
    \"\"\"Stores ordered audit events per saga and verifies cryptographic chain integrity.\"\"\"

    def __init__(self) -> None:
        self._events_by_saga: dict[str, list[AuditEvent]] = {}

    def record(
        self,
        saga_id: str,
        timestamp: float,
        event_type: str,
        from_status: str | None = None,
        to_status: str | None = None,
        step_name: str | None = None,
        details: dict[str, Any] | None = None,
    ) -> AuditEvent:
        \"\"\"Append a new audit event for `saga_id` and return it.\"\"\"
        events = self._events_by_saga.setdefault(saga_id, [])
        seq = len(events) + 1
        event = AuditEvent(
            seq=seq,
            saga_id=saga_id,
            timestamp=timestamp,
            event_type=event_type,
            from_status=from_status,
            to_status=to_status,
            step_name=step_name,
            details=dict(details) if details else {},
            prev_hash="",
            event_hash="",
        )
        events.append(event)
        return event

    def events_for(self, saga_id: str) -> list[AuditEvent]:
        \"\"\"Return a shallow copy of the ordered event list for `saga_id`.\"\"\"
        return list(self._events_by_saga.get(saga_id, []))

    def saga_ids(self) -> list[str]:
        \"\"\"Return sorted saga IDs that have recorded audit events.\"\"\"
        return sorted(self._events_by_saga.keys())

    def to_dicts(self, saga_id: str) -> list[dict[str, Any]]:
        \"\"\"Serialize all audit events for `saga_id` into dictionaries.\"\"\"
        return [ev.to_dict() for ev in self.events_for(saga_id)]

    def filter_events(
        self,
        saga_id: str,
        event_type: str | None = None,
        step_name: str | None = None,
    ) -> list[AuditEvent]:
        \"\"\"Filter recorded events for `saga_id` by optional `event_type` and `step_name`.\"\"\"
        matched: list[AuditEvent] = []
        for ev in self.events_for(saga_id):
            if event_type is not None and ev.event_type != event_type:
                continue
            if step_name is not None and ev.step_name != step_name:
                continue
            matched.append(ev)
        return matched

    def last_event(self, saga_id: str) -> AuditEvent | None:
        \"\"\"Return the most recent audit event for `saga_id`, or `None` if empty.\"\"\"
        events = self._events_by_saga.get(saga_id)
        return events[-1] if events else None

    def verify_chain(self, saga_id: str) -> bool:
        \"\"\"Verify sequence continuity and SHA-256 hash chain integrity for `saga_id`.\"\"\"
        raise NotImplementedError("AuditTrail.verify_chain is not yet implemented")
""",
    "src/sagaflow/store.py": """\
\"\"\"In-memory repository for saga records and idempotency keys.\"\"\"
from __future__ import annotations

from .errors import SagaNotFoundError
from .models import IdempotencyRecord, SagaRecord, SagaStatus
from .transitions import is_terminal_saga_status


class InMemorySagaStore:
    \"\"\"Thread-unsafe in-memory storage backing `SagaOrchestrator`.\"\"\"

    def __init__(self) -> None:
        self._sagas: dict[str, SagaRecord] = {}
        self._idempotency: dict[tuple[str, str], IdempotencyRecord] = {}

    def save(self, saga: SagaRecord) -> None:
        \"\"\"Persist or update a saga record.\"\"\"
        self._sagas[saga.saga_id] = saga

    def exists(self, saga_id: str) -> bool:
        \"\"\"Return True if a saga with `saga_id` exists in the store.\"\"\"
        return saga_id in self._sagas

    def get(self, saga_id: str) -> SagaRecord:
        \"\"\"Retrieve a saga record or raise `SagaNotFoundError`.\"\"\"
        if saga_id not in self._sagas:
            raise SagaNotFoundError(saga_id)
        return self._sagas[saga_id]

    def list_all(self) -> list[SagaRecord]:
        \"\"\"Return all stored sagas sorted deterministically by `saga_id`.\"\"\"
        return [self._sagas[sid] for sid in sorted(self._sagas.keys())]

    def list_by_status(self, status: SagaStatus) -> list[SagaRecord]:
        \"\"\"Return all sagas currently in `status`, sorted by `saga_id`.\"\"\"
        return [saga for saga in self.list_all() if saga.status == status]

    def count_by_status(self) -> dict[str, int]:
        \"\"\"Return counts of stored sagas grouped by status string value.\"\"\"
        counts: dict[str, int] = {}
        for saga in self.list_all():
            key = saga.status.value
            counts[key] = counts.get(key, 0) + 1
        return counts

    def purge_terminal(self) -> list[str]:
        \"\"\"Remove terminal sagas from memory and return their sorted IDs.\"\"\"
        removed: list[str] = []
        for sid in sorted(list(self._sagas.keys())):
            if is_terminal_saga_status(self._sagas[sid].status):
                del self._sagas[sid]
                removed.append(sid)
        return removed

    def get_idempotency(self, saga_id: str, key: str) -> IdempotencyRecord | None:
        \"\"\"Look up a previously recorded idempotency entry for `(saga_id, key)`.\"\"\"
        raise NotImplementedError("InMemorySagaStore.get_idempotency is not yet implemented")

    def record_idempotency(
        self,
        saga_id: str,
        key: str,
        reason: str,
        recorded_at: float,
        result_status: SagaStatus,
    ) -> IdempotencyRecord:
        \"\"\"Store an idempotency entry for `(saga_id, key)`.\"\"\"
        raise NotImplementedError("InMemorySagaStore.record_idempotency is not yet implemented")
""",
    "src/sagaflow/executor.py": """\
\"\"\"Step execution engine for forward actions and compensating handlers.\"\"\"
from __future__ import annotations

import time
from collections.abc import Callable
from typing import Any

from .models import StepDefinition, StepExecution, StepStatus
from .transitions import validate_step_transition


class StepExecutor:
    \"\"\"Executes individual saga step handlers with deterministic clock injection.\"\"\"

    def __init__(self, clock: Callable[[], float] | None = None) -> None:
        self._clock: Callable[[], float] = clock if clock is not None else time.monotonic

    @property
    def clock(self) -> Callable[[], float]:
        \"\"\"Return the clock callable used for timestamping executions.\"\"\"
        return self._clock

    def execute_forward(
        self,
        step_def: StepDefinition,
        step_exec: StepExecution,
        context: dict[str, Any],
    ) -> tuple[bool, str | None]:
        \"\"\"Execute the forward action of a step and update `step_exec` in place.\"\"\"
        validate_step_transition(step_exec.status, StepStatus.RUNNING)
        step_exec.status = StepStatus.RUNNING
        step_exec.started_at = self._clock()
        try:
            result = step_def.action(context)
        except Exception as exc:
            step_exec.finished_at = self._clock()
            validate_step_transition(step_exec.status, StepStatus.FAILED)
            step_exec.status = StepStatus.FAILED
            step_exec.error = str(exc)
            return False, str(exc)

        step_exec.finished_at = self._clock()
        validate_step_transition(step_exec.status, StepStatus.SUCCEEDED)
        step_exec.status = StepStatus.SUCCEEDED
        step_exec.output = result
        step_exec.error = None
        return True, None

    def execute_compensation(
        self,
        step_def: StepDefinition,
        step_exec: StepExecution,
        context: dict[str, Any],
    ) -> tuple[bool, str | None]:
        \"\"\"Execute the compensating handler of a step and update `step_exec` in place.\"\"\"
        raise NotImplementedError("StepExecutor.execute_compensation is not yet implemented")
""",
    "src/sagaflow/orchestrator.py": """\
\"\"\"Core saga state-machine orchestrator coordinating execution, rollback, and timeouts.\"\"\"
from __future__ import annotations

import time
from collections.abc import Callable
from typing import Any

from .audit import AuditTrail
from .executor import StepExecutor
from .models import (
    SagaRecord,
    SagaStatus,
    StepDefinition,
    StepExecution,
    StepStatus,
    TimeoutPolicy,
)
from .store import InMemorySagaStore
from .transitions import validate_saga_transition, validate_step_transition


class SagaOrchestrator:
    \"\"\"Coordinates multi-step sagas with audit logging and deterministic time control.\"\"\"

    def __init__(
        self,
        store: InMemorySagaStore | None = None,
        audit: AuditTrail | None = None,
        clock: Callable[[], float] | None = None,
    ) -> None:
        self._store = store if store is not None else InMemorySagaStore()
        self._audit = audit if audit is not None else AuditTrail()
        self._clock: Callable[[], float] = clock if clock is not None else time.monotonic
        self._executor = StepExecutor(clock=self._clock)

    @property
    def store(self) -> InMemorySagaStore:
        \"\"\"Return the underlying saga store.\"\"\"
        return self._store

    @property
    def audit(self) -> AuditTrail:
        \"\"\"Return the structured audit trail.\"\"\"
        return self._audit

    def get_saga(self, saga_id: str) -> SagaRecord:
        \"\"\"Retrieve a saga record by ID from the store.\"\"\"
        return self._store.get(saga_id)

    def list_sagas(self, status: SagaStatus | None = None) -> list[SagaRecord]:
        \"\"\"List all sagas, optionally filtered to a single status.\"\"\"
        if status is None:
            return self._store.list_all()
        return self._store.list_by_status(status)

    def _transition_saga(
        self,
        saga: SagaRecord,
        target: SagaStatus,
        event_type: str,
        timestamp: float | None = None,
        details: dict[str, Any] | None = None,
    ) -> None:
        prev = saga.status
        validate_saga_transition(prev, target)
        saga.status = target
        now = self._clock() if timestamp is None else timestamp
        self._audit.record(
            saga_id=saga.saga_id,
            timestamp=now,
            event_type=event_type,
            from_status=prev.value,
            to_status=target.value,
            details=details,
        )

    def create_saga(
        self,
        saga_id: str,
        steps: list[StepDefinition],
        context: dict[str, Any] | None = None,
        timeout_policy: TimeoutPolicy | None = None,
    ) -> SagaRecord:
        \"\"\"Register a new saga in `PENDING` state.\"\"\"
        if not saga_id or not saga_id.strip():
            raise ValueError("saga_id must be non-empty")
        if self._store.exists(saga_id):
            raise ValueError(f"Saga '{saga_id}' already exists")
        if not steps:
            raise ValueError("Saga must contain at least one step")

        seen_names: set[str] = set()
        for step in steps:
            if step.name in seen_names:
                raise ValueError(f"Duplicate step name '{step.name}'")
            seen_names.add(step.name)

        now = self._clock()
        executions = [StepExecution(name=s.name) for s in steps]
        record = SagaRecord(
            saga_id=saga_id,
            definitions=list(steps),
            steps=executions,
            context=dict(context) if context is not None else {},
            status=SagaStatus.PENDING,
            timeout_policy=timeout_policy,
            created_at=now,
            deadline_at=None,
        )
        self._store.save(record)
        self._audit.record(
            saga_id=saga_id,
            timestamp=now,
            event_type="saga_created",
            from_status=None,
            to_status=SagaStatus.PENDING.value,
            details={"step_count": len(steps)},
        )
        return record

    def cancel_saga(self, saga_id: str, reason: str = "cancelled_by_user") -> SagaRecord:
        \"\"\"Cancel a pending saga and mark its steps skipped.\"\"\"
        saga = self._store.get(saga_id)
        now = self._clock()
        self._transition_saga(
            saga,
            SagaStatus.CANCELLED,
            event_type="saga_cancelled",
            timestamp=now,
            details={"reason": reason},
        )
        for step_exec in saga.steps:
            if step_exec.status == StepStatus.PENDING:
                validate_step_transition(step_exec.status, StepStatus.SKIPPED)
                step_exec.status = StepStatus.SKIPPED
                self._audit.record(
                    saga_id=saga.saga_id,
                    timestamp=now,
                    event_type="step_skipped",
                    from_status=StepStatus.PENDING.value,
                    to_status=StepStatus.SKIPPED.value,
                    step_name=step_exec.name,
                    details={"reason": reason},
                )
        saga.finished_at = now
        self._store.save(saga)
        return saga

    def run(self, saga_id: str) -> SagaRecord:
        \"\"\"Execute forward steps for a `PENDING` saga.\"\"\"
        saga = self._store.get(saga_id)
        start_now = self._clock()
        saga.started_at = start_now
        self._transition_saga(
            saga,
            SagaStatus.RUNNING,
            event_type="saga_started",
            timestamp=start_now,
        )

        for idx, (step_def, step_exec) in enumerate(saga.step_pairs()):
            self._audit.record(
                saga_id=saga.saga_id,
                timestamp=self._clock(),
                event_type="step_started",
                from_status=step_exec.status.value,
                to_status=StepStatus.RUNNING.value,
                step_name=step_def.name,
            )
            ok, error_msg = self._executor.execute_forward(step_def, step_exec, saga.context)
            if ok:
                self._audit.record(
                    saga_id=saga.saga_id,
                    timestamp=step_exec.finished_at or self._clock(),
                    event_type="step_succeeded",
                    from_status=StepStatus.RUNNING.value,
                    to_status=StepStatus.SUCCEEDED.value,
                    step_name=step_def.name,
                )
            else:
                self._audit.record(
                    saga_id=saga.saga_id,
                    timestamp=step_exec.finished_at or self._clock(),
                    event_type="step_failed",
                    from_status=StepStatus.RUNNING.value,
                    to_status=StepStatus.FAILED.value,
                    step_name=step_def.name,
                    details={"error": error_msg},
                )
                for rem_exec in saga.steps[idx + 1 :]:
                    if rem_exec.status == StepStatus.PENDING:
                        validate_step_transition(rem_exec.status, StepStatus.SKIPPED)
                        rem_exec.status = StepStatus.SKIPPED
                        self._audit.record(
                            saga_id=saga.saga_id,
                            timestamp=self._clock(),
                            event_type="step_skipped",
                            from_status=StepStatus.PENDING.value,
                            to_status=StepStatus.SKIPPED.value,
                            step_name=rem_exec.name,
                            details={"reason": "prior_step_failed"},
                        )
                self._transition_saga(
                    saga,
                    SagaStatus.COMPENSATING,
                    event_type="compensation_started",
                    details={"reason": f"step_failed:{step_def.name}"},
                )
                self._store.save(saga)
                return saga

        done_now = self._clock()
        self._transition_saga(
            saga,
            SagaStatus.SUCCEEDED,
            event_type="saga_succeeded",
            timestamp=done_now,
        )
        saga.finished_at = done_now
        self._store.save(saga)
        return saga

    def compensate(
        self,
        saga_id: str,
        idempotency_key: str,
        reason: str = "manual_rollback",
    ) -> SagaRecord:
        \"\"\"Run idempotent compensating rollback for a saga.\"\"\"
        raise NotImplementedError("SagaOrchestrator.compensate is not yet implemented")

    def sweep_expired(self, now: float | None = None) -> list[str]:
        \"\"\"Expire pending/running sagas past deadline and trigger rollback when needed.\"\"\"
        raise NotImplementedError("SagaOrchestrator.sweep_expired is not yet implemented")
""",
    "src/sagaflow/planner.py": """\
\"\"\"Declarative DAG planner for building ordered deployment and release sagas.\"\"\"
from __future__ import annotations

from dataclasses import dataclass, field

from .models import StepDefinition, StepHandler


@dataclass(frozen=True)
class PlanNode:
    \"\"\"Single deployment stage with explicit upstream dependencies.\"\"\"

    name: str
    action: StepHandler
    compensate: StepHandler | None = None
    depends_on: tuple[str, ...] = field(default_factory=tuple)
    estimated_seconds: float = 1.0

    def __post_init__(self) -> None:
        if not self.name or not self.name.strip():
            raise ValueError("PlanNode name must be non-empty")
        if self.estimated_seconds < 0:
            raise ValueError("estimated_seconds must be >= 0")


class DeploymentPlanBuilder:
    \"\"\"Resolves step dependencies via deterministic topological ordering.\"\"\"

    def __init__(self) -> None:
        self._nodes: dict[str, PlanNode] = {}
        self._insertion_order: list[str] = []

    def add_stage(
        self,
        name: str,
        action: StepHandler,
        compensate: StepHandler | None = None,
        depends_on: tuple[str, ...] | list[str] = (),
        estimated_seconds: float = 1.0,
    ) -> DeploymentPlanBuilder:
        \"\"\"Register a named stage with optional upstream dependencies.\"\"\"
        if name in self._nodes:
            raise ValueError(f"Duplicate plan stage '{name}'")
        node = PlanNode(
            name=name,
            action=action,
            compensate=compensate,
            depends_on=tuple(depends_on),
            estimated_seconds=estimated_seconds,
        )
        self._nodes[name] = node
        self._insertion_order.append(name)
        return self

    def validate_dependencies(self) -> None:
        \"\"\"Ensure every declared dependency refers to a registered stage.\"\"\"
        for node in self._nodes.values():
            for dep in node.depends_on:
                if dep == node.name:
                    raise ValueError(f"Stage '{node.name}' cannot depend on itself")
                if dep not in self._nodes:
                    raise ValueError(
                        f"Stage '{node.name}' depends on unknown stage '{dep}'"
                    )

    def build_steps(self) -> list[StepDefinition]:
        \"\"\"Return `StepDefinition` objects in deterministic topological order.\"\"\"
        if not self._nodes:
            raise ValueError("Deployment plan has no stages")
        self.validate_dependencies()

        in_degree: dict[str, int] = {name: 0 for name in self._insertion_order}
        dependents: dict[str, list[str]] = {name: [] for name in self._insertion_order}
        order_rank = {name: idx for idx, name in enumerate(self._insertion_order)}

        for name in self._insertion_order:
            node = self._nodes[name]
            for dep in node.depends_on:
                in_degree[name] += 1
                dependents[dep].append(name)

        ready = [name for name in self._insertion_order if in_degree[name] == 0]
        ordered: list[str] = []

        while ready:
            ready.sort(key=lambda n: order_rank[n])
            current = ready.pop(0)
            ordered.append(current)
            for child in dependents[current]:
                in_degree[child] -= 1
                if in_degree[child] == 0:
                    ready.append(child)

        if len(ordered) != len(self._nodes):
            remaining = [n for n in self._insertion_order if n not in ordered]
            raise ValueError(f"Cycle detected in deployment plan involving: {remaining}")

        return [
            StepDefinition(
                name=self._nodes[n].name,
                action=self._nodes[n].action,
                compensate=self._nodes[n].compensate,
            )
            for n in ordered
        ]

    def total_estimated_seconds(self) -> float:
        \"\"\"Sum estimated forward execution duration across all registered stages.\"\"\"
        return sum(node.estimated_seconds for node in self._nodes.values())

    def compensable_stages(self) -> list[str]:
        \"\"\"Return names of stages that provide a compensating handler.\"\"\"
        return [
            name
            for name in self._insertion_order
            if self._nodes[name].compensate is not None
        ]

    def describe_plan(self) -> list[dict[str, object]]:
        \"\"\"Return a JSON-ready description of stages in execution order.\"\"\"
        steps = self.build_steps()
        description: list[dict[str, object]] = []
        for idx, step in enumerate(steps, start=1):
            node = self._nodes[step.name]
            description.append(
                {
                    "order": idx,
                    "name": node.name,
                    "depends_on": list(node.depends_on),
                    "has_compensator": node.compensate is not None,
                    "estimated_seconds": node.estimated_seconds,
                }
            )
        return description
""",
    "src/sagaflow/reporter.py": """\
\"\"\"Operational summary, JSON snapshot export, and compensation diagnostics for `sagaflow`.\"\"\"
from __future__ import annotations

import json
from typing import Any

from .audit import AuditTrail
from .models import SagaRecord, SagaStatus
from .store import InMemorySagaStore


class SagaReporter:
    \"\"\"Builds structured operational summaries and snapshots from saga storage and audit logs.\"\"\"

    def __init__(self, store: InMemorySagaStore, audit: AuditTrail) -> None:
        self._store = store
        self._audit = audit

    def build_summary(self) -> dict[str, Any]:
        \"\"\"Build an aggregate summary across all sagas in storage.\"\"\"
        sagas = self._store.list_all()
        by_status: dict[str, int] = {}
        for saga in sagas:
            key = saga.status.value
            by_status[key] = by_status.get(key, 0) + 1
        return {
            "total_sagas": len(sagas),
            "by_status": by_status,
        }

    def compensation_report(self, saga_id: str) -> dict[str, Any]:
        \"\"\"Build a detailed compensation and audit-integrity report for one saga.\"\"\"
        raise NotImplementedError("SagaReporter.compensation_report is not yet implemented")

    def export_saga_snapshot(self, saga_id: str) -> dict[str, Any]:
        \"\"\"Serialize a saga record and its step states into a JSON-ready dictionary.\"\"\"
        saga = self._store.get(saga_id)
        return self._serialize_saga(saga)

    def export_snapshot_json(self, saga_id: str) -> str:
        \"\"\"Serialize a saga snapshot to canonical JSON.\"\"\"
        return json.dumps(self.export_saga_snapshot(saga_id), sort_keys=True, indent=2)

    def pending_sagas(self) -> list[str]:
        \"\"\"Return sorted IDs of all sagas currently in `PENDING` state.\"\"\"
        return [s.saga_id for s in self._store.list_by_status(SagaStatus.PENDING)]

    def render_text_table(self) -> str:
        \"\"\"Format a human-readable status table across all stored sagas.\"\"\"
        lines = ["SAGA_ID | STATUS | STEPS_DONE | TIMED_OUT"]
        for saga in self._store.list_all():
            done = sum(1 for step in saga.steps if step.status.value == "succeeded")
            timed_out = "yes" if saga.timed_out_at is not None else "no"
            lines.append(
                f"{saga.saga_id} | {saga.status.value} | {done}/{len(saga.steps)} | {timed_out}"
            )
        return "\\n".join(lines)

    @staticmethod
    def _serialize_saga(saga: SagaRecord) -> dict[str, Any]:
        return {
            "saga_id": saga.saga_id,
            "status": saga.status.value,
            "created_at": saga.created_at,
            "started_at": saga.started_at,
            "finished_at": saga.finished_at,
            "deadline_at": saga.deadline_at,
            "timed_out_at": saga.timed_out_at,
            "steps": [
                {
                    "name": step.name,
                    "status": step.status.value,
                    "started_at": step.started_at,
                    "finished_at": step.finished_at,
                    "error": step.error,
                    "compensation_error": step.compensation_error,
                    "compensation_note": step.compensation_note,
                }
                for step in saga.steps
            ],
        }
""",
    "tests/__init__.py": "",
    "tests/test_transitions.py": """\
\"\"\"Baseline unit tests for saga and step transition validation.\"\"\"
from __future__ import annotations

import unittest

from src.sagaflow import (
    InvalidTransitionError,
    SagaStatus,
    StepStatus,
    can_transition_saga,
    can_transition_step,
    validate_saga_transition,
    validate_step_transition,
)


class TestTransitions(unittest.TestCase):
    def test_valid_forward_saga_transitions(self) -> None:
        self.assertTrue(can_transition_saga(SagaStatus.PENDING, SagaStatus.RUNNING))
        self.assertTrue(can_transition_saga(SagaStatus.RUNNING, SagaStatus.SUCCEEDED))
        self.assertTrue(can_transition_saga(SagaStatus.RUNNING, SagaStatus.COMPENSATING))
        self.assertTrue(can_transition_saga(SagaStatus.COMPENSATING, SagaStatus.COMPENSATED))

    def test_invalid_saga_transitions_rejected(self) -> None:
        with self.assertRaises(InvalidTransitionError):
            validate_saga_transition(SagaStatus.PENDING, SagaStatus.SUCCEEDED)
        with self.assertRaises(InvalidTransitionError):
            validate_saga_transition(SagaStatus.CANCELLED, SagaStatus.RUNNING)
        with self.assertRaises(InvalidTransitionError):
            validate_saga_transition(SagaStatus.COMPENSATED, SagaStatus.RUNNING)

    def test_valid_step_transitions(self) -> None:
        self.assertTrue(can_transition_step(StepStatus.PENDING, StepStatus.RUNNING))
        self.assertTrue(can_transition_step(StepStatus.PENDING, StepStatus.SKIPPED))
        self.assertTrue(can_transition_step(StepStatus.RUNNING, StepStatus.SUCCEEDED))
        self.assertTrue(can_transition_step(StepStatus.SUCCEEDED, StepStatus.COMPENSATING))

    def test_invalid_step_transitions_rejected(self) -> None:
        with self.assertRaises(InvalidTransitionError):
            validate_step_transition(StepStatus.PENDING, StepStatus.COMPENSATED)
        with self.assertRaises(InvalidTransitionError):
            validate_step_transition(StepStatus.FAILED, StepStatus.COMPENSATING)
        with self.assertRaises(InvalidTransitionError):
            validate_step_transition(StepStatus.SKIPPED, StepStatus.RUNNING)
""",
    "tests/test_orchestrator.py": """\
\"\"\"Baseline unit tests for forward saga orchestration and reporting.\"\"\"
from __future__ import annotations

import unittest
from typing import Any

from src.sagaflow import (
    SagaOrchestrator,
    SagaReporter,
    SagaStatus,
    StepDefinition,
    StepStatus,
)


class ManualClock:
    def __init__(self, start: float = 100.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, seconds: float) -> float:
        self.now += seconds
        return self.now


class TestOrchestratorBaseline(unittest.TestCase):
    def test_happy_path_runs_all_steps_and_succeeds(self) -> None:
        clock = ManualClock(10.0)
        orch = SagaOrchestrator(clock=clock)
        order: list[str] = []

        def reserve(ctx: dict[str, Any]) -> str:
            order.append("reserve")
            clock.advance(1.0)
            ctx["reservation_id"] = "res-1"
            return "reserved"

        def charge(ctx: dict[str, Any]) -> str:
            order.append("charge")
            clock.advance(2.0)
            ctx["charge_id"] = "chg-1"
            return "charged"

        orch.create_saga(
            "order-1",
            [
                StepDefinition("reserve", action=reserve),
                StepDefinition("charge", action=charge),
            ],
        )
        record = orch.run("order-1")
        self.assertEqual(record.status, SagaStatus.SUCCEEDED)
        self.assertEqual(order, ["reserve", "charge"])
        self.assertEqual(record.step_by_name("reserve").status, StepStatus.SUCCEEDED)
        self.assertEqual(record.step_by_name("charge").status, StepStatus.SUCCEEDED)
        self.assertEqual(record.step_by_name("charge").output, "charged")

    def test_create_saga_validates_duplicate_and_empty_steps(self) -> None:
        orch = SagaOrchestrator(clock=ManualClock())
        with self.assertRaises(ValueError):
            orch.create_saga("s-empty", [])
        with self.assertRaises(ValueError):
            orch.create_saga(
                "s-dup-steps",
                [
                    StepDefinition("a", action=lambda _: None),
                    StepDefinition("a", action=lambda _: None),
                ],
            )
        orch.create_saga("s-ok", [StepDefinition("a", action=lambda _: None)])
        with self.assertRaises(ValueError):
            orch.create_saga("s-ok", [StepDefinition("a", action=lambda _: None)])

    def test_cancel_pending_saga_skips_steps(self) -> None:
        orch = SagaOrchestrator(clock=ManualClock(50.0))
        orch.create_saga(
            "s-cancel",
            [
                StepDefinition("s1", action=lambda _: None),
                StepDefinition("s2", action=lambda _: None),
            ],
        )
        cancelled = orch.cancel_saga("s-cancel", reason="aborted")
        self.assertEqual(cancelled.status, SagaStatus.CANCELLED)
        self.assertTrue(all(s.status == StepStatus.SKIPPED for s in cancelled.steps))

    def test_context_mutations_flow_between_steps(self) -> None:
        orch = SagaOrchestrator(clock=ManualClock())

        def step_one(ctx: dict[str, Any]) -> None:
            ctx["total"] = ctx["base"] + 15

        def step_two(ctx: dict[str, Any]) -> int:
            ctx["total"] *= 2
            return int(ctx["total"])

        orch.create_saga(
            "s-ctx",
            [StepDefinition("one", action=step_one), StepDefinition("two", action=step_two)],
            context={"base": 10},
        )
        rec = orch.run("s-ctx")
        self.assertEqual(rec.context["total"], 50)
        self.assertEqual(rec.step_by_name("two").output, 50)

    def test_reporter_summary_counts_sagas(self) -> None:
        orch = SagaOrchestrator(clock=ManualClock())
        orch.create_saga("a", [StepDefinition("s1", action=lambda _: "ok")])
        orch.create_saga("b", [StepDefinition("s1", action=lambda _: "ok")])
        orch.run("a")
        reporter = SagaReporter(orch.store, orch.audit)
        summary = reporter.build_summary()
        self.assertEqual(summary["total_sagas"], 2)
        self.assertEqual(summary["by_status"]["succeeded"], 1)
        self.assertEqual(summary["by_status"]["pending"], 1)
""",
    "tests/test_planner.py": """\
\"\"\"Baseline unit tests for DAG deployment planner and snapshot reporter helpers.\"\"\"
from __future__ import annotations

import json
import unittest

from src.sagaflow import (
    DeploymentPlanBuilder,
    SagaOrchestrator,
    SagaReporter,
    SagaStatus,
)


class TestDeploymentPlanBuilder(unittest.TestCase):
    def test_topological_ordering_respects_dependencies(self) -> None:
        builder = DeploymentPlanBuilder()
        builder.add_stage("switch_traffic", action=lambda _: None, depends_on=["deploy_app"])
        builder.add_stage(
            "provision_db",
            action=lambda _: None,
            compensate=lambda _: None,
            estimated_seconds=12.0,
        )
        builder.add_stage(
            "deploy_app",
            action=lambda _: None,
            compensate=lambda _: None,
            depends_on=["provision_db"],
            estimated_seconds=8.0,
        )

        steps = builder.build_steps()
        self.assertEqual([s.name for s in steps], ["provision_db", "deploy_app", "switch_traffic"])
        self.assertAlmostEqual(builder.total_estimated_seconds(), 21.0)
        self.assertEqual(builder.compensable_stages(), ["provision_db", "deploy_app"])

    def test_cycle_detection_raises_value_error(self) -> None:
        builder = DeploymentPlanBuilder()
        builder.add_stage("a", action=lambda _: None, depends_on=["b"])
        builder.add_stage("b", action=lambda _: None, depends_on=["a"])
        with self.assertRaises(ValueError):
            builder.build_steps()

    def test_unknown_dependency_rejected(self) -> None:
        builder = DeploymentPlanBuilder()
        builder.add_stage("deploy", action=lambda _: None, depends_on=["missing"])
        with self.assertRaises(ValueError):
            builder.build_steps()

    def test_reporter_snapshot_and_table_export(self) -> None:
        builder = DeploymentPlanBuilder()
        builder.add_stage("build", action=lambda _: "artifact-1")
        builder.add_stage("release", action=lambda _: "v1", depends_on=["build"])

        orch = SagaOrchestrator(clock=lambda: 42.0)
        orch.create_saga("rel-1", builder.build_steps())
        orch.run("rel-1")

        reporter = SagaReporter(orch.store, orch.audit)
        raw = reporter.export_snapshot_json("rel-1")
        parsed = json.loads(raw)
        self.assertEqual(parsed["saga_id"], "rel-1")
        self.assertEqual(parsed["status"], SagaStatus.SUCCEEDED.value)
        self.assertEqual(len(parsed["steps"]), 2)
        self.assertIn("rel-1 | succeeded | 2/2 | no", reporter.render_text_table())
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = workspace / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial sagaflow snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
