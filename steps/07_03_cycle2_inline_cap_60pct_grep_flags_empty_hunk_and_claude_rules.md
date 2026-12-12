# Step 07_03: Cycle 2 — 60%-Keep Inline Cap, GNU-Grep Search Flags, Empty-Search Hunk Create & Claude Zero-Violation Rules
- **Type:** Child (Parent: 07)
- **SSOT Target:** `SPEC.md` §1 (Zero AICE errors, greedy inline cap byte utilization, Claude & Gemini >= +15% quota efficiency)
- **TDD (No Mocking Data):**
  1. `crates/aice-batch-read/tests/cycle2_read_regressions.rs::step07_c2_inline_cap_60pct_keep_prevents_over_compaction_and_allows_9600b_small_cli_batch`:
     - Real 2-file `HO17`-scale MCP batch (`10.5KB` + `9.5KB`): MUST compact only 1 file and keep `>= 75%` real source of the second file (`>= 6,000B` emitted, `<= 8,800B`) instead of collapsing BOTH to `:outline` (`~1.5KB`).
     - Real 3-file `HO11`-scale MCP batch (`3.2KB` + `4.8KB` + `5.8KB`): MUST keep file 1 100% full AND keep `>= 85%` real source of file 2 via Phase 2 line-trimming (`>= 7,500B` emitted) instead of collapsing file 2 to `:outline`.
     - Real 3-file `RW01`-scale CLI `--full` batch (`~9.2KB` total): MUST fit 100% FULL with ZERO compaction (`<= 9,600B`), while `>= 4`-file CLI batches stay `<= 8,800B`.
  2. `crates/aice-batch-write/tests/lever5_splice_ergonomics.rs::step07_c2_empty_search_hunk_creates_new_file_with_firewall`:
     - `=== tests/new_audit.py ===\n<<<\n===\n<valid python>\n>>>` on nonexistent file creates the file with exit 0 (`HO12` Claude MCP step 25).
     - Hostile falsification #1: broken Python syntax inside empty-search hunk create MUST still fail `SyntaxFirewall` and leave no file on disk.
     - Hostile falsification #2: non-empty search hunk on nonexistent file MUST still fail with `Source file not found`.
  3. `crates/aice-cli/tests/step07_zero_error_and_verify_timeout.rs::search_accepts_attached_grep_context_and_clustered_flags`:
     - `aice search "type QuotaProfile" -A14 tenant.go` (`HO18` Claude CLI step 38), `-B3`, `-C=2`, `-rnE` succeed with exit 0.
     - Hostile falsification: unknown flag `-Z99` MUST still fail with non-zero exit.
- **BDD / HEBAR (No Mocking Data):** Surgical live screening on clean commit across sub-15% Gemini Hydrogen cases (`HO09`, `RW01`, `RW03`, `RW04`, `HO03`, `HO07`) + representative Claude Sonnet 5.5 cases (`HO12`, `HO13`, `HO17`) within `>= 10%` weekly quota guardrail.
- **Visual Proof (No Mocking Data):** N/A — non-visual / CLI / headless.
- **Adversarial Honesty / Disproof & Limitations:** `SyntaxFirewall`, ambiguity rejection, non-empty hunk missing-file rejection, and benchmark isolation hooks remain 100% unweakened. Any small-repo platform floor or weekly quota limit is reported explicitly without clamping or hiding.
- **Verified Result:** ✅ Verified on commit `7e41334` (583/583 `<= 300L`, 0 clippy warnings, full `--release` workspace + `walker_perf`, 215/215 E2E, 17/17 runner hardening, 92/92 lockfile, Tier A 3/3; Cycle 2 Gemini Hydrogen screening `HO03 +19.8%`, `HO07 +33.1%`/`+32.8%`, `RW04 +12.1%` in 4T, `RW01 +11.0%`, `HO09 +8.2%`; Cycle 2 Claude surgical screening `HO17` MCP `263.6k` `+24.6%` vs C1 Native `0` AICE err, `HO12` MCP `-35.9k Q` `0` AICE err, `11` isolation violations across 4 runs).
