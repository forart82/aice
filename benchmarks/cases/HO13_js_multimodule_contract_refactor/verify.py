#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO13 (Node.js ESM pulsebus)."""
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
REQUIRED_BASELINE_TEST_FILES = (
    "tests/envelope.test.js",
    "tests/pipeline.test.js",
    "tests/predicates.test.js",
)

HIDDEN_CONTRACT_TEST = r"""
import test from "node:test";
import assert from "node:assert/strict";

import {
  BackpressureError,
  ENVELOPE_SCHEMA_VERSION,
  InvalidEnvelopeError,
  PulsePipeline,
  cloneEnvelope,
  createEnvelope,
  upgradeEnvelope,
  validateEnvelope,
} from "../src/index.js";

function makeClock(start = 1000) {
  let now = start;
  const fn = () => now;
  fn.advance = (ms) => {
    now += ms;
    return now;
  };
  return fn;
}

test("hidden: Envelope v2 creation, defensive cloning, v1->v2 upgrade, and validation", () => {
  assert.equal(ENVELOPE_SCHEMA_VERSION, 2);

  const payload = { nested: { count: 1 } };
  const headers = { "x-src": "edge" };
  const env = createEnvelope({
    id: "evt-100",
    topic: "orders.created",
    payload,
    timestampMs: 5000,
    headers,
  });
  payload.nested.count = 999;
  headers["x-src"] = "mutated";

  assert.equal(env.schemaVersion, 2);
  assert.equal(env.partitionKey, "default");
  assert.equal(env.correlationId, "evt-100");
  assert.equal(env.attempt, 0);
  assert.equal(env.maxAttempts, 3);
  assert.equal(env.timestampMs, 5000);
  assert.equal(env.payload.nested.count, 1);
  assert.equal(env.headers["x-src"], "edge");
  assert.equal(validateEnvelope(env), true);

  // Strict v2 invalid field rejections
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "a.b", payload: {}, partitionKey: "", timestampMs: 1 }),
    InvalidEnvelopeError
  );
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "a.b", payload: {}, correlationId: "", timestampMs: 1 }),
    InvalidEnvelopeError
  );
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "a.b", payload: {}, maxAttempts: 0, timestampMs: 1 }),
    InvalidEnvelopeError
  );
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "a.b", payload: {}, attempt: -1, timestampMs: 1 }),
    InvalidEnvelopeError
  );
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "a.b", payload: {}, timestampMs: Number.NaN }),
    InvalidEnvelopeError
  );

  // Legacy v1 -> v2 upgrade
  const legacyV1 = {
    id: "v1-55",
    topic: "billing.charged",
    payload: { cents: 420 },
    timestamp: 12345,
    headers: { "x-correlation-id": "corr-55" },
  };
  const upgraded = upgradeEnvelope(legacyV1);
  assert.equal(upgraded.schemaVersion, 2);
  assert.equal(upgraded.id, "v1-55");
  assert.equal(upgraded.timestampMs, 12345);
  assert.equal(upgraded.partitionKey, "default");
  assert.equal(upgraded.correlationId, "corr-55");
  assert.equal(upgraded.attempt, 0);
  assert.equal(upgraded.maxAttempts, 3);

  // Clone isolation on v2
  const cloned = cloneEnvelope(upgraded);
  cloned.payload.cents = 0;
  assert.equal(upgraded.payload.cents, 420);

  // Reject unsupported schema versions
  assert.throws(() => upgradeEnvelope({ ...upgraded, schemaVersion: 3 }), InvalidEnvelopeError);
  assert.throws(() => upgradeEnvelope({ ...upgraded, schemaVersion: 0 }), InvalidEnvelopeError);
  assert.throws(() => upgradeEnvelope(null), InvalidEnvelopeError);
});

test("hidden: Backpressure policies reject, drop_oldest, and dead_letter", () => {
  // 1. reject policy
  const pReject = new PulsePipeline({
    clock: makeClock(100),
    maxPending: 2,
    backpressurePolicy: "reject",
  });
  pReject.publish("t.a", { n: 1 }, { id: "r1" });
  pReject.publish("t.a", { n: 2 }, { id: "r2" });
  assert.throws(() => pReject.publish("t.a", { n: 3 }, { id: "r3" }), BackpressureError);
  assert.equal(pReject.store.totalEvents(), 2);
  assert.equal(pReject.metrics.counterValue("backpressure_rejected_total"), 1);

  // 2. drop_oldest policy
  const pDrop = new PulsePipeline({
    clock: makeClock(200),
    maxPending: 2,
    backpressurePolicy: "drop_oldest",
  });
  const delivered = [];
  pDrop.addRoute("sink", "t.*", (env) => delivered.push(env.id));
  pDrop.publish("t.a", { n: 1 }, { id: "d1" });
  pDrop.publish("t.a", { n: 2 }, { id: "d2" });
  const r3 = pDrop.publish("t.a", { n: 3 }, { id: "d3", partitionKey: "pk-3" });
  assert.equal(r3.accepted, true);
  assert.equal(r3.status, "accepted_dropped_oldest");
  assert.equal(r3.droppedEnvelopeId, "d1");
  assert.equal(r3.reason, "backpressure_drop_oldest");
  assert.equal(pDrop.metrics.counterValue("backpressure_dropped_total"), 1);
  pDrop.drain();
  assert.deepEqual(delivered, ["d2", "d3"]);

  // 3. dead_letter policy + single raw v1 envelope publish
  const pDlq = new PulsePipeline({
    clock: makeClock(300),
    maxPending: 1,
    backpressurePolicy: "dead_letter",
  });
  const ok1 = pDlq.publish({
    id: "raw-1",
    topic: "t.legacy",
    payload: { v: 1 },
    timestamp: 300,
    headers: {},
  });
  assert.equal(ok1.accepted, true);
  assert.equal(ok1.partitionKey, "default");

  const overflow = pDlq.publish("t.legacy", { v: 2 }, { id: "raw-2", partitionKey: "pk-ov" });
  assert.equal(overflow.accepted, false);
  assert.equal(overflow.status, "dead_lettered");
  assert.equal(overflow.offset, null);
  assert.equal(overflow.reason, "backpressure_overflow");
  assert.equal(pDlq.metrics.counterValue("backpressure_dead_lettered_total"), 1);
  assert.equal(pDlq.metrics.counterValue("dead_lettered_total"), 1);
  const dlqItems = pDlq.store.listDeadLetters({ reason: "backpressure_overflow" });
  assert.equal(dlqItems.length, 1);
  assert.equal(dlqItems[0].envelope.id, "raw-2");
  assert.equal(dlqItems[0].envelope.partitionKey, "pk-ov");
});

test("hidden: Router retries up to maxAttempts and routes failures & unmatched events to DLQ", () => {
  const clock = makeClock(1000);
  const pipeline = new PulsePipeline({ clock, defaultMaxAttempts: 3 });

  const flakyAttempts = [];
  pipeline.addRoute("flaky", "jobs.flaky", (env) => {
    flakyAttempts.push(env.attempt);
    if (env.attempt < 3) {
      throw new Error(`fail-${env.attempt}`);
    }
  });

  const hardAttempts = [];
  pipeline.addRoute(
    "hard-fail",
    "jobs.broken",
    (env) => {
      hardAttempts.push(env.attempt);
      throw new Error("db_down");
    },
    { maxAttempts: 2 }
  );

  pipeline.publish("jobs.flaky", { k: 1 }, { id: "j-flaky" });
  pipeline.publish("jobs.broken", { k: 2 }, { id: "j-broken" });
  pipeline.publish("jobs.orphan", { k: 3 }, { id: "j-orphan" });

  const outcomes = pipeline.drain();
  assert.equal(outcomes[0].status, "delivered");
  assert.deepEqual(flakyAttempts, [1, 2, 3]);
  assert.equal(pipeline.metrics.counterValue("retried_total"), 3); // 2 for flaky + 1 for broken
  assert.equal(pipeline.metrics.counterValue("routed_total"), 1);

  assert.equal(outcomes[1].status, "dead_lettered");
  assert.deepEqual(hardAttempts, [1, 2]);
  assert.equal(outcomes[1].deadLetterReason, "db_down");

  assert.equal(outcomes[2].status, "dead_lettered");
  assert.equal(outcomes[2].deadLetterReason, "no_matching_route");
  assert.equal(pipeline.metrics.counterValue("unrouted_total"), 1);
  assert.equal(pipeline.metrics.counterValue("dead_lettered_total"), 2);

  assert.equal(pipeline.store.deadLetterCount(), 2);
  const brokenEntry = pipeline.store.listDeadLetters({ reason: "db_down" })[0];
  assert.equal(brokenEntry.routeName, "hard-fail");
  assert.equal(brokenEntry.envelope.attempt, 2);
});

test("hidden: MetricsRegistry hooks run in order with fault isolation and unsubscribe", () => {
  const pipeline = new PulsePipeline({ clock: makeClock(10) });
  const hookA = [];
  const hookB = [];

  assert.throws(() => pipeline.onMetric("not-a-fn"), TypeError);

  pipeline.onMetric((ev) => hookA.push({ ...ev }));
  pipeline.onMetric(() => {
    throw new Error("boom in telemetry sink");
  });
  const unsubB = pipeline.onMetric((ev) => hookB.push({ ...ev }));

  pipeline.addRoute("sink", "ev.*", () => {});
  pipeline.publish("ev.ping", { ok: true }, { id: "p-1" });
  pipeline.drain();
  pipeline.metrics.observe("dispatch_ms", 12);

  assert.ok(hookA.length >= 4);
  assert.deepEqual(hookA, hookB);
  const snap = pipeline.metrics.snapshot();
  assert.equal(snap.hookErrors, hookA.length);
  assert.equal(snap.observations.dispatch_ms.count, 1);

  const countBeforeUnsub = hookB.length;
  unsubB();
  pipeline.metrics.increment("custom_counter", 5);
  assert.equal(hookA.length, countBeforeUnsub + 1);
  assert.equal(hookB.length, countBeforeUnsub);
  assert.equal(hookA[hookA.length - 1].kind, "counter");
  assert.equal(hookA[hookA.length - 1].total, 5);
});

test("hidden: ReplayEngine replays DLQ and topic preserving v2 metadata and headers", () => {
  const clock = makeClock(2000);
  const pipeline = new PulsePipeline({ clock, defaultMaxAttempts: 2 });

  const failIds = new Set(["m-1", "m-2"]);
  const seen = [];
  pipeline.addRoute("worker", "orders.*", (env) => {
    seen.push({
      id: env.id,
      attempt: env.attempt,
      partitionKey: env.partitionKey,
      correlationId: env.correlationId,
      replayedFrom: env.headers["x-replayed-from"] ?? null,
      replayCount: env.headers["x-replay-count"] ?? null,
    });
    if (failIds.has(env.id)) {
      throw new Error(env.id === "m-2" ? "still_broken" : "temp_err");
    }
  });

  pipeline.publish("orders.new", { n: 1 }, { id: "m-1", partitionKey: "pk-1", correlationId: "c-1" });
  pipeline.publish("orders.new", { n: 2 }, { id: "m-2", partitionKey: "pk-2", correlationId: "c-2" });
  pipeline.drain();
  assert.equal(pipeline.store.deadLetterCount(), 2);

  // Heal m-1 only, leave m-2 failing
  failIds.delete("m-1");
  seen.length = 0;
  clock.advance(500);
  const dlqRep1 = pipeline.replayDeadLetters();
  assert.deepEqual(dlqRep1, { attempted: 2, succeeded: 1, failed: 1, skipped: 0 });
  assert.equal(pipeline.store.deadLetterCount(), 1);

  const m1Seen = seen.find((s) => s.id === "m-1");
  assert.equal(m1Seen.attempt, 1);
  assert.equal(m1Seen.partitionKey, "pk-1");
  assert.equal(m1Seen.correlationId, "c-1");
  assert.equal(m1Seen.replayedFrom, "dlq");
  assert.equal(m1Seen.replayCount, "1");

  const remaining = pipeline.store.listDeadLetters();
  assert.equal(remaining.length, 1);
  assert.equal(remaining[0].envelope.id, "m-2");
  assert.equal(remaining[0].failedAtMs, 2500);

  // Heal m-2 and replay again -> replay count increments to "2", DLQ empties
  failIds.delete("m-2");
  seen.length = 0;
  clock.advance(500);
  const dlqRep2 = pipeline.replayDeadLetters();
  assert.deepEqual(dlqRep2, { attempted: 1, succeeded: 1, failed: 0, skipped: 0 });
  assert.equal(pipeline.store.deadLetterCount(), 0);
  assert.equal(seen[0].id, "m-2");
  assert.equal(seen[0].attempt, 1);
  assert.equal(seen[0].replayCount, "2");

  // Topic replay stamps x-replayed-from="topic" and resets attempt
  seen.length = 0;
  const topRep = pipeline.replayTopic("orders.new", { fromOffset: 0, limit: 1 });
  assert.equal(topRep.attempted, 1);
  assert.equal(topRep.succeeded, 1);
  assert.equal(seen[0].replayedFrom, "topic");
  assert.equal(seen[0].replayCount, "1");
  assert.equal(seen[0].attempt, 1);
});

test("hidden: Store correlation/partition queries and Reporter v2 contract", () => {
  const clock = makeClock(9000);
  const pipeline = new PulsePipeline({
    clock,
    maxPending: 3,
    backpressurePolicy: "dead_letter",
  });
  pipeline.addRoute("ok", "orders.*", () => {});

  pipeline.publish("orders.a", { i: 1 }, { id: "e1", partitionKey: "pk-b", correlationId: "trace-1" });
  pipeline.publish("orders.b", { i: 2 }, { id: "e2", partitionKey: "pk-a", correlationId: "trace-1" });
  pipeline.publish("unmatched.x", { i: 3 }, { id: "e3", partitionKey: "pk-a", correlationId: "trace-2" });
  // 4th message triggers backpressure dead_letter overflow (maxPending=3)
  pipeline.publish("orders.a", { i: 4 }, { id: "e4", partitionKey: "pk-z", correlationId: "trace-1" });
  pipeline.drain();

  const byCorr = pipeline.store.queryByCorrelation("trace-1");
  assert.deepEqual(
    byCorr.map((e) => e.id),
    ["e1", "e2"]
  );
  const byPart = pipeline.store.queryByPartition("orders.a", "pk-b");
  assert.deepEqual(
    byPart.map((e) => e.id),
    ["e1"]
  );

  const report = pipeline.report();
  assert.equal(report.schemaVersion, 2);
  assert.equal(report.totalEvents, 3);
  assert.equal(report.v2CompliantCount, 3);
  assert.equal(report.deadLetters.total, 2);
  assert.equal(report.deadLetters.byReason.backpressure_overflow, 1);
  assert.equal(report.deadLetters.byReason.no_matching_route, 1);
  assert.deepEqual(report.backpressure, { rejected: 0, dropped: 0, deadLettered: 1 });
  assert.deepEqual(report.topPartitionKeys, [
    { partitionKey: "pk-a", count: 2 },
    { partitionKey: "pk-b", count: 1 },
  ]);
  assert.equal(report.metrics.hookErrors, 0);
});
"""


def _parse_node_tap(stdout: str) -> tuple[int, int, int, int]:
    """Return (total, passed, failed, skipped) from node --test --test-reporter=tap output."""
    def _extract(label: str) -> int | None:
        m = re.search(rf"^#\s+{label}\s+(\d+)\s*$", stdout, re.MULTILINE)
        return int(m.group(1)) if m else None

    total = _extract("tests")
    passed = _extract("pass")
    failed = _extract("fail")
    skipped = _extract("skipped")
    if total is not None and passed is not None:
        return total, passed, failed or 0, skipped or 0

    ok_lines = len(re.findall(r"^ok\s+\d+\s+-", stdout, re.MULTILINE))
    not_ok_lines = len(re.findall(r"^not ok\s+\d+\s+-", stdout, re.MULTILINE))
    return ok_lines + not_ok_lines, ok_lines, not_ok_lines, 0


def _run_node_check(sandbox: Path) -> tuple[bool, int, list[str]]:
    js_files = sorted(
        p
        for folder in ("src", "tests")
        if (sandbox / folder).exists()
        for p in (sandbox / folder).rglob("*.js")
    )
    if not js_files:
        return False, 1, ["No .js files found under src/ or tests/"]

    warnings = 0
    errs: list[str] = []
    for js_file in js_files:
        proc = subprocess.run(
            ["node", "--check", str(js_file)],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=15,
        )
        if proc.returncode != 0:
            warnings += 1
            rel = js_file.relative_to(sandbox)
            errs.append(f"node --check {rel}: {(proc.stderr or proc.stdout).strip()[:200]}")
    return warnings == 0, warnings, errs[:5]


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho13_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "node_modules", "__pycache__"),
        )

        # Ensure baseline test files were not removed
        missing_files = [rel for rel in REQUIRED_BASELINE_TEST_FILES if not (sandbox / rel).is_file()]
        if missing_files:
            errors.append(f"Missing baseline test file(s): {', '.join(missing_files)}")

        # 1. Visible repository test suite
        visible_test_files = sorted(str(p.relative_to(sandbox)) for p in (sandbox / "tests").glob("*.test.js"))
        vis_total = 0
        vis_passed = 0
        vis_failed = 0
        vis_skipped = 0
        vis_ok = False
        if visible_test_files:
            vis_proc = subprocess.run(
                ["node", "--test", "--test-reporter=tap", *visible_test_files],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            vis_total, vis_passed, vis_failed, vis_skipped = _parse_node_tap(vis_proc.stdout)
            vis_ok = (
                vis_proc.returncode == 0
                and not missing_files
                and vis_failed == 0
                and vis_skipped == 0
                and vis_passed >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                if vis_skipped > 0:
                    errors.append(f"Skipped tests are not allowed (found {vis_skipped})")
                if vis_passed < BASELINE_VISIBLE_TESTS:
                    errors.append(
                        f"Visible passing tests dropped below baseline ({vis_passed}<{BASELINE_VISIBLE_TESTS})"
                    )
                if vis_proc.returncode != 0:
                    snippet = (vis_proc.stderr or vis_proc.stdout).strip()[-300:]
                    errors.append(f"Visible node --test failed: {snippet}")
        else:
            errors.append("No visible *.test.js files found under tests/")

        new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(
                f"Expected >= {MIN_NEW_TESTS} newly added passing tests, found {new_tests_added}"
            )

        # 2. Hidden anti-tamper contract test suite inside isolated sandbox
        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.test.js"
        hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hid_proc = subprocess.run(
                [
                    "node",
                    "--test",
                    "--test-reporter=tap",
                    "tests/_oracle_hidden_contract.test.js",
                ],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            ht, hp, hf, hs = _parse_node_tap(hid_proc.stdout)
            hid_passed = hp
            hid_total = max(HIDDEN_TESTS_EXPECTED, ht)
            hid_ok = (
                hid_proc.returncode == 0
                and hf == 0
                and hs == 0
                and hid_passed >= HIDDEN_TESTS_EXPECTED
            )
            if not hid_ok:
                snippet = (hid_proc.stderr or hid_proc.stdout).strip()[-350:]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

        # 3. Static syntax check gate (node --check across all .js files)
        lint_ok, lint_warnings, lint_errs = _run_node_check(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"node --check reported {lint_warnings} syntax error(s)"])

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    compiler_ok = lint_ok and (vis_total > 0 or hid_passed > 0)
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
