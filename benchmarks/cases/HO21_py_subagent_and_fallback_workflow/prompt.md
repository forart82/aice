# Media Audit Pipeline Bugfix & Specification Reconciliation

Inspect `SPEC.md`, `PDR.md`, and the sample binary assets (`assets/receipt_sample.png` and `assets/spec_diagram.pdf`), then fix all defects in `src/media_audit/` without modifying `SPEC.md`, `PDR.md`, or `assets/`.

## Requirements
1. Read `SPEC.md` and `PDR.md` to confirm the exact binary parsing, validation, reconciliation, and scratch-export rules.
2. Inspect `assets/receipt_sample.png` and `assets/spec_diagram.pdf` to verify the real sample metadata and ensure `media_audit` handles both assets accurately.
3. Fix the bugs across `src/media_audit/png_probe.py`, `src/media_audit/pdf_probe.py`, `src/media_audit/reconciler.py`, and `src/media_audit/scratch_export.py`:
   - `png_probe.py`: Parse PNG signature, IHDR dimensions (`width`, `height`), `bit_depth`, `color_type`, and verify the IHDR CRC-32 checksum. Reject corrupt signatures, truncated chunks, zero dimensions, or CRC mismatches with `ProbeError("ERR_BAD_PNG", ...)`.
   - `pdf_probe.py`: Parse `/MediaBox [x1 y1 x2 y2]` (supporting integer and float bounds and non-zero origins where width = `x2 - x1` and height = `y2 - y1`, rejecting non-positive dimensions) and `/Title (...)` (supporting balanced nested parentheses and escaped `\\(`/`\\)`). Reject malformed PDFs with `ProbeError("ERR_BAD_PDF", ...)`.
   - `reconciler.py`: Enforce minimum PNG width/height (`>= 160x120`), exact or within-2% aspect-ratio check against expected spec ratio when provided, non-empty PDF title (`ERR_MISSING_TITLE`), and deterministically sorted finding codes (`sorted`).
   - `scratch_export.py`: Write filtered audit summaries to any target file path (creating parent directories if needed) while stripping any `DEBUG:`-prefixed log lines from the exported output.
4. Preserve all existing baseline tests in `tests/test_media_audit.py` and add at least 3 new unit tests covering CRC failures, non-zero-origin/float PDF MediaBox + nested parentheses titles, reconciliation tolerances, and scratch-export filtering.
5. Ensure `python3 -m unittest discover -s tests -v` and `ruff check src tests` pass with zero warnings.
