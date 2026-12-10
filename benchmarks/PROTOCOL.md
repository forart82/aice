# AICE Honest Benchmark Protocol (v2.0)

Normative specification for proving—without selection bias, prompt coaching confounds, synthetic baselines, or hidden overhead—how AICE performs across 7 falsifiable claims:
1. **Works / Zero Corruptions** (`pass_rate >= baseline`, `silent_corruptions == 0`, `isolation_violations == 0`).
2. **No Extra Turns** (`ΔMed Turns <= 0` and per-case worst-case turn tracking).
3. **Zero AICE-Induced Errors** (`aice_tool_failed == 0`, `aice_retry_turns == 0`).
4. **Saves Billable Quota** (`ΔMed Q(S) > 0` with exact paired permutation `p`-values and `[Min..Max]` ranges).
5. **Saves LLM Turns** (`ΔMed Turns < 0` with exact paired permutation `p`-values).
6. **Code Quality & Reliability** (visible vs hidden contract tests, zero-warning static analysis/linting, first-try build/test pass rate, diff scope & churn, `SyntaxFirewall` protection).
7. **Single-Commit Clean Reproducibility** (`git_dirty == False`, 1 `git_commit`, 1 `aice_binary_sha256`, verified `HOLDOUT_LOCK.sha256`).

---

## 1. Fixed Experimental Controls

- **Primary Model**: `gemini-4-hydrogen-medium` via `agy --model gemini-4-hydrogen-medium --output-format stream-json --disable-slash-commands --dangerously-skip-permissions`.
- **Cross-Model Generalization**: Same `agy` harness with `--model claude-sonnet-5-5-medium` (strictly separate output directories; `--resume` enforces matching `model`, `git_commit`, and `aice_binary_sha256`).
- **Repeats & Interleaving**: Official sealed proof suites run **`N = 5`** independent fresh sessions per arm (reporting median, mean, `[min..max]`, `IQR`, `Cost/Pass`, and exact 2-sided paired sign-flip permutation `p`-values). Tier C execution interleaves by repeat (`repeat -> case -> deterministically rotated arms`) to eliminate temporal provider drift.
- **Real-World Environments Only**: Every benchmark operates on a realistic multi-file `git` repository with real build manifests, real compilers/linters/runtimes, visible tests, and anti-tamper hidden contract tests executed inside an isolated temporary copy.
- **Zero Cross-Arm Contamination**: Every `(case × arm × repeat)` executes in a brand-new isolated temp git repository initialized at the exact same pinned tree hash. Global `view-file-guard` and host `rtk-token-optimizer` are disabled uniformly; `PreToolUse` isolation hook enforces strict per-arm boundaries; `McpStateGuard` serializes `agy mcp` state under an exclusive cross-process `fcntl.flock`.

---

## 2. The 7 Benchmark Arms (5 Core + 2 Fair Controls)

| Arm ID | Active Tools | Rules / Overhead Charged Automatically | Isolation Guard (`PreToolUse`) |
| :--- | :--- | :--- | :--- |
| **`gemini_native`** | Built-in `agy` file & shell tools only | Zero rules, `aice` MCP disabled | Denies `aice` CLI/MCP, `rtk` CLI |
| **`gemini_native_coached`** | Built-in `agy` file & shell tools only | Neutral workflow-hygiene `AGENTS.md` (parallel reads, surgical batching, zero-warning lint), `aice` MCP disabled | Denies `aice` CLI/MCP, `rtk` CLI |
| **`gemini_rtk`** | Built-in `agy` file tools + `rtk` shell proxy (hook + `antigravity-rtk-rules.md`) | RTK rule card in context, `aice` MCP disabled | Denies `aice` CLI/MCP |
| **`gemini_rtk_hook`** | Built-in `agy` file tools + **hook-only `rtk rewrite`** | **Zero rule card (`0` BPE)**, `aice` MCP disabled | Denies `aice` CLI/MCP; skips compound `find` flags |
| **`gemini_aice_mcp`** | Built-in `agy` shell + **AICE MCP ONLY** (`aice_read`, `aice_splice`) | MCP-only `AGENTS.md` + 2-tool MCP schema | Denies `aice` CLI, `rtk`, and workspace native file tools |
| **`gemini_aice_cli`** | Built-in `agy` shell + **AICE CLI ONLY** (`aice read/search/find/splice`) | CLI-only `AGENTS.md`, `aice` MCP disabled (`0` MCP schema tokens) | Denies `aice` MCP, `rtk`, and workspace native file tools |
| **`gemini_aice_both`** | Built-in `agy` shell + **BOTH AICE MCP and AICE CLI active** | Dual MCP+CLI `AGENTS.md` + 2-tool MCP schema | Denies `rtk` and workspace native file tools; tracks MCP vs CLI split |

---

## 3. Non-Negotiable Honesty Invariants (Runner-Enforced)

1. **Correctness-First Disqualifier & Common-Case Pairing**: Every arm must pass the identical independent verification oracle (`verify.py`: compiler + linter + visible tests + hidden anti-tamper tests + git diff boundary checks). Aggregate `ΔMed Q` and `ΔTurns` pair strictly on common-passing cases (`Paired K / Total K`, preventing `0/N`-case drop distortion), while `Cost/Pass` divides total quota across **all** runs (including failures/timeouts) by passing runs.
2. **Real Provider Metering (Primary Truth)**: Live token and turn metrics come strictly from `agy`'s `stream-json` logs.
3. **True LLM Turn Counting**: Turns count actual model `agent_response` invocations (`DONE`), never `result.num_turns`.
4. **Dual Metric Reporting (Raw + Billable Quota)**: Every report prints raw provider tokens and Symmetric Billable Quota:
   $$Q(\mathcal{S}) = 1.0 \cdot T_{\text{uncached\_in}} + 0.1 \cdot T_{\text{cache\_read}} + 4.0 \cdot T_{\text{out}}$$
5. **Full Overhead Disclosure**: Rule cards, MCP schemas, failed tool calls, retries, and native bypasses are captured in real provider tokens.
6. **Neutral, Unbiased Prompts**: `prompt.md` is shared verbatim across all arms; `validate.py` mechanically rejects any prompt mentioning `aice`, `rtk`, `mcp`, or tool names.
7. **Signed Deltas, Never Clamped**: Regressions emit negative deltas (`-14.2%`, `+2.0T`). Clamping to `0` is forbidden.
8. **Mandatory Control Slices**: Suites MUST include RTK-favored noisy-build controls and Native-favored small-edit negative controls, plus `gemini_native_coached` and `gemini_rtk_hook` fair controls.
9. **Cryptographic Provenance & Clean Proof Gate**: Every run records `git_commit`, `git_dirty`, `aice_binary_sha256`, `rtk_version`, `agy_version`, `model`, and `fixture_sha256`. `--require-clean-proof` fails fast if `git_dirty == True` or `benchmarks/HOLDOUT_LOCK.sha256` fails verification.
10. **Immutable Raw Evidence → Auto-Generated Reports**: `REPORT.md` (including the 7-Claim Honesty Scorecard, paired statistics, and Code Quality table) is generated deterministically from `raw_runs.jsonl` via `benchmarks/runner/report.py` and never hand-edited.

---

## 4. Authoring a New Quality-Hardened Benchmark Case

Copy `benchmarks/templates/_BENCH_TEMPLATE/` to `benchmarks/cases/<CASE_ID>/`:

```text
benchmarks/cases/<CASE_ID>/
├── bench.json   # Manifest validated against schemas/bench_manifest.schema.json
├── prompt.md    # Neutral task specification (no tool names; requires tests + zero warnings)
├── setup.py     # Materializes a clean, self-contained real-world git repo (8-20 files, 1,000-3,500 LOC)
└── verify.py    # Independent isolated-sandbox oracle emitting visible/hidden tests + lint_ok + lint_warnings JSON
```

Every new `HO*` case MUST:
1. Run `verify.py` inside a fresh temporary copy (never mutating the agent workspace).
2. Check **visible baseline tests** (rejecting deleted/weakened baseline tests), **newly added tests** (`new_tests_added >= min_new_tests`), **independent hidden edge/contract tests** (`hidden_tests_total >= 4`), and **zero-warning static analysis** (`cargo clippy --all-targets -- -D warnings`, `go vet` + `go test -race`, `ruff check`, `g++ -Wall -Wextra -Werror`, or `node --check`).
3. Fail cleanly pre-fix (`verify.py` exits non-zero on `setup.py` output) and pass cleanly post-fix (verified in `/tmp`, never leaking solutions into fixtures).
4. Pass `python3 benchmarks/runner/run_bench.py --validate` and be SHA-256 locked into `benchmarks/HOLDOUT_LOCK.sha256` BEFORE any live execution.

```bash
python3 benchmarks/runner/run_bench.py --validate
python3 benchmarks/runner/run_bench.py --tier A --require-clean-proof
python3 benchmarks/runner/run_bench.py --tier C --all-controls --repeats 5 --require-clean-proof
```
