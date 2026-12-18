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
  - **Confounder & Causal Attribution Disclosure:** Because `22_05` brings AICE rule cards up to workflow-coaching parity with `NATIVE_COACHED_RULES_MD`, any live `ΔQ` gain vs uncoached `gemini_native` combines tool + coaching effects; **only** `ΔMed Q` / `Cost/Pass` / `ΔTurns` vs `gemini_native_coached` isolates AICE's net-of-coaching value and MUST be highlighted prominently in `22_07`.
  - Removing `[ir:read-only]` phrasing relies on `22_02` (selective `<= 0.85x` IR) and `22_03` (Tier-9 IR search matching) to ensure LLMs do not suffer elevated IR-in-replace rejections (`aice_lower.rs:77`); monitor `Native-only write rejected AICE IR` error counts live in `22_07`.
- **Verified Result:** `Planned / In Progress` — specification authored at `42b5fa1`; not yet implemented or tested.
