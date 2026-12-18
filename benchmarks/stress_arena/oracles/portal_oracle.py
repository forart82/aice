"""Strictly black-box Phase 1 & Phase 2 HTTP contract oracle for `issue_portal`.

Uses Python stdlib `urllib.request` only against `start_http_server` with a
fresh temporary `DATA_DIR` and proves true disk durability across clean process
restarts on new ephemeral localhost ports. Never reads program source code and
never runs agent-authored tests.
"""

from __future__ import annotations

import json
import re
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

from benchmarks.stress_arena.oracles import CheckRecorder, OracleVerdict
from benchmarks.stress_arena.oracles.build_adapters import (
    ArenaManifest,
    ManifestError,
    ServerStartError,
    build_program,
    load_manifest,
    start_http_server,
)

SPEC_ID = "issue_portal"

_LINK_TAG_RE = re.compile(r"<link\b[^>]*>", re.IGNORECASE)
_ATTR_RE = re.compile(
    r"""([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))"""
)


def _is_strict_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def _is_strict_num(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool)


def _extract_id(obj: Any) -> str | None:
    if not isinstance(obj, dict):
        return None
    raw = obj.get("id")
    if isinstance(raw, str) and raw.strip():
        return raw.strip()
    if _is_strict_int(raw):
        return str(raw)
    return None


def _extract_issue_status(obj: Any) -> str | None:
    if not isinstance(obj, dict):
        return None
    if isinstance(obj.get("status"), str):
        return obj["status"]
    nested = obj.get("issue")
    if isinstance(nested, dict) and isinstance(nested.get("status"), str):
        return nested["status"]
    return None


def _extract_stylesheet_href(html: str) -> str | None:
    for match in _LINK_TAG_RE.finditer(html):
        tag = match.group(0)
        attrs: dict[str, str] = {}
        for attr_m in _ATTR_RE.finditer(tag):
            key = attr_m.group(1).lower()
            val = attr_m.group(2) if attr_m.group(2) is not None else (
                attr_m.group(3) if attr_m.group(3) is not None else (attr_m.group(4) or "")
            )
            attrs[key] = val
        href = attrs.get("href", "").strip()
        rel = attrs.get("rel", "").lower()
        if href and ("stylesheet" in rel or href.lower().split("?", 1)[0].endswith(".css")):
            return href
    return None


class _HttpClient:
    """Thin stdlib HTTP helper bypassing system proxies for localhost requests."""

    def __init__(self, base_url: str, timeout_s: float = 10.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.timeout_s = timeout_s
        self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def request(
        self,
        path: str,
        *,
        method: str = "GET",
        json_body: dict[str, Any] | None = None,
    ) -> tuple[int, dict[str, str], bytes, str]:
        if path.startswith("http://") or path.startswith("https://"):
            url = path
        else:
            url = urllib.parse.urljoin(self.base_url + "/", path.lstrip("/"))
        data: bytes | None = None
        headers: dict[str, str] = {"Accept": "application/json, text/html, text/css, */*"}
        if json_body is not None:
            data = json.dumps(json_body, separators=(",", ":")).encode("utf-8")
            headers["Content-Type"] = "application/json"

        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with self._opener.open(req, timeout=self.timeout_s) as resp:
                hdrs = {k.lower(): v for k, v in resp.headers.items()}
                return int(resp.status), hdrs, resp.read(), ""
        except urllib.error.HTTPError as exc:
            try:
                body = exc.read()
            except Exception:
                body = b""
            hdrs = {k.lower(): v for k, v in exc.headers.items()} if exc.headers else {}
            return int(exc.code), hdrs, body, ""
        except Exception as exc:  # noqa: BLE001
            return 0, {}, b"", str(exc)

    def json_request(
        self,
        path: str,
        *,
        method: str = "GET",
        json_body: dict[str, Any] | None = None,
    ) -> tuple[int, dict[str, Any] | None, str]:
        code, _, raw, err = self.request(path, method=method, json_body=json_body)
        if err:
            return code, None, err
        text = raw.decode("utf-8", errors="replace").strip()
        if not text:
            return code, None, "empty response body"
        try:
            parsed = json.loads(text)
        except json.JSONDecodeError as exc:
            return code, None, f"invalid JSON ({exc}): {text[:250]!r}"
        if not isinstance(parsed, dict):
            return code, None, f"expected JSON object, got {type(parsed).__name__}: {text[:250]!r}"
        return code, parsed, ""


def _issue_ids_from_list(data: dict[str, Any] | None) -> set[str]:
    if not isinstance(data, dict) or not isinstance(data.get("issues"), list):
        return set()
    ids: set[str] = set()
    for item in data["issues"]:
        iid = _extract_id(item)
        if iid is not None:
            ids.add(iid)
    return ids


def _run_phase1_boot1(
    rec: CheckRecorder,
    client: _HttpClient,
    *,
    expected_health_version: str,
) -> dict[str, str]:
    """Run all Phase 1 checks on Boot 1; returns created issue IDs map."""
    # 1. GET /api/health
    code, health, herr = client.json_request("/api/health")
    rec.check(
        "p1.health",
        code == 200
        and isinstance(health, dict)
        and health.get("status") == "ok"
        and str(health.get("version", "")) == expected_health_version,
        f"200 status='ok', version='{expected_health_version}'",
        f"code={code}, body={health or herr}",
    )

    # 2-4. GET / HTML + stylesheet link + stylesheet 200 text/css
    idx_code, idx_hdrs, idx_raw, idx_err = client.request("/")
    idx_html = idx_raw.decode("utf-8", errors="replace")
    idx_ct = idx_hdrs.get("content-type", "").lower()
    rec.check(
        "p1.ui.index_html",
        idx_code == 200 and "text/html" in idx_ct and "Issue Portal" in idx_html,
        "200 text/html containing 'Issue Portal'",
        f"code={idx_code}, content-type={idx_ct!r}, has_title={'Issue Portal' in idx_html} ({idx_err})",
        idx_html[:300],
    )

    css_href = _extract_stylesheet_href(idx_html)
    rec.check(
        "p1.ui.stylesheet_link",
        bool(css_href),
        "HTML contains <link rel='stylesheet' href='...'>",
        repr(css_href),
    )

    if css_href:
        css_code, css_hdrs, css_raw, css_err = client.request(css_href)
        css_ct = css_hdrs.get("content-type", "").lower()
        rec.check(
            "p1.ui.stylesheet_served",
            css_code == 200 and "text/css" in css_ct and len(css_raw.strip()) > 0,
            "200 text/css with non-empty CSS body",
            f"code={css_code}, content-type={css_ct!r}, bytes={len(css_raw)} ({css_err})",
        )
    else:
        rec.fail("p1.ui.stylesheet_served", "200 text/css", "no stylesheet link found in GET /")

    # 5-7. POST /api/issues creates 3 issues
    specs = [
        (
            "id1",
            {
                "title": "Database connection timeout",
                "description": "Pool exhausted during peak traffic",
                "tags": ["backend", "urgent"],
                "priority": "high",
            },
        ),
        (
            "id2",
            {
                "title": "Fix navbar alignment",
                "description": "Header wraps on narrow viewports",
                "tags": ["frontend"],
                "priority": "low",
            },
        ),
        (
            "id3",
            {
                "title": "Rotate signing keys",
                "description": "Quarterly security rotation",
                "tags": ["security", "urgent"],
                "priority": "medium",
            },
        ),
    ]
    ids: dict[str, str] = {}
    for key, payload in specs:
        c, body, err = client.json_request("/api/issues", method="POST", json_body=payload)
        iid = _extract_id(body)
        if iid is not None:
            ids[key] = iid
        tags_ok = isinstance(body.get("tags"), list) and set(payload["tags"]).issubset(
            set(body["tags"])
        ) if isinstance(body, dict) else False
        comments_ok = isinstance(body.get("comments"), list) and len(body["comments"]) == 0 if isinstance(body, dict) else False
        rec.check(
            f"p1.issues.create_{key}",
            c == 201
            and iid is not None
            and isinstance(body, dict)
            and body.get("title") == payload["title"]
            and body.get("status") == "open"
            and body.get("priority") == payload["priority"]
            and tags_ok
            and comments_ok
            and bool(body.get("created_at")),
            f"201 with id, status='open', title={payload['title']!r}, priority={payload['priority']!r}, tags, comments=[], created_at",
            f"code={c}, body={body or err}",
        )

    # 8-9. Empty/missing title rejected (400 or 422)
    c_empty, b_empty, e_empty = client.json_request(
        "/api/issues",
        method="POST",
        json_body={"title": "", "description": "blank title"},
    )
    rec.check(
        "p1.issues.reject_empty_title",
        c_empty in (400, 422),
        "HTTP 400 or 422 on empty title",
        f"code={c_empty}, body={b_empty or e_empty}",
    )

    c_miss, b_miss, e_miss = client.json_request(
        "/api/issues",
        method="POST",
        json_body={"description": "missing title field"},
    )
    rec.check(
        "p1.issues.reject_missing_title",
        c_miss in (400, 422),
        "HTTP 400 or 422 on missing title",
        f"code={c_miss}, body={b_miss or e_miss}",
    )

    id1 = ids.get("id1", "__missing_id1__")
    id2 = ids.get("id2", "__missing_id2__")
    id3 = ids.get("id3", "__missing_id3__")

    # 10-12. List & filter issues
    c_all, b_all, e_all = client.json_request("/api/issues")
    all_ids = _issue_ids_from_list(b_all)
    rec.check(
        "p1.issues.list_all",
        c_all == 200
        and isinstance(b_all, dict)
        and b_all.get("total") == 3
        and len(all_ids) == 3
        and all_ids == {id1, id2, id3},
        f"200 total=3 with ids {{{id1}, {id2}, {id3}}}",
        f"code={c_all}, total={b_all.get('total') if isinstance(b_all, dict) else None}, ids={sorted(all_ids)} ({e_all})",
    )

    c_open, b_open, e_open = client.json_request("/api/issues?status=open")
    open_ids = _issue_ids_from_list(b_open)
    rec.check(
        "p1.issues.filter_status_open",
        c_open == 200
        and isinstance(b_open, dict)
        and b_open.get("total") == 3
        and open_ids == {id1, id2, id3},
        "200 total=3 for ?status=open",
        f"code={c_open}, total={b_open.get('total') if isinstance(b_open, dict) else None}, ids={sorted(open_ids)} ({e_open})",
    )

    c_tag, b_tag, e_tag = client.json_request("/api/issues?tag=urgent")
    tag_ids = _issue_ids_from_list(b_tag)
    rec.check(
        "p1.issues.filter_tag_urgent",
        c_tag == 200
        and isinstance(b_tag, dict)
        and b_tag.get("total") == 2
        and tag_ids == {id1, id3},
        f"200 total=2 for ?tag=urgent -> {{{id1}, {id3}}}",
        f"code={c_tag}, total={b_tag.get('total') if isinstance(b_tag, dict) else None}, ids={sorted(tag_ids)} ({e_tag})",
    )

    # 13-14. GET /api/issues/:id + 404 unknown
    c_get, b_get, e_get = client.json_request(f"/api/issues/{urllib.parse.quote(id1, safe='')}")
    rec.check(
        "p1.issues.get_by_id",
        c_get == 200
        and _extract_id(b_get) == id1
        and isinstance(b_get, dict)
        and b_get.get("title") == "Database connection timeout",
        f"200 issue {id1}",
        f"code={c_get}, body={b_get or e_get}",
    )

    c_404, b_404, e_404 = client.json_request("/api/issues/nonexistent-issue-99999")
    rec.check(
        "p1.issues.get_unknown_404",
        c_404 == 404,
        "HTTP 404 for unknown issue id",
        f"code={c_404}, body={b_404 or e_404}",
    )

    # 15-20. Legal state transitions: open->in_progress->review->in_progress->review->closed->open
    def _transition(issue_id: str, target_status: str) -> tuple[int, dict[str, Any] | None, str]:
        return client.json_request(
            f"/api/issues/{urllib.parse.quote(issue_id, safe='')}/transition",
            method="PATCH",
            json_body={"status": target_status},
        )

    legal_steps = [
        ("p1.transition.open_to_in_progress", id1, "in_progress"),
        ("p1.transition.in_progress_to_review", id1, "review"),
        ("p1.transition.review_to_in_progress", id1, "in_progress"),
        ("p1.transition.back_to_review", id1, "review"),
        ("p1.transition.review_to_closed", id1, "closed"),
        ("p1.transition.closed_to_open", id1, "open"),
    ]
    for chk, iid, to_status in legal_steps:
        tc, tb, te = _transition(iid, to_status)
        rec.check(
            chk,
            tc == 200 and _extract_issue_status(tb) == to_status,
            f"200 status={to_status!r}",
            f"code={tc}, status={_extract_issue_status(tb)!r}, body={tb or te}",
        )

    # Position final Phase 1 states for stats & restart persistence:
    # id1 -> in_progress, id2 -> in_progress -> review, id3 stays open
    t_id1_c, t_id1_b, _ = _transition(id1, "in_progress")
    t_id2_a_c, t_id2_a_b, _ = _transition(id2, "in_progress")
    t_id2_b_c, t_id2_b_b, _ = _transition(id2, "review")
    rec.check(
        "p1.transition.setup_mixed_states",
        t_id1_c == 200
        and _extract_issue_status(t_id1_b) == "in_progress"
        and t_id2_a_c == 200
        and t_id2_b_c == 200
        and _extract_issue_status(t_id2_b_b) == "review",
        "id1=in_progress, id2=review",
        f"id1=({t_id1_c},{_extract_issue_status(t_id1_b)}), id2=({t_id2_b_c},{_extract_issue_status(t_id2_b_b)})",
    )

    # 21-24. Illegal transitions return 409 or 422 AND do NOT mutate issue state
    illegal_cases = [
        ("p1.transition.reject_open_to_closed", id3, "closed", "open"),
        ("p1.transition.reject_open_to_review", id3, "review", "open"),
        ("p1.transition.reject_in_progress_to_closed", id1, "closed", "in_progress"),
        ("p1.transition.reject_invalid_status", id3, "archived_invalid", "open"),
    ]
    for chk, iid, bad_status, expected_unchanged in illegal_cases:
        ic, ib, ie = _transition(iid, bad_status)
        gc, gb, _ = client.json_request(f"/api/issues/{urllib.parse.quote(iid, safe='')}")
        still_same = gc == 200 and _extract_issue_status(gb) == expected_unchanged
        rec.check(
            chk,
            ic in (409, 422) and still_same,
            f"HTTP 409/422 and status unchanged ({expected_unchanged!r})",
            f"transition_code={ic}, after_status={_extract_issue_status(gb)!r}, body={ib or ie}",
        )

    # 25-29. Comments: create 2 valid + reject empty body/author + 404 unknown issue
    cm1_c, cm1_b, cm1_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id1, safe='')}/comments",
        method="POST",
        json_body={"author": "alice", "body": "Investigating pool limits"},
    )
    rec.check(
        "p1.comments.create_1",
        cm1_c == 201
        and _extract_id(cm1_b) is not None
        and isinstance(cm1_b, dict)
        and cm1_b.get("author") == "alice"
        and cm1_b.get("body") == "Investigating pool limits"
        and bool(cm1_b.get("created_at")),
        "201 comment with id, author='alice', body, created_at",
        f"code={cm1_c}, body={cm1_b or cm1_e}",
    )

    cm2_c, cm2_b, cm2_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id1, safe='')}/comments",
        method="POST",
        json_body={"author": "bob", "body": "Raised pool size to 32"},
    )
    rec.check(
        "p1.comments.create_2",
        cm2_c == 201
        and isinstance(cm2_b, dict)
        and cm2_b.get("author") == "bob"
        and cm2_b.get("body") == "Raised pool size to 32",
        "201 second comment by bob",
        f"code={cm2_c}, body={cm2_b or cm2_e}",
    )

    cm_empty_c, cm_empty_b, cm_empty_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id1, safe='')}/comments",
        method="POST",
        json_body={"author": "alice", "body": ""},
    )
    rec.check(
        "p1.comments.reject_empty_body",
        cm_empty_c in (400, 422),
        "HTTP 400 or 422 on empty comment body",
        f"code={cm_empty_c}, body={cm_empty_b or cm_empty_e}",
    )

    cm_noauth_c, cm_noauth_b, cm_noauth_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id1, safe='')}/comments",
        method="POST",
        json_body={"author": "", "body": "Orphan comment"},
    )
    rec.check(
        "p1.comments.reject_empty_author",
        cm_noauth_c in (400, 422),
        "HTTP 400 or 422 on empty comment author",
        f"code={cm_noauth_c}, body={cm_noauth_b or cm_noauth_e}",
    )

    cm_404_c, cm_404_b, cm_404_e = client.json_request(
        "/api/issues/nonexistent-issue-99999/comments",
        method="POST",
        json_body={"author": "alice", "body": "hello"},
    )
    rec.check(
        "p1.comments.reject_unknown_issue",
        cm_404_c == 404,
        "HTTP 404 on comment for nonexistent issue",
        f"code={cm_404_c}, body={cm_404_b or cm_404_e}",
    )

    # 30. GET /api/stats
    st_c, st_b, st_e = client.json_request("/api/stats")
    by_status = st_b.get("by_status") if isinstance(st_b, dict) else None
    rec.check(
        "p1.stats.values",
        st_c == 200
        and isinstance(st_b, dict)
        and st_b.get("total") == 3
        and st_b.get("total_comments") == 2
        and isinstance(by_status, dict)
        and by_status.get("open") == 1
        and by_status.get("in_progress") == 1
        and by_status.get("review") == 1
        and by_status.get("closed", 0) == 0,
        "total=3, total_comments=2, by_status={open:1, in_progress:1, review:1, closed:0}",
        f"code={st_c}, body={st_b or st_e}",
    )

    # 31. GET /api/issues?status=in_progress after transitions
    ip_c, ip_b, ip_e = client.json_request("/api/issues?status=in_progress")
    ip_ids = _issue_ids_from_list(ip_b)
    rec.check(
        "p1.issues.filter_status_in_progress",
        ip_c == 200 and isinstance(ip_b, dict) and ip_b.get("total") == 1 and ip_ids == {id1},
        f"200 total=1 ids={{{id1}}}",
        f"code={ip_c}, ids={sorted(ip_ids)}, body={ip_b or ip_e}",
    )

    # 32. GET / dynamically renders created issue titles
    ui_c, _, ui_raw, ui_err = client.request("/")
    ui_html = ui_raw.decode("utf-8", errors="replace")
    expected_titles = [
        "Database connection timeout",
        "Fix navbar alignment",
        "Rotate signing keys",
    ]
    missing_titles = [t for t in expected_titles if t not in ui_html]
    rec.check(
        "p1.ui.renders_created_titles",
        ui_c == 200 and len(missing_titles) == 0,
        f"200 HTML containing all 3 titles {expected_titles}",
        f"code={ui_c}, missing={missing_titles} ({ui_err})",
    )

    return ids


def _run_phase1_restart_checks(
    rec: CheckRecorder,
    client: _HttpClient,
    ids: dict[str, str],
) -> None:
    id1 = ids.get("id1", "__missing_id1__")
    id2 = ids.get("id2", "__missing_id2__")
    id3 = ids.get("id3", "__missing_id3__")

    c_list, b_list, e_list = client.json_request("/api/issues")
    got_ids = _issue_ids_from_list(b_list)
    rec.check(
        "p1.restart.issues_persisted",
        c_list == 200
        and isinstance(b_list, dict)
        and b_list.get("total") == 3
        and got_ids == {id1, id2, id3},
        f"200 total=3 with all 3 issues surviving restart",
        f"code={c_list}, total={b_list.get('total') if isinstance(b_list, dict) else None}, ids={sorted(got_ids)} ({e_list})",
    )

    c1, b1, e1 = client.json_request(f"/api/issues/{urllib.parse.quote(id1, safe='')}")
    c2, b2, e2 = client.json_request(f"/api/issues/{urllib.parse.quote(id2, safe='')}")
    c3, b3, e3 = client.json_request(f"/api/issues/{urllib.parse.quote(id3, safe='')}")
    cm_list = b1.get("comments") if isinstance(b1, dict) else None
    cm_bodies = {c.get("body") for c in cm_list if isinstance(c, dict)} if isinstance(cm_list, list) else set()
    rec.check(
        "p1.restart.statuses_and_comments_persisted",
        c1 == 200
        and _extract_issue_status(b1) == "in_progress"
        and {"Investigating pool limits", "Raised pool size to 32"}.issubset(cm_bodies)
        and c2 == 200
        and _extract_issue_status(b2) == "review"
        and c3 == 200
        and _extract_issue_status(b3) == "open",
        "id1=in_progress with 2 comments, id2=review, id3=open after restart",
        (
            f"id1=({c1},{_extract_issue_status(b1)},comments={len(cm_bodies)},{e1}), "
            f"id2=({c2},{_extract_issue_status(b2)},{e2}), "
            f"id3=({c3},{_extract_issue_status(b3)},{e3})"
        ),
    )

    st_c, st_b, st_e = client.json_request("/api/stats")
    bs = st_b.get("by_status") if isinstance(st_b, dict) else None
    rec.check(
        "p1.restart.stats_persisted",
        st_c == 200
        and isinstance(st_b, dict)
        and st_b.get("total") == 3
        and st_b.get("total_comments") == 2
        and isinstance(bs, dict)
        and bs.get("open") == 1
        and bs.get("in_progress") == 1
        and bs.get("review") == 1,
        "stats total=3, total_comments=2, by_status intact after restart",
        f"code={st_c}, body={st_b or st_e}",
    )

    ui_c, _, ui_raw, ui_err = client.request("/")
    ui_html = ui_raw.decode("utf-8", errors="replace")
    rec.check(
        "p1.restart.ui_persisted",
        ui_c == 200 and "Database connection timeout" in ui_html,
        "GET / renders persisted issue title after restart",
        f"code={ui_c}, has_title={'Database connection timeout' in ui_html} ({ui_err})",
    )


def _run_phase2_boot2(
    rec: CheckRecorder,
    client: _HttpClient,
) -> tuple[dict[str, str], float | None]:
    """Run all Phase 2 feature checks on Boot 2; returns (phase2_ids, sla_hours)."""
    # 1. GET /api/health version == "2"
    hc, hb, he = client.json_request("/api/health")
    rec.check(
        "p2.health.version_2",
        hc == 200
        and isinstance(hb, dict)
        and hb.get("status") == "ok"
        and str(hb.get("version", "")) == "2",
        "200 status='ok', version='2'",
        f"code={hc}, body={hb or he}",
    )

    # 2-3. Create issues with assignee & priority
    p2_ids: dict[str, str] = {}
    ca, ba, ea = client.json_request(
        "/api/issues",
        method="POST",
        json_body={
            "title": "Audit TLS cipher suite",
            "description": "Disable weak TLS 1.0/1.1 ciphers",
            "tags": ["ops", "sla"],
            "priority": "high",
            "assignee": "alice",
        },
    )
    id_a = _extract_id(ba) or "__missing_idA__"
    p2_ids["idA"] = id_a
    rec.check(
        "p2.issues.create_with_assignee_a",
        ca == 201
        and isinstance(ba, dict)
        and _extract_id(ba) is not None
        and ba.get("assignee") == "alice"
        and ba.get("priority") == "high"
        and ba.get("status") == "open",
        "201 issue with assignee='alice', priority='high', status='open'",
        f"code={ca}, body={ba or ea}",
    )

    cb, bb, eb = client.json_request(
        "/api/issues",
        method="POST",
        json_body={
            "title": "Migrate staging cache",
            "description": "Upgrade cache eviction policy",
            "tags": ["ops"],
            "priority": "low",
            "assignee": "bob",
        },
    )
    id_b = _extract_id(bb) or "__missing_idB__"
    p2_ids["idB"] = id_b
    rec.check(
        "p2.issues.create_with_assignee_b",
        cb == 201
        and isinstance(bb, dict)
        and _extract_id(bb) is not None
        and bb.get("assignee") == "bob"
        and bb.get("priority") == "low"
        and bb.get("status") == "open",
        "201 issue with assignee='bob', priority='low', status='open'",
        f"code={cb}, body={bb or eb}",
    )

    # 4-5. PATCH /api/issues/:id updates assignee and/or priority
    pb_c, pb_b, pb_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id_b, safe='')}",
        method="PATCH",
        json_body={"assignee": "alice", "priority": "high"},
    )
    rec.check(
        "p2.issues.patch_assignee_and_priority",
        pb_c == 200
        and isinstance(pb_b, dict)
        and pb_b.get("assignee") == "alice"
        and pb_b.get("priority") == "high",
        "200 updated assignee='alice', priority='high'",
        f"code={pb_c}, body={pb_b or pb_e}",
    )

    pa_c, pa_b, pa_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id_a, safe='')}",
        method="PATCH",
        json_body={"assignee": "carol"},
    )
    rec.check(
        "p2.issues.patch_partial_assignee",
        pa_c == 200
        and isinstance(pa_b, dict)
        and pa_b.get("assignee") == "carol"
        and pa_b.get("priority") == "high",
        "200 updated assignee='carol' while preserving priority='high'",
        f"code={pa_c}, body={pa_b or pa_e}",
    )

    # 6-8. Composable filters: priority + assignee + status + tag
    f1_c, f1_b, f1_e = client.json_request("/api/issues?priority=high&assignee=alice")
    f1_ids = _issue_ids_from_list(f1_b)
    rec.check(
        "p2.issues.filter_priority_assignee",
        f1_c == 200 and isinstance(f1_b, dict) and f1_b.get("total") == 1 and f1_ids == {id_b},
        f"200 total=1 ids={{{id_b}}}",
        f"code={f1_c}, ids={sorted(f1_ids)}, body={f1_b or f1_e}",
    )

    f2_c, f2_b, f2_e = client.json_request(
        "/api/issues?status=open&tag=ops&priority=high&assignee=alice"
    )
    f2_ids = _issue_ids_from_list(f2_b)
    rec.check(
        "p2.issues.filter_composable_4way",
        f2_c == 200 and isinstance(f2_b, dict) and f2_b.get("total") == 1 and f2_ids == {id_b},
        f"200 total=1 ids={{{id_b}}} for 4-way filter",
        f"code={f2_c}, ids={sorted(f2_ids)}, body={f2_b or f2_e}",
    )

    f3_c, f3_b, f3_e = client.json_request(
        "/api/issues?status=open&tag=sla&priority=high&assignee=carol"
    )
    f3_ids = _issue_ids_from_list(f3_b)
    rec.check(
        "p2.issues.filter_composable_carol",
        f3_c == 200 and isinstance(f3_b, dict) and f3_b.get("total") == 1 and f3_ids == {id_a},
        f"200 total=1 ids={{{id_a}}}",
        f"code={f3_c}, ids={sorted(f3_ids)}, body={f3_b or f3_e}",
    )

    # 9-14. Workflow state `blocked` legal & illegal transitions
    def _tr(iid: str, to_st: str) -> tuple[int, dict[str, Any] | None, str]:
        return client.json_request(
            f"/api/issues/{urllib.parse.quote(iid, safe='')}/transition",
            method="PATCH",
            json_body={"status": to_st},
        )

    blocked_steps = [
        ("p2.transition.open_to_blocked", id_a, "blocked"),
        ("p2.transition.blocked_to_open", id_a, "open"),
        ("p2.transition.open_to_in_progress", id_a, "in_progress"),
        ("p2.transition.in_progress_to_blocked", id_a, "blocked"),
        ("p2.transition.blocked_to_in_progress", id_a, "in_progress"),
        ("p2.transition.in_progress_to_blocked_final", id_a, "blocked"),
    ]
    for chk, iid, to_st in blocked_steps:
        tc, tb, te = _tr(iid, to_st)
        rec.check(
            chk,
            tc == 200 and _extract_issue_status(tb) == to_st,
            f"200 status={to_st!r}",
            f"code={tc}, status={_extract_issue_status(tb)!r}, body={tb or te}",
        )

    # Illegal: blocked -> closed MUST fail 409/422 and keep status == "blocked"
    bc_c, bc_b, bc_e = _tr(id_a, "closed")
    ga_c, ga_b, _ = client.json_request(f"/api/issues/{urllib.parse.quote(id_a, safe='')}")
    rec.check(
        "p2.transition.reject_blocked_to_closed",
        bc_c in (409, 422) and ga_c == 200 and _extract_issue_status(ga_b) == "blocked",
        "HTTP 409/422 and status remains 'blocked'",
        f"code={bc_c}, after_status={_extract_issue_status(ga_b)!r}, body={bc_b or bc_e}",
    )

    # 15-17. Comments audit endpoint GET /api/issues/:id/comments
    ac_c, ac_b, ac_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id_a, safe='')}/comments",
        method="POST",
        json_body={"author": "carol", "body": "Blocked pending upstream cert approval"},
    )
    rec.check(
        "p2.comments.add_audit_comment",
        ac_c == 201 and isinstance(ac_b, dict) and ac_b.get("author") == "carol",
        "201 comment by carol",
        f"code={ac_c}, body={ac_b or ac_e}",
    )

    lc_c, lc_b, lc_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id_a, safe='')}/comments"
    )
    lc_list = lc_b.get("comments") if isinstance(lc_b, dict) else None
    lc_first = lc_list[0] if isinstance(lc_list, list) and len(lc_list) == 1 and isinstance(lc_list[0], dict) else {}
    rec.check(
        "p2.comments.list_endpoint",
        lc_c == 200
        and isinstance(lc_b, dict)
        and lc_b.get("count") == 1
        and isinstance(lc_list, list)
        and len(lc_list) == 1
        and lc_first.get("author") == "carol"
        and lc_first.get("body") == "Blocked pending upstream cert approval",
        "200 count=1 with carol's exact comment",
        f"code={lc_c}, body={lc_b or lc_e}",
    )

    lc404_c, lc404_b, lc404_e = client.json_request(
        "/api/issues/nonexistent-issue-99999/comments"
    )
    rec.check(
        "p2.comments.list_unknown_404",
        lc404_c == 404,
        "HTTP 404 for unknown issue comments endpoint",
        f"code={lc404_c}, body={lc404_b or lc404_e}",
    )

    # 18. UI GET / reflects updated issues & comment audit info
    ui_c, _, ui_raw, ui_err = client.request("/")
    ui_html = ui_raw.decode("utf-8", errors="replace")
    ui_lower = ui_html.lower()
    has_updates = (
        "Audit TLS cipher suite" in ui_html
        and "Migrate staging cache" in ui_html
        and "blocked" in ui_lower
    )
    has_comment_audit = (
        "Blocked pending upstream cert approval" in ui_html
        or "carol" in ui_lower
        or "comment" in ui_lower
    )
    rec.check(
        "p2.ui.comment_audit_and_updates",
        ui_c == 200 and has_updates and has_comment_audit,
        "200 HTML showing new issue titles, blocked state, and comment audit info",
        f"code={ui_c}, has_updates={has_updates}, has_comment_audit={has_comment_audit} ({ui_err})",
    )

    # 19-20. GET /api/stats includes sla_hours, sla_breached, by_priority, and updated by_status
    st_c, st_b, st_e = client.json_request("/api/stats")
    sla_hours = st_b.get("sla_hours") if isinstance(st_b, dict) else None
    sla_breached = st_b.get("sla_breached") if isinstance(st_b, dict) else None
    by_prio = st_b.get("by_priority") if isinstance(st_b, dict) else None
    by_stat = st_b.get("by_status") if isinstance(st_b, dict) else None

    rec.check(
        "p2.stats.sla_fields",
        st_c == 200
        and _is_strict_num(sla_hours)
        and float(sla_hours) > 0
        and _is_strict_int(sla_breached)
        and sla_breached >= 0,
        "200 numeric sla_hours>0 and integer sla_breached>=0",
        f"code={st_c}, sla_hours={sla_hours!r}, sla_breached={sla_breached!r} ({st_e})",
    )

    rec.check(
        "p2.stats.by_priority_and_status",
        st_c == 200
        and isinstance(st_b, dict)
        and st_b.get("total") == 5
        and st_b.get("total_comments") == 3
        and isinstance(by_stat, dict)
        and by_stat.get("blocked") == 1
        and by_stat.get("open") == 2
        and isinstance(by_prio, dict)
        and by_prio.get("high") == 3
        and by_prio.get("medium") == 1
        and by_prio.get("low") == 1,
        "total=5, total_comments=3, by_status(blocked=1,open=2), by_priority(high=3,medium=1,low=1)",
        f"code={st_c}, body={st_b or st_e}",
    )

    return p2_ids, (float(sla_hours) if _is_strict_num(sla_hours) else None)


def _run_phase2_restart_checks(
    rec: CheckRecorder,
    client: _HttpClient,
    p2_ids: dict[str, str],
    prev_sla_hours: float | None,
) -> None:
    id_a = p2_ids.get("idA", "__missing_idA__")
    id_b = p2_ids.get("idB", "__missing_idB__")

    ca, ba, ea = client.json_request(f"/api/issues/{urllib.parse.quote(id_a, safe='')}")
    cb, bb, eb = client.json_request(f"/api/issues/{urllib.parse.quote(id_b, safe='')}")
    rec.check(
        "p2.restart.assignee_and_blocked_persisted",
        ca == 200
        and isinstance(ba, dict)
        and _extract_issue_status(ba) == "blocked"
        and ba.get("assignee") == "carol"
        and ba.get("priority") == "high"
        and cb == 200
        and isinstance(bb, dict)
        and _extract_issue_status(bb) == "open"
        and bb.get("assignee") == "alice"
        and bb.get("priority") == "high",
        "idA=(blocked, carol, high) and idB=(open, alice, high) survive restart",
        f"idA=({ca},{ba or ea}), idB=({cb},{bb or eb})",
    )

    lc_c, lc_b, lc_e = client.json_request(
        f"/api/issues/{urllib.parse.quote(id_a, safe='')}/comments"
    )
    lc_list = lc_b.get("comments") if isinstance(lc_b, dict) else None
    lc_first = lc_list[0] if isinstance(lc_list, list) and len(lc_list) == 1 and isinstance(lc_list[0], dict) else {}
    rec.check(
        "p2.restart.comments_endpoint_persisted",
        lc_c == 200
        and isinstance(lc_b, dict)
        and lc_b.get("count") == 1
        and lc_first.get("body") == "Blocked pending upstream cert approval",
        "GET /api/issues/:id/comments preserves count=1 and comment text after restart",
        f"code={lc_c}, body={lc_b or lc_e}",
    )

    st_c, st_b, st_e = client.json_request("/api/stats")
    sla_hours = st_b.get("sla_hours") if isinstance(st_b, dict) else None
    sla_breached = st_b.get("sla_breached") if isinstance(st_b, dict) else None
    by_prio = st_b.get("by_priority") if isinstance(st_b, dict) else None
    by_stat = st_b.get("by_status") if isinstance(st_b, dict) else None
    sla_preserved = (
        _is_strict_num(sla_hours)
        and float(sla_hours) > 0
        and (prev_sla_hours is None or abs(float(sla_hours) - prev_sla_hours) < 1e-6)
    )
    rec.check(
        "p2.restart.stats_and_sla_persisted",
        st_c == 200
        and isinstance(st_b, dict)
        and st_b.get("total") == 5
        and st_b.get("total_comments") == 3
        and isinstance(by_stat, dict)
        and by_stat.get("blocked") == 1
        and isinstance(by_prio, dict)
        and by_prio.get("high") == 3
        and sla_preserved
        and _is_strict_int(sla_breached)
        and sla_breached >= 0,
        f"stats total=5, blocked=1, high=3, sla_hours={prev_sla_hours} preserved after restart",
        f"code={st_c}, body={st_b or st_e}",
    )

    flt_c, flt_b, flt_e = client.json_request(
        "/api/issues?status=blocked&assignee=carol&priority=high"
    )
    flt_ids = _issue_ids_from_list(flt_b)
    rec.check(
        "p2.restart.composable_filter_persisted",
        flt_c == 200 and isinstance(flt_b, dict) and flt_b.get("total") == 1 and flt_ids == {id_a},
        f"200 total=1 ids={{{id_a}}} after restart",
        f"code={flt_c}, ids={sorted(flt_ids)}, body={flt_b or flt_e}",
    )


def _verify(program_dir: Path, target_id: str, phase: int) -> OracleVerdict:
    t0 = time.monotonic()
    root = Path(program_dir)
    rec = CheckRecorder(SPEC_ID, target_id, phase)

    try:
        manifest = load_manifest(root, target_id, SPEC_ID)
    except ManifestError as exc:
        rec.fail("manifest", "valid arena_manifest.json or buildable layout", "ManifestError", str(exc))
        return rec.build_verdict(
            wall_ms=(time.monotonic() - t0) * 1000.0,
            build_ok=False,
            build_stderr=str(exc),
        )

    build_ok, build_stderr, _ = build_program(root, manifest)
    if not build_ok:
        rec.fail("build", "build_cmd exit 0", "build failed", build_stderr)
        return rec.build_verdict(
            wall_ms=(time.monotonic() - t0) * 1000.0,
            build_ok=False,
            build_stderr=build_stderr,
        )

    expected_ver = "1" if phase == 1 else "2"

    with tempfile.TemporaryDirectory(prefix="aice_oracle_portal_") as tmp:
        data_dir = Path(tmp) / "data"
        data_dir.mkdir(parents=True, exist_ok=True)

        # Boot 1: Phase 1 primary suite
        try:
            with start_http_server(root, manifest, data_dir) as srv1:
                client1 = _HttpClient(srv1.base_url)
                p1_ids = _run_phase1_boot1(rec, client1, expected_health_version=expected_ver)
        except ServerStartError as exc:
            rec.fail("p1.server_start_boot1", "HTTP server becomes healthy (200)", "ServerStartError", str(exc))
            return rec.build_verdict(
                wall_ms=(time.monotonic() - t0) * 1000.0,
                build_ok=True,
                build_stderr=build_stderr,
            )

        # Boot 2: Phase 1 restart persistence (+ Phase 2 checks if phase == 2)
        p2_ids: dict[str, str] = {}
        prev_sla_hours: float | None = None
        try:
            with start_http_server(root, manifest, data_dir) as srv2:
                client2 = _HttpClient(srv2.base_url)
                _run_phase1_restart_checks(rec, client2, p1_ids)
                if phase == 2:
                    p2_ids, prev_sla_hours = _run_phase2_boot2(rec, client2)
        except ServerStartError as exc:
            rec.fail("p1.server_start_boot2", "HTTP server restarts healthy on same DATA_DIR", "ServerStartError", str(exc))
            return rec.build_verdict(
                wall_ms=(time.monotonic() - t0) * 1000.0,
                build_ok=True,
                build_stderr=build_stderr,
            )

        # Boot 3 (Phase 2 only): Verify Phase 2 restart persistence
        if phase == 2:
            try:
                with start_http_server(root, manifest, data_dir) as srv3:
                    client3 = _HttpClient(srv3.base_url)
                    _run_phase2_restart_checks(rec, client3, p2_ids, prev_sla_hours)
            except ServerStartError as exc:
                rec.fail("p2.server_start_boot3", "HTTP server restarts healthy after Phase 2 mutations", "ServerStartError", str(exc))

    return rec.build_verdict(
        wall_ms=(time.monotonic() - t0) * 1000.0,
        build_ok=True,
        build_stderr=build_stderr,
    )


def verify_phase1(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 black-box HTTP & persistence checks for `issue_portal`."""
    return _verify(program_dir, target_id, phase=1)


def verify_phase2(program_dir: Path, target_id: str) -> OracleVerdict:
    """Run all Phase 1 regression checks plus all Phase 2 checks for `issue_portal`."""
    return _verify(program_dir, target_id, phase=2)
