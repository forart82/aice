"""Black-box external contract oracles for the AICE Polyglot Stress Arena.

All oracles strictly validate built/running programs through external CLI
invocations and HTTP requests only — never reading program source code and
never executing agent-authored tests.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from benchmarks.stress_arena.oracles.build_adapters import (
    ArenaManifest,
    ManifestError,
    RunningServer,
    ServerStartError,
    build_program,
    load_manifest,
    run_cli_cmd,
    start_http_server,
)

__all__ = [
    "ArenaManifest",
    "CheckRecorder",
    "ManifestError",
    "OracleVerdict",
    "RunningServer",
    "ServerStartError",
    "build_program",
    "load_manifest",
    "run_cli_cmd",
    "run_oracle",
    "start_http_server",
]


def _trim_text(text: str, max_chars: int, *, keep_tail: bool = False) -> str:
    """Truncate diagnostic text cleanly without losing key error context."""
    text = text.strip()
    if len(text) <= max_chars:
        return text
    if keep_tail:
        return "... [truncated] ...\n" + text[-(max_chars - 20) :]
    return text[: max_chars - 18] + " ... [truncated]"


@dataclass
class OracleVerdict:
    """Structured outcome of a black-box Phase 1 or Phase 2 oracle run."""

    passed: bool
    phase: int  # 1 | 2
    spec_id: str
    target_id: str
    passed_checks: int
    total_checks: int
    failures: list[dict[str, str]] = field(default_factory=list)
    wall_ms: float = 0.0
    build_ok: bool = True
    build_stderr: str = ""

    def to_dict(self) -> dict[str, Any]:
        """Serialize verdict to a JSON-compatible dictionary."""
        return {
            "passed": bool(self.passed),
            "phase": int(self.phase),
            "spec_id": self.spec_id,
            "target_id": self.target_id,
            "passed_checks": int(self.passed_checks),
            "total_checks": int(self.total_checks),
            "failures": [
                {
                    "check": str(item.get("check", "")),
                    "expected": str(item.get("expected", "")),
                    "actual": str(item.get("actual", "")),
                    "detail": str(item.get("detail", "")),
                }
                for item in self.failures
            ],
            "wall_ms": round(float(self.wall_ms), 2),
            "build_ok": bool(self.build_ok),
            "build_stderr": self.build_stderr,
        }

    def format_feedback_prompt(self, max_failures: int = 12) -> str:
        """Render a compact, concrete black-box failure report for repair turns."""
        status_word = "PASSED" if self.passed else "FAILED"
        lines: list[str] = [
            (
                f"Phase {self.phase} black-box oracle {status_word} for spec "
                f"'{self.spec_id}' (target '{self.target_id}'): "
                f"{self.passed_checks}/{self.total_checks} checks passed."
            )
        ]

        if not self.build_ok:
            lines.append("")
            lines.append("BUILD / MANIFEST FAILURE:")
            err_body = _trim_text(self.build_stderr or "(no stderr captured)", 2500, keep_tail=True)
            lines.append(err_body)

        if self.failures:
            lines.append("")
            shown = self.failures[: max(0, int(max_failures))]
            lines.append(f"FAILURES (showing {len(shown)} of {len(self.failures)}):")
            for idx, fail in enumerate(shown, start=1):
                check = fail.get("check", "unknown")
                expected = _trim_text(str(fail.get("expected", "")), 300)
                actual = _trim_text(str(fail.get("actual", "")), 300)
                detail = _trim_text(str(fail.get("detail", "")), 500)
                lines.append(f"{idx}. [{check}] expected: {expected} | actual: {actual}")
                if detail:
                    lines.append(f"   detail: {detail}")
            remaining = len(self.failures) - len(shown)
            if remaining > 0:
                lines.append(f"... and {remaining} additional failure(s) omitted.")

        if not self.passed:
            lines.append("")
            lines.append(
                "Fix the underlying implementation defects (and arena_manifest.json if needed), "
                "ensure clean builds/persistence, and satisfy all contract requirements generally "
                "(do not hardcode oracle inputs)."
            )

        return "\n".join(lines)


class CheckRecorder:
    """Deterministic black-box assertion accumulator shared by all oracles."""

    def __init__(self, spec_id: str, target_id: str, phase: int) -> None:
        self.spec_id = spec_id
        self.target_id = target_id
        self.phase = phase
        self.passed_checks = 0
        self.total_checks = 0
        self.failures: list[dict[str, str]] = []

    def check(
        self,
        name: str,
        condition: bool,
        expected: str,
        actual: str,
        detail: str = "",
    ) -> bool:
        """Record a single deterministic check result and return condition."""
        self.total_checks += 1
        if condition:
            self.passed_checks += 1
            return True
        self.failures.append(
            {
                "check": name,
                "expected": _trim_text(str(expected), 400),
                "actual": _trim_text(str(actual), 400),
                "detail": _trim_text(str(detail), 800),
            }
        )
        return False

    def fail(self, name: str, expected: str, actual: str, detail: str = "") -> bool:
        """Explicitly record a failed check."""
        return self.check(name, False, expected, actual, detail)

    def build_verdict(
        self,
        *,
        wall_ms: float,
        build_ok: bool,
        build_stderr: str = "",
    ) -> OracleVerdict:
        """Finalize an OracleVerdict from recorded checks."""
        passed = (
            bool(build_ok)
            and self.total_checks > 0
            and self.passed_checks == self.total_checks
            and len(self.failures) == 0
        )
        return OracleVerdict(
            passed=passed,
            phase=self.phase,
            spec_id=self.spec_id,
            target_id=self.target_id,
            passed_checks=self.passed_checks,
            total_checks=self.total_checks,
            failures=list(self.failures),
            wall_ms=wall_ms,
            build_ok=build_ok,
            build_stderr=build_stderr,
        )


def run_oracle(
    spec_id: str,
    target_id: str,
    program_dir: Path,
    phase: int,
) -> OracleVerdict:
    """Dispatch black-box oracle verification for (spec_id, target_id, phase)."""
    if phase not in (1, 2):
        raise ValueError(f"Invalid phase {phase!r}; expected 1 or 2.")

    resolved_dir = Path(program_dir)

    if spec_id == "ledger":
        from benchmarks.stress_arena.oracles import ledger_oracle

        return (
            ledger_oracle.verify_phase1(resolved_dir, target_id)
            if phase == 1
            else ledger_oracle.verify_phase2(resolved_dir, target_id)
        )

    if spec_id == "polyglot_rules":
        from benchmarks.stress_arena.oracles import polyglot_oracle

        return (
            polyglot_oracle.verify_phase1(resolved_dir, target_id)
            if phase == 1
            else polyglot_oracle.verify_phase2(resolved_dir, target_id)
        )

    if spec_id == "issue_portal":
        from benchmarks.stress_arena.oracles import portal_oracle

        return (
            portal_oracle.verify_phase1(resolved_dir, target_id)
            if phase == 1
            else portal_oracle.verify_phase2(resolved_dir, target_id)
        )

    raise ValueError(
        f"Unknown spec_id {spec_id!r}; expected one of 'ledger', 'polyglot_rules', 'issue_portal'."
    )
