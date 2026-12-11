# Step 06_03: Fix 3 Benchmark Harness Edge Cases Caught by Audit v3 + `aice verify` Attribution
- **Type:** Child (Parent: 06)
- **SSOT Target:** `SPEC.md` (Benchmark Harness v2.1 Honesty & Isolation Telemetry)
- **TDD (No Mocking Data):** Failing tests added to `benchmarks/runner/test_runner_hardening.py`:
  1. Shell file-I/O bypass guard & telemetry: `ARM_GUARD_SCRIPT` denies and logs `is_shell_file_bypass=True` for `cat src/a.rs`, `sed -i ...`, `rg foo src/`, `python3 -c "open('a.py').read()"`, while ALLOWING legitimate build/test commands and piped output filters (`cargo test 2>&1 | tail -n 30`, `go test ./... | grep FAIL`, `git diff`, `aice verify cargo test`). `parse_stream_and_audit` tracks `shell_file_bypasses` and counts them in `isolation_violations`.
  2. Compound shell command attribution: `aice find -d 2 && make` failing in `make` (compiler error) increments `verify_cmds_failed` & `shell_cmd_failed` with `aice_tool_failed == 0` and `aice_read_failed == 0`; whereas `aice search -f bad && make` failing in AICE STILL increments `aice_tool_failed == 1` and `aice_read_failed == 1`.
  3. `aice verify` attribution: `aice verify cargo test` failing due to test assertion counts `aice_cli_by_subcommand["verify"] == 1`, `verify_cmds_total == 1`, `verify_cmds_failed == 1`, `first_try_verify_ok == False`, and `aice_tool_failed == 0`; whereas `aice verify` CLI usage/spawn error counts `aice_tool_failed == 1`.
  4. Delta-only observational linter (`oracle.py`): real git repo with pre-existing `ruff` warning in `HEAD` yields `lint_ok == True, lint_warnings == 0` when an edit introduces 0 new warnings, and yields `lint_ok == False, lint_warnings >= 1` when an edit introduces a NEW warning!
- **BDD / HEBAR (No Mocking Data):** Exercised on every live run in Child `06_06` (including Claude Sonnet 5.5 where shell bypasses previously went unflagged).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Ensures zero silent shell-bypass cheating on AICE arms, zero false AICE error attribution on compound test failures, and zero false baseline-lint penalties on locked fixtures without ever mutating any locked fixture.
- **Verified Result:** ✅ Verified (`test_runner_hardening.py` 16/16 PASS; `run_bench.py --validate` 24/24 OK).
