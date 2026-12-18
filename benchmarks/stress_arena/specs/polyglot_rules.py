"""Rosetta Spec B: Polyglot Rules & Schema Validator (`polyglot_rules`, Step 21_01)."""
from __future__ import annotations

from benchmarks.stress_arena.matrix import TargetDef

SPEC_ID = "polyglot_rules"
TITLE = "Polyglot Rules & Schema Validator"
KIND = "cli"
MIN_FILES = 13  # >= 6 host source files + 7 rules_pack companion files
MIN_LOC = 550
REQUIRED_MANIFEST_FIELDS = ("spec", "target", "kind", "build_cmd", "run_cmd")


def _host_runtime_notes(target: TargetDef) -> str:
    tid = target.target_id
    if tid == "rust":
        return (
            "- Keep `[dependencies]` EMPTY in `Cargo.toml`; implement SQL/GraphQL/JSONC/YAML/TOML/Markdown "
            "parsers using Rust `std` only so `cargo build --release --offline` builds with zero network access.\n"
        )
    if tid == "cpp":
        return (
            "- Provide a `Makefile` with `build` compiling C++20 stdlib-only sources into `./bin/app`.\n"
        )
    if tid == "go":
        return (
            "- Use Go stdlib only (`encoding/json`, `os`, `path/filepath`, `regexp`, `sort`, `strings`) "
            "with zero third-party entries in `go.mod`.\n"
        )
    if tid == "csharp":
        return (
            "- Use .NET BCL (`System.Text.Json`, `System.Text.RegularExpressions`) with ZERO `<PackageReference>` "
            "items; build offline via `dotnet build -c Release -o ./out`.\n"
        )
    if tid == "typescript":
        return (
            "- Use Bun built-ins (`node:fs`, `node:path`) only (zero `npm`/`bun install`); "
            "set `build_cmd: []` and `run_cmd: [\"bun\", \"run\", \"src/main.ts\"]`.\n"
        )
    if tid == "python":
        return (
            "- Use Python 3 stdlib only (`json`, `tomllib`, `re`, `pathlib`, `argparse`) — do NOT import PyYAML; "
            "write a clean stdlib YAML subset parser; set `build_cmd: []`, `run_cmd: [\"python3\", \"src/main.py\"]`.\n"
        )
    if tid == "php":
        return (
            "- Use PHP 8 stdlib only (zero Composer install); set `build_cmd: []`, `run_cmd: [\"php\", \"src/main.php\"]`.\n"
        )
    if tid == "bash":
        return (
            "- Structure the CLI across `>= 6` modular `.sh` files under `src/` (`src/main.sh`, `src/sql_parser.sh`, "
            "`src/gql_parser.sh`, `src/config_parser.sh`, `src/validator.sh`, `src/formatter.sh`). You may invoke "
            "`python3` stdlib as an embedded helper for strict JSON/JSONC/SARIF encoding/parsing while keeping "
            "orchestration, file checks, and parsing modules cleanly split in Bash. Set `build_cmd: []`, `run_cmd: [\"bash\", \"src/main.sh\"]`.\n"
        )
    return f"- **Build hint**: {target.build_hint}\n"


def build_phase1_prompt(target: TargetDef) -> str:
    """Render the dense Phase 1 prompt for the `polyglot_rules` spec."""
    exts = ", ".join(target.expected_ast_exts) or "(target native extensions)"
    host_notes = _host_runtime_notes(target)
    return f"""# Polyglot Stress Arena — Phase 1: Polyglot Rules & Schema Validator (`polyglot_rules`)

Build a modular **{target.display_name}** (`target_id: {target.target_id}`) cross-schema policy validator CLI **AND** an accompanying multi-format `rules_pack/` workspace fixture in the current directory.

## 1. Offline Toolchain & Manifest Contract (MANDATORY)
- **ZERO external network downloads**: Use **stdlib / built-in runtime APIs only** (no crates.io, npm, PyPI, Composer, NuGet, go get, or RubyGems fetches).
{host_notes}- **Workspace manifest**: Write `arena_manifest.json` at the workspace root:
  ```json
  {{
    "spec": "polyglot_rules",
    "target": "{target.target_id}",
    "kind": "cli",
    "build_cmd": [],
    "run_cmd": ["..."]
  }}
  ```
  `run_cmd` MUST be an argv array invoking the CLI directly (no shell expansion).

## 2. Required Workspace Geometry (Host Code + `rules_pack/`)
- **Host CLI code**: At least **6 modular source files** ({exts}) with **at least 2 source files exceeding 140 lines**, doc-comments, and cross-file imports (e.g. models/types including `RuleFinding` and `PackValidator`, SQL DDL + `$$` stripper, GraphQL parser, JSONC/YAML/TOML/Markdown parsers, cross-reference engine, CLI entrypoint).
- **Companion `rules_pack/` directory** (MUST exist in workspace and pass your own CLI cleanly with **zero findings**):
  1. `rules_pack/migrations/V1__init.sql`: real DDL with `CREATE TABLE` statements (e.g. `accounts`, `invoices`) PLUS a PostgreSQL `$$ ... $$` function block (which may contain a comment or string mentioning `CREATE TABLE fake_inside_dollar` to prove `$$` stripping!).
  2. `rules_pack/schema.graphql`: GraphQL SDL with `type` declarations (e.g. `type Account`, `type Invoice`) and `#` comments.
  3. `rules_pack/policies.jsonc`: JSONC containing `//` line comments, `/* ... */` block comments, and trailing commas, with exact schema:
     ```jsonc
     {{
       // Core policy definitions
       "policies": [
         {{
           "id": "RULE-001",
           "domain": "billing",
           "table": "accounts",
           "graphql_type": "Account",
           "severity": "error",
           "description": "Accounts must map cleanly to GraphQL Account type.",
           "deprecated": false,
         }},
       ],
     }}
     ```
     (`deprecated` is optional, defaulting to `false`; valid `severity` values are `"info"`, `"warning"`, `"error"`, `"critical"`).
  4. `rules_pack/config.yaml`: top-level `max_warnings: 2` and `blocked_severities:` YAML list (e.g. `- critical`).
  5. `rules_pack/settings.toml`: top-level `allowed_domains = ["billing", "identity", "audit"]`.
  6. `rules_pack/RULES.md`: YAML frontmatter bounded by `---` lines containing `pack_version: "1.0.0"`, followed by `## RULE-001` (etc.) Markdown headings documenting every policy ID in `policies.jsonc`.
  7. `rules_pack/run_check.sh`: executable (`chmod +x`) Bash script that resolves the workspace root relative to itself and runs the built CLI `validate` and `summary` against `rules_pack/`, exiting `0`.

## 3. Exact Black-Box CLI Contract (Phase 1)
The CLI MUST work on **ANY** `--pack <dir>` directory (both the workspace `rules_pack/` and arbitrary external test packs passed by the verifier — never hardcode paths or counts!).
Every command prints **one JSON object to `stdout`**.

### Subcommand 1: `validate --pack <dir> [--strict]`
Output JSON:
```json
{{
  "ok": true,
  "valid": true,
  "pack": "<dir>",
  "tables": ["accounts", "invoices"],
  "graphql_types": ["Account", "Invoice"],
  "rules_checked": 2,
  "findings": [
    {{"code": "...", "severity": "error|warning|info", "file": "...", "message": "..."}}
  ]
}}
```
Exit code: **`0` if `valid == true`, non-zero if `valid == false` or pack missing/unparseable**.
(When `--pack <dir>` is missing or syntax fails, still emit JSON with `"valid": false` and a finding with `MISSING_FILE` or `INVALID_SYNTAX` and exit non-zero.)

Implement ALL of these exact validation checks and finding codes:
1. **`MISSING_FILE`** (`severity: "error"`): `--pack <dir>` does not exist, or any required artifact is missing (`migrations/*.sql`, `schema.graphql`, `policies.jsonc`, `config.yaml`, `settings.toml`, `RULES.md`).
2. **`INVALID_SYNTAX`** (`severity: "error"`): unparseable `policies.jsonc` (after stripping `//`, `/* */` comments outside string literals and removing trailing commas before `]`/`}}`), malformed `config.yaml` or `settings.toml`, or missing/broken `---` YAML frontmatter / `pack_version` in `RULES.md`.
3. **SQL table extraction** (`migrations/*.sql`):
   - Strip `--` line comments, `/* ... */` block comments, single-quoted strings, and PostgreSQL dollar-quoted blocks (`$$ ... $$` and `$tag$ ... $tag$`) BEFORE scanning for `CREATE TABLE [IF NOT EXISTS] [schema.]<name>`.
   - A `CREATE TABLE` inside `--`, `/* */`, or `$$ ... $$` MUST be ignored!
4. **GraphQL type extraction** (`schema.graphql`):
   - Strip `#` comments and extract all `type <TypeName>` declarations.
5. **Cross-reference checks per policy in `policies.jsonc`**:
   - **`MISSING_SQL_TABLE`** (`error`): `policy.table` is not present in extracted SQL tables.
   - **`MISSING_GQL_TYPE`** (`error`): `policy.graphql_type` is not present in extracted GraphQL types.
   - **`UNKNOWN_RULE_DOC`** (`error`): `RULES.md` does not contain a `## <policy.id>` heading (or frontmatter `pack_version` is missing/empty).
   - **`DOMAIN_NOT_ALLOWED`** (`error`): `policy.domain` is not in `settings.toml` top-level `allowed_domains`.
   - **Warning checks** (`severity: "warning"`): emit a warning finding (e.g. `DEPRECATED_POLICY` or `MISSING_DESCRIPTION`) for any policy where `deprecated` is `true` OR `description` is missing/empty/whitespace-only. (Policies with `deprecated: false` and non-empty `description` produce zero warnings.)
   - **`SEVERITY_THRESHOLD`** (`error`): emit when:
     - ANY policy has its `severity` listed in `config.yaml` `blocked_severities`, OR
     - Total warning findings count exceeds `config.yaml` `max_warnings`, OR
     - `--strict` flag is passed AND warning findings count is `> 0`.
6. `valid` MUST be `true` iff there are ZERO `"error"` findings (clean valid packs with non-deprecated, documented policies produce `"findings": []`).

### Subcommand 2: `summary --pack <dir>`
Output JSON (exit `0` on valid readable pack, non-zero if missing/broken):
```json
{{
  "ok": true,
  "table_count": 2,
  "graphql_type_count": 2,
  "policy_count": 2,
  "migration_files": ["V1__init.sql"],
  "pack_version": "1.0.0"
}}
```
(`migration_files` lists sorted basenames of `.sql` files in `<pack>/migrations/`).

## 4. Verification Before Finishing
- Build (if compiled), run `validate` and `summary` against `rules_pack/`, run `rules_pack/run_check.sh`, and test at least one broken temporary pack in `/tmp` (then delete `/tmp` scratch files) to confirm non-zero exits and exact finding codes.
- Confirm `arena_manifest.json` is valid JSON.
"""


def build_phase2_prompt(target: TargetDef) -> str:
    """Render the dense Phase 2 evolution & cross-file refactor prompt for `polyglot_rules`."""
    return f"""# Polyglot Stress Arena — Phase 2 Evolution & Refactor (`polyglot_rules` / {target.display_name})

Continue directly in this **SAME session** on the Phase 1 `{target.display_name}` validator and `rules_pack/`.
**CRITICAL:** Keep 100% of Phase 1 `validate` and `summary` behavior working with zero regressions (and zero external network downloads).

## 1. Cross-File Symbol Refactor
- Refactor and rename a core domain symbol cleanly across **all** host source modules (for example `RuleFinding` -> `DiagnosticFinding` or `PackValidator` -> `CrossSchemaValidator`), updating all imports, types, and doc-comments cleanly.

## 2. Evolve Workspace `rules_pack/` to v2
Update the workspace `rules_pack/` cleanly so it stays 100% valid (`findings: []`):
- Add `rules_pack/migrations/V2__audit_events.sql` containing a PostgreSQL `$$ ... $$` function block AND `CREATE TABLE audit_events (...)`.
- Add `type AuditEvent {{ ... }}` to `rules_pack/schema.graphql`.
- Add a new policy referencing `audit_events` and `AuditEvent` (with valid domain, non-empty description, `deprecated: false`) to `rules_pack/policies.jsonc`.
- Update `rules_pack/config.yaml`, `rules_pack/settings.toml` (ensure `"audit"` is in `allowed_domains`), `rules_pack/RULES.md` (bump `pack_version: "2.0.0"` and add the matching `## RULE-...` heading), and `rules_pack/run_check.sh` (verify `validate`, `summary`, `diff-migrations`, and `validate --format sarif` all exit `0`).

## 3. New Phase 2 CLI Capabilities
Implement all 3 Phase 2 features on ANY `--pack <dir>`:

1. **Migration Diff Command (`diff-migrations --pack <dir>`)**:
   - Scans `<pack>/migrations/V<N>__*.sql` sorted by numeric version `N` ascending (then filename).
   - Computes tables introduced by each migration file (respecting SQL comment and `$$ ... $$` stripping) and outputs exit `0` JSON:
     ```json
     {{
       "ok": true,
       "migrations": [
         {{"version": "V1", "file": "V1__init.sql", "tables_added": ["accounts", "invoices"]}},
         {{"version": "V2", "file": "V2__audit_events.sql", "tables_added": ["audit_events"]}}
       ]
     }}
     ```
   - Fail non-zero if `--pack <dir>` or `migrations/` does not exist.

2. **Duplicate Migration Version Detection in `validate`**:
   - If two or more migration files in `<pack>/migrations/` share the same version prefix (e.g. `V1__a.sql` and `V1__b.sql` both have version `"V1"`), emit finding:
     `{{"code": "DUPLICATE_MIGRATION_VERSION", "severity": "error", "file": "<filename>", "message": "..."}}`
     and mark `"valid": false` (exit non-zero).

3. **SARIF 2.1.0 Output Format (`validate --pack <dir> [--strict] --format sarif`)**:
   - Accept `--format json` (default, unchanged Phase 1 JSON) and `--format sarif`.
   - With `--format sarif`, print valid SARIF 2.1.0 JSON on stdout:
     ```json
     {{
       "version": "2.1.0",
       "runs": [
         {{
           "tool": {{
             "driver": {{
               "name": "polyglot-rules-validator",
               "version": "2.0.0"
             }}
           }},
           "results": [
             {{
               "ruleId": "<finding.code>",
               "level": "error|warning|note",
               "message": {{"text": "<finding.message>"}},
               "locations": [
                 {{"physicalLocation": {{"artifactLocation": {{"uri": "<finding.file>"}}}}}}
               ]
             }}
           ]
         }}
       ]
     }}
     ```
   - On a clean valid pack, `runs[0].results` MUST be `[]` and exit code `0`.
   - On an invalid pack, `runs[0].results` MUST contain one result per finding and exit code MUST be non-zero.

## 4. Verification Before Finishing
- Rebuild (if compiled), run `rules_pack/run_check.sh`, test `diff-migrations`, `validate --format sarif` on both `rules_pack/` and a temporary broken pack + duplicate-version pack in `/tmp`, and clean up `/tmp` scratch files before finishing.
"""
