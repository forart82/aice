# Step 05_02: Quality-Hardened Benchmark Template v2, Fair Controls (`rtk_hook`, `native_coached`), Statistics & Clean-Proof Runner
- **Type:** Child (Parent: 05)
- **SSOT Target:** `benchmarks/PROTOCOL.md` v2.0, `benchmarks/templates/_BENCH_TEMPLATE/`, `benchmarks/schemas/`, `benchmarks/runner/` (all `60/60` existing locked fixtures in `benchmarks/HOLDOUT_LOCK.sha256` remain 100% untouched)
- **TDD (No Mocking Data):**
  - `benchmarks/runner/test_runner_hardening.py`:
    1. `test_fair_control_arms_isolation_and_zero_rtk_rule_card` — verifies `gemini_native_coached` denies AICE+RTK with neutral workflow card and `gemini_rtk_hook` injects ZERO `RTK_RULES_MD`, rewrites real commands via `rtk rewrite`, and skips compound `find` predicates.
    2. `test_report_fixes_zero_passing_case_drop_bug_and_computes_exact_p_values` — adversarial regression proving a `0/3`-passing arm on an expensive case CANNOT appear cheaper in `Sum Med Q(S)`, verifying `cost_per_passing_task`, exact paired permutation `p`-values (on `Q(S)` and turns), `[min..max]`, `IQR`, and the automated 7-Claim Verdict Table (`PASS / MIXED / FAIL`).
    3. `test_oracle_and_driver_extract_code_quality_metrics_and_untracked_diffs` — verifies real git repo diff stats (including untracked newly created files), `first_try_verify_ok`, `syntax_firewall_blocks`, observational linter pass (`ruff` / `go vet` / `cargo clippy` / `g++`), and structured `visible_tests`/`hidden_tests`/`lint_warnings` passthrough from `verify.py`.
    4. `test_interleaved_schedule_and_require_clean_proof_gate` — verifies interleaved `repeat -> case -> rotated arms` scheduling and that `--require-clean-proof` rejects dirty repos or corrupted `HOLDOUT_LOCK.sha256`.
    5. `test_upgraded_bench_template_passes_validation_and_emits_quality_schema` — runs real `_BENCH_TEMPLATE/setup.py` + `verify.py` (pre-fix FAIL & post-fix PASS with hidden tests + `ruff` lint check) and validates via `validate.py`.
- **BDD / HEBAR (No Mocking Data):** `python3 -m unittest benchmarks/runner/test_runner_hardening.py`, `python3 benchmarks/runner/run_bench.py --validate`, `sha256sum -c benchmarks/HOLDOUT_LOCK.sha256` (`60/60 OK`), and `--report-only` regeneration on existing `raw_runs.jsonl` without breaking backward compatibility.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Observational linter checks on legacy locked `RW01–05` / `HO01–10` are strictly read-only and NEVER modify locked `verify.py` files or alter legacy `oracle_passed` semantics; `gemini_native_coached` and `gemini_rtk_hook` are real fair controls intended to expose if AICE's gains come from prompt coaching or RTK rule-card friction rather than AICE itself.
- **Verified Result:** *In progress.*
