# Step 22_06: Telemetry Shell Parser — `$(...)` / Backtick Subshells & Control-Flow Keywords
- **Type:** Child (Parent: 22)
- **SSOT Target:** `SPEC.md` §§1–4 (Rule 12 Radical Empirical Honesty & 1:1 transcript-vs-ledger parity — fixing the live `HO26 r2` CLI `FAIL_RUNNER` bug documented in `SPEC.md:319`)
- **Owner / Scope:** `telemetry-fix` (`crates/aice-telemetry/**`)
- **Concrete Implementation Targets (Verified at `42b5fa1`):**
  1. **Fix `split_shell_segments` & Add Command-Substitution Extraction (`crates/aice-telemetry/src/analyze_transcript_shell.rs:62-86,156-194`, currently `264/300` lines — keep `<= 300L`):**
     - **Root cause verified at `42b5fa1`:** In `for f in $(aice find | awk '{print $1}'); do aice read "$f"; done`:
       1. `split_shell_segments` (`:62-86`) does not track `$(...)` parenthesis depth or backticks, so top-level `|` inside `$(aice find | awk ...)` splits the substitution in half (`for f in $(aice find` and `awk '{print $1}')`), losing `aice find`.
       2. `classify_bash_commands_detailed` (`:156-194`) never recursively extracts/classifies `$(...)` or `` `...` `` command substitutions.
       3. `classify_bash_commands_detailed` does not skip leading shell control-flow keywords (`for`, `do`, `if`, `then`, `elif`, `else`, `while`, `until`), so `do aice read "$f"` has `bin == "do"` and completely misses `aice read`!
     - **Exact fix:**
       - Make `split_shell_segments` respect `$(...)` nesting depth (and backticks `` `...` ``, respecting single quotes `'...'` where `$(...)` is literal and backslash escapes `\"` / `\$` / `` \` ``) so pipes/semicolons inside substitutions do NOT shatter outer segments.
       - Extract every top-level `$(...)` and backtick `` `...` `` substitution body (outside single quotes) and recursively classify it with `classify_bash_commands_detailed` (supporting nested substitutions like `$(echo $(aice find))` with bounded recursion depth to prevent stack exhaustion on adversarial inputs).
       - Skip leading shell control-flow keywords (`do`, `if`, `then`, `elif`, `else`, `while`, `until`, `!`) before resolving the command token in a segment; for `for <var> in ...`, classify substitutions inside the word list without misclassifying `<var>` or `for` as a command.
       - Preserve `hook_routed` propagation and `filter_has_file_operand` piped-filter semantics (`awk` piped after `aice find` inside `$(aice find | awk '{print $1}')` MUST NOT be falsely counted as a standalone native `awk` file read).
- **TDD (No Mocking Data):**
  - Author adversarial tests in `crates/aice-telemetry/tests/step22_analyze_subshell.rs` calling the real transcript analyzer on authentic shell commands & JSONL transcript records:
    1. **`HO26 r2` CLI exact reproducer:** `for f in $(aice find | awk '{print $1}'); do aice read "$f"; done` MUST classify both `aice find` and `aice read` (exact count `2` AICE calls, `0` false native `awk` file reads).
    2. **Nested & backtick substitutions:** `x=$(echo $(aice read src/lib.rs))` and `` for f in `aice find --glob '*.rs'`; do aice search foo "$f"; done `` classify exact inner `aice` subcommands cleanly.
    3. **Control-flow keywords:** `if aice find; then aice read a.rs; elif aice search bar; then aice read b.rs; else aice read c.rs; fi` and `while read -r f; do aice read "$f"; done` classify every `aice` invocation accurately.
    4. **Negative gate — Non-AICE subshells NEVER credited as `aice`:** `for f in $(grep -l foo src/*.rs); do cat "$f"; done` classifies `grep` and `cat` as native shell commands and **`0` `aice` calls**.
    5. **Negative gate — Single-quoted literal `$(aice ...)` NEVER credited as `aice`:** `echo '$(aice find)'` and `aice search '$(aice read)'` MUST NOT falsely credit a literal quoted string as an executed `aice` subshell.
    6. **Hostile adversarial input:** Unbalanced `$(` / `` ` `` and deeply nested `$( $( ... ) )` (e.g., 200 levels) terminate safely without panic or stack overflow.
- **BDD / HEBAR (No Mocking Data):**
  - `cargo test -p aice-telemetry --release`, `python3 tools/check_line_limits.py` (`analyze_transcript_shell.rs <= 300L`), strict Clippy, `benchmarks/runner/test_runner_hardening.py` (parity checks), plus Step `22_07` live `HO26` CLI parity proof (`33/33` Parity OK target).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - Static shell tokenization cannot evaluate runtime-expanded variables (`cmd="aice read"; $cmd foo`) or `eval "$(base64 -d ...)"` — such dynamic invocations remain unclassified by design.
  - Nesting deeper than `16` levels is intentionally not credited (200-level hostile input terminates safely without panic/stack overflow); unbalanced `$(`/backtick treats that segment as a syntax error while earlier segments still count.
  - Not handled: `case ... in a) aice read ;;` arms, process substitution `<(...)` (inner pipes still split), single `&` background separators, `xargs aice ...`, and `#` comments inside `$(...)`.
  - Suite 5 CLI Stress Arena still observed `2` minor `directOps` ledger-vs-stream mismatches (`cpp__polyglot_rules` `15 vs 14` + `nativeFileBypasses 8 > 6`; `rust__polyglot_rules` `15 vs 17`) on multi-command shell lines / failed splices (all Suite 3 `66/66` and Suite 4 `40/40` Tier C AICE runs passed `100%` Parity OK).
- **Verified Result:** `✅ Verified` — Landed in `c7f4d14` (`becb03b`), `16a6852` (E2E `T4-S22-09`), and `d484d90` (red-team NB3: backtick splitting in `extract_paths_from_shell_cmd`), verified on frozen `607ab60`.
  - **Files:** `crates/aice-telemetry/src/{analyze_transcript_shell.rs (238L), analyze_transcript_shell_lex.rs (162L, new heap-stack lexer), lib.rs}`, `crates/aice-telemetry/tests/step22_analyze_subshell.rs` (10 tests).
  - **RED -> GREEN:** `7/9` failed RED before implementation (+ red-team `# $(aice find)` comment test failed RED and fixed). Verified verbatim on the real `HO26 r2` transcript (`aiceToolCalls 21 -> 22 == directOps 22`). GREEN on `607ab60`: `900/900` workspace `--release` + `1/1` `walker_perf` debug, `237/237` E2E (`T4-S22-09`), `41/41` `test_runner_hardening.py`, Suite 3 **`33/33` CLI & `33/33` MCP Parity OK** (`0` `FAIL_RUNNER`), Suite 4 **`20/20` CLI & `20/20` MCP Parity OK**, independent `auditor` `VERDICT: PASS` (incl. live NB3 backtick probe on release binary `3a664200...`).
