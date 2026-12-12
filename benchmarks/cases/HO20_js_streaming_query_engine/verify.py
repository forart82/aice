#!/usr/bin/env python3
"""Independent quality-hardened verification oracle for HO20 (JavaScript streamql)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 16
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 7

BASELINE_TEST_NAMES = {
    "schema_validates_and_normalizes_valid_event",
    "schema_rejects_non_finite_values_and_unexpected_payload_fields",
    "operator_chain_filters_maps_rekeys_and_projects_events",
    "watermark_starts_null_and_advances_monotonically_single_partition",
    "watermark_classifies_strictly_older_events_as_late",
    "watermark_state_export_and_import_preserves_progress",
    "tumbling_window_aggregates_positive_values_and_emits_on_watermark",
    "window_stats_computes_sum_and_mean_for_single_digit_positives",
    "keyed_joiner_matches_events_within_interval_bounds",
    "keyed_joiner_evicts_expired_entries_past_watermark",
    "keyed_joiner_export_and_import_preserves_buffers",
    "pipeline_processes_batch_and_emits_windows_to_sink",
    "pipeline_applies_operator_chain_before_windowing",
    "credit_controller_pauses_partition_when_exhausted",
    "checkpoint_manager_detects_tampered_payloads",
    "pipeline_deduplicates_duplicate_event_ids_within_live_session",
}

HIDDEN_CONTRACT_TEST = r'''
import test from "node:test";
import assert from "node:assert/strict";
import {
  BackpressureError,
  CheckpointError,
  CreditController,
  StreamingPipeline,
  WatermarkTracker,
  WindowAggregator,
  canonicalStringify,
  computeWindowStats,
} from "../src/index.js";

test("hidden_per_partition_watermark_boundary_equal_and_late_side_output", () => {
  const wm = new WatermarkTracker({ maxOutOfOrdernessMs: 100, partitions: [0, 1] });
  assert.equal(wm.getGlobalWatermark(), null);

  // Partition 1 has not emitted yet, so global watermark must stay null.
  wm.observe(0, 500);
  assert.equal(wm.getGlobalWatermark(), null);

  // Once partition 1 observes ts=400, min(400, 300) = 300.
  wm.observe(1, 400);
  assert.equal(wm.getGlobalWatermark(), 300);

  // Advancing only partition 0 must not jump global watermark past partition 1.
  wm.observe(0, 900);
  assert.equal(wm.getGlobalWatermark(), 300);

  // Marking partition 1 idle lets global watermark advance to partition 0's watermark (800).
  wm.markIdle(1);
  assert.equal(wm.getGlobalWatermark(), 800);
  assert.equal(wm.classifyEvent(800), "on_time");
  assert.equal(wm.classifyEvent(799), "late");

  const lateCallbackItems = [];
  const delivered = [];
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 100 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    sink: (win) => delivered.push(win),
    onLateEvent: (item) => lateCallbackItems.push(item),
  });

  // First event sets watermark = 900 - 100 = 800.
  const r1 = pipeline.ingest({ id: "e1", key: "k", partition: 0, ts: 900, value: 10 });
  assert.equal(r1.status, "accepted");
  assert.equal(pipeline.watermark.getGlobalWatermark(), 800);

  // Boundary-equal ts === watermark (800) MUST be accepted as on-time.
  const rBoundary = pipeline.ingest({ id: "e2", key: "k", partition: 0, ts: 800, value: 25 });
  assert.equal(rBoundary.status, "accepted");

  // Strictly older ts < watermark (799) MUST route to late side-output without entering windows.
  const rLate = pipeline.ingest({ id: "e3", key: "k", partition: 0, ts: 799, value: 999 });
  assert.equal(rLate.status, "late_side_output");
  assert.equal(lateCallbackItems.length, 1);
  assert.equal(lateCallbackItems[0].event.id, "e3");
  assert.equal(lateCallbackItems[0].watermark, 800);
  assert.equal(lateCallbackItems[0].reason, "late_watermark");
  assert.equal(pipeline.getLateEvents().length, 1);
  assert.equal(pipeline.getMetrics().lateEvents, 1);

  // Advance watermark to 900 to flush [800, 900): must contain boundary event value 25, not late 999.
  pipeline.ingest({ id: "e4", key: "k", partition: 0, ts: 1000, value: 5 });
  assert.equal(delivered.length, 1);
  assert.equal(delivered[0].start, 800);
  assert.equal(delivered[0].end, 900);
  assert.equal(delivered[0].stats.count, 1);
  assert.equal(delivered[0].stats.sum, 25);
});

test("hidden_sliding_windows_overlap_and_numeric_stats_edge_cases", () => {
  // Empty window statistics
  assert.deepEqual(computeWindowStats([]), {
    count: 0,
    sum: 0,
    min: null,
    max: null,
    mean: null,
    p50: null,
    p95: null,
  });

  // All-negative values (catches min=0/max=0 and lexicographic sort)
  const neg = computeWindowStats([-50, -10, -2, -100]);
  assert.equal(neg.count, 4);
  assert.equal(neg.sum, -162);
  assert.equal(neg.min, -100);
  assert.equal(neg.max, -2);
  assert.equal(neg.mean, -40.5);
  assert.equal(neg.p50, -50);
  assert.equal(neg.p95, -2);

  // Zeros and multi-digit numbers (catches filter(Boolean) and string sort)
  const withZeros = computeWindowStats([0, 0, 10, 2]);
  assert.equal(withZeros.count, 4);
  assert.equal(withZeros.sum, 12);
  assert.equal(withZeros.min, 0);
  assert.equal(withZeros.max, 10);
  assert.equal(withZeros.mean, 3);
  assert.equal(withZeros.p50, 0);
  assert.equal(withZeros.p95, 10);

  // 20-element nearest-rank p50 / p95 verification
  const twenty = [18, 3, 20, 1, 14, 9, 2, 19, 7, 12, 5, 16, 11, 4, 15, 8, 17, 6, 13, 10];
  const stats20 = computeWindowStats(twenty);
  assert.equal(stats20.min, 1);
  assert.equal(stats20.max, 20);
  assert.equal(stats20.mean, 10.5);
  assert.equal(stats20.p50, 10);
  assert.equal(stats20.p95, 19);

  // Sliding windows size=100, slide=50 assign overlapping intervals
  const agg = new WindowAggregator({ type: "sliding", sizeMs: 100, slideMs: 50 });
  agg.addEvent({ id: "s1", key: "temp", ts: 25, value: 0 });
  agg.addEvent({ id: "s2", key: "temp", ts: 75, value: -10 });
  agg.addEvent({ id: "s3", key: "temp", ts: 125, value: 20 });

  const emitted = agg.collectReadyWindows(150);
  assert.equal(emitted.length, 2);
  assert.equal(emitted[0].start, 0);
  assert.equal(emitted[0].end, 100);
  assert.equal(emitted[0].stats.count, 2);
  assert.equal(emitted[0].stats.sum, -10);
  assert.equal(emitted[0].stats.min, -10);
  assert.equal(emitted[0].stats.max, 0);
  assert.equal(emitted[0].stats.mean, -5);

  assert.equal(emitted[1].start, 50);
  assert.equal(emitted[1].end, 150);
  assert.equal(emitted[1].stats.count, 2);
  assert.equal(emitted[1].stats.sum, 10);
  assert.equal(emitted[1].stats.min, -10);
  assert.equal(emitted[1].stats.max, 20);
  assert.equal(emitted[1].stats.mean, 5);
});

test("hidden_backpressure_credit_release_on_sink_error_no_leak", () => {
  let remainingFailures = 3;
  const delivered = [];
  const credits = new CreditController({ maxCreditsPerPartition: 2, lowWatermarkRatio: 0.5 });
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    credits,
    sink: (win) => {
      if (remainingFailures > 0) {
        remainingFailures -= 1;
        throw new Error("downstream sink transient error");
      }
      delivered.push(win);
    },
  });

  pipeline.ingest({ id: "w0", key: "k", partition: 0, ts: 10, value: 1 });

  // Three consecutive sink failures with maxCredits=2 MUST NOT leak credits or throw BackpressureError.
  assert.throws(
    () => pipeline.ingest({ id: "w1", key: "k", partition: 0, ts: 100, value: 2 }),
    /downstream sink transient error/,
  );
  assert.throws(
    () => pipeline.ingest({ id: "w2", key: "k", partition: 0, ts: 200, value: 3 }),
    /downstream sink transient error/,
  );
  assert.throws(
    () => pipeline.ingest({ id: "w3", key: "k", partition: 0, ts: 300, value: 4 }),
    /downstream sink transient error/,
  );

  const snap = credits.snapshot()["0"];
  assert.equal(credits.isPaused(0), false);
  assert.equal(snap.inFlight, 0);
  assert.equal(snap.available, 2);
  assert.equal(snap.totalErrorReleases, 3);
  assert.equal(pipeline.getMetrics().sinkErrors, 3);

  // Fourth emission succeeds normally once sink recovers.
  const ok = pipeline.ingest({ id: "w4", key: "k", partition: 0, ts: 400, value: 5 });
  assert.equal(ok.status, "accepted");
  assert.equal(delivered.length, 1);
  assert.equal(delivered[0].stats.sum, 4);
});

test("hidden_backpressure_deferred_ack_pause_resume_and_isolation", () => {
  const credits = new CreditController({ maxCreditsPerPartition: 2, lowWatermarkRatio: 0.5 });
  let deferPartition0 = true;
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    credits,
    sink: (win) => {
      if (win.key === "p0" && deferPartition0) {
        return false;
      }
      return true;
    },
  });

  // Trigger two deferred-ack emissions on partition 0 -> exhausts 2 credits and pauses partition 0.
  pipeline.ingest({ id: "a0", key: "p0", partition: 0, ts: 10, value: 1 });
  pipeline.ingest({ id: "a1", key: "p0", partition: 0, ts: 100, value: 2 });
  assert.equal(credits.isPaused(0), false);
  pipeline.ingest({ id: "a2", key: "p0", partition: 0, ts: 200, value: 3 });
  assert.equal(credits.isPaused(0), true);
  assert.deepEqual(credits.pausedPartitions(), [0]);

  // Further ingest on partition 0 fails with BackpressureError without marking event processed.
  assert.throws(
    () => pipeline.ingest({ id: "a3", key: "p0", partition: 0, ts: 250, value: 4 }),
    BackpressureError,
  );

  // Partition 1 remains unpaused and unaffected.
  const p1Res = pipeline.ingest({ id: "b1", key: "p1", partition: 1, ts: 250, value: 10 });
  assert.equal(p1Res.status, "accepted");

  // Acking 1 credit meets resumeThreshold (ceil(2 * 0.5) = 1) and unpauses partition 0.
  deferPartition0 = false;
  pipeline.ack(0, 1);
  assert.equal(credits.isPaused(0), false);
  const retry = pipeline.ingest({ id: "a3", key: "p0", partition: 0, ts: 250, value: 4 });
  assert.equal(retry.status, "accepted");

  // Guardrails on release validation and clamping.
  assert.throws(() => credits.release(0, 0), BackpressureError);
  assert.throws(() => credits.release(0, -2), BackpressureError);
  const clamped = credits.release(0, 50);
  assert.equal(clamped.available, 2);
  assert.equal(clamped.inFlight, 0);
});

test("hidden_canonical_checkpoint_and_replay_prevents_duplicate_emissions", () => {
  // Canonical stringify must produce identical bytes independent of key insertion order.
  const s1 = canonicalStringify({ b: 1, a: { d: 2, c: [3, { y: 4, x: 5 }] } });
  const s2 = canonicalStringify({ a: { c: [3, { x: 5, y: 4 }], d: 2 }, b: 1 });
  assert.equal(s1, s2);

  const deliveredA = [];
  const pipelineA = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    sink: (win) => deliveredA.push(win),
  });

  const initialEvents = [
    { id: "ev1", key: "acct", partition: 0, ts: 10, value: 10 },
    { id: "ev2", key: "acct", partition: 0, ts: 50, value: 20 },
    { id: "ev3", key: "acct", partition: 0, ts: 100, value: 30 },
  ];
  pipelineA.ingestBatch(initialEvents);
  assert.equal(deliveredA.length, 1);
  assert.equal(deliveredA[0].stats.sum, 30);

  const cp = pipelineA.checkpoint();

  // Tampered checkpoint restore must fail cleanly without mutating pipelineA state.
  const tampered = cp.replace('"ev3"', '"evX"');
  assert.notEqual(tampered, cp);
  assert.throws(() => pipelineA.restore(tampered), CheckpointError);
  assert.equal(pipelineA.windows.openWindowCount(), 1);

  // Restore into fresh pipelineB and replay all original events.
  const deliveredB = [];
  const pipelineB = StreamingPipeline.fromCheckpoint(cp, {
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    sink: (win) => deliveredB.push(win),
  });

  const replayResults = pipelineB.ingestBatch(initialEvents);
  assert.deepEqual(
    replayResults.map((r) => r.status),
    ["duplicate", "duplicate", "duplicate"],
  );
  assert.equal(deliveredB.length, 0);
  assert.equal(pipelineB.getMetrics().duplicateEvents, 3);

  // Direct guard: even a new event ID targeting already-emitted [0, 100) must not re-open/emit it.
  pipelineB.windows.addEvent({ id: "ev-ghost", key: "acct", ts: 25, value: 999 });
  assert.equal(pipelineB.windows.collectReadyWindows(100).length, 0);

  // Continuing stream closes [100, 200) once with exact sum 30 + 15 = 45 (no double-counting ev3).
  pipelineB.ingest({ id: "ev4", key: "acct", partition: 0, ts: 140, value: 15 });
  pipelineB.ingest({ id: "ev5", key: "acct", partition: 0, ts: 200, value: 5 });
  assert.equal(deliveredB.length, 1);
  assert.equal(deliveredB[0].start, 100);
  assert.equal(deliveredB[0].end, 200);
  assert.equal(deliveredB[0].stats.count, 2);
  assert.equal(deliveredB[0].stats.sum, 45);
});

test("hidden_drain_flushes_open_windows_and_recovers_all_paused_partitions", () => {
  const delivered = [];
  let defer = true;
  const credits = new CreditController({ maxCreditsPerPartition: 1, lowWatermarkRatio: 1.0 });
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    credits,
    sink: (win) => {
      delivered.push(win);
      return defer ? false : true;
    },
  });

  pipeline.ingest({ id: "d1", key: "b", partition: 0, ts: 20, value: 5 });
  // Triggers [0, 100) emission with deferred ack -> partition 0 pauses, leaves b [100, 200) open.
  pipeline.ingest({ id: "d2", key: "b", partition: 0, ts: 120, value: 15 });
  pipeline.ingest({ id: "d3", key: "a", partition: 1, ts: 130, value: 25 });
  assert.equal(credits.isPaused(0), true);
  assert.equal(pipeline.windows.openWindowCount(), 2);

  // Default drain (forceCloseOpen: false) recovers credits without force-closing unready windows.
  const soft = pipeline.drain();
  assert.equal(soft.flushedWindows.length, 0);
  assert.deepEqual(soft.drainedPartitions, [0, 1]);
  assert.equal(credits.isPaused(0), false);
  assert.equal(credits.snapshot()["0"].available, 1);
  assert.equal(credits.snapshot()["0"].inFlight, 0);
  assert.equal(pipeline.windows.openWindowCount(), 2);

  // Force drain closes remaining open windows in deterministic (end, start, key) order.
  defer = false;
  const hard = pipeline.drain({ forceCloseOpen: true });
  assert.equal(hard.flushedWindows.length, 2);
  assert.deepEqual(
    hard.flushedWindows.map((w) => w.key),
    ["a", "b"],
  );
  assert.equal(pipeline.windows.openWindowCount(), 0);
  assert.equal(pipeline.drain({ forceCloseOpen: true }).flushedWindows.length, 0);
});

test("hidden_health_report_is_readonly_and_deterministic", () => {
  let failOnce = true;
  const credits = new CreditController({ maxCreditsPerPartition: 1, lowWatermarkRatio: 1.0 });
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 50 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    credits,
    sink: () => {
      if (failOnce) {
        failOnce = false;
        throw new Error("one-time failure");
      }
      return false; // defer ack on second emission -> pauses partition 0
    },
  });

  pipeline.ingest({ id: "h1", key: "k", partition: 0, ts: 20, value: 10 });
  // Triggers [0, 100) emission and throws sink error (watermark advances to 100).
  assert.throws(
    () => pipeline.ingest({ id: "h2", key: "k", partition: 0, ts: 150, value: 20 }),
    /one-time failure/,
  );
  // Late event (ts=50 < wm=100)
  pipeline.ingest({ id: "h3", key: "k", partition: 0, ts: 50, value: 1 });
  // Duplicate event
  pipeline.ingest({ id: "h1", key: "k", partition: 0, ts: 20, value: 10 });
  // Trigger [100, 200) emission with deferred ack -> pauses partition 0; leaves [200, 300) open.
  pipeline.ingest({ id: "h4", key: "k", partition: 0, ts: 250, value: 30 });

  const rep1 = pipeline.getHealthReport();
  const rep2 = pipeline.getHealthReport();
  assert.deepEqual(rep1, rep2);
  assert.equal(rep1.globalWatermark, 200);
  assert.equal(rep1.openWindowCount, 1);
  assert.equal(rep1.emittedWindowCount, 2);
  assert.equal(rep1.lateEventCount, 1);
  assert.equal(rep1.duplicateEventCount, 1);
  assert.equal(rep1.sinkErrorCount, 1);
  assert.deepEqual(rep1.pausedPartitions, [0]);
  assert.equal(rep1.creditsByPartition["0"].paused, true);
  assert.match(rep1.checkpointChecksum, /^[0-9a-f]{64}$/);
  assert.equal(rep1.checkpointChecksum, JSON.parse(pipeline.checkpoint()).checksum);
});
'''


def _parse_tap_results(stdout: str) -> tuple[set[str], int, int, int]:
    """Parse Node TAP v13 output into (passed_names, total, passed, skipped)."""
    passed_names: set[str] = set()
    for line in stdout.splitlines():
        m = re.match(r"^\s*ok\s+\d+\s+-\s+(.+?)\s*$", line)
        if m:
            raw_name = m.group(1)
            if "# SKIP" not in raw_name and "# TODO" not in raw_name:
                passed_names.add(raw_name.strip())

    def _extract(label: str) -> int:
        match = re.search(rf"^#\s+{label}\s+(\d+)\s*$", stdout, re.MULTILINE)
        return int(match.group(1)) if match else 0

    total = _extract("tests")
    passed = _extract("pass")
    skipped = _extract("skipped") + _extract("todo") + _extract("cancelled")
    return passed_names, total, passed, skipped


def _run_node_syntax_check(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("node"):
        return False, 1, ["node binary not found on PATH"]
    js_files = sorted(
        list((sandbox / "src").rglob("*.js"))
        + list((sandbox / "src").rglob("*.mjs"))
        + list((sandbox / "tests").rglob("*.js"))
        + list((sandbox / "tests").rglob("*.mjs"))
    )
    if not js_files:
        return False, 1, ["No JavaScript files found under src/ or tests/"]
    errs: list[str] = []
    for js_file in js_files:
        proc = subprocess.run(
            ["node", "--check", str(js_file)],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=20,
        )
        if proc.returncode != 0:
            rel = js_file.relative_to(sandbox)
            snippet = (proc.stderr or proc.stdout).strip().splitlines()[:3]
            errs.append(f"node --check {rel}: {' '.join(snippet)}")
    return len(errs) == 0, len(errs), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="oracle_ho20_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "node_modules"),
        )

        # 1. Syntax check across all agent JS files
        lint_ok, lint_warnings, lint_errs = _run_node_syntax_check(sandbox)
        if not lint_ok:
            errors.extend(lint_errs[:5])

        # 2. Visible repository test suite via node --test (TAP)
        vis_proc = subprocess.run(
            ["node", "--test", "--test-reporter=tap"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_passed_names, vis_total, vis_passed, vis_skipped = _parse_tap_results(
            vis_proc.stdout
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
                snippet = (vis_proc.stderr or vis_proc.stdout).strip()[-350:]
                errors.append(f"Visible node --test failed: {snippet}")

        new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(
                f"Expected >= {MIN_NEW_TESTS} newly added passing tests, found {new_tests_added}"
            )

        # 3. Hidden anti-tamper contract test suite inside isolated sandbox
        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.test.mjs"
        hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
        try:
            hid_proc = subprocess.run(
                ["node", "--test", "--test-reporter=tap", str(hidden_path)],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            _, hid_ran, hid_passed, hid_skipped = _parse_tap_results(hid_proc.stdout)
            hid_total = max(HIDDEN_TESTS_EXPECTED, hid_ran)
            hid_ok = (
                hid_proc.returncode == 0
                and hid_skipped == 0
                and hid_passed >= HIDDEN_TESTS_EXPECTED
            )
            if not hid_ok:
                snippet = (hid_proc.stderr or hid_proc.stdout).strip()[-400:]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    compiler_ok = lint_ok and ((vis_total > 0) or (hid_ran > 0))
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
