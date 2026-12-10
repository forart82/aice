"""Independent verification oracle execution and git diff boundary auditing."""
from __future__ import annotations

import fnmatch
import json
import os
import shutil
import subprocess
import time
from pathlib import Path

IGNORED_DIFF_PREFIXES = (".agents/", ".git/")
IGNORED_DIFF_FILES = frozenset({"AGENTS.md", "aice.config.json"})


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


def _is_bench_meta_file(rel: str) -> bool:
    if rel in IGNORED_DIFF_FILES or ".aice.tmp." in rel:
        return True
    return any(rel.startswith(p) for p in IGNORED_DIFF_PREFIXES)


def collect_diff_metrics(workspace: Path) -> tuple[str, dict]:
    """Capture unified diff (including newly added untracked files) and line-churn stats."""
    if not (workspace / ".git").exists():
        return "", {
            "diff_files_changed": 0,
            "diff_lines_added": 0,
            "diff_lines_deleted": 0,
            "diff_churn_loc": 0,
            "diff_hunks": 0,
        }

    tracked = subprocess.run(
        ["git", "diff", "--no-color"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=20,
    ).stdout
    untracked_out = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=15,
    ).stdout

    parts: list[str] = [tracked] if tracked else []
    added = 0
    deleted = 0
    hunks = 0
    files_changed: set[str] = set()

    for line in tracked.splitlines():
        if line.startswith("+++ b/"):
            rel = line[6:].strip()
            if not _is_bench_meta_file(rel):
                files_changed.add(rel)
        elif line.startswith("@@ "):
            hunks += 1
        elif line.startswith("+") and not line.startswith("+++ "):
            added += 1
        elif line.startswith("-") and not line.startswith("--- "):
            deleted += 1

    for raw_rel in sorted(x.strip() for x in untracked_out.splitlines() if x.strip()):
        if _is_bench_meta_file(raw_rel):
            continue
        fp = workspace / raw_rel
        if not fp.is_file():
            continue
        files_changed.add(raw_rel)
        try:
            text = fp.read_text(encoding="utf-8", errors="replace")
        except Exception:
            continue
        file_lines = text.splitlines()
        added += len(file_lines)
        hunks += 1
        rendered = "\n".join(f"+{ln}" for ln in file_lines)
        parts.append(
            f"diff --git a/{raw_rel} b/{raw_rel}\n"
            f"new file mode 100644\n"
            f"--- /dev/null\n"
            f"+++ b/{raw_rel}\n"
            f"@@ -0,0 +1,{len(file_lines)} @@\n"
            f"{rendered}\n"
        )

    full_diff = "\n".join(p.rstrip("\n") for p in parts if p) + ("\n" if parts else "")
    return full_diff, {
        "diff_files_changed": len(files_changed),
        "diff_lines_added": added,
        "diff_lines_deleted": deleted,
        "diff_churn_loc": added + deleted,
        "diff_hunks": hunks,
    }


def run_observational_linter(
    workspace: Path,
    languages: list[str],
    changed_files: list[str],
) -> tuple[bool | None, int | None, str]:
    """Read-only observational linter pass for legacy cases without oracle lint fields."""
    langs = {str(x).lower() for x in languages}
    warnings_total = 0
    sources: list[str] = []
    any_failed = False

    if "python" in langs and shutil.which("ruff"):
        py_files = [f for f in changed_files if f.endswith(".py") and (workspace / f).is_file()]
        if py_files:
            try:
                proc = subprocess.run(
                    ["ruff", "check", "--output-format", "json", *py_files],
                    cwd=workspace,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
                warnings_total += len(issues)
                if proc.returncode != 0 or issues:
                    any_failed = True
                sources.append("ruff")
            except Exception:
                pass

    if "go" in langs and shutil.which("go") and (workspace / "go.mod").is_file():
        try:
            proc = subprocess.run(
                ["go", "vet", "./..."],
                cwd=workspace,
                capture_output=True,
                text=True,
                timeout=45,
            )
            diag_lines = [ln for ln in (proc.stderr + "\n" + proc.stdout).splitlines() if ".go:" in ln]
            warnings_total += len(diag_lines)
            if proc.returncode != 0:
                any_failed = True
                if not diag_lines:
                    warnings_total += 1
            sources.append("go-vet")
        except Exception:
            pass

    if "rust" in langs and shutil.which("cargo") and (workspace / "Cargo.toml").is_file():
        try:
            proc = subprocess.run(
                ["cargo", "clippy", "--workspace", "--all-targets", "--offline", "--message-format=json"],
                cwd=workspace,
                capture_output=True,
                text=True,
                timeout=90,
            )
            clippy_warns = 0
            for ln in proc.stdout.splitlines():
                if not ln.startswith("{"):
                    continue
                try:
                    msg = json.loads(ln)
                except Exception:
                    continue
                if msg.get("reason") == "compiler-message":
                    lvl = (msg.get("message") or {}).get("level", "")
                    if lvl in ("warning", "error"):
                        clippy_warns += 1
            warnings_total += clippy_warns
            if proc.returncode != 0 or clippy_warns > 0:
                any_failed = True
            sources.append("clippy")
        except Exception:
            pass

    if ("javascript" in langs or "js" in langs) and shutil.which("node"):
        js_files = [f for f in changed_files if f.endswith((".js", ".mjs", ".cjs")) and (workspace / f).is_file()]
        if js_files:
            js_err = 0
            for jf in js_files:
                try:
                    proc = subprocess.run(["node", "--check", jf], cwd=workspace, capture_output=True, text=True, timeout=15)
                    if proc.returncode != 0:
                        js_err += 1
                except Exception:
                    pass
            warnings_total += js_err
            if js_err > 0:
                any_failed = True
            sources.append("node-check")

    if not sources:
        return None, None, "none"
    return (not any_failed and warnings_total == 0), warnings_total, "observational:" + "+".join(sources)


def run_oracle_with_quality(
    case_dir: Path,
    manifest: dict,
    workspace: Path,
    aice_bin: Path,
    diff_stats: dict | None = None,
    quality_trace: dict | None = None,
) -> tuple[dict, dict, float]:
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
        corr = {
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
        }
        qual = _build_quality_record({}, workspace, manifest, corr, diff_stats, quality_trace)
        return corr, qual, oracle_ms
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

    corr = {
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
    }
    qual = _build_quality_record(data, workspace, manifest, corr, diff_stats, quality_trace)
    return corr, qual, oracle_ms


def _build_quality_record(
    data: dict,
    workspace: Path,
    manifest: dict,
    corr: dict,
    diff_stats: dict | None,
    quality_trace: dict | None,
) -> dict:
    ds = diff_stats or {
        "diff_files_changed": len(corr.get("changed_files", [])),
        "diff_lines_added": 0,
        "diff_lines_deleted": 0,
        "diff_churn_loc": 0,
        "diff_hunks": 0,
    }
    qt = quality_trace or {
        "first_try_verify_ok": None,
        "verify_cmds_total": 0,
        "verify_cmds_failed": 0,
        "syntax_firewall_blocks": 0,
    }
    if "lint_ok" in data:
        lint_ok = data.get("lint_ok")
        lint_warns = int(data.get("lint_warnings", 0 if lint_ok else 1))
        lint_src = "oracle"
    elif manifest.get("tier") == "C":
        lint_ok, lint_warns, lint_src = run_observational_linter(
            workspace,
            list(manifest.get("languages", [])),
            list(corr.get("changed_files", [])),
        )
    else:
        lint_ok, lint_warns, lint_src = None, None, "none"

    return {
        "visible_tests_passed": int(data.get("visible_tests_passed", corr["tests_passed"])),
        "visible_tests_total": int(data.get("visible_tests_total", corr["tests_total"])),
        "hidden_tests_passed": int(data.get("hidden_tests_passed", 0)),
        "hidden_tests_total": int(data.get("hidden_tests_total", 0)),
        "new_tests_added": int(data.get("new_tests_added", 0)),
        "lint_ok": lint_ok,
        "lint_warnings": lint_warns,
        "lint_source": lint_src,
        "first_try_verify_ok": qt.get("first_try_verify_ok"),
        "verify_cmds_total": int(qt.get("verify_cmds_total", 0)),
        "verify_cmds_failed": int(qt.get("verify_cmds_failed", 0)),
        "syntax_firewall_blocks": int(qt.get("syntax_firewall_blocks", 0)),
        "diff_files_changed": int(ds["diff_files_changed"]),
        "diff_lines_added": int(ds["diff_lines_added"]),
        "diff_lines_deleted": int(ds["diff_lines_deleted"]),
        "diff_churn_loc": int(ds["diff_churn_loc"]),
        "diff_hunks": int(ds["diff_hunks"]),
    }


def run_oracle(
    case_dir: Path,
    manifest: dict,
    workspace: Path,
    aice_bin: Path,
) -> tuple[dict, float]:
    corr, _, oracle_ms = run_oracle_with_quality(case_dir, manifest, workspace, aice_bin)
    return corr, oracle_ms
