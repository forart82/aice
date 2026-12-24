# Step 34_02: Batch-Read Nearest-Ancestor Suggestions, HTML `<style>` Explicit Slice Preservation & Same-Turn Parallel Cap Cue

- **Type:** Child (Parent: 34)
- **SSOT Target:** `SPEC.md` §§1, 2 (Rules 04, 05, 11 — missing-path `Did you mean:` ancestor recovery, lossless explicit `:Lstart-Lend` slice delivery, and same-turn parallel inline-cap continuation UX)
- **TDD (No Mocking Data):**
  - `crates/aice-batch-read/tests/step34_batch_read_fixes.rs` (`3/3` Red -> Green -> Refactor real-workspace & adversarial tests):
    1. **Fix #1 (`s34_01_nearest_ancestor_did_you_mean_and_security_gates` — `#39` Problem #4 `file_read_path_not_found`):**
       - `crates/aice-batch-read/src/target_suggest.rs` (`279L`): replaces immediate `abs_target.parent()?` bailout with a strict lexical + `is_path_contained` top-down walk from the containing base root (`project_root` / `allowed_read_roots`), rejecting any symlink along the prefix or child entry, collecting all missing segments (`["listings", "en-US"]`), scanning depth-1 ancestor entries plus bounded depth-2 subdir entries (`MAX_SUBDIR_SCANS = 16`, `MAX_DEPTH2_ENTRIES = 128`, only when `ancestor != base_root`), and ranking candidates with strict multi-level token/exact/prefix/fuzzy thresholds while preserving `MIN_SUGGEST_SCORE = 0.25`, `.gitignore` exclusion, hidden-entry rules, and 1-level sibling behavior (`crates/apb-l10n` -> `crates/apb-l10n-media`).
       - Preserves `File not found:` prefix in `crates/aice-batch-read/src/matcher.rs` and `Target path does not exist:` in `crates/aice-batch-read/src/search_validate.rs`.
       - Verified on `docs/play-store/listings/en-US/` (with/without trailing slash, 3-level nested, `read` / `search` / `find`): suggests `docs/play-store/upload-pack/en-US` and `docs/play-store/store-listings-all-12-locales.md`, excluding `screenshots`, gitignored `ignored-listings.md` / `ignored-pack/`, child symlink `listings-symlink.md`, and unrelated locales (`de-DE`, `fr-FR`, `ja-JP`).
    2. **Fix #2 (`s34_02_html_style_and_script_explicit_line_ranges_preserve_verbatim_lines` — `#39` Problem #3 Bonus Finding):**
       - Root cause: `tree-sitter-html` parses CSS/JS/text lines inside `<style>`/`<script>` as top-level `text` nodes with zero parse errors; `decompile_html` (`aice-aice-ir`) drops top-level `text` and unconditionally emits an empty `AiceItem::Component { name: "Page", layout: [] }`, which printed `pub component Page:\n  pass` (`23B`, trivially passing the `<= 0.85x` emit gate and destroying 300 CSS lines!). Similarly `aice_project.rs` fell through `_ => if is >= args.start_line` on whole-document `Component`/`Data` items.
       - Fix strictly inside `crates/aice-batch-read/src/`:
         - `transpile.rs` (`279L`): explicit non-symbol slices (`req.sym_hint.is_none()`) for `LanguageId::Html | LanguageId::Xml | LanguageId::Twig` deliver verbatim native slice lines directly (`#r05` lossless guarantee, authentic disk lines for cap continuation, zero `balance_closers_for_lang` corruption on markup).
         - `transpile_helpers.rs` (`283L`) & `transpile.rs`: adds `module_is_empty_stub` guard rejecting empty `Component`/`Data` stubs on non-empty source in both `parse_clean_module` and `transpile_full_aice_detailed`.
         - `aice_project.rs` (`232L`): blocks untrimmed projection of oversized `AiceItem::Component(_)` / `AiceItem::Data(_)` items extending past `args.end_line`.
       - Verified on realistic 597-line `DEPLOY_CHECKLIST.html`: `:L251-L320`, `:L251-L550` (MCP capped `<= 8,800 B` + all continuation chunks verbatim through `.deploy-card-550` + CLI `--full` all 300L), straddling `:L545-L570`, top `:L1-L20` (no leak past L20), `<script>` `:L575-L590` (with `"<div>inline-probe</div>"` string literal), regex `:/deploy-card-255/`, tagless `.html` fragment, and XML `:L4-L6`. Negative gates verify compact `small.html`, `DEPLOY_CHECKLIST.html:outline`, and `>300L` auto-outline still work cleanly.
    3. **Fix #3 (`s34_03_parallel_cap_footer_explicit_same_turn_cue_and_compat` — `#39` Problem #3 UX Clarity):**
       - `crates/aice-batch-read/src/inline_cap_footer.rs` (`285L`): updates multi-chunk cap footer to `// ... [capped at inline limit; batch ALL in SAME turn; next: <path>:L<s1>-L<e1><suffix> | parallel: <rest><full_opt>]`, explicitly signaling same-turn parallel batching while preserving exact backward-compatible `next: <path>:L`, ` | parallel: <path>:L`, `:outline`, and `, or pass --full]` substrings (and keeping 1-remaining-chunk footers free of `| parallel:` / `SAME turn`).
- **BDD / HEBAR (No Mocking Data):**
  - Isolated release-binary CLI probe (`HOME` & `AICE_TELEMETRY_DIR` in `/tmp`, `ANTIGRAVITY_AGENT=1`) verified live on real temp workspace:
    - `aice read docs/play-store/listings/en-US/` -> `rc=1`, `File not found: docs/play-store/listings/en-US/. Did you mean: docs/play-store/upload-pack/en-US, docs/play-store/store-listings-all-12-locales.md`
    - `aice read foo/bar/zzz_nonexistent_xyz/` -> `rc=1`, `File not found: foo/bar/zzz_nonexistent_xyz/` (0 `Did you mean:`)
    - `aice read docs/link-store/listings/en-US/` -> `rc=1`, `File not found: docs/link-store/listings/en-US/` (internal symlink blocked)
    - `aice read DEPLOY_CHECKLIST.html:L251-L550` -> `rc=0`, `8,775 B` (`<= 8,800 B`), verbatim CSS lines + `batch ALL in SAME turn; next: DEPLOY_CHECKLIST.html:L357-L462 | parallel: DEPLOY_CHECKLIST.html:L463-L550`
    - `aice read DEPLOY_CHECKLIST.html:outline` -> `rc=0`, `section#preflight` outline intact
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Hostile Controls Verified:**
    - Unrelated garbage paths (`foo/bar/zzz_nonexistent_xyz/`, `docs/play-store/zzz_nonexistent/qqq_missing/`, `crates/nonexistent_parent/child/`) emit ZERO `Did you mean:` noise in both `read` and `search`.
    - Outside-root `..` traversals (`../outside_secret/...`, `docs/play-store/../../../outside_secret/...`) and internal/external symlinks (`docs/link-store/...`, `docs/escape-store/...`, child symlink `listings-symlink.md`) are strictly blocked with zero external filename leakage.
    - Absent locale `docs/play-store/listings/ko-KR/` suggests only `store-listings-all-12-locales.md` (zero unrelated locale leakage).
    - `step32_core_fixes` (`5/5`) and `step33_e2e_integration` (`3/3`) pass unmodified without touching `crates/aice-cli/**`.
  - **Remaining Limitations & What Is NOT Proven:**
    - `target_suggest.rs` depth-2 ancestor scan is bounded (`ancestor != base_root`, max `16` subdirs / `128` entries) for sub-millisecond latency; missing targets buried `>= 3` levels deeper inside a different subtree (e.g. `docs/play-store/a/b/c/en-US`) or inside subdirs of `project_root` when the top-level directory itself is misspelled will only match depth-1/depth-2 entries of the nearest existing ancestor.
    - Underlying `crates/aice-aice-ir/src/decompile/{web_html_css.rs,twig.rs,xml_fmt.rs}` was intentionally left untouched (strict Child 34_02 scope: `crates/aice-batch-read/**` only); any external direct consumer of `aice-aice-ir` outside `aice-batch-read` calling `to_aice` on bare CSS/text parsed as HTML would still get an empty `Component { layout: [] }`.
    - Explicit `:Lstart-Lend` slices on HTML/XML/Twig now always return `1.00x` verbatim native lines (prioritizing `#r05` lossless edit fidelity over HTML IR compression on line ranges); whole-file HTML reads and `:outline` remain unaffected.
    - Full workspace `cargo test --workspace`, `tests/e2e/`, and live rollout sweep belong to Phase 3/4 (NOT RUN in Child 34_02).
- **Verified Result:**
  - `python3 tools/check_line_limits.py`: **PASS** (`686 files checked, max 300 lines`; touched src: `target_suggest.rs` `279L`, `transpile.rs` `279L`, `transpile_helpers.rs` `283L`, `aice_project.rs` `232L`, `inline_cap_footer.rs` `285L`).
  - `CARGO_TARGET_DIR=/tmp/s34_read cargo clippy -p aice-batch-read --all-targets --offline -- -D warnings -W dead_code -W unreachable_pub`: **0 warnings**.
  - `CARGO_TARGET_DIR=/tmp/s34_read cargo test -p aice-batch-read --release --offline`: **125 passed, 0 failed** across 24 test binaries/doctests (incl. `step34_batch_read_fixes` `3/3`, `step33_batch_read_fixes` `7/7`).
  - `CARGO_TARGET_DIR=/tmp/s34_read cargo test -p aice-cli --release --offline --test step32_core_fixes --test step33_e2e_integration`: **8 passed, 0 failed** (`5/5` + `3/3`).
  - Isolated `/tmp/s34_read` removed; `git status` clean after commit.
