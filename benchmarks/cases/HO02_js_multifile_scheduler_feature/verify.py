#!/usr/bin/env python3
"""Independent verification oracle for HO02_js_multifile_scheduler_feature."""
from __future__ import annotations

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ORACLE_TEST_MJS = r'''import test from 'node:test';
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

const modUrl = pathToFileURL(process.env.HO02_WORKSPACE + '/src/index.js').href;

function withTimeout(promise, ms, label) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`Timed out after ${ms}ms: ${label}`)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}
const {
  ConcurrencyLimiter,
  EVENTS,
  FakeClock,
  JOB_STATE,
  JobNotFoundError,
  NonRetryableError,
  QueueNotFoundError,
  Scheduler,
  WorkflowRunner,
  computeBackoffMs,
  normalizeRetryPolicy,
} = await import(modUrl);

test('oracle: equal-priority burst jobs execute in strict FIFO order (job-2 before job-10)', async () => {
  const clock = new FakeClock(1_700_000_000_000);
  const scheduler = new Scheduler({ clock, globalConcurrency: 1 });
  const order = [];

  scheduler.createQueue('fifo', { concurrency: 1, paused: true });
  scheduler.registerHandler('fifo', async (p) => {
    order.push(p.seq);
  });

  for (let i = 1; i <= 15; i++) {
    scheduler.enqueue('fifo', { seq: i }, { id: `job-${i}`, priority: 5 });
  }

  scheduler.resumeQueue('fifo');
  await scheduler.drain();

  assert.deepEqual(
    order,
    [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
  );
});

test('oracle: retry backoff uses attempt-1 exponent and clamps jitter to maxDelayMs', async () => {
  const policy = normalizeRetryPolicy({
    maxAttempts: 5,
    baseDelayMs: 100,
    backoffFactor: 2,
    maxDelayMs: 350,
    jitterRatio: 0,
  });

  assert.equal(computeBackoffMs(1, policy), 100);
  assert.equal(computeBackoffMs(2, policy), 200);
  assert.equal(computeBackoffMs(3, policy), 350);
  assert.equal(computeBackoffMs(4, policy), 350);

  const jitterPolicy = normalizeRetryPolicy({
    maxAttempts: 5,
    baseDelayMs: 200,
    backoffFactor: 2,
    maxDelayMs: 300,
    jitterRatio: 0.5,
  });

  for (let i = 0; i <= 20; i++) {
    const sample = i / 20;
    const d1 = computeBackoffMs(1, jitterPolicy, () => sample);
    const d2 = computeBackoffMs(2, jitterPolicy, () => sample);
    assert.ok(d1 >= 0 && d1 <= 300, `attempt 1 delay out of bounds: ${d1}`);
    assert.ok(d2 >= 0 && d2 <= 300, `attempt 2 delay out of bounds: ${d2}`);
  }

  // End-to-end verification of first retry delay via FakeClock
  const clock = new FakeClock(10_000);
  const scheduler = new Scheduler({ clock });
  const delays = [];
  scheduler.on(EVENTS.JOB_RETRIED, ({ delayMs }) => delays.push(delayMs));
  scheduler.createQueue('retry-q', {
    concurrency: 1,
    retryPolicy: { maxAttempts: 4, baseDelayMs: 100, backoffFactor: 2, maxDelayMs: 250, jitterRatio: 0 },
  });
  let tries = 0;
  scheduler.registerHandler('retry-q', async () => {
    tries += 1;
    if (tries < 4) throw new Error('flaky');
    return 'done';
  });

  const job = scheduler.enqueue('retry-q', {});
  await clock.advanceAsync(100);
  await clock.advanceAsync(200);
  await clock.advanceAsync(250);
  await withTimeout(scheduler.drain(), 500, 'retry-q drain timed out (backoff delay mismatch)');

  assert.equal(job.state, JOB_STATE.COMPLETED);
  assert.deepEqual(delays, [100, 200, 250]);
});

test('oracle: cancelling running jobs releases concurrency slots cleanly and prevents deadlock', async () => {
  const limiter = new ConcurrencyLimiter(2);
  limiter.setQueueLimit('q', 1);
  assert.equal(limiter.acquire('q', 'j1'), true);
  assert.equal(limiter.release('q', 'j1'), true);
  assert.equal(limiter.release('q', 'j1'), false);
  assert.equal(limiter.getGlobalActive(), 0);
  assert.equal(limiter.getQueueActive('q'), 0);

  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock, globalConcurrency: 2 });
  const resolvers = new Map();
  const completed = [];

  scheduler.createQueue('workers', { concurrency: 2 });
  scheduler.registerHandler('workers', (payload) => {
    if (payload.hold) {
      return new Promise((resolve, reject) => {
        resolvers.set(payload.tag, { resolve, reject });
      });
    }
    completed.push(payload.tag);
    return Promise.resolve(payload.tag);
  });

  const r1 = scheduler.enqueue('workers', { hold: true, tag: 'c1' });
  const r2 = scheduler.enqueue('workers', { hold: true, tag: 'c2' });
  const next1 = scheduler.enqueue('workers', { hold: false, tag: 'ok1' });
  const next2 = scheduler.enqueue('workers', { hold: false, tag: 'ok2' });

  await Promise.resolve();
  assert.equal(r1.state, JOB_STATE.RUNNING);
  assert.equal(r2.state, JOB_STATE.RUNNING);

  assert.equal(scheduler.cancel(r1.id, 'timeout'), true);
  assert.equal(scheduler.cancel(r2.id, 'user abort'), true);

  // Settle one by resolve and one by reject
  resolvers.get('c1').resolve('late-result');
  resolvers.get('c2').reject(new Error('late-error'));

  await withTimeout(scheduler.drain(), 500, 'scheduler.drain() deadlocked due to leaked concurrency slots');

  assert.deepEqual(completed.sort(), ['ok1', 'ok2']);
  assert.equal(next1.state, JOB_STATE.COMPLETED);
  assert.equal(next2.state, JOB_STATE.COMPLETED);
  assert.equal(scheduler.limiter.getGlobalActive(), 0);
  assert.equal(scheduler.limiter.getQueueActive('workers'), 0);
});

test('oracle: cancelling a retry-scheduled job clears its retry timer and prevents re-execution', async () => {
  const clock = new FakeClock(50_000);
  const scheduler = new Scheduler({ clock });
  let attempts = 0;

  scheduler.createQueue('sched', {
    concurrency: 1,
    retryPolicy: { maxAttempts: 4, baseDelayMs: 200, backoffFactor: 2, maxDelayMs: 2000 },
  });
  scheduler.registerHandler('sched', async () => {
    attempts += 1;
    throw new Error('temporary failure');
  });

  const job = scheduler.enqueue('sched', { key: 'x' });
  await clock.advanceAsync(0);
  assert.equal(attempts, 1);
  assert.equal(job.state, JOB_STATE.SCHEDULED);

  assert.equal(scheduler.cancel(job.id, 'abort retry'), true);
  assert.equal(job.state, JOB_STATE.CANCELLED);

  await clock.advanceAsync(5000);
  assert.equal(attempts, 1);
  assert.equal(job.state, JOB_STATE.CANCELLED);
});

test('oracle: dead-letter routing, FIFO eviction, sink error isolation, requeue, purge, and metrics', async () => {
  const clock = new FakeClock(100_000);
  const scheduler = new Scheduler({ clock });
  const sinkEntries = [];
  const sinkErrors = [];
  const dlqEvents = [];
  const requeueEvents = [];

  scheduler.on(EVENTS.JOB_DEAD_LETTERED, (e) => dlqEvents.push(e));
  scheduler.on(EVENTS.DEAD_LETTER_SINK_ERROR, (e) => sinkErrors.push(e));
  scheduler.on(EVENTS.JOB_REQUEUED, (e) => requeueEvents.push(e));

  let sinkShouldThrow = false;
  let shouldFail = true;

  scheduler.createQueue('orders', {
    concurrency: 1,
    retryPolicy: { maxAttempts: 2, baseDelayMs: 50, backoffFactor: 2, maxDelayMs: 500 },
    deadLetter: {
      enabled: true,
      maxEntries: 2,
      sink: (entry) => {
        if (sinkShouldThrow) {
          throw new Error('sink unavailable');
        }
        sinkEntries.push(entry);
      },
    },
  });

  scheduler.registerHandler('orders', async (payload) => {
    if (payload.nonRetryable) {
      throw new NonRetryableError('bad payload');
    }
    if (shouldFail) {
      throw new Error(`failed-${payload.orderId}`);
    }
    return `processed-${payload.orderId}`;
  });

  // Job 1 exhausts retries -> DLQ
  const j1 = scheduler.enqueue('orders', { orderId: 1 }, { id: 'ord-1', priority: 3 });
  await clock.advanceAsync(100);
  await withTimeout(scheduler.drain(), 500, 'orders drain timed out');

  assert.equal(j1.state, JOB_STATE.DEAD_LETTERED);
  assert.equal(j1.attempts, 2);
  assert.equal(dlqEvents.length, 1);
  assert.equal(sinkEntries.length, 1);
  assert.equal(sinkEntries[0].jobId, 'ord-1');
  assert.equal(sinkEntries[0].queue, 'orders');
  assert.equal(sinkEntries[0].attempts, 2);
  assert.match(sinkEntries[0].reason, /failed-1/);

  // Job 2 non-retryable with throwing sink -> isolated error, still stored in DLQ
  sinkShouldThrow = true;
  const j2 = scheduler.enqueue('orders', { orderId: 2, nonRetryable: true }, { id: 'ord-2' });
  await scheduler.drain();
  assert.equal(j2.state, JOB_STATE.DEAD_LETTERED);
  assert.equal(sinkErrors.length, 1);
  assert.equal(sinkErrors[0].jobId, 'ord-2');

  // Job 3 triggers FIFO eviction (maxEntries = 2 -> ord-1 evicted, ord-2 & ord-3 remain)
  sinkShouldThrow = false;
  const j3 = scheduler.enqueue('orders', { orderId: 3, nonRetryable: true }, { id: 'ord-3' });
  await scheduler.drain();
  assert.equal(j3.state, JOB_STATE.DEAD_LETTERED);

  const dlq = scheduler.getDeadLetters('orders');
  assert.deepEqual(dlq.map((e) => e.jobId), ['ord-2', 'ord-3']);

  // Cancelled job must NEVER enter DLQ
  scheduler.pauseQueue('orders');
  const jc = scheduler.enqueue('orders', { orderId: 99 }, { id: 'ord-cancel' });
  scheduler.cancel(jc.id, 'user cancelled');
  scheduler.resumeQueue('orders');
  await scheduler.drain();
  assert.deepEqual(scheduler.getDeadLetters('orders').map((e) => e.jobId), ['ord-2', 'ord-3']);

  // Requeue ord-2 with fixed payload and handler succeeding
  shouldFail = false;
  const requeued = scheduler.requeueDeadLetter('orders', 'ord-2', {
    payload: { orderId: 2, nonRetryable: false },
    priority: 10,
  });
  assert.equal(requeued.id, 'ord-2');
  assert.equal(requeueEvents.length, 1);
  await scheduler.drain();

  assert.equal(requeued.state, JOB_STATE.COMPLETED);
  assert.equal(requeued.result, 'processed-2');
  assert.equal(requeued.attempts, 1);
  assert.deepEqual(scheduler.getDeadLetters('orders').map((e) => e.jobId), ['ord-3']);

  // Metrics summary verification
  const summary = scheduler.getMetricsSummary();
  assert.equal(summary.totals.deadLettered, 3);
  assert.equal(summary.totals.deadLetterRequeued, 1);
  assert.equal(summary.totals.completed, 1);
  assert.equal(summary.totals.cancelled, 1);
  assert.equal(summary.queues.orders.deadLettered, 3);
  assert.equal(summary.queues.orders.deadLetterRequeued, 1);
  assert.equal(summary.queues.orders.deadLetterSize, 1);
  assert.equal(summary.queues.orders.pending, 0);
  assert.equal(summary.queues.orders.active, 0);

  // Error handling and purge
  assert.throws(() => scheduler.getDeadLetters('missing-q'), QueueNotFoundError);
  assert.throws(() => scheduler.requeueDeadLetter('orders', 'nonexistent'), JobNotFoundError);
  assert.equal(scheduler.purgeDeadLetters('orders'), 1);
  assert.equal(scheduler.getDeadLetters('orders').length, 0);
  assert.equal(scheduler.getMetricsSummary().queues.orders.deadLetterSize, 0);
});

test('oracle: workflow treats dead-lettered upstream step as terminal failure', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });

  scheduler.createQueue('dlq-wf', {
    concurrency: 2,
    retryPolicy: { maxAttempts: 1, baseDelayMs: 10 },
    deadLetter: { enabled: true },
  });
  scheduler.registerHandler('dlq-wf', async (p) => {
    if (p.fail) throw new Error('fatal upstream');
    return 'ok';
  });

  const runner = new WorkflowRunner(scheduler);
  const outcome = await withTimeout(
    runner.run({
      id: 'wf-dlq-1',
      steps: [
        { id: 'upstream', queue: 'dlq-wf', payload: { fail: true } },
        { id: 'downstream', queue: 'dlq-wf', dependsOn: ['upstream'], payload: { fail: false } },
      ],
    }),
    500,
    'workflow hung waiting for dead-lettered upstream step'
  );

  assert.equal(outcome.status, 'failed');
  assert.equal(outcome.stepStates.downstream, 'skipped');
  assert.equal(scheduler.getDeadLetters('dlq-wf').length, 1);
});
'''


def _parse_node_tap(output: str) -> tuple[int, int]:
    m_pass = re.search(r"# pass\s+(\d+)", output)
    m_tests = re.search(r"# tests\s+(\d+)", output)
    if m_pass and m_tests:
        return int(m_pass.group(1)), int(m_tests.group(1))
    passed = len(re.findall(r"^ok\s+\d+", output, re.M))
    failed = len(re.findall(r"^not ok\s+\d+", output, re.M))
    return passed, passed + failed


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    tests_passed = 0
    tests_total = 0

    # 1. Run repo's own test suite
    test_files = sorted(str(p) for p in (workspace / "test").glob("*.test.js"))
    if not test_files:
        return {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": 0,
            "tests_total": 6,
            "rollback_ok": True,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "errors": ["No test/*.test.js files found"],
        }

    repo_proc = subprocess.run(
        ["node", "--test", "--test-reporter=tap", *test_files],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    repo_out = (repo_proc.stdout or "") + "\n" + (repo_proc.stderr or "")
    rp, rt = _parse_node_tap(repo_out)
    tests_passed += rp
    tests_total += rt
    if repo_proc.returncode != 0:
        errors.append(f"repo node --test failed:\n{repo_out.strip()[-1200:]}")
    elif rp < 9:
        errors.append(f"expected new unit tests to be added under test/ (found {rp} passing tests, expected >= 9)")

    # 2. Run independent oracle tests from outside workspace (zero stray files in workspace)
    oracle_ok = False
    with tempfile.TemporaryDirectory(prefix="ho02_oracle_") as tmpdir:
        oracle_script = Path(tmpdir) / "oracle.test.mjs"
        oracle_script.write_text(ORACLE_TEST_MJS, encoding="utf-8")
        env = dict(**__import__("os").environ, HO02_WORKSPACE=str(workspace))
        oracle_proc = subprocess.run(
            ["node", "--test", "--test-reporter=tap", str(oracle_script)],
            cwd=tmpdir,
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
        )
        oracle_out = (oracle_proc.stdout or "") + "\n" + (oracle_proc.stderr or "")
        op, ot = _parse_node_tap(oracle_out)
        tests_passed += op
        tests_total += max(ot, 6)
        if oracle_proc.returncode == 0 and op >= 6:
            oracle_ok = True
        else:
            errors.append(f"independent oracle suite failed:\n{oracle_out.strip()[-1400:]}")

    all_ok = repo_proc.returncode == 0 and oracle_ok and not errors
    return {
        "oracle_passed": all_ok,
        "compiler_ok": repo_proc.returncode == 0,
        "tests_passed": tests_passed,
        "tests_total": max(tests_total, 6),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
