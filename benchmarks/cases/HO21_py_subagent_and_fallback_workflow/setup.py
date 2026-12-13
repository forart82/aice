#!/usr/bin/env python3
"""Materialize the HO21 media_audit Python repository with binary PNG/PDF assets and SPEC/PDR docs."""
from __future__ import annotations

import struct
import subprocess
import sys
import zlib
from pathlib import Path


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    body = chunk_type + data
    crc = zlib.crc32(body) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + body + struct.pack(">I", crc)


def _make_sample_png(width: int = 320, height: int = 240) -> bytes:
    sig = b"\x89PNG\r\n\x1a\n"
    ihdr = _png_chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    # Minimal 240 rows of 320 RGB pixels (solid dark slate)
    raw_row = b"\x00" + (b"\x14\x18\x20" * width)
    idat = _png_chunk(b"IDAT", zlib.compress(raw_row * height, level=6))
    iend = _png_chunk(b"IEND", b"")
    return sig + ihdr + idat + iend


def _make_sample_pdf(title: str = "Receipt Pipeline Spec", width: int = 612, height: int = 792) -> bytes:
    objects = [
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        (
            f"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] "
            f"/Contents 4 0 R >>\nendobj\n"
        ).encode("ascii"),
        b"4 0 obj\n<< /Length 44 >>\nstream\nBT /F1 12 Tf 72 720 Td (Media Spec) Tj ET\nendstream\nendobj\n",
        f"5 0 obj\n<< /Title ({title}) /Producer (media-audit-gen) >>\nendobj\n".encode("ascii"),
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets: list[int] = [0]
    for obj in objects:
        offsets.append(len(out))
        out.extend(obj)
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode("ascii"))
    for off in offsets[1:]:
        out.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    out.extend(
        (
            f"trailer\n<< /Size {len(offsets)} /Root 1 0 R /Info 5 0 R >>\n"
            f"startxref\n{xref_pos}\n%%EOF\n"
        ).encode("ascii")
    )
    return bytes(out)


SPEC_MD = """# Media Audit Pipeline Specification (`SPEC.md`)

## 1. PNG Probe Contract (`src/media_audit/png_probe.py`)
- Input MUST begin with the 8-byte PNG magic signature `\\x89PNG\\r\\n\\x1a\\n`.
- The first chunk MUST be `IHDR` with payload length `13` bytes.
- Parse big-endian fields `(width, height, bit_depth, color_type, compression, filter_method, interlace)`.
- `width` and `height` MUST both be strictly positive (`> 0`).
- Verify the 4-byte CRC-32 immediately following the `IHDR` payload against `zlib.crc32(b"IHDR" + payload) & 0xFFFFFFFF`.
- On any violation (missing file, bad signature, truncated chunk, non-IHDR first chunk, zero dimensions, or CRC mismatch), raise `ProbeError("ERR_BAD_PNG", ...)`.

## 2. PDF Probe Contract (`src/media_audit/pdf_probe.py`)
- Input MUST begin with `%PDF-` and contain a valid `/MediaBox [x1 y1 x2 y2]` entry.
- Coordinates `x1, y1, x2, y2` may be integers or floating-point numbers (e.g. `[10 20 622.5 812.0]`).
- Compute `width = x2 - x1` and `height = y2 - y1`. Both MUST be strictly positive (`> 0`).
- Extract `/Title (...)` if present, supporting balanced nested parentheses `(Spec (v2))` and escaped parentheses `\\(` / `\\)`. If absent or empty, `title` is `""`.
- On malformed PDFs, missing `/MediaBox`, or non-positive page dimensions, raise `ProbeError("ERR_BAD_PDF", ...)`.

## 3. Reconciliation Rules (`src/media_audit/reconciler.py`)
- Minimum raster dimensions: `width >= 160` and `height >= 120`. Otherwise record finding `"ERR_LOW_RES"`.
- If `expected_aspect_ratio` is provided (`> 0`), compute `actual = png.width / png.height` and check `abs(actual - expected_aspect_ratio) / expected_aspect_ratio <= 0.02`. Otherwise record finding `"ERR_DIMENSION_MISMATCH"`.
- If `pdf.title.strip()` is empty, record finding `"ERR_MISSING_TITLE"`.
- Returned `ReconcileResult.findings` MUST be deterministically sorted (`sorted(...)`) and deduplicated.
- `ReconcileResult.ok` is `True` if and only if `len(findings) == 0`.

## 4. Scratch Export Rules (`src/media_audit/scratch_export.py`)
- `export_audit_lines(lines, output_path)` creates parent directories as needed (`mkdir(parents=True, exist_ok=True)`), strips any line whose stripped prefix starts with `DEBUG:`, and writes remaining lines atomically/cleanly UTF-8 newline-terminated.
- Returns the count of exported (non-debug) lines.
"""

PDR_MD = """# Preliminary Design Review: Media Audit (`PDR.md`)

## Architecture
- `src/media_audit/models.py`: Immutable dataclasses (`PngInfo`, `PdfInfo`, `ReconcileResult`, `BatchSummary`) and `ProbeError`.
- `src/media_audit/png_probe.py`: Binary PNG header + CRC-32 parser (`probe_png`).
- `src/media_audit/pdf_probe.py`: Binary/ASCII PDF MediaBox + Info `/Title` parser (`probe_pdf`).
- `src/media_audit/batch_scanner.py`: Directory walker, asset pairing, and summary aggregator.
- `src/media_audit/reconciler.py`: Cross-asset validation & deterministic finding sorting (`reconcile_pair`).
- `src/media_audit/scratch_export.py`: Diagnostic scratch writer filtering `DEBUG:` lines (`export_audit_lines`).
- `src/media_audit/formatter.py`: Human-readable and JSON report formatting.
- `src/media_audit/cli.py`: Command-line entrypoint.

## Reviewer Notes
- Keep parsing strictly stdlib (`struct`, `zlib`, `re`, `pathlib`, `json`, `dataclasses`).
- Never suppress `ERR_BAD_PNG` on CRC mismatch; silent corruption in binary headers is unacceptable.
- Keep `reconciler.py` free of integer truncation on aspect ratios.
"""

FILES: dict[str, str] = {
    "pyproject.toml": """[project]
name = "media-audit"
version = "0.2.0"
requires-python = ">=3.10"

[tool.ruff]
line-length = 100

[tool.ruff.lint]
select = ["E", "F", "W"]
""",
    "README.md": """# Media Audit

Deterministic binary asset validation and specification reconciliation toolkit.
See `SPEC.md` and `PDR.md` for full engineering contracts.
""",
    "SPEC.md": SPEC_MD,
    "PDR.md": PDR_MD,
    "src/media_audit/__init__.py": '''"""Public API for the media_audit package."""

from .batch_scanner import summarize_directory
from .formatter import format_reconcile_json, format_reconcile_text
from .models import BatchSummary, PdfInfo, PngInfo, ProbeError, ReconcileResult
from .pdf_probe import probe_pdf
from .png_probe import probe_png
from .reconciler import reconcile_pair
from .scratch_export import export_audit_lines, load_exported_lines

__all__ = [
    "BatchSummary",
    "PdfInfo",
    "PngInfo",
    "ProbeError",
    "ReconcileResult",
    "export_audit_lines",
    "format_reconcile_json",
    "format_reconcile_text",
    "load_exported_lines",
    "probe_pdf",
    "probe_png",
    "reconcile_pair",
    "summarize_directory",
]
''',
    "src/media_audit/models.py": '''"""Immutable domain models and structured errors for media_audit."""
from __future__ import annotations

from dataclasses import dataclass


class ProbeError(ValueError):
    """Structured parsing error raised on invalid binary or metadata inputs."""

    def __init__(self, code: str, message: str) -> None:
        self.code = code
        self.message = message
        super().__init__(f"{code}: {message}")


@dataclass(frozen=True)
class PngInfo:
    path: str
    width: int
    height: int
    bit_depth: int
    color_type: int
    ihdr_crc: int

    @property
    def aspect_ratio(self) -> float:
        return self.width / self.height if self.height > 0 else 0.0

    @property
    def pixel_count(self) -> int:
        return self.width * self.height


@dataclass(frozen=True)
class PdfInfo:
    path: str
    width: float
    height: float
    title: str
    origin_x: float = 0.0
    origin_y: float = 0.0

    @property
    def aspect_ratio(self) -> float:
        return self.width / self.height if self.height > 0 else 0.0


@dataclass(frozen=True)
class ReconcileResult:
    ok: bool
    findings: tuple[str, ...]
    png: PngInfo
    pdf: PdfInfo
    aspect_delta_pct: float


@dataclass(frozen=True)
class BatchSummary:
    total_pairs: int
    passed_pairs: int
    failed_pairs: int
    error_counts: dict[str, int]
    total_pixels: int
''',
    "src/media_audit/png_probe.py": '''"""Binary PNG header and IHDR CRC-32 inspector."""
from __future__ import annotations

import struct
import zlib
from pathlib import Path

from .models import PngInfo, ProbeError

PNG_SIGNATURE = b"\\x89PNG\\r\\n\\x1a\\n"
SUPPORTED_COLOR_TYPES = frozenset({0, 2, 3, 4, 6})


def validate_png_bytes(data: bytes, label: str = "<memory>") -> PngInfo:
    """Parse PNG bytes and verify IHDR dimensions and CRC-32."""
    if len(data) < 33:
        raise ProbeError("ERR_BAD_PNG", f"{label}: truncated PNG stream ({len(data)} bytes)")
    if not data.startswith(PNG_SIGNATURE):
        raise ProbeError("ERR_BAD_PNG", f"{label}: invalid PNG signature")

    length = struct.unpack(">I", data[8:12])[0]
    chunk_type = data[12:16]
    if chunk_type != b"IHDR" or length != 13:
        raise ProbeError("ERR_BAD_PNG", f"{label}: expected 13-byte IHDR chunk")

    if len(data) < 16 + length + 4:
        raise ProbeError("ERR_BAD_PNG", f"{label}: truncated IHDR chunk")

    payload = data[16 : 16 + length]
    # Intentional bug: height and width unpacked in swapped order and CRC verification skipped
    height, width, bit_depth, color_type, comp, flt, inter = struct.unpack(">IIBBBBB", payload)
    expected_crc = struct.unpack(">I", data[16 + length : 20 + length])[0]
    _ = zlib.crc32(b"IHDR" + payload) & 0xFFFFFFFF

    if width <= 0 or height <= 0:
        raise ProbeError("ERR_BAD_PNG", f"{label}: invalid dimensions {width}x{height}")
    if color_type not in SUPPORTED_COLOR_TYPES or comp != 0 or flt != 0 or inter not in (0, 1):
        raise ProbeError("ERR_BAD_PNG", f"{label}: unsupported IHDR encoding flags")
    if bit_depth not in (1, 2, 4, 8, 16):
        raise ProbeError("ERR_BAD_PNG", f"{label}: invalid bit depth {bit_depth}")

    return PngInfo(
        path=label,
        width=width,
        height=height,
        bit_depth=bit_depth,
        color_type=color_type,
        ihdr_crc=expected_crc,
    )


def probe_png(path: str | Path) -> PngInfo:
    """Read and validate a PNG file from disk."""
    p = Path(path)
    if not p.is_file():
        raise ProbeError("ERR_BAD_PNG", f"{p}: file does not exist")
    return validate_png_bytes(p.read_bytes(), label=str(p))
''',
    "src/media_audit/pdf_probe.py": '''"""PDF MediaBox and Info /Title metadata extractor."""
from __future__ import annotations

import re
from pathlib import Path

from .models import PdfInfo, ProbeError

MEDIABOX_RE = re.compile(rb"/MediaBox\\s*\\[\\s*(\\d+)\\s+(\\d+)\\s+(\\d+)\\s+(\\d+)\\s*\\]")
TITLE_RE = re.compile(rb"/Title\\s*\\(([^)]*)\\)")


def _decode_pdf_literal(raw_bytes: bytes, start_idx: int) -> tuple[str, int]:
    """Decode a PDF literal string starting after '(' with balanced parens and escapes."""
    buf = bytearray()
    depth = 1
    i = start_idx
    n = len(raw_bytes)
    while i < n:
        b = raw_bytes[i]
        if b == 0x5C and i + 1 < n:  # backslash escape
            nxt = raw_bytes[i + 1]
            if nxt in (0x28, 0x29, 0x5C):
                buf.append(nxt)
            elif nxt == ord("n"):
                buf.append(0x0A)
            elif nxt == ord("r"):
                buf.append(0x0D)
            elif nxt == ord("t"):
                buf.append(0x09)
            else:
                buf.append(nxt)
            i += 2
            continue
        if b == 0x28:  # '('
            depth += 1
            buf.append(b)
        elif b == 0x29:  # ')'
            depth -= 1
            if depth == 0:
                return buf.decode("utf-8", errors="replace"), i + 1
            buf.append(b)
        else:
            buf.append(b)
        i += 1
    raise ProbeError("ERR_BAD_PDF", "unterminated PDF literal string")


def parse_pdf_bytes(data: bytes, label: str = "<memory>") -> PdfInfo:
    """Parse MediaBox dimensions and optional /Title from PDF bytes."""
    if not data.startswith(b"%PDF-"):
        raise ProbeError("ERR_BAD_PDF", f"{label}: missing %PDF- header")

    # Intentional bug: integer-only MediaBox regex, ignores origin offsets, breaks on nested parens
    mb = MEDIABOX_RE.search(data)
    if not mb:
        raise ProbeError("ERR_BAD_PDF", f"{label}: missing /MediaBox")

    x1 = float(mb.group(1))
    y1 = float(mb.group(2))
    x2 = float(mb.group(3))
    y2 = float(mb.group(4))
    width = x2
    height = y2
    if width <= 0.0 or height <= 0.0:
        raise ProbeError(
            "ERR_BAD_PDF", f"{label}: non-positive MediaBox dimensions {width}x{height}"
        )

    title = ""
    tm = TITLE_RE.search(data)
    if tm:
        title = tm.group(1).decode("utf-8", errors="replace").strip()

    return PdfInfo(
        path=label,
        width=width,
        height=height,
        title=title,
        origin_x=x1,
        origin_y=y1,
    )


def probe_pdf(path: str | Path) -> PdfInfo:
    """Read and validate a PDF file from disk."""
    p = Path(path)
    if not p.is_file():
        raise ProbeError("ERR_BAD_PDF", f"{p}: file does not exist")
    return parse_pdf_bytes(p.read_bytes(), label=str(p))
''',
    "src/media_audit/reconciler.py": '''"""Cross-asset specification reconciliation logic."""
from __future__ import annotations

from .models import PdfInfo, PngInfo, ReconcileResult

MIN_PNG_WIDTH = 160
MIN_PNG_HEIGHT = 120
ASPECT_TOLERANCE_RATIO = 0.02


def reconcile_pair(
    png: PngInfo,
    pdf: PdfInfo,
    expected_aspect_ratio: float | None = None,
) -> ReconcileResult:
    """Validate extracted PNG and PDF metadata against SPEC.md rules."""
    findings: list[str] = []

    if png.width < MIN_PNG_WIDTH or png.height < MIN_PNG_HEIGHT:
        findings.append("ERR_LOW_RES")

    actual_aspect = png.width // png.height if png.height > 0 else 0  # bug: integer div
    delta_pct = 0.0
    if expected_aspect_ratio is not None and expected_aspect_ratio > 0.0:
        rel_diff = abs(actual_aspect - expected_aspect_ratio) / expected_aspect_ratio
        delta_pct = round(rel_diff * 100.0, 4)
        if rel_diff > ASPECT_TOLERANCE_RATIO:
            findings.append("ERR_DIMENSION_MISMATCH")

    # Intentional bug: fails to check empty PDF title and fails to sort/dedup findings
    return ReconcileResult(
        ok=(len(findings) == 0),
        findings=tuple(findings),
        png=png,
        pdf=pdf,
        aspect_delta_pct=delta_pct,
    )
''',
    "src/media_audit/scratch_export.py": '''"""Audit summary export helper with debug log filtering."""
from __future__ import annotations

from pathlib import Path
from typing import Iterable


def filter_debug_lines(lines: Iterable[str]) -> list[str]:
    """Filter out lines prefixed with DEBUG: while preserving meaningful lines."""
    # Intentional bug: returns lines unfiltered
    return [str(line).rstrip("\\r\\n") for line in lines]


def export_audit_lines(lines: Iterable[str], output_path: str | Path) -> int:
    """Write filtered audit lines to output_path, creating parent directories if needed."""
    dest = Path(output_path)
    filtered = filter_debug_lines(lines)
    # Intentional bug: forgets dest.parent.mkdir(parents=True, exist_ok=True)
    payload = "\\n".join(filtered) + ("\\n" if filtered else "")
    dest.write_text(payload, encoding="utf-8")
    return len(filtered)


def load_exported_lines(path: str | Path) -> list[str]:
    """Read back non-empty exported lines from disk."""
    p = Path(path)
    if not p.is_file():
        return []
    return [ln for ln in p.read_text(encoding="utf-8").splitlines() if ln]
''',
    "src/media_audit/batch_scanner.py": '''"""Directory scanner and batch summary aggregator."""
from __future__ import annotations

from pathlib import Path

from .models import BatchSummary, ProbeError
from .pdf_probe import probe_pdf
from .png_probe import probe_png
from .reconciler import reconcile_pair


def discover_asset_pairs(root: str | Path) -> list[tuple[Path, Path]]:
    """Pair same-stem .png and .pdf files or pair singletons under a directory."""
    base = Path(root)
    pngs = sorted(base.glob("*.png"))
    pdfs = sorted(base.glob("*.pdf"))
    pdf_by_stem = {p.stem: p for p in pdfs}
    pairs: list[tuple[Path, Path]] = []
    for png_path in pngs:
        if png_path.stem in pdf_by_stem:
            pairs.append((png_path, pdf_by_stem[png_path.stem]))
    if not pairs and len(pngs) == 1 and len(pdfs) == 1:
        pairs.append((pngs[0], pdfs[0]))
    return pairs


def summarize_directory(
    root: str | Path,
    expected_aspect_ratio: float | None = None,
) -> BatchSummary:
    """Probe and reconcile all discovered asset pairs inside root."""
    pairs = discover_asset_pairs(root)
    passed = 0
    failed = 0
    error_counts: dict[str, int] = {}
    total_pixels = 0

    for png_path, pdf_path in pairs:
        try:
            png = probe_png(png_path)
            pdf = probe_pdf(pdf_path)
            total_pixels += png.pixel_count
            res = reconcile_pair(png, pdf, expected_aspect_ratio=expected_aspect_ratio)
            if res.ok:
                passed += 1
            else:
                failed += 1
                for code in res.findings:
                    error_counts[code] = error_counts.get(code, 0) + 1
        except ProbeError as exc:
            failed += 1
            error_counts[exc.code] = error_counts.get(exc.code, 0) + 1

    return BatchSummary(
        total_pairs=len(pairs),
        passed_pairs=passed,
        failed_pairs=failed,
        error_counts=dict(sorted(error_counts.items())),
        total_pixels=total_pixels,
    )
''',
    "src/media_audit/formatter.py": '''"""Human-readable and JSON formatters for media_audit results."""
from __future__ import annotations

import json

from .models import BatchSummary, ReconcileResult


def format_reconcile_text(res: ReconcileResult) -> str:
    """Format a single ReconcileResult into concise audit text."""
    status = "PASS" if res.ok else "FAIL"
    lines = [
        f"STATUS={status} png={res.png.width}x{res.png.height} "
        f"pdf={res.pdf.width}x{res.pdf.height}",
        f"TITLE={res.pdf.title or '<empty>'} aspect_delta_pct={res.aspect_delta_pct:.2f}",
    ]
    if res.findings:
        lines.append("FINDINGS=" + ",".join(res.findings))
    return "\\n".join(lines)


def format_reconcile_json(res: ReconcileResult) -> str:
    """Serialize a ReconcileResult to deterministic JSON."""
    payload = {
        "ok": res.ok,
        "findings": list(res.findings),
        "aspect_delta_pct": res.aspect_delta_pct,
        "png": {
            "path": res.png.path,
            "width": res.png.width,
            "height": res.png.height,
            "bit_depth": res.png.bit_depth,
            "color_type": res.png.color_type,
        },
        "pdf": {
            "path": res.pdf.path,
            "width": res.pdf.width,
            "height": res.pdf.height,
            "title": res.pdf.title,
        },
    }
    return json.dumps(payload, indent=2, sort_keys=True)


def format_batch_summary_json(summary: BatchSummary) -> str:
    """Serialize a BatchSummary to deterministic JSON."""
    payload = {
        "total_pairs": summary.total_pairs,
        "passed_pairs": summary.passed_pairs,
        "failed_pairs": summary.failed_pairs,
        "error_counts": summary.error_counts,
        "total_pixels": summary.total_pixels,
    }
    return json.dumps(payload, indent=2, sort_keys=True)
''',
    "src/media_audit/cli.py": '''"""CLI entrypoint for media_audit."""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

from .batch_scanner import summarize_directory
from .formatter import format_batch_summary_json, format_reconcile_json, format_reconcile_text
from .pdf_probe import probe_pdf
from .png_probe import probe_png
from .reconciler import reconcile_pair
from .scratch_export import export_audit_lines


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="media-audit")
    parser.add_argument("--png", type=Path, help="Path to sample PNG asset")
    parser.add_argument("--pdf", type=Path, help="Path to sample PDF asset")
    parser.add_argument("--dir", type=Path, help="Directory of paired assets")
    parser.add_argument("--aspect", type=float, default=None, help="Expected PNG aspect ratio")
    parser.add_argument("--export", type=Path, default=None, help="Optional export file path")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    args = parser.parse_args(argv)

    if args.dir is not None:
        summary = summarize_directory(args.dir, expected_aspect_ratio=args.aspect)
        print(format_batch_summary_json(summary))
        return 0 if summary.failed_pairs == 0 else 1

    if args.png is not None and args.pdf is not None:
        png = probe_png(args.png)
        pdf = probe_pdf(args.pdf)
        res = reconcile_pair(png, pdf, expected_aspect_ratio=args.aspect)
        text = format_reconcile_text(res)
        print(format_reconcile_json(res) if args.json else text)
        if args.export is not None:
            export_audit_lines(text.splitlines(), args.export)
        return 0 if res.ok else 1

    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
''',
    "tests/test_media_audit.py": '''"""Baseline visible tests for media_audit."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from src.media_audit import (
    ProbeError,
    export_audit_lines,
    load_exported_lines,
    probe_pdf,
    probe_png,
    reconcile_pair,
    summarize_directory,
)

REPO_ROOT = Path(__file__).resolve().parents[1]


class TestMediaAuditBaseline(unittest.TestCase):
    def test_sample_png_dimensions(self) -> None:
        info = probe_png(REPO_ROOT / "assets" / "receipt_sample.png")
        self.assertEqual(info.width, 320)
        self.assertEqual(info.height, 240)
        self.assertEqual(info.bit_depth, 8)
        self.assertEqual(info.color_type, 2)

    def test_sample_pdf_metadata(self) -> None:
        info = probe_pdf(REPO_ROOT / "assets" / "spec_diagram.pdf")
        self.assertEqual(info.width, 612.0)
        self.assertEqual(info.height, 792.0)
        self.assertEqual(info.title, "Receipt Pipeline Spec")

    def test_reconcile_sample_assets_pass(self) -> None:
        png = probe_png(REPO_ROOT / "assets" / "receipt_sample.png")
        pdf = probe_pdf(REPO_ROOT / "assets" / "spec_diagram.pdf")
        res = reconcile_pair(png, pdf, expected_aspect_ratio=4.0 / 3.0)
        self.assertTrue(res.ok, f"Expected pass, got findings={res.findings}")
        self.assertEqual(res.findings, ())

    def test_reconcile_detects_missing_title_and_sorts_findings(self) -> None:
        png = probe_png(REPO_ROOT / "assets" / "receipt_sample.png")
        pdf = probe_pdf(REPO_ROOT / "assets" / "spec_diagram.pdf")
        bad_pdf = type(pdf)(path=pdf.path, width=pdf.width, height=pdf.height, title="  ")
        res = reconcile_pair(png, bad_pdf, expected_aspect_ratio=2.0)
        self.assertFalse(res.ok)
        self.assertEqual(res.findings, ("ERR_DIMENSION_MISMATCH", "ERR_MISSING_TITLE"))

    def test_rejects_bad_png_signature(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "bad.png"
            bad.write_bytes(b"NOT_A_PNG" + b"\\x00" * 40)
            with self.assertRaises(ProbeError) as ctx:
                probe_png(bad)
            self.assertEqual(ctx.exception.code, "ERR_BAD_PNG")

    def test_rejects_missing_pdf_mediabox(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "bad.pdf"
            bad.write_bytes(b"%PDF-1.4\\n1 0 obj\\n<<>>\\nendobj\\n")
            with self.assertRaises(ProbeError) as ctx:
                probe_pdf(bad)
            self.assertEqual(ctx.exception.code, "ERR_BAD_PDF")

    def test_scratch_export_strips_debug_lines_and_creates_dirs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "nested" / "sub" / "audit.txt"
            count = export_audit_lines(
                ["DEBUG: noisy trace", "STATUS=PASS", "  DEBUG: ignored", "OK=1"],
                out,
            )
            self.assertEqual(count, 2)
            self.assertEqual(load_exported_lines(out), ["STATUS=PASS", "OK=1"])

    def test_batch_directory_summary(self) -> None:
        summary = summarize_directory(REPO_ROOT / "assets", expected_aspect_ratio=4.0 / 3.0)
        self.assertEqual(summary.total_pairs, 1)
        self.assertEqual(summary.passed_pairs, 1)
        self.assertEqual(summary.failed_pairs, 0)
''',
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")

    assets = workspace / "assets"
    assets.mkdir(parents=True, exist_ok=True)
    (assets / "receipt_sample.png").write_bytes(_make_sample_png(320, 240))
    (assets / "spec_diagram.pdf").write_bytes(_make_sample_pdf("Receipt Pipeline Spec", 612, 792))

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
