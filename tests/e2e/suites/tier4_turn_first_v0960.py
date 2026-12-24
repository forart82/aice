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

            # Search (high-churn >= 3 top-1 hit): git history header + churn + commit entries
            srch = self.adapter.search(sb, "computeInvoice")
            assert_exit_code(srch, 0, "git search")
            assert_stdout_contains(srch, "// git (L")
            assert_stdout_contains(srch, "churn:")
            self.assertIn("//   1. ", srch.stdout, srch.stdout)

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
            # Step 22_02: genuinely compressible Rust module (<= 0.85x cl100k incl. `[ir:read-only]`)
            # exercises default CLI + MCP IR emission and `--raw` verbatim escape hatch.
            rs_blocks = []
            for k in range(4):
                nm = "sum_range" if k == 0 else f"sum_range_{k}"
                inner = "".join(
                    f"    let mut v{j}: i64 = seed.wrapping_mul({j}).wrapping_add(seed).rotate_left(3);\n"
                    f"    if v{j} > seed.wrapping_add({j}) {{\n"
                    f"        if v{j} < seed.wrapping_mul({j}) {{\n"
                    f"            if v{j} != seed.rotate_left({j}) {{\n"
                    f"                return v{j};\n"
                    "            }\n"
                    "        }\n"
                    "    }\n"
                    for j in range(1, 4)
                )
                rs_blocks.append(
                    f"/// Handler {k}.\n"
                    f"pub fn {nm}(\n"
                    "    seed: i64,\n"
                    ") -> i64 {\n"
                    + inner
                    + "    seed\n"
                    "}\n"
                )
            rs_src = "\n".join(rs_blocks)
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
            self.assertIn("return v1;", rd_raw.stdout)
            self.assertIn("let mut v1: i64 =", rd_raw.stdout)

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
            legacy_script = sb.home / ".aice" / "hooks" / "pre_tool_use.py"
            self.assertFalse(
                legacy_script.exists(),
                f"Pure-Rust hook setup must not create legacy script: {legacy_script}",
            )
            agy_hooks_json = (sb.home / ".gemini" / "config" / "hooks.json").read_text(encoding="utf-8")
            self.assertIn("agents hook --hook=active", agy_hooks_json)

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
            hook_cmd = [str(self.adapter.aice_bin), "agents", "hook", "--hook=active"]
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
                    hook_cmd,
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
                hook_cmd,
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

    @e2e_case(
        case_id="T4-S20-01",
        tier=4,
        feature="F07",
        title="Step 20 Rule 4: per-block >1.10x BPE native fallback + compact sibling IR + lossless JSONC",
        tags=("step20", "rule4", "ir-guard", "F07"),
    )
    def test_s20_01_rule4_per_block_bpe_fallback_and_compact_sibling(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            # Step 22_02: mixed Rust file with genuinely compressible functions (<= 0.85x cl100k
            # incl. `[ir:read-only]`) + bloated `use std::fs;` (> 1.10x BPE, native fallback).
            mixed_rs = "".join(
                f"pub fn {'compute_job' if k == 0 else f'compute_job_{k}'}(\n"
                "    alpha: i32,\n"
                "    beta: i32,\n"
                "    gamma: i32,\n"
                ") -> i32 {\n"
                "                 let mut total: i32 = alpha + beta;\n\n"
                "                 if total > gamma {\n"
                "                     if total > 10 {\n"
                "                         if total > 20 {\n"
                "                             return total - gamma;\n"
                "                         }\n"
                "                     }\n"
                "                 }\n\n"
                "                 if alpha > beta {\n"
                "                     if beta > gamma {\n"
                "                         if gamma > 0 {\n"
                "                             return total + gamma;\n"
                "                         }\n"
                "                     }\n"
                "                 }\n\n"
                "                 return total;\n"
                "             }\n\n"
                for k in range(4)
            ) + "use std::fs;\n"
            sb.seed_file("src/mixed.rs", mixed_rs)
            sb.seed_file(
                "src/schema.sql",
                "CREATE TABLE accounts (\n"
                "  id BIGINT PRIMARY KEY,\n"
                "  owner_name VARCHAR(120) NOT NULL\n"
                ");\n\n"
                "WITH active_accounts AS (\n"
                "  SELECT id, owner_name FROM accounts\n"
                ")\n"
                "SELECT id, owner_name FROM active_accounts;\n",
            )
            sb.seed_file(
                "src/settings.jsonc",
                "// JSONC with trailing comma\n"
                "{\n"
                "  \"alpha\": 1,\n"
                "  \"beta\": 2,\n"
                "}\n",
            )

            # 1. Mixed file: bloated `use std::fs;` falls back to verbatim native while compact sibling stays IR
            rd_mix = self.adapter.read_file(sb, "src/mixed.rs")
            assert_exit_code(rd_mix, 0, "Rule 4 mixed rust read")
            assert_stdout_contains(rd_mix, "(rust) [ir:read-only]")
            assert_stdout_contains(rd_mix, "use std::fs;")
            assert_stdout_contains(rd_mix, "ret total - gamma")
            assert_stdout_not_contains(rd_mix, "return total - gamma;")

            # 2. Full fallback SQL: verbatim native with NO [ir:read-only]
            rd_sql = self.adapter.read_file(sb, "src/schema.sql")
            assert_exit_code(rd_sql, 0, "Rule 4 SQL fallback read")
            assert_stdout_contains(rd_sql, "CREATE TABLE accounts")
            assert_stdout_not_contains(rd_sql, "[ir:read-only]")

            # 3. JSONC with trailing comma: lossless verbatim native (no dropped keys)
            rd_jsonc = self.adapter.read_file(sb, "src/settings.jsonc")
            assert_exit_code(rd_jsonc, 0, "Rule 4 JSONC lossless read")
            assert_stdout_contains(rd_jsonc, '"alpha": 1')
            assert_stdout_contains(rd_jsonc, '"beta": 2')

    @e2e_case(
        case_id="T4-S20-02",
        tier=4,
        feature="F14",
        title="Step 20 Rule 5: exact and fuzzy file:Symbol macro protection with opt-in .aice-idioms.json",
        tags=("step20", "rule5", "idioms", "F14"),
    )
    def test_s20_02_rule5_exact_and_fuzzy_symbol_macro_protection(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            auth_body = (
                "  const session = getSession(req);\n"
                "  if (!session) {\n"
                "    throw new UnauthorizedError('missing');\n"
                "  }\n"
                "  if (!session.hasRole('ADMIN')) {\n"
                "    throw new ForbiddenError('ADMIN');\n"
                "  }\n"
            )
            sb.seed_file(
                "src/orders.ts",
                f"export function createOrder(req: any): number {{\n{auth_body}  return 1;\n}}\n\n"
                f"export function updateOrder(req: any): number {{\n{auth_body}  return 2;\n}}\n\n"
                f"export function cancelOrder(req: any): number {{\n{auth_body}  return 3;\n}}\n",
            )

            # 1. Opt-in default: without .aice-idioms.json, zero macro folding occurs
            rd_default = self.adapter.read_file(sb, "src/orders.ts")
            assert_exit_code(rd_default, 0, "opt-in default read")
            assert_stdout_not_contains(rd_default, "$authGuard")

            # 2. Enable .aice-idioms.json
            idioms_cfg = {
                "enabled": True,
                "idioms": {
                    "$authGuard(role)": {
                        "tier": "pinned",
                        "languages": ["typescript"],
                        "description": "Verify user session and role",
                        "template": (
                            "const session = getSession(req);\n"
                            "if (!session) {\n"
                            "  throw new UnauthorizedError('missing');\n"
                            "}\n"
                            "if (!session.hasRole({role})) {\n"
                            "  throw new ForbiddenError({role});\n"
                            "}"
                        ),
                    }
                },
            }
            sb.seed_file(".aice-idioms.json", json.dumps(idioms_cfg, indent=2) + "\n")

            # Full read folds repeated boilerplate
            rd_full = self.adapter.read_file(sb, "src/orders.ts")
            assert_exit_code(rd_full, 0, "enabled idioms full read")
            assert_stdout_contains(rd_full, "$authGuard(")

            # Exact file:Symbol MUST NOT fold target lines
            rd_exact = self.adapter.read_file(sb, "src/orders.ts", selector="createOrder")
            assert_exit_code(rd_exact, 0, "exact symbol read protected")
            assert_stdout_contains(rd_exact, "UnauthorizedError")
            assert_stdout_not_contains(rd_exact, "$authGuard")

            # Fuzzy file:Symbol MUST resolve and MUST NOT fold target lines
            rd_fuzzy = self.adapter.read_file(sb, "src/orders.ts", selector="createOrdr")
            assert_exit_code(rd_fuzzy, 0, "fuzzy symbol read protected")
            assert_stdout_contains(rd_fuzzy, "UnauthorizedError")
            assert_stdout_not_contains(rd_fuzzy, "$authGuard")

    @e2e_case(
        case_id="T4-S20-03",
        tier=4,
        feature="F08",
        title="Step 20 Rule 6: Compact (6-20 files) search enrichment in real git repo within 8.8 KB",
        tags=("step20", "rule6", "search", "git", "F08"),
    )
    def test_s20_03_rule6_compact_search_enrichment_under_8800_bytes(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            _git(sb.ws, "init", "-q")
            _git(sb.ws, "config", "user.email", "e2e@example.test")
            _git(sb.ws, "config", "user.name", "E2E Dev")

            sb.seed_file(
                "src/core.ts",
                "export function processInvoice(id: string): string {\n  return `inv:${id}`;\n}\n",
            )
            for idx in range(1, 10):
                sb.seed_file(
                    f"src/handler_{idx:02d}.ts",
                    "import { processInvoice } from './core';\n"
                    f"export function handle_{idx:02d}(id: string): string {{\n"
                    "  return processInvoice(id);\n"
                    "}\n",
                )
            _git(sb.ws, "add", ".")
            _git(sb.ws, "commit", "-q", "-m", "feat: add compact invoice handlers")
            # Step 31 F05: 2nd commit on src/core.ts satisfies >= 2 churn gate so top hit emits // git:
            sb.seed_file(
                "src/core.ts",
                "export function processInvoice(id: string): string {\n  return `inv:${id.trim()}`;\n}\n",
            )
            _git(sb.ws, "add", "src/core.ts")
            _git(sb.ws, "commit", "-q", "-m", "chore: trim invoice id")

            sr = self.adapter.run_raw(sb, ["search", "processInvoice", "src"])
            assert_exit_code(sr, 0, "compact search 10 files in git repo")
            self.assertLessEqual(
                len(sr.stdout.encode("utf-8")),
                8800,
                f"Compact search exceeded 8800B ({len(sr.stdout.encode('utf-8'))}B)",
            )
            assert_stdout_contains(sr, "// git:")
            self.assertTrue(
                "// uses:" in sr.stdout or "// used-by:" in sr.stdout or "// also-in:" in sr.stdout,
                f"Expected structural enrichment on Compact search:\n{sr.stdout}",
            )

    @e2e_case(
        case_id="T4-S20-04",
        tier=4,
        feature="F11",
        title="Step 20 Rule 7: SFC SyntaxFirewall (.vue/.svelte/.astro) under --force, PlainText tag, uniform ERR",
        tags=("step20", "rule7", "sfc", "firewall", "F11"),
    )
    def test_s20_04_rule7_sfc_firewall_plaintext_and_uniform_err(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            valid_vue = (
                "<template>\n  <div>hi</div>\n</template>\n"
                "<script lang=\"ts\">\nconst count: number = 1;\n</script>\n"
            )
            valid_svelte = (
                "<script lang=\"ts\">\nexport let total: number = 0;\n</script>\n"
                "<style>\np { color: blue; }\n</style>\n"
            )
            valid_astro = "---\nconst title: string = 'Home';\n---\n<h1>{title}</h1>\n"
            sb.seed_file("src/App.vue", valid_vue)
            sb.seed_file("src/Widget.svelte", valid_svelte)
            sb.seed_file("src/Page.astro", valid_astro)
            sb.seed_file("notes.txt", "alpha\n")

            # 1. Broken .vue blocked even under --force with exact line & uniform ERR (no `error: ERR `)
            bad_vue = self.adapter.run_raw(
                sb,
                [
                    "splice",
                    "src/App.vue",
                    "--overwrite",
                    "--force",
                    "-c",
                    valid_vue.replace("const count: number = 1;", "const count: number = (;"),
                ],
            )
            assert_exit_code(bad_vue, 2, "broken .vue blocked under --force")
            self.assertEqual(sb.read_text("src/App.vue"), valid_vue)
            self.assertIn("ERR src/App.vue:5:", bad_vue.stderr)
            self.assertNotIn("error: ERR ", bad_vue.stderr)

            # 2. Broken .svelte CSS blocked under --force
            bad_svelte = self.adapter.run_raw(
                sb,
                [
                    "splice",
                    "src/Widget.svelte",
                    "--force",
                    "-c",
                    "<<<\np { color: blue; }\n===\np {\n  color: blue\n  margin: 0;\n}\n>>>\n",
                ],
            )
            assert_exit_code(bad_svelte, 2, "broken .svelte blocked under --force")
            self.assertEqual(sb.read_text("src/Widget.svelte"), valid_svelte)
            self.assertIn("ERR src/Widget.svelte:", bad_svelte.stderr)

            # 3. Broken .astro frontmatter blocked under --force
            bad_astro = self.adapter.run_raw(
                sb,
                [
                    "splice",
                    "src/Page.astro",
                    "--force",
                    "-c",
                    "<<<\nconst title: string = 'Home';\n===\nconst title: string = (;\n>>>\n",
                ],
            )
            assert_exit_code(bad_astro, 2, "broken .astro blocked under --force")
            self.assertEqual(sb.read_text("src/Page.astro"), valid_astro)
            self.assertIn("ERR src/Page.astro:2:", bad_astro.stderr)

            # 4. Valid SFC commit emits NO [PlainText:] tag; PlainText .txt emits explicit honesty tag
            ok_vue = self.adapter.splice_single(
                sb,
                "src/App.vue",
                code="<<<\nconst count: number = 1;\n===\nconst count: number = 2;\n>>>\n",
            )
            assert_exit_code(ok_vue, 0, "valid .vue splice")
            assert_stdout_not_contains(ok_vue, "[PlainText:")

            ok_txt = self.adapter.splice_single(
                sb,
                "notes.txt",
                code="<<<\nalpha\n===\nbeta\n>>>\n",
            )
            assert_exit_code(ok_txt, 0, "valid .txt splice")
            assert_stdout_contains(ok_txt, "[PlainText: binary/size checked; no AST grammar]")

            # 5. Pre-tx governance failure emits uniform ERR <file>:1:1 - <reason> on CLI & MCP
            esc_cli = self.adapter.run_raw(sb, ["splice", "../escape.rs", "-c", "pub fn x() {}\n"])
            self.assertNotEqual(esc_cli.exit_code, 0)
            self.assertIn("ERR ", esc_cli.stderr)
            self.assertIn(":1:1 - ", esc_cli.stderr)
            self.assertNotIn("error: ERR ", esc_cli.stderr)

            resp_esc, sess = self.adapter.mcp_call(
                sb, "aice_splice", {"filePath": "../escape.rs", "code": "pub fn x() {}\n"}
            )
            self.assertEqual(sess.exit_code, 0, sess.stderr)
            assert_mcp_tool_error(resp_esc, "ERR ")

    @e2e_case(
        case_id="T4-S20-05",
        tier=4,
        feature="F01",
        title="Step 20 Rules 8-10: pure-Rust aice agents hook with PATH='' (rewrite, passthrough, closed write deny, target/ allow)",
        tags=("step20", "rule8", "rule9", "rule10", "hooks", "F01"),
    )
    def test_s20_05_rules8_10_pure_rust_hook_empty_path_and_write_guards(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            sb.seed_file("src/app.rs", "pub fn run() -> i32 { 1 }\n")
            sb.seed_file("src/other.rs", "pub fn other() -> i32 { 2 }\n")
            sb.seed_file("config.json", '{"foo": "bar"}\n')
            sb.seed_file("target/tmp.o", "bin\n")

            # Strip python3 completely via PATH=""
            empty_path_env = sb.build_env({"PATH": ""})

            def eval_hook(cmd: str) -> dict[str, Any]:
                payload = json.dumps(
                    {"toolCall": {"name": "run_command", "args": {"CommandLine": cmd}}}
                )
                proc = subprocess.run(
                    [str(self.adapter.aice_bin), "agents", "hook", "--hook=active"],
                    cwd=str(sb.ws),
                    env=empty_path_env,
                    input=payload,
                    capture_output=True,
                    text=True,
                    check=True,
                )
                return json.loads(proc.stdout.strip())

            # 1. Rewrite `cat` to `aice read` (without `--full`, preventing >8,800 B terminal spill)
            r_cat = eval_hook("cat src/app.rs")
            self.assertEqual(r_cat.get("decision"), "allow", r_cat)
            rewritten = r_cat.get("overwrite", {}).get("CommandLine", "")
            self.assertEqual(rewritten, "AICE_HOOK_ROUTED=1 aice read src/app.rs", r_cat)
            self.assertNotIn("--full", rewritten, r_cat)

            # 2. Pass through `cat | jq` without rewriting
            r_pipe = eval_hook("cat config.json | jq .foo")
            self.assertEqual(r_pipe.get("decision"), "allow", r_pipe)
            self.assertNotIn("overwrite", r_pipe, r_pipe)

            # 3. Deny closed governed shell-write commands + traversal escape (Step 33_01: pure `rm` passes through,
            #    while `rm > file`, `rm && sed -i`, `cp`, `mv`, `dd`, `truncate`, `install`, and traversal writes deny)
            for bad_cmd in [
                "cp src/other.rs src/app.rs",
                "mv src/app.rs src/moved.rs",
                "rm src/app.rs > src/out.rs",
                "rm src/app.rs && sed -i 's/1/2/' src/app.rs",
                "dd if=/dev/zero of=src/app.rs count=1",
                "truncate -s 0 src/app.rs",
                "install -m 644 src/other.rs src/app.rs",
                "cp src/other.rs target/../src/app.rs",
            ]:
                r_bad = eval_hook(bad_cmd)
                self.assertEqual(r_bad.get("decision"), "deny", f"Expected deny for {bad_cmd!r}: {r_bad}")

            # 4. Allow build-artifact cleanup `rm -rf target/` AND pure file unlink `rm src/app.rs`
            for ok_rm in ("rm -rf target/", "rm src/app.rs"):
                r_clean = eval_hook(ok_rm)
                self.assertEqual(r_clean.get("decision"), "allow", f"Expected allow for {ok_rm!r}: {r_clean}")
                self.assertNotIn("overwrite", r_clean, r_clean)

    @e2e_case(
        case_id="T4-S20-06",
        tier=4,
        feature="F10",
        title="Step 20 Rule 11: aice verify 3-tier priority error preservation + overflow spill log & TRUNCATED banner",
        tags=("step20", "rule11", "verify", "F10"),
    )
    def test_s20_06_rule11_verify_3tier_compaction_and_spill_log(self) -> None:
        with Sandbox() as sb:
            sb.seed_config("enabled")
            spill_tmp = sb.outside / "verify_spill_tmp"
            spill_tmp.mkdir(parents=True, exist_ok=True)
            env_tmp = {"TMPDIR": str(spill_tmp)}

            # 1. Tier 1+2: massive passing noise + runtime stacks stripped while preserving all priority errors <= 8 KB
            py_tier2 = (
                "import sys\n"
                "for i in range(400):\n"
                "    print(f'g++ -O2 -Wall -c src/unit_{i}.cpp -o build/unit_{i}.o')\n"
                "    print(f'test module::case_{i} ... ok')\n"
                "for i in range(15):\n"
                "    print(f'error[E0308]: mismatched types in src/mod_{i}.rs:{i+10}:5')\n"
                "    print('stack backtrace:')\n"
                "    for j in range(40):\n"
                "        print(f'  {j}: std::rt::lang_start_internal at /rustc/hash/library/std/src/rt.rs:{j}')\n"
                "sys.exit(1)\n"
            )
            r_t2 = self.adapter.run_raw(sb, ["verify", "python3", "-c", py_tier2], env_overrides=env_tmp)
            assert_exit_code(r_t2, 1, "verify Tier 2 preserves exit code")
            self.assertLessEqual(len(r_t2.stdout.encode("utf-8")), 8000, "Tier 2 output exceeded 8KB")
            assert_stdout_not_contains(r_t2, "g++ -O2")
            assert_stdout_not_contains(r_t2, "std::rt::lang_start_internal")
            for i in range(15):
                assert_stdout_contains(r_t2, f"src/mod_{i}.rs:{i+10}:5")

            # 2. Tier 3: >20 KB of distinct error lines -> capped <= 8 KB + [TRUNCATED: ...] + private spill file
            py_tier3 = (
                "import sys\n"
                "for i in range(450):\n"
                "    print(f'error[E9999]: failure #{i:04d} at src/heavy_{i:04d}.rs:{i+1}:1 expected alpha got beta')\n"
                "sys.exit(3)\n"
            )
            r_t3 = self.adapter.run_raw(sb, ["verify", "python3", "-c", py_tier3], env_overrides=env_tmp)
            assert_exit_code(r_t3, 3, "verify Tier 3 preserves exit code 3")
            self.assertLessEqual(len(r_t3.stdout.encode("utf-8")), 8000, "Tier 3 output exceeded 8KB")
            assert_stdout_contains(r_t3, "[TRUNCATED:")
            assert_stdout_contains(r_t3, "full log:")
            assert_stdout_contains(r_t3, "aice verify --raw")
            assert_stdout_not_contains(r_t3, "aice read ")

            # Extract spill path from banner and verify on-disk integrity & 0600 permissions
            banner_line = [ln for ln in r_t3.stdout.splitlines() if "[TRUNCATED:" in ln][-1]
            spill_str = banner_line.split("full log: ", 1)[1].split(" or re-run", 1)[0].strip()
            spill_path = Path(spill_str)
            self.assertTrue(spill_path.is_file(), f"Missing spill file: {spill_path}")
            self.assertEqual(spill_path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(spill_path.parent.stat().st_mode & 0o777, 0o700)
            spill_body = spill_path.read_text(encoding="utf-8")
            self.assertIn("failure #0000", spill_body)
            self.assertIn("failure #0449", spill_body)
