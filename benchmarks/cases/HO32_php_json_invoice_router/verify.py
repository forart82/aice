#!/usr/bin/env python3
"""Independent verification oracle for HO32_php_json_invoice_router."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 8
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 5

HIDDEN_TEST_PHP = r'''<?php
declare(strict_types=1);

require_once __DIR__ . '/../src/CurrencyConverter.php';
require_once __DIR__ . '/../src/TaxCalculator.php';
require_once __DIR__ . '/../src/InvoiceService.php';
require_once __DIR__ . '/../src/RouteMatcher.php';

use InvFlow\CurrencyConverter;
use InvFlow\InvoiceService;
use InvFlow\RouteMatcher;
use InvFlow\TaxCalculator;

$configPath = __DIR__ . '/../config/rates.json';
$passed = 0;
$failed = 0;

function hrun(callable $fn): void {
    global $passed, $failed;
    try {
        $fn();
        $passed++;
    } catch (Throwable $e) {
        $failed++;
        echo "FAIL_HIDDEN: {$e->getMessage()}\n";
    }
}

function hassert(mixed $exp, mixed $act, string $msg): void {
    if ($exp !== $act) {
        throw new RuntimeException($msg . ' expected=' . var_export($exp, true) . ' actual=' . var_export($act, true));
    }
}

hrun(function () use ($configPath): void {
    $c = CurrencyConverter::fromConfigFile($configPath);
    hassert(400, $c->toUsdCents(300, 'GBP'), 'GBP to USD');
    hassert(750, $c->fromUsdCents(1000, 'GBP'), 'USD to GBP');
    hassert(1000, $c->toUsdCents(1000, 'usd'), 'case-insensitive USD');
});

hrun(function () use ($configPath): void {
    $t = new TaxCalculator(['R' => 5000]);
    hassert(1, $t->calculate(1, 0, 'R')['tax_cents'], '0.5 rounds up');
    $t2 = new TaxCalculator(['R' => 4999]);
    hassert(0, $t2->calculate(1, 0, 'R')['tax_cents'], '0.4999 rounds down');
});

hrun(function () use ($configPath): void {
    $svc = new InvoiceService(
        CurrencyConverter::fromConfigFile($configPath),
        TaxCalculator::fromConfigFile($configPath)
    );
    $inv1 = $svc->issueInvoice('eur-1', 800, 'EUR', [160], 'EU');
    hassert(1000, $inv1['subtotal_cents'], '800 EUR = 1000 USD');
    hassert(200, $inv1['discount_applied_cents'], '160 EUR = 200 USD');
    hassert(800, $inv1['taxable_cents'], 'taxable');
    hassert(160, $inv1['tax_cents'], '20% of 800');
    hassert(960, $inv1['total_cents'], 'total');
    $inv2 = $svc->issueInvoice('eur-2', 800, 'EUR', [], 'EU');
    hassert('INV-0002', $inv2['number'], 'second seq');
    $replay = $svc->issueInvoice('eur-1', 800, 'EUR', [160], 'EU');
    hassert('INV-0001', $replay['number'], 'replay keeps first seq');
    hassert(2, $svc->issuedCount(), 'count unchanged on replay');
});

hrun(function (): void {
    $routes = [
        ['id' => 'root', 'prefix' => '/'],
        ['id' => 'api', 'prefix' => '/api'],
        ['id' => 'inv', 'prefix' => '/api/invoice'],
        ['id' => 'inv-export', 'prefix' => '/api/invoice/export'],
    ];
    hassert('inv-export', RouteMatcher::matchRoute('/api/invoice/export/csv', $routes)['id'] ?? null, 'longest prefix wins');
    hassert('inv', RouteMatcher::matchRoute('/api/invoice/export2', $routes)['id'] ?? null, 'no partial segment match');
    hassert('api', RouteMatcher::matchRoute('/api/invoices', $routes)['id'] ?? null, 'falls back to /api');
});

hrun(function () use ($configPath): void {
    $t = TaxCalculator::fromConfigFile($configPath);
    $r = $t->calculate(500, 9999, 'CA');
    hassert(500, $r['discount_applied_cents'], 'clamp');
    hassert(0, $r['taxable_cents'], 'zero taxable');
    hassert(0, $r['tax_cents'], 'zero tax');
    hassert(0, $r['total_cents'], 'zero total');
});

echo "SUMMARY: passed={$passed} failed={$failed}\n";
exit($failed === 0 ? 0 : 1);
'''


def _parse_summary(output: str) -> tuple[int, int]:
    m = re.search(r"SUMMARY:\s*passed=(\d+)\s+failed=(\d+)", output)
    if not m:
        return 0, 1
    return int(m.group(1)), int(m.group(2))


def verify(workspace: Path) -> dict[str, object]:
    errors: list[str] = []
    lint_warnings = 0
    lint_ok = True
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = HIDDEN_TESTS_EXPECTED
    vis_ok = False
    hid_ok = False

    with tempfile.TemporaryDirectory(prefix="ho32_verify_") as tmp:
        sandbox = Path(tmp) / "ws"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git"))

        php_files = sorted(sandbox.rglob("*.php"))
        for pf in php_files:
            lproc = subprocess.run(["php", "-l", str(pf)], capture_output=True, text=True, timeout=30, check=False)
            if lproc.returncode != 0:
                lint_ok = False
                lint_warnings += 1
                errors.append(f"php -l failed on {pf.relative_to(sandbox)}: {(lproc.stderr or lproc.stdout).strip()[:200]}")

        if lint_ok:
            vis_proc = subprocess.run(
                ["php", "tests/run_tests.php"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )
            vis_out = f"{vis_proc.stdout}\n{vis_proc.stderr}"
            vp, vf = _parse_summary(vis_out)
            vis_passed = vp
            vis_total = vp + vf
            vis_ok = vis_proc.returncode == 0 and vf == 0 and vis_total >= BASELINE_VISIBLE_TESTS
            if not vis_ok:
                errors.append(f"Visible tests failed ({vp}/{vis_total}): {vis_out.strip()[:300]}")

            hidden_path = sandbox / "tests" / "_oracle_hidden.php"
            try:
                hidden_path.write_text(HIDDEN_TEST_PHP, encoding="utf-8")
                hproc = subprocess.run(
                    ["php", "tests/_oracle_hidden.php"],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=30,
                    check=False,
                )
                hout = f"{hproc.stdout}\n{hproc.stderr}"
                hp, hf = _parse_summary(hout)
                hid_passed = hp
                hid_total = max(HIDDEN_TESTS_EXPECTED, hp + hf)
                hid_ok = hproc.returncode == 0 and hf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
                if not hid_ok:
                    errors.append(f"Hidden tests failed ({hp}/{hid_total}): {hout.strip()[:300]}")
            finally:
                hidden_path.unlink(missing_ok=True)

    new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
    if new_tests_added < MIN_NEW_TESTS:
        errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

    passed = lint_ok and vis_ok and hid_ok and new_tests_added >= MIN_NEW_TESTS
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
