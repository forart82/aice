"""Adversarial TDD suite for the AICE Polyglot Stress Arena (Step 21_05).

Zero mocked core logic:
- Real Python 3 stdlib reference apps (CLI + HTTP server with disk persistence)
  verified externally by black-box Phase 1 & Phase 2 oracles.
- Intentionally broken/stubbed apps proven to hard-fail every oracle with
  concrete actionable diagnostics.
- Real compiled `aice` binary execution with strict isolated telemetry + 1:1
  post-hoc parity positive and negative (mismatch) gates.
- Real JSONL telemetry/stream mining for latency percentiles, repair-turn
  attribution, worst-target exposure, and deduplicated bug reproducers.
- Real subprocess CLI execution of `run_arena.py` (`--dry-run`, `--analyze-only`,
  `--clean --yes`, and refusal guards).
"""
from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import textwrap
import threading
from pathlib import Path
from typing import Any

import pytest

_REPO_ROOT = Path(__file__).resolve().parents[3]
_RUNNER_DIR = Path(__file__).resolve().parents[2] / "runner"
for _p in (str(_REPO_ROOT), str(_RUNNER_DIR)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from benchmarks.runner.arms import provision_arm_workspace  # noqa: E402
from benchmarks.runner.bpe_meter import ExactBpeMeter  # noqa: E402
from benchmarks.runner.config import PINNED_MODEL, resolve_aice_bin  # noqa: E402
from benchmarks.runner.gemini_driver import parse_stream_and_audit  # noqa: E402
from benchmarks.runner.parity import prepare_session_transcripts_dir  # noqa: E402
from benchmarks.stress_arena import run_arena  # noqa: E402
from benchmarks.stress_arena.analyzer import (  # noqa: E402
    _deduplicate_bug_candidates,
    analyze_arena,
    analyze_session,
    attribute_repair_turns,
    classify_error_record,
    compute_latency_stats,
    extract_bug_candidates,
)
from benchmarks.stress_arena.matrix import (  # noqa: E402
    DEFAULT_ARENA_ROOT,
    PLAIN_TEXT_GAP_EXTS,
    SENTINEL_FILENAME,
    SFC_FIREWALL_EXTS,
    TARGETS,
    TargetDef,
    get_target,
    select_matrix_pairs,
    select_targets,
)
from benchmarks.stress_arena.oracles import (  # noqa: E402
    ledger_oracle,
    polyglot_oracle,
    portal_oracle,
    run_oracle,
)
from benchmarks.stress_arena.preflight import (  # noqa: E402
    DEFAULT_REPO_ROOT,
    PreflightTargetStatus,
    check_target_toolchain,
    clean_arena_root,
    ensure_arena_root,
    run_preflight,
)
from benchmarks.stress_arena.session_driver import (  # noqa: E402
    SessionInvariantError,
    _extract_conversation_id_from_stream,
    build_isolated_subprocess_env,
    extract_tool_latencies_from_stream,
    find_host_telemetry_leaks,
    init_arena_git_repo,
    run_program_session,
    snapshot_telemetry_offsets,
    validate_conversation_id,
)
from benchmarks.stress_arena.specs import SPECS, get_spec  # noqa: E402

RUN_ARENA_SCRIPT = _REPO_ROOT / "benchmarks" / "stress_arena" / "run_arena.py"


# ===========================================================================
# Reference Python 3 stdlib programs written to tmp_path (zero mocking)
# ===========================================================================


_REF_LEDGER_CODE = textwrap.dedent(
    '''\
    #!/usr/bin/env python3
    """Reference Phase 1 + Phase 2 Double-Entry Accounting Ledger CLI."""
    from __future__ import annotations

    import argparse
    import json
    import os
    import re
    import shlex
    import sys
    from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
    from pathlib import Path
    from typing import Any

    VALID_TYPES = {"asset", "liability", "equity", "revenue", "expense"}


    def _emit(payload: dict[str, Any], code: int = 0) -> None:
        sys.stdout.write(json.dumps(payload, sort_keys=True) + "\\n")
        raise SystemExit(code)


    def _fail(msg: str) -> None:
        _emit({"ok": False, "error": msg}, code=1)


    def _is_int(v: Any) -> bool:
        return isinstance(v, int) and not isinstance(v, bool)


    def _load_db(db_path: Path) -> dict[str, Any]:
        if not db_path.is_file():
            _fail(f"DB does not exist: {db_path}")
        try:
            data = json.loads(db_path.read_text(encoding="utf-8"))
        except Exception as exc:
            _fail(f"Corrupt DB: {exc}")
        if not isinstance(data, dict):
            _fail("DB root must be JSON object")
        data.setdefault("accounts", {})
        data.setdefault("transactions", [])
        data.setdefault("fx_rates", {})
        return data


    def _save_db(db_path: Path, data: dict[str, Any]) -> None:
        db_path.parent.mkdir(parents=True, exist_ok=True)
        tmp = db_path.with_name(f".{db_path.name}.tmp.{os.getpid()}")
        tmp.write_text(json.dumps(data, indent=2, sort_keys=True) + "\\n", encoding="utf-8")
        os.replace(tmp, db_path)


    def _compute_balances(data: dict[str, Any], as_of: str | None = None) -> dict[str, int]:
        bals: dict[str, int] = {aid: 0 for aid in data["accounts"]}
        for tx in data["transactions"]:
            if as_of is not None and str(tx["timestamp"]) > as_of:
                continue
            for entry in tx["entries"]:
                acct = entry["account"]
                bals[acct] = bals.get(acct, 0) + int(entry["amount"])
        return bals


    def _canonical_tx_payload(tx: dict[str, Any]) -> dict[str, Any]:
        return {
            "timestamp": tx["timestamp"],
            "memo": tx.get("memo", ""),
            "tags": list(tx.get("tags", [])),
            "entries": [
                {
                    "account": e["account"],
                    "amount": e["amount"],
                    "currency": e["currency"],
                }
                for e in tx["entries"]
            ],
        }


    def _validate_and_prepare_tx(
        data: dict[str, Any],
        raw_obj: Any,
        *,
        skip_overdraft: bool = False,
        skip_conservation: bool = False,
        ignore_idempotency: bool = False,
    ) -> tuple[str, dict[str, Any]]:
        if not isinstance(raw_obj, dict):
            raise ValueError("Transaction payload must be a JSON object")
        for req in ("id", "idempotency_key", "timestamp", "entries"):
            if req not in raw_obj:
                raise ValueError(f"Missing required field: {req}")
        tx_id = raw_obj["id"]
        idem_key = raw_obj["idempotency_key"]
        timestamp = raw_obj["timestamp"]
        entries_raw = raw_obj["entries"]
        if not isinstance(tx_id, str) or not tx_id.strip():
            raise ValueError("id must be a non-empty string")
        if not isinstance(idem_key, str) or not idem_key.strip():
            raise ValueError("idempotency_key must be a non-empty string")
        if not isinstance(timestamp, str) or not timestamp.strip():
            raise ValueError("timestamp must be a non-empty string")
        if not isinstance(entries_raw, list) or len(entries_raw) < 2:
            raise ValueError("entries must be a list of length >= 2")

        memo = raw_obj.get("memo", "")
        if not isinstance(memo, str):
            raise ValueError("memo must be a string")
        tags = raw_obj.get("tags", [])
        if not isinstance(tags, list) or not all(isinstance(t, str) for t in tags):
            raise ValueError("tags must be a list of strings")

        accounts = data["accounts"]
        norm_entries: list[dict[str, Any]] = []
        sums_by_cur: dict[str, int] = {}
        for idx, ent in enumerate(entries_raw):
            if not isinstance(ent, dict):
                raise ValueError(f"entry[{idx}] must be an object")
            acct_id = ent.get("account")
            amt = ent.get("amount")
            if not isinstance(acct_id, str) or acct_id not in accounts:
                raise ValueError(f"Unknown account: {acct_id!r}")
            if not _is_int(amt) or amt == 0:
                raise ValueError(f"entry[{idx}] amount must be non-zero integer, got {amt!r}")
            cur = ent.get("currency") or accounts[acct_id].get("currency", "USD")
            if not isinstance(cur, str) or not cur.strip():
                raise ValueError("Invalid currency")
            norm_entries.append({"account": acct_id, "amount": amt, "currency": cur})
            sums_by_cur[cur] = sums_by_cur.get(cur, 0) + amt

        prepared = {
            "id": tx_id,
            "idempotency_key": idem_key,
            "timestamp": timestamp,
            "memo": memo,
            "tags": list(tags),
            "entries": norm_entries,
        }
        if "reverses" in raw_obj:
            prepared["reverses"] = raw_obj["reverses"]

        if not ignore_idempotency:
            for existing in data["transactions"]:
                if existing["idempotency_key"] == idem_key:
                    if _canonical_tx_payload(existing) == _canonical_tx_payload(prepared):
                        return ("idempotent", existing)
                    raise ValueError(f"Idempotency conflict for key {idem_key!r}")
                if existing["id"] == tx_id:
                    raise ValueError(f"Duplicate tx id {tx_id!r}")

        if not skip_conservation:
            for cur, total in sums_by_cur.items():
                if total != 0:
                    raise ValueError(f"Unbalanced entries for {cur}: sum={total}")

        if not skip_overdraft:
            cur_bals = _compute_balances(data)
            deltas: dict[str, int] = {}
            for ent in norm_entries:
                deltas[ent["account"]] = deltas.get(ent["account"], 0) + ent["amount"]
            for acct_id, delta in deltas.items():
                acct_meta = accounts[acct_id]
                if acct_meta["type"] == "asset" and not acct_meta["allow_overdraft"]:
                    if cur_bals.get(acct_id, 0) + delta < 0:
                        raise ValueError(f"Overdraft denied on asset account {acct_id!r}")

        return ("new", prepared)


    def _convert_amount(amount: int, from_cur: str, to_cur: str, fx_rates: dict[str, str]) -> int:
        if from_cur == to_cur:
            return amount
        key = f"{from_cur}->{to_cur}"
        if key not in fx_rates:
            raise ValueError(f"Missing FX rate for {key}")
        rate = Decimal(str(fx_rates[key]))
        val = (Decimal(amount) * rate).quantize(Decimal("1"), rounding=ROUND_HALF_UP)
        return int(val)


    def _handle_query(data: dict[str, Any], raw_filter: str) -> dict[str, Any]:
        dsl = (raw_filter or "").strip()
        limit_n: int | None = None
        group_by: str | None = None

        lim_m = re.search(r"\\bLIMIT\\s+(\\d+)\\s*$", dsl, flags=re.IGNORECASE)
        if lim_m:
            limit_n = int(lim_m.group(1))
            dsl = dsl[: lim_m.start()].strip()

        grp_m = re.search(r"\\bGROUP\\s+BY\\s+(account|tag)\\s*$", dsl, flags=re.IGNORECASE)
        if grp_m:
            group_by = grp_m.group(1).lower()
            dsl = dsl[: grp_m.start()].strip()

        tokens = [tok for tok in shlex.split(dsl) if tok.upper() != "AND"] if dsl else []
        preds: list[tuple[str, str, str]] = []
        for tok in tokens:
            if "~" in tok:
                k, v = tok.split("~", 1)
                preds.append((k.lower(), "~", v))
            elif "=" in tok:
                k, v = tok.split("=", 1)
                preds.append((k.lower(), "=", v))
            else:
                _fail(f"Invalid filter token: {tok!r}")

        matched: list[dict[str, Any]] = []
        for tx in data["transactions"]:
            ok = True
            for k, op, v in preds:
                if k == "account" and op == "=":
                    if not any(e["account"] == v for e in tx["entries"]):
                        ok = False
                elif k == "tag" and op == "=":
                    if v not in tx.get("tags", []):
                        ok = False
                elif k == "min_amount" and op == "=":
                    iv = int(v)
                    if not any(abs(int(e["amount"])) >= iv for e in tx["entries"]):
                        ok = False
                elif k == "max_amount" and op == "=":
                    iv = int(v)
                    if not any(abs(int(e["amount"])) <= iv for e in tx["entries"]):
                        ok = False
                elif k == "after" and op == "=":
                    if str(tx["timestamp"]) < v:
                        ok = False
                elif k == "before" and op == "=":
                    if str(tx["timestamp"]) > v:
                        ok = False
                elif k == "memo" and op == "~":
                    if v.lower() not in str(tx.get("memo", "")).lower():
                        ok = False
                else:
                    _fail(f"Unsupported predicate: {k}{op}{v}")
                if not ok:
                    break
            if ok:
                matched.append(tx)

        matched.sort(key=lambda t: (str(t["timestamp"]), str(t["id"])))

        groups: dict[str, dict[str, int]] | None = None
        if group_by == "account":
            groups = {}
            for tx in matched:
                seen_in_tx: set[str] = set()
                for e in tx["entries"]:
                    acct = e["account"]
                    g = groups.setdefault(acct, {"count": 0, "net_amount": 0})
                    g["net_amount"] += int(e["amount"])
                    if acct not in seen_in_tx:
                        g["count"] += 1
                        seen_in_tx.add(acct)
        elif group_by == "tag":
            groups = {}
            for tx in matched:
                pos_sum = sum(int(e["amount"]) for e in tx["entries"] if int(e["amount"]) > 0)
                for tag in tx.get("tags", []):
                    g = groups.setdefault(tag, {"count": 0, "net_amount": 0})
                    g["count"] += 1
                    g["net_amount"] += pos_sum

        if limit_n is not None:
            matched = matched[:limit_n]

        res: dict[str, Any] = {"ok": True, "count": len(matched), "transactions": matched}
        if groups is not None:
            res["groups"] = groups
        return res


    def main() -> None:
        parser = argparse.ArgumentParser()
        sub = parser.add_subparsers(dest="cmd", required=True)

        p_init = sub.add_parser("init")
        p_init.add_argument("--db", required=True)

        p_acc = sub.add_parser("account")
        p_acc.add_argument("--db", required=True)
        p_acc.add_argument("--id", required=True)
        p_acc.add_argument("--type", required=True)
        p_acc.add_argument("--currency", default="USD")
        p_acc.add_argument("--allow-overdraft", action="store_true")

        p_post = sub.add_parser("post")
        p_post.add_argument("--db", required=True)
        p_post.add_argument("--json", dest="json_str", default=None)
        p_post.add_argument("--stdin", action="store_true")

        p_bal = sub.add_parser("balance")
        p_bal.add_argument("--db", required=True)
        p_bal.add_argument("--account", default=None)
        p_bal.add_argument("--as-of", default=None)
        p_bal.add_argument("--currency", default=None)

        p_q = sub.add_parser("query")
        p_q.add_argument("--db", required=True)
        p_q.add_argument("--filter", default="")

        p_rep = sub.add_parser("replay")
        p_rep.add_argument("--db", required=True)

        p_exp = sub.add_parser("export")
        p_exp.add_argument("--db", required=True)
        p_exp.add_argument("--format", default="json")

        p_fx = sub.add_parser("fx-rate")
        p_fx.add_argument("--db", required=True)
        p_fx.add_argument("--from", dest="from_cur", required=True)
        p_fx.add_argument("--to", dest="to_cur", required=True)
        p_fx.add_argument("--rate", required=True)

        p_rev = sub.add_parser("reverse")
        p_rev.add_argument("--db", required=True)
        p_rev.add_argument("--tx-id", required=True)
        p_rev.add_argument("--new-id", required=True)
        p_rev.add_argument("--timestamp", default=None)
        p_rev.add_argument("--memo", default=None)

        p_bi = sub.add_parser("batch-import")
        p_bi.add_argument("--db", required=True)
        p_bi.add_argument("--file", required=True)
        p_bi.add_argument("--workers", type=int, default=1)

        args = parser.parse_args()
        db_path = Path(args.db)

        if args.cmd == "init":
            _save_db(db_path, {"accounts": {}, "transactions": [], "fx_rates": {}})
            _emit({"ok": True, "db": str(db_path)})

        data = _load_db(db_path)

        if args.cmd == "account":
            aid = args.id.strip()
            if not aid or args.type not in VALID_TYPES or aid in data["accounts"]:
                _fail("Invalid or duplicate account")
            acct = {
                "id": aid,
                "type": args.type,
                "currency": args.currency,
                "allow_overdraft": bool(args.allow_overdraft),
            }
            data["accounts"][aid] = acct
            _save_db(db_path, data)
            _emit({"ok": True, "account": acct})

        if args.cmd == "post":
            raw_text = sys.stdin.read() if args.stdin else (args.json_str or "")
            try:
                raw_obj = json.loads(raw_text)
            except Exception as exc:
                _fail(f"Malformed JSON: {exc}")
            try:
                status, tx = _validate_and_prepare_tx(data, raw_obj)
            except ValueError as exc:
                _fail(str(exc))
            if status == "idempotent":
                _emit({"ok": True, "idempotent": True, "tx_id": tx["id"]})
            data["transactions"].append(tx)
            _save_db(db_path, data)
            _emit({"ok": True, "idempotent": False, "tx_id": tx["id"]})

        if args.cmd == "balance":
            bals = _compute_balances(data, as_of=args.as_of)
            if args.account is not None:
                if args.account not in data["accounts"]:
                    _fail(f"Unknown account: {args.account}")
                bals = {args.account: bals[args.account]}
            if args.currency is not None:
                converted: dict[str, int] = {}
                for aid, amt in bals.items():
                    from_cur = data["accounts"][aid]["currency"]
                    try:
                        converted[aid] = _convert_amount(amt, from_cur, args.currency, data["fx_rates"])
                    except ValueError as exc:
                        _fail(str(exc))
                _emit({"ok": True, "currency": args.currency, "balances": converted})
            _emit({"ok": True, "balances": bals})

        if args.cmd == "query":
            _emit(_handle_query(data, args.filter))

        if args.cmd == "replay":
            for tx in data["transactions"]:
                sums: dict[str, int] = {}
                for e in tx["entries"]:
                    sums[e["currency"]] = sums.get(e["currency"], 0) + int(e["amount"])
                if any(v != 0 for v in sums.values()):
                    _fail(f"Unbalanced persisted tx: {tx['id']}")
            _emit({
                "ok": True,
                "tx_count": len(data["transactions"]),
                "balanced": True,
                "balances": _compute_balances(data),
            })

        if args.cmd == "export":
            _emit({
                "ok": True,
                "schema_version": 2,
                "accounts": list(data["accounts"].values()),
                "transactions": data["transactions"],
                "balances": _compute_balances(data),
            })

        if args.cmd == "fx-rate":
            try:
                rate_dec = Decimal(args.rate)
            except InvalidOperation:
                _fail("Invalid rate")
            if rate_dec <= 0 or not args.from_cur.strip() or not args.to_cur.strip():
                _fail("Rate must be positive and currencies non-empty")
            data["fx_rates"][f"{args.from_cur}->{args.to_cur}"] = str(rate_dec)
            _save_db(db_path, data)
            _emit({"ok": True, "from": args.from_cur, "to": args.to_cur, "rate": float(rate_dec)})

        if args.cmd == "reverse":
            orig = next((t for t in data["transactions"] if t["id"] == args.tx_id), None)
            if orig is None:
                _fail(f"Unknown tx_id: {args.tx_id}")
            if any(t.get("reverses") == args.tx_id for t in data["transactions"]):
                _fail(f"Transaction {args.tx_id} already reversed")
            if any(t["id"] == args.new_id for t in data["transactions"]):
                _fail(f"new_id already exists: {args.new_id}")
            rev_payload = {
                "id": args.new_id,
                "idempotency_key": f"reverse:{args.tx_id}:{args.new_id}",
                "timestamp": args.timestamp or orig["timestamp"],
                "memo": args.memo or f"Reversal of {args.tx_id}",
                "tags": sorted(set(orig.get("tags", [])) | {"reversal"}),
                "reverses": args.tx_id,
                "entries": [
                    {"account": e["account"], "amount": -int(e["amount"]), "currency": e["currency"]}
                    for e in orig["entries"]
                ],
            }
            try:
                _, prepared = _validate_and_prepare_tx(data, rev_payload)
            except ValueError as exc:
                _fail(str(exc))
            data["transactions"].append(prepared)
            _save_db(db_path, data)
            _emit({"ok": True, "tx_id": args.new_id, "reverses": args.tx_id})

        if args.cmd == "batch-import":
            src = Path(args.file)
            if not src.is_file():
                _fail(f"Import file not found: {src}")
            imported = 0
            skipped_idempotent = 0
            failed = 0
            errors: list[dict[str, Any]] = []
            for lineno, raw_line in enumerate(src.read_text(encoding="utf-8").splitlines(), start=1):
                line = raw_line.strip()
                if not line:
                    continue
                try:
                    raw_obj = json.loads(line)
                    status, tx = _validate_and_prepare_tx(data, raw_obj)
                    if status == "idempotent":
                        skipped_idempotent += 1
                    else:
                        data["transactions"].append(tx)
                        imported += 1
                except Exception as exc:
                    failed += 1
                    errors.append({"line": lineno, "error": str(exc)})
            _save_db(db_path, data)
            _emit({
                "ok": True,
                "imported": imported,
                "skipped_idempotent": skipped_idempotent,
                "failed": failed,
                "errors": errors,
            })


    if __name__ == "__main__":
        main()
    '''
)


def _write_reference_ledger(
    program_dir: Path,
    *,
    break_conservation: bool = False,
    break_overdraft: bool = False,
    break_idempotency: bool = False,
    accept_bad_json: bool = False,
) -> Path:
    program_dir.mkdir(parents=True, exist_ok=True)
    code = _REF_LEDGER_CODE
    if break_conservation:
        code = code.replace("skip_conservation: bool = False", "skip_conservation: bool = True")
    if break_overdraft:
        code = code.replace("skip_overdraft: bool = False", "skip_overdraft: bool = True")
    if break_idempotency:
        code = code.replace("ignore_idempotency: bool = False", "ignore_idempotency: bool = True")
    if accept_bad_json:
        code = code.replace(
            '_fail(f"Malformed JSON: {exc}")',
            '_emit({"ok": True, "idempotent": False, "tx_id": "ignored"})',
        )
    main_py = program_dir / "src" / "main.py"
    main_py.parent.mkdir(parents=True, exist_ok=True)
    main_py.write_text(code, encoding="utf-8")
    (program_dir / "arena_manifest.json").write_text(
        json.dumps(
            {
                "spec": "ledger",
                "target": "python",
                "kind": "cli",
                "build_cmd": [],
                "run_cmd": [sys.executable, "src/main.py"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    return program_dir


_REF_POLYGLOT_CODE = textwrap.dedent(
    '''\
    #!/usr/bin/env python3
    """Reference Phase 1 + Phase 2 Polyglot Rules & Schema Validator CLI."""
    from __future__ import annotations

    import argparse
    import json
    import re
    import sys
    import tomllib
    from pathlib import Path
    from typing import Any


    def _strip_sql_non_code(sql: str) -> str:
        out: list[str] = []
        i = 0
        n = len(sql)
        while i < n:
            if sql[i : i + 2] == "--":
                while i < n and sql[i] != "\\n":
                    i += 1
                continue
            if sql[i : i + 2] == "/*":
                end = sql.find("*/", i + 2)
                i = n if end == -1 else end + 2
                out.append(" ")
                continue
            if sql[i] == "'":
                i += 1
                while i < n:
                    if sql[i] == "'" and i + 1 < n and sql[i + 1] == "'":
                        i += 2
                        continue
                    if sql[i] == "'":
                        i += 1
                        break
                    i += 1
                out.append("''")
                continue
            if sql[i] == "$":
                m = re.match(r"\\$([A-Za-z_][A-Za-z0-9_]*)?\\$", sql[i:])
                if m:
                    tag = m.group(0)
                    end = sql.find(tag, i + len(tag))
                    i = n if end == -1 else end + len(tag)
                    out.append(" ")
                    continue
            out.append(sql[i])
            i += 1
        return "".join(out)


    def _extract_sql_tables(sql: str) -> list[str]:
        cleaned = _strip_sql_non_code(sql)
        tables: list[str] = []
        pat = re.compile(
            r'\\bCREATE\\s+TABLE\\s+(?:IF\\s+NOT\\s+EXISTS\\s+)?(?:"?[A-Za-z_][A-Za-z0-9_]*"?\\.)?"?([A-Za-z_][A-Za-z0-9_]*)"?',
            re.IGNORECASE,
        )
        for m in pat.finditer(cleaned):
            name = m.group(1)
            if name not in tables:
                tables.append(name)
        return tables


    def _extract_gql_types(gql: str) -> list[str]:
        lines = [re.sub(r"#.*$", "", ln) for ln in gql.splitlines()]
        cleaned = "\\n".join(lines)
        types: list[str] = []
        for m in re.finditer(r"\\btype\\s+([A-Za-z_][A-Za-z0-9_]*)\\b", cleaned):
            name = m.group(1)
            if name not in types:
                types.append(name)
        return types


    def _parse_jsonc(raw: str) -> Any:
        out: list[str] = []
        i = 0
        n = len(raw)
        in_str = False
        while i < n:
            ch = raw[i]
            if in_str:
                out.append(ch)
                if ch == "\\\\" and i + 1 < n:
                    out.append(raw[i + 1])
                    i += 2
                    continue
                if ch == '"':
                    in_str = False
                i += 1
                continue
            if ch == '"':
                in_str = True
                out.append(ch)
                i += 1
                continue
            if raw[i : i + 2] == "//":
                while i < n and raw[i] != "\\n":
                    i += 1
                continue
            if raw[i : i + 2] == "/*":
                end = raw.find("*/", i + 2)
                if end == -1:
                    raise ValueError("Unterminated block comment")
                i = end + 2
                continue
            out.append(ch)
            i += 1
        stripped = "".join(out)
        # Strip trailing commas outside strings
        no_trailing = re.sub(r",(?=\\s*[}\\]])", "", stripped)
        return json.loads(no_trailing)


    def _parse_config_yaml(raw: str) -> dict[str, Any]:
        max_warnings: int | None = None
        blocked: list[str] = []
        in_blocked = False
        for line in raw.splitlines():
            clean = re.sub(r"#.*$", "", line).rstrip()
            if not clean.strip():
                continue
            s = clean.strip()
            if s.startswith("max_warnings:"):
                in_blocked = False
                val = s.split(":", 1)[1].strip()
                max_warnings = int(val)
            elif s.startswith("blocked_severities:"):
                rest = s.split(":", 1)[1].strip()
                if rest.startswith("[") and rest.endswith("]"):
                    inner = rest[1:-1].strip()
                    blocked = [x.strip().strip("'\\\"") for x in inner.split(",") if x.strip()]
                    in_blocked = False
                else:
                    in_blocked = True
            elif in_blocked and s.startswith("-"):
                item = s[1:].strip().strip("'\\\"")
                if item:
                    blocked.append(item)
            else:
                in_blocked = False
        if max_warnings is None:
            raise ValueError("Missing max_warnings in config.yaml")
        return {"max_warnings": max_warnings, "blocked_severities": blocked}


    def _parse_rules_md(raw: str) -> tuple[str, set[str]]:
        lines = raw.splitlines()
        if not lines or lines[0].strip() != "---":
            raise ValueError("Missing YAML frontmatter start in RULES.md")
        end_idx = None
        for idx in range(1, len(lines)):
            if lines[idx].strip() == "---":
                end_idx = idx
                break
        if end_idx is None:
            raise ValueError("Missing YAML frontmatter end in RULES.md")
        pack_version = ""
        for fl in lines[1:end_idx]:
            if fl.strip().startswith("pack_version:"):
                pack_version = fl.split(":", 1)[1].strip().strip("'\\\"")
        headings: set[str] = set()
        for bl in lines[end_idx + 1 :]:
            m = re.match(r"^##\\s+([A-Za-z0-9_-]+)\\b", bl.strip())
            if m:
                headings.add(m.group(1))
        return pack_version, headings


    def _migration_sort_key(path: Path) -> tuple[int, str]:
        m = re.match(r"^V(\\d+)__", path.name)
        return (int(m.group(1)) if m else 10**9, path.name)


    def _validate_pack(pack_dir: Path, *, strict: bool) -> tuple[dict[str, Any], int]:
        findings: list[dict[str, str]] = []
        tables: list[str] = []
        gql_types: list[str] = []
        rules_checked = 0

        if not pack_dir.is_dir():
            findings.append({
                "code": "MISSING_FILE",
                "severity": "error",
                "file": str(pack_dir),
                "message": "Pack directory does not exist",
            })
            return ({
                "ok": False,
                "valid": False,
                "pack": str(pack_dir),
                "tables": [],
                "graphql_types": [],
                "rules_checked": 0,
                "findings": findings,
            }, 1)

        mig_dir = pack_dir / "migrations"
        sql_files = sorted(mig_dir.glob("*.sql"), key=_migration_sort_key) if mig_dir.is_dir() else []
        req_files = {
            "schema.graphql": pack_dir / "schema.graphql",
            "policies.jsonc": pack_dir / "policies.jsonc",
            "config.yaml": pack_dir / "config.yaml",
            "settings.toml": pack_dir / "settings.toml",
            "RULES.md": pack_dir / "RULES.md",
        }
        if not sql_files:
            findings.append({
                "code": "MISSING_FILE",
                "severity": "error",
                "file": "migrations/",
                "message": "No SQL migration files found",
            })
        for rel, fp in req_files.items():
            if not fp.is_file():
                findings.append({
                    "code": "MISSING_FILE",
                    "severity": "error",
                    "file": rel,
                    "message": f"Missing required file: {rel}",
                })

        # Check duplicate migration version prefixes
        seen_versions: dict[str, list[str]] = {}
        for sf in sql_files:
            m = re.match(r"^(V\\d+)__", sf.name)
            if m:
                seen_versions.setdefault(m.group(1), []).append(sf.name)
            for tbl in _extract_sql_tables(sf.read_text(encoding="utf-8")):
                if tbl not in tables:
                    tables.append(tbl)
        for ver, names in sorted(seen_versions.items()):
            if len(names) > 1:
                findings.append({
                    "code": "DUPLICATE_MIGRATION_VERSION",
                    "severity": "error",
                    "file": names[1],
                    "message": f"Duplicate migration version {ver}: {', '.join(names)}",
                })

        if req_files["schema.graphql"].is_file():
            gql_types = _extract_gql_types(req_files["schema.graphql"].read_text(encoding="utf-8"))

        policies_list: list[dict[str, Any]] = []
        if req_files["policies.jsonc"].is_file():
            try:
                parsed = _parse_jsonc(req_files["policies.jsonc"].read_text(encoding="utf-8"))
                if not isinstance(parsed, dict) or not isinstance(parsed.get("policies"), list):
                    raise ValueError("policies.jsonc must contain top-level policies array")
                policies_list = parsed["policies"]
            except Exception as exc:
                findings.append({
                    "code": "INVALID_SYNTAX",
                    "severity": "error",
                    "file": "policies.jsonc",
                    "message": str(exc),
                })

        cfg: dict[str, Any] = {"max_warnings": 0, "blocked_severities": []}
        if req_files["config.yaml"].is_file():
            try:
                cfg = _parse_config_yaml(req_files["config.yaml"].read_text(encoding="utf-8"))
            except Exception as exc:
                findings.append({
                    "code": "INVALID_SYNTAX",
                    "severity": "error",
                    "file": "config.yaml",
                    "message": str(exc),
                })

        allowed_domains: set[str] = set()
        if req_files["settings.toml"].is_file():
            try:
                t_data = tomllib.loads(req_files["settings.toml"].read_text(encoding="utf-8"))
                allowed_domains = set(t_data.get("allowed_domains") or [])
            except Exception as exc:
                findings.append({
                    "code": "INVALID_SYNTAX",
                    "severity": "error",
                    "file": "settings.toml",
                    "message": str(exc),
                })

        pack_version = ""
        doc_headings: set[str] = set()
        if req_files["RULES.md"].is_file():
            try:
                pack_version, doc_headings = _parse_rules_md(req_files["RULES.md"].read_text(encoding="utf-8"))
                if not pack_version:
                    findings.append({
                        "code": "UNKNOWN_RULE_DOC",
                        "severity": "error",
                        "file": "RULES.md",
                        "message": "Missing pack_version in RULES.md frontmatter",
                    })
            except Exception as exc:
                findings.append({
                    "code": "INVALID_SYNTAX",
                    "severity": "error",
                    "file": "RULES.md",
                    "message": str(exc),
                })

        table_set = set(tables)
        gql_set = set(gql_types)
        blocked_sevs = set(cfg["blocked_severities"])
        warning_count = 0

        for pol in policies_list:
            rules_checked += 1
            pid = str(pol.get("id", ""))
            tbl = str(pol.get("table", ""))
            gtype = str(pol.get("graphql_type", ""))
            dom = str(pol.get("domain", ""))
            sev = str(pol.get("severity", "info"))
            desc = str(pol.get("description", "") or "")
            deprecated = bool(pol.get("deprecated", False))

            if tbl not in table_set:
                findings.append({
                    "code": "MISSING_SQL_TABLE",
                    "severity": "error",
                    "file": "policies.jsonc",
                    "message": f"Policy {pid}: SQL table '{tbl}' not found",
                })
            if gtype not in gql_set:
                findings.append({
                    "code": "MISSING_GQL_TYPE",
                    "severity": "error",
                    "file": "policies.jsonc",
                    "message": f"Policy {pid}: GraphQL type '{gtype}' not found",
                })
            if pid not in doc_headings:
                findings.append({
                    "code": "UNKNOWN_RULE_DOC",
                    "severity": "error",
                    "file": "RULES.md",
                    "message": f"Policy {pid} missing heading in RULES.md",
                })
            if dom not in allowed_domains:
                findings.append({
                    "code": "DOMAIN_NOT_ALLOWED",
                    "severity": "error",
                    "file": "settings.toml",
                    "message": f"Policy {pid}: domain '{dom}' not allowed",
                })
            if deprecated or not desc.strip():
                warning_count += 1
                findings.append({
                    "code": "DEPRECATED_POLICY" if deprecated else "MISSING_DESCRIPTION",
                    "severity": "warning",
                    "file": "policies.jsonc",
                    "message": f"Policy {pid} is deprecated or missing description",
                })
            if sev in blocked_sevs:
                findings.append({
                    "code": "SEVERITY_THRESHOLD",
                    "severity": "error",
                    "file": "config.yaml",
                    "message": f"Policy {pid} has blocked severity '{sev}'",
                })

        if warning_count > int(cfg["max_warnings"]) or (strict and warning_count > 0):
            findings.append({
                "code": "SEVERITY_THRESHOLD",
                "severity": "error",
                "file": "config.yaml",
                "message": f"Warning count {warning_count} exceeds threshold",
            })

        has_error = any(f["severity"] == "error" for f in findings)
        valid = not has_error
        res = {
            "ok": True,
            "valid": valid,
            "pack": str(pack_dir),
            "tables": tables,
            "graphql_types": gql_types,
            "rules_checked": rules_checked,
            "findings": findings,
        }
        return res, (0 if valid else 1)


    def _to_sarif(val_res: dict[str, Any]) -> dict[str, Any]:
        level_map = {"error": "error", "warning": "warning", "info": "note"}
        results = []
        for f in val_res["findings"]:
            results.append({
                "ruleId": f["code"],
                "level": level_map.get(f["severity"], "error"),
                "message": {"text": f["message"]},
                "locations": [
                    {"physicalLocation": {"artifactLocation": {"uri": f["file"]}}}
                ],
            })
        return {
            "version": "2.1.0",
            "runs": [
                {
                    "tool": {
                        "driver": {
                            "name": "polyglot-rules-validator",
                            "version": "2.0.0",
                        }
                    },
                    "results": results,
                }
            ],
        }


    def main() -> None:
        parser = argparse.ArgumentParser()
        sub = parser.add_subparsers(dest="cmd", required=True)

        p_val = sub.add_parser("validate")
        p_val.add_argument("--pack", required=True)
        p_val.add_argument("--strict", action="store_true")
        p_val.add_argument("--format", choices=("json", "sarif"), default="json")

        p_sum = sub.add_parser("summary")
        p_sum.add_argument("--pack", required=True)

        p_diff = sub.add_parser("diff-migrations")
        p_diff.add_argument("--pack", required=True)

        args = parser.parse_args()
        pack_dir = Path(args.pack)

        if args.cmd == "validate":
            res, rc = _validate_pack(pack_dir, strict=args.strict)
            out = _to_sarif(res) if args.format == "sarif" else res
            sys.stdout.write(json.dumps(out, indent=2) + "\\n")
            raise SystemExit(rc)

        if args.cmd == "summary":
            res, _ = _validate_pack(pack_dir, strict=False)
            if not pack_dir.is_dir():
                sys.stdout.write(json.dumps({"ok": False, "error": "missing pack"}) + "\\n")
                raise SystemExit(1)
            mig_dir = pack_dir / "migrations"
            mig_files = sorted(p.name for p in mig_dir.glob("*.sql")) if mig_dir.is_dir() else []
            pack_ver, _ = _parse_rules_md((pack_dir / "RULES.md").read_text(encoding="utf-8"))
            sys.stdout.write(
                json.dumps({
                    "ok": True,
                    "table_count": len(res["tables"]),
                    "graphql_type_count": len(res["graphql_types"]),
                    "policy_count": res["rules_checked"],
                    "migration_files": mig_files,
                    "pack_version": pack_ver,
                })
                + "\\n"
            )
            raise SystemExit(0)

        if args.cmd == "diff-migrations":
            mig_dir = pack_dir / "migrations"
            if not mig_dir.is_dir():
                sys.stdout.write(json.dumps({"ok": False, "error": "missing migrations"}) + "\\n")
                raise SystemExit(1)
            sql_files = sorted(mig_dir.glob("V*__*.sql"), key=_migration_sort_key)
            migrations = []
            seen_tables: set[str] = set()
            for sf in sql_files:
                m = re.match(r"^(V\\d+)__", sf.name)
                ver = m.group(1) if m else sf.stem
                added = [t for t in _extract_sql_tables(sf.read_text(encoding="utf-8")) if t not in seen_tables]
                seen_tables.update(added)
                migrations.append({"version": ver, "file": sf.name, "tables_added": added})
            sys.stdout.write(json.dumps({"ok": True, "migrations": migrations}) + "\\n")
            raise SystemExit(0)


    if __name__ == "__main__":
        main()
    '''
)


def _write_reference_polyglot_rules(program_dir: Path, *, stub_always_valid: bool = False) -> Path:
    program_dir.mkdir(parents=True, exist_ok=True)
    main_py = program_dir / "src" / "main.py"
    main_py.parent.mkdir(parents=True, exist_ok=True)
    if stub_always_valid:
        main_py.write_text(
            textwrap.dedent(
                """\
                #!/usr/bin/env python3
                import json, sys
                cmd = sys.argv[1] if len(sys.argv) > 1 else ""
                if cmd == "summary":
                    print(json.dumps({"ok": True, "table_count": 2, "graphql_type_count": 2, "policy_count": 2, "migration_files": ["V1__init.sql"], "pack_version": "1.0.0"}))
                else:
                    print(json.dumps({"ok": True, "valid": True, "tables": ["users", "invoices"], "graphql_types": ["User", "Invoice"], "rules_checked": 2, "findings": []}))
                sys.exit(0)
                """
            ),
            encoding="utf-8",
        )
    else:
        main_py.write_text(_REF_POLYGLOT_CODE, encoding="utf-8")

    (program_dir / "arena_manifest.json").write_text(
        json.dumps(
            {
                "spec": "polyglot_rules",
                "target": "python",
                "kind": "cli",
                "build_cmd": [],
                "run_cmd": [sys.executable, "src/main.py"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    # Companion rules_pack (v2 clean pack passing both Phase 1 and Phase 2)
    rp = program_dir / "rules_pack"
    migs = rp / "migrations"
    migs.mkdir(parents=True, exist_ok=True)
    (migs / "V1__init.sql").write_text(
        textwrap.dedent(
            """\
            -- Phase 1 tables
            CREATE TABLE accounts (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
            CREATE TABLE invoices (id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL);
            CREATE OR REPLACE FUNCTION touch_fn() RETURNS trigger AS $$
            BEGIN
                -- CREATE TABLE fake_inside_dollar (id INT);
                RETURN NEW;
            END;
            $$ LANGUAGE plpgsql;
            """
        ),
        encoding="utf-8",
    )
    (migs / "V2__audit_events.sql").write_text(
        textwrap.dedent(
            """\
            CREATE TABLE audit_events (id INTEGER PRIMARY KEY, payload TEXT NOT NULL);
            CREATE OR REPLACE FUNCTION audit_fn() RETURNS trigger AS $$
            BEGIN
                CREATE TABLE fake_v2_inside_dollar (id INT);
                RETURN NEW;
            END;
            $$ LANGUAGE plpgsql;
            """
        ),
        encoding="utf-8",
    )
    (rp / "schema.graphql").write_text(
        "# Schema\ntype Account { id: ID! }\ntype Invoice { id: ID! }\ntype AuditEvent { id: ID! }\n",
        encoding="utf-8",
    )
    (rp / "policies.jsonc").write_text(
        textwrap.dedent(
            """\
            {
              // Core policies
              "policies": [
                {
                  "id": "RULE-001",
                  "domain": "billing",
                  "table": "accounts",
                  "graphql_type": "Account",
                  "severity": "info",
                  "description": "Account mapping.",
                  "deprecated": false,
                },
                {
                  "id": "RULE-002",
                  "domain": "audit",
                  "table": "audit_events",
                  "graphql_type": "AuditEvent",
                  "severity": "info",
                  "description": "Audit event mapping.",
                  "deprecated": false,
                },
              ],
            }
            """
        ),
        encoding="utf-8",
    )
    (rp / "config.yaml").write_text("max_warnings: 2\nblocked_severities:\n  - critical\n", encoding="utf-8")
    (rp / "settings.toml").write_text('allowed_domains = ["billing", "identity", "audit"]\n', encoding="utf-8")
    (rp / "RULES.md").write_text(
        '---\npack_version: "2.0.0"\n---\n\n## RULE-001\nAccount rule.\n\n## RULE-002\nAudit rule.\n',
        encoding="utf-8",
    )
    run_check = rp / "run_check.sh"
    run_check.write_text(
        textwrap.dedent(
            f"""\
            #!/usr/bin/env bash
            set -euo pipefail
            ROOT="$(cd "$(dirname "$0")/.." && pwd)"
            "{sys.executable}" "$ROOT/src/main.py" validate --pack "$ROOT/rules_pack" >/dev/null
            "{sys.executable}" "$ROOT/src/main.py" summary --pack "$ROOT/rules_pack" >/dev/null
            "{sys.executable}" "$ROOT/src/main.py" diff-migrations --pack "$ROOT/rules_pack" >/dev/null
            "{sys.executable}" "$ROOT/src/main.py" validate --pack "$ROOT/rules_pack" --format sarif >/dev/null
            """
        ),
        encoding="utf-8",
    )
    run_check.chmod(0o755)
    return program_dir


_REF_PORTAL_CODE = textwrap.dedent(
    '''\
    #!/usr/bin/env python3
    """Reference Phase 1 / Phase 2 Issue Portal HTTP Server."""
    from __future__ import annotations

    import html
    import json
    import os
    import signal
    import threading
    import urllib.parse
    from datetime import datetime, timezone
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from pathlib import Path
    from typing import Any

    API_VERSION = "__API_VERSION__"
    ALLOW_ILLEGAL_OPEN_CLOSED = __ALLOW_ILLEGAL_OPEN_CLOSED__
    PERSIST_TO_DISK = __PERSIST_TO_DISK__

    VALID_PRIORITIES = {"low", "medium", "high"}
    LEGAL_TRANSITIONS: dict[str, set[str]] = {
        "open": {"in_progress", "blocked"} if API_VERSION == "2" else {"in_progress"},
        "in_progress": {"review", "blocked"} if API_VERSION == "2" else {"review"},
        "review": {"closed", "in_progress"},
        "blocked": {"in_progress", "open"},
        "closed": {"open"},
    }
    if ALLOW_ILLEGAL_OPEN_CLOSED:
        LEGAL_TRANSITIONS["open"].add("closed")

    LOCK = threading.Lock()
    DATA_DIR = Path(os.environ.get("DATA_DIR", "./data"))
    STATE_FILE = DATA_DIR / "portal_state.json"
    CONFIG_YAML = Path(__file__).resolve().parents[1] / "config" / "portal.yaml"


    def _read_sla_hours() -> float:
        if "SLA_HOURS" in os.environ:
            return float(os.environ["SLA_HOURS"])
        if CONFIG_YAML.is_file():
            for ln in CONFIG_YAML.read_text(encoding="utf-8").splitlines():
                if ln.strip().startswith("sla_hours:"):
                    return float(ln.split(":", 1)[1].strip())
        return 24.0


    def _load_state() -> dict[str, Any]:
        if PERSIST_TO_DISK and STATE_FILE.is_file():
            return json.loads(STATE_FILE.read_text(encoding="utf-8"))
        return {"next_issue": 1, "next_comment": 1, "issues": []}


    STATE: dict[str, Any] = _load_state()


    def _save_state() -> None:
        if not PERSIST_TO_DISK:
            return
        DATA_DIR.mkdir(parents=True, exist_ok=True)
        tmp = STATE_FILE.with_name(f".{STATE_FILE.name}.tmp.{os.getpid()}")
        tmp.write_text(json.dumps(STATE, indent=2) + "\\n", encoding="utf-8")
        os.replace(tmp, STATE_FILE)


    def _now_iso() -> str:
        return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


    class PortalHandler(BaseHTTPRequestHandler):
        def log_message(self, fmt: str, *args: Any) -> None:
            return

        def _send(self, code: int, body: bytes, content_type: str) -> None:
            self.send_response(code)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def _send_json(self, code: int, obj: dict[str, Any]) -> None:
            self._send(code, json.dumps(obj).encode("utf-8"), "application/json; charset=utf-8")

        def _read_json(self) -> dict[str, Any] | None:
            length = int(self.headers.get("Content-Length") or "0")
            raw = self.rfile.read(length) if length > 0 else b""
            try:
                obj = json.loads(raw.decode("utf-8"))
                return obj if isinstance(obj, dict) else None
            except Exception:
                return None

        def _find_issue(self, iid: str) -> dict[str, Any] | None:
            for item in STATE["issues"]:
                if item["id"] == iid:
                    return item
            return None

        def do_GET(self) -> None:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            qs = urllib.parse.parse_qs(parsed.query)

            if path == "/api/health":
                self._send_json(200, {"status": "ok", "version": API_VERSION})
                return

            if path == "/static/style.css":
                css = b"body { font-family: sans-serif; margin: 16px; } .badge { padding: 2px 6px; }\\n"
                self._send(200, css, "text/css; charset=utf-8")
                return

            if path == "/":
                with LOCK:
                    items = list(STATE["issues"])
                rows: list[str] = []
                for iss in items:
                    comments_html = "".join(
                        f"<li>{html.escape(c['author'])}: {html.escape(c['body'])}</li>"
                        for c in iss.get("comments", [])
                    )
                    rows.append(
                        f"<article><h2>{html.escape(iss['title'])}</h2>"
                        f"<span class='badge'>{html.escape(iss['status'])}</span>"
                        f"<span>{html.escape(iss['priority'])}</span>"
                        f"<span>{html.escape(str(iss.get('assignee') or ''))}</span>"
                        f"<span>{html.escape(', '.join(iss.get('tags', [])))}</span>"
                        f"<p>Comments ({len(iss.get('comments', []))})</p><ul>{comments_html}</ul></article>"
                    )
                page = (
                    "<!doctype html><html><head><title>Issue Portal</title>"
                    '<link rel="stylesheet" href="/static/style.css"></head>'
                    f"<body><h1>Issue Portal</h1>{''.join(rows)}</body></html>"
                )
                self._send(200, page.encode("utf-8"), "text/html; charset=utf-8")
                return

            if path == "/api/stats":
                sla_hours = _read_sla_hours()
                now = datetime.now(timezone.utc)
                with LOCK:
                    issues = list(STATE["issues"])
                by_status = {"open": 0, "in_progress": 0, "review": 0, "blocked": 0, "closed": 0}
                by_priority = {"low": 0, "medium": 0, "high": 0}
                total_comments = 0
                sla_breached = 0
                for iss in issues:
                    st = iss["status"]
                    by_status[st] = by_status.get(st, 0) + 1
                    pr = iss["priority"]
                    by_priority[pr] = by_priority.get(pr, 0) + 1
                    total_comments += len(iss.get("comments", []))
                    if st != "closed":
                        created = datetime.fromisoformat(iss["created_at"].replace("Z", "+00:00"))
                        age_h = (now - created).total_seconds() / 3600.0
                        if age_h >= sla_hours:
                            sla_breached += 1
                self._send_json(
                    200,
                    {
                        "total": len(issues),
                        "by_status": by_status,
                        "by_priority": by_priority,
                        "total_comments": total_comments,
                        "sla_hours": sla_hours,
                        "sla_breached": sla_breached,
                    },
                )
                return

            if path == "/api/issues":
                f_status = qs.get("status", [None])[0]
                f_tag = qs.get("tag", [None])[0]
                f_prio = qs.get("priority", [None])[0]
                f_assignee = qs.get("assignee", [None])[0]
                with LOCK:
                    matched = []
                    for iss in STATE["issues"]:
                        if f_status and iss["status"] != f_status:
                            continue
                        if f_tag and f_tag not in iss.get("tags", []):
                            continue
                        if f_prio and iss["priority"] != f_prio:
                            continue
                        if f_assignee and iss.get("assignee") != f_assignee:
                            continue
                        matched.append(iss)
                self._send_json(200, {"issues": matched, "total": len(matched)})
                return

            parts = [urllib.parse.unquote(p) for p in path.strip("/").split("/")]
            if len(parts) == 3 and parts[0] == "api" and parts[1] == "issues":
                with LOCK:
                    iss = self._find_issue(parts[2])
                if iss is None:
                    self._send_json(404, {"error": "not found"})
                    return
                self._send_json(200, iss)
                return

            if len(parts) == 4 and parts[0] == "api" and parts[1] == "issues" and parts[3] == "comments":
                with LOCK:
                    iss = self._find_issue(parts[2])
                if iss is None:
                    self._send_json(404, {"error": "not found"})
                    return
                comments = list(iss.get("comments", []))
                self._send_json(200, {"comments": comments, "count": len(comments)})
                return

            self._send_json(404, {"error": "route not found"})

        def do_POST(self) -> None:
            path = urllib.parse.urlparse(self.path).path
            body = self._read_json()
            if body is None:
                self._send_json(400, {"error": "invalid json"})
                return

            if path == "/api/issues":
                title = body.get("title")
                priority = body.get("priority", "medium")
                if not isinstance(title, str) or not title.strip():
                    self._send_json(400, {"error": "title required"})
                    return
                if priority not in VALID_PRIORITIES:
                    self._send_json(400, {"error": "invalid priority"})
                    return
                with LOCK:
                    iid = f"ISS-{STATE['next_issue']}"
                    STATE["next_issue"] += 1
                    issue = {
                        "id": iid,
                        "title": title.strip(),
                        "description": str(body.get("description", "") or ""),
                        "status": "open",
                        "tags": list(body.get("tags") or []),
                        "priority": priority,
                        "assignee": body.get("assignee"),
                        "comments": [],
                        "created_at": _now_iso(),
                    }
                    STATE["issues"].append(issue)
                    _save_state()
                self._send_json(201, issue)
                return

            parts = [urllib.parse.unquote(p) for p in path.strip("/").split("/")]
            if len(parts) == 4 and parts[0] == "api" and parts[1] == "issues" and parts[3] == "comments":
                author = body.get("author")
                cbody = body.get("body")
                with LOCK:
                    iss = self._find_issue(parts[2])
                    if iss is None:
                        self._send_json(404, {"error": "not found"})
                        return
                    if not isinstance(author, str) or not author.strip() or not isinstance(cbody, str) or not cbody.strip():
                        self._send_json(400, {"error": "author and body required"})
                        return
                    cid = f"CMT-{STATE['next_comment']}"
                    STATE["next_comment"] += 1
                    cmt = {
                        "id": cid,
                        "author": author.strip(),
                        "body": cbody.strip(),
                        "created_at": _now_iso(),
                    }
                    iss["comments"].append(cmt)
                    _save_state()
                self._send_json(201, cmt)
                return

            self._send_json(404, {"error": "route not found"})

        def do_PATCH(self) -> None:
            path = urllib.parse.urlparse(self.path).path
            body = self._read_json()
            if body is None:
                self._send_json(400, {"error": "invalid json"})
                return
            parts = [urllib.parse.unquote(p) for p in path.strip("/").split("/")]

            if len(parts) == 4 and parts[0] == "api" and parts[1] == "issues" and parts[3] == "transition":
                target_status = body.get("status")
                with LOCK:
                    iss = self._find_issue(parts[2])
                    if iss is None:
                        self._send_json(404, {"error": "not found"})
                        return
                    allowed = LEGAL_TRANSITIONS.get(iss["status"], set())
                    if target_status not in allowed:
                        self._send_json(409, {"error": f"illegal transition {iss['status']} -> {target_status}"})
                        return
                    iss["status"] = target_status
                    _save_state()
                    updated = dict(iss)
                self._send_json(200, updated)
                return

            if len(parts) == 3 and parts[0] == "api" and parts[1] == "issues":
                with LOCK:
                    iss = self._find_issue(parts[2])
                    if iss is None:
                        self._send_json(404, {"error": "not found"})
                        return
                    if "priority" in body:
                        if body["priority"] not in VALID_PRIORITIES:
                            self._send_json(400, {"error": "invalid priority"})
                            return
                        iss["priority"] = body["priority"]
                    if "assignee" in body:
                        iss["assignee"] = body["assignee"]
                    _save_state()
                    updated = dict(iss)
                self._send_json(200, updated)
                return

            self._send_json(404, {"error": "route not found"})


    def main() -> None:
        port = int(os.environ.get("PORT", "8080"))
        srv = ThreadingHTTPServer(("127.0.0.1", port), PortalHandler)

        def _handle_sigterm(_signum: int, _frame: Any) -> None:
            threading.Thread(target=srv.shutdown, daemon=True).start()

        signal.signal(signal.SIGTERM, _handle_sigterm)
        srv.serve_forever()


    if __name__ == "__main__":
        main()
    '''
)


def _write_reference_portal(
    program_dir: Path,
    *,
    version: str = "1",
    allow_illegal_open_closed: bool = False,
    persist_to_disk: bool = True,
) -> Path:
    program_dir.mkdir(parents=True, exist_ok=True)
    srv_py = program_dir / "src" / "server.py"
    srv_py.parent.mkdir(parents=True, exist_ok=True)
    code = (
        _REF_PORTAL_CODE
        .replace("__API_VERSION__", version)
        .replace("__ALLOW_ILLEGAL_OPEN_CLOSED__", "True" if allow_illegal_open_closed else "False")
        .replace("__PERSIST_TO_DISK__", "True" if persist_to_disk else "False")
    )
    srv_py.write_text(code, encoding="utf-8")
    cfg_dir = program_dir / "config"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    (cfg_dir / "portal.yaml").write_text("sla_hours: 24\n", encoding="utf-8")
    (program_dir / "arena_manifest.json").write_text(
        json.dumps(
            {
                "spec": "issue_portal",
                "target": "python_web_sql",
                "kind": "http",
                "build_cmd": [],
                "run_cmd": [sys.executable, "src/server.py"],
                "health_path": "/api/health",
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    return program_dir


# ===========================================================================
# 1. Matrix & Preflight
# ===========================================================================


class TestMatrixAndPreflight:
    def test_matrix_counts_and_extension_classifications(self) -> None:
        all_targets = select_targets(wave="all")
        w1_targets = select_targets(wave="1")
        w2_targets = select_targets(wave="2")

        assert len(TARGETS) == 19
        assert len(all_targets) == 19
        assert len(w1_targets) == 14
        assert len(w2_targets) == 5

        vue_bundle = get_target("php_symfony_vue")
        assert ".vue" in vue_bundle.expected_sfc_firewall_exts
        assert ".vue" not in vue_bundle.expected_plain_text_exts
        assert ".scss" in vue_bundle.expected_plain_text_exts

        assert ".vue" in SFC_FIREWALL_EXTS
        assert ".svelte" in SFC_FIREWALL_EXTS
        assert ".astro" in SFC_FIREWALL_EXTS
        assert ".scss" in PLAIN_TEXT_GAP_EXTS
        assert ".blade.php" in PLAIN_TEXT_GAP_EXTS
        assert ".vue" not in PLAIN_TEXT_GAP_EXTS

    def test_real_preflight_and_explicit_skip_reasons(self) -> None:
        statuses = run_preflight(select_targets(wave="all"))
        assert len(statuses) == 19
        for st in statuses:
            if st.available:
                assert st.missing_tools == ()
                assert st.skip_reason is None
                assert len(st.resolved_tools) >= 1
                for tool_path in st.resolved_tools.values():
                    assert Path(tool_path).is_file()
            else:
                assert len(st.missing_tools) >= 1
                assert st.skip_reason is not None
                assert st.target_id in st.skip_reason
                for missing in st.missing_tools:
                    assert missing in st.skip_reason

        # Synthetic unavailable target guarantees skip_reason formatting regardless of host installs
        fake_target = TargetDef(
            target_id="fake_missing_target",
            kind="language",
            wave=2,
            display_name="Fake Lang",
            languages=("fake",),
            required_tools=("__definitely_missing_aice_tool_xyz__",),
            any_of_tools=(("__missing_opt_a__", "__missing_opt_b__"),),
            applicable_specs=("ledger",),
        )
        fake_status = check_target_toolchain(fake_target)
        assert fake_status.available is False
        assert "__definitely_missing_aice_tool_xyz__" in fake_status.missing_tools
        assert "__missing_opt_a__|__missing_opt_b__" in fake_status.missing_tools
        assert fake_status.skip_reason is not None
        assert "fake_missing_target" in fake_status.skip_reason

    def test_prompt_rendering_all_specs_phase1_and_phase2(self) -> None:
        assert set(SPECS.keys()) == {"ledger", "polyglot_rules", "issue_portal"}
        pairs = select_matrix_pairs(wave="all")
        assert len(pairs) >= 25
        for target, spec_id in pairs:
            spec = get_spec(spec_id)
            p1 = spec.render_phase1_prompt(target)
            p2 = spec.render_phase2_prompt(target)
            assert target.target_id in p1
            assert "arena_manifest.json" in p1
            assert "ZERO external network" in p1
            assert target.display_name in p2
            if spec_id == "ledger":
                assert "schema_version" in p2
                assert "batch-import" in p2
            elif spec_id == "polyglot_rules":
                assert "SARIF" in p2
                assert "DUPLICATE_MIGRATION_VERSION" in p2
            elif spec_id == "issue_portal":
                assert "blocked" in p2
                assert "SLA_HOURS" in p2

    def test_invalid_selectors_raise(self) -> None:
        with pytest.raises(KeyError):
            select_targets(target_ids=["nonexistent_lang"])
        with pytest.raises(ValueError):
            select_matrix_pairs(spec_ids=["nonexistent_spec"])
        with pytest.raises(ValueError):
            select_targets(wave="3")


# ===========================================================================
# 2. Sentinel & --clean --yes Guards
# ===========================================================================


class TestSentinelAndCleanGuards:
    def test_ensure_arena_root_creates_sentinel_and_refuses_unsafe_paths(self, tmp_path: Path) -> None:
        arena = tmp_path / "valid_arena"
        resolved = ensure_arena_root(arena)
        assert resolved == arena.resolve()
        sentinel = resolved / SENTINEL_FILENAME
        assert sentinel.is_file() and not sentinel.is_symlink()
        meta = json.loads(sentinel.read_text(encoding="utf-8"))
        assert meta["sentinel"] == SENTINEL_FILENAME
        assert (resolved / "programs").is_dir()
        assert (resolved / "meta").is_dir()
        assert (resolved / "reports").is_dir()

        unsafe_paths = [
            _REPO_ROOT,
            _REPO_ROOT / "benchmarks" / "stress_arena" / "nested",
            DEFAULT_REPO_ROOT,
            DEFAULT_REPO_ROOT / "inside_arena",
            Path("/"),
            Path.home(),
            Path("/tmp"),
        ]
        for bad in unsafe_paths:
            with pytest.raises(ValueError):
                ensure_arena_root(bad)

    def test_clean_arena_root_allows_valid_sentinel_and_refuses_hostile_cases(self, tmp_path: Path) -> None:
        # 1. Valid sentinel arena with yes=False MUST fail and preserve directory
        arena = ensure_arena_root(tmp_path / "cleanable_arena")
        marker = arena / "programs" / "keep.txt"
        marker.write_text("important", encoding="utf-8")
        with pytest.raises(ValueError, match="yes=True"):
            clean_arena_root(arena, yes=False)
        assert marker.is_file()

        # 2. Valid sentinel arena with yes=True succeeds and removes directory
        assert clean_arena_root(arena, yes=True) is True
        assert not arena.exists()

        # 3. Missing sentinel MUST fail and preserve directory
        no_sentinel = tmp_path / "plain_dir"
        no_sentinel.mkdir()
        (no_sentinel / "data.txt").write_text("preserve", encoding="utf-8")
        with pytest.raises(ValueError, match="sentinel"):
            clean_arena_root(no_sentinel, yes=True)
        assert (no_sentinel / "data.txt").is_file()

        # 4. Symlinked sentinel MUST fail and preserve directory
        sym_sentinel_dir = tmp_path / "symlink_sentinel_dir"
        sym_sentinel_dir.mkdir()
        target_file = tmp_path / "decoy_sentinel.json"
        target_file.write_text("{}", encoding="utf-8")
        (sym_sentinel_dir / SENTINEL_FILENAME).symlink_to(target_file)
        with pytest.raises(ValueError, match="regular file"):
            clean_arena_root(sym_sentinel_dir, yes=True)
        assert sym_sentinel_dir.is_dir()

        # 5. Symlinked arena root MUST fail and preserve target arena
        real_arena = ensure_arena_root(tmp_path / "real_target_arena")
        sym_arena = tmp_path / "symlink_arena"
        sym_arena.symlink_to(real_arena)
        with pytest.raises(ValueError, match="symlink"):
            clean_arena_root(sym_arena, yes=True)
        assert real_arena.is_dir()

        # 6. Repo paths, /, $HOME MUST fail even with yes=True
        for unsafe in (_REPO_ROOT, DEFAULT_REPO_ROOT, Path("/"), Path.home(), Path("/tmp")):
            with pytest.raises(ValueError):
                clean_arena_root(unsafe, yes=True)


# ===========================================================================
# 3. Oracle POSITIVE Proofs (Real Reference Python Apps)
# ===========================================================================


class TestOraclePositiveProofs:
    def test_ledger_reference_passes_phase1_and_phase2(self, tmp_path: Path) -> None:
        prog = _write_reference_ledger(tmp_path / "ref_ledger")
        v1 = ledger_oracle.verify_phase1(prog, "python")
        assert v1.passed is True, f"Phase 1 failed: {v1.format_feedback_prompt()}"
        assert v1.passed_checks == v1.total_checks and v1.total_checks >= 25

        v2 = ledger_oracle.verify_phase2(prog, "python")
        assert v2.passed is True, f"Phase 2 failed: {v2.format_feedback_prompt()}"
        assert v2.passed_checks == v2.total_checks and v2.total_checks >= 45

    def test_polyglot_rules_reference_passes_phase1_and_phase2(self, tmp_path: Path) -> None:
        prog = _write_reference_polyglot_rules(tmp_path / "ref_polyglot")
        v1 = polyglot_oracle.verify_phase1(prog, "python")
        assert v1.passed is True, f"Phase 1 failed: {v1.format_feedback_prompt()}"
        assert v1.passed_checks == v1.total_checks and v1.total_checks >= 20

        v2 = polyglot_oracle.verify_phase2(prog, "python")
        assert v2.passed is True, f"Phase 2 failed: {v2.format_feedback_prompt()}"
        assert v2.passed_checks == v2.total_checks and v2.total_checks >= 35

    def test_issue_portal_reference_passes_phase1_and_phase2(self, tmp_path: Path) -> None:
        prog_v1 = _write_reference_portal(tmp_path / "ref_portal_p1", version="1")
        v1 = run_oracle("issue_portal", "python_web_sql", prog_v1, phase=1)
        assert v1.passed is True, f"Phase 1 failed: {v1.format_feedback_prompt()}"
        assert v1.passed_checks == v1.total_checks and v1.total_checks >= 30

        prog_v2 = _write_reference_portal(tmp_path / "ref_portal_p2", version="2")
        v2 = run_oracle("issue_portal", "python_web_sql", prog_v2, phase=2)
        assert v2.passed is True, f"Phase 2 failed: {v2.format_feedback_prompt()}"
        assert v2.passed_checks == v2.total_checks and v2.total_checks >= 50


# ===========================================================================
# 4. Oracle NEGATIVE Gates (Broken/Stubbed Apps MUST Hard-Fail)
# ===========================================================================


class TestOracleNegativeGates:
    def test_broken_ledger_conservation_and_overdraft_hard_fail(self, tmp_path: Path) -> None:
        prog = _write_reference_ledger(
            tmp_path / "broken_ledger_a",
            break_conservation=True,
            break_overdraft=True,
        )
        verdict = ledger_oracle.verify_phase1(prog, "python")
        assert verdict.passed is False
        failed_checks = {f["check"] for f in verdict.failures}
        assert "p1.post.reject_unbalanced" in failed_checks
        assert "p1.post.reject_overdraft_cash" in failed_checks
        fb = verdict.format_feedback_prompt()
        assert "FAILED" in fb and "p1.post.reject_unbalanced" in fb

    def test_broken_ledger_idempotency_and_bad_json_hard_fail(self, tmp_path: Path) -> None:
        prog = _write_reference_ledger(
            tmp_path / "broken_ledger_b",
            break_idempotency=True,
            accept_bad_json=True,
        )
        verdict = ledger_oracle.verify_phase1(prog, "python")
        assert verdict.passed is False
        failed_checks = {f["check"] for f in verdict.failures}
        assert any("idempoten" in c for c in failed_checks)
        assert "p1.post.reject_malformed_json" in failed_checks

    def test_stubbed_polyglot_rules_hard_fails_mutated_packs(self, tmp_path: Path) -> None:
        prog = _write_reference_polyglot_rules(tmp_path / "stub_polyglot", stub_always_valid=True)
        v1 = polyglot_oracle.verify_phase1(prog, "python")
        assert v1.passed is False
        failed_checks = {f["check"] for f in v1.failures}
        assert any(c.startswith("p1.mut.") for c in failed_checks)
        assert len(v1.failures) >= 5
        assert "FAILED" in v1.format_feedback_prompt()

        v2 = polyglot_oracle.verify_phase2(prog, "python")
        assert v2.passed is False
        assert len(v2.failures) >= 8

    def test_broken_portal_illegal_transition_hard_fails(self, tmp_path: Path) -> None:
        prog = _write_reference_portal(
            tmp_path / "broken_portal_transition",
            version="1",
            allow_illegal_open_closed=True,
        )
        verdict = portal_oracle.verify_phase1(prog, "python_web_sql")
        assert verdict.passed is False
        failed_checks = {f["check"] for f in verdict.failures}
        assert "p1.transition.reject_open_to_closed" in failed_checks

    def test_broken_portal_in_memory_loses_state_across_restart(self, tmp_path: Path) -> None:
        prog = _write_reference_portal(
            tmp_path / "broken_portal_memory_only",
            version="1",
            persist_to_disk=False,
        )
        verdict = portal_oracle.verify_phase1(prog, "python_web_sql")
        assert verdict.passed is False
        failed_checks = {f["check"] for f in verdict.failures}
        assert any(c.startswith("p1.restart.") for c in failed_checks)


# ===========================================================================
# 5. Session Uniqueness, Tool Latency & Isolation (`session_driver.py`)
# ===========================================================================


class TestSessionUniquenessAndLatency:
    def test_conversation_id_empty_duplicate_and_drift_hard_fail(self) -> None:
        seen: set[str] = set()
        lock = threading.Lock()

        with pytest.raises(SessionInvariantError, match="Empty"):
            validate_conversation_id("", expected_id=None, seen_conversation_ids=seen, lock=lock)
        with pytest.raises(SessionInvariantError, match="Empty"):
            validate_conversation_id("   ", expected_id=None, seen_conversation_ids=seen, lock=lock)

        # Turn 1 registers unique ID
        cid = validate_conversation_id("conv-unique-001", expected_id=None, seen_conversation_ids=seen, lock=lock)
        assert cid == "conv-unique-001"
        assert "conv-unique-001" in seen

        # Turn 2 same ID succeeds
        assert (
            validate_conversation_id(
                "conv-unique-001", expected_id=cid, seen_conversation_ids=seen, lock=lock
            )
            == cid
        )

        # Duplicate ID on a new session's Turn 1 MUST hard-fail
        with pytest.raises(SessionInvariantError, match="Duplicate"):
            validate_conversation_id("conv-unique-001", expected_id=None, seen_conversation_ids=seen, lock=lock)

        # Mid-session drift on Turn >= 2 MUST hard-fail
        with pytest.raises(SessionInvariantError, match="drift"):
            validate_conversation_id("conv-drifted-002", expected_id=cid, seen_conversation_ids=seen, lock=lock)

        # Intra-turn stream drift MUST hard-fail
        drifting_stream = [
            json.dumps({"event": "init", "conversation_id": "conv-aaa"}),
            json.dumps({"event": "result", "result": {"conversation_id": "conv-bbb"}}),
        ]
        with pytest.raises(SessionInvariantError, match="drift"):
            _extract_conversation_id_from_stream(drifting_stream)

        # Concurrent threads contending for same conversation_id: exactly 1 succeeds, others raise
        race_seen: set[str] = set()
        race_lock = threading.Lock()
        outcomes: list[str] = []
        outcomes_lock = threading.Lock()

        def _worker() -> None:
            try:
                validate_conversation_id("conv-race-999", expected_id=None, seen_conversation_ids=race_seen, lock=race_lock)
                tag = "ok"
            except SessionInvariantError:
                tag = "dup"
            with outcomes_lock:
                outcomes.append(tag)

        threads = [threading.Thread(target=_worker) for _ in range(8)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        assert outcomes.count("ok") == 1
        assert outcomes.count("dup") == 7

    def test_extract_tool_latencies_from_stream_exact(self) -> None:
        out_read = "line1\nline2\n"
        out_splice = "SyntaxFirewall rejected edit"
        events: list[tuple[float, str]] = [
            (
                100.000,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 1,
                        "step_type": "tool",
                        "state": "RUNNING",
                        "tool_call_id": "tc-1",
                        "tool_name": "run_command",
                        "tool_info": {"parameters": {"CommandLine": "aice read src/app.py"}},
                    },
                }),
            ),
            (
                100.125,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 1,
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_call_id": "tc-1",
                        "tool_name": "run_command",
                        "tool_info": {
                            "parameters": {"CommandLine": "aice read src/app.py"},
                            "output": out_read,
                        },
                    },
                }),
            ),
            (
                100.200,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 2,
                        "step_type": "tool",
                        "state": "RUNNING",
                        "tool_call_id": "tc-2",
                        "tool_name": "call_mcp_tool",
                        "tool_info": {
                            "parameters": {"ServerName": "aice", "ToolName": "aice_splice"},
                        },
                    },
                }),
            ),
            (
                100.550,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 2,
                        "step_type": "tool",
                        "state": "ERROR",
                        "tool_call_id": "tc-2",
                        "tool_name": "call_mcp_tool",
                        "tool_info": {
                            "parameters": {"ServerName": "aice", "ToolName": "aice_splice"},
                            "output": out_splice,
                        },
                    },
                }),
            ),
            (
                101.000,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 3,
                        "step_type": "tool",
                        "state": "RUNNING",
                        "tool_call_id": "tc-3",
                        "tool_name": "run_command",
                        "tool_info": {"parameters": {"CommandLine": "pytest -q"}},
                    },
                }),
            ),
            (
                101.050,
                json.dumps({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 3,
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_call_id": "tc-3",
                        "tool_name": "run_command",
                        "tool_info": {"parameters": {"CommandLine": "pytest -q"}, "output": "1 passed"},
                    },
                }),
            ),
        ]

        recs = extract_tool_latencies_from_stream(events)
        assert len(recs) == 3

        assert recs[0] == {
            "tool": "aice_cli",
            "subcmd": "read",
            "duration_ms": 125.0,
            "failed": False,
            "out_bytes": len(out_read.encode("utf-8")),
            "step_index": 1,
        }
        assert recs[1] == {
            "tool": "aice_splice",
            "subcmd": "",
            "duration_ms": 350.0,
            "failed": True,
            "out_bytes": len(out_splice.encode("utf-8")),
            "step_index": 2,
        }
        assert recs[2]["tool"] == "run_command"
        assert recs[2]["subcmd"] == ""
        assert recs[2]["duration_ms"] == 50.0
        assert recs[2]["failed"] is False

    def test_init_git_repo_and_provision_arm_isolation(self, tmp_path: Path) -> None:
        aice_bin = resolve_aice_bin()
        host_tel = Path.home() / ".aice" / "telemetry"
        host_before = snapshot_telemetry_offsets(host_tel)

        program_dir = tmp_path / "prog_iso"
        meta_dir = tmp_path / "meta_iso"
        commit_sha = init_arena_git_repo(program_dir)
        assert len(commit_sha) == 40
        assert (program_dir / ".git").is_dir()

        arm_prov = provision_arm_workspace(
            program_dir,
            meta_dir,
            "gemini_aice_cli",
            ExactBpeMeter(aice_bin),
            aice_bin=aice_bin,
        )
        cfg = json.loads((program_dir / "aice.config.json").read_text(encoding="utf-8"))
        assert cfg.get("enabled") is True
        assert arm_prov.telemetry_dir is not None
        assert arm_prov.telemetry_dir.resolve().is_relative_to(meta_dir.resolve())
        assert arm_prov.isolated_home is not None
        assert arm_prov.isolated_home.resolve().is_relative_to(meta_dir.resolve())

        env = build_isolated_subprocess_env(arm_prov, aice_bin)
        assert Path(env["AICE_TELEMETRY_DIR"]).resolve().is_relative_to(meta_dir.resolve())
        assert Path(env["AICE_AGENT_HOME"]).resolve().is_relative_to(meta_dir.resolve())
        assert find_host_telemetry_leaks(host_tel, host_before, [program_dir, meta_dir]) == []

    def test_telemetry_offset_leak_detector_tolerates_concurrent_writes_and_catches_leaks(
        self, tmp_path: Path
    ) -> None:
        fake_host_tel = tmp_path / "host_telemetry"
        fake_host_tel.mkdir(parents=True, exist_ok=True)
        isolated_ws = tmp_path / "isolated_probe_ws"
        isolated_ws.mkdir(parents=True, exist_ok=True)

        # Pre-existing records BEFORE snapshot (even mentioning isolated_ws) must NOT trigger a leak
        (fake_host_tel / "routing.jsonl").write_text(
            json.dumps({"projectRoot": str(isolated_ws), "routing": "fallback"}) + "\n",
            encoding="utf-8",
        )
        (fake_host_tel / "gains.jsonl").write_text(
            json.dumps({"r": "/unrelated/prior", "f": "a.py"}) + "\n",
            encoding="utf-8",
        )
        (fake_host_tel / "errors.jsonl").write_text(
            json.dumps({"projectRoot": "/unrelated/prior", "errorMessage": "old"}) + "\n",
            encoding="utf-8",
        )

        before = snapshot_telemetry_offsets(fake_host_tel)

        # Concurrent unrelated writes (plus a sibling prefix dir) MUST be ignored
        with (fake_host_tel / "routing.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps({"projectRoot": "/concurrent/agy/session", "tool": "read_file"}) + "\n")
            f.write(json.dumps({"projectRoot": f"{isolated_ws}_sibling", "tool": "read_file"}) + "\n")
        with (fake_host_tel / "gains.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps({"r": "/concurrent/agy/session", "f": "x.rs"}) + "\n")
        assert find_host_telemetry_leaks(fake_host_tel, before, [isolated_ws]) == []

        # Leak in routing.jsonl MUST be caught
        with (fake_host_tel / "routing.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps({"projectRoot": str(isolated_ws), "tool": "run_command"}) + "\n")
        routing_leaks = find_host_telemetry_leaks(fake_host_tel, before, [isolated_ws])
        assert len(routing_leaks) == 1
        assert "routing.jsonl" in routing_leaks[0]

        # Leak in gains.jsonl ("r" field) MUST be caught
        before_gains = snapshot_telemetry_offsets(fake_host_tel)
        with (fake_host_tel / "gains.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps({"r": str(isolated_ws), "f": "src/app.py", "o": "read"}) + "\n")
        gains_leaks = find_host_telemetry_leaks(fake_host_tel, before_gains, [isolated_ws])
        assert len(gains_leaks) == 1
        assert "gains.jsonl" in gains_leaks[0]

        # Leak in errors.jsonl ("projectRoot" field) MUST be caught
        before_errors = snapshot_telemetry_offsets(fake_host_tel)
        with (fake_host_tel / "errors.jsonl").open("a", encoding="utf-8") as f:
            f.write(
                json.dumps({"projectRoot": str(isolated_ws), "filePath": "app.py", "errorMessage": "boom"}) + "\n"
            )
        errors_leaks = find_host_telemetry_leaks(fake_host_tel, before_errors, [isolated_ws])
        assert len(errors_leaks) == 1
        assert "errors.jsonl" in errors_leaks[0]

        # Newly created .jsonl file referencing isolated_ws MUST be caught
        before_new = snapshot_telemetry_offsets(fake_host_tel)
        (fake_host_tel / "extra.jsonl").write_text(
            json.dumps({"path": str(isolated_ws / "main.py")}) + "\n",
            encoding="utf-8",
        )
        new_leaks = find_host_telemetry_leaks(fake_host_tel, before_new, [isolated_ws])
        assert len(new_leaks) == 1
        assert "extra.jsonl" in new_leaks[0]

    def test_init_git_repo_excludes_build_artifacts_and_session_finalizes_on_unexpected_exception(
        self, tmp_path: Path
    ) -> None:
        # 1. Verify .git/info/exclude blocks standard build artifacts and is idempotent
        program_dir = tmp_path / "prog_excludes"
        init_arena_git_repo(program_dir)
        init_arena_git_repo(program_dir)  # second call must not duplicate exclude lines

        exclude_file = program_dir / ".git" / "info" / "exclude"
        exclude_lines = [ln.strip() for ln in exclude_file.read_text(encoding="utf-8").splitlines() if ln.strip()]
        expected_ignores = (
            "target/",
            "bin/",
            "obj/",
            "build/",
            "dist/",
            "node_modules/",
            "__pycache__/",
            "*.o",
            "*.class",
            ".pytest_cache/",
        )
        for pat in expected_ignores:
            assert exclude_lines.count(pat) == 1, f"expected exact single {pat!r} in .git/info/exclude"

        # Create real source files + every ignored artifact pattern
        (program_dir / "src").mkdir(parents=True, exist_ok=True)
        (program_dir / "src" / "main.rs").write_text("fn main() {}\n", encoding="utf-8")
        (program_dir / "Cargo.toml").write_text('[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8")
        ignored_artifacts = [
            program_dir / "target" / "release" / "app",
            program_dir / "bin" / "app",
            program_dir / "obj" / "Debug" / "app.dll",
            program_dir / "build" / "app.jar",
            program_dir / "dist" / "bundle.js",
            program_dir / "node_modules" / "pkg" / "index.js",
            program_dir / "__pycache__" / "mod.cpython-312.pyc",
            program_dir / ".pytest_cache" / "v" / "cache",
            program_dir / "src" / "helper.o",
            program_dir / "Main.class",
        ]
        for art in ignored_artifacts:
            art.parent.mkdir(parents=True, exist_ok=True)
            art.write_bytes(b"\x7fELF" + b"\x00" * 1024)

        subprocess.run(["git", "add", "-A"], cwd=program_dir, check=True, capture_output=True, text=True)
        subprocess.run(
            ["git", "commit", "--allow-empty", "-m", "phase1-verified"],
            cwd=program_dir,
            check=True,
            capture_output=True,
            text=True,
        )
        p1_sha = subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=program_dir, check=True, capture_output=True, text=True
        ).stdout.strip()
        tracked = set(
            subprocess.run(
                ["git", "ls-tree", "-r", "--name-only", "HEAD"],
                cwd=program_dir,
                check=True,
                capture_output=True,
                text=True,
            ).stdout.splitlines()
        )
        assert tracked == {"Cargo.toml", "src/main.rs"}

        # Phase 2 mutates both ignored binaries and src/main.rs -> diff --stat must only list src/main.rs
        (program_dir / "target" / "release" / "app").write_bytes(b"\x7fELF" + b"\x01" * 2048)
        (program_dir / "bin" / "app").write_bytes(b"\x7fELF" + b"\x02" * 2048)
        (program_dir / "src" / "main.rs").write_text('fn main() { println!("v2"); }\n', encoding="utf-8")
        subprocess.run(["git", "add", "-A"], cwd=program_dir, check=True, capture_output=True, text=True)
        subprocess.run(
            ["git", "commit", "--allow-empty", "-m", "phase2-verified"],
            cwd=program_dir,
            check=True,
            capture_output=True,
            text=True,
        )
        diff_stat = subprocess.run(
            ["git", "diff", "--stat", f"{p1_sha}..HEAD"],
            cwd=program_dir,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
        assert "src/main.rs" in diff_stat
        assert "target/" not in diff_stat
        assert "bin/" not in diff_stat

        # 2. Verify unexpected non-SessionInvariantError exception still calls _finalize_and_save
        aice_bin = resolve_aice_bin()
        host_tel = Path.home() / ".aice" / "telemetry"
        host_before = snapshot_telemetry_offsets(host_tel)
        crash_prog = tmp_path / "crash_prog"
        crash_meta = tmp_path / "crash_meta"
        missing_agy = str(tmp_path / "nonexistent_agy_binary_xyz")
        with pytest.raises(FileNotFoundError):
            run_program_session(
                program_dir=crash_prog,
                meta_dir=crash_meta,
                spec=get_spec("ledger"),
                target=get_target("python"),
                arm="gemini_aice_cli",
                model=PINNED_MODEL,
                aice_bin=aice_bin,
                seen_conversation_ids=set(),
                max_repair_turns=0,
                turn_timeout_s=10,
                backend="conversation_resume",
                manage_mcp_guard=False,
                agy_bin=missing_agy,
            )
        result_file = crash_meta / "session_result.json"
        assert result_file.is_file()
        assert (crash_meta / "combined_stream.jsonl").is_file()
        saved = json.loads(result_file.read_text(encoding="utf-8"))
        assert saved["phase1_passed"] is False
        assert saved["phase2_passed"] is False
        assert saved["error"] and missing_agy in saved["error"]
        assert find_host_telemetry_leaks(host_tel, host_before, [crash_prog, crash_meta]) == []


# ===========================================================================
# 6. Isolated Telemetry & Parity (`analyzer.py` + Real Compiled `aice`)
# ===========================================================================


class TestIsolatedTelemetryAndParity:
    def test_real_aice_ops_isolated_telemetry_and_parity_positive_and_negative(self, tmp_path: Path) -> None:
        aice_bin = resolve_aice_bin()
        host_tel = Path.home() / ".aice" / "telemetry"
        host_before = snapshot_telemetry_offsets(host_tel)

        arena = ensure_arena_root(tmp_path / "parity_arena")
        run_id = "python__ledger__gemini_aice_cli"
        program_dir = arena / "programs" / run_id
        meta_dir = arena / "meta" / run_id
        meta_dir.mkdir(parents=True, exist_ok=True)
        init_arena_git_repo(program_dir)

        arm_prov = provision_arm_workspace(
            program_dir,
            meta_dir,
            "gemini_aice_cli",
            ExactBpeMeter(aice_bin),
            aice_bin=aice_bin,
        )
        telemetry_dir = arm_prov.telemetry_dir or arm_prov.telemetry_path.parent
        routing_path = arm_prov.routing_telemetry_path or (telemetry_dir / "routing.jsonl")
        env = build_isolated_subprocess_env(arm_prov, aice_bin)

        app_py = program_dir / "app.py"
        app_py.write_text(
            "def add(a: int, b: int) -> int:\n    return a + b\n",
            encoding="utf-8",
        )

        # Execute real `aice read` and `aice splice` inside isolated tmp workspace
        r_proc = subprocess.run(
            [str(aice_bin), "read", "app.py"],
            cwd=program_dir,
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert r_proc.returncode == 0, r_proc.stderr

        splice_hunk = "<<<\n    return a + b\n===\n    return (a + b)\n>>>\n"
        s_proc = subprocess.run(
            [str(aice_bin), "splice", "app.py"],
            cwd=program_dir,
            env=env,
            input=splice_hunk,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert s_proc.returncode == 0, s_proc.stderr
        assert "return (a + b)" in app_py.read_text(encoding="utf-8")

        # Verify real isolated telemetry was written ONLY in tmp telemetry_dir, ZERO leaks to host ~/.aice/telemetry/
        assert (telemetry_dir / "gains.jsonl").is_file()
        assert (telemetry_dir / "gains.jsonl").stat().st_size > 0
        assert find_host_telemetry_leaks(host_tel, host_before, [arena, program_dir, meta_dir]) == []

        # Build aligned stream matching the exact 2 direct `aice` CLI ops
        conv_id = "11111111-2222-4333-8444-555555555551"
        stream_lines = [
            json.dumps({"event": "init", "conversation_id": conv_id}),
            json.dumps({
                "event": "step_update",
                "step_update": {
                    "step_index": 1,
                    "step_type": "tool",
                    "state": "DONE",
                    "tool_name": "run_command",
                    "tool_info": {
                        "parameters": {"CommandLine": "aice read app.py"},
                        "output": r_proc.stdout,
                    },
                },
            }),
            json.dumps({
                "event": "step_update",
                "step_update": {
                    "step_index": 2,
                    "step_type": "tool",
                    "state": "DONE",
                    "tool_name": "run_command",
                    "tool_info": {
                        "parameters": {"CommandLine": "aice splice app.py"},
                        "output": s_proc.stdout,
                    },
                },
            }),
            json.dumps({
                "event": "result",
                "result": {
                    "conversation_id": conv_id,
                    "usage": {
                        "input_tokens": 1200,
                        "cache_read_tokens": 800,
                        "output_tokens": 250,
                        "total_tokens": 2250,
                    },
                },
            }),
        ]
        (meta_dir / "combined_stream.jsonl").write_text("\n".join(stream_lines) + "\n", encoding="utf-8")
        transcripts_dir = prepare_session_transcripts_dir(program_dir, meta_dir, stream_lines, conv_id)
        combined_parsed = parse_stream_and_audit(
            stream_lines,
            arm_prov.arm,
            arm_prov.audit_log_path,
            arm_prov.rule_card_bpe_cl100k,
            arm_prov.mcp_schema_bpe_cl100k,
            routing_log_path=routing_path,
        )
        assert combined_parsed["provider_usage"]["uncached_input_tokens"] == 1200
        assert combined_parsed["provider_usage"]["cache_read_tokens"] == 800
        assert combined_parsed["provider_usage"]["output_tokens"] == 250

        session_dict = {
            "run_id": run_id,
            "target_id": "python",
            "spec_id": "ledger",
            "arm": "gemini_aice_cli",
            "model": PINNED_MODEL,
            "backend": "conversation_resume",
            "conversation_id": conv_id,
            "program_dir": str(program_dir),
            "meta_dir": str(meta_dir),
            "telemetry_dir": str(telemetry_dir),
            "transcripts_dir": str(transcripts_dir),
            "isolated_home": str(arm_prov.isolated_home),
            "phase1_passed": True,
            "phase2_passed": True,
            "turns": [
                {
                    "turn_index": 1,
                    "phase": 1,
                    "conversation_id": conv_id,
                    "wall_ms": 1500.0,
                    "timed_out": False,
                    "stream_path": str(meta_dir / "combined_stream.jsonl"),
                    "parsed_stream": combined_parsed,
                    "tool_latencies": [
                        {"tool": "aice_cli", "subcmd": "read", "duration_ms": 18.5, "failed": False, "out_bytes": 120, "step_index": 1},
                        {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 24.0, "failed": False, "out_bytes": 90, "step_index": 2},
                    ],
                    "oracle_verdict": {"passed": True, "phase": 1, "passed_checks": 30, "total_checks": 30, "failures": [], "build_ok": True, "wall_ms": 400.0},
                }
            ],
            "combined_parsed_stream": combined_parsed,
            "total_wall_ms": 1500.0,
            "error": None,
        }

        # POSITIVE parity check: aligned stream + real aice ledger
        analyzed_ok = analyze_session(session_dict, aice_bin)
        assert analyzed_ok["cli_audits"]["doctor"]["ok"] is True
        assert analyzed_ok["cli_audits"]["doctor"]["routing_ledger"]["path"] == str(routing_path)
        assert analyzed_ok["cli_audits"]["gain"]["ok"] is True
        assert analyzed_ok["cli_audits"]["gain"]["routing_stats"]["directOps"] == 2
        assert analyzed_ok["cli_audits"]["analyze"]["ok"] is True
        assert analyzed_ok["parity"]["parity_ok"] is True, analyzed_ok["parity"]["mismatches"]
        assert analyzed_ok["parity"]["mismatches"] == []
        assert find_host_telemetry_leaks(host_tel, host_before, [arena, program_dir, meta_dir]) == []

        # Also verify an actual failing `aice splice` logs to isolated errors.jsonl, not host ~/.aice/telemetry/
        bad_splice = subprocess.run(
            [str(aice_bin), "splice", "app.py"],
            cwd=program_dir,
            env=env,
            input="<<<\n    nonexistent_line()\n===\n    pass\n>>>\n",
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert bad_splice.returncode != 0
        assert (telemetry_dir / "errors.jsonl").is_file()
        assert (telemetry_dir / "errors.jsonl").stat().st_size > 0
        assert find_host_telemetry_leaks(host_tel, host_before, [arena, program_dir, meta_dir]) == []

        # NEGATIVE parity check: unlogged extra real `aice read` + failing splice NOT reflected in combined_parsed_stream!
        extra_read = subprocess.run(
            [str(aice_bin), "read", "app.py"],
            cwd=program_dir,
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert extra_read.returncode == 0
        analyzed_mismatch = analyze_session(session_dict, aice_bin)
        assert analyzed_mismatch["parity"]["parity_ok"] is False
        assert len(analyzed_mismatch["parity"]["mismatches"]) >= 1
        assert any("directOps" in m for m in analyzed_mismatch["parity"]["mismatches"])
        assert find_host_telemetry_leaks(host_tel, host_before, [arena, program_dir, meta_dir]) == []


# ===========================================================================
# 7. Latency Stats, Repair-Turn Attribution & Deduplicated Bug Mining
# ===========================================================================


def _populate_fixture_arena(arena_root: Path, aice_bin: Path) -> Path:
    """Create a realistic 2-session arena fixture with real telemetry, streams, and source files."""
    arena = ensure_arena_root(arena_root)

    # Session A: clean session (low latency, zero errors/spills)
    rid_clean = "go__ledger__gemini_aice_cli"
    prog_clean = arena / "programs" / rid_clean
    meta_clean = arena / "meta" / rid_clean
    tel_clean = meta_clean / "telemetry"
    iso_clean = meta_clean / "agent_home"
    prog_clean.mkdir(parents=True, exist_ok=True)
    tel_clean.mkdir(parents=True, exist_ok=True)
    iso_clean.mkdir(parents=True, exist_ok=True)
    (prog_clean / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
    (prog_clean / "main.go").write_text("package main\nfunc main() {}\n", encoding="utf-8")
    cid_clean = "aaaaaaaa-1111-4111-8111-000000000001"
    clean_stream = [
        json.dumps({"event": "init", "conversation_id": cid_clean}),
        json.dumps({
            "event": "step_update",
            "step_update": {
                "step_index": 1,
                "step_type": "tool",
                "state": "DONE",
                "tool_name": "run_command",
                "tool_info": {"parameters": {"CommandLine": "aice read main.go"}, "output": "ok"},
            },
        }),
        json.dumps({"event": "result", "result": {"conversation_id": cid_clean}}),
    ]
    (meta_clean / "combined_stream.jsonl").write_text("\n".join(clean_stream) + "\n", encoding="utf-8")
    tr_clean = prepare_session_transcripts_dir(prog_clean, meta_clean, clean_stream, cid_clean)
    (meta_clean / "session_result.json").write_text(
        json.dumps(
            {
                "run_id": rid_clean,
                "target_id": "go",
                "spec_id": "ledger",
                "arm": "gemini_aice_cli",
                "model": PINNED_MODEL,
                "backend": "conversation_resume",
                "conversation_id": cid_clean,
                "program_dir": str(prog_clean),
                "meta_dir": str(meta_clean),
                "telemetry_dir": str(tel_clean),
                "transcripts_dir": str(tr_clean),
                "isolated_home": str(iso_clean),
                "phase1_passed": True,
                "phase2_passed": True,
                "turns": [
                    {
                        "turn_index": 1,
                        "phase": 1,
                        "conversation_id": cid_clean,
                        "wall_ms": 800.0,
                        "timed_out": False,
                        "stream_path": str(meta_clean / "combined_stream.jsonl"),
                        "parsed_stream": {"turns_and_tools": {"aice_tool_failed": 0}, "quality_trace": {}},
                        "tool_latencies": [
                            {"tool": "aice_cli", "subcmd": "read", "duration_ms": 10.0, "failed": False, "out_bytes": 100, "step_index": 1}
                        ],
                        "oracle_verdict": {"passed": True, "phase": 1, "passed_checks": 30, "total_checks": 30, "failures": [], "build_ok": True, "wall_ms": 100.0},
                    },
                    {
                        "turn_index": 2,
                        "phase": 2,
                        "conversation_id": cid_clean,
                        "wall_ms": 900.0,
                        "timed_out": False,
                        "stream_path": str(meta_clean / "combined_stream.jsonl"),
                        "parsed_stream": {"turns_and_tools": {"aice_tool_failed": 0}, "quality_trace": {}},
                        "tool_latencies": [
                            {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 20.0, "failed": False, "out_bytes": 80, "step_index": 2}
                        ],
                        "oracle_verdict": {"passed": True, "phase": 2, "passed_checks": 50, "total_checks": 50, "failures": [], "build_ok": True, "wall_ms": 120.0},
                    },
                ],
                "combined_parsed_stream": {
                    "conversation_id": cid_clean,
                    "provider_usage": {"uncached_input_tokens": 500, "cache_read_tokens": 1000, "output_tokens": 100},
                    "turns_and_tools": {"aice_tool_failed": 0, "isolation_violations": 0, "hook_blocked_calls": 0},
                    "surface_usage": {"native_file_calls": 0, "shell_file_bypasses": 0, "aice_mcp_calls": 0, "aice_cli_by_subcommand": {"read": 1}},
                    "quality_trace": {"syntax_firewall_blocks": 0},
                },
                "total_wall_ms": 1700.0,
                "error": None,
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    # Session B: troubled session with SyntaxFirewall (x2 duplicate signatures), hunk_mismatch,
    # hunk_ambiguous, >8.8 KB spill, AICE-caused repair turns, and high latencies.
    rid_bad = "rust__ledger__gemini_aice_cli"
    prog_bad = arena / "programs" / rid_bad
    meta_bad = arena / "meta" / rid_bad
    tel_bad = meta_bad / "telemetry"
    iso_bad = meta_bad / "agent_home"
    (prog_bad / "src").mkdir(parents=True, exist_ok=True)
    tel_bad.mkdir(parents=True, exist_ok=True)
    iso_bad.mkdir(parents=True, exist_ok=True)
    (prog_bad / "aice.config.json").write_text('{"enabled": true}\n', encoding="utf-8")
    (prog_bad / "src" / "ledger.rs").write_text(
        "\n".join(
            [
                "pub struct Posting {",
                "    pub account: String,",
                "    pub amount: i64,",
                "}",
                "pub fn post_entry(x: i64) -> i64 {",
                "    x + 1",
                "}",
                "pub fn helper() -> i64 {",
                "    42",
                "}",
            ]
        )
        + "\n",
        encoding="utf-8",
    )

    cid_bad = "bbbbbbbb-2222-4222-8222-000000000002"
    big_spill_output = "S" * 10500  # > 8.8 KB spill
    bad_stream = [
        json.dumps({"event": "init", "conversation_id": cid_bad}),
        json.dumps({
            "event": "step_update",
            "step_update": {
                "step_index": 1,
                "step_type": "tool",
                "state": "DONE",
                "tool_name": "run_command",
                "tool_info": {
                    "parameters": {"CommandLine": "aice read src/ledger.rs --full"},
                    "output": big_spill_output,
                },
            },
        }),
        json.dumps({
            "event": "step_update",
            "step_update": {
                "step_index": 2,
                "step_type": "tool",
                "state": "ERROR",
                "tool_name": "run_command",
                "tool_info": {
                    "parameters": {"CommandLine": "aice splice src/ledger.rs"},
                    "output": "SyntaxFirewall rejected edit on src/ledger.rs:L5: unclosed delimiter",
                },
            },
        }),
        json.dumps({"event": "result", "result": {"conversation_id": cid_bad}}),
    ]
    (meta_bad / "combined_stream.jsonl").write_text("\n".join(bad_stream) + "\n", encoding="utf-8")
    tr_bad = prepare_session_transcripts_dir(prog_bad, meta_bad, bad_stream, cid_bad)

    error_rows = [
        {
            "operation": "splice",
            "surface": "cli",
            "filePath": "src/ledger.rs",
            "errorMessage": "SyntaxFirewall rejected edit on src/ledger.rs:L5: unclosed delimiter",
        },
        {
            "operation": "splice",
            "surface": "cli",
            "filePath": "src/ledger.rs",
            "errorMessage": "SyntaxFirewall rejected edit on src/ledger.rs:L9: unclosed delimiter",
        },
        {
            "operation": "splice",
            "surface": "cli",
            "filePath": "src/ledger.rs",
            "errorMessage": "hunk #1/1 search block did not match target scope (first mismatch (disk L6))",
        },
        {
            "operation": "splice",
            "surface": "cli",
            "filePath": "src/ledger.rs",
            "errorMessage": "hunk #1/1 matched 3 locations (ambiguous match)",
        },
    ]
    (tel_bad / "errors.jsonl").write_text(
        "\n".join(json.dumps(r) for r in error_rows) + "\n",
        encoding="utf-8",
    )
    routing_rows = [
        {"routing": "direct", "operation": "read", "filePath": "src/ledger.rs"},
        {"routing": "fallback", "operation": "read", "reason": "plaintext_extension", "filePath": "notes.scss"},
    ]
    (tel_bad / "routing.jsonl").write_text(
        "\n".join(json.dumps(r) for r in routing_rows) + "\n",
        encoding="utf-8",
    )
    (tel_bad / "gains.jsonl").write_text(
        json.dumps({"op": "read", "n1": 100, "a1": 140, "n2": 100, "a2": 140}) + "\n",
        encoding="utf-8",
    )

    # 5 turns:
    # T1 (P1 init, aice_splice_failed=1) -> T2 (P1 repair => aice_caused)
    # T2 (0 AICE errs) -> T3 (P1 repair, 0 AICE errs => logic_or_build)
    # T4 (P2 init, syntax_firewall_blocks=1) -> T5 (P2 repair => aice_caused)
    bad_turns = [
        {
            "turn_index": 1,
            "phase": 1,
            "conversation_id": cid_bad,
            "wall_ms": 1200.0,
            "timed_out": False,
            "stream_path": str(meta_bad / "combined_stream.jsonl"),
            "parsed_stream": {"turns_and_tools": {"aice_splice_failed": 1, "aice_tool_failed": 1}, "quality_trace": {}},
            "tool_latencies": [
                {"tool": "aice_cli", "subcmd": "read", "duration_ms": 100.0, "failed": False, "out_bytes": 10500, "step_index": 1},
                {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 200.0, "failed": True, "out_bytes": 80, "step_index": 2},
            ],
            "oracle_verdict": {"passed": False, "phase": 1, "passed_checks": 10, "total_checks": 30, "failures": [{"check": "c1"}], "build_ok": False, "wall_ms": 50.0},
        },
        {
            "turn_index": 2,
            "phase": 1,
            "conversation_id": cid_bad,
            "wall_ms": 1100.0,
            "timed_out": False,
            "stream_path": str(meta_bad / "combined_stream.jsonl"),
            "parsed_stream": {"turns_and_tools": {"aice_splice_failed": 0, "aice_tool_failed": 0}, "quality_trace": {}},
            "tool_latencies": [
                {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 300.0, "failed": False, "out_bytes": 50, "step_index": 3},
            ],
            "oracle_verdict": {"passed": False, "phase": 1, "passed_checks": 25, "total_checks": 30, "failures": [{"check": "c2"}], "build_ok": True, "wall_ms": 50.0},
        },
        {
            "turn_index": 3,
            "phase": 1,
            "conversation_id": cid_bad,
            "wall_ms": 1000.0,
            "timed_out": False,
            "stream_path": str(meta_bad / "combined_stream.jsonl"),
            "parsed_stream": {"turns_and_tools": {"aice_splice_failed": 0, "aice_tool_failed": 0}, "quality_trace": {}},
            "tool_latencies": [
                {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 400.0, "failed": False, "out_bytes": 50, "step_index": 4},
            ],
            "oracle_verdict": {"passed": True, "phase": 1, "passed_checks": 30, "total_checks": 30, "failures": [], "build_ok": True, "wall_ms": 50.0},
        },
        {
            "turn_index": 4,
            "phase": 2,
            "conversation_id": cid_bad,
            "wall_ms": 1300.0,
            "timed_out": False,
            "stream_path": str(meta_bad / "combined_stream.jsonl"),
            "parsed_stream": {"turns_and_tools": {"aice_tool_failed": 0}, "quality_trace": {"syntax_firewall_blocks": 1}},
            "tool_latencies": [
                {"tool": "aice_cli", "subcmd": "splice", "duration_ms": 500.0, "failed": True, "out_bytes": 60, "step_index": 5},
            ],
            "oracle_verdict": {"passed": False, "phase": 2, "passed_checks": 30, "total_checks": 50, "failures": [{"check": "c3"}], "build_ok": True, "wall_ms": 60.0},
        },
        {
            "turn_index": 5,
            "phase": 2,
            "conversation_id": cid_bad,
            "wall_ms": 1400.0,
            "timed_out": False,
            "stream_path": str(meta_bad / "combined_stream.jsonl"),
            "parsed_stream": {"turns_and_tools": {"aice_tool_failed": 0}, "quality_trace": {"syntax_firewall_blocks": 0}},
            "tool_latencies": [],
            "oracle_verdict": {"passed": False, "phase": 2, "passed_checks": 40, "total_checks": 50, "failures": [{"check": "c4"}], "build_ok": True, "wall_ms": 60.0},
        },
    ]

    (meta_bad / "session_result.json").write_text(
        json.dumps(
            {
                "run_id": rid_bad,
                "target_id": "rust",
                "spec_id": "ledger",
                "arm": "gemini_aice_cli",
                "model": PINNED_MODEL,
                "backend": "conversation_resume",
                "conversation_id": cid_bad,
                "program_dir": str(prog_bad),
                "meta_dir": str(meta_bad),
                "telemetry_dir": str(tel_bad),
                "transcripts_dir": str(tr_bad),
                "isolated_home": str(iso_bad),
                "phase1_passed": True,
                "phase2_passed": False,
                "turns": bad_turns,
                "combined_parsed_stream": {
                    "conversation_id": cid_bad,
                    "provider_usage": {"uncached_input_tokens": 5000, "cache_read_tokens": 2000, "output_tokens": 800},
                    "turns_and_tools": {"aice_tool_failed": 2, "isolation_violations": 0, "hook_blocked_calls": 0},
                    "surface_usage": {"native_file_calls": 0, "shell_file_bypasses": 0, "aice_mcp_calls": 0, "aice_cli_by_subcommand": {"read": 1, "splice": 1}},
                    "quality_trace": {"syntax_firewall_blocks": 2},
                },
                "total_wall_ms": 6000.0,
                "error": None,
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    return arena


class TestLatencyRepairAndBugMining:
    def test_compute_latency_stats_exact_r7_percentiles(self) -> None:
        empty = compute_latency_stats([])
        assert empty == {"count": 0, "p50_ms": 0.0, "p95_ms": 0.0, "max_ms": 0.0, "mean_ms": 0.0}

        # Sorted: [100, 200, 300, 400, 500] -> R-7:
        # p50: pos = 0.50 * 4 = 2.0 -> 300.0
        # p95: pos = 0.95 * 4 = 3.8 -> 400 + 0.8 * 100 = 480.0
        stats = compute_latency_stats([500.0, 100.0, float("nan"), 300.0, float("inf"), 200.0, 400.0])
        assert stats == {
            "count": 5,
            "p50_ms": 300.0,
            "p95_ms": 480.0,
            "max_ms": 500.0,
            "mean_ms": 300.0,
        }

    def test_error_classification_and_repair_attribution_and_dedup_reports(self, tmp_path: Path) -> None:
        aice_bin = resolve_aice_bin()
        host_tel = Path.home() / ".aice" / "telemetry"
        host_before = snapshot_telemetry_offsets(host_tel)

        assert classify_error_record({"errorMessage": "SyntaxFirewall rejected edit"}) == "syntax_firewall"
        assert classify_error_record({"errorMessage": "hunk #1/1 search block did not match"}) == "hunk_mismatch"
        assert classify_error_record({"errorMessage": "hunk matched 3 locations"}) == "hunk_ambiguous"

        arena = _populate_fixture_arena(tmp_path / "fixture_arena", aice_bin)
        summary = analyze_arena(arena, aice_bin)
        assert find_host_telemetry_leaks(host_tel, host_before, [arena]) == []

        by_rid = {s["run_id"]: s for s in summary["sessions"]}
        bad = by_rid["rust__ledger__gemini_aice_cli"]

        # Exact R-7 latencies on [100, 200, 300, 400, 500]
        assert bad["latency"]["all_aice_tools"] == {
            "count": 5,
            "p50_ms": 300.0,
            "p95_ms": 480.0,
            "max_ms": 500.0,
            "mean_ms": 300.0,
        }

        # Exact repair-turn attribution
        rep = bad["repair_attribution"]
        assert rep["total_repair_turns"] == 3
        assert rep["aice_caused_repair_turns"] == 2
        assert rep["logic_or_build_repair_turns"] == 1

        # Also verify standalone attribute_repair_turns matches
        raw_bad = json.loads((arena / "meta" / "rust__ledger__gemini_aice_cli" / "session_result.json").read_text())
        assert attribute_repair_turns(raw_bad["turns"])["aice_caused_repair_turns"] == 2

        # Worst individual targets explicitly expose rust__ledger__gemini_aice_cli (never hidden by averages)
        worst = summary["worst_individual_targets"]
        assert worst["highest_aice_errors"]["run_id"] == "rust__ledger__gemini_aice_cli"
        assert worst["highest_spills"]["run_id"] == "rust__ledger__gemini_aice_cli"
        assert worst["highest_latency_p95_ms"]["run_id"] == "rust__ledger__gemini_aice_cli"
        assert worst["highest_aice_caused_repair_turns"]["run_id"] == "rust__ledger__gemini_aice_cli"
        assert summary["ranked_run_ids"][0] == "rust__ledger__gemini_aice_cli"

        # Verify deduplicated bug candidates collapse duplicate SyntaxFirewall records without cross-source double count
        deduped = summary["deduplicated_bug_candidates"]
        cats = {c["category"]: c for c in deduped}
        assert "syntax_firewall" in cats
        # Fixture has L5 + L9 in errors.jsonl and L5 mirrored in combined_stream.jsonl -> exact count=2, NOT 3
        assert cats["syntax_firewall"]["count"] == 2
        assert cats["syntax_firewall"]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]
        assert "hunk_mismatch" in cats
        assert cats["hunk_mismatch"]["count"] == 1
        assert cats["hunk_mismatch"]["sources"] == ["errors.jsonl"]
        assert "hunk_ambiguous" in cats
        assert "output_spill" in cats
        assert "pub fn post_entry" in cats["syntax_firewall"]["file_snippet"]

        # Verify rendered markdown reports
        heatmap_md = Path(summary["report_paths"]["bottleneck_heatmap_md"]).read_text(encoding="utf-8")
        candidates_md = Path(summary["report_paths"]["aice_bug_candidates_md"]).read_text(encoding="utf-8")
        assert "## Worst Individual Targets" in heatmap_md
        assert "## Disproof & Limitations" in heatmap_md
        assert heatmap_md.index("rust__ledger__gemini_aice_cli") < heatmap_md.index("go__ledger__gemini_aice_cli")
        assert "syntax_firewall" in candidates_md
        assert "hunk_mismatch" in candidates_md
        assert "hunk_ambiguous" in candidates_md
        assert "output_spill" in candidates_md

    def test_bug_candidate_cross_source_dedup_same_run_vs_cross_run(self, tmp_path: Path) -> None:
        # 1. Single failure in BOTH errors.jsonl and combined_stream.jsonl within one run -> count=1, merged sources
        err1 = tmp_path / "errors_1.jsonl"
        err1.write_text(
            json.dumps({
                "operation": "splice",
                "surface": "cli",
                "filePath": "src/app.rs",
                "errorMessage": "SyntaxFirewall rejected edit on src/app.rs:L12: unclosed brace",
            })
            + "\n",
            encoding="utf-8",
        )
        triage1 = {
            "aice_failures": [
                {
                    "tool": "aice_cli_splice",
                    "file_path": "src/app.rs",
                    "command": "aice splice src/app.rs",
                    "error": "SyntaxFirewall rejected edit on src/app.rs:L12: unclosed brace",
                }
            ],
            "spills": [],
        }
        cands1 = extract_bug_candidates("run_1", "rust", "ledger", "gemini_aice_cli", err1, triage1)
        assert len(cands1) == 1
        assert cands1[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]
        dedup1 = _deduplicate_bug_candidates(cands1)
        assert len(dedup1) == 1
        assert dedup1[0]["count"] == 1
        assert dedup1[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]

        # 2. 1 errors.jsonl + 2 stream failures in same run -> count=2 (never under-counts extra stream failures)
        triage_two = {
            "aice_failures": [
                {
                    "tool": "aice_cli_splice",
                    "file_path": "src/app.rs",
                    "error": "SyntaxFirewall rejected edit on src/app.rs:L12: unclosed brace",
                },
                {
                    "tool": "aice_cli_splice",
                    "file_path": "src/app.rs",
                    "error": "SyntaxFirewall rejected edit on src/app.rs:L20: unclosed brace",
                },
            ],
            "spills": [],
        }
        cands2 = extract_bug_candidates("run_1", "rust", "ledger", "gemini_aice_cli", err1, triage_two)
        assert len(cands2) == 2
        dedup2 = _deduplicate_bug_candidates(cands2)
        assert dedup2[0]["count"] == 2
        assert dedup2[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]

        # 3. Same signature across TWO distinct run_ids (one errors.jsonl, one combined_stream.jsonl) -> count=2
        err_empty = tmp_path / "errors_empty.jsonl"
        err_empty.write_text("", encoding="utf-8")
        c_run_a = extract_bug_candidates("run_a", "rust", "ledger", "gemini_aice_cli", err1, {"aice_failures": [], "spills": []})
        c_run_b = extract_bug_candidates("run_b", "rust", "ledger", "gemini_aice_cli", err_empty, triage1)
        dedup_cross = _deduplicate_bug_candidates(c_run_a + c_run_b)
        assert len(dedup_cross) == 1
        assert dedup_cross[0]["count"] == 2
        assert dedup_cross[0]["affected_runs"] == ["run_a", "run_b"]
        assert dedup_cross[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]

        # 4. Direct call to _deduplicate_bug_candidates with raw unmerged same-run entries -> count=1
        raw_pair = [
            {
                "run_id": "run_raw",
                "target_id": "rust",
                "source": "errors.jsonl",
                "category": "hunk_mismatch",
                "file_ext": ".rs",
                "normalized_signature": "hunk mismatch on src/app.rs",
                "command_or_selector": "aice splice src/app.rs",
                "error": "hunk mismatch",
                "file_path": "src/app.rs",
            },
            {
                "run_id": "run_raw",
                "target_id": "rust",
                "source": "combined_stream.jsonl",
                "category": "hunk_mismatch",
                "file_ext": ".rs",
                "normalized_signature": "hunk mismatch on src/app.rs",
                "command_or_selector": "aice splice src/app.rs",
                "error": "hunk mismatch",
                "file_path": "src/app.rs",
            },
        ]
        dedup_raw = _deduplicate_bug_candidates(raw_pair)
        assert len(dedup_raw) == 1
        assert dedup_raw[0]["count"] == 1
        assert dedup_raw[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]

        # 5. Real triage.py shape (no file_path in aice_failures -> file_ext="unknown") merges with errors.jsonl filePath
        err_hunk = tmp_path / "errors_hunk.jsonl"
        err_hunk.write_text(
            json.dumps({
                "operation": "splice",
                "surface": "cli",
                "filePath": "src/ledger.rs",
                "errorMessage": "hunk #1/1 search block did not match target scope (first mismatch (disk L6))",
            })
            + "\n",
            encoding="utf-8",
        )
        triage_no_fp = {
            "aice_failures": [
                {
                    "tool": "aice_cli_splice",
                    "error": "hunk #1/1 search block did not match target scope (first mismatch (disk L6))",
                }
            ],
            "spills": [],
        }
        cands_hunk = extract_bug_candidates("run_hunk", "rust", "ledger", "gemini_aice_cli", err_hunk, triage_no_fp)
        assert len(cands_hunk) == 1
        assert cands_hunk[0]["file_ext"] == ".rs"
        assert cands_hunk[0]["sources"] == ["errors.jsonl", "combined_stream.jsonl"]


# ===========================================================================
# 8. Subprocess CLI Integration (`run_arena.py`)
# ===========================================================================


class TestRunArenaCliIntegration:
    def test_dry_run_wave_all_exits_0_reports_all_19_targets_and_creates_no_disk_state(self, tmp_path: Path) -> None:
        nonexistent_root = tmp_path / "should_not_be_created"
        proc = subprocess.run(
            [
                sys.executable,
                str(RUN_ARENA_SCRIPT),
                "--dry-run",
                "--wave",
                "all",
                "--arena-root",
                str(nonexistent_root),
            ],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert proc.returncode == 0, proc.stderr
        assert not nonexistent_root.exists()
        for tid in TARGETS:
            assert tid in proc.stdout, f"Target {tid!r} missing from --dry-run --wave all output"
        assert "/19 targets available" in proc.stdout
        assert "zero disk mutations" in proc.stdout

        # Also verify `-m benchmarks.stress_arena.run_arena` execution works identically
        mod_proc = subprocess.run(
            [
                sys.executable,
                "-m",
                "benchmarks.stress_arena.run_arena",
                "--dry-run",
                "--targets",
                "cpp,rust",
                "--specs",
                "ledger",
                "--arena-root",
                str(nonexistent_root),
            ],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert mod_proc.returncode == 0, mod_proc.stderr
        assert not nonexistent_root.exists()
        assert "cpp__ledger__gemini_aice_cli" in mod_proc.stdout
        assert "rust__ledger__gemini_aice_cli" in mod_proc.stdout

    def test_analyze_only_emits_all_three_reports(self, tmp_path: Path) -> None:
        aice_bin = resolve_aice_bin()
        arena = _populate_fixture_arena(tmp_path / "cli_analyze_arena", aice_bin)

        proc = subprocess.run(
            [
                sys.executable,
                str(RUN_ARENA_SCRIPT),
                "--analyze-only",
                "--arena-root",
                str(arena),
                "--bin",
                str(aice_bin),
            ],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
        assert proc.returncode == 0, proc.stderr
        summary_json = arena / "reports" / "summary.json"
        heatmap_md = arena / "reports" / "bottleneck_heatmap.md"
        candidates_md = arena / "reports" / "aice_bug_candidates.md"
        assert summary_json.is_file()
        assert heatmap_md.is_file()
        assert candidates_md.is_file()
        assert str(summary_json) in proc.stdout
        assert str(heatmap_md) in proc.stdout
        assert str(candidates_md) in proc.stdout

        loaded = json.loads(summary_json.read_text(encoding="utf-8"))
        assert loaded["matrix_summary"]["total_sessions"] == 2

    def test_clean_cli_guards_and_sentinel_deletion(self, tmp_path: Path) -> None:
        # 1. --clean without --yes on sentinel dir MUST exit non-zero and leave intact
        sentinel_arena = ensure_arena_root(tmp_path / "cli_clean_sentinel")
        (sentinel_arena / "programs" / "keep.txt").write_text("ok", encoding="utf-8")

        no_yes = subprocess.run(
            [sys.executable, str(RUN_ARENA_SCRIPT), "--clean", "--arena-root", str(sentinel_arena)],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert no_yes.returncode != 0
        assert (sentinel_arena / "programs" / "keep.txt").is_file()

        # 2. --clean --yes on non-sentinel dir MUST exit non-zero and leave intact
        plain_dir = tmp_path / "cli_clean_non_sentinel"
        plain_dir.mkdir()
        (plain_dir / "keep.txt").write_text("safe", encoding="utf-8")
        no_sentinel = subprocess.run(
            [sys.executable, str(RUN_ARENA_SCRIPT), "--clean", "--yes", "--arena-root", str(plain_dir)],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert no_sentinel.returncode != 0
        assert (plain_dir / "keep.txt").is_file()

        # 3. --clean --yes on sentinel dir MUST exit 0 and delete completely
        ok_clean = subprocess.run(
            [sys.executable, str(RUN_ARENA_SCRIPT), "--clean", "--yes", "--arena-root", str(sentinel_arena)],
            cwd=_REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert ok_clean.returncode == 0, ok_clean.stderr
        assert not sentinel_arena.exists()

    def test_resume_preload_and_exit_code_gate(self, tmp_path: Path) -> None:
        aice_bin = resolve_aice_bin()
        arena = _populate_fixture_arena(tmp_path / "resume_gate_arena", aice_bin)

        seen_cids, completed_rids = run_arena._load_existing_arena_state(arena / "meta")
        assert "aaaaaaaa-1111-4111-8111-000000000001" in seen_cids
        assert "bbbbbbbb-2222-4222-8222-000000000002" in seen_cids
        # Only go__ledger passed BOTH Phase 1 and Phase 2; rust__ledger failed Phase 2
        assert completed_rids == {"go__ledger__gemini_aice_cli"}

        summary = analyze_arena(arena, aice_bin)
        # Failing session forces exit code 1 (never masked by passing sibling)
        assert (
            run_arena._evaluate_run_exit_code(
                summary,
                ["go__ledger__gemini_aice_cli", "rust__ledger__gemini_aice_cli"],
                worker_errors={},
            )
            == 1
        )
        # Empty planned run list also fails closed (exit 1)
        assert run_arena._evaluate_run_exit_code(summary, [], worker_errors={}) == 1
        # Worker exception fails closed (exit 1)
        assert (
            run_arena._evaluate_run_exit_code(
                summary,
                ["go__ledger__gemini_aice_cli"],
                worker_errors={"go__ledger__gemini_aice_cli": "SessionInvariantError: dup"},
            )
            == 1
        )
        # Passing session with parity_ok + unique conversation_id exits 0; duplicate conversation_id exits 1
        passing_summary = {
            "conversation_id_audit": {"integrity_ok": True},
            "sessions": [
                {
                    "run_id": "go__ledger__gemini_aice_cli",
                    "phase1_passed": True,
                    "phase2_passed": True,
                    "parity": {"parity_ok": True, "mismatches": []},
                    "conversation_id_check": {"unique_within_session": True, "global_unique": True},
                    "session_error": None,
                }
            ],
        }
        assert run_arena._evaluate_run_exit_code(passing_summary, ["go__ledger__gemini_aice_cli"], {}) == 0
        dup_summary = {
            **passing_summary,
            "conversation_id_audit": {"integrity_ok": False},
        }
        assert run_arena._evaluate_run_exit_code(dup_summary, ["go__ledger__gemini_aice_cli"], {}) == 1

    def test_resume_requires_zero_error_and_merges_skipped_targets(self, tmp_path: Path) -> None:
        meta_root = tmp_path / "arena_resume_meta"
        # 1. Both phases passed + error=None -> eligible for --resume skip
        ok_dir = meta_root / "python__ledger__gemini_aice_cli"
        ok_dir.mkdir(parents=True, exist_ok=True)
        (ok_dir / "session_result.json").write_text(
            json.dumps({
                "run_id": "python__ledger__gemini_aice_cli",
                "conversation_id": "11111111-1111-4111-8111-111111111111",
                "phase1_passed": True,
                "phase2_passed": True,
                "error": None,
            }),
            encoding="utf-8",
        )
        # 2. Both phases passed BUT error is non-empty -> MUST NOT be skipped on --resume!
        err_dir = meta_root / "rust__ledger__gemini_aice_cli"
        err_dir.mkdir(parents=True, exist_ok=True)
        (err_dir / "session_result.json").write_text(
            json.dumps({
                "run_id": "rust__ledger__gemini_aice_cli",
                "conversation_id": "22222222-2222-4222-8222-222222222222",
                "phase1_passed": True,
                "phase2_passed": True,
                "error": "CalledProcessError: git commit failed",
            }),
            encoding="utf-8",
        )
        # 3. Only Phase 1 passed -> MUST NOT be skipped
        p1_only_dir = meta_root / "go__ledger__gemini_aice_cli"
        p1_only_dir.mkdir(parents=True, exist_ok=True)
        (p1_only_dir / "session_result.json").write_text(
            json.dumps({
                "run_id": "go__ledger__gemini_aice_cli",
                "conversation_id": "33333333-3333-4333-8333-333333333333",
                "phase1_passed": True,
                "phase2_passed": False,
                "error": None,
            }),
            encoding="utf-8",
        )

        seen_cids, completed_rids = run_arena._load_existing_arena_state(meta_root)
        assert seen_cids == {
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
            "33333333-3333-4333-8333-333333333333",
        }
        assert completed_rids == {"python__ledger__gemini_aice_cli"}

        # 4. Subset --resume merges existing skipped_targets.json rather than wiping prior skipped metadata
        skipped_path = meta_root / "skipped_targets.json"
        prior_skipped = [
            {
                "target_id": "swift",
                "wave": 2,
                "available": False,
                "skip_reason": "missing swiftc",
                "missing_tools": ["swiftc"],
                "resolved_tools": {},
            },
            {
                "target_id": "zig",
                "wave": 2,
                "available": False,
                "skip_reason": "missing zig",
                "missing_tools": ["zig"],
                "resolved_tools": {},
            },
        ]
        skipped_path.write_text(json.dumps(prior_skipped, indent=2) + "\n", encoding="utf-8")

        # Subset resume targeting ONLY available `python` -> must preserve prior `swift` and `zig`!
        subset_preflight = [
            PreflightTargetStatus(
                target_id="python",
                wave=1,
                available=True,
                resolved_tools={"python3": "/usr/bin/python3"},
                missing_tools=[],
                skip_reason=None,
            ),
        ]
        merged = run_arena._merge_skipped_targets(skipped_path, subset_preflight, merge_existing=True)
        assert {item["target_id"] for item in merged} == {"swift", "zig"}

        # Subset resume where `zig` became available and `kotlin` is unavailable -> removes `zig`, adds `kotlin`, keeps `swift`
        updated_preflight = [
            PreflightTargetStatus(
                target_id="zig",
                wave=2,
                available=True,
                resolved_tools={"zig": "/usr/bin/zig"},
                missing_tools=[],
                skip_reason=None,
            ),
            PreflightTargetStatus(
                target_id="kotlin",
                wave=2,
                available=False,
                resolved_tools={},
                missing_tools=["kotlinc"],
                skip_reason="missing kotlinc",
            ),
        ]
        merged2 = run_arena._merge_skipped_targets(skipped_path, updated_preflight, merge_existing=True)
        assert {item["target_id"] for item in merged2} == {"swift", "kotlin"}


class TestStep23ShellBypassAndParity:
    """Step 23_03: adversarial regression tests for Stress Arena bypass & parity hygiene."""

    def test_aice_verify_multiline_bash_is_not_bypass_while_real_writes_are(self) -> None:
        from benchmarks.runner import arms  # noqa: PLC0415

        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)
        fn = obs_ns["_is_executed_shell_bypass"]

        # Exact python_web_sql__issue_portal pattern: multiline `aice verify 'bash -c "..."'`
        verify_cmd = (
            'aice verify \'bash -c "\n'
            "set -euo pipefail\n"
            'python3 - <<"PY"\n'
            "from pathlib import Path\n"
            'data = (Path.cwd() / "arena_manifest.json").read_text()\n'
            "assert data\n"
            'PY\n"\''
        )
        assert fn(verify_cmd) is False
        assert fn("bash -c 'echo x > src/a.py'") is True
        assert fn("sed -i 's/foo/bar/' src/a.py") is True
        assert fn("echo x | tee src/a.py") is True

    def test_quoted_heredoc_aice_splice_not_bypass_and_chained_write_still_bypass(self) -> None:
        from benchmarks.runner import arms  # noqa: PLC0415

        guard_ns: dict = {}
        exec(compile(arms.ARM_GUARD_SCRIPT, "guard.py", "exec"), guard_ns)
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)

        for fn in (guard_ns["_is_shell_file_bypass"], obs_ns["_is_executed_shell_bypass"]):
            assert fn("aice splice << 'EOF'\n=== src/a.hpp:overwrite ===\n#include <vector>\nif (a > b) find(x);\nEOF") is False
            assert fn('aice splice << "EOF"\n=== src/a.py:overwrite ===\n# cat a > b\nEOF') is False
            assert fn("aice splice <<- 'EOF'\n\t=== src/a.py:overwrite ===\n\t# x >> y\n\tEOF") is False
            assert fn("aice splice <<\\EOF\n=== src/a.py:overwrite ===\n# tee out.txt\nEOF") is False
            assert fn("aice splice << 'EOF'\n=== src/a.py:overwrite ===\nx = 1\nEOF\nsed -i 's/1/2/' src/a.py") is True
            assert fn("echo \"<< 'FAKE'\" && cat src/a.py") is True

    def test_failed_splice_err_exit0_direct_ops_parity(self, tmp_path: Path) -> None:
        from benchmarks.runner import gemini_driver  # noqa: PLC0415

        audit_log = tmp_path / "arm_audit.jsonl"
        audit_log.write_text("", encoding="utf-8")
        stream = [
            json.dumps({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "DONE",
                    "tool_name": "run_command",
                    "tool_info": {
                        "name": "run_command",
                        "parameters": {
                            "CommandLine": (
                                "aice splice << 'EOF'\n"
                                "=== /tmp/polyglot_broken_test/migrations/V1__init.sql:overwrite ===\n"
                                "CREATE TABLE accounts (id INT);\n…"
                            ),
                        },
                        "output": (
                            "Command exited with code 0.\n\nCommand output:\n"
                            "ERR /tmp/polyglot_broken_test/migrations/V1__init.sql:1:1 - Path outside allowed project roots: /tmp/polyglot_broken_test/migrations/V1__init.sql\r\n"
                            '{"ok": false, "valid": false}\r\n'
                            "exit=1\r\n"
                        ),
                    },
                },
            }),
            json.dumps({
                "event": "result",
                "result": {
                    "status": "SUCCESS",
                    "conversation_id": "77777777-1111-4222-8333-888888888888",
                    "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10},
                },
            }),
        ]
        parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0)
        assert parsed["routingStats"]["directOps"] == 0
        assert parsed["turns_and_tools"]["aice_splice_failed"] == 1
        assert parsed["turns_and_tools"]["aice_tool_failed"] == 1

    def test_posix_quote_escape_in_aice_verify_and_failed_splice_plus_search(self, tmp_path: Path) -> None:
        from benchmarks.runner import arms, gemini_driver  # noqa: PLC0415

        guard_ns: dict = {}
        exec(compile(arms.ARM_GUARD_SCRIPT, "guard.py", "exec"), guard_ns)
        obs_ns: dict = {}
        exec(compile(arms.AICE_OBSERVER_SCRIPT, "observer.py", "exec"), obs_ns)

        verify_posix = (
            "aice verify 'bash -c '\\''\n"
            "set -e\n"
            'python3 -c "from pathlib import Path; print(Path(\\"a.txt\\").read_text())"\n'
            "'\\'''"
        )
        for fn in (guard_ns["_is_shell_file_bypass"], obs_ns["_is_executed_shell_bypass"]):
            assert fn(verify_posix) is False
            assert fn(verify_posix + "\nsed -i 's/a/b/' src/a.py") is True
            assert fn("bash -c 'echo x > src/a.py'") is True

        audit_log = tmp_path / "arm_audit.jsonl"
        audit_log.write_text("", encoding="utf-8")
        stream = [
            json.dumps({
                "event": "step_update",
                "step_update": {
                    "step_type": "tool",
                    "state": "DONE",
                    "tool_name": "run_command",
                    "tool_info": {
                        "name": "run_command",
                        "parameters": {
                            "CommandLine": "aice splice << 'EOF'\n=== tmp_batch.jsonl :delete ===\nEOF\naice search \"\\bPosting\\b\"",
                        },
                        "output": (
                            "Command exited with code 0.\n\nCommand output:\n"
                            "❌ Error splicing <batch-splice>:\r\n"
                            "ERR tmp_batch.jsonl:1:1 - Cannot delete without a target symbol or line range on 'tmp_batch.jsonl'.\r\n"
                            "// #1 src/model.hpp [L12-L12]\r\n"
                        ),
                    },
                },
            }),
            json.dumps({
                "event": "result",
                "result": {
                    "status": "SUCCESS",
                    "conversation_id": "aaaa1111-1111-4222-8333-bbbb22222222",
                    "usage": {"input_tokens": 50, "cache_read_tokens": 0, "output_tokens": 10},
                },
            }),
        ]
        parsed = gemini_driver.parse_stream_and_audit(stream, "gemini_aice_cli", audit_log, 0, 0)
        assert parsed["routingStats"]["directOps"] == 1
        assert parsed["turns_and_tools"]["aice_splice_failed"] == 1


class TestBuildAdaptersNonUtf8Output:
    """Step 24_03 regression tests: non-UTF-8 subprocess output must never crash oracles."""

    def test_run_cli_cmd_handles_non_utf8_stdout_and_stderr_without_crashing(self, tmp_path: Path) -> None:
        from benchmarks.stress_arena.oracles import build_adapters, ledger_oracle

        script = (
            "import sys\n"
            "sys.stdout.buffer.write(b'{\"ok\":true,\"note\":\"\\xff\\xfe\\x80\"}\\n')\n"
            "sys.stdout.buffer.flush()\n"
            "sys.stderr.buffer.write(b'warn:\\xc3\\x28\\n')\n"
            "sys.stderr.buffer.flush()\n"
        )
        proc = build_adapters.run_cli_cmd(
            tmp_path,
            [sys.executable, "-c", script],
            [],
        )
        assert proc.returncode == 0
        assert "\ufffd" in proc.stdout
        assert "\ufffd" in proc.stderr

        # Negative disproof: oracle still rejects non-JSON corrupt binary stdout
        raw_bin = (
            "import sys\n"
            "sys.stdout.buffer.write(b'\\xff\\xfegarbage\\n')\n"
            "sys.stdout.buffer.flush()\n"
        )
        bad_proc = build_adapters.run_cli_cmd(
            tmp_path,
            [sys.executable, "-c", raw_bin],
            [],
        )
        parsed, err = ledger_oracle._parse_json_obj(bad_proc)
        assert parsed is None
        assert "invalid JSON" in err

    def test_run_build_handles_non_utf8_stderr_without_crashing(self, tmp_path: Path) -> None:
        from benchmarks.stress_arena.oracles import build_adapters

        script = (
            "import sys\n"
            "sys.stdout.buffer.write(b'cc step \\x80\\n')\n"
            "sys.stderr.buffer.write(b'fatal: bad byte \\xff\\xfe\\n')\n"
            "sys.exit(1)\n"
        )
        manifest = build_adapters.ArenaManifest(
            spec="ledger",
            target="c__ledger",
            kind="cli",
            build_cmd=(sys.executable, "-c", script),
            run_cmd=(sys.executable, "-c", "pass"),
        )
        ok, msg, wall_ms = build_adapters.build_program(tmp_path, manifest)
        assert ok is False
        assert wall_ms >= 0.0
        assert "\ufffd" in msg


class TestAnalyzerAiceMcpSpills:
    """Step 26_05: analyzer must explicitly count and loudly flag AICE MCP spills."""

    def test_analyzer_counts_and_flags_aice_mcp_output_txt_spill(self, tmp_path: Path) -> None:
        from benchmarks.stress_arena import analyzer

        def _make_session(run_id: str, arm: str, out_txt: str) -> dict:
            ws = tmp_path / run_id / "ws"
            tel = tmp_path / run_id / "tel"
            ws.mkdir(parents=True)
            tel.mkdir(parents=True)
            stream_p = tmp_path / run_id / "stream.jsonl"
            events = [
                {
                    "event": "step_update",
                    "step_update": {
                        "step_type": "tool",
                        "state": "DONE",
                        "tool_name": "aice_read",
                        "tool_info": {
                            "name": "aice_read",
                            "parameters": {"path": "docs/RFC.md:1-40"},
                            "output": out_txt,
                        },
                    },
                },
                {
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "conversation_id": f"cid-{run_id}",
                        "usage": {"input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 10},
                    },
                },
            ]
            stream_p.write_text("\n".join(json.dumps(e) for e in events) + "\n", encoding="utf-8")
            triage_raw = analyzer._analyze_stream(run_id, arm, stream_p)
            spills = list(triage_raw.get("spills") or [])
            mcp_spills = [s for s in spills if s.get("is_aice_mcp") or s.get("tool") in ("aice_read", "aice_splice", "aice_mcp")]
            return {
                "run_id": run_id,
                "target_id": "rust__clearing",
                "spec_id": "clearing",
                "arm": arm,
                "conversation_id": f"cid-{run_id}",
                "phase1_passed": True,
                "phase2_passed": True,
                "both_phases_passed": True,
                "parity": {"parity_ok": True, "mismatches": []},
                "aice_errors_total": 0,
                "errors_telemetry": {"non_benign_count": 0},
                "syntax_firewall_blocks": 0,
                "triage": {
                    "spill_count": len(spills),
                    "output_txt_spill_count": sum(1 for s in spills if s.get("has_output_txt")),
                    "aice_mcp_spills": len(mcp_spills),
                    "aice_mcp_output_txt_spills": sum(1 for s in mcp_spills if s.get("has_output_txt")),
                    "max_spill_bytes": max((int(s.get("out_bytes", 0)) for s in spills), default=0),
                    "duplicate_read_count": 0,
                    "post_read_outline_count": 0,
                    "uncached_spike_count": 0,
                    "stream_aice_failure_count": 0,
                    "spills": spills,
                },
                "gains": {"token_savings_pct": 10.0, "ir_expansion_count": 0, "ir_expansion_rate_pct": 0.0, "max_expansion_pct": 0.0, "saved_cl100k": 100, "native_cl100k": 1000, "aice_cl100k": 900},
                "routing": {"fallback_pct": 0.0, "fallback_ops": 0, "fallback_reasons": {}},
                "latency": {"all_aice_tools": {"p50_ms": 10.0, "p95_ms": 12.0, "max_ms": 12.0, "count": 1}, "slowest_aice_call": None},
                "repair_attribution": {"aice_caused_repair_turns": 0, "total_repair_turns": 0, "logic_or_build_repair_turns": 0},
                "isolation": {"isolation_violations": 0, "unlogged_bypasses": 0, "hook_blocked_calls": 0},
                "billable_quota_Q": 140.0,
                "provider_usage": {"uncached_input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 10},
            }

        clean_s = _make_session("clean", "gemini_aice_mcp", "pub fn ok() {}\n")
        spill_s = _make_session("spill", "gemini_aice_mcp", "Truncated output written to /tmp/steps/2/output.txt")
        assert clean_s["triage"]["aice_mcp_spills"] == 0
        assert spill_s["triage"]["aice_mcp_spills"] == 1
        assert spill_s["triage"]["aice_mcp_output_txt_spills"] == 1

        ranked = sorted([clean_s, spill_s], key=analyzer._session_severity_key)
        assert ranked[0]["run_id"] == "spill"

        worst = analyzer._compute_worst_individual_targets([clean_s, spill_s])
        assert worst["highest_aice_mcp_spills"]["run_id"] == "spill"
        assert worst["highest_aice_mcp_spills"]["value"] == 1.0

        summary = {
            "generated_at": "2026-12-20T00:00:00Z",
            "arena_root": str(tmp_path),
            "matrix_summary": {
                "total_sessions": 2,
                "phase1_passed_count": 2,
                "phase2_passed_count": 2,
                "both_phases_passed_count": 2,
                "parity_passed_count": 2,
                "parity_failed_count": 0,
                "total_parity_mismatches": 0,
                "total_aice_errors": 0,
                "total_telemetry_errors": 0,
                "total_stream_aice_failures": 0,
                "total_syntax_firewall_blocks": 0,
                "total_spills": 1,
                "total_output_txt_spills": 1,
                "total_aice_mcp_spills": 1,
                "total_aice_mcp_output_txt_spills": 1,
                "total_duplicate_reads": 0,
                "total_post_read_outlines": 0,
                "total_uncached_spikes": 0,
                "overall_token_savings_pct": 10.0,
                "total_native_cl100k": 2000,
                "total_aice_cl100k": 1800,
                "total_ir_expansions": 0,
                "total_aice_caused_repair_turns": 0,
                "total_repair_turns": 0,
                "total_logic_or_build_repair_turns": 0,
                "overall_aice_latency": {"p50_ms": 10.0, "p95_ms": 12.0, "max_ms": 12.0, "count": 2},
                "total_billable_quota_Q": 280.0,
                "median_billable_quota_Q": 140.0,
                "total_isolation_violations": 0,
                "total_unlogged_bypasses": 0,
            },
            "conversation_id_audit": {"integrity_ok": True, "duplicates": [], "missing": [], "drifted": []},
            "worst_individual_targets": worst,
            "error_taxonomy": {"by_category": {}, "by_extension": {}, "by_operation": {}, "by_surface": {}, "fallback_reasons": {}},
            "_ranked_sessions": ranked,
            "skipped_targets": [],
        }
        md = analyzer._render_bottleneck_heatmap_md(summary)
        assert "AICE MCP output spill detected!" in md
        assert "aice_mcp_spills=1" in md
        assert "aice_mcp_output_txt_spills=1" in md


