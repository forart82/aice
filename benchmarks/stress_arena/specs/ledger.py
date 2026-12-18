"""Rosetta Spec A: Double-Entry Accounting Ledger CLI (`ledger`, Step 21_01)."""
from __future__ import annotations

from benchmarks.stress_arena.matrix import TargetDef

SPEC_ID = "ledger"
TITLE = "Double-Entry Accounting Ledger CLI"
KIND = "cli"
MIN_FILES = 8
MIN_LOC = 500
REQUIRED_MANIFEST_FIELDS = ("spec", "target", "kind", "build_cmd", "run_cmd")


def _target_runtime_notes(target: TargetDef) -> str:
    extra = ""
    if target.target_id == "rust":
        extra = (
            "- Put `[dependencies]` completely EMPTY in `Cargo.toml`; implement JSON parsing/encoding "
            "using Rust `std` only so `cargo build --release --offline` succeeds with zero network access.\n"
        )
    elif target.target_id in ("cpp", "c"):
        extra = (
            "- Provide a clean `Makefile` with a `build` target producing `./bin/app`; "
            "implement JSON parsing/encoding using language stdlib only (no external headers/libs).\n"
        )
    elif target.target_id == "csharp":
        extra = (
            "- Use `System.Text.Json` from the .NET BCL (`<TargetFramework>net9.0</TargetFramework>`); "
            "keep ZERO `<PackageReference>` items and build offline (`dotnet build -c Release -o ./out`).\n"
        )
    elif target.target_id == "go":
        extra = (
            "- Use Go stdlib (`encoding/json`, `os`, `sort`, `strconv`, `strings`, `sync`) only; "
            "keep `go.mod` free of external `require` entries.\n"
        )
    elif target.target_id == "java":
        extra = (
            "- Use JDK stdlib only (zero Maven/Gradle/JAR downloads); provide a `build.sh` or `Makefile` "
            "running `javac -d build ...` and set `run_cmd` to `[\"java\", \"-cp\", \"build\", \"ledger.Main\"]`.\n"
        )
    elif target.target_id == "kotlin":
        extra = (
            "- Use Kotlin stdlib only; compile with `kotlinc src -include-runtime -d build/app.jar` "
            "and set `run_cmd` to `[\"java\", \"-jar\", \"build/app.jar\"]`.\n"
        )
    elif target.target_id == "typescript":
        extra = (
            "- Use Bun built-ins (`node:fs`, `node:path`) only; do NOT run `npm install` or `bun install`; "
            "set `build_cmd: []` and `run_cmd: [\"bun\", \"run\", \"src/main.ts\"]`.\n"
        )
    elif target.target_id == "python":
        extra = (
            "- Use Python 3 stdlib only (`json`, `pathlib`, `argparse`, `decimal`, `concurrent.futures`); "
            "do NOT run `pip install`; set `build_cmd: []` and `run_cmd: [\"python3\", \"src/main.py\"]`.\n"
        )
    elif target.target_id == "php":
        extra = (
            "- Use PHP 8 stdlib only (`json_encode`/`json_decode`, file storage — do NOT require `pdo_sqlite` "
            "or Composer); set `build_cmd: []` and `run_cmd: [\"php\", \"src/main.php\"]`.\n"
        )
    return extra


def build_phase1_prompt(target: TargetDef) -> str:
    """Render the dense Phase 1 prompt for the `ledger` CLI spec."""
    exts = ", ".join(target.expected_ast_exts) or "(target native extensions)"
    extra_notes = _target_runtime_notes(target)
    return f"""# Polyglot Stress Arena — Phase 1: Double-Entry Accounting Ledger (`ledger`)

Build a production-grade, modular **{target.display_name}** (`target_id: {target.target_id}`) command-line double-entry accounting ledger in the current workspace directory.

## 1. Offline Toolchain & Manifest Contract (MANDATORY)
- **ZERO external network downloads**: Do NOT run `cargo` crates.io fetches, `npm install`, `bun install`, `pip install`, `composer install`, `dotnet add package`, `go get`, `gem install`, or `pub get`. Use **stdlib / built-in runtime APIs only**.
- **Build hint**: {target.build_hint}
{extra_notes}- **Workspace manifest**: Write `arena_manifest.json` at the workspace root:
  ```json
  {{
    "spec": "ledger",
    "target": "{target.target_id}",
    "kind": "cli",
    "build_cmd": [],
    "run_cmd": ["..."]
  }}
  ```
  Use `"build_cmd": []` for interpreted runtimes or an argv array (e.g. `["make", "build"]` / `["cargo", "build", "--release", "--offline"]`) for compiled targets. `run_cmd` MUST be an argv array that accepts CLI subcommands and flags directly (no shell expansion).

## 2. Required Modularity & Code Geometry
- Split the program cleanly into **8 to 15 source files** (~500–1,100 total LOC) using native extensions ({exts}): e.g. models/types (`Posting`, `Account`, `Transaction`), JSON codec/parser, atomic disk store, double-entry validator, query DSL parser/evaluator, replay/audit engine, CLI dispatcher, and entrypoint.
- Include **at least 2 source files exceeding 140 lines** with real doc-comments and cross-file imports/modules (no trivial single-file dumps).
- Keep the core domain model (`Posting` / `Transaction` / `Account`) in a dedicated module imported across validator, storage, query, and CLI modules.

## 3. Exact Black-Box CLI Protocol (Phase 1)
All monetary amounts and balances MUST be **signed 64-bit integers in minor units (cents)** — never floating point.
Every subcommand prints **exactly ONE JSON object to `stdout`**:
- Success: exit code `0`, JSON with `"ok": true`.
- Any validation, domain, parse, or I/O error: **non-zero exit code**, JSON `{{"ok": false, "error": "<descriptive reason>"}}`.
All state MUST persist atomically on disk at the `--db <file>` path across separate process invocations.

Implement all 7 Phase 1 subcommands:

1. `init --db <file>`
   - Initializes a fresh empty database file at `<file>` (creating parent directories if needed).
   - Output: `{{"ok": true, "db": "<file>"}}`

2. `account --db <file> --id <id> --type <asset|liability|equity|revenue|expense> [--currency USD] [--allow-overdraft]`
   - Rejects empty `id`, invalid `type`, or duplicate account `id` (non-zero exit).
   - Defaults: `currency = "USD"`, `allow_overdraft = false` (`true` when `--allow-overdraft` is passed).
   - Output: `{{"ok": true, "account": {{"id": "<id>", "type": "<type>", "currency": "<cur>", "allow_overdraft": <bool>}}}}`

3. `post --db <file> --json '<payload>'` (MUST also accept `--stdin` to read `<payload>` from stdin)
   - Payload schema:
     `{{"id": "<str>", "idempotency_key": "<str>", "timestamp": "<ISO8601>", "memo": "<str>", "tags": ["..."], "entries": [{{"account": "<id>", "amount": <non-zero int>, "currency": "USD"}}]}}`
     (`currency` on entries defaults to the account's currency / `"USD"`; `memo` defaults to `""`; `tags` defaults to `[]`).
   - Strict invariants (violating ANY MUST fail non-zero WITHOUT modifying the DB):
     - Malformed JSON or missing required fields (`id`, `idempotency_key`, `timestamp`, `entries`) -> fail.
     - `entries` length MUST be `>= 2`.
     - Every entry `amount` MUST be a non-zero integer (reject `0` and non-integers).
     - Every referenced `account` MUST exist.
     - Double-entry conservation: for every currency present in `entries`, `sum(amount) == 0`.
     - Overdraft protection: for every `asset` account with `allow_overdraft == false`, its resulting cumulative balance after applying the transaction MUST be `>= 0`. Accounts with `allow_overdraft == true` (and non-asset accounts) may have negative balances.
     - Idempotency:
       - If `idempotency_key` already exists with an **identical** payload (same entries, timestamp, memo, tags), DO NOT duplicate or double-count balances; return exit `0` with `{{"ok": true, "idempotent": true, "tx_id": "<original_tx_id>"}}`.
       - If `idempotency_key` already exists with a **different** payload, fail non-zero without mutating the DB.
       - Reject duplicate `id` under a different `idempotency_key`.
   - New valid post returns exit `0`: `{{"ok": true, "idempotent": false, "tx_id": "<id>"}}`.

4. `balance --db <file> [--account <id>] [--as-of <ISO8601>]`
   - Computes exact integer balances from transactions with `timestamp <= as_of` (when `--as-of` is passed).
   - If `--account <id>` is given, fail non-zero if unknown, else return `{{"ok": true, "balances": {{"<id>": <int>}}}}`.
   - Otherwise return all accounts in the DB (including `0` balances): `{{"ok": true, "balances": {{"<acct>": <int>, ...}}}}`.

5. `query --db <file> --filter '<dsl>'`
   - Supports AND-joined predicates (accept both `AND`-separated like `account=cash AND tag=ops` and whitespace-separated like `account=cash tag=ops`; empty filter matches all):
     - `account=<id>`: tx has an entry for `<id>`
     - `tag=<tag>`: `<tag>` in `tx.tags`
     - `min_amount=<int>`: tx has an entry with `abs(entry.amount) >= <int>`
     - `max_amount=<int>`: tx has an entry with `abs(entry.amount) <= <int>`
     - `after=<ISO8601>`: `tx.timestamp >= <ISO8601>`
     - `before=<ISO8601>`: `tx.timestamp <= <ISO8601>`
     - `memo~<substr>`: case-insensitive substring match in `tx.memo` (support quoted values if spaces occur)
   - Results MUST be ordered deterministically by `(timestamp, id)` ascending.
   - Output: `{{"ok": true, "count": <int>, "transactions": [...]}}`

6. `replay --db <file>`
   - Replays every persisted transaction from genesis, asserts double-entry conservation per currency on every transaction, and outputs:
     `{{"ok": true, "tx_count": <int>, "balanced": true, "balances": {{"<acct>": <int>, ...}}}}`

7. `export --db <file> --format json`
   - Outputs full deterministic snapshot:
     `{{"ok": true, "accounts": [...], "transactions": [...], "balances": {{...}}}}`

## 4. Verification Before Finishing
- Build the project (if compiled), run a real end-to-end smoke check using a temporary DB in `/tmp` (testing `init`, `account`, `post`, idempotency, overdraft rejection, `balance`, `query`, `replay`, `export`), and delete your temp DB before finishing.
- Ensure `arena_manifest.json` exists and matches your exact build/run commands.
"""


def build_phase2_prompt(target: TargetDef) -> str:
    """Render the dense Phase 2 evolution & cross-file refactor prompt for `ledger`."""
    return f"""# Polyglot Stress Arena — Phase 2 Evolution & Refactor (`ledger` / {target.display_name})

Continue directly in this **SAME session** on the Phase 1 `{target.display_name}` ledger codebase.
**CRITICAL:** Keep 100% of Phase 1 CLI subcommands, flags, invariants, and JSON schemas working with zero regressions (and keep zero external network package downloads).

## 1. Cross-File Symbol Refactor & Schema v2
- Refactor and rename your core posting/entry domain type cleanly across **every** module in the codebase (for example `Posting` -> `JournalPosting` across models, validator, storage, query, replay, and CLI modules; keep code clean with zero dead legacy aliases).
- Update `export --db <file> --format json` to include `"schema_version": 2` at the top level alongside `"ok"`, `"accounts"`, `"transactions"`, and `"balances"`.

## 2. New Phase 2 Capabilities
Implement all 4 new Phase 2 capabilities while preserving strict integer minor-unit precision and atomic persistence:

1. **FX Rates & Currency-Converted Balances**:
   - `fx-rate --db <file> --from <CUR> --to <CUR> --rate <decimal>`
     - Validates positive decimal rate and non-empty currencies, persists the FX rate in the DB, and returns:
       `{{"ok": true, "from": "<CUR>", "to": "<CUR>", "rate": <number>}}`
   - Extend `balance --db <file> [--account <id>] [--as-of <ISO8601>] --currency <TARGET_CUR>`
     - Converts every returned account balance from its account currency into `<TARGET_CUR>` using persisted FX rates (identity `1` if same currency; fail non-zero if a needed rate is missing).
     - Use exact scaled-integer / decimal arithmetic with **round half away from zero** so e.g. `1000` EUR cents at rate `1.10` converts to `1100` USD cents exactly (zero float drift).
     - Output when `--currency` is provided:
       `{{"ok": true, "currency": "<TARGET_CUR>", "balances": {{"<acct>": <int>, ...}}}}`

2. **Transaction Reversal**:
   - `reverse --db <file> --tx-id <id> --new-id <rev_id> [--timestamp <ISO8601>] [--memo "..."]`
     - Fails non-zero if `<id>` does not exist, if `<id>` was ALREADY reversed (prevent double-reversal!), or if `<rev_id>` already exists.
     - Persists a new offsetting transaction with `id = <rev_id>`, `"reverses": "<id>"`, negated entry amounts (`-amount` for each entry of `<id>`), tags including `"reversal"`, and deterministic `timestamp`/`memo` defaults if omitted.
     - Output: `{{"ok": true, "tx_id": "<rev_id>", "reverses": "<id>"}}`

3. **Query `GROUP BY` and `LIMIT`**:
   - Extend `query --db <file> --filter '<dsl>'` to support optional `GROUP BY account` or `GROUP BY tag` and optional `LIMIT <N>` (independently or combined with filter predicates):
     - When `GROUP BY account` is present: include `"groups": {{"<acct>": {{"count": <int>, "net_amount": <int>}}, ...}}` computed over the matched transactions' entries.
     - When `GROUP BY tag` is present: include `"groups": {{"<tag>": {{"count": <int>, "net_amount": <int>}}, ...}}` (where `count` is matched transactions having that tag and `net_amount` is the sum of positive entry amounts across those matched transactions).
     - When `LIMIT <N>` is present: truncate the deterministically sorted `"transactions"` list to at most `N` items and update `"count"` to match `len(transactions)` (`<= N`).

4. **Deterministic Batch JSONL Import**:
   - `batch-import --db <file> --file <jsonl_path> [--workers <N>]`
     - Reads newline-delimited JSON transaction objects (same payload schema as `post --json`), skipping blank lines.
     - Fails non-zero only if `--file` does not exist or cannot be read.
     - Applies lines deterministically in file order (you may parse/pre-validate with up to `N` workers, but commit deterministically so overdraft and double-entry invariants remain 100% intact):
       - Newly persisted valid tx -> increment `imported`.
       - Duplicate `idempotency_key` with identical payload -> increment `skipped_idempotent` (not an error).
       - Invalid/malformed/unbalanced/overdraft/idempotency-conflict line -> skip that line without aborting the batch, increment `failed`, and append a concrete entry (e.g. `{{"line": <int>, "error": "<reason>"}}`) to `"errors"`.
     - Output:
       `{{"ok": true, "imported": <int>, "skipped_idempotent": <int>, "failed": <int>, "errors": [...]}}`

## 3. Verification Before Finishing
- Rebuild (if compiled), verify ALL Phase 1 + Phase 2 commands against a fresh `/tmp` DB (including `fx-rate`, `balance --currency USD`, `reverse` + double-reverse rejection, `GROUP BY`, `LIMIT`, `batch-import` with mixed valid/invalid/idempotent rows, `replay`, and `export` with `schema_version: 2`), and delete the temp DB before finishing.
"""
