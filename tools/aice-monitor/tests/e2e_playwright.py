#!/usr/bin/env python3
"""Playwright E2E & Visual Proof suite for tools/aice-monitor/web/.

Runs against a live aice-monitor HTTP server with real telemetry data.
Pass --test-mutations ONLY against an isolated temporary telemetry directory
so live ~/.aice/telemetry/problems_state.json is never polluted.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.parse
import urllib.request
from pathlib import Path
from typing import List


REPO_WEB_DIR = Path(__file__).resolve().parent.parent / "web"

XSS_TITLE = 'XSS <script>window.__xss=1</script> <img src=x onerror="window.__xss=2"> <div>check</div>'
XSS_DESC = (
    "Hostile payload check:\n"
    "<batch-splice> <|endoftext|> </span> <!-- {% if a %}x-->\n"
    "<svg onload=\"window.__xss=3\">"
)


def run_static_checks(web_dir: Path) -> None:
    html = (web_dir / "index.html").read_text(encoding="utf-8")
    css = (web_dir / "styles.css").read_text(encoding="utf-8")
    js = (web_dir / "app.js").read_text(encoding="utf-8")

    # Zero raw innerHTML / outerHTML / insertAdjacentHTML / document.write
    for label, pat in [
        ("innerHTML", r"\binnerHTML\b"),
        ("outerHTML", r"\bouterHTML\b"),
        ("insertAdjacentHTML", r"\binsertAdjacentHTML\b"),
        ("document.write", r"\bdocument\.write\s*\("),
        ("eval(", r"\beval\s*\("),
        ("new Function", r"\bnew\s+Function\b"),
    ]:
        if re.search(pat, js):
            raise AssertionError(f"Forbidden unsafe DOM/JS API '{label}' found in app.js")

    # Strict CSP checks: no inline style= or on*= handlers in HTML
    if re.search(r'\sstyle\s*=', html, re.IGNORECASE):
        raise AssertionError("Inline style= attribute found in index.html (breaks strict CSP)")
    if re.search(r'\son[a-z]+\s*=', html, re.IGNORECASE):
        raise AssertionError("Inline event handler on*= found in index.html (breaks strict CSP)")
    if re.search(r'<script(?![^>]*\bsrc=)', html, re.IGNORECASE):
        raise AssertionError("Inline <script> found in index.html (breaks strict CSP)")
    if re.search(r'\.style\.', js):
        raise AssertionError("Direct .style.* mutation found in app.js (prefer CSS classes/data-attrs)")

    # Strict offline CSP: zero external URLs in web assets
    for fname, content in [("index.html", html), ("styles.css", css), ("app.js", js)]:
        if re.search(r'https?://', content, re.IGNORECASE):
            raise AssertionError(f"External URL found in {fname} (strict offline CSP requires zero external URLs)")

    # Basic balanced delimiters / syntax check via node --check when available
    if len(css.strip()) == 0:
        raise AssertionError("styles.css is empty")
    try:
        res = subprocess.run(
            ["node", "--check", str(web_dir / "app.js")],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0:
            raise AssertionError(f"node --check failed on app.js:\n{res.stderr}")
    except FileNotFoundError:
        pass

    print("PASS static checks (no innerHTML, no inline scripts/styles/handlers, node --check OK)")


def check_health(base_url: str) -> dict:
    with urllib.request.urlopen(f"{base_url}/api/health", timeout=5) as resp:
        assert resp.status == 200, f"Expected 200 from /api/health, got {resp.status}"
        return json.loads(resp.read().decode("utf-8"))


def run_browser_suite(
    base_url: str,
    screenshots_dir: Path,
    test_mutations: bool,
) -> List[Path]:
    from playwright.sync_api import sync_playwright

    screenshots_dir.mkdir(parents=True, exist_ok=True)
    saved: List[Path] = []
    console_errors: List[str] = []
    page_errors: List[str] = []
    failed_requests: List[str] = []

    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        context = browser.new_context(
            viewport={"width": 1440, "height": 900},
            permissions=["clipboard-read", "clipboard-write"],
        )
        page = context.new_page()

        def on_console(msg):
            if msg.type == "error":
                console_errors.append(msg.text)

        def on_pageerror(err):
            page_errors.append(str(err))

        def on_response(resp):
            if resp.status >= 400:
                failed_requests.append(f"{resp.status} {resp.url}")

        page.on("console", on_console)
        page.on("pageerror", on_pageerror)
        page.on("response", on_response)

        # 1. Initial load at 1440x900
        page.goto(base_url, wait_until="networkidle")
        page.wait_for_selector("#health-pill.is-ok", timeout=10000)
        page.wait_for_selector("#results-summary", timeout=10000)
        page.wait_for_function(
            "() => !document.getElementById('results-summary').textContent.includes('Loading')",
            timeout=10000,
        )

        # Default controls sanity + Step 28 anti-illusion checks
        assert page.locator("#toggle-hide-ephemeral").is_checked(), "Hide temp/ephemeral should default checked"
        assert "is-active" in (page.locator('[data-status="all"]').get_attribute("class") or ""), "Open First (All) should default active"
        assert "is-active" in (page.locator("#tab-problems").get_attribute("class") or ""), "Problems tab should default active"
        tab_count_text = (page.locator("#tab-open-count").text_content() or "").strip()
        assert tab_count_text not in {"", "…"}, f"Tab open count stuck on cold-start placeholder: {tab_count_text!r}"

        # History coverage banner visible when historyCoverage is present (honest scanned / total real ratio)
        hist_el = page.locator("#history-coverage-banner")
        if "is-hidden" not in (hist_el.get_attribute("class") or ""):
            hist_text = hist_el.text_content() or ""
            assert "History:" in hist_text and "real sessions" in hist_text, f"Unexpected history banner text: {hist_text}"
            assert re.search(r"\d[\d,]*\s*/\s*\d[\d,]*\s+real sessions", hist_text), (
                f"History banner must show honest scanned / total real sessions ratio: {hist_text}"
            )

        # Verify client_mcp_error option exists in detector filter dropdown
        assert page.locator('#filter-category option[value="client_mcp_error"]').count() == 1, (
            "Missing client_mcp_error option in #filter-category"
        )

        # Verify zero XSS execution even on real telemetry containing <...>
        xss_val = page.evaluate("() => window.__xss")
        assert xss_val is None, f"XSS executed on initial load: {xss_val}"
        assert page.locator("#problems-list script, #problems-list img").count() == 0, "Unexpected <script>/<img> inside #problems-list"

        # Check horizontal overflow at 1440x900
        overflow_1440 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_1440 <= 2, f"Horizontal overflow at 1440x900: {overflow_1440}px"

        shot1 = screenshots_dir / "monitor_problems_1440x900.png"
        page.screenshot(path=str(shot1), full_page=False)
        saved.append(shot1)

        # 2. Filter sync & bookmarkable reload
        page.locator('[data-status="open"]').click()
        page.wait_for_timeout(250)
        assert "status=open" in page.url, f"Expected status=open in URL, got {page.url}"
        page.reload(wait_until="networkidle")
        page.wait_for_selector("#health-pill.is-ok", timeout=10000)
        assert "is-active" in (page.locator('[data-status="open"]').get_attribute("class") or ""), "Filter did not persist across reload"
        page.locator('[data-status="all"]').click()
        page.wait_for_timeout(250)

        # Kind filter check
        page.locator('[data-kind="silent_pattern"]').click()
        page.wait_for_timeout(250)
        assert "kind=silent_pattern" in page.url, f"Expected kind=silent_pattern in URL, got {page.url}"
        page.locator('[data-kind="all"]').click()
        page.wait_for_timeout(250)

        # Detector dropdown filter check (including new client_mcp_error)
        page.locator("#filter-category").select_option("client_mcp_error")
        page.wait_for_timeout(200)
        assert "q=client_mcp_error" in page.url, f"Expected q=client_mcp_error in URL, got {page.url}"
        page.locator("#filter-category").select_option("cli_output_spill")
        page.wait_for_timeout(200)
        assert "q=cli_output_spill" in page.url, f"Expected q=cli_output_spill in URL, got {page.url}"
        page.locator("#filter-category").select_option("")
        page.wait_for_timeout(250)

        # 2b. Version dropdown URL-sync + Stats tab sync check
        ver_opts = page.locator("#filter-version option")
        assert ver_opts.count() >= 2, "Version dropdown must have All versions + at least unversioned"
        first_ver = ver_opts.nth(1).get_attribute("value") or ""
        if first_ver:
            page.locator("#filter-version").select_option(first_ver)
            page.wait_for_timeout(300)
            assert f"version={urllib.parse.quote(first_ver, safe='')}" in page.url or f"version={first_ver}" in page.url, (
                f"Expected version={first_ver} in URL, got {page.url}"
            )
            page.reload(wait_until="networkidle")
            page.wait_for_selector("#health-pill.is-ok", timeout=10000)
            assert page.locator("#filter-version").input_value() == first_ver, (
                "Version filter did not persist across reload"
            )
            # Switch to Stats and confirm version + window sync across tabs
            page.locator("#tab-stats").click()
            page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
            assert page.locator("#stats-filter-version").input_value() == first_ver, (
                "Stats version dropdown did not stay synced with Problems tab"
            )
            gain_meta = page.locator("#stats-gain-meta").text_content() or ""
            honest_meta = page.locator("#stats-honest-meta").text_content() or ""
            expected_ver_label = "Unversioned" if first_ver == "unversioned" else f"v{first_ver}"
            assert expected_ver_label in gain_meta and expected_ver_label in honest_meta, (
                f"Both Stats cards must display active version scope ({expected_ver_label}): gain={gain_meta!r} honest={honest_meta!r}"
            )
            page.locator("#stats-filter-window").select_option("7d")
            page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
            assert "window=7d" in page.url, f"Expected window=7d in URL from Stats tab, got {page.url}"
            assert "Last 7d" in (page.locator("#stats-gain-meta").text_content() or "")
            assert "Last 7d" in (page.locator("#stats-honest-meta").text_content() or "")
            # Reset version & window back to all
            page.locator("#stats-filter-version").select_option("")
            page.locator("#stats-filter-window").select_option("all")
            page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
            page.locator("#tab-problems").click()
            page.wait_for_selector("#panel-problems:not(.is-hidden)", timeout=5000)
            page.wait_for_timeout(250)
            assert page.locator("#filter-version").input_value() == ""
            assert page.locator("#filter-window").input_value() == "all"

        # 2c. Project pill click matches exact data-project-root (0 wrong-click mismatches)
        first_chip = page.locator(".problem-row .project-chip").first
        if first_chip.count() > 0:
            chip_root = first_chip.get_attribute("data-project-root") or ""
            assert chip_root, "Project chip missing data-project-root attribute"
            first_chip.click()
            page.wait_for_timeout(300)
            assert page.locator("#filter-project").input_value() == chip_root, (
                f"Clicking project chip selected {page.locator('#filter-project').input_value()!r}, expected {chip_root!r}"
            )
            page.locator("#filter-project").select_option("")
            page.wait_for_timeout(250)

        # 3. Open first problem drawer if any exist (verify 1:1 list-vs-drawer count parity + zero /tmp/ leak in brief.md)
        rows = page.locator(".problem-row")
        if rows.count() > 0:
            list_occ_text = (rows.first.locator(".recurrence-badge").text_content() or "").replace("×", "").replace(",", "").strip()
            rows.first.click()
            page.wait_for_selector("#problem-drawer:not(.is-hidden)", timeout=8000)
            page.wait_for_function(
                "() => !document.getElementById('drawer-title').textContent.includes('Loading')",
                timeout=8000,
            )
            if list_occ_text.isdigit():
                drawer_occ_val = (
                    page.locator("#drawer-meta-grid .kv-item").first.locator(".kv-val").text_content() or ""
                ).replace(",", "").strip()
                assert drawer_occ_val == list_occ_text, (
                    f"List vs Drawer occurrence mismatch: list={list_occ_text} drawer={drawer_occ_val}"
                )
            # Test Load more button when problem has >50 occurrences
            load_more_footer = page.locator("#drawer-occ-footer")
            if "is-hidden" not in (load_more_footer.get_attribute("class") or ""):
                before_occ = page.locator("#drawer-occurrences-list .occ-card").count()
                page.locator("#btn-load-more-occ").scroll_into_view_if_needed()
                page.locator("#btn-load-more-occ").click()
                page.wait_for_function(
                    f"() => document.querySelectorAll('#drawer-occurrences-list .occ-card').length > {before_occ}",
                    timeout=8000,
                )
                after_occ = page.locator("#drawer-occurrences-list .occ-card").count()
                assert after_occ > before_occ, f"Load more did not append occurrences ({before_occ} -> {after_occ})"
                page.locator("#drawer-body").evaluate("el => { el.scrollTop = 0; }")

            # Preview brief.md (verify zero /tmp/ project leak when hide_ephemeral=1)
            page.locator("#btn-preview-brief").click()
            page.wait_for_selector("#brief-preview-wrap:not(.is-hidden)", timeout=8000)
            page.wait_for_function(
                "() => document.getElementById('brief-preview-text').textContent.length > 0",
                timeout=8000,
            )
            brief_txt = page.locator("#brief-preview-text").text_content() or ""
            if page.locator("#toggle-hide-ephemeral").is_checked():
                assert "\n- `/tmp/" not in brief_txt and "Project: `/tmp/" not in brief_txt, (
                    "brief.md leaked /tmp/ ephemeral path while hide_ephemeral is checked!"
                )
            shot2 = screenshots_dir / "monitor_drawer_1440x900.png"
            page.screenshot(path=str(shot2), full_page=False)
            saved.append(shot2)

            # Copy brief button
            page.locator("#btn-copy-brief").click()
            page.wait_for_timeout(300)

            page.keyboard.press("Escape")
            page.wait_for_selector("#problem-drawer.is-hidden", state="attached", timeout=4000)

        # 4. Project Detail Modal check (if any project option exists)
        proj_options = page.locator("#filter-project option")
        if proj_options.count() > 1:
            first_proj_val = proj_options.nth(1).get_attribute("value") or ""
            if first_proj_val:
                page.locator("#filter-project").select_option(first_proj_val)
                page.wait_for_timeout(300)
                assert not page.locator("#btn-inspect-project").is_disabled(), "Inspect Project button should enable when project selected"
                page.locator("#btn-inspect-project").click()
                page.wait_for_selector("#project-modal:not(.is-hidden)", timeout=8000)
                page.wait_for_function(
                    "() => !document.getElementById('project-modal-body').textContent.includes('Loading')",
                    timeout=8000,
                )
                shot_proj = screenshots_dir / "monitor_project_modal_1440x900.png"
                page.screenshot(path=str(shot_proj), full_page=False)
                saved.append(shot_proj)
                page.keyboard.press("Escape")
                page.wait_for_selector("#project-modal.is-hidden", state="attached", timeout=4000)
                page.locator("#filter-project").select_option("")
                page.wait_for_timeout(250)

        # 5. Telemetry & Gain Tab (lazy load + prove no stale race after rapid version/window toggles)
        page.locator("#tab-stats").click()
        page.wait_for_selector("#panel-stats:not(.is-hidden)", timeout=5000)
        page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
        page.wait_for_timeout(150)
        assert "tab=stats" in page.url, f"Expected tab=stats in URL, got {page.url}"
        with urllib.request.urlopen(f"{base_url}/api/stats?hide_ephemeral=1", timeout=10) as sr:
            api_stats_all = json.loads(sr.read().decode("utf-8"))
        expected_ops_str = f"{int(api_stats_all.get('globalGain', {}).get('totalOperations', 0)):,}"
        kpi_text = page.locator("#stats-kpi-strip").text_content() or ""
        gain_text = page.locator("#stats-gain-body").text_content() or ""
        honest_text = page.locator("#stats-honest-body").text_content() or ""
        assert expected_ops_str in gain_text, (
            f"Stats All-time view showed stale filtered ops! expected {expected_ops_str} in {gain_text!r}"
        )
        assert "Median Delta (p50)" in honest_text, f"Honest Economics Distribution missing Median Delta: {honest_text}"
        assert "% Calls Losing Tokens" in honest_text, f"Honest Economics Distribution missing losing %: {honest_text}"
        assert "Outlier Concentration" in honest_text, f"Honest Economics Distribution missing outlier concentration: {honest_text}"
        gain_verdict_el = page.locator("#stats-gain-verdict")
        gain_verdict_txt = (gain_verdict_el.text_content() or "").strip()
        gain_verdict_cls = gain_verdict_el.get_attribute("class") or ""
        if "NET-POSITIVE (HIGH SPLICE ERR)" in gain_verdict_txt:
            assert "is-warn" in gain_verdict_cls and "is-danger" not in gain_verdict_cls, (
                f"NET-POSITIVE (HIGH SPLICE ERR) must render amber warning badge, got: {gain_verdict_cls}"
            )
            honest_verdict_cls = page.locator("#stats-honest-verdict").get_attribute("class") or ""
            assert "is-healthy" not in honest_verdict_cls, (
                "Honest Distribution card must not contradict NET-POSITIVE (HIGH SPLICE ERR) with a green healthy badge"
            )
        if "32,009" in gain_text:
            assert "Net End-to-End Saved" in kpi_text, "Expected updated KPI label 'Net End-to-End Saved'"
            assert "TotalOperations0" not in kpi_text.replace(" ", ""), "Stats KPI strip showed 0 despite non-zero gain!"
        shot3 = screenshots_dir / "monitor_stats_1440x900.png"
        page.screenshot(path=str(shot3), full_page=False)
        saved.append(shot3)
        shot3_full = screenshots_dir / "monitor_stats_full_1440x900.png"
        page.screenshot(path=str(shot3_full), full_page=True)
        saved.append(shot3_full)

        # Return to Problems tab via project row click if available
        proj_rows = page.locator("#stats-projects-tbody tr.is-clickable")
        if proj_rows.count() > 0:
            proj_rows.first.click()
            page.wait_for_selector("#panel-problems:not(.is-hidden)", timeout=5000)
            assert "project=" in page.url, f"Expected project= filter after clicking stats project row, got {page.url}"
            page.locator("#filter-project").select_option("")
            page.wait_for_timeout(250)
        else:
            page.locator("#tab-problems").click()
            page.wait_for_selector("#panel-problems:not(.is-hidden)", timeout=5000)

        # 5b. If any silent turn-tax problem exists, prefer spill_recovery_turn to prove Mini Turn Replay visually
        page.locator('[data-kind="silent_pattern"]').click()
        page.wait_for_timeout(300)
        spill_row = page.locator(".problem-row", has_text="spill_recovery_turn")
        target_silent = spill_row.first if spill_row.count() > 0 else page.locator(".problem-row").first
        if page.locator(".problem-row").count() > 0:
            target_silent.click()
            page.wait_for_selector("#problem-drawer:not(.is-hidden)", timeout=8000)
            page.wait_for_function(
                "() => !document.getElementById('drawer-title').textContent.includes('Loading')",
                timeout=8000,
            )
            page.wait_for_timeout(200)
            if spill_row.count() > 0:
                replay_el = page.locator("#drawer-replay-section")
                if "is-hidden" not in (replay_el.get_attribute("class") or ""):
                    replay_el.scroll_into_view_if_needed()
                    page.wait_for_timeout(150)
            shot_silent = screenshots_dir / "monitor_silent_drawer_1440x900.png"
            page.screenshot(path=str(shot_silent), full_page=False)
            saved.append(shot_silent)
            page.keyboard.press("Escape")
            page.wait_for_selector("#problem-drawer.is-hidden", state="attached", timeout=4000)
        page.locator('[data-kind="all"]').click()
        page.wait_for_timeout(250)

        # 6. Mutation & Hostile XSS tests (isolated temp telemetry only!)
        if test_mutations:
            page.locator("#btn-log-problem").click()
            page.wait_for_selector("#manual-modal:not(.is-hidden)", timeout=4000)
            page.locator("#manual-title").fill(XSS_TITLE)
            page.locator("#manual-project").fill("/tmp/aice-playwright-xss")
            page.locator("#manual-category").fill("xss_probe")
            page.locator("#manual-file").fill("src/xss_test.ts")
            page.locator("#manual-description").fill(XSS_DESC)
            page.locator("#manual-submit").click()

            # Should auto-open drawer for newly created manual problem
            page.wait_for_selector("#problem-drawer:not(.is-hidden)", timeout=10000)
            page.wait_for_function(
                "() => document.getElementById('drawer-title').textContent.includes('<script>')",
                timeout=10000,
            )

            # Hostile XSS verification
            assert page.evaluate("() => window.__xss") is None, "XSS payload executed!"
            assert page.locator("#problem-drawer script, #problem-drawer img, #problem-drawer svg").count() == 0, (
                "Raw HTML elements injected in drawer!"
            )
            assert page.locator("#problems-list script, #problems-list img, #problems-list svg").count() == 0, (
                "Raw HTML elements injected in problems list!"
            )
            drawer_text = page.locator("#drawer-body").text_content() or ""
            assert "<|endoftext|>" in drawer_text, "Expected literal <|endoftext|> in drawer text"
            assert "<batch-splice>" in drawer_text, "Expected literal <batch-splice> in drawer text"

            # Triage PATCH: mark Solved with note/version/commit
            page.locator("#triage-status").select_option("solved")
            page.locator("#triage-version").fill("0.9.61")
            page.locator("#triage-commit").fill("deadbee")
            page.locator("#triage-note").fill("Verified safe escaping via Playwright.")
            page.locator("#btn-save-triage").click()
            page.wait_for_function(
                "() => document.getElementById('drawer-badges').textContent.includes('SOLVED')",
                timeout=10000,
            )

            # Reopen via quick button
            page.locator("#btn-drawer-quick-toggle").click()
            page.wait_for_function(
                "() => document.getElementById('drawer-badges').textContent.includes('OPEN')",
                timeout=10000,
            )
            shot_xss = screenshots_dir / "monitor_xss_drawer_1440x900.png"
            page.screenshot(path=str(shot_xss), full_page=False)
            saved.append(shot_xss)
            page.keyboard.press("Escape")
            page.wait_for_selector("#problem-drawer.is-hidden", state="attached", timeout=4000)

            # 6b. 1-Click Archive Pre-Version History modal & POST /api/problems/bulk-solve
            bulk_btn = page.locator("#btn-bulk-solve")
            if "is-hidden" not in (bulk_btn.get_attribute("class") or ""):
                bulk_btn.click()
                page.wait_for_selector("#bulk-solve-modal:not(.is-hidden)", timeout=4000)
                shot_bulk = screenshots_dir / "monitor_bulk_solve_modal_1440x900.png"
                page.screenshot(path=str(shot_bulk), full_page=False)
                saved.append(shot_bulk)
                page.locator("#bulk-solve-confirm").click()
                page.wait_for_selector("#bulk-solve-modal.is-hidden", state="attached", timeout=10000)
                page.wait_for_timeout(350)

        # 7. Narrow viewport 900x900 check (BOTH Problems & Stats tabs)
        page.set_viewport_size({"width": 900, "height": 900})
        page.wait_for_timeout(300)
        overflow_900 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_900 <= 2, f"Horizontal overflow at 900x900 (Problems): {overflow_900}px"
        shot4 = screenshots_dir / "monitor_problems_900x900.png"
        page.screenshot(path=str(shot4), full_page=False)
        saved.append(shot4)

        page.locator("#tab-stats").click()
        page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
        page.wait_for_timeout(250)
        overflow_stats_900 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_stats_900 <= 2, f"Horizontal overflow at 900x900 (Stats): {overflow_stats_900}px"
        shot5 = screenshots_dir / "monitor_stats_900x900.png"
        page.screenshot(path=str(shot5), full_page=False)
        saved.append(shot5)

        browser.close()

    if console_errors:
        raise AssertionError("Console errors detected:\n  - " + "\n  - ".join(console_errors))
    if page_errors:
        raise AssertionError("Uncaught page errors detected:\n  - " + "\n  - ".join(page_errors))
    if failed_requests:
        raise AssertionError("Failed network requests detected:\n  - " + "\n  - ".join(failed_requests))

    return saved


def main() -> int:
    parser = argparse.ArgumentParser(description="Playwright E2E & Visual Proof for AICE Monitor Web UI")
    parser.add_argument("--url", default="http://127.0.0.1:3131", help="Live aice-monitor base URL")
    parser.add_argument(
        "--screenshots-dir",
        default=str(Path(__file__).resolve().parent.parent / "tmp_screenshots"),
        help="Directory to store PNG screenshots",
    )
    parser.add_argument("--check-static-only", action="store_true", help="Only run static CSP/XSS/syntax checks")
    parser.add_argument(
        "--test-mutations",
        action="store_true",
        help="Run POST/PATCH mutation + hostile XSS tests (ONLY use on isolated temp telemetry dir!)",
    )
    args = parser.parse_args()

    run_static_checks(REPO_WEB_DIR)
    if args.check_static_only:
        return 0

    base_url = args.url.rstrip("/")
    parsed = urllib.parse.urlparse(base_url)
    if parsed.hostname not in {"127.0.0.1", "localhost", "::1"}:
        raise SystemExit(f"Refusing non-loopback target URL: {base_url}")

    health = check_health(base_url)
    print(f"Health OK: {health}")
    saved = run_browser_suite(base_url, Path(args.screenshots_dir), args.test_mutations)
    print(f"PASS Playwright E2E suite ({len(saved)} screenshots saved):")
    for s in saved:
        print(f"  {s}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
