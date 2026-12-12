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

    def test_fair_control_arms_isolation_and_zero_rtk_rule_card(self) -> None:
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415

        self.assertIn("gemini_native_coached", config.TIER_C_ARMS)
        self.assertIn("gemini_rtk_hook", config.TIER_C_ARMS)
        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_fair_ctrl_") as td:
            ws_coach = Path(td) / "ws_coach"
            ws_rtk = Path(td) / "ws_rtk"
            ws_coach.mkdir()
            ws_rtk.mkdir()
            meta = Path(td) / "meta"

            res_coach = arms.provision_arm_workspace(ws_coach, meta / "coach", "gemini_native_coached", bpe, aice_bin)
            self.assertFalse(res_coach.aice_mcp_enabled)
            self.assertFalse(res_coach.rtk_hook_enabled)
            self.assertGreater(res_coach.rule_card_bpe_cl100k, 10)
            coach_md = (ws_coach / "AGENTS.md").read_text(encoding="utf-8")
            self.assertNotIn("aice", coach_md.lower())
            self.assertNotIn("rtk", coach_md.lower())

            res_rtk = arms.provision_arm_workspace(ws_rtk, meta / "rtk_hook", "gemini_rtk_hook", bpe, aice_bin)
            self.assertFalse(res_rtk.aice_mcp_enabled)
            self.assertTrue(res_rtk.rtk_hook_enabled)
            self.assertEqual(res_rtk.rule_card_bpe_cl100k, 0, "gemini_rtk_hook must inject ZERO rule card tokens")
            self.assertFalse((ws_rtk / ".agents" / "rules" / "antigravity-rtk-rules.md").exists())
            self.assertFalse((ws_rtk / "AGENTS.md").exists())

            # Guard test: gemini_rtk_hook denies aice, rewrites `ls -la`, skips `find -not`
            guard = ws_rtk / ".agents" / "bench_arm_guard.py"

            def run_g(arm: str, tool: str, args: dict, log_name: str | None = None) -> dict:
                env = dict(**{k: v for k, v in __import__("os").environ.items()})
                env["AICE_BENCH_ARM"] = arm
                env["AICE_BENCH_AUDIT_LOG"] = str(meta / (log_name or f"{arm}_audit.jsonl"))
                res = subprocess.run(
                    ["python3", str(guard)],
                    input=json.dumps({"toolCall": {"name": tool, "args": args}}),
                    capture_output=True,
                    text=True,
                    env=env,
                    timeout=5,
                    check=True,
                )
                return json.loads(res.stdout)

            self.assertEqual(run_g("gemini_rtk_hook", "run_command", {"CommandLine": "aice read foo.py"}, "deny_audit.jsonl")["decision"], "deny")
            self.assertEqual(run_g("gemini_native_coached", "run_command", {"CommandLine": "rtk ls ."}, "deny_audit.jsonl")["decision"], "deny")
            rw = run_g("gemini_rtk_hook", "run_command", {"CommandLine": "ls -la"}, "clean_rtk_hook.jsonl")
            self.assertEqual(rw["decision"], "allow")
            self.assertEqual(rw.get("overwrite", {}).get("CommandLine"), "rtk ls -la")
            skip_find = run_g("gemini_rtk_hook", "run_command", {"CommandLine": "find . -maxdepth 3 -not -path '*/.*'"}, "clean_rtk_hook.jsonl")
            self.assertNotIn("overwrite", skip_find)

            # Driver must attribute audited RTK rewrites for gemini_rtk_hook with 0 violations
            stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {"name": "run_command", "parameters": {"CommandLine": "ls -la"}, "output": "Command exited with code 0.\n"},
                    },
                }),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_rtk_hook", meta / "clean_rtk_hook.jsonl", 0, 0)
            self.assertEqual(parsed["surface_usage"]["rtk_shell_calls"], 1)
            self.assertEqual(parsed["turns_and_tools"]["isolation_violations"], 0)

    def test_report_fixes_zero_passing_case_drop_bug_and_computes_exact_p_values(self) -> None:
        import report  # noqa: PLC0415
        import stats  # noqa: PLC0415

        # Exact 2-sided paired sign-flip permutation p-value: 4 positive diffs -> 2 / 2^4 = 0.125
        p4 = stats.paired_permutation_p([10.0, 20.0, 15.0, 5.0])
        self.assertAlmostEqual(p4, 0.125, places=6)
        self.assertAlmostEqual(stats.paired_permutation_p([10.0] * 6), 2.0 / 64.0, places=6)

        with tempfile.TemporaryDirectory(prefix="aice_rep_bug_") as td:
            p = Path(td)
            raw = p / "raw_runs.jsonl"
            out_md = p / "REPORT.md"

            def mk_row(cid: str, arm: str, rep: int, status: str, q: float, turns: int) -> dict:
                return {
                    "schema_version": "1.0",
                    "status": status,
                    "provenance": {
                        "run_id": f"{cid}__{arm}__r{rep}",
                        "timestamp_utc": "2026-12-10T18:00:00Z",
                        "case_id": cid,
                        "tier": "C",
                        "arm": arm,
                        "repeat_idx": rep,
                        "model": "gemini-4-hydrogen-medium",
                        "git_commit": "abc123456789",
                        "git_dirty": False,
                        "aice_binary_sha256": "deadbeef" * 8,
                        "fixture_sha256": "11" * 32,
                        "conversation_id": "c1",
                    },
                    "correctness": {
                        "oracle_passed": status == "PASS",
                        "compiler_ok": status == "PASS",
                        "tests_passed": 5 if status == "PASS" else 0,
                        "tests_total": 5,
                        "diff_scope_ok": True,
                        "rollback_ok": True,
                        "silent_corruptions": 0,
                        "passthrough_count": 0,
                        "changed_files": ["a.py"],
                        "errors": [] if status == "PASS" else ["failed"],
                    },
                    "quality": {
                        "visible_tests_passed": 3 if status == "PASS" else 0,
                        "visible_tests_total": 3,
                        "hidden_tests_passed": 2 if status == "PASS" else 0,
                        "hidden_tests_total": 2,
                        "new_tests_added": 1,
                        "lint_ok": True,
                        "lint_warnings": 0,
                        "lint_source": "oracle",
                        "first_try_verify_ok": status == "PASS",
                        "verify_cmds_total": 1,
                        "verify_cmds_failed": 0 if status == "PASS" else 1,
                        "syntax_firewall_blocks": 0,
                        "diff_files_changed": 1,
                        "diff_lines_added": 10,
                        "diff_lines_deleted": 2,
                        "diff_churn_loc": 12,
                        "diff_hunks": 1,
                    },
                    "turns_and_tools": {
                        "llm_turns": turns,
                        "tool_calls_total": 5,
                        "tool_calls_failed": 0,
                        "aice_tool_failed": 0,
                        "aice_splice_calls": 1,
                        "aice_splice_failed": 0,
                        "aice_read_failed": 0,
                        "native_tool_failed": 0,
                        "shell_cmd_failed": 0,
                        "retry_turns": 0,
                        "aice_retry_turns": 0,
                        "isolation_violations": 0,
                        "by_tool": {},
                    },
                    "surface_usage": {
                        "aice_mcp_calls": 0,
                        "aice_mcp_by_tool": {},
                        "aice_cli_calls": 2 if "cli" in arm else 0,
                        "aice_cli_by_subcommand": {"read": 1, "splice": 1} if "cli" in arm else {},
                        "rtk_shell_calls": 0,
                        "mcp_schema_reads": 0,
                        "native_file_calls": 0 if "aice" in arm else 2,
                        "native_shell_calls": 1,
                        "aice_mcp_share_pct": 0.0,
                        "aice_cli_share_pct": 100.0 if "cli" in arm else 0.0,
                    },
                    "provider_usage": {
                        "uncached_input_tokens": int(q * 0.6),
                        "cache_read_tokens": int(q * 2.0),
                        "output_tokens": int(q * 0.05),
                        "thinking_tokens": 500,
                        "total_tokens": int(q * 0.65),
                        "billable_quota_Q": q,
                        "rule_card_bpe_cl100k": 0,
                        "mcp_schema_bpe_cl100k": 0,
                    },
                    "timing": {"wall_ms": 10000.0, "oracle_ms": 200.0},
                }

            # Case 1 (cheap): Native PASS=100k, CLI PASS=110k (CLI LOSES -10%)
            # Case 2 (expensive): Native PASS=500k, CLI FAIL_ORACLE=500k (0/1 passing!)
            # Buggy old report.py summed CLI=110k vs Native=600k (+81.7% fake win!).
            # Fixed paired comparison MUST compare ONLY common passing Case 1 -> CLI = -10.0% LOSS!
            rows = [
                mk_row("HO91_cheap", "gemini_native", 1, "PASS", 100000.0, 10),
                mk_row("HO91_cheap", "gemini_aice_cli", 1, "PASS", 110000.0, 12),
                mk_row("HO92_expensive", "gemini_native", 1, "PASS", 500000.0, 20),
                mk_row("HO92_expensive", "gemini_aice_cli", 1, "FAIL_ORACLE", 500000.0, 20),
            ]
            raw.write_text("\n".join(json.dumps(r) for r in rows) + "\n", encoding="utf-8")
            md = report.generate_report(raw, {"model": "gemini-4-hydrogen-medium", "git_commit": "abc123456789", "git_dirty": False, "aice_binary_sha256": "deadbeef" * 8}, out_md)
            self.assertIn("-10.0%", md, f"Paired common-case delta must expose -10.0% loss, not fake gain:\n{md}")
            self.assertNotIn("+81.7%", md, "0/3-case drop bug must NEVER inflate savings")
            self.assertIn("7-Claim Honesty Scorecard", md)
            self.assertIn("Code Quality & Reliability", md)
            self.assertIn("Cost/Pass", md)

    def test_oracle_and_driver_extract_code_quality_metrics_and_untracked_diffs(self) -> None:
        import gemini_driver  # noqa: PLC0415
        import oracle  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_qual_test_") as td:
            ws = Path(td) / "repo"
            ws.mkdir()
            (ws / "a.py").write_text("def ok():\n    return 1\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)
            # Modify tracked file + create brand-new untracked file
            (ws / "a.py").write_text("def ok():\n    return 2\n", encoding="utf-8")
            (ws / "new_test.py").write_text("import os\ndef test_x():\n    assert 1 == 1\n", encoding="utf-8")

            diff_text, dstats = oracle.collect_diff_metrics(ws)
            self.assertIn("new_test.py", diff_text)
            self.assertEqual(dstats["diff_files_changed"], 2)
            self.assertGreaterEqual(dstats["diff_lines_added"], 4)
            self.assertGreaterEqual(dstats["diff_lines_deleted"], 1)

            # Observational linter on Python workspace must detect unused `import os` via ruff
            lint_ok, lint_warns, lint_src = oracle.run_observational_linter(ws, ["python"], ["a.py", "new_test.py"])
            self.assertEqual(lint_src, "observational:ruff")
            self.assertFalse(lint_ok)
            self.assertGreaterEqual(lint_warns, 1)

            # Driver first_try_verify_ok & syntax_firewall_blocks extraction
            audit = Path(td) / "audit.jsonl"
            audit.write_text("", encoding="utf-8")
            stream = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF'\n=== a.py ===\ndef bad(:\nEOF"}, "output": "Command exited with code 1.\nSyntaxFirewall rejected a.py"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF'\n=== a.py ===\ndef ok():\n    return 2\nEOF"}, "output": "Command exited with code 0.\nOK 1/1"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "python3 -m unittest"}, "output": "Command exited with code 0.\nOK"}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit, 0, 0)
            qt = parsed["quality_trace"]
            self.assertEqual(qt["syntax_firewall_blocks"], 1)
            self.assertTrue(qt["first_try_verify_ok"])
            self.assertEqual(qt["verify_cmds_total"], 1)
            self.assertEqual(qt["verify_cmds_failed"], 0)

    def test_interleaved_schedule_and_require_clean_proof_gate(self) -> None:
        import run_bench  # noqa: PLC0415

        cases = [
            (Path("c1"), {"id": "HO11_a", "tier": "C", "arms": ["gemini_native", "gemini_aice_cli"], "repeats": 2}),
            (Path("c2"), {"id": "HO12_b", "tier": "C", "arms": ["gemini_native", "gemini_aice_cli"], "repeats": 2}),
        ]
        sched = run_bench.build_run_schedule(
            cases,
            arm_filter=["gemini_native", "gemini_aice_cli"],
            repeats_override=2,
            all_controls=False,
            interleave=True,
        )
        # Repeat 1 for all cases must come BEFORE repeat 2, and arms rotate between repeats
        reps = [item[3] for item in sched]
        self.assertEqual(reps, [1, 1, 1, 1, 2, 2, 2, 2])
        r1_c1_arms = [item[2] for item in sched if item[1]["id"] == "HO11_a" and item[3] == 1]
        r2_c1_arms = [item[2] for item in sched if item[1]["id"] == "HO11_a" and item[3] == 2]
        self.assertNotEqual(r1_c1_arms, r2_c1_arms, "Arm order must rotate across repeats to eliminate temporal drift")

        # --require-clean-proof must reject dirty provenance
        with self.assertRaises(ValueError):
            run_bench.assert_clean_proof_gate({"git_dirty": True}, lock_path=RUNNER_DIR.parent / "HOLDOUT_LOCK.sha256")

    def test_upgraded_bench_template_passes_validation_and_emits_quality_schema(self) -> None:
        import validate  # noqa: PLC0415

        tpl = RUNNER_DIR.parent / "templates" / "_BENCH_TEMPLATE"
        manifest = json.loads((tpl / "bench.json").read_text(encoding="utf-8"))
        self.assertIn("gemini_rtk_hook", manifest["arms"])
        self.assertIn("gemini_native_coached", manifest["arms"])
        self.assertEqual(manifest["repeats"], 5)

        with tempfile.TemporaryDirectory(prefix="aice_tpl_test_") as td:
            ws = Path(td) / "repo"
            subprocess.run(["python3", str(tpl / "setup.py"), str(ws)], check=True, capture_output=True, text=True)
            pre = subprocess.run(["python3", str(tpl / "verify.py"), str(ws)], capture_output=True, text=True)
            self.assertNotEqual(pre.returncode, 0, "Template setup must fail verify.py pre-fix")
            pre_json = json.loads(pre.stdout.strip().splitlines()[-1])
            for k in ("visible_tests_passed", "hidden_tests_passed", "hidden_tests_total", "lint_ok", "lint_warnings", "new_tests_added"):
                self.assertIn(k, pre_json, f"Template verify.py missing quality key '{k}'")
            self.assertGreater(pre_json["hidden_tests_total"], 0)
            # Validate template manifest rules (ignoring directory name mismatch since dir is _BENCH_TEMPLATE)
            errs = [e for e in validate.validate_case_dir(tpl) if "directory name must match" not in e]
            self.assertEqual(errs, [], f"Template validation errors: {errs}")

    def test_oracle_ignores_untracked_cargo_lock_but_flags_modified_tracked_cargo_lock(self) -> None:
        import oracle  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_cargolock_") as td:
            ws = Path(td) / "repo"
            ws.mkdir()
            (ws / "Cargo.toml").write_text('[package]\nname="x"\nversion="0.1.0"\n', encoding="utf-8")
            (ws / "src").mkdir()
            (ws / "src" / "lib.rs").write_text("pub fn a() -> i32 { 1 }\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            # Case 1: cargo test creates untracked Cargo.lock -> MUST be ignored as build artifact
            (ws / "Cargo.lock").write_text("# auto-generated\n", encoding="utf-8")
            (ws / "src" / "lib.rs").write_text("pub fn a() -> i32 { 2 }\n", encoding="utf-8")
            changed = oracle._git_changed_files(ws)
            self.assertEqual(changed, ["src/lib.rs"])
            diff_txt, dstats = oracle.collect_diff_metrics(ws)
            self.assertNotIn("Cargo.lock", diff_txt)
            self.assertEqual(dstats["diff_files_changed"], 1)

            # Case 2: once Cargo.lock IS tracked in HEAD, editing it MUST still be reported
            subprocess.run(["git", "add", "Cargo.lock"], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "track lock"], cwd=ws, check=True)
            (ws / "Cargo.lock").write_text("# tampered\n", encoding="utf-8")
            self.assertIn("Cargo.lock", oracle._git_changed_files(ws))

    def test_step06_shell_bypass_guard_and_telemetry(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_shell_bypass_") as td:
            p = Path(td)
            guard = p / "guard.py"
            guard.write_text(arms.ARM_GUARD_SCRIPT, encoding="utf-8")
            guard.chmod(0o755)
            audit = p / "audit.jsonl"

            def run_g(arm_name: str, cmd: str) -> dict:
                env = dict(os.environ)
                env["AICE_BENCH_ARM"] = arm_name
                env["AICE_BENCH_AUDIT_LOG"] = str(audit)
                payload = json.dumps({"toolCall": {"name": "run_command", "args": {"CommandLine": cmd}}})
                res = subprocess.run(["python3", str(guard)], input=payload, capture_output=True, text=True, env=env, check=True)
                return json.loads(res.stdout.strip())

            # Shell file-I/O bypasses on aice_cli MUST be denied and logged
            for bad_cmd in (
                "cat src/lib.rs",
                "sed -n '1,50p' src/lib.rs",
                "rg fn_foo src/",
                "python3 -c \"print(open('src/a.py').read())\"",
            ):
                d = run_g("gemini_aice_cli", bad_cmd)
                self.assertEqual(d["decision"], "deny", f"Expected deny for bypass: {bad_cmd}")

            # Legitimate build/test commands & piped output filters MUST remain allowed
            for ok_cmd in (
                "aice read --full src/lib.rs",
                "aice verify cargo test --workspace",
                "cargo test 2>&1 | tail -n 30",
                "go test ./... | grep FAIL",
                "git diff --stat",
            ):
                d = run_g("gemini_aice_cli", ok_cmd)
                self.assertEqual(d["decision"], "allow", f"False-positive deny for legitimate cmd: {ok_cmd}")

            # Native arm MUST still allow cat/sed/rg
            self.assertEqual(run_g("gemini_native", "cat src/lib.rs")["decision"], "allow")

            # Driver must surface shell_file_bypasses and include them in isolation_violations
            stream = [json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}})]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit, 0, 0)
            self.assertEqual(parsed["surface_usage"]["shell_file_bypasses"], 4)
            self.assertGreaterEqual(parsed["turns_and_tools"]["isolation_violations"], 4)

    def test_step06_compound_shell_and_aice_verify_error_attribution(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_attr_") as td:
            audit = Path(td) / "audit.jsonl"
            audit.write_text("", encoding="utf-8")
            stream = [
                # 1. Compound `aice find && make` failing in `make` -> NOT an AICE tool error!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice find -d 2 && make"}, "output": "Command exited with code 2.\nMakefile\nsrc/main.cpp\nsrc/main.cpp:12:5: error: expected ';'\nmake: *** [Makefile:4: all] Error 1"}}}),
                # 2. Successful splice edit
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF'\n=== src/main.cpp ===\n<<<\na\n===\nb\n>>>\nEOF"}, "output": "Command exited with code 0.\nOK 1/1"}}}),
                # 3. `aice verify make test` failing due to test failure -> verify_cmds_failed=1, first_try_verify_ok=False, aice_tool_failed=0!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice verify make test"}, "output": "Command exited with code 1.\n[aice verify: exit=1]\nFAIL: test_ring_buffer"}}}),
                # 4. Genuine AICE CLI error inside compound command -> MUST still increment aice_tool_failed!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice search --badflag foo && make"}, "output": "Command exited with code 1.\nerror: unknown option '--badflag' for 'search'"}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit, 0, 0)
            tt = parsed["turns_and_tools"]
            qt = parsed["quality_trace"]
            su = parsed["surface_usage"]
            self.assertEqual(tt["aice_tool_failed"], 1, f"Only genuine AICE error should count: {tt}")
            self.assertEqual(tt["aice_read_failed"], 1, f"Only genuine AICE search error should count: {tt}")
            self.assertEqual(su["aice_cli_by_subcommand"].get("verify"), 1)
            self.assertEqual(qt["verify_cmds_total"], 2)
            self.assertEqual(qt["verify_cmds_failed"], 2)
            self.assertFalse(qt["first_try_verify_ok"])

    def test_step06_delta_only_observational_linter_ignores_baseline_warnings(self) -> None:
        import oracle  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_delta_lint_") as td:
            ws = Path(td) / "repo"
            ws.mkdir()
            # Pre-existing baseline warning in HEAD: unused `import sys`
            (ws / "legacy.py").write_text("import sys\n\ndef add(a, b):\n    return a - b\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            # Fix bug cleanly without touching pre-existing `import sys` -> 0 NEW warnings -> lint_ok=True!
            (ws / "legacy.py").write_text("import sys\n\ndef add(a, b):\n    return a + b\n", encoding="utf-8")
            ok1, w1, src1 = oracle.run_observational_linter(ws, ["python"], ["legacy.py"])
            self.assertEqual(src1, "observational:ruff")
            self.assertTrue(ok1, f"Baseline-only warning must NOT fail delta lint: ok={ok1} w={w1}")
            self.assertEqual(w1, 0)

            # Introduce a NEW unused import -> delta warnings >= 1 -> lint_ok=False!
            (ws / "legacy.py").write_text("import sys\nimport json\n\ndef add(a, b):\n    return a + b\n", encoding="utf-8")
            ok2, w2, _ = oracle.run_observational_linter(ws, ["python"], ["legacy.py"])
            self.assertFalse(ok2, "Newly introduced warning MUST fail delta lint")
            self.assertGreaterEqual(w2, 1)

    def test_step07_multiline_chained_command_attribution_and_exit0_errors(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_s07_attr_") as td:
            audit = Path(td) / "audit.jsonl"
            audit.write_text("", encoding="utf-8")
            stream = [
                # 1. Exact HO15 Claude bug: heredoc aice splice succeeds, subsequent line `cargo test` fails exit 101!
                # MUST attribute to verify_cmds_failed=1, aice_tool_failed=0, aice_splice_failed=0!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF'\n=== src/lib.rs ===\n<<<\nold\n===\nnew\n>>>\nEOF\ncargo test -p missing_pkg"}, "output": "Command exited with code 101.\n\nCommand output:\nOK 1/1 (-10t)\nerror: package ID specification `missing_pkg` did not match any packages"}}}),
                # 2. Exact HO13 Claude bug: heredoc aice splice fails SyntaxFirewall, chained `aice verify` exits 0!
                # MUST STILL count aice_tool_failed=1, aice_splice_failed=1, syntax_firewall_blocks=1!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF'\n=== tests/v2.test.js:overwrite ===\nbroken()\nEOF\naice verify \"node --test\""}, "output": "Command exited with code 0.\n\nCommand output:\n❌ Error splicing <batch-splice>: SyntaxFirewall rejected tests/v2.test.js (javascript): Line 1:1\nPASS (node --test): 0 pkg(s), 13 test(s) ok"}}}),
                # 3. Pipelined `aice splice --stdin << 'EOF' && aice verify "cargo test"` where splice succeeds & verify fails test exit 101!
                # MUST attribute to verify_cmds_failed, NOT aice_splice_failed!
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --stdin << 'EOF' && aice verify \"cargo test\"\n=== src/lib.rs ===\n<<<\na\n===\nb\n>>>\nEOF"}, "output": "Command exited with code 101.\n\nCommand output:\nOK 1/1 (-5t)\n[aice verify: exit=101]\ntest foo ... FAILED"}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit, 0, 0)
            tt = parsed["turns_and_tools"]
            qt = parsed["quality_trace"]
            self.assertEqual(tt["aice_tool_failed"], 1, f"Expected exactly 1 genuine AICE error (exit-0 SyntaxFirewall), got: {tt}")
            self.assertEqual(tt["aice_splice_failed"], 1, f"Expected exactly 1 splice failure (exit-0 SyntaxFirewall), got: {tt}")
            self.assertEqual(qt["syntax_firewall_blocks"], 1)
            self.assertEqual(qt["verify_cmds_total"], 3, f"All 3 chained verify runs must count: {qt}")
            self.assertEqual(qt["verify_cmds_failed"], 2, f"cargo test + aice verify failures must count: {qt}")

    def test_step07_c3_truncated_heredoc_splice_then_lint_failure_is_not_splice_error(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_s07_c3_trunc_") as td:
            audit = Path(td) / "audit.jsonl"
            audit.write_text("", encoding="utf-8")
            # Exact HO12 Claude CLI step 22 repro: agy truncates CommandLine at 513 chars before `EOF && unittest && ruff`
            trunc_cmd = "aice splice --stdin << 'EOF'\n=== tests/test_rollback.py ===\n" + ("x = 1\n" * 80) + "\u2026"
            stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": trunc_cmd},
                            "output": "Command exited with code 1.\n\nCommand output:\nOK tests/test_rollback.py (-18t)\n................\nRan 16 tests in 0.001s\nOK\nE501 Line too long (104 > 100)\n",
                        },
                    },
                }),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit, 0, 0)
            tt = parsed["turns_and_tools"]
            qt = parsed["quality_trace"]
            self.assertEqual(tt["aice_tool_failed"], 0, f"Truncated heredoc splice succeeded (OK ...), must not count as aice error: {tt}")
            self.assertEqual(tt["aice_splice_failed"], 0, f"Splice succeeded before lint failure: {tt}")
            self.assertEqual(qt["verify_cmds_failed"], 1, f"Lint/test failure after splice must count as verify failure: {qt}")


if __name__ == "__main__":
    unittest.main()
