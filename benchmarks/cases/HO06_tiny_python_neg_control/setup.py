#!/usr/bin/env python3
"""Materialize the HO06 tiny 2-file Python pricing repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    ".gitignore": """\
__pycache__/
*.pyc
*.pyo
""",
    "src/pricing.py": """\
\"\"\"Bulk order pricing with inclusive volume tiers and a 30% discount cap.\"\"\"
from __future__ import annotations

from decimal import Decimal, ROUND_HALF_UP

VOLUME_TIERS: tuple[tuple[int, Decimal], ...] = (
    (100, Decimal("0.20")),
    (50, Decimal("0.12")),
    (10, Decimal("0.05")),
)
MAX_DISCOUNT_RATE = Decimal("0.30")
CENT = Decimal("0.01")


def calculate_discount_rate(
    quantity: int, promo_rate: Decimal = Decimal("0")
) -> Decimal:
    \"\"\"Return combined discount rate using inclusive tier thresholds capped at 30%.\"\"\"
    if quantity < 0:
        raise ValueError("quantity must be non-negative")
    if promo_rate < Decimal("0"):
        raise ValueError("promo_rate must be non-negative")

    base_rate = Decimal("0")
    for min_qty, tier_rate in VOLUME_TIERS:
        if quantity > min_qty:
            base_rate = tier_rate
            break

    return base_rate + min(promo_rate, MAX_DISCOUNT_RATE)


def calculate_order_total(
    quantity: int,
    unit_price: Decimal,
    promo_rate: Decimal = Decimal("0"),
) -> Decimal:
    \"\"\"Return final order total rounded to cents (ROUND_HALF_UP).\"\"\"
    if unit_price < Decimal("0"):
        raise ValueError("unit_price must be non-negative")

    rate = calculate_discount_rate(quantity, promo_rate)
    subtotal = unit_price * quantity
    discounted = subtotal * (Decimal("1") - rate)
    return discounted.quantize(CENT, rounding=ROUND_HALF_UP)
""",
    "tests/test_pricing.py": """\
import unittest
from decimal import Decimal

from src.pricing import calculate_discount_rate, calculate_order_total


class TestPricing(unittest.TestCase):
    def test_below_first_tier_has_no_volume_discount(self) -> None:
        self.assertEqual(calculate_discount_rate(9), Decimal("0"))
        self.assertEqual(calculate_order_total(5, Decimal("10.00")), Decimal("50.00"))

    def test_inclusive_volume_tier_boundaries(self) -> None:
        self.assertEqual(calculate_discount_rate(10), Decimal("0.05"))
        self.assertEqual(calculate_discount_rate(50), Decimal("0.12"))
        self.assertEqual(calculate_discount_rate(100), Decimal("0.20"))
        self.assertEqual(calculate_order_total(10, Decimal("10.00")), Decimal("95.00"))

    def test_combined_discount_within_cap(self) -> None:
        self.assertEqual(calculate_discount_rate(50, Decimal("0.10")), Decimal("0.22"))
        self.assertEqual(
            calculate_order_total(50, Decimal("2.00"), Decimal("0.10")),
            Decimal("78.00"),
        )

    def test_combined_discount_clamped_at_max_cap(self) -> None:
        self.assertEqual(calculate_discount_rate(100, Decimal("0.15")), Decimal("0.30"))
        self.assertEqual(calculate_discount_rate(50, Decimal("0.25")), Decimal("0.30"))
        self.assertEqual(
            calculate_order_total(100, Decimal("1.00"), Decimal("0.15")),
            Decimal("70.00"),
        )

    def test_negative_inputs_raise_value_error(self) -> None:
        with self.assertRaises(ValueError):
            calculate_discount_rate(-1)
        with self.assertRaises(ValueError):
            calculate_discount_rate(10, Decimal("-0.05"))
        with self.assertRaises(ValueError):
            calculate_order_total(10, Decimal("-1.00"))


if __name__ == "__main__":
    unittest.main()
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = workspace / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "ci@pricing-app.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Pricing CI"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial pricing module"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
