# Step 02_03: Lever 1 — Native-First Default Reads, `--raw` & `--ir` Opt-In
- **Type:** Child (Parent: 02)
- **SSOT Target:** `SPEC.md` §1–§2 & `benchmarks/PROTOCOL.md` (zero body token expansion, eliminate reverse-transpilation thinking-token tax, accept `--raw`, preserve 32-language AICE IR behind `--ir`)
- **TDD (No Mocking Data):**
  - `crates/aice-batch-read/tests/lever1_native_first_read.rs` + CLI/MCP tests: real Rust/Go/C++/Python/JS files verified via `DefaultPipelineExecutor` & `aice_telemetry::count_cl100k`: default read emits exact native syntax (no `raw "`/`::=`/quoted types), body `cl100k <= raw_cl100k`, total `< native_read_file`, `--raw` bypasses auto-outline & returns verbatim disk text, `--ir` / `ir: true` emits full AICE IR.
  - Legacy AICE IR test suites updated to explicitly pass `--ir` / `ir: true` where asserting AICE IR syntax (`module ...`, `assert_is_aice_transformed`), preserving 100% IR test coverage.
- **BDD / HEBAR (No Mocking Data):** Fast Dev screening on `RW01..RW05` (`gemini_native` vs `gemini_aice_mcp` vs `gemini_aice_cli`, `N = 3`) + `triage.py` Keep/Revert evaluation against Cycle 4.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Keeps full `<= 300L` modularity, zero prohibited crates, zero subprocess spawns; records exact signed `ΔQ` and `thinking_tokens` delta on Dev screening before deciding Keep/Revert.
- **Verified Result:** *In progress.*
