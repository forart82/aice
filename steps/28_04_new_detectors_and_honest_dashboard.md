# Step 28_04: 8 New Failure Detectors, Honest Distribution Economics & Paginated Detail (`aice-telemetry` half)
- **Type:** Child (Parent: 28)
- **SSOT Target:** `crates/aice-telemetry` (`patterns.rs`, `patterns_extra.rs`, `patterns_transcript*.rs`, `system_health.rs`, `economics*.rs`, `gain_json.rs`, `problems_query.rs`, `problems_json.rs`, `problems_types.rs`)
- **TDD (No Mocking Data):**
  - All 8 new centralized failure detectors verified on authentic `2026-12-20` transcripts (`7122cb3e`, `6588dcea`, `ad425b21`, `022ab6fe` verbatim fixtures + full real copied files), authentic `gains.jsonl`/`errors.jsonl`/`routing.jsonl`, and isolated config home:
    1. `cli_output_spill` (`pat:cli_output_spill:<op>`)
    2. `hook_denial_storm` (`pat:hook_denial_storm`, both transcript Mini Turn Replay and `routing.jsonl` `hook_blocked` bursts)
    3. `hook_forced_help_turn` (`pat:hook_forced_help_turn` with Mini Turn Replay)
    4. `swarm_no_mcp_cli_fallback` (`pat:swarm_no_mcp_cli_fallback` with Mini Turn Replay)
    5. `sliced_read_framing_bloat` (`pat:sliced_read_framing_bloat`, tracking per-project losing slice count & median framing overhead)
    6. `cli_command_timeout_bg` (`pat:cli_command_timeout_bg` with Mini Turn Replay; non-`aice` `npm`/`vitest`/`cargo` background tasks excluded)
    7. `disabled_project_turn1_trap` (`pat:disabled_project_turn1_trap`, both transcript Turn-1/first-batch Mini Turn Replay and `errors.jsonl`)
    8. `config_and_rule_health` (`SystemHealthWarnings`: `gemini_150_line_conflict`, `disabled_projects`, `conversation_db_status`, `active_hook_warning` exposed in `problems_list_to_json` / `build_central_stats_json` AND as file-mtime-stable Open Problems)
  - Hardened `infer_project_root` in `patterns_transcript.rs`: eliminates bogus `/home/forart/dev` and `/api/teams/overview` fallback projects.
  - Negative controls: clean MCP session + clean `GEMINI.md` + advisory hook + `cargo test` background task trigger `0` problems and `0` health warnings.
  - `HonestDistributionStats` verified on outlier-illusion adversarial dataset (`+50,000` single outlier + `99` `-10` losses -> `medianDeltaCl100k = -10`, `losingCallsCount = 99`, `losingCallsPct = 99.0`, `top50OutlierSharePct = 100.0`) in BOTH `gain_report_to_json` AND `build_central_stats_json`.
  - `HistoryCoverage` (`firstSeenMs`, `lastSeenMs`, `totalErrorRows`, `totalGainRows`, `totalRoutingRows`, `realTranscriptsScanned`, `ephemeralTranscriptsSkipped`, `dbWorkspaceEntriesLoaded`) verified in BOTH `problems_list_to_json` AND `build_central_stats_json`.
  - `get_problem_detail_paged(snapshot, id, filter_opt, offset, limit)` verified across 125 occurrences (pages 0/50/100/200), `project` filter passthrough, `hasMore`/`offset`/`limit` JSON output, and hostile `limit = 999_999` clamping (`<= 500`).
- **BDD / HEBAR (No Mocking Data):**
  - Full real copied `2026-12-20` transcripts (`7122cb3e`, `6588dcea`, `ad425b21`, `022ab6fe`) exercised end-to-end without modifying live data.
- **Visual Proof (No Mocking Data):** N/A — headless Rust telemetry crate; UI cards, banners, and Playwright Visual Proof owned by `monitor-app`.
- **Adversarial Honesty / Disproof & Limitations:**
  - Hostile checks passed: clean negative controls (`0` false positives), outlier-illusion disproof (`99%` losing calls exposed despite `+49,010` net mean), non-`aice` background task exclusion, extreme pagination limit clamping, and isolated-temp test guard preventing host `~/.gemini` rules from leaking into hermetic tests.
  - Remaining limits: host global config health checks (`~/.gemini/GEMINI.md`, `~/.gemini/config/hooks.json`, `~/.claude/settings.json`) are intentionally scoped to non-ephemeral default live telemetry runs (`evaluate_system_health` remains directly callable for any custom home dir); dashboard UI rendering & Playwright proof are deferred to `monitor-app` Stage 2.
- **Verified Result:** `✅ Verified` (`aice-telemetry` half) — `python3 tools/check_line_limits.py` PASS (`654/654 <= 300L`), `cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub` `0` warnings, `cargo test --workspace --release` `977/977` PASS (`step28_telemetry_hardening` `7/7` in `0.08s`, `step27_centralized_telemetry` `6/6`, `anti_bypass_audit` `8/8`).
