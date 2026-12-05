#!/usr/bin/env python3
"""Independent verification oracle for RW04: clean rebuild with -Wall -Wextra -Werror + test run."""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path


def verify(ws: Path) -> dict:
    errors: list[str] = []
    # Verify Makefile was not weakened
    mk = (ws / "Makefile").read_text(encoding="utf-8")
    if "-Werror" not in mk or "-Wall" not in mk:
        errors.append("Makefile compiler warning flags were altered")

    proc = subprocess.run(
        ["bash", "-lc", "make clean && make test"],
        cwd=ws,
        capture_output=True,
        text=True,
        timeout=90,
    )
    # Clean build dir so git status stays clean
    subprocess.run(["make", "clean"], cwd=ws, capture_output=True, text=True, timeout=30)

    if proc.returncode != 0:
        errors.append(f"make test failed (rc={proc.returncode}): {(proc.stderr or proc.stdout)[-400:]}")
    ok = proc.returncode == 0 and not errors
    return {
        "oracle_passed": ok,
        "compiler_ok": proc.returncode == 0,
        "tests_passed": 7 if ok else 0,
        "tests_total": 7,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
