# Step 22_03: Tier-9 Asymmetric RAM-Only IR-Assisted `<<< old >>>` Hunk Matching
- **Type:** Child (Parent: 22)
- **SSOT Target:** `SPEC.md` §§1–4 (Rule 1 Turn-First, Rule 3 Asymmetric RAM-only IR with native-only writes, Rule 7 unbypassable `SyntaxFirewall`, Rule 9 `<= 300L` modularity & `0` new deps)
- **Owner / Scope:** `splice-bridge` (`crates/aice-batch-write/**`)
- **Concrete Implementation Targets (Verified at `42b5fa1`):**
  1. **Prop #3 — Tier-9 Asymmetric IR-Assisted Search Matching (`crates/aice-batch-write/src/hunk_match.rs:224-235` + new sibling `crates/aice-batch-write/src/hunk_ir.rs <= 300L`):**
     - `crates/aice-batch-write/Cargo.toml` ALREADY depends on `aice-aice-ir` and `aice-ast-engine` (`0` new Cargo dependencies).
     - `crates/aice-batch-write/src/hunk_match.rs` is already at **`300/300` lines** at `42b5fa1` — place Tier-9 logic in a dedicated `crates/aice-batch-write/src/hunk_ir.rs` (`<= 300L`) invoked right after Tier 8 (`find_structural_match` at `hunk_match.rs:224-233`), keeping `hunk_match.rs <= 300L`.
     - **How Tier-9 works (strictly RAM-only, strictly asymmetric):**
       - Only runs when Tiers 1–8 fail to match `<<< old >>>` (`search`) against `scope_lines` (zero cost on exact/contextual/structural native matches).
       - Projects `scope_lines` (and/or enclosing file context mapped back to `scope_lines`) into in-memory RAM-only AICE IR via `aice-ast-engine::EngineRegistry` + `aice-aice-ir::DefaultAiceTranspiler`, tracking exact native disk `(start_line, end_line)` spans for every IR line/block (never touching disk, never creating `.aice` files).
       - Matches the normalized `search` block (supporting IR idioms like `ret `, `fn ...:`, stripped `const auto&` / type sugar, or Python/Go/C++ IR forms) against the projected IR lines.
       - **Strict Uniqueness Gate:** Resolves ONLY when there is a strictly unique match (or uniquely disambiguated by `hint_line`) mapping cleanly to exact native `(start_line, end_line)` bounds; if `>= 2` IR matches exist, FAIL LOUDLY with `format_ambiguous` (`Err(...)`).
       - **Strictly Native Replacement + Unbypassable `SyntaxFirewall`:** Replacement `=== new >>>` (`b.replace`) MUST remain strictly native code — `aice_lower.rs:77` (`reject_aice_ir_if_detected(&b.replace, ...)`) stays untouched and hard-rejects any IR syntax in `replace`. After adapting indentation and splicing the native replacement over `(start_line, end_line)`, run `check_firewall(&next_lines, trailing_nl, env)` so broken syntax NEVER touches disk (Rule 7).
- **TDD (No Mocking Data):**
  - Author hostile adversarial tests in `crates/aice-batch-write/tests/step22_splice_bridge.rs` with real files, real tree-sitter parsers, real `DefaultAiceTranspiler`, and real `DefaultSyntaxFirewall`:
    1. **`HO16` C++ `const auto&` reproducer:** Real C++ file containing `for (const auto& entry : entries)` / `const auto& item = ...`; splice hunk whose `<<< old >>>` omits C++ qualifier noise (matching projected IR) and supplies valid native C++ `=== new >>>` succeeds cleanly and preserves exact surrounding disk formatting.
    2. **`HO19` Python `def evict_to_fit` reproducer:** Real Python class method where `<<< old >>>` carries IR-projected signature/body (`fn evict_to_fit(...)` / `ret ...`) and `=== new >>>` supplies valid native Python; resolves exact disk span and commits valid Python.
    3. **`HO20` `ret` in search reproducer:** Real Go/TS/Rust function where `<<< old >>>` uses `ret <expr>` (from read IR) and `=== new >>>` uses native `return <expr>`; resolves exact disk line and passes `SyntaxFirewall`.
    4. **Negative gate — Ambiguous IR match MUST FAIL loudly:** Real file with 2 identical functions/returns that project to the same IR lines; Tier-9 rejects with ambiguity error and leaves file byte-identical on disk.
    5. **Negative gate — IR in `=== new >>>` replacement MUST STILL BE HARD-REJECTED:** Hunk with IR in `<<< old >>>` AND IR (`ret x` / `::=` / `fn foo():`) in `=== new >>>` MUST fail at `aice_lower.rs:77` (`Native-only write rejected AICE IR`), never writing IR to disk.
    6. **Negative gate — Unbypassable `SyntaxFirewall`:** Tier-9 match whose native `=== new >>>` introduces a syntax error MUST be rejected by `check_firewall` even with `--force`, leaving disk untouched and emitting `ERR <file>:<line>:<col> - <reason>`.
- **BDD / HEBAR (No Mocking Data):**
  - `cargo test -p aice-batch-write --release`, `cargo test --test anti_bypass_audit`, `python3 tools/check_line_limits.py` (`hunk_match.rs <= 300L`, `hunk_ir.rs <= 300L`), strict Clippy, plus Step `22_07` opaque-box CLI & MCP splice E2E (`T4-S22-*`) and live Tier C runs.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - **OOS Provenance:** Reproducers `HO16`, `HO19`, and `HO20` originate from inspected Step 19–20 live logs; live Tier C verification on `HO16–HO26` is regression/recovery proof, not untouched OOS proof.
  - **Conservative Mapping Bounds:** If an IR line merges or reorders non-contiguous native lines whose exact `(start_line, end_line)` span cannot be proven lossless and unambiguous (e.g., partial intra-expression IR mismatch or unparsed file with CST syntax errors), Tier-9 MUST decline (`Ok(None)`) rather than risk mis-splicing native lines — trading occasional safe mismatch errors for zero silent corruptions.
  - Files with parse errors or `PlainText`/`Markdown`/`Aice` skip Tier-9 cleanly.
- **Verified Result:** `Planned / In Progress` — specification authored at `42b5fa1`; not yet implemented or tested.
