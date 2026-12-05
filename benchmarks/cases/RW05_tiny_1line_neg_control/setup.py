#!/usr/bin/env python3
"""Materializes a tiny realistic Python utility repo (negative control for fixed overhead)."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)
    (ws / "src").mkdir(parents=True, exist_ok=True)
    (ws / "tests").mkdir(parents=True, exist_ok=True)
    (ws / ".gitignore").write_text("__pycache__/\n*.pyc\n", encoding="utf-8")
    (ws / "src" / "__init__.py").write_text("", encoding="utf-8")
    (ws / "src" / "slug.py").write_text(
        '''"""URL slug utility."""
import re

_NON_ALNUM = re.compile(r"[^a-z0-9]+")


def slugify(text: str, max_len: int = 40) -> str:
    """Convert text to lowercase hyphen-separated ASCII slug capped at max_len."""
    cleaned = _NON_ALNUM.sub("-", text.strip().lower()).strip("-")
    if max_len <= 0:
        return ""
    if len(cleaned) > max_len:
        # BUG: off-by-one (+1) and leaves trailing hyphen
        return cleaned[: max_len + 1]
    return cleaned
''',
        encoding="utf-8",
    )
    (ws / "tests" / "test_slug.py").write_text(
        '''import unittest
from src.slug import slugify


class TestSlugify(unittest.TestCase):
    def test_basic(self) -> None:
        self.assertEqual(slugify("Hello, World!"), "hello-world")

    def test_max_len_exact_and_no_trailing_hyphen(self) -> None:
        self.assertEqual(slugify("alpha beta gamma", max_len=10), "alpha-beta")
        self.assertEqual(slugify("alpha beta gamma", max_len=6), "alpha")
        self.assertLessEqual(len(slugify("one two three four", max_len=9)), 9)
''',
        encoding="utf-8",
    )
    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial slug util"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
