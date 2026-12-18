# TypeScript + HTML + JSON Webhook Gateway Refactor & Security Bugfix

This repository implements `hookgate`, a webhook delivery gateway and operator dashboard built with TypeScript (executed natively on Node.js), HTML templates (`templates/`), and JSON endpoint configuration (`config/endpoints.json`).

## Requirements
1. Inspect `config/endpoints.json`, `templates/*.html`, `src/**/*.ts`, and `tests/gateway.test.ts`.
2. Rename and propagate the legacy `deliveryState` property/template variable to `dispatchStatus` across **every** layer (leaving zero leftover `deliveryState` references in `src/`, `templates/`, and `tests/`):
   - `src/types.ts`: rename `DeliveryRecord.deliveryState` and `DeliveryViewModel.deliveryState` to `dispatchStatus`.
   - `src/controllers/webhook_controller.ts`: pass `dispatchStatus` in `renderDetail(...)` and return `dispatchStatus` in `jsonSummary(...)`.
   - `src/controllers/admin_controller.ts`: update sibling admin actions `renderAudit(...)` and `exportNdjson(...)` to use `dispatchStatus` and emit header `X-Dispatch-Status`.
   - `templates/delivery_detail.html` and `templates/admin_audit.html`: replace `{{ deliveryState }}` with `{{ dispatchStatus }}`.
3. Fix the security, routing, retry, and rendering defects:
   - `src/signer.ts`:
     - Compute HMAC-SHA256 hex digest over `${timestampSec}.${payload}` (not raw `payload`) in both `signPayload(...)` and `verifySignature(...)`.
     - Enforce replay window `Math.abs(nowSec - timestampSec) <= toleranceSec` (inclusive boundary) using `crypto.timingSafeEqual` on equal-length buffers.
   - `src/retry_policy.ts`:
     - `shouldRetryStatus(status)` must return `true` for `408`, `429`, and `500..599`, and `false` for all other codes (including `400`, `401`, `404`, `200`).
     - `computeRetryDelayMs(attempt, baseMs, maxMs)` must compute exponential backoff `Math.min(maxMs, baseMs * (2 ** Math.max(0, attempt - 1)))` for `attempt >= 1` (and `0` for `attempt <= 0`).
   - `src/template_renderer.ts`:
     - Escape `&`, `<`, `>`, `"`, `'` in interpolated `{{ key }}` values to prevent HTML/XSS injection.
     - Throw `TemplateVariableError` when a referenced `{{ key }}` is missing from `params` (currently silently renders empty string).
   - `src/router.ts` & `config/endpoints.json`:
     - Fix `matchEndpoint(path, endpoints)` so a configured path prefix `/hooks/order` matches `/hooks/order` or `/hooks/order/...` (segment boundary), NOT `/hooks/orders-archive`.
     - Fix `billing-events` in `config/endpoints.json` so `timeoutMs` is `5000` (currently `0`).
4. Preserve all 12 baseline tests in `tests/gateway.test.ts` and add at least **4 new `node:test` cases** covering:
   - replay window boundary (`nowSec - timestampSec === toleranceSec` vs `toleranceSec + 1`),
   - exponential retry delay capping at `maxMs` and `408`/`429`/`400` status classification,
   - HTML XSS escaping and missing template variable throwing `TemplateVariableError`,
   - segment-boundary route matching and sibling `AdminController` `dispatchStatus` parity.
5. Ensure `node --test tests/*.test.ts` passes 100% and every `.ts` file imports cleanly with zero syntax errors.
