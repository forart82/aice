# Step 05_03: Blind Sealed Quality-Hardened Holdout Suite (`HO11–HO16`)
- **Type:** Child (Parent: 05)
- **SSOT Target:** `benchmarks/cases/HO11_*..HO16_*` + `benchmarks/HOLDOUT_LOCK.sha256` (`84/84` files locked before any live execution)
- **TDD (No Mocking Data):**
  - Two independent blind subagents (`blind-holdout-author-v3`) forbidden from reading prior benchmark reports, `proof_dossier*.md`, `steps/`, `SPEC.md`, `crates/`, or prior `RW01–05`/`HO01–10` cases author `HO11–HO13` and `HO14–HO16` strictly from `benchmarks/PROTOCOL.md` (v2.0) and `benchmarks/templates/_BENCH_TEMPLATE/`.
  - Every case verified: `run_bench.py --validate` (`24/24` cases OK), pre-fix `setup.py` + `verify.py` fails cleanly (`oracle_passed == False`), and gold-patch test in `/tmp` passes cleanly (`oracle_passed == True`, `lint_ok == True`, `lint_warnings == 0`, `hidden_tests_passed == hidden_tests_total >= 4`, `new_tests_added >= min_new_tests`) with zero solution leakage into fixtures.
- **BDD / HEBAR (No Mocking Data):** Real offline `cargo clippy -- -D warnings` + `cargo test --offline`, `ruff check` + `unittest`, `node --check` + `node --test`, `go vet` + `go test -race`, and `g++ -std=c++17 -Wall -Wextra -Werror` execution on every new case.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Zero live traces run or inspected on `HO11–HO16` prior to sealing SHA-256 hashes in `benchmarks/HOLDOUT_LOCK.sha256`; includes hostile C++ noisy-build control `HO16` (`rtk_favored`).
- **Verified Result:** `✅ Verified` — `run_bench.py --validate` (`24/24` cases OK), `HO11–HO16` all verified pre-fix FAIL (`oracle_passed == False`) and gold-patch PASS in `/tmp` (deleted cleanly, zero leakage), and locked in `benchmarks/HOLDOUT_LOCK.sha256` (`84/84` OK) prior to any live run.
