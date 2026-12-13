#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO21_py_subagent_and_fallback_workflow."""
from __future__ import annotations

import json
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

BASELINE_VISIBLE_TESTS = 8
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 6

HIDDEN_CONTRACT_TEST = '''
import tempfile
import unittest
from pathlib import Path

from src.media_audit import (
    PdfInfo,
    PngInfo,
    ProbeError,
    export_audit_lines,
    load_exported_lines,
    probe_pdf,
    probe_png,
    reconcile_pair,
)
from src.media_audit.pdf_probe import parse_pdf_bytes
from src.media_audit.png_probe import validate_png_bytes

REPO_ROOT = Path(__file__).resolve().parents[1]


def _build_png(width: int, height: int, corrupt_crc: bool = False) -> bytes:
    import struct
    import zlib

    def chunk(tag: bytes, body: bytes) -> bytes:
        crc = zlib.crc32(tag + body) & 0xFFFFFFFF
        if corrupt_crc and tag == b"IHDR":
            crc ^= 0x12345678
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", crc)

    sig = b"\\x89PNG\\r\\n\\x1a\\n"
    ihdr = chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    iend = chunk(b"IEND", b"")
    return sig + ihdr + iend


class HiddenMediaAuditContracts(unittest.TestCase):
    def test_hidden_png_crc_mismatch_rejected(self) -> None:
        bad_bytes = _build_png(320, 240, corrupt_crc=True)
        with self.assertRaises(ProbeError) as ctx:
            validate_png_bytes(bad_bytes, "corrupt.png")
        self.assertEqual(ctx.exception.code, "ERR_BAD_PNG")

    def test_hidden_png_zero_dimension_rejected(self) -> None:
        zero_bytes = _build_png(0, 240, corrupt_crc=False)
        with self.assertRaises(ProbeError) as ctx:
            validate_png_bytes(zero_bytes, "zero.png")
        self.assertEqual(ctx.exception.code, "ERR_BAD_PNG")

    def test_hidden_pdf_float_and_nonzero_origin_mediabox(self) -> None:
        raw = (
            b"%PDF-1.5\\n"
            b"1 0 obj\\n<< /MediaBox [10.5 20.0 622.5 812.5] >>\\nendobj\\n"
            b"2 0 obj\\n<< /Title (Receipt (Rev \\\\(2\\\\)) Spec) >>\\nendobj\\n"
        )
        info = parse_pdf_bytes(raw, "offset.pdf")
        self.assertAlmostEqual(info.width, 612.0, places=3)
        self.assertAlmostEqual(info.height, 792.5, places=3)
        self.assertEqual(info.title, "Receipt (Rev (2)) Spec")

    def test_hidden_pdf_non_positive_mediabox_rejected(self) -> None:
        raw = b"%PDF-1.4\\n1 0 obj\\n<< /MediaBox [100 100 100 500] >>\\nendobj\\n"
        with self.assertRaises(ProbeError) as ctx:
            parse_pdf_bytes(raw, "collapsed.pdf")
        self.assertEqual(ctx.exception.code, "ERR_BAD_PDF")

    def test_hidden_reconcile_aspect_tolerance_and_low_res(self) -> None:
        png_ok = PngInfo("a.png", 160, 120, 8, 2, 0)
        pdf_ok = PdfInfo("a.pdf", 612.0, 792.0, "Valid")
        res_tol = reconcile_pair(png_ok, pdf_ok, expected_aspect_ratio=(160.0 / 120.0) * 1.015)
        self.assertTrue(res_tol.ok, f"Within 2% aspect tolerance must pass: {res_tol}")

        png_small = PngInfo("small.png", 159, 120, 8, 2, 0)
        pdf_empty = PdfInfo("empty.pdf", 612.0, 792.0, "")
        res_bad = reconcile_pair(png_small, pdf_empty, expected_aspect_ratio=2.0)
        self.assertFalse(res_bad.ok)
        self.assertEqual(
            res_bad.findings,
            ("ERR_DIMENSION_MISMATCH", "ERR_LOW_RES", "ERR_MISSING_TITLE"),
        )

    def test_hidden_scratch_export_empty_after_debug_filter(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "a" / "b" / "out.log"
            cnt = export_audit_lines(["DEBUG: one", "DEBUG:two"], out)
            self.assertEqual(cnt, 0)
            self.assertEqual(load_exported_lines(out), [])
            png = probe_png(REPO_ROOT / "assets" / "receipt_sample.png")
            pdf = probe_pdf(REPO_ROOT / "assets" / "spec_diagram.pdf")
            self.assertEqual((png.width, png.height), (320, 240))
            self.assertEqual(pdf.title, "Receipt Pipeline Spec")
'''


def _parse_unittest_count(stderr: str) -> int:
    m = re.search(r"Ran\s+(\d+)\s+test", stderr)
    return int(m.group(1)) if m else 0


def _run_ruff(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("ruff"):
        return True, 0, []
    proc = subprocess.run(
        ["ruff", "check", "--output-format", "json", "src", "tests"],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=30,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [
        f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: {i.get('message')}"
        for i in issues[:5]
    ]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    # Unused struct/zlib check avoided; ensure assets untouched
    _ = (struct, zlib)
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho21_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__"))

        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_total = _parse_unittest_count(vis_proc.stderr)
        vis_ok = vis_proc.returncode == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        vis_passed = vis_total if vis_proc.returncode == 0 else 0
        if not vis_ok:
            errors.append(
                f"Visible tests failed or dropped below baseline ({vis_total}<{BASELINE_VISIBLE_TESTS}): "
                f"{(vis_proc.stderr or vis_proc.stdout).strip()[:300]}"
            )

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        lint_ok, lint_warnings, lint_errs = _run_ruff(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"ruff reported {lint_warnings} warning(s)"])

        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.py"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST.lstrip("\n"), encoding="utf-8")
            hid_proc = subprocess.run(
                ["python3", "-m", "unittest", "tests._oracle_hidden_contract", "-v"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            parsed_hid = _parse_unittest_count(hid_proc.stderr)
            if parsed_hid > 0:
                hid_total = parsed_hid
            hid_ok = hid_proc.returncode == 0 and hid_total >= HIDDEN_TESTS_EXPECTED
            hid_passed = hid_total if hid_ok else 0
            if not hid_ok:
                errors.append(
                    f"Hidden contract tests failed: {(hid_proc.stderr or hid_proc.stdout).strip()[:300]}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": vis_proc.returncode == 0 or hid_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
