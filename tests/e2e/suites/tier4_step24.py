"""Tier 4 Step 24 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers Step 24 `rust-fixer-b` fixes end-to-end:
  T4-S24-01  Compact `// imports (L<start>-L<end>):` header on Go `:outline` and non-L1 slices (<= 160B); 0 bytes when L1/imports shown
  T4-S24-02  Read-only lint-loop `find` allowed in `agents hook --hook=active`, adversarial bypasses (`cat`, `-exec`, `sort -o`, `uniq` out) denied
  T4-S24-03  MCP `-32602` flat top-level hint for nested `ServerName`/`ToolName`/`Arguments` + exact 659B `tools/list` schema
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
) -> dict[int, dict[str, Any]]:
    all_reqs: list[dict[str, Any]] = [
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "e2e-s24", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        *reqs,
    ]
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in all_reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin)
    out = [json.loads(line) for line in res.stdout.splitlines() if line.strip()]
    return {m["id"]: m for m in out if isinstance(m.get("id"), int)}


def _hook_decision(out: dict[str, Any]) -> str | None:
    return out.get("decision") or (out.get("hookSpecificOutput") or {}).get("permissionDecision")


def _run_hook(adapter: AiceAdapter, sb: Sandbox, command: str) -> dict[str, Any]:
    payload = {
        "tool_name": "run_command",
        "tool_input": {"CommandLine": command, "Cwd": str(sb.ws)},
    }
    res = adapter.run_raw(sb, ["agents", "hook", "--hook=active"], stdin=json.dumps(payload))
    assert_exit_code(res, 0, f"hook should exit 0 for {command!r}")
    if not res.stdout.strip():
        return {"decision": "allow"}
    return json.loads(res.stdout)


class TestTier4Step24(unittest.TestCase):
    """Step 24 end-to-end verification against the compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-S24-01",
        tier=4,
        feature="F01",
        title="Compact import summary on outline/non-L1 slices and zero overhead on L1/small full reads",
    )
    def test_import_summary_outline_non_l1_and_zero_overhead(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            go_lines = [
                "package scheduler",
                "",
                "import (",
                '\t"context"',
                '\t"errors"',
                '\t"fmt"',
                ")",
                "",
            ]
            go_lines.extend(f"// pad {i}" for i in range(320))
            go_lines.extend(
                [
                    "func Run(ctx context.Context) error {",
                    "\tif ctx == nil {",
                    '\t\treturn errors.New("nil")',
                    "\t}",
                    '\treturn fmt.Errorf("ok")',
                    "}",
                ]
            )
            sb.seed_file("engine.go", "\n".join(go_lines) + "\n")
            sb.seed_file(
                "small.ts",
                "import { z } from 'zod';\nexport const ok = (s: string) => z.string().parse(s);\n",
            )

            outline = self.adapter.run_raw(sb, ["read", "engine.go:outline"])
            assert_exit_code(outline, 0, "Go outline read")
            imp_lines = [ln for ln in outline.stdout.splitlines() if ln.startswith("// imports (")]
            self.assertEqual(len(imp_lines), 1, f"expected 1 import summary:\n{outline.stdout}")
            self.assertIn("errors", imp_lines[0])
            self.assertLess(len(imp_lines[0].encode("utf-8")), 160)

            far_slice = self.adapter.run_raw(sb, ["read", "engine.go:L320-L334"])
            assert_exit_code(far_slice, 0, "Go non-L1 slice")
            self.assertIn("// imports (L3-L7):", far_slice.stdout)

            l1_slice = self.adapter.run_raw(sb, ["read", "engine.go:L1-L20"])
            assert_exit_code(l1_slice, 0, "Go L1 slice")
            self.assertNotIn("// imports (", l1_slice.stdout)

            small_full = self.adapter.run_raw(sb, ["read", "small.ts"])
            assert_exit_code(small_full, 0, "small full read")
            self.assertNotIn("// imports (", small_full.stdout)

    @e2e_case(
        case_id="T4-S24-02",
        tier=4,
        feature="F08",
        title="Read-only lint-loop find allowed while bypass variants stay denied",
    )
    def test_readonly_find_lint_loop_and_bypass_denials(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/app.php", "<?php\nfunction ok(): int { return 1; }\n")

            allowed_cmd = 'for f in $(find src -name \'*.php\' | sort); do php -l "$f" || exit 1; done'
            out_ok = _run_hook(self.adapter, sb, allowed_cmd)
            self.assertNotEqual(
                _hook_decision(out_ok),
                "deny",
                f"expected read-only find lint loop allowed, got: {out_ok}",
            )

            denied_cmds = [
                'for f in $(find src -name \'*.php\'); do cat "$f"; done',
                'for f in $(find src -name \'*.php\' -exec cat {} +); do php -l "$f"; done',
                'for f in $(find src -name \'*.php\' | sort -o out.txt); do php -l "$f"; done',
                'for f in $(find src -name \'*.php\' | uniq in.txt out.txt); do php -l "$f"; done',
            ]
            for cmd in denied_cmds:
                out_bad = _run_hook(self.adapter, sb, cmd)
                self.assertEqual(
                    _hook_decision(out_bad),
                    "deny",
                    f"expected deny for bypass {cmd!r}, got: {out_bad}",
                )

    @e2e_case(
        case_id="T4-S24-03",
        tier=4,
        feature="F08",
        title="MCP -32602 flat top-level hint for nested ServerName/ToolName/Arguments and 659B schema",
    )
    def test_mcp_nested_key_flat_hint_and_659b_schema(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/a.rs", "pub fn keep() -> i32 { 1 }\n")

            msgs = _mcp_raw(
                self.adapter,
                sb,
                [
                    {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
                    {
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {
                            "name": "aice_read",
                            "arguments": {"ServerName": "aice", "ToolName": "aice_read"},
                        },
                    },
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "aice_splice",
                            "arguments": {"ServerName": "aice", "ToolName": "aice_splice"},
                        },
                    },
                ],
            )
            tools = msgs[1]["result"]["tools"]
            compact_tools = json.dumps(tools, separators=(",", ":"))
            self.assertEqual(len(compact_tools.encode("utf-8")), 659)

            err_read = msgs[2]["error"]
            self.assertEqual(err_read["code"], -32602)
            self.assertIn("do NOT wrap in ServerName/ToolName/Arguments", err_read["message"])
            self.assertIn('{"path":"file"}', err_read["message"])

            err_splice = msgs[3]["error"]
            self.assertEqual(err_splice["code"], -32602)
            self.assertIn("do NOT wrap in ServerName/ToolName/Arguments", err_splice["message"])
            self.assertIn('{"code":"=path\\n..."}', err_splice["message"])
