"""Tier 4 Step 23 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers Step 23 fixes end-to-end:
  T4-S23-01  PL/pgSQL `$body$` with nested `$$...$$` passes SyntaxFirewall; unclosed `BEGIN` fails Exit 2
  T4-S23-02  Blank/empty PHP payload validates without `php_only None`; broken PHP fails Exit 2
  T4-S23-03  `--manifest` rejection + heredoc/`aice_splice` hint; `:delete --force` truncates cleanly while bare `:delete` fails Exit 2
  T4-S23-04  `aice verify`, `aice doctor`, `aice agents hook --hook=active`; MCP `server/discover` `-32601` silent in `errors.jsonl` + `-32602` arg hints
"""

from __future__ import annotations

import json
import unittest
from typing import Any

from harness.adapter import AiceAdapter
from harness.assertions import assert_exit_code
from harness.reporting import e2e_case
from harness.sandbox import Sandbox


def _mcp_raw(
    adapter: AiceAdapter,
    sb: Sandbox,
    reqs: list[dict[str, Any]],
    extra_env: dict[str, str] | None = None,
) -> dict[int, dict[str, Any]]:
    """Drive a real `aice mcp` stdio session with arbitrary JSON-RPC requests."""
    all_reqs: list[dict[str, Any]] = [
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "e2e-s23", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        *reqs,
    ]
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in all_reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin, env_overrides=extra_env)
    out = [json.loads(line) for line in res.stdout.splitlines() if line.strip()]
    return {m["id"]: m for m in out if isinstance(m.get("id"), int)}


class TestTier4Step23(unittest.TestCase):
    """Step 23 end-to-end verification against the compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-S23-01",
        tier=4,
        feature="F03",
        title="PL/pgSQL $body$ with nested $$...$$ passes SyntaxFirewall while unclosed BEGIN fails Exit 2",
        tags=("step23", "sql", "plpgsql", "firewall"),
    )
    def test_s23_01_plpgsql_dollar_quoting_and_unclosed_begin(self) -> None:
        valid_sql = (
            "CREATE TABLE accounts (id INT PRIMARY KEY, balance INT NOT NULL);\n"
            "CREATE OR REPLACE FUNCTION safe_note() RETURNS text LANGUAGE plpgsql AS $body$\n"
            "DECLARE\n"
            "  msg text := $$nested dollar literal with ; and BEGIN inside$$;\n"
            "BEGIN\n"
            "  RETURN msg;\n"
            "END;\n"
            "$body$;\n"
        )
        broken_sql = (
            "CREATE OR REPLACE FUNCTION broken_fn() RETURNS void LANGUAGE plpgsql AS $body$\n"
            "BEGIN\n"
            "  PERFORM 1;\n"
            "$body$;\n"
        )
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("migrations/V1__init.sql", "SELECT 1;\n")

            ok = self.adapter.run_raw(
                sb, ["splice"], stdin=f"=== migrations/V1__init.sql:overwrite ===\n{valid_sql}"
            )
            assert_exit_code(ok, 0, "valid PL/pgSQL $body$ with nested $$...$$")
            self.assertEqual((sb.ws / "migrations/V1__init.sql").read_text(encoding="utf-8"), valid_sql)

            bad = self.adapter.run_raw(
                sb, ["splice"], stdin=f"=== migrations/V1__init.sql:overwrite ===\n{broken_sql}"
            )
            assert_exit_code(bad, 2, "unclosed PL/pgSQL BEGIN must fail Exit 2")
            # Rollback: valid file must remain untouched on disk
            self.assertEqual((sb.ws / "migrations/V1__init.sql").read_text(encoding="utf-8"), valid_sql)

    @e2e_case(
        case_id="T4-S23-02",
        tier=4,
        feature="F03",
        title="Blank/empty PHP payload validates without php_only None error while broken PHP fails Exit 2",
        tags=("step23", "php", "firewall"),
    )
    def test_s23_02_blank_php_validates_and_broken_php_fails(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/Empty.php", "<?php\n")

            ok_blank = self.adapter.run_raw(
                sb, ["splice"], stdin="=== src/Blank.php:overwrite ===\n\n"
            )
            assert_exit_code(ok_blank, 0, "blank PHP file overwrite must pass")
            combined = ok_blank.stdout + "\n" + ok_blank.stderr
            self.assertNotIn("php_only", combined)

            bad_php = "<?php\nfunction broken( {\n    return 1;\n"
            bad = self.adapter.run_raw(
                sb, ["splice"], stdin=f"=== src/Empty.php:overwrite ===\n{bad_php}"
            )
            assert_exit_code(bad, 2, "broken PHP syntax must fail Exit 2")
            self.assertEqual((sb.ws / "src/Empty.php").read_text(encoding="utf-8"), "<?php\n")

    @e2e_case(
        case_id="T4-S23-03",
        tier=4,
        feature="F05",
        title="--manifest emits dedicated heredoc/aice_splice hint; :delete --force truncates cleanly while bare :delete fails Exit 2",
        tags=("step23", "splice", "cli-ergonomics"),
    )
    def test_s23_03_manifest_hint_and_delete_force_vs_bare(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/target.py", "def keep():\n    return 1\n")

            # 1. --manifest must emit dedicated rejection + heredoc / aice_splice hint
            man = self.adapter.run_raw(sb, ["splice", "--manifest", "patch.txt"])
            self.assertNotEqual(man.exit_code, 0, f"--manifest must fail: {man.stdout} {man.stderr}")
            man_out = (man.stdout + "\n" + man.stderr).lower()
            self.assertIn("manifest", man_out)
            self.assertTrue(
                "heredoc" in man_out or "aice_splice" in man_out or "stdin" in man_out,
                f"Expected heredoc/aice_splice/stdin hint, got: {man_out!r}",
            )

            # 2. Bare `:delete` without target symbol/line range fails Exit 2 and preserves file
            bare = self.adapter.run_raw(sb, ["splice"], stdin="=== src/target.py:delete ===\n")
            assert_exit_code(bare, 2, "bare :delete must fail Exit 2")
            self.assertIn("def keep", (sb.ws / "src/target.py").read_text(encoding="utf-8"))

            # 3. `:delete --force` truncates cleanly
            forced = self.adapter.run_raw(sb, ["splice"], stdin="=== src/target.py:delete --force ===\n")
            assert_exit_code(forced, 0, ":delete --force must succeed")
            self.assertEqual((sb.ws / "src/target.py").read_text(encoding="utf-8"), "")

    @e2e_case(
        case_id="T4-S23-04",
        tier=4,
        feature="F08",
        title="Rule 08 spine (verify, doctor, agents hook) + MCP server/discover silent -32601 & -32602 arg hints",
        tags=("step23", "mcp", "verify", "doctor", "hooks"),
    )
    def test_s23_04_rule08_spine_and_mcp_error_hygiene(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/app.py", "def add(a, b):\n    return a + b\n")

            telem_dir = sb.ws / ".aice_e2e_telem"
            telem_dir.mkdir(parents=True, exist_ok=True)
            err_log = telem_dir / "errors.jsonl"
            env = {
                "AICE_TELEMETRY_DIR": str(telem_dir),
                "AICE_TELEMETRY_PATH": str(telem_dir / "gains.jsonl"),
                "AICE_ROUTING_TELEMETRY_PATH": str(telem_dir / "routing.jsonl"),
                "AICE_TELEMETRY_ERRORS_PATH": str(err_log),
            }

            # 1. Rule 08 spine: verify, doctor, agents hook --hook=active
            ver = self.adapter.run_raw(sb, ["verify", "python3 -c 'print(42)'"], env_overrides=env)
            assert_exit_code(ver, 0, "aice verify")

            doc = self.adapter.run_raw(sb, ["doctor", "--json"], env_overrides=env)
            assert_exit_code(doc, 0, "aice doctor --json")
            doc_json = json.loads(doc.stdout)
            self.assertIn("summary", doc_json)

            hook = self.adapter.run_raw(
                sb,
                ["agents", "hook", "--hook=active"],
                stdin=json.dumps({"tool_name": "run_command", "tool_input": {"command": "pytest"}}),
                env_overrides=env,
            )
            assert_exit_code(hook, 0, "aice agents hook --hook=active")

            # 2. MCP: server/discover returns -32601 WITHOUT polluting errors.jsonl;
            #    unknown args `raw` on aice_read and `ServerName` on aice_splice emit crisp -32602 hints.
            by_id = _mcp_raw(
                self.adapter,
                sb,
                [
                    {"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {}},
                    {
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {"name": "aice_read", "arguments": {"path": "src/app.py", "raw": True}},
                    },
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "aice_splice",
                            "arguments": {"code": "=== src/app.py ===\n", "ServerName": "aice"},
                        },
                    },
                ],
                extra_env=env,
            )

            self.assertEqual(by_id[1].get("error", {}).get("code"), -32601, by_id[1])
            self.assertEqual(by_id[2].get("error", {}).get("code"), -32602, by_id[2])
            self.assertIn("raw", by_id[2]["error"]["message"])
            self.assertEqual(by_id[3].get("error", {}).get("code"), -32602, by_id[3])
            self.assertIn("ServerName", by_id[3]["error"]["message"])

            if err_log.is_file():
                err_txt = err_log.read_text(encoding="utf-8")
                self.assertNotIn("server/discover", err_txt, f"server/discover polluted errors.jsonl: {err_txt}")


if __name__ == "__main__":
    unittest.main()
