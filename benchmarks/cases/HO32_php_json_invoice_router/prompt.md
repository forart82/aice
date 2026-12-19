# PHP 8.3 Multi-Currency Invoice Calculator & Route Matcher Bugfix

You are working in `invflow`, a PHP 8.3 + JSON multi-currency invoice calculation and route matching library.

## Repository Layout
- `config/rates.json` — Exchange rates (`units_per_usd`) and regional VAT/tax basis points (`tax_bps`).
- `src/CurrencyConverter.php` — Converts integer minor units between currencies via USD base.
- `src/TaxCalculator.php` — Applies discounts and calculates VAT/tax in basis points with half-up integer rounding.
- `src/InvoiceService.php` — Composes currency conversion, discount clamping, tax calculation, and idempotent invoice issuing.
- `src/RouteMatcher.php` — Segment-safe HTTP path prefix matching.
- `tests/run_tests.php` — Test runner (`php tests/run_tests.php`) outputting `SUMMARY: passed=<N> failed=<M>`.

## Defects to Fix

1. **Currency conversion direction (`src/CurrencyConverter.php`)**
   - `config/rates.json` stores `units_per_usd` (e.g., `EUR: 0.90`, `JPY: 150.0`).
   - `toUsdCents(int $amountMinor, string $currency)` must convert FROM `$currency` TO USD by **dividing** by `units_per_usd` (with half-up rounding). Currently it multiplies by `units_per_usd`.
   - `fromUsdCents(int $usdCents, string $currency)` must **multiply** by `units_per_usd` (with half-up rounding). Currently it divides.
   - Throw `InvalidArgumentException` for unknown currencies or negative amounts.

2. **Tax calculation order & rounding (`src/TaxCalculator.php`)**
   - Discounts MUST be applied **before** tax: `taxable = max(0, subtotal - min(discount, subtotal))`.
   - Tax in basis points (`tax_bps`) must use integer half-up rounding: `intdiv($taxable * $taxBps + 5000, 10000)`. Currently it computes tax on the pre-discount subtotal and truncates with `intdiv($subtotal * $taxBps, 10000)`.
   - Total due is `taxable + tax`.

3. **Discount clamping & idempotent invoicing (`src/InvoiceService.php`)**
   - Total stacked discounts must be clamped to `subtotalCents` (never negative `taxableCents` or negative `totalCents`).
   - `issueInvoice(...)` must be idempotent per `idempotencyKey`: replaying the same key returns the existing invoice array without incrementing the sequence counter.

4. **Route prefix segment boundary (`src/RouteMatcher.php`)**
   - `matchRoute(string $path, array $routes)` must match a route prefix only when `$path === $prefix` OR `$path` continues with `'/'` immediately after `$prefix` (so `/api/invoice` matches `/api/invoice` and `/api/invoice/42`, NOT `/api/invoices-archive`).
   - Prefer the longest matching prefix when multiple prefixes match.

## Requirements
- Keep edits strictly scoped to `config/`, `src/`, and `tests/`.
- Every PHP file must pass `php -l` with zero syntax errors.
- Add **at least 4 new test cases** to `tests/run_tests.php` (raising `SUMMARY: passed=<N> failed=0` from 8 to >= 12).
- Ensure `php tests/run_tests.php` exits 0 with `failed=0`.
