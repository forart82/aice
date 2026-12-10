#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO11 (Rust multi-crate jobgrid)."""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 14
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 6

BASELINE_TEST_NAMES = {
    "token_bucket_burst_and_basic_refill",
    "limiter_enforces_in_flight_limit",
    "token_bucket_preserves_fractional_refill_under_frequent_polling",
    "release_in_flight_rejects_underflow_on_zero",
    "shard_orders_candidates_by_priority_then_fifo",
    "shard_retry_and_dead_letter_transitions",
    "lease_table_issues_strictly_monotonic_fencing_tokens_after_expiry",
    "lease_table_rejects_renew_after_expiry",
    "basic_submit_claim_and_ack_lifecycle",
    "claim_skips_throttled_tenant_for_other_ready_tenant",
    "nack_requeues_with_backoff_then_dead_letters",
    "reap_expired_releases_in_flight_quota_and_bumps_fencing_token",
    "ack_rejects_expired_lease_even_before_reap",
    "steal_work_updates_routing_counters_and_skips_delayed_jobs",
}

HIDDEN_CONTRACT_TEST = r"""
use std::sync::{mpsc, Arc, Barrier};
use std::thread;
use std::time::Duration;

use jobgrid_coord::{AckOutcome, CoordinatorConfig, DispatchOutcome, JobCoordinator};
use jobgrid_lease::LeaseConfig;
use jobgrid_quota::{ShardedRateLimiter, TenantConfig, TokenBucket};
use jobgrid_types::{GridError, JobSpec, JobState, RetryPolicy};

fn build_coordinator(shards: usize, default_ttl: u64, max_ttl: u64) -> JobCoordinator {
    let cfg = CoordinatorConfig::new(shards, LeaseConfig::new(default_ttl, max_ttl).unwrap())
        .unwrap();
    JobCoordinator::new(cfg).unwrap()
}

#[test]
fn hidden_concurrent_opposing_steal_work_is_deadlock_free_and_preserves_invariants() {
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        let coord = Arc::new(build_coordinator(2, 10, 40));
        coord
            .register_tenant("t1", TenantConfig::new(100, 1, 200, 50).unwrap())
            .unwrap();

        for i in 0..40u8 {
            coord
                .submit(
                    JobSpec::new("t1", format!("job-{i}"))
                        .with_priority(i)
                        .with_preferred_shard((i as usize) % 2),
                )
                .unwrap();
        }

        // Same-shard and zero-count steals must be deadlock-free no-ops.
        let noop_same = coord.steal_work(0, 0, 10).unwrap();
        assert!(noop_same.moved_job_ids.is_empty());
        let noop_zero = coord.steal_work(0, 1, 0).unwrap();
        assert!(noop_zero.moved_job_ids.is_empty());
        assert!(matches!(
            coord.steal_work(0, 99, 1),
            Err(GridError::InvalidShard {
                shard_id: 99,
                shard_count: 2
            })
        ));

        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for tid in 0..4 {
            let c = Arc::clone(&coord);
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                let (from, to) = if tid % 2 == 0 { (0, 1) } else { (1, 0) };
                for _ in 0..150 {
                    let _ = c.steal_work(from, to, 3).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().expect("steal worker thread panicked");
        }

        let metrics = coord.metrics();
        let total_queued: usize = metrics.shards.iter().map(|s| s.queued_count).sum();
        assert_eq!(total_queued, 40);
        assert_eq!(metrics.total_jobs, 40);
        assert!(
            coord.audit_invariants().is_clean(),
            "audit violations: {:?}",
            coord.audit_invariants().violations
        );
        for id in 1..=40 {
            assert_eq!(coord.get_job(id).unwrap().state, JobState::Queued);
        }
        let _ = done_tx.send(());
    });

    done_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("steal_work deadlocked or panicked");
}

#[test]
fn hidden_fencing_token_validation_order_and_expiry_boundaries() {
    let coord = build_coordinator(1, 10, 25);
    coord
        .register_tenant("t1", TenantConfig::new(50, 1, 50, 5).unwrap())
        .unwrap();

    let spec = JobSpec::new("t1", "fenced")
        .with_preferred_shard(0)
        .with_retry_policy(RetryPolicy::new(4, 0, 10).unwrap());
    let job_id = coord.submit(spec).unwrap();

    // No active lease yet.
    assert_eq!(
        coord.ack_complete(job_id, "w1", 1),
        Err(GridError::NoActiveLease(job_id))
    );
    assert_eq!(
        coord.renew_lease(job_id, "w1", 1, 5),
        Err(GridError::NoActiveLease(job_id))
    );

    // Lease #1
    let l1 = match coord.claim_next(0, "w1").unwrap() {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    assert_eq!(l1.fencing_token, 1);
    assert_eq!(l1.expires_at, 10);

    // Zero TTL rejected.
    assert!(matches!(
        coord.renew_lease(job_id, "w1", 1, 0),
        Err(GridError::InvalidInput(_))
    ));

    // Wrong token checked before wrong worker.
    assert_eq!(
        coord.ack_complete(job_id, "w-wrong", 99),
        Err(GridError::StaleFencingToken {
            job_id,
            expected: 1,
            got: 99,
        })
    );
    // Correct token, wrong worker.
    assert_eq!(
        coord.ack_complete(job_id, "w-wrong", 1),
        Err(GridError::WorkerMismatch {
            job_id,
            expected: "w1".to_string(),
            got: "w-wrong".to_string(),
        })
    );

    // Renew with TTL clamping (requested 100 -> clamped to 25).
    coord.clock().set(5);
    let renewed = coord.renew_lease(job_id, "w1", 1, 100).unwrap();
    assert_eq!(renewed.expires_at, 30);

    // At expiry tick 30, both renew and nack must return LeaseExpired without mutating state.
    coord.clock().set(30);
    assert_eq!(
        coord.renew_lease(job_id, "w1", 1, 10),
        Err(GridError::LeaseExpired {
            job_id,
            expired_at: 30,
            now: 30,
        })
    );
    assert_eq!(
        coord.nack_retry(job_id, "w1", 1, "late"),
        Err(GridError::LeaseExpired {
            job_id,
            expired_at: 30,
            now: 30,
        })
    );

    // Reap -> reclaim -> token 2; nack -> reclaim -> token 3.
    assert_eq!(coord.reap_expired().unwrap().len(), 1);
    let l2 = match coord.claim_next(0, "w2").unwrap() {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed #2, got {other:?}"),
    };
    assert_eq!(l2.fencing_token, 2);
    assert_eq!(
        coord.renew_lease(job_id, "w1", 1, 5),
        Err(GridError::StaleFencingToken {
            job_id,
            expected: 2,
            got: 1,
        })
    );

    let out = coord.nack_retry(job_id, "w2", 2, "retry").unwrap();
    assert!(matches!(out, AckOutcome::Requeued { .. }));
    let l3 = match coord.claim_next(0, "w3").unwrap() {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed #3, got {other:?}"),
    };
    assert_eq!(l3.fencing_token, 3);
    coord.ack_complete(job_id, "w3", 3).unwrap();
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn hidden_token_bucket_fractional_carry_clamp_and_reverse_clock() {
    let mut bucket = TokenBucket::new(3, 10, 4, 100).unwrap();

    // Reverse clock tick must be a safe no-op.
    bucket.refill(50);
    assert_eq!(bucket.available_snapshot(), 4);
    assert_eq!(bucket.last_refill_tick(), 100);

    // Drain burst at tick 100.
    for _ in 0..4 {
        bucket.try_consume(1, 100).unwrap();
    }
    assert_eq!(bucket.available_snapshot(), 0);

    // Poll every 1 tick for 10 ticks -> exactly 3 tokens.
    for t in 101..=110 {
        let _ = bucket.available(t);
    }
    assert_eq!(bucket.available_snapshot(), 3);

    // Idle well past full burst capacity -> saturates at 4 and MUST clamp carry to 0.
    assert_eq!(bucket.available(200), 4);
    for _ in 0..4 {
        bucket.try_consume(1, 200).unwrap();
    }
    // After 3 ticks at 3/10, numerator = 9 -> 0 tokens, carry = 9, 1 tick until available.
    assert_eq!(bucket.available(203), 0);
    assert_eq!(bucket.ticks_until_available(1), 1);
    assert_eq!(bucket.available(204), 1);
}

#[test]
fn hidden_quota_in_flight_conservation_across_all_exit_paths() {
    // 1. In-flight cap check must happen BEFORE consuming rate-limit tokens.
    let limiter = ShardedRateLimiter::new();
    limiter
        .register_tenant("cap", TenantConfig::new(1, 100, 3, 1).unwrap(), 0)
        .unwrap();
    limiter.try_acquire("cap", 0).unwrap();
    assert_eq!(limiter.snapshot_tenant("cap", 0).unwrap().available_tokens, 2);
    assert_eq!(
        limiter.try_acquire("cap", 0),
        Err(GridError::InFlightLimitExceeded {
            tenant: "cap".to_string(),
            limit: 1,
        })
    );
    // Token count must NOT have been decremented by the rejected concurrency-capped attempt.
    assert_eq!(limiter.snapshot_tenant("cap", 0).unwrap().available_tokens, 2);

    // 2. Coordinator cancel (Queued vs Leased) + reap-to-DeadLetter quota conservation.
    let coord = build_coordinator(1, 5, 20);
    coord
        .register_tenant("t1", TenantConfig::new(50, 1, 50, 1).unwrap())
        .unwrap();

    // Cancel while Queued: must NOT decrement in_flight or fail.
    let q_id = coord
        .submit(JobSpec::new("t1", "queued-cancel").with_preferred_shard(0))
        .unwrap();
    let cancelled_q = coord.cancel_job(q_id).unwrap();
    assert_eq!(cancelled_q.state, JobState::Cancelled);
    assert!(coord.audit_invariants().is_clean());

    // Cancel while Leased: must revoke lease and release in_flight.
    let l_id = coord
        .submit(JobSpec::new("t1", "leased-cancel").with_preferred_shard(0))
        .unwrap();
    let lease = match coord.claim_next(0, "w1").unwrap() {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed, got {other:?}"),
    };
    let cancelled_l = coord.cancel_job(l_id).unwrap();
    assert_eq!(cancelled_l.state, JobState::Cancelled);
    assert_eq!(
        coord.ack_complete(l_id, "w1", lease.fencing_token),
        Err(GridError::NoActiveLease(l_id))
    );
    assert!(coord.audit_invariants().is_clean());

    // Reap directly into DeadLetter (max_attempts = 1) must also release in_flight.
    let dlq_id = coord
        .submit(
            JobSpec::new("t1", "reap-dlq")
                .with_preferred_shard(0)
                .with_retry_policy(RetryPolicy::new(1, 5, 10).unwrap()),
        )
        .unwrap();
    let _ = coord.claim_next(0, "w2").unwrap();
    coord.clock().advance(5);
    let reaped = coord.reap_expired().unwrap();
    assert_eq!(reaped.len(), 1);
    assert_eq!(reaped[0].id, dlq_id);
    assert_eq!(reaped[0].state, JobState::DeadLetter);
    assert!(coord.audit_invariants().is_clean());

    // Tenant with max_in_flight=1 can immediately claim a fresh job.
    let next_id = coord
        .submit(JobSpec::new("t1", "after-dlq").with_preferred_shard(0))
        .unwrap();
    assert!(matches!(
        coord.claim_next(0, "w3").unwrap(),
        DispatchOutcome::Claimed(l) if l.job_id == next_id
    ));
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn hidden_stolen_job_priority_order_and_full_lifecycle() {
    let coord = build_coordinator(3, 10, 30);
    coord
        .register_tenant("t1", TenantConfig::new(50, 1, 50, 10).unwrap())
        .unwrap();

    let j_low = coord
        .submit(JobSpec::new("t1", "low").with_priority(10).with_preferred_shard(0))
        .unwrap();
    let j_high1 = coord
        .submit(JobSpec::new("t1", "h1").with_priority(90).with_preferred_shard(0))
        .unwrap();
    coord.clock().advance(1);
    let j_high2 = coord
        .submit(JobSpec::new("t1", "h2").with_priority(90).with_preferred_shard(0))
        .unwrap();

    let rep = coord.steal_work(0, 2, 2).unwrap();
    assert_eq!(rep.moved_job_ids, vec![j_high1, j_high2]);
    assert_eq!(coord.get_job(j_high1).unwrap().shard_id, 2);
    assert_eq!(coord.get_job(j_high2).unwrap().shard_id, 2);
    assert_eq!(coord.get_job(j_low).unwrap().shard_id, 0);
    assert!(coord.audit_invariants().is_clean());

    // Cancel one stolen job, complete the other on shard 2.
    coord.cancel_job(j_high2).unwrap();
    let lease = match coord.claim_next(2, "w2").unwrap() {
        DispatchOutcome::Claimed(l) => l,
        other => panic!("expected Claimed on shard 2, got {other:?}"),
    };
    assert_eq!(lease.job_id, j_high1);
    coord.renew_lease(j_high1, "w2", lease.fencing_token, 15).unwrap();
    coord.ack_complete(j_high1, "w2", lease.fencing_token).unwrap();
    assert!(coord.audit_invariants().is_clean());
}

#[test]
fn hidden_multithreaded_mixed_workload_preserves_all_invariants() {
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        let coord = Arc::new(build_coordinator(3, 8, 30));
        for tenant in ["ta", "tb", "tc"] {
            coord
                .register_tenant(tenant, TenantConfig::new(50, 1, 100, 6).unwrap())
                .unwrap();
        }

        for i in 0..60u64 {
            let tenant = match i % 3 {
                0 => "ta",
                1 => "tb",
                _ => "tc",
            };
            coord
                .submit(
                    JobSpec::new(tenant, format!("work-{i}"))
                        .with_priority((i % 200) as u8)
                        .with_preferred_shard((i as usize) % 3)
                        .with_retry_policy(RetryPolicy::new(3, 1, 5).unwrap()),
                )
                .unwrap();
        }

        let barrier = Arc::new(Barrier::new(5));
        let mut handles = Vec::new();

        // 3 worker threads processing jobs across shards.
        for w in 0..3usize {
            let c = Arc::clone(&coord);
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                let worker_name = format!("worker-{w}");
                for step in 0..50usize {
                    let shard = (w + step) % 3;
                    if let Ok(DispatchOutcome::Claimed(lease)) = c.claim_next(shard, &worker_name) {
                        if step % 5 == 0 {
                            let _ = c.nack_retry(
                                lease.job_id,
                                &worker_name,
                                lease.fencing_token,
                                "transient",
                            );
                        } else if step % 7 == 0 {
                            // Intentionally leave lease to expire for reaper.
                        } else {
                            let _ = c.ack_complete(lease.job_id, &worker_name, lease.fencing_token);
                        }
                    }
                }
            }));
        }

        // 2 stealer + reaper + clock threads.
        for s in 0..2usize {
            let c = Arc::clone(&coord);
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                for step in 0..40usize {
                    let from = (s + step) % 3;
                    let to = (from + 1) % 3;
                    let _ = c.steal_work(from, to, 2).unwrap();
                    if step % 4 == 0 {
                        c.clock().advance(3);
                        let _ = c.reap_expired().unwrap();
                    }
                }
            }));
        }

        for h in handles {
            h.join().expect("mixed workload thread panicked");
        }

        coord.clock().advance(50);
        let _ = coord.reap_expired().unwrap();
        let audit = coord.audit_invariants();
        assert!(
            audit.is_clean(),
            "invariant violations after multithreaded mixed workload: {:?}",
            audit.violations
        );
        let _ = done_tx.send(());
    });

    done_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("mixed workload deadlocked or panicked");
}
"""


def _parse_cargo_test_results(stdout: str) -> tuple[set[str], int, int, int, bool]:
    """Return (passed_names, passed_count, failed_count, ignored_count, saw_summary)."""
    passed_names: set[str] = set()
    passed = 0
    failed = 0
    ignored = 0
    saw_summary = False
    for line in stdout.splitlines():
        m = re.match(r"^test\s+([^\s]+)\s+\.\.\.\s+(ok|FAILED|ignored)", line.strip())
        if m:
            name, status = m.group(1), m.group(2)
            short_name = name.split("::")[-1]
            if status == "ok":
                passed_names.add(short_name)
                passed += 1
            elif status == "FAILED":
                failed += 1
            elif status == "ignored":
                ignored += 1
        elif line.strip().startswith("test result:"):
            saw_summary = True
    return passed_names, passed, failed, ignored, saw_summary


def _run_clippy(sandbox: Path, env: dict[str, str]) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        [
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--offline",
            "--",
            "-D",
            "warnings",
        ],
        cwd=sandbox,
        env=env,
        capture_output=True,
        text=True,
        timeout=90,
    )
    if proc.returncode == 0:
        return True, 0, []
    combined = proc.stderr + "\n" + proc.stdout
    warn_lines = [
        line.strip()
        for line in combined.splitlines()
        if line.lstrip().startswith(("warning:", "error:", "error["))
    ]
    count = max(1, len(warn_lines))
    return False, count, warn_lines[:5] or [combined.strip()[:300]]


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho11_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", "target", ".agents", "__pycache__"),
        )
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(sandbox / "target")

        # 1. Run visible workspace tests
        vis_passed = 0
        vis_total = 0
        vis_ok = False
        compiler_ok = False
        new_tests_added = 0
        try:
            vis_proc = subprocess.run(
                ["cargo", "test", "--workspace", "--offline", "--no-fail-fast"],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=90,
            )
            passed_names, p_cnt, f_cnt, ign_cnt, saw_summary = _parse_cargo_test_results(
                vis_proc.stdout
            )
            compiler_ok = saw_summary
            vis_passed = p_cnt
            vis_total = p_cnt + f_cnt + ign_cnt
            missing_baseline = sorted(BASELINE_TEST_NAMES - passed_names)
            vis_ok = (
                vis_proc.returncode == 0
                and saw_summary
                and ign_cnt == 0
                and len(missing_baseline) == 0
                and vis_passed >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                if missing_baseline:
                    errors.append(
                        f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}"
                    )
                if ign_cnt > 0:
                    errors.append(f"Ignored tests are not allowed (found {ign_cnt})")
                if not saw_summary or vis_proc.returncode != 0:
                    snippet = (vis_proc.stderr or vis_proc.stdout).strip()[:300]
                    errors.append(f"Visible cargo test failed: {snippet}")
            new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
            if new_tests_added < MIN_NEW_TESTS:
                errors.append(
                    f"Expected >= {MIN_NEW_TESTS} newly added passing tests, found {new_tests_added}"
                )
        except subprocess.TimeoutExpired:
            errors.append("Visible cargo test timed out (possible deadlock)")

        # 2. Run independent hidden contract & concurrency tests inside isolated sandbox
        hidden_path = (
            sandbox / "crates" / "jobgrid-coord" / "tests" / "_oracle_hidden_contract.rs"
        )
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
            hid_proc = subprocess.run(
                [
                    "cargo",
                    "test",
                    "--offline",
                    "-p",
                    "jobgrid-coord",
                    "--test",
                    "_oracle_hidden_contract",
                    "--no-fail-fast",
                ],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=45,
            )
            _, hp, hf, hi, h_summary = _parse_cargo_test_results(hid_proc.stdout)
            hid_passed = hp
            hid_total = max(HIDDEN_TESTS_EXPECTED, hp + hf + hi)
            hid_ok = (
                hid_proc.returncode == 0
                and h_summary
                and hi == 0
                and hid_passed >= HIDDEN_TESTS_EXPECTED
            )
            if h_summary:
                compiler_ok = True
            if not hid_ok:
                snippet = (hid_proc.stdout or hid_proc.stderr).strip()[-300:]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        except subprocess.TimeoutExpired:
            errors.append("Hidden concurrency tests timed out (deadlock detected)")
        finally:
            hidden_path.unlink(missing_ok=True)

        # 3. Zero-warning clippy gate on agent workspace (without hidden test file)
        lint_ok, lint_warnings, lint_errs = _run_clippy(sandbox, env)
        if not lint_ok:
            errors.extend(lint_errs or [f"clippy reported {lint_warnings} warning(s)"])

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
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
