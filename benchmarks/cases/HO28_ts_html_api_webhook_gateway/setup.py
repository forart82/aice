#!/usr/bin/env python3
"""Setup script for HO28_ts_html_api_webhook_gateway: TypeScript + HTML + JSON webhook gateway."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """node_modules/
dist/
*.log
""",
    "package.json": """{
  "name": "hookgate",
  "version": "1.4.0",
  "type": "module",
  "scripts": {
    "test": "node --test tests/gateway.test.ts"
  }
}
""",
    "README.md": """# hookgate — Webhook Delivery Gateway & Operator Dashboard

Node.js native TypeScript webhook ingress signer, endpoint router, retry planner, HTML template renderer, and operator controllers.

## Layout
- `config/endpoints.json` — Registered webhook target endpoints.
- `templates/delivery_detail.html` & `templates/admin_audit.html` — Operator HTML views.
- `src/` — Types, HMAC signer, router, retry policy, HTML renderer, and controllers.
- `tests/gateway.test.ts` — Node test suite (`node --test tests/gateway.test.ts`).
""",
    "config/endpoints.json": """{
  "endpoints": [
    {
      "id": "order-events",
      "pathPrefix": "/hooks/order",
      "targetUrl": "https://orders.internal/webhook",
      "timeoutMs": 3000,
      "maxAttempts": 5,
      "enabled": true
    },
    {
      "id": "orders-archive",
      "pathPrefix": "/hooks/orders-archive",
      "targetUrl": "https://archive.internal/webhook",
      "timeoutMs": 8000,
      "maxAttempts": 3,
      "enabled": true
    },
    {
      "id": "billing-events",
      "pathPrefix": "/hooks/billing",
      "targetUrl": "https://billing.internal/webhook",
      "timeoutMs": 0,
      "maxAttempts": 6,
      "enabled": true
    }
  ]
}
""",
    "templates/delivery_detail.html": """<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Delivery {{ id }}</title></head>
<body>
  <article data-delivery-id="{{ id }}">
    <h1>Webhook Delivery {{ id }}</h1>
    <p class="endpoint">Endpoint: {{ endpointId }}</p>
    <p class="status">Status: {{ deliveryState }}</p>
    <p class="attempts">Attempts: {{ attempts }}</p>
    <p class="summary">Message: {{ summary }}</p>
  </article>
</body>
</html>
""",
    "templates/admin_audit.html": """<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Admin Audit {{ id }}</title></head>
<body>
  <section class="audit-card" data-actor="{{ actor }}">
    <h2>Audit View — {{ id }}</h2>
    <dl>
      <dt>Endpoint</dt><dd>{{ endpointId }}</dd>
      <dt>Status</dt><dd>{{ deliveryState }}</dd>
      <dt>HTTP Code</dt><dd>{{ lastHttpStatus }}</dd>
      <dt>Next Retry (ms)</dt><dd>{{ nextRetryMs }}</dd>
    </dl>
  </section>
</body>
</html>
""",
    "src/types.ts": """export type DispatchStatus = "queued" | "delivered" | "retrying" | "dead_letter";

export interface EndpointConfig {
  id: string;
  pathPrefix: string;
  targetUrl: string;
  timeoutMs: number;
  maxAttempts: number;
  enabled: boolean;
}

export interface DeliveryRecord {
  id: string;
  endpointId: string;
  deliveryState: DispatchStatus;
  attempts: number;
  lastHttpStatus: number;
  summary: string;
  createdAtSec: number;
}

export interface DeliveryViewModel {
  id: string;
  endpointId: string;
  deliveryState: DispatchStatus;
  attempts: number;
  lastHttpStatus: number;
  nextRetryMs: number;
}

export interface HttpResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
}
""",
    "src/signer.ts": """import crypto from "node:crypto";

export interface SignatureCheckResult {
  valid: boolean;
  reason: "ok" | "expired_timestamp" | "invalid_signature" | "malformed_header";
}

export function signPayload(secret: string, timestampSec: number, payload: string): string {
  // BUG: signs raw payload without timestamp prefix `${timestampSec}.${payload}`
  return crypto.createHmac("sha256", secret).update(payload, "utf8").digest("hex");
}

export function verifySignature(
  secret: string,
  timestampSec: number,
  payload: string,
  providedHex: string,
  nowSec: number,
  toleranceSec: number = 300,
): SignatureCheckResult {
  if (!providedHex || !/^[0-9a-fA-F]{64}$/.test(providedHex)) {
    return { valid: false, reason: "malformed_header" };
  }
  // BUG: strict `<` rejects valid boundary when Math.abs(nowSec - timestampSec) === toleranceSec
  if (Math.abs(nowSec - timestampSec) >= toleranceSec) {
    return { valid: false, reason: "expired_timestamp" };
  }

  const expectedHex = signPayload(secret, timestampSec, payload);
  const expectedBuf = Buffer.from(expectedHex, "hex");
  const providedBuf = Buffer.from(providedHex.toLowerCase(), "hex");
  if (expectedBuf.length !== providedBuf.length) {
    return { valid: false, reason: "invalid_signature" };
  }
  const ok = crypto.timingSafeEqual(expectedBuf, providedBuf);
  return ok ? { valid: true, reason: "ok" } : { valid: false, reason: "invalid_signature" };
}
""",
    "src/retry_policy.ts": """export function shouldRetryStatus(status: number): boolean {
  // BUG: marks 400 as retryable and omits 408 and 429
  if (status === 400) {
    return true;
  }
  return status >= 500 && status <= 599;
}

export function computeRetryDelayMs(
  attempt: number,
  baseMs: number = 500,
  maxMs: number = 30_000,
): number {
  if (attempt <= 0) {
    return 0;
  }
  // BUG: linear backoff instead of exponential baseMs * 2^(attempt - 1)
  const delay = baseMs * attempt;
  return Math.min(maxMs, delay);
}

export function planNextRetryMs(
  lastHttpStatus: number,
  attempt: number,
  maxAttempts: number,
  baseMs: number = 500,
  maxMs: number = 30_000,
): number {
  if (attempt >= maxAttempts || !shouldRetryStatus(lastHttpStatus)) {
    return 0;
  }
  return computeRetryDelayMs(attempt, baseMs, maxMs);
}
""",
    "src/router.ts": """import fs from "node:fs";
import type { EndpointConfig } from "./types.ts";

export function loadEndpointsConfig(configPath: string): EndpointConfig[] {
  const raw = fs.readFileSync(configPath, "utf8");
  const parsed = JSON.parse(raw) as { endpoints?: EndpointConfig[] };
  if (!Array.isArray(parsed.endpoints)) {
    throw new Error("Invalid endpoints.json: missing endpoints array");
  }
  return parsed.endpoints;
}

export function matchEndpoint(
  requestPath: string,
  endpoints: EndpointConfig[],
): EndpointConfig | null {
  const normalized = requestPath.trim();
  for (const ep of endpoints) {
    if (!ep.enabled) {
      continue;
    }
    const prefix = ep.pathPrefix.replace(/\\/+$/, "");
    // BUG: raw startsWith matches '/hooks/orders-archive' against '/hooks/order'
    if (normalized.startsWith(prefix)) {
      return ep;
    }
  }
  return null;
}
""",
    "src/template_renderer.ts": """import fs from "node:fs";
import path from "node:path";

export class TemplateVariableError extends Error {
  readonly variableName: string;

  constructor(variableName: string, templateName: string) {
    super(`Missing template variable '${variableName}' in '${templateName}'`);
    this.name = "TemplateVariableError";
    this.variableName = variableName;
  }
}

export function escapeHtml(value: string): string {
  // BUG: does not escape HTML special characters (&, <, >, ", ')
  return value;
}

export class TemplateRenderer {
  private readonly templatesDir: string;

  constructor(templatesDir: string) {
    this.templatesDir = templatesDir;
  }

  render(templateName: string, params: Record<string, string | number>): string {
    const filePath = path.join(this.templatesDir, templateName);
    const source = fs.readFileSync(filePath, "utf8");
    return source.replace(/\\{\\{\\s*([a-zA-Z0-9_]+)\\s*\\}\\}/g, (_match, key: string) => {
      // BUG: silently renders empty string instead of throwing TemplateVariableError
      if (!(key in params) || params[key] === undefined) {
        return "";
      }
      return escapeHtml(String(params[key]));
    });
  }
}
""",
    "src/controllers/webhook_controller.ts": """import { planNextRetryMs } from "../retry_policy.ts";
import type { TemplateRenderer } from "../template_renderer.ts";
import type { DeliveryRecord, DeliveryViewModel, EndpointConfig, HttpResponse } from "../types.ts";

export class WebhookController {
  private readonly renderer: TemplateRenderer;

  constructor(renderer: TemplateRenderer) {
    this.renderer = renderer;
  }

  buildViewModel(record: DeliveryRecord, endpoint: EndpointConfig): DeliveryViewModel {
    const nextRetryMs = planNextRetryMs(
      record.lastHttpStatus,
      record.attempts,
      endpoint.maxAttempts,
    );
    return {
      id: record.id,
      endpointId: record.endpointId,
      deliveryState: record.deliveryState,
      attempts: record.attempts,
      lastHttpStatus: record.lastHttpStatus,
      nextRetryMs,
    };
  }

  renderDetail(record: DeliveryRecord): HttpResponse {
    const html = this.renderer.render("delivery_detail.html", {
      id: record.id,
      endpointId: record.endpointId,
      deliveryState: record.deliveryState,
      attempts: record.attempts,
      summary: record.summary,
    });
    return {
      status: 200,
      headers: { "Content-Type": "text/html; charset=utf-8" },
      body: html,
    };
  }

  jsonSummary(record: DeliveryRecord, endpoint: EndpointConfig): HttpResponse {
    const vm = this.buildViewModel(record, endpoint);
    return {
      status: 200,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(vm),
    };
  }
}
""",
    "src/controllers/admin_controller.ts": """import { planNextRetryMs } from "../retry_policy.ts";
import type { TemplateRenderer } from "../template_renderer.ts";
import type { DeliveryRecord, EndpointConfig, HttpResponse } from "../types.ts";

export class AdminController {
  private readonly renderer: TemplateRenderer;

  constructor(renderer: TemplateRenderer) {
    this.renderer = renderer;
  }

  renderAudit(actor: string, record: DeliveryRecord, endpoint: EndpointConfig): HttpResponse {
    const nextRetryMs = planNextRetryMs(
      record.lastHttpStatus,
      record.attempts,
      endpoint.maxAttempts,
    );
    const html = this.renderer.render("admin_audit.html", {
      actor,
      id: record.id,
      endpointId: record.endpointId,
      deliveryState: record.deliveryState,
      lastHttpStatus: record.lastHttpStatus,
      nextRetryMs,
    });
    return {
      status: 200,
      headers: {
        "Content-Type": "text/html; charset=utf-8",
        "X-Delivery-State": record.deliveryState,
      },
      body: html,
    };
  }

  exportNdjson(records: DeliveryRecord[]): HttpResponse {
    const lines = records.map((r) =>
      JSON.stringify({
        id: r.id,
        endpointId: r.endpointId,
        deliveryState: r.deliveryState,
        attempts: r.attempts,
        lastHttpStatus: r.lastHttpStatus,
      }),
    );
    return {
      status: 200,
      headers: { "Content-Type": "application/x-ndjson" },
      body: lines.join("\\n") + (lines.length > 0 ? "\\n" : ""),
    };
  }
}
""",
    "src/index.ts": """export { AdminController } from "./controllers/admin_controller.ts";
export { WebhookController } from "./controllers/webhook_controller.ts";
export { computeRetryDelayMs, planNextRetryMs, shouldRetryStatus } from "./retry_policy.ts";
export { loadEndpointsConfig, matchEndpoint } from "./router.ts";
export { signPayload, verifySignature } from "./signer.ts";
export { escapeHtml, TemplateRenderer, TemplateVariableError } from "./template_renderer.ts";
export type {
  DeliveryRecord,
  DeliveryViewModel,
  DispatchStatus,
  EndpointConfig,
  HttpResponse,
} from "./types.ts";
""",
    "tests/gateway.test.ts": """import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  AdminController,
  computeRetryDelayMs,
  escapeHtml,
  loadEndpointsConfig,
  matchEndpoint,
  planNextRetryMs,
  shouldRetryStatus,
  signPayload,
  TemplateRenderer,
  TemplateVariableError,
  verifySignature,
  WebhookController,
} from "../src/index.ts";
import type { DeliveryRecord } from "../src/index.ts";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const ENDPOINTS = loadEndpointsConfig(path.join(ROOT, "config", "endpoints.json"));
const RENDERER = new TemplateRenderer(path.join(ROOT, "templates"));
const WEBHOOK_CTRL = new WebhookController(RENDERER);
const ADMIN_CTRL = new AdminController(RENDERER);

function sampleRecord(overrides: Partial<DeliveryRecord> = {}): DeliveryRecord {
  return {
    id: "del-1001",
    endpointId: "order-events",
    dispatchStatus: "retrying",
    attempts: 3,
    lastHttpStatus: 429,
    summary: "Rate limited by upstream",
    createdAtSec: 1_700_000_000,
    ...overrides,
  };
}

test("01_endpoints_config_loads_and_billing_timeout_is_5000", () => {
  assert.equal(ENDPOINTS.length, 3);
  const billing = ENDPOINTS.find((e) => e.id === "billing-events");
  assert.ok(billing);
  assert.equal(billing.timeoutMs, 5000);
});

test("02_router_matches_exact_and_subpath_without_prefix_collision", () => {
  const order = matchEndpoint("/hooks/order/created", ENDPOINTS);
  assert.equal(order?.id, "order-events");
  const archive = matchEndpoint("/hooks/orders-archive/2026", ENDPOINTS);
  assert.equal(archive?.id, "orders-archive");
});

test("03_signer_binds_timestamp_to_hmac_digest", () => {
  const sig1 = signPayload("top-secret", 1000, '{"ok":true}');
  const sig2 = signPayload("top-secret", 1001, '{"ok":true}');
  assert.notEqual(sig1, sig2);
  const check = verifySignature("top-secret", 1000, '{"ok":true}', sig1, 1200, 300);
  assert.equal(check.valid, true);
  assert.equal(check.reason, "ok");
});

test("04_signer_rejects_expired_and_allows_exact_tolerance_boundary", () => {
  const sig = signPayload("sec", 1000, "body");
  assert.equal(verifySignature("sec", 1000, "body", sig, 1300, 300).valid, true);
  const expired = verifySignature("sec", 1000, "body", sig, 1301, 300);
  assert.equal(expired.valid, false);
  assert.equal(expired.reason, "expired_timestamp");
});

test("05_signer_rejects_malformed_and_wrong_signature", () => {
  assert.equal(verifySignature("sec", 1000, "body", "not-hex", 1000).reason, "malformed_header");
  const bad = "a".repeat(64);
  assert.equal(verifySignature("sec", 1000, "body", bad, 1000).reason, "invalid_signature");
});

test("06_retry_policy_classifies_408_429_5xx_only", () => {
  assert.equal(shouldRetryStatus(408), true);
  assert.equal(shouldRetryStatus(429), true);
  assert.equal(shouldRetryStatus(503), true);
  assert.equal(shouldRetryStatus(400), false);
  assert.equal(shouldRetryStatus(404), false);
  assert.equal(shouldRetryStatus(200), false);
});

test("07_retry_policy_exponential_backoff_and_cap", () => {
  assert.equal(computeRetryDelayMs(0, 500, 10_000), 0);
  assert.equal(computeRetryDelayMs(1, 500, 10_000), 500);
  assert.equal(computeRetryDelayMs(3, 500, 10_000), 2000);
  assert.equal(computeRetryDelayMs(6, 500, 10_000), 10_000);
});

test("08_template_renderer_escapes_html_entities", () => {
  assert.equal(escapeHtml(`<script>alert("x" & 'y')</script>`), "&lt;script&gt;alert(&quot;x&quot; &amp; &#39;y&#39;)&lt;/script&gt;");
});

test("09_template_renderer_throws_on_missing_variable", () => {
  assert.throws(
    () => RENDERER.render("delivery_detail.html", { id: "d1" }),
    (err: unknown) => err instanceof TemplateVariableError,
  );
});

test("10_webhook_controller_detail_and_summary_use_dispatchStatus", () => {
  const rec = sampleRecord({ summary: "<b>bad</b>" });
  const detail = WEBHOOK_CTRL.renderDetail(rec);
  assert.ok(detail.body.includes("Status: retrying"));
  assert.ok(detail.body.includes("&lt;b&gt;bad&lt;/b&gt;"));

  const sum = JSON.parse(WEBHOOK_CTRL.jsonSummary(rec, ENDPOINTS[0]).body);
  assert.equal(sum.dispatchStatus, "retrying");
  assert.equal("deliveryState" in sum, false);
  assert.equal(sum.nextRetryMs, 2000);
});

test("11_admin_controller_audit_and_ndjson_use_dispatchStatus", () => {
  const rec = sampleRecord({ dispatchStatus: "dead_letter", attempts: 5, lastHttpStatus: 502 });
  const audit = ADMIN_CTRL.renderAudit("ops-admin", rec, ENDPOINTS[0]);
  assert.equal(audit.headers["X-Dispatch-Status"], "dead_letter");
  assert.ok(audit.body.includes("<dd>dead_letter</dd>"));
  assert.ok(audit.body.includes("<dd>0</dd>"));

  const ndjson = ADMIN_CTRL.exportNdjson([rec]).body.trim();
  const parsed = JSON.parse(ndjson);
  assert.equal(parsed.dispatchStatus, "dead_letter");
  assert.equal("deliveryState" in parsed, false);
});

test("12_plan_next_retry_stops_at_max_attempts", () => {
  assert.equal(planNextRetryMs(503, 5, 5, 500, 30_000), 0);
  assert.equal(planNextRetryMs(503, 4, 5, 500, 30_000), 4000);
});
""",
}


def _write_files(workspace: Path, mapping: dict[str, str]) -> None:
    for rel, content in mapping.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")


def _git_commit(workspace: Path, message: str, author: str, email: str, iso_date: str) -> None:
    env = dict(os.environ)
    env["GIT_AUTHOR_NAME"] = author
    env["GIT_AUTHOR_EMAIL"] = email
    env["GIT_COMMITTER_NAME"] = author
    env["GIT_COMMITTER_EMAIL"] = email
    env["GIT_AUTHOR_DATE"] = iso_date
    env["GIT_COMMITTER_DATE"] = iso_date
    subprocess.run(["git", "add", "."], cwd=workspace, check=True, env=env)
    subprocess.run(["git", "commit", "-q", "-m", message], cwd=workspace, check=True, env=env)


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)

    # Commit 1: config, types, and core signer/router
    c1 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            ".gitignore",
            "package.json",
            "README.md",
            "config/endpoints.json",
            "src/types.ts",
            "src/signer.ts",
            "src/router.ts",
        )
    }
    _write_files(workspace, c1)
    _git_commit(
        workspace,
        "feat(hookgate): scaffold endpoint config, types, HMAC signer, and router",
        "Nadia Okafor",
        "nadia@hookgate.local",
        "2026-09-01T11:00:00Z",
    )

    # Commit 2: retry policy, template renderer, and HTML views
    c2 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            "src/retry_policy.ts",
            "src/template_renderer.ts",
            "templates/delivery_detail.html",
            "templates/admin_audit.html",
        )
    }
    _write_files(workspace, c2)
    _git_commit(
        workspace,
        "feat(hookgate): add retry policy and HTML operator templates",
        "Liam Brooks",
        "liam@hookgate.local",
        "2026-09-04T15:10:00Z",
    )

    # Commit 3: controllers and barrel exports
    c3 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (
            "src/controllers/webhook_controller.ts",
            "src/controllers/admin_controller.ts",
            "src/index.ts",
        )
    }
    _write_files(workspace, c3)
    _git_commit(
        workspace,
        "feat(hookgate): implement WebhookController and sibling AdminController",
        "Nadia Okafor",
        "nadia@hookgate.local",
        "2026-09-07T09:20:00Z",
    )

    # Commit 4: baseline regression tests
    _write_files(workspace, {"tests/gateway.test.ts": BASE_FILES["tests/gateway.test.ts"]})
    _git_commit(
        workspace,
        "test(hookgate): add dispatchStatus refactor and security regression suite",
        "Liam Brooks",
        "liam@hookgate.local",
        "2026-09-10T17:45:00Z",
    )


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
