"""Step 23_02 Rule 01: Python-side Q(S) cross-language parity test vs Rust aice-telemetry."""
import re
import unittest
from pathlib import Path

from benchmarks.runner.config import (
    QUOTA_W_CACHE_READ,
    QUOTA_W_OUTPUT,
    QUOTA_W_UNCACHED_IN,
    compute_billable_quota,
)

REPO_ROOT = Path(__file__).resolve().parents[2]


class TestQsCrossLanguageParity(unittest.TestCase):
    def test_weights_match_rust_telemetry_constants(self) -> None:
        rust_files = list((REPO_ROOT / "crates" / "aice-telemetry" / "src").glob("*.rs"))
        joined = "\n".join(p.read_text(encoding="utf-8") for p in rust_files)
        for name, py_val in [
            ("QUOTA_W_UNCACHED_IN", QUOTA_W_UNCACHED_IN),
            ("QUOTA_W_CACHE_READ", QUOTA_W_CACHE_READ),
            ("QUOTA_W_OUTPUT", QUOTA_W_OUTPUT),
        ]:
            m = re.search(rf"pub\s+const\s+{name}\s*:\s*f64\s*=\s*([0-9.]+)\s*;", joined)
            self.assertIsNotNone(m, f"Missing Rust constant {name} in crates/aice-telemetry/src/")
            self.assertEqual(float(m.group(1)), py_val, f"{name} mismatch Rust vs Python")

    def test_synthetic_session_vectors_exact(self) -> None:
        vectors = [
            (0, 0, 0, 0.0),
            (1_000, 0, 0, 1_000.0),
            (0, 10_000, 0, 1_000.0),
            (0, 0, 250, 1_000.0),
            (1_234, 56_789, 432, 8_640.9),
            (3_500, 120_003, 910, 19_140.3),
            (17, 3, 5, 37.3),
        ]
        for uncached_in, cache_read, output, expected in vectors:
            with self.subTest(u=uncached_in, c=cache_read, o=output):
                self.assertEqual(compute_billable_quota(uncached_in, cache_read, output), expected)


if __name__ == "__main__":
    unittest.main()
