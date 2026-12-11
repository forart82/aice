# Step 06_01: Zero-Error Hardening Across MCP, CLI `search`, and Batch Splice Hunks
- **Type:** Child (Parent: 06)
- **SSOT Target:** `SPEC.md` (MCP/CLI Zero-Error Ergonomics & Safe Hunk Matching Invariants)
- **TDD (No Mocking Data):** Failing integration & unit tests in `tests/integration/step06_zero_errors.rs` using real `aice` CLI/MCP JSON-RPC invocations and real workspace files:
  1. MCP `aice_read` with nested `lines: [[1, 50]]`, `lines: [[1, 20], [40, 60]]`, `lines: ["1-20", "40-60"]`, `lines: [{"start": 1, "end": 20}]`, and hostile invalid `lines: [[0, 10]]` / `lines: ["bad"]` rejection.
  2. MCP `aice_read` with `paths: ["src/mod.rs"]` + `ranges: [{"start": 1, "end": 25}]` (inheriting `path` from top-level `paths`), plus hostile `ranges: [{"start": 1, "end": 25}]` with NO top-level path still rejecting cleanly.
  3. MCP `tools/call` with stringified JSON `arguments: "{\"paths\":[\"src/mod.rs\"],\"full\":true}"` succeeding, plus hostile invalid/non-object stringified JSON `arguments: "[1,2]"` / `"not-json"` still returning `-32602 Invalid params: arguments must be an object`.
  4. CLI `aice search -f codec.go "DecodeHeader|EncodeHeader"`, `aice search --file=codec.go -i "decodeheader"`, `aice search -e "pattern" -A 1 -B 2 codec.go`, `aice search -F "a+b"` literal search, plus hostile `aice search -f` missing value returning exit 1.
  5. Batch splice `hunk.rs`: spurious `>>>` immediately before `===` (`<<<\nold\n>>>\n===\nnew\n>>>`, exact `HO09`/`HO13` repro) applies cleanly while `<<<\n>>>\n===\nnew\n>>>` (empty search) still fails cleanly.
  6. Batch splice `hunk_match.rs`: unique multi-line mid-line substring hunk (exact Claude `HO16` repro) applies cleanly while ambiguous multi-line mid-line substring STILL fails with `Ambiguous hunk matched 2 locations`, AND `SyntaxFirewall` STILL rejects invalid syntax after hunk match.
  7. Multi-file batch splice failure MUST identify the failing relative file path (`File: <rel_path>`) in `HunkMismatch` and `Ambiguous hunk` diagnostics.
- **BDD / HEBAR (No Mocking Data):** Verified via real `agy` sweeps in Child `06_06`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Never weakens `SyntaxFirewall`, ambiguity rejection, or empty-truncation guards. Genuinely ambiguous hunks or invalid syntax MUST still fail.
- **Verified Result:** ✅ Verified (`check_line_limits.py` 580 files <= 300L; `step06_zero_errors` 4/4 PASS; `mcp_read_lines_ranges` 3/3 PASS; `w4_m2_batch_write` 16/16 PASS; `w4_m3_mcp_server` 14/14 PASS; `aice-batch-write` 50/50 PASS; `clippy --workspace --all-targets -- -D warnings` 0 warnings).
