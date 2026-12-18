# Step 22_05: Turn-First Workflow Parity in `rules_markdown.rs`
- **Type:** Child (Parent: 22)
- **SSOT Target:** `SPEC.md` §§1–4 (Rule 1 Turn-First — closing the coaching gap vs `NATIVE_COACHED_RULES_MD`, Rule 2 exact 6+6 MCP keys & 14 CLI commands, Rule 5 opt-in idioms)
- **Owner / Scope:** `gov-rules` (`crates/aice-governance/**`)
- **Concrete Implementation Targets (Verified at `42b5fa1`):**
  1. **Upgrade All 4 Rule Cards in `crates/aice-governance/src/rules_markdown.rs:12-70`:**
     - Targets: `MANDATORY_AGENT_RULES_CLI_MARKDOWN` (`:12-22`), `MANDATORY_AGENT_RULES_MCP_MARKDOWN` (`:24-34`), `MANDATORY_AGENT_RULES_MARKDOWN` (`:44-54`), and `ALWAYS_ON_AICE_RULE_FILE` (`:56-70`).
     - **Turn-First Workflow Parity with `NATIVE_COACHED_RULES_MD` (`benchmarks/runner/arms.py:50-54`):**
       - Instruct reading all needed targets/ranges upfront in parallel in one turn with zero redundant re-reads of already-read files.
       - Instruct planning related multi-file edits upfront and applying minimal, surgical edits cleanly before running verification.
       - Instruct issuing parallel `aice_splice` calls (MCP) or batched heredoc `aice splice << 'EOF'` calls (CLI) for `5+` files (and 1 batched call for `2–4` files) before running `aice verify "<test_cmd>"`.
     - **Remove Alarmist `[ir:read-only]` Phrasing:**
       - Drop the anxiety-inducing `[ir:read-only]/opt-in idioms: no IR in splice` phrasing that nudged LLMs toward paranoid `--raw` re-reads (observed in Step 19–20 `HO23`/`HO26`), while still cleanly stating native edits on splice and keeping exact MCP argument keys (`path`, `paths`, `search`, `glob`, `lines`, `symbol`, `filePath`, `code`) unambiguous so LLMs never hallucinate `"f"`, `filesOnly`, `full:true`, or `depth:`.
     - **Strict Token & Byte Budgets:**
       - ALL 4 rule cards MUST stay strictly `<= 300` estimated tokens (`estimate_markdown_tokens` / `MAX_BASE_RULES_TOKENS`) AND `<= 300` exact `cl100k_base` BPE tokens.
       - `MANDATORY_AGENT_RULES_MARKDOWN` and `ALWAYS_ON_AICE_RULE_FILE` MUST stay strictly `<= 900` bytes (`crates/aice-governance/tests/rules_and_agents.rs:170`).
       - Preserve host-agnostic universality (zero `call_mcp_tool`, zero `ServerName:"aice"`, zero `mcp/aice/*.json`, zero `{find:true}`, zero `--stdin`) and preserve binary/external fallback (`Binary (.png/.pdf) or outside (../): use native read_file.`), `no native/`, and `aice agents hook`.
     - **Lockstep Test Reconciliation:** Update stale literal substring assertions in `crates/aice-governance/tests/m1_governance_hooks.rs:421-445` (specifically line `442` `assert!(doc.contains("[ir:read-only]"))` and any changed batching phrasing) without weakening safety, schema, or size gates.
- **TDD (No Mocking Data):**
  - Author adversarial tests in `crates/aice-governance/tests/step22_gov_rules.rs` (plus exact `cl100k_base` BPE verification where `bpe-openai` is available or via workspace integration test):
    1. **Budget gates:** Assert all 4 constants have `estimate_markdown_tokens(doc) <= 300`, exact `cl100k_base <= 300` (verified in `aice-telemetry` or `aice-pipeline` test), and `MANDATORY_AGENT_RULES_MARKDOWN.len() <= 900` & `ALWAYS_ON_AICE_RULE_FILE.len() <= 900`.
    2. **Turn-First workflow parity assertions:** Assert all 4 cards encode upfront parallel read without redundant re-reads, upfront multi-file edit planning, `5+` file parallel/batched splice before verification, and exact MCP keys (`path`, `paths`, `filePath`, `code`) / CLI `aice verify "<test_cmd>"`.
    3. **Negative gates:** Assert NONE of the 4 cards contain alarmist `[ir:read-only]`, retired keys (`"f"`, `filesOnly`, `full:true`, `depth:`, `--stdin`, `{find:true}`), or Antigravity-only host leaks (`call_mcp_tool`, `ServerName:"aice"`, `mcp/aice/*.json`).
    4. **Idempotent `rules_sync` round-trip:** Inject/refresh/strip real `AGENTS.md` (small and `> 22 KB` already-directived) using updated rule cards; verify zero duplicate markers and version extraction parity.
- **BDD / HEBAR (No Mocking Data):**
  - `cargo test -p aice-governance --release`, `python3 tools/check_line_limits.py` (`rules_markdown.rs <= 300L`), strict Clippy, `benchmarks/runner/test_runner_hardening.py` (rule-card provisioning parity), and Step `22_07` live 5-arm comparison against `gemini_native_coached`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **Confounder & Causal Attribution Disclosure:** Because `22_05` brings AICE rule cards up to Turn-First workflow parity with `NATIVE_COACHED_RULES_MD`, live gains vs uncoached `gemini_native` combine tool + coaching effects. Isolating AICE net of coaching (`vs gemini_native_coached` on `607ab60`): CLI achieves statistically significant **`+14.1%` ΔMed Q (`p=0.0215`, `Cost/Pass 147.3K vs 169.6K`)** on `HO16–HO26` and **`+16.5%` (`p=0.0005`)** on `HO01–HO15 + RW01–RW05`; MCP achieves **`+5.9%` (`p=0.1709`, n.s., `Cost/Pass 155.8K vs 169.6K`)** on `HO16–HO26` and **`+11.2%` (`p=0.0264`)** on `HO01–HO15 + RW01–RW05`.
  - **Zero IR-in-replace regression, residual MCP arg slips:** Removing `[ir:read-only]` produced `0` `Native-only write rejected AICE IR` errors across all `165` Suite 3 + `100` Suite 4 runs, but MCP still recorded `6` LLM schema-key hallucinations on Suite 3 (`3x` `ServerName`/`ToolName` inside `Arguments`, `3x` `raw` on `aice_read`) and `2` on Suite 4 (`HO13`).
  - **Tight headroom:** `ALWAYS_ON_AICE_RULE_FILE` is `840 B` (`297/300` est tokens, `270/300` exact `cl100k_base` BPE tokens), leaving only `3` est tokens of headroom.
- **Verified Result:** `✅ Verified` — Landed in `9c5cf18` (`1fd2337`), `16a6852` (E2E `T4-S22-08`), and `d484d90` (closing red-team #22 Disproof #2 by asserting exact `aice_telemetry::count_cl100k(doc) <= 300` across ALL 4 cards in `cli_and_mcp_adversarial.rs`), verified on frozen `607ab60`.
  - **Files:** `crates/aice-governance/src/rules_markdown.rs (242L)`, `crates/aice-governance/tests/{step22_gov_rules.rs (7 tests), m1_governance_hooks.rs}`, `crates/aice-cli/tests/cli_and_mcp_adversarial.rs`.
  - **Measured Card Sizes (bytes / est / exact `cl100k_base`):** `cli` `782 / 279 / 254`, `mcp` `819 / 298 / 265`, `both` `793 / 283 / 258`, `always_on` `840 / 297 / 270` (all `<= 900 B`, `<= 300` est, `<= 300` exact `cl100k_base`). `CANONICAL_MCP_TOOLS_JSON` untouched (`659 B` byte-exact `6+6`).
  - **RED -> GREEN:** `4/7` failed RED before implementation (no `Turn-First:` line, `[ir:read-only]` present, sync round-trip missing new text). GREEN on `607ab60`: `900/900` workspace `--release` + `1/1` `walker_perf` debug, `237/237` E2E (`T4-S22-08`), `41/41` `test_runner_hardening.py`, independent `auditor` `VERDICT: PASS`.
