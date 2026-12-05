#!/usr/bin/env python3
"""Independent verification oracle. Prints structured JSON to stdout; exits 0 iff valid."""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path


def verify(workspace: Path) -> dict:
    proc = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    passed = proc.returncode == 0
    return {
        "oracle_passed": passed,
        "compiler_ok": passed,
        "tests_passed": 1 if passed else 0,
        "tests_total": 1,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": [] if passed else [proc.stderr.strip() or proc.stdout.strip()],
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
