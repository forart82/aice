# Step 22_02: Selective IR Compression (`<= 0.85x` Emit / `<= 1.10x` Ceiling) & Edit-Transparent IR
- **Type:** Child (Parent: 22)
- **SSOT Target:** `SPEC.md` §§1–4 (Rule 3 Asymmetric RAM-only IR, Rule 4 Anti-Bloat `<= 1.10x` ceiling & `~0.70x` target, Rule 1 Turn-First zero IR-bleed re-reads)
- **Owner / Scope:** `read-ir` (`crates/aice-aice-ir/**`, `crates/aice-batch-read/**`)
- **Concrete Implementation Targets (Verified at `42b5fa1`):**
  1. **Prop #2 — Genuine-Compression Emit Gate (`<= 0.85x`) Inside Hard `<= 1.10x` Ceiling:**
     - Keep `aice-aice-ir` strictly dependency-free (`0` new Cargo deps; exact `cl100k_base` BPE counter passed via callback from `aice-batch-read` / `aice-pipeline`).
     - Update `crates/aice-aice-ir/src/quality_guard.rs` (`22L`), `crates/aice-aice-ir/src/printer_guard.rs` (`300L` — at ceiling, split/refactor cleanly to stay `<= 300L`), and `crates/aice-batch-read/src/transpile_guard.rs` (`153L` — note actual crate path is `aice-batch-read`, NOT `aice-aice-ir`), plus consistent callers in `crates/aice-batch-read/src/{transpile.rs,search_aice.rs}` and `crates/aice-pipeline/src/benchmark_flow.rs`:
       - Preserve the hard anti-bloat invariant (`<= 1.10x`), and emit IR for a block (and assembled output) ONLY when IR genuinely saves tokens: `measure(ir_with_overhead) * 100 <= measure(native) * 85` (`<= 0.85x` exact `cl100k_base` BPE tokens), honestly accounting for `[ir:read-only]` header / `# [Lstart-Lend]` anchor token overhead.
       - Fix the hardcoded `* 110` on `ItemSpanKind::MergedClass` at `crates/aice-aice-ir/src/printer_guard.rs:84` so `MergedClass` goes through the same threshold helper.
       - When a block falls in `(0.85x .. ∞)`, emit `1.00x` verbatim native source cleanly (and omit `[ir:read-only]` header when `ir_blocks == 0`).
       - Address the latent `mid_slice_comparable_body` fallback in `crates/aice-batch-read/src/transpile_guard.rs:144-148` (`SPEC.md:321`) so spanless fallback never bypasses honest token accounting.
  2. **Prop #8 — Edit-Transparent IR (`crates/aice-aice-ir/src/decompile/**`, `printer*.rs`):**
     - Preserve edit-critical syntax tokens across C++, Rust, Python, and Go so LLMs reading IR rarely hallucinate syntax drift when writing native `<<< old >>>` hunks:
       - C++: preserve `const auto&`, pointer/reference/const qualifiers (`stmt_vars.rs`, `cpp_lang.rs`, `stmt_for.rs`), and faithful method/parameter qualifiers.
       - Rust / Python / Go: preserve edit-critical type qualifiers, borrow/mutability markers, and lossless multi-line signature anchors (`# [Lstart-Lend]`).
     - Concentrate IR compression on verbose boilerplate, repetitive imports, and verbose doc/comment blocks to push genuinely compressible blocks toward Rule 4's `~0.70x` target while letting short/already-terse blocks fall back cleanly to `1.00x` native.
- **TDD (No Mocking Data):**
  - Author adversarial real-data tests in `crates/aice-aice-ir/tests/` and `crates/aice-batch-read/tests/step22_read_ir.rs` using real `bpe-openai` `cl100k_base` counts and real C++/Rust/Python/Go/TS/PHP fixtures:
    1. **Boundary threshold tests (`0.84x` / `0.85x` / `0.86x` / `1.05x` / `1.15x`):** Verify blocks `<= 0.85x` (including `[ir:read-only]`/anchor overhead) emit IR; blocks at `0.86x`–`1.09x` fall back cleanly to `1.00x` verbatim native; blocks `> 1.10x` never emit IR (`MergedClass` included as negative gate).
    2. **Header honesty test:** When all blocks fall back to native (`ir_blocks == 0`), emitted `aice read` header MUST NOT contain `[ir:read-only]`.
    3. **Edit-transparency regression tests:** Real C++ `for (const auto& item : items)` / `const auto& ref = ...` (`HO16` pattern), Rust `pub fn(&mut self, ...) -> Result<...>`, Python `def evict_to_fit(...)` (`HO19` pattern), and Go `:=` / `func` / `return` (`HO20`/`HO24` patterns) preserve edit-critical qualifiers & lossless `# [Lstart-Lend]` anchors (or fall back to `1.00x` native when compression is `< 15%`).
    4. **Zero `.aice` files on disk & `aice benchmark` gate:** Real `aice benchmark` reports `0/12 > 1.10x`, `0` passthrough errors, and zero `.aice` files created anywhere in workspace.
    5. **Existing 32-lang round-trip & hygiene suites:** Verify zero regressions across `crates/aice-aice-ir/tests/` (updating only explicit threshold expectations where Step 20 tested `0.95x–1.09x` IR acceptance).
- **BDD / HEBAR (No Mocking Data):**
  - `cargo test -p aice-aice-ir -p aice-batch-read -p aice-pipeline --release`, `aice benchmark --markdown`, `python3 tools/check_line_limits.py` (`<= 300L`, explicitly verifying `printer_guard.rs <= 300L`), strict Clippy, and `anti_bypass_audit` (confirming `aice-aice-ir` adds zero external deps).
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:**
  - Tightening IR emission from `<= 1.10x` to `<= 0.85x` intentionally trades small (`1–14%`) marginal read-byte savings for zero IR-translation tax and lower `4×` output splice retry risk; `aice benchmark` synthetic token compression percentage may narrow on already-terse samples while real multi-turn `Q(S)` improves — both metrics MUST be reported verbatim without spin in `22_07`.
  - Per-block guarding operates at top-level `AiceItem` granularity; exotic macros or parse-error files still drop cleanly to verbatim `1.00x` native.
  - `printer_guard.rs` is already `300/300` lines at `42b5fa1`; refactoring must preserve `100% <= 300L` across all production `.rs` files.
- **Verified Result:** `Planned / In Progress` — specification authored at `42b5fa1`; not yet implemented or tested.
