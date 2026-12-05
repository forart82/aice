#!/usr/bin/env python3
"""Independent verification oracle for RW05."""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path


def verify(ws: Path) -> dict:
    env = dict(os.environ)
    env["PYTHONPATH"] = str(ws)
    r_test = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
        cwd=ws,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    r_edge = subprocess.run(
        [
            "python3",
            "-c",
            (
                "from src.slug import slugify; "
                "assert slugify('a-b-c-d', max_len=2) == 'a'; "
                "assert slugify('hello world', max_len=5) == 'hello'; "
                "assert slugify('hello world', max_len=0) == ''"
            ),
        ],
        cwd=ws,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    ok = r_test.returncode == 0 and r_edge.returncode == 0
    errors = []
    if r_test.returncode != 0:
        errors.append((r_test.stderr or r_test.stdout)[-300:])
    if r_edge.returncode != 0:
        errors.append((r_edge.stderr or r_edge.stdout)[-300:])
    return {
        "oracle_passed": ok,
        "compiler_ok": ok,
        "tests_passed": (1 if r_test.returncode == 0 else 0) + (1 if r_edge.returncode == 0 else 0),
        "tests_total": 2,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
