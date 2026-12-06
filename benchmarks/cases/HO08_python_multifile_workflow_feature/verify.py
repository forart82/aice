#!/usr/bin/env python3
"""Independent verification oracle for HO08_python_multifile_workflow_feature."""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

CONTRACT_SCRIPT = r'''
import json
import sys
import unittest

import buildflow
from buildflow import (
    ArtifactCache,
    ArtifactSpec,
    AuditLogHook,
    CommandOutcome,
    ConditionError,
    DependencyGraph,
    MetricsHook,
    SimulatedRunner,
    TaskSpec,
    TaskStatus,
    VariableResolutionError,
    VariableResolver,
    WorkflowScheduler,
    WorkflowSpec,
    compute_critical_path,
    format_summary_json,
    format_summary_text,
)
from buildflow.variables import ConditionError as VarsConditionError


class ContractSuite(unittest.TestCase):
    def test_bug1_profile_precedence_and_cache_invalidation(self) -> None:
        resolver = VariableResolver()
        scope = resolver.build_scope(
            workflow_vars={"MODE": "debug", "APP": "core", "OPT": "0"},
            profile_vars={"MODE": "release", "OPT": "2"},
            task_vars={"OPT": "3"},
        )
        self.assertEqual(scope, {"MODE": "release", "APP": "core", "OPT": "3"})

        workflow = WorkflowSpec(
            name="compile-app",
            variables={"MODE": "debug", "FLAG": "none"},
            profiles={
                "debug": {"MODE": "debug", "FLAG": "g"},
                "release": {"MODE": "release", "FLAG": "O3"},
            },
            tasks=(
                TaskSpec(
                    id="build",
                    command="cc --mode=${MODE}",
                    env={"BUILD_FLAG": "${FLAG}"},
                    outputs=(ArtifactSpec(name="app", path="bin/app"),),
                ),
                TaskSpec(
                    id="env_only",
                    command="static-step",
                    env={"ACTIVE_MODE": "${MODE}"},
                    depends_on=("build",),
                ),
            ),
        )
        runner = SimulatedRunner(default_duration_ms=15)
        cache = ArtifactCache()
        scheduler = WorkflowScheduler(runner, cache=cache)

        r_dbg = scheduler.run(workflow, profile="debug")
        self.assertTrue(r_dbg.ok)
        self.assertEqual(r_dbg.results["build"].stdout, "ran:cc --mode=debug")
        self.assertEqual(runner.invocations[0].env["BUILD_FLAG"], "g")
        self.assertEqual(runner.invocations[1].env["ACTIVE_MODE"], "debug")

        # Switching to release profile must NOT hit debug cache for either task
        r_rel = scheduler.run(workflow, profile="release")
        self.assertTrue(r_rel.ok)
        self.assertEqual(r_rel.results["build"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(r_rel.results["env_only"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(r_rel.results["build"].stdout, "ran:cc --mode=release")
        self.assertNotEqual(
            r_dbg.results["build"].fingerprint,
            r_rel.results["build"].fingerprint,
        )
        self.assertNotEqual(
            r_dbg.results["env_only"].fingerprint,
            r_rel.results["env_only"].fingerprint,
        )
        self.assertEqual(len(runner.invocations), 4)

        # Re-running release profile hits cache cleanly
        r_rel2 = scheduler.run(workflow, profile="release")
        self.assertEqual(r_rel2.results["build"].status, TaskStatus.CACHED)
        self.assertEqual(r_rel2.results["env_only"].status, TaskStatus.CACHED)
        self.assertEqual(len(runner.invocations), 4)

    def test_bug2_transitive_dependents_failure_skip_and_critical_path(self) -> None:
        chain_tasks = (
            TaskSpec(id="a", command="cmd-a"),
            TaskSpec(id="b", command="cmd-b", depends_on=("a",)),
            TaskSpec(id="c", command="cmd-c", depends_on=("b",)),
            TaskSpec(id="d", command="cmd-d", depends_on=("c",)),
            TaskSpec(id="independent", command="cmd-x"),
        )
        graph = DependencyGraph(chain_tasks)
        self.assertEqual(graph.transitive_dependents("a"), {"b", "c", "d"})
        self.assertEqual(graph.transitive_dependents("b"), {"c", "d"})
        self.assertEqual(graph.transitive_dependents("d"), set())

        wf = WorkflowSpec(name="chain", tasks=chain_tasks, fail_fast=False)
        runner = SimulatedRunner(default_duration_ms=10)
        runner.script_outcomes("a", [CommandOutcome(exit_code=2, duration_ms=5)])
        metrics = MetricsHook()
        summary = WorkflowScheduler(runner, hooks=[metrics]).run(wf)

        self.assertFalse(summary.ok)
        self.assertEqual(summary.results["a"].status, TaskStatus.FAILED)
        self.assertEqual(summary.results["b"].status, TaskStatus.SKIPPED)
        self.assertEqual(summary.results["b"].skip_reason, "upstream_failed:a")
        self.assertEqual(summary.results["c"].status, TaskStatus.SKIPPED)
        self.assertEqual(summary.results["c"].skip_reason, "upstream_failed:b")
        self.assertEqual(summary.results["d"].status, TaskStatus.SKIPPED)
        self.assertEqual(summary.results["d"].skip_reason, "upstream_failed:c")
        self.assertEqual(summary.results["independent"].status, TaskStatus.SUCCEEDED)
        invoked_ids = [inv.task_id for inv in runner.invocations]
        self.assertNotIn("b", invoked_ids)
        self.assertNotIn("c", invoked_ids)
        self.assertNotIn("d", invoked_ids)
        self.assertEqual(metrics.failure_skips, 3)
        self.assertEqual(metrics.conditional_skips, 0)

        # Diamond DAG critical path + CACHED task handling + deterministic tie-break
        diamond_tasks = (
            TaskSpec(id="a", command="a"),
            TaskSpec(id="b_fast", command="b", depends_on=("a",)),
            TaskSpec(id="c_slow", command="c", depends_on=("a",)),
            TaskSpec(id="d", command="d", depends_on=("b_fast", "c_slow"), cacheable=False),
        )
        d_wf = WorkflowSpec(name="diamond", tasks=diamond_tasks)
        d_runner = SimulatedRunner()
        d_runner.script_outcomes("a", [CommandOutcome(exit_code=0, duration_ms=10)])
        d_runner.script_outcomes("b_fast", [CommandOutcome(exit_code=0, duration_ms=5)])
        d_runner.script_outcomes("c_slow", [CommandOutcome(exit_code=0, duration_ms=50)])
        d_runner.script_outcomes("d", [CommandOutcome(exit_code=0, duration_ms=20)])
        cache = ArtifactCache()
        d_sched = WorkflowScheduler(d_runner, cache=cache)
        d_graph = DependencyGraph(diamond_tasks)

        s1 = d_sched.run(d_wf)
        cp1_ms, cp1_path = compute_critical_path(d_graph, s1.results)
        self.assertEqual(cp1_ms, 80)
        self.assertEqual(cp1_path, ["a", "c_slow", "d"])

        # Second run: a, b_fast, c_slow are CACHED (0ms), d runs (20ms).
        # Equal cost paths: ["a", "b_fast", "d"] vs ["a", "c_slow", "d"] -> tie-break picks smaller tuple!
        d_runner.script_outcomes("d", [CommandOutcome(exit_code=0, duration_ms=20)])
        s2 = d_sched.run(d_wf)
        self.assertEqual(s2.results["a"].status, TaskStatus.CACHED)
        self.assertEqual(s2.results["b_fast"].status, TaskStatus.CACHED)
        self.assertEqual(s2.results["c_slow"].status, TaskStatus.CACHED)
        cp2_ms, cp2_path = compute_critical_path(d_graph, s2.results)
        self.assertEqual(cp2_ms, 20)
        self.assertEqual(cp2_path, ["a", "b_fast", "d"])

    def test_feature_condition_evaluator(self) -> None:
        self.assertIs(ConditionError, VarsConditionError)
        self.assertTrue(issubclass(ConditionError, ValueError))

        resolver = VariableResolver(process_env={"CI": "true", "ENV": "prod"})
        scope = {"MODE": "release", "ENABLE": "yes", "OFF": "false", "ZERO": "0", "TARGET": "linux"}

        self.assertTrue(resolver.evaluate_condition("${MODE} == release", scope))
        self.assertTrue(resolver.evaluate_condition('"${MODE}" == "release"', scope))
        self.assertFalse(resolver.evaluate_condition("${MODE} == debug", scope))
        self.assertTrue(resolver.evaluate_condition("${MODE} != debug", scope))
        self.assertFalse(resolver.evaluate_condition("${MODE} != release", scope))
        self.assertTrue(resolver.evaluate_condition("${TARGET} in [linux, macos]", scope))
        self.assertFalse(resolver.evaluate_condition("${TARGET} in [windows, bsd]", scope))
        self.assertFalse(resolver.evaluate_condition("${TARGET} in []", scope))
        self.assertTrue(resolver.evaluate_condition("${env.CI} == true", scope))
        self.assertTrue(resolver.evaluate_condition("not ${MODE} == debug", scope))
        self.assertFalse(resolver.evaluate_condition("not ${TARGET} in [linux, macos]", scope))
        self.assertTrue(resolver.evaluate_condition("${ENABLE}", scope))
        self.assertFalse(resolver.evaluate_condition("${OFF}", scope))
        self.assertFalse(resolver.evaluate_condition("${ZERO}", scope))
        self.assertTrue(resolver.evaluate_condition("not ${OFF}", scope))

        for bad_expr in ["", "   ", "not ", "a ==", "== b", "a !=", "a in plain", "a in [unclosed", "bad [token]"]:
            with self.assertRaises(ConditionError, msg=f"expected ConditionError for {bad_expr!r}"):
                resolver.evaluate_condition(bad_expr, scope)

        with self.assertRaises(VariableResolutionError):
            resolver.evaluate_condition("${MISSING} == 1", scope)

    def test_feature_conditional_execution_allow_failure_hooks_and_report(self) -> None:
        tasks = (
            TaskSpec(id="prepare", command="prep"),
            TaskSpec(
                id="optional_lint",
                command="lint",
                depends_on=("prepare",),
                condition="${RUN_LINT} == true",
            ),
            TaskSpec(
                id="flaky_audit",
                command="audit",
                depends_on=("prepare",),
                allow_failure=True,
            ),
            TaskSpec(
                id="deploy",
                command="deploy --mode=${MODE}",
                depends_on=("prepare", "optional_lint", "flaky_audit"),
            ),
            TaskSpec(
                id="notify_prod",
                command="notify",
                depends_on=("deploy",),
                condition="${MODE} in [release, staging]",
            ),
        )
        wf = WorkflowSpec(
            name="ship",
            variables={"RUN_LINT": "false", "MODE": "debug"},
            fail_fast=True,
            tasks=tasks,
        )
        runner = SimulatedRunner()
        runner.script_outcomes("prepare", [CommandOutcome(exit_code=0, duration_ms=10)])
        runner.script_outcomes("flaky_audit", [CommandOutcome(exit_code=3, duration_ms=12, stderr="warn")])
        runner.script_outcomes("deploy", [CommandOutcome(exit_code=0, duration_ms=30)])

        audit = AuditLogHook()
        metrics = MetricsHook()
        summary = WorkflowScheduler(runner, hooks=[audit, metrics]).run(wf)

        self.assertTrue(summary.ok)
        self.assertEqual(summary.allowed_failures, ["flaky_audit"])
        self.assertEqual(summary.results["prepare"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(summary.results["optional_lint"].status, TaskStatus.SKIPPED)
        self.assertEqual(
            summary.results["optional_lint"].skip_reason,
            "condition_false:${RUN_LINT} == true",
        )
        self.assertEqual(summary.results["flaky_audit"].status, TaskStatus.FAILED)
        self.assertTrue(summary.results["flaky_audit"].allowed_failure)
        self.assertEqual(summary.results["deploy"].status, TaskStatus.SUCCEEDED)
        self.assertEqual(summary.results["notify_prod"].status, TaskStatus.SKIPPED)
        self.assertEqual(
            summary.results["notify_prod"].skip_reason,
            "condition_false:${MODE} in [release, staging]",
        )

        # Skipped conditional tasks must never invoke the command runner
        invoked_ids = [inv.task_id for inv in runner.invocations]
        self.assertEqual(invoked_ids, ["prepare", "flaky_audit", "deploy"])

        # Hooks
        self.assertIn(("skipped", "optional_lint"), audit.events)
        self.assertEqual(
            audit.skip_reasons["optional_lint"],
            "condition_false:${RUN_LINT} == true",
        )
        self.assertEqual(
            audit.skip_reasons["notify_prod"],
            "condition_false:${MODE} in [release, staging]",
        )
        self.assertEqual(metrics.succeeded, 2)
        self.assertEqual(metrics.failed, 1)
        self.assertEqual(metrics.allowed_failures, 1)
        self.assertEqual(metrics.skipped, 2)
        self.assertEqual(metrics.conditional_skips, 2)
        self.assertEqual(metrics.failure_skips, 0)

        # Critical path ignores failed/skipped nodes and connects prepare -> deploy
        cp_ms, cp_path = compute_critical_path(DependencyGraph(tasks), summary.results)
        self.assertEqual(cp_ms, 40)
        self.assertEqual(cp_path, ["prepare", "deploy"])

        # JSON & text report
        parsed = json.loads(format_summary_json(summary))
        self.assertEqual(parsed["allowed_failures"], ["flaky_audit"])
        by_id = {t["task_id"]: t for t in parsed["tasks"]}
        self.assertEqual(by_id["optional_lint"]["skip_reason"], "condition_false:${RUN_LINT} == true")
        self.assertTrue(by_id["flaky_audit"]["allowed_failure"])
        self.assertFalse(by_id["deploy"]["allowed_failure"])
        text = format_summary_text(summary)
        self.assertIn("flaky_audit", text)
        self.assertIn("condition_false", text)

    def test_feature_fail_fast_skip_reason(self) -> None:
        wf = WorkflowSpec(
            name="ff-check",
            fail_fast=True,
            tasks=(
                TaskSpec(id="a", command="fail"),
                TaskSpec(id="b", command="later", depends_on=("a",)),
            ),
        )
        runner = SimulatedRunner()
        runner.script_outcomes("a", [CommandOutcome(exit_code=1, duration_ms=5)])
        metrics = MetricsHook()
        audit = AuditLogHook()
        summary = WorkflowScheduler(runner, hooks=[audit, metrics]).run(wf)

        self.assertFalse(summary.ok)
        self.assertEqual(summary.allowed_failures, [])
        self.assertFalse(summary.results["a"].allowed_failure)
        self.assertEqual(summary.results["b"].status, TaskStatus.SKIPPED)
        self.assertEqual(summary.results["b"].skip_reason, "fail_fast")
        self.assertEqual(audit.skip_reasons["b"], "fail_fast")
        self.assertEqual(metrics.failure_skips, 1)
        self.assertEqual(metrics.conditional_skips, 0)


suite = unittest.defaultTestLoader.loadTestsFromTestCase(ContractSuite)
runner = unittest.TextTestRunner(verbosity=2)
res = runner.run(suite)
print(f"CONTRACT_COUNTS:{res.testsRun}:{len(res.failures) + len(res.errors)}")
sys.exit(0 if res.wasSuccessful() else 1)
'''

RAN_RE = re.compile(r"Ran (\d+) tests? in ")
CONTRACT_COUNTS_RE = re.compile(r"CONTRACT_COUNTS:(\d+):(\d+)")


def verify(workspace: Path) -> dict:
    errors: list[str] = []

    # 1. Verify brand-new test file tests/test_conditional_execution.py exists and is non-empty.
    new_test_file = workspace / "tests" / "test_conditional_execution.py"
    new_test_exists = new_test_file.is_file() and len(new_test_file.read_text(encoding="utf-8").strip()) > 0
    if not new_test_exists:
        errors.append("missing required new test file: tests/test_conditional_execution.py")

    # 2. Run workspace unittest suite via python3 -m unittest discover -s tests -v.
    ws_proc = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    ws_combined = ws_proc.stdout + "\n" + ws_proc.stderr
    ws_ok = ws_proc.returncode == 0
    m_ran = RAN_RE.search(ws_combined)
    ws_total = int(m_ran.group(1)) if m_ran else 0
    ws_passed = ws_total if ws_ok else 0

    new_file_tests_ok = 0
    if new_test_exists:
        nf_proc = subprocess.run(
            [
                "python3",
                "-m",
                "unittest",
                "discover",
                "-s",
                "tests",
                "-p",
                "test_conditional_execution.py",
            ],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=60,
        )
        nf_combined = nf_proc.stdout + "\n" + nf_proc.stderr
        m_nf = RAN_RE.search(nf_combined)
        if nf_proc.returncode == 0 and m_nf:
            new_file_tests_ok = int(m_nf.group(1))

    if not ws_ok:
        errors.append(f"workspace unittest suite failed:\n{ws_combined.strip()[-2000:]}")
    else:
        if ws_total < 11:
            errors.append(
                f"expected at least 11 discovered workspace tests (baseline has 8), got {ws_total}"
            )
        if new_test_exists and new_file_tests_ok < 3:
            errors.append(
                f"expected at least 3 passing tests in tests/test_conditional_execution.py, found {new_file_tests_ok}"
            )

    # 3. Run independent contract verification suite against the workspace package.
    c_proc = subprocess.run(
        ["python3", "-c", CONTRACT_SCRIPT],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    c_combined = c_proc.stdout + "\n" + c_proc.stderr
    m_c = CONTRACT_COUNTS_RE.search(c_combined)
    if m_c:
        c_total = int(m_c.group(1))
        c_failed = int(m_c.group(2))
        c_passed = c_total - c_failed
    else:
        c_total = 5
        c_failed = 5
        c_passed = 0

    c_ok = c_proc.returncode == 0 and c_failed == 0 and c_passed == 5
    if not c_ok:
        errors.append(f"independent contract oracle failed:\n{c_combined.strip()[-2500:]}")

    oracle_passed = (
        new_test_exists
        and ws_ok
        and ws_total >= 11
        and new_file_tests_ok >= 3
        and c_ok
    )

    return {
        "oracle_passed": oracle_passed,
        "compiler_ok": ws_ok and (m_c is not None),
        "tests_passed": ws_passed + c_passed,
        "tests_total": max(ws_total + c_total, 1),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
