# Step 32_03: Monitor UI Subset Clarity, Open-Only Breakdown & Tab Logs Badge Fix

- **Type:** Child (Parent: 32)
- **SSOT Target:** `SPEC.md` (Zero-Hiding Monitor UI, Honest KPI Subset Semantics, Complete Log Badge Parity)
- **Files Changed (Disjoint Ownership):**
  - `tools/aice-monitor/web/index.html`
  - `tools/aice-monitor/web/app.js`
  - `tools/aice-monitor/tests/e2e_playwright.py`
  - `steps/32_03_monitor_ui_subset_clarity_and_badges.md`
- **TDD (No Mocking Data):**
  - **RED observed before fixes:**
    - `python3 tools/aice-monitor/tests/e2e_playwright.py --check-static-only` failed RED (`AssertionError: Missing required DOM id='kpi-regressed-sub' in index.html`).
    - Isolated Chromium Playwright check against unfixed release `aice-monitor` on `127.0.0.1:3165` with real `~/.aice/telemetry/` copy observed all 3 bugs live: `#kpi-open-sub` rendered all-status `'33 err (638 hits) · 28 silent (5,796 hits) · 0 manual'` under Open `14`, `#kpi-regressed` rendered `'Regressed / 12 / Reopened after being solved'` without subset context, `#tab-regressed-count` rendered `'12!'` with generic `title='Regressed problems'`, and `check_step32_subset_clarity_and_badges` failed RED (`M2 BUG: #kpi-regressed label must explicitly indicate subset of Open, got 'Regressed'`).
  - **GREEN verified after fixes:**
    - **M2 (`index.html` + `app.js`):** `#kpi-regressed` label explicitly reads `Regressed (Subset of Open)` with dynamic `#kpi-regressed-sub` rendering `${regressed} of ${open} open · reopened after solve`; `#tab-regressed-count` renders concise subset alert `incl. ${regressed}!` with exact `title` and `aria-label` `${regressed} of ${open} open patterns regressed after solve` (and hides with `0 of ${open} open patterns regressed after solve` when `regressed === 0`); `#tab-open-count` sets `title` / `aria-label` `${open} open patterns (includes ${regressed} regressed)` when `regressed > 0`.
    - **M2b (`app.js`):** Added `formatOpenBreakdown` and wired `renderProblemsCounts(counts, problems)` so `#kpi-open-sub` computes exact open-only `openErr` (`hits`), `openSilent` (`hits`), and `openManual` (`hits`, when `> 0`) directly from open rows whenever `problems` contains the full open set (`openProblems.length === open` and no row-narrower excluding open items); under `status=solved` OR any row-narrower (`kind`, `category`, `regressed`, `repeating`, `q`), renders truthful open-only subset `${Math.max(0, open - regressed)} active · ${regressed} regressed` so all-status totals never leak into the Open KPI card; added `#kpi-solved-sub` displaying `of ${open + solved} total · auto-reopens on recurrence` alongside the all-status `Grouped view` banner.
    - **M3 (`app.js`):** Guarded `window.AiceMonitorLogs.updateTabBadge(...)` inside `renderHistoryCoverage` behind `isUnfilteredForLogsBadge` (`!f.project && !f.version && f.window === "all" && f.kind === "all" && !f.category && !f.surface && !f.operation && !f.agent && !f.q.trim()`) so Tab 1 filters never overwrite `#tab-logs-count` with a hybrid global+filtered count.
    - **Static & Rust Gates:**
      - `python3 tools/aice-monitor/tests/e2e_playwright.py --check-static-only`: PASS (`0 innerHTML`, `0 .style.`, `0 external URLs`, `node --check` OK on `app.js` + `logs.js`, all 5 required DOM hook IDs present).
      - `cargo clippy --manifest-path tools/aice-monitor/Cargo.toml --all-targets -- -D warnings`: PASS (`0` warnings).
      - `cargo test --manifest-path tools/aice-monitor/Cargo.toml --release`: PASS (`26 passed, 0 failed`: `1` unit + `11` `http_server_tests` + `5` `step29_monitor_fixes` + `5` `step30_monitor_truth` + `4` `step31_complete_log`).
- **BDD / HEBAR (No Mocking Data):**
  - Full Playwright E2E run (`uv run --with playwright==1.62.0 python3 tools/aice-monitor/tests/e2e_playwright.py --url http://127.0.0.1:3165 --screenshots-dir ... --test-mutations`) against isolated release `aice-monitor` serving a temporary copy of real host `~/.aice/telemetry/`: PASS (`0` console errors, `0` page errors, `0` HTTP 4xx/5xx responses, `0` horizontal overflow at `1440x900` and `900x900`).
  - `check_step32_subset_clarity_and_badges` verified live on real telemetry (`open=14 [3 err / 11 silent / 0 manual]`, `regressed=12 of 14 open`, `status=solved` & `kind=silent_pattern` open-only fallback `2 active · 12 regressed`, `#tab-logs-count` stable across `version`, `window=24h`, `kind=silent_pattern`, `category=cli_output_spill` before Tab 2 loads).
  - Additional isolated adversarial boundary verification on `127.0.0.1:3166` passed all 4 edge cases:
    1. `regressed === 0, open > 0`: `0 of 2 open · reopened after solve`, badge hidden with exact `title`/`aria-label`.
    2. `openManual > 0`: `2 err (3 hits) · 0 silent · 1 manual (1 hits)` reconciled to `open`.
    3. `q` search filter: `#tab-logs-count` unmutated AND `#kpi-open-sub` cleanly falls back to `3 active · 0 regressed`.
    4. `open === 0, all solved`: `0 err · 0 silent | 0 of 0 open · reopened after solve | of 3 total · auto-reopens on recurrence`.
- **Visual Proof (No Mocking Data):**
  - Inspected `before_unfixed_1440x900.png` vs verified `monitor_problems_1440x900.png`, `monitor_problems_900x900.png`, and `monitor_logs_1440x900.png` via `read_file`:
    - Topbar shows `Problems & Patterns [14] [incl. 12!]` with crisp alignment and zero overflow at both `1440x900` and `900x900`.
    - `OPEN PATTERNS (GROUPED)` displays `14` with open-only `3 err (65 hits) · 11 silent (1,532 hits)` (`2,006 hits` at 100% indexed).
    - `REGRESSED (SUBSET OF OPEN)` displays `12` with `12 of 14 open · reopened after solve`.
    - `SOLVED` displays `47` with `of 61 total · auto-reopens on recurrence`, matching the `Grouped view: 61 patterns` banner directly beneath.
- **Adversarial Honesty / Disproof & Limitations:**
  - **What failed/was caught during testing:**
    1. Initial M2b test fetched `/api/problems` separately via `urllib` after `page.goto()` while detached background transcript backfill was still progressing (`1,532` vs `1,535` hits); fixed the test to capture the exact `/api/problems` JSON response from the browser's own `#btn-refresh` / filter `expect_response` so assertions remain atomic even during live backfill.
    2. Initial M3 test compared `#tab-logs-count` across multiple filter reset cycles while background transcript backfill legitimately added `+11` newly indexed silent events on unfiltered reset (`58,915 -> 58,926`); tightened the test to snapshot `#tab-logs-count` immediately before each filter transition and assert strict invariance under every filter (`version`, `window`, `kind`, `category`, `q`).
    3. Caught a subtle M2b design trap before implementation: row-narrowing filters besides `status=solved` (`kind=silent_pattern`, `category`, `regressed`, `repeating`, `q`) also drop open rows from `data.problems` while `counts.open` remains scope-wide; gated `formatOpenBreakdown` on `!hasRowNarrowerExcludingOpen && openProblems.length === open` with the `active · regressed` fallback for all narrowed states.
  - **Remaining sim-vs-real parity gap:** This child step tested against an isolated release binary on `127.0.0.1:3165–3166` with a copy of live `~/.aice/telemetry/` (zero writes to `127.0.0.1:3131` or `~/.aice/telemetry/`); live host service rollout (`v0.9.65`) and `M1`/`M4` telemetry backend fixes are owned by sibling workers and the release step.
  - **What is still NOT proven:** On a cold bookmark load directly into a filtered Tab 1 URL (e.g. `/?version=0.9.64`) before ever loading unfiltered Tab 1 or clicking Tab 2, `#tab-logs-count` intentionally stays in its loading placeholder `…` rather than fabricating a hybrid count until filters are cleared or Tab 2 is opened.
- **Verified Result:** ✅ Verified (Static checks PASS; `cargo clippy` 0 warnings; `cargo test --release` 26/26 PASS; isolated Playwright E2E `--test-mutations` PASS with 12 screenshots + 4 adversarial boundary cases PASS; 0 console/page/HTTP/overflow errors).
