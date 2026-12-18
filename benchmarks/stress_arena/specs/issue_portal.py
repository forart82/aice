"""Rosetta Spec C: Polyglot Web Issue Portal (`issue_portal`, Step 21_01)."""
from __future__ import annotations

from benchmarks.stress_arena.matrix import TargetDef

SPEC_ID = "issue_portal"
TITLE = "Polyglot Web Issue Portal"
KIND = "http"
MIN_FILES = 10
MIN_LOC = 550
REQUIRED_MANIFEST_FIELDS = ("spec", "target", "kind", "build_cmd", "run_cmd", "health_path")


def _bundle_architecture_notes(target: TargetDef) -> str:
    tid = target.target_id
    if tid == "ts_tsx_bun":
        return (
            "- **Stack**: Bun built-in `Bun.serve`, `bun:sqlite` (persisting `$DATA_DIR/portal.sqlite`), "
            "TypeScript modules (`src/*.ts`), real `.tsx` SSR view components (`src/views/*.tsx`) using a tiny local "
            "custom JSX factory (`src/jsx.ts` + `tsconfig.json` `\"jsx\": \"react\", \"jsxFactory\": \"h\"` so ZERO "
            "`npm install` / `node_modules` are needed!), `public/static/style.css`, `db/schema.sql`, and `config/portal.yaml`.\n"
            "- **Manifest**: `\"build_cmd\": []`, `\"run_cmd\": [\"bun\", \"run\", \"src/server.ts\"]`.\n"
        )
    if tid == "php_twig_web":
        return (
            "- **Stack**: PHP 8 built-in web server + modular PHP classes (`src/*.php`), real `.twig` templates "
            "(`templates/layout.html.twig`, `templates/index.html.twig`, `templates/partials/issue_row.html.twig`) "
            "rendered by a compact pure-PHP Twig template engine (`src/TwigRenderer.php`), `public/static/style.css`, "
            "`db/schema.sql`, and `config/portal.yaml`.\n"
            "- **Persistence**: Do NOT assume `pdo_sqlite`/`sqlite3` PHP extensions are installed! Persist state "
            "atomically as JSON in `$DATA_DIR/portal_state.json` using `flock` + temp-file rename.\n"
            "- **Launcher**: Create `bin/serve.sh` (`#!/usr/bin/env bash\\nexec php -S \"127.0.0.1:${PORT}\" -t public public/router.php`) "
            "and set `\"build_cmd\": []`, `\"run_cmd\": [\"bash\", \"bin/serve.sh\"]` so `PORT` and `DATA_DIR` env vars work cleanly without shell interpolation in `run_cmd`.\n"
        )
    if tid == "python_web_sql":
        return (
            "- **Stack**: Python 3 stdlib `http.server.ThreadingHTTPServer`, `sqlite3` (persisting `$DATA_DIR/portal.sqlite` "
            "initialized from `db/schema.sql`), modular Python packages (`src/*.py`), external HTML templates (`templates/*.html`), "
            "`static/style.css`, and `config/portal.yaml` (parsed via stdlib without PyYAML).\n"
            "- **Manifest**: `\"build_cmd\": []`, `\"run_cmd\": [\"python3\", \"src/server.py\"]`.\n"
        )
    if tid == "php_symfony_twig":
        return (
            "- **Stack**: Symfony-layout PHP (`src/Controller/`, `src/Service/`, `src/Repository/`), `.twig` templates "
            "(`templates/*.html.twig`), `public/static/style.css`, `db/schema.sql`, `config/portal.yaml`.\n"
            "- **Offline rule**: Do NOT run online `composer install`; use local PSR-4 autoloading and atomic JSON persistence in `$DATA_DIR`, "
            "launched via `bin/serve.sh` (`exec php -S \"127.0.0.1:${PORT}\" -t public public/router.php`).\n"
        )
    if tid == "php_symfony_vue":
        return (
            "- **Stack**: Symfony-layout PHP backend (`src/Controller/`, `src/Service/`, `src/Repository/`), real `.vue` Single-File "
            "Components (`assets/components/PortalApp.vue`, `assets/components/IssueCard.vue` with valid `<template>`, `<script lang=\"ts\">`, "
            "and `<style>`), `.scss` source stylesheets (`assets/styles/portal.scss`) + served CSS (`public/static/style.css`), "
            "`config/portal.yaml`, and `db/schema.sql`.\n"
            "- **Note**: `.vue` probes AICE's Step-20 SFC `SyntaxFirewall` + outline; `.scss` probes PlainText handling.\n"
            "- **Offline rule**: Do NOT run online `composer install` or `npm install`; serve SSR HTML + static assets via `bin/serve.sh` "
            "(`exec php -S \"127.0.0.1:${PORT}\" -t public public/router.php`) with atomic JSON persistence in `$DATA_DIR`.\n"
        )
    if tid == "java_spring_web":
        return (
            "- **Stack**: Java stdlib `com.sun.net.httpserver.HttpServer` structured cleanly into controller/service/repository packages "
            "(`src/main/java/...`), external `templates/*.html`, `static/style.css`, `db/schema.sql`, `config/portal.yaml`, and offline `pom.xml`/`build.gradle`.\n"
            "- **Offline rule**: ZERO remote Maven/Gradle artifact downloads; persist state atomically in `$DATA_DIR`.\n"
        )
    return f"- **Build hint**: {target.build_hint}\n"


def build_phase1_prompt(target: TargetDef) -> str:
    """Render the dense Phase 1 prompt for the `issue_portal` HTTP web bundle spec."""
    ast_exts = ", ".join(target.expected_ast_exts) or "(target native extensions)"
    sfc_note = (
        f" SFC firewall extensions: {', '.join(target.expected_sfc_firewall_exts)}."
        if target.expected_sfc_firewall_exts
        else ""
    )
    pt_note = (
        f" PlainText extensions: {', '.join(target.expected_plain_text_exts)}."
        if target.expected_plain_text_exts
        else ""
    )
    bundle_notes = _bundle_architecture_notes(target)
    return f"""# Polyglot Stress Arena — Phase 1: Polyglot Web Issue Portal (`issue_portal`)

Build a production-grade, multi-file **{target.display_name}** (`target_id: {target.target_id}`) HTTP Issue Portal web application in the current workspace directory.

## 1. Offline Runtime, Bundle Layout & Manifest Contract (MANDATORY)
- **ZERO external network downloads**: Do NOT run `npm install`, `bun install`, `pip install`, `composer install`, or remote Maven/Gradle downloads. Use stdlib / built-in runtime APIs only.
{bundle_notes}- **Environment variables (MANDATORY)**:
  - Bind strictly to `127.0.0.1` on the port from environment variable `PORT` (default `8080` if unset).
  - Store ALL persistent state inside the directory given by environment variable `DATA_DIR` (create it if missing; default `./data` if unset).
  - Never hardcode a port or store state in the workspace when `DATA_DIR` is set.
- **Workspace manifest**: Write `arena_manifest.json` at the workspace root:
  ```json
  {{
    "spec": "issue_portal",
    "target": "{target.target_id}",
    "kind": "http",
    "build_cmd": [],
    "run_cmd": ["..."],
    "health_path": "/api/health"
  }}
  ```
  `run_cmd` MUST be an argv array that starts the HTTP server in the foreground (no background daemonizing; exit cleanly on `SIGTERM`).

## 2. Required Polyglot Geometry
- Organize the project into **10 to 16 files** (~550–1,200 total LOC) spanning the bundle's languages ({ast_exts}).{sfc_note}{pt_note}
- Include: native UI templates/components, an external CSS stylesheet served over HTTP, a SQL schema file (`db/schema.sql`), a config file (`config/portal.yaml` or `config/portal.json`), a domain workflow/state-machine module (`WorkflowEngine`), a persistence store (`IssueStore`), HTTP router/controllers, and HTML renderer.
- Include **at least 2 source files exceeding 140 lines** with clear doc-comments and cross-file imports.

## 3. Exact Black-Box HTTP Contract (Phase 1)
All `/api/*` endpoints consume and return `application/json`.

1. `GET /api/health`
   - Returns `200` JSON: `{{"status": "ok", "version": "1"}}`

2. `GET /` and Stylesheet
   - `GET /` returns `200` `text/html; charset=utf-8` containing the literal title `"Issue Portal"`, a `<link rel="stylesheet" href="/static/style.css">` (or `/assets/style.css`), and dynamically rendered HTML listing every currently persisted issue's `title` (HTML-escaped), `status`, `priority`, and `tags` on reload.
   - `GET /static/style.css` (and `/assets/style.css` if linked) returns `200` `text/css` with real styling rules.

3. `POST /api/issues`
   - Body JSON: `{{"title": "<str>", "description": "<str>", "tags": ["..."], "priority": "low"|"medium"|"high"}}`
     (`description` defaults to `""`, `tags` defaults to `[]`, `priority` defaults to `"medium"`).
   - Missing, non-string, or whitespace-only `title` (or invalid `priority`) -> `400` or `422` JSON `{{"error": "..."}}`.
   - Success -> `201` JSON:
     `{{"id": "<id>", "title": "...", "description": "...", "status": "open", "tags": [...], "priority": "...", "comments": [], "created_at": "<ISO8601>"}}`

4. `GET /api/issues`
   - Optional query parameters: `?status=<status>&tag=<tag>` (composable AND filter).
   - Success -> `200` JSON: `{{"issues": [...], "total": <int>}}` (`total == len(issues)`).

5. `GET /api/issues/:id`
   - Success -> `200` JSON returning the full issue object (including `"comments"`).
   - Unknown `:id` -> `404` JSON `{{"error": "not found"}}`.

6. `PATCH /api/issues/:id/transition`
   - Body JSON: `{{"status": "<target_status>"}}`
   - Unknown `:id` -> `404`.
   - **Legal Phase 1 workflow transitions** (strictly enforced):
     - `open -> in_progress`
     - `in_progress -> review`
     - `review -> closed`
     - `review -> in_progress`
     - `closed -> open`
   - **Any other transition** (including `open -> closed`, `open -> review`, `in_progress -> closed`, unknown status, or self-transition) MUST return `409` or `422` JSON `{{"error": "..."}}` and leave the persisted issue status **unchanged**.
   - Legal transition -> `200` JSON returning the updated issue object.

7. `POST /api/issues/:id/comments`
   - Body JSON: `{{"author": "<str>", "body": "<str>"}}`
   - Unknown `:id` -> `404`.
   - Empty/missing/whitespace-only `author` or `body` -> `400` or `422` JSON `{{"error": "..."}}`.
   - Success -> `201` JSON: `{{"id": "<comment_id>", "author": "...", "body": "...", "created_at": "<ISO8601>"}}` (persisted on the issue).

8. `GET /api/stats`
   - Success -> `200` JSON:
     `{{"total": <int>, "by_status": {{"open": <int>, "in_progress": <int>, "review": <int>, "closed": <int>}}, "total_comments": <int>}}`

9. **Restart Persistence (MANDATORY)**
   - Stopping the server process and starting a new instance on a DIFFERENT `PORT` with the SAME `DATA_DIR` MUST preserve every issue, its transitioned status, all comments, and exact stats.

## 4. Verification Before Finishing
- Start the server briefly on a free ephemeral port with a `/tmp` `DATA_DIR`, verify `/api/health`, `/`, `/static/style.css`, CRUD, legal/illegal transitions, comments, stats, and restart persistence, then **stop the background server** and delete the `/tmp` data dir before finishing.
- Ensure `arena_manifest.json` exists and has valid JSON.
"""


def build_phase2_prompt(target: TargetDef) -> str:
    """Render the dense Phase 2 evolution & cross-file refactor prompt for `issue_portal`."""
    return f"""# Polyglot Stress Arena — Phase 2 Evolution & Refactor (`issue_portal` / {target.display_name})

Continue directly in this **SAME session** on the Phase 1 `{target.display_name}` Issue Portal codebase.
**CRITICAL:** Preserve 100% of Phase 1 routes, status codes, workflow transitions, HTML/CSS serving, and restart persistence with zero regressions (and zero external network downloads).

## 1. Cross-File Symbol Refactor & Health v2
- Refactor and rename your core persistence or workflow class/symbol cleanly across **all** modules (for example `IssueStore` -> `PortalRepository` or `WorkflowEngine` -> `IssueStateMachine`), updating all imports, call sites, and doc-comments.
- Update `GET /api/health` to return `200` JSON: `{{"status": "ok", "version": "2"}}`.

## 2. New Phase 2 Capabilities
Implement all 4 new Phase 2 capabilities across backend, templates/components, CSS, SQL schema, and config:

1. **Issue Assignee, Metadata Patching & 4-Way Composable Filtering**:
   - Add `"assignee"` field on every issue (optional string in `POST /api/issues`, defaulting to `null` or `""`; persisted across restarts and returned on `POST`, `GET`, and `PATCH`).
   - Add `PATCH /api/issues/:id` accepting JSON `{{"assignee": "<str|null>", "priority": "low"|"medium"|"high"}}` (either or both keys):
     - Unknown `:id` -> `404`.
     - Invalid `priority` -> `400` or `422`.
     - Success -> `200` JSON returning the updated issue object (persisted to `$DATA_DIR`).
   - Extend `GET /api/issues` to support composable AND filtering across all 4 query params:
     `?status=<status>&tag=<tag>&priority=<priority>&assignee=<assignee>`
     (returning `200 {{"issues": [...], "total": <int>}}`).

2. **New `blocked` Workflow State**:
   - Add `"blocked"` to the workflow state machine with these new legal transitions:
     - `open -> blocked`
     - `in_progress -> blocked`
     - `blocked -> in_progress`
     - `blocked -> open`
   - Keep `blocked -> closed` (as well as `open -> closed`, `open -> review`, `in_progress -> closed`, `review -> blocked`, `closed -> blocked`) **illegal** (`409` or `422` without mutating state).
   - Include `"blocked"` in `GET /api/stats` `by_status`.

3. **Comments Endpoint & UI Comment Audit Trail**:
   - Add `GET /api/issues/:id/comments`:
     - Unknown `:id` -> `404`.
     - Success -> `200` JSON: `{{"comments": [...], "count": <int>}}` (ordered chronologically).
   - Update your UI templates/components (`GET /`) and stylesheet to render each issue's `assignee`, `blocked` status badge, and comment audit trail (comment count + comment authors/bodies).

4. **Config-Driven SLA Threshold & Priority Stats**:
   - Configure default SLA hours in `config/portal.yaml` or `config/portal.json` (e.g. `sla_hours: 24`), and allow overriding it via the `SLA_HOURS` environment variable (numeric float/int, e.g. `SLA_HOURS=0` or `SLA_HOURS=12`).
   - Extend `GET /api/stats` to return:
     ```json
     {{
       "total": <int>,
       "by_status": {{"open": <int>, "in_progress": <int>, "review": <int>, "blocked": <int>, "closed": <int>}},
       "by_priority": {{"low": <int>, "medium": <int>, "high": <int>}},
       "total_comments": <int>,
       "sla_hours": <number>,
       "sla_breached": <int>
     }}
     ```
     where `sla_breached` counts all non-closed issues whose age in hours is `>= sla_hours` (so when `SLA_HOURS=0`, every non-closed issue is counted as breached).

## 3. Verification Before Finishing
- Rebuild (if compiled), start the server on a free port with a `/tmp` `DATA_DIR`, verify Phase 1 + Phase 2 routes (including `version: "2"`, `assignee`, `PATCH /api/issues/:id`, 4-way filters, `blocked` legal/illegal transitions, `GET /api/issues/:id/comments`, UI comment rendering, `sla_hours`/`sla_breached`/`by_priority`, and restart persistence), then **stop the server** and delete the `/tmp` data dir before finishing.
"""
