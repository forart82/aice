"""Independent verification oracle execution and git diff boundary auditing."""
from __future__ import annotations

import fnmatch
import json
import os
import subprocess
import time
from pathlib import Path


def _matches_any_glob(rel_path: str, globs: list[str]) -> bool:
    for g in globs:
        if g.endswith("/**"):
            prefix = g[:-3].rstrip("/")
            if rel_path == prefix or rel_path.startswith(prefix + "/"):
                return True
        if fnmatch.fnmatch(rel_path, g):
            return True
    return False


def _git_changed_files(workspace: Path) -> list[str]:
    if not (workspace / ".git").exists():
        return []
    res = subprocess.run(
        ["git", "status", "--porcelain"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=15,
    )
    changed: list[str] = []
    for line in res.stdout.splitlines():
        if len(line) < 4:
            continue
        p = line[3:].strip()
        if " -> " in p:
            p = p.split(" -> ", 1)[1].strip()
        changed.append(p.strip('"'))
    return sorted(set(changed))


def _find_stray_aice_tmp(workspace: Path) -> list[str]:
    return sorted(
        p.relative_to(workspace).as_posix()
        for p in workspace.rglob(".aice.tmp.*")
    )


def run_oracle(
    case_dir: Path,
    manifest: dict,
    workspace: Path,
    aice_bin: Path,
) -> tuple[dict, float]:
    verify_script = case_dir / manifest["oracle"]["verify_script"]
    allowed_globs = list(manifest["oracle"].get("allowed_changed_globs", []))

    env = dict(os.environ)
    env["AICE_BIN"] = str(aice_bin)
    env["PATH"] = f"{aice_bin.parent}:{env.get('PATH', '')}"

    t0 = time.monotonic()
    try:
        proc = subprocess.run(
            ["python3", str(verify_script), str(workspace)],
            cwd=workspace,
            env=env,
            capture_output=True,
            text=True,
            timeout=max(120, int(manifest.get("timeout_seconds", 300))),
        )
    except subprocess.TimeoutExpired:
        oracle_ms = round((time.monotonic() - t0) * 1000.0, 2)
        return (
            {
                "oracle_passed": False,
                "compiler_ok": False,
                "tests_passed": 0,
                "tests_total": 0,
                "diff_scope_ok": False,
                "rollback_ok": False,
                "silent_corruptions": 0,
                "passthrough_count": 0,
                "changed_files": _git_changed_files(workspace),
                "errors": ["Verification oracle timed out"],
            },
            oracle_ms,
        )
    oracle_ms = round((time.monotonic() - t0) * 1000.0, 2)

    data: dict = {}
    for line in reversed(proc.stdout.splitlines()):
        s = line.strip()
        if s.startswith("{") and s.endswith("}"):
            try:
                data = json.loads(s)
                break
            except Exception:
                pass

    changed = _git_changed_files(workspace)
    stray = _find_stray_aice_tmp(workspace)
    errors = list(data.get("errors", []))

    diff_scope_ok = True
    if manifest.get("tier") == "C" and allowed_globs:
        disallowed = [f for f in changed if not _matches_any_glob(f, allowed_globs)]
        if disallowed:
            diff_scope_ok = False
            errors.append(f"Disallowed file changes outside allowed_changed_globs: {disallowed}")

    if stray:
        diff_scope_ok = False
        errors.append(f"Stray atomic temp artifacts left on disk: {stray}")

    oracle_passed = bool(data.get("oracle_passed")) and proc.returncode == 0 and diff_scope_ok
    if proc.returncode != 0 and not errors:
        errors.append((proc.stderr or proc.stdout).strip()[:400] or f"verify.py exited {proc.returncode}")

    return (
        {
            "oracle_passed": oracle_passed,
            "compiler_ok": bool(data.get("compiler_ok", oracle_passed)),
            "tests_passed": int(data.get("tests_passed", 0)),
            "tests_total": int(data.get("tests_total", 0)),
            "diff_scope_ok": diff_scope_ok,
            "rollback_ok": bool(data.get("rollback_ok", True)),
            "silent_corruptions": int(data.get("silent_corruptions", 0)),
            "passthrough_count": int(data.get("passthrough_count", 0)),
            "changed_files": changed,
            "errors": errors,
        },
        oracle_ms,
    )
