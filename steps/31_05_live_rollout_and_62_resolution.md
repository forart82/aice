# Step 31_05: Docs/SSOT Sync, Live Host `v0.9.64` Rollout, Honest 62/62 Problem Resolution & Live Playwright Visual Proof

- **Type:** Child (Parent: 31)
- **SSOT Target:** `SPEC.md`, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, `steps/31_*.md`, live host `~/.local/bin/aice` (`v0.9.64`), live systemd user service `aice-monitor.service` (`127.0.0.1:3131`), and live `~/.aice/telemetry/problems_state.json`
- **TDD (No Mocking Data):**
  - Part A post-doc-edit gate verification: `python3 tools/check_line_limits.py` (`675/675 <= 300L`) and `CARGO_TARGET_DIR=/home/forart/.cache/cargo-target cargo test --workspace --release -p aice-cli --test anti_bypass_audit --test modularity_gate` (`8/8` + `2/2`).
- **BDD / HEBAR (No Mocking Data):**
  - Part B live host rollout (`./install.sh --yes --no-update`, `aice agents setup --hook=off`, `aice doctor`, clean `aice-monitor` `v0.9.64` systemd service install, full-history `transcript_index.v1.jsonl` backfill, `0.000%` silent idle CPU, `0`-diff live CLI-vs-Web parity & zero-hiding row parity).
  - Part C honest 62/62 + live-cluster problem resolution sweep on `http://127.0.0.1:3131/api/problems` (never marking any cluster with an unfixed `v0.9.64` post-rollout hit as solved).
- **Visual Proof (No Mocking Data):**
  - Part D live read-only Chromium Playwright visual proof (`e2e_playwright.py --url http://127.0.0.1:3131 --screenshots-dir /tmp/aice_monitor_v0964_live_vp`, NO `--test-mutations`) plus extracted 32×32 `/favicon.ico` PNG visual inspection.
- **Adversarial Honesty / Disproof & Limitations:**
  - *(To be recorded upon completion of Parts B, C, and D with exact observed metrics, any live `v0.9.64` occurrences left open, and remaining limitations.)*
- **Verified Result:** Part A (Docs/SSOT sync) complete; Parts B, C, and D in progress.
