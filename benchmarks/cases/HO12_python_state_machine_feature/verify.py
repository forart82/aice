#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO12 (Python sagaflow)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 13
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 6

BASELINE_TEST_NAMES = {
    "test_valid_forward_saga_transitions",
    "test_invalid_saga_transitions_rejected",
    "test_valid_step_transitions",
    "test_invalid_step_transitions_rejected",
    "test_happy_path_runs_all_steps_and_succeeds",
    "test_create_saga_validates_duplicate_and_empty_steps",
    "test_cancel_pending_saga_skips_steps",
    "test_context_mutations_flow_between_steps",
    "test_reporter_summary_counts_sagas",
    "test_topological_ordering_respects_dependencies",
    "test_cycle_detection_raises_value_error",
    "test_unknown_dependency_rejected",
    "test_reporter_snapshot_and_table_export",
}

HIDDEN_CONTRACT_TEST = r'''
from __future__ import annotations

import hashlib
import json
import unittest
from typing import Any

from src.sagaflow import (
    IdempotencyConflictError,
    InvalidTransitionError,
    SagaOrchestrator,
    SagaRecord,
    SagaReporter,
    SagaStatus,
    StepDefinition,
    StepExecution,
    StepStatus,
    TimeoutPolicy,
)


class FakeClock:
    def __init__(self, start: float = 100.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, delta: float) -> float:
        self.now += delta
        return self.now


class HiddenSagaFlowContractTests(unittest.TestCase):
    def test_hidden_auto_rollback_reverse_order_and_no_compensator(self) -> None:
        clock = FakeClock(10.0)
        orch = SagaOrchestrator(clock=clock)
        comp_order: list[str] = []

        steps = [
            StepDefinition(
                "s1",
                action=lambda ctx: ctx.setdefault("run", []).append("s1"),
                compensate=lambda ctx: comp_order.append("s1"),
            ),
            StepDefinition(
                "s2",
                action=lambda ctx: ctx.setdefault("run", []).append("s2"),
                compensate=None,
            ),
            StepDefinition(
                "s3",
                action=lambda ctx: ctx.setdefault("run", []).append("s3"),
                compensate=lambda ctx: comp_order.append("s3"),
            ),
            StepDefinition(
                "s4",
                action=lambda ctx: (_ for _ in ()).throw(RuntimeError("boom-s4")),
                compensate=lambda ctx: comp_order.append("s4"),
            ),
            StepDefinition(
                "s5",
                action=lambda ctx: ctx.setdefault("run", []).append("s5"),
                compensate=lambda ctx: comp_order.append("s5"),
            ),
        ]
        orch.create_saga("auto-rb", steps)
        rec = orch.run("auto-rb")

        self.assertEqual(rec.status, SagaStatus.COMPENSATED)
        self.assertEqual(comp_order, ["s3", "s1"])
        self.assertEqual(rec.step_by_name("s1").status, StepStatus.COMPENSATED)
        self.assertEqual(rec.step_by_name("s2").status, StepStatus.SUCCEEDED)
        self.assertEqual(rec.step_by_name("s2").compensation_note, "no_compensator")
        self.assertEqual(rec.step_by_name("s3").status, StepStatus.COMPENSATED)
        self.assertEqual(rec.step_by_name("s4").status, StepStatus.FAILED)
        self.assertEqual(rec.step_by_name("s5").status, StepStatus.SKIPPED)
        self.assertTrue(orch.audit.verify_chain("auto-rb"))
        event_types = [e.event_type for e in orch.audit.events_for("auto-rb")]
        self.assertIn("compensation_skipped", event_types)
        self.assertIn("saga_compensated", event_types)

        # First-step failure transitions RUNNING -> COMPENSATING -> COMPENSATED cleanly.
        orch.create_saga(
            "first-fail",
            [
                StepDefinition("f1", action=lambda _: (_ for _ in ()).throw(ValueError("bad"))),
                StepDefinition("f2", action=lambda _: None),
            ],
        )
        rec2 = orch.run("first-fail")
        self.assertEqual(rec2.status, SagaStatus.COMPENSATED)
        self.assertEqual(rec2.step_by_name("f1").status, StepStatus.FAILED)
        self.assertEqual(rec2.step_by_name("f2").status, StepStatus.SKIPPED)
        self.assertTrue(orch.audit.verify_chain("first-fail"))

    def test_hidden_best_effort_partial_failure_and_resumable_idempotent_retry(self) -> None:
        clock = FakeClock(50.0)
        orch = SagaOrchestrator(clock=clock)
        calls = {"s1": 0, "s2": 0}
        fail_s2 = {"should_fail": True}

        def comp_s1(_: dict[str, Any]) -> None:
            calls["s1"] += 1

        def comp_s2(_: dict[str, Any]) -> None:
            calls["s2"] += 1
            if fail_s2["should_fail"]:
                raise RuntimeError("transient-comp-error")

        orch.create_saga(
            "resumable",
            [
                StepDefinition("s1", action=lambda _: None, compensate=comp_s1),
                StepDefinition("s2", action=lambda _: None, compensate=comp_s2),
                StepDefinition("s3", action=lambda _: (_ for _ in ()).throw(RuntimeError("s3-err"))),
            ],
        )
        rec = orch.run("resumable")
        # Best-effort: s2 failed compensation, yet s1 MUST still have been compensated.
        self.assertEqual(rec.status, SagaStatus.COMPENSATION_FAILED)
        self.assertEqual(calls, {"s1": 1, "s2": 1})
        self.assertEqual(rec.step_by_name("s1").status, StepStatus.COMPENSATED)
        self.assertEqual(rec.step_by_name("s2").status, StepStatus.COMPENSATION_FAILED)

        # Resume compensation with new idempotency key; only s2 runs, never s1.
        fail_s2["should_fail"] = False
        resumed = orch.compensate("resumable", idempotency_key="retry-1", reason="ops_retry")
        self.assertEqual(resumed.status, SagaStatus.COMPENSATED)
        self.assertEqual(calls, {"s1": 1, "s2": 2})
        self.assertEqual(resumed.step_by_name("s2").status, StepStatus.COMPENSATED)
        events_before_replay = len(orch.audit.events_for("resumable"))

        # Exact idempotent replay: no extra calls, no duplicate audit events.
        replayed = orch.compensate("resumable", idempotency_key="retry-1", reason="ops_retry")
        self.assertEqual(replayed.status, SagaStatus.COMPENSATED)
        self.assertEqual(calls, {"s1": 1, "s2": 2})
        self.assertEqual(len(orch.audit.events_for("resumable")), events_before_replay)

        # Same idempotency key with different reason raises IdempotencyConflictError.
        with self.assertRaises(IdempotencyConflictError):
            orch.compensate("resumable", idempotency_key="retry-1", reason="other_reason")

        # Distinct key on already-COMPENSATED saga is a safe no-op.
        noop = orch.compensate("resumable", idempotency_key="retry-2", reason="second_check")
        self.assertEqual(noop.status, SagaStatus.COMPENSATED)
        self.assertEqual(calls, {"s1": 1, "s2": 2})

        # Empty/whitespace key rejected; compensating a PENDING saga raises InvalidTransitionError.
        with self.assertRaises(ValueError):
            orch.compensate("resumable", idempotency_key="   ")
        orch.create_saga("still-pending", [StepDefinition("a", action=lambda _: None)])
        with self.assertRaises(InvalidTransitionError):
            orch.compensate("still-pending", idempotency_key="bad-state")
        self.assertTrue(orch.audit.verify_chain("resumable"))

    def test_hidden_manual_rollback_of_succeeded_saga_is_idempotent(self) -> None:
        clock = FakeClock(200.0)
        orch = SagaOrchestrator(clock=clock)
        order: list[str] = []

        orch.create_saga(
            "deploy-1",
            [
                StepDefinition("db", action=lambda _: "ok", compensate=lambda _: order.append("db")),
                StepDefinition("app", action=lambda _: "ok", compensate=lambda _: order.append("app")),
            ],
        )
        ok_rec = orch.run("deploy-1")
        self.assertEqual(ok_rec.status, SagaStatus.SUCCEEDED)

        rb = orch.compensate("deploy-1", idempotency_key="manual-1", reason="canary_failed")
        self.assertEqual(rb.status, SagaStatus.COMPENSATED)
        self.assertEqual(order, ["app", "db"])
        count_after = len(orch.audit.events_for("deploy-1"))

        rb2 = orch.compensate("deploy-1", idempotency_key="manual-1", reason="canary_failed")
        self.assertEqual(rb2.status, SagaStatus.COMPENSATED)
        self.assertEqual(order, ["app", "db"])
        self.assertEqual(len(orch.audit.events_for("deploy-1")), count_after)
        self.assertTrue(orch.audit.verify_chain("deploy-1"))

    def test_hidden_saga_deadline_and_step_timeout_with_rollback(self) -> None:
        clock = FakeClock(100.0)
        orch = SagaOrchestrator(clock=clock)

        # Non-positive timeout policies must be rejected.
        with self.assertRaises(ValueError):
            orch.create_saga(
                "bad-t1",
                [StepDefinition("a", action=lambda _: None)],
                timeout_policy=TimeoutPolicy(saga_timeout_seconds=0),
            )
        with self.assertRaises(ValueError):
            orch.create_saga(
                "bad-t2",
                [StepDefinition("a", action=lambda _: None)],
                timeout_policy=TimeoutPolicy(step_timeout_seconds=-2.0),
            )

        # Case A: Saga deadline hit before step 2 starts -> compensates step 1.
        comp_a: list[str] = []

        def slow_step1(_: dict[str, Any]) -> None:
            clock.advance(12.0)

        orch.create_saga(
            "deadline-mid",
            [
                StepDefinition("s1", action=slow_step1, compensate=lambda _: comp_a.append("s1")),
                StepDefinition("s2", action=lambda _: None, compensate=lambda _: comp_a.append("s2")),
            ],
            timeout_policy=TimeoutPolicy(saga_timeout_seconds=10.0),
        )
        rec_a = orch.run("deadline-mid")
        self.assertIsNotNone(rec_a.timed_out_at)
        self.assertEqual(rec_a.status, SagaStatus.COMPENSATED)
        self.assertEqual(comp_a, ["s1"])
        self.assertEqual(rec_a.step_by_name("s2").status, StepStatus.SKIPPED)
        self.assertTrue(orch.audit.verify_chain("deadline-mid"))

        # Case B: Per-step timeout exceeded by step 2 -> step 2 FAILED, not compensated; step 1 IS compensated.
        comp_b: list[str] = []

        def fast_s1(_: dict[str, Any]) -> None:
            clock.advance(1.0)

        def slow_s2(_: dict[str, Any]) -> None:
            clock.advance(6.0)

        orch.create_saga(
            "step-timeout",
            [
                StepDefinition("s1", action=fast_s1, compensate=lambda _: comp_b.append("s1")),
                StepDefinition("s2", action=slow_s2, compensate=lambda _: comp_b.append("s2")),
                StepDefinition("s3", action=lambda _: None, compensate=lambda _: comp_b.append("s3")),
            ],
            timeout_policy=TimeoutPolicy(step_timeout_seconds=3.0),
        )
        rec_b = orch.run("step-timeout")
        self.assertIsNotNone(rec_b.timed_out_at)
        self.assertEqual(rec_b.status, SagaStatus.COMPENSATED)
        self.assertEqual(comp_b, ["s1"])
        self.assertEqual(rec_b.step_by_name("s2").status, StepStatus.FAILED)
        self.assertEqual(rec_b.step_by_name("s2").error, "step_timeout")
        self.assertEqual(rec_b.step_by_name("s3").status, StepStatus.SKIPPED)
        self.assertTrue(orch.audit.verify_chain("step-timeout"))

    def test_hidden_sweep_expired_handles_pending_and_running_sagas(self) -> None:
        clock = FakeClock(100.0)
        orch = SagaOrchestrator(clock=clock)

        orch.create_saga(
            "exp-pending",
            [StepDefinition("a", action=lambda _: None)],
            timeout_policy=TimeoutPolicy(saga_timeout_seconds=5.0),
        )
        orch.create_saga(
            "fresh-pending",
            [StepDefinition("a", action=lambda _: None)],
            timeout_policy=TimeoutPolicy(saga_timeout_seconds=50.0),
        )

        # Simulate a crashed worker saga left in RUNNING with step 1 SUCCEEDED and step 2 RUNNING.
        comp_calls: list[str] = []
        defs = [
            StepDefinition("s1", action=lambda _: None, compensate=lambda _: comp_calls.append("s1")),
            StepDefinition("s2", action=lambda _: None, compensate=lambda _: comp_calls.append("s2")),
            StepDefinition("s3", action=lambda _: None),
        ]
        crashed = SagaRecord(
            saga_id="crashed-running",
            definitions=defs,
            steps=[
                StepExecution(name="s1", status=StepStatus.SUCCEEDED, started_at=100.0, finished_at=101.0),
                StepExecution(name="s2", status=StepStatus.RUNNING, started_at=101.0),
                StepExecution(name="s3", status=StepStatus.PENDING),
            ],
            status=SagaStatus.RUNNING,
            timeout_policy=TimeoutPolicy(saga_timeout_seconds=10.0),
            created_at=100.0,
            started_at=100.0,
            deadline_at=110.0,
        )
        orch.store.save(crashed)

        expired_ids = orch.sweep_expired(now=110.0)
        self.assertEqual(expired_ids, ["crashed-running", "exp-pending"])

        p_rec = orch.store.get("exp-pending")
        self.assertEqual(p_rec.status, SagaStatus.TIMED_OUT)
        self.assertEqual(p_rec.timed_out_at, 110.0)
        self.assertEqual(p_rec.step_by_name("a").status, StepStatus.SKIPPED)

        f_rec = orch.store.get("fresh-pending")
        self.assertEqual(f_rec.status, SagaStatus.PENDING)

        c_rec = orch.store.get("crashed-running")
        self.assertEqual(c_rec.status, SagaStatus.COMPENSATED)
        self.assertEqual(c_rec.timed_out_at, 110.0)
        self.assertEqual(comp_calls, ["s1"])
        self.assertEqual(c_rec.step_by_name("s2").status, StepStatus.FAILED)
        self.assertEqual(c_rec.step_by_name("s2").error, "saga_timeout")
        self.assertEqual(c_rec.step_by_name("s3").status, StepStatus.SKIPPED)
        self.assertTrue(orch.audit.verify_chain("exp-pending"))
        self.assertTrue(orch.audit.verify_chain("crashed-running"))

    def test_hidden_audit_hash_chain_tamper_detection_and_reporter_contract(self) -> None:
        clock = FakeClock(300.0)
        orch = SagaOrchestrator(clock=clock)

        # Empty trail verifies cleanly.
        self.assertTrue(orch.audit.verify_chain("nonexistent"))

        orch.create_saga(
            "s-partial",
            [
                StepDefinition("st1", action=lambda _: None, compensate=lambda _: None),
                StepDefinition("st2", action=lambda _: None, compensate=None),
                StepDefinition(
                    "st3",
                    action=lambda _: None,
                    compensate=lambda _: (_ for _ in ()).throw(RuntimeError("comp-fail")),
                ),
                StepDefinition("st4", action=lambda _: (_ for _ in ()).throw(RuntimeError("fwd-fail"))),
            ],
        )
        orch.run("s-partial")

        orch.create_saga(
            "s-timed",
            [
                StepDefinition("a", action=lambda _: clock.advance(20.0), compensate=lambda _: None),
                StepDefinition("b", action=lambda _: None),
            ],
            timeout_policy=TimeoutPolicy(saga_timeout_seconds=10.0),
        )
        orch.run("s-timed")

        # Verify exact canonical SHA-256 hash chain formula.
        events = orch.audit.events_for("s-partial")
        self.assertGreaterEqual(len(events), 8)
        prev = "0" * 64
        for idx, ev in enumerate(events, start=1):
            self.assertEqual(ev.seq, idx)
            self.assertEqual(ev.prev_hash, prev)
            payload = {
                "seq": ev.seq,
                "saga_id": ev.saga_id,
                "timestamp": ev.timestamp,
                "event_type": ev.event_type,
                "from_status": ev.from_status,
                "to_status": ev.to_status,
                "step_name": ev.step_name,
                "details": ev.details,
                "prev_hash": ev.prev_hash,
            }
            expected_hash = hashlib.sha256(
                json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
            ).hexdigest()
            self.assertEqual(ev.event_hash, expected_hash)
            prev = ev.event_hash

        reporter = SagaReporter(orch.store, orch.audit)
        summary = reporter.build_summary()
        self.assertEqual(summary["total_sagas"], 2)
        self.assertEqual(summary["timed_out_sagas"], ["s-timed"])
        self.assertEqual(summary["audit_integrity"], {"s-partial": True, "s-timed": True})

        comp_rep = reporter.compensation_report("s-partial")
        self.assertEqual(comp_rep["saga_id"], "s-partial")
        self.assertEqual(comp_rep["status"], SagaStatus.COMPENSATION_FAILED.value)
        self.assertFalse(comp_rep["timed_out"])
        self.assertEqual(comp_rep["compensated_steps"], ["st1"])
        self.assertEqual(comp_rep["failed_compensation_steps"], ["st3"])
        self.assertEqual(comp_rep["skipped_compensation_steps"], ["st2"])
        self.assertTrue(comp_rep["audit_valid"])
        self.assertEqual(comp_rep["audit_event_count"], len(events))

        # Tamper with an audit event and confirm detection across AuditTrail & SagaReporter.
        stored_events = getattr(orch.audit, "_events_by_saga", {}).get("s-partial", events)
        stored_events[1].details["tampered"] = True
        self.assertFalse(orch.audit.verify_chain("s-partial"))
        self.assertFalse(reporter.build_summary()["audit_integrity"]["s-partial"])
        self.assertFalse(reporter.compensation_report("s-partial")["audit_valid"])
'''


def _parse_unittest_results(stderr: str) -> tuple[set[str], int, int, int]:
    """Return (passed_test_names, total_ran, passed_count, skipped_count)."""
    passed_names: set[str] = set()
    skipped = 0
    for line in stderr.splitlines():
        m = re.match(r"^([A-Za-z0-9_]+)\s+\([^)]+\)\s+\.\.\.\s+(ok|FAIL|ERROR|skipped)", line.strip())
        if m:
            name, status = m.group(1), m.group(2)
            if status == "ok":
                passed_names.add(name)
            elif status == "skipped":
                skipped += 1
    ran_m = re.search(r"Ran\s+(\d+)\s+test", stderr)
    total = int(ran_m.group(1)) if ran_m else len(passed_names)
    return passed_names, total, len(passed_names), skipped


def _run_ruff(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("ruff"):
        return False, 1, ["ruff binary not found on PATH"]
    proc = subprocess.run(
        ["ruff", "check", "--output-format", "json", "src", "tests"],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=30,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [
        f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: {i.get('message')}"
        for i in issues[:5]
    ]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho12_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__", ".pytest_cache"),
        )

        # 1. Visible repository test suite
        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_passed_names, vis_total, vis_passed, vis_skipped = _parse_unittest_results(
            vis_proc.stderr
        )
        missing_baseline = sorted(BASELINE_TEST_NAMES - vis_passed_names)
        vis_ok = (
            vis_proc.returncode == 0
            and vis_skipped == 0
            and len(missing_baseline) == 0
            and vis_passed >= BASELINE_VISIBLE_TESTS
        )
        if not vis_ok:
            if missing_baseline:
                errors.append(
                    f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}"
                )
            if vis_skipped > 0:
                errors.append(f"Skipped tests are not allowed (found {vis_skipped})")
            if vis_proc.returncode != 0:
                snippet = (vis_proc.stderr or vis_proc.stdout).strip()[:300]
                errors.append(f"Visible unittest failed: {snippet}")

        new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(
                f"Expected >= {MIN_NEW_TESTS} newly added passing tests, found {new_tests_added}"
            )

        # 2. Hidden anti-tamper contract test suite inside isolated sandbox
        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.py"
        hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
        try:
            hid_proc = subprocess.run(
                ["python3", "-m", "unittest", "tests._oracle_hidden_contract", "-v"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            _, hid_ran, hid_passed, hid_skipped = _parse_unittest_results(hid_proc.stderr)
            hid_total = max(HIDDEN_TESTS_EXPECTED, hid_ran)
            hid_ok = (
                hid_proc.returncode == 0
                and hid_skipped == 0
                and hid_passed >= HIDDEN_TESTS_EXPECTED
            )
            if not hid_ok:
                snippet = (hid_proc.stderr or hid_proc.stdout).strip()[-350:]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

        # 3. Zero-warning ruff check on agent workspace (without hidden test file)
        lint_ok, lint_warnings, lint_errs = _run_ruff(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"ruff reported {lint_warnings} warning(s)"])

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    compiler_ok = (vis_total > 0) or (hid_ran > 0)
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
