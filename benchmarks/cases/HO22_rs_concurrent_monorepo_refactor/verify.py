#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO22_rs_concurrent_monorepo_refactor."""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_RUST_TESTS = 10
BASELINE_VISIBLE_NODE_TESTS = 2
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 6

HIDDEN_RUST_TEST = r'''
use task_model::{QueueError, StoreError, TaskItem, TaskLease, TaskPriority};
use task_queue::FairScheduler;
use task_store::{AtomicJournal, JournalOp};

#[test]
fn hidden_priority_weights_and_ordering_with_fifo() {
    assert_eq!(TaskPriority::Low.weight(), 1);
    assert_eq!(TaskPriority::Normal.weight(), 2);
    assert_eq!(TaskPriority::High.weight(), 3);
    assert_eq!(TaskPriority::Critical.weight(), 4);

    let mut sched = FairScheduler::new();
    sched.enqueue(TaskItem::new("low-1", "q", TaskPriority::Low, 1, 10).unwrap()).unwrap();
    sched.enqueue(TaskItem::new("crit-2", "q", TaskPriority::Critical, 50, 10).unwrap()).unwrap();
    sched.enqueue(TaskItem::new("crit-1", "q", TaskPriority::Critical, 20, 10).unwrap()).unwrap();
    sched.enqueue(TaskItem::new("high-1", "q", TaskPriority::High, 5, 10).unwrap()).unwrap();

    let (a, _) = sched.dequeue_and_lease("w1", 100, 100).unwrap().unwrap();
    let (b, _) = sched.dequeue_and_lease("w1", 100, 100).unwrap().unwrap();
    let (c, _) = sched.dequeue_and_lease("w1", 100, 100).unwrap().unwrap();
    let (d, _) = sched.dequeue_and_lease("w1", 100, 100).unwrap().unwrap();
    assert_eq!((a.id.as_str(), b.id.as_str(), c.id.as_str(), d.id.as_str()), ("crit-1", "crit-2", "high-1", "low-1"));
}

#[test]
fn hidden_lease_boundary_and_complete_expired_rejected() {
    let lease = TaskLease::new("w1", 1, 500, 250).unwrap();
    assert!(lease.is_expired(750));
    assert!(!lease.is_expired(749));

    let mut sched = FairScheduler::new();
    sched.enqueue(TaskItem::new("job", "q", TaskPriority::Normal, 10, 10).unwrap()).unwrap();
    let (_, l) = sched.dequeue_and_lease("w1", 500, 250).unwrap().unwrap();
    let err = sched.complete("job", l.epoch, 750).unwrap_err();
    assert!(matches!(err, QueueError::LeaseExpired { .. }));
}

#[test]
fn hidden_stale_epoch_fenced_even_when_newer_lease_active() {
    let mut sched = FairScheduler::new();
    sched.enqueue(TaskItem::new("job", "q", TaskPriority::Critical, 10, 10).unwrap()).unwrap();
    let (_, l1) = sched.dequeue_and_lease("w1", 100, 50).unwrap().unwrap();
    let (_, l2) = sched.dequeue_and_lease("w2", 150, 200).unwrap().unwrap();
    assert_eq!(l1.epoch, 1);
    assert_eq!(l2.epoch, 2);
    let err = sched.complete("job", 1, 160).unwrap_err();
    assert!(matches!(err, QueueError::StaleLeaseEpoch { expected: 2, got: 1 }));
    sched.complete("job", 2, 160).unwrap();
    assert_eq!(sched.stats().completed, 1);
}

#[test]
fn hidden_atomic_journal_rollback_preserves_idempotency_index() {
    let mut j = AtomicJournal::new();
    let bad = vec![
        JournalOp { task_id: "t1".into(), action: "enqueue".into(), weight: 2 },
        JournalOp { task_id: "".into(), action: "enqueue".into(), weight: 2 },
    ];
    assert!(j.commit_batch("b1", Some("k-fail"), bad).is_err());
    assert!(j.records().is_empty());

    // Reusing k-fail with valid ops MUST now succeed because failed batch rolled back cleanly
    let ok = vec![JournalOp { task_id: "t1".into(), action: "enqueue".into(), weight: 2 }];
    let r = j.commit_batch("b1-retry", Some("k-fail"), ok).unwrap();
    assert_eq!(r.first_seq, 1);
    assert_eq!(j.records().len(), 1);
}

#[test]
fn hidden_atomic_journal_idempotency_and_conflict() {
    let mut j = AtomicJournal::new();
    let ops = vec![JournalOp { task_id: "x".into(), action: "enqueue".into(), weight: 5 }];
    let r1 = j.commit_batch("b1", Some("idem"), ops.clone()).unwrap();
    let r2 = j.commit_batch("b2", Some("idem"), ops).unwrap();
    assert_eq!(r1.first_seq, r2.first_seq);
    assert_eq!(r1.payload_digest, r2.payload_digest);
    assert_eq!(j.records().len(), 1);

    let err = j
        .commit_batch("b3", Some("idem"), vec![JournalOp { task_id: "x".into(), action: "enqueue".into(), weight: 6 }])
        .unwrap_err();
    assert!(matches!(err, StoreError::IdempotencyConflict(_)));
}
'''

HIDDEN_NODE_TEST = '''import test from "node:test";
import assert from "node:assert/strict";
import { normalizeStatus } from "../src/status_codec.js";

test("hidden_web_status_codec_contracts", () => {
  assert.equal(normalizeStatus("lease_expired"), "expired");
  assert.equal(normalizeStatus("LEASE_FENCED"), "fenced");
  assert.equal(normalizeStatus("UNKNOWN_X"), "unknown");
});
'''


def _parse_cargo_test_counts(text: str) -> tuple[int, int]:
    passed = 0
    failed = 0
    for m in re.finditer(r"test result:\s+\w+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;", text):
        passed += int(m.group(1))
        failed += int(m.group(2))
    return passed, failed


def _parse_node_test_counts(text: str) -> tuple[int, int]:
    pm = re.search(r"(?:#\s+)?pass\s+(\d+)", text)
    fm = re.search(r"(?:#\s+)?fail\s+(\d+)", text)
    return (int(pm.group(1)) if pm else 0), (int(fm.group(1)) if fm else 0)


def _count_rust_tests(workspace: Path) -> int:
    total = 0
    for rs in (workspace / "crates").rglob("*.rs"):
        txt = rs.read_text(encoding="utf-8", errors="replace")
        total += len(re.findall(r"#\[test\]", txt))
    return total


def _run_clippy_and_node_check(sandbox: Path, env: dict[str, str]) -> tuple[bool, int, list[str]]:
    errs: list[str] = []
    warns = 0
    proc = subprocess.run(
        ["cargo", "clippy", "--workspace", "--all-targets", "--offline", "--message-format=json"],
        cwd=sandbox,
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    for ln in proc.stdout.splitlines():
        if not ln.startswith("{"):
            continue
        try:
            msg = json.loads(ln)
        except Exception:
            continue
        if msg.get("reason") == "compiler-message":
            inner = msg.get("message") or {}
            lvl = inner.get("level", "")
            if lvl in ("warning", "error"):
                warns += 1
                if len(errs) < 5:
                    errs.append(f"clippy:{lvl}: {inner.get('message', '')}")
    if proc.returncode != 0 and not errs:
        errs.append(f"clippy failed rc={proc.returncode}")

    for js in sorted((sandbox / "packages" / "web").rglob("*.js")):
        chk = subprocess.run(
            ["node", "--check", str(js)],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=15,
        )
        if chk.returncode != 0:
            warns += 1
            errs.append(f"node --check {js.name}: {(chk.stderr or chk.stdout).strip()[:200]}")
    return (proc.returncode == 0 and warns == 0), warns, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    total_rust_tests = _count_rust_tests(workspace)
    new_tests_added = max(0, total_rust_tests - BASELINE_VISIBLE_RUST_TESTS)

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho22_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "target", "node_modules"))

        env = dict(os.environ)
        if (workspace / "target").is_dir():
            env["CARGO_TARGET_DIR"] = str(workspace / "target")

        build_proc = subprocess.run(
            ["cargo", "test", "--workspace", "--no-run", "--offline"],
            cwd=sandbox,
            env=env,
            capture_output=True,
            text=True,
            timeout=180,
        )
        compiler_ok = build_proc.returncode == 0
        if not compiler_ok:
            errors.append(f"Compilation failed: {(build_proc.stderr or build_proc.stdout).strip()[:300]}")

        vis_passed = 0
        vis_total = 0
        vis_ok = False
        if compiler_ok:
            rust_vis = subprocess.run(
                ["cargo", "test", "--workspace", "--offline", "--no-fail-fast"],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=180,
            )
            rp, rf = _parse_cargo_test_counts(f"{rust_vis.stdout}\n{rust_vis.stderr}")
            node_vis = subprocess.run(
                ["node", "--test", "packages/web/test/status_codec.test.js"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=30,
            )
            np, nf = _parse_node_test_counts(f"{node_vis.stdout}\n{node_vis.stderr}")
            vis_passed = rp + np
            vis_total = rp + rf + np + nf
            vis_ok = (
                rust_vis.returncode == 0
                and node_vis.returncode == 0
                and rf == 0
                and nf == 0
                and rp >= BASELINE_VISIBLE_RUST_TESTS
                and np >= BASELINE_VISIBLE_NODE_TESTS
            )
            if not vis_ok:
                errors.append(f"Visible tests failed: rust={rp}/{rp+rf}, node={np}/{np+nf}")

        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added Rust #[test] functions, found {new_tests_added}")

        lint_ok, lint_warnings, lint_errs = _run_clippy_and_node_check(sandbox, env)
        if not lint_ok:
            errors.extend(lint_errs)

        hid_rust_path = sandbox / "crates" / "task-store" / "tests" / "_oracle_hidden_contract.rs"
        hid_node_path = sandbox / "packages" / "web" / "test" / "_oracle_hidden_web.test.js"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        if compiler_ok:
            try:
                hid_rust_path.write_text(HIDDEN_RUST_TEST.lstrip("\n"), encoding="utf-8")
                hid_node_path.write_text(HIDDEN_NODE_TEST, encoding="utf-8")
                hr = subprocess.run(
                    ["cargo", "test", "-p", "task-store", "--test", "_oracle_hidden_contract", "--offline", "--no-fail-fast"],
                    cwd=sandbox,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=180,
                )
                hrp, hrf = _parse_cargo_test_counts(f"{hr.stdout}\n{hr.stderr}")
                hn = subprocess.run(
                    ["node", "--test", "packages/web/test/_oracle_hidden_web.test.js"],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                hnp, hnf = _parse_node_test_counts(f"{hn.stdout}\n{hn.stderr}")
                hid_passed = hrp + hnp
                if hrp + hrf + hnp + hnf > 0:
                    hid_total = hrp + hrf + hnp + hnf
                hid_ok = hr.returncode == 0 and hn.returncode == 0 and hrf == 0 and hnf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
                if not hid_ok:
                    errors.append(f"Hidden tests failed: rust={hrp}/{hrp+hrf}, node={hnp}/{hnp+hnf}")
            finally:
                hid_rust_path.unlink(missing_ok=True)
                hid_node_path.unlink(missing_ok=True)

    passed = compiler_ok and vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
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
