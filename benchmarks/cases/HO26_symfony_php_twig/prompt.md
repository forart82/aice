# Symfony PHP + Twig + SQL Tax-Inclusive Order Total Refactor

This repository implements an order billing and invoicing module built with Symfony-style PHP 8.3 controllers, Twig templates, a VAT calculation service, a summary DTO, an order repository, and SQL schema/query definitions.

## Requirements
1. Inspect the source files under `src/`, Twig views under `templates/`, SQL definitions under `sql/`, and failing tests under `tests/OrderControllerTest.php`.
2. Fix the VAT calculation defects in `src/Service/TaxCalc.php`:
   - Apply order/line discounts **before** computing VAT: `taxableBase = max(0, $subtotalCents - $discountCents)`.
   - Compute VAT in integer cents using **half-up** rounding: `intdiv($taxableBase * $rateBps + 5000, 10000)`.
   - Enforce **EU B2B reverse charge (0% VAT)** when the buyer and seller are in **different** EU member states and the buyer provides a valid EU VAT ID matching `/^[A-Z]{2}[A-Z0-9]{8,12}$/`. Domestic B2B orders (same EU country as seller, e.g. `DE` -> `DE`) MUST still be charged standard domestic VAT.
   - Expose `computeTaxInclusiveTotal(Order $order): int` returning `netSubtotal + vatAmount` in integer cents.
3. Rename and propagate the legacy `totalAmount` / `total_amount_cents` billing variable to `taxInclusiveTotal` / `tax_inclusive_total_cents` cleanly across **every** layer (leaving zero leftover `totalAmount` or `total_amount_cents` references):
   - `src/Dto/OrderSummary.php`: rename property `$totalAmount` -> `$taxInclusiveTotal`, expose `toArray()` key `'taxInclusiveTotal'` alongside `'netSubtotal'`, `'vatAmount'`, and `'reverseChargeApplied'`.
   - `src/Controller/OrderController.php`: compute `$taxInclusiveTotal` via `TaxCalc` and pass `'taxInclusiveTotal'` (instead of `'totalAmount'`) to both `order/show.html.twig` and `order/invoice.html.twig`, and return the updated `OrderSummary` in `summary()`.
   - `src/Controller/AdminOrderController.php`: update sibling admin actions `show()`, `auditInvoice()`, and `exportCsv()` to pass `'taxInclusiveTotal'` to `order/show.html.twig` and `order/invoice.html.twig`, emit header `X-Audit-Total-Cents` with the discounted/reverse-charge tax-inclusive total, and rename the CSV column header to `tax_inclusive_total_cents`.
   - `templates/order/show.html.twig` and `templates/order/invoice.html.twig`: replace `totalAmount` with `taxInclusiveTotal` (keeping currency formatting, routes, and reverse-charge notice intact).
   - `sql/orders_schema.sql`, `sql/order_queries.sql`, and `src/Repository/OrderRepository.php`: rename column/parameter `total_amount_cents` -> `tax_inclusive_total_cents` consistently across DDL, named SQL queries, and `buildInsertParams()`.
4. Preserve all 12 baseline tests in `tests/OrderControllerTest.php` and add at least **4 new unit tests** covering edge cases such as:
   - discount exceeding subtotal (clamped to `0` taxable base and `0` VAT),
   - exact half-up rounding tie boundary (`0.5` cent rounds up to `1`),
   - domestic B2B VAT ID vs cross-border EU B2B reverse charge,
   - admin invoice audit / CSV export and Twig strict rendering parity.
5. Verify that `php tests/run_tests.php` passes 100% and `php -l` reports zero syntax errors/warnings on every `.php` file under `src/` and `tests/`.
