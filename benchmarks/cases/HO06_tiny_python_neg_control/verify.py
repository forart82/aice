#!/usr/bin/env python3
"""Independent verification oracle for HO06_tiny_python_neg_control."""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

HIDDEN_ORACLE = """
import sys
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(sys.argv[1])))
from src.pricing import MAX_DISCOUNT_RATE, calculate_discount_rate, calculate_order_total

assert MAX_DISCOUNT_RATE == Decimal("0.30")
assert calculate_discount_rate(0) == Decimal("0")
assert calculate_discount_rate(9) == Decimal("0")
assert calculate_discount_rate(10) == Decimal("0.05")
assert calculate_discount_rate(49) == Decimal("0.05")
assert calculate_discount_rate(50) == Decimal("0.12")
assert calculate_discount_rate(99) == Decimal("0.12")
assert calculate_discount_rate(100) == Decimal("0.20")
assert calculate_discount_rate(250) == Decimal("0.20")

assert calculate_discount_rate(10, Decimal("0.10")) == Decimal("0.15")
assert calculate_discount_rate(50, Decimal("0.18")) == Decimal("0.30")
assert calculate_discount_rate(50, Decimal("0.25")) == Decimal("0.30")
assert calculate_discount_rate(100, Decimal("0.15")) == Decimal("0.30")
assert calculate_discount_rate(0, Decimal("0.50")) == Decimal("0.30")

assert calculate_order_total(0, Decimal("19.99")) == Decimal("0.00")
assert calculate_order_total(10, Decimal("3.33")) == Decimal("31.64")
assert calculate_order_total(100, Decimal("1.99"), Decimal("0.20")) == Decimal("139.30")

for bad_call in [
    lambda: calculate_discount_rate(-1),
    lambda: calculate_discount_rate(5, Decimal("-0.01")),
    lambda: calculate_order_total(5, Decimal("-0.01")),
]:
    try:
        bad_call()
    except ValueError:
        pass
    else:
        raise AssertionError("Expected ValueError for negative input")
"""


def verify(workspace: Path) -> dict:
    errors: list[str] = []

    proc = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    combined = (proc.stdout + "\n" + proc.stderr).strip()
    m = re.search(r"Ran (\d+) tests? in", combined)
    suite_total = int(m.group(1)) if m else 0
    suite_ok = proc.returncode == 0 and suite_total >= 5
    if proc.returncode != 0:
        errors.append(f"unittest failed:\n{combined[-600:]}")
    elif suite_total < 5:
        errors.append(f"unittest ran too few tests ({suite_total} < 5)")

    oracle_proc = subprocess.run(
        ["python3", "-c", HIDDEN_ORACLE, str(workspace)],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=30,
    )
    oracle_ok = oracle_proc.returncode == 0
    if not oracle_ok:
        errors.append(
            f"Hidden oracle failed: {(oracle_proc.stderr or oracle_proc.stdout).strip()[-400:]}"
        )

    passed = suite_ok and oracle_ok
    return {
        "oracle_passed": passed,
        "compiler_ok": passed,
        "tests_passed": (suite_total if suite_ok else 0) + (1 if oracle_ok else 0),
        "tests_total": suite_total + 1,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
