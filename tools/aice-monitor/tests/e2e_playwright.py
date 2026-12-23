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
    app_js = (web_dir / "app.js").read_text(encoding="utf-8")
    logs_js = (web_dir / "logs.js").read_text(encoding="utf-8")

    # Zero raw innerHTML / outerHTML / insertAdjacentHTML / document.write in BOTH app.js and logs.js
    for js_name, js_src in [("app.js", app_js), ("logs.js", logs_js)]:
        for label, pat in [
            ("innerHTML", r"\binnerHTML\b"),
            ("outerHTML", r"\bouterHTML\b"),
            ("insertAdjacentHTML", r"\binsertAdjacentHTML\b"),
            ("document.write", r"\bdocument\.write\s*\("),
            ("eval(", r"\beval\s*\("),
            ("new Function", r"\bnew\s+Function\b"),
        ]:
            if re.search(pat, js_src):
                raise AssertionError(f"Forbidden unsafe DOM/JS API '{label}' found in {js_name}")
        if re.search(r'\.style\.', js_src):
            raise AssertionError(f"Direct .style.* mutation found in {js_name} (prefer CSS classes/data-attrs)")

    # Strict CSP checks: no inline style= or on*= handlers in HTML
    if re.search(r'\sstyle\s*=', html, re.IGNORECASE):
        raise AssertionError("Inline style= attribute found in index.html (breaks strict CSP)")
    if re.search(r'\son[a-z]+\s*=', html, re.IGNORECASE):
        raise AssertionError("Inline event handler on*= found in index.html (breaks strict CSP)")
    if re.search(r'<script(?![^>]*\bsrc=)', html, re.IGNORECASE):
        raise AssertionError("Inline <script> found in index.html (breaks strict CSP)")

    # Strict offline CSP: zero external URLs in web assets
    for fname, content in [("index.html", html), ("styles.css", css), ("app.js", app_js), ("logs.js", logs_js)]:
        if re.search(r'https?://', content, re.IGNORECASE):
            raise AssertionError(f"External URL found in {fname} (strict offline CSP requires zero external URLs)")

    # Step 32_03 required subset-clarity & badge DOM hooks
    for required_id in ("kpi-open-sub", "kpi-regressed-sub", "kpi-solved-sub", "tab-regressed-count", "tab-logs-count"):
        if f'id="{required_id}"' not in html:
            raise AssertionError(f"Missing required DOM id='{required_id}' in index.html")

    # Basic balanced delimiters / syntax check via node --check on BOTH app.js & logs.js
    if len(css.strip()) == 0:
        raise AssertionError("styles.css is empty")
    try:
        for js_file in ("app.js", "logs.js"):
            res = subprocess.run(
                ["node", "--check", str(web_dir / js_file)],
                capture_output=True,
                text=True,
                check=False,
            )
            if res.returncode != 0:
                raise AssertionError(f"node --check failed on {js_file}:\n{res.stderr}")
    except FileNotFoundError:
        pass

    print("PASS static checks (app.js + logs.js: 0 innerHTML, 0 .style., 0 external URLs, node --check OK)")


def check_health(base_url: str) -> dict:
    with urllib.request.urlopen(f"{base_url}/api/health", timeout=5) as resp:
        assert resp.status == 200, f"Expected 200 from /api/health, got {resp.status}"
        return json.loads(resp.read().decode("utf-8"))


def check_step32_subset_clarity_and_badges(page) -> None:
    """Step 32_03 assertions for M2 (Regressed subset), M2b (open-only kpiOpenSub), and M3 (tab-logs-count)."""
    with page.expect_response(lambda r: "/api/problems?" in r.url and r.status == 200) as refresh_resp:
        page.locator("#btn-refresh").click()
    api_data = refresh_resp.value.json()
    page.wait_for_timeout(120)

    counts = api_data.get("counts", {})
    probs = api_data.get("problems", [])
    api_open = int(counts.get("open", 0))
    api_reg = int(counts.get("regressed", 0))
    api_solved = int(counts.get("solved", 0))
    all_status_total = (
        int(counts.get("errors", 0))
        + int(counts.get("silentPatterns", 0))
        + int(counts.get("manual", 0))
    )

    # M2: Regressed KPI card & topbar badge explicitly communicate subset-of-Open
    reg_label = (page.locator("#kpi-regressed .kpi-label").text_content() or "").strip()
    assert "subset of open" in reg_label.lower(), (
        f"M2 BUG: #kpi-regressed label must explicitly indicate subset of Open, got {reg_label!r}"
    )
    reg_sub = (page.locator("#kpi-regressed-sub").text_content() or "").strip()
    expected_reg_prefix = f"{api_reg:,} of {api_open:,} open"
    assert expected_reg_prefix in reg_sub and "reopened after solve" in reg_sub.lower(), (
        f"M2 BUG: #kpi-regressed-sub must state '{expected_reg_prefix} · reopened after solve', got {reg_sub!r}"
    )

    tab_reg = page.locator("#tab-regressed-count")
    expected_reg_label = f"{api_reg:,} of {api_open:,} open patterns regressed after solve"
    assert (tab_reg.get_attribute("title") or "") == expected_reg_label, (
        f"M2 BUG: #tab-regressed-count title mismatch: expected {expected_reg_label!r}, got {tab_reg.get_attribute('title')!r}"
    )
    assert (tab_reg.get_attribute("aria-label") or "") == expected_reg_label, (
        f"M2 BUG: #tab-regressed-count aria-label mismatch: expected {expected_reg_label!r}, got {tab_reg.get_attribute('aria-label')!r}"
    )
    tab_reg_cls = tab_reg.get_attribute("class") or ""
    if api_reg > 0:
        assert "is-hidden" not in tab_reg_cls, "#tab-regressed-count must be visible when regressed > 0"
        tab_reg_txt = (tab_reg.text_content() or "").strip()
        assert f"{api_reg:,}" in tab_reg_txt and "incl." in tab_reg_txt.lower(), (
            f"M2 BUG: #tab-regressed-count must concisely indicate regressed subset (e.g. 'incl. {api_reg:,}!'), got {tab_reg_txt!r}"
        )
        tab_open_title = page.locator("#tab-open-count").get_attribute("title") or ""
        assert f"includes {api_reg:,} regressed" in tab_open_title, (
            f"M2 BUG: #tab-open-count title should note included regressed count, got {tab_open_title!r}"
        )
    else:
        assert "is-hidden" in tab_reg_cls, "#tab-regressed-count must be hidden when regressed == 0"

    # M2b: kpiOpenSub strictly reflects OPEN patterns only (never all-status totals!)
    open_err = open_err_hits = open_sil = open_sil_hits = open_man = open_man_hits = 0
    for pr in probs:
        if str(pr.get("status", "open")).lower() == "solved":
            continue
        kind_s = str(pr.get("kind", "error")).lower()
        hits = int(pr.get("occurrences", 0))
        if "silent" in kind_s:
            open_sil += 1
            open_sil_hits += hits
        elif "manual" in kind_s:
            open_man += 1
            open_man_hits += hits
        else:
            open_err += 1
            open_err_hits += hits

    open_sub = (page.locator("#kpi-open-sub").text_content() or "").strip()
    m_err = re.search(r"(\d[\d,]*)\s+err", open_sub)
    m_sil = re.search(r"(\d[\d,]*)\s+silent", open_sub)
    m_man = re.search(r"(\d[\d,]*)\s+manual", open_sub)
    assert m_err and m_sil, f"M2b BUG: #kpi-open-sub missing err/silent open breakdown: {open_sub!r}"
    ui_err = int(m_err.group(1).replace(",", ""))
    ui_sil = int(m_sil.group(1).replace(",", ""))
    ui_man = int(m_man.group(1).replace(",", "")) if m_man else 0
    assert ui_err == open_err and ui_sil == open_sil and ui_man == open_man, (
        f"M2b BUG: #kpi-open-sub ({open_sub!r}) != open-only counts ({open_err} err, {open_sil} silent, {open_man} manual)"
    )
    assert ui_err + ui_sil + ui_man == api_open, (
        f"M2b BUG: #kpi-open-sub cluster sum ({ui_err + ui_sil + ui_man}) != open ({api_open}): {open_sub!r}"
    )
    if api_solved > 0:
        assert ui_err + ui_sil + ui_man != all_status_total, (
            f"M2b NEGATIVE GATE: #kpi-open-sub leaked all-status total ({all_status_total}): {open_sub!r}"
        )
    if open_err_hits > 0:
        assert f"{open_err:,} err ({open_err_hits:,} hits)" in open_sub, (
            f"M2b BUG: #kpi-open-sub missing exact open error hits: {open_sub!r}"
        )
    if open_sil_hits > 0:
        assert f"{open_sil:,} silent ({open_sil_hits:,} hits)" in open_sub, (
            f"M2b BUG: #kpi-open-sub missing exact open silent hits: {open_sub!r}"
        )
    if open_man > 0 and open_man_hits > 0:
        assert f"{open_man:,} manual ({open_man_hits:,} hits)" in open_sub, (
            f"M2b BUG: #kpi-open-sub missing exact open manual hits: {open_sub!r}"
        )
    if api_open + api_solved > 0:
        solved_sub = (page.locator("#kpi-solved-sub").text_content() or "").strip()
        assert f"of {api_open + api_solved:,} total" in solved_sub, (
            f"M2b BUG: #kpi-solved-sub should disclose total cluster denominator, got {solved_sub!r}"
        )

    # M2b under status=solved AND under row-narrowing kind=silent_pattern (never leaks all-status or partial sums!)
    with page.expect_response(lambda r: "/api/problems?" in r.url and "status=solved" in r.url and r.status == 200) as solved_resp:
        page.locator('[data-status="solved"]').click()
    solved_counts = solved_resp.value.json().get("counts", {})
    s_open = int(solved_counts.get("open", 0))
    s_reg = int(solved_counts.get("regressed", 0))
    expected_solved_sub = f"{max(0, s_open - s_reg):,} active · {s_reg:,} regressed"
    page.wait_for_timeout(120)
    solved_open_sub = (page.locator("#kpi-open-sub").text_content() or "").strip()
    assert solved_open_sub == expected_solved_sub, (
        f"M2b BUG (status=solved): expected {expected_solved_sub!r}, got {solved_open_sub!r}"
    )
    with page.expect_response(lambda r: "/api/problems?" in r.url and "status=all" in r.url and r.status == 200):
        page.locator('[data-status="all"]').click()
    page.wait_for_timeout(120)

    with page.expect_response(lambda r: "/api/problems?" in r.url and "kind=silent_pattern" in r.url and r.status == 200) as kind_resp:
        page.locator('[data-kind="silent_pattern"]').click()
    kind_counts = kind_resp.value.json().get("counts", {})
    k_open = int(kind_counts.get("open", 0))
    k_reg = int(kind_counts.get("regressed", 0))
    expected_kind_sub = f"{max(0, k_open - k_reg):,} active · {k_reg:,} regressed"
    page.wait_for_timeout(120)
    kind_open_sub = (page.locator("#kpi-open-sub").text_content() or "").strip()
    assert kind_open_sub == expected_kind_sub, (
        f"M2b BUG (kind=silent_pattern): expected {expected_kind_sub!r}, got {kind_open_sub!r}"
    )
    with page.expect_response(lambda r: "/api/problems?" in r.url and "kind=all" in r.url and r.status == 200):
        page.locator('[data-kind="all"]').click()
    page.wait_for_timeout(120)

    # M3: #tab-logs-count must NEVER mutate to a hybrid global+filtered count under Tab 1 filters (before Tab 2 loads!)
    def read_logs_badge() -> str:
        val = (page.locator("#tab-logs-count").text_content() or "").strip()
        assert val not in {"", "…"} and val.replace(",", "").isdigit(), (
            f"M3 BUG: unfiltered #tab-logs-count not populated cleanly: {val!r}"
        )
        return val

    ver_opts = page.locator("#filter-version option")
    first_ver = ver_opts.nth(1).get_attribute("value") or "" if ver_opts.count() >= 2 else ""
    if first_ver:
        before_ver = read_logs_badge()
        with page.expect_response(lambda r: "/api/problems?" in r.url and "version=" in r.url and r.status == 200):
            page.locator("#filter-version").select_option(first_ver)
        page.wait_for_timeout(120)
        after_ver_badge = read_logs_badge()
        assert after_ver_badge == before_ver, (
            f"M3 BUG: #tab-logs-count mutated under version={first_ver}: {before_ver!r} -> {after_ver_badge!r}"
        )
        with page.expect_response(lambda r: "/api/problems?" in r.url and "version=" not in r.url and r.status == 200):
            page.locator("#filter-version").select_option("")
        page.wait_for_timeout(120)

    before_win = read_logs_badge()
    with page.expect_response(lambda r: "/api/problems?" in r.url and "window=24h" in r.url and r.status == 200):
        page.locator("#filter-window").select_option("24h")
    page.wait_for_timeout(120)
    after_win_badge = read_logs_badge()
    assert after_win_badge == before_win, (
        f"M3 BUG: #tab-logs-count mutated under window=24h: {before_win!r} -> {after_win_badge!r}"
    )
    with page.expect_response(lambda r: "/api/problems?" in r.url and "window=all" in r.url and r.status == 200):
        page.locator("#filter-window").select_option("all")
    page.wait_for_timeout(120)

    before_kind = read_logs_badge()
    with page.expect_response(lambda r: "/api/problems?" in r.url and "kind=silent_pattern" in r.url and r.status == 200):
        page.locator('[data-kind="silent_pattern"]').click()
    page.wait_for_timeout(120)
    after_kind_badge = read_logs_badge()
    assert after_kind_badge == before_kind, (
        f"M3 BUG: #tab-logs-count mutated under kind=silent_pattern: {before_kind!r} -> {after_kind_badge!r}"
    )
    with page.expect_response(lambda r: "/api/problems?" in r.url and "kind=all" in r.url and r.status == 200):
        page.locator('[data-kind="all"]').click()
    page.wait_for_timeout(120)

    before_cat = read_logs_badge()
    with page.expect_response(lambda r: "/api/problems?" in r.url and "category=cli_output_spill" in r.url and r.status == 200):
        page.locator("#filter-category").select_option("cli_output_spill")
    page.wait_for_timeout(120)
    after_cat_badge = read_logs_badge()
    assert after_cat_badge == before_cat, (
        f"M3 BUG: #tab-logs-count mutated under category=cli_output_spill: {before_cat!r} -> {after_cat_badge!r}"
    )
    with page.expect_response(lambda r: "/api/problems?" in r.url and "category=" not in r.url and r.status == 200):
        page.locator("#filter-category").select_option("")
    page.wait_for_timeout(120)

    final_logs_badge = read_logs_badge()
    print(
        f"PASS Step 32_03 subset-clarity & badge checks "
        f"(open={api_open} [{open_err} err/{open_sil} silent/{open_man} manual], "
        f"regressed={api_reg} of {api_open} open, tab-logs-count stable at {final_logs_badge})"
    )


def check_favicons(base_url: str) -> None:
    with urllib.request.urlopen(f"{base_url}/favicon.svg", timeout=5) as resp:
        assert resp.status == 200, f"Expected 200 from /favicon.svg, got {resp.status}"
        ctype = resp.headers.get("Content-Type", "")
        assert "image/svg+xml" in ctype, f"Wrong Content-Type for /favicon.svg: {ctype!r}"
        svg = resp.read().decode("utf-8")
        assert "<svg" in svg and "#6D28D9" in svg and "#A855F7" in svg and "#FFFFFF" in svg and "#34D399" in svg and "<path" in svg, (
            f"favicon.svg missing vivid violet ECG pulse geometry: {svg}"
        )
        assert "#38bdf8" not in svg and "M28.5 14" not in svg, (
            "favicon.svg must not contain legacy cyan A icon"
        )
    with urllib.request.urlopen(f"{base_url}/favicon.ico", timeout=5) as resp:
        assert resp.status == 200, f"Expected 200 from /favicon.ico, got {resp.status}"
        ctype = resp.headers.get("Content-Type", "")
        assert "image/x-icon" in ctype, f"Wrong Content-Type for /favicon.ico: {ctype!r}"
        ico = resp.read()
        assert len(ico) > 100 and ico[:4] == b"\x00\x00\x01\x00", (
            f"favicon.ico invalid ICO header/length: len={len(ico)}, head={ico[:4]!r}"
        )
        assert b"\x89PNG\r\n\x1a\n" in ico, "favicon.ico must wrap a valid 32x32 PNG image"
    with urllib.request.urlopen(f"{base_url}/logs.js", timeout=5) as resp:
        assert resp.status == 200, f"Expected 200 from /logs.js, got {resp.status}"
        ctype = resp.headers.get("Content-Type", "")
        assert "application/javascript" in ctype, f"Wrong Content-Type for /logs.js: {ctype!r}"
    print("PASS favicon & /logs.js checks (vivid violet ECG pulse /favicon.svg + 32x32 /favicon.ico)")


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

        # Verify <head> links both CSP-safe favicons + topbar brand logo uses /favicon.svg
        assert page.locator('head link[rel="icon"][href="/favicon.svg"]').count() == 1, (
            "Missing <link rel='icon' href='/favicon.svg'> in <head>"
        )
        assert page.locator('head link[rel="icon"][href="/favicon.ico"]').count() == 1, (
            "Missing <link rel='icon' href='/favicon.ico'> in <head>"
        )
        brand_logo_ok = page.evaluate(
            "() => { const i = document.querySelector('img.brand-logo[src=\"/favicon.svg\"]'); return Boolean(i && i.complete && i.naturalWidth > 0); }"
        )
        assert brand_logo_ok, "Topbar brand-logo <img src='/favicon.svg'> missing or failed to load"
        assert page.locator("#tab-logs").count() == 1, "Missing #tab-logs (Complete Log tab)"
        assert "is-hidden" not in (page.locator("#problems-grouping-banner").get_attribute("class") or ""), (
            "Problems grouping clarifier banner must be visible"
        )

        # Solved card must NOT embed hardcoded Occurrences (7d); dynamic pill lives in filter bar
        solved_card_txt = page.locator("#kpi-solved").text_content() or ""
        assert "Occurrences (7d)" not in solved_card_txt, (
            f"SOLVED card must not embed hardcoded Occurrences (7d): {solved_card_txt!r}"
        )
        occ_pill_txt = page.locator("#problems-occ-pill").text_content() or ""
        assert "Occurrences (All):" in occ_pill_txt, f"Expected dynamic Occurrences (All) pill, got {occ_pill_txt!r}"

        # Verify client_mcp_error & Step 30 active detectors exist in detector filter dropdown
        for det in ("client_mcp_error", "duplicate_file_read", "uncached_input_spike", "chunked_full_file_split"):
            assert page.locator(f'#filter-category option[value="{det}"]').count() == 1, (
                f"Missing {det} option in #filter-category"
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

        # 1b. Step 32_03 M2, M2b, M3 subset-clarity & badge stability checks (before Tab 2 loads!)
        check_step32_subset_clarity_and_badges(page)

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

        # Detector dropdown filter check (dedicated category param, never hijacks #filter-q!)
        page.locator("#filter-category").select_option("client_mcp_error")
        page.wait_for_timeout(200)
        assert "category=client_mcp_error" in page.url and "q=client_mcp_error" not in page.url, (
            f"Expected dedicated category=client_mcp_error in URL, got {page.url}"
        )
        assert page.locator("#filter-q").input_value() == "", "#filter-category must not overwrite #filter-q"
        page.locator("#filter-category").select_option("cli_output_spill")
        page.wait_for_timeout(200)
        assert "category=cli_output_spill" in page.url, f"Expected category=cli_output_spill in URL, got {page.url}"
        # Test mixed-case category persistence if present
        mixed_opt = page.evaluate(
            "() => Array.from(document.querySelectorAll('#filter-category option')).map(o => o.value).find(v => /[A-Z]/.test(v)) || ''"
        )
        if mixed_opt:
            page.locator("#filter-category").select_option(mixed_opt)
            page.wait_for_timeout(250)
            assert page.locator("#filter-category").input_value() == mixed_opt, (
                f"Mixed-case category {mixed_opt!r} reset unexpectedly to {page.locator('#filter-category').input_value()!r}"
            )
        page.locator("#filter-category").select_option("")
        page.wait_for_timeout(250)

        # Dynamic Occurrences (<window>) pill label updates with Time filter
        page.locator("#filter-window").select_option("24h")
        page.wait_for_function(
            "() => (document.getElementById('problems-occ-pill').textContent || '').includes('Occurrences (24h):')",
            timeout=8000,
        )
        occ_24h_txt = page.locator("#problems-occ-pill").text_content() or ""
        assert "Occurrences (24h):" in occ_24h_txt, f"Expected Occurrences (24h) pill, got {occ_24h_txt!r}"
        page.locator("#filter-window").select_option("all")
        page.wait_for_function(
            "() => (document.getElementById('problems-occ-pill').textContent || '').includes('Occurrences (All):')",
            timeout=8000,
        )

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
            # Test Affected Files expand toggle when >25 files exist (zero 25-file backend cap!)
            toggle_files_btn = page.locator("#btn-drawer-toggle-files")
            if "is-hidden" not in (toggle_files_btn.get_attribute("class") or ""):
                before_files = page.locator("#drawer-files-tbody tr").count()
                toggle_files_btn.scroll_into_view_if_needed()
                toggle_files_btn.click()
                page.wait_for_function(
                    f"() => document.querySelectorAll('#drawer-files-tbody tr').length > {before_files}",
                    timeout=5000,
                )
                assert page.locator("#drawer-files-tbody tr").count() > 25, "Show all files toggle did not expand >25 files"

            # Test Load more button & sort toggle when problem has >50 occurrences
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
                page.locator("#drawer-occ-sort").select_option("oldest")
                page.wait_for_timeout(250)
                page.locator("#drawer-occ-sort").select_option("newest")
                page.wait_for_timeout(250)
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

        # 4. Project Detail Modal check (filter consistency + zero "0 Occurrences" drawer bug!)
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
                modal_txt = page.locator("#project-modal-body").text_content() or ""
                assert "Actionable Fallbacks" in modal_txt, f"Project modal missing Actionable Fallbacks: {modal_txt[:300]}"
                shot_proj = screenshots_dir / "monitor_project_modal_1440x900.png"
                page.screenshot(path=str(shot_proj), full_page=False)
                saved.append(shot_proj)
                # Click first problem inside Inspect Project modal -> drawer MUST NOT show 0 occurrences!
                modal_prob_rows = page.locator("#project-modal-body .mini-row.is-clickable")
                if modal_prob_rows.count() > 0:
                    modal_prob_rows.first.click()
                    page.wait_for_selector("#problem-drawer:not(.is-hidden)", timeout=8000)
                    page.wait_for_function(
                        "() => !document.getElementById('drawer-title').textContent.includes('Loading')",
                        timeout=8000,
                    )
                    occ_val = (
                        page.locator("#drawer-meta-grid .kv-item").first.locator(".kv-val").text_content() or "0"
                    ).replace(",", "").strip()
                    assert occ_val.isdigit() and int(occ_val) > 0, (
                        f"Clicking problem from Inspect Project modal opened broken 0-occurrence drawer: {occ_val!r}"
                    )
                    page.keyboard.press("Escape")
                    page.wait_for_selector("#problem-drawer.is-hidden", state="attached", timeout=4000)
                else:
                    page.keyboard.press("Escape")
                    page.wait_for_selector("#project-modal.is-hidden", state="attached", timeout=4000)
                page.locator("#filter-project").select_option("")
                page.wait_for_timeout(250)

        # 5. Telemetry & Gain Tab (reconciled additive math, unified verdicts, byCommand, routing split, shared project filter)
        page.locator("#tab-stats").click()
        page.wait_for_selector("#panel-stats:not(.is-hidden)", timeout=5000)
        page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
        page.wait_for_timeout(150)
        assert "tab=stats" in page.url, f"Expected tab=stats in URL, got {page.url}"
        assert page.locator("#stats-toggle-hide-ephemeral").is_checked(), "Stats hide-ephemeral toggle must match Problems tab default"
        with urllib.request.urlopen(f"{base_url}/api/stats?hide_ephemeral=1", timeout=10) as sr:
            api_stats_all = json.loads(sr.read().decode("utf-8"))
        gg_api = api_stats_all.get("globalGain", {})
        # Verify exact additive equations from live API
        rn = int(gg_api.get("totalRealisticNativeCl100k", 0))
        ra = int(gg_api.get("totalRealisticAiceCl100k", 0))
        rs = int(gg_api.get("totalRealisticSavedCl100k", 0))
        meas_tax = int(gg_api.get("measuredSystemicTaxCl100k", 0))
        mod_tax = int(gg_api.get("modeledReplayTaxCl100k", 0))
        tot_tax = int(gg_api.get("totalSystemicTaxCl100k", 0))
        net_e2e = int(gg_api.get("netEndToEndSavedCl100k", 0))
        assert rn - ra == rs, f"API additive mismatch rn-ra!=rs: {rn}-{ra}!={rs}"
        assert meas_tax + mod_tax == tot_tax, f"API tax split mismatch: {meas_tax}+{mod_tax}!={tot_tax}"
        assert rs - tot_tax == net_e2e, f"API net mismatch rs-tax!=net: {rs}-{tot_tax}!={net_e2e}"

        expected_ops_str = f"{int(gg_api.get('totalOperations', 0)):,}"
        kpi_text = page.locator("#stats-kpi-strip").text_content() or ""
        gain_text = page.locator("#stats-gain-body").text_content() or ""
        honest_text = page.locator("#stats-honest-body").text_content() or ""
        routing_text = page.locator("#stats-routing-body").text_content() or ""
        by_cmd_text = page.locator("#stats-by-command-tbody").text_content() or ""
        assert expected_ops_str in gain_text, (
            f"Stats All-time view showed stale filtered ops! expected {expected_ops_str} in {gain_text!r}"
        )
        for label in ("Realistic Native", "AICE Total (incl. write wire)", "Direct Token Delta", "Measured Overhead", "Modeled 0.1× Replay", "Net End-to-End Delta"):
            assert label in gain_text, f"Token Savings card missing reconciled label {label!r}: {gain_text!r}"
        assert "Native Cl100k" not in gain_text, f"Headline gain card must demote raw legacy Native Cl100k: {gain_text!r}"
        assert "Median Delta (p50)" in honest_text, f"Honest Economics Distribution missing Median Delta: {honest_text}"
        assert "% Calls Losing Tokens" in honest_text, f"Honest Economics Distribution missing losing %: {honest_text}"
        assert "Neutral Calls (0 tok)" in honest_text, f"Honest Economics Distribution missing Neutral Calls: {honest_text}"
        assert "Outlier Concentration" in honest_text, f"Honest Economics Distribution missing outlier concentration: {honest_text}"
        assert "Actionable Fallbacks" in routing_text and "Expected / Configured Bypasses" in routing_text, (
            f"Routing card missing human-readable actionable vs expected split: {routing_text!r}"
        )
        assert "non Voluntary Pct" not in routing_text and "direct Ops" not in routing_text, (
            f"Routing card leaked raw camelCase keys: {routing_text!r}"
        )
        if int(gg_api.get("totalOperations", 0)) > 0:
            assert "Total (SUM)" in by_cmd_text, f"byCommand table missing Total (SUM) row: {by_cmd_text!r}"

        gain_verdict_el = page.locator("#stats-gain-verdict")
        gain_verdict_txt = (gain_verdict_el.text_content() or "").strip()
        gain_verdict_cls = gain_verdict_el.get_attribute("class") or ""
        honest_verdict_txt = (page.locator("#stats-honest-verdict").text_content() or "").strip()
        honest_verdict_cls = page.locator("#stats-honest-verdict").get_attribute("class") or ""
        # Never show green TOKEN-REDUCING beside red MAJORITY LOSING!
        assert not ("is-healthy" in gain_verdict_cls and "is-danger" in honest_verdict_cls), (
            f"Contradicting verdicts! left={gain_verdict_txt!r} ({gain_verdict_cls}) right={honest_verdict_txt!r} ({honest_verdict_cls})"
        )
        if "OUTLIER-SKEWED" in gain_verdict_txt:
            assert "OUTLIER-SKEWED" in honest_verdict_txt and "is-danger" in gain_verdict_cls and "is-danger" in honest_verdict_cls, (
                f"OUTLIER-SKEWED must match across both cards: left={gain_verdict_txt!r} right={honest_verdict_txt!r}"
            )
        if "NET-POSITIVE (HIGH SPLICE ERR)" in gain_verdict_txt:
            assert "is-warn" in gain_verdict_cls and "is-danger" not in gain_verdict_cls, (
                f"NET-POSITIVE (HIGH SPLICE ERR) must render amber warning badge, got: {gain_verdict_cls}"
            )
            assert "is-healthy" not in honest_verdict_cls, (
                "Honest Distribution card must not contradict NET-POSITIVE (HIGH SPLICE ERR) with a green healthy badge"
            )
        # Verify Stats project selector filters /api/stats and updates URL + topbar badge
        stats_proj_opts = page.locator("#stats-filter-project option")
        if stats_proj_opts.count() > 1:
            sp_val = stats_proj_opts.nth(1).get_attribute("value") or ""
            if sp_val:
                page.locator("#stats-filter-project").select_option(sp_val)
                page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
                assert "project=" in page.url, f"Expected project= in URL after Stats project select: {page.url}"
                page.locator("#stats-filter-project").select_option("")
                page.wait_for_selector("#stats-content:not(.is-hidden)", timeout=15000)
        shot3 = screenshots_dir / "monitor_stats_1440x900.png"
        page.screenshot(path=str(shot3), full_page=False)
        saved.append(shot3)
        shot3_full = screenshots_dir / "monitor_stats_full_1440x900.png"
        page.screenshot(path=str(shot3_full), full_page=True)
        saved.append(shot3_full)

        # Step 31 Zero-Hiding Stats checks: ALL categories, ALL anomalies, ALL projects rendered (0 silent caps!)
        rendered_cats = page.locator("#stats-categories-body .bar-item").count()
        expected_cats = len(api_stats_all.get("topCategories", []))
        assert rendered_cats == expected_cats, (
            f"Stats categories silently capped: rendered={rendered_cats} vs api={expected_cats}"
        )
        rendered_anoms = page.locator("#stats-anomalies-body .anomaly-item").count()
        expected_anoms = len(api_stats_all.get("anomalies", []))
        assert rendered_anoms == expected_anoms, (
            f"Stats anomalies silently capped: rendered={rendered_anoms} vs api={expected_anoms}"
        )
        rendered_projs = page.locator("#stats-projects-tbody tr.is-clickable").count()
        expected_projs = len(api_stats_all.get("projects", []))
        assert rendered_projs == expected_projs, (
            f"Stats projects silently capped: rendered={rendered_projs} vs api={expected_projs}"
        )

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

        # 5a. Step 31 Complete Log Tab E2E: clickable header -> Raw Errors, stream switching, row expand, 1-click View Logs
        err_jump = page.locator('#history-coverage-banner [data-cov-jump="errors"]')
        assert err_jump.count() == 1, "Missing clickable raw errors jump in header breakdown bar"
        err_jump.click()
        page.wait_for_selector("#panel-logs:not(.is-hidden)", timeout=8000)
        page.wait_for_function(
            "() => !document.getElementById('logs-results-summary').textContent.includes('Loading')",
            timeout=10000,
        )
        assert "tab=logs" in page.url and "stream=errors" in page.url, (
            f"Clicking raw errors header must open tab=logs&stream=errors, got: {page.url}"
        )
        assert "is-active" in (page.locator('#logs-stream-pills [data-log-stream="errors"]').get_attribute("class") or "")
        with urllib.request.urlopen(f"{base_url}/api/logs?stream=errors&hide_ephemeral=1", timeout=10) as lr:
            api_err_logs = json.loads(lr.read().decode("utf-8"))
        err_total_api = int(api_err_logs.get("totalMatched", 0))
        logs_sum_txt = page.locator("#logs-results-summary").text_content() or ""
        assert f"of {err_total_api:,}" in logs_sum_txt, (
            f"Complete Log Raw Errors count mismatch: expected {err_total_api:,} in {logs_sum_txt!r}"
        )
        # Expand first log row and confirm full untruncated detail inspector renders
        log_rows = page.locator("#logs-list .log-row")
        if log_rows.count() > 0:
            log_rows.first.click()
            page.wait_for_selector("#logs-list .log-row-detail .log-full-message", timeout=5000)
            assert page.locator("#logs-list .log-row-detail script, #logs-list .log-row-detail img").count() == 0
            shot_logs_exp = screenshots_dir / "monitor_logs_expanded_1440x900.png"
            page.screenshot(path=str(shot_logs_exp), full_page=False)
            saved.append(shot_logs_exp)

        # Switch streams (All Events, Operations / Gains, Hook Routing) + test unchecking Hide temp/ephemeral
        page.locator('#logs-stream-pills [data-log-stream="all"]').click()
        page.wait_for_function(
            "() => (document.querySelector('#logs-stream-pills [data-log-stream=\"all\"]').className || '').includes('is-active')",
            timeout=8000,
        )
        page.wait_for_timeout(200)
        if int(api_err_logs.get("ephemeralExcluded", {}).get("total", 0)) > 0:
            before_eph = (page.locator('#logs-stream-pills [data-log-stream="all"] .stream-pill-count').text_content() or "0").replace(",", "").strip()
            page.locator("#logs-toggle-hide-ephemeral").uncheck()
            page.wait_for_function(
                f"() => Number(((document.querySelector('#logs-stream-pills [data-log-stream=\"all\"] .stream-pill-count') || {{}}).textContent || '0').replace(/,/g, '')) > {int(before_eph or '0')}",
                timeout=8000,
            )
            assert "hide_ephemeral=0" in page.url, f"Expected hide_ephemeral=0 in URL: {page.url}"
            page.locator("#logs-toggle-hide-ephemeral").check()
            page.wait_for_timeout(250)
        overflow_logs_1440 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_logs_1440 <= 2, f"Horizontal overflow at 1440x900 (Complete Log): {overflow_logs_1440}px"
        shot_logs = screenshots_dir / "monitor_logs_1440x900.png"
        page.screenshot(path=str(shot_logs), full_page=False)
        saved.append(shot_logs)

        page.locator('#logs-stream-pills [data-log-stream="gains"]').click()
        page.wait_for_timeout(250)
        page.locator('#logs-stream-pills [data-log-stream="routing"]').click()
        page.wait_for_timeout(250)
        page.locator('#logs-stream-pills [data-log-stream="all"]').click()
        page.wait_for_timeout(250)

        # Return to Problems and test 1-click "View N logs ->" from first problem row
        page.locator("#tab-problems").click()
        page.wait_for_selector("#panel-problems:not(.is-hidden)", timeout=5000)
        page.wait_for_timeout(200)
        view_logs_btn = page.locator(".problem-row .btn-view-logs").first
        if view_logs_btn.count() > 0:
            view_logs_btn.click()
            page.wait_for_selector("#panel-logs:not(.is-hidden)", timeout=8000)
            page.wait_for_selector("#logs-fp-chip:not(.is-hidden)", timeout=8000)
            page.locator("#btn-logs-clear-fp").click()
            page.wait_for_selector("#logs-fp-chip.is-hidden", state="attached", timeout=5000)
            page.locator("#tab-problems").click()
            page.wait_for_selector("#panel-problems:not(.is-hidden)", timeout=5000)
            page.wait_for_timeout(200)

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

            # 6b. Scoped 1-Click Archive Pre-Version History modal & POST /api/problems/bulk-solve
            bulk_btn = page.locator("#btn-bulk-solve")
            if "is-hidden" not in (bulk_btn.get_attribute("class") or ""):
                # Verify badge count matches /api/problems bulkSolvePreview.eligibleCount 1:1
                with urllib.request.urlopen(f"{base_url}/api/problems?hide_ephemeral=1", timeout=10) as pr:
                    api_probs = json.loads(pr.read().decode("utf-8"))
                expected_n = int(api_probs.get("bulkSolvePreview", {}).get("eligibleCount", 0))
                btn_txt = bulk_btn.text_content() or ""
                assert f"({expected_n:,})" in btn_txt, (
                    f"Bulk-solve button badge {btn_txt!r} != API bulkSolvePreview.eligibleCount ({expected_n})"
                )
                bulk_btn.click()
                page.wait_for_selector("#bulk-solve-modal:not(.is-hidden)", timeout=4000)
                modal_sum = page.locator("#bulk-solve-summary").text_content() or ""
                assert "Scope:" in modal_sum and f"Exactly {expected_n:,}" in modal_sum, (
                    f"Bulk-solve modal must display exact scope and count ({expected_n}): {modal_sum!r}"
                )
                shot_bulk = screenshots_dir / "monitor_bulk_solve_modal_1440x900.png"
                page.screenshot(path=str(shot_bulk), full_page=False)
                saved.append(shot_bulk)
                page.locator("#bulk-solve-confirm").click()
                page.wait_for_selector("#bulk-solve-modal.is-hidden", state="attached", timeout=10000)
                page.wait_for_timeout(350)

        # 7. Narrow viewport 900x900 check (ALL 3 TABS: Problems, Complete Log & Stats!)
        page.set_viewport_size({"width": 900, "height": 900})
        page.wait_for_timeout(300)
        overflow_900 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_900 <= 2, f"Horizontal overflow at 900x900 (Problems): {overflow_900}px"
        shot4 = screenshots_dir / "monitor_problems_900x900.png"
        page.screenshot(path=str(shot4), full_page=False)
        saved.append(shot4)

        page.locator("#tab-logs").click()
        page.wait_for_selector("#panel-logs:not(.is-hidden)", timeout=5000)
        page.wait_for_timeout(250)
        overflow_logs_900 = page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        assert overflow_logs_900 <= 2, f"Horizontal overflow at 900x900 (Complete Log): {overflow_logs_900}px"
        shot_logs_900 = screenshots_dir / "monitor_logs_900x900.png"
        page.screenshot(path=str(shot_logs_900), full_page=False)
        saved.append(shot_logs_900)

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
    check_favicons(base_url)
    saved = run_browser_suite(base_url, Path(args.screenshots_dir), args.test_mutations)
    print(f"PASS Playwright E2E suite ({len(saved)} screenshots saved):")
    for s in saved:
        print(f"  {s}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
