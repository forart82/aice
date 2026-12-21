# Step 28_06: Documentation & SSOT Sync, Git Push, and Live Host Rollout (`v0.9.61`)
- **Type:** Child (Parent: 28)
- **SSOT Target:** `SPEC.md`, `README.md`, `docs/AICE_SPEC.md`, `docs/RUST_ARCHITECTURE.md`, `steps/28_v0961_real_world_fix_and_monitor_hardening.md`, `steps/28_05_v0961_bump_gates_and_live_benchmarks.md`, `steps/28_06_docs_push_and_host_rollout.md`, `benchmarks/results/step28_summary.md` (Part A), plus `git push` and live host `~/.local/bin/{aice,aice-monitor}`, `~/.gemini/*`, and `systemd --user` `aice-monitor.service` rollout (Part B)
- **TDD (No Mocking Data):**
  - **Part A (Docs & SSOT Sync):** Reconcile the 2 precision notes verified by `v0961-auditor` in `#82` inside `benchmarks/results/step28_summary.md` (`867` MCP / `932` CLI `DONE+ERROR` totals; `HO33–HO34` min CLI spill `9,714 B` on `HO33 r4`); bump `SPEC.md`, `README.md`, `docs/AICE_SPEC.md`, and `docs/RUST_ARCHITECTURE.md` to `v0.9.61` (`55e036f`) with verbatim `Disproof & Limitations` and zero code edits; verify `python3 tools/check_line_limits.py` and `cargo test --workspace --release -p aice-cli --test anti_bypass_audit --test modularity_gate`.
  - **Part B (Git Push & Live Host Rollout — Pending `host-rollout`):** Verify compiled `v0.9.61` binaries (`~/.local/bin/aice --version`, `~/.local/bin/aice-monitor --version`), `aice doctor --json`, live `aice-monitor.service` `/api/health` (`version == "0.9.61"`, `cacheWarmed == true`), `aice gain --json` vs `/api/stats` 14/14 Honest Distribution parity, and `~/.gemini/{GEMINI.md,config/mcp_config.json,settings.json,config/hooks.json}` integrity.
- **BDD / HEBAR (No Mocking Data):**
  - **Part A:** `N/A — documentation & SSOT sync only` (all runtime behaviors verified on frozen `55e036f` in `28_05` and `#82`).
  - **Part B (Pending `host-rollout`):** Real live host deployment and read-only post-rollout checks against `http://127.0.0.1:3131` and `~/.local/bin/aice` (zero destructive mutations to `~/.aice/telemetry/problems_state.json`).
- **Visual Proof (No Mocking Data):** `N/A — Part A is markdown/SSOT sync only`; live `http://127.0.0.1:3131` visual verification in Part B if requested (`tools/aice-monitor/tests/e2e_playwright.py` already passed on `1e7dc00` in Stage 2).
- **Adversarial Honesty / Disproof & Limitations:**
  - **Part A scope boundary:** Strict markdown-only diff (zero Rust, Cargo, test, or live host mutations); all 6 non-blocking caveats from `#82` (`9,600 B` zero wrapper/CRLF headroom -> `63/932` wrapped CLI spills / `0` `output.txt`, `step28_summary.md` precision reconciliation, `aice-monitor` `472.6 MiB` RSS without `MALLOC_ARENA_MAX=2` vs `176.6 MiB` with it, CLI `aice read crates/` `>60s` vs `aice find crates/` `50ms`, `HO16–HO26` `64/66` parity / `HO18` CLI `r2` `FAIL_ORACLE` / Claims 1,3,6 `NOT PROVEN` / worst holdouts `HO25` `-10.4%`, `HO26` `-6.1%`, `HO34` `-8.0%`/`-4.1%`, and `NOT RUN` platforms/targets + `Linger=no` cold-boot note) are recorded verbatim in `SPEC.md` and `steps/28_v0961_real_world_fix_and_monitor_hardening.md`.
  - **Part B NOT RUN yet:** `git push`, replacing live `~/.local/bin/aice` (`0.9.60 -> 0.9.61`), updating `~/.gemini/GEMINI.md` / `~/.gemini/config/hooks.json`, and restarting live `systemd --user` `aice-monitor.service` (`0.9.60 -> 0.9.61`) remain pending `host-rollout` execution after Part A merges.
- **Verified Result:** `Part A ✅ Verified` (Part B pending `host-rollout`)

## Part B Checklist (`host-rollout` Execution Ledger — Pending)
- [ ] Merge `docs-sync` commit (incl. `benchmarks/results/step28_summary.md`) into `main`
- [ ] Push `main` to `origin` (`git push origin main`)
- [ ] Install fresh release binaries (`~/.local/bin/aice` `0.9.61` & `~/.local/bin/aice-monitor` `0.9.61`) and record SHA-256 checksums
- [ ] Run `aice agents setup` (per Rule 10 `--hook=off` default & global `~/.gemini/GEMINI.md` `254`-tok card) and verify `~/.gemini/*` modes/contents
- [ ] Restart `systemctl --user restart aice-monitor.service` (`MALLOC_ARENA_MAX=2`) and verify `/api/health` (`version: "0.9.61"`, `cacheWarmed: true`), `0%` idle CPU, steady-state `VmRSS`, and `loginctl show-user "$USER" -p Linger`
- [ ] Run post-rollout smoke (`aice --version`, `aice doctor`, `aice gain --json` vs `/api/stats` Honest Distribution parity) and record observed results here
