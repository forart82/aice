# AICE Honest Benchmark Protocol (v1.0)

Normative specification for proving—without selection bias, synthetic baselines, or hidden overhead—that AICE:
1. **Produces zero errors / zero silent code corruption** on real-world repositories (Tier A).
2. **Reduces real billable tokens and LLM turns** in real-world engineering workflows compared fairly against native Gemini and Gemini + RTK (Tier C).

---

## 1. Fixed Experimental Controls

- **Model**: All live benchmarks run exclusively on **`gemini-4-hydrogen-medium`** (`Gemini 4 Hydrogen (Medium)`) via `agy --model gemini-4-hydrogen-medium --output-format stream-json --disable-slash-commands --dangerously-skip-permissions`.
- **Repeats**: Every live case runs **`N = 3`** independent fresh sessions per arm (median + min/max + IQR reported).
- **Real-World Environments Only**: Every benchmark (Tier A and Tier C) operates on a realistic multi-file `git` repository with real build manifests, real compilers/runtimes, and real executable test suites. Toy 10-line snippets are prohibited.
- **Zero Cross-Arm Contamination**: Every `(case × arm × repeat)` executes in a brand-new isolated temp git repository initialized at the exact same pinned tree hash. Global `view-file-guard` is disabled uniformly across all arms; `rtk-token-optimizer` is enabled **only** in `gemini_rtk`; `aice` MCP server state is toggled cleanly and restored automatically in a `finally` block.

---

## 2. The 5 Benchmark Arms

| Arm ID | Active Tools | Rules / Overhead Charged Automatically | Isolation Guard (`PreToolUse`) |
| :--- | :--- | :--- | :--- |
| **`gemini_native`** | Built-in `agy` file & shell tools only | Zero AICE/RTK rules, `aice` MCP disabled | Denies `aice` CLI, `rtk` CLI, `aice` MCP |
| **`gemini_rtk`** | Built-in `agy` file tools + `rtk` shell proxy (`rtk-token-optimizer` hook + `.agents/rules/antigravity-rtk-rules.md`) | RTK rule card in context, `aice` MCP disabled | Denies `aice` CLI and `aice` MCP |
| **`gemini_aice_mcp`** | Built-in `agy` shell + **AICE MCP ONLY** (`aice_read`, `aice_splice`) | MCP-only `AGENTS.md` + 2-tool MCP schema | Denies `aice` shell CLI (`aice_cli_calls == 0`) and `rtk` |
| **`gemini_aice_cli`** | Built-in `agy` shell + **AICE CLI ONLY** (`aice read/search/find/splice`) | CLI-only `AGENTS.md`, `aice` MCP disabled (`0` MCP schema tokens) | Denies `aice` MCP (`aice_mcp_calls == 0`) and `rtk` |
| **`gemini_aice_both`** | Built-in `agy` shell + **BOTH AICE MCP and AICE CLI active** | Dual MCP+CLI `AGENTS.md` + 2-tool MCP schema | Denies `rtk`; **tracks exact `aice_mcp_calls` vs `aice_cli_calls` & subcommand split** |

*(In all three AICE arms, the freshly built release binary directory is prepended to `PATH` so both `aice` CLI and `aice mcp` execute the exact SHA-256-pinned binary under test.)*

---

## 3. The 10 Non-Negotiable Honesty Invariants (Runner-Enforced)

1. **Correctness-First Disqualifier**: Every arm must pass the identical independent verification oracle (`verify.py`: real compiler/linter + real test suite + git diff boundary checks). Failed runs are **never** averaged into token/turn savings and are published prominently under `pass_rate` and `cost_per_passing_task`.
2. **Real Provider Metering (Primary Truth)**: Live token and turn metrics come strictly from `agy`'s actual `stream-json` + `transcript.jsonl` logs—never from self-reported `aice gain` or `rtk gain` estimates alone.
3. **True LLM Turn Counting**: Turns are counted as actual model planner invocations (`agent_response` / `PLANNER_RESPONSE` steps), never `result.num_turns` (which counts user prompts = `1` in headless mode).
4. **Dual Metric Reporting (Raw + Billable Quota)**: Every report prints raw provider tokens (`input_tokens`, `cache_read_tokens`, `output_tokens`, `thinking_tokens`, `total_tokens`) **and** the Symmetric Billable Quota:
   $$Q(\mathcal{S}) = 1.0 \cdot T_{\text{uncached\_in}} + 0.1 \cdot T_{\text{cache\_read}} + 4.0 \cdot T_{\text{out}}$$
5. **Full Overhead Disclosure**: Rule cards (`AGENTS.md`, RTK rules), MCP tool schemas, failed tool calls, retries, and native bypasses are automatically captured inside real provider `input_tokens`/`cache_read_tokens`/`output_tokens`.
6. **Neutral, Unbiased Prompts**: `prompt.md` is shared verbatim across all 5 arms. `validate.py` mechanically rejects any `prompt.md` mentioning `aice`, `rtk`, `aice_read`, `aice_splice`, or biasing tool selection.
7. **Signed Deltas, Never Clamped**: Regressions (extra tokens, extra turns, slower latency) are emitted as negative savings (`-14.2%`, `+2 turns`). Clamping to `0` is forbidden.
8. **Mandatory Control Slices**: The suite MUST include tasks where RTK is strong (noisy compiler/build log triage) and a negative control where Native is strong (tiny 1-line edit testing fixed overhead break-even).
9. **Cryptographic Provenance**: Every run records `git_commit`, `git_dirty`, `aice_binary_sha256`, `rtk_version`, `agy_version`, `model`, `fixture_sha256`, host OS/CPU, and timestamp. Missing host compilers are marked `SKIPPED_NO_TOOLCHAIN`—never `PASS`.
10. **Immutable Raw Evidence → Generated Reports**: `REPORT.md` is generated deterministically from `raw_runs.jsonl` by `benchmarks/runner/report.py` and never hand-edited.

---

## 4. Authoring a New Benchmark Case

Copy `benchmarks/templates/_BENCH_TEMPLATE/` to `benchmarks/cases/<CASE_ID>/`:

```text
benchmarks/cases/<CASE_ID>/
├── bench.json   # Manifest validated against schemas/bench_manifest.schema.json
├── prompt.md    # Neutral task specification (Tier C) or Tier A description
├── setup.py     # Materializes a clean, self-contained real-world git repo in workspace_dir
└── verify.py    # Independent oracle returning exit 0 + structured JSON check report
```

Validate before running:
```bash
python3 benchmarks/runner/run_bench.py --validate
```

Run Tier A (deterministic zero-error gate, zero API quota):
```bash
python3 benchmarks/runner/run_bench.py --tier A
```

Run Tier C (live 5-arm Gemini Hydrogen Medium benchmark, `N = 3` repeats):
```bash
python3 benchmarks/runner/run_bench.py --tier C --repeats 3
```
