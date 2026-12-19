# Step 25_04: SSOT Sync, `origin/main` Push, Global Host Activation & Multi-Project Config Cleanup
- **Type:** Child (Parent: 25)
- **SSOT Target:** `SPEC.md` §§1–4, `docs/RUST_ARCHITECTURE.md`, `docs/AICE_SPEC.md`, `README.md`, `benchmarks/results/step25_summary.md`
- **TDD (No Mocking Data):** Post-rollout live checks: `~/.local/bin/aice --version` & SHA-256 parity with frozen release binary, live `aice mcp` `initialize` + `tools/list` (`659B` `aice_read`/`aice_splice`), `0600` MCP config permissions, `aice doctor` in `/home/forart/dev/aice` (intentional opt-out) and a clean other project (global MCP active).
- **BDD / HEBAR (No Mocking Data):** Verified only AFTER `auditor VERDICT: PASS <frozen_code_commit>` and `git push origin main`: install release binary, run `aice agents setup`, inspect all `aice.config.json` files under `/home/forart/dev/`, preserve `/home/forart/dev/aice/aice.config.json` and audit/report any other intentional `enabled: false` opt-outs, and remove legacy `enabled: true` files via single-file `rm <path>`.
- **Visual Proof (No Mocking Data):** `N/A — non-visual / CLI / headless`
- **Adversarial Honesty / Disproof & Limitations:** Zero host mutations or remote pushes permitted before Phase 3/4 gate. Exact removed vs preserved config inventory recorded in final report.
- **Verified Result:** `PENDING`
