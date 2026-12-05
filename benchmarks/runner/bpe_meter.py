"""Exact cl100k_base & o200k_base BPE metering via compiled `aice` binary (zero heuristics)."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path


class ExactBpeMeter:
    """Computes exact bpe-openai token counts via `aice read` + isolated gains.jsonl."""

    def __init__(self, aice_bin: Path) -> None:
        self.aice_bin = aice_bin
        self._cache: dict[str, tuple[int, int]] = {}

    def count_both(self, text: str) -> tuple[int, int]:
        if not text:
            return (0, 0)
        key = hashlib.sha256(text.encode("utf-8")).hexdigest()
        if key in self._cache:
            return self._cache[key]

        with tempfile.TemporaryDirectory(prefix="aice_bpe_meter_") as td:
            root = Path(td)
            (root / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
            sample = root / "payload.txt"
            sample.write_text(text, encoding="utf-8")
            gains = root / "gains.jsonl"
            env = dict(os.environ)
            env["AICE_TELEMETRY_PATH"] = str(gains)
            res = subprocess.run(
                [str(self.aice_bin), "read", "payload.txt", "--full"],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                timeout=30,
            )
            if res.returncode != 0 or not gains.is_file():
                raise RuntimeError(
                    f"Exact BPE metering failed (rc={res.returncode}): {res.stderr.strip()}"
                )
            lines = [ln for ln in gains.read_text(encoding="utf-8").splitlines() if ln.strip()]
            row = json.loads(lines[-1])
            counts = (int(row["n1"]), int(row["n2"]))
            self._cache[key] = counts
            return counts

    def count_cl100k(self, text: str) -> int:
        return self.count_both(text)[0]
