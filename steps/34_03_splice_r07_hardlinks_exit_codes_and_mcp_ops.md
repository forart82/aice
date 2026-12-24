# Step 34_03: `#r07` Splice Exit Codes (`0`/`1`/`2`), POSIX Hardlink Preservation, MCP `ops`/Heredoc-in-`diff`, and `CLI_SPILL_BYTE_LIMIT` `8_800`
- **Type:** Child (Parent: 34)
- **SSOT Target:** `SPEC.md` Section 2 Invariant #5 (`#r07` Exit `0`/`1`/`2`, POSIX hardlinks `nlink >= 2`, MCP 2-tool `659B` schema, `#r11` `8_800 B` CLI spill ceiling)
- **Scope:**
  - `crates/aice-batch-write/src/{tx_hardlink.rs,tx_fs.rs,tx_commit.rs,tx_lock.rs,lib.rs}` + `crates/aice-batch-write/tests/step34_hardlink_and_tx.rs`
  - `crates/aice-cli/src/{cmd_write.rs,mcp_write_args.rs,mcp_map_write.rs,mcp_roots.rs,lib.rs}` + `crates/aice-cli/tests/{step34_splice_exit_and_mcp_ops.rs,cli_and_mcp_adversarial.rs}`
  - `tests/integration/{golden_parity.rs,w2_m4_pipeline_cli.rs,w4_m2_batch_write.rs}` (coordinator-approved `#52` — wired into `crates/aice-cli/Cargo.toml`)
  - `benchmarks/runner/{config.py,test_runner_hardening.py}` (coordinator-approved `#48`)

## Changes Made
1. **MCP `aice_splice` `ops` alias + heredoc-in-`diff` adoption & `'code'` hint (`mcp_write_args.rs`, `mcp_map_write.rs`, `mcp_roots.rs`):**
   - Added safe non-conflicting string alias `"ops"` -> `"code"` matching `"patch"` guards (rejects `-32602` on conflict with `"code"`/`"patch"`, non-string, or `delete:true`, keeping `tools/list` byte-exact at `659B` `CANONICAL_MCP_TOOLS_JSON`).
   - Expanded `suggest_splice_key_hint` (`"ops"|"hunks"|"stream"|"payload"|"script"` -> `"use 'code' (for === file === / <<< === >>> hunks)"`).
   - Safely adopts heredoc/hunk `String` passed in `"diff"` as `code` (`diff = false`) strictly when `code`/`patch`/`ops` are absent and `delete` is false/absent; rejects ALL other non-bool `diff` values (`"true"`, `"false"`, `123`, random strings, or conflicts with `code`/`patch`/`ops`/`delete:true`) with `-32602` and exact hint `Expected boolean for 'diff' (return unified diff). Hint: pass === file === / <<< === >>> hunks in 'code'.`.
   - Mirrored `"ops"` and heredoc-in-`"diff"` target extraction in `mcp_roots.rs` (`collect_write_hints` + shared `push_heredoc_headers`) for cross-root workspace adoption while still blocking disabled repos and system roots.
2. **`#r07` Exit Code `0`/`1`/`2` Contract on `aice splice` (`cmd_write.rs`, `tx_commit.rs`, `tx_lock.rs`):**
   - Changed all 4 `0`-written error returns in `crates/aice-cli/src/cmd_write.rs` (`run_write`) from `1` to `2` (`resolve_manifest_files`, `validate_write_op_selectors`, `execute_write` `Err`, and `authorize` `Err`), eliminating collision with `Exit 1 = PARTIAL`.
   - Verified `authorize()` (`typestate.rs`) and `aice-batch-write/src/lib.rs` fail closed on binary/mixed-binary batches (`0` written -> `exit 2`) and removed the unreachable dead `if ap.is_binary` branches in `tx_commit.rs` and `tx_lock.rs` (keeping `lib.rs` defense-in-depth and `load_single_vfs_file` TOCTOU NUL/UTF-8 check).
   - Reconciled legacy `Some(1) -> Some(2)` 0-written splice assertions in `cli_and_mcp_adversarial.rs` and `tests/integration/{golden_parity,w2_m4_pipeline_cli,w4_m2_batch_write}.rs` without weakening any security check.
3. **True POSIX Hardlink Preservation (`nlink >= 2`) (`tx_hardlink.rs`, `tx_fs.rs`, `tx_commit.rs`, `tx_lock.rs`):**
   - Added `crates/aice-batch-write/src/tx_hardlink.rs` (`220L`, `0` `unsafe`): inside per-file + per-inode `tx_lock.rs` exclusive lock, inspects `fs::symlink_metadata(&vf.canonical)`:
     - Rejects symlinks explicitly (`Refusing to commit through symlink`), plus kernel `O_NOFOLLOW` via safe `OpenOptionsExt::custom_flags` and pre-truncation `f.metadata()` `(dev, ino)` verification.
     - Only for existing regular non-symlink files with `nlink() >= 2`: performs rollback-safe locked in-place write (`seek(0) -> set_len(0) -> write_all -> sync_file_tolerant`; restores original bytes on any write error; temporarily relaxes read-only `0444` via `0o200` with RAII drop guard and restores original permissions via symlink-immune `f.set_permissions`).
     - Keeps exact existing atomic `.aice.tmp.* -> sync_all -> rename` path unchanged for `nlink == 1` and newly created files.
   - Grouped same-inode hardlinks in `tx_commit.rs` (`is_same_hardlink_inode`) and added shared `inode:<dev>:<ino>` lock key in `tx_lock.rs` so multi-path batches editing two hardlinks to the same inode apply both edits atomically without lost updates or false TOCTOU errors.
4. **Runner Config Alignment (`benchmarks/runner/config.py`, `benchmarks/runner/test_runner_hardening.py`):**
   - Updated `CLI_SPILL_BYTE_LIMIT = 8_800` (from `9_600`) matching Step 32/33 `budget.rs` & `aice-telemetry`, and updated `test_aice_cli_spills_counted_and_surfaced_loudly_in_driver_and_triage` boundary assertions (`8_795 B` & `8_800 B` non-spill vs `8_801 B` & `9_000 B` spill).

## TDD (Red -> Green -> Refactor, No Mocking Data)
- **RED observed before production edits:**
  - `step34_hardlink_and_tx`: `s34_01` FAILED (`mode=644 inode broken on hl_a: left 30879 != right 30876`).
  - `step34_splice_exit_and_mcp_ops`: ALL `4/4` FAILED (`binary_ext_single` returned `Some(1)` instead of `Some(2)`; CLI hardlink broke inode `32307 != 32257`; MCP `"ops"` rejected with `Unknown argument(s)`).
- **GREEN verified after final edits (isolated `CARGO_TARGET_DIR=/tmp/s34_write_cli`, cleaned up):**
  - `python3 tools/check_line_limits.py`: **PASS** (`688` files checked, max `300L`: `tx_hardlink=220L`, `tx_fs=277L`, `tx_commit=285L`, `tx_lock=300L`, `cmd_write=297L`, `mcp_write_args=126L`, `mcp_map_write=255L`, `mcp_roots=290L`).
  - `cargo clippy -p aice-batch-write -p aice-cli --all-targets --offline -- -D warnings -W dead_code -W unreachable_pub`: **0 warnings**, exit `0`.
  - `cargo test -p aice-batch-write --release --offline`: **137 passed, 0 failed, 0 ignored** (18 suites, incl. `step34_hardlink_and_tx` `3/3`, `tx_hardlink::tests::commit_refuses_symlink_pointing_to_hardlinked_victim` `1/1`, `wsl_crlf_and_drvfs` `3/3`).
  - `cargo test -p aice-cli --release --offline --no-fail-fast`: **257 passed, 1 failed (pre-existing unrelated live-host telemetry perf check — see Disproof & Limitations), 0 ignored** across 41 suites (combined **394 passed, 1 pre-existing live-telemetry perf flake** across 59 suites; `step34_splice_exit_and_mcp_ops` `4/4`, `step33_cli_mcp_fixes` `5/5`, `step33_e2e_integration` `3/3`, `anti_bypass_audit` `8/8`, `cli_and_mcp_adversarial` `9/9`, `golden_parity` `1/1`, `w2_m4_pipeline_cli` `38/38`, `w4_m2_batch_write` `16/16`).
  - `python3 -m unittest discover -s benchmarks/runner -p "test_*.py"`: **Ran 61 tests — OK (`60 passed, 0 failed, 1 skipped`)**.

## BDD / HEBAR & Live Binary Proof
- Executed isolated hostile live probe against compiled `/tmp/s34_write_cli/release/aice` (isolated `HOME` & `AICE_TELEMETRY_DIR` in `/tmp`, `~/.aice/telemetry` untouched):
  - Hardlinks (`0755`, `0600`, `0444`): exact `ino` & `nlink == 2` preserved, both entries updated, modes preserved, `0` `.aice.tmp.*` orphans.
  - Exit codes: `bad.png -> 2`, `../outside/x.rs -> 2`, `src/sym.rs -> 2` (outside victim untouched), mixed `f1.rs + bad.png -> 2`, partial `f1.rs + broken f2.rs -> 1`.
  - MCP: `tools/list` = `659B`; `{"ops":...}` & heredoc-in-`{"diff":...}` succeed; `{"diff":"true"}` rejects `-32602` with `'code'` hint.
- **Visual Proof:** `N/A — non-visual / CLI / headless`.

## Disproof & Limitations
1. **Pre-existing unrelated live-host perf failure in `step29_telemetry_fixes`:** `step29_03_live_copied_telemetry_perf_and_sanity_smoke` (`crates/aice-cli/tests/step29_telemetry_fixes.rs:L781`) measures live host `~/.aice/telemetry/gains.jsonl` (`39,012` gain rows + `26,284` routing rows) and recorded `26.97ms–28.29ms` vs its `< 25ms` release cap (`aice-telemetry` is completely untouched by Child `34_03`; assertion intentionally NOT weakened).
2. **Out-of-scope `tests/e2e/` tests requiring Phase 3 reconciliation (`0`-written splice `rc=1 -> rc=2`):**
   - `tests/e2e/suites/tier2_boundaries.py`: `L164` (`T2-F01-01` disabled `splice` / `splice --stdin`), `L246` (`T2-F01-03` traversal splice), `L283` (`T2-F01-04` symlink escape splice), `L369` (`T2-F02-01` NUL-in-txt splice), `L396` (`T2-F02-02` invalid-UTF-8 splice), `L1992` (`T2-F12-02` binary target rollback), `L2021` (`T2-F12-03` escape rollback), `L2047` & `L2053` (`T2-F12-04` empty stdin / malformed header / invalid batch JSON).
   - `tests/e2e/suites/tier3_combinations.py`: `L541` (`T3-16` mixed batch binary rollback).
   - *(Note: CLI arg/flag parse errors in `parse_write_args` such as unknown flags or bare `aice splice` without target remain `rc=1` via `CliParseError` in `crates/aice-cli/src/lib.rs:L143`, consistent with `step19_philosophy_cleanup.rs`.)*
3. **POSIX hardlink trade-offs & platform scope:**
   - Locked in-place hardlink writes (`nlink >= 2`) cannot be crash-atomic across a mid-write power loss the way `rename(2)` is; rollback restores `orig_bytes` on I/O errors while keeping `nlink == 1` and new files on the atomic `.tmp -> rename` path.
   - Non-Unix platforms (`#[cfg(not(unix))]`) retain atomic `.tmp -> rename` (`try_commit_hardlink_in_place` returns `Ok(false)`), and `O_NOFOLLOW_FLAG` falls back to `0` on exotic Unix architectures (mitigated by `symlink_metadata` pre-check + no-`O_TRUNC` open + post-open `f.metadata()` `(dev, ino)` verification).
4. **Not run in this child slice:** Full cross-crate workspace tests (`--workspace`), opaque-box E2E (`tests/e2e/`), and live host rollout (reserved for Phase 3/4).

## Verified Result
- `✅ Ready for Phase 2 Verification` (`137/137` `aice-batch-write`, `257/258` `aice-cli` with 1 pre-existing live-host telemetry perf flake documented above, `60/60` `benchmarks/runner` OK (`1` skipped), `0` Clippy warnings, `688/688 <= 300L`, `0` `unsafe`, live release binary probe PASS).
