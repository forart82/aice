# AICE Overnight Goal Swarm Specification (`v0.9.60` -> Step 23)

Run an autonomous overnight improvement, bug-fix, rule-coherence, and verification swarm on `/home/forart/dev/aice` until **2026-12-19 06:00:00 +01:00** (local time).

---

## 0. Hard Timebox, Operating Loop & Safety Guardrails

- **Verified starting baseline:** `v0.9.60` (`HEAD e63a76e`, audited code commit `607ab60`, Steps `01–22` verified). Track all overnight work as **Step 23** (`steps/23_*.md` Mother + Child steps).
- **Single release binary rule:** Always build and test `/home/forart/.cache/cargo-target/release/aice` (`CARGO_TARGET_DIR=/home/forart/.cache/cargo-target`). Never test stale `/home/forart/.local/bin/aice`.
- **Clean-proof git hygiene:** Because `run_bench.py --require-clean-proof` rejects untracked or dirty files, commit `prompts/overnight_goal_swarm.md` and `steps/23_*.md` in Cycle 0 (and commit every verified batch before clean-proof runs) so `git status --porcelain` is empty (`git_dirty = False`).
- **Wall-clock schedule (check `date -Iseconds` at the start of every cycle):**
  - **Active fix, coherence & benchmark cycles:** Now until **05:15:00 +01:00**. Do NOT stop early while verified findings, rule incoherences, or real improvements remain and quota allows.
  - **Hard Freeze & Final Proof Window (`05:15–06:00 +01:00`):** Stop starting new code changes at `05:15`. Freeze on a single clean commit, run the full final verification & untouched OOS proof suite, run independent `auditor` red-team review, update `SPEC.md` + `docs/` **only** for proven work, verify clean `git status` and byte-exact host MCP/hook restore (`McpStateGuard`), kill finished workers, and deliver the final easy-to-understand morning report by **06:00 +01:00**.
- **Hard execution firewall:** NEVER run `git reset --hard`, `git checkout -- .`, `git clean -fd`, `git push --force`, or `rm -rf` outside scratch/arena directories. NEVER modify existing locked benchmark files in `benchmarks/HOLDOUT_LOCK.sha256` (`HO01–HO26`, `RW01–RW05`).
- **3-Attempt Circuit Breaker:** If any fix fails 3 consecutive attempts or causes any gate/benchmark regression, revert that isolated change cleanly (never via `git reset --hard`), log the root cause, and move on.
- **Quota fallback:** If live LLM quota reaches `0%`, pivot remaining cycles until `05:15` to zero-quota high-value work (all Goal 1 & Goal 5 Rust fixes, deterministic Rust/E2E/Tier-A/microbench gates, offline `triage.py` / `analyzer.py` deep dives, and untouched `HO27+` case authoring) and stamp unrun live arms `NOT RUN (quota exhausted)`.

---

## 1. The 5 Primary Goals

### Goal 1 — Fix Every Real Finding (`607ab60` Open Bugs + Newly Surfaced Runs)
Start from the verified open findings in `SPEC.md` (`v0.9.60`, `607ab60`), then triage and fix every new failure uncovered during overnight Tier A, Tier C, and Polyglot Stress Arena runs:
1. **PL/pgSQL `$body$` `SyntaxFirewall` false rejection:** Fix `unclosed pl/pgsql 'begin'` in `crates/aice-ast-engine/src/r6/plpgsql.rs:151-164` (surfaced by Stress Arena `python__polyglot_rules`, where it provoked `aice disable -> write_file -> aice enable`).
2. **Empty/blank PHP payload `php_only` grammar failure:** Fix `tree-sitter returned None for grammar php_only` (surfaced in `php_twig_web__issue_portal`).
3. **Tier A `A01` `FAIL_ORACLE` (`2/3 -> 3/3 PASS`):** Fix `benchmarks/cases/A01_real_repo_roundtrip_compile/verify.py:103` heuristic incompatibility with Step 22's `<= 0.85x` IR emit gate honestly (check `[ir:read-only]` / exact gate contract — never weaken assertions).
4. **Stress Arena CLI parity & telemetry hygiene (`17/21 -> 21/21`):** Fix false-positive `is_shell_file_bypass` on `aice verify 'bash ...'` (`python_web_sql__issue_portal`), stream-vs-ledger `directOps` drift (`cpp__polyglot_rules`, `rust__polyglot_rules`), and AGY `1.6.0` `server/discover` error-log noise (`42`/arena).
5. **Splice error & UX friction reduction (target Claims 1, 3, 6):** Eliminate whole-file `:delete` friction (`5` CLI / `4` MCP Stress Arena hits), drive Suite 3 splice/arg errors toward `0` (`3` CLI, `13` MCP on `607ab60`), and close the `1st-try verify` gap (`81.8%` CLI / `78.8%` MCP vs `90.9%` Native).
6. **Residual static bounds from `SPEC.md:467`:** Fix explicit `:L`/single-symbol untracked 0-commit reads omitting `// git:` and `analyze_transcript_shell_lex.rs` edge cases (`case`/`<(...)`/`eval`) where safe inside `<= 300L`.

### Goal 2 — Measurably Improve AICE on Benchmarks & Real Project Cases
- **Push Turn-First reliability & quota wins higher** without overfitting to locked holdouts:
  - Target Claims 1, 3, and 6 (currently `NOT PROVEN` on Suite 3): drive pass rate toward `100%`, `aice_err -> 0`, `1st-try >= Native`, and positive `ΔMed Q(S)` on every individual holdout (specifically diagnose and fix MCP's sole Suite 3 loss `HO26 -0.8%` and Suite 4 tiny-control losses `RW05 -12.9%`, `HO10 -6.2%`, `HO13 -5.0%`).
- **Real-project Polyglot Stress Arena sweeps:**
  - Run `benchmarks/stress_arena/run_arena.py --wave all` across all available real-project targets (`14/19` available, `21` runnable pairs across `ledger`, `polyglot_rules`, `issue_portal` in both `gemini_aice_cli` and `gemini_aice_mcp`) using fresh roots (`/home/forart/dev/aice-stress-arena-step23-cli` and `-mcp`) to uncover real-world compiler/AST/splice/hook friction.
- **True Untouched Out-of-Sample Real-Project Holdouts (`HO27+`):**
  - Have `oos-author` build fresh realistic multi-file holdouts (`HO27`, `HO28`, `HO29`) completely walled off from `rust-fixer-a/b`. Lock them in `benchmarks/HOLDOUT_LOCK.sha256` *before* running them during the Final Freeze window (Zero Hindsight Proof).

### Goal 3 — Zero Regressions (Mandatory Every-Cycle Gate)
Every merged batch MUST pass 100% of deterministic gates on the single release binary `/home/forart/.cache/cargo-target/release/aice`:
```bash
cargo build --release --offline
python3 tools/check_line_limits.py
cargo test --test modularity_gate
cargo test --test anti_bypass_audit
cargo clippy --workspace --all-targets --offline -- -D warnings -W dead_code -W unused_imports -W unreachable_pub
cargo test --workspace --release --no-fail-fast -- --skip parallel_walk_performance_under_target
cargo test -p aice-find-engine --test walker_perf
python3 tests/e2e/run_e2e.py --self-test -v
python3 tests/e2e/run_e2e.py --bin /home/forart/.cache/cargo-target/release/aice --tier all -v
python3 -m unittest benchmarks/runner/test_runner_hardening.py
python3 -m pytest benchmarks/stress_arena/tests/test_stress_arena.py -v
python3 benchmarks/runner/run_bench.py --validate
LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256
bash -n install.sh && bash -n uninstall.sh
/home/forart/.cache/cargo-target/release/aice benchmark --markdown
python3 benchmarks/runner/run_bench.py --tier A --require-clean-proof --bin /home/forart/.cache/cargo-target/release/aice
```
- **Regression floor vs `607ab60`:** `0` silent corruptions, `0` unblocked bypasses, `0` `unsafe`, `0` clippy warnings, `0/12 > 1.10x` microbench, `100% <= 300L`, `100%` parity, `3/3` Tier A PASS, and no net regression in CLI or MCP `ΔMed Q(S)`, `ΔMed Turns`, or Pass Rate vs Native, Coached, and RTK baselines.

### Goal 4 — Strictly Respect All 12 Main Rules of AICE (+ `AGENTS.md` 7 Engineering Pillars)
Every code change, test, and document MUST preserve all 12 core rules:
1. **Rule 01 (Turn-First & `Q(S)`):** Cut turns first (avoid blind 6-turn replay staircases with `0.1×` replay prefix + `4×` output tax) via 1–2 call Turn-First flow, `Q(S) = 1.0*T_uncached_in + 0.1*sum(C_t) + 4.0*T_out`, `>300L` auto-outline, and `<= 300` BPE Turn-First rule cards.
2. **Rule 02 (AI = WHAT, AICE = HOW — Surface Lock):** Strictly **2 MCP tools** (`aice_read`, `aice_splice`, exact `6+6` keys, `659 B` canonical schema, `-32602` on unknown keys) and **14 canonical CLI subcommands**. Reject `--manifest`; keep complexity inside AICE's automatic engines.
3. **Rule 03 (Asymmetric Read/Write & ZERO `.aice` Files on Disk):** Disk -> In-Memory IR (`[ir:read-only]` only when IR is emitted) -> AI -> Native Splice -> Disk. NEVER write `.aice` twin files on disk; writes accept native syntax only (RAM-only Tier-9 `hunk_ir.rs` matching allowed strictly for unique span resolution before native replacement).
4. **Rule 04 (Anti-Bloat Token Ceiling & Per-Block Native Fallback):** Enforce the hard `<= 1.10x` ceiling (`IR_CEILING_PCT=110`) AND `v0.9.60`'s tighter `<= 0.85x` exact `cl100k_base` BPE per-block + assembled emit gate (`IR_EMIT_PCT=85`); any block exceeding the gate falls back cleanly per-block to `1.00x` verbatim native code.
5. **Rule 05 (Target-Line Immunity, `cl100k_base` BPE Idiom Gate & Write Auto-Expand):** Target `file:Symbol` lines are NEVER folded; only `cl100k_base` BPE break-even idioms (`sum(R - c) > D`) fold; Tier-A/B session memory (`<= 150` BPE Tier-A) and write-side `$idiom(...)` auto-expand run cleanly before `SyntaxFirewall`.
6. **Rule 06 (Whole-Picture Search & Read in One Call):** Single `aice search` / `aice read` delivers the unified 4Q context frame (`Q1` ranked location/symbol + Hybrid Git `// git:` / `git blame -L` / `git log -L`, `Q2` live PHP↔Twig/Composer/cross-lang dependency graph, `Q3` guarded code, `Q4` `also-in` siblings) inside budget.
7. **Rule 07 (In-Memory VFS, Unbypassable `SyntaxFirewall` & Partial Commit `0`/`1`/`2`):** Multi-file batches stage through in-memory VFS -> unbypassable `SyntaxFirewall` across 32 AST languages + `.aice` + `.vue`/`.svelte`/`.astro` SFCs (`--force` NEVER bypasses) -> per-file atomic partial commit (`Exit 0` all saved, `Exit 1` valid files saved & broken files byte-untouched + `ERR <file>:<line>:<col> - <reason>`, `Exit 2` none saved) + PlainText disclosure.
8. **Rule 08 (5-Stage Rust Type-State Spine & Zero `python3` / Zero `unsafe`):** All operations traverse compile-time Rust type-states (`Raw -> Governed/AdminGoverned -> Executed -> MeteredOutput -> StdoutWriter::emit`) so bypass shortcuts hit a `rustc` compile error; `0` prohibited crates; `0` `python3` runtime dependency; `0` `unsafe`.
9. **Rule 09 (`<= 300` LOC Ceiling & Sealed Audited Exit Ports):** 100% of production `.rs` files in `crates/*/src/**/*.rs` stay `<= 300` lines; keep strictly 11 crates and the audited exit ports (`writer.rs` stdout, `git_meta.rs` + `cmd_verify.rs` subprocesses, and 6 allowlisted disk-write prefixes).
10. **Rule 10 (3-Lane Pure-Rust `PreToolUse` Router):** `aice agents hook --hook=active|off` (opt-in `--hook=off` default, pure Rust) enforces all 3 lanes: Lane 1 silent CLI rewrite / MCP block of translatable `cat`/`grep`; Lane 2 safe pass-through for tricky read pipelines & exempt build/cache/temp paths; Lane 3 hard-block `deny` on governed shell writes.
11. **Rule 11 (Sealed `aice verify` Compression Funnel & Guard Caps):** `aice verify` compacts passing noise and preserves 100% of failure traces inside `<= 8,000 B` (`MAX_VERIFY_BYTES`), `2 MiB` capture cap, `60s` idle / `600s` wall timeout, and loud `$TMPDIR/aice-verify-<uid>/last-fail.log` spill; MCP `aice_read` enforces `8,800 B` inline cap with metadata-first shedding and exact disk-line cursors.
12. **Rule 12 (Evidence Wall, Mandatory Disproof & 7 Pillars):** Enforce a strict wall between Target Design and Verified Evidence, maintain the mandatory `Disproof & Limitations` block, report real denominators + Coached/RTK baselines + worst individual holdouts verbatim, and uphold all 7 Pillars (`SSOT`, `SDD`, `TDD`, `HEBAR BDD`, `VP = N/A`, `Adversarial Honesty`, `Verified Response`).

---

### Goal 5 — Eliminate Every 12-Rule Incoherence (Drive Every `PARTIAL` -> Audited `PASS`)

A pre-flight compliance audit on `HEAD e63a76e` (`607ab60`) found **9 `PARTIAL` rules and 3 `PASS` rules** due to concrete code shortcuts, unguarded paths, and code-vs-spec drift. **Goal 5 is to systematically close every single incoherence below** — fixing real code gaps directly, and where an intentional design bound is proven superior by benchmarks/contracts, reconciling tests + `SPEC.md` + `docs/` into 100% honest 1:1 coherence (never silently weakening tests or hiding behavior):

#### Baseline 12-Rule Compliance Matrix (`HEAD e63a76e` / `607ab60`)

| Rule | Baseline | Verified Code/Spec Incoherence to Close |
|---|---|---|
| **01. Turn-First + `Q(S)`** | `PARTIAL` | Exact `Q(S)` formula lives in Python (`benchmarks/runner/config.py:44-78`); Rust telemetry uses `1.0/0.1/4.0` heuristics (`crates/aice-telemetry/src/economics.rs:216-237`) without a locked cross-language parity contract. |
| **02. AI=WHAT / 2 MCP / 14 CLI** | `PARTIAL` | `--manifest` has no dedicated rejection message (only generic `unknown option` at `crates/aice-cli/src/cmd_write.rs:148-150`); CLI `aice splice` still accepts `--edits`/`--batch` (`cmd_write.rs:97-146`); `"7 automatic engines"` is conceptual prose (`11` crates / `5` pillars in code). |
| **03. Asymmetric RAM IR + 0 `.aice`** | `PASS` | Maintain `PASS` (zero regressions). |
| **04. Anti-Bloat `<=1.10x` / `<=0.85x`** | `PARTIAL` | **2 unguarded read paths bypass the IR emit/ceiling gate:** intra-block `@block` slices (`crates/aice-batch-read/src/intra_transpile.rs:88-135`) and `:imports` slices (`crates/aice-batch-read/src/transpile.rs:196-219`). |
| **05. Immunity / BPE / Tier-A,B / Expand** | `PARTIAL` | **`:imports` splices skip `expand_project_idioms`** (`crates/aice-batch-write/src/span_patch.rs:180-186`). Also reconcile opt-in default (`idiomsEnabled: false` unless `.aice-idioms.json` exists, `crates/aice-governance/src/config_idioms.rs:29-54`) cleanly across rule text and docs. |
| **06. Search + PHP↔Twig + `git log -L`** | `PARTIAL` | `git log -L` revert/symbol history runs ONLY on focused single-symbol `aice read` (`churn >= 3`, `crates/aice-batch-read/src/read_enrich.rs:171-176`), NEVER on `aice search` (`crates/aice-batch-read/src/search_enrich.rs:119` hardcodes `expand_git_history: false`). |
| **07. VFS / Firewall / Exit 0/1/2** | `PASS` *(with 2 bugs)* | Core firewall/VFS/partial-commit passes, **but fix the 2 Stress Arena bugs:** PL/pgSQL `$body$` false rejection (`crates/aice-ast-engine/src/r6/plpgsql.rs:151-164`) and blank PHP `php_only` returning `None`. |
| **08. 5-Stage Type-State + `0` `unsafe`** | `PARTIAL` | **`verify`, `doctor`, and `agents hook` shortcut the 5-stage spine:** `cmd_verify.rs:248-264` and `cmd_doctor.rs:91-100` execute *before* authorizing with a dummy `AdminAction::Version`, and `crates/aice-pipeline/src/hook_flow.rs:69-76` emits directly via `StdoutWriter::emit_hook_json`. |
| **09. `<=300L` + Audited Exit Ports** | `PARTIAL` | Live count is `629/629 <= 300L` (not stale `657/657` from pre-Step-19); 3 stdout/subprocess files (`writer.rs`, `git_meta.rs`, `cmd_verify.rs`) + 6 disk-write prefixes (`tests/integration/anti_bypass_audit.rs:304-343`) must match docs/rules 1:1. |
| **10. 3-Lane Pure-Rust Hook** | `PASS` | Maintain `PASS` (zero regressions, pure Rust, opt-in `--hook=off` default). |
| **11. Sealed Verify + Caps** | `PARTIAL` | Reconcile exact cap constants & exemptions cleanly: `MAX_VERIFY_BYTES = 8,000 B` (decimal 8 KB, `verify_fmt.rs:1`), `2 MiB` capture (`cmd_verify_pipe.rs:7`), `60s` idle / `600s` wall (`cmd_verify_args.rs:5-6`), `8,800 B` MCP cap (`budget.rs:4`) with single-file explicit `:L`/`:Symbol` slice exemption (`inline_cap.rs:26-28`). |
| **12. Evidence Wall / Disproof / 7 Pillars** | `PARTIAL` | Establish an explicit **Target Design vs Verified (`v0.9.60+`) Evidence Wall** + updated **12-Rule Compliance Matrix** + verbatim `Disproof & Limitations` in `SPEC.md` and `docs/` so design goals and proven code never blur. |

#### Exact Action Plan for Goal 5 Closures
1. **Close Rule 04 unguarded IR paths (CODE FIX):** Route both `intra_transpile.rs:88-135` (`@block` / intra-header slices) and `transpile.rs:196-219` (`render_imports_aice_with_raw`) through `ir_emit_gate_with` (`<= 0.85x` inside `<= 1.10x` ceiling) with clean `1.00x` verbatim native fallback. Add adversarial bloat TDD tests proving **zero** unguarded `print_aice_with_opts` read paths remain.
2. **Close Rule 05 `:imports` idiom gap (CODE FIX + DOC SYNC):** Call `expand_project_idioms` on `:imports` splices in `crates/aice-batch-write/src/span_patch.rs:180-186` before `apply_imports_splice` and `SyntaxFirewall` (with adversarial TDD test). Document the opt-in `idiomsEnabled: false` default (`config_idioms.rs:29-54`) explicitly and consistently across `SPEC.md` and `docs/`.
3. **Close Rule 08 type-state spine shortcuts (CODE FIX + AUDIT LOCK):**
   - Replace dummy `AdminAction::Version` in `cmd_verify.rs:248-264` and `cmd_doctor.rs:91-100` with dedicated `AdminAction::Verify` and `AdminAction::Doctor`, calling `authorize_admin(PipelineRequest<Raw, AdminOp>)` **before** executing verify/doctor work and sealing through `PipelineResult<Executed> -> MeteredOutput -> StdoutWriter::emit`.
   - Route `crates/aice-pipeline/src/hook_flow.rs:69-76` (`run_agents_hook`) through the compile-time type-state spine (no direct raw-to-stdout bypass, zero latency regression, `0` `unsafe`).
   - Tighten `tests/integration/anti_bypass_audit.rs` to forbid dummy `AdminAction::Version` misuse and verify all CLI/MCP/hook entrypoints honor the 5-stage spine!
4. **Close Rule 06 `git log -L` coherence (EVALUATE + CODE/DOC RESOLUTION):**
   - Evaluate enabling bounded `git log -L` history on the **#1 top hit** of `aice search` when `file_churn_30d >= 3` (strictly inside the `350ms` git budget and `8,800 B` MCP metadata-shedding cap).
   - Benchmark the change on Tier C + Stress Arena: **keep it in code** ONLY if it improves or stays neutral on `Q(S)`, turns, and latency; if it causes latency/token regression, revert to 1-line `// git:` on `search` and explicitly align Rule 06 docs/spec so code and rule match 1:1 with empirical proof.
5. **Close Rule 02 CLI surface coherence (CODE FIX + CALLER AUDIT + DOC SYNC):**
   - Add an explicit rejection error + remediation hint for `--manifest` in `crates/aice-cli/src/cmd_write.rs` (directing to piped heredoc `<<< old === new >>>` or `aice_splice`).
   - Audit every caller and test of `--edits` / `--batch` (`cmd_write.rs:97-146`): keep if required by locked E2E/CLI contracts and document explicitly in Rule 02 / `SPEC.md`, OR narrow cleanly with full test migration if genuinely dead/unwanted — never silently break E2E/MCP contracts.
   - Replace vague `"7 automatic engines"` prose in docs with exact verified architecture (`11` crates / `5` main pillars).
6. **Close Rule 01 `Q(S)` parity (CODE/TEST FIX):** Add an explicit cross-check test (or shared canonical constants test) proving Rust `crates/aice-telemetry/src/economics.rs:216-237` and Python `benchmarks/runner/config.py:44-78` agree on exact `Q(S)` weights (`1.0 / 0.1 / 4.0`) and formula outputs on identical synthetic sessions.
7. **Close Rule 07 firewall bugs (CODE FIX):** Fix PL/pgSQL `$body$` (`r6/plpgsql.rs:151-164`) and blank PHP `php_only` returning `None` with hostile adversarial TDD tests + live Stress Arena re-proof.
8. **Close Rules 09, 11 & 12 spec/constant alignment (DOC + AUDIT SYNC):** Update every stale `657/657` or `v0.9.59` reference to the fresh verified live count (`N/N <= 300L`) and version, state exact Rule 11 constants (`8,000 B` verify / `2 MiB` / `60s` / `600s` / `8,800 B` MCP + explicit single-file slice exemption), and add a clear **Target Design vs Verified Evidence** + **12-Rule Compliance Matrix** section to `SPEC.md`.

---

## 2. Swarm Team Topology & Disjoint Write Scopes

Coordinate these 6 roles via `swarm` with strictly disjoint write ownership (`Scope(A) ∩ Scope(B) = ∅`):

1. **`coordinator` (you):** Own `steps/23_*.md`, cycle scheduling, clock checks (`05:15` freeze / `06:00` stop), merging worker shares cleanly into main workspace, locking `HO27+` before final runs, and syncing `SPEC.md` + `docs/` **only after** `auditor` approves.
2. **`bench-runner` (`workspace: "inherit"`, zero Rust edits):** Run deterministic gates, `aice benchmark`, Tier A, Tier C (`run_bench.py --require-clean-proof`), Polyglot Stress Arena (`run_arena.py`), `triage.py`, and `analyzer.py`. Post ranked findings with exact trace paths, error strings, and root-cause counts.
3. **`rust-fixer-a` (`workspace: "share"`):** Own **only** `crates/aice-ast-engine/`, `crates/aice-batch-write/`, `crates/aice-lang-registry/` + their crate tests:
   - PL/pgSQL `$body$` (`r6/plpgsql.rs`), blank PHP `php_only`, Rule 05 `:imports` idiom expansion (`span_patch.rs:180-186`), `:delete`/splice errors, `SyntaxFirewall`, `git_meta`. Strict TDD Red->Green->Refactor.
4. **`rust-fixer-b` (`workspace: "share"`):** Own **only** `crates/aice-aice-ir/`, `crates/aice-batch-read/`, `crates/aice-idioms/`, `crates/aice-telemetry/`, `crates/aice-governance/`, `crates/aice-pipeline/`, `crates/aice-cli/`, `tests/`, and harness files (`benchmarks/cases/A01_*/verify.py`, `benchmarks/stress_arena/`):
   - Rule 04 `@block` (`intra_transpile.rs`) & `:imports` (`transpile.rs`) IR emit gate, Rule 08 type-state spine (`cmd_verify.rs`, `cmd_doctor.rs`, `hook_flow.rs`, `anti_bypass_audit.rs`), Rule 02 `--manifest` hint, Rule 01 `Q(S)` parity test, Rule 06 `search` git-history experiment, MCP tiny-control/`HO26` overhead, `server/discover` noise, `A01` oracle & Stress Arena CLI parity fixes. Strict TDD Red->Green->Refactor.
5. **`oos-author` (`workspace: "share"`):** Own **only** fresh untouched real-project OOS holdouts `benchmarks/cases/HO27_*`, `HO28_*`, `HO29_*` (multi-file real-world tasks: e.g. PostgreSQL PL/pgSQL + Python, PHP/Twig/JS or Go/Rust/TS cross-file refactor). NEVER share details with `rust-fixer-a/b` prior to final proof!
6. **`auditor` (`workspace: "inherit"`, read-only hostile red-team):** Independently audit every cycle and the final frozen commit. Actively try to break fixes, re-score all **12 Rules** line-by-line against code (verifying every `PARTIAL` resolved honestly), verify `HOLDOUT_LOCK.sha256`, single-commit binary SHA-256, `git_dirty = False`, `0` parity diffs vs `raw_runs.jsonl` & `summary.json`, and mandatory `Disproof & Limitations`. Has **veto power** over `SPEC.md` and cycle sign-off.

---

## 3. Overnight Execution Cadence

- **Cycle 0 — Setup, Clean Commit & Baseline Triage (~20 min):**
  - Create Mother Step `steps/23_overnight_coherence_and_hardening.md` and commit `prompts/overnight_goal_swarm.md` + `steps/23_*.md` so `git_dirty = False`.
  - Confirm baseline deterministic gates + inspect existing `benchmarks/results/step22_clean_proof`, `step22_legacy_rw_proof`, and `/home/forart/dev/aice-stress-arena-step22-{cli,mcp}/reports/` via `triage.py` / `analyzer.py`.
  - Launch `oos-author` in parallel on untouched `HO27–HO29`.
- **Cycles 1..N — Iterative Fix -> Gate -> Live Proof Loop (until `05:15 +01:00`):**
  - **Wave 1 (P0 Bugs + Core Rule Coherence):** Land PL/pgSQL `$body$`, blank PHP `php_only`, Rule 04 `@block`/`:imports` IR gate, Rule 05 `:imports` idiom expand, Rule 08 `verify`/`doctor`/`hook` type-state spine, Rule 02 `--manifest` hint, Rule 01 `Q(S)` parity, and `A01` + Stress Arena CLI parity fixes.
  - **Wave 2 (Live Stress Arena + Tier C Verification & New Findings):** Rebuild single release binary, pass ALL deterministic gates + Tier A (`3/3 PASS`), run Stress Arena (`--wave all` CLI & MCP) and targeted Tier C (`--all-controls --repeats 3`) to confirm every Wave 1 fix holds live and harvest the next batch of real-world findings.
  - **Wave 3+ (Targeted Performance, Reliability & 1st-Try Optimization):** Attack remaining splice/MCP errors (`HO26`, `RW05`, `HO10`, `HO13`), Rule 06 `search` `git log -L` empirical test, and any newly discovered Stress Arena / Tier C issues — strictly gated by `auditor` after each batch.
- **Final Freeze & Clean-Commit Proof (`05:15–06:00 +01:00`):**
  1. Freeze code on a single clean commit (`git_dirty = False`), build one release binary `/home/forart/.cache/cargo-target/release/aice`, record its SHA-256, and lock `HO27+` into `benchmarks/HOLDOUT_LOCK.sha256` *before* running them.
  2. Pass 100% of deterministic gates (`check_line_limits.py`, `modularity_gate`, `anti_bypass_audit`, strict clippy, full workspace `--release` tests + `walker_perf`, E2E `--tier all`, runner & arena tests, `run_bench.py --validate`, `HOLDOUT_LOCK`, `aice benchmark`, Tier A `3/3 PASS`).
  3. Run clean-commit live proofs within the remaining window (priority: **untouched `HO27+` OOS** -> **`HO16–HO26` 5-arm controlled** -> **Stress Arena CLI/MCP**).
  4. `auditor` runs full Hostile Red-Team Audit + fresh **12-Rule Compliance Matrix** check and issues `VERDICT: PASS <commit>` (or blocks until fixed).
  5. Only after `auditor` `VERDICT: PASS`: sync `SPEC.md` + `docs/`, commit cleanly, safely clean scratch arena dirs if unneeded (`run_arena.py --clean --yes`), confirm clean `git status` and restored host MCP/hook configs, kill finished workers, and write the morning report to `benchmarks/results/step23_overnight_summary.md` AND output it directly to the user by **06:00 +01:00**.

---

## 4. Mandatory Morning Report Format (Easy to Understand, Zero Spin)

Deliver a clean, human-readable report at the end (both in chat and saved at `benchmarks/results/step23_overnight_summary.md`) structured strictly as:

1. **Plain Verdict (First Line):** `YES`, `YES, BUT:`, `NO, BUT:`, or `NO` — followed by 3–5 short plain-English bullets summarizing what actually shipped by `06:00`, the frozen commit hash, binary SHA-256, and `auditor` verdict.
2. **What Got Fixed & Improved (Grouped by Goal 1, Goal 2, Goal 5):** Short bullet list with exact root cause -> fix -> verified proof for each item (and any reverted/circuit-broken items explicitly listed).
3. **12-Rule Compliance Matrix (`Before 607ab60` -> `After Step 23`):** Simple 12-row table showing `Rule`, `Before`, `After`, and 1-line verified evidence/code reference for every rule.
4. **Before vs After Benchmarks & Real-Project Results:**
   - Deterministic gates checklist (`PASS/FAIL`, exact counts, `N/N <= 300L`, `0` warnings, `3/3` Tier A).
   - Tier C `HO16–HO26` 5-arm table (`Native`, `Coached`, `RTK`, `AICE CLI`, `AICE MCP` — showing Pass Rate, `ΔMed Q(S)`, `ΔMed Turns`, `1st-Try %`, AICE Errors, `p`-values, and worst individual holdout).
   - Fresh Untouched OOS (`HO27+`) 5-arm results (explicitly separated from tuned holdouts).
   - Polyglot Stress Arena CLI & MCP results (`Pass`, `Parity`, `Errors`, `p95 latency`, `Q(S)`).
   - Verbatim 7-Claim Honesty Scorecard (`PROVEN` vs `NOT PROVEN`).
5. **Disproof, Limitations & `NOT RUN` (Mandatory):** Plain list of every remaining failure, losing holdout, stress-test caveat, unrun platform/model/target, and exact next recommended step.
