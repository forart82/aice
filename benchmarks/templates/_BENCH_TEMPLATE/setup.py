#!/usr/bin/env python3
"""Materialize a clean, self-contained real-world git repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    # Write real-world project files, build manifests, and tests here.
    (workspace / "src").mkdir(parents=True, exist_ok=True)
    (workspace / "tests").mkdir(parents=True, exist_ok=True)
    (workspace / "src" / "app.py").write_text(
        "def add(a: int, b: int) -> int:\n    return a - b  # intentional bug\n",
        encoding="utf-8",
    )
    (workspace / "tests" / "test_app.py").write_text(
        "import unittest\nfrom src.app import add\n\n"
        "class TestApp(unittest.TestCase):\n"
        "    def test_add(self):\n"
        "        self.assertEqual(add(2, 3), 5)\n",
        encoding="utf-8",
    )
    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
