#!/usr/bin/env python3
"""Materialize the offline 5-crate Rust telemetry_mesh workspace inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    ".gitignore": "/target/\nCargo.lock\n",
    "Cargo.toml": """[workspace]
resolver = "2"
members = [
    "crates/mesh_core",
    "crates/mesh_policy",
    "crates/mesh_sinks",
    "crates/mesh_router",
    "crates/mesh_pipeline",
]
""",
    "crates/mesh_core/Cargo.toml": """[package]
name = "mesh_core"
version = "0.1.0"
edition = "2021"

[dependencies]
""",
    "crates/mesh_core/src/lib.rs": """//! Core telemetry domain types, dispatch contracts, and sink traits.

pub mod error;
pub mod event;
pub mod sink;

pub use error::{DispatchError, DispatchReceipt};
pub use event::{EventEnvelope, EventKind, Severity};
pub use sink::{EventSink, NullSink, SinkCapabilities, SinkHealth};
""",
    "crates/mesh_core/src/event.rs": """//! Telemetry event envelope and classification types.

use std::collections::BTreeMap;
use std::fmt;

use crate::error::DispatchError;

/// Severity levels ordered from least severe (`Debug`) to most severe (`Critical`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Debug,
    Info,
    Warn,
    Error,
    Critical,
}

impl Severity {
    /// Returns a stable numeric rank from 0 (Debug) to 4 (Critical).
    pub fn rank(self) -> u8 {
        match self {
            Severity::Debug => 0,
            Severity::Info => 1,
            Severity::Warn => 2,
            Severity::Error => 3,
            Severity::Critical => 4,
        }
    }

    /// Parses a case-insensitive severity label.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "debug" => Some(Severity::Debug),
            "info" => Some(Severity::Info),
            "warn" | "warning" => Some(Severity::Warn),
            "error" | "err" => Some(Severity::Error),
            "critical" | "crit" | "fatal" => Some(Severity::Critical),
            _ => None,
        }
    }

    /// Canonical lowercase representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Debug => "debug",
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Error => "error",
            Severity::Critical => "critical",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Logical category of a telemetry event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    Metric,
    Audit,
    Trace,
    Alert,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Metric => "metric",
            EventKind::Audit => "audit",
            EventKind::Trace => "trace",
            EventKind::Alert => "alert",
        }
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Immutable telemetry payload envelope routed through the mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventEnvelope {
    pub id: String,
    pub tenant: String,
    pub service: String,
    pub severity: Severity,
    pub kind: EventKind,
    pub timestamp_ms: u64,
    pub payload_bytes: usize,
    pub tags: BTreeMap<String, String>,
}

impl EventEnvelope {
    /// Creates a new event envelope with default timestamp 0 and payload size 64 bytes.
    pub fn new(
        id: impl Into<String>,
        tenant: impl Into<String>,
        service: impl Into<String>,
        severity: Severity,
        kind: EventKind,
    ) -> Self {
        Self {
            id: id.into(),
            tenant: tenant.into(),
            service: service.into(),
            severity,
            kind,
            timestamp_ms: 0,
            payload_bytes: 64,
            tags: BTreeMap::new(),
        }
    }

    pub fn with_timestamp(mut self, timestamp_ms: u64) -> Self {
        self.timestamp_ms = timestamp_ms;
        self
    }

    pub fn with_payload_bytes(mut self, payload_bytes: usize) -> Self {
        self.payload_bytes = payload_bytes;
        self
    }

    pub fn with_tag(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.tags.insert(key.into(), value.into());
        self
    }

    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.get(key).map(String::as_str)
    }

    pub fn has_tag(&self, key: &str) -> bool {
        self.tags.contains_key(key)
    }

    /// Validates required envelope invariants before policy or routing evaluation.
    pub fn validate(&self) -> Result<(), DispatchError> {
        if self.id.trim().is_empty() {
            return Err(DispatchError::InvalidEvent {
                reason: "event id must not be empty".to_string(),
            });
        }
        if self.tenant.trim().is_empty() {
            return Err(DispatchError::InvalidEvent {
                reason: "tenant must not be empty".to_string(),
            });
        }
        if self.service.trim().is_empty() {
            return Err(DispatchError::InvalidEvent {
                reason: "service must not be empty".to_string(),
            });
        }
        if self.payload_bytes == 0 {
            return Err(DispatchError::InvalidEvent {
                reason: "payload_bytes must be greater than zero".to_string(),
            });
        }
        Ok(())
    }

    /// Produces a deterministic human-readable summary fingerprint for diagnostics.
    pub fn summary_key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.tenant,
            self.service,
            self.kind.as_str(),
            self.severity.as_str(),
            self.id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_ordering_and_parsing() {
        assert!(Severity::Debug < Severity::Info);
        assert!(Severity::Info < Severity::Warn);
        assert!(Severity::Warn < Severity::Error);
        assert!(Severity::Error < Severity::Critical);
        assert_eq!(Severity::parse("WARNING"), Some(Severity::Warn));
        assert_eq!(Severity::parse("crit"), Some(Severity::Critical));
        assert_eq!(Severity::parse("unknown"), None);
    }

    #[test]
    fn envelope_validation_checks_required_fields() {
        let valid = EventEnvelope::new("e-1", "acme", "auth-api", Severity::Info, EventKind::Audit)
            .with_payload_bytes(128)
            .with_tag("region", "eu-west");
        assert!(valid.validate().is_ok());
        assert_eq!(valid.tag("region"), Some("eu-west"));
        assert_eq!(valid.summary_key(), "acme:auth-api:audit:info:e-1");

        let empty_tenant = EventEnvelope::new("e-2", " ", "auth-api", Severity::Info, EventKind::Trace);
        assert!(matches!(
            empty_tenant.validate(),
            Err(DispatchError::InvalidEvent { .. })
        ));

        let zero_payload =
            EventEnvelope::new("e-3", "acme", "auth-api", Severity::Info, EventKind::Metric)
                .with_payload_bytes(0);
        assert!(matches!(
            zero_payload.validate(),
            Err(DispatchError::InvalidEvent { .. })
        ));
    }
}
""",
    "crates/mesh_core/src/error.rs": """//! Dispatch receipt and error definitions shared across all telemetry crates.

use std::fmt;

/// Proof of successful delivery to a sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchReceipt {
    pub sink_name: String,
    pub event_id: String,
    pub bytes_written: usize,
}

/// Errors returned while validating, filtering, routing, or delivering telemetry events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchError {
    CapacityExceeded { sink: String, limit: usize },
    Unavailable { sink: String, message: String },
    InvalidEvent { reason: String },
    PolicyRejected { rule: String, reason: String },
    RouteNotFound { event_id: String },
}

impl DispatchError {
    /// Returns true only for transient delivery errors safe to retry.
    pub fn is_retryable(&self) -> bool {
        matches!(self, DispatchError::Unavailable { .. })
    }

    /// Stable machine-readable error code for structured diagnostics.
    pub fn error_code(&self) -> &'static str {
        match self {
            DispatchError::CapacityExceeded { .. } => "CAPACITY_EXCEEDED",
            DispatchError::Unavailable { .. } => "SINK_UNAVAILABLE",
            DispatchError::InvalidEvent { .. } => "INVALID_EVENT",
            DispatchError::PolicyRejected { .. } => "POLICY_REJECTED",
            DispatchError::RouteNotFound { .. } => "ROUTE_NOT_FOUND",
        }
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DispatchError::CapacityExceeded { sink, limit } => {
                write!(f, "sink '{}' exceeded capacity limit ({})", sink, limit)
            }
            DispatchError::Unavailable { sink, message } => {
                write!(f, "sink '{}' unavailable: {}", sink, message)
            }
            DispatchError::InvalidEvent { reason } => {
                write!(f, "invalid event: {}", reason)
            }
            DispatchError::PolicyRejected { rule, reason } => {
                write!(f, "policy rule '{}' rejected event: {}", rule, reason)
            }
            DispatchError::RouteNotFound { event_id } => {
                write!(f, "no matching route or sink found for event '{}'", event_id)
            }
        }
    }
}

impl std::error::Error for DispatchError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryability_and_codes() {
        let transient = DispatchError::Unavailable {
            sink: "primary".to_string(),
            message: "timeout".to_string(),
        };
        assert!(transient.is_retryable());
        assert_eq!(transient.error_code(), "SINK_UNAVAILABLE");
        assert!(transient.to_string().contains("primary"));

        let cap = DispatchError::CapacityExceeded {
            sink: "mem".to_string(),
            limit: 10,
        };
        assert!(!cap.is_retryable());
        assert_eq!(cap.error_code(), "CAPACITY_EXCEEDED");

        let pol = DispatchError::PolicyRejected {
            rule: "min_sev".to_string(),
            reason: "below threshold".to_string(),
        };
        assert!(!pol.is_retryable());
        assert_eq!(pol.error_code(), "POLICY_REJECTED");
    }
}
""",
    "crates/mesh_core/src/sink.rs": """//! Core `EventSink` trait, capabilities metadata, and reference `NullSink`.

use std::sync::Arc;

use crate::error::{DispatchError, DispatchReceipt};
use crate::event::EventEnvelope;

/// Static capabilities advertised by a sink implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkCapabilities {
    pub supports_batching: bool,
    pub max_payload_bytes: Option<usize>,
    pub durable: bool,
    pub accepts_dlq: bool,
}

impl Default for SinkCapabilities {
    fn default() -> Self {
        Self {
            supports_batching: false,
            max_payload_bytes: None,
            durable: false,
            accepts_dlq: true,
        }
    }
}

/// Runtime health status reported by a sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkHealth {
    Healthy,
    Degraded { reason: String },
    Unhealthy { reason: String },
}

/// Contract implemented by all telemetry destinations and sink decorators.
pub trait EventSink: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> SinkCapabilities;

    fn health(&self) -> SinkHealth {
        SinkHealth::Healthy
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError>;

    fn flush(&self) -> Result<usize, DispatchError>;
}

impl<T: EventSink + ?Sized> EventSink for Box<T> {
    fn name(&self) -> &str {
        (**self).name()
    }

    fn capabilities(&self) -> SinkCapabilities {
        (**self).capabilities()
    }

    fn health(&self) -> SinkHealth {
        (**self).health()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        (**self).deliver(event)
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        (**self).flush()
    }
}

impl<T: EventSink + ?Sized> EventSink for Arc<T> {
    fn name(&self) -> &str {
        (**self).name()
    }

    fn capabilities(&self) -> SinkCapabilities {
        (**self).capabilities()
    }

    fn health(&self) -> SinkHealth {
        (**self).health()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        (**self).deliver(event)
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        (**self).flush()
    }
}

/// Discards delivered events while returning valid receipts.
#[derive(Debug, Clone)]
pub struct NullSink {
    name: String,
}

impl NullSink {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl EventSink for NullSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> SinkCapabilities {
        SinkCapabilities::default()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        Ok(DispatchReceipt {
            sink_name: self.name.clone(),
            event_id: event.id.clone(),
            bytes_written: event.payload_bytes,
        })
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{EventKind, Severity};

    #[test]
    fn null_sink_and_arc_forwarding() {
        let sink = Arc::new(NullSink::new("devnull"));
        let event = EventEnvelope::new("ev-1", "acme", "ingest", Severity::Info, EventKind::Trace)
            .with_payload_bytes(256);

        let receipt = sink.deliver(&event).expect("null sink should succeed");
        assert_eq!(receipt.sink_name, "devnull");
        assert_eq!(receipt.event_id, "ev-1");
        assert_eq!(receipt.bytes_written, 256);
        assert_eq!(sink.flush().unwrap(), 0);
        assert_eq!(sink.health(), SinkHealth::Healthy);
    }
}
""",
    "crates/mesh_policy/Cargo.toml": """[package]
name = "mesh_policy"
version = "0.1.0"
edition = "2021"

[dependencies]
mesh_core = { path = "../mesh_core" }
""",
    "crates/mesh_policy/src/lib.rs": """//! Policy evaluation engine, routing/filtering rules, and deterministic quota tracking.

pub mod quota;
pub mod rules;

pub use quota::{QuotaSnapshot, QuotaTracker, WindowUsage};
pub use rules::{
    PayloadLimitRule, PolicyDecision, PolicyEngine, PolicyEvaluation, PolicyRule,
    SeverityGateRule, TagRequiredRule, TenantIsolationRule,
};
""",
    "crates/mesh_policy/src/quota.rs": """//! Fixed-window per-tenant event and byte accounting driven strictly by event timestamps.

use std::collections::BTreeMap;

/// Accumulated usage inside a single fixed time window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowUsage {
    pub window_start_ms: u64,
    pub event_count: usize,
    pub total_bytes: usize,
}

/// Point-in-time snapshot for telemetry inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaSnapshot {
    pub tenant: String,
    pub window_start_ms: u64,
    pub event_count: usize,
    pub total_bytes: usize,
}

/// Deterministic per-tenant fixed-window counter tracker.
#[derive(Debug, Clone)]
pub struct QuotaTracker {
    window_ms: u64,
    buckets: BTreeMap<String, WindowUsage>,
}

impl QuotaTracker {
    pub fn new(window_ms: u64) -> Self {
        Self {
            window_ms: window_ms.max(1),
            buckets: BTreeMap::new(),
        }
    }

    pub fn window_ms(&self) -> u64 {
        self.window_ms
    }

    pub fn window_start(&self, timestamp_ms: u64) -> u64 {
        (timestamp_ms / self.window_ms) * self.window_ms
    }

    /// Returns the usage for `tenant` in the window containing `timestamp_ms`.
    pub fn current_usage(&self, tenant: &str, timestamp_ms: u64) -> WindowUsage {
        let start = self.window_start(timestamp_ms);
        match self.buckets.get(tenant) {
            Some(usage) if usage.window_start_ms == start => *usage,
            _ => WindowUsage {
                window_start_ms: start,
                event_count: 0,
                total_bytes: 0,
            },
        }
    }

    /// Computes what total bytes would become if `add_bytes` were applied in this window.
    pub fn projected_bytes(&self, tenant: &str, timestamp_ms: u64, add_bytes: usize) -> usize {
        self.current_usage(tenant, timestamp_ms)
            .total_bytes
            .saturating_add(add_bytes)
    }

    /// Unconditionally records an event into the tenant's window bucket.
    pub fn record(&mut self, tenant: &str, timestamp_ms: u64, bytes: usize) -> WindowUsage {
        let start = self.window_start(timestamp_ms);
        let entry = self.buckets.entry(tenant.to_string()).or_insert(WindowUsage {
            window_start_ms: start,
            event_count: 0,
            total_bytes: 0,
        });
        if entry.window_start_ms != start {
            *entry = WindowUsage {
                window_start_ms: start,
                event_count: 0,
                total_bytes: 0,
            };
        }
        entry.event_count += 1;
        entry.total_bytes = entry.total_bytes.saturating_add(bytes);
        *entry
    }

    /// Attempts to consume `bytes` against `limit_bytes` for the window containing `timestamp_ms`.
    ///
    /// If the projected total exceeds `limit_bytes`, returns `Err(projected_total)` without
    /// modifying the stored bucket.
    pub fn try_consume_bytes(
        &mut self,
        tenant: &str,
        timestamp_ms: u64,
        bytes: usize,
        limit_bytes: usize,
    ) -> Result<WindowUsage, usize> {
        let projected = self.projected_bytes(tenant, timestamp_ms, bytes);
        if projected > limit_bytes {
            return Err(projected);
        }
        Ok(self.record(tenant, timestamp_ms, bytes))
    }

    pub fn reset_tenant(&mut self, tenant: &str) {
        self.buckets.remove(tenant);
    }

    pub fn snapshot_all(&self) -> Vec<QuotaSnapshot> {
        self.buckets
            .iter()
            .map(|(tenant, usage)| QuotaSnapshot {
                tenant: tenant.clone(),
                window_start_ms: usage.window_start_ms,
                event_count: usage.event_count,
                total_bytes: usage.total_bytes,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_rollover_and_try_consume_non_mutation() {
        let mut tracker = QuotaTracker::new(1_000);
        let u1 = tracker.try_consume_bytes("acme", 100, 400, 1_000).unwrap();
        assert_eq!(u1.total_bytes, 400);
        assert_eq!(u1.event_count, 1);

        let err = tracker.try_consume_bytes("acme", 500, 700, 1_000).unwrap_err();
        assert_eq!(err, 1_100);
        // Rejected attempt must not consume bytes from the bucket.
        assert_eq!(tracker.current_usage("acme", 500).total_bytes, 400);

        let u2 = tracker.try_consume_bytes("acme", 999, 600, 1_000).unwrap();
        assert_eq!(u2.total_bytes, 1_000);
        assert_eq!(u2.event_count, 2);

        // Next window resets cleanly.
        let u3 = tracker.try_consume_bytes("acme", 1_000, 900, 1_000).unwrap();
        assert_eq!(u3.window_start_ms, 1_000);
        assert_eq!(u3.total_bytes, 900);
        assert_eq!(u3.event_count, 1);
    }

    #[test]
    fn tenant_isolation_and_snapshots() {
        let mut tracker = QuotaTracker::new(500);
        tracker.record("alpha", 100, 200);
        tracker.record("beta", 200, 350);
        assert_eq!(tracker.current_usage("alpha", 250).total_bytes, 200);
        assert_eq!(tracker.current_usage("beta", 250).total_bytes, 350);
        assert_eq!(tracker.snapshot_all().len(), 2);
        tracker.reset_tenant("alpha");
        assert_eq!(tracker.current_usage("alpha", 250).total_bytes, 0);
    }
}
""",
    "crates/mesh_policy/src/rules.rs": """//! Ordered policy rules and evaluation engine.

use std::collections::BTreeSet;

use mesh_core::{EventEnvelope, EventKind, Severity};

/// Outcome returned by an individual `PolicyRule`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Drop { reason: String },
    Reroute { target_sink: String, reason: String },
    Throttle { retry_after_ms: u64, reason: String },
}

/// Summary of evaluating an ordered sequence of policy rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub decision: PolicyDecision,
    pub matched_rule: Option<String>,
    pub evaluated_rules: usize,
}

/// Trait implemented by pluggable telemetry policy rules.
pub trait PolicyRule: Send + Sync {
    fn name(&self) -> &str;
    fn evaluate(&self, event: &EventEnvelope) -> PolicyDecision;
}

/// Drops events whose severity is strictly below `min_severity`.
#[derive(Debug, Clone)]
pub struct SeverityGateRule {
    name: String,
    min_severity: Severity,
    exempt_kinds: BTreeSet<String>,
}

impl SeverityGateRule {
    pub fn new(name: impl Into<String>, min_severity: Severity) -> Self {
        Self {
            name: name.into(),
            min_severity,
            exempt_kinds: BTreeSet::new(),
        }
    }

    pub fn exempt_kind(mut self, kind: EventKind) -> Self {
        self.exempt_kinds.insert(kind.as_str().to_string());
        self
    }
}

impl PolicyRule for SeverityGateRule {
    fn name(&self) -> &str {
        &self.name
    }

    fn evaluate(&self, event: &EventEnvelope) -> PolicyDecision {
        if self.exempt_kinds.contains(event.kind.as_str()) {
            return PolicyDecision::Allow;
        }
        if event.severity < self.min_severity {
            PolicyDecision::Drop {
                reason: format!(
                    "severity {} below minimum {}",
                    event.severity, self.min_severity
                ),
            }
        } else {
            PolicyDecision::Allow
        }
    }
}

/// Drops or reroutes events whose `payload_bytes` exceed `max_bytes`.
#[derive(Debug, Clone)]
pub struct PayloadLimitRule {
    name: String,
    max_bytes: usize,
    overflow_sink: Option<String>,
}

impl PayloadLimitRule {
    pub fn drop_over(name: impl Into<String>, max_bytes: usize) -> Self {
        Self {
            name: name.into(),
            max_bytes,
            overflow_sink: None,
        }
    }

    pub fn reroute_over(
        name: impl Into<String>,
        max_bytes: usize,
        overflow_sink: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            max_bytes,
            overflow_sink: Some(overflow_sink.into()),
        }
    }
}

impl PolicyRule for PayloadLimitRule {
    fn name(&self) -> &str {
        &self.name
    }

    fn evaluate(&self, event: &EventEnvelope) -> PolicyDecision {
        if event.payload_bytes <= self.max_bytes {
            return PolicyDecision::Allow;
        }
        match &self.overflow_sink {
            Some(target) => PolicyDecision::Reroute {
                target_sink: target.clone(),
                reason: format!(
                    "payload {} bytes exceeds limit {}",
                    event.payload_bytes, self.max_bytes
                ),
            },
            None => PolicyDecision::Drop {
                reason: format!(
                    "payload {} bytes exceeds limit {}",
                    event.payload_bytes, self.max_bytes
                ),
            },
        }
    }
}

/// Reroutes selected tenants onto an isolated dedicated sink.
#[derive(Debug, Clone)]
pub struct TenantIsolationRule {
    name: String,
    isolated_tenants: BTreeSet<String>,
    dedicated_sink: String,
}

impl TenantIsolationRule {
    pub fn new(
        name: impl Into<String>,
        tenants: impl IntoIterator<Item = impl Into<String>>,
        dedicated_sink: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            isolated_tenants: tenants.into_iter().map(Into::into).collect(),
            dedicated_sink: dedicated_sink.into(),
        }
    }
}

impl PolicyRule for TenantIsolationRule {
    fn name(&self) -> &str {
        &self.name
    }

    fn evaluate(&self, event: &EventEnvelope) -> PolicyDecision {
        if self.isolated_tenants.contains(&event.tenant) {
            PolicyDecision::Reroute {
                target_sink: self.dedicated_sink.clone(),
                reason: format!("tenant '{}' requires isolated sink", event.tenant),
            }
        } else {
            PolicyDecision::Allow
        }
    }
}

/// Ensures events of a target kind carry all required metadata tags.
#[derive(Debug, Clone)]
pub struct TagRequiredRule {
    name: String,
    target_kind: EventKind,
    required_tags: Vec<String>,
}

impl TagRequiredRule {
    pub fn new(
        name: impl Into<String>,
        target_kind: EventKind,
        required_tags: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            target_kind,
            required_tags: required_tags.into_iter().map(Into::into).collect(),
        }
    }
}

impl PolicyRule for TagRequiredRule {
    fn name(&self) -> &str {
        &self.name
    }

    fn evaluate(&self, event: &EventEnvelope) -> PolicyDecision {
        if event.kind != self.target_kind {
            return PolicyDecision::Allow;
        }
        for key in &self.required_tags {
            match event.tag(key) {
                Some(v) if !v.trim().is_empty() => {}
                _ => {
                    return PolicyDecision::Drop {
                        reason: format!("missing required tag '{}'", key),
                    };
                }
            }
        }
        PolicyDecision::Allow
    }
}

/// Evaluates rules in registration order, stopping at the first non-`Allow` decision.
#[derive(Default)]
pub struct PolicyEngine {
    rules: Vec<Box<dyn PolicyRule>>,
}

impl PolicyEngine {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    pub fn add_rule(&mut self, rule: Box<dyn PolicyRule>) {
        self.rules.push(rule);
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn evaluate(&self, event: &EventEnvelope) -> PolicyEvaluation {
        let mut evaluated = 0;
        for rule in &self.rules {
            evaluated += 1;
            let decision = rule.evaluate(event);
            if decision != PolicyDecision::Allow {
                return PolicyEvaluation {
                    decision,
                    matched_rule: Some(rule.name().to_string()),
                    evaluated_rules: evaluated,
                };
            }
        }
        PolicyEvaluation {
            decision: PolicyDecision::Allow,
            matched_rule: None,
            evaluated_rules: evaluated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_engine_short_circuits_on_first_match() {
        let mut engine = PolicyEngine::new();
        engine.add_rule(Box::new(
            SeverityGateRule::new("min-warn", Severity::Warn).exempt_kind(EventKind::Audit),
        ));
        engine.add_rule(Box::new(PayloadLimitRule::reroute_over(
            "large-blob",
            512,
            "cold-archive",
        )));
        engine.add_rule(Box::new(TenantIsolationRule::new(
            "vip-isolation",
            ["gov-cloud"],
            "gov-sink",
        )));

        let dbg_metric = EventEnvelope::new("e1", "acme", "api", Severity::Debug, EventKind::Metric);
        let res1 = engine.evaluate(&dbg_metric);
        assert!(matches!(res1.decision, PolicyDecision::Drop { .. }));
        assert_eq!(res1.matched_rule.as_deref(), Some("min-warn"));
        assert_eq!(res1.evaluated_rules, 1);

        let dbg_audit = EventEnvelope::new("e2", "gov-cloud", "iam", Severity::Debug, EventKind::Audit)
            .with_payload_bytes(128);
        let res2 = engine.evaluate(&dbg_audit);
        assert_eq!(
            res2.decision,
            PolicyDecision::Reroute {
                target_sink: "gov-sink".to_string(),
                reason: "tenant 'gov-cloud' requires isolated sink".to_string(),
            }
        );
        assert_eq!(res2.evaluated_rules, 3);
    }

    #[test]
    fn tag_required_rule_checks_only_matching_kind() {
        let rule = TagRequiredRule::new("audit-actor", EventKind::Audit, ["actor_id"]);
        let metric = EventEnvelope::new("m1", "acme", "billing", Severity::Info, EventKind::Metric);
        assert_eq!(rule.evaluate(&metric), PolicyDecision::Allow);

        let audit_missing =
            EventEnvelope::new("a1", "acme", "billing", Severity::Info, EventKind::Audit);
        assert!(matches!(
            rule.evaluate(&audit_missing),
            PolicyDecision::Drop { .. }
        ));

        let audit_ok = audit_missing.with_tag("actor_id", "usr-42");
        assert_eq!(rule.evaluate(&audit_ok), PolicyDecision::Allow);
    }
}
""",
    "crates/mesh_sinks/Cargo.toml": """[package]
name = "mesh_sinks"
version = "0.1.0"
edition = "2021"

[dependencies]
mesh_core = { path = "../mesh_core" }
""",
    "crates/mesh_sinks/src/lib.rs": """//! Concrete in-memory sinks and composable sink decorators.

pub mod decorators;
pub mod memory;

pub use decorators::{FallbackSink, MetricsSink, RedactingSink, RetrySink, SinkStats};
pub use memory::{MemorySink, PartitionedSink};
""",
    "crates/mesh_sinks/src/memory.rs": """//! Thread-safe in-memory and tenant-partitioned sinks for routing and testing.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mesh_core::{DispatchError, DispatchReceipt, EventEnvelope, EventSink, SinkCapabilities};

#[derive(Debug, Default)]
struct MemoryState {
    events: Vec<EventEnvelope>,
    fail_next: usize,
    flush_count: usize,
}

/// In-memory sink with optional capacity bound and injectable transient failures.
#[derive(Debug, Clone)]
pub struct MemorySink {
    name: String,
    capacity: Option<usize>,
    state: Arc<Mutex<MemoryState>>,
}

impl MemorySink {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            capacity: None,
            state: Arc::new(Mutex::new(MemoryState::default())),
        }
    }

    pub fn with_capacity(name: impl Into<String>, capacity: usize) -> Self {
        Self {
            name: name.into(),
            capacity: Some(capacity),
            state: Arc::new(Mutex::new(MemoryState::default())),
        }
    }

    /// Configures the next `count` delivery calls to fail with `DispatchError::Unavailable`.
    pub fn inject_transient_failures(&self, count: usize) {
        let mut guard = self.state.lock().expect("memory sink lock poisoned");
        guard.fail_next = count;
    }

    pub fn recorded_events(&self) -> Vec<EventEnvelope> {
        let guard = self.state.lock().expect("memory sink lock poisoned");
        guard.events.clone()
    }

    pub fn len(&self) -> usize {
        let guard = self.state.lock().expect("memory sink lock poisoned");
        guard.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        let mut guard = self.state.lock().expect("memory sink lock poisoned");
        guard.events.clear();
    }

    pub fn flush_count(&self) -> usize {
        let guard = self.state.lock().expect("memory sink lock poisoned");
        guard.flush_count
    }
}

impl EventSink for MemorySink {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> SinkCapabilities {
        SinkCapabilities {
            supports_batching: true,
            max_payload_bytes: None,
            durable: false,
            accepts_dlq: true,
        }
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        let mut guard = self.state.lock().expect("memory sink lock poisoned");
        if guard.fail_next > 0 {
            guard.fail_next -= 1;
            return Err(DispatchError::Unavailable {
                sink: self.name.clone(),
                message: "simulated transient outage".to_string(),
            });
        }
        if let Some(limit) = self.capacity {
            if guard.events.len() >= limit {
                return Err(DispatchError::CapacityExceeded {
                    sink: self.name.clone(),
                    limit,
                });
            }
        }
        guard.events.push(event.clone());
        Ok(DispatchReceipt {
            sink_name: self.name.clone(),
            event_id: event.id.clone(),
            bytes_written: event.payload_bytes,
        })
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        let mut guard = self.state.lock().expect("memory sink lock poisoned");
        guard.flush_count += 1;
        Ok(guard.events.len())
    }
}

#[derive(Debug, Default)]
struct PartitionState {
    partitions: BTreeMap<String, Vec<EventEnvelope>>,
}

/// Sink that isolates stored events into per-tenant bounded partitions.
#[derive(Debug, Clone)]
pub struct PartitionedSink {
    name: String,
    max_per_tenant: usize,
    state: Arc<Mutex<PartitionState>>,
}

impl PartitionedSink {
    pub fn new(name: impl Into<String>, max_per_tenant: usize) -> Self {
        Self {
            name: name.into(),
            max_per_tenant,
            state: Arc::new(Mutex::new(PartitionState::default())),
        }
    }

    pub fn events_for_tenant(&self, tenant: &str) -> Vec<EventEnvelope> {
        let guard = self.state.lock().expect("partitioned sink lock poisoned");
        guard.partitions.get(tenant).cloned().unwrap_or_default()
    }

    pub fn tenant_names(&self) -> Vec<String> {
        let guard = self.state.lock().expect("partitioned sink lock poisoned");
        guard.partitions.keys().cloned().collect()
    }

    pub fn total_events(&self) -> usize {
        let guard = self.state.lock().expect("partitioned sink lock poisoned");
        guard.partitions.values().map(Vec::len).sum()
    }
}

impl EventSink for PartitionedSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> SinkCapabilities {
        SinkCapabilities {
            supports_batching: true,
            max_payload_bytes: None,
            durable: true,
            accepts_dlq: false,
        }
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        let mut guard = self.state.lock().expect("partitioned sink lock poisoned");
        let bucket = guard.partitions.entry(event.tenant.clone()).or_default();
        if bucket.len() >= self.max_per_tenant {
            return Err(DispatchError::CapacityExceeded {
                sink: self.name.clone(),
                limit: self.max_per_tenant,
            });
        }
        bucket.push(event.clone());
        Ok(DispatchReceipt {
            sink_name: self.name.clone(),
            event_id: event.id.clone(),
            bytes_written: event.payload_bytes,
        })
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        Ok(self.total_events())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core::{EventKind, Severity};

    #[test]
    fn memory_sink_capacity_and_transient_failures() {
        let sink = MemorySink::with_capacity("mem-a", 1);
        sink.inject_transient_failures(1);

        let e1 = EventEnvelope::new("e1", "acme", "api", Severity::Info, EventKind::Metric);
        let e2 = EventEnvelope::new("e2", "acme", "api", Severity::Info, EventKind::Metric);

        assert!(matches!(
            sink.deliver(&e1),
            Err(DispatchError::Unavailable { .. })
        ));
        let receipt = sink.deliver(&e1).expect("second delivery should succeed");
        assert_eq!(receipt.event_id, "e1");
        assert!(matches!(
            sink.deliver(&e2),
            Err(DispatchError::CapacityExceeded { limit: 1, .. })
        ));
        assert_eq!(sink.flush().unwrap(), 1);
        assert_eq!(sink.flush_count(), 1);
    }

    #[test]
    fn partitioned_sink_isolates_tenants() {
        let sink = PartitionedSink::new("tenant-store", 2);
        let a1 = EventEnvelope::new("a1", "alpha", "svc", Severity::Info, EventKind::Audit);
        let b1 = EventEnvelope::new("b1", "beta", "svc", Severity::Warn, EventKind::Alert);
        let a2 = EventEnvelope::new("a2", "alpha", "svc", Severity::Error, EventKind::Audit);
        let a3 = EventEnvelope::new("a3", "alpha", "svc", Severity::Error, EventKind::Audit);

        sink.deliver(&a1).unwrap();
        sink.deliver(&b1).unwrap();
        sink.deliver(&a2).unwrap();
        assert!(matches!(
            sink.deliver(&a3),
            Err(DispatchError::CapacityExceeded { limit: 2, .. })
        ));
        assert_eq!(sink.events_for_tenant("alpha").len(), 2);
        assert_eq!(sink.events_for_tenant("beta").len(), 1);
        assert_eq!(sink.total_events(), 3);
    }
}
""",
    "crates/mesh_sinks/src/decorators.rs": """//! Composable sink decorators for tag redaction, metrics, retries, and fallback.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use mesh_core::{
    DispatchError, DispatchReceipt, EventEnvelope, EventSink, SinkCapabilities, SinkHealth,
};

/// Redacts configured sensitive tag keys before delegating to the inner sink.
pub struct RedactingSink {
    inner: Box<dyn EventSink>,
    sensitive_keys: BTreeSet<String>,
    replacement: String,
}

impl RedactingSink {
    pub fn new(
        inner: Box<dyn EventSink>,
        sensitive_keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            inner,
            sensitive_keys: sensitive_keys.into_iter().map(Into::into).collect(),
            replacement: "[REDACTED]".to_string(),
        }
    }

    pub fn with_replacement(mut self, replacement: impl Into<String>) -> Self {
        self.replacement = replacement.into();
        self
    }
}

impl EventSink for RedactingSink {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn capabilities(&self) -> SinkCapabilities {
        self.inner.capabilities()
    }

    fn health(&self) -> SinkHealth {
        self.inner.health()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        let needs_redaction = self
            .sensitive_keys
            .iter()
            .any(|k| event.tags.contains_key(k));
        if !needs_redaction {
            return self.inner.deliver(event);
        }
        let mut sanitized = event.clone();
        for key in &self.sensitive_keys {
            if let Some(val) = sanitized.tags.get_mut(key) {
                *val = self.replacement.clone();
            }
        }
        self.inner.deliver(&sanitized)
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        self.inner.flush()
    }
}

/// Counters collected by `MetricsSink`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SinkStats {
    pub delivered: usize,
    pub failed: usize,
    pub bytes_written: usize,
    pub flushes: usize,
}

/// Observes deliveries, failures, written bytes, and flushes for an inner sink.
pub struct MetricsSink {
    inner: Box<dyn EventSink>,
    stats: Arc<Mutex<SinkStats>>,
}

impl MetricsSink {
    pub fn new(inner: Box<dyn EventSink>) -> Self {
        Self {
            inner,
            stats: Arc::new(Mutex::new(SinkStats::default())),
        }
    }

    pub fn stats(&self) -> SinkStats {
        self.stats.lock().expect("metrics sink lock poisoned").clone()
    }

    pub fn stats_handle(&self) -> Arc<Mutex<SinkStats>> {
        Arc::clone(&self.stats)
    }
}

impl EventSink for MetricsSink {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn capabilities(&self) -> SinkCapabilities {
        self.inner.capabilities()
    }

    fn health(&self) -> SinkHealth {
        self.inner.health()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        match self.inner.deliver(event) {
            Ok(receipt) => {
                let mut guard = self.stats.lock().expect("metrics sink lock poisoned");
                guard.delivered += 1;
                guard.bytes_written += receipt.bytes_written;
                Ok(receipt)
            }
            Err(err) => {
                let mut guard = self.stats.lock().expect("metrics sink lock poisoned");
                guard.failed += 1;
                Err(err)
            }
        }
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        let flushed = self.inner.flush()?;
        let mut guard = self.stats.lock().expect("metrics sink lock poisoned");
        guard.flushes += 1;
        Ok(flushed)
    }
}

/// Retries retryable (`DispatchError::is_retryable`) errors up to `max_retries` times.
pub struct RetrySink {
    inner: Box<dyn EventSink>,
    max_retries: u32,
}

impl RetrySink {
    pub fn new(inner: Box<dyn EventSink>, max_retries: u32) -> Self {
        Self { inner, max_retries }
    }
}

impl EventSink for RetrySink {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn capabilities(&self) -> SinkCapabilities {
        self.inner.capabilities()
    }

    fn health(&self) -> SinkHealth {
        self.inner.health()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        let mut last_err: Option<DispatchError> = None;
        for _ in 0..=self.max_retries {
            match self.inner.deliver(event) {
                Ok(receipt) => return Ok(receipt),
                Err(err) => {
                    if !err.is_retryable() {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.expect("at least one delivery attempt must execute"))
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        self.inner.flush()
    }
}

/// Attempts delivery to `primary`, falling back to `secondary` on any primary error.
pub struct FallbackSink {
    name: String,
    primary: Box<dyn EventSink>,
    secondary: Box<dyn EventSink>,
}

impl FallbackSink {
    pub fn new(
        name: impl Into<String>,
        primary: Box<dyn EventSink>,
        secondary: Box<dyn EventSink>,
    ) -> Self {
        Self {
            name: name.into(),
            primary,
            secondary,
        }
    }
}

impl EventSink for FallbackSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> SinkCapabilities {
        self.primary.capabilities()
    }

    fn deliver(&self, event: &EventEnvelope) -> Result<DispatchReceipt, DispatchError> {
        match self.primary.deliver(event) {
            Ok(receipt) => Ok(receipt),
            Err(_) => self.secondary.deliver(event),
        }
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        let a = self.primary.flush()?;
        let b = self.secondary.flush()?;
        Ok(a + b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemorySink;
    use mesh_core::{EventKind, Severity};

    #[test]
    fn redacting_and_metrics_decorators_compose() {
        let inner = MemorySink::new("audit-store");
        let probe = inner.clone();
        let redacted = RedactingSink::new(Box::new(inner), ["api_key", "ssn"]);
        let metrics = MetricsSink::new(Box::new(redacted));

        let ev = EventEnvelope::new("ev-9", "acme", "auth", Severity::Info, EventKind::Audit)
            .with_payload_bytes(300)
            .with_tag("api_key", "secret-123")
            .with_tag("region", "us-east");

        let receipt = metrics.deliver(&ev).unwrap();
        assert_eq!(receipt.bytes_written, 300);

        let recorded = probe.recorded_events();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].tag("api_key"), Some("[REDACTED]"));
        assert_eq!(recorded[0].tag("region"), Some("us-east"));

        let stats = metrics.stats();
        assert_eq!(stats.delivered, 1);
        assert_eq!(stats.failed, 0);
        assert_eq!(stats.bytes_written, 300);
    }

    #[test]
    fn retry_and_fallback_decorators() {
        let flaky = MemorySink::new("flaky");
        flaky.inject_transient_failures(2);
        let probe = flaky.clone();
        let retrying = RetrySink::new(Box::new(flaky), 2);

        let ev = EventEnvelope::new("ev-r", "acme", "pay", Severity::Error, EventKind::Alert);
        retrying.deliver(&ev).expect("should succeed on 3rd try");
        assert_eq!(probe.len(), 1);

        let full = MemorySink::with_capacity("full", 0);
        let backup = MemorySink::new("backup");
        let backup_probe = backup.clone();
        let fallback = FallbackSink::new("ha-sink", Box::new(full), Box::new(backup));
        let receipt = fallback.deliver(&ev).expect("fallback should handle full primary");
        assert_eq!(receipt.sink_name, "backup");
        assert_eq!(backup_probe.len(), 1);
    }
}
""",
    "crates/mesh_router/Cargo.toml": """[package]
name = "mesh_router"
version = "0.1.0"
edition = "2021"

[dependencies]
mesh_core = { path = "../mesh_core" }
mesh_policy = { path = "../mesh_policy" }
mesh_sinks = { path = "../mesh_sinks" }
""",
    "crates/mesh_router/src/lib.rs": """//! Priority routing tables and policy-integrated event dispatchers.

pub mod dispatcher;
pub mod table;

pub use dispatcher::{DispatchReport, RouterDispatcher};
pub use table::{ResolvedRoute, RouteMatcher, RouteSpec, RoutingTable};
""",
    "crates/mesh_router/src/table.rs": """//! Priority-ordered routing table and event matcher predicates.

use mesh_core::{EventEnvelope, EventKind, Severity};

/// Predicate matching criteria for a route; all specified constraints must hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteMatcher {
    pub tenant: Option<String>,
    pub service_prefix: Option<String>,
    pub kind: Option<EventKind>,
    pub min_severity: Option<Severity>,
    pub required_tag: Option<(String, String)>,
}

impl RouteMatcher {
    pub fn any() -> Self {
        Self::default()
    }

    pub fn with_tenant(mut self, tenant: impl Into<String>) -> Self {
        self.tenant = Some(tenant.into());
        self
    }

    pub fn with_service_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.service_prefix = Some(prefix.into());
        self
    }

    pub fn with_kind(mut self, kind: EventKind) -> Self {
        self.kind = Some(kind);
        self
    }

    pub fn with_min_severity(mut self, severity: Severity) -> Self {
        self.min_severity = Some(severity);
        self
    }

    pub fn with_tag(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.required_tag = Some((key.into(), value.into()));
        self
    }

    pub fn matches(&self, event: &EventEnvelope) -> bool {
        if let Some(ref tenant) = self.tenant {
            if &event.tenant != tenant {
                return false;
            }
        }
        if let Some(ref prefix) = self.service_prefix {
            if !event.service.starts_with(prefix) {
                return false;
            }
        }
        if let Some(kind) = self.kind {
            if event.kind != kind {
                return false;
            }
        }
        if let Some(min_sev) = self.min_severity {
            if event.severity < min_sev {
                return false;
            }
        }
        if let Some((ref k, ref v)) = self.required_tag {
            if event.tag(k) != Some(v.as_str()) {
                return false;
            }
        }
        true
    }
}

/// Named route entry mapping matching events to a registered sink name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSpec {
    pub name: String,
    pub priority: i32,
    pub matcher: RouteMatcher,
    pub target_sink: String,
}

impl RouteSpec {
    pub fn new(
        name: impl Into<String>,
        priority: i32,
        matcher: RouteMatcher,
        target_sink: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            priority,
            matcher,
            target_sink: target_sink.into(),
        }
    }
}

/// Resolved destination chosen by `RoutingTable::resolve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRoute {
    pub route_name: String,
    pub target_sink: String,
}

/// Priority-ordered routing table with optional default and dead-letter sinks.
#[derive(Debug, Clone, Default)]
pub struct RoutingTable {
    routes: Vec<RouteSpec>,
    default_sink: Option<String>,
    dlq_sink: Option<String>,
}

impl RoutingTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_route(&mut self, route: RouteSpec) {
        self.routes.push(route);
        self.routes
            .sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.name.cmp(&b.name)));
    }

    pub fn with_default_sink(mut self, sink: impl Into<String>) -> Self {
        self.default_sink = Some(sink.into());
        self
    }

    pub fn with_dlq_sink(mut self, sink: impl Into<String>) -> Self {
        self.dlq_sink = Some(sink.into());
        self
    }

    pub fn dlq_sink(&self) -> Option<&str> {
        self.dlq_sink.as_deref()
    }

    pub fn route_count(&self) -> usize {
        self.routes.len()
    }

    pub fn resolve(&self, event: &EventEnvelope) -> Option<ResolvedRoute> {
        for route in &self.routes {
            if route.matcher.matches(event) {
                return Some(ResolvedRoute {
                    route_name: route.name.clone(),
                    target_sink: route.target_sink.clone(),
                });
            }
        }
        self.default_sink.as_ref().map(|sink| ResolvedRoute {
            route_name: "default".to_string(),
            target_sink: sink.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_highest_priority_and_falls_back_to_default() {
        let mut table = RoutingTable::new().with_default_sink("catchall");
        table.add_route(RouteSpec::new(
            "alerts-low",
            10,
            RouteMatcher::any().with_kind(EventKind::Alert),
            "pager-low",
        ));
        table.add_route(RouteSpec::new(
            "alerts-crit",
            50,
            RouteMatcher::any()
                .with_kind(EventKind::Alert)
                .with_min_severity(Severity::Critical),
            "pager-crit",
        ));

        let crit = EventEnvelope::new("1", "acme", "db", Severity::Critical, EventKind::Alert);
        assert_eq!(
            table.resolve(&crit),
            Some(ResolvedRoute {
                route_name: "alerts-crit".to_string(),
                target_sink: "pager-crit".to_string(),
            })
        );

        let info = EventEnvelope::new("2", "acme", "web", Severity::Info, EventKind::Metric);
        assert_eq!(
            table.resolve(&info),
            Some(ResolvedRoute {
                route_name: "default".to_string(),
                target_sink: "catchall".to_string(),
            })
        );
    }
}
""",
    "crates/mesh_router/src/dispatcher.rs": """//! Central router dispatcher combining policy evaluation, sink resolution, and DLQ fallback.

use std::collections::BTreeMap;
use std::sync::Arc;

use mesh_core::{DispatchError, DispatchReceipt, EventEnvelope, EventSink};
use mesh_policy::{PolicyDecision, PolicyEngine};

use crate::table::RoutingTable;

/// Outcome of dispatching a single event through `RouterDispatcher`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchReport {
    pub receipt: DispatchReceipt,
    pub route_name: String,
    pub routed_to_dlq: bool,
    pub rerouted_by_policy: Option<String>,
}

/// Evaluates policy rules, selects target sinks, and handles DLQ fallback.
pub struct RouterDispatcher {
    policy: PolicyEngine,
    table: RoutingTable,
    sinks: BTreeMap<String, Arc<dyn EventSink>>,
}

impl RouterDispatcher {
    pub fn new(policy: PolicyEngine, table: RoutingTable) -> Self {
        Self {
            policy,
            table,
            sinks: BTreeMap::new(),
        }
    }

    pub fn register_sink(&mut self, sink: Arc<dyn EventSink>) {
        self.sinks.insert(sink.name().to_string(), sink);
    }

    pub fn sink_names(&self) -> Vec<String> {
        self.sinks.keys().cloned().collect()
    }

    pub fn flush_all(&self) -> Result<usize, DispatchError> {
        let mut total = 0;
        for sink in self.sinks.values() {
            total += sink.flush()?;
        }
        Ok(total)
    }

    pub fn dispatch(&self, event: &EventEnvelope) -> Result<DispatchReport, DispatchError> {
        event.validate()?;

        let eval = self.policy.evaluate(event);
        let (route_name, target_sink_name, rerouted_by_policy) = match eval.decision {
            PolicyDecision::Allow => {
                let resolved = self.table.resolve(event).ok_or_else(|| {
                    DispatchError::RouteNotFound {
                        event_id: event.id.clone(),
                    }
                })?;
                (resolved.route_name, resolved.target_sink, None)
            }
            PolicyDecision::Drop { reason } => {
                return Err(DispatchError::PolicyRejected {
                    rule: eval.matched_rule.unwrap_or_else(|| "unknown".to_string()),
                    reason,
                });
            }
            PolicyDecision::Throttle {
                retry_after_ms,
                reason,
            } => {
                return Err(DispatchError::PolicyRejected {
                    rule: eval.matched_rule.unwrap_or_else(|| "unknown".to_string()),
                    reason: format!("throttled ({}ms): {}", retry_after_ms, reason),
                });
            }
            PolicyDecision::Reroute { target_sink, .. } => (
                "policy_reroute".to_string(),
                target_sink,
                eval.matched_rule,
            ),
        };

        let sink = self.sinks.get(&target_sink_name).ok_or_else(|| {
            DispatchError::RouteNotFound {
                event_id: event.id.clone(),
            }
        })?;

        match sink.deliver(event) {
            Ok(receipt) => Ok(DispatchReport {
                receipt,
                route_name,
                routed_to_dlq: false,
                rerouted_by_policy,
            }),
            Err(primary_err) => {
                if let Some(dlq_name) = self.table.dlq_sink() {
                    if let Some(dlq_sink) = self.sinks.get(dlq_name) {
                        if let Ok(dlq_receipt) = dlq_sink.deliver(event) {
                            return Ok(DispatchReport {
                                receipt: dlq_receipt,
                                route_name,
                                routed_to_dlq: true,
                                rerouted_by_policy,
                            });
                        }
                    }
                }
                Err(primary_err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{RouteMatcher, RouteSpec};
    use mesh_core::{EventKind, Severity};
    use mesh_policy::{SeverityGateRule, TenantIsolationRule};
    use mesh_sinks::MemorySink;

    #[test]
    fn dispatches_reroutes_drops_and_uses_dlq() {
        let mut policy = PolicyEngine::new();
        policy.add_rule(Box::new(SeverityGateRule::new("min-info", Severity::Info)));
        policy.add_rule(Box::new(TenantIsolationRule::new(
            "vip",
            ["vip-co"],
            "vip-sink",
        )));

        let mut table = RoutingTable::new()
            .with_default_sink("primary")
            .with_dlq_sink("dlq");
        table.add_route(RouteSpec::new(
            "alerts",
            100,
            RouteMatcher::any().with_kind(EventKind::Alert),
            "alert-sink",
        ));

        let primary = MemorySink::with_capacity("primary", 1);
        let alert_sink = MemorySink::new("alert-sink");
        let vip_sink = MemorySink::new("vip-sink");
        let dlq = MemorySink::new("dlq");

        let mut dispatcher = RouterDispatcher::new(policy, table);
        dispatcher.register_sink(Arc::new(primary.clone()));
        dispatcher.register_sink(Arc::new(alert_sink.clone()));
        dispatcher.register_sink(Arc::new(vip_sink.clone()));
        dispatcher.register_sink(Arc::new(dlq.clone()));

        // Dropped by severity policy
        let dbg = EventEnvelope::new("d1", "acme", "api", Severity::Debug, EventKind::Trace);
        assert!(matches!(
            dispatcher.dispatch(&dbg),
            Err(DispatchError::PolicyRejected { .. })
        ));

        // Rerouted by tenant isolation policy
        let vip = EventEnvelope::new("v1", "vip-co", "api", Severity::Info, EventKind::Metric);
        let r_vip = dispatcher.dispatch(&vip).unwrap();
        assert_eq!(r_vip.receipt.sink_name, "vip-sink");
        assert_eq!(r_vip.rerouted_by_policy.as_deref(), Some("vip"));
        assert!(!r_vip.routed_to_dlq);

        // First primary succeeds; second overflows primary into DLQ
        let p1 = EventEnvelope::new("p1", "acme", "api", Severity::Info, EventKind::Metric);
        let p2 = EventEnvelope::new("p2", "acme", "api", Severity::Info, EventKind::Metric);
        assert!(!dispatcher.dispatch(&p1).unwrap().routed_to_dlq);
        let r_dlq = dispatcher.dispatch(&p2).unwrap();
        assert!(r_dlq.routed_to_dlq);
        assert_eq!(r_dlq.receipt.sink_name, "dlq");
        assert_eq!(dlq.len(), 1);
    }
}
""",
    "crates/mesh_pipeline/Cargo.toml": """[package]
name = "mesh_pipeline"
version = "0.1.0"
edition = "2021"

[dependencies]
mesh_core = { path = "../mesh_core" }
mesh_policy = { path = "../mesh_policy" }
mesh_sinks = { path = "../mesh_sinks" }
mesh_router = { path = "../mesh_router" }
""",
    "crates/mesh_pipeline/src/lib.rs": """//! Ergonomic pipeline builder and batch ingestion orchestrator.

use std::sync::Arc;

use mesh_core::{DispatchError, EventEnvelope, EventSink};
use mesh_policy::{PolicyEngine, PolicyRule};
use mesh_router::{DispatchReport, RouteSpec, RouterDispatcher, RoutingTable};

/// Aggregate counts produced by `TelemetryPipeline::ingest_batch`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchSummary {
    pub total: usize,
    pub delivered: usize,
    pub dlq_delivered: usize,
    pub policy_dropped: usize,
    pub failed: usize,
    pub total_bytes: usize,
}

/// Fluent builder for assembling a `TelemetryPipeline`.
#[derive(Default)]
pub struct PipelineBuilder {
    policy: PolicyEngine,
    table: RoutingTable,
    sinks: Vec<Arc<dyn EventSink>>,
}

impl PipelineBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_policy_rule(mut self, rule: Box<dyn PolicyRule>) -> Self {
        self.policy.add_rule(rule);
        self
    }

    pub fn with_route(mut self, route: RouteSpec) -> Self {
        self.table.add_route(route);
        self
    }

    pub fn with_default_sink(mut self, sink_name: impl Into<String>) -> Self {
        self.table = self.table.with_default_sink(sink_name);
        self
    }

    pub fn with_dlq_sink(mut self, sink_name: impl Into<String>) -> Self {
        self.table = self.table.with_dlq_sink(sink_name);
        self
    }

    pub fn register_sink(mut self, sink: Arc<dyn EventSink>) -> Self {
        self.sinks.push(sink);
        self
    }

    pub fn build(self) -> TelemetryPipeline {
        let mut dispatcher = RouterDispatcher::new(self.policy, self.table);
        for sink in self.sinks {
            dispatcher.register_sink(sink);
        }
        TelemetryPipeline { dispatcher }
    }
}

/// High-level entry point for single and batch telemetry ingestion.
pub struct TelemetryPipeline {
    dispatcher: RouterDispatcher,
}

impl TelemetryPipeline {
    pub fn ingest(&self, event: &EventEnvelope) -> Result<DispatchReport, DispatchError> {
        self.dispatcher.dispatch(event)
    }

    pub fn ingest_batch(&self, events: &[EventEnvelope]) -> BatchSummary {
        let mut summary = BatchSummary {
            total: events.len(),
            ..BatchSummary::default()
        };
        for event in events {
            match self.dispatcher.dispatch(event) {
                Ok(report) => {
                    summary.total_bytes += report.receipt.bytes_written;
                    if report.routed_to_dlq {
                        summary.dlq_delivered += 1;
                    } else {
                        summary.delivered += 1;
                    }
                }
                Err(DispatchError::PolicyRejected { .. }) => {
                    summary.policy_dropped += 1;
                }
                Err(_) => {
                    summary.failed += 1;
                }
            }
        }
        summary
    }

    pub fn flush(&self) -> Result<usize, DispatchError> {
        self.dispatcher.flush_all()
    }

    pub fn dispatcher(&self) -> &RouterDispatcher {
        &self.dispatcher
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core::{EventKind, Severity};
    use mesh_policy::SeverityGateRule;
    use mesh_router::RouteMatcher;
    use mesh_sinks::MemorySink;

    #[test]
    fn pipeline_batch_summary_accounts_deliveries_and_drops() {
        let main_sink = MemorySink::new("main");
        let dlq_sink = MemorySink::new("dlq");

        let pipeline = PipelineBuilder::new()
            .with_policy_rule(Box::new(SeverityGateRule::new("gate", Severity::Info)))
            .with_route(RouteSpec::new(
                "metrics",
                10,
                RouteMatcher::any().with_kind(EventKind::Metric),
                "main",
            ))
            .with_default_sink("main")
            .with_dlq_sink("dlq")
            .register_sink(Arc::new(main_sink.clone()))
            .register_sink(Arc::new(dlq_sink.clone()))
            .build();

        let batch = vec![
            EventEnvelope::new("1", "acme", "api", Severity::Info, EventKind::Metric)
                .with_payload_bytes(100),
            EventEnvelope::new("2", "acme", "api", Severity::Debug, EventKind::Metric)
                .with_payload_bytes(50),
            EventEnvelope::new("3", "acme", "api", Severity::Warn, EventKind::Alert)
                .with_payload_bytes(200),
        ];

        let summary = pipeline.ingest_batch(&batch);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.delivered, 2);
        assert_eq!(summary.policy_dropped, 1);
        assert_eq!(summary.dlq_delivered, 0);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.total_bytes, 300);
        assert_eq!(main_sink.len(), 2);
    }
}
""",
    "crates/mesh_pipeline/tests/integration_tests.rs": """//! End-to-end multi-crate telemetry mesh integration tests.

use std::sync::Arc;

use mesh_core::{DispatchError, EventEnvelope, EventKind, Severity};
use mesh_pipeline::PipelineBuilder;
use mesh_policy::{PayloadLimitRule, SeverityGateRule, TagRequiredRule, TenantIsolationRule};
use mesh_router::{RouteMatcher, RouteSpec};
use mesh_sinks::{MemorySink, MetricsSink, PartitionedSink, RedactingSink, RetrySink};

#[test]
fn end_to_end_pipeline_with_decorators_retries_and_dlq() {
    let audit_raw = MemorySink::new("audit-sink");
    let audit_probe = audit_raw.clone();
    let audit_decorated = MetricsSink::new(Box::new(RedactingSink::new(
        Box::new(audit_raw),
        ["auth_token"],
    )));
    let audit_stats = audit_decorated.stats_handle();

    let metrics_raw = MemorySink::with_capacity("metrics-sink", 2);
    metrics_raw.inject_transient_failures(1);
    let metrics_probe = metrics_raw.clone();
    let metrics_retry = RetrySink::new(Box::new(metrics_raw), 2);

    let archive = PartitionedSink::new("archive-sink", 10);
    let dlq = MemorySink::new("dlq-sink");

    let pipeline = PipelineBuilder::new()
        .with_policy_rule(Box::new(
            SeverityGateRule::new("min-info", Severity::Info).exempt_kind(EventKind::Audit),
        ))
        .with_policy_rule(Box::new(TagRequiredRule::new(
            "audit-actor",
            EventKind::Audit,
            ["actor"],
        )))
        .with_policy_rule(Box::new(PayloadLimitRule::reroute_over(
            "big-payload",
            1024,
            "archive-sink",
        )))
        .with_policy_rule(Box::new(TenantIsolationRule::new(
            "isolated",
            ["secure-gov"],
            "archive-sink",
        )))
        .with_route(RouteSpec::new(
            "audit-route",
            100,
            RouteMatcher::any().with_kind(EventKind::Audit),
            "audit-sink",
        ))
        .with_route(RouteSpec::new(
            "metrics-route",
            50,
            RouteMatcher::any().with_kind(EventKind::Metric),
            "metrics-sink",
        ))
        .with_default_sink("metrics-sink")
        .with_dlq_sink("dlq-sink")
        .register_sink(Arc::new(audit_decorated))
        .register_sink(Arc::new(metrics_retry))
        .register_sink(Arc::new(archive.clone()))
        .register_sink(Arc::new(dlq.clone()))
        .build();

    let audit_ev = EventEnvelope::new("a1", "acme", "iam", Severity::Debug, EventKind::Audit)
        .with_payload_bytes(220)
        .with_tag("actor", "ops-1")
        .with_tag("auth_token", "tok-secret");
    let r_audit = pipeline.ingest(&audit_ev).unwrap();
    assert_eq!(r_audit.route_name, "audit-route");
    assert_eq!(audit_probe.recorded_events()[0].tag("auth_token"), Some("[REDACTED]"));
    assert_eq!(audit_stats.lock().unwrap().delivered, 1);

    let big_ev = EventEnvelope::new("b1", "acme", "collector", Severity::Info, EventKind::Metric)
        .with_payload_bytes(2048);
    let r_big = pipeline.ingest(&big_ev).unwrap();
    assert_eq!(r_big.receipt.sink_name, "archive-sink");
    assert_eq!(r_big.rerouted_by_policy.as_deref(), Some("big-payload"));
    assert_eq!(archive.events_for_tenant("acme").len(), 1);

    let m1 = EventEnvelope::new("m1", "acme", "web", Severity::Info, EventKind::Metric)
        .with_payload_bytes(100);
    let m2 = EventEnvelope::new("m2", "acme", "web", Severity::Info, EventKind::Metric)
        .with_payload_bytes(100);
    let m3 = EventEnvelope::new("m3", "acme", "web", Severity::Info, EventKind::Metric)
        .with_payload_bytes(100);

    // m1 hits transient outage once and recovers via RetrySink
    assert!(!pipeline.ingest(&m1).unwrap().routed_to_dlq);
    assert!(!pipeline.ingest(&m2).unwrap().routed_to_dlq);
    // m3 hits capacity limit (non-retryable) and falls into DLQ
    let r_m3 = pipeline.ingest(&m3).unwrap();
    assert!(r_m3.routed_to_dlq);
    assert_eq!(r_m3.receipt.sink_name, "dlq-sink");
    assert_eq!(metrics_probe.len(), 2);
    assert_eq!(dlq.len(), 1);

    // Missing required tag on Audit is rejected by policy, never sent to DLQ
    let bad_audit = EventEnvelope::new("a2", "acme", "iam", Severity::Error, EventKind::Audit);
    assert!(matches!(
        pipeline.ingest(&bad_audit),
        Err(DispatchError::PolicyRejected { .. })
    ));
    assert_eq!(dlq.len(), 1);
}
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
