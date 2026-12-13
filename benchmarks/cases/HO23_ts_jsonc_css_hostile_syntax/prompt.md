# TypeScript, JSONC, CSS, and YAML Router & Theme Fixes

This repository implements a lightweight TypeScript HTTP status router, JSONC/YAML config loaders, and theme stylesheet validator running on Node.js (`node --test`).

## Requirements
1. Inspect `tsconfig.json`, `config/routes.jsonc`, `config/http_codes.yaml`, `styles/theme.css`, and `src/*.ts`.
2. Fix the following defects across the codebase:
   - `tsconfig.json` (keep JSONC comments and trailing commas valid): enable `"strict": true` (currently `false`).
   - `config/routes.jsonc` (JSONC with comments & trailing commas): add route `"/healthz": { "status": 200, "cacheControl": "no-store", }` and fix `"/metrics"` status from `503` to `200`.
   - `config/http_codes.yaml`: fix numeric key `503` retryable flag (`retryable: true`, currently `false`) and add numeric key `429` (`label: rate_limited`, `retryable: true`).
   - `styles/theme.css`: fix `--surface-bg` custom property from `#000000` to `#0f172a` and add `.badge-warn { color: #f59e0b; border-color: #d97706; }` while preserving existing `url(https://...)`, `url(data:...)`, and `@media (...)` rules.
   - `src/status_router.ts`: fix numeric-key handler map (`503` handler currently marks `retryable: false`, should be `true`; add `429` handler returning `{ status: 429, code: "rate_limited", retryable: true }`).
   - `src/rate_guard.ts`: fix off-by-one boundary (`count > limit` -> `count >= limit` when rejecting requests at or above limit).
   - `src/index.ts`: export `checkRateLimit` and `loadThemeTokens` at the end of `src/index.ts`.
3. Preserve all existing tests in `tests/router.test.ts` and add at least 3 new `node:test` cases covering JSONC trailing commas, CSS URL/custom-property parsing, and numeric-key status maps (`429`/`503`).
4. Ensure `node --test tests/*.test.ts` and `node --check` on all `.ts` files pass with zero errors.
