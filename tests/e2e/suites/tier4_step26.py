"""Tier 4 Step 26 Opaque-Box E2E Suite against the real AICE release binary (zero mocks).

Covers Step 26 zero-spill MCP inline caps, MCP-accurate continuation hints, and
non-mutating `aice doctor` conflict detection:
  T4-S26-01  Dense Markdown (>=15 KB, ~43L) single explicit line-range slice <= 8,800 B + next cursor + no split 5+ tip
  T4-S26-02  ~10.7 KB Rust module explicit line-range & symbol slices <= 8,800 B + authentic cursor + no split 5+ tip
  T4-S26-03  Bare directory discovery on large tree (>=14 KB) <= 8,800 B + MCP-accurate hint (zero CLI `aice find <subdir>`)
  T4-S26-04  Broad search across large repo <= 8,800 B
  T4-S26-05  `aice doctor` (& `--json`) WARN on conflicting 150-line whole-file rule in GEMINI.md, byte-exact non-mutating
  T4-S26-06  Clean isolated GEMINI.md (with AICE MCP block, no 150-line conflict) stays PASS in `aice doctor --json`
"""

from __future__ import annotations

import hashlib
import json
import re
import stat
import subprocess
import sys
import unittest
from pathlib import Path
from typing import Any

from harness.adapter import AiceAdapter
from harness.assertions import assert_exit_code
from harness.config import ROOT_DIR
from harness.reporting import e2e_case
from harness.sandbox import Sandbox

MCP_BYTE_CAP = 8_800
HO33_SETUP = ROOT_DIR / "benchmarks" / "cases" / "HO33_rust_dense_spec_and_slice_audit" / "setup.py"
HO34_SETUP = ROOT_DIR / "benchmarks" / "cases" / "HO34_polyglot_large_tree_surgical_fix" / "setup.py"

CONFLICT_USER_MD = (
    "## Global Output & Safety Rules\n\n"
    "3. **Surgical File Reads:** Never read a whole file over 150 lines at once; "
    "always pass `start_line` and `end_line` to `view_file`.\n"
)
CLEAN_USER_MD = (
    "## Global Output & Safety Rules\n\n"
    "Be concise and verify every claim against live command output.\n"
)

DOCTOR_WARN_SUMMARY = (
    "global ~/.gemini/GEMINI.md has conflicting 150-line whole-file read rule alongside AICE MCP block"
)
DOCTOR_WARN_DETAIL_RE = re.compile(
    r"^conflicting GEMINI\.md rule \(L\d+\): 150-line whole-file read rule alongside AICE MCP block"
)
DOCTOR_WARN_FIX = (
    "Narrow or remove the 150-line whole-file read rule in ~/.gemini/GEMINI.md (use :outline/search/symbol first)"
)


def _mcp_calls(
    adapter: AiceAdapter, sb: Sandbox, calls: list[dict[str, Any]], cwd: Path | None = None
) -> list[dict[str, Any]]:
    reqs: list[dict[str, Any]] = [
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "e2e-s26", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
    ]
    for idx, call in enumerate(calls, start=1):
        reqs.append(
            {"jsonrpc": "2.0", "id": idx, "method": "tools/call", "params": call}
        )
    stdin = "".join(json.dumps(r, separators=(",", ":")) + "\n" for r in reqs)
    res = adapter.run_raw(sb, ["mcp"], stdin=stdin, cwd=cwd or sb.ws)
    by_id: dict[int, dict[str, Any]] = {}
    for line in res.stdout.splitlines():
        if line.strip():
            msg = json.loads(line)
            if isinstance(msg.get("id"), int):
                by_id[msg["id"]] = msg
    out: list[dict[str, Any]] = []
    for idx in range(1, len(calls) + 1):
        if idx not in by_id:
            raise AssertionError(
                f"missing tools/call response id={idx}; stdout={res.stdout!r} stderr={res.stderr!r}"
            )
        out.append(by_id[idx])
    return out


def _mcp_text(resp: dict[str, Any]) -> str:
    if "error" in resp:
        raise AssertionError(f"unexpected JSON-RPC error: {resp!r}")
    res = resp.get("result") or {}
    if res.get("isError"):
        raise AssertionError(f"unexpected MCP isError: {resp!r}")
    return "".join(c.get("text", "") for c in res.get("content", []))


def _run_setup(script: Path, dest: Path) -> None:
    proc = subprocess.run(
        [sys.executable, str(script), str(dest)],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(f"{script.name} failed: {proc.stderr or proc.stdout}")


def _sha_mode(path: Path) -> tuple[str, int]:
    return hashlib.sha256(path.read_bytes()).hexdigest(), stat.S_IMODE(path.stat().st_mode)


def _seed_project_manifest(root: Path) -> None:
    (root / ".git").mkdir(exist_ok=True)
    (root / "Cargo.toml").write_text(
        '[package]\nname = "p"\nversion = "0.1.0"\n', encoding="utf-8"
    )
    (root / "src").mkdir(exist_ok=True)
    (root / "src" / "lib.rs").write_text("pub fn ok() -> i32 { 1 }\n", encoding="utf-8")


class TestTier4Step26(unittest.TestCase):
    """Step 26 zero-spill MCP caps, continuation hints, and doctor conflict check."""

    def setUp(self) -> None:
        self.adapter = AiceAdapter()

    @e2e_case(
        case_id="T4-S26-01",
        tier=4,
        feature="F13",
        title="Dense Markdown (>=15KB) single explicit line-range slice stays <= 8,800 B with disk cursor",
        tags=("step26", "mcp", "zero-spill", "markdown"),
    )
    def test_dense_markdown_single_slice_zero_spill(self) -> None:
        with Sandbox() as sb:
            _run_setup(HO33_SETUP, sb.ws)
            rfc = sb.ws / "docs" / "RFC_SETTLEMENT.md"
            raw_bytes = rfc.stat().st_size
            self.assertGreaterEqual(raw_bytes, 15_000, f"expected >=15KB RFC, got {raw_bytes}B")
            total_lines = len(rfc.read_text(encoding="utf-8").splitlines())

            [resp] = _mcp_calls(
                self.adapter,
                sb,
                [{"name": "aice_read", "arguments": {"path": "docs/RFC_SETTLEMENT.md", "lines": f"1-{total_lines}"}}],
            )
            txt = _mcp_text(resp)
            txt_bytes = len(txt.encode("utf-8"))
            self.assertLessEqual(txt_bytes, MCP_BYTE_CAP, f"dense MD slice spilled: {txt_bytes}B")
            self.assertNotIn("split 5+ targets", txt, txt)
            m = re.search(r"next:\s+docs/RFC_SETTLEMENT\.md:L(\d+)-L(\d+)", txt)
            self.assertIsNotNone(m, f"expected authentic next cursor in truncated MD slice:\n{txt}")
            assert m is not None
            ns, ne = int(m.group(1)), int(m.group(2))
            self.assertGreater(ns, 1)
            self.assertLessEqual(ns, ne)
            self.assertLessEqual(ne, total_lines)

    @e2e_case(
        case_id="T4-S26-02",
        tier=4,
        feature="F13",
        title="~10.7KB Rust module explicit line-range and symbol slices stay <= 8,800 B without split 5+ tip",
        tags=("step26", "mcp", "zero-spill", "rust"),
    )
    def test_rust_module_single_slice_and_symbol_zero_spill(self) -> None:
        with Sandbox() as sb:
            _run_setup(HO33_SETUP, sb.ws)
            ledger = sb.ws / "crates" / "clearing-ledger" / "src" / "ledger.rs"
            self.assertGreater(ledger.stat().st_size, 10_000)
            total_lines = len(ledger.read_text(encoding="utf-8").splitlines())

            # Add one large symbol (~10.7KB) to exercise the explicit :Symbol MCP branch too
            big_fn_lines = ["pub fn settlement_dispatch_matrix(code: u32) -> &'static str {"]
            big_fn_lines.append("    match code {")
            for i in range(180):
                big_fn_lines.append(
                    f'        {i} => "clearing_route_handler_entry_segment_alpha_{i:03}_verified",'
                )
            big_fn_lines.append('        _ => "clearing_route_handler_fallback_unmatched_entry",')
            big_fn_lines.append("    }")
            big_fn_lines.append("}")
            sb.seed_file("src/matrix.rs", "\n".join(big_fn_lines) + "\n")
            self.assertGreater((sb.ws / "src" / "matrix.rs").stat().st_size, 10_000)

            r_range, r_sym = _mcp_calls(
                self.adapter,
                sb,
                [
                    {
                        "name": "aice_read",
                        "arguments": {
                            "path": "crates/clearing-ledger/src/ledger.rs",
                            "lines": f"1-{total_lines}",
                        },
                    },
                    {
                        "name": "aice_read",
                        "arguments": {"path": "src/matrix.rs:settlement_dispatch_matrix"},
                    },
                ],
            )
            t_range = _mcp_text(r_range)
            t_sym = _mcp_text(r_sym)
            self.assertLessEqual(len(t_range.encode("utf-8")), MCP_BYTE_CAP, f"range={len(t_range.encode('utf-8'))}B")
            self.assertLessEqual(len(t_sym.encode("utf-8")), MCP_BYTE_CAP, f"sym={len(t_sym.encode('utf-8'))}B")
            self.assertNotIn("split 5+ targets", t_range, t_range)
            self.assertNotIn("split 5+ targets", t_sym, t_sym)
            self.assertRegex(t_range, r"next:\s+crates/clearing-ledger/src/ledger\.rs:L(\d+)-L(\d+)")
            self.assertRegex(t_sym, r"next:\s+src/matrix\.rs:L(\d+)-L(\d+)")

    @e2e_case(
        case_id="T4-S26-03",
        tier=4,
        feature="F13",
        title="Bare directory discovery on large tree (>=14KB) stays <= 8,800 B with MCP-accurate hint",
        tags=("step26", "mcp", "zero-spill", "discovery"),
    )
    def test_large_tree_discovery_zero_spill_and_mcp_hint(self) -> None:
        with Sandbox() as sb:
            _run_setup(HO34_SETUP, sb.ws)
            rels = sorted(
                p.relative_to(sb.ws).as_posix()
                for p in sb.ws.rglob("*")
                if p.is_file() and ".git" not in p.parts
            )
            bare_bytes = len("\n".join(rels).encode("utf-8"))
            self.assertGreaterEqual(bare_bytes, 14_000, f"expected >=14KB bare listing, got {bare_bytes}B")

            [resp] = _mcp_calls(
                self.adapter,
                sb,
                [{"name": "aice_read", "arguments": {"path": "."}}],
            )
            txt = _mcp_text(resp)
            txt_bytes = len(txt.encode("utf-8"))
            self.assertLessEqual(txt_bytes, MCP_BYTE_CAP, f"discovery spilled: {txt_bytes}B")
            self.assertNotIn("aice find ", txt, f"MCP discovery leaked CLI hint:\n{txt}")
            self.assertNotIn("split 5+ targets", txt, txt)

    @e2e_case(
        case_id="T4-S26-04",
        tier=4,
        feature="F13",
        title="Broad search on large polyglot repo stays <= 8,800 B",
        tags=("step26", "mcp", "zero-spill", "search"),
    )
    def test_large_repo_search_zero_spill(self) -> None:
        with Sandbox() as sb:
            _run_setup(HO34_SETUP, sb.ws)
            [resp] = _mcp_calls(
                self.adapter,
                sb,
                [{"name": "aice_read", "arguments": {"search": "export"}}],
            )
            txt = _mcp_text(resp)
            txt_bytes = len(txt.encode("utf-8"))
            self.assertLessEqual(txt_bytes, MCP_BYTE_CAP, f"search spilled: {txt_bytes}B")
            self.assertNotIn("split 5+ targets", txt, txt)

    @e2e_case(
        case_id="T4-S26-05",
        tier=4,
        feature="F14",
        title="aice doctor warns on conflicting 150-line whole-file rule in GEMINI.md without mutating it",
        tags=("step26", "doctor", "gemini-md", "non-mutating"),
    )
    def test_doctor_warns_conflicting_gemini_md_rule_non_mutating(self) -> None:
        with Sandbox() as sb:
            _seed_project_manifest(sb.ws)
            gem = sb.home / ".gemini"
            (gem / "config").mkdir(parents=True, exist_ok=True)
            md = gem / "GEMINI.md"
            md.write_text(CONFLICT_USER_MD, encoding="utf-8")
            md.chmod(0o640)

            setup_res = self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home)
            assert_exit_code(setup_res, 0, f"agents setup: {setup_res.stderr}")
            before = _sha_mode(md)

            res = self.adapter.run_raw(sb, ["doctor"], cwd=sb.ws)
            assert_exit_code(res, 0, f"doctor must exit 0 on WARN: {res.stdout}{res.stderr}")
            self.assertIn(DOCTOR_WARN_SUMMARY, res.stdout + res.stderr)

            jres = self.adapter.run_raw(sb, ["doctor", "--json"], cwd=sb.ws, expect_json=True)
            assert_exit_code(jres, 0, f"doctor --json: {jres.stdout}{jres.stderr}")
            doc = jres.stdout_json
            self.assertIsInstance(doc, dict, jres.stdout)
            by_id = {c["id"]: c for c in doc.get("checks", [])}
            self.assertEqual(len(doc.get("checks", [])), 6, sorted(by_id))
            chk = by_id["agent_setup"]
            self.assertEqual(chk["status"], "WARN", chk)
            self.assertIn(DOCTOR_WARN_SUMMARY, chk.get("summary", ""), chk)
            details = chk.get("details") or []
            self.assertTrue(
                any(DOCTOR_WARN_DETAIL_RE.search(str(d)) for d in details),
                f"missing expected detail pattern in {details!r}",
            )
            self.assertIn(DOCTOR_WARN_FIX, str(chk.get("fix", "")), chk)

            # Byte-exact non-mutating guarantee
            self.assertEqual(_sha_mode(md), before, "aice doctor must never mutate GEMINI.md")
            self.assertIn(CONFLICT_USER_MD.strip(), md.read_text(encoding="utf-8"))

    @e2e_case(
        case_id="T4-S26-06",
        tier=4,
        feature="F14",
        title="Clean isolated GEMINI.md alongside AICE MCP block stays PASS in aice doctor",
        tags=("step26", "doctor", "gemini-md", "clean-control"),
    )
    def test_doctor_clean_gemini_md_stays_pass(self) -> None:
        with Sandbox() as sb:
            _seed_project_manifest(sb.ws)
            gem = sb.home / ".gemini"
            (gem / "config").mkdir(parents=True, exist_ok=True)
            md = gem / "GEMINI.md"
            md.write_text(CLEAN_USER_MD, encoding="utf-8")

            setup_res = self.adapter.run_raw(sb, ["agents", "setup"], cwd=sb.home)
            assert_exit_code(setup_res, 0, f"agents setup: {setup_res.stderr}")

            jres = self.adapter.run_raw(sb, ["doctor", "--json"], cwd=sb.ws, expect_json=True)
            assert_exit_code(jres, 0, f"doctor --json: {jres.stdout}{jres.stderr}")
            doc = jres.stdout_json
            self.assertIsInstance(doc, dict, jres.stdout)
            by_id = {c["id"]: c for c in doc.get("checks", [])}
            self.assertEqual(by_id["agent_setup"]["status"], "PASS", by_id["agent_setup"])
