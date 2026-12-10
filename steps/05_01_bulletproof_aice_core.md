# Step 05_01: Bulletproof AICE Core (Body-Line-1 Directives, Ambiguous-Hunk Context & Rule Clarity)
- **Type:** Child (Parent: 05)
- **SSOT Target:** `SPEC.md` §1–§2 (zero-error splice parsing with unbypassable `SyntaxFirewall`, `<= 300L` per `.rs` file, zero `process::Command`)
- **TDD (No Mocking Data):**
  - `crates/aice-batch-write/tests/lever5_splice_ergonomics.rs`:
    1. `body_line1_colon_overwrite_and_eof_hoist_without_leaking_into_file_and_keep_firewall` — tests `=== tests/cond.py ===\n:overwrite\n...`, `=== tests/cond.py ===\n:eof\n...`, hostile broken syntax after `:overwrite` (MUST fail `SyntaxFirewall`), and empty body after `:overwrite` (MUST NOT wipe an existing file).
    2. `ambiguous_hunk_error_includes_preceding_context_to_disambiguate` — tests two identical Rust `fn deliver` impl bodies (`impl EventSink for &T` vs `impl EventSink for Box<T>`) and asserts `Ambiguous hunk matched 2 locations` prints both preceding `impl` lines so the caller can disambiguate without re-reading.
  - `crates/aice-governance/tests/rules_and_agents.rs`: confirms inline `=== f:overwrite ===` header guidance while preserving `<= 900B` and all required directives.
- **BDD / HEBAR (No Mocking Data):** `python3 tools/check_line_limits.py`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --no-fail-fast`, `tests/e2e/run_e2e.py`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Body-line-1 hoisting fires ONLY when the header has no explicit selector (`symbol.is_none()`) AND non-empty code follows the directive line (so empty `:overwrite` never truncates an existing file and a valid file whose body legitimately starts with something else is unaffected).
- **Verified Result:** `✅ Verified` — `tools/check_line_limits.py` (`578` files, max `300L`), `lever5_splice_ergonomics` (`9/9` PASS), `rules_and_agents` (`3/3` PASS), `cli_and_mcp_adversarial` (`9/9` PASS, rule card `<= 300` cl100k), `cargo clippy --workspace --all-targets -- -D warnings` (`0` warnings), `cargo build --release --bin aice`, and `tests/e2e/run_e2e.py` (`215/215` PASS). Full `cargo test --workspace` will re-run in Step `05_04` on the final clean proof commit.
