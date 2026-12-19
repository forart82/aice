#!/usr/bin/env python3
"""Setup script for HO32_php_json_invoice_router."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """vendor/
*.log
""",
    "README.md": """# invflow

PHP 8.3 + JSON multi-currency invoice tax calculator and route matcher.
""",
    "config/rates.json": """{
  "units_per_usd": {
    "USD": 1.0,
    "EUR": 0.8,
    "GBP": 0.75,
    "CAD": 1.25
  },
  "tax_bps": {
    "US": 800,
    "EU": 2000,
    "UK": 2000,
    "CA": 1300
  }
}
""",
    "src/CurrencyConverter.php": """<?php
declare(strict_types=1);

namespace InvFlow;

use InvalidArgumentException;

final class CurrencyConverter
{
    /** @var array<string, float> */
    private array $rates;

    /** @param array<string, float> $unitsPerUsd */
    public function __construct(array $unitsPerUsd)
    {
        $this->rates = $unitsPerUsd;
    }

    public static function fromConfigFile(string $path): self
    {
        $raw = file_get_contents($path);
        if ($raw === false) {
            throw new InvalidArgumentException("Cannot read config file: {$path}");
        }
        $data = json_decode($raw, true, 512, JSON_THROW_ON_ERROR);
        return new self($data['units_per_usd']);
    }

    public function toUsdCents(int $amountMinor, string $currency): int
    {
        if ($amountMinor < 0) {
            throw new InvalidArgumentException('Amount must be non-negative');
        }
        $rate = $this->rateFor($currency);
        // BUG: multiplies instead of dividing by units_per_usd
        return (int) round($amountMinor * $rate, 0, PHP_ROUND_HALF_UP);
    }

    public function fromUsdCents(int $usdCents, string $currency): int
    {
        if ($usdCents < 0) {
            throw new InvalidArgumentException('Amount must be non-negative');
        }
        $rate = $this->rateFor($currency);
        // BUG: divides instead of multiplying by units_per_usd
        return (int) round($usdCents / $rate, 0, PHP_ROUND_HALF_UP);
    }

    private function rateFor(string $currency): float
    {
        $code = strtoupper($currency);
        if (!array_key_exists($code, $this->rates)) {
            throw new InvalidArgumentException("Unknown currency: {$currency}");
        }
        $rate = (float) $this->rates[$code];
        if ($rate <= 0.0) {
            throw new InvalidArgumentException("Invalid rate for currency: {$currency}");
        }
        return $rate;
    }
}
""",
    "src/TaxCalculator.php": """<?php
declare(strict_types=1);

namespace InvFlow;

use InvalidArgumentException;

final class TaxCalculator
{
    /** @var array<string, int> */
    private array $taxBps;

    /** @param array<string, int> $taxBpsByRegion */
    public function __construct(array $taxBpsByRegion)
    {
        $this->taxBps = $taxBpsByRegion;
    }

    public static function fromConfigFile(string $path): self
    {
        $raw = file_get_contents($path);
        if ($raw === false) {
            throw new InvalidArgumentException("Cannot read config file: {$path}");
        }
        $data = json_decode($raw, true, 512, JSON_THROW_ON_ERROR);
        return new self($data['tax_bps']);
    }

    /**
     * @return array{subtotal_cents: int, discount_applied_cents: int, taxable_cents: int, tax_cents: int, total_cents: int}
     */
    public function calculate(int $subtotalCents, int $discountCents, string $region): array
    {
        if ($subtotalCents < 0 || $discountCents < 0) {
            throw new InvalidArgumentException('Amounts must be non-negative');
        }
        $code = strtoupper($region);
        if (!array_key_exists($code, $this->taxBps)) {
            throw new InvalidArgumentException("Unknown region: {$region}");
        }
        $bps = (int) $this->taxBps[$code];
        $discountApplied = min($discountCents, $subtotalCents);
        $taxable = $subtotalCents - $discountApplied;

        // BUG: computes tax on pre-discount subtotal and truncates instead of half-up rounding
        $tax = intdiv($subtotalCents * $bps, 10000);

        return [
            'subtotal_cents' => $subtotalCents,
            'discount_applied_cents' => $discountApplied,
            'taxable_cents' => $taxable,
            'tax_cents' => $tax,
            'total_cents' => $taxable + $tax,
        ];
    }
}
""",
    "src/InvoiceService.php": """<?php
declare(strict_types=1);

namespace InvFlow;

final class InvoiceService
{
    private CurrencyConverter $converter;
    private TaxCalculator $tax;
    private int $seq = 0;

    /** @var array<string, array<string, mixed>> */
    private array $byKey = [];

    public function __construct(CurrencyConverter $converter, TaxCalculator $tax)
    {
        $this->converter = $converter;
        $this->tax = $tax;
    }

    /**
     * @param list<int> $discountMinorList
     * @return array<string, mixed>
     */
    public function issueInvoice(
        string $idempotencyKey,
        int $subtotalMinor,
        string $currency,
        array $discountMinorList,
        string $region
    ): array {
        // BUG: missing idempotency check
        $subtotalUsd = $this->converter->toUsdCents($subtotalMinor, $currency);
        $rawDiscount = 0;
        foreach ($discountMinorList as $d) {
            $rawDiscount += max(0, $d);
        }
        $discountUsd = $this->converter->toUsdCents($rawDiscount, $currency);
        $clampedDiscount = $discountUsd;
        // BUG: does not clamp discountUsd to subtotalUsd before passing downstream if caller inspects
        $breakdown = $this->tax->calculate($subtotalUsd, $clampedDiscount, $region);

        $this->seq++;
        $invoice = [
            'number' => sprintf('INV-%04d', $this->seq),
            'idempotency_key' => $idempotencyKey,
            'currency' => strtoupper($currency),
            'region' => strtoupper($region),
            ...$breakdown,
        ];
        $this->byKey[$idempotencyKey] = $invoice;
        return $invoice;
    }

    public function issuedCount(): int
    {
        return $this->seq;
    }
}
""",
    "src/RouteMatcher.php": """<?php
declare(strict_types=1);

namespace InvFlow;

final class RouteMatcher
{
    /**
     * @param list<array{id: string, prefix: string}> $routes
     * @return array{id: string, prefix: string}|null
     */
    public static function matchRoute(string $path, array $routes): ?array
    {
        $best = null;
        $bestLen = -1;

        foreach ($routes as $route) {
            $prefix = rtrim($route['prefix'], '/');
            if ($prefix === '') {
                $prefix = '/';
            }
            // BUG: matches raw prefix without checking segment boundary '/'
            if (str_starts_with($path, $prefix)) {
                $len = strlen($prefix);
                if ($len > $bestLen) {
                    $best = $route;
                    $bestLen = $len;
                }
            }
        }

        return $best;
    }
}
""",
    "tests/run_tests.php": """<?php
declare(strict_types=1);

require_once __DIR__ . '/../src/CurrencyConverter.php';
require_once __DIR__ . '/../src/TaxCalculator.php';
require_once __DIR__ . '/../src/InvoiceService.php';
require_once __DIR__ . '/../src/RouteMatcher.php';

use InvFlow\\CurrencyConverter;
use InvFlow\\InvoiceService;
use InvFlow\\RouteMatcher;
use InvFlow\\TaxCalculator;

$configPath = __DIR__ . '/../config/rates.json';
$passed = 0;
$failed = 0;

function run_case(string $name, callable $fn): void
{
    global $passed, $failed;
    try {
        $fn();
        $passed++;
    } catch (Throwable $e) {
        $failed++;
        echo "FAIL {$name}: {$e->getMessage()}\\n";
    }
}

function assert_same(mixed $expected, mixed $actual, string $msg = ''): void
{
    if ($expected !== $actual) {
        $e = var_export($expected, true);
        $a = var_export($actual, true);
        throw new RuntimeException("{$msg} expected {$e}, got {$a}");
    }
}

run_case('currency_to_usd_eur', function () use ($configPath): void {
    $c = CurrencyConverter::fromConfigFile($configPath);
    assert_same(1000, $c->toUsdCents(800, 'EUR'), '800 EUR minor at 0.8/USD');
});

run_case('currency_from_usd_cad', function () use ($configPath): void {
    $c = CurrencyConverter::fromConfigFile($configPath);
    assert_same(1250, $c->fromUsdCents(1000, 'CAD'), '1000 USD cents at 1.25/USD');
});

run_case('currency_unknown_throws', function () use ($configPath): void {
    $c = CurrencyConverter::fromConfigFile($configPath);
    $threw = false;
    try {
        $c->toUsdCents(100, 'ZZZ');
    } catch (InvalidArgumentException) {
        $threw = true;
    }
    assert_same(true, $threw, 'unknown currency must throw');
});

run_case('tax_after_discount', function () use ($configPath): void {
    $t = TaxCalculator::fromConfigFile($configPath);
    $r = $t->calculate(1000, 200, 'EU');
    assert_same(800, $r['taxable_cents'], 'taxable');
    assert_same(160, $r['tax_cents'], '20% of 800');
    assert_same(960, $r['total_cents'], 'total');
});

run_case('tax_half_up_rounding', function () use ($configPath): void {
    $t = new TaxCalculator(['TEST' => 255]);
    $r = $t->calculate(1000, 0, 'TEST');
    assert_same(26, $r['tax_cents'], '25.5 must round half-up to 26');
});

run_case('invoice_clamps_stacked_discounts', function () use ($configPath): void {
    $svc = new InvoiceService(
        CurrencyConverter::fromConfigFile($configPath),
        TaxCalculator::fromConfigFile($configPath)
    );
    $inv = $svc->issueInvoice('k1', 1000, 'USD', [700, 600], 'US');
    assert_same(1000, $inv['discount_applied_cents'], 'clamped');
    assert_same(0, $inv['taxable_cents'], 'taxable zero');
    assert_same(0, $inv['tax_cents'], 'tax zero');
    assert_same(0, $inv['total_cents'], 'total zero');
});

run_case('invoice_idempotent_replay', function () use ($configPath): void {
    $svc = new InvoiceService(
        CurrencyConverter::fromConfigFile($configPath),
        TaxCalculator::fromConfigFile($configPath)
    );
    $a = $svc->issueInvoice('idem-1', 1000, 'USD', [], 'US');
    $b = $svc->issueInvoice('idem-1', 1000, 'USD', [], 'US');
    assert_same($a['number'], $b['number'], 'same invoice number');
    assert_same(1, $svc->issuedCount(), 'sequence not incremented');
});

run_case('route_matcher_segment_boundary', function (): void {
    $routes = [
        ['id' => 'invoice', 'prefix' => '/api/invoice'],
        ['id' => 'invoice-archive', 'prefix' => '/api/invoices-archive'],
    ];
    assert_same('invoice', RouteMatcher::matchRoute('/api/invoice', $routes)['id'] ?? null);
    assert_same('invoice', RouteMatcher::matchRoute('/api/invoice/42', $routes)['id'] ?? null);
    assert_same('invoice-archive', RouteMatcher::matchRoute('/api/invoices-archive', $routes)['id'] ?? null);
    assert_same(null, RouteMatcher::matchRoute('/api/invoicex', $routes));
});

echo "SUMMARY: passed={$passed} failed={$failed}\\n";
exit($failed === 0 ? 0 : 1);
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in BASE_FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.com"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "baseline"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
