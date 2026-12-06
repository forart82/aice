#!/usr/bin/env python3
"""Materialize the offline Python 3.12 buildflow package inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    ".gitignore": "__pycache__/\n*.pyc\n.pytest_cache/\n",
    "pyproject.toml": """[project]
name = "buildflow"
version = "0.4.0"
description = "Deterministic dependency-aware build and release workflow engine"
requires-python = ">=3.12"
dependencies = []
""",
    "buildflow/__init__.py": '''"""Public API for the buildflow dependency-aware workflow engine."""
from __future__ import annotations

from buildflow.cache import ArtifactCache, CacheEntry, CacheStats
from buildflow.executor import (
    CommandInvocation,
    CommandOutcome,
    CommandRunner,
    SimulatedRunner,
    TaskExecutor,
)
from buildflow.graph import CycleError, DependencyGraph, GraphError, UnknownTaskError
from buildflow.hooks import ArtifactManifestHook, AuditLogHook, LifecycleHook, MetricsHook
from buildflow.models import (
    ArtifactSpec,
    ExecutionPlan,
    RetryPolicy,
    RunSummary,
    TaskResult,
    TaskSpec,
    TaskStatus,
    WorkflowSpec,
)
from buildflow.report import (
    compute_critical_path,
    format_summary_json,
    format_summary_text,
)
from buildflow.scheduler import WorkflowScheduler
from buildflow.variables import VariableResolutionError, VariableResolver

__all__ = [
    "ArtifactCache",
    "ArtifactManifestHook",
    "ArtifactSpec",
    "AuditLogHook",
    "CacheEntry",
    "CacheStats",
    "CommandInvocation",
    "CommandOutcome",
    "CommandRunner",
    "CycleError",
    "DependencyGraph",
    "ExecutionPlan",
    "GraphError",
    "LifecycleHook",
    "MetricsHook",
    "RetryPolicy",
    "RunSummary",
    "SimulatedRunner",
    "TaskExecutor",
    "TaskResult",
    "TaskSpec",
    "TaskStatus",
    "UnknownTaskError",
    "VariableResolutionError",
    "VariableResolver",
    "WorkflowScheduler",
    "WorkflowSpec",
    "compute_critical_path",
    "format_summary_json",
    "format_summary_text",
]
''',
    "buildflow/models.py": '''"""Core domain models for workflows, tasks, execution plans, and run summaries."""
from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from typing import Mapping


class TaskStatus(str, Enum):
    PENDING = "pending"
    RUNNING = "running"
    SUCCEEDED = "succeeded"
    FAILED = "failed"
    SKIPPED = "skipped"
    CACHED = "cached"


@dataclass(frozen=True)
class ArtifactSpec:
    """Declares an output artifact produced by a task."""

    name: str
    path: str

    def __post_init__(self) -> None:
        if not self.name.strip():
            raise ValueError("ArtifactSpec.name must not be empty")
        if not self.path.strip():
            raise ValueError("ArtifactSpec.path must not be empty")


@dataclass(frozen=True)
class RetryPolicy:
    """Retry configuration for transient task command failures."""

    max_attempts: int = 1
    retryable_exit_codes: tuple[int, ...] = (1, 75, 137)

    def __post_init__(self) -> None:
        if self.max_attempts < 1:
            raise ValueError("RetryPolicy.max_attempts must be >= 1")

    def should_retry(self, attempt_index: int, exit_code: int) -> bool:
        return attempt_index < self.max_attempts and exit_code in self.retryable_exit_codes


@dataclass(frozen=True)
class TaskSpec:
    """Static definition of a single unit of work inside a workflow DAG."""

    id: str
    command: str
    depends_on: tuple[str, ...] = ()
    env: dict[str, str] = field(default_factory=dict)
    variables: dict[str, str] = field(default_factory=dict)
    inputs: dict[str, str] = field(default_factory=dict)
    outputs: tuple[ArtifactSpec, ...] = ()
    cacheable: bool = True
    retry: RetryPolicy = field(default_factory=RetryPolicy)
    tags: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if not self.id.strip():
            raise ValueError("TaskSpec.id must not be empty")
        if not self.command.strip():
            raise ValueError("TaskSpec.command must not be empty")


@dataclass
class TaskResult:
    """Recorded execution outcome for a single task."""

    task_id: str
    status: TaskStatus
    attempts: int = 0
    exit_code: int = 0
    duration_ms: int = 0
    stdout: str = ""
    stderr: str = ""
    fingerprint: str = ""
    artifacts: dict[str, str] = field(default_factory=dict)
    from_cache: bool = False


@dataclass(frozen=True)
class WorkflowSpec:
    """Complete workflow graph with default variables and named build profiles."""

    name: str
    tasks: tuple[TaskSpec, ...]
    variables: dict[str, str] = field(default_factory=dict)
    profiles: dict[str, dict[str, str]] = field(default_factory=dict)
    fail_fast: bool = False

    def __post_init__(self) -> None:
        if not self.name.strip():
            raise ValueError("WorkflowSpec.name must not be empty")
        seen: set[str] = set()
        for task in self.tasks:
            if task.id in seen:
                raise ValueError(f"Duplicate task id: {task.id}")
            seen.add(task.id)

    def task_map(self) -> dict[str, TaskSpec]:
        return {task.id: task for task in self.tasks}

    def get_task(self, task_id: str) -> TaskSpec:
        for task in self.tasks:
            if task.id == task_id:
                return task
        raise KeyError(f"Unknown task: {task_id}")

    def profile_vars(self, profile: str | None) -> Mapping[str, str]:
        if profile is None:
            return {}
        if profile not in self.profiles:
            raise KeyError(f"Unknown workflow profile: {profile}")
        return self.profiles[profile]


@dataclass(frozen=True)
class ExecutionPlan:
    """Deterministic wave-by-wave execution schedule derived from a workflow DAG."""

    workflow_name: str
    profile: str | None
    waves: tuple[tuple[str, ...], ...]
    ordered_task_ids: tuple[str, ...]


@dataclass
class RunSummary:
    """Aggregate report produced by a completed workflow execution."""

    workflow_name: str
    profile: str | None
    ok: bool
    results: dict[str, TaskResult] = field(default_factory=dict)
    execution_order: list[str] = field(default_factory=list)
    total_duration_ms: int = 0

    def tasks_with_status(self, status: TaskStatus) -> list[str]:
        return [tid for tid in self.execution_order if self.results[tid].status == status]
''',
    "buildflow/graph.py": '''"""Dependency DAG validation, topological wave planning, and reachability queries."""
from __future__ import annotations

from collections import deque
from typing import Iterable

from buildflow.models import TaskSpec


class GraphError(ValueError):
    """Base exception for dependency graph structure errors."""


class UnknownTaskError(GraphError):
    """Raised when a task references a missing dependency or unknown node."""


class CycleError(GraphError):
    """Raised when the dependency graph contains a cycle."""

    def __init__(self, cycle_nodes: list[str]) -> None:
        self.cycle_nodes = cycle_nodes
        super().__init__(f"Dependency cycle detected involving: {', '.join(cycle_nodes)}")


class DependencyGraph:
    """Directed acyclic graph mapping upstream dependencies to downstream dependents."""

    def __init__(self, tasks: Iterable[TaskSpec]) -> None:
        self._tasks: dict[str, TaskSpec] = {}
        self._deps: dict[str, set[str]] = {}
        self._dependents: dict[str, set[str]] = {}

        for task in tasks:
            if task.id in self._tasks:
                raise GraphError(f"Duplicate task id in graph: {task.id}")
            self._tasks[task.id] = task
            self._deps[task.id] = set()
            self._dependents[task.id] = set()

        for task_id, task in self._tasks.items():
            for dep_id in task.depends_on:
                if dep_id not in self._tasks:
                    raise UnknownTaskError(
                        f"Task '{task_id}' depends on unknown task '{dep_id}'"
                    )
                if dep_id == task_id:
                    raise CycleError([task_id])
                self._deps[task_id].add(dep_id)
                self._dependents[dep_id].add(task_id)

        # Validate acyclicity on construction.
        self.topological_waves()

    @property
    def task_ids(self) -> tuple[str, ...]:
        return tuple(sorted(self._tasks.keys()))

    def get_task(self, task_id: str) -> TaskSpec:
        if task_id not in self._tasks:
            raise UnknownTaskError(f"Unknown task '{task_id}'")
        return self._tasks[task_id]

    def direct_dependencies(self, task_id: str) -> tuple[str, ...]:
        if task_id not in self._deps:
            raise UnknownTaskError(f"Unknown task '{task_id}'")
        return tuple(sorted(self._deps[task_id]))

    def direct_dependents(self, task_id: str) -> tuple[str, ...]:
        if task_id not in self._dependents:
            raise UnknownTaskError(f"Unknown task '{task_id}'")
        return tuple(sorted(self._dependents[task_id]))

    def transitive_dependencies(self, task_id: str) -> set[str]:
        """Returns all upstream ancestors required by `task_id`."""
        if task_id not in self._deps:
            raise UnknownTaskError(f"Unknown task '{task_id}'")
        visited: set[str] = set()
        queue: deque[str] = deque(self._deps[task_id])
        while queue:
            cur = queue.popleft()
            if cur in visited:
                continue
            visited.add(cur)
            for parent in self._deps[cur]:
                if parent not in visited:
                    queue.append(parent)
        return visited

    def transitive_dependents(self, task_id: str) -> set[str]:
        """Returns downstream tasks reachable from `task_id`."""
        if task_id not in self._dependents:
            raise UnknownTaskError(f"Unknown task '{task_id}'")
        return set(self._dependents[task_id])

    def topological_waves(self) -> tuple[tuple[str, ...], ...]:
        """Groups tasks into deterministic parallelizable waves using Kahn's algorithm."""
        in_degree: dict[str, int] = {tid: len(deps) for tid, deps in self._deps.items()}
        ready = sorted(tid for tid, deg in in_degree.items() if deg == 0)
        waves: list[tuple[str, ...]] = []
        processed = 0

        while ready:
            wave = tuple(ready)
            waves.append(wave)
            processed += len(wave)
            next_ready: list[str] = []
            for tid in wave:
                for child in sorted(self._dependents[tid]):
                    in_degree[child] -= 1
                    if in_degree[child] == 0:
                        next_ready.append(child)
            ready = sorted(next_ready)

        if processed != len(self._tasks):
            remaining = sorted(tid for tid, deg in in_degree.items() if deg > 0)
            raise CycleError(remaining)

        return tuple(waves)

    def topological_order(self) -> tuple[str, ...]:
        ordered: list[str] = []
        for wave in self.topological_waves():
            ordered.extend(wave)
        return tuple(ordered)

    def subgraph_for_targets(self, targets: Iterable[str]) -> set[str]:
        """Returns the minimal set of tasks needed to build the requested targets."""
        needed: set[str] = set()
        for target in targets:
            if target not in self._tasks:
                raise UnknownTaskError(f"Unknown target task '{target}'")
            needed.add(target)
            needed.update(self.transitive_dependencies(target))
        return needed
''',
    "buildflow/variables.py": r'''"""Scoped variable resolution and template interpolation."""
from __future__ import annotations

import re
from typing import Mapping

PLACEHOLDER_RE = re.compile(r"\$\{([A-Za-z0-9_.-]+)\}")


class VariableResolutionError(ValueError):
    """Raised when a variable reference is undefined or cyclically self-referential."""


class VariableResolver:
    """Resolves `${var}` and `${env.KEY}` placeholders across workflow, profile, and task scopes."""

    def __init__(self, process_env: Mapping[str, str] | None = None) -> None:
        self._process_env: dict[str, str] = dict(process_env or {})

    def build_scope(
        self,
        workflow_vars: Mapping[str, str] | None = None,
        profile_vars: Mapping[str, str] | None = None,
        task_vars: Mapping[str, str] | None = None,
    ) -> dict[str, str]:
        """Merges scoped variable layers into a single lookup table."""
        merged: dict[str, str] = {}
        if profile_vars:
            merged.update(profile_vars)
        if workflow_vars:
            merged.update(workflow_vars)
        if task_vars:
            merged.update(task_vars)
        return merged

    def resolve_string(
        self,
        template: str,
        scope: Mapping[str, str],
        *,
        _stack: tuple[str, ...] = (),
    ) -> str:
        """Recursively resolves `${key}` and `${env.KEY}` references inside `template`."""

        def _replace(match: re.Match[str]) -> str:
            token = match.group(1)
            if token.startswith("env."):
                env_key = token[4:]
                if env_key not in self._process_env:
                    raise VariableResolutionError(
                        f"Undefined environment variable '{env_key}' in template '{template}'"
                    )
                return self._process_env[env_key]

            if token not in scope:
                raise VariableResolutionError(
                    f"Undefined variable '{token}' in template '{template}'"
                )
            if token in _stack:
                cycle = " -> ".join((*_stack, token))
                raise VariableResolutionError(f"Circular variable reference: {cycle}")
            raw_val = scope[token]
            return self.resolve_string(raw_val, scope, _stack=(*_stack, token))

        return PLACEHOLDER_RE.sub(_replace, template)

    def resolve_mapping(
        self,
        mapping: Mapping[str, str],
        scope: Mapping[str, str],
    ) -> dict[str, str]:
        """Interpolates all values in a mapping deterministically in sorted key order."""
        resolved: dict[str, str] = {}
        for key in sorted(mapping.keys()):
            resolved[key] = self.resolve_string(mapping[key], scope)
        return resolved

    def resolve_task_context(
        self,
        command: str,
        task_env: Mapping[str, str],
        workflow_vars: Mapping[str, str],
        profile_vars: Mapping[str, str],
        task_vars: Mapping[str, str],
    ) -> tuple[str, dict[str, str], dict[str, str]]:
        """Computes resolved scope, interpolated command, and interpolated env dict."""
        scope = self.build_scope(workflow_vars, profile_vars, task_vars)
        resolved_command = self.resolve_string(command, scope)
        resolved_env = self.resolve_mapping(task_env, scope)
        return resolved_command, resolved_env, scope
''',
    "buildflow/cache.py": '''"""Deterministic content-addressed artifact cache."""
from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass, field
from typing import Mapping

from buildflow.models import TaskSpec


@dataclass(frozen=True)
class CacheEntry:
    """Cached outputs produced for a task fingerprint."""

    fingerprint: str
    task_id: str
    artifacts: dict[str, str]
    stdout: str = ""


@dataclass
class CacheStats:
    """Counters for cache lookups, hits, misses, stores, and invalidations."""

    hits: int = 0
    misses: int = 0
    stores: int = 0
    invalidations: int = 0


class ArtifactCache:
    """In-memory content-addressed build cache keyed by deterministic SHA-256 fingerprints."""

    def __init__(self) -> None:
        self._entries: dict[str, CacheEntry] = {}
        self._stats = CacheStats()

    @property
    def stats(self) -> CacheStats:
        return self._stats

    def compute_fingerprint(
        self,
        task: TaskSpec,
        resolved_command: str,
        resolved_env: Mapping[str, str],
        upstream_digests: Mapping[str, str],
    ) -> str:
        """Computes a deterministic SHA-256 digest for a task invocation."""
        payload = {
            "task_id": task.id,
            "command": task.command,
            "env": sorted(resolved_env.items()),
            "inputs": sorted(task.inputs.items()),
            "upstream": sorted(upstream_digests.items()),
        }
        encoded = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
        return hashlib.sha256(encoded).hexdigest()

    def lookup(self, fingerprint: str) -> CacheEntry | None:
        entry = self._entries.get(fingerprint)
        if entry is None:
            self._stats.misses += 1
            return None
        self._stats.hits += 1
        return entry

    def store(self, entry: CacheEntry) -> None:
        self._entries[entry.fingerprint] = entry
        self._stats.stores += 1

    def invalidate(self, fingerprint: str) -> bool:
        if fingerprint in self._entries:
            del self._entries[fingerprint]
            self._stats.invalidations += 1
            return True
        return False

    def clear(self) -> None:
        count = len(self._entries)
        self._entries.clear()
        self._stats.invalidations += count

    def __len__(self) -> int:
        return len(self._entries)
''',
    "buildflow/executor.py": '''"""Task command runner protocol, deterministic simulator, and retry executor."""
from __future__ import annotations

import hashlib
from dataclasses import dataclass, field
from typing import Callable, Mapping, Protocol

from buildflow.models import TaskResult, TaskSpec, TaskStatus


@dataclass(frozen=True)
class CommandInvocation:
    """Concrete resolved command invocation passed to a runner."""

    task_id: str
    command: str
    env: dict[str, str]
    attempt: int


@dataclass(frozen=True)
class CommandOutcome:
    """Raw result produced by running a single task attempt."""

    exit_code: int
    duration_ms: int = 10
    stdout: str = ""
    stderr: str = ""
    artifacts: dict[str, str] = field(default_factory=dict)


class CommandRunner(Protocol):
    def run(self, invocation: CommandInvocation) -> CommandOutcome: ...


class SimulatedRunner:
    """Deterministic in-memory runner for reproducible builds and test suites."""

    def __init__(self, default_duration_ms: int = 10) -> None:
        self._default_duration_ms = default_duration_ms
        self._handlers: dict[str, Callable[[CommandInvocation], CommandOutcome]] = {}
        self._scripted: dict[str, list[CommandOutcome]] = {}
        self.invocations: list[CommandInvocation] = []

    def register_handler(
        self,
        task_id: str,
        handler: Callable[[CommandInvocation], CommandOutcome],
    ) -> None:
        self._handlers[task_id] = handler

    def script_outcomes(self, task_id: str, outcomes: list[CommandOutcome]) -> None:
        self._scripted[task_id] = list(outcomes)

    def run(self, invocation: CommandInvocation) -> CommandOutcome:
        self.invocations.append(invocation)
        if invocation.task_id in self._handlers:
            return self._handlers[invocation.task_id](invocation)
        if invocation.task_id in self._scripted and self._scripted[invocation.task_id]:
            return self._scripted[invocation.task_id].pop(0)

        digest = hashlib.sha256(
            f"{invocation.task_id}|{invocation.command}|{sorted(invocation.env.items())}".encode(
                "utf-8"
            )
        ).hexdigest()[:16]
        return CommandOutcome(
            exit_code=0,
            duration_ms=self._default_duration_ms,
            stdout=f"ran:{invocation.command}",
            stderr="",
            artifacts={"default": digest},
        )


class TaskExecutor:
    """Executes a single resolved task with configured retry semantics."""

    def __init__(self, runner: CommandRunner) -> None:
        self._runner = runner

    def execute(
        self,
        task: TaskSpec,
        resolved_command: str,
        resolved_env: Mapping[str, str],
        fingerprint: str,
    ) -> TaskResult:
        total_duration = 0
        last_outcome = CommandOutcome(exit_code=1, duration_ms=0, stderr="no attempts executed")
        attempts_run = 0

        for attempt in range(1, task.retry.max_attempts + 1):
            attempts_run = attempt
            invocation = CommandInvocation(
                task_id=task.id,
                command=resolved_command,
                env=dict(resolved_env),
                attempt=attempt,
            )
            outcome = self._runner.run(invocation)
            total_duration += outcome.duration_ms
            last_outcome = outcome

            if outcome.exit_code == 0:
                artifacts = dict(outcome.artifacts)
                for spec in task.outputs:
                    if spec.name not in artifacts:
                        auto_digest = hashlib.sha256(
                            f"{fingerprint}:{spec.name}:{spec.path}".encode("utf-8")
                        ).hexdigest()[:16]
                        artifacts[spec.name] = auto_digest
                return TaskResult(
                    task_id=task.id,
                    status=TaskStatus.SUCCEEDED,
                    attempts=attempts_run,
                    exit_code=0,
                    duration_ms=total_duration,
                    stdout=outcome.stdout,
                    stderr=outcome.stderr,
                    fingerprint=fingerprint,
                    artifacts=artifacts,
                    from_cache=False,
                )

            if not task.retry.should_retry(attempt, outcome.exit_code):
                break

        return TaskResult(
            task_id=task.id,
            status=TaskStatus.FAILED,
            attempts=attempts_run,
            exit_code=last_outcome.exit_code,
            duration_ms=total_duration,
            stdout=last_outcome.stdout,
            stderr=last_outcome.stderr,
            fingerprint=fingerprint,
            artifacts={},
            from_cache=False,
        )
''',
    "buildflow/hooks.py": '''"""Lifecycle hooks for audit logging, metrics aggregation, and artifact tracking."""
from __future__ import annotations

from dataclasses import dataclass, field

from buildflow.models import RunSummary, TaskResult, TaskStatus


class LifecycleHook:
    """Base hook interface notified during workflow scheduling."""

    def on_workflow_start(self, workflow_name: str, profile: str | None) -> None:
        pass

    def on_task_start(self, task_id: str) -> None:
        pass

    def on_task_cached(self, result: TaskResult) -> None:
        pass

    def on_task_finished(self, result: TaskResult) -> None:
        pass

    def on_task_skipped(self, task_id: str) -> None:
        pass

    def on_workflow_end(self, summary: RunSummary) -> None:
        pass


class AuditLogHook(LifecycleHook):
    """Records an ordered event log of workflow execution transitions."""

    def __init__(self) -> None:
        self.events: list[tuple[str, str]] = []

    def on_workflow_start(self, workflow_name: str, profile: str | None) -> None:
        label = f"{workflow_name}:{profile or 'default'}"
        self.events.append(("workflow_start", label))

    def on_task_start(self, task_id: str) -> None:
        self.events.append(("started", task_id))

    def on_task_cached(self, result: TaskResult) -> None:
        self.events.append(("cached", result.task_id))

    def on_task_finished(self, result: TaskResult) -> None:
        self.events.append((result.status.value, result.task_id))

    def on_task_skipped(self, task_id: str) -> None:
        self.events.append(("skipped", task_id))

    def on_workflow_end(self, summary: RunSummary) -> None:
        self.events.append(("workflow_end", "ok" if summary.ok else "failed"))


@dataclass
class MetricsHook(LifecycleHook):
    """Aggregates task status and duration metrics across a workflow run."""

    succeeded: int = 0
    failed: int = 0
    cached: int = 0
    skipped: int = 0
    total_duration_ms: int = 0

    def on_task_cached(self, result: TaskResult) -> None:
        self.cached += 1
        self.total_duration_ms += result.duration_ms

    def on_task_finished(self, result: TaskResult) -> None:
        if result.status == TaskStatus.SUCCEEDED:
            self.succeeded += 1
        elif result.status == TaskStatus.FAILED:
            self.failed += 1
        self.total_duration_ms += result.duration_ms

    def on_task_skipped(self, task_id: str) -> None:
        self.skipped += 1


class ArtifactManifestHook(LifecycleHook):
    """Collects all produced and cached artifact digests keyed by `task_id:artifact_name`."""

    def __init__(self) -> None:
        self.manifest: dict[str, str] = {}

    def _record(self, result: TaskResult) -> None:
        for name, digest in sorted(result.artifacts.items()):
            self.manifest[f"{result.task_id}:{name}"] = digest

    def on_task_cached(self, result: TaskResult) -> None:
        self._record(result)

    def on_task_finished(self, result: TaskResult) -> None:
        if result.status == TaskStatus.SUCCEEDED:
            self._record(result)
''',
    "buildflow/scheduler.py": '''"""Wave-based workflow scheduler integrating DAG planning, variables, cache, and hooks."""
from __future__ import annotations

from typing import Iterable, Sequence

from buildflow.cache import ArtifactCache, CacheEntry
from buildflow.executor import CommandRunner, TaskExecutor
from buildflow.graph import DependencyGraph
from buildflow.hooks import LifecycleHook
from buildflow.models import (
    ExecutionPlan,
    RunSummary,
    TaskResult,
    TaskSpec,
    TaskStatus,
    WorkflowSpec,
)
from buildflow.variables import VariableResolver


class WorkflowScheduler:
    """Plans and executes workflow DAGs deterministically."""

    def __init__(
        self,
        runner: CommandRunner,
        *,
        cache: ArtifactCache | None = None,
        resolver: VariableResolver | None = None,
        hooks: Sequence[LifecycleHook] | None = None,
    ) -> None:
        self._executor = TaskExecutor(runner)
        self._cache = cache if cache is not None else ArtifactCache()
        self._resolver = resolver if resolver is not None else VariableResolver()
        self._hooks: list[LifecycleHook] = list(hooks or ())

    @property
    def cache(self) -> ArtifactCache:
        return self._cache

    def add_hook(self, hook: LifecycleHook) -> None:
        self._hooks.append(hook)

    def plan(
        self,
        workflow: WorkflowSpec,
        *,
        profile: str | None = None,
        targets: Iterable[str] | None = None,
    ) -> ExecutionPlan:
        # Validate profile existence upfront.
        workflow.profile_vars(profile)
        graph = DependencyGraph(workflow.tasks)
        all_waves = graph.topological_waves()

        if targets is not None:
            needed = graph.subgraph_for_targets(targets)
            filtered_waves: list[tuple[str, ...]] = []
            for wave in all_waves:
                subset = tuple(tid for tid in wave if tid in needed)
                if subset:
                    filtered_waves.append(subset)
            waves = tuple(filtered_waves)
        else:
            waves = all_waves

        ordered: list[str] = []
        for wave in waves:
            ordered.extend(wave)

        return ExecutionPlan(
            workflow_name=workflow.name,
            profile=profile,
            waves=waves,
            ordered_task_ids=tuple(ordered),
        )

    def _collect_upstream_digests(
        self,
        task: TaskSpec,
        results: dict[str, TaskResult],
    ) -> dict[str, str]:
        digests: dict[str, str] = {}
        for dep_id in sorted(task.depends_on):
            dep_result = results.get(dep_id)
            if dep_result is None:
                continue
            for art_name, art_digest in sorted(dep_result.artifacts.items()):
                digests[f"{dep_id}:{art_name}"] = art_digest
        return digests

    def run(
        self,
        workflow: WorkflowSpec,
        *,
        profile: str | None = None,
        targets: Iterable[str] | None = None,
    ) -> RunSummary:
        execution_plan = self.plan(workflow, profile=profile, targets=targets)
        profile_vars = workflow.profile_vars(profile)
        task_map = workflow.task_map()

        summary = RunSummary(
            workflow_name=workflow.name,
            profile=profile,
            ok=True,
        )

        for hook in self._hooks:
            hook.on_workflow_start(workflow.name, profile)

        fail_fast_triggered = False

        for wave in execution_plan.waves:
            for task_id in wave:
                task = task_map[task_id]

                if fail_fast_triggered:
                    result = TaskResult(task_id=task.id, status=TaskStatus.SKIPPED)
                    summary.results[task.id] = result
                    summary.execution_order.append(task.id)
                    for hook in self._hooks:
                        hook.on_task_skipped(task.id)
                    continue

                blocked_by_failure = any(
                    summary.results[dep_id].status == TaskStatus.FAILED
                    for dep_id in task.depends_on
                    if dep_id in summary.results
                )
                if blocked_by_failure:
                    result = TaskResult(task_id=task.id, status=TaskStatus.SKIPPED)
                    summary.results[task.id] = result
                    summary.execution_order.append(task.id)
                    for hook in self._hooks:
                        hook.on_task_skipped(task.id)
                    continue

                resolved_command, resolved_env, _scope = self._resolver.resolve_task_context(
                    command=task.command,
                    task_env=task.env,
                    workflow_vars=workflow.variables,
                    profile_vars=profile_vars,
                    task_vars=task.variables,
                )

                upstream_digests = self._collect_upstream_digests(task, summary.results)
                fingerprint = self._cache.compute_fingerprint(
                    task=task,
                    resolved_command=resolved_command,
                    resolved_env=task.env,
                    upstream_digests=upstream_digests,
                )

                if task.cacheable:
                    cached = self._cache.lookup(fingerprint)
                    if cached is not None:
                        result = TaskResult(
                            task_id=task.id,
                            status=TaskStatus.CACHED,
                            attempts=0,
                            exit_code=0,
                            duration_ms=0,
                            stdout=cached.stdout,
                            stderr="",
                            fingerprint=fingerprint,
                            artifacts=dict(cached.artifacts),
                            from_cache=True,
                        )
                        summary.results[task.id] = result
                        summary.execution_order.append(task.id)
                        for hook in self._hooks:
                            hook.on_task_cached(result)
                        continue

                for hook in self._hooks:
                    hook.on_task_start(task.id)

                result = self._executor.execute(
                    task=task,
                    resolved_command=resolved_command,
                    resolved_env=resolved_env,
                    fingerprint=fingerprint,
                )
                summary.results[task.id] = result
                summary.execution_order.append(task.id)
                summary.total_duration_ms += result.duration_ms

                if result.status == TaskStatus.SUCCEEDED and task.cacheable:
                    self._cache.store(
                        CacheEntry(
                            fingerprint=fingerprint,
                            task_id=task.id,
                            artifacts=dict(result.artifacts),
                            stdout=result.stdout,
                        )
                    )
                elif result.status == TaskStatus.FAILED:
                    summary.ok = False
                    if workflow.fail_fast:
                        fail_fast_triggered = True

                for hook in self._hooks:
                    hook.on_task_finished(result)

        for hook in self._hooks:
            hook.on_workflow_end(summary)

        return summary
''',
    "buildflow/report.py": r'''"""Critical-path computation and structured JSON/text summary formatters."""
from __future__ import annotations

import json
from typing import Mapping

from buildflow.graph import DependencyGraph
from buildflow.models import RunSummary, TaskResult, TaskStatus


def compute_critical_path(
    graph: DependencyGraph,
    results: Mapping[str, TaskResult],
) -> tuple[int, list[str]]:
    """Computes the longest execution duration path through completed DAG tasks."""
    best_cost: dict[str, int] = {}
    best_path: dict[str, list[str]] = {}

    for task_id in graph.topological_order():
        res = results.get(task_id)
        if res is None or res.status != TaskStatus.SUCCEEDED:
            continue

        prev_cost = 0
        prev_path: list[str] = []
        for dep_id in graph.direct_dependencies(task_id):
            if dep_id in best_cost:
                prev_cost = best_cost[dep_id]
                prev_path = best_path[dep_id]
                break

        best_cost[task_id] = prev_cost + res.duration_ms
        best_path[task_id] = [*prev_path, task_id]

    if not best_cost:
        return 0, []

    winner = max(
        best_cost.keys(),
        key=lambda tid: (best_cost[tid], tuple(best_path[tid])),
    )
    return best_cost[winner], list(best_path[winner])


def format_summary_json(summary: RunSummary) -> str:
    """Serializes a `RunSummary` into deterministic JSON."""
    tasks_payload = []
    for tid in summary.execution_order:
        res = summary.results[tid]
        tasks_payload.append(
            {
                "task_id": res.task_id,
                "status": res.status.value,
                "attempts": res.attempts,
                "exit_code": res.exit_code,
                "duration_ms": res.duration_ms,
                "from_cache": res.from_cache,
                "artifacts": dict(sorted(res.artifacts.items())),
            }
        )
    payload = {
        "workflow": summary.workflow_name,
        "profile": summary.profile,
        "ok": summary.ok,
        "total_duration_ms": summary.total_duration_ms,
        "tasks": tasks_payload,
    }
    return json.dumps(payload, indent=2, sort_keys=True)


def format_summary_text(summary: RunSummary) -> str:
    """Formats a human-readable multi-line workflow summary."""
    status_label = "OK" if summary.ok else "FAILED"
    profile_label = summary.profile or "default"
    lines = [
        f"Workflow: {summary.workflow_name} (profile={profile_label}) -> {status_label}",
        f"Total duration: {summary.total_duration_ms}ms",
    ]
    for tid in summary.execution_order:
        res = summary.results[tid]
        suffix = " [cached]" if res.from_cache else ""
        lines.append(
            f"  - {tid}: {res.status.value} ({res.duration_ms}ms, attempts={res.attempts}){suffix}"
        )
    return "\n".join(lines)
''',
    "tests/test_graph_and_vars.py": '''"""Unit tests for DependencyGraph planning and VariableResolver interpolation."""
from __future__ import annotations

import unittest

from buildflow import (
    CycleError,
    DependencyGraph,
    TaskSpec,
    UnknownTaskError,
    VariableResolutionError,
    VariableResolver,
)


class TestDependencyGraph(unittest.TestCase):
    def test_topological_waves_and_target_subgraph(self) -> None:
        tasks = [
            TaskSpec(id="lint", command="lint"),
            TaskSpec(id="compile", command="cc"),
            TaskSpec(id="unit", command="pytest", depends_on=("compile",)),
            TaskSpec(id="package", command="tar", depends_on=("lint", "unit")),
        ]
        graph = DependencyGraph(tasks)
        self.assertEqual(
            graph.topological_waves(),
            (("compile", "lint"), ("unit",), ("package",)),
        )
        self.assertEqual(graph.transitive_dependencies("package"), {"compile", "lint", "unit"})
        self.assertEqual(graph.subgraph_for_targets(["unit"]), {"compile", "unit"})

    def test_cycle_and_unknown_dependency_errors(self) -> None:
        with self.assertRaises(CycleError):
            DependencyGraph(
                [
                    TaskSpec(id="a", command="a", depends_on=("b",)),
                    TaskSpec(id="b", command="b", depends_on=("a",)),
                ]
            )
        with self.assertRaises(UnknownTaskError):
            DependencyGraph([TaskSpec(id="a", command="a", depends_on=("missing",))])


class TestVariableResolver(unittest.TestCase):
    def test_workflow_and_task_interpolation_and_env(self) -> None:
        resolver = VariableResolver(process_env={"CI_COMMIT": "abc123"})
        cmd, env, scope = resolver.resolve_task_context(
            command="build --tag=${TAG} --rev=${env.CI_COMMIT}",
            task_env={"OUT_DIR": "dist/${APP_NAME}/${TAG}"},
            workflow_vars={"APP_NAME": "billing", "TAG": "v1"},
            profile_vars={},
            task_vars={"TAG": "v2"},
        )
        self.assertEqual(cmd, "build --tag=v2 --rev=abc123")
        self.assertEqual(env["OUT_DIR"], "dist/billing/v2")
        self.assertEqual(scope["APP_NAME"], "billing")

    def test_missing_and_circular_variables_raise(self) -> None:
        resolver = VariableResolver()
        with self.assertRaises(VariableResolutionError):
            resolver.resolve_string("${NOPE}", {})
        with self.assertRaises(VariableResolutionError):
            resolver.resolve_string("${a}", {"a": "${b}", "b": "${a}"})


if __name__ == "__main__":
    unittest.main()
''',
    "tests/test_scheduler_and_cache.py": '''"""Unit tests for WorkflowScheduler execution, retries, caching, and fail-fast."""
from __future__ import annotations

import unittest

from buildflow import (
    ArtifactCache,
    ArtifactSpec,
    CommandOutcome,
    RetryPolicy,
    SimulatedRunner,
    TaskSpec,
    TaskStatus,
    WorkflowScheduler,
    WorkflowSpec,
)


class TestSchedulerAndCache(unittest.TestCase):
    def test_cached_second_run_skips_command_execution(self) -> None:
        workflow = WorkflowSpec(
            name="ci",
            tasks=(
                TaskSpec(
                    id="build",
                    command="cc -O2",
                    outputs=(ArtifactSpec(name="bin", path="out/app"),),
                ),
                TaskSpec(
                    id="test",
                    command="run-tests",
                    depends_on=("build",),
                ),
            ),
        )
        runner = SimulatedRunner(default_duration_ms=25)
        cache = ArtifactCache()
        scheduler = WorkflowScheduler(runner, cache=cache)

        first = scheduler.run(workflow)
        self.assertTrue(first.ok)
        self.assertEqual(first.results["build"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(first.results["test"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(len(runner.invocations), 2)

        second = scheduler.run(workflow)
        self.assertTrue(second.ok)
        self.assertEqual(second.results["build"].status, TaskStatus.CACHED)
        self.assertEqual(second.results["test"].status, TaskStatus.CACHED)
        self.assertEqual(len(runner.invocations), 2)
        self.assertEqual(cache.stats.hits, 2)

    def test_retry_recovers_transient_failure(self) -> None:
        workflow = WorkflowSpec(
            name="flaky",
            tasks=(
                TaskSpec(
                    id="upload",
                    command="push-artifact",
                    retry=RetryPolicy(max_attempts=3, retryable_exit_codes=(75,)),
                ),
            ),
        )
        runner = SimulatedRunner()
        runner.script_outcomes(
            "upload",
            [
                CommandOutcome(exit_code=75, duration_ms=10, stderr="temp err"),
                CommandOutcome(exit_code=0, duration_ms=15, stdout="uploaded"),
            ],
        )
        summary = WorkflowScheduler(runner).run(workflow)
        self.assertTrue(summary.ok)
        self.assertEqual(summary.results["upload"].attempts, 2)
        self.assertEqual(summary.results["upload"].duration_ms, 25)

    def test_fail_fast_skips_remaining_tasks(self) -> None:
        workflow = WorkflowSpec(
            name="ff",
            fail_fast=True,
            tasks=(
                TaskSpec(id="step1", command="fail-now"),
                TaskSpec(id="step2", command="never-run", depends_on=("step1",)),
            ),
        )
        runner = SimulatedRunner()
        runner.script_outcomes("step1", [CommandOutcome(exit_code=2, duration_ms=5)])
        summary = WorkflowScheduler(runner).run(workflow)
        self.assertFalse(summary.ok)
        self.assertEqual(summary.results["step1"].status, TaskStatus.FAILED)
        self.assertEqual(summary.results["step2"].status, TaskStatus.SKIPPED)


if __name__ == "__main__":
    unittest.main()
''',
    "tests/test_reporting.py": '''"""Unit tests for hooks, critical path computation, and JSON/text formatters."""
from __future__ import annotations

import json
import unittest

from buildflow import (
    ArtifactManifestHook,
    ArtifactSpec,
    AuditLogHook,
    CommandOutcome,
    DependencyGraph,
    MetricsHook,
    SimulatedRunner,
    TaskSpec,
    WorkflowScheduler,
    WorkflowSpec,
    compute_critical_path,
    format_summary_json,
    format_summary_text,
)


class TestHooksAndReporting(unittest.TestCase):
    def test_hooks_and_linear_critical_path_and_formatters(self) -> None:
        tasks = (
            TaskSpec(
                id="a_fetch",
                command="fetch",
                outputs=(ArtifactSpec(name="src", path="src.tar"),),
            ),
            TaskSpec(id="b_compile", command="compile", depends_on=("a_fetch",)),
            TaskSpec(id="c_pack", command="pack", depends_on=("b_compile",)),
        )
        workflow = WorkflowSpec(name="release", tasks=tasks)
        runner = SimulatedRunner()
        runner.script_outcomes("a_fetch", [CommandOutcome(exit_code=0, duration_ms=10)])
        runner.script_outcomes("b_compile", [CommandOutcome(exit_code=0, duration_ms=40)])
        runner.script_outcomes("c_pack", [CommandOutcome(exit_code=0, duration_ms=15)])

        audit = AuditLogHook()
        metrics = MetricsHook()
        manifest = ArtifactManifestHook()
        scheduler = WorkflowScheduler(runner, hooks=[audit, metrics, manifest])

        summary = scheduler.run(workflow)
        self.assertTrue(summary.ok)
        self.assertEqual(metrics.succeeded, 3)
        self.assertEqual(metrics.total_duration_ms, 65)
        self.assertIn("a_fetch:src", manifest.manifest)
        self.assertEqual(audit.events[0], ("workflow_start", "release:default"))
        self.assertEqual(audit.events[-1], ("workflow_end", "ok"))

        graph = DependencyGraph(tasks)
        cp_ms, cp_nodes = compute_critical_path(graph, summary.results)
        self.assertEqual(cp_ms, 65)
        self.assertEqual(cp_nodes, ["a_fetch", "b_compile", "c_pack"])

        parsed = json.loads(format_summary_json(summary))
        self.assertEqual(parsed["workflow"], "release")
        self.assertEqual(len(parsed["tasks"]), 3)
        text = format_summary_text(summary)
        self.assertIn("Workflow: release", text)
        self.assertIn("b_compile: succeeded", text)


if __name__ == "__main__":
    unittest.main()
''',
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        target = workspace / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
