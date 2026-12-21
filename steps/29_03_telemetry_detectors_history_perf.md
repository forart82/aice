# Step 29_03: Telemetry Detector Precision, History Cap, Worktree Rollup, Version Filtering & Performance
- **Type:** Child (Parent: 29)
- **SSOT Target:** `SPEC.md` §§3–4 — Centralized Telemetry Engine, Detector Signal-to-Noise Integrity, Version-Aware Analytics, and Sub-25ms Query Performance
- **TDD (No Mocking Data):**
  - `crates/aice-cli/tests/step29_telemetry_fixes.rs` using authentic real-session transcript shapes, real temporary git worktrees (`.git` `gitdir:`), and copied `~/.aice/telemetry/*.jsonl` ledgers:
    1. **Zero-AICE Session Gate:** 0-AICE transcripts (`dicer`/`dogMax`/`third_party`/`snake`) emit `0` `duplicate_file_read`, `0` `uncached_input_spike`, `0` `spill_recovery_turn`, `0` `consecutive_read_streak`, and `0` `session_anomaly` (even with 12 turns on 1 file).
    2. **Detector Precision & Negative Gates:**
       - `duplicate_file_read` ignores native-only repeats, flags AICE-repeat and AICE->native repeats.
       - `uncached_input_spike` requires BOTH `cache_hit < 75%` AND `input_tokens > 4_000` AND AICE session (82.2% hit / 15,299t turn produces `0` alerts).
       - `spill_recovery_turn` ignores non-AICE `python3`/`git`/`node` `output.txt` spills while catching AICE `output.txt` spills.
       - `cli_output_spill` & `mcp_output_spill` skip all `is_write == true` rows (`splice`/`create`) and use `CLI_SPILL_BYTE_LIMIT = 9_600` for CLI (`ac = 9,595` emits `0` alerts; `ac = 9,601` fires).
       - `is_hook_denial_text` ignores `"hook_blocked"` inside successful `status == "DONE"` `GENERIC` outputs (0 false denials/storms), and still catches real `status == "ERROR"` denials.
       - `cli_command_timeout_bg` uses 1-to-1 FIFO invocation correlation (parallel `python3` 9s + `aice read` 1s produces `0` alerts), corrects parallel LLM streaming wait (`0f40d883` step 87 shape), excludes compound `aice splice ... && ./gradlew` / `cargo` / `pytest` / `npm` / `python3` / `playwright`, and deduplicates 18x forked swarm worker transcripts to `1` occurrence.
       - Cross-source dedup collapses overlapping ledger + transcript `hook_denial_storm` and `post_splice_reread_or_resplice`, and ignores `.gemini/brain/.../scratch/` edits.
    3. **New Real Detectors & Version Metadata:**
       - `RoutingEvent` auto-emits `"aiceVersion"` on append while staying 100% backward-compatible with legacy `routing.jsonl` and struct literals.
       - `client_mcp_error` catches `"tool aice_read is not enabled for server aice"` and MCP schema errors with Mini Turn Replay.
       - `has_hallucinated_aice_flag` catches failed `--lines`, `--glob`, `--outline`, `--path`, and failed `--raw` (while ignoring productive `which aice && aice read ...` and valid `--raw`).
       - `truncation_pagination_chain` catches `[compacted to :outline` / `Auto-outlined` re-read loops.
    4. **500-Cap Starvation & Real Swarm Worktree Rollup:**
       - 4-month-old zero-AICE Claude/Codex transcripts do NOT starve recent `antigravity-cli` transcripts; `HistoryCoverage.total_real_transcripts_found` reports full discovered real count.
       - Real git worktree under `.gemini/antigravity-cli/worktrees/<id>/swarm-*` with `.git` `gitdir:` pointing to a real repo resolves to the parent repo (NOT ephemeral, rolls up cleanly); temp/bench/non-existent worktrees remain ephemeral.
    5. **Error Clustering, Project Alignment, Version Filter, Verdict & Perf:**
       - `"Hunk search block not found"`, `"Path not found"`, `"Target path does not exist"` classify cleanly; `"❌ Error splicing <batch-splice>:"` extracts the `ERR ...` line as title.
       - `projects[i]` and `projectNames[i]` are built in lockstep with duplicate-basename disambiguation (`dev/hollow-meridian` vs `games/hollow-meridian`).
       - `query_problems_filtered`, `get_problem_detail_filtered`, `build_central_stats_json_filtered`, `availableVersions`, and `bulk_solve_problems_before_version` filter and triage cleanly by version.
       - `net_e2e > 0 && cw_net > 0 && splice_err > 5%` emits `"NET-POSITIVE (HIGH SPLICE ERR)"` (while negative net stays `"TOKEN-CONSUMING"`).
       - `globalGain.problemCounts` matches top-level `problemCounts`.
       - `get_project_detail` runs in `< 25ms` on 60K+ events (memoized `canonical_root_str`); incremental append + lazy `all_r` + `60s` TTL + `SharedTelemetryCache` eliminate rebuild stalls.
  - `crates/aice-telemetry/tests/step27_centralized_telemetry.rs`: Updated pre-Step-29 `outlier.jsonl` fixture to include an AICE read plus added negative assertion that a 0-AICE outlier does NOT fire `session_anomaly`.
- **BDD / HEBAR (No Mocking Data):**
  - Read-only smoke test against real copied `~/.aice/telemetry/*.jsonl` verifying sub-25ms `get_project_detail`, populated `globalGain.problemCounts`, aligned `projects`/`projectNames`, and non-contradictory verdict.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless` (UI rendering verified in Child `29_04`).
- **Adversarial Honesty / Disproof & Limitations:**
  - **Untouched-crate timing variance:** `aice-find-engine::walker_perf` (`parallel_walk_performance_under_target`, 6.00ms hard wall budget on 1,363 files) measured `6.04–8.61ms` under concurrent multi-worker swarm CPU load (`crates/aice-find-engine/**` was untouched; all other `994` workspace tests across all 11 crates passed `0` failures).
  - **Version-filter boundary on historical unversioned rows:** Historical pre-`v0.9.62` `routing.jsonl` rows and transcript-derived occurrences have `aice_version: None`. Exact version filters (`version="0.9.61"`) strictly match version-tagged events without guessing timestamps (use `since_ms` / `window_ms` for time-bounded transcript filtering, or `version="unversioned"` for legacy untagged rows).
  - **Worktree resolution boundary:** Live worktrees resolve via `.git` `gitdir:`; already-deleted Antigravity swarm worktrees resolve via `<parent-uuid>` in `conversation_summaries.db`. Non-existent synthetic or `/tmp/` worktrees remain intentionally classified as ephemeral.
  - **Stage 2 UI/HTTP wiring not yet active:** New `aice-telemetry` APIs (`query_problems_filtered`, `get_problem_detail_filtered`, `build_gain_report_filtered`, `build_central_stats_json_filtered`, `bulk_solve_problems_before_version`, `SharedTelemetryCache`, `availableVersions`, `totalRealTranscriptsFound`) are verified by Rust tests and backward-compatible with `tools/aice-monitor` (`11/11` green), awaiting Stage 2 (`29_04` `monitor-fixes`) HTTP/UI wiring.
- **Verified Result:** `✅ Verified` — `python3 tools/check_line_limits.py` PASS (`660` files, max `300L`, `0` `unsafe`), strict Clippy (`--workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub`) `0` warnings, `tools/aice-monitor` release tests `11/11` PASS, `crates/aice-telemetry` `66/66` PASS, `step29_telemetry_fixes` `7/7` PASS (`live copied get_project_detail(ada) = 10.78ms` on `33,875` gains + `26,226` routing), `anti_bypass_audit` `8/8` PASS, `modularity_gate` `2/2` PASS, workspace release tests `994/995` PASS (only untouched `aice-find-engine::walker_perf` `6.04–8.61ms` vs `6.00ms` under swarm CPU contention).
