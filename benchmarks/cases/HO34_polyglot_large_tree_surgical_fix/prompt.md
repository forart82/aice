# Fleet Platform — Surgical Cross-Service Bugfix

You are working in `fleet-platform`, a polyglot monorepo containing Python services, ES module packages, JSON schemas, and environment configuration across a wide directory layout.

## Scope of Defects
Only three targeted functions across three core modules require surgical fixes:

1. **Dispatch starvation aging (`services/dispatch/routing/priority_queue.py`)**
   - In `select_next_eligible`, effective priority must **increase** with queue wait time (`base_priority + age_bonus`), not decrease, and equal effective scores must break ties FIFO (earliest `enqueued_at_ms` first, then lexicographical `job_id` ascending).
   - Jobs whose `earliest_run_ms > now_ms` remain ineligible.

2. **Marginal tiered billing (`services/billing/pricing/tier_engine.py`)**
   - In `compute_tiered_charge`, charge quantity **marginally across brackets** (each unit is billed at the rate of the bracket it falls inside), rather than applying the highest reached bracket's unit price to the entire quantity.
   - Preserve integer minor-unit precision, exact bracket boundary semantics, and existing return structure.

3. **Webhook signature skew & constant-time comparison (`packages/gateway/signing/webhook_verify.mjs`)**
   - In `verifyWebhookSignature`, reject **both** stale and future-dated timestamps where `Math.abs(nowSec - tsSec) > maxSkewSec` (not just old timestamps).
   - Compare expected and provided hex HMAC-SHA256 digests using constant-time byte comparison (`crypto.timingSafeEqual`) after validating length/hex format, rather than `===`.

## Requirements
- Keep edits strictly scoped to `services/**`, `packages/**`, and `tests/**`.
- Do not modify unrelated services, packages, schemas, or config files.
- Preserve all existing public exports and visible baseline test names in `tests/test_platform.py` and `tests/test_webhook_verify.mjs`.
- Add **at least 4 new tests** across `tests/test_platform.py` and/or `tests/test_webhook_verify.mjs` covering edge cases (aging tie-breaks, bracket boundary spillover, future timestamp skew, malformed/length-mismatched signatures).
- Ensure:
  - `ruff check services tests` exits 0 with zero warnings.
  - `node --check packages/gateway/signing/webhook_verify.mjs` exits 0.
  - `python3 -m unittest discover -s tests -p "test_*.py"` passes.
  - `node tests/test_webhook_verify.mjs` passes.
