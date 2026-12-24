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

    def test_real_dogfooding_provision_and_pre_tool_use_fallback_and_rewrites(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_dogfood_") as td:
            root = Path(td)
            sibling = root / "sibling_repo"
            sibling.mkdir()
            (sibling / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
            (sibling / "ref.py").write_text("X = 1\n", encoding="utf-8")

            ws = root / "repo"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "app.py").write_text("def hello():\n    return 1\n", encoding="utf-8")
            (ws / "diagram.png").write_bytes(b"\x89PNG\r\n\x1a\n")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta_cli"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)
            self.assertIsNotNone(res.isolated_home)
            self.assertIsNotNone(res.aice_hook_bin)
            self.assertTrue(res.aice_hook_bin.is_file())
            self.assertIsNone(res.pre_tool_use_script)
            self.assertFalse((res.isolated_home / ".aice" / "hooks" / "pre_tool_use.py").exists())
            self.assertFalse(res.aice_mcp_enabled)
            self.assertTrue((ws / "aice.config.json").is_file())
            self.assertTrue((ws / "AGENTS.md").is_file())
            self.assertFalse((ws / "CLAUDE.md").exists(), "default aice enable must not create untracked CLAUDE.md")
            self.assertIn("<!-- AICE:START", (ws / "AGENTS.md").read_text(encoding="utf-8"))
            self.assertGreater(res.rule_card_bpe_cl100k, 20)

            guard = ws / ".agents" / "bench_arm_guard.py"

            def run_obs(tool: str, args: dict, extra_payload: dict | None = None) -> dict:
                env = dict(os.environ)
                env["AICE_BENCH_ARM"] = "gemini_aice_cli"
                env["AICE_BENCH_AUDIT_LOG"] = str(res.audit_log_path)
                env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
                env["AICE_AGENT_HOME"] = str(res.isolated_home)
                env["AICE_HOOK_BIN"] = str(res.aice_hook_bin)
                payload = {"cwd": str(ws), "toolCall": {"name": tool, "args": args}}
                if extra_payload:
                    payload.update(extra_payload)
                proc = subprocess.run(
                    ["python3", str(guard)],
                    input=json.dumps(payload),
                    capture_output=True,
                    text=True,
                    env=env,
                    timeout=10,
                    check=True,
                )
                return json.loads(proc.stdout.strip())

            # 1. Real pre_tool_use.py rewrites `cat src/app.py` -> `AICE_HOOK_ROUTED=1 aice read --full ...`
            rw = run_obs("run_command", {"CommandLine": "cat src/app.py"})
            self.assertEqual(rw["decision"], "allow")
            self.assertIn("AICE_HOOK_ROUTED=1 aice read", rw.get("overwrite", {}).get("CommandLine", ""))

            # 2. Real pre_tool_use.py allows multimodal .png fallback
            fb_png = run_obs("read_file", {"Path": str(ws / "diagram.png")})
            self.assertEqual(fb_png["decision"], "allow")

            # 3. Real pre_tool_use.py allows cross-repo read fallback
            fb_xrepo = run_obs("read_file", {"Path": str(sibling / "ref.py")})
            self.assertEqual(fb_xrepo["decision"], "allow")

            # 4. Real pre_tool_use.py allows read-only subagent fallback
            fb_sub = run_obs(
                "read_file",
                {"Path": str(ws / "src" / "app.py")},
                extra_payload={"agentName": "teamwork_interviewer"},
            )
            self.assertEqual(fb_sub["decision"], "allow")

            # 5. Real pre_tool_use.py blocks new native Gemini tools on workspace text files
            for ntool, nargs in (
                ("replace", {"file_path": str(ws / "src" / "app.py")}),
                ("list_directory", {"path": str(ws / "src")}),
                ("search_file_content", {"path": str(ws / "src")}),
                ("read_many_files", {"paths": [str(ws / "src" / "app.py")]}),
            ):
                blocked = run_obs(ntool, nargs)
                self.assertEqual(blocked["decision"], "deny", f"Expected deny for {ntool}")

            # 6. Cross-surface isolation: CLI arm blocks aice MCP
            mcp_blk = run_obs("call_mcp_tool", {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {}})
            self.assertEqual(mcp_blk["decision"], "deny")

            # Verify routing.jsonl captured fallback + hook_routed + hook_blocked
            r_lines = [json.loads(x) for x in res.routing_telemetry_path.read_text(encoding="utf-8").splitlines() if x.strip()]
            reasons = {x.get("reason") for x in r_lines if x.get("routing") == "fallback"}
            self.assertTrue({"multimodal_or_binary", "cross_repo_read", "subagent_no_aice"}.issubset(reasons), reasons)

    def test_untracked_only_claude_md_exclusion_and_oracle_diff_audit(self) -> None:
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import oracle  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_claude_track_") as td:
            root = Path(td)
            # Case A: Fresh repo where CLAUDE.md is NOT tracked in HEAD
            ws_untracked = root / "untracked_repo"
            ws_untracked.mkdir()
            (ws_untracked / "main.py").write_text("print(1)\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws_untracked, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws_untracked, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws_untracked, check=True)
            subprocess.run(["git", "add", "."], cwd=ws_untracked, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws_untracked, check=True)

            arms.provision_arm_workspace(ws_untracked, root / "m_u", "gemini_aice_cli", bpe, aice_bin=aice_bin)
            self.assertFalse((ws_untracked / "CLAUDE.md").exists(), "default enable must not create untracked CLAUDE.md")
            self.assertEqual(oracle._git_changed_files(ws_untracked), [])
            _, dstats_u = oracle.collect_diff_metrics(ws_untracked)
            self.assertEqual(dstats_u["diff_files_changed"], 0)
            # If an untracked CLAUDE.md IS explicitly created (e.g. via --claude-md), oracle still excludes it cleanly
            subprocess.run([str(aice_bin), "enable", "--claude-md"], cwd=ws_untracked, check=True, capture_output=True)
            self.assertTrue((ws_untracked / "CLAUDE.md").is_file())
            self.assertEqual(oracle._git_changed_files(ws_untracked), [])
            _, dstats_u2 = oracle.collect_diff_metrics(ws_untracked)
            self.assertEqual(dstats_u2["diff_files_changed"], 0)

            # Case B: Fixture where CLAUDE.md IS legitimately tracked in HEAD
            ws_tracked = root / "tracked_repo"
            ws_tracked.mkdir()
            (ws_tracked / "main.py").write_text("print(1)\n", encoding="utf-8")
            (ws_tracked / "CLAUDE.md").write_text("# Project Guide\nKeep tests green.\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws_tracked, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws_tracked, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws_tracked, check=True)
            subprocess.run(["git", "add", "."], cwd=ws_tracked, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws_tracked, check=True)

            arms.provision_arm_workspace(ws_tracked, root / "m_t", "gemini_aice_cli", bpe, aice_bin=aice_bin)
            excl_t = (ws_tracked / ".git" / "info" / "exclude").read_text(encoding="utf-8").splitlines()
            self.assertNotIn("CLAUDE.md", excl_t)
            # Because `aice enable` updated CLAUDE.md or if agent edits CLAUDE.md, oracle MUST report it!
            (ws_tracked / "CLAUDE.md").write_text("# Project Guide\nModified!\n", encoding="utf-8")
            self.assertIn("CLAUDE.md", oracle._git_changed_files(ws_tracked))
            diff_t, dstats_t = oracle.collect_diff_metrics(ws_tracked)
            self.assertIn("CLAUDE.md", diff_t)
            self.assertGreaterEqual(dstats_t["diff_files_changed"], 1)

    def test_driver_handles_hook_routed_env_prefix_compact_iserror_and_new_native_tools(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_drv_r3_") as td:
            p = Path(td)
            audit = p / "audit.jsonl"
            routing = p / "routing.jsonl"
            audit.write_text("", encoding="utf-8")
            routing.write_text(
                "\n".join([
                    json.dumps({"routing": "hook_routed", "tool": "run_command", "reason": "shell_read_rewrite"}),
                    json.dumps({"routing": "fallback", "tool": "read_file", "reason": "multimodal_or_binary"}),
                ]) + "\n",
                encoding="utf-8",
            )
            stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "AICE_HOOK_ROUTED=1 aice read --full src/a.py"},
                            "output": "Command exited with code 0.\n1: x = 1\n",
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "call_mcp_tool",
                        "tool_info": {
                            "name": "call_mcp_tool",
                            "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"path": "src/b.py"}},
                            "output": '{"content":[{"type":"text","text":"bad"}],"isError":true}',
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "read_file",
                        "tool_info": {
                            "name": "read_file",
                            "parameters": {"Path": "/tmp/ws/diagram.png"},
                            "output": "PNG image",
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "replace",
                        "tool_info": {
                            "name": "replace",
                            "parameters": {"file_path": "/tmp/ws/src/a.py"},
                            "output": "Updated",
                        },
                    },
                }),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "usage": {}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(
                stream, "gemini_aice_both", audit, 0, 0, routing_log_path=routing
            )
            su = parsed["surface_usage"]
            tt = parsed["turns_and_tools"]
            rs = parsed["routingStats"]
            self.assertEqual(su["aice_cli_by_subcommand"].get("read"), 1)
            self.assertEqual(tt["aice_tool_failed"], 1, "Compact {\"isError\":true} must be detected")
            self.assertEqual(tt["aice_read_failed"], 1)
            self.assertEqual(su["fallback_file_calls"], 1, "Fallback .png read_file must not be treated as bypass")
            self.assertEqual(su["native_file_calls"], 1, "Non-fallback `replace` must be flagged as native file call")
            self.assertGreaterEqual(tt["isolation_violations"], 1)
            self.assertEqual(rs["directOps"], 0)
            self.assertEqual(rs["hookRoutedOps"], 1)
            self.assertEqual(rs["fallbackOps"], 0)
            self.assertEqual(rs["expectedBypassOps"], 1)
            self.assertEqual(rs["totalFallbackOps"], 1)
            self.assertEqual(rs["fallbackReasons"], {"multimodal_or_binary": 1})

    def test_post_hoc_doctor_gain_analyze_parity_against_stream(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_parity_test_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "app.py").write_text("def add(a, b):\n    return a + b\n", encoding="utf-8")
            (ws / "logo.png").write_bytes(b"\x89PNG\r\n\x1a\n")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # 1. Direct aice read
            r_direct = subprocess.run(
                [str(aice_bin), "read", "--full", "app.py"],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            # 2. Hook-routed command via real observer -> pre_tool_use.py
            hook_in = json.dumps({"cwd": str(ws), "toolCall": {"name": "run_command", "args": {"CommandLine": "cat app.py"}}})
            hook_out = json.loads(
                subprocess.run(
                    ["python3", str(ws / ".agents" / "bench_arm_guard.py")],
                    input=hook_in,
                    env={**iso_env, "AICE_BENCH_ARM": "gemini_aice_cli", "AICE_BENCH_AUDIT_LOG": str(res.audit_log_path)},
                    capture_output=True,
                    text=True,
                    check=True,
                ).stdout
            )
            rewritten = hook_out["overwrite"]["CommandLine"]
            r_routed = subprocess.run(
                ["sh", "-c", rewritten],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            # 3. Multimodal .png fallback via real observer -> pre_tool_use.py
            png_in = json.dumps({"cwd": str(ws), "toolCall": {"name": "read_file", "args": {"Path": str(ws / "logo.png")}}})
            png_out = json.loads(
                subprocess.run(
                    ["python3", str(ws / ".agents" / "bench_arm_guard.py")],
                    input=png_in,
                    env={**iso_env, "AICE_BENCH_ARM": "gemini_aice_cli", "AICE_BENCH_AUDIT_LOG": str(res.audit_log_path)},
                    capture_output=True,
                    text=True,
                    check=True,
                ).stdout
            )
            self.assertEqual(png_out["decision"], "allow")

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice read --full app.py"}, "output": "Command exited with code 0.\n" + r_direct.stdout}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": rewritten}, "output": "Command exited with code 0.\n" + r_routed.stdout}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "read_file", "tool_info": {"name": "read_file", "parameters": {"Path": str(ws / "logo.png")}, "output": "PNG"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "11111111-2222-4333-8444-555555555555", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws,
                aice_bin,
                res.telemetry_dir,
                tdir,
                parsed,
                isolated_home=res.isolated_home,
            )
            self.assertTrue(rep["parity_ok"], f"Expected 1:1 parity, got mismatches: {rep}")
            self.assertGreaterEqual(rep["analyze_session_count"], 1)
            self.assertEqual(rep["gain_routing_stats"]["directOps"], 1)
            self.assertEqual(rep["gain_routing_stats"]["hookRoutedOps"], 1)
            self.assertEqual(rep["gain_routing_stats"]["fallbackOps"], 0)
            self.assertEqual(rep["gain_routing_stats"]["expectedBypassOps"], 1)
            self.assertEqual(rep["gain_routing_stats"]["totalFallbackOps"], 1)
            self.assertEqual(rep["unlogged_bypasses"], 0)

            # Negative check: an unlogged native file bypass MUST fail parity!
            bad_parsed = json.loads(json.dumps(parsed))
            bad_parsed["surface_usage"]["native_file_calls"] = 1
            bad_rep = parity.verify_post_hoc_parity(
                ws,
                aice_bin,
                res.telemetry_dir,
                tdir,
                bad_parsed,
                isolated_home=res.isolated_home,
            )
            self.assertFalse(bad_rep["parity_ok"], "Unlogged bypass MUST fail post-hoc parity")

    def test_hook_blocked_attempt_keeps_zero_executed_bypasses_and_passes_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_hook_blk_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "app.py").write_text("def add(a, b):\n    return a + b\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            obs_env = {**iso_env, "AICE_BENCH_ARM": "gemini_aice_cli", "AICE_BENCH_AUDIT_LOG": str(res.audit_log_path)}

            # 1. Direct aice read
            r_direct = subprocess.run(
                [str(aice_bin), "read", "--full", "app.py"],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )

            # 2. Blocked shell write bypass (redirecting into governed app.py) -> hook_blocked, NEVER executed!
            py_cmd = "echo 'x = 1' > app.py"
            py_hook = json.loads(
                subprocess.run(
                    ["python3", str(ws / ".agents" / "bench_arm_guard.py")],
                    input=json.dumps({"cwd": str(ws), "toolCall": {"name": "run_command", "args": {"CommandLine": py_cmd}}}),
                    env=obs_env,
                    capture_output=True,
                    text=True,
                    check=True,
                ).stdout
            )
            self.assertEqual(py_hook["decision"], "deny")

            # 3. Blocked native file tool (`replace`) -> hook_blocked, NEVER executed!
            rep_hook = json.loads(
                subprocess.run(
                    ["python3", str(ws / ".agents" / "bench_arm_guard.py")],
                    input=json.dumps({"cwd": str(ws), "toolCall": {"name": "replace", "args": {"file_path": str(ws / "app.py")}}}),
                    env=obs_env,
                    capture_output=True,
                    text=True,
                    check=True,
                ).stdout
            )
            self.assertEqual(rep_hook["decision"], "deny")

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice read --full app.py"}, "output": "Command exited with code 0.\n" + r_direct.stdout}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "ERROR", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": py_cmd}, "error": {"message": py_hook["reason"]}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "ERROR", "tool_name": "replace", "tool_info": {"name": "replace", "parameters": {"file_path": str(ws / "app.py")}, "error": {"message": rep_hook["reason"]}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "22222222-3333-4444-8555-666666666666", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            su = parsed["surface_usage"]
            tt = parsed["turns_and_tools"]
            rs = parsed["routingStats"]
            self.assertEqual(su["shell_file_bypasses"], 0, f"Hook-blocked attempt must NOT count as executed shell bypass: {su}")
            self.assertEqual(su["native_file_calls"], 0, f"Hook-blocked native call must NOT count as executed bypass: {su}")
            self.assertEqual(su["hook_blocked_calls"], 2)
            self.assertEqual(tt["isolation_violations"], 2, "Blocked attempts MUST still be reported in isolation_violations")
            self.assertEqual(rs["hookBlockedOps"], 2)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws,
                aice_bin,
                res.telemetry_dir,
                tdir,
                parsed,
                isolated_home=res.isolated_home,
            )
            self.assertTrue(rep["parity_ok"], f"Hook-blocked calls must pass 1:1 parity: {rep}")
            self.assertEqual(rep["unlogged_bypasses"], 0)
            self.assertEqual(rep["gain_routing_stats"]["hookBlockedOps"], 2)

            # Negative check: an unblocked (decision=allow) executed shell bypass MUST count & fail parity!
            escaped_audit = root / "escaped_audit.jsonl"
            escaped_audit.write_text(
                json.dumps({
                    "arm": "gemini_aice_cli",
                    "tool": "run_command",
                    "is_aice_mcp": False,
                    "is_aice_cli": False,
                    "is_rtk_cli": False,
                    "is_shell_file_bypass": True,
                    "hook_blocked": False,
                    "rtk_rewritten": False,
                    "hook_routed": False,
                    "routing": "",
                    "fallback_reason": "",
                    "command": "cat app.py",
                    "decision": "allow",
                    "reason": "",
                }) + "\n",
                encoding="utf-8",
            )
            bad_parsed = gemini_driver.parse_stream_and_audit(
                stream_lines[:1] + stream_lines[-2:],
                "gemini_aice_cli",
                escaped_audit,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(bad_parsed["surface_usage"]["shell_file_bypasses"], 1)
            self.assertGreaterEqual(bad_parsed["turns_and_tools"]["isolation_violations"], 1)
            bad_rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, bad_parsed, isolated_home=res.isolated_home
            )
            self.assertFalse(bad_rep["parity_ok"])
            self.assertEqual(bad_rep["unlogged_bypasses"], 1)

    def test_isolated_home_install_upgrade_and_uninstall_hygiene(self) -> None:
        import os  # noqa: PLC0415

        import config  # noqa: PLC0415

        repo_root = config.REPO_ROOT
        install_sh = repo_root / "install.sh"
        uninstall_sh = repo_root / "uninstall.sh"
        self.assertTrue(install_sh.is_file() and uninstall_sh.is_file())

        with tempfile.TemporaryDirectory(prefix="aice_inst_hygiene_") as td:
            root = Path(td)
            iso_home = root / "home"
            proj_dir = root / "projects" / "sample_proj"
            iso_home.mkdir(parents=True)
            proj_dir.mkdir(parents=True)
            (proj_dir / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")

            # Seed legacy agent state before `./install.sh -u`
            (iso_home / ".gemini" / "config").mkdir(parents=True)
            (iso_home / ".gemini" / "config" / "hooks.json").write_text(
                json.dumps({
                    "aice-guard": {
                        "PreToolUse": [{
                            "matcher": ".*",
                            "hooks": [{"type": "command", "command": f"python3 {iso_home}/.aice/hooks/pre_tool_use.py --hook=nudge", "timeout": 5}],
                        }]
                    }
                }),
                encoding="utf-8",
            )
            (iso_home / ".aice" / "hooks").mkdir(parents=True)
            (iso_home / ".aice" / "hooks" / "pre_tool_use.py").write_text("# stale v0.0.1\n", encoding="utf-8")
            (iso_home / ".claude").mkdir(parents=True)
            (iso_home / ".claude" / "settings.json").write_text(
                json.dumps({
                    "hooks": {
                        "PreToolUse": [{
                            "matcher": ".*",
                            "hooks": [{"type": "command", "command": f"python3 {iso_home}/.aice/hooks/pre_tool_use.py --hook=strict"}],
                        }]
                    }
                }),
                encoding="utf-8",
            )
            (iso_home / ".config" / "opencode").mkdir(parents=True)
            (iso_home / ".config" / "opencode" / "opencode.json").write_text(
                json.dumps({"mcpServers": {"aice": {"command": "aice", "args": ["mcp"]}}}),
                encoding="utf-8",
            )

            env = dict(os.environ)
            real_home = Path.home()
            env.setdefault("CARGO_HOME", str(real_home / ".cargo"))
            env.setdefault("RUSTUP_HOME", str(real_home / ".rustup"))
            env.setdefault("CARGO_TARGET_DIR", str(real_home / ".cache" / "cargo-target"))
            env["HOME"] = str(iso_home)
            env["AICE_AGENT_HOME"] = str(iso_home)
            env["AICE_HOME"] = str(iso_home / ".aice")
            env.pop("CLAUDE_CONFIG_DIR", None)
            env.pop("ANTIGRAVITY_APP_DATA_DIR", None)

            inst = subprocess.run(
                ["bash", str(install_sh), "-u", "--no-update", "-y", "--no-cheatsheet"],
                cwd=repo_root,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(inst.returncode, 0, f"install.sh failed:\n{inst.stdout}\n{inst.stderr}")
            self.assertTrue((iso_home / ".local" / "bin" / "aice").is_file())

            # Legacy --hook=nudge / --hook=strict MUST be migrated to pure-Rust `agents hook --hook=active` and stale pre_tool_use.py deleted
            agy_hooks_after = (iso_home / ".gemini" / "config" / "hooks.json").read_text(encoding="utf-8")
            claude_set_after = (iso_home / ".claude" / "settings.json").read_text(encoding="utf-8")
            self.assertNotIn("--hook=nudge", agy_hooks_after)
            self.assertNotIn("--hook=strict", claude_set_after)
            self.assertNotIn("pre_tool_use.py", agy_hooks_after)
            self.assertNotIn("pre_tool_use.py", claude_set_after)
            self.assertIn("agents hook --hook=active", agy_hooks_after)
            self.assertIn("agents hook --hook=active", claude_set_after)
            self.assertFalse((iso_home / ".aice" / "hooks" / "pre_tool_use.py").exists())

            # OpenCode config MUST use `"mcp"`, NOT invalid `"mcpServers"`
            oc_cfg = json.loads((iso_home / ".config" / "opencode" / "opencode.json").read_text(encoding="utf-8"))
            self.assertIn("aice", oc_cfg.get("mcp", {}))
            self.assertNotIn("mcpServers", oc_cfg)

            # Now run uninstall.sh in isolated HOME and verify ZERO stale hooks/entries/configs remain!
            uninst = subprocess.run(
                ["bash", str(uninstall_sh), "-y", "--projects-dir", str(root / "projects")],
                cwd=repo_root,
                env={**env, "PATH": f"{iso_home / '.local' / 'bin'}:{env.get('PATH', '')}"},
                capture_output=True,
                text=True,
                timeout=60,
            )
            self.assertEqual(uninst.returncode, 0, f"uninstall.sh failed:\n{uninst.stdout}\n{uninst.stderr}")
            self.assertFalse((iso_home / ".local" / "bin" / "aice").exists())
            self.assertFalse((iso_home / ".aice").exists())
            self.assertFalse((proj_dir / "aice.config.json").exists())
            agy_hooks_uninst = (iso_home / ".gemini" / "config" / "hooks.json").read_text(encoding="utf-8")
            claude_set_uninst = (iso_home / ".claude" / "settings.json").read_text(encoding="utf-8")
            self.assertNotIn("pre_tool_use.py", agy_hooks_uninst)
            self.assertNotIn("agents hook", agy_hooks_uninst)
            self.assertNotIn("pre_tool_use.py", claude_set_uninst)
            self.assertNotIn("agents hook", claude_set_uninst)
            oc_after = json.loads((iso_home / ".config" / "opencode" / "opencode.json").read_text(encoding="utf-8"))
            self.assertNotIn("aice", oc_after.get("mcp", {}))
            self.assertNotIn("aice", oc_after.get("mcpServers", {}))

    def test_install_sh_sync_projects_reports_22kb_skips_force_and_config_variants(self) -> None:
        import os  # noqa: PLC0415

        import config  # noqa: PLC0415

        repo_root = config.REPO_ROOT
        install_sh = repo_root / "install.sh"
        with tempfile.TemporaryDirectory(prefix="aice_sync_proj_") as td:
            root = Path(td)
            iso_home = root / "home"
            dev_dir = root / "dev"
            (iso_home / ".gemini" / "antigravity" / "mcp" / "aice").mkdir(parents=True)
            # Legacy residue tools.json in Antigravity IDE mcp dir must be pruned
            (iso_home / ".gemini" / "antigravity" / "mcp" / "aice" / "tools.json").write_text("{}\n", encoding="utf-8")

            # 1. Standard enabled repo
            p_ok = dev_dir / "proj_ok"
            p_ok.mkdir(parents=True)
            (p_ok / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
            (p_ok / "AGENTS.md").write_text("# OK\n", encoding="utf-8")

            # 2. >22KB AGENTS.md without existing AICE directive (MUST be reported skipped without --force)
            p_big = dev_dir / "proj_big"
            p_big.mkdir(parents=True)
            (p_big / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
            big_text = "# Big Repo\n\n" + ("rule line body\n" * 1700)
            self.assertGreater(len(big_text), 22_000)
            (p_big / "AGENTS.md").write_text(big_text, encoding="utf-8")

            # 3. .aicerc repo
            p_rc = dev_dir / "proj_aicerc"
            p_rc.mkdir(parents=True)
            (p_rc / ".aicerc").write_text('{"enabled": true, "mode": "cli"}\n', encoding="utf-8")
            (p_rc / "AGENTS.md").write_text("# RC\n", encoding="utf-8")

            # 4. package.json["aice"] repo
            p_pkg = dev_dir / "proj_pkg"
            p_pkg.mkdir(parents=True)
            (p_pkg / "package.json").write_text('{"name": "demo", "aice": {"enabled": true}}\n', encoding="utf-8")
            (p_pkg / "AGENTS.md").write_text("# Pkg\n", encoding="utf-8")

            # 5. Disabled repo with stale marker
            p_dis = dev_dir / "proj_dis"
            p_dis.mkdir(parents=True)
            (p_dis / "aice.config.json").write_text('{"enabled": false}\n', encoding="utf-8")
            (p_dis / "AGENTS.md").write_text(
                "# Dis\n\n<!-- AICE:START v0.9.10 -->\nold\n<!-- AICE:END -->\n\nKeep.\n",
                encoding="utf-8",
            )

            env = dict(os.environ)
            real_home = Path.home()
            env.setdefault("CARGO_HOME", str(real_home / ".cargo"))
            env.setdefault("RUSTUP_HOME", str(real_home / ".rustup"))
            env.setdefault("CARGO_TARGET_DIR", str(real_home / ".cache" / "cargo-target"))
            env["HOME"] = str(iso_home)
            env["AICE_AGENT_HOME"] = str(iso_home)
            env["AICE_HOME"] = str(iso_home / ".aice")
            env.pop("CLAUDE_CONFIG_DIR", None)
            env.pop("ANTIGRAVITY_APP_DATA_DIR", None)

            # Pass 1: without --force -> proj_big skipped & reported explicitly; .aicerc + package.json["aice"] synced
            r1 = subprocess.run(
                ["bash", str(install_sh), "--no-update", "-y", "--no-cheatsheet", "--sync-projects", str(dev_dir)],
                cwd=repo_root,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(r1.returncode, 0, f"install.sh pass 1 failed:\n{r1.stdout}\n{r1.stderr}")
            combined1 = r1.stdout + "\n" + r1.stderr
            self.assertIn("proj_big", combined1, f"skipped >22KB repo must be reported explicitly:\n{combined1}")
            self.assertIn("1 AGENTS.md skipped", combined1, f"skipped count must be explicit:\n{combined1}")
            self.assertEqual((p_big / "AGENTS.md").read_text(encoding="utf-8"), big_text)
            self.assertIn("<!-- AICE:START", (p_ok / "AGENTS.md").read_text(encoding="utf-8"))
            self.assertIn("<!-- AICE:START", (p_rc / "AGENTS.md").read_text(encoding="utf-8"))
            self.assertIn("<!-- AICE:START", (p_pkg / "AGENTS.md").read_text(encoding="utf-8"))
            self.assertNotIn("<!-- AICE:START", (p_dis / "AGENTS.md").read_text(encoding="utf-8"))
            self.assertFalse((p_ok / "CLAUDE.md").exists(), "sync must not create untracked CLAUDE.md")
            self.assertFalse(
                (iso_home / ".gemini" / "antigravity" / "mcp" / "aice" / "tools.json").exists(),
                "legacy extra tools.json must be pruned from Antigravity mcp/aice/",
            )

            # Pass 2: with --force -> proj_big is injected cleanly preserving 100% of body
            r2 = subprocess.run(
                [
                    "bash",
                    str(install_sh),
                    "--no-update",
                    "-y",
                    "--no-cheatsheet",
                    "--sync-projects",
                    str(dev_dir),
                    "--force",
                ],
                cwd=repo_root,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(r2.returncode, 0, f"install.sh --force failed:\n{r2.stdout}\n{r2.stderr}")
            combined2 = r2.stdout + "\n" + r2.stderr
            self.assertIn("0 AGENTS.md skipped", combined2, f"expected 0 skipped with --force:\n{combined2}")
            big_after = (p_big / "AGENTS.md").read_text(encoding="utf-8")
            self.assertIn("<!-- AICE:START", big_after)
            self.assertIn("rule line body\n" * 1700, big_after)

    def test_stream_truncation_and_chained_verify_partial_pass_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_trunc_verify_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            pad = "\n".join(f"    # padding comment line {i:02d} to push heredoc past 1000 chars" for i in range(18))
            (ws / "app.py").write_text(f"def add(a, b):\n{pad}\n    return a - b\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # 1. Partial-pass chained `aice verify A && aice verify B`:
            #    A succeeds (>10 lines -> compacted `PASS (...)` & logs to gains.jsonl), B fails -> shell exit=1.
            partial_cmd = (
                'aice verify "python3 -c \'print(\\"\\\\n\\".join(f\\"test_{i} ... ok\\" for i in range(12)))\'"'
                ' && aice verify "python3 -c \'import sys; print(\\"boom\\"); sys.exit(1)\'"'
            )
            r_partial = subprocess.run(
                ["sh", "-c", partial_cmd],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(r_partial.returncode, 0)

            # 2. >1000-char `aice splice --stdin << 'EOF' ...` followed by `aice verify A && aice verify B`:
            #    Simulate agy `stream.jsonl` truncating CommandLine at 1000 chars (`…`) BEFORE `EOF\naice verify ...`,
            #    while real `transcript.jsonl` preserves the full double-encoded JSON CommandLine.
            splice_cmd = (
                "aice splice --stdin << 'EOF'\n"
                "=== app.py ===\n"
                "<<<\n"
                f"{pad}\n"
                "    return a - b\n"
                "===\n"
                f"{pad}\n"
                "    return a + b\n"
                ">>>\n"
                "EOF\n"
                'aice verify "python3 -c \'print(456)\'" && aice verify "python3 -c \'print(789)\'"'
            )
            self.assertGreater(len(splice_cmd), 1100)
            r_splice = subprocess.run(
                ["sh", "-c", splice_cmd],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            trunc_stream_cmd = splice_cmd[:999] + "…"

            conv_id = "33333333-4444-4444-8555-666666666666"
            app_dir = root / "agy_app"
            tr_path = app_dir / "brain" / conv_id / ".system_generated" / "logs" / "transcript.jsonl"
            tr_path.parent.mkdir(parents=True, exist_ok=True)
            tr_records = [
                {
                    "step_index": 0,
                    "source": "SYSTEM",
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "content": f"Active Workspaces:\n- {ws}\n",
                },
                {
                    "step_index": 1,
                    "source": "MODEL",
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps(partial_cmd)}},
                        {"name": "run_command", "args": {"CommandLine": json.dumps(splice_cmd)}},
                    ],
                },
            ]
            tr_path.write_text("\n".join(json.dumps(x) for x in tr_records) + "\n", encoding="utf-8")

            stream_lines = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": partial_cmd},
                            "output": f"Command exited with code {r_partial.returncode}.\n{r_partial.stdout}{r_partial.stderr}",
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": trunc_stream_cmd},
                            "output": f"Command exited with code 0.\n{r_splice.stdout}{r_splice.stderr}",
                        },
                    },
                }),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": conv_id, "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
                transcript_jsonl_path=tr_path,
            )
            su = parsed["surface_usage"]
            tt = parsed["turns_and_tools"]
            rs = parsed["routingStats"]
            self.assertEqual(su["aice_cli_by_subcommand"], {"splice": 1, "verify": 4})
            self.assertEqual(tt["aice_tool_failed"], 0)
            self.assertEqual(rs["directOps"], 4)  # 1 passing verify + 1 splice + 2 passing verifies

            old_app_dir = os.environ.get("ANTIGRAVITY_APP_DATA_DIR")
            os.environ["ANTIGRAVITY_APP_DATA_DIR"] = str(app_dir)
            try:
                tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, conv_id)
            finally:
                if old_app_dir is None:
                    os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                else:
                    os.environ["ANTIGRAVITY_APP_DATA_DIR"] = old_app_dir

            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Expected 1:1 parity across truncated stream + partial verify, got: {rep}")
            self.assertEqual(rep["mismatches"], [])
            self.assertEqual(rep["analyze_transcript_summary"]["aiceToolCalls"], 5)
            self.assertEqual(rep["gain_routing_stats"]["directOps"], 4)

    def test_doubly_truncated_heredoc_in_stream_and_transcript_passes_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_dbl_trunc_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            pad = "\n".join(f"    # large payload line {i:03d} to exceed 4KB transcript cutoff" for i in range(95))
            (ws / "app.py").write_text(f"def mul(a, b):\n{pad}\n    return a + b\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            splice_cmd = (
                "aice splice --stdin << 'EOF'\n"
                "=== app.py ===\n"
                "<<<\n"
                f"{pad}\n"
                "    return a + b\n"
                "===\n"
                f"{pad}\n"
                "    return a * b\n"
                ">>>\n"
                "EOF\n"
                'aice verify "python3 -c \'print(\\"\\\\n\\".join(f\\"test_{i} ... ok\\" for i in range(12)))\'"'
                ' && aice verify "python3 -c \'print(\\"All checks passed!\\")\'"'
            )
            self.assertGreater(len(splice_cmd), 6000)
            r_splice = subprocess.run(
                ["sh", "-c", splice_cmd],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            trunc_stream_cmd = splice_cmd[:512] + "…"
            # Simulate agy's transcript.jsonl truncating a >4KB double-encoded JSON CommandLine before EOF\naice verify...
            json_full = json.dumps(splice_cmd)
            omitted_bytes = len(json_full) - 1800
            trunc_transcript_cmd = f"{json_full[:1800]}\n<truncated {omitted_bytes} bytes>"

            conv_id = "44444444-5555-4666-8777-888888888888"
            app_dir = root / "agy_app"
            tr_path = app_dir / "brain" / conv_id / ".system_generated" / "logs" / "transcript.jsonl"
            tr_path.parent.mkdir(parents=True, exist_ok=True)
            tr_records = [
                {
                    "step_index": 0,
                    "source": "SYSTEM",
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "content": f"Active Workspaces:\n- {ws}\n",
                },
                {
                    "step_index": 1,
                    "source": "MODEL",
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": trunc_transcript_cmd}},
                    ],
                },
            ]
            tr_path.write_text("\n".join(json.dumps(x) for x in tr_records) + "\n", encoding="utf-8")

            stream_lines = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": trunc_stream_cmd},
                            "output": f"Command exited with code 0.\n{r_splice.stdout}{r_splice.stderr}",
                        },
                    },
                }),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": conv_id, "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
                transcript_jsonl_path=tr_path,
            )
            su = parsed["surface_usage"]
            rs = parsed["routingStats"]
            self.assertEqual(su["aice_cli_by_subcommand"], {"splice": 1, "verify": 2})
            self.assertEqual(su["inferred_truncated_verifies"], 2)
            self.assertEqual(rs["directOps"], 3)

            old_app_dir = os.environ.get("ANTIGRAVITY_APP_DATA_DIR")
            os.environ["ANTIGRAVITY_APP_DATA_DIR"] = str(app_dir)
            try:
                tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, conv_id)
            finally:
                if old_app_dir is None:
                    os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                else:
                    os.environ["ANTIGRAVITY_APP_DATA_DIR"] = old_app_dir

            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Doubly-truncated heredoc MUST pass parity: {rep}")
            self.assertEqual(rep["mismatches"], [])
            self.assertEqual(rep["analyze_transcript_summary"]["aiceToolCalls"], 1)
            self.assertEqual(rep["gain_routing_stats"]["directOps"], 3)

    def test_doubly_truncated_heredoc_with_raw_short_verify_pass_passes_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_dbl_raw_trunc_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            pad = "\n".join(f"    # large payload line {i:03d} to exceed 4KB transcript cutoff" for i in range(95))
            (ws / "app.py").write_text(f"def mul(a, b):\n{pad}\n    return a + b\n", encoding="utf-8")
            (ws / "test_app.py").write_text(
                "import unittest\nfrom app import mul\n\nclass T(unittest.TestCase):\n    def test_mul(self):\n        self.assertEqual(mul(2, 3), 6)\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # <=10 line raw pass-through (`Ran 1 test in ...` without `PASS (...):` banner) after doubly-truncated splice
            splice_cmd = (
                "aice splice --stdin << 'EOF'\n"
                "=== app.py ===\n"
                "<<<\n"
                f"{pad}\n"
                "    return a + b\n"
                "===\n"
                f"{pad}\n"
                "    return a * b\n"
                ">>>\n"
                "EOF\n"
                'aice verify "python3 -m unittest test_app.py"'
            )
            self.assertGreater(len(splice_cmd), 6000)
            r_splice = subprocess.run(
                ["sh", "-c", splice_cmd],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            # Confirm raw pass output has no PASS (...) banner, matching verify_fmt.rs <=10-line raw pass-through
            combined_out = f"{r_splice.stdout}{r_splice.stderr}"
            self.assertNotIn("PASS (", combined_out)
            self.assertIn("Ran 1 test in ", combined_out)

            trunc_stream_cmd = splice_cmd[:512] + "…"
            json_full = json.dumps(splice_cmd)
            trunc_transcript_cmd = f"{json_full[:1800]}\n<truncated {len(json_full) - 1800} bytes>"

            conv_id = "55555555-6666-4777-8888-999999999999"
            app_dir = root / "agy_app"
            tr_path = app_dir / "brain" / conv_id / ".system_generated" / "logs" / "transcript.jsonl"
            tr_path.parent.mkdir(parents=True, exist_ok=True)
            tr_path.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE", "content": f"Active Workspaces:\n- {ws}\n"}),
                    json.dumps({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "run_command", "args": {"CommandLine": trunc_transcript_cmd}}]}),
                ]) + "\n",
                encoding="utf-8",
            )

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": trunc_stream_cmd}, "output": f"Command exited with code 0.\n{combined_out}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": conv_id, "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
                transcript_jsonl_path=tr_path,
            )
            self.assertEqual(parsed["surface_usage"]["aice_cli_by_subcommand"], {"splice": 1, "verify": 1})
            self.assertEqual(parsed["surface_usage"]["inferred_truncated_verifies"], 1)
            self.assertEqual(parsed["routingStats"]["directOps"], 2)

            old_app_dir = os.environ.get("ANTIGRAVITY_APP_DATA_DIR")
            os.environ["ANTIGRAVITY_APP_DATA_DIR"] = str(app_dir)
            try:
                tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, conv_id)
            finally:
                if old_app_dir is None:
                    os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                else:
                    os.environ["ANTIGRAVITY_APP_DATA_DIR"] = old_app_dir

            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Raw <=10-line verify after doubly-truncated splice MUST pass parity: {rep}")
            self.assertEqual(rep["mismatches"], [])
            self.assertEqual(rep["gain_routing_stats"]["directOps"], 2)

    def test_host_unknown_tool_direct_aice_call_does_not_inflate_server_aice_errors(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_host_unknown_tool_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "app.py").write_text("def f():\n    return 1\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_mcp", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # Real aice read (writes 1 entry to gains.jsonl; errors.jsonl has 0 errors)
            r_ok = subprocess.run(
                [str(aice_bin), "read", "--full", "app.py"],
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )

            # Simulate agy hallucinating direct `aice_read` rejected by host (`unknown tool:` & `INVALID`), never hitting aice mcp!
            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "ERROR", "tool_name": "aice_read", "tool_info": {"name": "aice_read", "parameters": {"full": True, "paths": ["app.py"]}, "error": {"type": "TOOL_ERROR", "message": 'unknown tool: "aice_read" — check spelling'}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "INVALID", "tool_name": "aice_splice", "tool_info": {"name": "aice_splice", "parameters": {"code": "x"}, "error": {"message": "invalid direct tool call"}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"full": True, "path": "app.py"}}, "output": r_ok.stdout}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "66666666-7777-4888-8999-aaaaaaaaaaaa", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_mcp",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            tt = parsed["turns_and_tools"]
            self.assertEqual(tt["host_tool_call_errors"], 2)
            self.assertEqual(tt["aice_tool_failed"], 0)
            self.assertEqual(tt["tool_calls_failed"], 2)
            self.assertEqual(tt["retry_turns"], 1)
            self.assertEqual(parsed["routingStats"]["directOps"], 1)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Host unknown-tool rejections must pass parity cleanly: {rep}")
            self.assertEqual(rep["mismatches"], [])

    def test_invalid_call_mcp_tool_name_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_mcp_unknown_tool_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "app.py").write_text("def f():\n    return 1\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_mcp", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # Real aice mcp session: 1 bad tools/call ("call_mcp_tool") + 1 valid aice_read
            mcp_reqs = "\n".join([
                json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}),
                json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "call_mcp_tool", "arguments": {}}}),
                json.dumps({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "aice_read", "arguments": {"path": "app.py"}}}),
            ]) + "\n"
            r_mcp = subprocess.run(
                [str(aice_bin), "mcp"],
                input=mcp_reqs,
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            mcp_resps = {json.loads(ln)["id"]: json.loads(ln) for ln in r_mcp.stdout.splitlines() if ln.strip().startswith("{")}
            bad_out = json.dumps(mcp_resps[2].get("result", {}))
            ok_out = json.dumps(mcp_resps[3].get("result", {}))

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "call_mcp_tool", "Arguments": {}}, "output": bad_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"full": True, "path": "app.py"}}, "output": ok_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "77777777-8888-4999-aaaa-bbbbbbbbbbbb", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_mcp",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(parsed["surface_usage"]["aice_mcp_calls"], 1)
            self.assertEqual(parsed["turns_and_tools"]["aice_tool_failed"], 1)
            self.assertEqual(parsed["routingStats"]["directOps"], 1)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Unknown call_mcp_tool ToolName must pass parity cleanly: {rep}")
            self.assertEqual(rep["mismatches"], [])

    def test_compound_truncated_splice_ok_verify_fail_and_syntax_fail_verify_pass_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_trunc_compound_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            pad = "\n".join(f"def helper_{i}():\n    return {i}\n" for i in range(60))
            (ws / "app.py").write_text(f"{pad}\ndef target():\n    return 1\n", encoding="utf-8")
            (ws / "test_app.py").write_text(
                "import unittest\nfrom app import target\n\nclass T(unittest.TestCase):\n    def test_ok(self):\n        self.assertEqual(target(), 2)\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # Step 1 (HO18__cli__r2 pattern): >1KB splice OK && verify fails with non-banner compile/vet failure
            big_comment_1 = "\n".join(f"# pad {i}" for i in range(60))
            cmd1 = (
                "aice splice --stdin << 'EOF'\n"
                "=== app.py ===\n"
                "<<<\n"
                "def target():\n    return 1\n"
                "===\n"
                f"{big_comment_1}\ndef target():\n    return 2\n"
                ">>>\n"
                "EOF\n"
                "&& true"
            )
            r1_spl = subprocess.run(["sh", "-c", cmd1.replace("&& true", "")], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            out1 = f"Command exited with code 1.\n\nCommand output:\n{r1_spl.stdout}# pkg/vet_compile_err\nvet: app.py:1: syntax\n"

            # Step 2 (HO18__cli__r4 pattern): >1KB splice SyntaxFirewall fail + newline-separated passing verify
            cmd2 = (
                "aice splice --stdin << 'EOF'\n"
                "=== app.py ===\n"
                "<<<\n"
                "def target():\n    return 2\n"
                "===\n"
                f"{big_comment_1}\ndef target(:\n    return 3\n"
                ">>>\n"
                "EOF\n"
                'aice verify "python3 -m unittest test_app.py"'
            )
            r2 = subprocess.run(["sh", "-c", cmd2], cwd=ws, env=iso_env, capture_output=True, text=True)
            self.assertEqual(r2.returncode, 0)
            out2 = f"Command exited with code 0.\n\nCommand output:\n{r2.stdout}{r2.stderr}"

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd1[:300] + "…"}, "output": out1}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd2[:300] + "…"}, "output": out2}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "88888888-9999-4aaa-bbbb-cccccccccccc", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(parsed["routingStats"]["directOps"], 2)
            self.assertEqual(parsed["turns_and_tools"]["aice_splice_failed"], 1)
            self.assertEqual(parsed["turns_and_tools"]["aice_tool_failed"], 1)
            self.assertEqual(parsed["quality_trace"]["verify_cmds_failed"], 1)
            self.assertEqual(parsed["surface_usage"]["inferred_truncated_verifies"], 1)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Truncated compound splice/verify parity failed: {rep}")
            self.assertEqual(rep["mismatches"], [])

    def test_help_version_flags_and_literal_for_loop_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_help_for_loop_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "alpha.py").write_text('def alpha():\n    return "--help"\n', encoding="utf-8")
            (ws / "beta.py").write_text("def beta():\n    return 2\n", encoding="utf-8")
            (ws / "gamma.py").write_text("def gamma():\n    return 3\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # 1. aice find --help (0 gains entries)
            cmd_help = "aice find --help"
            r_help = subprocess.run(["sh", "-c", cmd_help], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)

            # 2. aice search "alpha" alpha.py (real telemetry-logging search)
            cmd_quoted = 'aice search "alpha" alpha.py'
            r_quoted = subprocess.run(["sh", "-c", cmd_quoted], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)

            # 3. Literal shell for loop running aice find 3 times (3 gains entries)
            cmd_loop = 'for s in alpha beta gamma; do echo "=== $s ==="; aice find "$s"; done'
            r_loop = subprocess.run(["sh", "-c", cmd_loop], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)

            # Unit checks on help/version flags vs quoted verify arg & non-literal loops
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands("aice find --help"), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands("aice read -V"), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands('aice verify "pytest -h"'), ["verify"])
            self.assertEqual(
                gemini_driver._extract_aice_telemetry_subcommands(cmd_loop),
                ["find", "find", "find"],
            )
            self.assertEqual(
                gemini_driver._extract_aice_telemetry_subcommands('for s in $LIST; do aice find "$s"; done'),
                ["find"],
            )

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_help}, "output": f"Command exited with code 0.\n{r_help.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_quoted}, "output": f"Command exited with code 0.\n{r_quoted.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_loop}, "output": f"Command exited with code 0.\n{r_loop.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "99999999-aaaa-4bbb-cccc-dddddddddddd", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            # 1 (quoted search) + 3 (loop finds) = 4 directOps (help excluded!)
            self.assertEqual(parsed["routingStats"]["directOps"], 4)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Help flag / literal for-loop parity failed: {rep}")
            self.assertEqual(rep["mismatches"], [])

    def test_both_mode_invalid_aice_find_and_or_fallback_non_telemetry_parity(self) -> None:
        import os  # noqa: PLC0415

        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        with tempfile.TemporaryDirectory(prefix="aice_both_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "app.py").write_text("def run():\n    return 1\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            meta = root / "meta"
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_both", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)

            # 1. Real MCP: Unknown tool `aice_find` (logs error) + valid `aice_read` (logs 1 gain)
            mcp_reqs = "\n".join([
                json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}),
                json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "aice_find", "arguments": {"query": "run"}}}),
                json.dumps({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "aice_read", "arguments": {"path": "src/app.py"}}}),
            ]) + "\n"
            r_mcp = subprocess.run(
                [str(aice_bin), "mcp"],
                input=mcp_reqs,
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            mcp_resps = {json.loads(ln)["id"]: json.loads(ln) for ln in r_mcp.stdout.splitlines() if ln.strip().startswith("{")}
            bad_find_out = json.dumps(mcp_resps[2].get("result", {}))
            ok_read_out = json.dumps(mcp_resps[3].get("result", {}))

            # 2. CLI: `aice find --help || aice status` + `aice find --help || aice find src/` (0 gains!)
            cmd_help_or = "aice find --help || aice status"
            r_help_or = subprocess.run(["sh", "-c", cmd_help_or], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            cmd_help_or_find = "aice find --help || aice find src/"
            r_help_or_find = subprocess.run(["sh", "-c", cmd_help_or_find], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)

            # 3. CLI: `aice map || aice find src/` (unknown subcommand `map` triggers `|| aice find src/`, logging 1 gain)
            cmd_map_or_find = "aice map || aice find src/"
            r_map_or_find = subprocess.run(["sh", "-c", cmd_map_or_find], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)

            # Unit checks on non-telemetry + `--help || ...` short-circuiting
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands("aice status"), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands("aice doctor --json"), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands(cmd_help_or), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands(cmd_help_or_find), [])
            self.assertEqual(gemini_driver._extract_aice_telemetry_subcommands(cmd_map_or_find), ["find"])

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_find", "Arguments": {"query": "run"}}, "output": bad_find_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"path": "src/app.py", "full": True}}, "output": ok_read_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_help_or}, "output": f"Command exited with code 0.\n{r_help_or.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_help_or_find}, "output": f"Command exited with code 0.\n{r_help_or_find.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_map_or_find}, "output": f"Command exited with code 0.\n{r_map_or_find.stderr}{r_map_or_find.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "aaaaaaaa-bbbb-4ccc-dddd-eeeeeeeeeeee", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_both",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            # `aice_mcp_calls` counts `aice_find` + `aice_read` = 2 (matching analyze aiceToolCalls),
            # `aice_tool_failed` counts BOTH `aice_find` (MCP) AND `aice map || aice find src/` (CLI parse error!) = 2,
            # while `directOps` counts only valid `aice_read` + `|| aice find src/` = 2.
            self.assertEqual(parsed["surface_usage"]["aice_mcp_calls"], 2)
            self.assertEqual(parsed["turns_and_tools"]["aice_tool_failed"], 2)
            self.assertEqual(parsed["routingStats"]["directOps"], 2)

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Both-mode aice_find / || fallback parity failed: {rep}")
            self.assertEqual(rep["mismatches"], [])

    def test_runner_honesty_or_errors_host_errors_in_report_and_shell_bypass_detection(self) -> None:
        import arms  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import report  # noqa: PLC0415
        import stats  # noqa: PLC0415

        # 1. `||` CLI parse error MUST be counted in `aice_tool_failed` (never suppressed!)
        with tempfile.TemporaryDirectory(prefix="aice_honesty_or_") as td:
            audit_path = Path(td) / "audit.jsonl"
            audit_path.write_text("", encoding="utf-8")
            stream_or = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read --bogus app.py || aice read app.py"},
                            "output": "Command exited with code 0.\nerror: unknown option '--bogus' for 'read'\ndef f(): return 1\n",
                        },
                    },
                }),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 20, "cache_read_tokens": 0, "output_tokens": 5}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "11111111-2222-4333-8444-555555555555", "usage": {"input_tokens": 20, "cache_read_tokens": 0, "output_tokens": 5}}}),
            ]
            parsed_or = gemini_driver.parse_stream_and_audit(stream_or, "gemini_aice_cli", audit_path, 100, 0)
            self.assertEqual(
                parsed_or["turns_and_tools"]["aice_tool_failed"],
                1,
                "CLI parse error before || MUST NOT be suppressed",
            )
            self.assertEqual(parsed_or["routingStats"]["directOps"], 1)

            # 2. `host_tool_call_errors` MUST be surfaced in REPORT.md and prevent Claim 3 PROVEN
            def _mk_row(arm: str, host_errs: int) -> dict:
                return {
                    "provenance": {
                        "tier": "C",
                        "case_id": "HO99_fake",
                        "arm": arm,
                        "repeat_idx": 1,
                        "git_commit": "abc123",
                        "git_dirty": False,
                        "aice_binary_sha256": "deadbeef" * 8,
                        "model": "gemini-4-hydrogen-medium",
                    },
                    "status": "PASS",
                    "correctness": {"compiler_ok": True, "tests_passed": 1, "tests_total": 1, "silent_corruptions": 0, "rollback_ok": True, "passthrough_count": 0},
                    "provider_usage": {"uncached_input_tokens": 1000, "cache_read_tokens": 0, "output_tokens": 100, "thinking_tokens": 0, "total_tokens": 1100, "billable_quota_Q": 1400.0},
                    "turns_and_tools": {
                        "llm_turns": 3,
                        "tool_calls_total": 4,
                        "tool_calls_failed": host_errs,
                        "aice_tool_failed": 0,
                        "host_tool_call_errors": host_errs,
                        "aice_splice_calls": 1,
                        "aice_splice_failed": 0,
                        "aice_read_failed": 0,
                        "native_tool_failed": 0,
                        "shell_cmd_failed": 0,
                        "retry_turns": 1 if host_errs else 0,
                        "aice_retry_turns": 1 if host_errs else 0,
                        "isolation_violations": 0,
                    },
                    "surface_usage": {
                        "aice_mcp_calls": 2,
                        "aice_mcp_by_tool": {"aice_read": 2},
                        "aice_cli_calls": 0,
                        "aice_cli_by_subcommand": {},
                        "rtk_shell_calls": 0,
                        "mcp_schema_reads": 0,
                        "native_file_calls": 0,
                        "aice_mcp_share_pct": 100.0,
                        "aice_cli_share_pct": 0.0,
                    },
                    "timing": {"wall_ms": 1000.0, "oracle_ms": 50.0},
                    "quality": {"lint_ok": True, "lint_warnings": 0, "first_try_verify_ok": True, "hidden_tests_passed": 1, "hidden_tests_total": 1, "diff_churn_loc": 5, "syntax_firewall_blocks": 0},
                }

            raw_jsonl = Path(td) / "raw_runs.jsonl"
            rows = [_mk_row("gemini_native", 0), _mk_row("gemini_aice_mcp", 2)]
            raw_jsonl.write_text("\n".join(json.dumps(r) for r in rows) + "\n", encoding="utf-8")
            out_md = Path(td) / "REPORT.md"
            md = report.generate_report(raw_jsonl, {"git_commit": "abc123", "git_dirty": False, "aice_version": "0.9.60", "aice_binary_sha256": "deadbeef" * 8}, out_md)
            self.assertIn("Host Tool Err", md, "REPORT.md Section 4 must expose Host Tool Err column")
            self.assertIn("host=2", md, "REPORT.md Scorecard must surface host_tool_call_errors")
            self.assertIn("0 (0/2)", md, "REPORT.md tables must surface host_tool_call_errors")

            by_case = {"HO99_fake": {"gemini_native": [rows[0]], "gemini_aice_mcp": [rows[1]]}}
            claims = dict((c, v) for c, v, _ in stats.evaluate_seven_claims(rows, by_case, "gemini_aice_mcp", "gemini_native"))
            self.assertNotEqual(claims["3. Zero AICE Errors"], "PROVEN", "host_tool_call_errors > 0 must prevent Claim 3 PROVEN")

        # 3. `AICE_OBSERVER_SCRIPT` & `ARM_GUARD_SCRIPT` must have no duplicate SHELL_BYPASS_BINS
        #    and `_is_executed_shell_bypass` must catch python3 -c / node -e / > / >> / multi-line bypasses
        self.assertEqual(arms.ARM_GUARD_SCRIPT.count("SHELL_BYPASS_BINS ="), 1, "Duplicate SHELL_BYPASS_BINS in ARM_GUARD_SCRIPT")
        self.assertEqual(arms.ARM_GUARD_SCRIPT.count("ENV_PREFIX_RE ="), 1, "Duplicate ENV_PREFIX_RE in ARM_GUARD_SCRIPT")
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)
        fn = obs_ns["_is_executed_shell_bypass"]
        for bad_cmd in [
            'python3 -c \'open("src/app.py", "w").write("x")\'',
            'node -e "require(\'fs\').writeFileSync(\'src/a.js\', \'1\')"',
            'echo "hack" > src/app.py',
            'printf "line\\n" >> src/app.py',
            'echo start\ncat src/app.py',
            'echo start\npython3 -c \'print(open("src/app.py").read())\'',
            'python3 - <<\'EOF\'\nfrom pathlib import Path\nPath("src/a.py").write_text("x")\nEOF',
            'aice read src/a.py && cat src/b.py',
        ]:
            self.assertTrue(fn(bad_cmd), f"Expected shell bypass detection for: {bad_cmd!r}")
        for ok_cmd in [
            'pytest -q 2>&1',
            'cargo test --workspace >/dev/null 2>&1',
            'go test ./... > /tmp/go_test.log 2>&1',
            'pytest -q | head -n 20',
            'python3 -m unittest discover -s tests',
            'aice splice --stdin << \'EOF\'\n=== src/app.py ===\n<<<\nopen("x")\n===\nopen("y")\n>>>\nEOF\n&& aice verify "pytest -q"',
        ]:
            self.assertFalse(fn(ok_cmd), f"Unexpected false-positive shell bypass for: {ok_cmd!r}")

    def test_turn_first_seven_claim_scorecard_and_metadata_overhead_disclosure(self) -> None:
        import report  # noqa: PLC0415
        import stats  # noqa: PLC0415

        def _row(
            cid: str,
            arm: str,
            q: float,
            turns: int,
            uncached_in: int,
            tool_calls: int,
            first_try: bool,
        ) -> dict:
            return {
                "provenance": {
                    "tier": "C",
                    "case_id": cid,
                    "arm": arm,
                    "repeat_idx": 1,
                    "git_commit": "abc123def",
                    "git_dirty": False,
                    "aice_binary_sha256": "deadbeef" * 8,
                    "model": "gemini-4-hydrogen-medium",
                },
                "status": "PASS",
                "correctness": {
                    "compiler_ok": True,
                    "tests_passed": 10,
                    "tests_total": 10,
                    "silent_corruptions": 0,
                    "rollback_ok": True,
                    "passthrough_count": 0,
                },
                "provider_usage": {
                    "uncached_input_tokens": uncached_in,
                    "cache_read_tokens": 0,
                    "output_tokens": 200,
                    "thinking_tokens": 0,
                    "total_tokens": uncached_in + 200,
                    "billable_quota_Q": q,
                },
                "turns_and_tools": {
                    "llm_turns": turns,
                    "tool_calls_total": tool_calls,
                    "tool_calls_failed": 0,
                    "aice_tool_failed": 0,
                    "host_tool_call_errors": 0,
                    "aice_splice_calls": 1,
                    "aice_splice_failed": 0,
                    "aice_read_failed": 0,
                    "native_tool_failed": 0,
                    "shell_cmd_failed": 0,
                    "retry_turns": 0,
                    "aice_retry_turns": 0,
                    "isolation_violations": 0,
                },
                "surface_usage": {
                    "aice_mcp_calls": 0,
                    "aice_mcp_by_tool": {},
                    "aice_cli_calls": tool_calls if "aice" in arm else 0,
                    "aice_cli_by_subcommand": {"search": 1, "splice": 1} if "aice" in arm else {},
                    "rtk_shell_calls": 0,
                    "mcp_schema_reads": 0,
                    "native_file_calls": 0 if "aice" in arm else tool_calls,
                    "aice_mcp_share_pct": 0.0,
                    "aice_cli_share_pct": 100.0 if "aice" in arm else 0.0,
                },
                "timing": {"wall_ms": 5000.0, "oracle_ms": 100.0},
                "quality": {
                    "lint_ok": True,
                    "lint_warnings": 0,
                    "first_try_verify_ok": first_try,
                    "hidden_tests_passed": 6,
                    "hidden_tests_total": 6,
                    "diff_churn_loc": 20,
                    "syntax_firewall_blocks": 0,
                },
            }

        rows = [
            # HO26: richer metadata (+300t/call), REDUCES turns (4 vs 7), saves Q(S)
            _row("HO26_symfony_php_twig", "gemini_native", 8500.0, 7, 4200, 7, False),
            _row("HO26_symfony_php_twig", "gemini_aice_cli", 6000.0, 4, 3600, 4, True),
            # HO22: leaner per call, REDUCES turns (5 vs 7), saves Q(S)
            _row("HO22_monorepo", "gemini_native", 9000.0, 7, 4900, 7, True),
            _row("HO22_monorepo", "gemini_aice_cli", 6500.0, 5, 3000, 5, True),
            # HO06: richer metadata (+400t/call), ZERO turn reduction (3 vs 3), costs MORE Q(S)
            _row("HO06_tiny_neg_control", "gemini_native", 1200.0, 3, 1200, 3, True),
            _row("HO06_tiny_neg_control", "gemini_aice_cli", 1800.0, 3, 2400, 3, True),
        ]
        by_case: dict[str, dict[str, list[dict]]] = {}
        for r in rows:
            by_case.setdefault(r["provenance"]["case_id"], {}).setdefault(r["provenance"]["arm"], []).append(r)

        pair = stats.paired_comparison(by_case, "gemini_native", "gemini_aice_cli")
        self.assertEqual(pair["cases_saved_turns"], 2)
        self.assertEqual(pair["cases_extra_turns"], 0)
        no_gain = pair["metadata_overhead_no_turn_gain_cases"]
        self.assertEqual([c["case_id"] for c in no_gain], ["HO06_tiny_neg_control"])
        self.assertAlmostEqual(no_gain[0]["delta_in_per_call"], 400.0, places=1)
        self.assertEqual(no_gain[0]["delta_turns"], 0.0)
        with_gain = pair["metadata_overhead_with_turn_gain_cases"]
        self.assertEqual([c["case_id"] for c in with_gain], ["HO26_symfony_php_twig"])

        claims = stats.evaluate_seven_claims(rows, by_case, "gemini_aice_cli", "gemini_native")
        self.assertEqual(len(claims), 7)
        # Tier-1 Turn Reduction & Reliability claims must appear before Tier-2 Billable Quota
        names = [c[0] for c in claims]
        self.assertLess(names.index("5. Saves LLM Turns"), names.index("4. Saves Billable Quota"))
        self.assertLess(names.index("2. No Extra Turns"), names.index("4. Saves Billable Quota"))
        self.assertLess(names.index("1. Works / Zero Corruptions"), names.index("4. Saves Billable Quota"))
        claim_map = {c[0]: (c[1], c[2]) for c in claims}
        self.assertIn("[Tier-1 Turn Reduction]", claim_map["5. Saves LLM Turns"][1])
        self.assertIn("[Tier-1 Turn Reduction]", claim_map["2. No Extra Turns"][1])
        self.assertIn("[Tier-1 Reliability]", claim_map["1. Works / Zero Corruptions"][1])
        self.assertIn("1st-try=", claim_map["1. Works / Zero Corruptions"][1])
        self.assertIn("[Tier-2 Billable Quota]", claim_map["4. Saves Billable Quota"][1])
        self.assertIn("Cost/Pass=", claim_map["4. Saves Billable Quota"][1])
        self.assertIn("HO06_tiny_neg_control", claim_map["4. Saves Billable Quota"][1])
        self.assertIn("HO06_tiny_neg_control", claim_map["5. Saves LLM Turns"][1])

        summary = stats.build_scorecard_summary(rows, by_case, "gemini_aice_cli", "gemini_native")
        self.assertEqual(summary["tier1_turn_reduction"]["cases_extra_turns"], 0)
        self.assertEqual(summary["tier1_turn_reduction"]["delta_med_turns"], -5.0)
        self.assertEqual(summary["metadata_overhead_no_turn_gain_cases"][0]["case_id"], "HO06_tiny_neg_control")

        with tempfile.TemporaryDirectory(prefix="aice_scorecard_") as td:
            raw_jsonl = Path(td) / "raw_runs.jsonl"
            raw_jsonl.write_text("\n".join(json.dumps(r) for r in rows) + "\n", encoding="utf-8")
            out_md = Path(td) / "REPORT.md"
            md = report.generate_report(
                raw_jsonl,
                {"model": "gemini-4-hydrogen-medium", "git_commit": "abc123def", "git_dirty": False, "aice_binary_sha256": "deadbeef" * 8},
                out_md,
            )
            self.assertIn("7-Claim Honesty Scorecard", md)
            self.assertIn("Tier-1 Turn Reduction", md)
            self.assertIn("Tier-2 Billable Quota", md)
            self.assertIn("HO06_tiny_neg_control", md)

        # Hostile regression check: candidate that adds extra turns + higher tokens MUST NOT get PROVEN
        bad_rows = [
            _row("HO99_reg", "gemini_native", 2000.0, 3, 1500, 3, True),
            _row("HO99_reg", "gemini_aice_cli", 3200.0, 5, 3000, 5, False),
        ]
        bad_by_case = {"HO99_reg": {"gemini_native": [bad_rows[0]], "gemini_aice_cli": [bad_rows[1]]}}
        bad_claims = {c: (v, ev) for c, v, ev in stats.evaluate_seven_claims(bad_rows, bad_by_case, "gemini_aice_cli", "gemini_native")}
        self.assertEqual(bad_claims["2. No Extra Turns"][0], "NOT PROVEN")
        self.assertEqual(bad_claims["5. Saves LLM Turns"][0], "NOT PROVEN")
        self.assertIn("+2.0", bad_claims["5. Saves LLM Turns"][1])
        self.assertIn("HO99_reg", bad_claims["4. Saves Billable Quota"][1])

        # Null-safety check: explicit None values in provider_usage must not crash _single_call_tokens / paired_comparison
        null_base = _row("HO98_null", "gemini_native", 1000.0, 2, 1000, 2, True)
        null_cand = _row("HO98_null", "gemini_aice_cli", 1400.0, 2, 1400, 2, True)
        null_base["provider_usage"]["uncached_input_tokens"] = None
        null_cand["provider_usage"]["uncached_input_tokens"] = None
        null_cand["provider_usage"]["total_tokens"] = None
        null_pair = stats.paired_comparison(
            {"HO98_null": {"gemini_native": [null_base], "gemini_aice_cli": [null_cand]}},
            "gemini_native",
            "gemini_aice_cli",
        )
        self.assertEqual(null_pair["k_common"], 1)
        self.assertEqual(
            [c["case_id"] for c in null_pair["metadata_overhead_no_turn_gain_cases"]],
            ["HO98_null"],
        )

    def test_ho26_symfony_php_twig_locked_valid_and_pre_fix_fails_cleanly(self) -> None:
        import run_bench  # noqa: PLC0415
        import validate  # noqa: PLC0415

        ho26 = RUNNER_DIR.parent / "cases" / "HO26_symfony_php_twig"
        self.assertEqual(validate.validate_case_dir(ho26), [])
        # Clean proof lock check (with synthetic clean provenance) must verify all locked holdouts incl. HO26
        lock_file = RUNNER_DIR.parent / "HOLDOUT_LOCK.sha256"
        self.assertIn("HO26_symfony_php_twig/verify.py", lock_file.read_text(encoding="utf-8"))
        run_bench.assert_clean_proof_gate({"git_dirty": False}, lock_path=lock_file)

        with tempfile.TemporaryDirectory(prefix="aice_ho26_unit_") as td:
            ws = Path(td) / "repo"
            subprocess.run(["python3", str(ho26 / "setup.py"), str(ws)], check=True, capture_output=True, text=True)
            for rel in (
                "composer.json",
                "src/Controller/OrderController.php",
                "src/Controller/AdminOrderController.php",
                "templates/order/show.html.twig",
                "templates/order/invoice.html.twig",
                "sql/orders_schema.sql",
                "sql/order_queries.sql",
                "tests/OrderControllerTest.php",
            ):
                self.assertTrue((ws / rel).is_file(), f"HO26 missing expected file: {rel}")
            pre = subprocess.run(["python3", str(ho26 / "verify.py"), str(ws)], capture_output=True, text=True)
            self.assertNotEqual(pre.returncode, 0, "HO26 initial unsolved state must fail verify.py")
            pre_json = json.loads(pre.stdout.strip().splitlines()[-1])
            self.assertFalse(pre_json["oracle_passed"])
            self.assertTrue(pre_json["lint_ok"])
            self.assertEqual(pre_json["lint_warnings"], 0)
            self.assertEqual(pre_json["visible_tests_total"], 12)
            self.assertEqual(pre_json["hidden_tests_total"], 7)

    def test_partial_commit_cli_and_mcp_direct_ops_parity_vs_exit2_rollback(self) -> None:
        import os  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)
        with tempfile.TemporaryDirectory(prefix="aice_partial_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            meta = root / "meta"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "a.py").write_text("def ok():\n    return 1\n", encoding="utf-8")
            (ws / "src" / "b.py").write_text("def keep():\n    return 2\n", encoding="utf-8")
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["HOME"] = str(res.isolated_home)
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")

            # 1. Real CLI partial commit (PARTIAL 1/2 written, exit 1 -> meters 1 row in gains.jsonl)
            partial_stream = (
                "=== src/a.py:ok ===\n"
                "def ok():\n    return 10\n"
                "=== src/b.py ===\n"
                "<<<\n    return 999\n===\n    return 20\n>>>\n"
            )
            r_part = subprocess.run(
                [str(aice_bin), "splice"],
                input=partial_stream,
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_part.returncode, 1, r_part.stdout + r_part.stderr)
            self.assertIn("PARTIAL 1/2 written", r_part.stdout)

            # 2. Real CLI all-broken rollback (exit 2 -> 0 rows in gains.jsonl)
            bad_stream = (
                "=== src/a.py:ok ===\n"
                "def ok(:\n    broken\n"
                "=== src/b.py:keep ===\n"
                "def keep(:\n    broken\n"
            )
            r_bad = subprocess.run(
                [str(aice_bin), "splice"],
                input=bad_stream,
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(r_bad.returncode, 2, r_bad.stdout + r_bad.stderr)

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice << 'EOF'\n" + partial_stream + "EOF"}, "output": f"Command exited with code 1.\n\nCommand output:\n{r_part.stdout}\n{r_part.stderr}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice << 'EOF'\n" + bad_stream + "EOF"}, "output": f"Command exited with code 2.\n\nCommand output:\n{r_bad.stdout}\n{r_bad.stderr}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 80, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS"}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            # Only the PARTIAL 1/2 commit meters 1 directOp; exit-2 full rollback stays 0; both count as splice failures.
            self.assertEqual(parsed["routingStats"]["directOps"], 1, parsed["routingStats"])
            self.assertEqual(parsed["turns_and_tools"]["aice_splice_calls"], 2)
            self.assertEqual(parsed["turns_and_tools"]["aice_splice_failed"], 2)

            tr_dir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, "")
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tr_dir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"Partial-commit CLI parity failed: {rep}")

            # 3. MCP partial-commit vs 0-written error accounting
            mcp_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": partial_stream}}, "output": json.dumps({"isError": True, "content": [{"type": "text", "text": "PARTIAL 1/2 written (-10t)\nOK src/a.py\nERR src/b.py:1:1 - Hunk search block did not match"}]})}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": bad_stream}}, "output": json.dumps({"isError": True, "content": [{"type": "text", "text": "❌ Error splicing <batch-splice>: SyntaxFirewall rejected"}]})}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS"}}),
            ]
            mcp_parsed = gemini_driver.parse_stream_and_audit(mcp_lines, "gemini_aice_mcp", root / "none.jsonl", 0, 0)
            self.assertEqual(mcp_parsed["routingStats"]["directOps"], 1)
            self.assertEqual(mcp_parsed["turns_and_tools"]["aice_splice_failed"], 2)

    def test_shell_read_passthrough_parity_allowed_without_weakening_real_bypasses(self) -> None:
        import os  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)
        with tempfile.TemporaryDirectory(prefix="aice_srp_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            meta = root / "meta"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "app.php").write_text("<?php\nfunction ok(): int { return 1; }\n", encoding="utf-8")
            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)

            iso_env = dict(os.environ)
            iso_env["HOME"] = str(res.isolated_home)
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")

            # Execute 1 real aice read + trigger real pure-Rust `aice agents hook` shell_read_passthrough on `find ... -exec`
            r_rd = subprocess.run([str(aice_bin), "read", "src/app.php"], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            hook_payload = json.dumps({
                "toolCall": {
                    "name": "run_command",
                    "args": {"CommandLine": "find src -name '*.php' -exec echo {} +", "Cwd": str(ws)},
                }
            })
            r_hook = subprocess.run(
                [str(res.aice_hook_bin or aice_bin), "agents", "hook", "--hook=active"],
                input=hook_payload,
                cwd=ws,
                env=iso_env,
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(json.loads(r_hook.stdout)["decision"], "allow")

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice read src/app.php"}, "output": f"Command exited with code 0.\n\nCommand output:\n{r_rd.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "find src -name '*.php' -exec echo {} +"}, "output": "Command exited with code 0.\n\nCommand output:\nsrc/app.php\n"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS"}}),
            ]
            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(parsed["routingStats"]["fallbackReasons"].get("shell_read_passthrough"), 1)
            tr_dir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, "")
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tr_dir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"shell_read_passthrough parity failed: {rep}")

            # Hostile negative check: extra unlogged `cat src/app.php` in transcript MUST still fail parity!
            bad_stream = stream_lines[:-2] + [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "cat src/app.php"}, "output": "Command exited with code 0.\n"}}}),
            ] + stream_lines[-2:]
            tr_bad = parity.prepare_session_transcripts_dir(ws, meta / "bad", bad_stream, "")
            rep_bad = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tr_bad, parsed, isolated_home=res.isolated_home
            )
            self.assertFalse(rep_bad["parity_ok"], "Extra unlogged cat bypass must fail parity")
            self.assertTrue(any("nativeFileBypasses" in m for m in rep_bad["mismatches"]), rep_bad["mismatches"])

    def test_mcp_state_guard_binds_target_bin_verifies_schema_and_restores_host_bytes(self) -> None:
        import os  # noqa: PLC0415
        import stat  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import config  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin().resolve()
        with tempfile.TemporaryDirectory(prefix="aice_mcp_guard_iso_") as td:
            root = Path(td)
            cfg_path = root / "config" / "mcp_config.json"
            schema_dir = root / "antigravity-cli" / "mcp" / "aice"
            lock_path = root / "guard.lock"
            cfg_path.parent.mkdir(parents=True)
            schema_dir.mkdir(parents=True)

            orig_cfg_bytes = json.dumps(
                {"mcpServers": {"aice": {"command": "/stale/host/aice", "args": ["mcp"], "disabled": True}}},
                indent=2,
            ).encode("utf-8")
            cfg_path.write_bytes(orig_cfg_bytes)
            os.chmod(cfg_path, 0o600)

            stale_read = b'{"name":"aice_read","parameters":{"properties":{"filesOnly":{"type":"boolean"}}}}\n'
            stale_splice = b'{"name":"aice_splice","parameters":{"properties":{"preserveDocs":{"type":"boolean"}}}}\n'
            (schema_dir / "aice_read.json").write_bytes(stale_read)
            (schema_dir / "aice_splice.json").write_bytes(stale_splice)
            (schema_dir / "legacy_keep.txt").write_bytes(b"host-marker\n")

            class _FakeAgyMcpGuard(arms.McpStateGuard):
                def __init__(self, fail_stale_cmd: bool = False, **kw):
                    super().__init__(**kw)
                    self.fail_stale_cmd = fail_stale_cmd

                def _query_aice_mcp_entry(self) -> tuple[bool, str]:
                    obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                    srv = (obj.get("mcpServers") or {}).get("aice") or {}
                    enabled = not bool(srv.get("disabled", False))
                    cmd = " ".join([str(srv.get("command", ""))] + [str(a) for a in (srv.get("args") or [])]).strip()
                    if self.fail_stale_cmd:
                        return True, "/stale/host/aice mcp"
                    return enabled, cmd

                def _apply_aice_mcp(self, enabled: bool) -> None:
                    obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                    srv = obj.setdefault("mcpServers", {}).setdefault("aice", {})
                    if enabled:
                        srv.pop("disabled", None)
                    else:
                        srv["disabled"] = True
                    self._mcp_config_path.write_text(json.dumps(obj, indent=2), encoding="utf-8")

                def _register_aice_mcp_binary(self, target_bin: Path) -> None:
                    obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                    obj.setdefault("mcpServers", {})["aice"] = {"command": str(target_bin), "args": ["mcp"]}
                    self._mcp_config_path.write_text(json.dumps(obj, indent=2), encoding="utf-8")

            # 1. Happy path: binds target bin, regenerates exact 6+6 schemas, verifies, and restores byte-for-byte
            with _FakeAgyMcpGuard(
                lock_path=lock_path, aice_bin=aice_bin, mcp_config_path=cfg_path, mcp_schema_dir=schema_dir
            ) as guard:
                guard.set_aice_mcp(True)
                live_cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
                self.assertEqual(live_cfg["mcpServers"]["aice"]["command"], str(aice_bin))
                self.assertFalse((schema_dir / "tools.json").exists())
                disk_read = json.loads((schema_dir / "aice_read.json").read_text(encoding="utf-8"))
                self.assertEqual(
                    sorted(disk_read["inputSchema"]["properties"].keys()),
                    ["glob", "lines", "path", "paths", "search", "symbol"],
                )
                # Simulate agy writing an extra cache file during the session
                (schema_dir / "session_extra.tmp").write_text("ephemeral", encoding="utf-8")

            # Post-exit: exact byte-for-byte + 0600 mode restoration and extra file cleanup!
            self.assertEqual(cfg_path.read_bytes(), orig_cfg_bytes)
            self.assertEqual(stat.S_IMODE(cfg_path.stat().st_mode), 0o600)
            self.assertEqual((schema_dir / "aice_read.json").read_bytes(), stale_read)
            self.assertEqual((schema_dir / "aice_splice.json").read_bytes(), stale_splice)
            self.assertEqual((schema_dir / "legacy_keep.txt").read_bytes(), b"host-marker\n")
            self.assertFalse((schema_dir / "session_extra.tmp").exists())

            # 2. Fail-fast path: stale binary reported by agy MUST raise RuntimeError AND still restore host files!
            with self.assertRaises(RuntimeError) as ctx:
                with _FakeAgyMcpGuard(
                    fail_stale_cmd=True,
                    lock_path=lock_path,
                    aice_bin=aice_bin,
                    mcp_config_path=cfg_path,
                    mcp_schema_dir=schema_dir,
                ) as guard:
                    guard.set_aice_mcp(True)
            self.assertIn("McpStateGuard fail-fast", str(ctx.exception))
            self.assertEqual(cfg_path.read_bytes(), orig_cfg_bytes)
            self.assertEqual(stat.S_IMODE(cfg_path.stat().st_mode), 0o600)
            self.assertEqual((schema_dir / "aice_read.json").read_bytes(), stale_read)

    def test_mcp_state_guard_cli_mode_strips_stale_aice_and_restores_host_bytes(self) -> None:
        import os  # noqa: PLC0415
        import stat  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import config  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin().resolve()
        with tempfile.TemporaryDirectory(prefix="aice_mcp_guard_cli_iso_") as td:
            root = Path(td)
            cfg_path = root / "config" / "mcp_config.json"
            schema_dir = root / "antigravity-cli" / "mcp" / "aice"
            lock_path = root / "guard.lock"
            cfg_path.parent.mkdir(parents=True)
            schema_dir.mkdir(parents=True)

            # Host config has stale `aice` pointing at ~/.local/bin/aice (0.9.59) enabled AND disabled cases.
            for initially_disabled in (False, True):
                entry: dict[str, object] = {"command": "/stale/host/aice", "args": ["mcp"]}
                if initially_disabled:
                    entry["disabled"] = True
                orig_cfg_bytes = json.dumps(
                    {
                        "mcpServers": {
                            "aice": entry,
                            "context7": {"command": "node", "args": ["/tmp/c7.js"]},
                        }
                    },
                    indent=2,
                ).encode("utf-8")
                cfg_path.write_bytes(orig_cfg_bytes)
                os.chmod(cfg_path, 0o600)

                class _FakeCliGuard(arms.McpStateGuard):
                    def _query_aice_mcp_entry(self) -> tuple[bool, str]:
                        obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                        srv = (obj.get("mcpServers") or {}).get("aice")
                        if not isinstance(srv, dict):
                            return False, ""
                        enabled = not bool(srv.get("disabled", False))
                        cmd = " ".join(
                            [str(srv.get("command", ""))] + [str(a) for a in (srv.get("args") or [])]
                        ).strip()
                        return enabled, cmd

                    def _apply_aice_mcp(self, enabled: bool) -> None:
                        obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                        srv = obj.setdefault("mcpServers", {}).setdefault("aice", {})
                        if enabled:
                            srv.pop("disabled", None)
                        else:
                            srv["disabled"] = True
                        self._mcp_config_path.write_text(json.dumps(obj, indent=2), encoding="utf-8")

                    def _register_aice_mcp_binary(self, target_bin: Path) -> None:
                        obj = json.loads(self._mcp_config_path.read_text(encoding="utf-8"))
                        obj.setdefault("mcpServers", {})["aice"] = {
                            "command": str(target_bin),
                            "args": ["mcp"],
                        }
                        self._mcp_config_path.write_text(json.dumps(obj, indent=2), encoding="utf-8")

                with _FakeCliGuard(
                    lock_path=lock_path,
                    aice_bin=aice_bin,
                    mcp_config_path=cfg_path,
                    mcp_schema_dir=schema_dir,
                ) as guard:
                    # CLI arm: must strip stale `aice` completely so agy cannot probe 0.9.59 via server/discover.
                    guard.set_aice_mcp(False)
                    live_cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
                    self.assertNotIn("aice", live_cfg.get("mcpServers", {}))
                    self.assertIn("context7", live_cfg.get("mcpServers", {}))

                    # Switching to MCP arm in same guard must re-register target binary cleanly.
                    guard.set_aice_mcp(True)
                    mcp_cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
                    self.assertEqual(mcp_cfg["mcpServers"]["aice"]["command"], str(aice_bin))

                    # Switching back to CLI arm must strip `aice` again.
                    guard.set_aice_mcp(False)
                    live_cfg_2 = json.loads(cfg_path.read_text(encoding="utf-8"))
                    self.assertNotIn("aice", live_cfg_2.get("mcpServers", {}))

                # Exit must restore host config byte-for-byte with original file mode.
                self.assertEqual(cfg_path.read_bytes(), orig_cfg_bytes)
                self.assertEqual(stat.S_IMODE(cfg_path.stat().st_mode), 0o600)

    def test_step20_ho26_cli_compound_aice_find_and_php_verify_exit1_parity(self) -> None:
        import os  # noqa: PLC0415
        import shutil  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)
        with tempfile.TemporaryDirectory(prefix="aice_s20_ho26_parity_") as td:
            root = Path(td)
            ws = root / "repo"
            meta = root / "meta"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "tests").mkdir()
            (ws / "src" / "TaxCalc.php").write_text(
                "<?php\nfunction computeVat(int $net): int { return 0; }\n",
                encoding="utf-8",
            )
            (ws / "tests" / "run_tests.php").write_text(
                "<?php\necho \"FAIL test01: expected 1900, got 0\\nRan 12 tests: 6 passed, 6 failed\\n\";\nexit(1);\n",
                encoding="utf-8",
            )
            (ws / "run_tests.sh").write_text(
                "#!/bin/sh\necho 'Ran 4 tests: 2 passed, 2 failed'\nexit 1\n",
                encoding="utf-8",
            )
            os.chmod(ws / "run_tests.sh", 0o755)
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)
            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["HOME"] = str(res.isolated_home)
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")

            # 1. Exact authentic HO26 r2 CLI pattern: `aice find && php tests/run_tests.php` exits 1 in php
            php_cmd = "aice find && php tests/run_tests.php"
            if shutil.which("php"):
                r1 = subprocess.run(["sh", "-c", php_cmd], cwd=ws, env=iso_env, capture_output=True, text=True)
                self.assertEqual(r1.returncode, 1)
                out1 = f"Command exited with code 1.\n\nCommand output:\n{r1.stdout}{r1.stderr}"
            else:
                r_find = subprocess.run([str(aice_bin), "find"], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
                out1 = f"Command exited with code 1.\n\nCommand output:\n{r_find.stdout}FAIL test01\nRan 12 tests: 6 passed, 6 failed\n"

            # 2. Custom test script not in VERIFY_CMD_RE but emitting `Ran 4 tests: ...`
            custom_cmd = "aice find && ./run_tests.sh"
            r2 = subprocess.run(["sh", "-c", custom_cmd], cwd=ws, env=iso_env, capture_output=True, text=True)
            self.assertEqual(r2.returncode, 1)
            out2 = f"Command exited with code 1.\n\nCommand output:\n{r2.stdout}{r2.stderr}"

            # 3. Hostile negative gate A: reversed order `php tests/run_tests.php && aice find`
            #    php fails BEFORE `&&` so `aice find` NEVER runs (0 rows written to gains.jsonl!)
            rev_cmd = "php tests/run_tests.php && aice find"
            if shutil.which("php"):
                r3 = subprocess.run(["sh", "-c", rev_cmd], cwd=ws, env=iso_env, capture_output=True, text=True)
                self.assertEqual(r3.returncode, 1)
                out3 = f"Command exited with code 1.\n\nCommand output:\n{r3.stdout}{r3.stderr}"
            else:
                out3 = "Command exited with code 1.\n\nCommand output:\nFAIL test01\nRan 12 tests: 6 passed, 6 failed\n"

            # 4. Hostile negative gate B: failing `aice read` BEFORE `&& php`
            #    `aice read` fails with `File not found:` (0 rows in gains.jsonl, 1 row in errors.jsonl!)
            bad_read_cmd = "aice read src/Missing.php && php tests/run_tests.php"
            r4 = subprocess.run(["sh", "-c", bad_read_cmd], cwd=ws, env=iso_env, capture_output=True, text=True)
            self.assertNotEqual(r4.returncode, 0)
            out4 = f"Command exited with code {r4.returncode}.\n\nCommand output:\n{r4.stdout}{r4.stderr}"

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": php_cmd}, "output": out1}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": custom_cmd}, "output": out2}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": rev_cmd}, "output": out3}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": bad_read_cmd}, "output": out4}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 80, "cache_read_tokens": 0, "output_tokens": 20}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "20202020-1111-4222-8333-444444444444", "usage": {"input_tokens": 80, "cache_read_tokens": 0, "output_tokens": 20}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            # Only cmd 1 & cmd 2 executed `aice find` (2 directOps); cmd 3 short-circuited before `aice find`; cmd 4 failed inside `aice read`!
            self.assertEqual(parsed["routingStats"]["directOps"], 2, parsed["routingStats"])
            self.assertEqual(parsed["turns_and_tools"]["aice_read_failed"], 1, parsed["turns_and_tools"])
            self.assertEqual(parsed["turns_and_tools"]["aice_tool_failed"], 1, parsed["turns_and_tools"])
            self.assertEqual(parsed["quality_trace"]["verify_cmds_failed"], 3, parsed["quality_trace"])

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"HO26 compound verify parity failed: {rep}")
            self.assertEqual(rep["mismatches"], [])

            # Hostile negative gate C: genuine 1-op discrepancy (extra stream op not in ledger) MUST STILL FAIL parity!
            tampered_stream = stream_lines[:-2] + [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice read src/TaxCalc.php"}, "output": "Command exited with code 0.\n// file: src/TaxCalc.php\n"}}}),
            ] + stream_lines[-2:]
            tampered_parsed = gemini_driver.parse_stream_and_audit(
                tampered_stream,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(tampered_parsed["routingStats"]["directOps"], 3)
            tdir_bad = parity.prepare_session_transcripts_dir(ws, meta / "bad", tampered_stream, parsed["conversation_id"])
            rep_bad = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir_bad, tampered_parsed, isolated_home=res.isolated_home
            )
            self.assertFalse(rep_bad["parity_ok"], "1-op unlogged discrepancy MUST fail parity (no off-by-1 tolerance!)")
            self.assertTrue(any("directOps=2 != stream=3" in m for m in rep_bad["mismatches"]), rep_bad["mismatches"])

    def test_step20_ho23_ho16_mcp_and_cli_dry_run_splice_parity(self) -> None:
        import os  # noqa: PLC0415
        import arms  # noqa: PLC0415
        import bpe_meter  # noqa: PLC0415
        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415

        aice_bin = config.resolve_aice_bin()
        bpe = bpe_meter.ExactBpeMeter(aice_bin)

        # Part 1: Authentic HO23 r1 / HO16 r2 MCP dryRun:true + real splice + partial commit + failing dryRun
        with tempfile.TemporaryDirectory(prefix="aice_s20_mcp_dryrun_") as td:
            root = Path(td)
            ws = root / "repo"
            meta = root / "meta"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "a.ts").write_text("export function a(): number {\n  return 1;\n}\n", encoding="utf-8")
            (ws / "src" / "b.ts").write_text("export function b(): number {\n  return 2;\n}\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_mcp", bpe, aice_bin=aice_bin)
            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["HOME"] = str(res.isolated_home)
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")

            batch_ok = "=== src/a.ts ===\n<<<\n  return 1;\n===\n  return 10;\n>>>\n"
            batch_partial = (
                "=== src/b.ts ===\n<<<\n  return 2;\n===\n  return 20;\n>>>\n"
                "=== src/a.ts ===\n<<<\n  return 999;\n===\n  return 99;\n>>>\n"
            )
            batch_fail_dry = "=== src/a.ts ===\n<<<\n  return 777;\n===\n  return 888;\n>>>\n"

            mcp_reqs = "\n".join([
                json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}),
                # 1. Real aice_read -> 1 gain
                json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "aice_read", "arguments": {"paths": ["src/a.ts", "src/b.ts"]}}}),
                # 2. Real aice_splice dryRun:true (HO23 r1 S08 / HO16 r2 S14!) -> 0 gains
                json.dumps({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "aice_splice", "arguments": {"code": batch_ok, "diff": True, "dryRun": True}}}),
                # 3. Real aice_splice (actual write) -> 1 gain
                json.dumps({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "aice_splice", "arguments": {"code": batch_ok}}}),
                # 4. Real aice_splice PARTIAL 1/2 (HO23 r1 S10!) -> 1 gain + 1 error
                json.dumps({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "aice_splice", "arguments": {"code": batch_partial}}}),
                # 5. Real aice_splice dryRun:true failing hunk mismatch -> 0 gains + 0 errors!
                json.dumps({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "aice_splice", "arguments": {"code": batch_fail_dry, "diff": True, "dryRun": True}}}),
            ]) + "\n"
            r_mcp = subprocess.run([str(aice_bin), "mcp"], input=mcp_reqs, cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            resps = {json.loads(ln)["id"]: json.loads(ln) for ln in r_mcp.stdout.splitlines() if ln.strip().startswith("{")}

            def _mcp_text(rid: int) -> tuple[str, str]:
                result = resps[rid].get("result") or {}
                txt = "\n".join(c.get("text", "") for c in (result.get("content") or []) if isinstance(c, dict))
                state = "ERROR" if result.get("isError") else "DONE"
                return state, txt

            st2, out2 = _mcp_text(2)
            st3, out3 = _mcp_text(3)
            st4, out4 = _mcp_text(4)
            st5, out5 = _mcp_text(5)
            st6, out6 = _mcp_text(6)
            self.assertIn("[Dry Run] Successfully spliced src/a.ts", out3)
            self.assertIn("PARTIAL 1/2 written", out5)
            self.assertEqual(st6, "ERROR")

            stream_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": st2, "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"paths": ["src/a.ts", "src/b.ts"]}}, "output": out2}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": st3, "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": batch_ok, "diff": True, "dryRun": True}}, "output": out3}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": st4, "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": batch_ok}}, "output": out4}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": st5, "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": batch_partial}}, "output": out5, "error": {"type": "TOOL_ERROR", "message": out5}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": st6, "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": batch_fail_dry, "diff": True, "dryRun": True}}, "output": out6, "error": {"type": "TOOL_ERROR", "message": out6}}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 25}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "20202020-3333-4444-8555-666666666666", "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 25}}}),
            ]

            parsed = gemini_driver.parse_stream_and_audit(
                stream_lines,
                "gemini_aice_mcp",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(parsed["surface_usage"]["aice_mcp_calls"], 5)
            self.assertEqual(parsed["turns_and_tools"]["aice_splice_calls"], 4)
            self.assertEqual(parsed["turns_and_tools"]["aice_splice_failed"], 2)
            self.assertEqual(parsed["turns_and_tools"]["aice_tool_failed"], 2)
            self.assertEqual(parsed["routingStats"]["directOps"], 3, parsed["routingStats"])

            tdir = parity.prepare_session_transcripts_dir(ws, meta, stream_lines, parsed["conversation_id"])
            rep = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep["parity_ok"], f"HO23/HO16 MCP dryRun parity failed: {rep}")
            self.assertEqual(rep["mismatches"], [])

            # Hostile negative gate A: non-dryRun splice whose output mentions `[Dry Run]` inside diff MUST STILL count as directOp!
            spoof_lines = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_splice", "Arguments": {"code": "=== src/a.ts ===\n<<<\n1\n===\n2\n>>>", "diff": True}}, "output": "+[Dry Run] Successfully spliced fake.ts\nOK src/a.ts (10t)\n"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "aice_splice", "tool_info": {"name": "aice_splice", "parameters": {"code": batch_ok, "dryRun": True}, "output": out3}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS"}}),
            ]
            spoof_parsed = gemini_driver.parse_stream_and_audit(spoof_lines, "gemini_aice_mcp", root / "none.jsonl", 0, 0)
            self.assertEqual(spoof_parsed["routingStats"]["directOps"], 1, "Non-dryRun splice must count; direct dryRun must not")

            # Hostile negative gate B: genuine 1-op unlogged MCP op MUST STILL FAIL parity!
            extra_stream = stream_lines[:-2] + [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "call_mcp_tool", "tool_info": {"name": "call_mcp_tool", "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"path": "src/a.ts"}}, "output": out2}}}),
            ] + stream_lines[-2:]
            extra_parsed = gemini_driver.parse_stream_and_audit(
                extra_stream,
                "gemini_aice_mcp",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(extra_parsed["routingStats"]["directOps"], 4)
            tdir_bad = parity.prepare_session_transcripts_dir(ws, meta / "bad_op", extra_stream, parsed["conversation_id"])
            rep_bad = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir_bad, extra_parsed, isolated_home=res.isolated_home
            )
            self.assertFalse(rep_bad["parity_ok"], "1-op MCP discrepancy MUST fail parity")
            self.assertTrue(any("directOps=3 != stream=4" in m for m in rep_bad["mismatches"]), rep_bad["mismatches"])

            # Hostile negative gate C: unlogged real error (empty errors.jsonl when non-dryRun splice failed) MUST STILL FAIL parity!
            (res.telemetry_dir / "errors.jsonl").write_text("", encoding="utf-8")
            rep_err_bad = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir, parsed, isolated_home=res.isolated_home
            )
            self.assertFalse(rep_err_bad["parity_ok"], "Missing non-dryRun error in errors.jsonl MUST fail parity")
            self.assertTrue(any("telemetryErrorsCount" in m for m in rep_err_bad["mismatches"]), rep_err_bad["mismatches"])

        # Part 2: Real CLI `aice splice --dry-run` parity (0 gains, has_edited stays False, 1:1 parity)
        with tempfile.TemporaryDirectory(prefix="aice_s20_cli_dryrun_") as td:
            root = Path(td)
            ws = root / "repo"
            meta = root / "meta"
            ws.mkdir()
            (ws / "src").mkdir()
            (ws / "src" / "app.py").write_text("def f():\n    return 1\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.email", "t@t"], cwd=ws, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=ws, check=True)
            subprocess.run(["git", "add", "."], cwd=ws, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=ws, check=True)

            res = arms.provision_arm_workspace(ws, meta, "gemini_aice_cli", bpe, aice_bin=aice_bin)
            iso_env = dict(os.environ)
            iso_env["PATH"] = f"{aice_bin.parent}:{iso_env.get('PATH', '')}"
            iso_env["HOME"] = str(res.isolated_home)
            iso_env["AICE_AGENT_HOME"] = str(res.isolated_home)
            iso_env["AICE_TELEMETRY_DIR"] = str(res.telemetry_dir)
            iso_env["AICE_TELEMETRY_PATH"] = str(res.telemetry_path)
            iso_env["AICE_ROUTING_TELEMETRY_PATH"] = str(res.routing_telemetry_path)
            iso_env["AICE_TELEMETRY_ERRORS_PATH"] = str(res.telemetry_dir / "errors.jsonl")

            r_rd = subprocess.run([str(aice_bin), "read", "src/app.py"], cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            dry_body = "=== src/app.py ===\n<<<\n    return 1\n===\n    return 2\n>>>\n"
            r_dry = subprocess.run([str(aice_bin), "splice", "--dry-run"], input=dry_body, cwd=ws, env=iso_env, capture_output=True, text=True, check=True)
            dry_fail_body = "=== src/app.py ===\n<<<\n    return 999\n===\n    return 2\n>>>\n"
            r_dry_fail = subprocess.run([str(aice_bin), "splice", "--dry-run"], input=dry_fail_body, cwd=ws, env=iso_env, capture_output=True, text=True)
            self.assertNotEqual(r_dry_fail.returncode, 0)
            cli_stream = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice read src/app.py"}, "output": f"Command exited with code 0.\n\nCommand output:\n{r_rd.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --dry-run << 'EOF'\n" + dry_body + "EOF"}, "output": f"Command exited with code 0.\n\nCommand output:\n{r_dry.stdout}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice --dry-run << 'EOF'\n" + dry_fail_body + "EOF"}, "output": f"Command exited with code {r_dry_fail.returncode}.\n\nCommand output:\n{r_dry_fail.stdout}{r_dry_fail.stderr}"}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 40, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "20202020-7777-4888-8999-aaaaaaaaaaaa", "usage": {"input_tokens": 40, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            cli_parsed = gemini_driver.parse_stream_and_audit(
                cli_stream,
                "gemini_aice_cli",
                res.audit_log_path,
                res.rule_card_bpe_cl100k,
                res.mcp_schema_bpe_cl100k,
                routing_log_path=res.routing_telemetry_path,
            )
            self.assertEqual(cli_parsed["routingStats"]["directOps"], 1, cli_parsed["routingStats"])
            self.assertEqual(cli_parsed["turns_and_tools"]["aice_splice_failed"], 1, cli_parsed["turns_and_tools"])
            self.assertEqual(cli_parsed["turns_and_tools"]["aice_dry_run_failed"], 1, cli_parsed["turns_and_tools"])
            tdir_cli = parity.prepare_session_transcripts_dir(ws, meta, cli_stream, cli_parsed["conversation_id"])
            rep_cli = parity.verify_post_hoc_parity(
                ws, aice_bin, res.telemetry_dir, tdir_cli, cli_parsed, isolated_home=res.isolated_home
            )
            self.assertTrue(rep_cli["parity_ok"], f"CLI --dry-run parity failed: {rep_cli}")

    def test_a01_oracle_ir_header_contract_and_negative_gates(self) -> None:
        """Step 23_03: A01 verify.py must honor [ir:read-only] / <=0.85x emit gate and still fail broken roundtrip or bloated IR."""
        import importlib.util  # noqa: PLC0415
        import os  # noqa: PLC0415

        aice_bin = Path("/home/forart/.gemini/antigravity-cli/brain/f9dc9ee9-9140-4b1c-94cb-42c94028de67/scratch/aice")
        if not aice_bin.is_file():
            import config  # noqa: PLC0415
            aice_bin = config.resolve_aice_bin()
        repo_root = Path(__file__).resolve().parents[2]
        verify_path = repo_root / "benchmarks" / "cases" / "A01_real_repo_roundtrip_compile" / "verify.py"
        setup_path = repo_root / "benchmarks" / "cases" / "A01_real_repo_roundtrip_compile" / "setup.py"
        spec = importlib.util.spec_from_file_location("a01_verify_mod", verify_path)
        a01_mod = importlib.util.module_from_spec(spec)
        assert spec and spec.loader
        spec.loader.exec_module(a01_mod)

        # 1. Healthy A01 workspace with real aice binary must PASS
        with tempfile.TemporaryDirectory() as td:
            ws = Path(td) / "ws"
            subprocess.run([sys.executable, str(setup_path), str(ws)], check=True)
            old_bin = os.environ.get("AICE_BIN")
            os.environ["AICE_BIN"] = str(aice_bin)
            try:
                res = a01_mod.verify(ws)
            finally:
                if old_bin is None:
                    os.environ.pop("AICE_BIN", None)
                else:
                    os.environ["AICE_BIN"] = old_bin
            self.assertTrue(res["oracle_passed"], f"Healthy A01 must pass: {res}")
            self.assertEqual(res["silent_corruptions"], 0, res)

        # 2. Negative gate: bloated IR ([ir:read-only] header with body > 0.85x native) MUST FAIL
        with tempfile.TemporaryDirectory() as td:
            ws = Path(td) / "ws"
            subprocess.run([sys.executable, str(setup_path), str(ws)], check=True)
            fake_aice = Path(td) / "fake_aice_bloat.py"
            fake_aice.write_text(
                "#!/usr/bin/env python3\n"
                "import os, subprocess, sys\n"
                f"REAL = {str(aice_bin)!r}\n"
                "args = sys.argv[1:]\n"
                "if len(args) >= 2 and args[0] == 'read' and '--raw' not in args:\n"
                "    p = args[1]\n"
                "    data = open(p, 'r', encoding='utf-8').read()\n"
                "    print(f'// file: {p} [ir:read-only] (rust)')\n"
                "    print(data + '\\n// ' + 'X' * 500 + '\\nfn bloated() ::= 1')\n"
                "    sys.exit(0)\n"
                "r = subprocess.run([REAL, *args], stdin=sys.stdin)\n"
                "sys.exit(r.returncode)\n",
                encoding="utf-8",
            )
            fake_aice.chmod(0o755)
            old_bin = os.environ.get("AICE_BIN")
            os.environ["AICE_BIN"] = str(fake_aice)
            try:
                res_bloat = a01_mod.verify(ws)
            finally:
                if old_bin is None:
                    os.environ.pop("AICE_BIN", None)
                else:
                    os.environ["AICE_BIN"] = old_bin
            self.assertFalse(res_bloat["oracle_passed"], f"Bloated IR must FAIL A01 oracle: {res_bloat}")
            self.assertTrue(any("0.85" in e or "bloated" in e.lower() for e in res_bloat["errors"]), res_bloat["errors"])

        # 3. Negative gate: broken round-trip (corrupts file on splice) MUST FAIL
        with tempfile.TemporaryDirectory() as td:
            ws = Path(td) / "ws"
            subprocess.run([sys.executable, str(setup_path), str(ws)], check=True)
            fake_aice = Path(td) / "fake_aice_corrupt.py"
            fake_aice.write_text(
                "#!/usr/bin/env python3\n"
                "import subprocess, sys\n"
                f"REAL = {str(aice_bin)!r}\n"
                "args = sys.argv[1:]\n"
                "if len(args) >= 2 and args[0] == 'splice' and args[1] == 'cpp_metrics/stats.cpp':\n"
                "    data = sys.stdin.read()\n"
                "    if '::=' not in data:\n"
                "        open(args[1], 'w', encoding='utf-8').write('BROKEN_CPP_SYNTAX{{{')\n"
                "        sys.exit(0)\n"
                "r = subprocess.run([REAL, *args], stdin=sys.stdin)\n"
                "sys.exit(r.returncode)\n",
                encoding="utf-8",
            )
            fake_aice.chmod(0o755)
            old_bin = os.environ.get("AICE_BIN")
            os.environ["AICE_BIN"] = str(fake_aice)
            try:
                res_bad = a01_mod.verify(ws)
            finally:
                if old_bin is None:
                    os.environ.pop("AICE_BIN", None)
                else:
                    os.environ["AICE_BIN"] = old_bin
            self.assertFalse(res_bad["oracle_passed"], f"Broken roundtrip must FAIL A01 oracle: {res_bad}")
            self.assertGreater(res_bad["silent_corruptions"], 0, res_bad)

    def test_shell_bypass_aice_verify_multiline_bash_and_real_writes(self) -> None:
        """Step 23_03: multiline `aice verify 'bash -c ...'` is NOT a bypass; real shell writes STILL are."""
        import arms  # noqa: PLC0415

        guard_ns: dict = {}
        exec(compile(arms.ARM_GUARD_SCRIPT, "guard.py", "exec"), guard_ns)
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)

        verify_multiline = (
            'aice verify \'bash -c "\n'
            "set -euo pipefail\n"
            'python3 - <<"PY"\n'
            "import json\n"
            "from pathlib import Path\n"
            'manifest = json.loads((Path.cwd() / "arena_manifest.json").read_text())\n'
            'assert manifest["spec"] == "issue_portal"\n'
            'PY\n"\''
        )
        for label, fn in (
            ("ARM_GUARD_SCRIPT._is_shell_file_bypass", guard_ns["_is_shell_file_bypass"]),
            ("AICE_OBSERVER_SCRIPT._is_executed_shell_bypass", obs_ns["_is_executed_shell_bypass"]),
        ):
            self.assertFalse(fn(verify_multiline), f"{label} falsely flagged multiline aice verify 'bash -c ...'")
            self.assertFalse(fn("bash -c 'pytest tests/'"), f"{label} falsely flagged benign bash -c pytest")
            # Real unlogged shell writes MUST still be flagged
            self.assertTrue(fn("bash -c 'echo x > src/a.py'"), f"{label} missed bash -c write redirection")
            self.assertTrue(fn("sh -c \"sed -i 's/a/b/' src/a.py\""), f"{label} missed sh -c sed -i")
            self.assertTrue(fn("sed -i 's/a/b/' src/a.py"), f"{label} missed sed -i")
            self.assertTrue(fn("echo hi | tee src/a.py"), f"{label} missed tee")
            self.assertTrue(fn(verify_multiline + "\ncat src/a.py"), f"{label} missed chained cat after aice verify")

    def test_stream_vs_ledger_direct_ops_multi_splice_err_and_long_cargo_test(self) -> None:
        """Step 23_03: multi-splice where #1 commits & #2 errors must count 1 directOp; truncated splice + >12-line cargo test must NOT infer aice verify."""
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory() as td:
            audit_log = Path(td) / "audit.jsonl"
            audit_log.write_text("", encoding="utf-8")
            # Case A (cpp__polyglot_rules): splice #1 succeeds (`OK 6/6 (-68t)`), splice #2 fails (`Cannot delete...`)
            multi_splice_cmd = (
                "aice splice << 'EOF'\n=== a.sql:overwrite ===\nSELECT 1;\nEOF\n"
                "./bin/app validate --pack tmp_test_pack\n"
                "aice splice << 'EOF'\n=== a.sql:delete ===\nEOF\n"
            )
            multi_splice_out = (
                "Command exited with code 1.\n\nCommand output:\n"
                "OK 6/6 (-68t)\n"
                '{"ok":false,"valid":false}\n'
                "❌ Error splicing <batch-splice>:\n"
                "Cannot delete without a target symbol or line range on 'a.sql'.\n"
            )
            stream_a = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": multi_splice_cmd}, "output": multi_splice_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "33333333-1111-4222-8333-444444444444", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_a = gemini_driver.parse_stream_and_audit(stream_a, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_a["routingStats"]["directOps"], 1, parsed_a["routingStats"])

            # Case B (rust__polyglot_rules): truncated `aice splice ... && cargo test --offline` with 20 lines of raw cargo test output (NO `PASS (` banner)
            long_cargo_out = (
                "Command exited with code 0.\n\nCommand output:\n"
                "OK tests/cli_contract.rs (-16t)\n"
                "   Compiling demo v0.1.0 (/tmp/demo)\n"
                "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.25s\n"
                "     Running unittests src/lib.rs (target/debug/deps/demo)\n"
                + "".join(f"test tests::case_{i} ... ok\n" for i in range(12))
                + "test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
            )
            stream_b = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": "aice splice << 'EOF'\n=== tests/cli_contract.rs:overwrite ===\n" + "x" * 200 + "…"}, "output": long_cargo_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "44444444-1111-4222-8333-555555555555", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_b = gemini_driver.parse_stream_and_audit(stream_b, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_b["surface_usage"]["inferred_truncated_verifies"], 0, parsed_b["surface_usage"])
            self.assertEqual(parsed_b["routingStats"]["directOps"], 1, parsed_b["routingStats"])

    def test_strip_heredoc_bodies_quoted_delimiters_and_adversarial_bypasses(self) -> None:
        """Wave 3b: quoted heredoc delimiters (<< 'EOF', << \"EOF\", <<- 'EOF', <<\\EOF) are stripped cleanly without weakening bypass detection."""
        import arms  # noqa: PLC0415

        guard_ns: dict = {}
        exec(compile(arms.ARM_GUARD_SCRIPT, "guard.py", "exec"), guard_ns)
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)

        safe_heredocs = [
            "aice splice << 'EOF'\n=== src/models.hpp:overwrite ===\n#include <vector>\nif (a > b) find(x); cat(y);\nEOF",
            'aice splice << "EOF"\n=== src/app.py:overwrite ===\n# cat src/x.py > out.txt\nx = 1 > 0\nEOF',
            "aice splice <<- 'EOF'\n\t=== src/app.py:overwrite ===\n\t# sed -i foo >> bar\n\tEOF",
            "aice splice <<\\EOF\n=== src/app.py:overwrite ===\n# find . | tee out.txt\nEOF",
            # Truncated 400-char audit preview (no closing EOF) with C++ angle brackets & `>`
            "aice splice << 'EOF'\n=== src/models.hpp:overwrite ===\n#include <algorithm>\nstd::vector<int> v;\nif (a > b) return;",
            # Multiline aice verify 'bash -c ...' with inner <<"PY" must stay unsplit
            'aice verify \'bash -c "\nset -e\npython3 - <<"PY"\nprint(1 > 0)\nPY\n"\'',
        ]
        hostile_bypasses = [
            # Chained real bypass AFTER valid heredoc close
            "aice splice << 'EOF'\n=== src/a.py:overwrite ===\nx = 1\nEOF\nsed -i 's/1/2/' src/a.py",
            # Quoted `<< 'FAKE'` inside echo must NOT swallow subsequent `cat`
            "echo \"not << 'FAKE'\" && cat src/a.py",
            # Real cat heredoc write
            "cat << 'EOF' > src/a.py\nhello\nEOF",
            # Inline python heredoc file write
            "python3 - << 'PY'\nopen('src/a.py', 'w').write('x')\nPY",
            "bash -c 'echo x > src/a.py'",
            "sed -i 's/a/b/' src/a.py",
            "echo x | tee src/a.py",
        ]
        for label, fn in (
            ("ARM_GUARD_SCRIPT._is_shell_file_bypass", guard_ns["_is_shell_file_bypass"]),
            ("AICE_OBSERVER_SCRIPT._is_executed_shell_bypass", obs_ns["_is_executed_shell_bypass"]),
        ):
            for cmd in safe_heredocs:
                self.assertFalse(fn(cmd), f"{label} falsely flagged safe heredoc/verify: {cmd!r}")
            for cmd in hostile_bypasses:
                self.assertTrue(fn(cmd), f"{label} missed hostile bypass: {cmd!r}")

    def test_failed_aice_splice_err_exit0_counts_zero_direct_ops(self) -> None:
        """Wave 3b: failed `aice splice` emitting `ERR ... Path outside allowed project roots` with 0 OK hits in exit-0 chained shell must count 0 directOps."""
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory() as td:
            audit_log = Path(td) / "audit.jsonl"
            audit_log.write_text("", encoding="utf-8")
            # Exact cpp__polyglot_rules Step-23 CLI stream[54] repro
            failed_splice_cmd = (
                "aice splice << 'EOF'\n"
                "=== /tmp/polyglot_broken_test/migrations/V1__init.sql:overwrite ===\n"
                "CREATE TABLE accounts (id INT);\n"
                "…"
            )
            failed_splice_out = (
                "Command exited with code 0.\n\nCommand output:\n"
                "ERR /tmp/polyglot_broken_test/migrations/V1__init.sql:1:1 - Path outside allowed project roots: /tmp/polyglot_broken_test/migrations/V1__init.sql\r\n"
                '{"ok": false, "valid": false, "pack": "/tmp/polyglot_broken_test"}\r\n'
                "exit=1\r\n"
            )
            stream_a = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": failed_splice_cmd}, "output": failed_splice_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "55555555-1111-4222-8333-666666666666", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_a = gemini_driver.parse_stream_and_audit(stream_a, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_a["routingStats"]["directOps"], 0, parsed_a["routingStats"])
            self.assertEqual(parsed_a["turns_and_tools"]["aice_splice_failed"], 1, parsed_a["turns_and_tools"])
            self.assertEqual(parsed_a["turns_and_tools"]["aice_tool_failed"], 1, parsed_a["turns_and_tools"])

            # Multi-splice with exit 0 where splice #1 commits (`OK ...`) and splice #2 fails (`ERR ...`) -> counts 1 directOp
            multi_cmd = (
                "aice splice << 'EOF'\n=== src/a.sql:overwrite ===\nSELECT 1;\nEOF\n"
                "aice splice << 'EOF'\n=== /tmp/out.sql:overwrite ===\nSELECT 2;\nEOF\n"
                "echo done"
            )
            multi_out = (
                "Command exited with code 0.\n\nCommand output:\n"
                "OK src/a.sql (-10t)\n"
                "ERR /tmp/out.sql:1:1 - Path outside allowed project roots: /tmp/out.sql\n"
                "done\n"
            )
            stream_b = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": multi_cmd}, "output": multi_out}}}),
                json.dumps({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "66666666-1111-4222-8333-777777777777", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_b = gemini_driver.parse_stream_and_audit(stream_b, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_b["routingStats"]["directOps"], 1, parsed_b["routingStats"])
            self.assertEqual(parsed_b["turns_and_tools"]["aice_splice_failed"], 1, parsed_b["turns_and_tools"])

    def test_posix_single_quote_escape_in_aice_verify_and_failed_splice_plus_search_parity(self) -> None:
        """Wave 4a: POSIX `'\\''` inside `aice verify 'bash -c '\\''...'` must NOT split into bypass segments; failed splice chained with `aice search` must count `search`."""
        import arms  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415

        guard_ns: dict = {}
        exec(compile(arms.ARM_GUARD_SCRIPT, "guard.py", "exec"), guard_ns)
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)

        # Exact bash__polyglot_rules arm_audit[26]/[35]/[36] pattern
        verify_posix_esc = (
            "aice search RuleFinding && aice verify 'bash -c '\\''\n"
            "set -e\n"
            'TMP_DIR="/tmp/test_polyglot_p2_$$"\n'
            'python3 -c "\n'
            "import json, sys\n"
            "from pathlib import Path\n"
            'd = json.loads(Path("rules_pack/policies.jsonc").read_text())\n'
            "assert d[\\\"ok\\\"] is True\n"
            "\" \"$OUT\"\n'\\'''"
        )
        chained_real_bypass = verify_posix_esc + "\ncat src/main.sh"
        for label, fn in (
            ("ARM_GUARD_SCRIPT._is_shell_file_bypass", guard_ns["_is_shell_file_bypass"]),
            ("AICE_OBSERVER_SCRIPT._is_executed_shell_bypass", obs_ns["_is_executed_shell_bypass"]),
        ):
            self.assertFalse(fn(verify_posix_esc), f"{label} falsely split POSIX '\\'' inside aice verify")
            self.assertTrue(fn(chained_real_bypass), f"{label} missed chained cat after POSIX '\\'' aice verify")
            self.assertTrue(fn("bash -c 'echo x > src/a.py'"), f"{label} missed bash -c write redirection")

        # Exact cpp__ledger stream[246]: failed `aice splice :delete` followed by `aice search` (exit 0) -> 1 directOp
        with tempfile.TemporaryDirectory() as td:
            audit_log = Path(td) / "audit.jsonl"
            audit_log.write_text("", encoding="utf-8")
            cmd_ok_search = (
                "aice splice << 'EOF'\n=== tmp_batch.jsonl :delete ===\nEOF\n"
                'aice search "\\bPosting\\b"'
            )
            out_ok_search = (
                "Command exited with code 0.\n\nCommand output:\n"
                "❌ Error splicing <batch-splice>:\r\n"
                "ERR tmp_batch.jsonl:1:1 - Cannot delete without a target symbol or line range on 'tmp_batch.jsonl'.\r\n"
                "// #1 src/model.hpp [L12-L12]\r\n"
            )
            stream_ok = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_ok_search}, "output": out_ok_search}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "88888888-1111-4222-8333-999999999999", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_ok = gemini_driver.parse_stream_and_audit(stream_ok, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_ok["routingStats"]["directOps"], 1, parsed_ok["routingStats"])
            self.assertEqual(parsed_ok["turns_and_tools"]["aice_splice_failed"], 1, parsed_ok["turns_and_tools"])

            # Adversarial negative gate: `&&` short-circuit (exit 2) must NOT count unexecuted `aice search`
            cmd_short = (
                "aice splice << 'EOF' && aice search \"\\bPosting\\b\"\n"
                "=== tmp_batch.jsonl :delete ===\nEOF"
            )
            out_short = (
                "Command exited with code 2.\n\nCommand output:\n"
                "❌ Error splicing <batch-splice>:\r\n"
                "ERR tmp_batch.jsonl:1:1 - Cannot delete without a target symbol or line range on 'tmp_batch.jsonl'.\r\n"
            )
            stream_short = [
                json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": "DONE", "tool_name": "run_command", "tool_info": {"name": "run_command", "parameters": {"CommandLine": cmd_short}, "output": out_short}}}),
                json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "99999999-1111-4222-8333-000000000000", "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10}}}),
            ]
            parsed_short = gemini_driver.parse_stream_and_audit(stream_short, "gemini_aice_cli", audit_log, 0, 0)
            self.assertEqual(parsed_short["routingStats"]["directOps"], 0, parsed_short["routingStats"])

    def test_hook_denied_compound_command_with_aice_splice_is_not_counted_as_aice_error_or_op(self) -> None:
        import gemini_driver  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_s24_hook_deny_") as td:
            audit_log = Path(td) / "arm_audit.jsonl"
            audit_log.write_text("", encoding="utf-8")
            cmd = (
                "rm src/Models/RuleFinding.php && aice splice << 'EOF'\n"
                "=== src/Validator/PackValidator.php ===\n<<<\nold\n===\nnew\n>>>\nEOF"
            )
            stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "ERROR",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": cmd},
                            "error": {
                                "type": "TOOL_ERROR",
                                "message": "tool call denied by pre-tool hook: AICE enabled (mode=cli): Use aice read/splice instead of run_command (rm).",
                            },
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "aaaa2222-1111-4222-8333-cccc33333333",
                        "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10},
                    },
                }),
            ]
            parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0)
            tt = parsed["turns_and_tools"]
            self.assertEqual(tt["aice_tool_failed"], 0, tt)
            self.assertEqual(tt["aice_splice_failed"], 0, tt)
            self.assertEqual(tt["aice_splice_calls"], 0, tt)
            self.assertEqual(parsed["surface_usage"]["aice_cli_calls"], 0, parsed["surface_usage"])
            self.assertEqual(parsed["routingStats"]["directOps"], 0, parsed["routingStats"])
            self.assertEqual(tt["shell_cmd_failed"], 1, tt)

    def test_external_fallback_extra_bypasses_positive_and_negative_disproof(self) -> None:
        import gemini_driver  # noqa: PLC0415

        ws = "/tmp/fake_arena_ws/php_proj"
        # Helper unit checks: strict external absolute path only
        self.assertEqual(
            gemini_driver._count_external_fallback_segments(
                "cat /tmp/out1.json\ncat /tmp/out2.json\ncat << 'EOF' > /tmp/p/a.json\n{}\nEOF\n",
                ws,
            ),
            3,
        )
        # Negative disproofs: NEVER exempt mixed repo path, .., $VAR, or path inside ws
        self.assertEqual(
            gemini_driver._count_external_fallback_segments("cat /tmp/a.json src/secret.php", ws),
            0,
        )
        self.assertEqual(
            gemini_driver._count_external_fallback_segments("cat /tmp/../etc/passwd", ws),
            0,
        )
        self.assertEqual(
            gemini_driver._count_external_fallback_segments('cat "$FILE"', ws),
            0,
        )
        self.assertEqual(
            gemini_driver._count_external_fallback_segments(f"cat {ws}/src/secret.php", ws),
            0,
        )

        # End-to-end parse_stream_and_audit: WITHOUT matching external_path fallback record -> 0
        with tempfile.TemporaryDirectory(prefix="aice_s24_ext_fb_") as td:
            root = Path(td)
            audit_log = root / "arm_audit.jsonl"
            audit_log.write_text("", encoding="utf-8")
            routing_log = root / "routing.jsonl"
            stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "rm -rf /tmp/pr_x && cat /tmp/pr_x/a.json && cat /tmp/pr_x/b.json"},
                            "output": "Command exited with code 0.\n",
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "bbbb2222-1111-4222-8333-cccc44444444",
                        "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10},
                    },
                }),
            ]
            # No external_path record -> must stay 0
            routing_log.write_text("", encoding="utf-8")
            p_no = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0, routing_log_path=routing_log)
            self.assertEqual(p_no["surface_usage"]["external_fallback_extra_bypasses"], 0)

            # Matching external_path fallback record -> counts both strictly external /tmp/pr_x/*.json cats
            routing_log.write_text(
                json.dumps({
                    "projectRoot": ws,
                    "tool": "run_command",
                    "target": "/tmp/pr_x",
                    "routing": "fallback",
                    "reason": "external_path",
                }) + "\n",
                encoding="utf-8",
            )
            p_yes = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0, routing_log_path=routing_log)
            self.assertEqual(p_yes["surface_usage"]["external_fallback_extra_bypasses"], 2)


    # ---- Step 25_02: host-global AICE isolation in McpStateGuard ----
    _MD_USER_PRE = b"# My rules\nuse tabs\r\n\n"
    _MD_BLOCK = b"<!-- AICE:START v1 -->\nUse aice read.\n<!-- AICE:END -->\n"
    _MD_USER_POST = b"trailing user line, no newline"

    def _make_host(self, home: Path) -> dict[Path, tuple[str, int]]:
        import hashlib  # noqa: PLC0415

        g = home / ".gemini"
        files = {
            g / "GEMINI.md": (self._MD_USER_PRE + self._MD_BLOCK + self._MD_USER_POST, 0o640),
            g / "config" / "rules" / "aice.md": (b"aice rules\n", 0o600),
            g / "settings.json": (
                json.dumps({"theme": "x", "mcpServers": {"aice": {"command": "aice"}, "other": {"command": "o"}}}).encode(),
                0o644,
            ),
            g / "config" / "mcp_config.json": (
                json.dumps({"mcpServers": {"aice": {"command": "aice"}, "keep": {"command": "k"}}}).encode(),
                0o600,
            ),
            g / "antigravity-cli" / "mcp" / "aice" / "aice_read.json": (b'{"a":1}', 0o640),
            g / "antigravity-cli" / "mcp" / "aice" / "sub" / "x.json": (b"{}", 0o600),
        }
        out = {}
        for p, (raw, mode) in files.items():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(raw)
            p.chmod(mode)
            out[p] = (hashlib.sha256(raw).hexdigest(), mode)
        return out

    def _fingerprint(self, home: Path) -> dict[str, tuple[str, int]]:
        import hashlib  # noqa: PLC0415

        fp = {}
        for p in sorted((home / ".gemini").rglob("*")):
            rel = str(p.relative_to(home))
            if p.is_file():
                fp[rel] = (hashlib.sha256(p.read_bytes()).hexdigest(), p.stat().st_mode & 0o7777)
            else:
                fp[rel] = ("dir", p.stat().st_mode & 0o7777)
        return fp

    def _guard(self, home: Path, td: str):
        import arms  # noqa: PLC0415

        class _G(arms.McpStateGuard):
            def _query_aice_enabled(self) -> bool:
                return True

            def _apply_aice_mcp(self, enabled: bool) -> None:
                pass

        return _G(lock_path=Path(td) / "l.lock", gemini_home=home / ".gemini")

    def test_guard_isolates_and_restores_host_global_aice_normal_and_exception(self) -> None:
        for raise_exc in (False, True):
            with tempfile.TemporaryDirectory(prefix="aice_s25_guard_") as td:
                home = Path(td) / "home"
                self._make_host(home)
                before = self._fingerprint(home)
                g = home / ".gemini"
                try:
                    with self._guard(home, td) as guard:
                        guard.set_aice_mcp(False)  # native / coached / rtk / aice_cli
                        md = (g / "GEMINI.md").read_bytes()
                        self.assertEqual(md, self._MD_USER_PRE + self._MD_USER_POST)
                        self.assertNotIn(b"AICE:", md)
                        self.assertFalse((g / "config" / "rules" / "aice.md").exists())
                        st = json.loads((g / "settings.json").read_text())
                        self.assertNotIn("aice", st["mcpServers"])
                        self.assertIn("other", st["mcpServers"])
                        mc = json.loads((g / "config" / "mcp_config.json").read_text())
                        self.assertNotIn("aice", mc["mcpServers"])
                        self.assertIn("keep", mc["mcpServers"])
                        self.assertFalse((g / "antigravity-cli" / "mcp" / "aice").exists())
                        if raise_exc:
                            raise RuntimeError("forced")
                except RuntimeError:
                    self.assertTrue(raise_exc)
                self.assertEqual(self._fingerprint(home), before, f"raise_exc={raise_exc}")

    def test_guard_restore_deletes_files_that_did_not_exist_and_noop_without_isolation(self) -> None:
        with tempfile.TemporaryDirectory(prefix="aice_s25_guard_new_") as td:
            home = Path(td) / "home"
            (home / ".gemini").mkdir(parents=True)
            before = self._fingerprint(home)
            with self._guard(home, td) as guard:
                guard.set_aice_mcp(False)
                # something re-creates host artifacts mid-run
                (home / ".gemini" / "config" / "rules").mkdir(parents=True)
                (home / ".gemini" / "config" / "rules" / "aice.md").write_text("x")
                (home / ".gemini" / "antigravity-cli" / "mcp" / "aice").mkdir(parents=True)
                (home / ".gemini" / "antigravity-cli" / "mcp" / "aice" / "t.json").write_text("{}")
            self.assertFalse((home / ".gemini" / "config" / "rules" / "aice.md").exists())
            self.assertFalse((home / ".gemini" / "antigravity-cli" / "mcp" / "aice").exists())
        # Negative: lock-only guard (no bin / no gemini_home) never touches a host tree
        import arms  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_s25_guard_off_") as td:
            self.assertFalse(arms.McpStateGuard(lock_path=Path(td) / "l")._isolate_global)

    def test_strip_aice_marker_blocks_preserves_user_bytes_and_multiple_blocks(self) -> None:
        import arms  # noqa: PLC0415

        user = b"a\r\n  indented user\n"
        raw = user + self._MD_BLOCK + b"mid\n" + self._MD_BLOCK + b"end"
        self.assertEqual(arms._strip_aice_marker_blocks(raw), user + b"mid\nend")
        # Negative: no markers / unterminated START must not be mangled
        for untouched in (b"plain\n", b"<!-- AICE:START -->\nno end\n", b"<!-- OTHER:START -->x<!-- OTHER:END -->"):
            self.assertEqual(arms._strip_aice_marker_blocks(untouched), untouched)

    def test_guard_antigravity_mcp_config_empty_vs_valid_and_enter_exception_restore(self) -> None:
        import arms  # noqa: PLC0415

        # Case 1: 0-byte antigravity/mcp_config.json stays untouched (bytes + mode)
        with tempfile.TemporaryDirectory(prefix="aice_s25_ag_empty_") as td:
            home = Path(td) / "home"
            self._make_host(home)
            ag_cfg = home / ".gemini" / "antigravity" / "mcp_config.json"
            ag_cfg.parent.mkdir(parents=True, exist_ok=True)
            ag_cfg.write_bytes(b"")
            ag_cfg.chmod(0o644)
            before = self._fingerprint(home)
            with self._guard(home, td) as guard:
                guard.set_aice_mcp(False)
                self.assertEqual(ag_cfg.read_bytes(), b"")
                self.assertEqual(ag_cfg.stat().st_mode & 0o7777, 0o644)
            self.assertEqual(self._fingerprint(home), before)

        # Case 2: valid JSON antigravity/mcp_config.json has `aice` stripped (mode preserved) & restored
        with tempfile.TemporaryDirectory(prefix="aice_s25_ag_json_") as td:
            home = Path(td) / "home"
            self._make_host(home)
            ag_cfg = home / ".gemini" / "antigravity" / "mcp_config.json"
            ag_cfg.parent.mkdir(parents=True, exist_ok=True)
            ag_cfg.write_bytes(
                json.dumps({"mcpServers": {"aice": {"command": "aice"}, "keep": {"command": "k"}}}).encode()
            )
            ag_cfg.chmod(0o600)
            before = self._fingerprint(home)
            with self._guard(home, td) as guard:
                guard.set_aice_mcp(False)
                data = json.loads(ag_cfg.read_text(encoding="utf-8"))
                self.assertNotIn("aice", data["mcpServers"])
                self.assertIn("keep", data["mcpServers"])
                self.assertEqual(ag_cfg.stat().st_mode & 0o7777, 0o600)
            self.assertEqual(self._fingerprint(home), before)

        # Case 3: exception partway through __enter__ restores host global files byte-identically
        with tempfile.TemporaryDirectory(prefix="aice_s25_enter_exc_") as td:
            home = Path(td) / "home"
            self._make_host(home)
            before = self._fingerprint(home)

            class _BoomGuard(arms.McpStateGuard):
                def _query_aice_enabled(self) -> bool:
                    return True

                def _apply_aice_mcp(self, enabled: bool) -> None:
                    pass

                def isolate_host_global_aice(self) -> None:
                    super().isolate_host_global_aice()
                    raise RuntimeError("boom in __enter__")

            g = _BoomGuard(lock_path=Path(td) / "l.lock", gemini_home=home / ".gemini")
            with self.assertRaisesRegex(RuntimeError, "boom in __enter__"):
                g.__enter__()
            self.assertEqual(self._fingerprint(home), before)

    # ---- Step 25_02: agy schema-rejection exclusion ----
    def test_agy_schema_rejection_excluded_but_real_aice_errors_never_masked(self) -> None:
        import gemini_driver  # noqa: PLC0415

        f = gemini_driver._is_agy_schema_rejection
        self.assertTrue(f(True, "", "invalid arguments: missing required field CommandLine"))
        self.assertFalse(f(False, "", "invalid arguments: x"))
        # Spawned aice with non-zero exit / bad flags / stderr errors are NEVER masked
        self.assertFalse(f(True, "Command exited with code 2.\n\nCommand output:\nerror: unknown option --x", ""))
        self.assertFalse(f(True, "Command exited with code 1.\n\nCommand output:\ninvalid arguments: x", ""))
        self.assertFalse(f(True, "", "error: unknown option --bogus"))
        self.assertFalse(f(True, "", "❌ Error splicing foo invalid arguments: bar"))
        self.assertFalse(f(True, "", "some other tool error"))

        with tempfile.TemporaryDirectory(prefix="aice_s25_schema_") as td:
            audit_log = Path(td) / "a.jsonl"
            audit_log.write_text("", encoding="utf-8")

            def run(out: str, err: str, state: str):
                info = {"name": "run_command", "parameters": {"CommandLine": "aice read src/a.rs"}, "output": out}
                if err:
                    info["error"] = {"type": "TOOL_ERROR", "message": err}
                stream = [
                    json.dumps({"event": "step_update", "step_update": {"step_type": "tool", "state": state, "tool_name": "run_command", "tool_info": info}}),
                    json.dumps({"event": "result", "result": {"status": "SUCCESS", "conversation_id": "bbbb2222-1111-4222-8333-cccc33333333", "usage": {"input_tokens": 5, "cache_read_tokens": 0, "output_tokens": 1}}}),
                ]
                return gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0)

            rej = run("", "invalid arguments: bad schema", "ERROR")
            self.assertEqual(rej["surface_usage"]["aice_cli_calls"], 0, rej["surface_usage"])
            self.assertEqual(rej["turns_and_tools"]["aice_tool_failed"], 0)
            real = run("Command exited with code 2.\n\nCommand output:\nerror: unknown option --zz\n", "", "DONE")
            self.assertEqual(real["surface_usage"]["aice_cli_calls"], 1, real["surface_usage"])

    # ---- Step 26_05: explicit AICE MCP spill detection & loud surfacing ----
    def test_aice_mcp_spills_counted_and_surfaced_loudly_across_runner(self) -> None:
        import io
        from contextlib import redirect_stdout
        from unittest.mock import patch

        import gemini_driver  # noqa: PLC0415
        import parity  # noqa: PLC0415
        import report  # noqa: PLC0415
        import triage  # noqa: PLC0415

        with tempfile.TemporaryDirectory(prefix="aice_s26_spill_") as td:
            root = Path(td)
            audit_log = root / "audit.jsonl"
            audit_log.write_text("", encoding="utf-8")

            # Clean MCP stream -> 0 spills
            clean_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "aice_read",
                        "tool_info": {
                            "name": "aice_read",
                            "parameters": {"path": "src/lib.rs:1-40"},
                            "output": "pub fn ok() {}\n",
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "11111111-1111-4111-8111-111111111111",
                        "usage": {"input_tokens": 10, "cache_read_tokens": 0, "output_tokens": 2},
                    },
                }),
            ]
            clean_parsed = gemini_driver.parse_stream_and_audit(
                clean_stream, "gemini_aice_mcp", audit_log, 0, 0
            )
            self.assertEqual(clean_parsed["turns_and_tools"]["aice_mcp_spills"], 0)
            self.assertEqual(clean_parsed["turns_and_tools"]["aice_mcp_output_txt_spills"], 0)

            # Synthetic MCP spill: 1x direct aice_read output.txt + 1x call_mcp_tool > 8,800B
            spill_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "aice_read",
                        "tool_info": {
                            "name": "aice_read",
                            "parameters": {"path": "docs/RFC.md:1-40"},
                            "output": "The tool's output was truncated. See file:///tmp/steps/3/output.txt",
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "call_mcp_tool",
                        "tool_info": {
                            "name": "call_mcp_tool",
                            "parameters": {"ServerName": "aice", "ToolName": "aice_read", "Arguments": {"path": "src/big.rs"}},
                            "output": "x" * 9_001,
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "22222222-2222-4222-8222-222222222222",
                        "usage": {"input_tokens": 10, "cache_read_tokens": 0, "output_tokens": 2},
                    },
                }),
            ]
            spill_parsed = gemini_driver.parse_stream_and_audit(
                spill_stream, "gemini_aice_mcp", audit_log, 0, 0
            )
            self.assertEqual(spill_parsed["turns_and_tools"]["aice_mcp_spills"], 2)
            self.assertEqual(spill_parsed["turns_and_tools"]["aice_mcp_output_txt_spills"], 1)

            # parity.py must fail loudly on aice_mcp_spills > 0
            fake_doc = {"status": "PASS", "summary": {"fail": 0}, "routingLedger": {"readable": True}, "routingStats": {"directOps": 2, "hookRoutedOps": 0, "hookBlockedOps": 0, "fallbackOps": 0, "fallbackReasons": {}}}
            fake_gain = {"routingStats": {"directOps": 2, "hookRoutedOps": 0, "hookBlockedOps": 0, "fallbackOps": 0, "fallbackReasons": {}}}
            fake_an = {"sessionCount": 1, "routingStats": {"directOps": 2, "hookRoutedOps": 0, "hookBlockedOps": 0, "fallbackOps": 0, "fallbackReasons": {}}, "transcriptSummary": {"aiceToolCalls": 2, "nativeFileBypasses": 0}, "frictionAudit": {"telemetryErrorsCount": 0}}
            with patch.object(parity, "_run_json_cmd", side_effect=[(0, fake_doc, ""), (0, fake_gain, ""), (0, fake_an, "")]):
                par_fail = parity.verify_post_hoc_parity(
                    root, Path("/bin/true"), root, root, spill_parsed
                )
            self.assertFalse(par_fail["parity_ok"])
            self.assertEqual(par_fail["aice_mcp_spills"], 2)
            self.assertTrue(any("aice_mcp_spills=2" in m for m in par_fail["mismatches"]), par_fail["mismatches"])

            with patch.object(parity, "_run_json_cmd", side_effect=[(0, fake_doc, ""), (0, fake_gain, ""), (0, fake_an, "")]):
                par_ok = parity.verify_post_hoc_parity(
                    root, Path("/bin/true"), root, root, clean_parsed
                )
            self.assertEqual(par_ok["aice_mcp_spills"], 0)

            # triage.py must count and print loud warning
            res_dir = root / "results"
            art_spill = res_dir / "artifacts" / "r_spill"
            art_spill.mkdir(parents=True)
            (art_spill / "stream.jsonl").write_text("\n".join(spill_stream) + "\n", encoding="utf-8")
            raw_row = {
                "provenance": {"run_id": "r_spill", "case_id": "HO33", "tier": "C", "arm": "gemini_aice_mcp", "repeat_idx": 1, "git_commit": "abc", "git_dirty": False, "aice_binary_sha256": "deadbeef"},
                "status": "PASS",
                "correctness": {"oracle_passed": True, "compiler_ok": True, "tests_passed": 1, "tests_total": 1, "diff_scope_ok": True, "rollback_ok": True, "silent_corruptions": 0, "passthrough_count": 0, "changed_files": [], "errors": []},
                "quality": {"visible_tests_passed": 1, "visible_tests_total": 1, "hidden_tests_passed": 0, "hidden_tests_total": 0, "new_tests_added": 0, "lint_ok": True, "lint_warnings": 0},
                "turns_and_tools": spill_parsed["turns_and_tools"],
                "surface_usage": spill_parsed["surface_usage"],
                "provider_usage": spill_parsed["provider_usage"],
                "timing": {"wall_ms": 100.0, "oracle_ms": 10.0},
            }
            raw_jsonl = res_dir / "raw_runs.jsonl"
            raw_jsonl.write_text(json.dumps(raw_row) + "\n", encoding="utf-8")
            t_rep = triage.analyze_results_dir(res_dir)
            self.assertEqual(t_rep["aice_mcp_spills_count"], 2)
            self.assertEqual(t_rep["aice_mcp_output_txt_spills_count"], 1)
            self.assertEqual(t_rep["arm_summary"]["gemini_aice_mcp"]["aice_mcp_spills"], 2)
            buf = io.StringIO()
            with redirect_stdout(buf):
                triage._print_human(t_rep)
            self.assertIn("LOUD WARNING: 2 AICE MCP spill(s) detected!", buf.getvalue())
            self.assertIn("MCPSpill=2", buf.getvalue())

            # report.py must surface loud warning banner when aice_mcp_spills > 0
            out_md = res_dir / "REPORT.md"
            md = report.generate_report(raw_jsonl, {"model": "test", "git_commit": "abc", "git_dirty": False, "aice_binary_sha256": "deadbeef"}, out_md)
            self.assertIn("AICE MCP Output Spill Alert", md)
            self.assertIn("aice_mcp_spills=2", md)

            # Clean row emits no warning banner
            clean_row = json.loads(json.dumps(raw_row))
            clean_row["turns_and_tools"] = clean_parsed["turns_and_tools"]
            clean_row["surface_usage"] = clean_parsed["surface_usage"]
            raw_clean = res_dir / "raw_clean.jsonl"
            raw_clean.write_text(json.dumps(clean_row) + "\n", encoding="utf-8")
            md_clean = report.generate_report(raw_clean, {"model": "test", "git_commit": "abc", "git_dirty": False, "aice_binary_sha256": "deadbeef"}, res_dir / "CLEAN.md")
            self.assertNotIn("AICE MCP Output Spill Alert", md_clean)

    # ---- Step 28_02: McpStateGuard hooks.json restore, sandbox isolation & loud aice_cli_spills ----
    def test_guard_snapshots_isolates_and_restores_hooks_json_byte_exact(self) -> None:
        import hashlib  # noqa: PLC0415
        import stat  # noqa: PLC0415

        orig_hooks = (
            json.dumps(
                {
                    "aice-guard": {
                        "PreToolUse": [
                            {
                                "matcher": ".*",
                                "hooks": [{"type": "command", "command": "aice agents hook --hook=active", "timeout": 5}],
                            }
                        ]
                    },
                    "rtk-token-optimizer": {
                        "PreToolUse": [
                            {
                                "matcher": "run_command",
                                "hooks": [{"type": "command", "command": "rtk-agy-hook", "timeout": 5}],
                            }
                        ]
                    },
                    "view-file-guard": {
                        "PreToolUse": [
                            {
                                "matcher": "view_file",
                                "hooks": [{"type": "command", "command": "view-file-guard", "timeout": 5}],
                            }
                        ]
                    },
                },
                indent=2,
            ).encode("utf-8")
            + b"\n"
        )
        orig_sha = hashlib.sha256(orig_hooks).hexdigest()

        for raise_exc in (False, True):
            with tempfile.TemporaryDirectory(prefix="aice_s28_hooks_guard_") as td:
                home = Path(td) / "home"
                self._make_host(home)
                hooks_p = home / ".gemini" / "config" / "hooks.json"
                hooks_p.write_bytes(orig_hooks)
                hooks_p.chmod(0o600)
                before = self._fingerprint(home)
                try:
                    with self._guard(home, td) as guard:
                        self.assertIn(hooks_p, guard._global_files)
                        # Isolation strips aice-guard while keeping unrelated hooks intact
                        cur = json.loads(hooks_p.read_text(encoding="utf-8"))
                        self.assertNotIn("aice-guard", cur)
                        self.assertIn("rtk-token-optimizer", cur)
                        self.assertIn("view-file-guard", cur)
                        self.assertEqual(stat.S_IMODE(hooks_p.stat().st_mode), 0o600)
                        # Simulate external mutation (e.g. agents setup) during run
                        hooks_p.write_bytes(b'{"mutated": true}\n')
                        hooks_p.chmod(0o644)
                        if raise_exc:
                            raise RuntimeError("boom_hooks")
                except RuntimeError:
                    self.assertTrue(raise_exc)
                self.assertEqual(hashlib.sha256(hooks_p.read_bytes()).hexdigest(), orig_sha)
                self.assertEqual(stat.S_IMODE(hooks_p.stat().st_mode), 0o600)
                self.assertEqual(self._fingerprint(home), before, f"raise_exc={raise_exc}")

        # Negative: when hooks.json did NOT exist before, creating it mid-run must remove it on exit
        with tempfile.TemporaryDirectory(prefix="aice_s28_hooks_absent_") as td:
            home = Path(td) / "home"
            self._make_host(home)
            hooks_p = home / ".gemini" / "config" / "hooks.json"
            self.assertFalse(hooks_p.exists())
            with self._guard(home, td):
                hooks_p.write_text('{"aice-guard": {}}\n', encoding="utf-8")
            self.assertFalse(hooks_p.exists())

    def test_guard_respects_sandbox_env_vars_and_warns_or_blocks_live_home(self) -> None:
        import io  # noqa: PLC0415
        import os  # noqa: PLC0415
        from contextlib import redirect_stderr  # noqa: PLC0415
        from unittest.mock import patch  # noqa: PLC0415
        import arms  # noqa: PLC0415

        class _NoopAgyGuard(arms.McpStateGuard):
            def _query_aice_enabled(self) -> bool:
                return False

            def _apply_aice_mcp(self, enabled: bool) -> None:
                pass

        with tempfile.TemporaryDirectory(prefix="aice_s28_sandbox_") as td:
            root = Path(td)
            fake_live_home = root / "live_home"
            sandbox_agent_home = root / "sb_agent"
            sandbox_app_dir = root / "sb_app" / ".gemini" / "antigravity-cli"
            self._make_host(fake_live_home)
            self._make_host(sandbox_agent_home)
            self._make_host(root / "sb_app")
            live_before = self._fingerprint(fake_live_home)

            # 1. AICE_AGENT_HOME redirects McpStateGuard away from live $HOME/.gemini
            with patch.object(Path, "home", return_value=fake_live_home), patch.dict(
                os.environ,
                {"AICE_AGENT_HOME": str(sandbox_agent_home)},
                clear=False,
            ):
                os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                err_buf = io.StringIO()
                with redirect_stderr(err_buf):
                    with _NoopAgyGuard(
                        lock_path=root / "sb1.lock", isolate_global_rules=True
                    ) as g:
                        self.assertTrue(g._sandboxed)
                        self.assertFalse(g._mutating_live_home)
                        self.assertEqual(g._gemini_home, sandbox_agent_home / ".gemini")
                        self.assertIsNone(g.isolation_warning)
                self.assertEqual(self._fingerprint(fake_live_home), live_before)
                self.assertEqual(err_buf.getvalue(), "")

            # 2. ANTIGRAVITY_APP_DATA_DIR redirects without AICE_AGENT_HOME
            with patch.object(Path, "home", return_value=fake_live_home), patch.dict(
                os.environ,
                {"ANTIGRAVITY_APP_DATA_DIR": str(sandbox_app_dir)},
                clear=False,
            ):
                os.environ.pop("AICE_AGENT_HOME", None)
                with _NoopAgyGuard(
                    lock_path=root / "sb2.lock", isolate_global_rules=True
                ) as g:
                    self.assertTrue(g._sandboxed)
                    self.assertFalse(g._mutating_live_home)
                    self.assertEqual(g._gemini_home, root / "sb_app" / ".gemini")
                    self.assertEqual(g._mcp_schema_dir, sandbox_app_dir / "mcp" / "aice")
                self.assertEqual(self._fingerprint(fake_live_home), live_before)

            # 3. No sandbox env vars -> mutating live home emits explicit warning AND restores byte-exact
            with patch.object(Path, "home", return_value=fake_live_home), patch.dict(
                os.environ, {}, clear=False
            ):
                os.environ.pop("AICE_AGENT_HOME", None)
                os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                os.environ.pop("AICE_BENCH_REQUIRE_SANDBOX", None)
                err_buf = io.StringIO()
                with redirect_stderr(err_buf):
                    with _NoopAgyGuard(
                        lock_path=root / "live.lock", isolate_global_rules=True
                    ) as g:
                        self.assertFalse(g._sandboxed)
                        self.assertTrue(g._mutating_live_home)
                        self.assertIsNotNone(g.isolation_warning)
                self.assertIn("McpStateGuard WARNING", err_buf.getvalue())
                self.assertIn("hooks.json", err_buf.getvalue())
                self.assertEqual(self._fingerprint(fake_live_home), live_before)

            # 4. AICE_BENCH_REQUIRE_SANDBOX=1 refuses to mutate live $HOME/.gemini
            with patch.object(Path, "home", return_value=fake_live_home), patch.dict(
                os.environ, {"AICE_BENCH_REQUIRE_SANDBOX": "1"}, clear=False
            ):
                os.environ.pop("AICE_AGENT_HOME", None)
                os.environ.pop("ANTIGRAVITY_APP_DATA_DIR", None)
                with self.assertRaisesRegex(RuntimeError, "refusing to mutate live"):
                    with _NoopAgyGuard(
                        lock_path=root / "block.lock", isolate_global_rules=True
                    ):
                        pass
                self.assertEqual(self._fingerprint(fake_live_home), live_before)

    def test_aice_cli_spills_counted_and_surfaced_loudly_in_driver_and_triage(self) -> None:
        import io  # noqa: PLC0415
        from contextlib import redirect_stdout  # noqa: PLC0415

        import config  # noqa: PLC0415
        import gemini_driver  # noqa: PLC0415
        import triage  # noqa: PLC0415

        self.assertEqual(config.CLI_SPILL_BYTE_LIMIT, 8_800)

        with tempfile.TemporaryDirectory(prefix="aice_s28_cli_spill_") as td:
            root = Path(td)
            audit_log = root / "audit.jsonl"
            audit_log.write_text(
                json.dumps({
                    "tool": "run_command",
                    "hook_routed": True,
                    "command": "cat src/huge.rs",
                    "rewritten_command": "AICE_HOOK_ROUTED=1 aice read src/huge.rs",
                }) + "\n",
                encoding="utf-8",
            )

            # Boundary & negative controls:
            # - aice read at 8,795 B and exact 8,800 B -> 0 spills
            # - unrelated cargo test at 15,000 B -> 0 aice_cli_spills
            # - hook-denied aice read -> 0 aice_cli_spills
            clean_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/safe.rs"},
                            "output": "b" * 8_795,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/exact.rs"},
                            "output": "a" * 8_800,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "cargo test"},
                            "output": "z" * 15_000,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "ERROR",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/x.rs"},
                            "output": "output.txt",
                            "error": {"message": "tool call denied by pre-tool hook"},
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "33333333-3333-4333-8333-333333333333",
                        "usage": {"input_tokens": 10, "cache_read_tokens": 0, "output_tokens": 2},
                    },
                }),
            ]
            empty_audit = root / "empty.jsonl"
            empty_audit.write_text("", encoding="utf-8")
            clean_parsed = gemini_driver.parse_stream_and_audit(
                clean_stream, "gemini_aice_cli", empty_audit, 0, 0
            )
            self.assertEqual(clean_parsed["turns_and_tools"]["aice_cli_spills"], 0)
            self.assertEqual(clean_parsed["turns_and_tools"]["aice_cli_output_txt_spills"], 0)

            # Real CLI spills (> 8,800 B or output.txt):
            # 1) direct aice read 8,801 B (> 8,800 B)
            # 2) direct aice search with output.txt truncation banner
            # 3) hook-routed cat -> AICE_HOOK_ROUTED=1 aice read 10,200 B
            # 4) direct aice read at 9,000 B (> 8,800 B -> IS a CLI spill!)
            # 5) direct aice read at 8,795 B (<= 8,800 B -> NOT a CLI spill)
            spill_stream = [
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/big.rs"},
                            "output": "x" * 8_801,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice search foo src/"},
                            "output": "The tool's output was truncated. See file:///tmp/steps/8/output.txt",
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "cat src/huge.rs"},
                            "output": "y" * 10_200,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/mid.rs"},
                            "output": "m" * 9_000,
                        },
                    },
                }),
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "run_command",
                        "tool_info": {
                            "name": "run_command",
                            "parameters": {"CommandLine": "aice read src/under.rs"},
                            "output": "u" * 8_795,
                        },
                    },
                }),
                json.dumps({
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": "44444444-4444-4444-8444-444444444444",
                        "usage": {"input_tokens": 10, "cache_read_tokens": 0, "output_tokens": 2},
                    },
                }),
            ]
            spill_parsed = gemini_driver.parse_stream_and_audit(
                spill_stream, "gemini_aice_cli", audit_log, 0, 0
            )
            self.assertEqual(spill_parsed["turns_and_tools"]["aice_cli_spills"], 4)
            self.assertEqual(spill_parsed["turns_and_tools"]["aice_cli_output_txt_spills"], 1)
            self.assertEqual(spill_parsed["turns_and_tools"]["aice_mcp_spills"], 0)

            # triage.py counts direct aice_cli_* spills (> 8,800 B or output.txt) loudly
            res_dir = root / "results"
            art = res_dir / "artifacts" / "r_cli_spill"
            art.mkdir(parents=True)
            (art / "stream.jsonl").write_text("\n".join(spill_stream) + "\n", encoding="utf-8")
            raw_row = {
                "provenance": {"run_id": "r_cli_spill", "case_id": "HO33", "tier": "C", "arm": "gemini_aice_cli", "repeat_idx": 1, "git_commit": "abc", "git_dirty": False, "aice_binary_sha256": "deadbeef"},
                "status": "PASS",
                "correctness": {"oracle_passed": True, "compiler_ok": True, "tests_passed": 1, "tests_total": 1, "diff_scope_ok": True, "rollback_ok": True, "silent_corruptions": 0, "passthrough_count": 0, "changed_files": [], "errors": []},
                "quality": {"visible_tests_passed": 1, "visible_tests_total": 1, "hidden_tests_passed": 0, "hidden_tests_total": 0, "new_tests_added": 0, "lint_ok": True, "lint_warnings": 0},
                "turns_and_tools": spill_parsed["turns_and_tools"],
                "surface_usage": spill_parsed["surface_usage"],
                "provider_usage": spill_parsed["provider_usage"],
                "timing": {"wall_ms": 100.0, "oracle_ms": 10.0},
            }
            (res_dir / "raw_runs.jsonl").write_text(json.dumps(raw_row) + "\n", encoding="utf-8")
            t_rep = triage.analyze_results_dir(res_dir)
            # In stream.jsonl alone, direct aice_cli_read (8,801B + 9,000B) + aice_cli_search (output.txt) = 3 (8,795B <= 8,800B excluded!)
            self.assertEqual(t_rep["aice_cli_spills_count"], 3)
            self.assertEqual(t_rep["aice_cli_output_txt_spills_count"], 1)
            self.assertEqual(t_rep["arm_summary"]["gemini_aice_cli"]["aice_cli_spills"], 3)
            buf = io.StringIO()
            with redirect_stdout(buf):
                triage._print_human(t_rep)
            out = buf.getvalue()
            self.assertIn("LOUD WARNING: 3 AICE CLI spill(s) detected!", out)
            self.assertIn("CLISpill=3", out)
            self.assertIn("[AICE_CLI_SPILL]", out)


if __name__ == "__main__":
    unittest.main()
