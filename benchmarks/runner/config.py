"""Shared constants, provenance helpers, and Billable Quota equation."""
from __future__ import annotations

import hashlib
import os
import platform
import shutil
import subprocess
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
BENCH_ROOT = REPO_ROOT / "benchmarks"
CASES_DIR = BENCH_ROOT / "cases"
RESULTS_DIR = BENCH_ROOT / "results"
SCHEMAS_DIR = BENCH_ROOT / "schemas"

PINNED_MODEL = "gemini-4-hydrogen-medium"
DEFAULT_REPEATS = 3

TIER_A_ARMS = ("aice_integrity",)
CORE_TIER_C_ARMS = (
    "gemini_native",
    "gemini_rtk",
    "gemini_aice_mcp",
    "gemini_aice_cli",
    "gemini_aice_both",
)
FAIR_CONTROL_ARMS = (
    "gemini_native_coached",
    "gemini_rtk_hook",
)
TIER_C_ARMS = (
    "gemini_native",
    "gemini_native_coached",
    "gemini_rtk",
    "gemini_rtk_hook",
    "gemini_aice_mcp",
    "gemini_aice_cli",
    "gemini_aice_both",
)
ALL_ARMS = TIER_A_ARMS + TIER_C_ARMS

# Symmetric Billable Quota weights (docs/RESEARCH_SYNTHESIS.md Section 5.4)
QUOTA_W_UNCACHED_IN = 1.0
QUOTA_W_CACHE_READ = 0.1
QUOTA_W_OUTPUT = 4.0

# Zero-spill MCP inline output ceiling (Rule 11)
MCP_SPILL_BYTE_LIMIT = 8_800
# Zero-spill CLI agent inline output ceiling (Rule 11 / Step 28)
CLI_SPILL_BYTE_LIMIT = 9_600

NATIVE_FILE_TOOLS = frozenset({
    "view_file",
    "view_file_outline",
    "view_code_item",
    "read_file",
    "read_many_files",
    "replace",
    "replace_file_content",
    "multi_replace_file_content",
    "edit_file",
    "write_to_file",
    "write_file",
    "grep_search",
    "search_file_content",
    "find_by_name",
    "list_dir",
    "list_directory",
    "LS",
    "sed_file",
})


def compute_billable_quota(
    uncached_input: int, cache_read: int, output: int
) -> float:
    return round(
        QUOTA_W_UNCACHED_IN * uncached_input
        + QUOTA_W_CACHE_READ * cache_read
        + QUOTA_W_OUTPUT * output,
        2,
    )


def resolve_aice_bin(explicit: str | None = None) -> Path:
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit).expanduser().resolve())
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        candidates.append(Path(cargo_target) / "release" / "aice")
    candidates.append(Path.home() / ".cache" / "cargo-target" / "release" / "aice")
    candidates.append(REPO_ROOT / "target" / "release" / "aice")
    which_aice = shutil.which("aice")
    if which_aice:
        candidates.append(Path(which_aice).resolve())

    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return cand
    raise FileNotFoundError(
        "Could not locate executable `aice` release binary. "
        "Run `cargo build --release --offline` or pass --bin <path>."
    )


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def sha256_tree(root: Path) -> str:
    h = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        rel = p.relative_to(root).as_posix()
        if rel.startswith(".git/") or rel == ".git" or rel.startswith(".agents/"):
            continue
        if p.is_file():
            h.update(rel.encode("utf-8"))
            h.update(b"\x00")
            h.update(p.read_bytes())
            h.update(b"\x00")
    return h.hexdigest()


def _cmd_out(cmd: list[str], cwd: Path | None = None) -> str:
    try:
        res = subprocess.run(
            cmd, cwd=cwd, capture_output=True, text=True, timeout=10
        )
        if res.returncode == 0:
            return res.stdout.strip()
    except Exception:
        pass
    return ""


def collect_host_provenance(aice_bin: Path) -> dict:
    git_commit = _cmd_out(["git", "rev-parse", "HEAD"], cwd=REPO_ROOT) or "unknown"
    git_short = _cmd_out(["git", "rev-parse", "--short", "HEAD"], cwd=REPO_ROOT) or "unknown"
    git_dirty = bool(_cmd_out(["git", "status", "--porcelain"], cwd=REPO_ROOT))
    toolchains = {}
    for tool in (
        "agy", "rtk", "git", "rustc", "cargo", "node", "npm", "bun",
        "python3", "go", "gcc", "g++", "javac", "dotnet", "php", "tsc", "ruby",
    ):
        toolchains[tool] = shutil.which(tool) or "MISSING"
    return {
        "repo_root": str(REPO_ROOT),
        "git_commit": git_commit,
        "git_short": git_short,
        "git_dirty": git_dirty,
        "aice_binary_path": str(aice_bin),
        "aice_binary_sha256": sha256_file(aice_bin),
        "aice_version": _cmd_out([str(aice_bin), "--version"]),
        "rtk_version": _cmd_out(["rtk", "--version"]),
        "agy_version": _cmd_out(["agy", "--version"]),
        "model": PINNED_MODEL,
        "os": platform.platform(),
        "python_version": platform.python_version(),
        "toolchains": toolchains,
    }
