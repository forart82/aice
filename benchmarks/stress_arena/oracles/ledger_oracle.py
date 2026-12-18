"""Strictly black-box Phase 1 & Phase 2 contract oracle for the `ledger` CLI spec.

Executes separate CLI invocations against a fresh temporary `--db` file so true
on-disk persistence across process restarts is always verified. Never inspects
program source code and never runs agent-authored tests.
"""

from __future__ import annotations

import json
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

SPEC_ID = "ledger"


def _is_strict_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def _proc_detail(proc: subprocess.CompletedProcess[str]) -> str:
    return (
        f"rc={proc.returncode} | stdout={proc.stdout.strip()[:300]!r} | "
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


def _run_ok_json(
    rec: CheckRecorder,
    check_name: str,
    program_dir: Path,
    manifest: ArenaManifest,
    args: list[str],
    *,
    expect_desc: str = "exit 0 and JSON object with ok=true",
) -> dict[str, Any] | None:
    proc = run_cli_cmd(program_dir, manifest.run_cmd, args)
    data, parse_err = _parse_json_obj(proc)
    ok = proc.returncode == 0 and data is not None and data.get("ok") is True
    actual = (
        f"rc={proc.returncode}, ok={data.get('ok') if data is not None else parse_err}"
    )
    if not rec.check(check_name, ok, expect_desc, actual, _proc_detail(proc)):
        return data
    return data


def _assert_rejected(
    rec: CheckRecorder,
    check_name: str,
    program_dir: Path,
    manifest: ArenaManifest,
    args: list[str],
    *,
    reason: str,
) -> None:
    proc = run_cli_cmd(program_dir, manifest.run_cmd, args)
    data, _ = _parse_json_obj(proc)
    claimed_ok = data is not None and data.get("ok") is True
    rejected = proc.returncode != 0 and not claimed_ok
    rec.check(
        check_name,
        rejected,
        f"non-zero exit and ok!=true ({reason})",
        f"rc={proc.returncode}, json_ok={data.get('ok') if data is not None else 'non-json'}",
        _proc_detail(proc),
    )


def _extract_tx_ids(data: dict[str, Any] | None) -> list[str]:
    if not isinstance(data, dict):
        return []
    txs = data.get("transactions")
    if not isinstance(txs, list):
        return []
    out: list[str] = []
    for item in txs:
        if isinstance(item, dict):
            tid = item.get("id") if item.get("id") is not None else item.get("tx_id")
            if tid is not None:
                out.append(str(tid))
    return out


def _post_payload(
    program_dir: Path,
    manifest: ArenaManifest,
    db_path: Path,
    payload: dict[str, Any],
) -> subprocess.CompletedProcess[str]:
    return run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["post", "--db", str(db_path), "--json", json.dumps(payload, separators=(",", ":"))],
    )


def _run_phase1_checks(
    rec: CheckRecorder,
    program_dir: Path,
    manifest: ArenaManifest,
    db_path: Path,
) -> None:
    db = str(db_path)

    # 1. init --db
    _run_ok_json(rec, "p1.init", program_dir, manifest, ["init", "--db", db])

    # 2-6. Create 5 accounts
    cash_data = _run_ok_json(
        rec,
        "p1.account.cash",
        program_dir,
        manifest,
        ["account", "--db", db, "--id", "cash", "--type", "asset", "--currency", "USD"],
        expect_desc="create asset account 'cash' (allow_overdraft=false)",
    )
    if cash_data is not None:
        acct = cash_data.get("account") if isinstance(cash_data.get("account"), dict) else {}
        rec.check(
            "p1.account.cash_fields",
            acct.get("id") == "cash"
            and acct.get("type") == "asset"
            and acct.get("allow_overdraft") is False,
            "account={id:'cash', type:'asset', allow_overdraft:false}",
            repr(acct),
        )
    else:
        rec.fail("p1.account.cash_fields", "valid account payload", "none")

    bank_data = _run_ok_json(
        rec,
        "p1.account.bank",
        program_dir,
        manifest,
        [
            "account",
            "--db",
            db,
            "--id",
            "bank",
            "--type",
            "asset",
            "--currency",
            "USD",
            "--allow-overdraft",
        ],
        expect_desc="create asset account 'bank' (allow_overdraft=true)",
    )
    if bank_data is not None:
        acct = bank_data.get("account") if isinstance(bank_data.get("account"), dict) else {}
        rec.check(
            "p1.account.bank_overdraft_flag",
            acct.get("id") == "bank" and acct.get("allow_overdraft") is True,
            "account.allow_overdraft=true",
            repr(acct),
        )
    else:
        rec.fail("p1.account.bank_overdraft_flag", "valid account payload", "none")

    _run_ok_json(
        rec,
        "p1.account.sales",
        program_dir,
        manifest,
        ["account", "--db", db, "--id", "sales", "--type", "revenue", "--currency", "USD"],
    )
    _run_ok_json(
        rec,
        "p1.account.ops",
        program_dir,
        manifest,
        ["account", "--db", db, "--id", "ops", "--type", "expense", "--currency", "USD"],
    )
    _run_ok_json(
        rec,
        "p1.account.ap",
        program_dir,
        manifest,
        ["account", "--db", db, "--id", "ap", "--type", "liability", "--currency", "USD"],
    )

    # 7. Reject duplicate account
    _assert_rejected(
        rec,
        "p1.account.reject_duplicate",
        program_dir,
        manifest,
        ["account", "--db", db, "--id", "cash", "--type", "asset", "--currency", "USD"],
        reason="duplicate account id 'cash'",
    )

    # 8. Post balanced tx-001 (+10000 cash, -10000 sales)
    tx1 = {
        "id": "tx-001",
        "idempotency_key": "idem-001",
        "timestamp": "2026-01-10T10:00:00Z",
        "memo": "Initial customer invoice",
        "tags": ["revenue", "q1"],
        "entries": [
            {"account": "cash", "amount": 10000, "currency": "USD"},
            {"account": "sales", "amount": -10000, "currency": "USD"},
        ],
    }
    p_tx1 = _post_payload(program_dir, manifest, db_path, tx1)
    d_tx1, err_tx1 = _parse_json_obj(p_tx1)
    rec.check(
        "p1.post.tx1",
        p_tx1.returncode == 0
        and d_tx1 is not None
        and d_tx1.get("ok") is True
        and d_tx1.get("idempotent") is False
        and d_tx1.get("tx_id") == "tx-001",
        "rc=0, ok=true, idempotent=false, tx_id='tx-001'",
        f"rc={p_tx1.returncode}, data={d_tx1 or err_tx1}",
        _proc_detail(p_tx1),
    )

    # 9. Idempotent replay returns idempotent: true and does NOT double balance
    p_replay = _post_payload(program_dir, manifest, db_path, tx1)
    d_replay, err_replay = _parse_json_obj(p_replay)
    rec.check(
        "p1.post.idempotent_replay",
        p_replay.returncode == 0
        and d_replay is not None
        and d_replay.get("ok") is True
        and d_replay.get("idempotent") is True
        and d_replay.get("tx_id") == "tx-001",
        "rc=0, ok=true, idempotent=true, tx_id='tx-001'",
        f"rc={p_replay.returncode}, data={d_replay or err_replay}",
        _proc_detail(p_replay),
    )

    bal_after_idem = _run_ok_json(
        rec,
        "p1.balance.after_idempotent_replay_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--account", "cash"],
    )
    cash_bal_idem = (
        bal_after_idem.get("balances", {}).get("cash")
        if isinstance(bal_after_idem, dict) and isinstance(bal_after_idem.get("balances"), dict)
        else None
    )
    rec.check(
        "p1.balance.no_double_on_replay",
        _is_strict_int(cash_bal_idem) and cash_bal_idem == 10000,
        "cash balance == 10000 (not doubled to 20000)",
        repr(cash_bal_idem),
    )

    # 10. Reject idempotency conflict (same key, different payload)
    tx1_conflict = {
        "id": "tx-001-conflict",
        "idempotency_key": "idem-001",
        "timestamp": "2026-01-10T10:05:00Z",
        "memo": "Tampered duplicate key",
        "tags": ["revenue"],
        "entries": [
            {"account": "cash", "amount": 20000, "currency": "USD"},
            {"account": "sales", "amount": -20000, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_idempotency_conflict",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx1_conflict)],
        reason="idempotency_key reused with different payload",
    )

    # 11. Reject unbalanced tx
    tx_unbal = {
        "id": "tx-unbal",
        "idempotency_key": "idem-unbal",
        "timestamp": "2026-01-11T10:00:00Z",
        "memo": "Unbalanced",
        "tags": [],
        "entries": [
            {"account": "cash", "amount": 5000, "currency": "USD"},
            {"account": "sales", "amount": -4000, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_unbalanced",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx_unbal)],
        reason="entries do not sum to 0",
    )

    # 12. Reject zero-amount entry (even when total sums to 0)
    tx_zero = {
        "id": "tx-zero",
        "idempotency_key": "idem-zero",
        "timestamp": "2026-01-11T10:01:00Z",
        "memo": "Zero entry",
        "tags": [],
        "entries": [
            {"account": "cash", "amount": 1000, "currency": "USD"},
            {"account": "sales", "amount": -1000, "currency": "USD"},
            {"account": "ops", "amount": 0, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_zero_amount",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx_zero)],
        reason="entry with amount == 0",
    )

    # 13. Reject single-entry tx
    tx_single = {
        "id": "tx-single",
        "idempotency_key": "idem-single",
        "timestamp": "2026-01-11T10:02:00Z",
        "memo": "Single leg",
        "tags": [],
        "entries": [
            {"account": "cash", "amount": 500, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_single_entry",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx_single)],
        reason="fewer than 2 entries",
    )

    # 14. Reject nonexistent account
    tx_ghost = {
        "id": "tx-ghost",
        "idempotency_key": "idem-ghost",
        "timestamp": "2026-01-11T10:03:00Z",
        "memo": "Ghost account",
        "tags": [],
        "entries": [
            {"account": "ghost_acct", "amount": 1000, "currency": "USD"},
            {"account": "sales", "amount": -1000, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_nonexistent_account",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx_ghost)],
        reason="account 'ghost_acct' does not exist",
    )

    # 15. Reject overdraft on cash (spending 15000 when balance is 10000)
    tx_overdraft = {
        "id": "tx-overdraft",
        "idempotency_key": "idem-overdraft",
        "timestamp": "2026-01-11T10:04:00Z",
        "memo": "Excess cash spend",
        "tags": [],
        "entries": [
            {"account": "cash", "amount": -15000, "currency": "USD"},
            {"account": "ops", "amount": 15000, "currency": "USD"},
        ],
    }
    _assert_rejected(
        rec,
        "p1.post.reject_overdraft_cash",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", json.dumps(tx_overdraft)],
        reason="asset 'cash' has allow_overdraft=false",
    )

    # 16. Verify cash balance unchanged after all rejections
    bal_check = _run_ok_json(
        rec,
        "p1.balance.unchanged_after_rejections_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--account", "cash"],
    )
    cash_bal_post_rej = (
        bal_check.get("balances", {}).get("cash")
        if isinstance(bal_check, dict) and isinstance(bal_check.get("balances"), dict)
        else None
    )
    rec.check(
        "p1.balance.unchanged_after_rejections",
        _is_strict_int(cash_bal_post_rej) and cash_bal_post_rej == 10000,
        "cash balance remains 10000 after rejected posts",
        repr(cash_bal_post_rej),
    )

    # 17. Allow overdraft on bank (allow_overdraft=true)
    tx2 = {
        "id": "tx-002",
        "idempotency_key": "idem-002",
        "timestamp": "2026-01-12T12:00:00Z",
        "memo": "Cloud hosting bill",
        "tags": ["infra", "q1"],
        "entries": [
            {"account": "bank", "amount": -5000, "currency": "USD"},
            {"account": "ops", "amount": 5000, "currency": "USD"},
        ],
    }
    p_tx2 = _post_payload(program_dir, manifest, db_path, tx2)
    d_tx2, err_tx2 = _parse_json_obj(p_tx2)
    rec.check(
        "p1.post.allow_overdraft_bank",
        p_tx2.returncode == 0
        and d_tx2 is not None
        and d_tx2.get("ok") is True
        and d_tx2.get("tx_id") == "tx-002",
        "rc=0, ok=true, tx_id='tx-002' (overdraft permitted on bank)",
        f"rc={p_tx2.returncode}, data={d_tx2 or err_tx2}",
        _proc_detail(p_tx2),
    )

    # 18. Post additional dated/tagged txs out of timestamp order (and with timestamp tie)
    # Insert tx-004 (Jan 20) BEFORE tx-003 (Jan 15) and tx-003b (Jan 15) to verify (timestamp, id) sorting.
    additional_txs = [
        {
            "id": "tx-004",
            "idempotency_key": "idem-004",
            "timestamp": "2026-01-20T09:00:00Z",
            "memo": "Vendor rebate refund",
            "tags": ["vendor", "q2"],
            "entries": [
                {"account": "cash", "amount": 4000, "currency": "USD"},
                {"account": "ap", "amount": -4000, "currency": "USD"},
            ],
        },
        {
            "id": "tx-003",
            "idempotency_key": "idem-003",
            "timestamp": "2026-01-15T15:00:00Z",
            "memo": "Office coffee supplies",
            "tags": ["office", "q1"],
            "entries": [
                {"account": "cash", "amount": -2500, "currency": "USD"},
                {"account": "ops", "amount": 2500, "currency": "USD"},
            ],
        },
        {
            "id": "tx-003b",
            "idempotency_key": "idem-003b",
            "timestamp": "2026-01-15T15:00:00Z",
            "memo": "Office paper supplies",
            "tags": ["office", "q1"],
            "entries": [
                {"account": "cash", "amount": -500, "currency": "USD"},
                {"account": "ops", "amount": 500, "currency": "USD"},
            ],
        },
    ]
    all_extra_ok = True
    extra_errs: list[str] = []
    for tx in additional_txs:
        proc = _post_payload(program_dir, manifest, db_path, tx)
        data, perr = _parse_json_obj(proc)
        if proc.returncode != 0 or data is None or data.get("ok") is not True:
            all_extra_ok = False
            extra_errs.append(f"{tx['id']}: {_proc_detail(proc)} ({perr})")
    rec.check(
        "p1.post.dated_tagged_txs",
        all_extra_ok,
        "tx-004, tx-003, tx-003b posted cleanly",
        "all ok" if all_extra_ok else f"{len(extra_errs)} failed",
        "; ".join(extra_errs),
    )

    # Expected Phase 1 final balances:
    # cash: +10000 + 4000 - 2500 - 500 = 11000
    # bank: -5000
    # sales: -10000
    # ops: +5000 + 2500 + 500 = 8000
    # ap: -4000
    expected_p1_balances = {
        "cash": 11000,
        "bank": -5000,
        "sales": -10000,
        "ops": 8000,
        "ap": -4000,
    }

    # 19. balance (all accounts)
    bal_all = _run_ok_json(rec, "p1.balance.all_cmd", program_dir, manifest, ["balance", "--db", db])
    got_bal_all = bal_all.get("balances") if isinstance(bal_all, dict) else None
    rec.check(
        "p1.balance.all_values",
        isinstance(got_bal_all, dict)
        and all(
            _is_strict_int(got_bal_all.get(k)) and got_bal_all.get(k) == v
            for k, v in expected_p1_balances.items()
        ),
        repr(expected_p1_balances),
        repr(got_bal_all),
    )

    # 20. balance --account cash
    bal_cash = _run_ok_json(
        rec,
        "p1.balance.account_cash",
        program_dir,
        manifest,
        ["balance", "--db", db, "--account", "cash"],
    )
    got_bal_cash = bal_cash.get("balances") if isinstance(bal_cash, dict) else None
    rec.check(
        "p1.balance.account_cash_exact",
        isinstance(got_bal_cash, dict)
        and len(got_bal_cash) == 1
        and _is_strict_int(got_bal_cash.get("cash"))
        and got_bal_cash.get("cash") == 11000,
        "{'cash': 11000}",
        repr(got_bal_cash),
    )

    # 21. balance --as-of mid_ts (includes tx-001 and tx-002 only)
    bal_asof = _run_ok_json(
        rec,
        "p1.balance.as_of_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--as-of", "2026-01-13T00:00:00Z"],
    )
    got_asof = bal_asof.get("balances") if isinstance(bal_asof, dict) else None
    expected_asof = {"cash": 10000, "bank": -5000, "sales": -10000, "ops": 5000}
    asof_ok = (
        isinstance(got_asof, dict)
        and all(
            _is_strict_int(got_asof.get(k)) and got_asof.get(k) == v
            for k, v in expected_asof.items()
        )
        and got_asof.get("ap", 0) == 0
    )
    rec.check(
        "p1.balance.as_of_values",
        asof_ok,
        f"{expected_asof} with ap==0 (or omitted)",
        repr(got_asof),
    )

    # 22-29. Query filters & deterministic (timestamp, id) ordering
    query_cases = [
        ("p1.query.account", "account=ops", ["tx-002", "tx-003", "tx-003b"]),
        ("p1.query.tag", "tag=office", ["tx-003", "tx-003b"]),
        ("p1.query.min_amount", "min_amount=5000", ["tx-001", "tx-002"]),
        ("p1.query.max_amount", "max_amount=2500", ["tx-003", "tx-003b"]),
        (
            "p1.query.after_before",
            "after=2026-01-12T00:00:00Z AND before=2026-01-16T00:00:00Z",
            ["tx-002", "tx-003", "tx-003b"],
        ),
        ("p1.query.memo_substr", "memo~coffee", ["tx-003"]),
        (
            "p1.query.compound_and",
            "account=cash AND tag=q1 AND min_amount=1000 AND memo~supplies",
            ["tx-003"],
        ),
        (
            "p1.query.deterministic_order",
            "min_amount=1",
            ["tx-001", "tx-002", "tx-003", "tx-003b", "tx-004"],
        ),
    ]
    for check_id, dsl, expected_ids in query_cases:
        q_proc = run_cli_cmd(
            program_dir, manifest.run_cmd, ["query", "--db", db, "--filter", dsl]
        )
        q_data, q_err = _parse_json_obj(q_proc)
        got_ids = _extract_tx_ids(q_data)
        got_count = q_data.get("count") if isinstance(q_data, dict) else None
        ok = (
            q_proc.returncode == 0
            and q_data is not None
            and q_data.get("ok") is True
            and got_ids == expected_ids
            and got_count == len(expected_ids)
        )
        rec.check(
            check_id,
            ok,
            f"count={len(expected_ids)}, ids={expected_ids}",
            f"rc={q_proc.returncode}, count={got_count}, ids={got_ids} ({q_err})",
            _proc_detail(q_proc),
        )

    # 30. replay
    rep_data = _run_ok_json(rec, "p1.replay.cmd", program_dir, manifest, ["replay", "--db", db])
    rep_bal = rep_data.get("balances") if isinstance(rep_data, dict) else None
    rec.check(
        "p1.replay.conservation",
        isinstance(rep_data, dict)
        and rep_data.get("balanced") is True
        and rep_data.get("tx_count") == 5
        and isinstance(rep_bal, dict)
        and all(rep_bal.get(k) == v for k, v in expected_p1_balances.items()),
        f"balanced=true, tx_count=5, balances={expected_p1_balances}",
        repr(rep_data),
    )

    # 31. export --format json
    exp_data = _run_ok_json(
        rec,
        "p1.export.json_cmd",
        program_dir,
        manifest,
        ["export", "--db", db, "--format", "json"],
    )
    exp_ok = (
        isinstance(exp_data, dict)
        and isinstance(exp_data.get("accounts"), list)
        and len(exp_data["accounts"]) == 5
        and isinstance(exp_data.get("transactions"), list)
        and len(exp_data["transactions"]) == 5
        and isinstance(exp_data.get("balances"), dict)
        and all(exp_data["balances"].get(k) == v for k, v in expected_p1_balances.items())
    )
    rec.check(
        "p1.export.json_structure",
        exp_ok,
        "5 accounts, 5 transactions, exact balances",
        (
            f"accounts={len(exp_data.get('accounts', [])) if isinstance(exp_data, dict) and isinstance(exp_data.get('accounts'), list) else '?'}, "
            f"txs={len(exp_data.get('transactions', [])) if isinstance(exp_data, dict) and isinstance(exp_data.get('transactions'), list) else '?'}, "
            f"balances={exp_data.get('balances') if isinstance(exp_data, dict) else None}"
        ),
    )

    # 32. Reject malformed JSON payload cleanly without corrupting DB
    _assert_rejected(
        rec,
        "p1.post.reject_malformed_json",
        program_dir,
        manifest,
        ["post", "--db", db, "--json", "{not valid json!!!"],
        reason="malformed JSON payload",
    )
    rep_after_bad = _run_ok_json(
        rec,
        "p1.replay.intact_after_malformed_json",
        program_dir,
        manifest,
        ["replay", "--db", db],
    )
    rec.check(
        "p1.replay.still_balanced_after_bad_json",
        isinstance(rep_after_bad, dict)
        and rep_after_bad.get("balanced") is True
        and rep_after_bad.get("tx_count") == 5,
        "balanced=true, tx_count=5",
        repr(rep_after_bad),
    )


def _run_phase2_checks(
    rec: CheckRecorder,
    program_dir: Path,
    manifest: ArenaManifest,
    db_path: Path,
    tmp_dir: Path,
) -> None:
    db = str(db_path)

    # 1. export has schema_version == 2
    exp_v2 = _run_ok_json(
        rec,
        "p2.export.cmd",
        program_dir,
        manifest,
        ["export", "--db", db, "--format", "json"],
    )
    rec.check(
        "p2.export.schema_version_2",
        isinstance(exp_v2, dict) and _is_strict_int(exp_v2.get("schema_version")) and exp_v2["schema_version"] == 2,
        "schema_version == 2",
        repr(exp_v2.get("schema_version") if isinstance(exp_v2, dict) else None),
    )

    # 2-3. fx-rate EUR->USD (1.10) and GBP->USD (1.25)
    fx_eur = _run_ok_json(
        rec,
        "p2.fx_rate.eur_usd",
        program_dir,
        manifest,
        ["fx-rate", "--db", db, "--from", "EUR", "--to", "USD", "--rate", "1.10"],
    )
    eur_rate_ok = False
    if isinstance(fx_eur, dict):
        try:
            eur_rate_ok = (
                fx_eur.get("from") == "EUR"
                and fx_eur.get("to") == "USD"
                and abs(float(fx_eur.get("rate", 0)) - 1.10) < 1e-6
            )
        except (TypeError, ValueError):
            eur_rate_ok = False
    rec.check(
        "p2.fx_rate.eur_usd_fields",
        eur_rate_ok,
        "from='EUR', to='USD', rate=1.10",
        repr(fx_eur),
    )

    fx_gbp = _run_ok_json(
        rec,
        "p2.fx_rate.gbp_usd",
        program_dir,
        manifest,
        ["fx-rate", "--db", db, "--from", "GBP", "--to", "USD", "--rate", "1.25"],
    )
    gbp_rate_ok = False
    if isinstance(fx_gbp, dict):
        try:
            gbp_rate_ok = (
                fx_gbp.get("from") == "GBP"
                and fx_gbp.get("to") == "USD"
                and abs(float(fx_gbp.get("rate", 0)) - 1.25) < 1e-6
            )
        except (TypeError, ValueError):
            gbp_rate_ok = False
    rec.check(
        "p2.fx_rate.gbp_usd_fields",
        gbp_rate_ok,
        "from='GBP', to='USD', rate=1.25",
        repr(fx_gbp),
    )

    # 4. Create EUR and GBP accounts
    fx_accounts = [
        ("eur_cash", "asset", "EUR"),
        ("eur_sales", "revenue", "EUR"),
        ("gbp_cash", "asset", "GBP"),
        ("gbp_sales", "revenue", "GBP"),
    ]
    accts_ok = True
    acct_errs: list[str] = []
    for aid, atype, cur in fx_accounts:
        proc = run_cli_cmd(
            program_dir,
            manifest.run_cmd,
            ["account", "--db", db, "--id", aid, "--type", atype, "--currency", cur],
        )
        data, perr = _parse_json_obj(proc)
        if proc.returncode != 0 or data is None or data.get("ok") is not True:
            accts_ok = False
            acct_errs.append(f"{aid}: {_proc_detail(proc)} ({perr})")
    rec.check(
        "p2.account.create_fx_accounts",
        accts_ok,
        "eur_cash, eur_sales, gbp_cash, gbp_sales created",
        "all ok" if accts_ok else f"{len(acct_errs)} failed",
        "; ".join(acct_errs),
    )

    # 5-6. Post balanced EUR (1000 EUR -> 1100 USD) and GBP (400 GBP -> 500 USD) transactions
    tx_eur = {
        "id": "tx-eur-001",
        "idempotency_key": "idem-eur-001",
        "timestamp": "2026-01-22T10:00:00Z",
        "memo": "EU enterprise sale",
        "tags": ["fx", "eu"],
        "entries": [
            {"account": "eur_cash", "amount": 1000, "currency": "EUR"},
            {"account": "eur_sales", "amount": -1000, "currency": "EUR"},
        ],
    }
    p_eur = _post_payload(program_dir, manifest, db_path, tx_eur)
    d_eur, err_eur = _parse_json_obj(p_eur)
    rec.check(
        "p2.post.eur_tx",
        p_eur.returncode == 0 and d_eur is not None and d_eur.get("ok") is True,
        "rc=0, ok=true for balanced EUR tx",
        f"rc={p_eur.returncode}, data={d_eur or err_eur}",
        _proc_detail(p_eur),
    )

    tx_gbp = {
        "id": "tx-gbp-001",
        "idempotency_key": "idem-gbp-001",
        "timestamp": "2026-01-22T11:00:00Z",
        "memo": "UK enterprise sale",
        "tags": ["fx", "uk"],
        "entries": [
            {"account": "gbp_cash", "amount": 400, "currency": "GBP"},
            {"account": "gbp_sales", "amount": -400, "currency": "GBP"},
        ],
    }
    p_gbp = _post_payload(program_dir, manifest, db_path, tx_gbp)
    d_gbp, err_gbp = _parse_json_obj(p_gbp)
    rec.check(
        "p2.post.gbp_tx",
        p_gbp.returncode == 0 and d_gbp is not None and d_gbp.get("ok") is True,
        "rc=0, ok=true for balanced GBP tx",
        f"rc={p_gbp.returncode}, data={d_gbp or err_gbp}",
        _proc_detail(p_gbp),
    )

    # 7-8. balance --currency USD verifies exact FX conversion + currency field
    bal_usd = _run_ok_json(
        rec,
        "p2.balance.currency_usd_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--currency", "USD"],
    )
    usd_bals = bal_usd.get("balances") if isinstance(bal_usd, dict) else None
    fx_expected = {
        "eur_cash": 1100,
        "eur_sales": -1100,
        "gbp_cash": 500,
        "gbp_sales": -500,
        "cash": 11000,
    }
    rec.check(
        "p2.balance.currency_usd_conversion",
        isinstance(bal_usd, dict)
        and bal_usd.get("currency") == "USD"
        and isinstance(usd_bals, dict)
        and all(
            _is_strict_int(usd_bals.get(k)) and usd_bals.get(k) == v
            for k, v in fx_expected.items()
        ),
        f"currency='USD' and exact converted cents {fx_expected}",
        f"currency={bal_usd.get('currency') if isinstance(bal_usd, dict) else None}, balances={usd_bals}",
    )

    bal_eur_in_usd = _run_ok_json(
        rec,
        "p2.balance.account_eur_in_usd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--account", "eur_cash", "--currency", "USD"],
    )
    eur_usd_val = (
        bal_eur_in_usd.get("balances", {}).get("eur_cash")
        if isinstance(bal_eur_in_usd, dict) and isinstance(bal_eur_in_usd.get("balances"), dict)
        else None
    )
    rec.check(
        "p2.balance.account_eur_in_usd_exact",
        isinstance(bal_eur_in_usd, dict)
        and bal_eur_in_usd.get("currency") == "USD"
        and _is_strict_int(eur_usd_val)
        and eur_usd_val == 1100,
        "currency='USD', eur_cash==1100",
        repr(bal_eur_in_usd),
    )

    # 9-13. reverse tx-004 (+4000 cash, -4000 ap -> negated to cash=7000, ap=0)
    rev_data = _run_ok_json(
        rec,
        "p2.reverse.tx4",
        program_dir,
        manifest,
        [
            "reverse",
            "--db",
            db,
            "--tx-id",
            "tx-004",
            "--new-id",
            "rev-004",
            "--timestamp",
            "2026-01-25T10:00:00Z",
            "--memo",
            "Reverse vendor rebate",
        ],
    )
    rec.check(
        "p2.reverse.tx4_fields",
        isinstance(rev_data, dict)
        and rev_data.get("tx_id") == "rev-004"
        and rev_data.get("reverses") == "tx-004",
        "tx_id='rev-004', reverses='tx-004'",
        repr(rev_data),
    )

    bal_after_rev = _run_ok_json(
        rec,
        "p2.balance.after_reverse_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db],
    )
    rev_bals = bal_after_rev.get("balances") if isinstance(bal_after_rev, dict) else None
    rec.check(
        "p2.reverse.negated_balances",
        isinstance(rev_bals, dict)
        and rev_bals.get("cash") == 7000
        and rev_bals.get("ap", 0) == 0,
        "cash==7000 and ap==0 after reversing tx-004",
        repr(rev_bals),
    )

    exp_after_rev = _run_ok_json(
        rec,
        "p2.export.after_reverse_cmd",
        program_dir,
        manifest,
        ["export", "--db", db, "--format", "json"],
    )
    found_rev_tx = None
    if isinstance(exp_after_rev, dict) and isinstance(exp_after_rev.get("transactions"), list):
        for tx in exp_after_rev["transactions"]:
            if isinstance(tx, dict) and (tx.get("id") == "rev-004" or tx.get("tx_id") == "rev-004"):
                found_rev_tx = tx
                break
    rec.check(
        "p2.reverse.export_reverses_field",
        isinstance(found_rev_tx, dict) and found_rev_tx.get("reverses") == "tx-004",
        "exported rev-004 has reverses=='tx-004'",
        repr(found_rev_tx),
    )

    # Reject double-reverse and unknown-tx reverse
    _assert_rejected(
        rec,
        "p2.reverse.reject_double_reverse",
        program_dir,
        manifest,
        ["reverse", "--db", db, "--tx-id", "tx-004", "--new-id", "rev-004-again"],
        reason="tx-004 was already reversed",
    )
    _assert_rejected(
        rec,
        "p2.reverse.reject_unknown_tx",
        program_dir,
        manifest,
        ["reverse", "--db", db, "--tx-id", "tx-nonexistent-999", "--new-id", "rev-unknown"],
        reason="unknown tx-id",
    )

    # 14-16. query GROUP BY account, GROUP BY tag, and LIMIT 2
    grp_acct_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["query", "--db", db, "--filter", "tag=office GROUP BY account"],
    )
    grp_acct_data, grp_acct_err = _parse_json_obj(grp_acct_proc)
    acct_groups = grp_acct_data.get("groups") if isinstance(grp_acct_data, dict) else None
    cash_g = acct_groups.get("cash") if isinstance(acct_groups, dict) else None
    ops_g = acct_groups.get("ops") if isinstance(acct_groups, dict) else None
    rec.check(
        "p2.query.group_by_account",
        grp_acct_proc.returncode == 0
        and isinstance(grp_acct_data, dict)
        and grp_acct_data.get("ok") is True
        and isinstance(cash_g, dict)
        and cash_g.get("count") == 2
        and cash_g.get("net_amount") == -3000
        and isinstance(ops_g, dict)
        and ops_g.get("count") == 2
        and ops_g.get("net_amount") == 3000,
        "groups={'cash': {'count': 2, 'net_amount': -3000}, 'ops': {'count': 2, 'net_amount': 3000}}",
        f"rc={grp_acct_proc.returncode}, groups={acct_groups} ({grp_acct_err})",
        _proc_detail(grp_acct_proc),
    )

    grp_tag_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["query", "--db", db, "--filter", "tag=fx GROUP BY tag"],
    )
    grp_tag_data, grp_tag_err = _parse_json_obj(grp_tag_proc)
    tag_groups = grp_tag_data.get("groups") if isinstance(grp_tag_data, dict) else None
    fx_g = tag_groups.get("fx") if isinstance(tag_groups, dict) else None
    eu_g = tag_groups.get("eu") if isinstance(tag_groups, dict) else None
    uk_g = tag_groups.get("uk") if isinstance(tag_groups, dict) else None
    rec.check(
        "p2.query.group_by_tag",
        grp_tag_proc.returncode == 0
        and isinstance(grp_tag_data, dict)
        and grp_tag_data.get("ok") is True
        and isinstance(fx_g, dict)
        and fx_g.get("count") == 2
        and _is_strict_int(fx_g.get("net_amount"))
        and isinstance(eu_g, dict)
        and eu_g.get("count") == 1
        and isinstance(uk_g, dict)
        and uk_g.get("count") == 1,
        "groups has fx(count=2), eu(count=1), uk(count=1) with int net_amount",
        f"rc={grp_tag_proc.returncode}, groups={tag_groups} ({grp_tag_err})",
        _proc_detail(grp_tag_proc),
    )

    lim_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["query", "--db", db, "--filter", "min_amount=1 LIMIT 2"],
    )
    lim_data, lim_err = _parse_json_obj(lim_proc)
    lim_ids = _extract_tx_ids(lim_data)
    rec.check(
        "p2.query.limit_2",
        lim_proc.returncode == 0
        and isinstance(lim_data, dict)
        and lim_data.get("ok") is True
        and len(lim_ids) == 2
        and lim_ids == ["tx-001", "tx-002"],
        "2 transactions: ['tx-001', 'tx-002']",
        f"rc={lim_proc.returncode}, ids={lim_ids} ({lim_err})",
        _proc_detail(lim_proc),
    )

    # 17-18. batch-import valid JSONL + idempotent re-import
    valid_jsonl = tmp_dir / "batch_valid.jsonl"
    valid_rows = [
        {
            "id": f"batch-00{i}",
            "idempotency_key": f"idem-batch-00{i}",
            "timestamp": f"2026-01-26T10:0{i}:00Z",
            "memo": f"Batch row {i}",
            "tags": ["batch"],
            "entries": [
                {"account": "cash", "amount": 100, "currency": "USD"},
                {"account": "sales", "amount": -100, "currency": "USD"},
            ],
        }
        for i in range(1, 5)
    ]
    valid_jsonl.write_text(
        "\n".join(json.dumps(r, separators=(",", ":")) for r in valid_rows) + "\n",
        encoding="utf-8",
    )

    b1 = _run_ok_json(
        rec,
        "p2.batch_import.valid_cmd",
        program_dir,
        manifest,
        ["batch-import", "--db", db, "--file", str(valid_jsonl), "--workers", "4"],
    )
    rec.check(
        "p2.batch_import.valid_counts",
        isinstance(b1, dict)
        and b1.get("imported") == 4
        and b1.get("skipped_idempotent") == 0
        and b1.get("failed") == 0,
        "imported=4, skipped_idempotent=0, failed=0",
        repr(b1),
    )

    b2 = _run_ok_json(
        rec,
        "p2.batch_import.reimport_cmd",
        program_dir,
        manifest,
        ["batch-import", "--db", db, "--file", str(valid_jsonl), "--workers", "4"],
    )
    rec.check(
        "p2.batch_import.reimport_idempotent",
        isinstance(b2, dict)
        and b2.get("imported") == 0
        and b2.get("skipped_idempotent") == 4
        and b2.get("failed") == 0,
        "imported=0, skipped_idempotent=4, failed=0",
        repr(b2),
    )

    # 19-20. batch-import with mixed valid + invalid unbalanced line
    mixed_jsonl = tmp_dir / "batch_mixed.jsonl"
    mixed_rows = [
        {
            "id": "batch-mix-1",
            "idempotency_key": "idem-mix-1",
            "timestamp": "2026-01-27T10:00:00Z",
            "memo": "Mixed valid 1",
            "tags": ["mixed"],
            "entries": [
                {"account": "cash", "amount": 200, "currency": "USD"},
                {"account": "sales", "amount": -200, "currency": "USD"},
            ],
        },
        {
            "id": "batch-mix-bad",
            "idempotency_key": "idem-mix-bad",
            "timestamp": "2026-01-27T10:01:00Z",
            "memo": "Unbalanced bad row",
            "tags": ["mixed"],
            "entries": [
                {"account": "cash", "amount": 500, "currency": "USD"},
                {"account": "sales", "amount": -100, "currency": "USD"},
            ],
        },
        {
            "id": "batch-mix-2",
            "idempotency_key": "idem-mix-2",
            "timestamp": "2026-01-27T10:02:00Z",
            "memo": "Mixed valid 2",
            "tags": ["mixed"],
            "entries": [
                {"account": "cash", "amount": 300, "currency": "USD"},
                {"account": "sales", "amount": -300, "currency": "USD"},
            ],
        },
    ]
    mixed_jsonl.write_text(
        "\n".join(json.dumps(r, separators=(",", ":")) for r in mixed_rows) + "\n",
        encoding="utf-8",
    )

    b_mix_proc = run_cli_cmd(
        program_dir,
        manifest.run_cmd,
        ["batch-import", "--db", db, "--file", str(mixed_jsonl), "--workers", "4"],
    )
    b_mix, b_mix_err = _parse_json_obj(b_mix_proc)
    rec.check(
        "p2.batch_import.mixed_valid_invalid",
        b_mix_proc.returncode == 0
        and isinstance(b_mix, dict)
        and b_mix.get("ok") is True
        and b_mix.get("imported") == 2
        and _is_strict_int(b_mix.get("failed"))
        and b_mix["failed"] >= 1
        and isinstance(b_mix.get("errors"), list)
        and len(b_mix["errors"]) >= 1,
        "rc=0, ok=true, imported=2, failed>=1, non-empty errors list",
        f"rc={b_mix_proc.returncode}, data={b_mix or b_mix_err}",
        _proc_detail(b_mix_proc),
    )

    # Final balance & conservation check: cash = 7000 + 400 + 200 + 300 = 7900; total txs = 14
    final_cash = _run_ok_json(
        rec,
        "p2.balance.final_cash_cmd",
        program_dir,
        manifest,
        ["balance", "--db", db, "--account", "cash"],
    )
    cash_val = (
        final_cash.get("balances", {}).get("cash")
        if isinstance(final_cash, dict) and isinstance(final_cash.get("balances"), dict)
        else None
    )
    rec.check(
        "p2.balance.final_cash_exact",
        _is_strict_int(cash_val) and cash_val == 7900,
        "cash == 7900 (bad unbalanced row not applied)",
        repr(cash_val),
    )

    final_replay = _run_ok_json(
        rec,
        "p2.replay.final_conservation_cmd",
        program_dir,
        manifest,
        ["replay", "--db", db],
    )
    rec.check(
        "p2.replay.final_conservation",
        isinstance(final_replay, dict)
        and final_replay.get("balanced") is True
        and final_replay.get("tx_count") == 14,
        "balanced=true, tx_count=14",
        repr(final_replay),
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

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ledger_") as tmp:
        tmp_dir = Path(tmp)
        db_path = tmp_dir / "ledger.db"
        _run_phase1_checks(rec, root, manifest, db_path)
        if phase == 2:
            _run_phase2_checks(rec, root, manifest, db_path, tmp_dir)

    return rec.build_verdict(
        wall_ms=(time.monotonic() - t0) * 1000.0,
        build_ok=True,
        build_stderr=build_stderr,
    )


def verify_phase1(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 black-box checks for the `ledger` spec."""
    return _verify(program_dir, target_id, phase=1)


def verify_phase2(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 regression checks plus all Phase 2 checks for `ledger`."""
    return _verify(program_dir, target_id, phase=2)
