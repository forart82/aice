# Fix Volume Discount Boundary and Cap Enforcement

`tests/test_pricing.py` is failing on volume tier boundaries and combined promotional discount caps in `src/pricing.py`.

## Requirements
1. Run `python3 -m unittest discover -s tests -v` to observe the failures.
2. Fix `src/pricing.py` so volume discount thresholds (`10`, `50`, `100` units) are inclusive and the combined volume + promo discount rate never exceeds `MAX_DISCOUNT_RATE` (`0.30`).
3. Keep all public function signatures and validation rules intact, and verify the full test suite passes.
