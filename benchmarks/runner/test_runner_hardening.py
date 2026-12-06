#!/usr/bin/env python3
"""Real-process TDD tests for McpStateGuard lockfile, --resume, live schema query, and triage.py."""
from __future__ import annotations

import json
import multiprocessing
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

RUNNER_DIR = Path(__file__).resolve().parent
if str(RUNNER_DIR) not in sys.path:
    sys.path.insert(0, str(RUNNER_DIR))


def _lock_worker(lock_path_str: str, hold_secs: float, out_path_str: str) -> None:
    import arms  # noqa: PLC0415

    lock_path = Path(lock_path_str)
    # Bypass `agy mcp` CLI only for lock-contention timing by subclassing _query/_apply
    class _LockOnlyGuard(arms.McpStateGuard):
        def _query_aice_enabled(self) -> bool:
            return True

        def _apply_aice_mcp(self, enabled: bool) -> None:
            pass

    t_enter_req = time.monotonic()
    with _LockOnlyGuard(lock_path=lock_path):
        t_acquired = time.monotonic()
        time.sleep(hold_secs)
        t_released = time.monotonic()
    Path(out_path_str).write_text(
        json.dumps({"req": t_enter_req, "acq": t_acquired, "rel": t_released}),
        encoding="utf-8",
    )


class RunnerHardeningTests(unittest.TestCase):
    def test_mcp_state_guard_serializes_concurrent_processes(self) -> None:
        with tempfile.TemporaryDirectory(prefix="aice_lock_test_") as td:
            lock_path = Path(td) / "mcp.lock"
            out1 = Path(td) / "w1.json"
            out2 = Path(td) / "w2.json"

            ctx = multiprocessing.get_context("spawn")
            p1 = ctx.Process(target=_lock_worker, args=(str(lock_path), 0.35, str(out1)))
            p2 = ctx.Process(target=_lock_worker, args=(str(lock_path), 0.35, str(out2)))
            p1.start()
            time.sleep(0.05)
            p2.start()
            p1.join(timeout=10)
            p2.join(timeout=10)

            self.assertEqual(p1.exitcode, 0)
            self.assertEqual(p2.exitcode, 0)
            d1 = json.loads(out1.read_text(encoding="utf-8"))
            d2 = json.loads(out2.read_text(encoding="utf-8"))
            # Intervals [acq, rel] must be strictly non-overlapping
            first, second = (d1, d2) if d1["acq"] <= d2["acq"] else (d2, d1)
            self.assertGreaterEqual(
                second["acq"],
                first["rel"] - 0.005,
                f"Concurrent McpStateGuard overlap detected: first={first}, second={second}",
            )

    def test_resume_rejects_mismatched_binary_provenance(self) -> None:
        import run_bench  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_resume_test_") as td:
            out_dir = Path(td)
            (out_dir / "provenance.json").write_text(
                json.dumps({"aice_binary_sha256": "deadbeef", "git_commit": "0000000"}),
                encoding="utf-8",
            )
            (out_dir / "raw_runs.jsonl").write_text(
                json.dumps({"provenance": {"run_id": "A01__aice_integrity__r1"}, "status": "PASS"}) + "\n",
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                run_bench.load_resume_state(
                    out_dir,
                    {"aice_binary_sha256": "cafebabe", "git_commit": "0000000"},
                )

    def test_resume_loads_completed_run_ids_on_matching_provenance(self) -> None:
        import run_bench  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_resume_ok_") as td:
            out_dir = Path(td)
            prov = {"aice_binary_sha256": "abc123", "git_commit": "f37fa13"}
            (out_dir / "provenance.json").write_text(json.dumps(prov), encoding="utf-8")
            (out_dir / "raw_runs.jsonl").write_text(
                json.dumps({"provenance": {"run_id": "RW01__gemini_native__r1"}, "status": "PASS"}) + "\n"
                + json.dumps({"provenance": {"run_id": "RW01__gemini_native__r2"}, "status": "FAIL_ORACLE"}) + "\n",
                encoding="utf-8",
            )
            done = run_bench.load_resume_state(out_dir, prov)
            self.assertEqual(done, {"RW01__gemini_native__r1", "RW01__gemini_native__r2"})

    def test_live_mcp_schema_query_against_real_binary(self) -> None:
        import arms  # noqa: PLC0415
        import config  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        schema_json = arms.query_live_mcp_schema_json(aice_bin)
        tools = json.loads(schema_json)
        names = [t["name"] for t in tools]
        self.assertEqual(names, ["aice_read", "aice_splice"])

    def test_triage_runs_on_cycle4_artifacts(self) -> None:
        c4 = RUNNER_DIR.parent / "results" / "cycle_4_hydrogen_medium"
        if not (c4 / "raw_runs.jsonl").is_file():
            self.skipTest("cycle_4_hydrogen_medium not present")
        res = subprocess.run(
            ["python3", str(RUNNER_DIR / "triage.py"), str(c4), "--json"],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        data = json.loads(res.stdout)
        self.assertEqual(data["tier_c_runs"], 75)
        self.assertGreaterEqual(len(data["aice_failures"]), 2)
        self.assertGreater(len(data["ir_expansions"]), 0)
        self.assertIn("arm_summary", data)
        self.assertIn("gemini_aice_cli", data["arm_summary"])


if __name__ == "__main__":
    unittest.main()
