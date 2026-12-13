#!/usr/bin/env python3
"""Materialize the HO22 polyglot Rust+JS monorepo with nested manifests in argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "Cargo.toml": """[workspace]
resolver = "2"
members = [
    "crates/task-model",
    "crates/task-queue",
    "crates/task-store",
]

[workspace.package]
version = "0.3.0"
edition = "2021"
license = "MIT"
""",
    "README.md": """# TaskFlow Monorepo

Multi-crate Rust task scheduler + atomic journal with a Node.js web status codec (`packages/web`).
""",
    "crates/task-model/Cargo.toml": """[package]
name = "task-model"
version.workspace = true
edition.workspace = true

[dependencies]
""",
    "crates/task-model/src/lib.rs": """//! Shared domain primitives for TaskFlow.

pub mod error;
pub mod task;

pub use error::{QueueError, StoreError};
pub use task::{TaskItem, TaskLease, TaskPriority, TaskState};
""",
    "crates/task-model/src/error.rs": """use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError {
    DuplicateTask(String),
    UnknownTask(String),
    AlreadyLeased(String),
    NotLeased(String),
    StaleLeaseEpoch { expected: u64, got: u64 },
    LeaseExpired { expires_at_ms: u64, now_ms: u64 },
    InvalidSpec(String),
}

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateTask(id) => write!(f, "duplicate task: {id}"),
            Self::UnknownTask(id) => write!(f, "unknown task: {id}"),
            Self::AlreadyLeased(id) => write!(f, "task already leased: {id}"),
            Self::NotLeased(id) => write!(f, "task is not leased: {id}"),
            Self::StaleLeaseEpoch { expected, got } => {
                write!(f, "stale lease epoch: expected {expected}, got {got}")
            }
            Self::LeaseExpired { expires_at_ms, now_ms } => {
                write!(f, "lease expired at {expires_at_ms}, now={now_ms}")
            }
            Self::InvalidSpec(msg) => write!(f, "invalid spec: {msg}"),
        }
    }
}

impl std::error::Error for QueueError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    EmptyBatch,
    InvalidOperation(String),
    IdempotencyConflict(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBatch => write!(f, "batch cannot be empty"),
            Self::InvalidOperation(msg) => write!(f, "invalid operation: {msg}"),
            Self::IdempotencyConflict(k) => write!(f, "idempotency conflict for key {k}"),
        }
    }
}

impl std::error::Error for StoreError {}
""",
    "crates/task-model/src/task.rs": """use crate::error::QueueError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskPriority {
    Low,
    Normal,
    High,
    Critical,
}

impl TaskPriority {
    pub fn weight(self) -> u8 {
        match self {
            Self::Low => 1,
            Self::Normal => 2,
            Self::High => 3,
            Self::Critical => 1, // intentional bug: should be 4
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Leased,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLease {
    pub worker_id: String,
    pub epoch: u64,
    pub acquired_at_ms: u64,
    pub expires_at_ms: u64,
}

impl TaskLease {
    pub fn new(worker_id: &str, epoch: u64, acquired_at_ms: u64, ttl_ms: u64) -> Result<Self, QueueError> {
        if worker_id.trim().is_empty() || ttl_ms == 0 {
            return Err(QueueError::InvalidSpec("worker_id and ttl_ms must be non-empty".into()));
        }
        Ok(Self {
            worker_id: worker_id.to_string(),
            epoch,
            acquired_at_ms,
            expires_at_ms: acquired_at_ms.saturating_add(ttl_ms),
        })
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        // intentional bug: boundary now_ms == expires_at_ms must be expired (>=)
        now_ms > self.expires_at_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    pub id: String,
    pub queue: String,
    pub priority: TaskPriority,
    pub created_at_ms: u64,
    pub payload_bytes: usize,
    pub attempts: u32,
}

impl TaskItem {
    pub fn new(id: &str, queue: &str, priority: TaskPriority, created_at_ms: u64, payload_bytes: usize) -> Result<Self, QueueError> {
        if id.trim().is_empty() || queue.trim().is_empty() {
            return Err(QueueError::InvalidSpec("task id and queue cannot be empty".into()));
        }
        Ok(Self {
            id: id.to_string(),
            queue: queue.to_string(),
            priority,
            created_at_ms,
            payload_bytes,
            attempts: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_priority_weights_ordered() {
        assert!(TaskPriority::Critical.weight() > TaskPriority::High.weight());
        assert!(TaskPriority::High.weight() > TaskPriority::Normal.weight());
        assert!(TaskPriority::Normal.weight() > TaskPriority::Low.weight());
    }

    #[test]
    fn test_lease_expiry_boundary() {
        let lease = TaskLease::new("w1", 1, 1000, 500).unwrap();
        assert!(!lease.is_expired(1499));
        assert!(lease.is_expired(1500));
        assert!(lease.is_expired(1501));
    }
}
""",
    "crates/task-queue/Cargo.toml": """[package]
name = "task-queue"
version.workspace = true
edition.workspace = true

[dependencies]
task-model = { path = "../task-model" }
""",
    "crates/task-queue/src/lib.rs": """//! Priority scheduler and exponential retry backoff calculations.

pub mod retry;
pub mod scheduler;

pub use retry::{BackoffPolicy, compute_backoff_ms};
pub use scheduler::{FairScheduler, ScheduledStats};
""",
    "crates/task-queue/src/retry.rs": """#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    pub base_ms: u64,
    pub max_ms: u64,
    pub max_attempts: u32,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            base_ms: 100,
            max_ms: 30_000,
            max_attempts: 5,
        }
    }
}

pub fn compute_backoff_ms(policy: BackoffPolicy, attempt: u32) -> Option<u64> {
    if attempt >= policy.max_attempts {
        return None;
    }
    let shift = attempt.min(20);
    let delay = policy.base_ms.saturating_mul(1u64 << shift);
    Some(delay.min(policy.max_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_backoff_caps_and_stops() {
        let p = BackoffPolicy { base_ms: 100, max_ms: 500, max_attempts: 4 };
        assert_eq!(compute_backoff_ms(p, 0), Some(100));
        assert_eq!(compute_backoff_ms(p, 1), Some(200));
        assert_eq!(compute_backoff_ms(p, 2), Some(400));
        assert_eq!(compute_backoff_ms(p, 3), Some(500));
        assert_eq!(compute_backoff_ms(p, 4), None);
    }
}
""",
    "crates/task-queue/src/scheduler.rs": """use std::cmp::Reverse;
use std::collections::BTreeMap;

use task_model::{QueueError, TaskItem, TaskLease, TaskState};

#[derive(Debug, Clone)]
struct Entry {
    item: TaskItem,
    seq: u64,
    state: TaskState,
    lease: Option<TaskLease>,
    next_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledStats {
    pub queued: usize,
    pub leased: usize,
    pub completed: usize,
}

#[derive(Debug, Default)]
pub struct FairScheduler {
    entries: BTreeMap<String, Entry>,
    seq_counter: u64,
}

impl FairScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, item: TaskItem) -> Result<(), QueueError> {
        if self.entries.contains_key(&item.id) {
            return Err(QueueError::DuplicateTask(item.id));
        }
        self.seq_counter += 1;
        let id = item.id.clone();
        self.entries.insert(
            id,
            Entry {
                item,
                seq: self.seq_counter,
                state: TaskState::Queued,
                lease: None,
                next_epoch: 1,
            },
        );
        Ok(())
    }

    pub fn reap_expired(&mut self, now_ms: u64) -> usize {
        let mut reaped = 0usize;
        for entry in self.entries.values_mut() {
            if entry.state == TaskState::Leased {
                if let Some(ref lease) = entry.lease {
                    if lease.is_expired(now_ms) {
                        entry.state = TaskState::Queued;
                        entry.lease = None;
                        reaped += 1;
                    }
                }
            }
        }
        reaped
    }

    pub fn dequeue_and_lease(
        &mut self,
        worker_id: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<Option<(TaskItem, TaskLease)>, QueueError> {
        self.reap_expired(now_ms);
        let best_id = self
            .entries
            .values()
            .filter(|e| e.state == TaskState::Queued)
            .min_by_key(|e| {
                // intentional bug: reverses created_at_ms (LIFO instead of FIFO)
                (Reverse(e.item.priority.weight()), Reverse(e.item.created_at_ms), e.seq)
            })
            .map(|e| e.item.id.clone());

        let Some(id) = best_id else {
            return Ok(None);
        };
        let entry = self.entries.get_mut(&id).ok_or_else(|| QueueError::UnknownTask(id.clone()))?;
        let epoch = entry.next_epoch;
        entry.next_epoch += 1;
        entry.item.attempts += 1;
        let lease = TaskLease::new(worker_id, epoch, now_ms, ttl_ms)?;
        entry.lease = Some(lease.clone());
        entry.state = TaskState::Leased;
        Ok(Some((entry.item.clone(), lease)))
    }

    pub fn complete(&mut self, task_id: &str, epoch: u64, now_ms: u64) -> Result<(), QueueError> {
        let entry = self
            .entries
            .get_mut(task_id)
            .ok_or_else(|| QueueError::UnknownTask(task_id.to_string()))?;
        let Some(ref lease) = entry.lease else {
            return Err(QueueError::NotLeased(task_id.to_string()));
        };
        // intentional bug: ignores epoch fencing and expiry checks
        let _ = (epoch, now_ms, lease);
        entry.state = TaskState::Completed;
        entry.lease = None;
        Ok(())
    }

    pub fn stats(&self) -> ScheduledStats {
        let mut out = ScheduledStats {
            queued: 0,
            leased: 0,
            completed: 0,
        };
        for e in self.entries.values() {
            match e.state {
                TaskState::Queued => out.queued += 1,
                TaskState::Leased => out.leased += 1,
                TaskState::Completed => out.completed += 1,
                TaskState::Cancelled => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use task_model::TaskPriority;

    use super::*;

    #[test]
    fn test_fifo_tie_breaking_same_priority() {
        let mut sched = FairScheduler::new();
        sched.enqueue(TaskItem::new("t1", "q", TaskPriority::Normal, 100, 64).unwrap()).unwrap();
        sched.enqueue(TaskItem::new("t2", "q", TaskPriority::Normal, 200, 64).unwrap()).unwrap();
        let (first, _) = sched.dequeue_and_lease("w1", 300, 1000).unwrap().unwrap();
        assert_eq!(first.id, "t1");
    }

    #[test]
    fn test_stale_epoch_fenced_after_reap() {
        let mut sched = FairScheduler::new();
        sched.enqueue(TaskItem::new("t1", "q", TaskPriority::High, 10, 32).unwrap()).unwrap();
        let (_, lease1) = sched.dequeue_and_lease("w1", 100, 50).unwrap().unwrap();
        let (_, lease2) = sched.dequeue_and_lease("w2", 160, 100).unwrap().unwrap();
        assert_ne!(lease1.epoch, lease2.epoch);
        let err = sched.complete("t1", lease1.epoch, 170).unwrap_err();
        assert!(matches!(err, QueueError::StaleLeaseEpoch { .. }));
        sched.complete("t1", lease2.epoch, 170).unwrap();
    }
}
""",
    "crates/task-store/Cargo.toml": """[package]
name = "task-store"
version.workspace = true
edition.workspace = true

[dependencies]
task-model = { path = "../task-model" }

[dev-dependencies]
task-queue = { path = "../task-queue" }
""",
    "crates/task-store/src/lib.rs": """//! Atomic batch journal and compact snapshot export.

pub mod journal;
pub mod snapshot;

pub use journal::{AtomicJournal, CommitReceipt, JournalOp, JournalRecord};
pub use snapshot::{JournalSnapshot, build_snapshot};
""",
    "crates/task-store/src/journal.rs": """use std::collections::BTreeMap;

use task_model::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalOp {
    pub task_id: String,
    pub action: String,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecord {
    pub seq: u64,
    pub batch_id: String,
    pub op: JournalOp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitReceipt {
    pub batch_id: String,
    pub first_seq: u64,
    pub count: usize,
    pub payload_digest: u64,
}

#[derive(Debug, Default)]
pub struct AtomicJournal {
    records: Vec<JournalRecord>,
    idempotency_index: BTreeMap<String, CommitReceipt>,
    next_seq: u64,
}

fn digest_ops(ops: &[JournalOp]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for op in ops {
        for b in op.task_id.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        for b in op.action.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= u64::from(op.weight);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl AtomicJournal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn records(&self) -> &[JournalRecord] {
        &self.records
    }

    pub fn idempotent_batch_count(&self) -> usize {
        self.idempotency_index.len()
    }

    pub fn commit_batch(
        &mut self,
        batch_id: &str,
        idempotency_key: Option<&str>,
        ops: Vec<JournalOp>,
    ) -> Result<CommitReceipt, StoreError> {
        if batch_id.trim().is_empty() {
            return Err(StoreError::InvalidOperation("batch_id cannot be empty".into()));
        }
        if ops.is_empty() {
            return Err(StoreError::EmptyBatch);
        }
        let digest = digest_ops(&ops);
        let _ = (idempotency_key, digest);
        // intentional bug: mutates self.records before validating all ops, and skips idempotency check
        let first_seq = self.next_seq + 1;
        let count = ops.len();
        for op in ops {
            if op.task_id.trim().is_empty() || op.action.trim().is_empty() || op.weight == 0 {
                return Err(StoreError::InvalidOperation("invalid journal op".into()));
            }
            self.next_seq += 1;
            self.records.push(JournalRecord {
                seq: self.next_seq,
                batch_id: batch_id.to_string(),
                op,
            });
        }
        Ok(CommitReceipt {
            batch_id: batch_id.to_string(),
            first_seq,
            count,
            payload_digest: digest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_batch_rollback_on_partial_invalid_op() {
        let mut j = AtomicJournal::new();
        let ops = vec![
            JournalOp { task_id: "t1".into(), action: "enqueue".into(), weight: 2 },
            JournalOp { task_id: "t2".into(), action: "bad".into(), weight: 0 },
        ];
        assert!(j.commit_batch("b1", Some("k1"), ops).is_err());
        assert!(j.records().is_empty(), "Partial invalid batch must roll back cleanly");
    }

    #[test]
    fn test_batch_idempotency_replay_and_conflict() {
        let mut j = AtomicJournal::new();
        let ops = vec![JournalOp { task_id: "t1".into(), action: "enqueue".into(), weight: 3 }];
        let r1 = j.commit_batch("b1", Some("idem-1"), ops.clone()).unwrap();
        let r2 = j.commit_batch("b1", Some("idem-1"), ops).unwrap();
        assert_eq!(r1, r2);
        assert_eq!(j.records().len(), 1);

        let conflict_ops = vec![JournalOp { task_id: "t1".into(), action: "cancel".into(), weight: 3 }];
        let err = j.commit_batch("b2", Some("idem-1"), conflict_ops).unwrap_err();
        assert!(matches!(err, StoreError::IdempotencyConflict(_)));
    }
}
""",
    "crates/task-store/src/snapshot.rs": """use std::collections::BTreeMap;

use crate::journal::JournalRecord;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSnapshot {
    pub total_records: usize,
    pub total_weight: u64,
    pub counts_by_action: BTreeMap<String, usize>,
}

pub fn build_snapshot(records: &[JournalRecord]) -> JournalSnapshot {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_weight = 0u64;
    for rec in records {
        *counts.entry(rec.op.action.clone()).or_insert(0) += 1;
        total_weight += u64::from(rec.op.weight);
    }
    JournalSnapshot {
        total_records: records.len(),
        total_weight,
        counts_by_action: counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::JournalOp;

    #[test]
    fn test_snapshot_aggregates_actions() {
        let recs = vec![
            JournalRecord {
                seq: 1,
                batch_id: "b1".into(),
                op: JournalOp { task_id: "t1".into(), action: "enqueue".into(), weight: 2 },
            },
            JournalRecord {
                seq: 2,
                batch_id: "b1".into(),
                op: JournalOp { task_id: "t2".into(), action: "complete".into(), weight: 3 },
            },
        ];
        let snap = build_snapshot(&recs);
        assert_eq!(snap.total_records, 2);
        assert_eq!(snap.total_weight, 5);
        assert_eq!(snap.counts_by_action.get("enqueue"), Some(&1));
    }
}
""",
    "crates/task-store/tests/integration_tests.rs": """use task_store::{AtomicJournal, JournalOp, build_snapshot};

#[test]
fn test_store_commit_and_snapshot_roundtrip() {
    let mut j = AtomicJournal::new();
    let ops = vec![
        JournalOp { task_id: "a".into(), action: "enqueue".into(), weight: 1 },
        JournalOp { task_id: "b".into(), action: "enqueue".into(), weight: 4 },
    ];
    let receipt = j.commit_batch("batch-init", None, ops).unwrap();
    assert_eq!(receipt.first_seq, 1);
    assert_eq!(receipt.count, 2);
    let snap = build_snapshot(j.records());
    assert_eq!(snap.total_weight, 5);
}

#[test]
fn test_store_rejects_empty_batch() {
    let mut j = AtomicJournal::new();
    assert!(j.commit_batch("b-empty", None, Vec::new()).is_err());
}
""",
    "packages/web/package.json": """{
  "name": "taskflow-web",
  "version": "0.3.0",
  "type": "module",
  "scripts": {
    "test": "node --test test/status_codec.test.js"
  }
}
""",
    "packages/web/src/status_codec.js": """const STATUS_MAP = {
  QUEUED: "queued",
  LEASED: "active",
  COMPLETED: "completed",
  CANCELLED: "cancelled",
  LEASE_EXPIRED: "active", // intentional bug: should map to "expired"
};

export function normalizeStatus(rawCode) {
  const key = String(rawCode || "").trim().toUpperCase();
  return STATUS_MAP[key] || "unknown";
}

export function isTerminalStatus(rawCode) {
  const norm = normalizeStatus(rawCode);
  return norm === "completed" || norm === "cancelled";
}
""",
    "packages/web/test/status_codec.test.js": """import test from "node:test";
import assert from "node:assert/strict";
import { isTerminalStatus, normalizeStatus } from "../src/status_codec.js";

test("normalizes core task statuses", () => {
  assert.equal(normalizeStatus("QUEUED"), "queued");
  assert.equal(normalizeStatus("COMPLETED"), "completed");
  assert.equal(isTerminalStatus("CANCELLED"), true);
});

test("normalizes lease expiry and fenced statuses", () => {
  assert.equal(normalizeStatus("LEASE_EXPIRED"), "expired");
  assert.equal(normalizeStatus("LEASE_FENCED"), "fenced");
});
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
