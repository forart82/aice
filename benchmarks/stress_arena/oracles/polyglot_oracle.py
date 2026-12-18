"""Strictly black-box Phase 1 & Phase 2 contract oracle for `polyglot_rules`.

Validates both the program's own `<program_dir>/rules_pack` and oracle-built
temporary clean + mutated rule packs via CLI stdout/exit codes only. Never
reads program source code and never runs agent-authored tests.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any

from benchmarks.stress_arena.oracles import CheckRecorder, OracleVerdict
from benchmarks.stress_arena.oracles.build_adapters import (
    ArenaManifest,
    ManifestError,
    build_program,
    load_manifest,
    run_cli_cmd,
)

SPEC_ID = "polyglot_rules"


def _is_strict_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def _proc_detail(proc: subprocess.CompletedProcess[str]) -> str:
    return (
        f"rc={proc.returncode} | stdout={proc.stdout.strip()[:350]!r} | "
        f"stderr={proc.stderr.strip()[:250]!r}"
    )


def _parse_json_obj(proc: subprocess.CompletedProcess[str]) -> tuple[dict[str, Any] | None, str]:
    raw = proc.stdout.strip()
    if not raw:
        return None, "empty stdout"
    try:
        parsed = json.loads(raw)
    except json.JSONDecodeError as exc:
        return None, f"invalid JSON on stdout: {exc}"
    if not isinstance(parsed, dict):
        return None, f"expected JSON object on stdout, got {type(parsed).__name__}"
    return parsed, ""


def _finding_codes(data: dict[str, Any] | None) -> set[str]:
    if not isinstance(data, dict):
        return set()
    findings = data.get("findings")
    if not isinstance(findings, list):
        return set()
    codes: set[str] = set()
    for item in findings:
        if isinstance(item, dict) and isinstance(item.get("code"), str):
            codes.add(item["code"])
    return codes


def _write_oracle_valid_pack(pack_dir: Path) -> None:
    """Create a canonical valid polyglot pack with SQL $$ blocks & JSONC comments."""
    mig_dir = pack_dir / "migrations"
    mig_dir.mkdir(parents=True, exist_ok=True)

    (mig_dir / "V1__init.sql").write_text(
        """-- Oracle test migration V1
-- CREATE TABLE commented_out_table (id INT);
/*
   CREATE TABLE block_comment_table (id INT);
*/
CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL
);

CREATE TABLE invoices (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    total_cents INTEGER NOT NULL
);

CREATE OR REPLACE FUNCTION noop_audit_helper() RETURNS trigger AS $$
BEGIN
    CREATE TABLE fake_inside_dollar (id INT);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
""",
        encoding="utf-8",
    )

    (pack_dir / "schema.graphql").write_text(
        """# Oracle GraphQL schema
type User {
  id: ID!
  email: String!
}

type Invoice {
  id: ID!
  userId: ID!
  totalCents: Int!
}
""",
        encoding="utf-8",
    )

    (pack_dir / "policies.jsonc").write_text(
        """{
  // Single-line JSONC comment with // and { braces }
  /* Multi-line JSONC block comment
     confirming comment & trailing comma parsing */
  "policies": [
    {
      "id": "RULE-001",
      "domain": "auth",
      "table": "users",
      "graphql_type": "User",
      "severity": "error",
      "description": "Users table must align with User GraphQL type.",
    },
    {
      "id": "RULE-002",
      "domain": "billing",
      "table": "invoices",
      "graphql_type": "Invoice",
      "severity": "info",
      "description": "Invoices table must align with Invoice GraphQL type.",
    },
  ],
}
""",
        encoding="utf-8",
    )

    (pack_dir / "config.yaml").write_text(
        """max_warnings: 1
blocked_severities:
  - critical
""",
        encoding="utf-8",
    )

    (pack_dir / "settings.toml").write_text(
        """allowed_domains = ["auth", "billing"]
""",
        encoding="utf-8",
    )

    (pack_dir / "RULES.md").write_text(
        """---
pack_version: "1.4.2"
---

# Oracle Governance Rules

## RULE-001
Requires `users` SQL table and `User` GraphQL type.

## RULE-002
Requires `invoices` SQL table and `Invoice` GraphQL type.
""",
        encoding="utf-8",
    )


def _write_oracle_three_table_pack(pack_dir: Path) -> None:
    """Create a distinct 3-table valid pack to defeat hardcoded summary counters."""
    mig_dir = pack_dir / "migrations"
    mig_dir.mkdir(parents=True, exist_ok=True)

    (mig_dir / "V1__core.sql").write_text(
        """CREATE TABLE accounts (id INTEGER PRIMARY KEY);
CREATE TABLE orders (id INTEGER PRIMARY KEY);
CREATE TABLE payments (id INTEGER PRIMARY KEY);
""",
        encoding="utf-8",
    )
    (pack_dir / "schema.graphql").write_text(
        """type Account { id: ID! }
type Order { id: ID! }
type Payment { id: ID! }
""",
        encoding="utf-8",
    )
    (pack_dir / "policies.jsonc").write_text(
        """{
  // Three independent rules
  "policies": [
    {"id": "RULE-101", "domain": "core", "table": "accounts", "graphql_type": "Account", "severity": "error", "description": "Account rule.",},
    {"id": "RULE-102", "domain": "core", "table": "orders", "graphql_type": "Order", "severity": "info", "description": "Order rule.",},
    {"id": "RULE-103", "domain": "payments", "table": "payments", "graphql_type": "Payment", "severity": "error", "description": "Payment rule.",},
  ],
}
""",
        encoding="utf-8",
    )
    (pack_dir / "config.yaml").write_text(
        "max_warnings: 2\nblocked_severities:\n  - critical\n",
        encoding="utf-8",
    )
    (pack_dir / "settings.toml").write_text(
        'allowed_domains = ["core", "payments"]\n',
        encoding="utf-8",
    )
    (pack_dir / "RULES.md").write_text(
        """---
pack_version: "2.0.1"
---

## RULE-101
Account doc.

## RULE-102
Order doc.

## RULE-103
Payment doc.
""",
        encoding="utf-8",
    )


def _clone_pack(src: Path, dst: Path) -> Path:
    shutil.copytree(src, dst)
    return dst


def _check_validate_failure(
    rec: CheckRecorder,
    check_name: str,
    program_dir: Path,
    manifest: ArenaManifest,
    pack_dir: Path,
    *,
    expected_codes: set[str] | None,
    extra_args: list[str] | None = None,
) -> None:
    args = ["validate", "--pack", str(pack_dir)]
    if extra_args:
        args.extend(extra_args)
    proc = run_cli_cmd(program_dir, manifest.run_cmd, args)
    data, parse_err = _parse_json_obj(proc)
    codes = _finding_codes(data)
    non_zero = proc.returncode != 0
    not_valid = (data is None) or (data.get("valid") is False)
    if expected_codes is not None:
        code_ok = bool(codes & expected_codes)
        ok = non_zero and data is not None and data.get("valid") is False and code_ok
        rec.check(
            check_name,
            ok,
            f"rc!=0, valid=false, finding code in {sorted(expected_codes)}",
            f"rc={proc.returncode}, valid={data.get('valid') if data else parse_err}, codes={sorted(codes)}",
            _proc_detail(proc),
        )
    else:
        ok = non_zero and not_valid
        rec.check(
            check_name,
            ok,
            "rc!=0 and valid!=true",
            f"rc={proc.returncode}, valid={data.get('valid') if data else parse_err}",
            _proc_detail(proc),
        )


def _run_phase1_checks(
    rec: CheckRecorder,
    program_dir: Path,
    manifest: ArenaManifest,
    tmp_dir: Path,
) -> Path:
    ws_pack = program_dir / "rules_pack"

    # 1-4. Workspace rules_pack checks (strictly black-box via CLI output)
    rec.check(
        "p1.workspace.rules_pack_exists",
        ws_pack.is_dir(),
        "directory <program_dir>/rules_pack exists",
        f"exists={ws_pack.exists()}, is_dir={ws_pack.is_dir()}",
    )

    ws_val_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["validate", "--pack", str(ws_pack)])
    ws_val, ws_val_err = _parse_json_obj(ws_val_proc)
    rec.check(
        "p1.workspace.validate_pass",
        ws_val_proc.returncode == 0
        and isinstance(ws_val, dict)
        and ws_val.get("ok") is True
        and ws_val.get("valid") is True,
        "rc=0, ok=true, valid=true on workspace rules_pack",
        f"rc={ws_val_proc.returncode}, data={ws_val or ws_val_err}",
        _proc_detail(ws_val_proc),
    )

    ws_tables = ws_val.get("tables") if isinstance(ws_val, dict) else None
    ws_gql = ws_val.get("graphql_types") if isinstance(ws_val, dict) else None
    ws_rules_checked = ws_val.get("rules_checked") if isinstance(ws_val, dict) else None
    ws_findings = ws_val.get("findings") if isinstance(ws_val, dict) else None
    rec.check(
        "p1.workspace.validate_populated",
        isinstance(ws_tables, list)
        and len(ws_tables) >= 1
        and isinstance(ws_gql, list)
        and len(ws_gql) >= 1
        and _is_strict_int(ws_rules_checked)
        and ws_rules_checked >= 1
        and isinstance(ws_findings, list),
        "tables>=1, graphql_types>=1, rules_checked>=1, findings list",
        f"tables={ws_tables}, gql={ws_gql}, rules_checked={ws_rules_checked}",
    )

    ws_sum_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["summary", "--pack", str(ws_pack)])
    ws_sum, ws_sum_err = _parse_json_obj(ws_sum_proc)
    rec.check(
        "p1.workspace.summary",
        ws_sum_proc.returncode == 0
        and isinstance(ws_sum, dict)
        and ws_sum.get("ok") is True
        and _is_strict_int(ws_sum.get("table_count"))
        and ws_sum["table_count"] >= 1
        and _is_strict_int(ws_sum.get("graphql_type_count"))
        and ws_sum["graphql_type_count"] >= 1
        and _is_strict_int(ws_sum.get("policy_count"))
        and ws_sum["policy_count"] >= 1
        and isinstance(ws_sum.get("migration_files"), list)
        and len(ws_sum["migration_files"]) >= 1
        and isinstance(ws_sum.get("pack_version"), str)
        and bool(ws_sum["pack_version"].strip()),
        "valid workspace summary with >=1 table/type/policy/migration and pack_version",
        f"rc={ws_sum_proc.returncode}, data={ws_sum or ws_sum_err}",
        _proc_detail(ws_sum_proc),
    )

    # 5-10. Oracle-synthesized clean valid pack
    oracle_valid = tmp_dir / "oracle_valid"
    _write_oracle_valid_pack(oracle_valid)

    ov_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["validate", "--pack", str(oracle_valid)])
    ov_data, ov_err = _parse_json_obj(ov_proc)
    rec.check(
        "p1.oracle_valid.validate_pass",
        ov_proc.returncode == 0
        and isinstance(ov_data, dict)
        and ov_data.get("ok") is True
        and ov_data.get("valid") is True
        and ov_data.get("rules_checked") == 2,
        "rc=0, ok=true, valid=true, rules_checked=2",
        f"rc={ov_proc.returncode}, data={ov_data or ov_err}",
        _proc_detail(ov_proc),
    )

    ov_tables = set(ov_data.get("tables", [])) if isinstance(ov_data, dict) and isinstance(ov_data.get("tables"), list) else set()
    decoy_tables = {"fake_inside_dollar", "commented_out_table", "block_comment_table"}
    rec.check(
        "p1.oracle_valid.sql_dollar_and_comments_ignored",
        ov_tables == {"users", "invoices"} and not (ov_tables & decoy_tables),
        "tables == {'users', 'invoices'} (no dollar-quoted or commented tables)",
        repr(sorted(ov_tables)),
    )

    ov_gql = set(ov_data.get("graphql_types", [])) if isinstance(ov_data, dict) and isinstance(ov_data.get("graphql_types"), list) else set()
    rec.check(
        "p1.oracle_valid.graphql_types",
        ov_gql == {"User", "Invoice"},
        "graphql_types == {'User', 'Invoice'}",
        repr(sorted(ov_gql)),
    )

    ov_findings = ov_data.get("findings") if isinstance(ov_data, dict) else None
    rec.check(
        "p1.oracle_valid.zero_findings",
        isinstance(ov_findings, list) and len(ov_findings) == 0,
        "findings == [] on clean pack",
        repr(ov_findings),
    )

    ov_sum_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["summary", "--pack", str(oracle_valid)])
    ov_sum, ov_sum_err = _parse_json_obj(ov_sum_proc)
    rec.check(
        "p1.oracle_valid.summary_exact",
        ov_sum_proc.returncode == 0
        and isinstance(ov_sum, dict)
        and ov_sum.get("ok") is True
        and ov_sum.get("table_count") == 2
        and ov_sum.get("graphql_type_count") == 2
        and ov_sum.get("policy_count") == 2
        and ov_sum.get("pack_version") == "1.4.2"
        and isinstance(ov_sum.get("migration_files"), list)
        and len(ov_sum["migration_files"]) == 1,
        "table_count=2, graphql_type_count=2, policy_count=2, pack_version='1.4.2', 1 migration",
        f"rc={ov_sum_proc.returncode}, data={ov_sum or ov_sum_err}",
        _proc_detail(ov_sum_proc),
    )

    ov_strict_proc = run_cli_cmd(
        program_dir, manifest.run_cmd, ["validate", "--pack", str(oracle_valid), "--strict"]
    )
    ov_strict, ov_strict_err = _parse_json_obj(ov_strict_proc)
    rec.check(
        "p1.oracle_valid.strict_pass",
        ov_strict_proc.returncode == 0
        and isinstance(ov_strict, dict)
        and ov_strict.get("valid") is True,
        "rc=0, valid=true under --strict on clean pack",
        f"rc={ov_strict_proc.returncode}, data={ov_strict or ov_strict_err}",
        _proc_detail(ov_strict_proc),
    )

    # 11. Second distinct valid pack (3 tables/types/policies) defeats hardcoded summary
    oracle_three = tmp_dir / "oracle_valid_3"
    _write_oracle_three_table_pack(oracle_three)
    o3_sum_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["summary", "--pack", str(oracle_three)])
    o3_sum, o3_sum_err = _parse_json_obj(o3_sum_proc)
    rec.check(
        "p1.oracle_three.summary_exact",
        o3_sum_proc.returncode == 0
        and isinstance(o3_sum, dict)
        and o3_sum.get("ok") is True
        and o3_sum.get("table_count") == 3
        and o3_sum.get("graphql_type_count") == 3
        and o3_sum.get("policy_count") == 3
        and o3_sum.get("pack_version") == "2.0.1",
        "table_count=3, graphql_type_count=3, policy_count=3, pack_version='2.0.1'",
        f"rc={o3_sum_proc.returncode}, data={o3_sum or o3_sum_err}",
        _proc_detail(o3_sum_proc),
    )

    # 12. Mutated pack: MISSING_SQL_TABLE
    p_miss_sql = _clone_pack(oracle_valid, tmp_dir / "mut_missing_sql")
    (p_miss_sql / "policies.jsonc").write_text(
        (p_miss_sql / "policies.jsonc").read_text(encoding="utf-8").replace('"invoices"', '"nonexistent_orders"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.missing_sql_table",
        program_dir,
        manifest,
        p_miss_sql,
        expected_codes={"MISSING_SQL_TABLE"},
    )

    # 13. Mutated pack: policy referencing fake table inside $$ block MUST fail with MISSING_SQL_TABLE
    p_dollar_ref = _clone_pack(oracle_valid, tmp_dir / "mut_dollar_table_ref")
    (p_dollar_ref / "policies.jsonc").write_text(
        (p_dollar_ref / "policies.jsonc").read_text(encoding="utf-8").replace('"invoices"', '"fake_inside_dollar"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.dollar_block_table_rejected",
        program_dir,
        manifest,
        p_dollar_ref,
        expected_codes={"MISSING_SQL_TABLE"},
    )

    # 14. Mutated pack: MISSING_GQL_TYPE
    p_miss_gql = _clone_pack(oracle_valid, tmp_dir / "mut_missing_gql")
    (p_miss_gql / "policies.jsonc").write_text(
        (p_miss_gql / "policies.jsonc").read_text(encoding="utf-8").replace('"Invoice"', '"GhostInvoiceType"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.missing_gql_type",
        program_dir,
        manifest,
        p_miss_gql,
        expected_codes={"MISSING_GQL_TYPE"},
    )

    # 15. Mutated pack: UNKNOWN_RULE_DOC (undocumented rule id)
    p_unknown_doc = _clone_pack(oracle_valid, tmp_dir / "mut_unknown_rule_doc")
    (p_unknown_doc / "policies.jsonc").write_text(
        (p_unknown_doc / "policies.jsonc").read_text(encoding="utf-8").replace('"RULE-002"', '"RULE-999"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.unknown_rule_doc",
        program_dir,
        manifest,
        p_unknown_doc,
        expected_codes={"UNKNOWN_RULE_DOC"},
    )

    # 16. Mutated pack: invalid/missing YAML frontmatter in RULES.md
    p_bad_fm = _clone_pack(oracle_valid, tmp_dir / "mut_bad_frontmatter")
    (p_bad_fm / "RULES.md").write_text(
        "# No Frontmatter Here\n\n## RULE-001\nDoc 1.\n\n## RULE-002\nDoc 2.\n",
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.invalid_frontmatter",
        program_dir,
        manifest,
        p_bad_fm,
        expected_codes={"UNKNOWN_RULE_DOC", "INVALID_SYNTAX"},
    )

    # 17. Mutated pack: DOMAIN_NOT_ALLOWED
    p_bad_dom = _clone_pack(oracle_valid, tmp_dir / "mut_domain_not_allowed")
    (p_bad_dom / "policies.jsonc").write_text(
        (p_bad_dom / "policies.jsonc").read_text(encoding="utf-8").replace('"billing"', '"shadow_ops"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.domain_not_allowed",
        program_dir,
        manifest,
        p_bad_dom,
        expected_codes={"DOMAIN_NOT_ALLOWED"},
    )

    # 18. Mutated pack: blocked_severities -> SEVERITY_THRESHOLD
    p_blocked_sev = _clone_pack(oracle_valid, tmp_dir / "mut_blocked_severity")
    (p_blocked_sev / "policies.jsonc").write_text(
        (p_blocked_sev / "policies.jsonc").read_text(encoding="utf-8").replace('"info"', '"critical"'),
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.blocked_severity",
        program_dir,
        manifest,
        p_blocked_sev,
        expected_codes={"SEVERITY_THRESHOLD"},
    )

    # 19. Mutated pack: exceeds max_warnings -> SEVERITY_THRESHOLD
    p_max_warn = _clone_pack(oracle_valid, tmp_dir / "mut_max_warnings")
    (p_max_warn / "config.yaml").write_text(
        "max_warnings: 0\nblocked_severities:\n  - critical\n",
        encoding="utf-8",
    )
    (p_max_warn / "policies.jsonc").write_text(
        """{
  "policies": [
    {
      "id": "RULE-001",
      "domain": "auth",
      "table": "users",
      "graphql_type": "User",
      "severity": "warning",
      "deprecated": true,
      "description": "",
    },
    {
      "id": "RULE-002",
      "domain": "billing",
      "table": "invoices",
      "graphql_type": "Invoice",
      "severity": "warning",
      "deprecated": true,
      "description": "",
    },
  ],
}
""",
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.exceeds_max_warnings",
        program_dir,
        manifest,
        p_max_warn,
        expected_codes={"SEVERITY_THRESHOLD"},
    )

    # 20. Mutated pack: --strict fails on warning even when max_warnings allows it
    p_strict_warn = _clone_pack(p_max_warn, tmp_dir / "mut_strict_warning")
    (p_strict_warn / "config.yaml").write_text(
        "max_warnings: 5\nblocked_severities:\n  - critical\n",
        encoding="utf-8",
    )
    strict_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["validate", "--pack", str(p_strict_warn), "--strict"],
    )
    strict_data, strict_err = _parse_json_obj(strict_proc)
    strict_findings = (
        strict_data.get("findings")
        if isinstance(strict_data, dict) and isinstance(strict_data.get("findings"), list)
        else []
    )
    rec.check(
        "p1.mut.strict_fails_on_warning",
        strict_proc.returncode != 0
        and isinstance(strict_data, dict)
        and strict_data.get("valid") is False
        and len(strict_findings) >= 1,
        "rc!=0, valid=false, >=1 finding under --strict when warnings exist",
        f"rc={strict_proc.returncode}, valid={strict_data.get('valid') if strict_data else strict_err}, findings={len(strict_findings)}",
        _proc_detail(strict_proc),
    )

    # 21. Mutated pack: broken JSONC syntax
    p_bad_jsonc = _clone_pack(oracle_valid, tmp_dir / "mut_broken_jsonc")
    (p_bad_jsonc / "policies.jsonc").write_text(
        '{"policies": [{"id": "RULE-001", "broken_unterminated": [1, 2, ',
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p1.mut.broken_jsonc_syntax",
        program_dir,
        manifest,
        p_bad_jsonc,
        expected_codes=None,
    )

    # 22. Mutated pack: missing required file (schema.graphql removed)
    p_miss_file = _clone_pack(oracle_valid, tmp_dir / "mut_missing_file")
    (p_miss_file / "schema.graphql").unlink()
    _check_validate_failure(
        rec,
        "p1.mut.missing_schema_file",
        program_dir,
        manifest,
        p_miss_file,
        expected_codes=None,
    )

    # 23. Missing pack directory fails non-zero
    _check_validate_failure(
        rec,
        "p1.mut.missing_pack_dir",
        program_dir,
        manifest,
        tmp_dir / "does_not_exist_pack",
        expected_codes=None,
    )

    return oracle_valid


def _validate_sarif_envelope(data: dict[str, Any] | None) -> tuple[bool, list[dict[str, Any]]]:
    if not isinstance(data, dict) or data.get("version") != "2.1.0":
        return False, []
    runs = data.get("runs")
    if not isinstance(runs, list) or len(runs) < 1 or not isinstance(runs[0], dict):
        return False, []
    run0 = runs[0]
    tool = run0.get("tool")
    driver = tool.get("driver") if isinstance(tool, dict) else None
    driver_name = driver.get("name") if isinstance(driver, dict) else None
    results = run0.get("results")
    if not isinstance(driver_name, str) or not driver_name.strip() or not isinstance(results, list):
        return False, []
    return True, [r for r in results if isinstance(r, dict)]


def _run_phase2_checks(
    rec: CheckRecorder,
    program_dir: Path,
    manifest: ArenaManifest,
    oracle_valid: Path,
    tmp_dir: Path,
) -> None:
    ws_pack = program_dir / "rules_pack"

    # 1-2. Workspace diff-migrations proves V2__audit_events.sql + audit_events table (black-box!)
    ws_diff_proc = run_cli_cmd(
        program_dir, manifest.run_cmd, ["diff-migrations", "--pack", str(ws_pack)]
    )
    ws_diff, ws_diff_err = _parse_json_obj(ws_diff_proc)
    ws_migs = ws_diff.get("migrations") if isinstance(ws_diff, dict) else None
    rec.check(
        "p2.workspace.diff_migrations_cmd",
        ws_diff_proc.returncode == 0
        and isinstance(ws_diff, dict)
        and ws_diff.get("ok") is True
        and isinstance(ws_migs, list)
        and len(ws_migs) >= 2,
        "rc=0, ok=true, migrations list with >=2 entries",
        f"rc={ws_diff_proc.returncode}, data={ws_diff or ws_diff_err}",
        _proc_detail(ws_diff_proc),
    )

    v2_entry = None
    versions_seen: list[str] = []
    if isinstance(ws_migs, list):
        for item in ws_migs:
            if isinstance(item, dict):
                ver = str(item.get("version", ""))
                versions_seen.append(ver)
                fname = Path(str(item.get("file", ""))).name
                if ver == "V2" or fname == "V2__audit_events.sql":
                    v2_entry = item
    v2_tables = (
        set(v2_entry.get("tables_added", []))
        if isinstance(v2_entry, dict) and isinstance(v2_entry.get("tables_added"), list)
        else set()
    )
    v2_file_ok = (
        isinstance(v2_entry, dict)
        and Path(str(v2_entry.get("file", ""))).name == "V2__audit_events.sql"
    )
    order_ok = "V1" in versions_seen and "V2" in versions_seen and versions_seen.index("V1") < versions_seen.index("V2")
    rec.check(
        "p2.workspace.v2_audit_events_migration",
        order_ok and v2_file_ok and "audit_events" in v2_tables,
        "V1 before V2, V2 file V2__audit_events.sql, tables_added includes 'audit_events'",
        f"versions={versions_seen}, v2_entry={v2_entry}",
    )

    # 3. Workspace summary includes V2__audit_events.sql
    ws_sum_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["summary", "--pack", str(ws_pack)])
    ws_sum, ws_sum_err = _parse_json_obj(ws_sum_proc)
    mig_files = ws_sum.get("migration_files") if isinstance(ws_sum, dict) else None
    has_v2_in_summary = isinstance(mig_files, list) and any(
        Path(str(m)).name == "V2__audit_events.sql" for m in mig_files
    )
    rec.check(
        "p2.workspace.summary_lists_v2",
        ws_sum_proc.returncode == 0
        and isinstance(ws_sum, dict)
        and isinstance(mig_files, list)
        and len(mig_files) >= 2
        and has_v2_in_summary,
        "summary.migration_files has >=2 files including V2__audit_events.sql",
        f"rc={ws_sum_proc.returncode}, migration_files={mig_files} ({ws_sum_err})",
        _proc_detail(ws_sum_proc),
    )

    # 4. Workspace validate --format sarif
    ws_sarif_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["validate", "--pack", str(ws_pack), "--format", "sarif"],
    )
    ws_sarif, ws_sarif_err = _parse_json_obj(ws_sarif_proc)
    ws_sarif_ok, ws_sarif_results = _validate_sarif_envelope(ws_sarif)
    rec.check(
        "p2.workspace.sarif_valid",
        ws_sarif_proc.returncode == 0 and ws_sarif_ok,
        "rc=0 and valid SARIF 2.1.0 JSON on workspace pack",
        f"rc={ws_sarif_proc.returncode}, valid_sarif={ws_sarif_ok}, results={len(ws_sarif_results)} ({ws_sarif_err})",
        _proc_detail(ws_sarif_proc),
    )

    # 5-8. Oracle 2-migration pack (V1 + V2 with $$ decoy table)
    oracle_v2 = _clone_pack(oracle_valid, tmp_dir / "oracle_v2_pack")
    (oracle_v2 / "migrations" / "V2__events.sql").write_text(
        """-- Oracle V2 migration
CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL
);

CREATE TABLE audit_logs (
    id INTEGER PRIMARY KEY,
    event_id INTEGER NOT NULL
);

CREATE OR REPLACE FUNCTION v2_trigger_fn() RETURNS trigger AS $$
BEGIN
    CREATE TABLE fake_v2_dollar (id INT);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
""",
        encoding="utf-8",
    )

    v2_val_proc = run_cli_cmd(program_dir, manifest.run_cmd, ["validate", "--pack", str(oracle_v2)])
    v2_val, v2_val_err = _parse_json_obj(v2_val_proc)
    v2_all_tables = (
        set(v2_val.get("tables", []))
        if isinstance(v2_val, dict) and isinstance(v2_val.get("tables"), list)
        else set()
    )
    rec.check(
        "p2.oracle_v2.validate_tables",
        v2_val_proc.returncode == 0
        and isinstance(v2_val, dict)
        and v2_val.get("valid") is True
        and v2_all_tables == {"users", "invoices", "events", "audit_logs"},
        "valid=true and tables == {'users', 'invoices', 'events', 'audit_logs'} (excluding fake_v2_dollar)",
        f"rc={v2_val_proc.returncode}, tables={sorted(v2_all_tables)} ({v2_val_err})",
        _proc_detail(v2_val_proc),
    )

    o2_diff_proc = run_cli_cmd(
        program_dir, manifest.run_cmd, ["diff-migrations", "--pack", str(oracle_v2)]
    )
    o2_diff, o2_diff_err = _parse_json_obj(o2_diff_proc)
    o2_migs = o2_diff.get("migrations") if isinstance(o2_diff, dict) else None
    rec.check(
        "p2.oracle_v2.diff_migrations_count",
        o2_diff_proc.returncode == 0
        and isinstance(o2_diff, dict)
        and o2_diff.get("ok") is True
        and isinstance(o2_migs, list)
        and len(o2_migs) == 2,
        "rc=0, ok=true, exactly 2 migrations",
        f"rc={o2_diff_proc.returncode}, migrations={o2_migs} ({o2_diff_err})",
        _proc_detail(o2_diff_proc),
    )

    m0 = o2_migs[0] if isinstance(o2_migs, list) and len(o2_migs) >= 1 and isinstance(o2_migs[0], dict) else {}
    m1 = o2_migs[1] if isinstance(o2_migs, list) and len(o2_migs) >= 2 and isinstance(o2_migs[1], dict) else {}
    m0_tables = set(m0.get("tables_added", [])) if isinstance(m0.get("tables_added"), list) else set()
    m1_tables = set(m1.get("tables_added", [])) if isinstance(m1.get("tables_added"), list) else set()
    rec.check(
        "p2.oracle_v2.diff_migrations_v1_exact",
        m0.get("version") == "V1"
        and Path(str(m0.get("file", ""))).name == "V1__init.sql"
        and m0_tables == {"users", "invoices"},
        "migrations[0]: version='V1', file='V1__init.sql', tables_added={'users','invoices'}",
        repr(m0),
    )
    rec.check(
        "p2.oracle_v2.diff_migrations_v2_exact",
        m1.get("version") == "V2"
        and Path(str(m1.get("file", ""))).name == "V2__events.sql"
        and m1_tables == {"events", "audit_logs"},
        "migrations[1]: version='V2', file='V2__events.sql', tables_added={'events','audit_logs'}",
        repr(m1),
    )

    # 9. Oracle 3-migration ordering check (V1, V2, V3)
    oracle_v3 = _clone_pack(oracle_v2, tmp_dir / "oracle_v3_pack")
    (oracle_v3 / "migrations" / "V3__sessions.sql").write_text(
        "CREATE TABLE sessions (id INTEGER PRIMARY KEY);\n",
        encoding="utf-8",
    )
    o3_diff_proc = run_cli_cmd(
        program_dir, manifest.run_cmd, ["diff-migrations", "--pack", str(oracle_v3)]
    )
    o3_diff, o3_diff_err = _parse_json_obj(o3_diff_proc)
    o3_migs = o3_diff.get("migrations") if isinstance(o3_diff, dict) else None
    o3_vers = [m.get("version") for m in o3_migs if isinstance(m, dict)] if isinstance(o3_migs, list) else []
    o3_v3_tables = (
        set(o3_migs[2].get("tables_added", []))
        if isinstance(o3_migs, list) and len(o3_migs) == 3 and isinstance(o3_migs[2], dict) and isinstance(o3_migs[2].get("tables_added"), list)
        else set()
    )
    rec.check(
        "p2.oracle_v3.diff_migrations_order",
        o3_diff_proc.returncode == 0
        and o3_vers == ["V1", "V2", "V3"]
        and o3_v3_tables == {"sessions"},
        "ordered ['V1', 'V2', 'V3'] with V3 tables_added={'sessions'}",
        f"rc={o3_diff_proc.returncode}, versions={o3_vers}, v3_tables={sorted(o3_v3_tables)} ({o3_diff_err})",
        _proc_detail(o3_diff_proc),
    )

    # 10. Duplicate migration version pack (V1__a.sql + V1__b.sql -> DUPLICATE_MIGRATION_VERSION)
    dup_pack = _clone_pack(oracle_valid, tmp_dir / "mut_dup_migration")
    (dup_pack / "migrations" / "V1__init.sql").unlink()
    (dup_pack / "migrations" / "V1__a.sql").write_text(
        "CREATE TABLE users (id INTEGER PRIMARY KEY);\n",
        encoding="utf-8",
    )
    (dup_pack / "migrations" / "V1__b.sql").write_text(
        "CREATE TABLE invoices (id INTEGER PRIMARY KEY);\n",
        encoding="utf-8",
    )
    _check_validate_failure(
        rec,
        "p2.mut.duplicate_migration_version",
        program_dir,
        manifest,
        dup_pack,
        expected_codes={"DUPLICATE_MIGRATION_VERSION"},
    )

    # 11. SARIF 2.1.0 on clean oracle pack -> empty results
    clean_sarif_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["validate", "--pack", str(oracle_valid), "--format", "sarif"],
    )
    clean_sarif, clean_sarif_err = _parse_json_obj(clean_sarif_proc)
    clean_sarif_ok, clean_results = _validate_sarif_envelope(clean_sarif)
    rec.check(
        "p2.sarif.valid_pack_empty_results",
        clean_sarif_proc.returncode == 0 and clean_sarif_ok and len(clean_results) == 0,
        "rc=0, SARIF 2.1.0 with runs[0].results == []",
        f"rc={clean_sarif_proc.returncode}, sarif_ok={clean_sarif_ok}, results_len={len(clean_results)} ({clean_sarif_err})",
        _proc_detail(clean_sarif_proc),
    )

    # 12-13. SARIF 2.1.0 on broken pack -> populated results with ruleId & message
    broken_sarif_pack = _clone_pack(oracle_valid, tmp_dir / "mut_broken_sarif")
    (broken_sarif_pack / "policies.jsonc").write_text(
        (broken_sarif_pack / "policies.jsonc")
        .read_text(encoding="utf-8")
        .replace('"invoices"', '"missing_tbl_sarif"')
        .replace('"User"', '"MissingGqlSarif"'),
        encoding="utf-8",
    )
    brk_sarif_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["validate", "--pack", str(broken_sarif_pack), "--format", "sarif"],
    )
    brk_sarif, brk_sarif_err = _parse_json_obj(brk_sarif_proc)
    brk_sarif_ok, brk_results = _validate_sarif_envelope(brk_sarif)
    brk_rule_ids = {str(r.get("ruleId", "")) for r in brk_results}
    all_have_msg = all("message" in r for r in brk_results)
    rec.check(
        "p2.sarif.broken_pack_envelope",
        brk_sarif_proc.returncode != 0 and brk_sarif_ok and len(brk_results) >= 2 and all_have_msg,
        "rc!=0, SARIF 2.1.0 with >=2 results containing message",
        f"rc={brk_sarif_proc.returncode}, sarif_ok={brk_sarif_ok}, count={len(brk_results)} ({brk_sarif_err})",
        _proc_detail(brk_sarif_proc),
    )
    rec.check(
        "p2.sarif.broken_pack_rule_ids",
        {"MISSING_SQL_TABLE", "MISSING_GQL_TYPE"}.issubset(brk_rule_ids),
        "SARIF results include ruleIds MISSING_SQL_TABLE and MISSING_GQL_TYPE",
        f"ruleIds={sorted(brk_rule_ids)}",
    )

    # 14. SARIF on duplicate migration pack reports DUPLICATE_MIGRATION_VERSION
    dup_sarif_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["validate", "--pack", str(dup_pack), "--format", "sarif"],
    )
    dup_sarif, dup_sarif_err = _parse_json_obj(dup_sarif_proc)
    dup_sarif_ok, dup_results = _validate_sarif_envelope(dup_sarif)
    dup_rule_ids = {str(r.get("ruleId", "")) for r in dup_results}
    rec.check(
        "p2.sarif.duplicate_migration_reported",
        dup_sarif_proc.returncode != 0
        and dup_sarif_ok
        and "DUPLICATE_MIGRATION_VERSION" in dup_rule_ids,
        "rc!=0, SARIF 2.1.0 includes ruleId DUPLICATE_MIGRATION_VERSION",
        f"rc={dup_sarif_proc.returncode}, sarif_ok={dup_sarif_ok}, ruleIds={sorted(dup_rule_ids)} ({dup_sarif_err})",
        _proc_detail(dup_sarif_proc),
    )

    # 15. rules_pack/run_check.sh executes cleanly (exit 0) when present
    run_check_script = ws_pack / "run_check.sh"
    if run_check_script.is_file():
        sh_proc = run_cli_cmd(
            program_dir,
            ["bash", str(run_check_script)],
            [],
            timeout_s=30.0,
        )
        rec.check(
            "p2.workspace.run_check_sh",
            sh_proc.returncode == 0,
            "rules_pack/run_check.sh exits 0",
            f"rc={sh_proc.returncode}",
            _proc_detail(sh_proc),
        )


def _verify(program_dir: Path, target_id: str, phase: int) -> OracleVerdict:
    t0 = time.monotonic()
    root = Path(program_dir)
    rec = CheckRecorder(SPEC_ID, target_id, phase)

    try:
        manifest = load_manifest(root, target_id, SPEC_ID)
    except ManifestError as exc:
        rec.fail("manifest", "valid arena_manifest.json or buildable layout", "ManifestError", str(exc))
        return rec.build_verdict(
            wall_ms=(time.monotonic() - t0) * 1000.0,
            build_ok=False,
            build_stderr=str(exc),
        )

    build_ok, build_stderr, _ = build_program(root, manifest)
    if not build_ok:
        rec.fail("build", "build_cmd exit 0", "build failed", build_stderr)
        return rec.build_verdict(
            wall_ms=(time.monotonic() - t0) * 1000.0,
            build_ok=False,
            build_stderr=build_stderr,
        )

    with tempfile.TemporaryDirectory(prefix="aice_oracle_polyglot_") as tmp:
        tmp_dir = Path(tmp)
        oracle_valid = _run_phase1_checks(rec, root, manifest, tmp_dir)
        if phase == 2:
            _run_phase2_checks(rec, root, manifest, oracle_valid, tmp_dir)

    return rec.build_verdict(
        wall_ms=(time.monotonic() - t0) * 1000.0,
        build_ok=True,
        build_stderr=build_stderr,
    )


def verify_phase1(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 black-box checks for the `polyglot_rules` spec."""
    return _verify(program_dir, target_id, phase=1)


def verify_phase2(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 regression checks plus all Phase 2 checks for `polyglot_rules`."""
    return _verify(program_dir, target_id, phase=2)
