# Step 21: AICE Polyglot Stress Arena
- **Type:** Mother
- **SSOT Target:** `SPEC.md` §§1–4 (Automated repeatable Polyglot Stress Arena under `benchmarks/stress_arena/` generating, evolving, and black-box-verifying compact-but-dense programs across standalone languages and multi-language bundles under one unique `conversation_id` per program inside removable `<arena_root>` outside `/home/forart/dev/aice`, mining real AICE bottlenecks, latency, parity, and bug reproducers without touching `crates/*`, `benchmarks/cases/*`, `benchmarks/HOLDOUT_LOCK.sha256`, or existing `benchmarks/runner/*` contracts)
- **Baseline:** Clean `main` at `7b2d1f7` (Steps `01–20` complete and recorded in `SPEC.md`; `.vue`/`.svelte`/`.astro` zero-dep SFC `SyntaxFirewall` shipped in `crates/aice-ast-engine/src/firewall_sfc.rs`; pure-Rust `aice agents hook` wired in `benchmarks/runner/arms.py:749`; `124/124` `HOLDOUT_LOCK.sha256` OK).
- **Locked Decisions (Verbatim):**
  1. **Starting Wave & Toolchains:** Start with **Wave 1** (`14` targets runnable on installed host tools); preflight-detect and skip unavailable Wave 2 targets (`php_symfony_twig`, `php_symfony_vue`, `java_spring_web`, `ruby`, `dart`) with explicit skip reasons instead of installing new system packages.
  2. **AICE Surface Arm:** Default smoke/Wave-1 runs to **`gemini_aice_cli`** first (halving quota spend), while supporting `--arm gemini_aice_cli|gemini_aice_mcp|gemini_aice_both` under `McpStateGuard`.
  3. **Model:** Default to `PINNED_MODEL` (`gemini-4-hydrogen-medium`), overridable via `--model`.
  4. **Rust Telemetry:** Keep `crates/*` **100% untouched**; measure per-tool wall-clock latency externally from `stream.jsonl` via line-streaming `subprocess.Popen`.
  5. **Removable Arena Root:** Default to `/home/forart/dev/aice-stress-arena` (protected by sentinel `.aice_stress_arena_root` required by `--clean --yes`).
- **Non-Negotiable Architecture Invariants:**
  - Strictly zero modifications to `crates/*`, `benchmarks/cases/*`, `benchmarks/HOLDOUT_LOCK.sha256` (`124/124`), or existing `benchmarks/runner/*` contracts.
  - Strictly zero generated arena files inside `/home/forart/dev/aice` (protects `walker_perf` and avoids inheriting repo-root `aice.config.json` `"enabled": false`).
  - Post-Step-20 accuracy: `.vue`, `.svelte`, `.astro` are SFC `SyntaxFirewall` + outline probes (not `PlainText`); `.scss` and `.blade.php` remain true `PlainText` gap probes.
  - Verbatim reuse of `provision_arm_workspace`, `McpStateGuard`, `parse_stream_and_audit`, `verify_post_hoc_parity`, `_analyze_stream`, and `PINNED_MODEL` from `benchmarks/runner/*`.
  - Every generated program runs in **one unique `conversation_id`** across Phase 1 (build + repair) -> `phase1-verified` git commit -> Phase 2 (cross-file refactor & evolution + repair); hard-fail immediately on empty, duplicate, or mid-session drifting `conversation_id`.
  - Parallel `--workers` MUST share the same surface arm under a single run-level `McpStateGuard`.
- **Children:**
  - `21_01_matrix_preflight_and_rosetta_specs`: 19-target matrix (`14` Wave 1 + `5` Wave 2), toolchain preflight detector, `.aice_stress_arena_root` sentinel + safe `--clean --yes` guard, and 3 dense Rosetta specs (`ledger`, `polyglot_rules`, `issue_portal`).
  - `21_02_build_adapters_and_blackbox_oracles`: Non-mocked build/start adapters (`120s` build timeout, `arena_manifest.json` + fallbacks) and 3 independent external black-box oracles (`20+` checks/phase returning structured `OracleVerdict`).
  - `21_03_unique_session_multiturn_driver`: Fresh `git init` + `provision_arm_workspace` + `McpStateGuard` + unique-session multi-turn `agy` runner (`--conversation` resume + `--input-format stream-json` fallback), `phase1-verified` git checkpoint, and line-streaming per-tool latency capture.
  - `21_04_bottleneck_and_bug_analyzer`: Post-session & cross-arena bottleneck/error miner combining `aice doctor/gain/analyze --json`, `verify_post_hoc_parity`, `_analyze_stream`, `errors.jsonl`/`routing.jsonl` taxonomy, AICE-caused repair-turn attribution, and `p50`/`p95`/`max` latency -> `summary.json`, `bottleneck_heatmap.md`, `aice_bug_candidates.md`.
  - `21_05_cli_adversarial_tdd_and_live_smoke`: `run_arena.py` CLI orchestrator, adversarial TDD suite (`test_stress_arena.py`), independent auditor verification, live 2-turn `agy --conversation` probe, live 3-target smoke slice (`cpp`, `rust`, `ts_tsx_bun`), `--clean --yes` removal proof, and post-proof SSOT sync.
- **TDD (No Mocking Data):**
  - Real minimal reference implementations passing all 3 oracles (Phase 1 + Phase 2); intentionally broken/stubbed CLI & HTTP programs failing every oracle with actionable diffs.
  - Negative gates proving empty, duplicate, and mid-session drifting `conversation_id`s hard-fail immediately.
  - Real `aice read` / `aice splice` / `aice gain` / `aice analyze` / `aice doctor` isolated telemetry + parity mismatch detection (zero writes to `~/.aice/telemetry/`).
  - Real JSONL fixture mining for `SyntaxFirewall`, hunk mismatch/ambiguity, spills, latency `p50`/`p95`/`max`, and deduplicated bug-candidate reproducers.
  - Safe `--clean --yes` guard allowing sentinel-protected arena deletion and refusing non-sentinel or repo-inside paths.
- **BDD / HEBAR (No Mocking Data):**
  - `python3 -m pytest benchmarks/stress_arena/tests/test_stress_arena.py -v`
  - `python3 -m pytest benchmarks/runner/test_runner_hardening.py -v`
  - `python3 tools/check_line_limits.py`
  - `LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` (`124/124 OK`)
  - `python3 benchmarks/stress_arena/run_arena.py --dry-run --wave all`
  - Live 2-turn `agy --conversation` probe on a tiny temp workspace.
  - Live 3-target smoke slice (`--targets cpp,rust,ts_tsx_bun --specs ledger,issue_portal --arm gemini_aice_cli --max-repair-turns 5` under `/home/forart/dev/aice-stress-arena`) + clean `--clean --yes` removal check.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - *Pending execution — populated verbatim after Wave 3 proofs complete (missing Wave 2 host toolchains, external IPC+CPU latency boundary, unexecuted full Wave 1/Wave 2 matrix, and any live smoke failures/findings).*
- **Verified Result:** `🚧 In Progress`
