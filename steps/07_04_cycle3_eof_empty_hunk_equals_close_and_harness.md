# Step 07_04: Cycle 3 — `:eof` Empty-Search Hunk Append, `===`-Closed Hunk Recovery & Truncated-Heredoc Attribution Fix
- **Type:** Child (Parent: 07)
- **SSOT Target:** `SPEC.md` §1 (Zero genuine AICE errors across all passing runs; 100% honest attribution)
- **TDD (No Mocking Data):**
  1. `crates/aice-batch-write/tests/lever5_splice_ergonomics.rs::step07_c3_eof_empty_search_hunk_and_equals_closed_hunk_with_firewall`:
     - `=== src/test.go:eof ===\n<<<\n===\nfunc TestX() {}\n>>>` appends cleanly to existing file (`HO07`/`HO09` Cycle 2 repro) while broken syntax STILL fails `SyntaxFirewall`.
     - `<<<\nold\n>>>\n===\nnew\n===` (standalone `===` closing a hunk at EOF or before next `<<<`, `RW04` Cycle 2 repro) recovers cleanly while truly unclosed EOF hunk (no `>>>` and no `===`) STILL fails the truncation guard and broken syntax STILL fails `SyntaxFirewall`.
     - Hostile falsification: empty-search hunk WITHOUT `:eof` on an existing file MUST still fail `Malformed hunk: empty search block`.
  2. `benchmarks/runner/test_runner_hardening.py::test_step07_c3_truncated_heredoc_splice_then_lint_failure_is_not_splice_error`:
     - Exact `HO12` Claude CLI step 22 repro: `CommandLine` truncated at 513 bytes inside heredoc, output starts with `OK tests/test_rollback.py (-18t)` followed by `Ran 16 tests ... OK` and `ruff` `E501` exit 1 -> `aice_splice_failed == 0`, `aice_tool_failed == 0`, `verify_cmds_failed == 1`.
- **BDD / HEBAR (No Mocking Data):** Verified in final `v0.9.55` clean-commit proof sweep including blind sealed `HO19–HO20`.
- **Visual Proof (No Mocking Data):** N/A — non-visual / CLI / headless.
- **Adversarial Honesty / Disproof & Limitations:** `SyntaxFirewall`, ambiguity rejection, unclosed EOF truncation guard, and non-`:eof` empty-search hunk rejection remain 100% enabled.
- **Verified Result:** ✅ Verified on commit `892856c` (`583/583 <= 300L`, `14/14` `lever5_splice_ergonomics`, `0` clippy warnings, `18/18` `test_runner_hardening.py`).
