# Step 05_05: Single-Commit `N = 5` Live Proof Sweeps (Gemini 21-Repo 7-Arm + Claude Cross-Model)
- **Type:** Child (Parent: 05)
- **SSOT Target:** `SPEC.md` §4 (single-commit `51c65bc` empirical proof across Sealed OOS `HO11–HO16`, Cross-Model Claude `HO11–HO16`, and full In-Sample regression `RW01–RW05` + `HO01–HO10`)
- **TDD (No Mocking Data):** Each of the 21 repos runs real offline compilers, static analyzers (`cargo clippy -D warnings`, `go vet` + `go test -race`, `ruff`, `g++ -Wall -Wextra -Werror`, `node --check`), visible suites, and isolated hidden contract tests.
- **BDD / HEBAR (No Mocking Data):** Sequential `McpStateGuard`-locked live sweeps on `51c65bc` (`git_dirty = False`, `768` official runs total):
  1. `proof_v3_tier_a_final` (`3/3` PASS)
  2. `proof_v3_sealed_ho11_ho16_n5_hydrogen_medium` (`210/210` PASS — Sealed OOS `HO11–16` × 7 arms × `N = 5`: `aice_cli +15.4%` `p=0.0313` `6/6` wins, `+9.8%` vs `coached` `p=0.0313`, `+14.7%` vs `rtk_hook` `p=0.0313`, `-25.0T` `p=0.0313`, `100%` 1st-try verify; `aice_mcp +12.2%` `-27.0T` `p=0.0313`)
  3. `proof_v3_sealed_ho11_ho16_n5_claude_sonnet55` (`30/30` PASS — Cross-Model `claude-sonnet-5-5-medium` `r1`: **HARD FAIL** for AICE — `aice_mcp -27.7%` `p=0.0313` `0/6` wins `22` violations `10` errors; `aice_cli -2.9%` bypassed via `44` `cat`/`sed`/`python3` shell calls)
  4. `proof_v3_insample_rw01_rw05_n5_hydrogen_medium` (`175/175` PASS — `RW01–05` × 7 arms × `N = 5`, `0/75` AICE errors: `aice_mcp +5.9%`, `aice_both +5.1%`, `aice_cli +3.5%`, `rtk -1.9%`, `rtk_hook -3.2%`)
  5. `proof_v3_insample_ho01_ho10_n5_hydrogen_medium` (`344/350` PASS — `HO01–10` × 7 arms × `N = 5`: `aice_cli +14.0%` `p=0.0137` `-32.5T` `p=0.0078` `2` AICE err; `aice_mcp 50/50` `+13.3%` `p=0.0137` `-27.0T` `p=0.0078`)
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Claude Sonnet 5.5 failed cross-model generalization under `agy 1.5.28`; `aice_cli` still had `4` genuine splice errors (+ `3` protective `SyntaxFirewall` blocks + `1` harness-misattributed `make` error) across `105` Gemini runs; code quality on `HO11–16` was parity (`100%` pass/hidden/lint on all arms) with `aice_cli` leading only on 1st-try verify (`100.0%` vs `96.7%`) and diff churn (`518` vs `532` LOC).
- **Verified Result:** `✅ Verified` — `768/768` single-commit runs (`51c65bc`, `git_dirty = False`), zero Gemini isolation violations, zero Gemini shell bypasses.
