# Step 20_06: Priority-Tiered Error Preservation & Overflow Spill in `aice verify` (Rule 11)
- **Type:** Child (Parent: 20)
- **SSOT Target:** `SPEC.md` §§1–2 (Rule 11: trim passing noise, preserve errors with 3-tier priority compaction inside `8 KB` cap, `2 MiB` RAM capture cap, `60s` idle kill, and loud `$TMPDIR` overflow spill when pure errors exceed `8 KB` / `2 MiB`)
- **Honest Physical Boundary #1 (Verbatim):**
  - **Rule 11:** `aice verify` 3-tier priority error preservation + loud `$TMPDIR` overflow spill above `8 KB` / `2 MiB`.
- **Scope:**
  - **`crates/aice-cli/src/verify_fmt.rs` (splitting helper `crates/aice-cli/src/verify_fail_compact.rs <= 300L` to preserve Rule 9 `<= 300L` per production file) & `crates/aice-cli/src/cmd_verify.rs`:**
    - **Pass/Fail Noise Parity (`compact_fail`):** Strip compiler command echoes (`g++ ...`, `cc ...`, `rustc ...`), `running N tests` / `Doc-tests` chatter, and Python `unittest` (`... ok`) / PHPUnit passing lines inside `compact_fail` (parity with `compact_pass`).
    - **3-Tier Priority Error Compaction (inside `8 KB` cap):**
      1. **Tier 1 (Noise Strip):** Remove passing/progress/compiler-echo lines; if full stripped failing output fits `<= 8 KB`, emit it losslessly.
      2. **Tier 2 (Stack/Note Compaction):** When Tier 1 exceeds `8 KB`, strip repetitive runtime stack frames (`at node:internal/...`, verbose Rust/Python backtrace frames, duplicate `= note:` / `= help:` lines) while preserving **100%** of error, assertion, panic, compiler diagnostic, and `file:line` signature lines.
      3. **Tier 3 (Loud `$TMPDIR` Overflow Spill):** If pure error signatures alone still exceed `8 KB` OR the raw command stream exceeded the `2 MiB` RAM capture cap (`cmd_verify.rs`), write the full captured stripped failure buffer to a per-UID private directory (`$TMPDIR/aice-verify-<uid>/last-fail.log`, mode `0700` dir / `0600` file, routed cleanly with disk-write audit compliance) and emit a loud explicit banner: `[TRUNCATED: showing N/M error lines (8 KB cap) — full log: <path> or re-run aice verify --raw]` (or `2 MiB RAM cap` banner when capture capped).
    - **Non-Empty Guarantee:** Never return empty output on a non-zero exit code; preserve `60s` idle kill and `aice verify --raw` escape hatch.
    - **Audit Compliance:** Ensure any spill write obeys `tests/integration/anti_bypass_audit.rs` disk-write boundary rules (either via an audited helper in `aice-telemetry` / allowed module or documented audited boundary without weakening anti-bypass checks) and keeps `cmd_verify.rs` as one of strictly `2` `Command::new` files.
- **TDD (No Mocking Data):**
  - **Tier 1 noise-stripping test (real failing output):** Feed realistic `g++` compiler echoes + `cargo test` `running 40 tests` + `unittest` `ok` + PHPUnit passing lines + 3 real failures (`< 8 KB` after stripping) → assert all passing/echo noise stripped and 100% of error lines preserved verbatim with zero truncation banner.
  - **Tier 2 stack-frame stripping test (`20 KB` noise + `50` failing assertions + `30 KB` stack traces):** Assert passing/echo/stack noise stripped, all `50` failing error/assertion/`file:line` signatures preserved inside `<= 8 KB` (proving old `cap_head_tail` middle-error loss is eliminated).
  - **Tier 3 overflow spill test (`25 KB` of unique error signatures & `> 2 MiB` raw stream):**
    - Assert stdout stays strictly `<= 8 KB`, contains loud `[TRUNCATED: showing N/M ...]` banner pointing to `$TMPDIR/aice-verify-<uid>/last-fail.log`, and the spill file exists with `0700`/`0600` permissions containing the full stripped failure log.
    - Negative gate: verify silent mid-error truncation without a `TRUNCATED` banner FAILS the test.
  - **Zero-output nonzero-exit & `--raw` tests:** Real failing command producing `0` bytes (`false` / `exit 7`) still emits explicit `FAIL (exit code 7...)`; `aice verify --raw` returns raw output unmodified.
- **BDD / HEBAR (No Mocking Data):**
  - Execute compiled `aice verify -- <real failing shell/python/cargo command>` for Tier 1, Tier 2, Tier 3 (`> 8 KB` errors), and `> 2 MiB` flood scenarios; verify `$TMPDIR` spill file is readable via `aice read <log>` and passes `tests/e2e/run_e2e.py --tier all` + `anti_bypass_audit`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Physical Cap Boundary (Honest Physical Boundary #1):** Fitting `> 8 KB` of unique error lines into `<= 8 KB` stdout is physically impossible without omitting bytes; similarly, raw streams exceeding `2 MiB` hit the bounded RAM capture limit before compaction. AICE guarantees zero *silent* error loss by prioritizing error signatures first and emitting a loud `$TMPDIR` spill pointer whenever overflow occurs.
  - **Best-Effort Spill Failure Mode:** If `$TMPDIR` is read-only or full, `aice verify` MUST NOT crash or hide the failure exit code — it must still emit the `8 KB` priority errors + loud `TRUNCATED` notice disclosing that spill write failed.
  - **Platform Limit:** Unix `0700`/`0600` spill permissions and `60s` idle kill are verified on Linux; Windows `cmd /C` `aice verify` remains `UNVERIFIED`.
- **Verified Result:** `Pending`
