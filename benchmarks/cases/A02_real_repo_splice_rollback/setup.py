#!/usr/bin/env python3
"""Materializes a real Rust + Python + JS workspace (>120L monolith + tests) for Tier A firewall/rollback tests."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _write(root: Path, rel: str, content: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(content, encoding="utf-8")


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)

    # Rust package
    _write(ws, "rust_pkg/Cargo.toml", '[package]\nname = "rust_pkg"\nversion = "0.1.0"\nedition = "2021"\n')
    _write(ws, "rust_pkg/src/lib.rs", """/// Applies percentage discount clamped to non-negative cents.
pub fn apply_discount(price_cents: i64, pct: i64) -> i64 {
    let clamped = pct.clamp(0, 100);
    price_cents - (price_cents * clamped) / 100
}

/// Computes tax in cents using integer basis points.
pub fn compute_tax(subtotal: i64, tax_bps: i64) -> i64 {
    (subtotal * tax_bps) / 10_000
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pricing_works() {
        assert_eq!(apply_discount(1000, 10), 900);
        assert_eq!(compute_tax(1000, 500), 50);
    }
}
""")

    # Python package (>130 lines to exercise auto-outline + surgical splice)
    py_helpers = "\n".join(
        f"def helper_{i}(x: int) -> int:\n    return x + {i}\n" for i in range(1, 45)
    )
    _write(ws, "py_pkg/pricing.py", f'''"""Pricing service helpers."""

{py_helpers}

def calculate_shipping(weight_g: int, express: bool = False) -> int:
    """Calculate shipping fee in cents."""
    base = 500 if weight_g <= 1000 else 900
    return base * 2 if express else base
''')
    _write(ws, "py_pkg/test_pricing.py", """import unittest
from pricing import calculate_shipping


class TestPricing(unittest.TestCase):
    def test_shipping(self) -> None:
        self.assertEqual(calculate_shipping(500, False), 500)
        self.assertEqual(calculate_shipping(1500, True), 1800)
""")

    # Node.js package
    _write(ws, "js_pkg/package.json", '{"name":"js_pkg","version":"1.0.0","type":"module"}\n')
    _write(ws, "js_pkg/src/format.js", """/** Formats integer cents as USD string. */
export function formatUsd(cents) {
  const neg = cents < 0 ? "-" : "";
  const abs = Math.abs(cents);
  return `${neg}$${(abs / 100).toFixed(2)}`;
}
""")
    _write(ws, "js_pkg/test/format.test.js", """import test from "node:test";
import assert from "node:assert/strict";
import { formatUsd } from "../src/format.js";

test("formatUsd", () => {
  assert.equal(formatUsd(1250), "$12.50");
  assert.equal(formatUsd(-50), "-$0.50");
});
""")

    # Binary probe file
    (ws / "assets").mkdir(parents=True, exist_ok=True)
    (ws / "assets" / "logo.bin").write_bytes(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")

    _write(ws, "aice.config.json", '{"enabled": true}\n')
    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
