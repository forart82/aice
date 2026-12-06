# Step 02_05: Lever 4 — Compact Rules, Pruned Advertised MCP Schema, 1-Line Init Instructions & Compact Commit Echo
- **Type:** Child (Parent: 02)
- **SSOT Target:** `SPEC.md` §1–§2 & `benchmarks/PROTOCOL.md` (cut Turn-1 overhead & commit echo bytes; steer surgical hunks to cut 4× output-token splice payload verbosity; remove stale `IR != disk lines` and `aice find -d 2` pitfalls)
- **TDD (No Mocking Data):**
  - `crates/aice-pipeline/tests/seal_enforcement.rs` (`CANONICAL_MCP_TOOLS_JSON` byte-exact parity, `cl100k <= 220`), `crates/aice-cli/tests/wsl_claude_mcp.rs` (`MCP_INIT_INSTRUCTIONS <= 140` chars), `crates/aice-governance/tests/rules_and_agents.rs` (`MANDATORY_AGENT_RULES_MARKDOWN <= 240` cl100k), `crates/aice-batch-write/src/tx_commit.rs` compact commit banner (`<= 40` chars).
  - Tier A `A03` progresses from `6/9` to `8/9` (`mcp_schema_budget`, `compact_commit_echo` — wait: `compact_commit_echo` checks `sp_res.stdout` after mixed-hunk succeeds in Lever 5, so `A03` hits `7/9` now and `9/9` after Lever 5!).
- **BDD / HEBAR (No Mocking Data):** Fast targeted screening on `RW01`, `RW02`, `RW04`, `RW05` (specifically testing RW05 tiny negative-control fixed overhead drop + RW01 CLI `aice find` fix + RW02 4× splice payload drop) under Keep/Revert.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Keeps full dynamic MCP alias parsing in `mcp_map_read.rs` & `mcp_map_write.rs` (zero breaking changes to callers); keeps `<= 300L` modularity & zero subprocess spawns.
- **Verified Result:** *In progress.*
