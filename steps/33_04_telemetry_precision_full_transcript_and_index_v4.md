# Step 33_04: Telemetry Precision, O(1)-RAM Full-Transcript Hydration & Index Schema v4

- **Type:** Child (Parent: 33)
- **SSOT Target:** `SPEC.md` (Centralized Telemetry Detector Precision, Full-Transcript Hydration, Nested Swarm Worktree Resolution, Codex v2 Parity & Persistent Transcript Index Schema v4)
- **TDD (No Mocking Data):** Red -> Green -> Refactor in `crates/aice-telemetry/tests/step33_telemetry_fixes.rs` (`0/9` RED on unmodified HEAD `58f3999` -> `9/9` GREEN post-fix; full crate `84/84` PASS, zero mocks, authentic transcripts & ledger files, mandatory adversarial negative gates):
  1. **Fix #1 — `duplicate_file_read` 3-Bug Fix + O(1)-RAM Full-Transcript Hydration (`patterns_transcript_hydrate.rs`, `patterns_transcript.rs`, `patterns_transcript_res.rs`, `patterns_transcript_util.rs`, `analyze_transcript.rs`):**
     - **O(1)-RAM Lazy Hydration (`LazyFullLineHydrator`):** Streams compact `transcript.jsonl` line-by-line and, only when a record carries non-empty `"truncated_fields"` on `GENERIC` (`"content"`) or `PLANNER_RESPONSE` (`"tool_calls"`) and sibling `transcript_full.jsonl` exists, advances a forward-only 64 KiB `BufReader` via zero-copy `skip_one_line` to hydrate that exact line index (verifying `step_index` parity and shrinking buffers `> 256 KiB`). Integrated in both `stream_transcript_records` (`patterns_transcript_hydrate.rs`) and `analyze_transcript.rs`.
     - **Range-Matched Invocation Clamping (`clamp_seen_reads_for_cursors`):** Matches `SeenReadEntry` by `(inv_turn, inv_idx)` + `range_contains_cursor` instead of `list.last_mut()`, preventing parallel same-file sibling calls (`8ed437cd`) from clamping the wrong slice. Also drops later/undelivered slices from the same capped invocation (including non-monotonic 2nd slices like `["orchestrator.rs:L2838-L3385", "orchestrator.rs:L2220-L2441"]` in `137fce8f` steps 23/83) while preserving earlier delivered slices and parallel sibling calls.
     - **Per-Turn `last_cap_reads` Accumulation & Session Cursor Resumption:** Accumulates all capped reads within a turn instead of overwriting `*last_cap_reads = capped`, retains capped cursors across the session (bounded at 128, cleared on `swarm_wait` and invalidated on file writes) so delayed cursor resumption (`> 2` turns later) avoids false `duplicate_file_read` without emitting `truncation_pagination_chain` past the 2-turn window, and treats non-contained tiny adjacent context seams (`<= 10` lines and `< 50%` of both slices) as adjacent stitching in `ranges_disjoint`.
     - **Negative gates:** Re-reading already-delivered `L50-L180` inside `L1-L240`, re-reading earlier delivered slice 0 (`L140-L230` inside `L131-L242`) of a capped multi-slice call, and `8ed437cd` Turn 18 `play.rs:L1350-L1419` (64-line `91%` re-read) ALL STILL DETECT `duplicate_file_read`.
  2. **Fix #2 — `cli_command_timeout_bg` Heredoc False Positives (`analyze_transcript_shell.rs`, `patterns_transcript_util.rs`, `patterns_transcript_v2.rs`):**
     - Made `strip_heredoc_bodies` idempotent (stripping the `<< 'EOF'` operator span from opener lines so nested/repeat passes never swallow trailing commands).
     - Computed `is_standalone_aice = is_standalone_aice_cli_cmd(&stripped)` on the **untruncated hydrated** command BEFORE the `2_048`-char clip on `PendingInvocation.raw_cmd`, and switched `patterns_transcript_v2.rs` (`inv_standalone`, `bg_is_aice`) to read `inv.is_standalone_aice`.
     - **Negative gate:** Standalone timed-out (`exit_code: 124`) and `RUNNING` backgrounded `aice read` commands STILL DETECT.
  3. **Fix #3 — `post_splice_re-splice` & `post_splice_re-read` Precision (`patterns.rs`, `patterns_transcript.rs`, `patterns_transcript_res.rs`, `patterns_transcript_args.rs`, `patterns_transcript_hydrate.rs`, `problems_dedup.rs`, `problems.rs`, `problems_transcripts.rs`, `problems_cache.rs`, `transcript_index.rs`, `transcript_index_codec.rs`):**
     - Clears `pending_splice` (and records `cleared_splices` persisted under `"cs"` in schema v4) whenever a splice fails (`exit_code != 0`, `is_error_record`, `is_cmd_failure_record`, `❌ Error splicing`, or `ERR ` banner) OR an intervening verify/test command runs.
     - Expanded `is_test_command_impl` to recognize `node`, `tsc`, `cargo check`/`clippy`/`build`/`nextest`, `jest`, `bun`/`pnpm`/`yarn` (`test`/`t`/`check`/`lint`/`typecheck`/`build`/`run test*`), `gradlew`/`gradlew.bat`, `playwright`, `mypy`, `ruff`, `eslint`, `npx`/`bunx`, `python -m pytest|unittest|mypy|ruff`, `go test|vet|build`, `aice verify`.
     - Skipped `gains`-side `post_splice_re-read` on targeted ranged slices (`is_ranged_sliced_read(next)`) and reconciled `gains`-side post-splice events against transcript `cleared_splices` + `errors.jsonl` write errors using a tight per-event `[ts - (dt+1)s - 2s, ts + 2s]` window (`post_splice_clear_window`) so earlier tests never suppress a later back-to-back unverified re-splice.
     - **Negative gate:** Genuine back-to-back unverified re-splice (`491da42f` T20->T21, 6s apart, prior splice succeeded, no verify) STILL DETECTS in both synthetic and real host replays.
  4. **Fix #4 — `uncached_input_spike` Precision (`patterns_transcript_extract.rs`, `patterns_transcript.rs`, `patterns_transcript_hydrate.rs`):**
     - Mapped Antigravity `"CHECKPOINT"` and `"CONTEXT_COMPACTION"` records to `is_user_or_system_reset = true` (`577f6b0f` T115 `505k -> 24k`).
     - Added `has_multimodal_media` detection (`media` array, `"showing binary file of type"`, Claude `image`/`document` tool_result blocks, and prior-turn native `read_file` on `is_binary_or_media_path`) to exclude multimodal media turns (`901d6202` T217 `.mp4`/`.png`).
     - **Negative gate:** Pure AICE MCP partial prefix-rewrite cache drop STILL DETECTS.
  5. **Fix #5 — Cursor-Aware `truncation_pagination_chain` (`patterns_transcript.rs`, `patterns_transcript_res.rs`, `patterns_transcript_hydrate.rs`):**
     - Stored `next_start: Option<usize>` on `CapReadEntry` (`last_cap_reads`) and gated `truncation_pagination_chain` on `range_continues_cursor(tgt_range, next_start)` (`s <= ns + 10 && e >= ns && ns - s <= 25`), eliminating unrelated-range FPs (`137fce8f` T33 `mcp.rs:L250-L320` after `L620-L728` capped at `L709`).
     - **Negative gate:** True continuation (`L705-L728` after cap at `L709`) STILL DETECTS.
  6. **Fix #6 — `post_read_outline` Full-Read-Only (`patterns_transcript.rs`):**
     - Restricted `post_read_outline` to fire ONLY after an unranged full-file read (`r.is_none() && !o`, matching across `seen_reads` via `targets_match`), eliminating narrow-slice -> `:outline` FPs (`01e663ea` T12 `L215-L270` -> T22 `:outline`).
     - **Negative gate:** Unranged full read -> `:outline` STILL DETECTS.
  7. **Fix #7 — `sliced_read_framing_bloat` Multi-File Scaling (`patterns_extra.rs`):**
     - Scaled minimum framing overhead threshold by `file_count = ev.multi_files.len().max(1)`: `25 * file_count + 25` (`n=1 -> 50`, `n=3 -> 100`, `n=4 -> 125`), eliminating multi-file 1-line anchor FPs (`+83t`/`+87t`) while keeping single-file `+55t` and 3-file `+110t` strictly detected.
  8. **Fix #8 — Looped `strip_selector_suffix` & `path_has_outline_suffix` (`patterns_transcript_args.rs`):**
     - Looped suffix stripping for chained selectors (`:L1343-L4279:outline`, `:outline:L1343-L4279`) so path normalization and `:outline` detection are exact in either order.
  9. **Fix #9 — Multi-Hop Nested Swarm Worktree Resolution + Codex v2 Extractor Parity (`worktree_resolve.rs`, `patterns_transcript_codex.rs`, `analyze_transcript_codex.rs`, `patterns_transcript_extract.rs`):**
     - Followed up to 6 parent-UUID hops in `resolve_swarm_worktree_from_db` with a `BTreeSet` visited cycle guard so nested helper-of-helper worktrees resolve to their canonical project root and cyclic parent graphs terminate safely.
     - Extracted `patterns_transcript_codex.rs` (`extract_codex_lite`) supporting `custom_tool_call`, `exec`, `apply_patch`, `custom_tool_call_output`, and structured `exit_code` / `extract_codex_output_error` matching `analyze_transcript_codex.rs`.
  10. **Fix #10 — `CLI_SPILL_BYTE_LIMIT` `8_800` + Skip Absolute `aice` Bin Token + Index Schema v4 (`patterns.rs`, `patterns_extra.rs`, `analyze_transcript_shell.rs`, `transcript_index_codec.rs`, `tests/step32_telemetry_fixes.rs`):**
      - Updated `CLI_SPILL_BYTE_LIMIT` `9_600 -> 8_800` (`8.8KB` / `8,800 B` in `patterns_extra.rs`).
      - Skipped `is_aice_bin_token(&clean)` in `extract_paths_from_shell_cmd` so `/home/forart/.local/bin/aice` is never recorded as a file target.
      - Bumped `TRANSCRIPT_INDEX_SCHEMA_VER` `3 -> 4` so stale `v:3` rows are cleanly rejected and re-indexed as `v:4` with `"cs"` cleared-splice metadata.
- **BDD / HEBAR (No Mocking Data):**
  - Read-only replay of **10 real host forensic transcripts** (`step33_real_host_forensic_transcripts_readonly_verification`, `7.99 MB` compact + `14.24 MB` `transcript_full.jsonl` = `22.23 MB` total):
    - `137fce8f`: `duplicate_file_read = 0` (down from `35`), `mcp.rs` T33 `truncation_pagination_chain = 0`.
    - `8ed437cd`: `duplicate_file_read = 1` (down from `36` — all `35` parallel/cap FPs eliminated; only genuine Turn 18 `play.rs:L1350-L1419` 64-line `91%` re-read remains).
    - `901d6202`: `uncached_input_spike = 0`, `storyboard.json` `duplicate_file_read = 0`.
    - `577f6b0f`: `uncached_input_spike = 0`.
    - `248008cb`: `cli_command_timeout_bg = 0`, `uncached_input_spike = 0`.
    - `856d05b5`: `cli_command_timeout_bg = 0`, `post_splice_reread_or_resplice = 0`.
    - `d89ad949`: `post_splice_reread_or_resplice = 0`.
    - `01e663ea`: `post_read_outline = 0`.
    - `fbd85744`: `post_splice_reread_or_resplice = 0`.
    - `491da42f` (**negative gate**): `post_splice_re-splice = 2` (T20 & T21 strictly detected).
  - **Hydration Latency & Peak RSS Benchmark (OS `/usr/bin/time -v`, release binary):**
    - Baseline synthetic test (`step33_fix7_...`): elapsed `0.01s`, Peak RSS `37,776 kB` (`36.9 MiB`).
    - All 10 real host forensic transcripts (`7.99 MB` compact + `14.24 MB` `transcript_full.jsonl` hydrated): elapsed **`0.10s`** (`~10 ms`/transcript), Peak RSS **`40,388 kB`** (`39.4 MiB`, **only `+2,612 kB` / `+2.55 MiB` delta RSS** over baseline).
    - Full live host snapshot (`step27_centralized_telemetry::real_live_telemetry_snapshot_smoke_readonly`): elapsed **`0.43s`**, Peak RSS **`189,108 kB`** (`184.7 MiB`).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless telemetry library`.
- **Adversarial Honesty / Disproof & Limitations:**
  1. **What failed or remained detected under hostile checks:**
     - `8ed437cd` Turn 18 (`play.rs:L1350-L1419`) intentionally remains `1` detected `duplicate_file_read` because Turn 9 (`step 66`) already delivered `L1210-L1413` (`64/70` lines = `91.4%` overlap, exceeding both the `<= 10`-line seam and `<= 25`-line cursor-resume bounds).
     - `901d6202` retains `4` earlier pre-v0.9.65 morning `duplicate_file_read` occurrences on Kotlin files (hours before `storyboard.json` T216/T226); those were not suppressed.
     - During TDD, double-invoking `strip_heredoc_bodies` initially caused `step33_fix2` to swallow trailing `&& npx vitest` after stripping the closing `EOF` on pass 1; resolved by stripping the `<< 'EOF'` token from opener lines to guarantee idempotency.
     - On `137fce8f`, non-monotonic multi-slice calls (`[L2838-L3385, L2220-L2441]` where slice 0 capped at `L3070`) initially left slice 1 (`2220 < 3070`) in `seen_reads`; resolved by dropping all later slices (`cur > idx`) of the same `(matched_turn, matched_inv)` in `clamp_seen_reads_for_cursors`.
     - In `problems_dedup.rs`, a flat 30s lookback could allow an earlier test run to suppress a subsequent back-to-back unverified re-splice; tightened via `post_splice_clear_window` to `[ts - (dt+1)s - 2s, ts + 2s]`.
  2. **Remaining sim-vs-real gaps:**
     - If a compact `transcript.jsonl` has no sibling `transcript_full.jsonl` on disk, middle-truncated cursors or >2KB heredocs without a preserved closing delimiter cannot be reconstructed.
     - Single `transcript_full.jsonl` lines exceeding `MAX_TRANSCRIPT_LINE_BYTES` (`2 MiB`, e.g. raw embedded base64 payloads) are safely truncated by `read_bounded_line` to preserve O(1)-RAM bounds.
     - Multi-hop worktree resolution caps at `6` parent-UUID hops (sufficient for nested swarms; deeper synthetic chains stop at hop 6 without looping).
     - `aice-monitor` HTTP/UI re-index backfill with live browser verification is outside Child `33_04` crate scope (covered by workspace integration & verifier).
  3. **What is NOT proven in this Child Step:**
     - Live `aice-monitor` UI rendering against rebuilt `v:4` index (covered by sibling/mother verification).
     - Cross-crate `aice-cli` / `aice-pipeline` tests (untouched outside `crates/aice-telemetry/**` strict scope).
- **Verified Result:**
  - `python3 tools/check_line_limits.py` -> `PASS: 677 files checked, max 300 lines (limit 300)`.
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo clippy -p aice-telemetry --all-targets --offline -- -D warnings -W dead_code -W unreachable_pub` -> `0` warnings, exit `0`.
  - `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo test -p aice-telemetry --release --offline` -> **`84/84` PASS** (`0` failed across all 14 integration test suites including `step33_telemetry_fixes` `9/9`, `step32_telemetry_fixes` `9/9`, `step27_centralized_telemetry` `6/6`, `step28_telemetry_hardening` `7/7`, `ledger_and_reports` `13/13`, `m2_telemetry_and_analyze` `9/9`, `step22_analyze_subshell` `11/11`, `anti_bypass_telemetry` `7/7`, `turn_first_economics` `5/5`, `step23_shell_lex_edges` `3/3`, `claude_transcript_analyze` `2/2`, `bpe_parity` `1/1`, `step20_hook_routing_telemetry` `1/1`, `step23_qs_parity` `1/1`).
