# Step 02_04: Lever 2 — Disk Line Anchors, Outline Function Packing, Multi-File `full:true` 8.8KB Cap & MCP Auto-Outline Hints
- **Type:** Child (Parent: 02)
- **SSOT Target:** `SPEC.md` §1–§2 & `benchmarks/PROTOCOL.md` (kill post-read `--outline` turns, pack repetitive short functions/methods, eliminate `>8,800B` multi-file `full:true` / `--full` `output.txt` spills, emit MCP-native auto-outline hints)
- **TDD (No Mocking Data):**
  - `crates/aice-batch-read/tests/lever2_outline_and_cap.rs`: real Rust/Go/JS files verifying `[L1-LN]` file headers + `[Lstart-Lend]` symbol anchors, short function packing on `>16`-symbol outlines (both explicit `--outline` and auto-outline), multi-file `full: true` capped `<= 8,800B` (both MCP & CLI), and MCP auto-outline omitting CLI `"aice read "` flags.
  - Tier A `A03` progresses from `2/9` to `6/9` (`non_expansion`, `raw_flag`, `line_anchors`, `outline_pack`, `multifile_full_cap`, `mcp_auto_outline_hint`).
- **BDD / HEBAR (No Mocking Data):** Fast Dev screening on `RW01..RW05` (`gemini_native`, `gemini_aice_mcp`, `gemini_aice_cli`, `N = 3`) + `triage.py` Keep/Revert evaluation against Lever 1 (`ef355a5`).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Keeps `<= 300L` modularity gate across all `crates/*/src/**` (`renderer.rs` currently 297L — zero line growth), zero subprocess spawns, single-file `--full` & `--raw` remain uncapped.
- **Verified Result:** *In progress.*
