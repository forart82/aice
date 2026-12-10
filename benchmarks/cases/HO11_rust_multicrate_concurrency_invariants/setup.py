#!/usr/bin/env python3
"""Materialize the self-contained std-only multi-crate Rust `jobgrid` repository."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 14


FILES: dict[str, str] = {
    "Cargo.toml": """\
[workspace]
members = [
    "crates/jobgrid-types",
    "crates/jobgrid-quota",
    "crates/jobgrid-lease",
    "crates/jobgrid-coord",
]
resolver = "2"

[workspace.package]
version = "0.4.0"
edition = "2021"
""",
    "crates/jobgrid-types/Cargo.toml": """\
[package]
name = "jobgrid-types"
version.workspace = true
edition.workspace = true

[dependencies]
""",
    "crates/jobgrid-types/src/lib.rs": """\
//! Core domain types, error definitions, and invariant audit reports for `jobgrid`.

pub mod job;
pub mod metrics;

pub use job::{JobRecord, JobSpec, JobState, LeaseRecord, RetryPolicy};
pub use metrics::{
    AuditReport, AuditViolation, CoordinatorMetrics, ShardSnapshot, TenantSnapshot,
};

use std::fmt;

pub type JobId = u64;
pub type ShardId = usize;
pub type Tick = u64;
pub type FencingToken = u64;
pub type WorkerId = String;
pub type TenantId = String;

/// Unified error type shared across all `jobgrid` crates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridError {
    InvalidInput(String),
    UnknownTenant(String),
    InvalidShard {
        shard_id: ShardId,
        shard_count: usize,
    },
    JobNotFound(JobId),
    InvalidJobState {
        job_id: JobId,
        expected: &'static str,
        actual: JobState,
    },
    RateLimited {
        tenant: String,
        retry_after_ticks: Tick,
    },
    InFlightLimitExceeded {
        tenant: String,
        limit: usize,
    },
    NoActiveLease(JobId),
    LeaseExpired {
        job_id: JobId,
        expired_at: Tick,
        now: Tick,
    },
    StaleFencingToken {
        job_id: JobId,
        expected: FencingToken,
        got: FencingToken,
    },
    WorkerMismatch {
        job_id: JobId,
        expected: String,
        got: String,
    },
    DuplicateJobId(JobId),
    InvariantViolation(String),
}

impl fmt::Display for GridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::UnknownTenant(tenant) => write!(f, "unknown tenant: {tenant}"),
            Self::InvalidShard {
                shard_id,
                shard_count,
            } => write!(f, "invalid shard {shard_id} (total shards: {shard_count})"),
            Self::JobNotFound(id) => write!(f, "job {id} not found"),
            Self::InvalidJobState {
                job_id,
                expected,
                actual,
            } => write!(
                f,
                "job {job_id} in invalid state {actual:?} (expected {expected})"
            ),
            Self::RateLimited {
                tenant,
                retry_after_ticks,
            } => write!(
                f,
                "tenant '{tenant}' rate-limited; retry after {retry_after_ticks} ticks"
            ),
            Self::InFlightLimitExceeded { tenant, limit } => {
                write!(f, "tenant '{tenant}' exceeded in-flight limit {limit}")
            }
            Self::NoActiveLease(id) => write!(f, "job {id} has no active lease"),
            Self::LeaseExpired {
                job_id,
                expired_at,
                now,
            } => write!(
                f,
                "lease for job {job_id} expired at tick {expired_at} (now={now})"
            ),
            Self::StaleFencingToken {
                job_id,
                expected,
                got,
            } => write!(
                f,
                "stale fencing token for job {job_id}: expected {expected}, got {got}"
            ),
            Self::WorkerMismatch {
                job_id,
                expected,
                got,
            } => write!(
                f,
                "worker mismatch for job {job_id}: expected '{expected}', got '{got}'"
            ),
            Self::DuplicateJobId(id) => write!(f, "duplicate job id {id}"),
            Self::InvariantViolation(msg) => write!(f, "invariant violation: {msg}"),
        }
    }
}

impl std::error::Error for GridError {}
""",
    "crates/jobgrid-types/src/job.rs": """\
//! Job lifecycle models, retry backoff calculation, and lease records.

use crate::{FencingToken, GridError, JobId, ShardId, TenantId, Tick, WorkerId};

/// Lifecycle state of a job within a shard queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobState {
    Queued,
    Leased,
    Completed,
    DeadLetter,
    Cancelled,
}

impl JobState {
    /// Returns `true` if the job can no longer be dispatched or mutated.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::DeadLetter | Self::Cancelled)
    }
}

/// Deterministic exponential backoff policy with capped retry delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_backoff_ticks: Tick,
    pub max_backoff_ticks: Tick,
}

impl RetryPolicy {
    /// Validates and constructs a retry policy.
    pub fn new(
        max_attempts: u32,
        base_backoff_ticks: Tick,
        max_backoff_ticks: Tick,
    ) -> Result<Self, GridError> {
        if max_attempts == 0 {
            return Err(GridError::InvalidInput(
                "max_attempts must be >= 1".to_string(),
            ));
        }
        if max_backoff_ticks < base_backoff_ticks {
            return Err(GridError::InvalidInput(
                "max_backoff_ticks must be >= base_backoff_ticks".to_string(),
            ));
        }
        Ok(Self {
            max_attempts,
            base_backoff_ticks,
            max_backoff_ticks,
        })
    }

    /// Computes backoff delay in ticks after `completed_attempts` failures/expiries.
    pub fn backoff_for_attempt(&self, completed_attempts: u32) -> Tick {
        if completed_attempts == 0 {
            return 0;
        }
        let shift = (completed_attempts - 1).min(62);
        let factor = 1u64.checked_shl(shift).unwrap_or(u64::MAX);
        self.base_backoff_ticks
            .saturating_mul(factor)
            .min(self.max_backoff_ticks)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_backoff_ticks: 5,
            max_backoff_ticks: 60,
        }
    }
}

/// Specification submitted by a caller to enqueue a new job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub tenant: TenantId,
    pub payload: String,
    pub priority: u8,
    pub retry_policy: RetryPolicy,
    pub preferred_shard: Option<ShardId>,
}

impl JobSpec {
    /// Creates a new job specification with default retry policy.
    pub fn new(tenant: impl Into<String>, payload: impl Into<String>) -> Self {
        Self {
            tenant: tenant.into(),
            payload: payload.into(),
            priority: 100,
            retry_policy: RetryPolicy::default(),
            preferred_shard: None,
        }
    }

    /// Overrides the scheduling priority (higher value = dispatched first).
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    /// Overrides the retry policy.
    pub fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    /// Pins submission to a specific shard index.
    pub fn with_preferred_shard(mut self, shard: ShardId) -> Self {
        self.preferred_shard = Some(shard);
        self
    }

    /// Validates basic fields prior to enqueue.
    pub fn validate(&self) -> Result<(), GridError> {
        if self.tenant.trim().is_empty() {
            return Err(GridError::InvalidInput(
                "tenant must be non-empty".to_string(),
            ));
        }
        if self.payload.is_empty() {
            return Err(GridError::InvalidInput(
                "payload must be non-empty".to_string(),
            ));
        }
        if self.retry_policy.max_attempts == 0 {
            return Err(GridError::InvalidInput(
                "retry_policy.max_attempts must be >= 1".to_string(),
            ));
        }
        if self.retry_policy.max_backoff_ticks < self.retry_policy.base_backoff_ticks {
            return Err(GridError::InvalidInput(
                "retry_policy.max_backoff_ticks < base_backoff_ticks".to_string(),
            ));
        }
        Ok(())
    }
}

/// Active exclusive lease held by a worker over a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRecord {
    pub job_id: JobId,
    pub shard_id: ShardId,
    pub tenant: TenantId,
    pub worker_id: WorkerId,
    pub fencing_token: FencingToken,
    pub issued_at: Tick,
    pub expires_at: Tick,
}

impl LeaseRecord {
    /// Returns `true` if the lease is expired at logical tick `now`.
    pub fn is_expired(&self, now: Tick) -> bool {
        now >= self.expires_at
    }
}

/// Full persisted record of a job stored inside a shard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: JobId,
    pub shard_id: ShardId,
    pub tenant: TenantId,
    pub payload: String,
    pub priority: u8,
    pub state: JobState,
    pub attempts: u32,
    pub retry_policy: RetryPolicy,
    pub submitted_at: Tick,
    pub ready_at: Tick,
    pub last_error: Option<String>,
    pub last_fencing_token: FencingToken,
}

impl JobRecord {
    /// Constructs a freshly queued job record.
    pub fn new_queued(id: JobId, shard_id: ShardId, spec: JobSpec, now: Tick) -> Self {
        Self {
            id,
            shard_id,
            tenant: spec.tenant,
            payload: spec.payload,
            priority: spec.priority,
            state: JobState::Queued,
            attempts: 0,
            retry_policy: spec.retry_policy,
            submitted_at: now,
            ready_at: now,
            last_error: None,
            last_fencing_token: 0,
        }
    }

    /// Returns `true` if the job is queued and ready to run at `now`.
    pub fn is_ready(&self, now: Tick) -> bool {
        self.state == JobState::Queued && self.ready_at <= now
    }
}
""",
    "crates/jobgrid-types/src/metrics.rs": """\
//! Metrics snapshots and invariant audit reporting structures.

use crate::{JobId, ShardId, TenantId, Tick};

/// Point-in-time counters for a single shard queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardSnapshot {
    pub shard_id: ShardId,
    pub queued_count: usize,
    pub ready_count: usize,
    pub delayed_count: usize,
    pub leased_count: usize,
    pub completed_count: usize,
    pub dead_letter_count: usize,
    pub cancelled_count: usize,
}

/// Point-in-time quota and concurrency state for a single tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantSnapshot {
    pub tenant: TenantId,
    pub available_tokens: u64,
    pub burst_capacity: u64,
    pub in_flight: usize,
    pub max_in_flight: usize,
}

/// Aggregate coordinator metrics snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinatorMetrics {
    pub now: Tick,
    pub active_leases: usize,
    pub total_jobs: usize,
    pub shards: Vec<ShardSnapshot>,
    pub tenants: Vec<TenantSnapshot>,
}

/// Specific invariant violation detected by `JobCoordinator::audit_invariants`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditViolation {
    TenantInFlightMismatch {
        tenant: TenantId,
        limiter_count: usize,
        active_lease_count: usize,
    },
    ShardIndexMismatch {
        job_id: JobId,
        mapped_shard: ShardId,
        actual_shard: Option<ShardId>,
    },
    OrphanLease {
        job_id: JobId,
    },
    LeasedJobMissingLease {
        job_id: JobId,
    },
    FencingTokenMismatch {
        job_id: JobId,
        lease_token: u64,
        job_token: u64,
    },
    ShardCounterMismatch {
        shard_id: ShardId,
        field: &'static str,
        recorded: usize,
        actual: usize,
    },
}

/// Structured result of an invariant audit pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditReport {
    pub violations: Vec<AuditViolation>,
}

impl AuditReport {
    /// Returns `true` when zero invariant violations were observed.
    pub fn is_clean(&self) -> bool {
        self.violations.is_empty()
    }
}
""",
    "crates/jobgrid-quota/Cargo.toml": """\
[package]
name = "jobgrid-quota"
version.workspace = true
edition.workspace = true

[dependencies]
jobgrid-types = { path = "../jobgrid-types" }
""",
    "crates/jobgrid-quota/src/lib.rs": """\
//! Deterministic token-bucket rate limiter and tenant in-flight concurrency tracker.

pub mod bucket;
pub mod limiter;

pub use bucket::TokenBucket;
pub use limiter::ShardedRateLimiter;

use jobgrid_types::GridError;

/// Rate and concurrency limits configured for a single tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TenantConfig {
    /// Number of tokens added per `refill_window_ticks`.
    pub refill_numerator: u64,
    /// Number of ticks per refill window (must be >= 1).
    pub refill_window_ticks: u64,
    /// Maximum burst token capacity (must be >= 1).
    pub burst_capacity: u64,
    /// Maximum simultaneously leased jobs for this tenant (must be >= 1).
    pub max_in_flight: usize,
}

impl TenantConfig {
    /// Validates and constructs a tenant configuration.
    pub fn new(
        refill_numerator: u64,
        refill_window_ticks: u64,
        burst_capacity: u64,
        max_in_flight: usize,
    ) -> Result<Self, GridError> {
        if refill_window_ticks == 0 {
            return Err(GridError::InvalidInput(
                "refill_window_ticks must be >= 1".to_string(),
            ));
        }
        if burst_capacity == 0 {
            return Err(GridError::InvalidInput(
                "burst_capacity must be >= 1".to_string(),
            ));
        }
        if max_in_flight == 0 {
            return Err(GridError::InvalidInput(
                "max_in_flight must be >= 1".to_string(),
            ));
        }
        Ok(Self {
            refill_numerator,
            refill_window_ticks,
            burst_capacity,
            max_in_flight,
        })
    }
}
""",
    "crates/jobgrid-quota/src/bucket.rs": """\
//! Deterministic tick-based integer token bucket.

use jobgrid_types::{GridError, Tick};

/// Integer token bucket driven by an external logical clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenBucket {
    refill_numerator: u64,
    refill_window_ticks: u64,
    burst_capacity: u64,
    tokens: u64,
    last_refill_tick: Tick,
}

impl TokenBucket {
    /// Creates a new token bucket starting full at `burst_capacity`.
    pub fn new(
        refill_numerator: u64,
        refill_window_ticks: u64,
        burst_capacity: u64,
        initial_tick: Tick,
    ) -> Result<Self, GridError> {
        if refill_window_ticks == 0 {
            return Err(GridError::InvalidInput(
                "refill_window_ticks must be >= 1".to_string(),
            ));
        }
        if burst_capacity == 0 {
            return Err(GridError::InvalidInput(
                "burst_capacity must be >= 1".to_string(),
            ));
        }
        Ok(Self {
            refill_numerator,
            refill_window_ticks,
            burst_capacity,
            tokens: burst_capacity,
            last_refill_tick: initial_tick,
        })
    }

    /// Advances the bucket clock to `now` and credits newly accrued tokens.
    pub fn refill(&mut self, now: Tick) {
        let elapsed = now - self.last_refill_tick;
        let added = (elapsed.saturating_mul(self.refill_numerator)) / self.refill_window_ticks;
        self.tokens = self.tokens.saturating_add(added).min(self.burst_capacity);
        self.last_refill_tick = now;
    }

    /// Attempts to consume `cost` tokens at tick `now`.
    /// Returns `Ok(())` if available, or `Err(retry_after_ticks)` if throttled.
    pub fn try_consume(&mut self, cost: u64, now: Tick) -> Result<(), Tick> {
        self.refill(now);
        if self.tokens >= cost {
            self.tokens -= cost;
            Ok(())
        } else {
            Err(self.ticks_until_available(cost))
        }
    }

    /// Computes the minimum number of ticks from the current bucket state until `cost`
    /// tokens will be available.
    pub fn ticks_until_available(&self, cost: u64) -> Tick {
        if self.tokens >= cost {
            return 0;
        }
        if self.refill_numerator == 0 {
            return Tick::MAX;
        }
        let deficit = cost - self.tokens;
        let numerator = deficit.saturating_mul(self.refill_window_ticks);
        numerator.div_ceil(self.refill_numerator)
    }

    /// Refills up to `now` and returns currently available tokens.
    pub fn available(&mut self, now: Tick) -> u64 {
        self.refill(now);
        self.tokens
    }

    /// Returns currently stored tokens without advancing the clock.
    pub fn available_snapshot(&self) -> u64 {
        self.tokens
    }

    /// Returns the configured burst capacity.
    pub fn burst_capacity(&self) -> u64 {
        self.burst_capacity
    }

    /// Returns the last tick at which refill ran.
    pub fn last_refill_tick(&self) -> Tick {
        self.last_refill_tick
    }
}
""",
    "crates/jobgrid-quota/src/limiter.rs": """\
//! Thread-safe per-tenant rate limiter and in-flight concurrency tracker.

use std::collections::HashMap;
use std::sync::Mutex;

use jobgrid_types::{GridError, TenantSnapshot, Tick};

use crate::{TenantConfig, TokenBucket};

#[derive(Debug, Clone)]
struct TenantState {
    config: TenantConfig,
    bucket: TokenBucket,
    in_flight: usize,
}

/// Coordinates per-tenant rate limiting and in-flight lease concurrency caps.
#[derive(Debug, Default)]
pub struct ShardedRateLimiter {
    tenants: Mutex<HashMap<String, TenantState>>,
}

impl ShardedRateLimiter {
    /// Creates an empty rate limiter.
    pub fn new() -> Self {
        Self {
            tenants: Mutex::new(HashMap::new()),
        }
    }

    /// Registers or replaces a tenant's rate and concurrency configuration.
    pub fn register_tenant(
        &self,
        tenant: impl Into<String>,
        config: TenantConfig,
        now: Tick,
    ) -> Result<(), GridError> {
        let name = tenant.into();
        if name.trim().is_empty() {
            return Err(GridError::InvalidInput(
                "tenant name must be non-empty".to_string(),
            ));
        }
        let bucket = TokenBucket::new(
            config.refill_numerator,
            config.refill_window_ticks,
            config.burst_capacity,
            now,
        )?;
        let mut guard = self.tenants.lock().expect("limiter mutex poisoned");
        let existing_in_flight = guard.get(&name).map_or(0, |s| s.in_flight);
        guard.insert(
            name,
            TenantState {
                config,
                bucket,
                in_flight: existing_in_flight,
            },
        );
        Ok(())
    }

    /// Returns `true` if `tenant` has been registered.
    pub fn contains_tenant(&self, tenant: &str) -> bool {
        let guard = self.tenants.lock().expect("limiter mutex poisoned");
        guard.contains_key(tenant)
    }

    /// Attempts to reserve both a rate-limit token and an in-flight concurrency slot.
    pub fn try_acquire(&self, tenant: &str, now: Tick) -> Result<(), GridError> {
        let mut guard = self.tenants.lock().expect("limiter mutex poisoned");
        let state = guard
            .get_mut(tenant)
            .ok_or_else(|| GridError::UnknownTenant(tenant.to_string()))?;

        if let Err(retry_after_ticks) = state.bucket.try_consume(1, now) {
            return Err(GridError::RateLimited {
                tenant: tenant.to_string(),
                retry_after_ticks,
            });
        }
        if state.in_flight >= state.config.max_in_flight {
            return Err(GridError::InFlightLimitExceeded {
                tenant: tenant.to_string(),
                limit: state.config.max_in_flight,
            });
        }

        state.in_flight += 1;
        Ok(())
    }

    /// Releases one in-flight concurrency slot for `tenant` and returns the remaining count.
    pub fn release_in_flight(&self, tenant: &str) -> Result<usize, GridError> {
        let mut guard = self.tenants.lock().expect("limiter mutex poisoned");
        let state = guard
            .get_mut(tenant)
            .ok_or_else(|| GridError::UnknownTenant(tenant.to_string()))?;

        state.in_flight = state.in_flight.saturating_sub(1);
        Ok(state.in_flight)
    }

    /// Returns the current number of active in-flight leases accounted for `tenant`.
    pub fn in_flight(&self, tenant: &str) -> Result<usize, GridError> {
        let guard = self.tenants.lock().expect("limiter mutex poisoned");
        let state = guard
            .get(tenant)
            .ok_or_else(|| GridError::UnknownTenant(tenant.to_string()))?;
        Ok(state.in_flight)
    }

    /// Captures a point-in-time snapshot for a single tenant at `now`.
    pub fn snapshot_tenant(&self, tenant: &str, now: Tick) -> Result<TenantSnapshot, GridError> {
        let mut guard = self.tenants.lock().expect("limiter mutex poisoned");
        let state = guard
            .get_mut(tenant)
            .ok_or_else(|| GridError::UnknownTenant(tenant.to_string()))?;
        let available_tokens = state.bucket.available(now);
        Ok(TenantSnapshot {
            tenant: tenant.to_string(),
            available_tokens,
            burst_capacity: state.config.burst_capacity,
            in_flight: state.in_flight,
            max_in_flight: state.config.max_in_flight,
        })
    }

    /// Captures sorted snapshots for all registered tenants at `now`.
    pub fn snapshot_all(&self, now: Tick) -> Vec<TenantSnapshot> {
        let mut guard = self.tenants.lock().expect("limiter mutex poisoned");
        let mut names: Vec<String> = guard.keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .filter_map(|name| {
                let state = guard.get_mut(&name)?;
                let available_tokens = state.bucket.available(now);
                Some(TenantSnapshot {
                    tenant: name,
                    available_tokens,
                    burst_capacity: state.config.burst_capacity,
                    in_flight: state.in_flight,
                    max_in_flight: state.config.max_in_flight,
                })
            })
            .collect()
    }
}
""",
    "crates/jobgrid-quota/tests/quota_tests.rs": """\
use jobgrid_quota::{ShardedRateLimiter, TenantConfig, TokenBucket};
use jobgrid_types::GridError;

#[test]
fn token_bucket_burst_and_basic_refill() {
    let mut bucket = TokenBucket::new(2, 10, 4, 0).expect("valid bucket");
    assert_eq!(bucket.available(0), 4);
    for _ in 0..4 {
        assert!(bucket.try_consume(1, 0).is_ok());
    }
    assert!(bucket.try_consume(1, 0).is_err());
    assert_eq!(bucket.available(10), 2);
    assert_eq!(bucket.available(30), 4);
}

#[test]
fn limiter_enforces_in_flight_limit() {
    let limiter = ShardedRateLimiter::new();
    let cfg = TenantConfig::new(10, 1, 10, 2).expect("valid config");
    limiter.register_tenant("alpha", cfg, 0).expect("register");

    assert!(limiter.try_acquire("alpha", 0).is_ok());
    assert!(limiter.try_acquire("alpha", 0).is_ok());
    assert_eq!(
        limiter.try_acquire("alpha", 0),
        Err(GridError::InFlightLimitExceeded {
            tenant: "alpha".to_string(),
            limit: 2,
        })
    );
    assert_eq!(limiter.release_in_flight("alpha").expect("release"), 1);
    assert!(limiter.try_acquire("alpha", 0).is_ok());
}

#[test]
fn token_bucket_preserves_fractional_refill_under_frequent_polling() {
    let mut bucket = TokenBucket::new(3, 10, 5, 0).expect("valid bucket");
    for _ in 0..5 {
        bucket.try_consume(1, 0).expect("drain burst");
    }
    assert_eq!(bucket.available(0), 0);

    // Polling every single tick should still accumulate 3 tokens over 10 ticks.
    for tick in 1..=10 {
        let _ = bucket.available(tick);
    }
    assert_eq!(bucket.available(10), 3);
}

#[test]
fn release_in_flight_rejects_underflow_on_zero() {
    let limiter = ShardedRateLimiter::new();
    let cfg = TenantConfig::new(5, 1, 5, 2).expect("valid config");
    limiter.register_tenant("beta", cfg, 0).expect("register");

    let err = limiter.release_in_flight("beta");
    assert!(
        matches!(err, Err(GridError::InvariantViolation(_))),
        "expected InvariantViolation on zero release, got {err:?}"
    );
}
""",
    "crates/jobgrid-lease/Cargo.toml": """\
[package]
name = "jobgrid-lease"
version.workspace = true
edition.workspace = true

[dependencies]
jobgrid-types = { path = "../jobgrid-types" }
""",
    "crates/jobgrid-lease/src/lib.rs": """\
//! Lease table management and priority/backoff shard queues.

pub mod shard;
pub mod store;

pub use shard::ShardQueue;
pub use store::LeaseTable;

use jobgrid_types::{GridError, Tick};

/// TTL settings applied when issuing and renewing job leases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseConfig {
    pub default_ttl_ticks: Tick,
    pub max_ttl_ticks: Tick,
}

impl LeaseConfig {
    /// Validates and constructs lease configuration.
    pub fn new(default_ttl_ticks: Tick, max_ttl_ticks: Tick) -> Result<Self, GridError> {
        if default_ttl_ticks == 0 {
            return Err(GridError::InvalidInput(
                "default_ttl_ticks must be >= 1".to_string(),
            ));
        }
        if max_ttl_ticks < default_ttl_ticks {
            return Err(GridError::InvalidInput(
                "max_ttl_ticks must be >= default_ttl_ticks".to_string(),
            ));
        }
        Ok(Self {
            default_ttl_ticks,
            max_ttl_ticks,
        })
    }
}

impl Default for LeaseConfig {
    fn default() -> Self {
        Self {
            default_ttl_ticks: 10,
            max_ttl_ticks: 60,
        }
    }
}
""",
    "crates/jobgrid-lease/src/store.rs": """\
//! Active lease table with fencing token tracking and expiration reaping.

use std::collections::HashMap;

use jobgrid_types::{FencingToken, GridError, JobId, LeaseRecord, ShardId, Tick};

use crate::LeaseConfig;

/// Tracks active worker leases across all shards.
#[derive(Debug)]
pub struct LeaseTable {
    config: LeaseConfig,
    active: HashMap<JobId, LeaseRecord>,
}

impl LeaseTable {
    /// Constructs a new lease table with the given TTL bounds.
    pub fn new(config: LeaseConfig) -> Self {
        Self {
            config,
            active: HashMap::new(),
        }
    }

    /// Returns the configured lease TTL settings.
    pub fn config(&self) -> LeaseConfig {
        self.config
    }

    /// Issues a new active lease for `job_id`.
    pub fn issue(
        &mut self,
        job_id: JobId,
        shard_id: ShardId,
        tenant: String,
        worker_id: String,
        now: Tick,
    ) -> Result<LeaseRecord, GridError> {
        if worker_id.trim().is_empty() {
            return Err(GridError::InvalidInput(
                "worker_id must be non-empty".to_string(),
            ));
        }
        if self.active.contains_key(&job_id) {
            return Err(GridError::InvariantViolation(format!(
                "job {job_id} already has an active lease"
            )));
        }

        let fencing_token = self
            .active
            .get(&job_id)
            .map_or(1, |prev| prev.fencing_token + 1);
        let record = LeaseRecord {
            job_id,
            shard_id,
            tenant,
            worker_id,
            fencing_token,
            issued_at: now,
            expires_at: now.saturating_add(self.config.default_ttl_ticks),
        };
        self.active.insert(job_id, record.clone());
        Ok(record)
    }

    /// Extends an active lease's expiration time if the caller holds the valid fencing token.
    pub fn renew(
        &mut self,
        job_id: JobId,
        worker_id: &str,
        token: FencingToken,
        requested_ttl: Tick,
        now: Tick,
    ) -> Result<LeaseRecord, GridError> {
        if requested_ttl == 0 {
            return Err(GridError::InvalidInput(
                "requested_ttl must be >= 1".to_string(),
            ));
        }
        let lease = self
            .active
            .get_mut(&job_id)
            .ok_or(GridError::NoActiveLease(job_id))?;

        if token > lease.fencing_token {
            return Err(GridError::StaleFencingToken {
                job_id,
                expected: lease.fencing_token,
                got: token,
            });
        }
        if lease.worker_id != worker_id {
            return Err(GridError::WorkerMismatch {
                job_id,
                expected: lease.worker_id.clone(),
                got: worker_id.to_string(),
            });
        }

        let clamped_ttl = requested_ttl.min(self.config.max_ttl_ticks);
        lease.expires_at = now.saturating_add(clamped_ttl);
        Ok(lease.clone())
    }

    /// Validates an active lease and removes it on completion or nack.
    pub fn take_validated(
        &mut self,
        job_id: JobId,
        worker_id: &str,
        token: FencingToken,
        _now: Tick,
    ) -> Result<LeaseRecord, GridError> {
        let lease = self
            .active
            .get(&job_id)
            .ok_or(GridError::NoActiveLease(job_id))?;

        if lease.fencing_token != token {
            return Err(GridError::StaleFencingToken {
                job_id,
                expected: lease.fencing_token,
                got: token,
            });
        }
        if lease.worker_id != worker_id {
            return Err(GridError::WorkerMismatch {
                job_id,
                expected: lease.worker_id.clone(),
                got: worker_id.to_string(),
            });
        }

        Ok(self
            .active
            .remove(&job_id)
            .expect("lease checked immediately above"))
    }

    /// Forcefully revokes an active lease if present (used on job cancellation).
    pub fn revoke(&mut self, job_id: JobId) -> Option<LeaseRecord> {
        self.active.remove(&job_id)
    }

    /// Removes and returns all leases whose `expires_at <= now`, sorted by `job_id`.
    pub fn reap_expired(&mut self, now: Tick) -> Vec<LeaseRecord> {
        let mut expired_ids: Vec<JobId> = self
            .active
            .iter()
            .filter_map(|(&id, rec)| if rec.is_expired(now) { Some(id) } else { None })
            .collect();
        expired_ids.sort_unstable();
        expired_ids
            .into_iter()
            .filter_map(|id| self.active.remove(&id))
            .collect()
    }

    /// Returns a cloned active lease for `job_id`, if any.
    pub fn get(&self, job_id: JobId) -> Option<LeaseRecord> {
        self.active.get(&job_id).cloned()
    }

    /// Returns all active leases sorted by `job_id`.
    pub fn all_active(&self) -> Vec<LeaseRecord> {
        let mut out: Vec<LeaseRecord> = self.active.values().cloned().collect();
        out.sort_by_key(|r| r.job_id);
        out
    }

    /// Returns total number of active leases.
    pub fn len(&self) -> usize {
        self.active.len()
    }

    /// Returns `true` if no active leases exist.
    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }
}
""",
    "crates/jobgrid-lease/src/shard.rs": """\
//! Per-shard job storage, priority dispatch ordering, backoff handling, and work stealing.

use std::cmp::Reverse;
use std::collections::HashMap;

use jobgrid_types::{
    AuditViolation, FencingToken, GridError, JobId, JobRecord, JobState, ShardId, ShardSnapshot,
    Tick,
};

/// Single shard queue storing jobs and maintaining state counters.
#[derive(Debug)]
pub struct ShardQueue {
    shard_id: ShardId,
    jobs: HashMap<JobId, JobRecord>,
    queued_count: usize,
    leased_count: usize,
    completed_count: usize,
    dead_letter_count: usize,
    cancelled_count: usize,
}

impl ShardQueue {
    /// Creates an empty shard queue with identifier `shard_id`.
    pub fn new(shard_id: ShardId) -> Self {
        Self {
            shard_id,
            jobs: HashMap::new(),
            queued_count: 0,
            leased_count: 0,
            completed_count: 0,
            dead_letter_count: 0,
            cancelled_count: 0,
        }
    }

    /// Returns this shard's index.
    pub fn shard_id(&self) -> ShardId {
        self.shard_id
    }

    /// Inserts a freshly queued job into this shard.
    pub fn enqueue(&mut self, mut job: JobRecord) -> Result<(), GridError> {
        if self.jobs.contains_key(&job.id) {
            return Err(GridError::DuplicateJobId(job.id));
        }
        job.shard_id = self.shard_id;
        job.state = JobState::Queued;
        self.jobs.insert(job.id, job);
        self.queued_count += 1;
        Ok(())
    }

    /// Returns job IDs that are queued and ready at `now`, sorted by dispatch priority:
    /// highest `priority` first, then earliest `submitted_at`, then lowest `id`.
    pub fn select_ready_candidates(&self, now: Tick) -> Vec<JobId> {
        let mut ready: Vec<&JobRecord> = self.jobs.values().filter(|j| j.is_ready(now)).collect();
        ready.sort_by_key(|j| (Reverse(j.priority), j.submitted_at, j.id));
        ready.into_iter().map(|j| j.id).collect()
    }

    /// Returns a cloned job record if stored in this shard.
    pub fn get(&self, job_id: JobId) -> Option<JobRecord> {
        self.jobs.get(&job_id).cloned()
    }

    /// Returns all jobs in this shard sorted by `id`.
    pub fn all_jobs(&self) -> Vec<JobRecord> {
        let mut out: Vec<JobRecord> = self.jobs.values().cloned().collect();
        out.sort_by_key(|j| j.id);
        out
    }

    /// Transitions a `Queued` job into `Leased` and increments its attempt counter.
    pub fn mark_leased(
        &mut self,
        job_id: JobId,
        fencing_token: FencingToken,
    ) -> Result<JobRecord, GridError> {
        let job = self
            .jobs
            .get_mut(&job_id)
            .ok_or(GridError::JobNotFound(job_id))?;
        if job.state != JobState::Queued {
            return Err(GridError::InvalidJobState {
                job_id,
                expected: "Queued",
                actual: job.state,
            });
        }
        job.state = JobState::Leased;
        job.attempts += 1;
        job.last_fencing_token = fencing_token;
        self.queued_count -= 1;
        self.leased_count += 1;
        Ok(job.clone())
    }

    /// Transitions a `Leased` job into `Completed`.
    pub fn mark_completed(&mut self, job_id: JobId) -> Result<JobRecord, GridError> {
        let job = self
            .jobs
            .get_mut(&job_id)
            .ok_or(GridError::JobNotFound(job_id))?;
        if job.state != JobState::Leased {
            return Err(GridError::InvalidJobState {
                job_id,
                expected: "Leased",
                actual: job.state,
            });
        }
        job.state = JobState::Completed;
        self.leased_count -= 1;
        self.completed_count += 1;
        Ok(job.clone())
    }

    /// Transitions a `Leased` job back to `Queued` with exponential backoff,
    /// or to `DeadLetter` once `attempts >= retry_policy.max_attempts`.
    pub fn mark_retry_or_dead_letter(
        &mut self,
        job_id: JobId,
        now: Tick,
        reason: String,
    ) -> Result<JobRecord, GridError> {
        let job = self
            .jobs
            .get_mut(&job_id)
            .ok_or(GridError::JobNotFound(job_id))?;
        if job.state != JobState::Leased {
            return Err(GridError::InvalidJobState {
                job_id,
                expected: "Leased",
                actual: job.state,
            });
        }
        job.last_error = Some(reason);
        self.leased_count -= 1;
        if job.attempts >= job.retry_policy.max_attempts {
            job.state = JobState::DeadLetter;
            self.dead_letter_count += 1;
        } else {
            let delay = job.retry_policy.backoff_for_attempt(job.attempts);
            job.ready_at = now.saturating_add(delay);
            job.state = JobState::Queued;
            self.queued_count += 1;
        }
        Ok(job.clone())
    }

    /// Cancels a `Queued` or `Leased` job, returning the updated record and its previous state.
    pub fn mark_cancelled(&mut self, job_id: JobId) -> Result<(JobRecord, JobState), GridError> {
        let job = self
            .jobs
            .get_mut(&job_id)
            .ok_or(GridError::JobNotFound(job_id))?;
        let prev = job.state;
        match prev {
            JobState::Queued => {
                self.queued_count -= 1;
            }
            JobState::Leased => {
                self.leased_count -= 1;
            }
            _ => {
                return Err(GridError::InvalidJobState {
                    job_id,
                    expected: "Queued or Leased",
                    actual: prev,
                });
            }
        }
        job.state = JobState::Cancelled;
        self.cancelled_count += 1;
        Ok((job.clone(), prev))
    }

    /// Removes up to `max_count` stealable jobs from this shard.
    pub fn pop_stealable(&mut self, max_count: usize, _now: Tick) -> Vec<JobRecord> {
        if max_count == 0 {
            return Vec::new();
        }
        let mut candidates: Vec<(Reverse<u8>, Tick, JobId)> = self
            .jobs
            .values()
            .filter(|j| j.state == JobState::Queued)
            .map(|j| (Reverse(j.priority), j.submitted_at, j.id))
            .collect();
        candidates.sort_unstable();
        candidates.truncate(max_count);

        let mut stolen = Vec::with_capacity(candidates.len());
        for (_, _, id) in candidates {
            if let Some(job) = self.jobs.remove(&id) {
                stolen.push(job);
            }
        }
        stolen
    }

    /// Inserts a job stolen from another shard, updating its `shard_id` and counters.
    pub fn insert_stolen(&mut self, mut job: JobRecord) -> Result<(), GridError> {
        if job.state != JobState::Queued {
            return Err(GridError::InvalidJobState {
                job_id: job.id,
                expected: "Queued",
                actual: job.state,
            });
        }
        if self.jobs.contains_key(&job.id) {
            return Err(GridError::DuplicateJobId(job.id));
        }
        job.shard_id = self.shard_id;
        self.jobs.insert(job.id, job);
        self.queued_count += 1;
        Ok(())
    }

    /// Returns a point-in-time snapshot of counters for this shard.
    pub fn snapshot(&self, now: Tick) -> ShardSnapshot {
        let mut ready_count = 0usize;
        let mut delayed_count = 0usize;
        for job in self.jobs.values() {
            if job.state == JobState::Queued {
                if job.ready_at <= now {
                    ready_count += 1;
                } else {
                    delayed_count += 1;
                }
            }
        }
        ShardSnapshot {
            shard_id: self.shard_id,
            queued_count: self.queued_count,
            ready_count,
            delayed_count,
            leased_count: self.leased_count,
            completed_count: self.completed_count,
            dead_letter_count: self.dead_letter_count,
            cancelled_count: self.cancelled_count,
        }
    }

    /// Checks internal shard counters against actual stored job states.
    pub fn audit_counters(&self) -> Vec<AuditViolation> {
        let mut queued = 0usize;
        let mut leased = 0usize;
        let mut completed = 0usize;
        let mut dead_letter = 0usize;
        let mut cancelled = 0usize;
        for job in self.jobs.values() {
            match job.state {
                JobState::Queued => queued += 1,
                JobState::Leased => leased += 1,
                JobState::Completed => completed += 1,
                JobState::DeadLetter => dead_letter += 1,
                JobState::Cancelled => cancelled += 1,
            }
        }
        let mut violations = Vec::new();
        let checks = [
            ("queued_count", self.queued_count, queued),
            ("leased_count", self.leased_count, leased),
            ("completed_count", self.completed_count, completed),
            ("dead_letter_count", self.dead_letter_count, dead_letter),
            ("cancelled_count", self.cancelled_count, cancelled),
        ];
        for (field, recorded, actual) in checks {
            if recorded != actual {
                violations.push(AuditViolation::ShardCounterMismatch {
                    shard_id: self.shard_id,
                    field,
                    recorded,
                    actual,
                });
            }
        }
        violations
    }
}
""",
    "crates/jobgrid-lease/tests/lease_tests.rs": """\
use jobgrid_lease::{LeaseConfig, LeaseTable, ShardQueue};
use jobgrid_types::{GridError, JobRecord, JobSpec, JobState};

#[test]
fn shard_orders_candidates_by_priority_then_fifo() {
    let mut shard = ShardQueue::new(0);
    let low = JobRecord::new_queued(1, 0, JobSpec::new("t1", "low").with_priority(10), 1);
    let high_late = JobRecord::new_queued(2, 0, JobSpec::new("t1", "high2").with_priority(90), 5);
    let high_early = JobRecord::new_queued(3, 0, JobSpec::new("t1", "high1").with_priority(90), 2);
    shard.enqueue(low).expect("enqueue");
    shard.enqueue(high_late).expect("enqueue");
    shard.enqueue(high_early).expect("enqueue");

    assert_eq!(shard.select_ready_candidates(10), vec![3, 2, 1]);
}

#[test]
fn shard_retry_and_dead_letter_transitions() {
    let mut shard = ShardQueue::new(0);
    let spec = JobSpec::new("t1", "work")
        .with_retry_policy(jobgrid_types::RetryPolicy::new(2, 5, 20).expect("policy"));
    shard
        .enqueue(JobRecord::new_queued(1, 0, spec, 0))
        .expect("enqueue");

    shard.mark_leased(1, 1).expect("lease 1");
    let requeued = shard
        .mark_retry_or_dead_letter(1, 3, "transient".to_string())
        .expect("requeue");
    assert_eq!(requeued.state, JobState::Queued);
    assert_eq!(requeued.ready_at, 8);
    assert!(shard.select_ready_candidates(7).is_empty());
    assert_eq!(shard.select_ready_candidates(8), vec![1]);

    shard.mark_leased(1, 2).expect("lease 2");
    let dlq = shard
        .mark_retry_or_dead_letter(1, 10, "fatal".to_string())
        .expect("dlq");
    assert_eq!(dlq.state, JobState::DeadLetter);
    assert!(shard.audit_counters().is_empty());
}

#[test]
fn lease_table_issues_strictly_monotonic_fencing_tokens_after_expiry() {
    let mut table = LeaseTable::new(LeaseConfig::new(10, 30).expect("cfg"));
    let first = table
        .issue(42, 0, "t1".to_string(), "worker-a".to_string(), 0)
        .expect("first lease");
    assert_eq!(first.fencing_token, 1);

    let expired = table.reap_expired(10);
    assert_eq!(expired.len(), 1);

    let second = table
        .issue(42, 0, "t1".to_string(), "worker-b".to_string(), 10)
        .expect("second lease");
    assert_eq!(
        second.fencing_token, 2,
        "fencing token must keep increasing after lease expiration"
    );
}

#[test]
fn lease_table_rejects_renew_after_expiry() {
    let mut table = LeaseTable::new(LeaseConfig::new(10, 30).expect("cfg"));
    let lease = table
        .issue(7, 0, "t1".to_string(), "worker-a".to_string(), 5)
        .expect("issue");
    assert_eq!(lease.expires_at, 15);

    let err = table.renew(7, "worker-a", lease.fencing_token, 10, 15);
    assert_eq!(
        err,
        Err(GridError::LeaseExpired {
            job_id: 7,
            expired_at: 15,
            now: 15,
        })
    );
}
""",
    "crates/jobgrid-coord/Cargo.toml": """\
[package]
name = "jobgrid-coord"
version.workspace = true
edition.workspace = true

[dependencies]
jobgrid-types = { path = "../jobgrid-types" }
jobgrid-quota = { path = "../jobgrid-quota" }
jobgrid-lease = { path = "../jobgrid-lease" }
""",
    "crates/jobgrid-coord/src/lib.rs": """\
//! Multi-shard job coordinator combining rate limiting, fencing leases, and work stealing.

pub mod clock;
pub mod coordinator;

pub use clock::LogicalClock;
pub use coordinator::JobCoordinator;

use jobgrid_lease::LeaseConfig;
use jobgrid_types::{GridError, JobId, JobRecord, LeaseRecord, ShardId, Tick};

/// Top-level configuration for a `JobCoordinator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoordinatorConfig {
    pub shard_count: usize,
    pub lease_config: LeaseConfig,
}

impl CoordinatorConfig {
    /// Validates and constructs coordinator configuration.
    pub fn new(shard_count: usize, lease_config: LeaseConfig) -> Result<Self, GridError> {
        if shard_count == 0 {
            return Err(GridError::InvalidInput(
                "shard_count must be >= 1".to_string(),
            ));
        }
        Ok(Self {
            shard_count,
            lease_config,
        })
    }
}

/// Outcome returned by `JobCoordinator::claim_next`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    Claimed(LeaseRecord),
    Throttled,
    Empty,
}

/// Outcome returned by `JobCoordinator::nack_retry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckOutcome {
    Completed(JobRecord),
    Requeued { job: JobRecord, ready_at: Tick },
    DeadLettered(JobRecord),
}

/// Summary returned by `JobCoordinator::steal_work`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StealReport {
    pub from_shard: ShardId,
    pub to_shard: ShardId,
    pub moved_job_ids: Vec<JobId>,
}
""",
    "crates/jobgrid-coord/src/clock.rs": """\
//! Thread-safe deterministic logical clock for repeatable concurrency tests.

use std::sync::atomic::{AtomicU64, Ordering};

use jobgrid_types::Tick;

/// Monotonic atomic tick counter.
#[derive(Debug)]
pub struct LogicalClock {
    now: AtomicU64,
}

impl LogicalClock {
    /// Creates a clock initialized at `start`.
    pub fn new(start: Tick) -> Self {
        Self {
            now: AtomicU64::new(start),
        }
    }

    /// Reads the current logical tick.
    pub fn now(&self) -> Tick {
        self.now.load(Ordering::SeqCst)
    }

    /// Advances the clock by `delta` ticks and returns the new tick.
    pub fn advance(&self, delta: Tick) -> Tick {
        self.now.fetch_add(delta, Ordering::SeqCst).saturating_add(delta)
    }

    /// Sets the clock to an explicit tick value.
    pub fn set(&self, tick: Tick) {
        self.now.store(tick, Ordering::SeqCst);
    }
}

impl Default for LogicalClock {
    fn default() -> Self {
        Self::new(0)
    }
}
""",
    "crates/jobgrid-coord/src/coordinator.rs": """\
//! Core multi-shard job lease coordinator implementation.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use jobgrid_lease::{LeaseTable, ShardQueue};
use jobgrid_quota::{ShardedRateLimiter, TenantConfig};
use jobgrid_types::{
    AuditReport, AuditViolation, CoordinatorMetrics, FencingToken, GridError, JobId, JobRecord,
    JobSpec, JobState, LeaseRecord, ShardId, Tick,
};

use crate::{AckOutcome, CoordinatorConfig, DispatchOutcome, LogicalClock, StealReport};

/// Coordinates job submission, tenant rate limiting, fenced leases, expiration reaping,
/// and cross-shard work stealing.
#[derive(Debug)]
pub struct JobCoordinator {
    clock: LogicalClock,
    limiter: ShardedRateLimiter,
    leases: Mutex<LeaseTable>,
    shards: Vec<Mutex<ShardQueue>>,
    job_shards: Mutex<HashMap<JobId, ShardId>>,
    next_job_id: AtomicU64,
}

impl JobCoordinator {
    /// Constructs a new coordinator with `config.shard_count` empty shards.
    pub fn new(config: CoordinatorConfig) -> Result<Self, GridError> {
        if config.shard_count == 0 {
            return Err(GridError::InvalidInput(
                "shard_count must be >= 1".to_string(),
            ));
        }
        let mut shards = Vec::with_capacity(config.shard_count);
        for shard_id in 0..config.shard_count {
            shards.push(Mutex::new(ShardQueue::new(shard_id)));
        }
        Ok(Self {
            clock: LogicalClock::new(0),
            limiter: ShardedRateLimiter::new(),
            leases: Mutex::new(LeaseTable::new(config.lease_config)),
            shards,
            job_shards: Mutex::new(HashMap::new()),
            next_job_id: AtomicU64::new(1),
        })
    }

    /// Returns a reference to the coordinator's logical clock.
    pub fn clock(&self) -> &LogicalClock {
        &self.clock
    }

    /// Returns the number of configured shards.
    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    /// Registers a tenant with its token-bucket and concurrency configuration.
    pub fn register_tenant(
        &self,
        tenant: impl Into<String>,
        config: TenantConfig,
    ) -> Result<(), GridError> {
        self.limiter.register_tenant(tenant, config, self.clock.now())
    }

    fn validate_shard(&self, shard_id: ShardId) -> Result<(), GridError> {
        if shard_id >= self.shards.len() {
            return Err(GridError::InvalidShard {
                shard_id,
                shard_count: self.shards.len(),
            });
        }
        Ok(())
    }

    fn choose_shard(&self, job_id: JobId, preferred: Option<ShardId>) -> Result<ShardId, GridError> {
        match preferred {
            Some(shard_id) => {
                self.validate_shard(shard_id)?;
                Ok(shard_id)
            }
            None => Ok((job_id as usize) % self.shards.len()),
        }
    }

    /// Submits a new job to its target shard and returns its assigned `JobId`.
    pub fn submit(&self, spec: JobSpec) -> Result<JobId, GridError> {
        spec.validate()?;
        if !self.limiter.contains_tenant(&spec.tenant) {
            return Err(GridError::UnknownTenant(spec.tenant));
        }
        let job_id = self.next_job_id.fetch_add(1, Ordering::SeqCst);
        let shard_id = self.choose_shard(job_id, spec.preferred_shard)?;
        let now = self.clock.now();
        let record = JobRecord::new_queued(job_id, shard_id, spec, now);

        let mut shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        shard.enqueue(record)?;
        let mut index = self.job_shards.lock().expect("job_shards mutex poisoned");
        index.insert(job_id, shard_id);
        Ok(job_id)
    }

    /// Claims the highest-priority ready job from `shard_id` whose tenant passes quota checks.
    pub fn claim_next(
        &self,
        shard_id: ShardId,
        worker_id: impl Into<String>,
    ) -> Result<DispatchOutcome, GridError> {
        self.validate_shard(shard_id)?;
        let worker_id = worker_id.into();
        if worker_id.trim().is_empty() {
            return Err(GridError::InvalidInput(
                "worker_id must be non-empty".to_string(),
            ));
        }

        let now = self.clock.now();
        let mut shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        let candidates = shard.select_ready_candidates(now);
        if candidates.is_empty() {
            return Ok(DispatchOutcome::Empty);
        }

        let mut saw_throttled = false;
        for job_id in candidates {
            let tenant = match shard.get(job_id) {
                Some(job) => job.tenant,
                None => continue,
            };
            match self.limiter.try_acquire(&tenant, now) {
                Ok(()) => {
                    let lease = {
                        let mut leases = self.leases.lock().expect("leases mutex poisoned");
                        leases.issue(job_id, shard_id, tenant.clone(), worker_id, now)
                    };
                    match lease {
                        Ok(record) => {
                            shard.mark_leased(job_id, record.fencing_token)?;
                            return Ok(DispatchOutcome::Claimed(record));
                        }
                        Err(err) => {
                            let _ = self.limiter.release_in_flight(&tenant);
                            return Err(err);
                        }
                    }
                }
                Err(GridError::RateLimited { .. } | GridError::InFlightLimitExceeded { .. }) => {
                    saw_throttled = true;
                }
                Err(err) => return Err(err),
            }
        }

        if saw_throttled {
            Ok(DispatchOutcome::Throttled)
        } else {
            Ok(DispatchOutcome::Empty)
        }
    }

    /// Renews an active lease for `requested_ttl` ticks starting from the current logical tick.
    pub fn renew_lease(
        &self,
        job_id: JobId,
        worker_id: &str,
        fencing_token: FencingToken,
        requested_ttl: Tick,
    ) -> Result<LeaseRecord, GridError> {
        let now = self.clock.now();
        let mut leases = self.leases.lock().expect("leases mutex poisoned");
        leases.renew(job_id, worker_id, fencing_token, requested_ttl, now)
    }

    /// Acknowledges successful completion of a leased job.
    pub fn ack_complete(
        &self,
        job_id: JobId,
        worker_id: &str,
        fencing_token: FencingToken,
    ) -> Result<JobRecord, GridError> {
        let now = self.clock.now();
        let shard_id = {
            let index = self.job_shards.lock().expect("job_shards mutex poisoned");
            *index.get(&job_id).ok_or(GridError::JobNotFound(job_id))?
        };
        let mut shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        let lease = {
            let mut leases = self.leases.lock().expect("leases mutex poisoned");
            leases.take_validated(job_id, worker_id, fencing_token, now)?
        };
        let completed = shard.mark_completed(job_id)?;
        self.limiter.release_in_flight(&lease.tenant)?;
        Ok(completed)
    }

    /// Negatively acknowledges a leased job, scheduling a backoff retry or moving to dead-letter.
    pub fn nack_retry(
        &self,
        job_id: JobId,
        worker_id: &str,
        fencing_token: FencingToken,
        reason: impl Into<String>,
    ) -> Result<AckOutcome, GridError> {
        let now = self.clock.now();
        let shard_id = {
            let index = self.job_shards.lock().expect("job_shards mutex poisoned");
            *index.get(&job_id).ok_or(GridError::JobNotFound(job_id))?
        };
        let mut shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        let lease = {
            let mut leases = self.leases.lock().expect("leases mutex poisoned");
            leases.take_validated(job_id, worker_id, fencing_token, now)?
        };
        let updated = shard.mark_retry_or_dead_letter(job_id, now, reason.into())?;
        match updated.state {
            JobState::Queued => {
                self.limiter.release_in_flight(&lease.tenant)?;
                let ready_at = updated.ready_at;
                Ok(AckOutcome::Requeued {
                    job: updated,
                    ready_at,
                })
            }
            JobState::DeadLetter => Ok(AckOutcome::DeadLettered(updated)),
            other => Err(GridError::InvariantViolation(format!(
                "unexpected state after nack_retry: {other:?}"
            ))),
        }
    }

    /// Reaps all expired leases at the current logical tick, requeuing or dead-lettering each job.
    pub fn reap_expired(&self) -> Result<Vec<JobRecord>, GridError> {
        let now = self.clock.now();
        let mut shard_guards: Vec<_> = self
            .shards
            .iter()
            .map(|m| m.lock().expect("shard mutex poisoned"))
            .collect();
        let expired_leases = {
            let mut leases = self.leases.lock().expect("leases mutex poisoned");
            leases.reap_expired(now)
        };

        let mut reaped = Vec::with_capacity(expired_leases.len());
        for lease in expired_leases {
            let updated = shard_guards[lease.shard_id].mark_retry_or_dead_letter(
                lease.job_id,
                now,
                "lease_expired".to_string(),
            )?;
            reaped.push(updated);
        }
        Ok(reaped)
    }

    /// Cancels a `Queued` or `Leased` job.
    pub fn cancel_job(&self, job_id: JobId) -> Result<JobRecord, GridError> {
        let shard_id = {
            let index = self.job_shards.lock().expect("job_shards mutex poisoned");
            *index.get(&job_id).ok_or(GridError::JobNotFound(job_id))?
        };
        let mut shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        let (cancelled, _prev_state) = shard.mark_cancelled(job_id)?;
        {
            let mut leases = self.leases.lock().expect("leases mutex poisoned");
            leases.revoke(job_id);
        }
        self.limiter.release_in_flight(&cancelled.tenant)?;
        Ok(cancelled)
    }

    /// Steals up to `max_count` ready queued jobs from `from_shard` into `to_shard`.
    pub fn steal_work(
        &self,
        from_shard: ShardId,
        to_shard: ShardId,
        max_count: usize,
    ) -> Result<StealReport, GridError> {
        self.validate_shard(from_shard)?;
        self.validate_shard(to_shard)?;
        let now = self.clock.now();

        let mut src = self.shards[from_shard]
            .lock()
            .expect("source shard mutex poisoned");
        let mut dst = self.shards[to_shard]
            .lock()
            .expect("dest shard mutex poisoned");

        let stolen = src.pop_stealable(max_count, now);
        let mut moved_job_ids = Vec::with_capacity(stolen.len());
        for job in stolen {
            moved_job_ids.push(job.id);
            dst.insert_stolen(job)?;
        }

        Ok(StealReport {
            from_shard,
            to_shard,
            moved_job_ids,
        })
    }

    /// Looks up the current state of `job_id`.
    pub fn get_job(&self, job_id: JobId) -> Result<JobRecord, GridError> {
        let shard_id = {
            let index = self.job_shards.lock().expect("job_shards mutex poisoned");
            *index.get(&job_id).ok_or(GridError::JobNotFound(job_id))?
        };
        let shard = self.shards[shard_id].lock().expect("shard mutex poisoned");
        shard.get(job_id).ok_or(GridError::JobNotFound(job_id))
    }

    /// Collects point-in-time metrics across all shards, leases, and tenants.
    pub fn metrics(&self) -> CoordinatorMetrics {
        let now = self.clock.now();
        let shard_guards: Vec<_> = self
            .shards
            .iter()
            .map(|m| m.lock().expect("shard mutex poisoned"))
            .collect();
        let active_leases = self.leases.lock().expect("leases mutex poisoned").len();
        let total_jobs = self.job_shards.lock().expect("job_shards mutex poisoned").len();
        let shards = shard_guards.iter().map(|s| s.snapshot(now)).collect();
        let tenants = self.limiter.snapshot_all(now);
        CoordinatorMetrics {
            now,
            active_leases,
            total_jobs,
            shards,
            tenants,
        }
    }

    /// Audits cross-crate invariants across shards, active leases, routing index, and tenant quotas.
    pub fn audit_invariants(&self) -> AuditReport {
        let now = self.clock.now();
        let shard_guards: Vec<_> = self
            .shards
            .iter()
            .map(|m| m.lock().expect("shard mutex poisoned"))
            .collect();
        let leases_guard = self.leases.lock().expect("leases mutex poisoned");
        let index_guard = self.job_shards.lock().expect("job_shards mutex poisoned");

        let mut report = AuditReport::default();

        // 1. Shard internal counters & routing table parity
        let mut actual_locations: HashMap<JobId, ShardId> = HashMap::new();
        let mut leased_jobs: HashMap<JobId, FencingToken> = HashMap::new();
        for (shard_idx, shard) in shard_guards.iter().enumerate() {
            report.violations.extend(shard.audit_counters());
            for job in shard.all_jobs() {
                actual_locations.insert(job.id, shard_idx);
                if job.shard_id != shard_idx {
                    report.violations.push(AuditViolation::ShardIndexMismatch {
                        job_id: job.id,
                        mapped_shard: job.shard_id,
                        actual_shard: Some(shard_idx),
                    });
                }
                if job.state == JobState::Leased {
                    leased_jobs.insert(job.id, job.last_fencing_token);
                }
            }
        }

        for (&job_id, &mapped_shard) in index_guard.iter() {
            let actual = actual_locations.get(&job_id).copied();
            if actual != Some(mapped_shard) {
                report.violations.push(AuditViolation::ShardIndexMismatch {
                    job_id,
                    mapped_shard,
                    actual_shard: actual,
                });
            }
        }

        // 2. Lease table <-> Leased job parity + tenant in-flight accounting
        let mut lease_counts_by_tenant: HashMap<String, usize> = HashMap::new();
        let active_leases = leases_guard.all_active();
        let mut seen_leased = HashMap::new();
        for lease in &active_leases {
            *lease_counts_by_tenant
                .entry(lease.tenant.clone())
                .or_insert(0) += 1;
            seen_leased.insert(lease.job_id, lease.fencing_token);

            match leased_jobs.get(&lease.job_id) {
                Some(&job_token) => {
                    if job_token != lease.fencing_token {
                        report
                            .violations
                            .push(AuditViolation::FencingTokenMismatch {
                                job_id: lease.job_id,
                                lease_token: lease.fencing_token,
                                job_token,
                            });
                    }
                }
                None => {
                    report.violations.push(AuditViolation::OrphanLease {
                        job_id: lease.job_id,
                    });
                }
            }
        }

        for &job_id in leased_jobs.keys() {
            if !seen_leased.contains_key(&job_id) {
                report
                    .violations
                    .push(AuditViolation::LeasedJobMissingLease { job_id });
            }
        }

        for snap in self.limiter.snapshot_all(now) {
            let actual = lease_counts_by_tenant
                .get(&snap.tenant)
                .copied()
                .unwrap_or(0);
            if snap.in_flight != actual {
                report
                    .violations
                    .push(AuditViolation::TenantInFlightMismatch {
                        tenant: snap.tenant,
                        limiter_count: snap.in_flight,
                        active_lease_count: actual,
                    });
            }
        }

        report
    }
}
""",
    "crates/jobgrid-coord/tests/coordinator_tests.rs": """\
use jobgrid_coord::{AckOutcome, CoordinatorConfig, DispatchOutcome, JobCoordinator};
use jobgrid_lease::LeaseConfig;
use jobgrid_quota::TenantConfig;
use jobgrid_types::{GridError, JobSpec, JobState, RetryPolicy};

fn make_coord(shards: usize) -> JobCoordinator {
    let cfg = CoordinatorConfig::new(shards, LeaseConfig::new(10, 40).expect("lease cfg"))
        .expect("coord cfg");
    let coord = JobCoordinator::new(cfg).expect("coordinator");
    coord
        .register_tenant("acme", TenantConfig::new(10, 1, 20, 4).expect("tcfg"))
        .expect("register acme");
    coord
}

#[test]
fn basic_submit_claim_and_ack_lifecycle() {
    let coord = make_coord(2);
    let job_id = coord
        .submit(JobSpec::new("acme", "payload-1").with_preferred_shard(0))
        .expect("submit");

    let lease = match coord.claim_next(0, "w1").expect("claim") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    assert_eq!(lease.job_id, job_id);
    assert_eq!(lease.fencing_token, 1);

    let done = coord
        .ack_complete(job_id, "w1", lease.fencing_token)
        .expect("ack");
    assert_eq!(done.state, JobState::Completed);
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn claim_skips_throttled_tenant_for_other_ready_tenant() {
    let coord = make_coord(1);
    coord
        .register_tenant("tiny", TenantConfig::new(10, 1, 10, 1).expect("tiny"))
        .expect("reg tiny");
    coord
        .register_tenant("other", TenantConfig::new(10, 1, 10, 2).expect("other"))
        .expect("reg other");

    let j1 = coord
        .submit(JobSpec::new("tiny", "a").with_priority(200).with_preferred_shard(0))
        .expect("j1");
    let _j2 = coord
        .submit(JobSpec::new("tiny", "b").with_priority(190).with_preferred_shard(0))
        .expect("j2");
    let j3 = coord
        .submit(JobSpec::new("other", "c").with_priority(50).with_preferred_shard(0))
        .expect("j3");

    let l1 = match coord.claim_next(0, "w1").expect("claim 1") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    assert_eq!(l1.job_id, j1);

    let l2 = match coord.claim_next(0, "w2").expect("claim 2") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed for other tenant, got {other:?}"),
    };
    assert_eq!(l2.job_id, j3);
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn nack_requeues_with_backoff_then_dead_letters() {
    let coord = make_coord(1);
    let spec = JobSpec::new("acme", "retry-job")
        .with_preferred_shard(0)
        .with_retry_policy(RetryPolicy::new(2, 5, 20).expect("rp"));
    let job_id = coord.submit(spec).expect("submit");

    let l1 = match coord.claim_next(0, "w1").expect("claim 1") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    let out1 = coord
        .nack_retry(job_id, "w1", l1.fencing_token, "err-1")
        .expect("nack 1");
    assert!(matches!(out1, AckOutcome::Requeued { ready_at: 5, .. }));
    assert_eq!(coord.claim_next(0, "w1").expect("early claim"), DispatchOutcome::Empty);

    coord.clock().advance(5);
    let l2 = match coord.claim_next(0, "w2").expect("claim 2") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    let out2 = coord
        .nack_retry(job_id, "w2", l2.fencing_token, "err-2")
        .expect("nack 2");
    assert!(matches!(out2, AckOutcome::DeadLettered(_)));
    assert!(
        coord.audit_invariants().is_clean(),
        "audit violations after dead-letter: {:?}",
        coord.audit_invariants().violations
    );
}

#[test]
fn reap_expired_releases_in_flight_quota_and_bumps_fencing_token() {
    let coord = make_coord(1);
    coord
        .register_tenant("strict", TenantConfig::new(10, 1, 10, 1).expect("cfg"))
        .expect("reg");

    let spec = JobSpec::new("strict", "work")
        .with_preferred_shard(0)
        .with_retry_policy(RetryPolicy::new(3, 0, 10).expect("rp"));
    let job_id = coord.submit(spec).expect("submit");

    let l1 = match coord.claim_next(0, "w1").expect("claim 1") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    assert_eq!(l1.fencing_token, 1);

    coord.clock().advance(10);
    let reaped = coord.reap_expired().expect("reap");
    assert_eq!(reaped.len(), 1);
    assert!(
        coord.audit_invariants().is_clean(),
        "audit violations after reap: {:?}",
        coord.audit_invariants().violations
    );

    let l2 = match coord.claim_next(0, "w2").expect("claim 2") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed after reap, got {other:?}"),
    };
    assert_eq!(l2.fencing_token, 2);

    // Stale worker w1 tries to ack with old fencing token 1.
    let stale_err = coord.ack_complete(job_id, "w1", l1.fencing_token);
    assert_eq!(
        stale_err,
        Err(GridError::StaleFencingToken {
            job_id,
            expected: 2,
            got: 1,
        })
    );
}

#[test]
fn ack_rejects_expired_lease_even_before_reap() {
    let coord = make_coord(1);
    let job_id = coord
        .submit(JobSpec::new("acme", "slow").with_preferred_shard(0))
        .expect("submit");

    let lease = match coord.claim_next(0, "w1").expect("claim") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };

    coord.clock().advance(10);
    let err = coord.ack_complete(job_id, "w1", lease.fencing_token);
    assert_eq!(
        err,
        Err(GridError::LeaseExpired {
            job_id,
            expired_at: 10,
            now: 10,
        })
    );
    assert_eq!(coord.get_job(job_id).expect("job").state, JobState::Leased);
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn steal_work_updates_routing_counters_and_skips_delayed_jobs() {
    let coord = make_coord(2);
    let delayed_spec = JobSpec::new("acme", "delayed")
        .with_priority(250)
        .with_preferred_shard(0)
        .with_retry_policy(RetryPolicy::new(3, 15, 30).expect("rp"));
    let ready_spec = JobSpec::new("acme", "ready")
        .with_priority(100)
        .with_preferred_shard(0);

    let delayed_id = coord.submit(delayed_spec).expect("submit delayed");
    let ready_id = coord.submit(ready_spec).expect("submit ready");

    // Claim and nack delayed_id so its ready_at moves to tick 15.
    let l1 = match coord.claim_next(0, "w1").expect("claim delayed") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    assert_eq!(l1.job_id, delayed_id);
    coord
        .nack_retry(delayed_id, "w1", l1.fencing_token, "backoff")
        .expect("nack");

    let report = coord.steal_work(0, 1, 5).expect("steal");
    assert_eq!(report.moved_job_ids, vec![ready_id]);
    assert_eq!(coord.get_job(ready_id).expect("ready job").shard_id, 1);
    assert_eq!(coord.get_job(delayed_id).expect("delayed job").shard_id, 0);
    assert!(
        coord.audit_invariants().is_clean(),
        "audit violations after steal: {:?}",
        coord.audit_invariants().violations
    );

    let l2 = match coord.claim_next(1, "w2").expect("claim on shard 1") {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed on shard 1, got {other:?}"),
    };
    assert_eq!(l2.job_id, ready_id);
    coord
        .ack_complete(ready_id, "w2", l2.fencing_token)
        .expect("ack stolen job");
    assert!(coord.audit_invariants().is_clean());
}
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
    subprocess.run(["git", "commit", "-q", "-m", "initial jobgrid snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
