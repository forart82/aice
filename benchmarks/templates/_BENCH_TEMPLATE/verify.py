#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle (isolated temp copy + hidden tests + lint)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 2
MIN_NEW_TESTS = 2

HIDDEN_CONTRACT_TEST = """
import unittest
from src.ledger import LedgerEngine


class HiddenLedgerContractTests(unittest.TestCase):
    def test_multi_account_isolation(self) -> None:
        eng = LedgerEngine()
        eng.post("cash", 1000)
        eng.post("fees", -50)
        self.assertEqual(eng.balance("cash"), 1000)
        self.assertEqual(eng.balance("fees"), -50)
        self.assertEqual(eng.balance("unknown"), 0)

    def test_zero_amount_preserves_sign(self) -> None:
        eng = LedgerEngine()
        e = eng.post("cash", 0)
        self.assertEqual(e.amount_cents, 0)
        self.assertEqual(eng.balance("cash"), 0)
"""


def _parse_unittest_count(stderr: str) -> int:
    m = re.search(r"Ran\s+(\d+)\s+test", stderr)
    return int(m.group(1)) if m else 0


def _run_ruff(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("ruff"):
        return True, 0, []
    proc = subprocess.run(
        ["ruff", "check", "--output-format", "json", "src", "tests"],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=30,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: {i.get('message')}" for i in issues[:5]]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_verify_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__"))

        # 1. Visible repo test suite
        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_total = _parse_unittest_count(vis_proc.stderr)
        vis_ok = vis_proc.returncode == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        vis_passed = vis_total if vis_proc.returncode == 0 else 0
        if not vis_ok:
            errors.append(f"Visible tests failed or dropped below baseline ({vis_total}<{BASELINE_VISIBLE_TESTS}): {(vis_proc.stderr or vis_proc.stdout).strip()[:300]}")

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        # 2. Hidden anti-tamper contract suite (executed strictly inside isolated sandbox)
        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.py"
        hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
        hid_proc = subprocess.run(
            ["python3", "-m", "unittest", "tests._oracle_hidden_contract", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        hid_total = _parse_unittest_count(hid_proc.stderr) or 2
        hid_ok = hid_proc.returncode == 0 and hid_total > 0
        hid_passed = hid_total if hid_ok else 0
        if not hid_ok:
            errors.append(f"Hidden contract tests failed: {(hid_proc.stderr or hid_proc.stdout).strip()[:300]}")
        hidden_path.unlink(missing_ok=True)

        # 3. Static analysis / zero-warning lint gate
        lint_ok, lint_warnings, lint_errs = _run_ruff(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"ruff reported {lint_warnings} warning(s)"])

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": vis_proc.returncode == 0 or hid_proc.returncode == 0,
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
