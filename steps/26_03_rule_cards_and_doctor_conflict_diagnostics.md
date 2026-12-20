# Step 26_03: Turn-First Rule-Card Hygiene & Non-Mutating `aice doctor` Conflict Diagnostics
- **Type:** Child (Parent: 26)
- **SSOT Target:** `SPEC.md` §§1, 2 (Rule cards `<= 300` exact `cl100k_base` BPE tokens, `:outline`/`search`/`symbol`-first read hygiene banning redundant chunked full-file reads, non-mutating `aice doctor` conflict detection preserving byte-exact user `GEMINI.md` per `T4-S25-04`)
- **TDD (No Mocking Data):**
  - Red → Green → Refactor in `crates/aice-governance/src/rules_markdown.rs` and tests: tighten `GLOBAL_GEMINI_RULES_MARKDOWN` and `MANDATORY_AGENT_RULES_MCP_MARKDOWN` (keeping every rule card strictly `<= 300` exact `cl100k_base` BPE tokens) to explicitly prioritize `:outline` / `search` / `symbol` first and forbid redundant line-chunked full-file reads.
  - Red → Green → Refactor in `crates/aice-cli/src/cmd_doctor*.rs` and tests: add a non-mutating `aice doctor` warning when `~/.gemini/GEMINI.md` contains a conflicting 150-line whole-file read rule alongside the AICE MCP block, with negative tests confirming clean `~/.gemini/GEMINI.md` stays `PASS` and user bytes outside `<!-- AICE:START ... --><!-- AICE:END -->` are NEVER mutated (`T4-S25-04`).
- **BDD / HEBAR (No Mocking Data):** Verified via `cargo test --workspace --release`, `tier4_step25.py` (`T4-S25-04`/`T4-S25-05`), and `tier4_step26.py`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Verify exact `cl100k_base` BPE token counts on all rule cards (`<= 300`), zero false positives on benign user rules in `GEMINI.md`, and zero mutation of host `~/.gemini/GEMINI.md`.
- **Verified Result:** `IN PROGRESS`
