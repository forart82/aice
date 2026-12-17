# Step 20: AICE 1:1 KISS Rules & 5 Pillars Alignment
- **Type:** Mother
- **SSOT Target:** `SPEC.md` §§1–4 (1:1 alignment between the compiled AICE binary and the canonical **12 Rules (KISS Edition)** & **5 Main Pillars**, starting from clean `main` baseline `556e1c5` [Step 19 `v0.9.60` verified and recorded in `SPEC.md`], closing live `v0.9.60` proof gaps while preserving every architectural invariant)
- **Baseline:** Clean `main` at `556e1c5` (Step 19 `v0.9.60` complete and recorded in `SPEC.md`; `11` crates, `14` canonical CLI subcommands, `2` MCP tools `6+6` properties, `609/609` production files `<= 300L`, `0` `unsafe`, `797/797` Rust tests, `222/222` E2E, `39/39` runner hardening, `124/124` `HOLDOUT_LOCK.sha256` OK).
- **Non-Negotiable Invariants:**
  - `11` workspace crates (`crates/aice-*`, including `aice-idioms`).
  - `14` canonical CLI subcommands (`hook` lives under `aice agents hook`, never a 15th top-level command).
  - `2` MCP tools (`aice_read`, `aice_splice`) with exact `6+6` properties (`CANONICAL_MCP_TOOLS_JSON` byte-exact with `build_tools_list_result()`).
  - `<= 300L` per file in `crates/*/src/**/*.rs` (`tools/check_line_limits.py` + `tests/integration/modularity_gate.rs`).
  - `0` `unsafe` blocks across the workspace.
  - `StdoutWriter`-only stdout boundary (`crates/aice-pipeline/src/writer.rs`).
  - Strictly `2` audited `Command::new` files (`crates/aice-ast-engine/src/git_meta.rs` + `crates/aice-cli/src/cmd_verify.rs`).
  - Immutable `benchmarks/HOLDOUT_LOCK.sha256` (`124/124` untouched).
- **5 Locked Decisions (Verbatim):**
  1. **Rule 4 (`> 1.10x` metric):** exact `cl100k_base` BPE tokens via `ir_quality_guard_with` callback from `aice-batch-read`, keeping `aice-aice-ir` dep-free.
  2. **Rule 5 (Idioms default):** keep idioms opt-in (`idiomsEnabled: false` unless `.aice-idioms.json` / config enables them) and state opt-in explicitly in Rule 5 wording.
  3. **Rule 10 (Hook default & `mode="mcp"` reads):** keep hooks opt-in (`--hook=off` default, enabled via `--hook=active`), and keep blocking translatable `cat`/`grep` in `mode="mcp"`.
  4. **Rule 10 (Write enforcement):** keep Hard-Block (`deny`) on governed shell writes (1:1 with Rule 10 & Pillar 4).
  5. **Rule 8 (Pure-Rust hook subagent lookup):** payload/env role fields first + tiny pure-Rust read-only SQLite reader (~120L, zero external deps) for AGY `conversation_summaries.db`.
- **3 Honest Physical Boundaries (Verbatim):**
  1. **Rule 11:** `aice verify` 3-tier priority error preservation + loud `$TMPDIR` overflow spill above `8 KB` / `2 MiB`.
  2. **Rule 7:** zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` (`firewall_sfc.rs <= 300L`) + explicit `[PlainText: binary/size checked; no AST grammar]` disclosure on PlainText commits.
  3. **Rule 9:** `<= 300L` explicitly scoped to `crates/*/src/**` production files (excluding test fixtures).
- **Children:**
  - `20_01_live_proof_gaps_and_turn_regression_fix`: Close the live `v0.9.60` `HO16–HO26` proof gaps recorded in `SPEC.md` (Default-IR bleed into splice, extra `--raw`/`aice search` re-reads, `>120L` auto-outline round-trips, splice hunk/marker friction, MCP `-32602` key hints, and the 3 `FAIL_RUNNER` parity off-by-1 edge cases).
  - `20_02_universal_per_block_ir_guard`: Remove `has_wrapper` bypass in `ir_quality_guard`; add dep-free `ir_quality_guard_with` using exact `cl100k_base` BPE tokens from `aice-batch-read` and per-block `<= 1.10x` native fallback in IR printing/reading/search while locking zero `.aice` twin files on disk.
  - `20_03_macro_target_protection_and_compact_search`: Protect requested `file:Symbol` target lines from `$idiom(...)` folding (exact & fuzzy selectors; idioms remain opt-in), and restore compact 1-line `// uses:` / `// also-in:` / `// git:` metadata on top `Compact` (`6–20` files) search hits inside the `8.8 KB` cap.
  - `20_04_universal_err_format_and_sfc_firewall`: Unify all pre-tx & tx splice errors as `ERR <file>:<line>:<col> - <reason>`, add zero-dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` (`firewall_sfc.rs <= 300L`), and emit explicit `[PlainText: binary/size checked; no AST grammar]` disclosure on PlainText commits.
  - `20_05_pure_rust_agents_hook_and_write_guards`: Port `pre_tool_use.py` natively into pure Rust under `aice agents hook --hook=active|off` (zero `python3` dep, `StdoutWriter` stdout, `aice-telemetry` ledger, payload/env + ~120L zero-dep read-only SQLite subagent lookup), close governed shell-write gaps (`cp`/`mv`/`rm`/`dd`/`truncate`/`install` with build/cache exemptions, Hard-Block `deny`), and keep `--hook=off` default & `mode="mcp"` translatable `cat`/`grep` blocks.
  - `20_06_verify_priority_error_preservation_and_spill`: Strip passing/compiler-echo noise in `aice verify` `compact_fail`, implement 3-tier priority error preservation inside `8 KB`, and add loud `$TMPDIR` overflow spill above `8 KB` / `2 MiB`.
  - `20_07_full_proof_live_bench_and_ssot_sync`: Run full post-edit verification battery (line limits, `bash -n`, strict clippy, `anti_bypass_audit`, `modularity_gate`, release workspace tests + `walker_perf`, E2E, `doctor`/`benchmark`, `HOLDOUT_LOCK.sha256` `124/124`, runner hardening, Tier A, live 5-arm `N=3` Tier C `HO16–HO26`), then sync `SPEC.md`, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, and canonical 12 Rules & 5 Pillars text.
- **TDD (No Mocking Data):**
  - Hostile adversarial tests across all 11 crates covering every Child Step (`20_01`..`20_07`) with real domain fixtures, real parsers, real git repos, real filesystem transactions, and real compiled binary invocations — zero mocked core logic.
  - Negative-gate assertions proving old bypasses/loopholes (`has_wrapper`-only IR guard, unprotected `file:Symbol` folding, missing `file:line:col` on pre-tx errors, unchecked `.vue`/`.svelte`/`.astro` syntax, `python3` hook dependency, `cp`/`mv`/`rm` governed-source bypasses, silent mid-error truncation in `aice verify`, or any 15th CLI command / 3rd `Command::new` file / `>300L` production source file / `unsafe` block) FAIL loudly.
- **BDD / HEBAR (No Mocking Data):**
  - Full opaque-box E2E suite (`tests/e2e/run_e2e.py --tier all` including Step 20 cases), live `aice doctor` + `aice benchmark`, `aice agents hook --hook=active` with `python3` stripped from `PATH`, `benchmarks/runner/test_runner_hardening.py`, Tier A deterministic clean proof (`A01–A03`), and clean-commit 5-arm `N=3` live Tier C benchmark (`HO16–HO26`, `HOLDOUT_LOCK.sha256` `124/124` untouched).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **OOS Provenance Discipline:** Any `20_01` heuristic or diagnostic change derived from Step 19 `HO16–HO26` logs MUST be explicitly labeled as clean-proof in-sample/re-evaluated on `HO16–HO26` (never claimed as untouched OOS proof of that change).
  - **Worst-Case Disclosure:** Final Step 20 verification MUST disclose every worst individual holdout (`HO16–HO26`), real denominators, `gemini_native_coached` & `gemini_rtk_hook` baselines, remaining AICE errors, and never hide regressions behind group averages.
  - **3 Honest Physical Boundaries:** Explicitly document in `SPEC.md` and canonical docs: (1) Rule 11 `8 KB` / `2 MiB` overflow spill boundary, (2) Rule 7 `[PlainText: binary/size checked; no AST grammar]` non-AST boundary, and (3) Rule 9 `<= 300L` scoped strictly to `crates/*/src/**` production files.
  - **Platform & Quota Limits:** Any environment not physically run on this host (Claude/GPT arms if `0%` quota, physical Windows WSL2 9p `/mnt/c`, Ubuntu 22.04 `glibc 2.35`) MUST be stamped `NOT RUN` / `UNVERIFIED`.
- **Verified Result:** `Pending`
