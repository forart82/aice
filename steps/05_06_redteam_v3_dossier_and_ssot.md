# Step 05_06: Independent Hostile Red-Team Audit v3, Proof Dossier v3 & SSOT Update
- **Type:** Child (Parent: 05)
- **SSOT Target:** `SPEC.md` §3–§4, `steps/05_bulletproof_aice_and_full_n5_proof.md`, and `proof_dossier_v3.md`
- **TDD (No Mocking Data):** Independent read-only Hostile Red-Team Auditor v3 recomputed all metrics directly from immutable `raw_runs.jsonl` (`768` official runs + `42` preserved `r1` pilot runs), verified exact `2^21` meet-in-the-middle permutation `p`-values, audited all `6` non-PASS runs and all `54` AICE errors, and ran `2×` hostile counterfactual penalties (`arm_pass_med`, `arm_pass_max`, `native_med`).
- **BDD / HEBAR (No Mocking Data):** Verified `0/26` arithmetic discrepancies across all 5 `REPORT.md` files, `84/84` `HOLDOUT_LOCK.sha256` OK, `0` Gemini native-file leaks, and `0/315` Gemini shell bypasses.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Explicitly surfaces Claude Sonnet 5.5 hard failure (`-27.7%` MCP, `44` CLI shell bypasses), `ARM_GUARD_SCRIPT` shell-I/O loophole, coaching confounder (`+7.6%` alone; net `aice_cli` gain `+6.41%` `p=0.0027` on 21 repos / `+9.8%` `p=0.0313` OOS; turn delta vs coached n.s.), legacy fixture observational lint baseline noise (`HO03`/`HO04`/`HO06`/`HO08`/`RW02`/`RW05`), and zero-spawn `<20%` ceiling.
- **Verified Result:** `✅ Verified` — Audit v3 PASS on Gemini single-commit proof (HARD FAIL on Claude disclosed verbatim); `proof_dossier_v3.md` and `SPEC.md` updated cleanly.
