#!/usr/bin/env python3
"""Materialize the self-contained stdlib-only Node.js ESM `pulsebus` repository."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 13


FILES: dict[str, str] = {
    "package.json": """\
{
  "name": "pulsebus",
  "version": "1.4.0",
  "type": "module",
  "private": true,
  "scripts": {
    "test": "node --test tests/*.test.js"
  }
}
""",
    "src/index.js": """\
export {
  PulseError,
  InvalidEnvelopeError,
  BackpressureError,
  RouteNotFoundError,
  ReplayError,
} from "./errors.js";
export {
  createEnvelope,
  validateEnvelope,
  cloneEnvelope,
} from "./envelope.js";
export { MetricsRegistry } from "./metrics.js";
export { EventStore } from "./store.js";
export { EventPublisher } from "./publisher.js";
export { EventRouter, matchTopic } from "./router.js";
export { ReplayEngine } from "./replay.js";
export { PipelineReporter } from "./reporter.js";
export { PulsePipeline } from "./pipeline.js";
export {
  PartitionAssigner,
  byHeader,
  byPayloadField,
  byTopicPrefix,
  allOf,
  anyOf,
  negate,
} from "./predicates.js";
""",
    "src/errors.js": """\
/**
 * Typed error hierarchy for pulsebus pipeline components.
 */

export class PulseError extends Error {
  constructor(message, code = "PULSE_ERROR", details = {}) {
    super(message);
    this.name = "PulseError";
    this.code = code;
    this.details = { ...details };
  }
}

export class InvalidEnvelopeError extends PulseError {
  constructor(message, details = {}) {
    super(message, "INVALID_ENVELOPE", details);
    this.name = "InvalidEnvelopeError";
  }
}

export class BackpressureError extends PulseError {
  constructor(message, details = {}) {
    super(message, "BACKPRESSURE_REJECTED", details);
    this.name = "BackpressureError";
  }
}

export class RouteNotFoundError extends PulseError {
  constructor(topic) {
    super(`No route matched topic '${topic}'`, "ROUTE_NOT_FOUND", { topic });
    this.name = "RouteNotFoundError";
  }
}

export class ReplayError extends PulseError {
  constructor(message, details = {}) {
    super(message, "REPLAY_ERROR", details);
    this.name = "ReplayError";
  }
}
""",
    "src/envelope.js": """\
import { InvalidEnvelopeError } from "./errors.js";

/**
 * Legacy v1 envelope factory and validation helpers.
 */

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * Create a v1 message envelope.
 *
 * @param {object} params
 * @param {string} params.id
 * @param {string} params.topic
 * @param {any} params.payload
 * @param {number} [params.timestamp]
 * @param {Record<string, string>} [params.headers]
 */
export function createEnvelope({
  id,
  topic,
  payload,
  timestamp = Date.now(),
  headers = {},
} = {}) {
  const envelope = {
    id,
    topic,
    payload: structuredClone(payload),
    timestamp,
    headers: isPlainObject(headers) ? { ...headers } : headers,
  };
  validateEnvelope(envelope);
  return envelope;
}

/**
 * Validate a v1 message envelope.
 *
 * @param {any} env
 */
export function validateEnvelope(env) {
  if (!isPlainObject(env)) {
    throw new InvalidEnvelopeError("Envelope must be a plain object");
  }
  if (typeof env.id !== "string" || env.id.trim().length === 0) {
    throw new InvalidEnvelopeError("Envelope id must be a non-empty string", {
      field: "id",
    });
  }
  if (
    typeof env.topic !== "string" ||
    env.topic.trim().length === 0 ||
    /\\s/.test(env.topic)
  ) {
    throw new InvalidEnvelopeError(
      "Envelope topic must be a non-empty string without whitespace",
      { field: "topic" }
    );
  }
  if (
    typeof env.timestamp !== "number" ||
    !Number.isFinite(env.timestamp) ||
    env.timestamp < 0
  ) {
    throw new InvalidEnvelopeError(
      "Envelope timestamp must be a finite non-negative number",
      { field: "timestamp" }
    );
  }
  if (!isPlainObject(env.headers)) {
    throw new InvalidEnvelopeError("Envelope headers must be a plain object", {
      field: "headers",
    });
  }
  return true;
}

/**
 * Return an independent deep clone of an envelope.
 *
 * @param {object} env
 */
export function cloneEnvelope(env) {
  validateEnvelope(env);
  return {
    id: env.id,
    topic: env.topic,
    payload: structuredClone(env.payload),
    timestamp: env.timestamp,
    headers: { ...env.headers },
  };
}
""",
    "src/metrics.js": """\
/**
 * In-memory counters, gauges, and summary observations for pipeline telemetry.
 */

export class MetricsRegistry {
  constructor() {
    this._counters = new Map();
    this._gauges = new Map();
    this._observations = new Map();
  }

  /**
   * Increment a named monotonic counter.
   *
   * @param {string} name
   * @param {number} [by=1]
   * @returns {number}
   */
  increment(name, by = 1) {
    if (typeof name !== "string" || name.length === 0) {
      throw new TypeError("Metric name must be a non-empty string");
    }
    if (typeof by !== "number" || !Number.isFinite(by)) {
      throw new TypeError("Counter increment must be a finite number");
    }
    const next = (this._counters.get(name) ?? 0) + by;
    this._counters.set(name, next);
    return next;
  }

  /**
   * Record the latest value for a named gauge.
   *
   * @param {string} name
   * @param {number} value
   * @returns {number}
   */
  gauge(name, value) {
    if (typeof name !== "string" || name.length === 0) {
      throw new TypeError("Metric name must be a non-empty string");
    }
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new TypeError("Gauge value must be a finite number");
    }
    this._gauges.set(name, value);
    return value;
  }

  /**
   * Record a numeric observation sample (e.g., latency or batch size).
   *
   * @param {string} name
   * @param {number} value
   * @returns {{ count: number, min: number, max: number, sum: number }}
   */
  observe(name, value) {
    if (typeof name !== "string" || name.length === 0) {
      throw new TypeError("Metric name must be a non-empty string");
    }
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new TypeError("Observation value must be a finite number");
    }
    const prev = this._observations.get(name);
    const updated = prev
      ? {
          count: prev.count + 1,
          min: Math.min(prev.min, value),
          max: Math.max(prev.max, value),
          sum: prev.sum + value,
        }
      : {
          count: 1,
          min: value,
          max: value,
          sum: value,
        };
    this._observations.set(name, updated);
    return { ...updated };
  }

  /**
   * Read the current value of a counter (defaults to 0).
   *
   * @param {string} name
   * @returns {number}
   */
  counterValue(name) {
    return this._counters.get(name) ?? 0;
  }

  /**
   * Read the current value of a gauge (or null if unset).
   *
   * @param {string} name
   * @returns {number | null}
   */
  gaugeValue(name) {
    return this._gauges.has(name) ? this._gauges.get(name) : null;
  }

  /**
   * Reset all collected metric series.
   */
  reset() {
    this._counters.clear();
    this._gauges.clear();
    this._observations.clear();
  }

  /**
   * Produce a JSON-safe snapshot of all counters, gauges, and observations.
   */
  snapshot() {
    const counters = {};
    for (const [k, v] of [...this._counters.entries()].sort()) {
      counters[k] = v;
    }
    const gauges = {};
    for (const [k, v] of [...this._gauges.entries()].sort()) {
      gauges[k] = v;
    }
    const observations = {};
    for (const [k, v] of [...this._observations.entries()].sort()) {
      observations[k] = { ...v };
    }
    return { counters, gauges, observations };
  }
}
""",
    "src/store.js": """\
import { cloneEnvelope, validateEnvelope } from "./envelope.js";

/**
 * Append-only in-memory event log organized by topic.
 */
export class EventStore {
  constructor() {
    this._topics = new Map();
    this._byId = new Map();
    this._globalLog = [];
  }

  /**
   * Append a validated envelope to its topic log.
   *
   * @param {object} envelope
   * @returns {{ offset: number, envelope: object }}
   */
  append(envelope) {
    validateEnvelope(envelope);
    const stored = cloneEnvelope(envelope);
    let log = this._topics.get(stored.topic);
    if (!log) {
      log = [];
      this._topics.set(stored.topic, log);
    }
    const offset = log.length;
    log.push(stored);
    this._byId.set(stored.id, { topic: stored.topic, offset, envelope: stored });
    this._globalLog.push(stored);
    return { offset, envelope: cloneEnvelope(stored) };
  }

  /**
   * Read a contiguous range of envelopes from a topic.
   *
   * @param {string} topic
   * @param {number} [fromOffset=0]
   * @param {number} [limit=Infinity]
   * @returns {object[]}
   */
  readRange(topic, fromOffset = 0, limit = Infinity) {
    const log = this._topics.get(topic);
    if (!log || fromOffset >= log.length || limit <= 0) {
      return [];
    }
    const start = Math.max(0, fromOffset);
    const end = Number.isFinite(limit) ? Math.min(log.length, start + limit) : log.length;
    return log.slice(start, end).map((env) => cloneEnvelope(env));
  }

  /**
   * Retrieve a single stored envelope by ID, or null if absent.
   *
   * @param {string} id
   * @returns {object | null}
   */
  getById(id) {
    const entry = this._byId.get(id);
    return entry ? cloneEnvelope(entry.envelope) : null;
  }

  /**
   * Return sorted list of topic names stored in the log.
   *
   * @returns {string[]}
   */
  listTopics() {
    return [...this._topics.keys()].sort();
  }

  /**
   * Return per-topic event counts as a plain object.
   *
   * @returns {Record<string, number>}
   */
  topicCounts() {
    const counts = {};
    for (const topic of this.listTopics()) {
      counts[topic] = this._topics.get(topic).length;
    }
    return counts;
  }

  /**
   * Return all stored envelopes in global insertion order.
   *
   * @returns {object[]}
   */
  allEvents() {
    return this._globalLog.map((env) => cloneEnvelope(env));
  }

  /**
   * Return total number of appended events across all topics.
   *
   * @returns {number}
   */
  totalEvents() {
    return this._globalLog.length;
  }

  /**
   * Return true if an envelope with `id` has been appended.
   *
   * @param {string} id
   * @returns {boolean}
   */
  hasId(id) {
    return this._byId.has(id);
  }

  /**
   * Return the most recently appended envelope for `topic`, or null if empty.
   *
   * @param {string} topic
   * @returns {object | null}
   */
  latestForTopic(topic) {
    const log = this._topics.get(topic);
    if (!log || log.length === 0) {
      return null;
    }
    return cloneEnvelope(log[log.length - 1]);
  }
}
""",
    "src/publisher.js": """\
import { createEnvelope } from "./envelope.js";
import { PulseError } from "./errors.js";

/**
 * Publishes events into the store and buffers them for downstream router draining.
 */
export class EventPublisher {
  constructor({
    store,
    metrics,
    clock = () => Date.now(),
    maxPending = Infinity,
    backpressurePolicy = "reject",
  } = {}) {
    if (!store) {
      throw new PulseError("EventPublisher requires a store instance");
    }
    if (!metrics) {
      throw new PulseError("EventPublisher requires a metrics instance");
    }
    this._store = store;
    this._metrics = metrics;
    this._clock = clock;
    this._maxPending = maxPending;
    this._backpressurePolicy = backpressurePolicy;
    this._pending = [];
    this._seq = 0;
  }

  /**
   * Publish a message onto a topic using the v1 envelope shape.
   *
   * @param {string} topic
   * @param {any} payload
   * @param {object} [options]
   */
  publish(topic, payload, options = {}) {
    this._seq += 1;
    const id = options.id ?? `msg-${this._seq}`;
    const timestamp = options.timestamp ?? this._clock();
    const envelope = createEnvelope({
      id,
      topic,
      payload,
      timestamp,
      headers: options.headers ?? {},
    });
    const { offset } = this._store.append(envelope);
    this._pending.push(envelope);
    this._metrics.increment("published_total", 1);
    this._metrics.gauge("pending_queue_depth", this._pending.length);
    return {
      accepted: true,
      status: "accepted",
      envelopeId: envelope.id,
      offset,
      reason: null,
    };
  }

  /**
   * Return current pending queue length.
   *
   * @returns {number}
   */
  pendingCount() {
    return this._pending.length;
  }

  /**
   * Peek pending envelope IDs without modifying the queue.
   *
   * @returns {string[]}
   */
  pendingIds() {
    return this._pending.map((env) => env.id);
  }

  /**
   * Drain all buffered envelopes in FIFO order through the given router.
   *
   * @param {import("./router.js").EventRouter} router
   * @returns {object[]}
   */
  drain(router) {
    const outcomes = [];
    while (this._pending.length > 0) {
      const env = this._pending.shift();
      this._metrics.gauge("pending_queue_depth", this._pending.length);
      outcomes.push(router.dispatch(env));
    }
    return outcomes;
  }
}
""",
    "src/router.js": """\
import { cloneEnvelope, validateEnvelope } from "./envelope.js";
import { PulseError, RouteNotFoundError } from "./errors.js";

/**
 * Match a dot-delimited topic name against a pattern supporting `*` (single segment)
 * and `#` (zero or more segments).
 *
 * @param {string} pattern
 * @param {string} topic
 * @returns {boolean}
 */
export function matchTopic(pattern, topic) {
  if (typeof pattern !== "string" || typeof topic !== "string") {
    return false;
  }
  const patSegs = pattern.split(".");
  const topSegs = topic.split(".");

  function dfs(pi, ti) {
    if (pi === patSegs.length && ti === topSegs.length) {
      return true;
    }
    if (pi === patSegs.length) {
      return false;
    }
    const token = patSegs[pi];
    if (token === "#") {
      if (pi === patSegs.length - 1) {
        return true;
      }
      for (let skip = ti; skip <= topSegs.length; skip += 1) {
        if (dfs(pi + 1, skip)) {
          return true;
        }
      }
      return false;
    }
    if (ti === topSegs.length) {
      return false;
    }
    if (token === "*" || token === topSegs[ti]) {
      return dfs(pi + 1, ti + 1);
    }
    return false;
  }

  return dfs(0, 0);
}

/**
 * Routes envelopes to registered handlers matching topic patterns.
 */
export class EventRouter {
  constructor({ store, metrics, clock = () => Date.now() } = {}) {
    if (!store) {
      throw new PulseError("EventRouter requires a store instance");
    }
    if (!metrics) {
      throw new PulseError("EventRouter requires a metrics instance");
    }
    this._store = store;
    this._metrics = metrics;
    this._clock = clock;
    this._routes = [];
  }

  /**
   * Register a named route handler for a topic pattern.
   *
   * @param {string} name
   * @param {string} pattern
   * @param {(env: object) => void} handler
   * @param {object} [options]
   */
  addRoute(name, pattern, handler, options = {}) {
    if (typeof name !== "string" || name.trim().length === 0) {
      throw new PulseError("Route name must be a non-empty string");
    }
    if (typeof pattern !== "string" || pattern.trim().length === 0) {
      throw new PulseError("Route pattern must be a non-empty string");
    }
    if (typeof handler !== "function") {
      throw new PulseError("Route handler must be a function");
    }
    if (this._routes.some((r) => r.name === name)) {
      throw new PulseError(`Route '${name}' is already registered`);
    }
    this._routes.push({
      name,
      pattern,
      handler,
      filter: typeof options.filter === "function" ? options.filter : null,
      maxAttempts: options.maxAttempts,
    });
  }

  /**
   * List registered route metadata.
   */
  listRoutes() {
    return this._routes.map((r) => ({
      name: r.name,
      pattern: r.pattern,
      maxAttempts: r.maxAttempts ?? null,
    }));
  }

  /**
   * Remove a previously registered route by name.
   *
   * @param {string} name
   * @returns {boolean}
   */
  removeRoute(name) {
    const idx = this._routes.findIndex((r) => r.name === name);
    if (idx === -1) {
      return false;
    }
    this._routes.splice(idx, 1);
    return true;
  }

  /**
   * Return total count of registered routes.
   *
   * @returns {number}
   */
  routeCount() {
    return this._routes.length;
  }

  /**
   * Dispatch a v1 envelope to all matching routes (no retry or DLQ handling yet).
   *
   * @param {object} envelope
   */
  dispatch(envelope) {
    validateEnvelope(envelope);
    const matched = this._routes.filter(
      (route) =>
        matchTopic(route.pattern, envelope.topic) &&
        (!route.filter || route.filter(cloneEnvelope(envelope)))
    );
    if (matched.length === 0) {
      throw new RouteNotFoundError(envelope.topic);
    }

    const deliveredRoutes = [];
    for (const route of matched) {
      route.handler(cloneEnvelope(envelope));
      this._metrics.increment("routed_total", 1);
      deliveredRoutes.push(route.name);
    }

    return {
      envelopeId: envelope.id,
      status: "delivered",
      matchedRoutes: matched.map((r) => r.name),
      deliveredRoutes,
      deadLetterReason: null,
    };
  }
}
""",
    "src/replay.js": """\
import { cloneEnvelope } from "./envelope.js";
import { PulseError, ReplayError } from "./errors.js";

/**
 * Replays stored topic history through the router.
 */
export class ReplayEngine {
  constructor({ store, router, metrics, clock = () => Date.now() } = {}) {
    if (!store || !router || !metrics) {
      throw new PulseError("ReplayEngine requires store, router, and metrics");
    }
    this._store = store;
    this._router = router;
    this._metrics = metrics;
    this._clock = clock;
  }

  /**
   * Replay stored events for `topic` starting at `fromOffset`.
   *
   * @param {string} topic
   * @param {{ fromOffset?: number, limit?: number }} [options]
   */
  replayTopic(topic, { fromOffset = 0, limit = Infinity } = {}) {
    if (typeof topic !== "string" || topic.trim().length === 0) {
      throw new ReplayError("Replay topic must be a non-empty string");
    }
    const events = this._store.readRange(topic, fromOffset, limit);
    let attempted = 0;
    let succeeded = 0;
    let failed = 0;
    const skipped = 0;

    for (const raw of events) {
      attempted += 1;
      try {
        const copy = cloneEnvelope(raw);
        const outcome = this._router.dispatch(copy);
        this._metrics.increment("replayed_total", 1);
        if (outcome.status === "delivered") {
          succeeded += 1;
        } else {
          failed += 1;
        }
      } catch {
        failed += 1;
      }
    }

    return { attempted, succeeded, failed, skipped };
  }

  /**
   * Replay entries currently held in the dead-letter queue.
   */
  replayDeadLetters() {
    throw new ReplayError("Dead-letter replay is not implemented in v1");
  }
}
""",
    "src/reporter.js": """\
import { PulseError } from "./errors.js";

/**
 * Aggregates store, router, and metric state into a structured pipeline report.
 */
export class PipelineReporter {
  constructor({ store, router, metrics } = {}) {
    if (!store || !router || !metrics) {
      throw new PulseError("PipelineReporter requires store, router, and metrics");
    }
    this._store = store;
    this._router = router;
    this._metrics = metrics;
  }

  /**
   * Produce a v1 summary report.
   */
  buildReport() {
    return {
      schemaVersion: 1,
      totalEvents: this._store.totalEvents(),
      topics: this._store.topicCounts(),
      routeCount: this._router.listRoutes().length,
      metrics: this._metrics.snapshot(),
    };
  }

  /**
   * Render a compact single-line summary string for logs.
   */
  formatSummaryLine() {
    const report = this.buildReport();
    const topicCount = Object.keys(report.topics).length;
    return `pulsebus v${report.schemaVersion}: events=${report.totalEvents} topics=${topicCount}`;
  }

  /**
   * Render a multi-line human-readable topic breakdown table.
   */
  formatTopicTable() {
    const counts = this._store.topicCounts();
    const lines = ["TOPIC | EVENTS"];
    for (const [topic, count] of Object.entries(counts)) {
      lines.push(`${topic} | ${count}`);
    }
    return lines.join("\\n");
  }
}
""",
    "src/predicates.js": """\
/**
 * Deterministic partition hashing and composable envelope filter predicates.
 */

const FNV_OFFSET_BASIS = 0x811c9dc5;
const FNV_PRIME = 0x01000193;

/**
 * Deterministic FNV-1a 32-bit partition mapper for distributing partition keys.
 */
export class PartitionAssigner {
  constructor(partitionCount = 8) {
    if (!Number.isInteger(partitionCount) || partitionCount < 1) {
      throw new RangeError("partitionCount must be a positive integer");
    }
    this._partitionCount = partitionCount;
  }

  get partitionCount() {
    return this._partitionCount;
  }

  /**
   * Compute FNV-1a 32-bit unsigned hash of a string key.
   *
   * @param {string} key
   * @returns {number}
   */
  static hashKey(key) {
    if (typeof key !== "string" || key.length === 0) {
      throw new TypeError("Partition key must be a non-empty string");
    }
    let hash = FNV_OFFSET_BASIS;
    for (let i = 0; i < key.length; i += 1) {
      hash ^= key.charCodeAt(i);
      hash = Math.imul(hash, FNV_PRIME) >>> 0;
    }
    return hash >>> 0;
  }

  /**
   * Map a partition key to a deterministic partition slot in [0, partitionCount).
   *
   * @param {string} key
   * @returns {number}
   */
  assign(key) {
    return PartitionAssigner.hashKey(key) % this._partitionCount;
  }

  /**
   * Compute partition distribution counts across a list of partition keys.
   *
   * @param {string[]} keys
   * @returns {number[]}
   */
  distribution(keys) {
    const buckets = new Array(this._partitionCount).fill(0);
    for (const key of keys) {
      buckets[this.assign(key)] += 1;
    }
    return buckets;
  }
}

/**
 * Match envelopes whose header `key` equals `expected`.
 *
 * @param {string} key
 * @param {string} expected
 */
export function byHeader(key, expected) {
  return (env) => Boolean(env && env.headers && env.headers[key] === expected);
}

/**
 * Match envelopes whose topic starts with `prefix`.
 *
 * @param {string} prefix
 */
export function byTopicPrefix(prefix) {
  return (env) => typeof env?.topic === "string" && env.topic.startsWith(prefix);
}

/**
 * Match envelopes where a dot-delimited field path inside `payload` equals `expected`.
 *
 * @param {string} path
 * @param {any} expected
 */
export function byPayloadField(path, expected) {
  const segments = path.split(".").filter(Boolean);
  return (env) => {
    let cursor = env?.payload;
    for (const seg of segments) {
      if (cursor === null || cursor === undefined || typeof cursor !== "object") {
        return false;
      }
      cursor = cursor[seg];
    }
    return cursor === expected;
  };
}

/**
 * Combine multiple predicates with logical AND.
 *
 * @param {...((env: object) => boolean)} predicates
 */
export function allOf(...predicates) {
  return (env) => predicates.every((fn) => Boolean(fn(env)));
}

/**
 * Combine multiple predicates with logical OR.
 *
 * @param {...((env: object) => boolean)} predicates
 */
export function anyOf(...predicates) {
  return (env) => predicates.some((fn) => Boolean(fn(env)));
}

/**
 * Negate a single predicate.
 *
 * @param {(env: object) => boolean} predicate
 */
export function negate(predicate) {
  return (env) => !predicate(env);
}
""",
    "src/pipeline.js": """\
import { EventPublisher } from "./publisher.js";
import { EventRouter } from "./router.js";
import { EventStore } from "./store.js";
import { MetricsRegistry } from "./metrics.js";
import { PipelineReporter } from "./reporter.js";
import { ReplayEngine } from "./replay.js";

/**
 * High-level facade wiring store, metrics, publisher, router, replay, and reporter.
 */
export class PulsePipeline {
  constructor({
    clock = () => Date.now(),
    maxPending = Infinity,
    backpressurePolicy = "reject",
    defaultMaxAttempts = 3,
  } = {}) {
    this._clock = clock;
    this.metrics = new MetricsRegistry();
    this.store = new EventStore();
    this.router = new EventRouter({
      store: this.store,
      metrics: this.metrics,
      clock: this._clock,
    });
    this.publisher = new EventPublisher({
      store: this.store,
      metrics: this.metrics,
      clock: this._clock,
      maxPending,
      backpressurePolicy,
      defaultMaxAttempts,
    });
    this.replay = new ReplayEngine({
      store: this.store,
      router: this.router,
      metrics: this.metrics,
      clock: this._clock,
    });
    this.reporter = new PipelineReporter({
      store: this.store,
      router: this.router,
      metrics: this.metrics,
    });
  }

  addRoute(name, pattern, handler, options = {}) {
    return this.router.addRoute(name, pattern, handler, options);
  }

  publish(...args) {
    return this.publisher.publish(...args);
  }

  drain() {
    return this.publisher.drain(this.router);
  }

  dispatch(envelope) {
    return this.router.dispatch(envelope);
  }

  replayTopic(topic, options = {}) {
    return this.replay.replayTopic(topic, options);
  }

  replayDeadLetters(filter = {}) {
    return this.replay.replayDeadLetters(filter);
  }

  report() {
    return this.reporter.buildReport();
  }

  /**
   * Look up a stored envelope by ID.
   *
   * @param {string} id
   * @returns {object | null}
   */
  getById(id) {
    return this.store.getById(id);
  }

  /**
   * Return the current pending publisher buffer size.
   *
   * @returns {number}
   */
  pendingCount() {
    return this.publisher.pendingCount();
  }
}
""",
    "tests/envelope.test.js": """\
import test from "node:test";
import assert from "node:assert/strict";

import {
  InvalidEnvelopeError,
  cloneEnvelope,
  createEnvelope,
  matchTopic,
} from "../src/index.js";

test("createEnvelope constructs valid envelope with defensive payload clone", () => {
  const payload = { orderId: 101, nested: { qty: 2 } };
  const env = createEnvelope({
    id: "evt-1",
    topic: "orders.created",
    payload,
    timestamp: 1000,
    headers: { source: "api" },
  });

  payload.nested.qty = 999;
  assert.equal(env.id, "evt-1");
  assert.equal(env.topic, "orders.created");
  assert.equal(env.payload.nested.qty, 2);
  assert.equal(env.headers.source, "api");
});

test("createEnvelope rejects empty id or whitespace topic", () => {
  assert.throws(
    () => createEnvelope({ id: "", topic: "orders.created", payload: {} }),
    InvalidEnvelopeError
  );
  assert.throws(
    () => createEnvelope({ id: "e1", topic: "orders created", payload: {} }),
    InvalidEnvelopeError
  );
});

test("cloneEnvelope returns independent deep copy", () => {
  const env = createEnvelope({
    id: "evt-2",
    topic: "payments.settled",
    payload: { items: ["a", "b"] },
    timestamp: 2000,
    headers: { region: "eu" },
  });
  const copy = cloneEnvelope(env);
  copy.payload.items.push("c");
  copy.headers.region = "us";
  assert.deepEqual(env.payload.items, ["a", "b"]);
  assert.equal(env.headers.region, "eu");
});

test("matchTopic supports exact, single-segment *, and multi-segment # wildcards", () => {
  assert.equal(matchTopic("orders.created", "orders.created"), true);
  assert.equal(matchTopic("orders.*", "orders.created"), true);
  assert.equal(matchTopic("orders.*", "orders.eu.created"), false);
  assert.equal(matchTopic("orders.#", "orders.eu.created"), true);
  assert.equal(matchTopic("#.failed", "payments.card.failed"), true);
  assert.equal(matchTopic("billing.#", "orders.created"), false);
});
""",
    "tests/pipeline.test.js": """\
import test from "node:test";
import assert from "node:assert/strict";

import { PulsePipeline } from "../src/index.js";

function makeClock(start = 1000) {
  let now = start;
  const fn = () => now;
  fn.advance = (ms) => {
    now += ms;
    return now;
  };
  return fn;
}

test("pipeline publishes, drains, and routes events in FIFO order", () => {
  const clock = makeClock(5000);
  const pipeline = new PulsePipeline({ clock });
  const received = [];

  pipeline.addRoute("orders-all", "orders.*", (env) => {
    received.push({ id: env.id, topic: env.topic, amount: env.payload.amount });
  });

  const r1 = pipeline.publish("orders.created", { amount: 10 });
  const r2 = pipeline.publish("orders.paid", { amount: 25 });
  assert.equal(r1.accepted, true);
  assert.equal(r2.accepted, true);
  assert.equal(pipeline.publisher.pendingCount(), 2);

  const outcomes = pipeline.drain();
  assert.equal(outcomes.length, 2);
  assert.equal(pipeline.publisher.pendingCount(), 0);
  assert.deepEqual(
    received.map((x) => x.amount),
    [10, 25]
  );
});

test("pipeline route filter selects subset of matching envelopes", () => {
  const pipeline = new PulsePipeline({ clock: makeClock(100) });
  const vipEvents = [];
  const allEvents = [];

  pipeline.addRoute(
    "vip",
    "orders.#",
    (env) => vipEvents.push(env.id),
    { filter: (env) => env.payload.tier === "vip" }
  );
  pipeline.addRoute("audit", "orders.#", (env) => allEvents.push(env.id));

  pipeline.publish("orders.new", { tier: "std" }, { id: "o-1" });
  pipeline.publish("orders.new", { tier: "vip" }, { id: "o-2" });
  pipeline.drain();

  assert.deepEqual(vipEvents, ["o-2"]);
  assert.deepEqual(allEvents, ["o-1", "o-2"]);
});

test("store readRange supports offset and limit slicing", () => {
  const pipeline = new PulsePipeline({ clock: makeClock(10) });
  pipeline.publish("logs.info", { seq: 1 }, { id: "l-1" });
  pipeline.publish("logs.info", { seq: 2 }, { id: "l-2" });
  pipeline.publish("logs.info", { seq: 3 }, { id: "l-3" });

  const slice = pipeline.store.readRange("logs.info", 1, 2);
  assert.deepEqual(
    slice.map((e) => e.id),
    ["l-2", "l-3"]
  );
});

test("replayTopic re-dispatches stored events from offset", () => {
  const pipeline = new PulsePipeline({ clock: makeClock(10) });
  const seen = [];
  pipeline.addRoute("sink", "events.*", (env) => seen.push(env.id));

  pipeline.publish("events.click", { x: 1 }, { id: "c-1" });
  pipeline.publish("events.click", { x: 2 }, { id: "c-2" });
  pipeline.drain();
  seen.length = 0;

  const rep = pipeline.replayTopic("events.click", { fromOffset: 1 });
  assert.equal(rep.attempted, 1);
  assert.equal(rep.succeeded, 1);
  assert.deepEqual(seen, ["c-2"]);
});

test("reporter summarizes total events, topics, and counters", () => {
  const pipeline = new PulsePipeline({ clock: makeClock(10) });
  pipeline.addRoute("sink", "metrics.*", () => {});
  pipeline.publish("metrics.cpu", { v: 42 });
  pipeline.publish("metrics.mem", { v: 70 });
  pipeline.drain();

  const report = pipeline.report();
  assert.equal(report.totalEvents, 2);
  assert.equal(report.topics["metrics.cpu"], 1);
  assert.equal(report.topics["metrics.mem"], 1);
  assert.equal(report.metrics.counters.published_total, 2);
  assert.equal(report.metrics.counters.routed_total, 2);
});
""",
    "tests/predicates.test.js": """\
import test from "node:test";
import assert from "node:assert/strict";

import {
  PartitionAssigner,
  allOf,
  anyOf,
  byHeader,
  byPayloadField,
  byTopicPrefix,
  negate,
} from "../src/index.js";

test("PartitionAssigner maps keys deterministically into valid partition range", () => {
  const assigner = new PartitionAssigner(4);
  const slotA1 = assigner.assign("tenant-alpha");
  const slotA2 = assigner.assign("tenant-alpha");
  assert.equal(slotA1, slotA2);
  assert.ok(slotA1 >= 0 && slotA1 < 4);

  const dist = assigner.distribution(["k1", "k2", "k3", "k4", "k5", "k6"]);
  assert.equal(dist.length, 4);
  assert.equal(
    dist.reduce((a, b) => a + b, 0),
    6
  );
});

test("PartitionAssigner validates partitionCount and keys", () => {
  assert.throws(() => new PartitionAssigner(0), RangeError);
  assert.throws(() => PartitionAssigner.hashKey(""), TypeError);
});

test("byHeader, byTopicPrefix, and byPayloadField match nested structures", () => {
  const env = {
    topic: "orders.eu.created",
    payload: { customer: { tier: "gold" }, total: 99 },
    headers: { "x-region": "eu" },
  };
  assert.equal(byHeader("x-region", "eu")(env), true);
  assert.equal(byHeader("x-region", "us")(env), false);
  assert.equal(byTopicPrefix("orders.eu")(env), true);
  assert.equal(byPayloadField("customer.tier", "gold")(env), true);
  assert.equal(byPayloadField("customer.missing.deep", "x")(env), false);
});

test("allOf, anyOf, and negate compose route filter predicates", () => {
  const env = {
    topic: "payments.card.settled",
    payload: { currency: "EUR", amount: 250 },
    headers: { env: "prod" },
  };
  const pred = allOf(
    byTopicPrefix("payments."),
    anyOf(byPayloadField("currency", "USD"), byPayloadField("currency", "EUR")),
    negate(byHeader("env", "staging"))
  );
  assert.equal(pred(env), true);
});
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
    subprocess.run(["git", "commit", "-q", "-m", "initial pulsebus v1 snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
