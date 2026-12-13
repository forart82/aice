#!/usr/bin/env python3
"""Materialize the HO23 TypeScript/JSONC/CSS/YAML hostile-syntax repo in argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "package.json": """{
  "name": "ui-theme-router",
  "version": "1.0.0",
  "type": "module",
  "scripts": {
    "test": "node --test tests/router.test.ts"
  }
}
""",
    "tsconfig.json": """{
  // JSONC tsconfig with comments and trailing commas
  "compilerOptions": {
    "target": "ES2023",
    "module": "NodeNext",
    "moduleResolution": "NodeNext",
    "strict": false,
    "noEmit": true,
    "allowImportingTsExtensions": true,
  },
  "include": [
    "src/**/*.ts",
    "tests/**/*.ts",
  ],
}
""",
    ".vscode/settings.json": """{
  // Editor defaults with JSONC trailing commas
  "editor.tabSize": 2,
  "files.trimTrailingWhitespace": true,
}
""",
    "config/routes.jsonc": """{
  // Public HTTP route policy table (trailing commas intentional)
  "/": {
    "status": 200,
    "cacheControl": "public, max-age=60",
  },
  "/metrics": {
    "status": 503,
    "cacheControl": "no-store",
  },
  "/missing": {
    "status": 404,
    "cacheControl": "no-cache",
  },
}
""",
    "config/http_codes.yaml": """# Numeric HTTP status policy definitions
200:
  label: ok
  retryable: true
404:
  label: not_found
  retryable: false
503:
  label: service_unavailable
  retryable: false
""",
    "styles/theme.css": """/* Core theme tokens with URL colons, data URIs, and custom properties */
:root {
  --surface-bg: #000000;
  --surface-fg: #f8fafc;
  --card-aspect: 16:9;
  --font-url: url(https://cdn.example.invalid/fonts/inter.woff2);
  --icon-sprite: url("data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'></svg>");
}

.card-shell {
  background-color: var(--surface-bg);
  color: var(--surface-fg);
  background-image: url(https://assets.example.invalid/bg/grid.png);
}

@media (min-width: 768px) {
  .card-shell {
    padding: 16px;
  }
}
""",
    "src/jsonc_loader.ts": """import fs from "node:fs";

export function stripJsonc(raw: string): string {
  let out = "";
  let inStr = false;
  let escaped = false;
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    const next = i + 1 < raw.length ? raw[i + 1] : "";
    if (inStr) {
      out += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\\\") {
        escaped = true;
      } else if (ch === '"') {
        inStr = false;
      }
      continue;
    }
    if (ch === '"') {
      inStr = true;
      out += ch;
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < raw.length && raw[i] !== "\\n") {
        i += 1;
      }
      out += "\\n";
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < raw.length && !(raw[i] === "*" && raw[i + 1] === "/")) {
        i += 1;
      }
      i += 1;
      continue;
    }
    out += ch;
  }

  // Remove trailing commas outside strings
  let cleaned = "";
  inStr = false;
  escaped = false;
  for (let i = 0; i < out.length; i += 1) {
    const ch = out[i];
    if (inStr) {
      cleaned += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\\\") {
        escaped = true;
      } else if (ch === '"') {
        inStr = false;
      }
      continue;
    }
    if (ch === '"') {
      inStr = true;
      cleaned += ch;
      continue;
    }
    if (ch === ",") {
      let j = i + 1;
      while (j < out.length && /\\s/.test(out[j])) {
        j += 1;
      }
      if (j < out.length && (out[j] === "}" || out[j] === "]")) {
        continue;
      }
    }
    cleaned += ch;
  }
  return cleaned;
}

export function loadJsoncFile<T>(filePath: string): T {
  const raw = fs.readFileSync(filePath, "utf-8");
  return JSON.parse(stripJsonc(raw)) as T;
}
""",
    "src/yaml_status_loader.ts": """import fs from "node:fs";

export interface HttpCodePolicy {
  label: string;
  retryable: boolean;
}

export function parseHttpCodesYaml(raw: string): Record<number, HttpCodePolicy> {
  const result: Record<number, HttpCodePolicy> = {};
  let currentCode: number | null = null;

  for (const rawLine of raw.split(/\\r?\\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) {
      continue;
    }
    const topMatch = /^(\\d+):\\s*$/.exec(rawLine);
    if (topMatch) {
      currentCode = Number(topMatch[1]);
      result[currentCode] = { label: "", retryable: false };
      continue;
    }
    if (currentCode !== null) {
      const kv = /^\\s+([a-zA-Z0-9_]+):\\s*(.+?)\\s*$/.exec(rawLine);
      if (kv) {
        const key = kv[1];
        const val = kv[2];
        if (key === "label") {
          result[currentCode].label = val;
        } else if (key === "retryable") {
          result[currentCode].retryable = val === "true";
        }
      }
    }
  }
  return result;
}

export function loadHttpCodesYamlFile(filePath: string): Record<number, HttpCodePolicy> {
  return parseHttpCodesYaml(fs.readFileSync(filePath, "utf-8"));
}
""",
    "src/theme_parser.ts": """import fs from "node:fs";

export interface ThemeTokens {
  variables: Record<string, string>;
  classes: string[];
}

export function parseCssTheme(raw: string): ThemeTokens {
  const variables: Record<string, string> = {};
  const classes: string[] = [];

  for (const m of raw.matchAll(/(--[a-zA-Z0-9_-]+)\\s*:\\s*([^;]+);/g)) {
    variables[m[1]] = m[2].trim();
  }
  for (const m of raw.matchAll(/\\.([a-zA-Z0-9_-]+)\\s*\\{/g)) {
    classes.push(m[1]);
  }
  return { variables, classes };
}

export function loadThemeTokens(filePath: string): ThemeTokens {
  return parseCssTheme(fs.readFileSync(filePath, "utf-8"));
}
""",
    "src/status_router.ts": """export interface RouteContext {
  path: string;
  method: string;
}

export interface StatusDecision {
  status: number;
  code: string;
  retryable: boolean;
}

type StatusHandler = (ctx: RouteContext) => StatusDecision;

const STATUS_HANDLERS: Record<number, StatusHandler> = {
  200: (_ctx) => ({ status: 200, code: "ok", retryable: true }),
  404: (_ctx) => ({ status: 404, code: "not_found", retryable: false }),
  503: (_ctx) => ({ status: 503, code: "service_unavailable", retryable: false }),
};

export function dispatchStatus(code: number, ctx: RouteContext): StatusDecision {
  const handler = STATUS_HANDLERS[code];
  if (!handler) {
    return { status: code, code: "unhandled", retryable: false };
  }
  return handler(ctx);
}

export function listRegisteredStatusCodes(): number[] {
  return Object.keys(STATUS_HANDLERS).map(Number).sort((a, b) => a - b);
}
""",
    "src/rate_guard.ts": """export interface RateDecision {
  allowed: boolean;
  remaining: number;
}

export function checkRateLimit(currentCount: number, limit: number): RateDecision {
  if (limit <= 0) {
    return { allowed: false, remaining: 0 };
  }
  // Intentional bug: off-by-one allows currentCount === limit
  if (currentCount > limit) {
    return { allowed: false, remaining: 0 };
  }
  return { allowed: true, remaining: Math.max(0, limit - currentCount - 1) };
}
""",
    "src/index.ts": """export { loadJsoncFile, stripJsonc } from "./jsonc_loader.ts";
export { loadHttpCodesYamlFile, parseHttpCodesYaml } from "./yaml_status_loader.ts";
export { dispatchStatus, listRegisteredStatusCodes } from "./status_router.ts";
export { parseCssTheme } from "./theme_parser.ts";
""",
    "tests/router.test.ts": """import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  dispatchStatus,
  loadHttpCodesYamlFile,
  loadJsoncFile,
  parseCssTheme,
} from "../src/index.ts";
import { checkRateLimit } from "../src/rate_guard.ts";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("tsconfig.json parses cleanly with strict=true", () => {
  const cfg = loadJsoncFile<{ compilerOptions: { strict: boolean } }>(
    path.join(ROOT, "tsconfig.json"),
  );
  assert.equal(cfg.compilerOptions.strict, true);
});

test("routes.jsonc includes /healthz and healthy /metrics", () => {
  const routes = loadJsoncFile<Record<string, { status: number }>>(
    path.join(ROOT, "config", "routes.jsonc"),
  );
  assert.equal(routes["/healthz"]?.status, 200);
  assert.equal(routes["/metrics"]?.status, 200);
});

test("http_codes.yaml parses numeric keys including 429 and retryable 503", () => {
  const codes = loadHttpCodesYamlFile(path.join(ROOT, "config", "http_codes.yaml"));
  assert.equal(codes[200]?.label, "ok");
  assert.equal(codes[503]?.retryable, true);
  assert.equal(codes[429]?.label, "rate_limited");
  assert.equal(codes[429]?.retryable, true);
});

test("status router dispatches 429 and retryable 503", () => {
  const r503 = dispatchStatus(503, { path: "/api", method: "GET" });
  assert.equal(r503.retryable, true);
  const r429 = dispatchStatus(429, { path: "/api", method: "GET" });
  assert.equal(r429.code, "rate_limited");
  assert.equal(r429.retryable, true);
});

test("rate guard rejects when currentCount equals limit", () => {
  assert.equal(checkRateLimit(5, 5).allowed, false);
  assert.equal(checkRateLimit(4, 5).allowed, true);
  assert.equal(checkRateLimit(4, 5).remaining, 0);
});

test("theme parser preserves urls and badge-warn class", () => {
  const tokens = parseCssTheme(`
    :root { --surface-bg: #0f172a; --font-url: url(https://cdn.example.invalid/f.woff2); }
    .badge-warn { color: #f59e0b; border-color: #d97706; }
  `);
  assert.equal(tokens.variables["--surface-bg"], "#0f172a");
  assert.ok(tokens.classes.includes("badge-warn"));
});
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
