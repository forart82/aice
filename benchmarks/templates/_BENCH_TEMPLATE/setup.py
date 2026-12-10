#!/usr/bin/env python3
"""Materialize a clean, self-contained multi-file git repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 2


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    (workspace / "src" / "ledger").mkdir(parents=True, exist_ok=True)
    (workspace / "tests").mkdir(parents=True, exist_ok=True)

    (workspace / "pyproject.toml").write_text(
        '[project]\nname = "mini-ledger"\nversion = "0.1.0"\n\n'
        '[tool.ruff]\nline-length = 100\n\n'
        '[tool.ruff.lint]\nselect = ["E", "F", "W"]\n',
        encoding="utf-8",
    )
    (workspace / "src" / "ledger" / "__init__.py").write_text(
        'from .engine import LedgerEngine\nfrom .models import Entry\n\n'
        '__all__ = ["Entry", "LedgerEngine"]\n',
        encoding="utf-8",
    )
    (workspace / "src" / "ledger" / "models.py").write_text(
        "from dataclasses import dataclass\n\n\n"
        "@dataclass(frozen=True)\n"
        "class Entry:\n"
        "    account: str\n"
        "    amount_cents: int\n",
        encoding="utf-8",
    )
    (workspace / "src" / "ledger" / "engine.py").write_text(
        "from .models import Entry\n\n\n"
        "class LedgerEngine:\n"
        "    def __init__(self) -> None:\n"
        "        self._entries: list[Entry] = []\n\n"
        "    def post(self, account: str, amount_cents: int) -> Entry:\n"
        "        if not account:\n"
        "            raise ValueError('account required')\n"
        "        entry = Entry(account=account, amount_cents=-amount_cents)  # intentional bug\n"
        "        self._entries.append(entry)\n"
        "        return entry\n\n"
        "    def balance(self, account: str) -> int:\n"
        "        return sum(e.amount_cents for e in self._entries if e.account == account)\n",
        encoding="utf-8",
    )
    (workspace / "tests" / "test_engine.py").write_text(
        "import unittest\n"
        "from src.ledger import LedgerEngine\n\n\n"
        "class TestLedgerEngine(unittest.TestCase):\n"
        "    def test_post_and_balance(self) -> None:\n"
        "        eng = LedgerEngine()\n"
        "        eng.post('cash', 500)\n"
        "        eng.post('cash', -200)\n"
        "        self.assertEqual(eng.balance('cash'), 300)\n\n"
        "    def test_rejects_empty_account(self) -> None:\n"
        "        eng = LedgerEngine()\n"
        "        with self.assertRaises(ValueError):\n"
        "            eng.post('', 100)\n",
        encoding="utf-8",
    )

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
