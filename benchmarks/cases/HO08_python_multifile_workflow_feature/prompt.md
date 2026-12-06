# Build Workflow Engine: Multi-Module Bugfixes & Conditional Execution Feature

This Python 3.12 standard-library package (`buildflow`) implements a dependency-aware build and release workflow scheduler with scoped variable interpolation, content-addressed artifact caching, lifecycle hooks, and critical-path reporting. The existing `unittest` suite passes on baseline happy paths.

Your task is to fix **two multi-file bugs**, implement a **conditional execution and failure-tolerance feature** spanning the package modules, and add unit tests including a brand-new test file `tests/test_conditional_execution.py`.

## Bug Fixes Required

### Bug 1: Profile Variable Precedence & Stale Cache Fingerprints (`variables.py`, `cache.py`, `scheduler.py`)
1. **Variable scope precedence**: `VariableResolver.build_scope(workflow_vars, profile_vars, task_vars)` currently merges `workflow_vars` after `profile_vars`, causing workflow default variables to silently overwrite profile-specific overrides. Fix the precedence so it is strictly `workflow_vars` < `profile_vars` < `task_vars` (task overrides profile, profile overrides workflow default).
2. **Cache fingerprint drift**: `ArtifactCache.compute_fingerprint(...)` currently hashes the raw unexpanded `task.command` template instead of the interpolated `resolved_command`, and `WorkflowScheduler` passes raw `task.env` instead of `resolved_env` when computing cache keys. As a result, running a workflow under profile `debug` and then re-running under profile `release` produces a stale cache hit. Fix `compute_fingerprint` and `WorkflowScheduler` so cache fingerprints incorporate `task.id`, `resolved_command`, sorted `resolved_env`, sorted `task.inputs`, and sorted `upstream_digests`.

### Bug 2: Transitive Failure Propagation & Diamond/Cached Critical Path (`graph.py`, `scheduler.py`, `report.py`)
1. **Transitive dependents**: `DependencyGraph.transitive_dependents(task_id)` currently returns only direct (1-hop) dependents instead of the full transitive downstream closure. Fix it to return all reachable downstream task IDs (excluding `task_id` itself).
2. **Transitive failure skipping**: In `WorkflowScheduler`, when `fail_fast=False` and task `A` fails in a chain `A -> B -> C`, `B` is skipped, but `C` erroneously executes because the scheduler only checks whether direct dependencies have status `FAILED` rather than propagating upstream failure skips transitively. Fix failure propagation so all transitive downstream dependents of a blocking failure are marked `SKIPPED` (see skip reason rules below).
3. **Critical path calculation**: `compute_critical_path(graph, results)` in `buildflow/report.py` currently excludes `TaskStatus.CACHED` tasks and picks the first predecessor instead of the maximum-duration predecessor in diamond DAGs. Fix it so:
   - Both `TaskStatus.SUCCEEDED` and `TaskStatus.CACHED` tasks are treated as completed nodes contributing their `result.duration_ms` (typically `0` for cached tasks).
   - `FAILED` and `SKIPPED` tasks are excluded from the critical path (dependencies on non-completed tasks are ignored rather than blocking downstream completed tasks).
   - For each completed task, the optimal path picks the completed predecessor yielding the **maximum** cumulative duration (breaking ties deterministically by the lexicographically smaller task-ID path tuple).
   - Return `(total_duration_ms, path_task_ids)` for the overall maximum path (or `(0, [])` if no tasks completed).

## New Feature: Conditional Execution (`condition`), Failure Tolerance (`allow_failure`), and Skip Reasons

### 1. Data Models (`buildflow/models.py`)
- Extend `TaskSpec` with:
  - `condition: Optional[str] = None`
  - `allow_failure: bool = False`
- Extend `TaskResult` with:
  - `skip_reason: Optional[str] = None`
  - `allowed_failure: bool = False`
- Extend `RunSummary` with:
  - `allowed_failures: list[str] = field(default_factory=list)`

### 2. Condition Evaluator (`buildflow/variables.py` & `buildflow/__init__.py`)
- Add `class ConditionError(ValueError)` in `buildflow/variables.py` and re-export it from `buildflow`.
- Add `VariableResolver.evaluate_condition(self, expr: str, scope: Mapping[str, str]) -> bool`:
  - Strip outer whitespace; raise `ConditionError` if empty.
  - Support prefix negation `not <subexpr>` (if `expr.startswith("not ")`, recursively negate `evaluate_condition(expr[4:], scope)`; raise `ConditionError` if `<subexpr>` is empty).
  - Support operators (parse operator before interpolating operands; strip matching surrounding single or double quotes on operands if present):
    - Membership: `<lhs> in [<item1>, <item2>, ...]` — `rhs` stripped must start with `[` and end with `]` (else raise `ConditionError`). Split inside brackets by `,`, interpolate and strip each non-empty item (an empty `[]` yields an empty list), interpolate `lhs`, and return `lhs in items`.
    - Equality: `<lhs> == <rhs>` — raise `ConditionError` if either side is empty; interpolate both sides and return `lhs == rhs`.
    - Inequality: `<lhs> != <rhs>` — raise `ConditionError` if either side is empty; interpolate both sides and return `lhs != rhs`.
    - Bare truthiness (no operator): if malformed syntax characters (`[`, `]`, `=`, `!`) appear, raise `ConditionError`; otherwise interpolate `expr`, strip, and return `val.lower() not in {"", "false", "0", "no", "off"}`.
  - Undefined variable references inside operands should continue to raise `VariableResolutionError` via `resolve_string`.

### 3. Scheduler Semantics (`buildflow/scheduler.py`)
- Evaluate tasks in topological wave order with deterministic task order:
  1. **Fail-fast skip**: if a prior non-`allow_failure` task failed while `fail_fast=True`, mark subsequent tasks `TaskStatus.SKIPPED` with `skip_reason="fail_fast"`.
  2. **Upstream failure skip**: inspect direct `task.depends_on` (sorted by ID for determinism). If any direct dependency `dep_id` has:
     - `status == TaskStatus.FAILED` and `not dep_result.allowed_failure`, OR
     - `status == TaskStatus.SKIPPED` and `(dep_result.skip_reason or "").startswith(("upstream_failed:", "fail_fast"))`,
     mark `task` as `TaskStatus.SKIPPED` with `skip_reason=f"upstream_failed:{dep_id}"`.
     - Dependencies that failed with `allow_failure=True` or were skipped with `skip_reason` starting with `"condition_false:"` do **not** block downstream tasks.
  3. **Condition check**: if `task.condition is not None`, evaluate `resolver.evaluate_condition(task.condition, scope)`. If `False`, mark `task` as `TaskStatus.SKIPPED` with `skip_reason=f"condition_false:{task.condition}"` without checking/writing cache or executing the command.
  4. **Failure tolerance**: if a task fails after exhausting retries:
     - If `task.allow_failure` is `True`: record `TaskResult(..., status=TaskStatus.FAILED, allowed_failure=True)`, append `task.id` to `summary.allowed_failures`, do **not** set `summary.ok = False`, and do **not** trigger `fail_fast`.
     - Otherwise: record `TaskResult(..., status=TaskStatus.FAILED, allowed_failure=False)`, set `summary.ok = False`, and trigger `fail_fast` if enabled.
  5. Whenever a task is skipped, invoke `hook.on_task_skipped(task.id, skip_reason)` on every registered hook.

### 4. Hooks & Reporting (`buildflow/hooks.py`, `buildflow/report.py`)
- Update `LifecycleHook.on_task_skipped(self, task_id: str, reason: str = "") -> None`.
- In `AuditLogHook`: preserve existing `events` entries `("skipped", task_id)` and also record `skip_reasons: dict[str, str]` mapping `task_id -> reason`.
- In `MetricsHook`: track `conditional_skips: int = 0` (incremented in addition to `skipped` when `reason.startswith("condition_false:")`), `failure_skips: int = 0` (incremented in addition to `skipped` when `reason.startswith(("upstream_failed:", "fail_fast"))`), and `allowed_failures: int = 0` (incremented in `on_task_finished` in addition to `failed` when `result.status == TaskStatus.FAILED and result.allowed_failure`).
- In `buildflow/report.py`:
  - Include `"allowed_failures": list(summary.allowed_failures)` at the top level of `format_summary_json`, and include `"skip_reason"` and `"allowed_failure"` in each task entry.
  - Include allowed failure and skip reason information in `format_summary_text`.

### 5. Tests & Verification
- Update existing tests where needed and add regression tests for Bug 1 and Bug 2.
- Create a brand-new test file `tests/test_conditional_execution.py` containing `unittest.TestCase` tests thoroughly exercising `evaluate_condition`, `condition` skipping, `allow_failure`, skip reasons, hooks, reporting, and critical-path interactions.
- Ensure `python3 -m unittest discover -s tests -v` passes completely without modifying files outside `buildflow/` and `tests/`.
