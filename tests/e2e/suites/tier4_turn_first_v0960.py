"""Tier 4 Turn-First v0.9.60 Opaque-Box E2E Suite against the real AICE release binary.

Covers every Turn-First capability end-to-end (zero mocks):
  a) Partial-commit multi-file splice (0/1/2 exit codes, JSON writtenFiles/failedFiles, MCP isError)
  b) Automatic Hybrid Git metadata (1-line blame+churn, 3-5 line high-churn read, --raw 0 git, non-git)
  c) Symfony PHP<->Twig & data bridges (Prisma/SQL/GraphQL) + Q1-Q4 context frame & also-in siblings
  d) Default IR on CLI/MCP read + ir_quality_guard fallback + --raw / raw:true escape hatch
  e) Project idioms (Rules 1-4, Tier-A aice enable + MCP instructions, Tier-B seen_idioms, aice analyze)
  f) Active hook safe pass-through (allow + fallback telemetry) vs governed write bypass (deny)
  g) .aice SyntaxFirewall blocking + full AICE IR write rejected with native-only guidance + MCP -32602
"""

from __future__ import annotations

import json
import os
import subprocess
import unittest
from pathlib import Path
from typing import Any

from harness.adapter import AiceAdapter
from harness.assertions import (
    assert_disk_unchanged,
    assert_exit_code,
    assert_mcp_tool_error,
    assert_stdout_contains,
    assert_stdout_not_contains,
)
from harness.reporting import e2e_case
from harness.sandbox import Sandbox


def _git(ws: Path, *args: str, env_extra: dict[str, str] | None = None) -> None:
    env = os.environ.copy()
    env.setdefault("GIT_AUTHOR_NAME", "E2E Dev")
    env.setdefault("GIT_AUTHOR_EMAIL", "e2e@example.test")
    env.setdefault("GIT_COMMITTER_NAME", "E2E Dev")
    env.setdefault("GIT_COMMITTER_EMAIL", "e2e@example.test")
    if env_extra:
        env.update(env_extra)
    subprocess.run(
        ["git", *args],
        cwd=str(ws),
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )


def _send_mcp_line(proc: subprocess.Popen[bytes], payload: dict[str, Any]) -> dict[str, Any]:
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write((json.dumps(payload, separators=(",", ":")) + "\n").encode("utf-8"))
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        stderr = proc.stderr.read().decode("utf-8", errors="replace") if proc.stderr else ""
        raise AssertionError(f"MCP server closed stdout prematurely; stderr={stderr!r}")
    return json.loads(line.decode("utf-8"))


class TestTier4TurnFirstV0960(unittest.TestCase):
    """Turn-First v0.9.60 end-to-end verification against the compiled release binary."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-TF-01",
        tier=4,
        feature="F12",
        title="Turn-First partial-commit splice (0/1/2), file:line:col context, JSON fields, and MCP isError",
        tags=("turn-first", "partial-commit", "F12", "F13"),
    )
    def test_tf_01_partial_commit_exit_0_1_2_json_and_mcp(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/a.ts", "export function alpha(x: number): number {\n  return x + 1;\n}\n")
            sb.seed_file("src/b.ts", "export function beta(x: number): number {\n  return x + 2;\n}\n")
            sb.seed_file("src/c.rs", "pub fn gamma(x: i32) -> i32 {\n    x + 3\n}\n")

            # 1. All 3 valid -> exit 0 + OK 3/3 + JSON writtenFiles=3, failedFiles=0
            all_ok = (
                "=== src/a.ts:alpha ===\n"
                "export function alpha(x: number): number {\n  return x + 10;\n}\n"
                "=== src/b.ts:beta ===\n"
                "export function beta(x: number): number {\n  return x + 20;\n}\n"
                "=== src/c.rs:gamma ===\n"
                "pub fn gamma(x: i32) -> i32 {\n    x + 30\n}\n"
            )
            r0 = self.adapter.splice_heredoc(sb, all_ok, json_mode=True)
            assert_exit_code(r0, 0, "all-valid 3-file splice --json")
            self.assertIsInstance(r0.stdout_json, dict, r0.stdout)
            self.assertEqual(len(r0.stdout_json["writtenFiles"]), 3, r0.stdout_json)
            self.assertEqual(r0.stdout_json["failedFiles"], [], r0.stdout_json)
            self.assertIn("x + 10", sb.read_text("src/a.ts"))
            self.assertIn("x + 20", sb.read_text("src/b.ts"))
            self.assertIn("x + 30", sb.read_text("src/c.rs"))

            # 2. 2 valid + 1 syntax-broken -> exit 1, 2 valid written, broken untouched, file:line:col + │ context
            c_before = sb.read_bytes("src/c.rs")
            partial_stream = (
                "=== src/a.ts:alpha ===\n"
                "export function alpha(x: number): number {\n  return x + 11;\n}\n"
                "=== src/b.ts:beta ===\n"
                "export function beta(x: number): number {\n  return x + 21;\n}\n"
                "=== src/c.rs:gamma ===\n"
                "pub fn gamma(x: i32) -> i32 {\n    let broken = ;\n    broken\n}\n"
            )
            r1 = self.adapter.splice_heredoc(sb, partial_stream)
            assert_exit_code(r1, 1, "partial-commit 2/3 text")
            self.assertIn("x + 11", sb.read_text("src/a.ts"))
            self.assertIn("x + 21", sb.read_text("src/b.ts"))
            self.assertEqual(sb.read_bytes("src/c.rs"), c_before)
            combined = r1.stdout + r1.stderr
            self.assertIn("PARTIAL 2/3 written", combined)
            self.assertIn("OK src/a.ts", combined)
            self.assertIn("OK src/b.ts", combined)
            self.assertIn("ERR src/c.rs:", combined)
            self.assertIn("│", combined)

            # 2b. Partial-commit JSON carries writtenFiles & failedFiles
            partial_json_stream = (
                "=== src/a.ts:alpha ===\n"
                "export function alpha(x: number): number {\n  return x + 12;\n}\n"
                "=== src/c.rs:gamma ===\n"
                "pub fn gamma(x: i32) -> i32 {\n    let broken = ;\n    broken\n}\n"
            )
            r1j = self.adapter.splice_heredoc(sb, partial_json_stream, json_mode=True)
            assert_exit_code(r1j, 1, "partial-commit 1/2 json")
            self.assertIsInstance(r1j.stdout_json, dict, r1j.stdout)
            self.assertEqual(r1j.stdout_json["writtenFiles"], ["src/a.ts"], r1j.stdout_json)
            self.assertEqual(len(r1j.stdout_json["failedFiles"]), 1, r1j.stdout_json)
            self.assertEqual(r1j.stdout_json["failedFiles"][0]["path"], "src/c.rs")
            self.assertGreaterEqual(r1j.stdout_json["failedFiles"][0]["line"], 1)
            self.assertGreaterEqual(r1j.stdout_json["failedFiles"][0]["column"], 1)
            self.assertTrue(r1j.stdout_json["failedFiles"][0]["context"], r1j.stdout_json)
            self.assertEqual(sb.read_bytes("src/c.rs"), c_before)

            # 2c. MCP partial commit returns isError:true while committing valid file & leaving broken untouched
            mcp_partial = (
                "=== src/b.ts:beta ===\n"
                "export function beta(x: number): number {\n  return x + 22;\n}\n"
                "=== src/c.rs:gamma ===\n"
                "pub fn gamma(x: i32) -> i32 {\n    let broken = ;\n    broken\n}\n"
            )
            resp, sess = self.adapter.mcp_call(sb, "aice_splice", {"code": mcp_partial})
            self.assertEqual(sess.exit_code, 0, sess.stderr)
            assert_mcp_tool_error(resp, "PARTIAL 1/2 written")
            self.assertIn("x + 22", sb.read_text("src/b.ts"))
            self.assertEqual(sb.read_bytes("src/c.rs"), c_before)

            # 3. Zero written (all broken) -> exit 2, disk byte-identical, JSON writtenFiles=[]
            before_zero = sb.snapshot_tree()
            all_bad = (
                "=== src/a.ts:alpha ===\n"
                "export function alpha(x: number): number {\n  const bad = ;\n  return bad;\n}\n"
                "=== src/c.rs:gamma ===\n"
                "pub fn gamma(x: i32) -> i32 {\n    let broken = ;\n    broken\n}\n"
            )
            r2 = self.adapter.splice_heredoc(sb, all_bad, json_mode=True)
            assert_exit_code(r2, 2, "all-broken 0-written splice")
            assert_disk_unchanged(sb, before_zero, context="all-broken exit 2")
            self.assertIsInstance(r2.stdout_json, dict, r2.stdout)
            self.assertEqual(r2.stdout_json["writtenFiles"], [], r2.stdout_json)
            self.assertEqual(len(r2.stdout_json["failedFiles"]), 2, r2.stdout_json)

    @e2e_case(
        case_id="T4-TF-02",
        tier=4,
        feature="F09",
        title="Automatic Hybrid Git header (search blame+churn, high-churn read history, --raw 0 git, non-git)",
        tags=("turn-first", "git-meta", "F09", "F07"),
    )
    def test_tf_02_hybrid_git_header_raw_and_non_git(self) -> None:
        # 1. Real git repo with 5 commits (including revert) + dirty working tree edit
        with Sandbox() as sb:
            sb.seed_config("enabled")
            _git(sb.ws, "init", "-q")
            _git(sb.ws, "config", "user.name", "E2E Dev")
            _git(sb.ws, "config", "user.email", "e2e@example.test")

            def commit_version(body_expr: str, msg: str) -> None:
                sb.seed_file(
                    "src/billing.ts",
                    (
                        "export function computeInvoice(subtotal: number, taxRate: number): number {\n"
                        f"  const total = {body_expr};\n"
                        "  return Math.round(total * 100) / 100;\n"
                        "}\n"
                    ),
                )
                _git(sb.ws, "add", "src/billing.ts")
                _git(sb.ws, "commit", "-q", "-m", msg)

            commit_version("subtotal * (1 + taxRate)", "init billing invoice helper")
            commit_version("subtotal * (1 + taxRate) + 1", "add handling fee to billing calculation")
            commit_version(
                "subtotal * (1 + taxRate) + 2",
                "adjust rounding margin for international VAT invoices exceeding fifty two chars",
            )
            _git(sb.ws, "revert", "--no-edit", "HEAD")
            commit_version("subtotal * (1 + taxRate) + 3", "restore capped handling fee cleanly")

            # Dirty working-tree edit on top of HEAD
            sb.seed_file(
                "src/billing.ts",
                (
                    "export function computeInvoice(subtotal: number, taxRate: number): number {\n"
                    "  const total = subtotal * (1 + taxRate) + 4;\n"
                    "  return Math.round(total * 100) / 100;\n"
                    "}\n"
                ),
            )

            # Search: 1-line blame + churn + dirty indicator
            srch = self.adapter.search(sb, "computeInvoice")
            assert_exit_code(srch, 0, "git search")
            assert_stdout_contains(srch, "// git:")
            assert_stdout_contains(srch, "churn:")

            # High-churn single-symbol read: automatic 3-5 line git history block
            rd_sym = self.adapter.read_file(sb, "src/billing.ts", selector="computeInvoice")
            assert_exit_code(rd_sym, 0, "high-churn single-symbol read")
            assert_stdout_contains(rd_sym, "// git (L")
            assert_stdout_contains(rd_sym, "churn:")
            self.assertIn("//   1. ", rd_sym.stdout, rd_sym.stdout)
            self.assertIn("//   2. ", rd_sym.stdout, rd_sym.stdout)
            self.assertIn("//   3. ", rd_sym.stdout, rd_sym.stdout)

            # --raw emits 0 git lines on both read and search
            rd_raw = self.adapter.read_file(sb, "src/billing.ts", selector="computeInvoice", raw=True)
            assert_exit_code(rd_raw, 0, "read --raw suppresses git")
            assert_stdout_not_contains(rd_raw, "// git")
            self.assertIn("export function computeInvoice", rd_raw.stdout)

            # Retired read --search must be rejected cleanly pointing to aice search
            srch_retired = self.adapter.read_file(
                sb, "src/billing.ts", raw=True, extra_flags=["--search", "computeInvoice"]
            )
            assert_exit_code(srch_retired, 1, "retired read --search rejected")
            self.assertIn("aice search", srch_retired.stderr)

        # 2. Non-git workspace: 0 stderr errors, 0 // git lines
        with Sandbox() as sb_nogit:
            sb_nogit.seed_config("enabled")
            sb_nogit.seed_file(
                "src/plain.ts",
                "export function computeInvoice(x: number): number {\n  return x * 2;\n}\n",
            )
            srch_ng = self.adapter.search(sb_nogit, "computeInvoice")
            assert_exit_code(srch_ng, 0, "non-git search")
            self.assertEqual(srch_ng.stderr.strip(), "", srch_ng.stderr)
            assert_stdout_not_contains(srch_ng, "// git")

            rd_ng = self.adapter.read_file(sb_nogit, "src/plain.ts", selector="computeInvoice")
            assert_exit_code(rd_ng, 0, "non-git read")
            self.assertEqual(rd_ng.stderr.strip(), "", rd_ng.stderr)
            assert_stdout_not_contains(rd_ng, "// git")

    @e2e_case(
        case_id="T4-TF-03",
        tier=4,
        feature="F08",
        title="Symfony PHP<->Twig + Prisma/SQL/GraphQL bridges and Q1-Q4 context frame with also-in",
        tags=("turn-first", "symfony", "bridges", "F08", "F09"),
    )
    def test_tf_03_symfony_php_twig_data_bridges_and_4q_frame(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file(
                "composer.json",
                json.dumps({"autoload": {"psr-4": {"App\\": "src/"}}}, indent=2) + "\n",
            )
            sb.seed_file(
                "src/Service/TaxCalc.php",
                (
                    "<?php\nnamespace App\\Service;\n"
                    "class TaxCalc {\n"
                    "    public function apply(float $subtotal): float {\n"
                    "        return $subtotal * 1.2;\n"
                    "    }\n"
                    "}\n"
                ),
            )
            sb.seed_file(
                "src/Controller/OrderController.php",
                (
                    "<?php\nnamespace App\\Controller;\n"
                    "use App\\Service\\TaxCalc;\n"
                    "class OrderController {\n"
                    "    public function show(TaxCalc $tax, float $subtotal) {\n"
                    "        $totalAmount = $tax->apply($subtotal);\n"
                    "        return $this->render('order/show.html.twig', [\n"
                    "            'totalAmount' => $totalAmount,\n"
                    "        ]);\n"
                    "    }\n"
                    "}\n"
                ),
            )
            sb.seed_file(
                "src/Controller/AdminOrderController.php",
                (
                    "<?php\nnamespace App\\Controller;\n"
                    "class AdminOrderController {\n"
                    "    public function show(float $subtotal) {\n"
                    "        $totalAmount = $subtotal * 1.2;\n"
                    "        return $this->render('order/invoice.html.twig', [\n"
                    "            'totalAmount' => $totalAmount,\n"
                    "        ]);\n"
                    "    }\n"
                    "}\n"
                ),
            )
            sb.seed_file(
                "templates/base.html.twig",
                "<html><body>{% block body %}{% endblock %}</body></html>\n",
            )
            sb.seed_file(
                "templates/order/show.html.twig",
                (
                    "{% extends 'base.html.twig' %}\n"
                    "{% block body %}\n"
                    "<div class=\"total\">{{ totalAmount|format_currency('EUR') }}</div>\n"
                    "{% endblock %}\n"
                ),
            )
            sb.seed_file(
                "templates/order/invoice.html.twig",
                (
                    "{% extends 'base.html.twig' %}\n"
                    "{% block body %}\n"
                    "<span>{{ totalAmount }}</span>\n"
                    "{% endblock %}\n"
                ),
            )
            sb.seed_file(
                "prisma/schema.prisma",
                "model Invoice {\n  id Int @id\n  total Int\n  @@map(\"invoices\")\n}\n",
            )
            sb.seed_file(
                "db/schema.sql",
                "CREATE TABLE audit_events (\n  id INT PRIMARY KEY,\n  payload TEXT\n);\n",
            )
            sb.seed_file(
                "graphql/schema.graphql",
                "type OrderSummary {\n  id: ID!\n  total: Int!\n}\n",
            )
            sb.seed_file(
                "src/db/repo.ts",
                (
                    "export async function loadInvoice(prisma: any, db: any) {\n"
                    "  const inv = await prisma.invoice.findMany({ where: { total: 100 } });\n"
                    "  const logs = await db.query(\"SELECT id FROM audit_events WHERE id = 1\");\n"
                    "  const q = gql`fragment F on OrderSummary { id total }`;\n"
                    "  return { inv, logs, q };\n"
                    "}\n"
                ),
            )

            # Search Q1-Q4 frame
            srch = self.adapter.search(sb, "totalAmount", extra_flags=["-n"])
            assert_exit_code(srch, 0, "symfony search totalAmount")
            assert_stdout_contains(srch, "// #1 [score=")
            assert_stdout_contains(srch, "OrderController::show")
            assert_stdout_contains(srch, "[symfony-twig:$totalAmount]")
            assert_stdout_contains(srch, "[symfony-render]")
            assert_stdout_contains(srch, "// also-in (")
            self.assertTrue(
                "L6:" in srch.stdout or "# L6" in srch.stdout or "L7:" in srch.stdout or "# L7" in srch.stdout,
                srch.stdout,
            )

            # Search JSON parity
            srch_j = self.adapter.search(sb, "totalAmount", json_mode=True)
            assert_exit_code(srch_j, 0, "symfony search --json")
            self.assertIsInstance(srch_j.stdout_json, dict, srch_j.stdout)
            hits = srch_j.stdout_json.get("hits", [])
            self.assertGreaterEqual(len(hits), 1, srch_j.stdout_json)
            first_hit = hits[0]
            for key in ("rank", "score", "symbol", "relations", "alsoIn"):
                self.assertIn(key, first_hit, first_hit)

            # Reverse Twig -> PHP bridge on direct Twig read
            rd_twig = self.adapter.read_file(sb, "templates/order/show.html.twig")
            assert_exit_code(rd_twig, 0, "read twig template")
            assert_stdout_contains(rd_twig, "[symfony-render]")
            assert_stdout_contains(rd_twig, "[twig-extends]")

            # Data bridges (Prisma, SQL, GraphQL)
            rd_repo = self.adapter.read_file(sb, "src/db/repo.ts", selector="loadInvoice")
            assert_exit_code(rd_repo, 0, "read data-bridge TS repo")
            assert_stdout_contains(rd_repo, "[prisma-client]")
            assert_stdout_contains(rd_repo, "[sql-query]")
            assert_stdout_contains(rd_repo, "[graphql]")

    @e2e_case(
        case_id="T4-TF-04",
        tier=4,
        feature="F04",
        title="Default IR on CLI/MCP read with zero raw bloat, ir_quality_guard fallback, and --raw escape hatch",
        tags=("turn-first", "default-ir", "raw", "F04", "F13"),
    )
    def test_tf_04_default_ir_quality_guard_and_raw_escape(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            rs_src = (
                "pub fn sum_range(opt: Option<usize>, n: usize) -> usize {\n"
                "    let Some(base) = opt else {\n"
                "        return 0;\n"
                "    };\n"
                "    let mut acc = base;\n"
                "    for i in 0..n {\n"
                "        acc += i;\n"
                "    }\n"
                "    let tag = 'k';\n"
                "    let _ = tag;\n"
                "    acc\n"
                "}\n"
            )
            php_src = (
                "<?php\n"
                "function mapDoubled(array $items): array {\n"
                "    return array_map(fn($x) => $x * 2, $items);\n"
                "}\n"
            )
            py_src = (
                "def load_cfg(path: str) -> str:\n"
                "    assert path, 'empty path'\n"
                "    with open(path) as handle:\n"
                "        return handle.read()\n"
            )
            # Construct that forces raw "..." >1.10x if not guarded (nested async match => {)
            tricky_rs = (
                "pub fn tricky(x: i32) -> i32 {\n"
                "    let f = async { match x { 1 => { let s = \"a\\\"b\"; s.len() as i32 }, _ => 0 } };\n"
                "    let _ = f;\n"
                "    x\n"
                "}\n"
            )
            sb.seed_file("src/ranges.rs", rs_src)
            sb.seed_file("src/arrows.php", php_src)
            sb.seed_file("src/loader.py", py_src)
            sb.seed_file("src/tricky.rs", tricky_rs)

            # 1. CLI default read emits compact AICE IR without redundant `module <lang>` or `raw "` bloat
            rd_rs = self.adapter.read_file(sb, "src/ranges.rs")
            assert_exit_code(rd_rs, 0, "default IR read rust")
            assert_stdout_contains(rd_rs, "// file: src/ranges.rs")
            assert_stdout_contains(rd_rs, "(rust)")
            assert_stdout_not_contains(rd_rs, "module rust")
            assert_stdout_not_contains(rd_rs, 'raw "')
            assert_stdout_contains(rd_rs, "ret ")

            rd_php = self.adapter.read_file(sb, "src/arrows.php")
            assert_exit_code(rd_php, 0, "default IR read php")
            assert_stdout_not_contains(rd_php, "module php")
            assert_stdout_not_contains(rd_php, 'raw "')

            rd_py = self.adapter.read_file(sb, "src/loader.py")
            assert_exit_code(rd_py, 0, "default IR read python")
            assert_stdout_not_contains(rd_py, "module python")
            assert_stdout_not_contains(rd_py, 'raw "')

            # 2. ir_quality_guard blocks >1.10x raw bloat on tricky.rs
            rd_tricky = self.adapter.read_file(sb, "src/tricky.rs")
            assert_exit_code(rd_tricky, 0, "ir_quality_guard read")
            body = "\n".join(
                line for line in rd_tricky.stdout.splitlines() if not line.startswith("// ")
            )
            if 'raw "' in body or 'directive "' in body:
                self.assertLessEqual(len(body), int(len(tricky_rs) * 1.10) + 1, body)

            # 3. CLI --raw emits exact verbatim native source
            rd_raw = self.adapter.read_file(sb, "src/ranges.rs", raw=True)
            assert_exit_code(rd_raw, 0, "read --raw rust")
            self.assertIn("return 0;", rd_raw.stdout)
            self.assertIn("let Some(base) = opt else {", rd_raw.stdout)

            # 4. MCP aice_read defaults to IR; exact lines escape hatch works; removed `raw` key rejected (-32602)
            resp_ir, sess1 = self.adapter.mcp_call(sb, "aice_read", {"path": "src/ranges.rs"})
            self.assertEqual(sess1.exit_code, 0, sess1.stderr)
            txt_ir = resp_ir["result"]["content"][0]["text"]
            self.assertIn("ret ", txt_ir)
            self.assertNotIn("module rust", txt_ir)

            resp_lines, sess2 = self.adapter.mcp_call(
                sb, "aice_read", {"path": "src/ranges.rs", "lines": "1-12"}
            )
            self.assertEqual(sess2.exit_code, 0, sess2.stderr)
            txt_lines = resp_lines["result"]["content"][0]["text"]
            self.assertIn("pub fn sum_range", txt_lines)

            resp_raw_bad, sess3 = self.adapter.mcp_call(
                sb, "aice_read", {"path": "src/ranges.rs", "raw": True}
            )
            self.assertEqual(sess3.exit_code, 0, sess3.stderr)
            self.assertEqual(resp_raw_bad.get("error", {}).get("code"), -32602, repr(resp_raw_bad))

    @e2e_case(
        case_id="T4-TF-05",
        tier=4,
        feature="F14",
        title="Project idioms Rules 1-4 (protected target, break-even, Tier-A enable + Tier-B MCP session, auto-expand, analyze)",
        tags=("turn-first", "idioms", "F14", "F13"),
    )
    def test_tf_05_project_idioms_all_four_rules_and_analyze(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            auth_tpl = (
                "const session = getSession(req);\n"
                "if (!session) {\n"
                "  throw new UnauthorizedError('missing');\n"
                "}\n"
                "if (!session.hasRole({role})) {\n"
                "  throw new ForbiddenError({role});\n"
                "}"
            )
            audit_tpl = (
                "const auditStart = Date.now();\n"
                "const actor = getActor(ctx);\n"
                "auditBus.emit({\n"
                "  action: {action},\n"
                "  actorId: actor.id,\n"
                "  startedAt: auditStart,\n"
                "  tenantId: ctx.tenantId,\n"
                "});"
            )
            idioms_cfg = {
                "enabled": True,
                "idioms": {
                    "$authGuard(role)": {
                        "tier": "pinned",
                        "languages": ["typescript"],
                        "description": "Verify user session and role",
                        "template": auth_tpl,
                    },
                    "$auditLog(action)": {
                        "tier": "local",
                        "languages": ["typescript"],
                        "template": audit_tpl,
                    },
                    "$tinyRet(x)": {
                        "tier": "pinned",
                        "languages": ["typescript"],
                        "template": "return {x};",
                    },
                },
            }
            sb.seed_file(".aice-idioms.json", json.dumps(idioms_cfg, indent=2) + "\n")

            def make_audit_fn(fn_name: str, action: str, ret_val: int) -> str:
                return (
                    f"export function {fn_name}(req: any, ctx: any): number {{\n"
                    "  const session = getSession(req);\n"
                    "  if (!session) {\n"
                    "    throw new UnauthorizedError('missing');\n"
                    "  }\n"
                    "  if (!session.hasRole('ADMIN')) {\n"
                    "    throw new ForbiddenError('ADMIN');\n"
                    "  }\n"
                    "  const auditStart = Date.now();\n"
                    "  const actor = getActor(ctx);\n"
                    "  auditBus.emit({\n"
                    f"    action: '{action}',\n"
                    "    actorId: actor.id,\n"
                    "    startedAt: auditStart,\n"
                    "    tenantId: ctx.tenantId,\n"
                    "  });\n"
                    f"  return {ret_val};\n"
                    "}\n"
                )

            sb.seed_file(
                "src/orders.ts",
                make_audit_fn("createOrder", "order.create", 1)
                + "\n"
                + make_audit_fn("updateOrder", "order.update", 2)
                + "\n"
                + make_audit_fn("cancelOrder", "order.cancel", 3),
            )
            sb.seed_file(
                "src/billing.ts",
                make_audit_fn("billOrder", "order.bill", 4),
            )
            # Also seed 3 files with an unconfigured 6-line boilerplate block for `aice analyze`
            shared_bp = (
                "  const traceId = ctx.headers['x-trace-id'] || 'none';\n"
                "  const tenantKey = ctx.tenant?.slug ?? 'default';\n"
                "  const startedMs = performance.now();\n"
                "  metrics.increment('worker.dispatch', { tenant: tenantKey, trace: traceId });\n"
                "  logger.info('dispatch_started', { traceId, tenantKey, startedMs });\n"
                "  if (!ctx.enabled) { throw new Error('tenant disabled'); }\n"
            )
            for idx in (1, 2, 3):
                sb.seed_file(
                    f"src/worker_{idx}.ts",
                    f"export function runWorker{idx}(ctx: any): number {{\n{shared_bp}  return {idx};\n}}\n",
                )

            # Rule 3 (Tier-A): `aice enable` syncs pinned idioms table into AGENTS.md
            en = self.adapter.run_raw(sb, ["enable"])
            assert_exit_code(en, 0, "aice enable syncs Tier-A idioms")
            agents_md = sb.read_text("AGENTS.md")
            self.assertIn("$authGuard", agents_md)

            # Rule 1: Active target slice (:L2-L8) MUST NOT fold while surrounding boilerplate folds
            rd_slice = self.adapter.read_file(sb, "src/orders.ts", selector="L2-L8")
            assert_exit_code(rd_slice, 0, "Rule 1 protected line slice")
            self.assertIn("UnauthorizedError", rd_slice.stdout)
            self.assertNotIn("$authGuard", rd_slice.stdout)

            # Rule 2: Tiny 1-liner `$tinyRet` is rejected by break-even gate
            rd_full = self.adapter.read_file(sb, "src/orders.ts")
            assert_exit_code(rd_full, 0, "Rule 2 full read")
            self.assertNotIn("$tinyRet", rd_full.stdout)
            self.assertIn("$authGuard(", rd_full.stdout)

            # Rule 3: Persistent MCP session (`initialize` pinned table + Tier-B `seen_idioms` emit-once & re-emit on hash change)
            proc = subprocess.Popen(
                [str(self.adapter.aice_bin), "mcp"],
                cwd=str(sb.ws),
                env=sb.build_env(),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                init_resp = _send_mcp_line(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {"protocolVersion": "2024-11-05", "capabilities": {}},
                    },
                )
                instructions = init_resp["result"].get("instructions", "")
                self.assertIn("$authGuard", instructions)

                r_call1 = _send_mcp_line(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {"name": "aice_read", "arguments": {"path": "src/orders.ts"}},
                    },
                )
                txt1 = r_call1["result"]["content"][0]["text"]
                self.assertIn("$auditLog(", txt1)
                self.assertIn("// idioms:", txt1)
                self.assertIn("# [L", txt1)

                # Second call in SAME session: Tier-B `$auditLog` folds WITHOUT repeating legend!
                r_call2 = _send_mcp_line(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {"name": "aice_read", "arguments": {"path": "src/billing.ts"}},
                    },
                )
                txt2 = r_call2["result"]["content"][0]["text"]
                self.assertIn("$auditLog(", txt2)
                self.assertNotIn("// idioms:", txt2)

                # Mutate `.aice-idioms.json` template -> hash changes -> legend re-emits!
                idioms_v2 = json.loads(sb.read_text(".aice-idioms.json"))
                idioms_v2["idioms"]["$auditLog(action)"]["template"] = audit_tpl.replace(
                    "  tenantId: ctx.tenantId,",
                    "  tenantId: ctx.tenantId,\n  version: 2,",
                )
                sb.seed_file(".aice-idioms.json", json.dumps(idioms_v2, indent=2) + "\n")
                sb.seed_file(
                    "src/v2_orders.ts",
                    "\n".join(
                        (
                            f"export function v2Op{i}(ctx: any): number {{\n"
                            "  const auditStart = Date.now();\n"
                            "  const actor = getActor(ctx);\n"
                            "  auditBus.emit({\n"
                            f"    action: 'order.v2.{i}',\n"
                            "    actorId: actor.id,\n"
                            "    startedAt: auditStart,\n"
                            "    tenantId: ctx.tenantId,\n"
                            "    version: 2,\n"
                            "  });\n"
                            f"  return {i};\n"
                            "}\n"
                        )
                        for i in (1, 2, 3)
                    ),
                )
                r_call3 = _send_mcp_line(
                    proc,
                    {
                        "jsonrpc": "2.0",
                        "id": 4,
                        "method": "tools/call",
                        "params": {"name": "aice_read", "arguments": {"path": "src/v2_orders.ts"}},
                    },
                )
                txt3 = r_call3["result"]["content"][0]["text"]
                self.assertIn("$auditLog(", txt3)
                self.assertIn("// idioms:", txt3)
            finally:
                if proc.stdin:
                    proc.stdin.close()
                proc.wait(timeout=5)

            # Rule 4: `$authGuard(...)` inside `aice splice` auto-expands to native TS before SyntaxFirewall
            sp = self.adapter.splice_single(
                sb,
                "src/billing.ts",
                symbol="billOrder",
                code=(
                    "export function billOrder(req: any, ctx: any): number {\n"
                    "  $authGuard('BILLING_WRITE')\n"
                    "  return 99;\n"
                    "}\n"
                ),
            )
            assert_exit_code(sp, 0, "Rule 4 $idiom auto-expand on splice")
            disk_billing = sb.read_text("src/billing.ts")
            self.assertNotIn("$authGuard", disk_billing)
            self.assertIn("session.hasRole('BILLING_WRITE')", disk_billing)
            self.assertIn("return 99;", disk_billing)

            # `aice analyze --json` discovers multi-line boilerplate candidates
            an = self.adapter.run_raw(sb, ["analyze", "--json"], expect_json=True)
            assert_exit_code(an, 0, "aice analyze --json")
            self.assertIsInstance(an.stdout_json, dict, an.stdout)
            cands = an.stdout_json.get("idiomCandidates", [])
            self.assertGreaterEqual(len(cands), 1, an.stdout_json)

    @e2e_case(
        case_id="T4-TF-06",
        tier=4,
        feature="F01",
        title="Active hook safe pass-through (allow + fallback log) vs governed write redirect (deny)",
        tags=("turn-first", "hooks", "F01"),
    )
    def test_tf_06_active_hook_safe_passthrough_and_write_deny(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("config.json", '{"foo": "bar"}\n')
            sb.seed_file("a.csv", "id,name\n1,alpha\n2,beta\n")
            sb.seed_file("src/governed.rs", "pub fn main() {\n    println!(\"ok\");\n}\n")
            (sb.home / ".gemini" / "config").mkdir(parents=True, exist_ok=True)
            (sb.home / ".claude").mkdir(parents=True, exist_ok=True)

            routing_log = sb.aice_home / "telemetry" / "routing.jsonl"
            env_extra = {
                "AICE_AGENT_HOME": str(sb.home),
                "AICE_ROUTING_TELEMETRY_PATH": str(routing_log),
            }
            setup = self.adapter.run_raw(
                sb,
                ["agents", "setup", "--hook=active", "--json"],
                env_overrides=env_extra,
                expect_json=True,
            )
            assert_exit_code(setup, 0, "agents setup --hook=active")
            hook_script = sb.home / ".aice" / "hooks" / "pre_tool_use.py"
            self.assertTrue(hook_script.is_file(), f"Missing installed hook: {hook_script}")

            out_csv = sb.outside / "out.csv"
            passthrough_cmds = [
                "cat config.json | jq .foo",
                f"cat a.csv > {out_csv}",
                "awk '{print $1}' src/governed.rs",
                "grep -v foo src/governed.rs",
                "grep --glob '*.rs' main src",
                "head -c 50 src/governed.rs",
                "find src -name '*.rs' -exec wc -l {} +",
            ]
            hook_env = sb.build_env(env_extra)
            for cmd in passthrough_cmds:
                before_lines = (
                    len(routing_log.read_text(encoding="utf-8").splitlines())
                    if routing_log.exists()
                    else 0
                )
                payload = json.dumps(
                    {"toolCall": {"name": "run_command", "args": {"CommandLine": cmd}}}
                )
                proc = subprocess.run(
                    ["python3", str(hook_script)],
                    cwd=str(sb.ws),
                    env=hook_env,
                    input=payload,
                    capture_output=True,
                    text=True,
                    check=True,
                )
                decision_obj = json.loads(proc.stdout.strip())
                self.assertEqual(
                    decision_obj.get("decision"),
                    "allow",
                    f"Expected allow for {cmd!r}, got {decision_obj}",
                )
                after_rows = [
                    json.loads(line)
                    for line in routing_log.read_text(encoding="utf-8").splitlines()
                    if line.strip()
                ]
                self.assertGreater(len(after_rows), before_lines, f"No routing row for {cmd!r}")
                self.assertEqual(
                    after_rows[-1].get("routing"),
                    "fallback",
                    f"Expected fallback routing for {cmd!r}, got {after_rows[-1]}",
                )

            # Governed write bypass MUST still be denied!
            deny_payload = json.dumps(
                {
                    "toolCall": {
                        "name": "run_command",
                        "args": {"CommandLine": "echo bad > src/governed.rs"},
                    }
                }
            )
            deny_proc = subprocess.run(
                ["python3", str(hook_script)],
                cwd=str(sb.ws),
                env=hook_env,
                input=deny_payload,
                capture_output=True,
                text=True,
                check=True,
            )
            deny_obj = json.loads(deny_proc.stdout.strip())
            self.assertEqual(deny_obj.get("decision"), "deny", deny_obj)

    @e2e_case(
        case_id="T4-TF-07",
        tier=4,
        feature="F11",
        title=".aice broken syntax blocked by SyntaxFirewall, full AICE IR write rejected native-only, MCP -32602",
        tags=("turn-first", "firewall", "native-only", "F11", "F13"),
    )
    def test_tf_07_aice_firewall_native_only_and_mcp_unknown_keys(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file(
                "spec/rules.aice",
                "module rust\npub fn add(a:i32, b:i32) -> i32:\n  ret a + b\n",
            )
            sb.seed_file(
                "src/calc.ts",
                "export function calc(x: number): number {\n  return x + 1;\n}\n",
            )

            # 1. Valid .aice splice succeeds (exit 0)
            ok_aice = self.adapter.splice_single(
                sb,
                "spec/rules.aice",
                overwrite=True,
                code="module rust\npub fn add(a:i32, b:i32) -> i32:\n  ret a + b + 1\n",
            )
            assert_exit_code(ok_aice, 0, "valid .aice splice")
            self.assertIn("ret a + b + 1", sb.read_text("spec/rules.aice"))

            # 2. Broken .aice syntax blocked by SyntaxFirewall (exit 2, disk untouched, file:line:col)
            aice_before = sb.read_bytes("spec/rules.aice")
            bad_aice = self.adapter.splice_single(
                sb,
                "spec/rules.aice",
                overwrite=True,
                code="module rust\npub fn add(a:i32, b:i32 -> i32:\n  x :=\n",
            )
            assert_exit_code(bad_aice, 2, "broken .aice blocked")
            self.assertEqual(sb.read_bytes("spec/rules.aice"), aice_before)
            diag_aice = bad_aice.stdout + bad_aice.stderr
            self.assertIn("spec/rules.aice:", diag_aice)
            self.assertIn("SyntaxFirewall", diag_aice)

            # 3. Full AICE IR written into native .ts rejected with native-only guidance (exit 2, disk untouched)
            ts_before = sb.read_bytes("src/calc.ts")
            ir_write = self.adapter.splice_single(
                sb,
                "src/calc.ts",
                symbol="calc",
                code="module typescript\npub fn calc(x:num) -> num:\n  ret x + 2\n",
            )
            assert_exit_code(ir_write, 2, "full AICE IR write rejected")
            self.assertEqual(sb.read_bytes("src/calc.ts"), ts_before)
            diag_ir = (ir_write.stdout + ir_write.stderr).lower()
            self.assertIn("native", diag_ir)

            # 4. MCP aice_splice unknown key rejected strictly with JSON-RPC -32602
            sess = self.adapter.mcp_session(
                sb,
                [
                    {
                        "method": "initialize",
                        "params": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": {},
                            "clientInfo": {"name": "e2e", "version": "1.0"},
                        },
                    },
                    {
                        "method": "tools/call",
                        "params": {
                            "name": "aice_splice",
                            "arguments": {
                                "filePath": "src/calc.ts",
                                "unknownFlagXyz": True,
                                "code": "export function calc(x: number): number { return x; }",
                            },
                        },
                    },
                ],
            )
            self.assertEqual(sess.exit_code, 0, sess.stderr)
            err_resp = sess.responses[1]
            self.assertIn("error", err_resp, err_resp)
            self.assertEqual(err_resp["error"]["code"], -32602, err_resp)
            self.assertIn("unknownFlagXyz", err_resp["error"]["message"], err_resp)
