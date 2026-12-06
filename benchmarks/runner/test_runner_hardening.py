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

    def test_aice_arms_flag_native_file_calls_as_isolation_violation_except_mcp_schemas(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_iso_test_") as td:
            audit_path = Path(td) / "audit.jsonl"
            audit_path.write_text("", encoding="utf-8")

            leak_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "write_file",
                        "tool_info": {
                            "name": "write_file",
                            "parameters": {"Path": "/tmp/ws/test/deadLetter.test.js"},
                            "output": "Created file.",
                        },
                    },
                }),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            for arm in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both"):
                parsed = gemini_driver.parse_stream_and_audit(leak_stream, arm, audit_path, 0, 0)
                self.assertEqual(parsed["surface_usage"]["native_file_calls"], 1, arm)
                self.assertGreaterEqual(
                    parsed["turns_and_tools"]["isolation_violations"],
                    1,
                    f"{arm} failed to flag native write_file call as isolation violation",
                )

            # Exemption: reading MCP schema JSON / instructions.md is NOT a violation
            schema_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "read_file",
                        "tool_info": {
                            "name": "read_file",
                            "parameters": {"Path": "/home/user/.gemini/antigravity-cli/mcp/aice/aice_read.json"},
                            "output": "{}",
                        },
                    },
                }),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed_ok = gemini_driver.parse_stream_and_audit(schema_stream, "gemini_aice_both", audit_path, 0, 0)
            self.assertEqual(parsed_ok["surface_usage"]["mcp_schema_reads"], 1)
            self.assertEqual(parsed_ok["surface_usage"]["native_file_calls"], 0)
            self.assertEqual(parsed_ok["turns_and_tools"]["isolation_violations"], 0)

    def test_arm_guard_blocks_native_file_tools_on_aice_arms_except_mcp_schemas(self) -> None:
        import arms  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_guard_test_") as td:
            guard = Path(td) / "guard.py"
            guard.write_text(arms.ARM_GUARD_SCRIPT, encoding="utf-8")
            audit = Path(td) / "audit.jsonl"

            def run_guard(arm: str, tool_name: str, tool_args: dict) -> dict:
                env = dict(**{k: v for k, v in __import__("os").environ.items()})
                env["AICE_BENCH_ARM"] = arm
                env["AICE_BENCH_AUDIT_LOG"] = str(audit)
                payload = json.dumps({"toolCall": {"name": tool_name, "args": tool_args}})
                res = subprocess.run(
                    ["python3", str(guard)],
                    input=payload,
                    capture_output=True,
                    text=True,
                    env=env,
                    timeout=5,
                )
                self.assertEqual(res.returncode, 0, res.stderr)
                return json.loads(res.stdout)

            for arm in ("gemini_aice_mcp", "gemini_aice_cli", "gemini_aice_both"):
                dec = run_guard(arm, "write_file", {"Path": "/tmp/repo/test/deadLetter.test.js"})
                self.assertEqual(dec["decision"], "deny", f"{arm} must deny native write_file")

            # MCP schema reads MUST stay allowed
            allow_schema = run_guard(
                "gemini_aice_both",
                "read_file",
                {"Path": "/home/forart/.gemini/antigravity-cli/mcp/aice/aice_read.json"},
            )
            self.assertEqual(allow_schema["decision"], "allow")

            # Native arm MUST still allow write_file
            allow_nat = run_guard("gemini_native", "write_file", {"Path": "/tmp/repo/foo.py"})
            self.assertEqual(allow_nat["decision"], "allow")


if __name__ == "__main__":
    unittest.main()
