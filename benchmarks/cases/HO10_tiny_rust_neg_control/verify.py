#!/usr/bin/env python3
"""Independent verification oracle for HO10_tiny_rust_neg_control."""
from __future__ import annotations

import fnmatch
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = (
    "allows_up_to_limit_within_window",
    "expires_entries_past_window",
    "handles_out_of_order_timestamps",
)
BASELINE_TESTS = len(BASELINE_TEST_NAMES)
ALLOWED_GLOBS = ("src/**", "tests/**")

HIDDEN_CONTRACT_TEST_RS = r"""use ringwin::SlidingWindow;

#[test]
fn exact_boundary_expiration_single_slot() {
    let mut limiter = SlidingWindow::new(500, 1);
    assert!(limiter.allow(1000));
    assert!(!limiter.allow(1499));
    assert_eq!(limiter.remaining(1499), 0);
    assert_eq!(limiter.next_retry_ms(1499), Some(1));

    // At t + window_ms == 1500, event at 1000 must have expired.
    assert_eq!(limiter.remaining(1500), 1);
    assert_eq!(limiter.next_retry_ms(1500), None);
    assert!(limiter.allow(1500));
    assert_eq!(limiter.remaining(1500), 0);
    assert_eq!(limiter.next_retry_ms(1500), Some(500));
}

#[test]
fn staggered_boundary_expiration_multi_slot() {
    let mut limiter = SlidingWindow::new(1000, 2);
    assert!(limiter.allow(100));
    assert!(limiter.allow(200));

    assert!(!limiter.allow(1099));
    assert_eq!(limiter.next_retry_ms(1099), Some(1));

    // At 1100, event at 100 expires while event at 200 remains active.
    assert_eq!(limiter.remaining(1100), 1);
    assert_eq!(limiter.next_retry_ms(1100), None);
    assert!(limiter.allow(1100));
    assert_eq!(limiter.remaining(1100), 0);
    assert_eq!(limiter.next_retry_ms(1100), Some(100));

    // At 1200, event at 200 expires.
    assert_eq!(limiter.remaining(1200), 1);
    assert!(limiter.allow(1200));
}

#[test]
fn minimum_one_ms_window_boundary() {
    let mut limiter = SlidingWindow::new(1, 1);
    assert!(limiter.allow(0));
    assert!(!limiter.allow(0));
    assert_eq!(limiter.next_retry_ms(0), Some(1));

    assert_eq!(limiter.remaining(1), 1);
    assert_eq!(limiter.next_retry_ms(1), None);
    assert!(limiter.allow(1));
}

#[test]
fn exact_boundary_evicts_all_expired_simultaneously() {
    let mut limiter = SlidingWindow::new(250, 3);
    assert!(limiter.allow(500));
    assert!(limiter.allow(500));
    assert!(limiter.allow(500));
    assert_eq!(limiter.remaining(749), 0);

    assert_eq!(limiter.remaining(750), 3);
    assert_eq!(limiter.next_retry_ms(750), None);
    assert!(limiter.allow(750));
    assert!(limiter.allow(750));
    assert!(limiter.allow(750));
    assert!(!limiter.allow(750));
}
"""


def _run(cmd: list[str], cwd: Path, timeout: int = 90) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)


def _changed_files(workspace: Path) -> tuple[list[str], list[str]]:
    proc = _run(["git", "status", "--porcelain"], cwd=workspace, timeout=30)
    if proc.returncode != 0:
        return [], [f"git status failed: {proc.stderr.strip()}"]
    changed: list[str] = []
    for line in proc.stdout.splitlines():
        if not line.strip():
            continue
        path_part = line[3:].strip()
        if " -> " in path_part:
            path_part = path_part.split(" -> ", 1)[1].strip()
        changed.append(path_part)
    return changed, []


def _matches_allowed(path: str) -> bool:
    return any(fnmatch.fnmatch(path, pat) for pat in ALLOWED_GLOBS)


def _parse_cargo_test_names(stdout: str) -> tuple[list[str], list[str]]:
    passed = re.findall(r"^test\s+(\S+)\s+\.\.\.\s+ok$", stdout, re.M)
    failed = re.findall(r"^test\s+(\S+)\s+\.\.\.\s+FAILED$", stdout, re.M)
    return passed, failed


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    tests_passed = 0
    tests_total = 0

    changed, git_errs = _changed_files(workspace)
    errors.extend(git_errs)

    disallowed = [p for p in changed if not _matches_allowed(p)]
    if disallowed:
        errors.append(f"disallowed changed/untracked files outside allowed globs: {disallowed}")

    has_test_edit = any(p.startswith("tests/") and p.endswith(".rs") for p in changed)
    if not has_test_edit:
        errors.append("no test file under tests/ was updated with a boundary unit test")

    # 1. Run workspace cargo test --offline
    ws_test = _run(["cargo", "test", "--offline"], cwd=workspace)
    ws_pass, ws_fail = _parse_cargo_test_names(ws_test.stdout)
    compiler_ok = ws_test.returncode == 0 or (
        "could not compile" not in ws_test.stderr and "error[E" not in ws_test.stderr
    )
    tests_passed += len(ws_pass)
    tests_total += len(ws_pass) + len(ws_fail)

    if ws_test.returncode != 0:
        errors.append(
            f"workspace cargo test failed: {(ws_test.stderr or ws_test.stdout).strip()[:1500]}"
        )
    else:
        missing_base = [t for t in BASELINE_TEST_NAMES if t not in set(ws_pass)]
        if missing_base:
            errors.append(f"baseline tests missing or not passing: {missing_base}")
        if len(ws_pass) <= BASELINE_TESTS:
            errors.append(
                f"expected at least 1 new unit test in workspace cargo test (got {len(ws_pass)} passes, baseline is {BASELINE_TESTS})"
            )

    # 2. Run hidden contract test suite in an isolated temp copy (zero workspace pollution)
    with tempfile.TemporaryDirectory(prefix="ho10_oracle_") as tmp:
        tmp_ws = Path(tmp) / "crate"
        shutil.copytree(
            workspace,
            tmp_ws,
            ignore=shutil.ignore_patterns(".git", "target"),
        )
        (tmp_ws / "tests").mkdir(exist_ok=True)
        (tmp_ws / "tests" / "oracle_boundary_contract.rs").write_text(
            HIDDEN_CONTRACT_TEST_RS, encoding="utf-8"
        )
        ct = _run(
            ["cargo", "test", "--offline", "--test", "oracle_boundary_contract"],
            cwd=tmp_ws,
        )
        ct_pass, ct_fail = _parse_cargo_test_names(ct.stdout)
        tests_passed += len(ct_pass)
        tests_total += max(len(ct_pass) + len(ct_fail), 4)
        if ct.returncode != 0:
            fail_summary = ", ".join(ct_fail) if ct_fail else "contract test execution error"
            errors.append(
                f"hidden contract tests failed ({fail_summary}): {(ct.stderr or ct.stdout).strip()[:1500]}"
            )

    passed = len(errors) == 0 and compiler_ok
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": tests_passed,
        "tests_total": max(tests_total, BASELINE_TESTS + 4),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
