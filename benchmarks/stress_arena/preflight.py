"""Host toolchain preflight detector and sentinel-protected arena-root guard (Step 21_01)."""
from __future__ import annotations

import json
import os
import shutil
import stat
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

from benchmarks.stress_arena.matrix import SENTINEL_FILENAME, TargetDef

DEFAULT_REPO_ROOT = Path("/home/forart/dev/aice")
_CURRENT_CHECKOUT_ROOT = Path(__file__).resolve().parents[2]
_ARENA_SUBDIRS = ("programs", "meta", "reports")


@dataclass(frozen=True)
class PreflightTargetStatus:
    """Host toolchain readiness status for one target."""

    target_id: str
    wave: int
    available: bool
    missing_tools: tuple[str, ...]
    resolved_tools: dict[str, str]
    skip_reason: str | None

    def to_dict(self) -> dict[str, object]:
        return {
            "target_id": self.target_id,
            "wave": self.wave,
            "available": self.available,
            "missing_tools": list(self.missing_tools),
            "resolved_tools": dict(self.resolved_tools),
            "skip_reason": self.skip_reason,
        }


def check_target_toolchain(target: TargetDef) -> PreflightTargetStatus:
    """Verify required and any-of host binaries using real `shutil.which`."""
    resolved_tools: dict[str, str] = {}
    missing_tools: list[str] = []

    for tool in target.required_tools:
        found = shutil.which(tool)
        if found:
            resolved_tools[tool] = found
        else:
            missing_tools.append(tool)

    for group in target.any_of_tools:
        if not group:
            continue
        group_found = False
        for candidate in group:
            found = shutil.which(candidate)
            if found:
                resolved_tools[candidate] = found
                group_found = True
        if not group_found:
            missing_tools.append("|".join(group))

    available = len(missing_tools) == 0
    skip_reason: str | None = None
    if not available:
        missing_str = ", ".join(missing_tools)
        skip_reason = (
            f"Missing required host tool(s) for Wave {target.wave} target "
            f"'{target.target_id}': {missing_str} (not found on PATH)"
        )

    return PreflightTargetStatus(
        target_id=target.target_id,
        wave=target.wave,
        available=available,
        missing_tools=tuple(missing_tools),
        resolved_tools=resolved_tools,
        skip_reason=skip_reason,
    )


def run_preflight(targets: list[TargetDef]) -> list[PreflightTargetStatus]:
    """Run real toolchain preflight checks across all given targets."""
    return [check_target_toolchain(target) for target in targets]


def _protected_repo_roots(repo_root: Path | None) -> tuple[Path, ...]:
    if repo_root is not None:
        return (Path(repo_root).expanduser().resolve(),)
    roots: list[Path] = [DEFAULT_REPO_ROOT.resolve()]
    checkout = _CURRENT_CHECKOUT_ROOT.resolve()
    if checkout not in roots:
        roots.append(checkout)
    return tuple(roots)


def _is_inside_or_equal(path: Path, ancestor: Path) -> bool:
    return path == ancestor or path.is_relative_to(ancestor)


def _validate_not_repo_or_system_root(
    resolved: Path,
    repo_root: Path | None,
    *,
    action: str,
) -> None:
    home_dir = Path.home().resolve()
    forbidden_exact = {Path("/"), home_dir, Path("/tmp").resolve()}
    if resolved in forbidden_exact:
        raise ValueError(
            f"Refusing to {action} unsafe system/home path: {resolved}"
        )

    for protected in _protected_repo_roots(repo_root):
        if _is_inside_or_equal(resolved, protected):
            raise ValueError(
                f"Refusing to {action} arena root inside repository {protected}: {resolved}"
            )
        if _is_inside_or_equal(protected, resolved):
            raise ValueError(
                f"Refusing to {action} ancestor directory of repository {protected}: {resolved}"
            )


def ensure_arena_root(arena_root: Path, repo_root: Path | None = None) -> Path:
    """Create and sentinel-mark a removable arena root strictly outside `repo_root`."""
    raw = Path(arena_root).expanduser()
    resolved = raw.resolve()
    _validate_not_repo_or_system_root(resolved, repo_root, action="create/use")

    if resolved.exists() and not resolved.is_dir():
        raise ValueError(f"Arena root path exists and is not a directory: {resolved}")

    resolved.mkdir(parents=True, exist_ok=True)
    for subdir in _ARENA_SUBDIRS:
        (resolved / subdir).mkdir(parents=True, exist_ok=True)

    sentinel = resolved / SENTINEL_FILENAME
    if sentinel.is_symlink():
        raise ValueError(
            f"Refusing to use arena root with symlink sentinel: {sentinel}"
        )
    if sentinel.exists() and not sentinel.is_file():
        raise ValueError(
            f"Refusing to use arena root with non-file sentinel: {sentinel}"
        )

    now_iso = datetime.now(timezone.utc).isoformat()
    created_at = now_iso
    if sentinel.exists():
        try:
            existing = json.loads(sentinel.read_text(encoding="utf-8"))
            if isinstance(existing, dict) and isinstance(existing.get("created_at"), str):
                created_at = existing["created_at"]
        except (OSError, ValueError):
            pass

    metadata = {
        "sentinel": SENTINEL_FILENAME,
        "schema_version": 1,
        "arena_root": str(resolved),
        "created_at": created_at,
        "updated_at": now_iso,
        "subdirs": list(_ARENA_SUBDIRS),
    }
    sentinel.write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    return resolved


def clean_arena_root(
    arena_root: Path,
    *,
    yes: bool = False,
    repo_root: Path | None = None,
) -> bool:
    """Safely remove a sentinel-protected arena root; refuses unsafe or unconfirmed paths."""
    if not yes:
        raise ValueError(
            "Refusing to clean arena root without explicit confirmation (yes=True)."
        )

    raw = Path(arena_root).expanduser()
    if raw.is_symlink():
        raise ValueError(
            f"Refusing to clean symlinked arena root path: {raw}"
        )

    resolved = raw.resolve()
    _validate_not_repo_or_system_root(resolved, repo_root, action="clean")

    if not resolved.exists() or not resolved.is_dir():
        raise ValueError(
            f"Refusing to clean non-existent or non-directory arena root: {resolved}"
        )

    sentinel = resolved / SENTINEL_FILENAME
    try:
        st = os.lstat(sentinel)
    except FileNotFoundError as exc:
        raise ValueError(
            f"Refusing to clean directory without sentinel file '{SENTINEL_FILENAME}': {resolved}"
        ) from exc

    if stat.S_ISLNK(st.st_mode) or not stat.S_ISREG(st.st_mode):
        raise ValueError(
            f"Refusing to clean arena root: sentinel '{sentinel}' is not a regular file."
        )

    shutil.rmtree(resolved)
    return True
