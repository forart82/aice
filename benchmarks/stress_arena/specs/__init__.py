"""Rosetta specification registry for the Polyglot Stress Arena (Step 21_01)."""
from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass

from benchmarks.stress_arena.matrix import TargetDef
from benchmarks.stress_arena.specs import issue_portal, ledger, polyglot_rules


@dataclass(frozen=True)
class RosettaSpec:
    """Language-agnostic Rosetta program specification with Phase 1 & Phase 2 prompts."""

    spec_id: str
    title: str
    kind: str  # "cli" | "http"
    min_files: int
    min_loc: int
    required_manifest_fields: tuple[str, ...]
    phase1_builder: Callable[[TargetDef], str]
    phase2_builder: Callable[[TargetDef], str]

    def render_phase1_prompt(self, target: TargetDef) -> str:
        """Render the Phase 1 build prompt specialized for `target`."""
        return self.phase1_builder(target)

    def render_phase2_prompt(self, target: TargetDef) -> str:
        """Render the Phase 2 refactor/evolution prompt specialized for `target`."""
        return self.phase2_builder(target)

    def to_dict(self) -> dict[str, object]:
        return {
            "spec_id": self.spec_id,
            "title": self.title,
            "kind": self.kind,
            "min_files": self.min_files,
            "min_loc": self.min_loc,
            "required_manifest_fields": list(self.required_manifest_fields),
        }


SPECS: dict[str, RosettaSpec] = {
    ledger.SPEC_ID: RosettaSpec(
        spec_id=ledger.SPEC_ID,
        title=ledger.TITLE,
        kind=ledger.KIND,
        min_files=ledger.MIN_FILES,
        min_loc=ledger.MIN_LOC,
        required_manifest_fields=ledger.REQUIRED_MANIFEST_FIELDS,
        phase1_builder=ledger.build_phase1_prompt,
        phase2_builder=ledger.build_phase2_prompt,
    ),
    polyglot_rules.SPEC_ID: RosettaSpec(
        spec_id=polyglot_rules.SPEC_ID,
        title=polyglot_rules.TITLE,
        kind=polyglot_rules.KIND,
        min_files=polyglot_rules.MIN_FILES,
        min_loc=polyglot_rules.MIN_LOC,
        required_manifest_fields=polyglot_rules.REQUIRED_MANIFEST_FIELDS,
        phase1_builder=polyglot_rules.build_phase1_prompt,
        phase2_builder=polyglot_rules.build_phase2_prompt,
    ),
    issue_portal.SPEC_ID: RosettaSpec(
        spec_id=issue_portal.SPEC_ID,
        title=issue_portal.TITLE,
        kind=issue_portal.KIND,
        min_files=issue_portal.MIN_FILES,
        min_loc=issue_portal.MIN_LOC,
        required_manifest_fields=issue_portal.REQUIRED_MANIFEST_FIELDS,
        phase1_builder=issue_portal.build_phase1_prompt,
        phase2_builder=issue_portal.build_phase2_prompt,
    ),
}


def get_spec(spec_id: str) -> RosettaSpec:
    """Return the RosettaSpec for `spec_id` or raise KeyError."""
    if spec_id not in SPECS:
        valid = ", ".join(SPECS.keys())
        raise KeyError(f"Unknown spec_id {spec_id!r}. Valid specs: {valid}")
    return SPECS[spec_id]


__all__ = ["RosettaSpec", "SPECS", "get_spec"]
