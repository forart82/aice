# Step 02_02: Runner Hardening (`McpStateGuard` Lock, `--resume`), Deep Triage & Tier A `A03`
- **Type:** Child (Parent: 02)
- **SSOT Target:** `benchmarks/PROTOCOL.md` §1–§3 & `AGENTS.md` Pillars 3, 6, 7
- **TDD (No Mocking Data):**
  - `benchmarks/runner/test_runner_hardening.py`: `5/5` passed (`0.837s`) — real multi-process `fcntl.flock` serialization in `McpStateGuard`, `--resume` binary/commit mismatch rejection & completed `run_id` skipping, live `query_live_mcp_schema_json` against compiled `aice` binary, and `triage.py` on Cycle 4 artifacts.
  - `benchmarks/cases/A03_real_repo_compression_and_ergonomics/`: verified RED (`0/9` checks) on baseline `0.9.53` binary with exact `bpe-openai` metering (`store.go` 685→760, `ring.hpp` 204→223, `dispatch.py` 99→114, `--raw` rejected, `34,688B` multi-file `full:true` spill, CLI hint leak on MCP, `464` cl100k MCP schema / `365`-char init instructions, mixed-hunk rejection).
- **BDD / HEBAR (No Mocking Data):** `triage.py` audited all 75 Cycle 4 live runs, uncovering 106 IR token expansions, 12 spills, 56 AICE redundant reads/post-read outlines, 3 AICE failures, and a new 4×-weighted output-token driver (`aice_splice` emitted `10,855B–11,241B` vs `native_edit_file` `6,617B`, +64–70% more edit argument bytes due to full-symbol rewrites).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** `A03` intentionally remains RED until Steps `02_03..02_06` land and fix all 9 checks; `A01` and `A02` stay GREEN (`PASS`).
- **Verified Result:** `✅ Verified` (Stage 1 harness + Cycle 4 triage + RED baseline gate locked).
