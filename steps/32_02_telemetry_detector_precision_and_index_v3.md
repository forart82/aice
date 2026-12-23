# Step 32_02: Telemetry Detector Precision (D1–D8), Complete-Log Link (M1), Scoped Benign Count (M4) & Transcript Index Schema v3

- **Type:** Child (Parent: 32)
- **SSOT Target:** `SPEC.md` (Centralized Telemetry Detector Precision, Zero-Hiding Complete Log Engine, Scoped Benign Error Accounting, Persistent Incremental Transcript Index Schema v3)
- **TDD (No Mocking Data):** `crates/aice-telemetry/tests/step32_telemetry_fixes.rs` (`9/9` PASS — Red -> Green -> Refactor, authentic transcripts & ledger files, zero mocks, mandatory adversarial negative gates) + `crates/aice-telemetry/tests/step27_centralized_telemetry.rs` (updated two write-bearing streak fixtures for D4):
  1. **D1 (`pat:duplicate_file_read`, `patterns_transcript_util.rs`, `patterns_transcript_res.rs`, `patterns_transcript.rs`, `patterns_transcript_extract.rs`):**
     - **D1a:** Per-target `target_ranges` / `target_outlines` on `TurnToolCall` and `PendingInvocation` in `build_tool_call` & `push_shell_calls` (segment-level `--lines` parsed via `extract_cli_lines_flag` instead of smearing path `:L` suffixes across sibling targets).
     - **D1b:** `process_tool_result` classifies per-file sections (`// [compacted to :outline` / `// Auto-outlined` unindented banners) and marks matching `seen_reads` entries `is_outline = true` so subsequent targeted slices are not flagged as duplicate reads.
     - **D1c:** `extract_splice_heredoc_targets` extracts `=== <path>[:selector] ===` targets from `aice splice` heredoc bodies BEFORE `strip_heredoc_bodies` so CLI splices invalidate `seen_reads` and update `pending_splice`.
     - **D1d:** `swarm_wait` clears `seen_reads` (peer workers may edit workspace files while sleeping).
     - **Output-clipping hardening:** `clip_output_preserving_signals` preserves head (`2,400 B`), middle AICE `// file:` / outline / `[capped at inline limit` banners (`1,200 B` cap), and tail (`1,500 B`) so `8.8KB+` capped reads never lose trailing `next: <file>:L...` cursors.
     - **Negative gates:** Overlapping same-file re-reads (`L10-L50` -> `L10-L50`), overlapping 2nd CLI target (`SosView.kt:L220-L250` after `L207-L294`), and back-to-back CLI heredoc re-splices without verify ALL STILL DETECT.
  2. **D2 (`pat:uncached_input_spike`, `patterns_transcript_args.rs`, `patterns_transcript.rs`, `patterns_transcript_extract.rs`):**
     - Generalized `is_transient_provider_cache_blip` to allow pure-CLI partial upstream evictions (`0 <= cur.cache < 75% * prev_total`, `cur.cache < prev_cache || prev_cache == 0`) when the next assistant turn within `<= 60s` restores `>= 75%` hit rate, `>= 80%` of `prev_turn_total`, and `>= 75%` of `cur_total`; `[board]` swarm `SYSTEM_MESSAGE` nudges no longer set `is_user_or_system_reset`.
     - **Negative gates:** On AICE MCP turns (`prev_turn_had_aice_mcp`), ONLY full `cache == 0` shard blips are suppressed — partial MCP prefix rewrites (`cur.cache > 0`), sustained 2-turn drops (`0 -> 0`), and `> 60s` delayed recoveries ALL STILL DETECT.
  3. **D3 (`pat:swarm_silent_native_bypass`, `project_rollup.rs`):**
     - Added `BINARY_MEDIA_EXTS` (34 extensions) + `is_binary_or_media_path()` and excluded them in `is_real_source_file_target()` and `is_non_code_or_binary_path()`.
     - **Negative gate:** `20` binary/media + `6` `.kt` reads -> `0` bypass; `8` `.kt`/`.py` in-repo reads + `0` AICE calls -> STILL DETECTS.
  4. **D4 (`pat:consecutive_read_streak`, `patterns_transcript.rs`):**
     - Gated `pat:consecutive_read_streak` problem emission on `session_write_count > 0` while keeping `max_consecutive_read_streak` recorded in `SessionAnomaly`.
     - **Negative gate:** `0`-write read-only audit session with streak `9` -> `0` problem event (anomaly still recorded with `max_consecutive_read_streak == 9`, `extra_read_turns == 0`); write-bearing session with streak `5` -> STILL DETECTS (`extra_turns_est == 4`).
  5. **D5 (`pat:truncation_pagination_chain`, `patterns_transcript_res.rs`, `patterns_transcript_util.rs`):**
     - `process_tool_result` records `last_cap_reads` ONLY on genuine `[capped at inline limit` body truncations, never when `inv.is_outline` or per-target `inv.target_is_outline(i)` is true, and never on intentional `[compacted to :outline` / `Auto-outlined` progressive discovery. Handles `<truncated ` elided multi-target outputs without dropping non-outlined targets.
     - **Negative gate:** Real `[capped at inline limit` (`8.8KB` and short) -> continuation slice STILL DETECTS.
  6. **D6 (`pat:hallucinated_cli_flag`, `patterns_transcript_v2.rs`, `patterns_transcript_rules.rs`):**
     - Required `is_cmd_failure_record(rec) && !exited_ok && !is_src_out` (`!contains("// file:")`) AND (`has_hallucinated_aice_flag` or standalone `aice` cmd with flag token via `aice_cmd_has_flag` or `unknown subcommand`/`unknown command`); added `"unexpected argument"` to `is_unknown_flag_error_text`.
     - **Negative gate:** Exited-0 `aice read` printing Rust test source containing `"unknown option"` / `"unexpected argument"` -> `0` alerts; failing `aice read --bogus-flag` (exit `1`) and `--nope` (exit `2`) -> STILL DETECTS (`2/2`).
  7. **D7 (`pat:cli_command_timeout_bg`, `patterns_transcript_v2.rs`):**
     - Gated `is_bg` on `!exited_ok && !is_src_out && (status.is_empty() || status == "RUNNING")` and gated `is_nonzero_timeout` on `!exited_ok && !is_src_out`.
     - **Negative gate:** Exited-0 `aice read` printing `"Tool is running as a background task"` / `"Command timed out"` -> `0` alerts; genuine `RUNNING` backgrounded `aice read` + exit-`124` timed-out `aice read` -> STILL DETECTS (`2/2`).
  8. **D8 (`err:read:symbol_not_found_or_header_hijac` misclassification, `error_classify.rs`):**
     - Moved `"File read / path not found"` precedence above `"Symbol not found (or header hijack)"` and tightened symbol matching to `"symbol not found"` / `"symbol '"|"\""|"`"|":"` + `"not found"` so filenames like `ast_symbols.rs` / `symbol_rank.rs` never hijack `File not found:` errors.
     - **Negative gate:** `File not found: .../ast_symbols.rs` classifies as `File read / path not found`; genuine `Symbol 'foo' not found` / `Symbol not found:` / `Symbol 'L1350-L2366:outline' not found` / `Symbol 'import foo' not found` ALL STILL classify as `Symbol not found (or header hijack)`.
  9. **M1 (`disabled_project` Complete Log HTTP 404, `logs_index.rs`):**
     - Mapped `ErrorLogMeta` for `"aice is disabled for this project"` error rows to `fp = "pat:disabled_project_turn1_trap"`, `problem_id = problem_id_from_fingerprint(fp)`, `category = "disabled_project_turn1_trap"`, `title = "Turn-1 aice_read/aice_splice rejected on disabled project"` while preserving 100% raw log row parity (`errors`, `silent`, `all`). Verified `get_problem_detail(&snap, pid).is_some()` and live `open` -> `solved` `problemStatus` transition.
  10. **M4 (`counts.benign_errors` scope filtering, `problems_filter_ext.rs`, `problems_query.rs`):**
      - Added `count_scoped_benign_errors` filtering `errors_events` + `error_meta` by `hide_ephemeral`, `project`, `version`, `window_ms`, `since_ms`, `surface`, `operation`, and `agent` so `/api/problems` matches `/api/logs` (`0` for `version=0.9.64` & `window=24h` when no matching non-ephemeral benign rows exist).
  11. **Schema v3 (`transcript_index_codec.rs`):**
      - Bumped `TRANSCRIPT_INDEX_SCHEMA_VER` `2 -> 3` so stale `v:2` entries in `transcript_index.v1.jsonl` are rejected cleanly and re-indexed as `v:3` with fixed detectors.
- **BDD / HEBAR (No Mocking Data):** Real read-only copies of 4 live host forensic transcripts (`b27a4ad0`, `72c7a8df`, `3725c6cb` bound to `/home/forart/dev/headitup`, `c5f953ec`) verified in `step32_real_host_forensic_transcripts_readonly_verification`: `0` false-positive `uncached_input_spike`, `0` false-positive `swarm_silent_native_bypass`, `0` false-positive `duplicate_file_read`, while genuine `chained_aice_cli_spill` (`b27a4ad0`) and genuine `SPEC.md` `truncation_pagination_chain` (`c5f953ec`) remain detected.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / telemetry library & HTTP JSON backend` (Monitor web UI visual proof covered in sibling Child Step `32_03`).
- **Adversarial Honesty / Disproof & Limitations:**
  - **Pre-Step-32 Assertions Outside Our Ownership (`crates/aice-cli/tests/`):** Running `cargo test -p aice-cli --release --test step29_telemetry_fixes --test step30_telemetry_truth --test step31_telemetry_and_logs` observed `19/22` PASS and exactly `3` failures in files outside `fix-telemetry` strict file ownership (`crates/aice-cli/**`), all asserting pre-Step-32 buggy detector behaviors intentionally changed by D4/D5:
    1. `crates/aice-cli/tests/step29_telemetry_fixes.rs:L279` (asserted `[compacted to :outline` must trigger `truncation_pagination_chain`, superseded by D5).
    2. `crates/aice-cli/tests/step30_telemetry_truth.rs:L969` (`mk_tr` 0-write transcript counted `consecutive_read_streak` among 3 open problems, superseded by D4).
    3. `crates/aice-cli/tests/step31_telemetry_and_logs.rs:L350` (`ro_streak_resumed.jsonl` 0-write session expected `consecutive_read_streak`, superseded by D4).
    These 3 legacy test fixtures must be updated during integration/Child Step `32_04` once all worker branches merge.
  - **Real Host Transcript DB Workspace Dependency:** In isolated explicit-dir mode without Antigravity `state.vscdb`, sessions lacking `Active Workspaces:` headers (like `3725c6cb`) fall back to `infer_project_root`, whereas live `aice-monitor` binds them via `db_workspaces` (`/home/forart/dev/headitup`).
  - **Live Host Rollout / Live `127.0.0.1:3131`:** Not modified in this isolated share worktree; full workspace `v0.9.65` release gates and live `transcript_index.v1.jsonl` `v:2 -> v:3` rebuild happen in `32_04`/`32_05`.
- **Verified Result:**
  - `python3 tools/check_line_limits.py`: **PASS (`675 files checked, max 300 lines`)**
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo clippy -p aice-telemetry --all-targets -- -D warnings`: **PASS (`0` warnings)**
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo test -p aice-telemetry --release --no-fail-fast`: **PASS (`74 passed, 0 failed` across 13 test suites, incl. `step32_telemetry_fixes` `9/9`, `step27_centralized_telemetry` `6/6`, `step28_telemetry_hardening` `7/7`)**
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo clippy --manifest-path tools/aice-monitor/Cargo.toml --all-targets -- -D warnings`: **PASS (`0` warnings)**
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo test --manifest-path tools/aice-monitor/Cargo.toml --release --no-fail-fast`: **PASS (`26 passed, 0 failed`: unit `1/1`, `http_server_tests` `11/11`, `step29_monitor_fixes` `5/5`, `step30_monitor_truth` `5/5`, `step31_complete_log` `4/4`)**
