#!/usr/bin/env python3
"""Independent verification oracle for HO07_rust_multicrate_trait_migration."""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

CONTRACT_TEST_RS = r'''
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use mesh_core::{
    DeliveryContext, DispatchError, DispatchReceipt, EventEnvelope, EventKind, EventSink,
    NullSink, Severity, SinkCapabilities,
};
use mesh_pipeline::PipelineBuilder;
use mesh_policy::{PolicyDecision, PolicyEngine, PolicyRule, SeverityGateRule, TenantByteQuotaRule, TenantIsolationRule};
use mesh_router::{RouteMatcher, RouteSpec, RouterDispatcher, RoutingTable};
use mesh_sinks::{FallbackSink, MemorySink, MetricsSink, PartitionedSink, RedactingSink, RetrySink};

struct CountingQuotaFailSink {
    calls: Arc<AtomicUsize>,
}

impl EventSink for CountingQuotaFailSink {
    fn name(&self) -> &str {
        "quota-fail"
    }

    fn capabilities(&self) -> SinkCapabilities {
        SinkCapabilities::default()
    }

    fn deliver(
        &self,
        event: &EventEnvelope,
        _ctx: &DeliveryContext,
    ) -> Result<DispatchReceipt, DispatchError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(DispatchError::QuotaExceeded {
            tenant: event.tenant.clone(),
            limit_bytes: 100,
            attempted_bytes: event.payload_bytes,
        })
    }

    fn flush(&self) -> Result<usize, DispatchError> {
        Ok(0)
    }
}

#[test]
fn contract_delivery_context_and_core_types() {
    let base = DeliveryContext::new("trace-abc");
    assert_eq!(base.trace_id, "trace-abc");
    assert_eq!(base.attempt, 1);
    assert!(!base.is_dlq);
    assert_eq!(base.origin_route, None);

    let step2 = base.with_attempt(3).with_route("audit-route").for_dlq();
    assert_eq!(step2.trace_id, "trace-abc");
    assert_eq!(step2.attempt, 3);
    assert!(step2.is_dlq);
    assert_eq!(step2.origin_route.as_deref(), Some("audit-route"));
    assert_eq!(base.attempt, 1);
    assert!(!base.is_dlq);

    let err = DispatchError::QuotaExceeded {
        tenant: "acme".to_string(),
        limit_bytes: 500,
        attempted_bytes: 750,
    };
    assert!(!err.is_retryable());
    assert_eq!(err.error_code(), "QUOTA_EXCEEDED");
    assert!(!err.to_string().is_empty());

    let sink: Box<dyn EventSink> = Box::new(Arc::new(NullSink::new("null-1")));
    let ev = EventEnvelope::new("ev-1", "acme", "api", Severity::Info, EventKind::Trace)
        .with_payload_bytes(88);
    let receipt = sink.deliver(&ev, &step2).expect("null sink delivers");
    assert_eq!(receipt.sink_name, "null-1");
    assert_eq!(receipt.event_id, "ev-1");
    assert_eq!(receipt.bytes_written, 88);
    assert_eq!(receipt.trace_id, "trace-abc");
    assert_eq!(receipt.attempts, 3);
}

#[test]
fn contract_memory_and_partitioned_sink_contexts() {
    let mem = MemorySink::new("mem-ctx");
    let part = PartitionedSink::new("part-ctx", 4);

    let ev = EventEnvelope::new("e1", "alpha", "svc", Severity::Info, EventKind::Metric)
        .with_payload_bytes(120);
    let ctx = DeliveryContext::new("tr-1").with_attempt(2).with_route("r-alpha");

    let r1 = mem.deliver(&ev, &ctx).unwrap();
    assert_eq!(r1.trace_id, "tr-1");
    assert_eq!(r1.attempts, 2);
    assert_eq!(mem.recorded_contexts(), vec![ctx.clone()]);

    let r2 = part.deliver(&ev, &ctx).unwrap();
    assert_eq!(r2.trace_id, "tr-1");
    assert_eq!(r2.attempts, 2);
    assert_eq!(part.recorded_contexts_for_tenant("alpha"), vec![ctx]);
    assert!(part.recorded_contexts_for_tenant("missing").is_empty());
}

#[test]
fn contract_retry_sink_attempts_and_non_retryable_errors() {
    let flaky = MemorySink::new("flaky");
    flaky.inject_transient_failures(2);
    let probe = flaky.clone();
    let retry = RetrySink::new(Box::new(flaky), 2);

    let ev = EventEnvelope::new("e-ret", "acme", "pay", Severity::Error, EventKind::Alert);
    let ctx = DeliveryContext::new("tr-retry").with_route("alerts");
    let receipt = retry.deliver(&ev, &ctx).expect("recovers on 3rd attempt");
    assert_eq!(receipt.attempts, 3);
    assert_eq!(receipt.trace_id, "tr-retry");
    let recorded = probe.recorded_contexts();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].attempt, 3);
    assert_eq!(recorded[0].origin_route.as_deref(), Some("alerts"));

    // Non-retryable QuotaExceeded must NOT be retried.
    let calls = Arc::new(AtomicUsize::new(0));
    let non_retry = RetrySink::new(
        Box::new(CountingQuotaFailSink {
            calls: Arc::clone(&calls),
        }),
        4,
    );
    let err = non_retry.deliver(&ev, &ctx).unwrap_err();
    assert!(matches!(err, DispatchError::QuotaExceeded { .. }));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn contract_metrics_redacting_and_fallback_decorators() {
    let inner = MemorySink::new("store");
    let probe = inner.clone();
    let metrics = MetricsSink::new(Box::new(RedactingSink::new(
        Box::new(inner),
        ["secret"],
    )));

    let ev = EventEnvelope::new("e-m", "acme", "auth", Severity::Info, EventKind::Audit)
        .with_payload_bytes(100)
        .with_tag("secret", "top-secret");

    let normal_ctx = DeliveryContext::new("tr-norm");
    let dlq_ctx = DeliveryContext::new("tr-dlq").for_dlq();

    metrics.deliver(&ev, &normal_ctx).unwrap();
    metrics.deliver(&ev, &dlq_ctx).unwrap();

    let stats = metrics.stats();
    assert_eq!(stats.delivered, 2);
    assert_eq!(stats.dlq_delivered, 1);
    assert_eq!(stats.failed, 0);
    assert_eq!(probe.recorded_events()[0].tag("secret"), Some("[REDACTED]"));
    assert_eq!(probe.recorded_contexts().len(), 2);
    assert!(!probe.recorded_contexts()[0].is_dlq);
    assert!(probe.recorded_contexts()[1].is_dlq);

    // FallbackSink propagates context to secondary
    let primary_full = MemorySink::with_capacity("full", 0);
    let secondary = MemorySink::new("sec");
    let sec_probe = secondary.clone();
    let fb = FallbackSink::new("fb", Box::new(primary_full), Box::new(secondary));
    let r = fb.deliver(&ev, &dlq_ctx).unwrap();
    assert_eq!(r.sink_name, "sec");
    assert_eq!(r.trace_id, "tr-dlq");
    assert_eq!(sec_probe.recorded_contexts(), vec![dlq_ctx]);
}

#[test]
fn contract_tenant_byte_quota_rule_behavior() {
    let rule = TenantByteQuotaRule::new("tenant-quota", 1_000, 500)
        .with_tenant_override("enterprise", 1_200)
        .bypass_critical_audit(true);

    let e1 = EventEnvelope::new("1", "std", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(100)
        .with_payload_bytes(300);
    assert_eq!(rule.evaluate(&e1), PolicyDecision::Allow);

    // Overflowing event must reject WITHOUT consuming bytes
    let e2 = EventEnvelope::new("2", "std", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(200)
        .with_payload_bytes(300);
    assert_eq!(
        rule.evaluate(&e2),
        PolicyDecision::RejectQuota {
            tenant: "std".to_string(),
            limit_bytes: 500,
            attempted_bytes: 600,
        }
    );

    // Critical + Audit bypasses without charging quota
    let crit_audit = EventEnvelope::new("ca", "std", "iam", Severity::Critical, EventKind::Audit)
        .with_timestamp(250)
        .with_payload_bytes(5_000);
    assert_eq!(rule.evaluate(&crit_audit), PolicyDecision::Allow);

    // Critical + Alert does NOT bypass
    let crit_alert = EventEnvelope::new("cal", "std", "iam", Severity::Critical, EventKind::Alert)
        .with_timestamp(260)
        .with_payload_bytes(250);
    assert_eq!(
        rule.evaluate(&crit_alert),
        PolicyDecision::RejectQuota {
            tenant: "std".to_string(),
            limit_bytes: 500,
            attempted_bytes: 550,
        }
    );

    // Remaining 200B still fits in the same window (proves neither e2 nor crit_audit consumed bytes)
    let e3 = EventEnvelope::new("3", "std", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(999)
        .with_payload_bytes(200);
    assert_eq!(rule.evaluate(&e3), PolicyDecision::Allow);

    // Window rollover at t=1000 resets usage
    let e4 = EventEnvelope::new("4", "std", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(1_000)
        .with_payload_bytes(500);
    assert_eq!(rule.evaluate(&e4), PolicyDecision::Allow);

    // Tenant override applies independently
    let ent1 = EventEnvelope::new("e1", "enterprise", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(100)
        .with_payload_bytes(1_100);
    assert_eq!(rule.evaluate(&ent1), PolicyDecision::Allow);

    let ent2 = EventEnvelope::new("e2", "enterprise", "api", Severity::Info, EventKind::Metric)
        .with_timestamp(200)
        .with_payload_bytes(200);
    assert_eq!(
        rule.evaluate(&ent2),
        PolicyDecision::RejectQuota {
            tenant: "enterprise".to_string(),
            limit_bytes: 1_200,
            attempted_bytes: 1_300,
        }
    );

    // Default bypass_critical_audit is false
    let strict_rule = TenantByteQuotaRule::new("strict", 1_000, 100);
    let strict_ca = EventEnvelope::new("sca", "std", "iam", Severity::Critical, EventKind::Audit)
        .with_timestamp(10)
        .with_payload_bytes(200);
    assert!(matches!(
        strict_rule.evaluate(&strict_ca),
        PolicyDecision::RejectQuota { .. }
    ));
}

#[test]
fn contract_router_and_pipeline_integration() {
    let mut policy = PolicyEngine::new();
    policy.add_rule(Box::new(SeverityGateRule::new("min-info", Severity::Info)));
    policy.add_rule(Box::new(
        TenantByteQuotaRule::new("quota", 1_000, 300).bypass_critical_audit(true),
    ));
    policy.add_rule(Box::new(TenantIsolationRule::new(
        "iso",
        ["vip"],
        "vip-sink",
    )));

    let mut table = RoutingTable::new()
        .with_default_sink("default-sink")
        .with_dlq_sink("dlq-sink");
    table.add_route(RouteSpec::new(
        "alerts-route",
        50,
        RouteMatcher::any().with_kind(EventKind::Alert),
        "alert-sink",
    ));

    let default_sink = MemorySink::with_capacity("default-sink", 1);
    let alert_sink = MemorySink::new("alert-sink");
    let vip_sink = MemorySink::new("vip-sink");
    let dlq_raw = MemorySink::new("dlq-sink");
    let dlq_probe = dlq_raw.clone();
    let dlq_metrics = MetricsSink::new(Box::new(dlq_raw));
    let dlq_stats = dlq_metrics.stats_handle();

    let mut dispatcher = RouterDispatcher::new(policy, table);
    dispatcher.register_sink(Arc::new(default_sink.clone()));
    dispatcher.register_sink(Arc::new(alert_sink.clone()));
    dispatcher.register_sink(Arc::new(vip_sink.clone()));
    dispatcher.register_sink(Arc::new(dlq_metrics));

    // Matched route origin_route + custom trace_id
    let a1 = EventEnvelope::new("a1", "t1", "svc", Severity::Error, EventKind::Alert)
        .with_timestamp(10)
        .with_payload_bytes(100);
    let r_a1 = dispatcher
        .dispatch_with_context(&a1, DeliveryContext::new("custom-trace-a1"))
        .unwrap();
    assert_eq!(r_a1.receipt.trace_id, "custom-trace-a1");
    assert_eq!(
        alert_sink.recorded_contexts()[0].origin_route.as_deref(),
        Some("alerts-route")
    );

    // Default dispatch uses trace-{event.id} and origin_route = "default"
    let m1 = EventEnvelope::new("m1", "t1", "svc", Severity::Info, EventKind::Metric)
        .with_timestamp(20)
        .with_payload_bytes(100);
    let r_m1 = dispatcher.dispatch(&m1).unwrap();
    assert_eq!(r_m1.receipt.trace_id, "trace-m1");
    assert_eq!(
        default_sink.recorded_contexts()[0].origin_route.as_deref(),
        Some("default")
    );

    // Capacity overflow goes to DLQ with is_dlq=true and preserved origin_route
    let m2 = EventEnvelope::new("m2", "t1", "svc", Severity::Info, EventKind::Metric)
        .with_timestamp(30)
        .with_payload_bytes(100);
    let r_m2 = dispatcher.dispatch(&m2).unwrap();
    assert!(r_m2.routed_to_dlq);
    assert_eq!(r_m2.receipt.trace_id, "trace-m2");
    assert_eq!(dlq_probe.recorded_contexts().len(), 1);
    assert!(dlq_probe.recorded_contexts()[0].is_dlq);
    assert_eq!(
        dlq_probe.recorded_contexts()[0].origin_route.as_deref(),
        Some("default")
    );
    assert_eq!(dlq_stats.lock().unwrap().dlq_delivered, 1);

    // Quota rejection must return QuotaExceeded and NOT enter DLQ
    let m3 = EventEnvelope::new("m3", "t1", "svc", Severity::Info, EventKind::Metric)
        .with_timestamp(40)
        .with_payload_bytes(50);
    let err = dispatcher.dispatch(&m3).unwrap_err();
    assert!(matches!(
        err,
        DispatchError::QuotaExceeded {
            limit_bytes: 300,
            attempted_bytes: 350,
            ..
        }
    ));
    assert_eq!(dlq_probe.len(), 1);

    // Policy reroute sets origin_route = "policy_reroute"
    let v1 = EventEnvelope::new("v1", "vip", "svc", Severity::Info, EventKind::Metric)
        .with_timestamp(50)
        .with_payload_bytes(100);
    let r_v1 = dispatcher.dispatch(&v1).unwrap();
    assert_eq!(r_v1.receipt.sink_name, "vip-sink");
    assert_eq!(
        vip_sink.recorded_contexts()[0].origin_route.as_deref(),
        Some("policy_reroute")
    );

    // Pipeline ingest_with_trace and ingest_batch quota_rejected accounting
    let sink_p = MemorySink::with_capacity("p-main", 2);
    let dlq_p = MemorySink::new("p-dlq");
    let pipeline = PipelineBuilder::new()
        .with_policy_rule(Box::new(SeverityGateRule::new("g", Severity::Info)))
        .with_policy_rule(Box::new(TenantByteQuotaRule::new("q", 1_000, 250)))
        .with_default_sink("p-main")
        .with_dlq_sink("p-dlq")
        .register_sink(Arc::new(sink_p.clone()))
        .register_sink(Arc::new(dlq_p.clone()))
        .build();

    let tr_ev = EventEnvelope::new("x1", "b-ten", "api", Severity::Info, EventKind::Trace)
        .with_timestamp(10)
        .with_payload_bytes(100);
    let rep = pipeline.ingest_with_trace(&tr_ev, "trace-manual-99").unwrap();
    assert_eq!(rep.receipt.trace_id, "trace-manual-99");
    assert_eq!(sink_p.recorded_contexts()[0].trace_id, "trace-manual-99");

    let batch = vec![
        EventEnvelope::new("x2", "b-ten", "api", Severity::Info, EventKind::Trace)
            .with_timestamp(20)
            .with_payload_bytes(100), // delivered (total 200/250)
        EventEnvelope::new("x3", "b-ten", "api", Severity::Info, EventKind::Trace)
            .with_timestamp(30)
            .with_payload_bytes(100), // quota_rejected (300 > 250)
        EventEnvelope::new("x4", "b-ten", "api", Severity::Debug, EventKind::Trace)
            .with_timestamp(40)
            .with_payload_bytes(10),  // policy_dropped
        EventEnvelope::new("x5", "b-ten", "api", Severity::Info, EventKind::Trace)
            .with_timestamp(50)
            .with_payload_bytes(50),  // hits capacity limit (2) -> dlq_delivered (total 250/250)
    ];
    let summary = pipeline.ingest_batch(&batch);
    assert_eq!(summary.total, 4);
    assert_eq!(summary.delivered, 1);
    assert_eq!(summary.quota_rejected, 1);
    assert_eq!(summary.policy_dropped, 1);
    assert_eq!(summary.dlq_delivered, 1);
    assert_eq!(summary.failed, 0);
    assert_eq!(summary.total_bytes, 150);
}
'''

TEST_SUMMARY_RE = re.compile(r"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed;")


def _parse_cargo_test_counts(output: str) -> tuple[int, int]:
    passed = 0
    failed = 0
    for m in TEST_SUMMARY_RE.finditer(output):
        passed += int(m.group(1))
        failed += int(m.group(2))
    return passed, failed


def verify(workspace: Path) -> dict:
    errors: list[str] = []

    # 1. Run the workspace's own cargo test suite offline.
    ws_proc = subprocess.run(
        ["cargo", "test", "--workspace", "--offline"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=180,
    )
    ws_combined = ws_proc.stdout + "\n" + ws_proc.stderr
    ws_passed, ws_failed = _parse_cargo_test_counts(ws_combined)
    ws_ok = ws_proc.returncode == 0
    if not ws_ok:
        errors.append(f"workspace cargo test failed:\n{ws_combined.strip()[-2000:]}")
    elif ws_passed < 18:
        errors.append(
            f"expected at least 18 passing workspace tests (baseline has 16; add new unit/integration tests), got {ws_passed}"
        )

    # 2. Run independent contract verification tests in an isolated temp Cargo crate.
    contract_passed = 0
    contract_failed = 0
    contract_ok = False
    contract_compiled = False

    with tempfile.TemporaryDirectory(prefix="ho07_oracle_") as td:
        tmp = Path(td)
        (tmp / "src").mkdir(parents=True, exist_ok=True)
        (tmp / "tests").mkdir(parents=True, exist_ok=True)
        (tmp / "src" / "lib.rs").write_text("", encoding="utf-8")
        crates_dir = workspace / "crates"
        (tmp / "Cargo.toml").write_text(
            f'''[package]
name = "ho07_contract_oracle"
version = "0.1.0"
edition = "2021"

[dependencies]
mesh_core = {{ path = "{(crates_dir / "mesh_core").as_posix()}" }}
mesh_policy = {{ path = "{(crates_dir / "mesh_policy").as_posix()}" }}
mesh_sinks = {{ path = "{(crates_dir / "mesh_sinks").as_posix()}" }}
mesh_router = {{ path = "{(crates_dir / "mesh_router").as_posix()}" }}
mesh_pipeline = {{ path = "{(crates_dir / "mesh_pipeline").as_posix()}" }}
''',
            encoding="utf-8",
        )
        (tmp / "tests" / "contract.rs").write_text(CONTRACT_TEST_RS, encoding="utf-8")

        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(tmp / "target")

        c_proc = subprocess.run(
            ["cargo", "test", "--offline", "--test", "contract"],
            cwd=tmp,
            env=env,
            capture_output=True,
            text=True,
            timeout=180,
        )
        c_combined = c_proc.stdout + "\n" + c_proc.stderr
        contract_passed, contract_failed = _parse_cargo_test_counts(c_combined)
        contract_compiled = (contract_passed + contract_failed) > 0
        contract_ok = c_proc.returncode == 0 and contract_passed == 6 and contract_failed == 0
        if not contract_ok:
            errors.append(f"independent contract oracle failed:\n{c_combined.strip()[-2500:]}")

    total_passed = ws_passed + contract_passed
    total_tests = ws_passed + ws_failed + (contract_passed + contract_failed if contract_compiled else 6)
    oracle_passed = ws_ok and ws_passed >= 18 and contract_ok

    return {
        "oracle_passed": oracle_passed,
        "compiler_ok": ws_ok and contract_compiled,
        "tests_passed": total_passed,
        "tests_total": max(total_tests, 1),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
