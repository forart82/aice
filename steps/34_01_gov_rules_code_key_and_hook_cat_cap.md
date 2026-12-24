# Step 34_01: Governance `GLOBAL_GEMINI_RULES_MARKDOWN` `code:` Key & Hook `cat`/`nl` `--full` Spill Fix

- **Type:** Child (Parent: 34)
- **SSOT Target:** `SPEC.md` §§1, 2 (Rules `#r01`, `#r02`, `#r10`, `#r11`, `#r12` — explicit MCP `aice_splice` `code:` argument naming in `~/.gemini/GEMINI.md` within `<= 300` exact `cl100k_base` BPE tokens, and zero-spill `PreToolUse` shell `cat`/`nl` routing honoring `>300L` auto-outline & `8,800 B` coding-agent terminal cap)
- **TDD (No Mocking Data):**
  - `crates/aice-governance/tests/step34_governance_fixes.rs` — Red -> Green -> Refactor real-data + hostile adversarial suite (`3` comprehensive tests, zero mocked production logic):
    1. **Fix #1 (P1 — `#39` Problems #5 & #6 Prompt Root Cause — `crates/aice-governance/src/rules_markdown.rs:L43,L47`):**
       - Updated `GLOBAL_GEMINI_RULES_MARKDOWN` `- Splice:` bullet (`L47`) from `(=== f ===\n<<<\nold\n===\nnew\n>>>, ...)` to `({code:"=== f ===\n<<<\nold\n===\nnew\n>>>"}, ...)` so the MCP `aice_splice` argument key `code:` is explicitly named alongside the heredoc syntax (matching `MANDATORY_AGENT_RULES_MCP_MARKDOWN`, `MANDATORY_AGENT_RULES_MARKDOWN`, `ALWAYS_ON_AICE_RULE_FILE`, and `hook_rt.rs` deny hints, eliminating agent guessing of `"ops"` / `"diff"`).
       - Tightened duplicate `(no aice.config.json)` phrasing on `L43` to `(no config)` (keeping `aice.config.json {"enabled": false}` right beside it) so `GLOBAL_GEMINI_RULES_MARKDOWN` stays strictly within `MAX_BASE_RULES_TOKENS` (`270` exact `cl100k_base` BPE tokens, `298` estimated tokens, `874` bytes).
       - **RED observed before fix:** `s34_01_global_gemini_rule_card_names_splice_code_key_within_budget` failed: `GLOBAL_GEMINI_RULES_MARKDOWN - Splice: bullet must name code: key`.
       - **GREEN:** All 4 MCP-bearing rule cards explicitly name `code:` on their `- Splice` bullet; ALL 5 rule cards (`global_gemini`, `cli`, `mcp`, `both`, `always_on`) pass both `estimate_markdown_tokens <= 300` and exact `cl100k_base` BPE `<= 300` (`270`, `273`, `264`, `264`, `276`); real temp-HOME `setup_agents` / `remove_agents` round-trip preserves user notes verbatim.
    2. **Fix #2 (P1 — `#40` `#r10 × #r11` Hook `cat` Spill Bug — `crates/aice-governance/src/hook_rt_translate.rs:L220`):**
       - Dropped forced `--full` on the `"cat" | "nl"` rewrite arm in `translate_single_cmd` (`L220`): `Some(format!("{base} read {}{wsfx}", q_ops.join(" ")))` instead of `{base} read --full ...`.
       - Because `AICE_HOOK_ROUTED=1` activates coding-agent mode in `crates/aice-batch-read/src/budget.rs:L24`, omitting `--full` lets `aice read` apply `>300L` auto-outline and the `8,800 B` coding-agent cap instead of dumping `>21 KB` raw files into agent terminals.
       - Updated in-scope unit assertions in `crates/aice-governance/tests/m1_governance_hooks.rs` (`L532-L536`, `L833-L838`) and `crates/aice-governance/tests/step33_governance_fixes.rs` (`L319-L322`) to expect `AICE_HOOK_ROUTED=1 aice read ...` without `--full`.
       - **RED observed before fix:** `s34_02_hook_cat_and_nl_rewrites_drop_forced_full_to_prevent_terminal_spill` failed on 500-line `src/huge.rs`: `left: "AICE_HOOK_ROUTED=1 aice read --full src/huge.rs"`, `right: "AICE_HOOK_ROUTED=1 aice read src/huge.rs"`.
       - **GREEN:** Plain, multi-file, `-n`/`--number`, `nl`, subshell `(cat ...)`, `sh -c`, `FOO=1 sh -c`, `cd && cat`, chained `(cd sub && cat) && cat`, `cat && rm`, `2>/dev/null`, and `2><ext>` rewrites across `mode=cli` & `mode=both` (both AGY & Claude payloads) omit `--full` cleanly.
- **BDD / HEBAR (No Mocking Data):**
  - Built release `aice` binary into isolated `/tmp/s34_gov/release/aice` and executed live end-to-end `aice agents hook --hook=active` -> `sh -c <rewritten_cmd>` inside a temp workspace with isolated `HOME` & `AICE_TELEMETRY_DIR` (live host `~/.aice/telemetry` untouched):
    - 500-line `src/huge.rs` (`26,392 B` raw): old forced `--full` spilled **`26,430 B`**; fixed `cat src/huge.rs` -> `AICE_HOOK_ROUTED=1 aice read src/huge.rs` auto-outlined cleanly to **`5,153 B`** (`<= 8,800 B`, `-80.5%`).
    - 200-line wide `src/wide.rs` (`18,800 B` raw, below `>300L` auto-outline threshold): fixed `cat src/wide.rs` -> `AICE_HOOK_ROUTED=1 aice read src/wide.rs` capped cleanly to **`8,780 B`** (`<= 8,800 B`).
    - Small 1-line `src/small.rs`: `cat src/small.rs` returned full source (`66 B`).
    - Ranged `cat src/huge.rs | head -n 100` -> `AICE_HOOK_ROUTED=1 aice read src/huge.rs:L1-L100` (`5,230 B`, `fn_001..fn_100`); `tail -n 81 src/huge.rs` -> `AICE_HOOK_ROUTED=1 aice read --full src/huge.rs | tail -n 81` (`4,293 B`, ending with `fn_500`).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Hostile Negative Gates Proven:**
    1. `GLOBAL_GEMINI_RULES_MARKDOWN` does not advertise bogus/retired keys (`"ops"`, `ops:`, `"patch"`, `Gate:`, `--stdin`), preserves all existing opt-out/swarm/chaining/`Read:`/`Splice:` directives, and fits strictly within `<= 300` exact `cl100k_base` BPE tokens (`270`) and `<= 300` estimated tokens (`298`).
    2. Ranged `head -n 100`, `cat | head -n 100`, `sed -n '1,100p'`, `sed -n '50,200p'`, `tail -n 81`, `cat | tail -n 81`, and `cat | grep` rewrites remain intact; `<= 80L` slices, `cat | jq`, `cat -A`, external stdout redirects `cat > /tmp/...`, and pure `rm` across `cli`/`mcp`/`both` still pass through cleanly.
    3. `mode=mcp` (with real `mcp_config.json`) still hard-denies plain `cat src/huge.rs`; all governed shell writes and substitution bypasses (`cat >`, `cat >>`, `echo >`, `tee`, `sed -i`, `rm >`, `rm && sed -i`, `echo $(cat ...)`, `python3` write, `cp`, `mv`) still hard-deny across `cli` and `mcp` for both AGY and Claude payloads.
  - **Disproof & Remaining Limitations (NOT proven in Child `34_01`):**
    1. **Out-of-scope legacy tests requiring Phase 3 reconciliation** (outside Child `34_01`'s strict `crates/aice-governance/**` scope — these still assert pre-Step-34 `aice read --full` on `cat` rewrites):
       - `crates/aice-cli/tests/step08_adoption_hooks.rs:L569,L699,L801,L836,L855,L895`
       - `crates/aice-cli/tests/step20_hooks_rust.rs:L172`
       - `crates/aice-cli/tests/step28_read_and_hook_passthrough.rs:L182` *(keep `L180` `tail -n 81` unchanged)*
       - `crates/aice-cli/tests/step29_write_and_hooks.rs:L654`
       - `tests/e2e/suites/tier4_step28.py:L218` *(keep `L217` `tail -n 81` unchanged)*
       - `tests/e2e/suites/tier4_turn_first_v0960.py:L1275,L1279`
       *(Verified `benchmarks/runner/test_runner_hardening.py:L774-L777` only asserts `"AICE_HOOK_ROUTED=1 aice read"` without `--full`, so no break there.)*
    2. **Large `tail -n N` (`N > 80`, e.g. `tail -n 300 src/huge.rs`) still uses `--full | tail -n N`:** `hook_rt_translate.rs:L230` intentionally retains `--full` when piping into `tail -n N` because `aice read` has no negative-line tail selector (dropping `--full` would pipe an auto-outline or capped prefix into `tail`, returning wrong lines). On a 500-line file, `tail -n 300` outputs `15,900 B` (`> 8,800 B`).
    3. **Live host `~/.gemini/GEMINI.md` rollout & real LLM behavioral A/B:** Not executed in Child `34_01` — installing the updated binary + syncing `~/.gemini/GEMINI.md` and verifying live LLM turn/error reduction belong to Phase 3/4 release rollout.
- **Verified Result:** **✅ Verified (`2026-12-24`, fresh post-final-edit):**
  - **RED before production edits:** `step34_governance_fixes` **1 passed, 2 failed** (`s34_01` failed missing `code:` on `- Splice:`, `s34_02` failed `aice read --full src/huge.rs` vs `aice read src/huge.rs`).
  - **GREEN after final edit (`CARGO_TARGET_DIR=/tmp/s34_gov`, cleaned up after verification):**
    - `python3 tools/check_line_limits.py`: **PASS** (`686` files checked, max `300` lines; `rules_markdown.rs` `256L`, `hook_rt_translate.rs` `297L`).
    - `CARGO_TARGET_DIR=/tmp/s34_gov cargo clippy -p aice-governance --all-targets --offline -- -D warnings -W dead_code -W unreachable_pub`: **0 warnings, 0 errors**.
    - `CARGO_TARGET_DIR=/tmp/s34_gov cargo test -p aice-governance --release --offline`: **79 passed, 0 failed, 0 ignored** across all 16 test binaries (including `step34_governance_fixes`: 3/3, `m1_governance_hooks`: 7/7, `step25_global_gemini`: 4/4, `step28_swarm_hooks_and_rules`: 5/5, `step33_governance_fixes`: 4/4).
    - Exact `cl100k_base` BPE rule-card gates (`aice-cli` `step32_core_fixes::s32_05_c5`, `step26_doctor_gemini::rule_cards`, `step31_core_fixes::s31_09`): **3/3 passed** (`global_gemini=270`, `cli=273`, `mcp=264`, `both=264`, `always_on=276`, all `<= 300` exact BPE and `<= 298` est tokens).
    - Live BDD binary probe: `500L` `cat src/huge.rs` reduced from `26,430 B` (`--full` spill) to `5,153 B` (auto-outlined); `200L` `cat src/wide.rs` capped from `18,800 B` to `8,780 B` (`<= 8,800 B`).
