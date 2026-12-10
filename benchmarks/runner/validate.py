"""Strict validation linter for benchmark cases and neutral prompts."""
from __future__ import annotations

import json
import re
from pathlib import Path

from config import ALL_ARMS, CASES_DIR, CORE_TIER_C_ARMS, TIER_A_ARMS

ID_RE = re.compile(r"^(A|RW|DEV|HO)[0-9]{2}_[a-z0-9_]+$")

VALID_CATEGORIES = {
    "zero_error_roundtrip",
    "firewall_and_rollback",
    "bugfix_and_test",
    "feature_refactor",
    "api_migration",
    "build_log_triage",
    "negative_control",
}

VALID_DIRECTIONS = {
    "zero_errors",
    "aice_favored",
    "mixed_rtk_and_aice",
    "rtk_favored",
    "native_favored_negative_control",
}

# Forbidden biasing terms in Tier C neutral prompts
FORBIDDEN_PROMPT_PATTERNS = [
    (re.compile(r"\baice\b", re.I), "mentions 'aice'"),
    (re.compile(r"\baice_read\b", re.I), "mentions 'aice_read'"),
    (re.compile(r"\baice_splice\b", re.I), "mentions 'aice_splice'"),
    (re.compile(r"\brtk\b", re.I), "mentions 'rtk'"),
    (re.compile(r"\bmcp\b", re.I), "mentions 'mcp'"),
    (re.compile(r"\bview_file\b", re.I), "mentions 'view_file'"),
    (re.compile(r"\breplace_file_content\b", re.I), "mentions 'replace_file_content'"),
]

REQUIRED_KEYS = (
    "id",
    "title",
    "tier",
    "category",
    "hypothesis",
    "expected_direction",
    "languages",
    "required_toolchains",
    "arms",
    "repeats",
    "timeout_seconds",
    "oracle",
    "gates",
)


def validate_case_dir(case_dir: Path) -> list[str]:
    errs: list[str] = []
    manifest_path = case_dir / "bench.json"
    if not manifest_path.is_file():
        return [f"{case_dir.name}: missing bench.json"]

    try:
        m = json.loads(manifest_path.read_text(encoding="utf-8"))
    except Exception as exc:
        return [f"{case_dir.name}: invalid JSON in bench.json: {exc}"]

    if not isinstance(m, dict):
        return [f"{case_dir.name}: bench.json root must be object"]

    for k in REQUIRED_KEYS:
        if k not in m:
            errs.append(f"{case_dir.name}: missing required key '{k}'")

    cid = m.get("id", "")
    if not isinstance(cid, str) or not ID_RE.match(cid):
        errs.append(f"{case_dir.name}: id '{cid}' must match ^(A|RW|DEV|HO)[0-9]{{2}}_[a-z0-9_]+$")
    elif cid != case_dir.name:
        errs.append(f"{case_dir.name}: directory name must match manifest id '{cid}'")

    tier = m.get("tier")
    if tier not in ("A", "C"):
        errs.append(f"{case_dir.name}: tier must be 'A' or 'C', got {tier!r}")

    if m.get("category") not in VALID_CATEGORIES:
        errs.append(f"{case_dir.name}: invalid category {m.get('category')!r}")

    if m.get("expected_direction") not in VALID_DIRECTIONS:
        errs.append(f"{case_dir.name}: invalid expected_direction {m.get('expected_direction')!r}")

    arms = m.get("arms", [])
    if not isinstance(arms, list) or not arms:
        errs.append(f"{case_dir.name}: arms must be non-empty list")
    else:
        for a in arms:
            if a not in ALL_ARMS:
                errs.append(f"{case_dir.name}: unknown arm '{a}'")
        if tier == "A" and set(arms) != set(TIER_A_ARMS):
            errs.append(f"{case_dir.name}: Tier A must declare arms={list(TIER_A_ARMS)}")
        if tier == "C":
            missing_arms = [a for a in CORE_TIER_C_ARMS if a not in arms]
            if missing_arms:
                errs.append(
                    f"{case_dir.name}: Tier C must include all 5 core arms; missing {missing_arms}"
                )

    oracle = m.get("oracle", {})
    if not isinstance(oracle, dict):
        errs.append(f"{case_dir.name}: oracle must be object")
    else:
        for sk in ("setup_script", "verify_script"):
            sp = oracle.get(sk)
            if not isinstance(sp, str) or not (case_dir / sp).is_file():
                errs.append(f"{case_dir.name}: missing oracle.{sk} file '{sp}'")
        globs = oracle.get("allowed_changed_globs")
        if tier == "C" and (not isinstance(globs, list) or not globs):
            errs.append(f"{case_dir.name}: Tier C must define non-empty oracle.allowed_changed_globs")

    prompt_path = case_dir / "prompt.md"
    if not prompt_path.is_file():
        errs.append(f"{case_dir.name}: missing prompt.md")
    elif tier == "C":
        ptxt = prompt_path.read_text(encoding="utf-8")
        if len(ptxt.strip()) < 40:
            errs.append(f"{case_dir.name}: prompt.md too short (<40 chars)")
        for pat, desc in FORBIDDEN_PROMPT_PATTERNS:
            if pat.search(ptxt):
                errs.append(f"{case_dir.name}: prompt.md neutrality violation ({desc})")

    return errs


def discover_cases(
    tier: str = "all", case_filter: list[str] | None = None
) -> list[tuple[Path, dict]]:
    out: list[tuple[Path, dict]] = []
    if not CASES_DIR.is_dir():
        return out
    for d in sorted(CASES_DIR.iterdir()):
        if not d.is_dir() or d.name.startswith("_"):
            continue
        mf = d / "bench.json"
        if not mf.is_file():
            continue
        data = json.loads(mf.read_text(encoding="utf-8"))
        if tier != "all" and data.get("tier") != tier:
            continue
        if case_filter and data.get("id") not in case_filter:
            continue
        out.append((d, data))
    return out


def validate_all_cases() -> tuple[int, list[str]]:
    errors: list[str] = []
    dirs = [d for d in sorted(CASES_DIR.iterdir()) if d.is_dir() and not d.name.startswith("_")] if CASES_DIR.is_dir() else []
    for d in dirs:
        errors.extend(validate_case_dir(d))
    return len(dirs), errors
