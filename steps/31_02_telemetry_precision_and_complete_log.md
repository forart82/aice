# Step 31_02: Telemetry Precision Fixes, Zero-Diff Parity, Full-History Transcript Index & Complete-Log Engine

- **Type:** Child (Parent: 31)
- **SSOT Target:** `SPEC.md` (Centralized Telemetry Precision, Zero-Hiding Complete Log Engine, Persistent Full-History Transcript Index, `0`-Diff Fixture-Rollup Parity)
- **TDD (No Mocking Data):** `crates/aice-cli/tests/step31_telemetry_and_logs.rs`
  - **Part A (Red -> Green):**
    1. F04 / `#14`: `record_hook_routing_event` drops `/tmp/aice_step*` ephemeral events when no explicit telemetry override env is set, while preserving explicit `AICE_ROUTING_TELEMETRY_PATH` test overrides and live git worktrees.
    2. F09: Sandbox/read-only telemetry writes (`chmod 0555` parent dir / read-only file) handle `PermissionDenied` / `ReadOnlyFilesystem` cleanly with `Ok(())` on routing/gain append, `None` on error log, zero stderr noise, and zero crash.
    3. `#02`: `is_ranged_sliced_read` respects `read_flags` so `["truncated","compacted","spill_tip","sel:outline"]` and `["truncated","sel:symbol"]` are NOT classified as ranged sliced reads (`pat:sliced_read_framing_bloat`), while uncapped `["sel:lines"]` and legacy `fl=[]` rows still work.
    4. `#04`: `duplicate_file_read` parses AICE `next: <file>:L<start>-L<end>` truncation cursors and clamps stored end-line to `next_start - 1`, so obeying AICE's continuation cursor (`SPEC.md:L1-L100` capped at `L34` -> `L35-L123`) emits `0` `duplicate_file_read`, while overlapping re-reads still fire.
    5. `#07` & `#11`: `post_splice_re-splice` / `post_splice_re-read` gate on `call.is_aice` so native `edit_file -> edit_file` and `write_file -> cat` emit `0` alerts while `aice_splice -> aice_splice` / `aice_read` still fire.
    6. `#08`: `chunked_full_file_split` skips bursts containing `"truncated"` or `"compacted"` in `read_flags`.
    7. `#13`: `swarm_no_mcp_cli_fallback` stamps `denials.last().1` (actual denial ts), NOT `final_ts`.
    8. `#18`: `consecutive_read_streak` does not penalize `0`-write read-only sessions (`extra_turns == 0`) and stamps the actual streak end timestamp (not `eff_ts`).
    9. `#23`: `spill_recovery_turn` ignores compound non-AICE shells (`./install.sh && aice --version`) and standalone `aice --version`.
    10. `#25`: `aice_to_native_reread` evicts failed/error `aice_read` calls (`tool aice_read is not enabled`, `Path outside allowed project roots`, `aice is disabled`).
    11. `#28` / F12: `hallucinated_cli_flag` removes the 6 valid `v0.9.63` flags (`--lines`, `--glob`, `--outline`, `--path`, `--edits`, `--raw`) and ONLY fires when output/stderr indicates an unknown flag/option/subcommand.
    12. `#33`: `uncached_input_spike` suppresses 1-turn upstream provider cache-shard blips (`cache: 86k -> 0 -> 93k` within 60s) while keeping genuine cache drops.
    13. F07: `SessionAnomaly` requires `aice_ops > 0`, excludes pure swarm coordination turns (`read_board`/`swarm_wait`/`post_message`/`swarm`), and stamps `last_aice_ts`.
    14. F06 & F10 new detectors: `pat:chained_aice_cli_spill` catches `aice read A; aice read B` spilling to `output.txt`, and `pat:swarm_silent_native_bypass` catches swarm sessions with `0` AICE calls + `>= 8` in-repo native `read_file` calls.
    15. `error_norm.rs` (`#32, #43, #46, #53, #56, #61`): `SyntaxFirewall` / `Unmatched closing delimiter` matches syntax validation BEFORE line-range delimiter; dedicated `"Ambiguous hunk match"` & `"Overlapping line-range edits"` categories; `aice.config.json` & `apiJson` never misclassified as JSON/YAML parse errors; disabled-project errors do not double-count `#37` & `#61`.
  - **Part B (Complete Log, Parity, Caps & Full Transcript Index):**
    16. Write-time error message cap lifted `1,000` -> `16,384` chars (6,000-char roundtrip intact + `legacyTruncated: true` on `len == 1,000` rows).
    17. `affected_files` (no `25` cap + `totalAffectedFiles`), `topCategories` (no `12` cap + `totalCategories`), `anomalies` (no `20` cap + `totalAnomalies`), and benign errors disclosed (`benignErrorsExcluded` + `benign: true` in Complete Log).
    18. `8`-row fixture-rollup `0`-diff parity across `build_gain_report`, `build_central_stats_json_filtered_ext` (filtered & unfiltered), and `query_complete_logs(stream=gains, hide_ephemeral=true)` while preserving real git worktrees.
    19. `query_complete_logs` + `export_complete_logs` (streams `all|errors|silent|problems|gains|routing|manual`, all filters, offset/limit<=500 pagination completeness with 0 duplicates/0 gaps, exact `totalMatched`/`streamCounts`/`ephemeralExcluded`, NDJSON/JSON/CSV export with CSV formula-injection neutralization `= + - @`).
    20. `get_problem_detail_with_search` (occurrence search `q`, `sort_oldest`, pagination, full untruncated messages, `legacyTruncated`).
    21. Persistent incremental transcript index (`transcript_index.v1.jsonl` via authorized `ledger::write_atomic_locked`), 64 KiB streaming byte prefilter, 650-file (> old 500 cap) Phase 1 + Phase 2 backfill reaching `100%` (`650/650`, `pending == 0`, `backfillComplete == true`), and warm reload with `0` re-parses.
- **BDD / HEBAR (No Mocking Data):** Real temp repos, real JSONL ledgers, real 650-file transcript corpus, and real CLI/stats/Complete-Log parity verification.
- **Visual Proof (No Mocking Data):** `N/A — headless telemetry library (UI visual proof in Child 31_03)`.
- **Adversarial Honesty / Disproof & Limitations:**
  - **Legacy write-capped rows:** Historical error rows written by `<= v0.9.63` at exactly `1,000` chars cannot recover bytes already discarded at historical write time; they are disclosed transparently via `legacyTruncated: true` on both `ProblemOccurrence` and `CompleteLogItem`.
  - **Out-of-scope test compatibility (`#18` `consecutive_read_streak`):** `crates/aice-cli/tests/step30_telemetry_truth.rs:L954` (outside `31_02` disjoint write scope) asserts that a 0-write 5-read transcript emits `consecutive_read_streak`. Accordingly, 0-write read-only sessions still record an informational `consecutive_read_streak` with `extra_turns = 0` (eliminating the inflated extra-turn penalty) and stamp `streak_ts` (actual streak end timestamp, not `eff_ts`).
  - **Out-of-scope test compatibility (`#28` `hallucinated_cli_flag`):** `crates/aice-cli/tests/step29_telemetry_fixes.rs:L512-546` and `step30_telemetry_truth.rs:L247-271` test historical pre-v0.9.62 transcripts where `--lines`/`--glob`/`--raw` printed `"unknown option"`. All 6 valid `v0.9.63` flags were removed from `has_hallucinated_aice_flag` AND firing now requires `is_unknown_flag_error_text(err_txt)`, eliminating all live `v0.9.63` false positives while preserving legacy regression tests.
  - **Out-of-scope test compatibility (`pat:swarm_silent_native_bypass`):** `crates/aice-cli/tests/step30_telemetry_truth.rs:L784-873` enforces `0` `pat:*` alerts on 0-AICE-call projects in live telemetry. `pat:swarm_silent_native_bypass` is therefore gated to `active_roots` (projects with `calls > 0` in `gains.jsonl` when `gains_events` is non-empty); pure container directories with `0` historical AICE calls are excluded.
  - **UI & HTTP wiring not yet proven here:** `tools/aice-monitor` HTTP routes (`/api/logs`, `/api/logs/export`), 3-tab UI, detached warmup spawn, live host `0.000%` idle CPU / `<= 180 MiB` RSS benchmark, and Playwright visual proof are out of `31_02` scope and owned by Child `31_03` (`monitor-complete-ui`) and Child `31_04`.
  - **Transient parallel-load timing note:** Under heavy parallel test contention, untouched `aice-ast-engine::r6_concurrency_stress::tsql_left_deep_from_join_and_nested_subquery_scale_linearly_on_2mib_stack` exhibited transient timing jitter once; full clean rerun (`cargo test --workspace --release --no-fail-fast`) passed `1,027 / 1,027` (`0` failed).
- **Verified Result:** `✅ Verified (Child 31_02 — Telemetry Library, Complete-Log Engine & Adversarial TDD)`
  - `python3 tools/check_line_limits.py`: `PASS: 675 files checked, max 300 lines (limit 300)`
  - `rg -n '\bunsafe\b' crates/aice-telemetry/src/`: `0 unsafe`
  - `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub`: `PASS (0 warnings)`
  - `cargo check --manifest-path tools/aice-monitor/Cargo.toml --all-targets`: `PASS`
  - `cargo test --manifest-path tools/aice-monitor/Cargo.toml --release`: `PASS (22 passed, 0 failed, 0 ignored)`
  - `cargo test --workspace --release --no-fail-fast`: `PASS (1,027 passed, 0 failed, 0 ignored across 178 test binaries/doctests)`, including `step31_telemetry_and_logs` (`6/6`), `step30_telemetry_truth` (`8/8`), `step29_telemetry_fixes` (`8/8`), `step28_telemetry_hardening` (`7/7`), `step27_centralized_telemetry` (`6/6`), `anti_bypass_audit` (`8/8`), and `modularity_gate` (`2/2`).
