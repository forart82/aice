#!/usr/bin/env python3
"""Materializes the HO20 baseline repository (streamql) in a clean git directory."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "package.json": '''{
  "name": "streamql",
  "version": "0.3.0",
  "description": "Zero-dependency stateful streaming query and window aggregation engine",
  "type": "module",
  "exports": "./src/index.js",
  "scripts": {
    "test": "node --test"
  }
}
''',
    "README.md": '''# streamql

A zero-dependency Node.js ESM stateful streaming query engine featuring:

- Typed event schema validation and normalization (`src/schema.js`)
- Stateless stream transformation operators (`src/operators.js`)
- Event-time watermark tracking (`src/watermark.js`)
- Tumbling and sliding window aggregation (`src/windows.js`)
- Bounded interval keyed stream joins (`src/joiner.js`)
- Per-partition credit backpressure controller (`src/backpressure.js`)
- Checksum-verified checkpoint serialization (`src/checkpoint.js`)
- End-to-end streaming query pipeline (`src/pipeline.js`)

## Commands

```bash
node --test
node --check src/*.js tests/*.js
```
''',
    "src/index.js": '''/**
 * Public entrypoint for the streamql stateful streaming query engine.
 */
export {
  BackpressureError,
  CheckpointError,
  PipelineStateError,
  SchemaValidationError,
  StreamQLError,
} from "./errors.js";
export { EventSchema } from "./schema.js";
export {
  FilterOperator,
  KeyByOperator,
  MapOperator,
  OperatorChain,
  ProjectPayloadOperator,
} from "./operators.js";
export { WatermarkTracker } from "./watermark.js";
export { WindowAggregator, computeWindowStats } from "./windows.js";
export { KeyedStreamJoiner } from "./joiner.js";
export { CreditController } from "./backpressure.js";
export { CheckpointManager, canonicalStringify } from "./checkpoint.js";
export { StreamingPipeline } from "./pipeline.js";
''',
    "src/errors.js": '''/**
 * Domain error hierarchy for streamql.
 */

export class StreamQLError extends Error {
  /**
   * @param {string} message
   * @param {string} [code]
   * @param {object|null} [details]
   */
  constructor(message, code = "STREAMQL_ERROR", details = null) {
    super(message);
    this.name = new.target.name;
    this.code = code;
    this.details = details;
  }

  toJSON() {
    return {
      name: this.name,
      code: this.code,
      message: this.message,
      details: this.details,
    };
  }
}

export class SchemaValidationError extends StreamQLError {
  constructor(message, details = null) {
    super(message, "SCHEMA_VALIDATION_ERROR", details);
  }
}

export class CheckpointError extends StreamQLError {
  constructor(message, details = null) {
    super(message, "CHECKPOINT_ERROR", details);
  }
}

export class BackpressureError extends StreamQLError {
  constructor(message, details = null) {
    super(message, "BACKPRESSURE_ERROR", details);
  }
}

export class PipelineStateError extends StreamQLError {
  constructor(message, details = null) {
    super(message, "PIPELINE_STATE_ERROR", details);
  }
}
''',
    "src/schema.js": '''/**
 * Event schema definition, validation, and canonical normalization.
 */
import { SchemaValidationError } from "./errors.js";

const ALLOWED_TYPES = new Set(["string", "number", "boolean", "object", "array"]);

function matchesType(value, expectedType) {
  if (expectedType === "array") {
    return Array.isArray(value);
  }
  if (expectedType === "object") {
    return value !== null && typeof value === "object" && !Array.isArray(value);
  }
  if (expectedType === "number") {
    return typeof value === "number" && Number.isFinite(value);
  }
  return typeof value === expectedType;
}

function validateFieldRule(fieldName, rule) {
  if (!rule || typeof rule !== "object" || !ALLOWED_TYPES.has(rule.type)) {
    throw new SchemaValidationError(
      `Unsupported type for payload field "${fieldName}"`,
      { fieldName, rule },
    );
  }
  if (rule.min !== undefined && typeof rule.min !== "number") {
    throw new SchemaValidationError(`Constraint 'min' on '${fieldName}' must be a number`);
  }
  if (rule.max !== undefined && typeof rule.max !== "number") {
    throw new SchemaValidationError(`Constraint 'max' on '${fieldName}' must be a number`);
  }
  if (rule.min !== undefined && rule.max !== undefined && rule.min > rule.max) {
    throw new SchemaValidationError(`Constraint 'min' cannot exceed 'max' on '${fieldName}'`);
  }
  if (rule.enum !== undefined && (!Array.isArray(rule.enum) || rule.enum.length === 0)) {
    throw new SchemaValidationError(`Constraint 'enum' on '${fieldName}' must be a non-empty array`);
  }
}

export class EventSchema {
  /**
   * @param {object} [options]
   * @param {string} [options.name]
   * @param {Record<string, object>} [options.payloadFields]
   * @param {boolean} [options.allowExtraPayload]
   * @param {Record<string, any>} [options.defaults]
   */
  constructor({
    name = "default",
    payloadFields = {},
    allowExtraPayload = true,
    defaults = {},
  } = {}) {
    if (typeof name !== "string" || name.trim().length === 0) {
      throw new SchemaValidationError("Schema name must be a non-empty string");
    }
    for (const [fieldName, rule] of Object.entries(payloadFields)) {
      validateFieldRule(fieldName, rule);
    }
    this.name = name;
    this.payloadFields = structuredClone(payloadFields);
    this.allowExtraPayload = Boolean(allowExtraPayload);
    this.defaults = structuredClone(defaults);
  }

  /**
   * Describe schema metadata in deterministic key order.
   */
  describe() {
    const fields = {};
    for (const key of Object.keys(this.payloadFields).sort()) {
      fields[key] = structuredClone(this.payloadFields[key]);
    }
    return {
      name: this.name,
      allowExtraPayload: this.allowExtraPayload,
      payloadFields: fields,
    };
  }

  /**
   * Validate a raw incoming event without throwing.
   * @param {unknown} rawEvent
   * @returns {{ valid: boolean, errors: string[] }}
   */
  validate(rawEvent) {
    const errors = [];
    if (rawEvent === null || typeof rawEvent !== "object" || Array.isArray(rawEvent)) {
      return { valid: false, errors: ["Event must be a non-null plain object"] };
    }

    if (typeof rawEvent.id !== "string" || rawEvent.id.trim().length === 0) {
      errors.push("Field 'id' must be a non-empty string");
    }
    if (typeof rawEvent.key !== "string" || rawEvent.key.trim().length === 0) {
      errors.push("Field 'key' must be a non-empty string");
    }
    if (!Number.isInteger(rawEvent.partition) || rawEvent.partition < 0) {
      errors.push("Field 'partition' must be a non-negative integer");
    }
    if (!Number.isInteger(rawEvent.ts) || rawEvent.ts < 0) {
      errors.push("Field 'ts' must be a non-negative integer timestamp");
    }
    if (typeof rawEvent.value !== "number" || !Number.isFinite(rawEvent.value)) {
      errors.push("Field 'value' must be a finite number");
    }

    const rawPayload = rawEvent.payload ?? {};
    if (rawPayload === null || typeof rawPayload !== "object" || Array.isArray(rawPayload)) {
      errors.push("Field 'payload' must be a plain object when provided");
      return { valid: false, errors };
    }

    const effectivePayload = { ...this.defaults, ...rawPayload };

    for (const [fieldName, rule] of Object.entries(this.payloadFields)) {
      const hasValue = Object.prototype.hasOwnProperty.call(effectivePayload, fieldName);
      const val = effectivePayload[fieldName];
      if (!hasValue || val === undefined) {
        if (rule.required) {
          errors.push(`Payload field '${fieldName}' is required`);
        }
        continue;
      }
      if (!matchesType(val, rule.type)) {
        errors.push(`Payload field '${fieldName}' must be of type ${rule.type}`);
        continue;
      }
      if (rule.type === "number") {
        if (typeof rule.min === "number" && val < rule.min) {
          errors.push(`Payload field '${fieldName}' must be >= ${rule.min}`);
        }
        if (typeof rule.max === "number" && val > rule.max) {
          errors.push(`Payload field '${fieldName}' must be <= ${rule.max}`);
        }
      }
      if (rule.type === "string" && typeof rule.minLength === "number" && val.length < rule.minLength) {
        errors.push(`Payload field '${fieldName}' length must be >= ${rule.minLength}`);
      }
      if (Array.isArray(rule.enum) && !rule.enum.includes(val)) {
        errors.push(`Payload field '${fieldName}' must be one of [${rule.enum.join(", ")}]`);
      }
    }

    if (!this.allowExtraPayload) {
      for (const key of Object.keys(effectivePayload)) {
        if (!Object.prototype.hasOwnProperty.call(this.payloadFields, key)) {
          errors.push(`Unexpected payload field '${key}'`);
        }
      }
    }

    return { valid: errors.length === 0, errors };
  }

  /**
   * Validate and freeze a normalized event record.
   * @param {object} rawEvent
   */
  normalize(rawEvent) {
    const check = this.validate(rawEvent);
    if (!check.valid) {
      throw new SchemaValidationError(
        `Invalid event for schema '${this.name}': ${check.errors.join("; ")}`,
        { errors: check.errors },
      );
    }
    const mergedPayload = {
      ...structuredClone(this.defaults),
      ...(rawEvent.payload ? structuredClone(rawEvent.payload) : {}),
    };
    const normalizedValue = rawEvent.value === 0 ? 0 : rawEvent.value;
    return Object.freeze({
      id: rawEvent.id,
      key: rawEvent.key,
      partition: rawEvent.partition,
      ts: rawEvent.ts,
      value: normalizedValue,
      payload: mergedPayload,
    });
  }
}
''',
    "src/operators.js": '''/**
 * Stateless streaming operators applied to normalized events prior to windowing.
 */
import { PipelineStateError } from "./errors.js";

export class FilterOperator {
  /**
   * @param {string} name
   * @param {(event: object) => boolean} predicate
   */
  constructor(name, predicate) {
    if (typeof predicate !== "function") {
      throw new PipelineStateError("FilterOperator requires a predicate function");
    }
    this.name = name || "filter";
    this.predicate = predicate;
    this.passed = 0;
    this.filtered = 0;
  }

  apply(event) {
    if (this.predicate(event)) {
      this.passed += 1;
      return event;
    }
    this.filtered += 1;
    return null;
  }

  stats() {
    return {
      name: this.name,
      type: "filter",
      passed: this.passed,
      filtered: this.filtered,
    };
  }
}

export class MapOperator {
  /**
   * @param {string} name
   * @param {(event: object) => object} transform
   */
  constructor(name, transform) {
    if (typeof transform !== "function") {
      throw new PipelineStateError("MapOperator requires a transform function");
    }
    this.name = name || "map";
    this.transform = transform;
    this.processed = 0;
  }

  apply(event) {
    const next = this.transform(event);
    if (next === null || typeof next !== "object") {
      throw new PipelineStateError(`MapOperator '${this.name}' must return an event object`);
    }
    this.processed += 1;
    return Object.freeze({
      id: next.id ?? event.id,
      key: next.key ?? event.key,
      partition: next.partition ?? event.partition,
      ts: next.ts ?? event.ts,
      value: next.value === 0 ? 0 : next.value,
      payload: next.payload ? structuredClone(next.payload) : structuredClone(event.payload),
    });
  }

  stats() {
    return {
      name: this.name,
      type: "map",
      processed: this.processed,
    };
  }
}

export class KeyByOperator {
  /**
   * @param {string} name
   * @param {(event: object) => string} keySelector
   */
  constructor(name, keySelector) {
    if (typeof keySelector !== "function") {
      throw new PipelineStateError("KeyByOperator requires a keySelector function");
    }
    this.name = name || "keyBy";
    this.keySelector = keySelector;
    this.rekeyed = 0;
  }

  apply(event) {
    const nextKey = this.keySelector(event);
    if (typeof nextKey !== "string" || nextKey.trim().length === 0) {
      throw new PipelineStateError(`KeyByOperator '${this.name}' produced an invalid key`);
    }
    if (nextKey !== event.key) {
      this.rekeyed += 1;
    }
    return Object.freeze({
      ...event,
      key: nextKey,
      payload: structuredClone(event.payload),
    });
  }

  stats() {
    return {
      name: this.name,
      type: "keyBy",
      rekeyed: this.rekeyed,
    };
  }
}

export class ProjectPayloadOperator {
  /**
   * @param {string} name
   * @param {string[]} allowedFields
   */
  constructor(name, allowedFields) {
    if (!Array.isArray(allowedFields)) {
      throw new PipelineStateError("ProjectPayloadOperator requires an array of field names");
    }
    this.name = name || "project";
    this.allowedFields = [...allowedFields];
    this.processed = 0;
  }

  apply(event) {
    const projected = {};
    for (const field of this.allowedFields) {
      if (Object.prototype.hasOwnProperty.call(event.payload, field)) {
        projected[field] = structuredClone(event.payload[field]);
      }
    }
    this.processed += 1;
    return Object.freeze({
      ...event,
      payload: projected,
    });
  }

  stats() {
    return {
      name: this.name,
      type: "project",
      processed: this.processed,
      fields: [...this.allowedFields],
    };
  }
}

export class OperatorChain {
  /**
   * @param {Array<{ apply: (event: object) => object|null, stats?: () => object }>} [operators]
   */
  constructor(operators = []) {
    this._operators = [];
    for (const op of operators) {
      this.add(op);
    }
  }

  add(operator) {
    if (!operator || typeof operator.apply !== "function") {
      throw new PipelineStateError("Operator must expose an apply(event) method");
    }
    this._operators.push(operator);
    return this;
  }

  execute(event) {
    let current = event;
    for (const operator of this._operators) {
      current = operator.apply(current);
      if (current === null) {
        return null;
      }
    }
    return current;
  }

  stats() {
    return this._operators.map((op) => (typeof op.stats === "function" ? op.stats() : {}));
  }
}
''',
    "src/watermark.js": '''/**
 * Event-time watermark tracker coordinating bounded out-of-orderness across partitions.
 */

export class WatermarkTracker {
  /**
   * @param {object} [options]
   * @param {number} [options.maxOutOfOrdernessMs]
   * @param {number[]} [options.partitions]
   */
  constructor({ maxOutOfOrdernessMs = 0, partitions = [] } = {}) {
    if (!Number.isInteger(maxOutOfOrdernessMs) || maxOutOfOrdernessMs < 0) {
      throw new RangeError("maxOutOfOrdernessMs must be a non-negative integer");
    }
    this.maxOutOfOrdernessMs = maxOutOfOrdernessMs;
    this.registeredPartitions = new Set();
    this.partitionMaxTs = new Map();
    this.idlePartitions = new Set();
    this.globalWatermark = null;
    this._maxObservedTs = null;

    for (const part of partitions) {
      this.registerPartition(part);
    }
  }

  registerPartition(partition) {
    if (!Number.isInteger(partition) || partition < 0) {
      throw new RangeError("partition must be a non-negative integer");
    }
    this.registeredPartitions.add(partition);
  }

  markIdle(partition) {
    if (!Number.isInteger(partition) || partition < 0) {
      throw new RangeError("partition must be a non-negative integer");
    }
    this.idlePartitions.add(partition);
    this._recomputeGlobalWatermark();
  }

  markActive(partition) {
    if (!Number.isInteger(partition) || partition < 0) {
      throw new RangeError("partition must be a non-negative integer");
    }
    this.idlePartitions.delete(partition);
    this._recomputeGlobalWatermark();
  }

  observe(partition, ts) {
    if (!Number.isInteger(partition) || partition < 0) {
      throw new RangeError("partition must be a non-negative integer");
    }
    if (!Number.isInteger(ts) || ts < 0) {
      throw new RangeError("ts must be a non-negative integer");
    }
    this.idlePartitions.delete(partition);
    const prev = this.partitionMaxTs.get(partition);
    if (prev === undefined || ts > prev) {
      this.partitionMaxTs.set(partition, ts);
    }
    if (this._maxObservedTs === null || ts > this._maxObservedTs) {
      this._maxObservedTs = ts;
    }
    this._recomputeGlobalWatermark();
    return this.globalWatermark;
  }

  _recomputeGlobalWatermark() {
    if (this._maxObservedTs === null) {
      return;
    }
    const candidate = this._maxObservedTs - this.maxOutOfOrdernessMs;
    if (this.globalWatermark === null || candidate > this.globalWatermark) {
      this.globalWatermark = candidate;
    }
  }

  getPartitionWatermark(partition) {
    const maxTs = this.partitionMaxTs.get(partition);
    if (maxTs === undefined) {
      return null;
    }
    return maxTs - this.maxOutOfOrdernessMs;
  }

  getGlobalWatermark() {
    return this.globalWatermark;
  }

  classifyEvent(ts) {
    if (this.globalWatermark === null) {
      return "on_time";
    }
    return ts <= this.globalWatermark ? "late" : "on_time";
  }

  summary() {
    const perPartition = {};
    const allPartitions = new Set([
      ...this.registeredPartitions,
      ...this.partitionMaxTs.keys(),
    ]);
    for (const part of Array.from(allPartitions).sort((a, b) => a - b)) {
      perPartition[String(part)] = {
        maxTs: this.partitionMaxTs.get(part) ?? null,
        watermark: this.getPartitionWatermark(part),
        idle: this.idlePartitions.has(part),
      };
    }
    return {
      maxOutOfOrdernessMs: this.maxOutOfOrdernessMs,
      globalWatermark: this.globalWatermark,
      partitions: perPartition,
    };
  }

  exportState() {
    const partitionEntries = Array.from(this.partitionMaxTs.entries())
      .sort((a, b) => a[0] - b[0]);
    return {
      maxOutOfOrdernessMs: this.maxOutOfOrdernessMs,
      registeredPartitions: Array.from(this.registeredPartitions).sort((a, b) => a - b),
      partitionMaxTs: partitionEntries,
      idlePartitions: Array.from(this.idlePartitions).sort((a, b) => a - b),
      globalWatermark: this.globalWatermark,
    };
  }

  importState(state) {
    this.maxOutOfOrdernessMs = state.maxOutOfOrdernessMs;
    this.registeredPartitions = new Set(state.registeredPartitions ?? []);
    this.partitionMaxTs = new Map(state.partitionMaxTs ?? []);
    this.idlePartitions = new Set(state.idlePartitions ?? []);
    this.globalWatermark = state.globalWatermark ?? null;
    const allMax = Array.from(this.partitionMaxTs.values());
    this._maxObservedTs = allMax.length > 0 ? Math.max(...allMax) : null;
  }
}
''',
    "src/windows.js": '''/**
 * Tumbling and sliding event-time window aggregation and numeric statistics.
 */

/**
 * Compute summary statistics over an array of numeric window values.
 * @param {number[]} values
 */
export function computeWindowStats(values) {
  const filtered = values.filter(Boolean);
  const count = filtered.length;
  const sorted = [...filtered].sort();
  let sum = 0;
  let min = 0;
  let max = 0;
  for (const val of sorted) {
    sum += val;
    if (val < min) {
      min = val;
    }
    if (val > max) {
      max = val;
    }
  }
  const mean = sum / count;
  const p50Idx = Math.ceil(0.5 * count) - 1;
  const p95Idx = Math.ceil(0.95 * count) - 1;
  return {
    count,
    sum,
    min,
    max,
    mean,
    p50: sorted[p50Idx],
    p95: sorted[p95Idx],
  };
}

function windowKey(key, start, end) {
  return `${key}|${start}|${end}`;
}

function compareWindows(a, b) {
  if (a.end !== b.end) {
    return a.end - b.end;
  }
  if (a.start !== b.start) {
    return a.start - b.start;
  }
  if (a.key < b.key) {
    return -1;
  }
  if (a.key > b.key) {
    return 1;
  }
  return 0;
}

export class WindowAggregator {
  /**
   * @param {object} options
   * @param {"tumbling"|"sliding"} [options.type]
   * @param {number} options.sizeMs
   * @param {number|null} [options.slideMs]
   */
  constructor({ type = "tumbling", sizeMs, slideMs = null } = {}) {
    if (type !== "tumbling" && type !== "sliding") {
      throw new RangeError(`Unsupported window type: ${type}`);
    }
    if (!Number.isInteger(sizeMs) || sizeMs <= 0) {
      throw new RangeError("sizeMs must be a positive integer");
    }
    if (type === "sliding") {
      if (!Number.isInteger(slideMs) || slideMs <= 0 || slideMs > sizeMs) {
        throw new RangeError("slideMs must be a positive integer <= sizeMs");
      }
    }
    this.type = type;
    this.sizeMs = sizeMs;
    this.slideMs = type === "sliding" ? slideMs : sizeMs;
    this._windows = new Map();
    this._emittedWindowKeys = new Set();
  }

  /**
   * Compute all [start, end) window intervals containing timestamp `ts`.
   * @param {number} ts
   * @returns {Array<[number, number]>}
   */
  getIntervalsForTimestamp(ts) {
    if (!Number.isInteger(ts) || ts < 0) {
      throw new RangeError("ts must be a non-negative integer");
    }
    if (this.type === "tumbling") {
      const start = Math.floor(ts / this.sizeMs) * this.sizeMs;
      return [[start, start + this.sizeMs]];
    }
    const start = Math.floor(ts / this.slideMs) * this.slideMs;
    return [[start, start + this.sizeMs]];
  }

  addEvent(event) {
    const intervals = this.getIntervalsForTimestamp(event.ts);
    const touched = [];
    for (const [start, end] of intervals) {
      const wKey = windowKey(event.key, start, end);
      let bucket = this._windows.get(wKey);
      if (!bucket) {
        bucket = {
          key: event.key,
          start,
          end,
          values: [],
          eventIds: [],
        };
        this._windows.set(wKey, bucket);
      }
      bucket.values.push(event.value);
      bucket.eventIds.push(event.id);
      touched.push(wKey);
    }
    return touched;
  }

  collectReadyWindows(globalWatermark) {
    if (globalWatermark === null) {
      return [];
    }
    const readyBuckets = [];
    for (const [wKey, bucket] of this._windows.entries()) {
      if (globalWatermark >= bucket.end) {
        readyBuckets.push([wKey, bucket]);
      }
    }
    readyBuckets.sort((a, b) => compareWindows(a[1], b[1]));

    const emitted = [];
    for (const [wKey, bucket] of readyBuckets) {
      this._windows.delete(wKey);
      this._emittedWindowKeys.add(wKey);
      emitted.push(this._materializeWindow(bucket));
    }
    return emitted;
  }

  flushAllOpenWindows() {
    const allBuckets = Array.from(this._windows.entries());
    allBuckets.sort((a, b) => compareWindows(a[1], b[1]));
    const emitted = [];
    for (const [wKey, bucket] of allBuckets) {
      this._windows.delete(wKey);
      this._emittedWindowKeys.add(wKey);
      emitted.push(this._materializeWindow(bucket));
    }
    return emitted;
  }

  _materializeWindow(bucket) {
    return {
      key: bucket.key,
      start: bucket.start,
      end: bucket.end,
      stats: computeWindowStats(bucket.values),
      eventIds: [...bucket.eventIds],
    };
  }

  inspectOpenWindows() {
    return Array.from(this._windows.values())
      .sort(compareWindows)
      .map((bucket) => ({
        key: bucket.key,
        start: bucket.start,
        end: bucket.end,
        count: bucket.values.length,
      }));
  }

  openWindowCount() {
    return this._windows.size;
  }

  emittedWindowCount() {
    return this._emittedWindowKeys.size;
  }

  hasEmittedWindow(key, start, end) {
    return this._emittedWindowKeys.has(windowKey(key, start, end));
  }

  exportState() {
    const openWindows = Array.from(this._windows.entries())
      .sort((a, b) => compareWindows(a[1], b[1]))
      .map(([wKey, bucket]) => ({
        windowKey: wKey,
        key: bucket.key,
        start: bucket.start,
        end: bucket.end,
        values: [...bucket.values],
        eventIds: [...bucket.eventIds],
      }));
    return {
      type: this.type,
      sizeMs: this.sizeMs,
      slideMs: this.slideMs,
      openWindows,
    };
  }

  importState(state) {
    this.type = state.type;
    this.sizeMs = state.sizeMs;
    this.slideMs = state.slideMs;
    this._windows = new Map();
    for (const item of state.openWindows ?? []) {
      this._windows.set(item.windowKey, {
        key: item.key,
        start: item.start,
        end: item.end,
        values: [...item.values],
        eventIds: [...item.eventIds],
      });
    }
    this._emittedWindowKeys = new Set();
  }
}
''',
    "src/joiner.js": '''/**
 * Bounded event-time interval joiner for two keyed event streams.
 */

function compareJoinedPairs(a, b) {
  if (a.left.ts !== b.left.ts) {
    return a.left.ts - b.left.ts;
  }
  if (a.right.ts !== b.right.ts) {
    return a.right.ts - b.right.ts;
  }
  if (a.left.id !== b.left.id) {
    return a.left.id < b.left.id ? -1 : 1;
  }
  if (a.right.id !== b.right.id) {
    return a.right.id < b.right.id ? -1 : 1;
  }
  return 0;
}

export class KeyedStreamJoiner {
  /**
   * Matches pairs where `lowerBoundMs <= right.ts - left.ts <= upperBoundMs`.
   * @param {object} [options]
   * @param {number} [options.lowerBoundMs]
   * @param {number} [options.upperBoundMs]
   */
  constructor({ lowerBoundMs = -5000, upperBoundMs = 5000 } = {}) {
    if (!Number.isInteger(lowerBoundMs) || !Number.isInteger(upperBoundMs)) {
      throw new RangeError("Join bounds must be integers");
    }
    if (lowerBoundMs > upperBoundMs) {
      throw new RangeError("lowerBoundMs must be <= upperBoundMs");
    }
    this.lowerBoundMs = lowerBoundMs;
    this.upperBoundMs = upperBoundMs;
    this._leftBuffer = new Map();
    this._rightBuffer = new Map();
    this._totalMatches = 0;
    this._totalEvicted = 0;
  }

  ingestLeft(event) {
    const list = this._leftBuffer.get(event.key) ?? [];
    list.push(event);
    this._leftBuffer.set(event.key, list);

    const matches = [];
    const rightList = this._rightBuffer.get(event.key) ?? [];
    for (const rightEvent of rightList) {
      const delta = rightEvent.ts - event.ts;
      if (delta >= this.lowerBoundMs && delta <= this.upperBoundMs) {
        matches.push({
          key: event.key,
          left: event,
          right: rightEvent,
          deltaMs: delta,
        });
      }
    }
    matches.sort(compareJoinedPairs);
    this._totalMatches += matches.length;
    return matches;
  }

  ingestRight(event) {
    const list = this._rightBuffer.get(event.key) ?? [];
    list.push(event);
    this._rightBuffer.set(event.key, list);

    const matches = [];
    const leftList = this._leftBuffer.get(event.key) ?? [];
    for (const leftEvent of leftList) {
      const delta = event.ts - leftEvent.ts;
      if (delta >= this.lowerBoundMs && delta <= this.upperBoundMs) {
        matches.push({
          key: event.key,
          left: leftEvent,
          right: event,
          deltaMs: delta,
        });
      }
    }
    matches.sort(compareJoinedPairs);
    this._totalMatches += matches.length;
    return matches;
  }

  evictBefore(watermark) {
    if (watermark === null) {
      return { leftEvicted: 0, rightEvicted: 0 };
    }
    let leftEvicted = 0;
    let rightEvicted = 0;

    for (const [key, list] of this._leftBuffer.entries()) {
      const kept = list.filter((ev) => ev.ts + this.upperBoundMs >= watermark);
      leftEvicted += list.length - kept.length;
      if (kept.length === 0) {
        this._leftBuffer.delete(key);
      } else {
        this._leftBuffer.set(key, kept);
      }
    }

    for (const [key, list] of this._rightBuffer.entries()) {
      const kept = list.filter((ev) => ev.ts - this.lowerBoundMs >= watermark);
      rightEvicted += list.length - kept.length;
      if (kept.length === 0) {
        this._rightBuffer.delete(key);
      } else {
        this._rightBuffer.set(key, kept);
      }
    }

    this._totalEvicted += leftEvicted + rightEvicted;
    return { leftEvicted, rightEvicted };
  }

  bufferedCounts() {
    let left = 0;
    let right = 0;
    for (const list of this._leftBuffer.values()) {
      left += list.length;
    }
    for (const list of this._rightBuffer.values()) {
      right += list.length;
    }
    return { left, right };
  }

  stats() {
    const counts = this.bufferedCounts();
    return {
      lowerBoundMs: this.lowerBoundMs,
      upperBoundMs: this.upperBoundMs,
      bufferedLeft: counts.left,
      bufferedRight: counts.right,
      totalMatches: this._totalMatches,
      totalEvicted: this._totalEvicted,
    };
  }

  exportState() {
    const sortEntries = (map) => Array.from(map.entries())
      .sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0))
      .map(([key, events]) => [key, events.map((ev) => structuredClone(ev))]);
    return {
      lowerBoundMs: this.lowerBoundMs,
      upperBoundMs: this.upperBoundMs,
      leftBuffer: sortEntries(this._leftBuffer),
      rightBuffer: sortEntries(this._rightBuffer),
      totalMatches: this._totalMatches,
      totalEvicted: this._totalEvicted,
    };
  }

  importState(state) {
    this.lowerBoundMs = state.lowerBoundMs;
    this.upperBoundMs = state.upperBoundMs;
    this._leftBuffer = new Map(
      (state.leftBuffer ?? []).map(([k, list]) => [k, list.map((ev) => structuredClone(ev))]),
    );
    this._rightBuffer = new Map(
      (state.rightBuffer ?? []).map(([k, list]) => [k, list.map((ev) => structuredClone(ev))]),
    );
    this._totalMatches = state.totalMatches ?? 0;
    this._totalEvicted = state.totalEvicted ?? 0;
  }
}
''',
    "src/backpressure.js": '''/**
 * Per-partition credit-based backpressure and flow-control coordinator.
 */
import { BackpressureError } from "./errors.js";

export class CreditController {
  /**
   * @param {object} [options]
   * @param {number} [options.maxCreditsPerPartition]
   * @param {number} [options.lowWatermarkRatio]
   */
  constructor({ maxCreditsPerPartition = 8, lowWatermarkRatio = 0.5 } = {}) {
    if (!Number.isInteger(maxCreditsPerPartition) || maxCreditsPerPartition < 1) {
      throw new BackpressureError("maxCreditsPerPartition must be a positive integer");
    }
    if (typeof lowWatermarkRatio !== "number" || lowWatermarkRatio <= 0 || lowWatermarkRatio > 1) {
      throw new BackpressureError("lowWatermarkRatio must be within (0, 1]");
    }
    this.maxCreditsPerPartition = maxCreditsPerPartition;
    this.lowWatermarkRatio = lowWatermarkRatio;
    this.resumeThreshold = Math.max(1, Math.ceil(maxCreditsPerPartition * lowWatermarkRatio));
    this._partitions = new Map();
  }

  registerPartition(partition) {
    if (!Number.isInteger(partition) || partition < 0) {
      throw new BackpressureError("partition must be a non-negative integer");
    }
    if (!this._partitions.has(partition)) {
      this._partitions.set(partition, {
        available: this.maxCreditsPerPartition,
        inFlight: 0,
        paused: false,
        totalAcquired: 0,
        totalReleased: 0,
        totalErrorReleases: 0,
      });
    }
    return this._partitions.get(partition);
  }

  acquire(partition, count = 1) {
    if (!Number.isInteger(count) || count < 1) {
      throw new BackpressureError("acquire count must be a positive integer");
    }
    const state = this.registerPartition(partition);
    if (state.paused || state.available < count) {
      state.paused = true;
      return false;
    }
    state.available -= count;
    state.inFlight += count;
    state.totalAcquired += count;
    if (state.available === 0) {
      state.paused = true;
    }
    return true;
  }

  release(partition, count = 1, { isError = false } = {}) {
    const state = this.registerPartition(partition);
    state.available += count;
    state.inFlight -= count;
    state.totalReleased += count;
    if (isError) {
      // Error release tracking incomplete in baseline.
    }
    return { ...state };
  }

  isPaused(partition) {
    const state = this._partitions.get(partition);
    return state ? state.paused : false;
  }

  canResume(partition) {
    const state = this._partitions.get(partition);
    if (!state) {
      return true;
    }
    return state.available >= this.resumeThreshold;
  }

  pausedPartitions() {
    return Array.from(this._partitions.entries())
      .filter(([, state]) => state.paused)
      .map(([part]) => part)
      .sort((a, b) => a - b);
  }

  utilization(partition) {
    const state = this._partitions.get(partition);
    if (!state) {
      return 0;
    }
    return state.inFlight / this.maxCreditsPerPartition;
  }

  drain(partition) {
    const state = this.registerPartition(partition);
    state.inFlight = 0;
    return { ...state };
  }

  drainAll() {
    const partitions = Array.from(this._partitions.keys()).sort((a, b) => a - b);
    for (const part of partitions) {
      this.drain(part);
    }
    return partitions;
  }

  snapshot() {
    const out = {};
    const keys = Array.from(this._partitions.keys()).sort((a, b) => a - b);
    for (const part of keys) {
      const state = this._partitions.get(part);
      out[String(part)] = {
        available: state.available,
        inFlight: state.inFlight,
        paused: state.paused,
        totalAcquired: state.totalAcquired,
        totalReleased: state.totalReleased,
        totalErrorReleases: state.totalErrorReleases,
      };
    }
    return out;
  }
}
''',
    "src/checkpoint.js": '''/**
 * Deterministic checkpoint envelope serialization and SHA-256 verification.
 */
import { createHash } from "node:crypto";
import { CheckpointError } from "./errors.js";

/**
 * Serialize a JSON-compatible value into a string.
 * @param {unknown} value
 * @returns {string}
 */
export function canonicalStringify(value) {
  return JSON.stringify(value);
}

export class CheckpointManager {
  /**
   * @param {object} [options]
   * @param {number} [options.schemaVersion]
   */
  constructor({ schemaVersion = 1 } = {}) {
    if (!Number.isInteger(schemaVersion) || schemaVersion < 1) {
      throw new CheckpointError("schemaVersion must be a positive integer");
    }
    this.schemaVersion = schemaVersion;
  }

  computeChecksum(state) {
    const payload = canonicalStringify(state);
    return createHash("sha256").update(payload, "utf8").digest("hex");
  }

  createCheckpoint(state) {
    if (state === null || typeof state !== "object" || Array.isArray(state)) {
      throw new CheckpointError("Checkpoint state must be a non-null plain object");
    }
    const checksum = this.computeChecksum(state);
    const envelope = {
      schemaVersion: this.schemaVersion,
      checksum,
      state,
    };
    return canonicalStringify(envelope);
  }

  verifyCheckpoint(serialized) {
    if (typeof serialized !== "string" || serialized.trim().length === 0) {
      throw new CheckpointError("Checkpoint payload must be a non-empty JSON string");
    }
    let parsed;
    try {
      parsed = JSON.parse(serialized);
    } catch (err) {
      throw new CheckpointError(`Malformed checkpoint JSON: ${err.message}`);
    }
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new CheckpointError("Checkpoint envelope must be a JSON object");
    }
    if (parsed.schemaVersion !== this.schemaVersion) {
      throw new CheckpointError(
        `Unsupported checkpoint schemaVersion: ${parsed.schemaVersion}`,
      );
    }
    if (typeof parsed.checksum !== "string" || parsed.checksum.length !== 64) {
      throw new CheckpointError("Checkpoint checksum is missing or invalid");
    }
    if (parsed.state === null || typeof parsed.state !== "object" || Array.isArray(parsed.state)) {
      throw new CheckpointError("Checkpoint state must be a JSON object");
    }
    const expected = this.computeChecksum(parsed.state);
    if (expected !== parsed.checksum) {
      throw new CheckpointError("Checkpoint checksum verification failed");
    }
    return parsed;
  }

  isEquivalent(serializedA, serializedB) {
    const a = this.verifyCheckpoint(serializedA);
    const b = this.verifyCheckpoint(serializedB);
    return a.checksum === b.checksum;
  }
}
''',
    "src/pipeline.js": '''/**
 * Stateful streaming query pipeline tying together schema, operators,
 * watermark tracking, window aggregation, backpressure, and checkpoints.
 */
import { BackpressureError, PipelineStateError } from "./errors.js";
import { EventSchema } from "./schema.js";
import { OperatorChain } from "./operators.js";
import { WatermarkTracker } from "./watermark.js";
import { WindowAggregator } from "./windows.js";
import { KeyedStreamJoiner } from "./joiner.js";
import { CreditController } from "./backpressure.js";
import { CheckpointManager } from "./checkpoint.js";

export class StreamingPipeline {
  /**
   * @param {object} [options]
   */
  constructor({
    schema = null,
    operators = null,
    watermark = null,
    windows = null,
    joiner = null,
    credits = null,
    checkpointManager = null,
    sink = null,
    onLateEvent = null,
  } = {}) {
    this.schema = schema ?? new EventSchema();
    this.operators = operators ?? new OperatorChain();
    this.watermark = watermark ?? new WatermarkTracker({ maxOutOfOrdernessMs: 0 });
    this.windows = windows ?? new WindowAggregator({ type: "tumbling", sizeMs: 1000 });
    this.joiner = joiner ?? new KeyedStreamJoiner();
    this.credits = credits ?? new CreditController();
    this.checkpointManager = checkpointManager ?? new CheckpointManager();
    this.sink = sink;
    this.onLateEvent = onLateEvent;

    this._processedEventIds = new Set();
    this._lateEvents = [];
    this._emittedWindows = [];
    this._metrics = {
      ingestedEvents: 0,
      filteredEvents: 0,
      lateEvents: 0,
      duplicateEvents: 0,
      emittedWindows: 0,
      sinkErrors: 0,
    };
  }

  ingest(rawEvent) {
    const normalized = this.schema.normalize(rawEvent);

    if (this._processedEventIds.has(normalized.id)) {
      this._metrics.duplicateEvents += 1;
      return { status: "duplicate", event: normalized, emittedWindows: [] };
    }

    const event = this.operators.execute(normalized);
    if (event === null) {
      this._processedEventIds.add(normalized.id);
      this._metrics.filteredEvents += 1;
      return { status: "filtered", event: normalized, emittedWindows: [] };
    }

    const classification = this.watermark.classifyEvent(event.ts);
    if (classification === "late") {
      return { status: "dropped_late", event, emittedWindows: [] };
    }

    const acquired = this.credits.acquire(event.partition, 1);
    if (!acquired) {
      throw new BackpressureError(
        `Partition ${event.partition} is paused due to exhausted backpressure credits`,
        { partition: event.partition },
      );
    }

    this._processedEventIds.add(event.id);
    this._metrics.ingestedEvents += 1;
    this.windows.addEvent(event);
    this.watermark.observe(event.partition, event.ts);

    const ready = this.flushReadyWindows();
    this.credits.release(event.partition, 1);

    return {
      status: "accepted",
      event,
      emittedWindows: ready,
    };
  }

  ingestBatch(rawEvents) {
    if (!Array.isArray(rawEvents)) {
      throw new PipelineStateError("ingestBatch expects an array of events");
    }
    const results = [];
    for (const raw of rawEvents) {
      results.push(this.ingest(raw));
    }
    return results;
  }

  flushReadyWindows() {
    const wm = this.watermark.getGlobalWatermark();
    const ready = this.windows.collectReadyWindows(wm);
    for (const win of ready) {
      this._emittedWindows.push(win);
      this._metrics.emittedWindows += 1;
      if (this.sink) {
        this.sink(win);
      }
    }
    return ready;
  }

  ack(partition, count = 1) {
    return this.credits.release(partition, count);
  }

  _buildCheckpointState() {
    return {
      watermark: this.watermark.exportState(),
      windows: this.windows.exportState(),
      joiner: this.joiner.exportState(),
      metrics: { ...this._metrics },
    };
  }

  checkpoint() {
    return this.checkpointManager.createCheckpoint(this._buildCheckpointState());
  }

  restore(serialized) {
    const parsed = this.checkpointManager.verifyCheckpoint(serialized);
    const { state } = parsed;
    this.watermark.importState(state.watermark);
    this.windows.importState(state.windows);
    if (state.joiner) {
      this.joiner.importState(state.joiner);
    }
    this._processedEventIds = new Set();
    this._metrics = {
      ingestedEvents: state.metrics?.ingestedEvents ?? 0,
      filteredEvents: state.metrics?.filteredEvents ?? 0,
      lateEvents: state.metrics?.lateEvents ?? 0,
      duplicateEvents: state.metrics?.duplicateEvents ?? 0,
      emittedWindows: state.metrics?.emittedWindows ?? 0,
      sinkErrors: state.metrics?.sinkErrors ?? 0,
    };
    return parsed;
  }

  static fromCheckpoint(serialized, options = {}) {
    const pipeline = new StreamingPipeline(options);
    pipeline.restore(serialized);
    return pipeline;
  }

  getLateEvents() {
    return this._lateEvents.map((item) => structuredClone(item));
  }

  getEmittedWindows() {
    return this._emittedWindows.map((item) => structuredClone(item));
  }

  getMetrics() {
    return { ...this._metrics };
  }

  drain() {
    throw new PipelineStateError("drain is not yet implemented");
  }

  getHealthReport() {
    throw new PipelineStateError("getHealthReport is not yet implemented");
  }
}
''',
    "tests/schema_watermark.test.js": '''import test from "node:test";
import assert from "node:assert/strict";
import {
  EventSchema,
  FilterOperator,
  KeyByOperator,
  MapOperator,
  OperatorChain,
  ProjectPayloadOperator,
  SchemaValidationError,
  WatermarkTracker,
} from "../src/index.js";

test("schema_validates_and_normalizes_valid_event", () => {
  const schema = new EventSchema({
    name: "metrics",
    payloadFields: {
      region: { type: "string", required: true, enum: ["us", "eu"] },
      retries: { type: "number", min: 0, max: 5 },
    },
    allowExtraPayload: false,
  });

  const normalized = schema.normalize({
    id: "ev-1",
    key: "svc:auth",
    partition: 0,
    ts: 1000,
    value: 42.5,
    payload: { region: "us", retries: 1 },
  });

  assert.equal(normalized.id, "ev-1");
  assert.equal(normalized.key, "svc:auth");
  assert.equal(normalized.value, 42.5);
  assert.equal(normalized.payload.region, "us");
});

test("schema_rejects_non_finite_values_and_unexpected_payload_fields", () => {
  const schema = new EventSchema({
    name: "strict",
    payloadFields: { host: { type: "string", required: true } },
    allowExtraPayload: false,
  });

  assert.throws(
    () => schema.normalize({
      id: "e1",
      key: "k1",
      partition: 0,
      ts: 100,
      value: Number.NaN,
      payload: { host: "n1" },
    }),
    SchemaValidationError,
  );

  const check = schema.validate({
    id: "e2",
    key: "k1",
    partition: 0,
    ts: 100,
    value: 5,
    payload: { host: "n1", rogue: true },
  });
  assert.equal(check.valid, false);
  assert.ok(check.errors.some((msg) => msg.includes("rogue")));
});

test("operator_chain_filters_maps_rekeys_and_projects_events", () => {
  const chain = new OperatorChain([
    new FilterOperator("positive_only", (ev) => ev.value > 0),
    new MapOperator("scale", (ev) => ({ ...ev, value: ev.value * 2 })),
    new KeyByOperator("by_env", (ev) => `${ev.payload.env}:${ev.key}`),
    new ProjectPayloadOperator("keep_env", ["env"]),
  ]);

  const dropped = chain.execute({
    id: "e0",
    key: "cpu",
    partition: 0,
    ts: 10,
    value: -1,
    payload: { env: "prod", extra: 1 },
  });
  assert.equal(dropped, null);

  const kept = chain.execute({
    id: "e1",
    key: "cpu",
    partition: 0,
    ts: 20,
    value: 5,
    payload: { env: "prod", extra: 1 },
  });
  assert.equal(kept.key, "prod:cpu");
  assert.equal(kept.value, 10);
  assert.deepEqual(kept.payload, { env: "prod" });
});

test("watermark_starts_null_and_advances_monotonically_single_partition", () => {
  const wm = new WatermarkTracker({ maxOutOfOrdernessMs: 100 });
  assert.equal(wm.getGlobalWatermark(), null);
  assert.equal(wm.classifyEvent(50), "on_time");

  wm.observe(0, 500);
  assert.equal(wm.getGlobalWatermark(), 400);
  wm.observe(0, 450);
  assert.equal(wm.getGlobalWatermark(), 400);
  wm.observe(0, 700);
  assert.equal(wm.getGlobalWatermark(), 600);
});

test("watermark_classifies_strictly_older_events_as_late", () => {
  const wm = new WatermarkTracker({ maxOutOfOrdernessMs: 50 });
  wm.observe(0, 500);
  assert.equal(wm.getGlobalWatermark(), 450);
  assert.equal(wm.classifyEvent(400), "late");
  assert.equal(wm.classifyEvent(500), "on_time");
});

test("watermark_state_export_and_import_preserves_progress", () => {
  const wm = new WatermarkTracker({ maxOutOfOrdernessMs: 25 });
  wm.observe(0, 1000);
  const exported = wm.exportState();

  const restored = new WatermarkTracker();
  restored.importState(exported);
  assert.equal(restored.getGlobalWatermark(), 975);
  assert.equal(restored.getPartitionWatermark(0), 975);
});
''',
    "tests/windows_joiner.test.js": '''import test from "node:test";
import assert from "node:assert/strict";
import {
  KeyedStreamJoiner,
  WindowAggregator,
  computeWindowStats,
} from "../src/index.js";

test("tumbling_window_aggregates_positive_values_and_emits_on_watermark", () => {
  const agg = new WindowAggregator({ type: "tumbling", sizeMs: 100 });
  agg.addEvent({ id: "e1", key: "k1", ts: 10, value: 10 });
  agg.addEvent({ id: "e2", key: "k1", ts: 50, value: 30 });
  agg.addEvent({ id: "e3", key: "k1", ts: 120, value: 20 });

  assert.equal(agg.collectReadyWindows(99).length, 0);
  const emitted = agg.collectReadyWindows(100);
  assert.equal(emitted.length, 1);
  assert.equal(emitted[0].key, "k1");
  assert.equal(emitted[0].start, 0);
  assert.equal(emitted[0].end, 100);
  assert.equal(emitted[0].stats.count, 2);
  assert.equal(emitted[0].stats.sum, 40);
  assert.equal(emitted[0].stats.mean, 20);
  assert.equal(agg.openWindowCount(), 1);
});

test("window_stats_computes_sum_and_mean_for_single_digit_positives", () => {
  const stats = computeWindowStats([1, 2, 3, 4, 5]);
  assert.equal(stats.count, 5);
  assert.equal(stats.sum, 15);
  assert.equal(stats.mean, 3);
  assert.equal(stats.max, 5);
  assert.equal(stats.p50, 3);
});

test("keyed_joiner_matches_events_within_interval_bounds", () => {
  const joiner = new KeyedStreamJoiner({ lowerBoundMs: -100, upperBoundMs: 200 });
  const left1 = { id: "l1", key: "order:1", ts: 1000, value: 10 };
  const right1 = { id: "r1", key: "order:1", ts: 1150, value: 99 };
  const rightLate = { id: "r2", key: "order:1", ts: 1500, value: 50 };

  assert.equal(joiner.ingestLeft(left1).length, 0);
  const matches = joiner.ingestRight(right1);
  assert.equal(matches.length, 1);
  assert.equal(matches[0].deltaMs, 150);
  assert.equal(joiner.ingestRight(rightLate).length, 0);
});

test("keyed_joiner_evicts_expired_entries_past_watermark", () => {
  const joiner = new KeyedStreamJoiner({ lowerBoundMs: -50, upperBoundMs: 100 });
  joiner.ingestLeft({ id: "l1", key: "k", ts: 100, value: 1 });
  joiner.ingestLeft({ id: "l2", key: "k", ts: 500, value: 2 });
  joiner.ingestRight({ id: "r1", key: "k", ts: 120, value: 3 });

  const evicted = joiner.evictBefore(300);
  assert.equal(evicted.leftEvicted, 1);
  assert.equal(evicted.rightEvicted, 1);
  assert.deepEqual(joiner.bufferedCounts(), { left: 1, right: 0 });
});

test("keyed_joiner_export_and_import_preserves_buffers", () => {
  const joiner = new KeyedStreamJoiner({ lowerBoundMs: 0, upperBoundMs: 500 });
  joiner.ingestLeft({ id: "l1", key: "k", ts: 200, value: 7 });
  const state = joiner.exportState();

  const copy = new KeyedStreamJoiner();
  copy.importState(state);
  const matched = copy.ingestRight({ id: "r1", key: "k", ts: 300, value: 8 });
  assert.equal(matched.length, 1);
  assert.equal(matched[0].left.id, "l1");
});
''',
    "tests/pipeline_backpressure.test.js": '''import test from "node:test";
import assert from "node:assert/strict";
import {
  CheckpointError,
  CheckpointManager,
  CreditController,
  FilterOperator,
  OperatorChain,
  StreamingPipeline,
  WatermarkTracker,
  WindowAggregator,
} from "../src/index.js";

test("pipeline_processes_batch_and_emits_windows_to_sink", () => {
  const delivered = [];
  const pipeline = new StreamingPipeline({
    watermark: new WatermarkTracker({ maxOutOfOrdernessMs: 0 }),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
    sink: (win) => {
      delivered.push(win);
    },
  });

  pipeline.ingestBatch([
    { id: "1", key: "cpu", partition: 0, ts: 20, value: 4 },
    { id: "2", key: "cpu", partition: 0, ts: 60, value: 6 },
    { id: "3", key: "cpu", partition: 0, ts: 100, value: 8 },
  ]);

  assert.equal(delivered.length, 1);
  assert.equal(delivered[0].stats.sum, 10);
  assert.equal(pipeline.getMetrics().emittedWindows, 1);
});

test("pipeline_applies_operator_chain_before_windowing", () => {
  const pipeline = new StreamingPipeline({
    operators: new OperatorChain([
      new FilterOperator("drop_flagged", (ev) => !ev.payload.ignore),
    ]),
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
  });

  const r1 = pipeline.ingest({
    id: "f1",
    key: "k",
    partition: 0,
    ts: 10,
    value: 99,
    payload: { ignore: true },
  });
  const r2 = pipeline.ingest({
    id: "f2",
    key: "k",
    partition: 0,
    ts: 20,
    value: 5,
    payload: { ignore: false },
  });
  assert.equal(r1.status, "filtered");
  assert.equal(r2.status, "accepted");
  assert.equal(pipeline.getMetrics().filteredEvents, 1);
});

test("credit_controller_pauses_partition_when_exhausted", () => {
  const credits = new CreditController({ maxCreditsPerPartition: 2, lowWatermarkRatio: 0.5 });
  assert.equal(credits.acquire(0, 1), true);
  assert.equal(credits.isPaused(0), false);
  assert.equal(credits.acquire(0, 1), true);
  assert.equal(credits.isPaused(0), true);
  assert.equal(credits.acquire(0, 1), false);
  assert.equal(credits.acquire(1, 1), true);
});

test("checkpoint_manager_detects_tampered_payloads", () => {
  const mgr = new CheckpointManager();
  const raw = mgr.createCheckpoint({ count: 10, key: "ok" });
  const verified = mgr.verifyCheckpoint(raw);
  assert.equal(verified.state.count, 10);

  const tampered = raw.replace("10", "99");
  assert.throws(() => mgr.verifyCheckpoint(tampered), CheckpointError);
});

test("pipeline_deduplicates_duplicate_event_ids_within_live_session", () => {
  const pipeline = new StreamingPipeline({
    windows: new WindowAggregator({ type: "tumbling", sizeMs: 100 }),
  });

  const first = pipeline.ingest({ id: "dup-1", key: "k", partition: 0, ts: 10, value: 5 });
  const second = pipeline.ingest({ id: "dup-1", key: "k", partition: 0, ts: 10, value: 5 });
  assert.equal(first.status, "accepted");
  assert.equal(second.status, "duplicate");
  assert.equal(pipeline.getMetrics().duplicateEvents, 1);
});
''',
}


def materialize(target_dir: Path) -> None:
    """Create the repository files and initialize a clean baseline git commit."""
    target_dir.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = target_dir / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    env = os.environ.copy()
    env.setdefault("GIT_AUTHOR_NAME", "Benchmark Setup")
    env.setdefault("GIT_AUTHOR_EMAIL", "setup@example.invalid")
    env.setdefault("GIT_COMMITTER_NAME", "Benchmark Setup")
    env.setdefault("GIT_COMMITTER_EMAIL", "setup@example.invalid")

    subprocess.run(["git", "init", "-q"], cwd=target_dir, check=True, env=env)
    subprocess.run(["git", "checkout", "-q", "-B", "main"], cwd=target_dir, check=True, env=env)
    subprocess.run(
        ["git", "config", "user.name", "Benchmark Setup"],
        cwd=target_dir,
        check=True,
        env=env,
    )
    subprocess.run(
        ["git", "config", "user.email", "setup@example.invalid"],
        cwd=target_dir,
        check=True,
        env=env,
    )
    subprocess.run(["git", "add", "-A"], cwd=target_dir, check=True, env=env)
    subprocess.run(
        ["git", "commit", "-q", "-m", "Initial streamql baseline"],
        cwd=target_dir,
        check=True,
        env=env,
    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(f"Usage: {sys.argv[0]} <target_dir>", file=sys.stderr)
        sys.exit(2)
    materialize(Path(sys.argv[1]).resolve())
