#!/usr/bin/env python3
"""Materialize the chronoflow multi-file Node.js scheduler repository for HO02."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


FILES: dict[str, str] = {
    ".gitignore": """node_modules/
*.log
""",
    "package.json": """{
  "name": "chronoflow",
  "version": "1.0.0",
  "type": "module",
  "description": "In-process multi-queue job scheduler and DAG workflow engine",
  "main": "src/index.js",
  "scripts": {
    "test": "node --test test/*.test.js"
  }
}
""",
    "src/constants.js": """export const JOB_STATE = Object.freeze({
  PENDING: 'pending',
  SCHEDULED: 'scheduled',
  RUNNING: 'running',
  COMPLETED: 'completed',
  FAILED: 'failed',
  CANCELLED: 'cancelled',
  DEAD_LETTERED: 'dead_lettered',
});

export const TERMINAL_STATES = new Set([
  JOB_STATE.COMPLETED,
  JOB_STATE.FAILED,
  JOB_STATE.CANCELLED,
  JOB_STATE.DEAD_LETTERED,
]);

export const EVENTS = Object.freeze({
  JOB_ENQUEUED: 'job:enqueued',
  JOB_STARTED: 'job:started',
  JOB_COMPLETED: 'job:completed',
  JOB_RETRIED: 'job:retried',
  JOB_FAILED: 'job:failed',
  JOB_CANCELLED: 'job:cancelled',
  JOB_DEAD_LETTERED: 'job:dead_lettered',
  JOB_REQUEUED: 'job:requeued',
  DEAD_LETTER_SINK_ERROR: 'dead_letter:sink_error',
  QUEUE_PAUSED: 'queue:paused',
  QUEUE_RESUMED: 'queue:resumed',
});

export const DEFAULT_PRIORITY = 0;
export const MIN_PRIORITY = -1000;
export const MAX_PRIORITY = 1000;

export const DEFAULT_QUEUE_CONCURRENCY = 4;
export const DEFAULT_GLOBAL_CONCURRENCY = 16;

export const DEFAULT_RETRY_POLICY = Object.freeze({
  maxAttempts: 3,
  baseDelayMs: 100,
  maxDelayMs: 10_000,
  backoffFactor: 2,
  jitterRatio: 0,
});
""",
    "src/errors.js": """export class SchedulerError extends Error {
  constructor(message, code = 'SCHEDULER_ERROR', details = {}) {
    super(message);
    this.name = this.constructor.name;
    this.code = code;
    this.details = details;
  }
}

export class QueueNotFoundError extends SchedulerError {
  constructor(queueName) {
    super(`Queue "${queueName}" does not exist`, 'QUEUE_NOT_FOUND', { queueName });
  }
}

export class DuplicateQueueError extends SchedulerError {
  constructor(queueName) {
    super(`Queue "${queueName}" already exists`, 'DUPLICATE_QUEUE', { queueName });
  }
}

export class JobNotFoundError extends SchedulerError {
  constructor(jobId) {
    super(`Job "${jobId}" was not found`, 'JOB_NOT_FOUND', { jobId });
  }
}

export class DuplicateJobError extends SchedulerError {
  constructor(jobId) {
    super(`Job "${jobId}" already exists`, 'DUPLICATE_JOB', { jobId });
  }
}

export class ValidationError extends SchedulerError {
  constructor(message, details = {}) {
    super(message, 'VALIDATION_ERROR', details);
  }
}

export class CancellationError extends SchedulerError {
  constructor(jobId, reason = 'cancelled') {
    super(`Job "${jobId}" cancelled: ${reason}`, 'JOB_CANCELLED', { jobId, reason });
    this.retryable = false;
  }
}

export class NonRetryableError extends SchedulerError {
  constructor(message, details = {}) {
    super(message, 'NON_RETRYABLE', details);
    this.retryable = false;
  }
}
""",
    "src/clock.js": """export class SystemClock {
  now() {
    return Date.now();
  }

  setTimer(fn, delayMs) {
    return setTimeout(fn, Math.max(0, delayMs));
  }

  clearTimer(handle) {
    clearTimeout(handle);
  }
}

/**
 * Deterministic virtual clock for unit tests and simulation.
 */
export class FakeClock {
  constructor(initialMs = 1_700_000_000_000) {
    this._now = initialMs;
    this._nextId = 1;
    this._timers = new Map();
  }

  now() {
    return this._now;
  }

  setTimer(fn, delayMs) {
    const id = this._nextId++;
    const fireAt = this._now + Math.max(0, Number(delayMs) || 0);
    this._timers.set(id, { id, fn, fireAt });
    return id;
  }

  clearTimer(handle) {
    this._timers.delete(handle);
  }

  pendingTimerCount() {
    return this._timers.size;
  }

  /**
   * Synchronously advances virtual time by deltaMs, firing due timers in order.
   */
  advance(deltaMs) {
    const target = this._now + Math.max(0, deltaMs);
    while (true) {
      const next = this._nextDueTimer(target);
      if (!next) {
        break;
      }
      this._timers.delete(next.id);
      this._now = next.fireAt;
      next.fn();
    }
    this._now = target;
  }

  /**
   * Asynchronously advances virtual time, flushing microtasks before and after each timer fires.
   */
  async advanceAsync(deltaMs, microtaskTicks = 8) {
    const flush = async () => {
      for (let i = 0; i < microtaskTicks; i++) {
        await Promise.resolve();
      }
    };
    await flush();
    const target = this._now + Math.max(0, deltaMs);
    while (true) {
      const next = this._nextDueTimer(target);
      if (!next) {
        break;
      }
      this._timers.delete(next.id);
      this._now = next.fireAt;
      next.fn();
      await flush();
    }
    this._now = target;
    await flush();
  }

  _nextDueTimer(target) {
    let best = null;
    for (const timer of this._timers.values()) {
      if (timer.fireAt <= target) {
        if (!best || timer.fireAt < best.fireAt || (timer.fireAt === best.fireAt && timer.id < best.id)) {
          best = timer;
        }
      }
    }
    return best;
  }
}
""",
    "src/priorityQueue.js": """/**
 * Binary max-heap priority queue for pending scheduler jobs.
 * Higher numeric priority runs first; equal priorities break ties by createdAt then id.
 */
export class PriorityQueue {
  constructor(comparator = defaultJobComparator) {
    this._heap = [];
    this._indexById = new Map();
    this._compare = comparator;
  }

  get size() {
    return this._heap.length;
  }

  isEmpty() {
    return this._heap.length === 0;
  }

  peek() {
    return this._heap.length > 0 ? this._heap[0] : null;
  }

  has(jobId) {
    return this._indexById.has(jobId);
  }

  push(item) {
    if (this._indexById.has(item.id)) {
      this.removeById(item.id);
    }
    const idx = this._heap.length;
    this._heap.push(item);
    this._indexById.set(item.id, idx);
    this._siftUp(idx);
  }

  pop() {
    if (this._heap.length === 0) {
      return null;
    }
    const top = this._heap[0];
    this._indexById.delete(top.id);
    const last = this._heap.pop();
    if (this._heap.length > 0) {
      this._heap[0] = last;
      this._indexById.set(last.id, 0);
      this._siftDown(0);
    }
    return top;
  }

  removeById(jobId) {
    const idx = this._indexById.get(jobId);
    if (idx === undefined) {
      return null;
    }
    const removed = this._heap[idx];
    this._indexById.delete(jobId);
    const last = this._heap.pop();
    if (idx < this._heap.length) {
      this._heap[idx] = last;
      this._indexById.set(last.id, idx);
      this._siftUp(idx);
      this._siftDown(this._indexById.get(last.id));
    }
    return removed;
  }

  clear() {
    this._heap.length = 0;
    this._indexById.clear();
  }

  toArray() {
    return [...this._heap].sort(this._compare);
  }

  _siftUp(idx) {
    let cur = idx;
    while (cur > 0) {
      const parent = (cur - 1) >> 1;
      if (this._compare(this._heap[cur], this._heap[parent]) < 0) {
        this._swap(cur, parent);
        cur = parent;
      } else {
        break;
      }
    }
  }

  _siftDown(idx) {
    let cur = idx;
    const len = this._heap.length;
    while (true) {
      const left = cur * 2 + 1;
      const right = left + 1;
      let best = cur;
      if (left < len && this._compare(this._heap[left], this._heap[best]) < 0) {
        best = left;
      }
      if (right < len && this._compare(this._heap[right], this._heap[best]) < 0) {
        best = right;
      }
      if (best !== cur) {
        this._swap(cur, best);
        cur = best;
      } else {
        break;
      }
    }
  }

  _swap(i, j) {
    const tmp = this._heap[i];
    this._heap[i] = this._heap[j];
    this._heap[j] = tmp;
    this._indexById.set(this._heap[i].id, i);
    this._indexById.set(this._heap[j].id, j);
  }
}

export function defaultJobComparator(a, b) {
  if (a.priority !== b.priority) {
    return b.priority - a.priority;
  }
  if (a.createdAt !== b.createdAt) {
    return a.createdAt - b.createdAt;
  }
  return String(a.id).localeCompare(String(b.id));
}
""",
    "src/retryPolicy.js": """import { DEFAULT_RETRY_POLICY } from './constants.js';
import { ValidationError } from './errors.js';

/**
 * Validates and merges a partial retry policy with defaults.
 */
export function normalizeRetryPolicy(policy = {}) {
  const merged = {
    maxAttempts: policy.maxAttempts ?? DEFAULT_RETRY_POLICY.maxAttempts,
    baseDelayMs: policy.baseDelayMs ?? DEFAULT_RETRY_POLICY.baseDelayMs,
    maxDelayMs: policy.maxDelayMs ?? DEFAULT_RETRY_POLICY.maxDelayMs,
    backoffFactor: policy.backoffFactor ?? DEFAULT_RETRY_POLICY.backoffFactor,
    jitterRatio: policy.jitterRatio ?? DEFAULT_RETRY_POLICY.jitterRatio,
    retryOn: typeof policy.retryOn === 'function' ? policy.retryOn : null,
  };

  if (!Number.isInteger(merged.maxAttempts) || merged.maxAttempts < 1) {
    throw new ValidationError('retryPolicy.maxAttempts must be a positive integer');
  }
  if (typeof merged.baseDelayMs !== 'number' || merged.baseDelayMs < 0) {
    throw new ValidationError('retryPolicy.baseDelayMs must be >= 0');
  }
  if (typeof merged.maxDelayMs !== 'number' || merged.maxDelayMs < 0) {
    throw new ValidationError('retryPolicy.maxDelayMs must be >= 0');
  }
  if (typeof merged.backoffFactor !== 'number' || merged.backoffFactor < 1) {
    throw new ValidationError('retryPolicy.backoffFactor must be >= 1');
  }
  if (typeof merged.jitterRatio !== 'number' || merged.jitterRatio < 0 || merged.jitterRatio > 1) {
    throw new ValidationError('retryPolicy.jitterRatio must be in [0, 1]');
  }

  return merged;
}

/**
 * Determines whether a failed job should be scheduled for another retry attempt.
 */
export function shouldRetry(job, err, policy) {
  if (err && err.retryable === false) {
    return false;
  }
  if (job.attempts >= job.maxAttempts) {
    return false;
  }
  if (policy.retryOn) {
    try {
      return Boolean(policy.retryOn(err, job));
    } catch {
      return false;
    }
  }
  return true;
}

/**
 * Computes exponential backoff delay in milliseconds for a failed attempt count.
 */
export function computeBackoffMs(attempt, policy, rng = Math.random) {
  const exp = Math.max(0, attempt);
  const raw = policy.baseDelayMs * Math.pow(policy.backoffFactor, exp);
  const capped = Math.min(policy.maxDelayMs, raw);
  if (policy.jitterRatio > 0) {
    const sample = typeof rng === 'function' ? rng() : Math.random();
    const jitter = (sample * 2 - 1) * policy.jitterRatio * capped;
    return Math.max(0, Math.round(capped + jitter));
  }
  return Math.max(0, Math.round(capped));
}
""",
    "src/concurrency.js": """import { DEFAULT_GLOBAL_CONCURRENCY } from './constants.js';
import { ValidationError } from './errors.js';

/**
 * Enforces global and per-queue active job concurrency limits.
 */
export class ConcurrencyLimiter {
  constructor(globalMax = DEFAULT_GLOBAL_CONCURRENCY) {
    if (!Number.isInteger(globalMax) || globalMax < 1) {
      throw new ValidationError('globalMax concurrency must be a positive integer');
    }
    this._globalMax = globalMax;
    this._globalActive = 0;
    this._queueLimits = new Map();
    this._queueActive = new Map();
  }

  get globalMax() {
    return this._globalMax;
  }

  setQueueLimit(queueName, limit) {
    if (!Number.isInteger(limit) || limit < 1) {
      throw new ValidationError(`Queue "${queueName}" concurrency must be a positive integer`);
    }
    this._queueLimits.set(queueName, limit);
    if (!this._queueActive.has(queueName)) {
      this._queueActive.set(queueName, 0);
    }
  }

  getQueueLimit(queueName) {
    return this._queueLimits.get(queueName) ?? this._globalMax;
  }

  getGlobalActive() {
    return this._globalActive;
  }

  getQueueActive(queueName) {
    return this._queueActive.get(queueName) ?? 0;
  }

  canAcquire(queueName) {
    if (this._globalActive >= this._globalMax) {
      return false;
    }
    const qLimit = this.getQueueLimit(queueName);
    const qActive = this.getQueueActive(queueName);
    return qActive < qLimit;
  }

  acquire(queueName, jobId) {
    if (!this.canAcquire(queueName)) {
      return false;
    }
    this._globalActive += 1;
    this._queueActive.set(queueName, this.getQueueActive(queueName) + 1);
    return true;
  }

  release(queueName, jobId) {
    this._globalActive -= 1;
    const prev = this.getQueueActive(queueName);
    this._queueActive.set(queueName, prev - 1);
    return true;
  }

  snapshot() {
    const queues = {};
    for (const [name, limit] of this._queueLimits.entries()) {
      queues[name] = {
        active: this.getQueueActive(name),
        limit,
      };
    }
    return {
      globalActive: this._globalActive,
      globalMax: this._globalMax,
      queues,
    };
  }
}
""",
    "src/eventBus.js": """/**
 * Lightweight synchronous event bus with listener error isolation.
 */
export class EventBus {
  constructor() {
    this._listeners = new Map();
    this._wildcard = new Set();
  }

  on(eventName, listener) {
    if (eventName === '*') {
      this._wildcard.add(listener);
      return () => this._wildcard.delete(listener);
    }
    let set = this._listeners.get(eventName);
    if (!set) {
      set = new Set();
      this._listeners.set(eventName, set);
    }
    set.add(listener);
    return () => this.off(eventName, listener);
  }

  once(eventName, listener) {
    const off = this.on(eventName, (payload, name) => {
      off();
      listener(payload, name);
    });
    return off;
  }

  off(eventName, listener) {
    if (eventName === '*') {
      this._wildcard.delete(listener);
      return;
    }
    const set = this._listeners.get(eventName);
    if (set) {
      set.delete(listener);
      if (set.size === 0) {
        this._listeners.delete(eventName);
      }
    }
  }

  emit(eventName, payload) {
    const set = this._listeners.get(eventName);
    if (set) {
      for (const fn of [...set]) {
        try {
          fn(payload, eventName);
        } catch {
          // Isolate listener errors from scheduler execution
        }
      }
    }
    for (const fn of [...this._wildcard]) {
      try {
        fn(payload, eventName);
      } catch {
        // Isolate wildcard listener errors
      }
    }
  }

  clear() {
    this._listeners.clear();
    this._wildcard.clear();
  }
}
""",
    "src/metrics.js": """function emptyCounters() {
  return {
    enqueued: 0,
    started: 0,
    completed: 0,
    failed: 0,
    retried: 0,
    cancelled: 0,
  };
}

/**
 * Collects per-queue and global execution counters and runtime latency statistics.
 */
export class MetricsCollector {
  constructor() {
    this._totals = emptyCounters();
    this._queues = new Map();
    this._durationsMs = new Map();
  }

  ensureQueue(queueName) {
    if (!this._queues.has(queueName)) {
      this._queues.set(queueName, emptyCounters());
      this._durationsMs.set(queueName, { count: 0, sumMs: 0, maxMs: 0 });
    }
    return this._queues.get(queueName);
  }

  record(queueName, metric) {
    const q = this.ensureQueue(queueName);
    if (metric in q) {
      q[metric] += 1;
      this._totals[metric] += 1;
    }
  }

  recordDuration(queueName, durationMs) {
    this.ensureQueue(queueName);
    const d = this._durationsMs.get(queueName);
    const val = Math.max(0, Number(durationMs) || 0);
    d.count += 1;
    d.sumMs += val;
    if (val > d.maxMs) {
      d.maxMs = val;
    }
  }

  getQueueMetrics(queueName) {
    const q = this._queues.get(queueName);
    return q ? { ...q } : emptyCounters();
  }

  getQueueLatency(queueName) {
    const d = this._durationsMs.get(queueName);
    if (!d || d.count === 0) {
      return { count: 0, avgMs: 0, maxMs: 0 };
    }
    return {
      count: d.count,
      avgMs: Math.round((d.sumMs / d.count) * 100) / 100,
      maxMs: d.maxMs,
    };
  }

  getTotals() {
    return { ...this._totals };
  }

  reset() {
    this._totals = emptyCounters();
    this._queues.clear();
    this._durationsMs.clear();
  }
}
""",
    "src/queue.js": """import { DEFAULT_QUEUE_CONCURRENCY } from './constants.js';
import { ValidationError } from './errors.js';
import { PriorityQueue } from './priorityQueue.js';
import { normalizeRetryPolicy } from './retryPolicy.js';

/**
 * Represents a named job queue with its own concurrency, retry policy, and priority heap.
 */
export class Queue {
  constructor(name, options = {}) {
    if (typeof name !== 'string' || name.trim() === '') {
      throw new ValidationError('Queue name must be a non-empty string');
    }
    this.name = name.trim();
    this.concurrency = options.concurrency ?? DEFAULT_QUEUE_CONCURRENCY;
    if (!Number.isInteger(this.concurrency) || this.concurrency < 1) {
      throw new ValidationError(`Queue "${this.name}" concurrency must be a positive integer`);
    }
    this.retryPolicy = normalizeRetryPolicy(options.retryPolicy);
    this.paused = Boolean(options.paused);
    this.pending = new PriorityQueue();
    this._handler = typeof options.handler === 'function' ? options.handler : null;
  }

  get handler() {
    return this._handler;
  }

  setHandler(fn) {
    if (typeof fn !== 'function') {
      throw new ValidationError(`Handler for queue "${this.name}" must be a function`);
    }
    this._handler = fn;
  }

  enqueueJob(job) {
    this.pending.push(job);
  }

  dequeueJob() {
    if (this.paused) {
      return null;
    }
    return this.pending.pop();
  }

  removeJob(jobId) {
    return this.pending.removeById(jobId);
  }

  peekJob() {
    return this.pending.peek();
  }

  pendingCount() {
    return this.pending.size;
  }

  pause() {
    this.paused = true;
  }

  resume() {
    this.paused = false;
  }

  stats() {
    return {
      name: this.name,
      paused: this.paused,
      concurrency: this.concurrency,
      pending: this.pending.size,
      hasHandler: this._handler !== null,
    };
  }
}
""",
    "src/scheduler.js": """import {
  DEFAULT_GLOBAL_CONCURRENCY,
  DEFAULT_PRIORITY,
  EVENTS,
  JOB_STATE,
  MAX_PRIORITY,
  MIN_PRIORITY,
  TERMINAL_STATES,
} from './constants.js';
import { SystemClock } from './clock.js';
import { ConcurrencyLimiter } from './concurrency.js';
import {
  CancellationError,
  DuplicateJobError,
  DuplicateQueueError,
  JobNotFoundError,
  QueueNotFoundError,
  ValidationError,
} from './errors.js';
import { EventBus } from './eventBus.js';
import { MetricsCollector } from './metrics.js';
import { Queue } from './queue.js';
import { computeBackoffMs, shouldRetry } from './retryPolicy.js';

/**
 * Multi-queue asynchronous job scheduler with priorities, retries, and concurrency limits.
 */
export class Scheduler {
  constructor(options = {}) {
    this.clock = options.clock ?? new SystemClock();
    this.rng = options.rng ?? Math.random;
    this.limiter = new ConcurrencyLimiter(options.globalConcurrency ?? DEFAULT_GLOBAL_CONCURRENCY);
    this.events = new EventBus();
    this.metrics = new MetricsCollector();

    this._queues = new Map();
    this._jobs = new Map();
    this._runningControllers = new Map();
    this._retryTimers = new Map();
    this._jobCounter = 0;
    this._rrCursor = 0;
    this._shuttingDown = false;
    this._drainWaiters = [];
  }

  on(eventName, listener) {
    return this.events.on(eventName, listener);
  }

  once(eventName, listener) {
    return this.events.once(eventName, listener);
  }

  createQueue(name, options = {}) {
    if (this._queues.has(name)) {
      throw new DuplicateQueueError(name);
    }
    const queue = new Queue(name, options);
    this._queues.set(queue.name, queue);
    this.limiter.setQueueLimit(queue.name, queue.concurrency);
    this.metrics.ensureQueue(queue.name);
    return queue;
  }

  getQueue(name) {
    const queue = this._queues.get(name);
    if (!queue) {
      throw new QueueNotFoundError(name);
    }
    return queue;
  }

  registerHandler(queueName, handler) {
    const queue = this.getQueue(queueName);
    queue.setHandler(handler);
    this._pump();
  }

  pauseQueue(queueName) {
    const queue = this.getQueue(queueName);
    if (!queue.paused) {
      queue.pause();
      this.events.emit(EVENTS.QUEUE_PAUSED, { queue: queueName });
    }
  }

  resumeQueue(queueName) {
    const queue = this.getQueue(queueName);
    if (queue.paused) {
      queue.resume();
      this.events.emit(EVENTS.QUEUE_RESUMED, { queue: queueName });
      this._pump();
    }
  }

  enqueue(queueName, payload, options = {}) {
    if (this._shuttingDown) {
      throw new ValidationError('Scheduler is shutting down and cannot accept new jobs');
    }
    const queue = this.getQueue(queueName);
    const id = options.id ?? `job-${++this._jobCounter}`;
    if (this._jobs.has(id)) {
      throw new DuplicateJobError(id);
    }

    const priority = options.priority ?? DEFAULT_PRIORITY;
    if (typeof priority !== 'number' || Number.isNaN(priority) || priority < MIN_PRIORITY || priority > MAX_PRIORITY) {
      throw new ValidationError(`Job priority must be between ${MIN_PRIORITY} and ${MAX_PRIORITY}`);
    }

    const maxAttempts = options.maxAttempts ?? queue.retryPolicy.maxAttempts;
    if (!Number.isInteger(maxAttempts) || maxAttempts < 1) {
      throw new ValidationError('maxAttempts must be a positive integer');
    }

    const now = this.clock.now();
    const job = {
      id,
      queue: queue.name,
      payload,
      priority,
      maxAttempts,
      attempts: 0,
      state: JOB_STATE.PENDING,
      createdAt: now,
      updatedAt: now,
      startedAt: null,
      completedAt: null,
      result: undefined,
      lastError: null,
      metadata: options.metadata ? { ...options.metadata } : {},
    };

    this._jobs.set(job.id, job);
    queue.enqueueJob(job);
    this.metrics.record(queue.name, 'enqueued');
    this.events.emit(EVENTS.JOB_ENQUEUED, { job });
    this._pump();
    return job;
  }

  getJob(jobId) {
    const job = this._jobs.get(jobId);
    if (!job) {
      throw new JobNotFoundError(jobId);
    }
    return job;
  }

  listJobs(filter = {}) {
    const out = [];
    for (const job of this._jobs.values()) {
      if (filter.queue && job.queue !== filter.queue) continue;
      if (filter.state && job.state !== filter.state) continue;
      out.push(job);
    }
    return out;
  }

  cancel(jobId, reason = 'cancelled') {
    const job = this.getJob(jobId);
    if (TERMINAL_STATES.has(job.state)) {
      return false;
    }

    const prevState = job.state;
    const queue = this.getQueue(job.queue);

    if (prevState === JOB_STATE.PENDING) {
      queue.removeJob(job.id);
    }

    if (prevState === JOB_STATE.RUNNING) {
      const controller = this._runningControllers.get(job.id);
      if (controller) {
        controller.abort(new CancellationError(job.id, reason));
      }
    }

    job.state = JOB_STATE.CANCELLED;
    job.lastError = new CancellationError(job.id, reason);
    job.updatedAt = this.clock.now();
    job.completedAt = job.updatedAt;
    this.metrics.record(job.queue, 'cancelled');
    this.events.emit(EVENTS.JOB_CANCELLED, { job, reason });
    this._checkDrain();
    return true;
  }

  isIdle() {
    if (this.limiter.getGlobalActive() > 0 || this._retryTimers.size > 0) {
      return false;
    }
    for (const queue of this._queues.values()) {
      if (!queue.paused && queue.handler && queue.pendingCount() > 0) {
        return false;
      }
    }
    return true;
  }

  drain() {
    this._pump();
    if (this.isIdle()) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      this._drainWaiters.push(resolve);
    });
  }

  async shutdown() {
    this._shuttingDown = true;
    for (const [jobId, timerId] of this._retryTimers.entries()) {
      this.clock.clearTimer(timerId);
      this._retryTimers.delete(jobId);
    }
    for (const job of this._jobs.values()) {
      if (!TERMINAL_STATES.has(job.state)) {
        this.cancel(job.id, 'scheduler shutdown');
      }
    }
    this._checkDrain();
  }

  _pump() {
    const queues = [...this._queues.values()];
    if (queues.length === 0) {
      return;
    }

    let dispatched = true;
    while (dispatched) {
      dispatched = false;
      for (let i = 0; i < queues.length; i++) {
        const idx = (this._rrCursor + i) % queues.length;
        const queue = queues[idx];
        if (queue.paused || !queue.handler || queue.pendingCount() === 0) {
          continue;
        }
        if (!this.limiter.canAcquire(queue.name)) {
          continue;
        }
        const job = queue.dequeueJob();
        if (!job) {
          continue;
        }
        if (this.limiter.acquire(queue.name, job.id)) {
          this._rrCursor = (idx + 1) % queues.length;
          dispatched = true;
          this._runJob(queue, job);
        } else {
          queue.enqueueJob(job);
        }
      }
    }
  }

  _runJob(queue, job) {
    const controller = new AbortController();
    this._runningControllers.set(job.id, controller);

    job.state = JOB_STATE.RUNNING;
    job.attempts += 1;
    job.startedAt = this.clock.now();
    job.updatedAt = job.startedAt;
    this.metrics.record(queue.name, 'started');
    this.events.emit(EVENTS.JOB_STARTED, { job });

    const ctx = {
      jobId: job.id,
      queue: queue.name,
      attempt: job.attempts,
      maxAttempts: job.maxAttempts,
      signal: controller.signal,
    };

    Promise.resolve()
      .then(() => queue.handler(job.payload, ctx))
      .then(
        (result) => {
          this._runningControllers.delete(job.id);
          if (job.state === JOB_STATE.CANCELLED) {
            return;
          }
          const finishedAt = this.clock.now();
          job.state = JOB_STATE.COMPLETED;
          job.result = result;
          job.completedAt = finishedAt;
          job.updatedAt = finishedAt;
          this.metrics.record(queue.name, 'completed');
          this.metrics.recordDuration(queue.name, finishedAt - job.startedAt);
          this.limiter.release(queue.name, job.id);
          this.events.emit(EVENTS.JOB_COMPLETED, { job, result });
          this._pump();
          this._checkDrain();
        },
        (err) => {
          this._runningControllers.delete(job.id);
          if (job.state === JOB_STATE.CANCELLED) {
            return;
          }
          const failedAt = this.clock.now();
          job.lastError = err;
          job.updatedAt = failedAt;
          this.limiter.release(queue.name, job.id);

          if (shouldRetry(job, err, queue.retryPolicy)) {
            const delayMs = computeBackoffMs(job.attempts, queue.retryPolicy, this.rng);
            job.state = JOB_STATE.SCHEDULED;
            this.metrics.record(queue.name, 'retried');
            this.events.emit(EVENTS.JOB_RETRIED, { job, error: err, delayMs });

            const timerId = this.clock.setTimer(() => {
              this._retryTimers.delete(job.id);
              job.state = JOB_STATE.PENDING;
              job.updatedAt = this.clock.now();
              queue.enqueueJob(job);
              this._pump();
            }, delayMs);
            this._retryTimers.set(job.id, timerId);
          } else {
            job.state = JOB_STATE.FAILED;
            job.completedAt = failedAt;
            this.metrics.record(queue.name, 'failed');
            this.events.emit(EVENTS.JOB_FAILED, { job, error: err });
          }

          this._pump();
          this._checkDrain();
        }
      );
  }

  _checkDrain() {
    if (this._drainWaiters.length === 0) {
      return;
    }
    if (this.isIdle()) {
      const waiters = this._drainWaiters.splice(0, this._drainWaiters.length);
      for (const resolve of waiters) {
        resolve();
      }
    }
  }
}
""",
    "src/workflow.js": """import { EVENTS, JOB_STATE } from './constants.js';
import { ValidationError } from './errors.js';

/**
 * Executes a DAG of interdependent jobs across Scheduler queues.
 */
export class WorkflowRunner {
  constructor(scheduler) {
    this.scheduler = scheduler;
    this._wfCounter = 0;
  }

  /**
   * Validates DAG structure (missing deps, duplicate step IDs, cycles).
   */
  validateDefinition(definition) {
    if (!definition || !Array.isArray(definition.steps) || definition.steps.length === 0) {
      throw new ValidationError('Workflow definition must contain at least one step');
    }

    const stepMap = new Map();
    for (const step of definition.steps) {
      if (!step.id || typeof step.id !== 'string') {
        throw new ValidationError('Each workflow step requires a string id');
      }
      if (stepMap.has(step.id)) {
        throw new ValidationError(`Duplicate workflow step id "${step.id}"`);
      }
      if (!step.queue) {
        throw new ValidationError(`Workflow step "${step.id}" requires a queue`);
      }
      stepMap.set(step.id, step);
    }

    for (const step of definition.steps) {
      for (const dep of step.dependsOn ?? []) {
        if (!stepMap.has(dep)) {
          throw new ValidationError(`Workflow step "${step.id}" depends on unknown step "${dep}"`);
        }
      }
    }

    // Kahn's topological sort to detect cycles
    const inDegree = new Map();
    const adj = new Map();
    for (const step of definition.steps) {
      inDegree.set(step.id, (step.dependsOn ?? []).length);
      adj.set(step.id, []);
    }
    for (const step of definition.steps) {
      for (const dep of step.dependsOn ?? []) {
        adj.get(dep).push(step.id);
      }
    }

    const q = [];
    for (const [id, deg] of inDegree.entries()) {
      if (deg === 0) q.push(id);
    }
    let visited = 0;
    while (q.length > 0) {
      const cur = q.shift();
      visited += 1;
      for (const nxt of adj.get(cur)) {
        const d = inDegree.get(nxt) - 1;
        inDegree.set(nxt, d);
        if (d === 0) q.push(nxt);
      }
    }
    if (visited !== definition.steps.length) {
      throw new ValidationError('Workflow definition contains a dependency cycle');
    }
  }

  run(definition) {
    this.validateDefinition(definition);
    const workflowId = definition.id ?? `wf-${++this._wfCounter}`;
    const stepsById = new Map(definition.steps.map((s) => [s.id, s]));
    const dependents = new Map(definition.steps.map((s) => [s.id, []]));
    for (const step of definition.steps) {
      for (const dep of step.dependsOn ?? []) {
        dependents.get(dep).push(step.id);
      }
    }

    const stepState = new Map();
    const stepResults = new Map();
    const stepErrors = new Map();
    const jobToStep = new Map();

    for (const step of definition.steps) {
      stepState.set(step.id, 'waiting');
    }

    return new Promise((resolve) => {
      let settled = false;

      const finishIfDone = () => {
        if (settled) return;
        for (const st of stepState.values()) {
          if (st === 'waiting' || st === 'submitted') {
            return;
          }
        }
        settled = true;
        offComplete();
        offFailed();
        offCancelled();

        const failedSteps = [];
        for (const [sid, st] of stepState.entries()) {
          if (st === 'failed' || st === 'skipped' || st === 'cancelled') {
            failedSteps.push(sid);
          }
        }
        resolve({
          workflowId,
          status: failedSteps.length === 0 ? 'completed' : 'failed',
          results: Object.fromEntries(stepResults.entries()),
          errors: Object.fromEntries(stepErrors.entries()),
          stepStates: Object.fromEntries(stepState.entries()),
        });
      };

      const markDownstreamSkipped = (failedStepId) => {
        const stack = [...dependents.get(failedStepId)];
        while (stack.length > 0) {
          const cur = stack.pop();
          if (stepState.get(cur) === 'waiting') {
            stepState.set(cur, 'skipped');
            stepErrors.set(cur, new Error(`Skipped due to upstream failure in "${failedStepId}"`));
            for (const nxt of dependents.get(cur)) {
              stack.push(nxt);
            }
          }
        }
      };

      const dispatchReady = () => {
        for (const step of definition.steps) {
          if (stepState.get(step.id) !== 'waiting') continue;
          const deps = step.dependsOn ?? [];
          if (deps.every((d) => stepState.get(d) === 'completed')) {
            stepState.set(step.id, 'submitted');
            const payload =
              typeof step.payload === 'function'
                ? step.payload(Object.fromEntries(stepResults.entries()))
                : step.payload;
            const jobId = `${workflowId}:${step.id}`;
            jobToStep.set(jobId, step.id);
            this.scheduler.enqueue(step.queue, payload, {
              id: jobId,
              priority: step.priority,
              maxAttempts: step.maxAttempts,
              metadata: { workflowId, stepId: step.id },
            });
          }
        }
      };

      const onStepFailure = (job, err) => {
        const stepId = jobToStep.get(job.id);
        if (!stepId) return;
        stepState.set(stepId, job.state === JOB_STATE.CANCELLED ? 'cancelled' : 'failed');
        stepErrors.set(stepId, err ?? job.lastError ?? new Error('step failed'));
        markDownstreamSkipped(stepId);
        finishIfDone();
      };

      const offComplete = this.scheduler.on(EVENTS.JOB_COMPLETED, ({ job, result }) => {
        const stepId = jobToStep.get(job.id);
        if (!stepId) return;
        stepState.set(stepId, 'completed');
        stepResults.set(stepId, result);
        dispatchReady();
        finishIfDone();
      });

      const offFailed = this.scheduler.on(EVENTS.JOB_FAILED, ({ job, error }) => {
        onStepFailure(job, error);
      });

      const offCancelled = this.scheduler.on(EVENTS.JOB_CANCELLED, ({ job }) => {
        onStepFailure(job, job.lastError);
      });

      dispatchReady();
      finishIfDone();
    });
  }
}
""",
    "src/index.js": """export {
  JOB_STATE,
  TERMINAL_STATES,
  EVENTS,
  DEFAULT_PRIORITY,
  MIN_PRIORITY,
  MAX_PRIORITY,
  DEFAULT_QUEUE_CONCURRENCY,
  DEFAULT_GLOBAL_CONCURRENCY,
  DEFAULT_RETRY_POLICY,
} from './constants.js';

export {
  SchedulerError,
  QueueNotFoundError,
  DuplicateQueueError,
  JobNotFoundError,
  DuplicateJobError,
  ValidationError,
  CancellationError,
  NonRetryableError,
} from './errors.js';

export { SystemClock, FakeClock } from './clock.js';
export { PriorityQueue, defaultJobComparator } from './priorityQueue.js';
export { normalizeRetryPolicy, shouldRetry, computeBackoffMs } from './retryPolicy.js';
export { ConcurrencyLimiter } from './concurrency.js';
export { EventBus } from './eventBus.js';
export { MetricsCollector } from './metrics.js';
export { Queue } from './queue.js';
export { Scheduler } from './scheduler.js';
export { WorkflowRunner } from './workflow.js';
""",
    "test/scheduler.test.js": """import test from 'node:test';
import assert from 'node:assert/strict';
import {
  FakeClock,
  JOB_STATE,
  NonRetryableError,
  Scheduler,
} from '../src/index.js';

test('executes higher-priority jobs before lower-priority jobs', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock, globalConcurrency: 1 });
  const order = [];

  scheduler.createQueue('default', { concurrency: 1, paused: true });
  scheduler.registerHandler('default', async (payload) => {
    order.push(payload.name);
    return payload.name;
  });

  scheduler.enqueue('default', { name: 'low' }, { priority: 1 });
  scheduler.enqueue('default', { name: 'high' }, { priority: 10 });
  scheduler.enqueue('default', { name: 'mid' }, { priority: 5 });

  scheduler.resumeQueue('default');
  await scheduler.drain();

  assert.deepEqual(order, ['high', 'mid', 'low']);
});

test('retries transient failures and succeeds on subsequent attempt', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });
  let calls = 0;

  scheduler.createQueue('emails', {
    concurrency: 2,
    retryPolicy: { maxAttempts: 3, baseDelayMs: 50, backoffFactor: 2, maxDelayMs: 1000 },
  });
  scheduler.registerHandler('emails', async () => {
    calls += 1;
    if (calls < 2) {
      throw new Error('smtp timeout');
    }
    return 'sent';
  });

  const job = scheduler.enqueue('emails', { to: 'user@example.com' });
  await Promise.resolve();
  await Promise.resolve();
  await clock.advanceAsync(500);
  await scheduler.drain();

  assert.equal(job.state, JOB_STATE.COMPLETED);
  assert.equal(job.attempts, 2);
  assert.equal(job.result, 'sent');
});

test('cancelling a pending job removes it before execution', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });
  const executed = [];

  scheduler.createQueue('work', { concurrency: 1, paused: true });
  scheduler.registerHandler('work', async (p) => {
    executed.push(p.n);
  });

  const j1 = scheduler.enqueue('work', { n: 1 });
  const j2 = scheduler.enqueue('work', { n: 2 });
  assert.equal(scheduler.cancel(j1.id, 'no longer needed'), true);
  assert.equal(j1.state, JOB_STATE.CANCELLED);

  scheduler.resumeQueue('work');
  await scheduler.drain();

  assert.deepEqual(executed, [2]);
  assert.equal(j2.state, JOB_STATE.COMPLETED);
});

test('non-retryable error fails immediately without retries', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });
  let calls = 0;

  scheduler.createQueue('billing', {
    concurrency: 1,
    retryPolicy: { maxAttempts: 4, baseDelayMs: 50 },
  });
  scheduler.registerHandler('billing', async () => {
    calls += 1;
    throw new NonRetryableError('invalid card number');
  });

  const job = scheduler.enqueue('billing', { invoiceId: 'inv-9' });
  await scheduler.drain();

  assert.equal(calls, 1);
  assert.equal(job.state, JOB_STATE.FAILED);
});

test('pause and resume gates dispatch cleanly', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });
  let ran = 0;

  scheduler.createQueue('batch', { concurrency: 2 });
  scheduler.pauseQueue('batch');
  scheduler.registerHandler('batch', async () => {
    ran += 1;
  });

  scheduler.enqueue('batch', { id: 1 });
  scheduler.enqueue('batch', { id: 2 });
  await Promise.resolve();
  assert.equal(ran, 0);

  scheduler.resumeQueue('batch');
  await scheduler.drain();
  assert.equal(ran, 2);
});
""",
    "test/workflow.test.js": """import test from 'node:test';
import assert from 'node:assert/strict';
import { FakeClock, Scheduler, WorkflowRunner } from '../src/index.js';

test('executes fan-out / fan-in DAG workflow and aggregates results', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock, globalConcurrency: 4 });

  scheduler.createQueue('extract', { concurrency: 2 });
  scheduler.createQueue('transform', { concurrency: 2 });
  scheduler.createQueue('load', { concurrency: 1 });

  scheduler.registerHandler('extract', async (p) => p.items);
  scheduler.registerHandler('transform', async (p) => p.values.map((v) => v * 2));
  scheduler.registerHandler('load', async (p) => p.left.concat(p.right).reduce((a, b) => a + b, 0));

  const runner = new WorkflowRunner(scheduler);
  const outcome = await runner.run({
    id: 'etl-1',
    steps: [
      { id: 'fetchA', queue: 'extract', payload: { items: [1, 2] } },
      { id: 'fetchB', queue: 'extract', payload: { items: [3, 4] } },
      {
        id: 'doubleA',
        queue: 'transform',
        dependsOn: ['fetchA'],
        payload: (res) => ({ values: res.fetchA }),
      },
      {
        id: 'doubleB',
        queue: 'transform',
        dependsOn: ['fetchB'],
        payload: (res) => ({ values: res.fetchB }),
      },
      {
        id: 'sumAll',
        queue: 'load',
        dependsOn: ['doubleA', 'doubleB'],
        payload: (res) => ({ left: res.doubleA, right: res.doubleB }),
      },
    ],
  });

  assert.equal(outcome.status, 'completed');
  assert.equal(outcome.results.sumAll, 20);
});

test('upstream step failure skips downstream dependent steps', async () => {
  const clock = new FakeClock();
  const scheduler = new Scheduler({ clock });

  scheduler.createQueue('q', {
    concurrency: 2,
    retryPolicy: { maxAttempts: 1, baseDelayMs: 10 },
  });
  scheduler.registerHandler('q', async (p) => {
    if (p.fail) throw new Error('boom');
    return 'ok';
  });

  const runner = new WorkflowRunner(scheduler);
  const outcome = await runner.run({
    id: 'fail-wf',
    steps: [
      { id: 'step1', queue: 'q', payload: { fail: true } },
      { id: 'step2', queue: 'q', dependsOn: ['step1'], payload: { fail: false } },
      { id: 'independent', queue: 'q', payload: { fail: false } },
    ],
  });

  assert.equal(outcome.status, 'failed');
  assert.equal(outcome.stepStates.step1, 'failed');
  assert.equal(outcome.stepStates.step2, 'skipped');
  assert.equal(outcome.stepStates.independent, 'completed');
});

test('rejects workflow definitions containing dependency cycles', () => {
  const scheduler = new Scheduler();
  const runner = new WorkflowRunner(scheduler);

  assert.throws(
    () =>
      runner.validateDefinition({
        steps: [
          { id: 'a', queue: 'q', dependsOn: ['b'] },
          { id: 'b', queue: 'q', dependsOn: ['a'] },
        ],
      }),
    /cycle/i
  );
});
""",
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
