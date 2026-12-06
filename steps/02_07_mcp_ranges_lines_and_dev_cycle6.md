# Step 02_07: MCP `lines`/`ranges`/`startLine` Support, Rule Ordering Polish & Cycle 6 Dev Convergence
- **Type:** Child (Parent: 02)
- **SSOT Target:** `SPEC.md` §1–§2 & `benchmarks/PROTOCOL.md` (zero MCP read silent argument drops or `-32602` rejections on natural line-range shapes; eliminate spurious `aice find` turns on tiny tasks)
- **TDD (No Mocking Data):**
  - `crates/aice-cli/tests/mcp_read_lines_ranges.rs`: live `aice mcp` JSON-RPC tests verifying `lines: "1-30"`, `lines: [5, 10]`, `ranges: [{path, start, end}, ...]`, and `startLine`/`endLine` all return exact `// slice: L...` output instead of auto-outlining or throwing `-32602`, while rejecting malformed/inverted ranges cleanly.
- **BDD / HEBAR (No Mocking Data):** Clean-commit full 5-arm `N = 3` Cycle 6 Dev Checkpoint (`RW01..RW05`, 75 Tier C + 3 Tier A) + `triage.py` convergence check against Cycle 5.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Keeps `<= 300L` modularity, 0 warnings under `clippy -D warnings`, 0 subprocess spawns, strict 2-tool MCP lock.
- **Verified Result:** *In progress.*
