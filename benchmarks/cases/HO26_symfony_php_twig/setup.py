#!/usr/bin/env python3
"""Materialize the HO26 Symfony PHP + Twig + SQL order-billing workspace in argv[1]."""
from __future__ import annotations

import os
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

BASE_FILES: dict[str, str] = {
    "composer.json": """{
  "name": "acme/symfony-order-billing",
  "description": "Symfony PHP 8.3 + Twig + SQL order billing and EU VAT invoicing service",
  "type": "project",
  "license": "MIT",
  "require": {
    "php": ">=8.3",
    "doctrine/dbal": "^4.0",
    "symfony/framework-bundle": "^7.1",
    "twig/twig": "^3.10"
  },
  "autoload": {
    "psr-4": {
      "App\\\\": "src/"
    }
  },
  "autoload-dev": {
    "psr-4": {
      "App\\\\Tests\\\\": "tests/"
    }
  },
  "scripts": {
    "test": "php tests/run_tests.php"
  }
}
""",
    "README.md": """# Acme Symfony Order Billing

Symfony-style PHP 8.3 + Twig + SQL order billing service with EU VAT calculation,
customer and admin controllers, Twig views, and SQL query definitions.

## Running Tests & Syntax Checks

```bash
php tests/run_tests.php
find src tests -name '*.php' -exec php -l {} +
```
""",
    "src/Framework/Autoloader.php": """<?php
declare(strict_types=1);

namespace App\\Framework;

final class Autoloader
{
    public static function register(string $projectRoot): void
    {
        $composerPath = rtrim($projectRoot, '/') . '/composer.json';
        $composer = json_decode((string) file_get_contents($composerPath), true, 512, JSON_THROW_ON_ERROR);
        $prefixes = array_merge(
            $composer['autoload']['psr-4'] ?? [],
            $composer['autoload-dev']['psr-4'] ?? []
        );

        spl_autoload_register(static function (string $class) use ($projectRoot, $prefixes): void {
            foreach ($prefixes as $prefix => $relDir) {
                if (str_starts_with($class, $prefix)) {
                    $relative = substr($class, strlen($prefix));
                    $file = rtrim($projectRoot, '/') . '/' . rtrim($relDir, '/') . '/' . str_replace('\\\\', '/', $relative) . '.php';
                    if (is_file($file)) {
                        require_once $file;
                        return;
                    }
                }
            }
        });
    }
}
""",
    "src/Framework/Request.php": """<?php
declare(strict_types=1);

namespace App\\Framework;

final class Request
{
    /**
     * @param list<string> $roles
     * @param array<string, string> $headers
     * @param array<string, string> $query
     */
    public function __construct(
        public readonly string $path,
        public readonly string $userId = 'anonymous',
        public readonly array $roles = [],
        public readonly array $headers = [],
        public readonly array $query = [],
    ) {
    }

    public function hasRole(string $role): bool
    {
        return in_array($role, $this->roles, true);
    }

    public function getHeader(string $name, ?string $default = null): ?string
    {
        return $this->headers[$name] ?? $default;
    }
}
""",
    "src/Framework/Response.php": """<?php
declare(strict_types=1);

namespace App\\Framework;

final class Response
{
    /**
     * @param array<string, string> $headers
     * @param array<string, mixed> $templateParams
     */
    public function __construct(
        public readonly string $content,
        public readonly int $statusCode = 200,
        public readonly array $headers = ['Content-Type' => 'text/html; charset=UTF-8'],
        public readonly ?string $renderedTemplate = null,
        public readonly array $templateParams = [],
    ) {
    }

    public function getContent(): string
    {
        return $this->content;
    }

    public function getStatusCode(): int
    {
        return $this->statusCode;
    }

    public function getHeader(string $name): ?string
    {
        return $this->headers[$name] ?? null;
    }
}
""",
    "src/Framework/TwigRuntimeError.php": """<?php
declare(strict_types=1);

namespace App\\Framework;

use RuntimeException;

final class TwigRuntimeError extends RuntimeException
{
}
""",
    "src/Framework/TwigEngine.php": r"""<?php
declare(strict_types=1);

namespace App\Framework;

final class TwigEngine
{
    /** @var array<string, string> */
    private const ROUTES = [
        'order_show' => '/orders/{id}',
        'order_invoice' => '/orders/{id}/invoice',
        'admin_order_show' => '/admin/orders/{id}',
        'admin_order_invoice' => '/admin/orders/{id}/invoice',
    ];

    public function __construct(
        private readonly string $templatesDir,
    ) {
    }

    /**
     * @param array<string, mixed> $context
     */
    public function render(string $template, array $context = []): string
    {
        $source = $this->loadTemplate($template);
        $source = $this->resolveInheritance($source, $template);
        return $this->renderBlock($source, $context, $template);
    }

    private function loadTemplate(string $template): string
    {
        $fullPath = rtrim($this->templatesDir, '/') . '/' . ltrim($template, '/');
        if (!is_file($fullPath)) {
            throw new TwigRuntimeError("Template not found: {$template}");
        }
        return (string) file_get_contents($fullPath);
    }

    private function resolveInheritance(string $source, string $template): string
    {
        if (!preg_match('/\{%\s*extends\s+[\'"]([^\'"]+)[\'"]\s*%\}/', $source, $m)) {
            return $source;
        }
        $parentName = $m[1];
        $parentSource = $this->loadTemplate($parentName);
        $childBlocks = [];
        if (preg_match_all('/\{%\s*block\s+([a-zA-Z0-9_]+)\s*%\}(.*?)\{%\s*endblock\s*%\}/s', $source, $matches, PREG_SET_ORDER)) {
            foreach ($matches as $match) {
                $childBlocks[$match[1]] = $match[2];
            }
        }
        $merged = preg_replace_callback(
            '/\{%\s*block\s+([a-zA-Z0-9_]+)\s*%\}(.*?)\{%\s*endblock\s*%\}/s',
            static function (array $pm) use ($childBlocks): string {
                $name = $pm[1];
                return $childBlocks[$name] ?? $pm[2];
            },
            $parentSource
        );
        if ($merged === null) {
            throw new TwigRuntimeError("Failed to merge template inheritance for {$template}");
        }
        return $merged;
    }

    /**
     * @param array<string, mixed> $context
     */
    private function renderBlock(string $source, array $context, string $template): string
    {
        // Strip Twig comments {# ... #}
        $out = (string) preg_replace('/\{#.*?#\}/s', '', $source);

        // Expand {% for item in list %}...{% endfor %}
        while (preg_match('/\{%\s*for\s+([a-zA-Z_][a-zA-Z0-9_]*)\s+in\s+([a-zA-Z0-9_.]+)\s*%\}(.*?)\{%\s*endfor\s*%\}/s', $out, $m, PREG_OFFSET_CAPTURE)) {
            $full = $m[0][0];
            $offset = (int) $m[0][1];
            $loopVar = $m[1][0];
            $iterExpr = $m[2][0];
            $body = $m[3][0];
            $items = $this->resolveValue($iterExpr, $context, $template);
            if (!is_iterable($items)) {
                throw new TwigRuntimeError("Expected iterable for '{$iterExpr}' in {$template}");
            }
            $rendered = '';
            foreach ($items as $item) {
                $inner = $context;
                $inner[$loopVar] = $item;
                $rendered .= $this->renderBlock($body, $inner, $template);
            }
            $out = substr($out, 0, $offset) . $rendered . substr($out, $offset + strlen($full));
        }

        // Expand {% if expr %}...{% else %}...{% endif %} and {% if expr %}...{% endif %}
        while (preg_match('/\{%\s*if\s+(!?[a-zA-Z0-9_.]+)\s*%\}(.*?)\{%\s*endif\s*%\}/s', $out, $m, PREG_OFFSET_CAPTURE)) {
            $full = $m[0][0];
            $offset = (int) $m[0][1];
            $condExpr = trim($m[1][0]);
            $innerBody = $m[2][0];
            $parts = preg_split('/\{%\s*else\s*%\}/', $innerBody, 2);
            $trueBranch = $parts[0] ?? '';
            $falseBranch = $parts[1] ?? '';

            $negate = str_starts_with($condExpr, '!');
            $varExpr = $negate ? substr($condExpr, 1) : $condExpr;
            $val = (bool) $this->resolveValue($varExpr, $context, $template);
            if ($negate) {
                $val = !$val;
            }
            $branch = $val ? $trueBranch : $falseBranch;
            $rendered = $this->renderBlock($branch, $context, $template);
            $out = substr($out, 0, $offset) . $rendered . substr($out, $offset + strlen($full));
        }

        // Expand {{ ... }}
        $result = preg_replace_callback(
            '/\{\{\s*(.*?)\s*\}\}/s',
            function (array $em) use ($context, $template): string {
                return $this->evaluateOutputExpr(trim($em[1]), $context, $template);
            },
            $out
        );
        if ($result === null) {
            throw new TwigRuntimeError("Failed rendering expressions in {$template}");
        }
        return $result;
    }

    /**
     * @param array<string, mixed> $context
     */
    private function evaluateOutputExpr(string $expr, array $context, string $template): string
    {
        // Route helper: path('order_invoice', {'id': order.id})
        if (preg_match('/^path\(\s*[\'"]([^\'"]+)[\'"](?:\s*,\s*\{(.*?)\})?\s*\)$/', $expr, $m)) {
            $routeName = $m[1];
            if (!isset(self::ROUTES[$routeName])) {
                throw new TwigRuntimeError("Unknown route '{$routeName}' in {$template}");
            }
            $url = self::ROUTES[$routeName];
            $argList = trim($m[2] ?? '');
            if ($argList !== '') {
                foreach (explode(',', $argList) as $pair) {
                    if (preg_match('/^[\'"]([^\'"]+)[\'"]\s*:\s*(.+)$/', trim($pair), $pm)) {
                        $val = $this->resolveValue(trim($pm[2]), $context, $template);
                        $url = str_replace('{' . $pm[1] . '}', (string) $val, $url);
                    }
                }
            }
            return htmlspecialchars($url, ENT_QUOTES, 'UTF-8');
        }

        // Filter chain: expr|format_currency(arg) or expr|upper
        $segments = explode('|', $expr);
        $baseExpr = trim(array_shift($segments));
        $val = $this->resolveValue($baseExpr, $context, $template);

        foreach ($segments as $filterSpec) {
            $filterSpec = trim($filterSpec);
            if (preg_match('/^format_currency\((.*)\)$/', $filterSpec, $fm)) {
                $argRaw = trim($fm[1]);
                if (preg_match('/^[\'"]([^\'"]+)[\'"]$/', $argRaw, $sm)) {
                    $currency = $sm[1];
                } else {
                    $currency = (string) $this->resolveValue($argRaw, $context, $template);
                }
                if (!is_int($val) && !is_float($val) && !is_numeric($val)) {
                    throw new TwigRuntimeError("format_currency expects numeric cents in {$template}");
                }
                $cents = (int) $val;
                $val = sprintf('%s %.2f', strtoupper($currency), $cents / 100.0);
            } elseif ($filterSpec === 'upper') {
                $val = strtoupper((string) $val);
            } else {
                throw new TwigRuntimeError("Unknown Twig filter '{$filterSpec}' in {$template}");
            }
        }

        return htmlspecialchars((string) $val, ENT_QUOTES, 'UTF-8');
    }

    /**
     * @param array<string, mixed> $context
     */
    private function resolveValue(string $expr, array $context, string $template): mixed
    {
        if (preg_match('/^[\'"]([^\'"]*)[\'"]$/', $expr, $sm)) {
            return $sm[1];
        }
        $parts = explode('.', $expr);
        $root = array_shift($parts);
        if (!array_key_exists($root, $context)) {
            throw new TwigRuntimeError("Undefined template variable: {$root} in {$template}");
        }
        $cur = $context[$root];
        foreach ($parts as $prop) {
            if (is_array($cur) && array_key_exists($prop, $cur)) {
                $cur = $cur[$prop];
            } elseif (is_object($cur)) {
                if (property_exists($cur, $prop)) {
                    $cur = $cur->{$prop};
                } elseif (method_exists($cur, $prop)) {
                    $cur = $cur->{$prop}();
                } else {
                    $getter = 'get' . ucfirst($prop);
                    $isser = 'is' . ucfirst($prop);
                    if (method_exists($cur, $getter)) {
                        $cur = $cur->{$getter}();
                    } elseif (method_exists($cur, $isser)) {
                        $cur = $cur->{$isser}();
                    } else {
                        throw new TwigRuntimeError("Undefined property '{$prop}' on '{$root}' in {$template}");
                    }
                }
            } else {
                throw new TwigRuntimeError("Cannot access '{$prop}' on non-object in {$template}");
            }
        }
        return $cur;
    }
}
""",
    "src/Framework/AbstractController.php": """<?php
declare(strict_types=1);

namespace App\\Framework;

abstract class AbstractController
{
    public function __construct(
        private readonly TwigEngine $twig,
    ) {
    }

    /**
     * @param array<string, mixed> $parameters
     */
    protected function render(string $template, array $parameters = [], int $statusCode = 200, array $headers = []): Response
    {
        $html = $this->twig->render($template, $parameters);
        $mergedHeaders = array_merge(['Content-Type' => 'text/html; charset=UTF-8'], $headers);
        return new Response(
            content: $html,
            statusCode: $statusCode,
            headers: $mergedHeaders,
            renderedTemplate: $template,
            templateParams: $parameters,
        );
    }

    /**
     * @param array<string, mixed> $parameters
     */
    protected function renderView(string $template, array $parameters = []): string
    {
        return $this->twig->render($template, $parameters);
    }

    /**
     * @param array<string, mixed> $data
     */
    protected function json(array $data, int $statusCode = 200): Response
    {
        return new Response(
            content: json_encode($data, JSON_THROW_ON_ERROR),
            statusCode: $statusCode,
            headers: ['Content-Type' => 'application/json'],
        );
    }
}
""",
    "src/Entity/OrderLineItem.php": """<?php
declare(strict_types=1);

namespace App\\Entity;

use InvalidArgumentException;

final class OrderLineItem
{
    public function __construct(
        public readonly string $sku,
        public readonly string $description,
        public readonly int $unitPriceCents,
        public readonly int $quantity,
        public readonly int $discountCents = 0,
    ) {
        if ($unitPriceCents < 0) {
            throw new InvalidArgumentException("unitPriceCents must be >= 0 for {$sku}");
        }
        if ($quantity <= 0) {
            throw new InvalidArgumentException("quantity must be > 0 for {$sku}");
        }
        if ($discountCents < 0) {
            throw new InvalidArgumentException("discountCents must be >= 0 for {$sku}");
        }
    }

    public function grossCents(): int
    {
        return $this->unitPriceCents * $this->quantity;
    }

    public function netCents(): int
    {
        return max(0, $this->grossCents() - $this->discountCents);
    }
}
""",
    "src/Entity/Order.php": """<?php
declare(strict_types=1);

namespace App\\Entity;

final class Order
{
    /**
     * @param list<OrderLineItem> $lineItems
     */
    public function __construct(
        public readonly string $id,
        public readonly string $customerEmail,
        public readonly string $buyerCountry,
        public readonly string $currency,
        public readonly array $lineItems,
        public readonly int $orderDiscountCents = 0,
        public readonly ?string $buyerVatId = null,
        public readonly string $sellerCountry = 'DE',
    ) {
    }

    public function grossSubtotalCents(): int
    {
        $sum = 0;
        foreach ($this->lineItems as $item) {
            $sum += $item->grossCents();
        }
        return $sum;
    }

    public function totalDiscountCents(): int
    {
        $sum = max(0, $this->orderDiscountCents);
        foreach ($this->lineItems as $item) {
            $sum += $item->discountCents;
        }
        return $sum;
    }

    public function netSubtotalCents(): int
    {
        return max(0, $this->grossSubtotalCents() - $this->totalDiscountCents());
    }
}
""",
    "src/Service/AuthGuard.php": """<?php
declare(strict_types=1);

namespace App\\Service;

use App\\Framework\\Request;
use RuntimeException;

final class AuthGuard
{
    public function requireRole(Request $request, string $requiredRole): void
    {
        if ($request->userId === '' || $request->userId === 'anonymous') {
            throw new RuntimeException("UNAUTHORIZED: unauthenticated request to {$request->path}");
        }
        if (!$request->hasRole($requiredRole)) {
            throw new RuntimeException(
                "FORBIDDEN: user {$request->userId} lacks role {$requiredRole} for {$request->path}"
            );
        }
    }
}
""",
    "src/Dto/OrderSummary.php": """<?php
declare(strict_types=1);

namespace App\\Dto;

final class OrderSummary
{
    public function __construct(
        public readonly string $orderId,
        public readonly string $currency,
        public readonly int $netSubtotal,
        public readonly int $vatAmount,
        public readonly int $totalAmount,
        public readonly bool $reverseChargeApplied = false,
    ) {
    }

    /**
     * @return array<string, int|string|bool>
     */
    public function toArray(): array
    {
        return [
            'orderId' => $this->orderId,
            'currency' => $this->currency,
            'netSubtotal' => $this->netSubtotal,
            'vatAmount' => $this->vatAmount,
            'totalAmount' => $this->totalAmount,
            'reverseChargeApplied' => $this->reverseChargeApplied,
        ];
    }
}
""",
    "src/Service/TaxCalc.php": """<?php
declare(strict_types=1);

namespace App\\Service;

use App\\Entity\\Order;

final class TaxCalc
{
    /** @var array<string, int> Basis points (1900 = 19.00%) */
    private const VAT_RATE_BPS = [
        'DE' => 1900,
        'FR' => 2000,
        'NL' => 2100,
        'IE' => 2300,
        'ES' => 2100,
        'IT' => 2200,
        'BE' => 2100,
        'AT' => 2000,
        'CH' => 810,
        'US' => 0,
    ];

    /** @var list<string> */
    private const EU_COUNTRIES = ['DE', 'FR', 'NL', 'IE', 'ES', 'IT', 'BE', 'AT'];

    public function getRateBps(string $countryCode): int
    {
        $key = strtoupper(trim($countryCode));
        return self::VAT_RATE_BPS[$key] ?? 0;
    }

    public function isEuCountry(string $countryCode): bool
    {
        return in_array(strtoupper(trim($countryCode)), self::EU_COUNTRIES, true);
    }

    public function isValidEuVatId(?string $vatId): bool
    {
        if ($vatId === null) {
            return false;
        }
        $normalized = strtoupper(trim($vatId));
        return preg_match('/^[A-Z]{2}[A-Z0-9]{8,12}$/', $normalized) === 1;
    }

    public function isEuB2bReverseCharge(
        string $buyerCountry,
        ?string $buyerVatId,
        string $sellerCountry = 'DE',
    ): bool {
        $buyer = strtoupper(trim($buyerCountry));
        $seller = strtoupper(trim($sellerCountry));
        return $buyer !== $seller
            && $this->isEuCountry($buyer)
            && $this->isEuCountry($seller)
            && $this->isValidEuVatId($buyerVatId);
    }

    public function computeVatCents(
        int $subtotalCents,
        int $discountCents,
        string $buyerCountry,
        ?string $buyerVatId = null,
        string $sellerCountry = 'DE',
    ): int {
        // BUG: computes VAT on unadjusted subtotal before discount, truncates instead of half-up,
        // and ignores cross-border EU B2B reverse charge.
        $rateBps = $this->getRateBps($buyerCountry);
        if ($rateBps <= 0 || $subtotalCents <= 0) {
            return 0;
        }
        return intdiv($subtotalCents * $rateBps, 10000);
    }

    public function computeTotalAmount(Order $order): int
    {
        $net = $order->netSubtotalCents();
        $vat = $this->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        return $net + $vat;
    }
}
""",
    "src/Repository/OrderRepository.php": """<?php
declare(strict_types=1);

namespace App\\Repository;

use App\\Dto\\OrderSummary;
use App\\Entity\\Order;
use RuntimeException;

final class OrderRepository
{
    /** @var array<string, string> */
    private array $queries = [];

    public function __construct(string $queriesSqlPath)
    {
        if (!is_file($queriesSqlPath)) {
            throw new RuntimeException("SQL queries file not found: {$queriesSqlPath}");
        }
        $raw = (string) file_get_contents($queriesSqlPath);
        $currentName = null;
        $buffer = [];
        foreach (explode("\\n", $raw) as $line) {
            if (preg_match('/^--\\s*name:\\s*([a-zA-Z0-9_]+)/', trim($line), $m)) {
                if ($currentName !== null) {
                    $this->queries[$currentName] = trim(implode("\\n", $buffer));
                }
                $currentName = $m[1];
                $buffer = [];
            } elseif ($currentName !== null) {
                $buffer[] = $line;
            }
        }
        if ($currentName !== null) {
            $this->queries[$currentName] = trim(implode("\\n", $buffer));
        }
    }

    public function getQuery(string $name): string
    {
        if (!isset($this->queries[$name])) {
            throw new RuntimeException("Unknown named SQL query: {$name}");
        }
        return $this->queries[$name];
    }

    /**
     * @return list<string>
     */
    public function listQueryNames(): array
    {
        return array_keys($this->queries);
    }

    /**
     * @return array<string, int|string>
     */
    public function buildInsertParams(Order $order, OrderSummary $summary): array
    {
        return [
            'id' => $order->id,
            'customer_email' => $order->customerEmail,
            'buyer_country' => $order->buyerCountry,
            'currency' => $order->currency,
            'net_subtotal_cents' => $summary->netSubtotal,
            'vat_cents' => $summary->vatAmount,
            'total_amount_cents' => $summary->totalAmount,
            'reverse_charge' => $summary->reverseChargeApplied ? 1 : 0,
        ];
    }
}
""",
    "src/Controller/OrderController.php": """<?php
declare(strict_types=1);

namespace App\\Controller;

use App\\Dto\\OrderSummary;
use App\\Entity\\Order;
use App\\Framework\\AbstractController;
use App\\Framework\\Request;
use App\\Framework\\Response;
use App\\Framework\\TwigEngine;
use App\\Service\\AuthGuard;
use App\\Service\\TaxCalc;

final class OrderController extends AbstractController
{
    public function __construct(
        TwigEngine $twig,
        private readonly TaxCalc $taxCalc,
        private readonly AuthGuard $authGuard,
    ) {
        parent::__construct($twig);
    }

    // Route: /orders/{id} (name: order_show)
    public function show(Request $request, Order $order): Response
    {
        $this->authGuard->requireRole($request, 'ORDER_VIEW');

        $netSubtotal = $order->netSubtotalCents();
        $vatAmount = $this->taxCalc->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        $totalAmount = $netSubtotal + $vatAmount;
        $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );

        return $this->render('order/show.html.twig', [
            'order' => $order,
            'netSubtotal' => $netSubtotal,
            'vatAmount' => $vatAmount,
            'totalAmount' => $totalAmount,
            'reverseCharge' => $reverseCharge,
        ]);
    }

    // Route: /orders/{id}/invoice (name: order_invoice)
    public function invoice(Request $request, Order $order): Response
    {
        $this->authGuard->requireRole($request, 'ORDER_VIEW');

        $netSubtotal = $order->netSubtotalCents();
        $vatAmount = $this->taxCalc->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        $totalAmount = $netSubtotal + $vatAmount;
        $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );

        return $this->render('order/invoice.html.twig', [
            'order' => $order,
            'netSubtotal' => $netSubtotal,
            'vatAmount' => $vatAmount,
            'totalAmount' => $totalAmount,
            'reverseCharge' => $reverseCharge,
        ]);
    }

    public function buildSummary(Order $order): OrderSummary
    {
        $netSubtotal = $order->netSubtotalCents();
        $vatAmount = $this->taxCalc->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        $totalAmount = $netSubtotal + $vatAmount;
        $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );

        return new OrderSummary(
            orderId: $order->id,
            currency: $order->currency,
            netSubtotal: $netSubtotal,
            vatAmount: $vatAmount,
            totalAmount: $totalAmount,
            reverseChargeApplied: $reverseCharge,
        );
    }

    public function summary(Request $request, Order $order): Response
    {
        $this->authGuard->requireRole($request, 'ORDER_VIEW');
        return $this->json($this->buildSummary($order)->toArray());
    }
}
""",
    "src/Controller/AdminOrderController.php": """<?php
declare(strict_types=1);

namespace App\\Controller;

use App\\Entity\\Order;
use App\\Framework\\AbstractController;
use App\\Framework\\Request;
use App\\Framework\\Response;
use App\\Framework\\TwigEngine;
use App\\Service\\AuthGuard;
use App\\Service\\TaxCalc;

final class AdminOrderController extends AbstractController
{
    public function __construct(
        TwigEngine $twig,
        private readonly TaxCalc $taxCalc,
        private readonly AuthGuard $authGuard,
    ) {
        parent::__construct($twig);
    }

    // Route: /admin/orders/{id} (name: admin_order_show)
    public function show(Request $request, Order $order): Response
    {
        $this->authGuard->requireRole($request, 'ADMIN_ORDER_VIEW');

        $netSubtotal = $order->netSubtotalCents();
        $vatAmount = $this->taxCalc->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        $totalAmount = $netSubtotal + $vatAmount;
        $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );

        return $this->render('order/show.html.twig', [
            'order' => $order,
            'netSubtotal' => $netSubtotal,
            'vatAmount' => $vatAmount,
            'totalAmount' => $totalAmount,
            'reverseCharge' => $reverseCharge,
        ]);
    }

    // Route: /admin/orders/{id}/invoice (name: admin_order_invoice)
    public function auditInvoice(Request $request, Order $order): Response
    {
        $this->authGuard->requireRole($request, 'ADMIN_ORDER_VIEW');

        $netSubtotal = $order->netSubtotalCents();
        $vatAmount = $this->taxCalc->computeVatCents(
            $order->grossSubtotalCents(),
            $order->totalDiscountCents(),
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );
        $totalAmount = $netSubtotal + $vatAmount;
        $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
            $order->buyerCountry,
            $order->buyerVatId,
            $order->sellerCountry,
        );

        return $this->render(
            'order/invoice.html.twig',
            [
                'order' => $order,
                'netSubtotal' => $netSubtotal,
                'vatAmount' => $vatAmount,
                'totalAmount' => $totalAmount,
                'reverseCharge' => $reverseCharge,
            ],
            200,
            ['X-Audit-Total-Cents' => (string) $totalAmount],
        );
    }

    /**
     * @param list<Order> $orders
     */
    public function exportCsv(Request $request, array $orders): Response
    {
        $this->authGuard->requireRole($request, 'ADMIN_ORDER_VIEW');

        $rows = ['order_id,currency,net_subtotal_cents,vat_cents,total_amount_cents,reverse_charge'];
        foreach ($orders as $order) {
            $netSubtotal = $order->netSubtotalCents();
            $vatAmount = $this->taxCalc->computeVatCents(
                $order->grossSubtotalCents(),
                $order->totalDiscountCents(),
                $order->buyerCountry,
                $order->buyerVatId,
                $order->sellerCountry,
            );
            $totalAmount = $netSubtotal + $vatAmount;
            $reverseCharge = $this->taxCalc->isEuB2bReverseCharge(
                $order->buyerCountry,
                $order->buyerVatId,
                $order->sellerCountry,
            ) ? '1' : '0';
            $rows[] = sprintf(
                '%s,%s,%d,%d,%d,%s',
                $order->id,
                $order->currency,
                $netSubtotal,
                $vatAmount,
                $totalAmount,
                $reverseCharge,
            );
        }

        return new Response(
            content: implode("\\n", $rows) . "\\n",
            statusCode: 200,
            headers: ['Content-Type' => 'text/csv; charset=UTF-8'],
        );
    }
}
""",
    "templates/base.html.twig": """<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <title>{% block title %}Order Portal{% endblock %}</title>
</head>
<body>
  <main class="container">
    {% block body %}{% endblock %}
  </main>
</body>
</html>
""",
    "templates/order/show.html.twig": """{% extends 'base.html.twig' %}

{% block title %}Order {{ order.id }}{% endblock %}

{% block body %}
<section class="order-detail" data-order-id="{{ order.id }}">
  <h1>Order {{ order.id }}</h1>
  <p class="customer">{{ order.customerEmail }} ({{ order.buyerCountry|upper }})</p>
  <ul class="line-items">
    {% for item in order.lineItems %}
    <li>{{ item.sku }}: {{ item.description }} x{{ item.quantity }} — {{ item.netCents|format_currency(order.currency) }}</li>
    {% endfor %}
  </ul>
  <div class="subtotal">Net: {{ netSubtotal|format_currency(order.currency) }}</div>
  <div class="vat">VAT: {{ vatAmount|format_currency(order.currency) }}</div>
  <div class="total">{{ totalAmount|format_currency(order.currency) }}</div>
  <a class="invoice-link" href="{{ path('order_invoice', {'id': order.id}) }}">View Invoice</a>
</section>
{% endblock %}
""",
    "templates/order/invoice.html.twig": """{% extends 'base.html.twig' %}

{% block title %}Invoice {{ order.id }}{% endblock %}

{% block body %}
<article class="invoice" data-order-id="{{ order.id }}">
  <h1>Invoice #{{ order.id }}</h1>
  {% if reverseCharge %}
  <p class="reverse-charge">EU B2B Reverse Charge Applied (0% VAT)</p>
  {% else %}
  <p class="standard-vat">Standard VAT Applied</p>
  {% endif %}
  <table>
    <tbody>
      <tr><td>Net Subtotal</td><td class="invoice-net">{{ netSubtotal|format_currency(order.currency) }}</td></tr>
      <tr><td>VAT</td><td class="invoice-vat">{{ vatAmount|format_currency(order.currency) }}</td></tr>
      <tr><td>Total Due</td><td class="invoice-total">{{ totalAmount|format_currency(order.currency) }}</td></tr>
    </tbody>
  </table>
</article>
{% endblock %}
""",
    "sql/orders_schema.sql": """CREATE TABLE IF NOT EXISTS orders (
    id TEXT PRIMARY KEY,
    customer_email TEXT NOT NULL,
    buyer_country TEXT NOT NULL,
    currency TEXT NOT NULL,
    net_subtotal_cents INTEGER NOT NULL,
    vat_cents INTEGER NOT NULL,
    total_amount_cents INTEGER NOT NULL,
    reverse_charge INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS order_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    order_id TEXT NOT NULL REFERENCES orders(id),
    sku TEXT NOT NULL,
    description TEXT NOT NULL,
    unit_price_cents INTEGER NOT NULL,
    quantity INTEGER NOT NULL,
    discount_cents INTEGER NOT NULL DEFAULT 0
);
""",
    "sql/order_queries.sql": """-- name: find_order_summary
SELECT
    id,
    customer_email,
    buyer_country,
    currency,
    net_subtotal_cents,
    vat_cents,
    total_amount_cents,
    reverse_charge
FROM orders
WHERE id = :id;

-- name: list_admin_order_totals
SELECT
    id,
    currency,
    net_subtotal_cents,
    vat_cents,
    total_amount_cents,
    reverse_charge
FROM orders
ORDER BY id ASC;
""",
    "tests/run_tests.php": """<?php
declare(strict_types=1);

require_once __DIR__ . '/../src/Framework/Autoloader.php';

use App\\Framework\\Autoloader;

$projectRoot = dirname(__DIR__);
Autoloader::register($projectRoot);

$testFiles = glob(__DIR__ . '/*Test.php') ?: [];
sort($testFiles);

$total = 0;
$passed = 0;
$failed = 0;

foreach ($testFiles as $file) {
    $before = get_declared_classes();
    require_once $file;
    $after = get_declared_classes();
    $newClasses = array_diff($after, $before);
    foreach ($newClasses as $cls) {
        $ref = new ReflectionClass($cls);
        if ($ref->isAbstract()) {
            continue;
        }
        $instance = $ref->newInstance($projectRoot);
        foreach ($ref->getMethods(ReflectionMethod::IS_PUBLIC) as $method) {
            $name = $method->getName();
            if (!str_starts_with($name, 'test')) {
                continue;
            }
            $total++;
            try {
                $method->invoke($instance);
                $passed++;
                echo "PASS {$cls}::{$name}\\n";
            } catch (Throwable $e) {
                $failed++;
                echo "FAIL {$cls}::{$name}: {$e->getMessage()}\\n";
            }
        }
    }
}

echo "Ran {$total} tests: {$passed} passed, {$failed} failed\\n";
exit($failed === 0 && $total > 0 ? 0 : 1);
""",
    "tests/OrderControllerTest.php": """<?php
declare(strict_types=1);

namespace App\\Tests;

use App\\Controller\\AdminOrderController;
use App\\Controller\\OrderController;
use App\\Dto\\OrderSummary;
use App\\Entity\\Order;
use App\\Entity\\OrderLineItem;
use App\\Framework\\Request;
use App\\Framework\\TwigEngine;
use App\\Framework\\TwigRuntimeError;
use App\\Repository\\OrderRepository;
use App\\Service\\AuthGuard;
use App\\Service\\TaxCalc;
use RuntimeException;

final class OrderControllerTest
{
    private TwigEngine $twig;
    private TaxCalc $taxCalc;
    private AuthGuard $authGuard;
    private OrderController $orderController;
    private AdminOrderController $adminController;
    private OrderRepository $repo;

    public function __construct(private readonly string $projectRoot)
    {
        $this->twig = new TwigEngine($projectRoot . '/templates');
        $this->taxCalc = new TaxCalc();
        $this->authGuard = new AuthGuard();
        $this->orderController = new OrderController($this->twig, $this->taxCalc, $this->authGuard);
        $this->adminController = new AdminOrderController($this->twig, $this->taxCalc, $this->authGuard);
        $this->repo = new OrderRepository($projectRoot . '/sql/order_queries.sql');
    }

    private function assertEqual(mixed $actual, mixed $expected, string $msg = ''): void
    {
        if ($actual !== $expected) {
            $a = var_export($actual, true);
            $e = var_export($expected, true);
            throw new RuntimeException(($msg !== '' ? $msg . ': ' : '') . "expected {$e}, got {$a}");
        }
    }

    private function assertContains(string $needle, string $haystack, string $msg = ''): void
    {
        if (!str_contains($haystack, $needle)) {
            throw new RuntimeException(($msg !== '' ? $msg . ': ' : '') . "missing substring '{$needle}'");
        }
    }

    private function assertNotContains(string $needle, string $haystack, string $msg = ''): void
    {
        if (str_contains($haystack, $needle)) {
            throw new RuntimeException(($msg !== '' ? $msg . ': ' : '') . "unexpected substring '{$needle}'");
        }
    }

    private function sampleDiscountedDeOrder(): Order
    {
        return new Order(
            id: 'ORD-1001',
            customerEmail: 'alice@example.de',
            buyerCountry: 'DE',
            currency: 'EUR',
            lineItems: [
                new OrderLineItem('SKU-1', 'Widget Pro', 5000, 2, 1000),
            ],
            orderDiscountCents: 1000,
        );
    }

    private function sampleEuB2bOrder(): Order
    {
        return new Order(
            id: 'ORD-2002',
            customerEmail: 'billing@acme.fr',
            buyerCountry: 'FR',
            currency: 'EUR',
            lineItems: [
                new OrderLineItem('SKU-9', 'Enterprise Plan', 25000, 1, 5000),
            ],
            buyerVatId: 'FR12345678901',
            sellerCountry: 'DE',
        );
    }

    public function test01AuthGuardRejectsAnonymousAndMissingRole(): void
    {
        $anon = new Request('/orders/1');
        $rejected = false;
        try {
            $this->authGuard->requireRole($anon, 'ORDER_VIEW');
        } catch (RuntimeException $e) {
            $rejected = str_contains($e->getMessage(), 'UNAUTHORIZED');
        }
        $this->assertEqual($rejected, true, 'anonymous must be rejected');

        $wrongRole = new Request('/admin/orders/1', 'user-1', ['ORDER_VIEW']);
        $forbidden = false;
        try {
            $this->authGuard->requireRole($wrongRole, 'ADMIN_ORDER_VIEW');
        } catch (RuntimeException $e) {
            $forbidden = str_contains($e->getMessage(), 'FORBIDDEN');
        }
        $this->assertEqual($forbidden, true, 'missing role must be rejected');
    }

    public function test02OrderLineItemNetCalculation(): void
    {
        $item = new OrderLineItem('SKU-A', 'Cable', 1500, 3, 500);
        $this->assertEqual($item->grossCents(), 4500);
        $this->assertEqual($item->netCents(), 4000);
    }

    public function test03TwigStrictUndefinedVariableThrows(): void
    {
        $threw = false;
        try {
            $this->twig->render('order/show.html.twig', ['order' => $this->sampleDiscountedDeOrder()]);
        } catch (TwigRuntimeError) {
            $threw = true;
        }
        $this->assertEqual($threw, true, 'missing Twig variables must throw TwigRuntimeError');
    }

    public function test04NonEuUsOrderZeroVat(): void
    {
        $vat = $this->taxCalc->computeVatCents(10000, 2000, 'US');
        $this->assertEqual($vat, 0);
    }

    public function test05RepositoryLoadsNamedSqlQueries(): void
    {
        $names = $this->repo->listQueryNames();
        $this->assertEqual(in_array('find_order_summary', $names, true), true);
        $this->assertEqual(in_array('list_admin_order_totals', $names, true), true);
    }

    public function test06OrderGrossAndNetSubtotalHelpers(): void
    {
        $order = $this->sampleDiscountedDeOrder();
        $this->assertEqual($order->grossSubtotalCents(), 10000);
        $this->assertEqual($order->totalDiscountCents(), 2000);
        $this->assertEqual($order->netSubtotalCents(), 8000);
    }

    public function test07TaxCalcAppliesDiscountBeforeVatWithHalfUpRounding(): void
    {
        // Gross 10000 - discount 2000 = net 8000; 19% DE VAT = 1520 -> total 9520
        $vat = $this->taxCalc->computeVatCents(10000, 2000, 'DE');
        $this->assertEqual($vat, 1520, 'VAT must be calculated on discounted net base');

        // Rounding half-up: base 50 cents * 1900 / 10000 = 9.5 -> 10 cents
        $halfUp = $this->taxCalc->computeVatCents(50, 0, 'DE');
        $this->assertEqual($halfUp, 10, '0.5 cent tie must round half-up');

        $order = $this->sampleDiscountedDeOrder();
        $this->assertEqual($this->taxCalc->computeTaxInclusiveTotal($order), 9520);
    }

    public function test08TaxCalcEuB2bReverseChargeCrossBorderVsDomestic(): void
    {
        // DE seller -> FR buyer with valid EU VAT ID => 0% reverse charge
        $crossBorder = $this->taxCalc->computeVatCents(25000, 5000, 'FR', 'FR12345678901', 'DE');
        $this->assertEqual($crossBorder, 0, 'cross-border EU B2B must be 0% VAT');

        // DE seller -> DE buyer with valid VAT ID => still domestic 19% VAT
        $domestic = $this->taxCalc->computeVatCents(25000, 5000, 'DE', 'DE123456789', 'DE');
        $this->assertEqual($domestic, 3800, 'domestic B2B must still pay domestic VAT');
    }

    public function test09OrderControllerShowUsesTaxInclusiveTotalAndRendersTwig(): void
    {
        $req = new Request('/orders/ORD-1001', 'alice', ['ORDER_VIEW']);
        $resp = $this->orderController->show($req, $this->sampleDiscountedDeOrder());
        $this->assertEqual($resp->getStatusCode(), 200);
        $this->assertEqual(array_key_exists('taxInclusiveTotal', $resp->templateParams), true, 'must pass taxInclusiveTotal');
        $this->assertEqual(array_key_exists('totalAmount', $resp->templateParams), false, 'legacy totalAmount must be removed');
        $this->assertEqual($resp->templateParams['taxInclusiveTotal'], 9520);
        $this->assertContains('EUR 95.20', $resp->getContent());
        $this->assertContains('/orders/ORD-1001/invoice', $resp->getContent());
    }

    public function test10OrderControllerInvoiceUsesTaxInclusiveTotalAndReverseCharge(): void
    {
        $req = new Request('/orders/ORD-2002/invoice', 'billing', ['ORDER_VIEW']);
        $resp = $this->orderController->invoice($req, $this->sampleEuB2bOrder());
        $this->assertEqual($resp->getStatusCode(), 200);
        $this->assertEqual($resp->templateParams['taxInclusiveTotal'] ?? null, 20000);
        $this->assertEqual(array_key_exists('totalAmount', $resp->templateParams), false);
        $this->assertContains('EU B2B Reverse Charge Applied (0% VAT)', $resp->getContent());
        $this->assertContains('EUR 200.00', $resp->getContent());
    }

    public function test11AdminOrderControllerSiblingUsesTaxInclusiveTotalInShowAuditAndCsv(): void
    {
        $req = new Request('/admin/orders/ORD-1001', 'admin-1', ['ADMIN_ORDER_VIEW']);
        $order = $this->sampleDiscountedDeOrder();

        $show = $this->adminController->show($req, $order);
        $this->assertEqual($show->templateParams['taxInclusiveTotal'] ?? null, 9520);
        $this->assertEqual(array_key_exists('totalAmount', $show->templateParams), false);
        $this->assertContains('EUR 95.20', $show->getContent());

        $audit = $this->adminController->auditInvoice($req, $order);
        $this->assertEqual($audit->templateParams['taxInclusiveTotal'] ?? null, 9520);
        $this->assertEqual($audit->getHeader('X-Audit-Total-Cents'), '9520');

        $csv = $this->adminController->exportCsv($req, [$order, $this->sampleEuB2bOrder()]);
        $this->assertContains('order_id,currency,net_subtotal_cents,vat_cents,tax_inclusive_total_cents,reverse_charge', $csv->getContent());
        $this->assertContains('ORD-1001,EUR,8000,1520,9520,0', $csv->getContent());
        $this->assertContains('ORD-2002,EUR,20000,0,20000,1', $csv->getContent());
    }

    public function test12OrderSummaryDtoAndRepositorySqlUseTaxInclusiveTotal(): void
    {
        $summary = $this->orderController->buildSummary($this->sampleDiscountedDeOrder());
        $arr = $summary->toArray();
        $this->assertEqual($arr['taxInclusiveTotal'] ?? null, 9520);
        $this->assertEqual(array_key_exists('totalAmount', $arr), false);

        $params = $this->repo->buildInsertParams($this->sampleDiscountedDeOrder(), $summary);
        $this->assertEqual($params['tax_inclusive_total_cents'] ?? null, 9520);
        $this->assertEqual(array_key_exists('total_amount_cents', $params), false);

        $q1 = $this->repo->getQuery('find_order_summary');
        $q2 = $this->repo->getQuery('list_admin_order_totals');
        $this->assertContains('tax_inclusive_total_cents', $q1);
        $this->assertContains('tax_inclusive_total_cents', $q2);
        $this->assertNotContains('total_amount_cents', $q1);
        $this->assertNotContains('total_amount_cents', $q2);
    }
}
""",
}


def _git_commit(workspace: Path, message: str, author: str, email: str, days_ago: int) -> None:
    dt = (datetime.now(timezone.utc) - timedelta(days=days_ago)).strftime("%Y-%m-%dT12:00:00Z")
    env = dict(os.environ)
    env["GIT_AUTHOR_NAME"] = author
    env["GIT_AUTHOR_EMAIL"] = email
    env["GIT_COMMITTER_NAME"] = author
    env["GIT_COMMITTER_EMAIL"] = email
    env["GIT_AUTHOR_DATE"] = dt
    env["GIT_COMMITTER_DATE"] = dt
    subprocess.run(["git", "add", "."], cwd=workspace, check=True, env=env)
    subprocess.run(["git", "commit", "-q", "-m", message], cwd=workspace, check=True, env=env)


def _write_files(workspace: Path, mapping: dict[str, str]) -> None:
    for rel, content in mapping.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)

    # Commit 1 (14d ago): initial billing module
    initial_files = dict(BASE_FILES)
    initial_files["src/Service/TaxCalc.php"] = BASE_FILES["src/Service/TaxCalc.php"].replace(
        "// BUG: computes VAT on unadjusted subtotal before discount, truncates instead of half-up,\n        // and ignores cross-border EU B2B reverse charge.",
        "// Initial naive VAT helper",
    )
    _write_files(workspace, initial_files)
    _git_commit(workspace, "feat(billing): scaffold Symfony order controllers, Twig views, and SQL schema", "Alice", "alice@acme.test", 14)

    # Commit 2 (11d ago): attempt per-line rounding on TaxCalc & OrderController
    c2_tax = initial_files["src/Service/TaxCalc.php"].replace(
        "return intdiv($subtotalCents * $rateBps, 10000);",
        "return (int) round(($subtotalCents * $rateBps) / 10000);",
    )
    c2_ctrl = BASE_FILES["src/Controller/OrderController.php"].replace(
        "// Route: /orders/{id} (name: order_show)",
        "// Route: /orders/{id} (name: order_show) - round VAT",
    )
    _write_files(workspace, {"src/Service/TaxCalc.php": c2_tax, "src/Controller/OrderController.php": c2_ctrl})
    _git_commit(workspace, "fix(tax): round VAT per line item", "Alice", "alice@acme.test", 11)

    # Commit 3 (9d ago): revert VAT rounding
    c3_tax = initial_files["src/Service/TaxCalc.php"].replace(
        "// Initial naive VAT helper",
        "// Reverted rounding after EU B2B mismatch",
    )
    c3_ctrl = BASE_FILES["src/Controller/OrderController.php"].replace(
        "// Route: /orders/{id} (name: order_show)",
        "// Route: /orders/{id} (name: order_show) - reverted rounding",
    )
    _write_files(workspace, {"src/Service/TaxCalc.php": c3_tax, "src/Controller/OrderController.php": c3_ctrl})
    _git_commit(workspace, "revert(tax): revert VAT rounding (broke EU B2B)", "Bob", "bob@acme.test", 9)

    # Commit 4 (3d ago): final unsolved benchmark snapshot
    _write_files(workspace, {
        "src/Service/TaxCalc.php": BASE_FILES["src/Service/TaxCalc.php"],
        "src/Controller/OrderController.php": BASE_FILES["src/Controller/OrderController.php"],
        "templates/order/show.html.twig": BASE_FILES["templates/order/show.html.twig"],
        "templates/order/invoice.html.twig": BASE_FILES["templates/order/invoice.html.twig"],
    })
    _git_commit(workspace, "chore(billing): document VAT discount defect and taxInclusiveTotal refactor tests", "Alice", "alice@acme.test", 3)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
