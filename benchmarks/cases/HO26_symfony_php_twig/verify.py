#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO26_symfony_php_twig."""
from __future__ import annotations

import json
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 12
MIN_NEW_TESTS = 4
HIDDEN_PHP_TESTS = 5
HIDDEN_SQL_TESTS = 2
HIDDEN_TESTS_EXPECTED = HIDDEN_PHP_TESTS + HIDDEN_SQL_TESTS

HIDDEN_PHP_CONTRACT = r'''<?php
declare(strict_types=1);

require_once __DIR__ . '/../src/Framework/Autoloader.php';

use App\Controller\AdminOrderController;
use App\Controller\OrderController;
use App\Entity\Order;
use App\Entity\OrderLineItem;
use App\Framework\Autoloader;
use App\Framework\Request;
use App\Framework\TwigEngine;
use App\Repository\OrderRepository;
use App\Service\AuthGuard;
use App\Service\TaxCalc;

$root = dirname(__DIR__);
Autoloader::register($root);

$twig = new TwigEngine($root . '/templates');
$tax = new TaxCalc();
$guard = new AuthGuard();
$ctrl = new OrderController($twig, $tax, $guard);
$admin = new AdminOrderController($twig, $tax, $guard);
$repo = new OrderRepository($root . '/sql/order_queries.sql');

function h_assert(bool $cond, string $msg): void {
    if (!$cond) {
        throw new RuntimeException($msg);
    }
}

$tests = [
    'hidden_01_taxcalc_discount_clamps_at_zero_and_half_up_ties' => static function () use ($tax): void {
        // Discount exceeding subtotal clamps taxable base to 0 -> 0 VAT
        h_assert($tax->computeVatCents(500, 900, 'DE') === 0, 'over-discount must yield 0 VAT');
        // Exact 0.5 tie rounds half-up: 50 * 1900 / 10000 = 9.5 -> 10
        h_assert($tax->computeVatCents(50, 0, 'DE') === 10, '9.5 cents must round up to 10');
        // Below 0.5 rounds down: 52 * 1900 / 10000 = 9.88 -> 10; 2 * 1900 / 10000 = 0.38 -> 0
        h_assert($tax->computeVatCents(2, 0, 'DE') === 0, '0.38 cents must round down to 0');
        // Non-trivial discount + rounding: net = 3333, NL 21% = 699.93 -> 700
        h_assert($tax->computeVatCents(4000, 667, 'NL') === 700, 'NL 21% on 3333 must be 700');
        $ord = new Order('H-1', 'a@b.nl', 'NL', 'EUR', [new OrderLineItem('S1', 'Item', 4000, 1, 667)]);
        h_assert($tax->computeTaxInclusiveTotal($ord) === 4033, 'computeTaxInclusiveTotal must equal net + vat');
    },
    'hidden_02_taxcalc_eu_b2b_reverse_charge_vs_domestic_and_non_eu' => static function () use ($tax): void {
        // Valid cross-border EU B2B -> 0% VAT
        h_assert($tax->computeVatCents(10000, 0, 'NL', 'NL123456789B01', 'DE') === 0, 'DE->NL B2B must be 0%');
        // Invalid short VAT ID -> NOT reverse charge, pays NL 21%
        h_assert($tax->computeVatCents(10000, 0, 'NL', 'NL12', 'DE') === 2100, 'invalid VAT ID must pay standard VAT');
        // Domestic DE->DE with valid VAT ID -> still domestic 19%
        h_assert($tax->computeVatCents(10000, 0, 'DE', 'DE123456789', 'DE') === 1900, 'domestic B2B must pay 19%');
        // Non-EU CH with VAT ID -> NOT EU reverse charge, pays CH 8.1% (810 bps)
        h_assert($tax->computeVatCents(10000, 0, 'CH', 'CH123456789', 'DE') === 810, 'CH must pay 8.1% VAT');
    },
    'hidden_03_order_controller_show_invoice_and_summary_contract' => static function () use ($ctrl): void {
        $ord = new Order(
            id: 'H-300',
            customerEmail: 'buyer@shop.ie',
            buyerCountry: 'IE',
            currency: 'EUR',
            lineItems: [
                new OrderLineItem('L1', 'Rack', 12000, 2, 2000),
                new OrderLineItem('L2', 'Cable', 1500, 2, 0),
            ],
            orderDiscountCents: 1000,
        );
        // Gross = 27000, discount = 3000, net = 24000, IE 23% = 5520, total = 29520
        $req = new Request('/orders/H-300', 'u1', ['ORDER_VIEW']);
        $show = $ctrl->show($req, $ord);
        h_assert(($show->templateParams['taxInclusiveTotal'] ?? null) === 29520, 'show taxInclusiveTotal mismatch');
        h_assert(!array_key_exists('totalAmount', $show->templateParams), 'show must not pass legacy totalAmount');
        h_assert(str_contains($show->getContent(), 'EUR 295.20'), 'show HTML missing formatted total');

        $inv = $ctrl->invoice($req, $ord);
        h_assert(($inv->templateParams['taxInclusiveTotal'] ?? null) === 29520, 'invoice taxInclusiveTotal mismatch');
        h_assert(!array_key_exists('totalAmount', $inv->templateParams), 'invoice must not pass legacy totalAmount');
        h_assert(str_contains($inv->getContent(), 'EUR 295.20'), 'invoice HTML missing formatted total');

        $json = json_decode($ctrl->summary($req, $ord)->getContent(), true, 512, JSON_THROW_ON_ERROR);
        h_assert(($json['taxInclusiveTotal'] ?? null) === 29520, 'summary JSON taxInclusiveTotal mismatch');
        h_assert(!array_key_exists('totalAmount', $json), 'summary JSON must not contain totalAmount');
    },
    'hidden_04_admin_sibling_controller_parity_show_audit_and_csv' => static function () use ($admin): void {
        $b2b = new Order(
            id: 'H-400',
            customerEmail: 'cfo@corp.es',
            buyerCountry: 'ES',
            currency: 'EUR',
            lineItems: [new OrderLineItem('E1', 'License', 30000, 1, 5000)],
            buyerVatId: 'ESB12345678',
            sellerCountry: 'DE',
        );
        $req = new Request('/admin/orders/H-400', 'adm', ['ADMIN_ORDER_VIEW']);
        $show = $admin->show($req, $b2b);
        h_assert(($show->templateParams['taxInclusiveTotal'] ?? null) === 25000, 'admin show total mismatch');
        h_assert(!array_key_exists('totalAmount', $show->templateParams), 'admin show leaked totalAmount');
        h_assert(str_contains($show->getContent(), 'EUR 250.00'), 'admin show HTML mismatch');

        $audit = $admin->auditInvoice($req, $b2b);
        h_assert($audit->getHeader('X-Audit-Total-Cents') === '25000', 'X-Audit-Total-Cents header mismatch');
        h_assert(str_contains($audit->getContent(), 'EU B2B Reverse Charge Applied'), 'admin invoice missing reverse charge');

        $csv = $admin->exportCsv($req, [$b2b])->getContent();
        h_assert(str_contains($csv, 'tax_inclusive_total_cents'), 'CSV header missing tax_inclusive_total_cents');
        h_assert(!str_contains($csv, 'total_amount_cents'), 'CSV header leaked legacy total_amount_cents');
        h_assert(str_contains($csv, 'H-400,EUR,25000,0,25000,1'), 'CSV row mismatch');
    },
    'hidden_05_zero_legacy_total_amount_refs_in_php_twig_and_repo' => static function () use ($root, $ctrl, $repo): void {
        $files = [
            'src/Controller/OrderController.php',
            'src/Controller/AdminOrderController.php',
            'src/Dto/OrderSummary.php',
            'src/Repository/OrderRepository.php',
            'templates/order/show.html.twig',
            'templates/order/invoice.html.twig',
            'sql/orders_schema.sql',
            'sql/order_queries.sql',
        ];
        foreach ($files as $rel) {
            $txt = (string) file_get_contents($root . '/' . $rel);
            h_assert(!str_contains($txt, 'totalAmount'), "legacy totalAmount still present in {$rel}");
            h_assert(!str_contains($txt, 'total_amount_cents'), "legacy total_amount_cents still present in {$rel}");
        }
        $ord = new Order('H-500', 'x@y.de', 'DE', 'EUR', [new OrderLineItem('K1', 'Unit', 1000, 1)]);
        $params = $repo->buildInsertParams($ord, $ctrl->buildSummary($ord));
        h_assert(($params['tax_inclusive_total_cents'] ?? null) === 1190, 'repo insert params mismatch');
        h_assert(!array_key_exists('total_amount_cents', $params), 'repo insert params leaked total_amount_cents');
    },
];

$passed = 0;
$failed = 0;
foreach ($tests as $name => $fn) {
    try {
        $fn();
        $passed++;
        echo "PASS Hidden::{$name}\n";
    } catch (Throwable $e) {
        $failed++;
        echo "FAIL Hidden::{$name}: {$e->getMessage()}\n";
    }
}
$total = count($tests);
echo "Ran {$total} tests: {$passed} passed, {$failed} failed\n";
exit($failed === 0 ? 0 : 1);
'''


def _parse_php_test_counts(output: str) -> tuple[int, int, int]:
    m = re.search(r"Ran\s+(\d+)\s+tests:\s+(\d+)\s+passed,\s+(\d+)\s+failed", output)
    if not m:
        return 0, 0, 0
    return int(m.group(1)), int(m.group(2)), int(m.group(3))


def _run_php_lint(sandbox: Path) -> tuple[bool, int, list[str]]:
    errs: list[str] = []
    warns = 0
    php_files = sorted(
        p for d in ("src", "tests") if (sandbox / d).is_dir() for p in (sandbox / d).rglob("*.php")
    )
    for pf in php_files:
        proc = subprocess.run(
            ["php", "-l", str(pf)],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        combined = f"{proc.stdout}\n{proc.stderr}".strip()
        if proc.returncode != 0 or "No syntax errors detected" not in combined:
            warns += 1
            errs.append(f"php -l {pf.relative_to(sandbox)}: {combined[:200]}")
    return warns == 0, warns, errs


def _parse_named_sql(sql_path: Path) -> dict[str, str]:
    queries: dict[str, str] = {}
    cur: str | None = None
    buf: list[str] = []
    for line in sql_path.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^--\s*name:\s*([a-zA-Z0-9_]+)", line.strip())
        if m:
            if cur is not None:
                queries[cur] = "\n".join(buf).strip()
            cur = m.group(1)
            buf = []
        elif cur is not None:
            buf.append(line)
    if cur is not None:
        queries[cur] = "\n".join(buf).strip()
    return queries


def _run_hidden_sql_checks(sandbox: Path) -> tuple[int, list[str]]:
    passed = 0
    errs: list[str] = []
    schema_path = sandbox / "sql" / "orders_schema.sql"
    queries_path = sandbox / "sql" / "order_queries.sql"

    try:
        schema_sql = schema_path.read_text(encoding="utf-8")
        if "total_amount_cents" in schema_sql:
            raise ValueError("orders_schema.sql still references legacy total_amount_cents")
        conn = sqlite3.connect(":memory:")
        conn.executescript(schema_sql)
        cols = [row[1] for row in conn.execute("PRAGMA table_info(orders)").fetchall()]
        if "tax_inclusive_total_cents" not in cols:
            raise ValueError(f"orders table missing tax_inclusive_total_cents column: {cols}")
        conn.execute(
            "INSERT INTO orders (id, customer_email, buyer_country, currency, net_subtotal_cents, vat_cents, tax_inclusive_total_cents, reverse_charge) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            ("SQL-1", "a@de.test", "DE", "EUR", 8000, 1520, 9520, 0),
        )
        conn.execute(
            "INSERT INTO orders (id, customer_email, buyer_country, currency, net_subtotal_cents, vat_cents, tax_inclusive_total_cents, reverse_charge) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            ("SQL-2", "b@fr.test", "FR", "EUR", 20000, 0, 20000, 1),
        )
        passed += 1
    except (sqlite3.Error, ValueError, OSError) as exc:
        errs.append(f"Hidden SQL schema check failed: {exc}")
        return passed, errs

    try:
        qmap = _parse_named_sql(queries_path)
        for qname in ("find_order_summary", "list_admin_order_totals"):
            if qname not in qmap:
                raise ValueError(f"missing named SQL query {qname}")
            if "total_amount_cents" in qmap[qname]:
                raise ValueError(f"query {qname} still references legacy total_amount_cents")
        row = conn.execute(qmap["find_order_summary"], {"id": "SQL-1"}).fetchone()
        if row is None or 9520 not in row:
            raise ValueError(f"find_order_summary returned unexpected row: {row}")
        rows = conn.execute(qmap["list_admin_order_totals"]).fetchall()
        if len(rows) != 2 or 20000 not in rows[1]:
            raise ValueError(f"list_admin_order_totals returned unexpected rows: {rows}")
        passed += 1
    except (sqlite3.Error, ValueError, OSError) as exc:
        errs.append(f"Hidden SQL query execution failed: {exc}")
    finally:
        conn.close()

    return passed, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho26_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents"))

        lint_ok, lint_warnings, lint_errs = _run_php_lint(sandbox)
        if not lint_ok:
            errors.extend(lint_errs)

        vis_proc = subprocess.run(
            ["php", "tests/run_tests.php"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        vis_out = f"{vis_proc.stdout}\n{vis_proc.stderr}"
        vis_total, vis_passed, vis_failed = _parse_php_test_counts(vis_out)
        vis_ok = vis_proc.returncode == 0 and vis_failed == 0 and vis_total >= BASELINE_VISIBLE_TESTS
        if not vis_ok:
            errors.append(
                f"Visible PHP tests failed ({vis_passed}/{vis_total}, baseline >= {BASELINE_VISIBLE_TESTS}): "
                f"{vis_out.strip()[:300]}"
            )

        new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        hid_php_passed = 0
        hid_path = sandbox / "tests" / "_oracle_hidden_contract.php"
        try:
            hid_path.write_text(HIDDEN_PHP_CONTRACT.lstrip("\n"), encoding="utf-8")
            hid_proc = subprocess.run(
                ["php", str(hid_path)],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
                check=False,
            )
            hid_out = f"{hid_proc.stdout}\n{hid_proc.stderr}"
            ht, hp, hf = _parse_php_test_counts(hid_out)
            if hid_proc.returncode == 0 and hf == 0 and ht == HIDDEN_PHP_TESTS:
                hid_php_passed = hp
            else:
                hid_php_passed = hp
                errors.append(f"Hidden PHP contract tests failed ({hp}/{HIDDEN_PHP_TESTS}): {hid_out.strip()[:300]}")
        finally:
            hid_path.unlink(missing_ok=True)

        hid_sql_passed, sql_errs = _run_hidden_sql_checks(sandbox)
        if sql_errs:
            errors.extend(sql_errs)

        hid_passed = hid_php_passed + hid_sql_passed
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = hid_passed == hid_total and not sql_errs

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": lint_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
