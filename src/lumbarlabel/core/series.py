"""Series-level metadata and action-branch definitions (pure Python)."""
from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Mapping

from . import geometry

ACTIONS = [
    ("前屈", "flexion"),
    ("后伸", "extension"),
    ("中立", "neutral"),
    ("其他", "other"),
]
PHASES = [
    ("去程", "outbound"),
    ("回程", "return"),
    ("整体", "whole"),
]
ACTION_LABELS = {value: label for label, value in ACTIONS}
PHASE_LABELS = {value: label for label, value in PHASES}


@dataclass
class Branch:
    action: str = "flexion"
    phase: str = "outbound"
    start: str = ""
    end: str = ""

    @property
    def label(self) -> str:
        return (
            f"{ACTION_LABELS.get(self.action, self.action)}"
            f"{PHASE_LABELS.get(self.phase, self.phase)}"
        )

    def to_dict(self) -> dict[str, Any]:
        return {
            "action": self.action,
            "phase": self.phase,
            "start": self.start,
            "end": self.end,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Branch":
        return cls(
            action=str(data.get("action", "flexion")),
            phase=str(data.get("phase", "outbound")),
            start=str(data.get("start", "")),
            end=str(data.get("end", "")),
        )


@dataclass
class SeriesMeta:
    series: str
    position: str = ""
    visible_range: str = ""
    preprocessing: str = ""
    order: int = 0
    branches: list[Branch] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return {
            "series": self.series,
            "position": self.position,
            "visible_range": self.visible_range,
            "preprocessing": self.preprocessing,
            "order": int(self.order),
            "branches": [branch.to_dict() for branch in self.branches],
        }

    @classmethod
    def from_dict(cls, series: str, data: dict[str, Any]) -> "SeriesMeta":
        branches = []
        for item in data.get("branches", []):
            try:
                branches.append(Branch.from_dict(item))
            except (TypeError, ValueError):
                continue
        return cls(
            series=series,
            position=str(data.get("position", "")),
            visible_range=str(data.get("visible_range", "")),
            preprocessing=str(data.get("preprocessing", "")),
            order=int(data.get("order", 0)),
            branches=branches,
        )

    def branches_for(
        self, frame_stem: str, order: Mapping[str, int] | None = None
    ) -> list[Branch]:
        stem = Path(frame_stem).stem
        if order is None:
            return [
                branch
                for branch in self.branches
                if branch.start and branch.end and branch.start <= stem <= branch.end
            ]
        index_by_stem = {
            Path(str(key)).stem: int(value) for key, value in order.items()
        }
        stem_index = index_by_stem.get(stem)
        if stem_index is None:
            return []
        matches: list[Branch] = []
        for branch in self.branches:
            if not branch.start or not branch.end:
                continue
            start_index = index_by_stem.get(Path(branch.start).stem)
            end_index = index_by_stem.get(Path(branch.end).stem)
            if start_index is None or end_index is None:
                continue
            low, high = (
                (start_index, end_index)
                if start_index <= end_index
                else (end_index, start_index)
            )
            if low <= stem_index <= high:
                matches.append(branch)
        return matches

    def branch_at(
        self,
        frame_stem: str,
        index: int = 0,
        order: Mapping[str, int] | None = None,
    ) -> Branch | None:
        matches = self.branches_for(frame_stem, order=order)
        return matches[index] if 0 <= index < len(matches) else None


def alpha_for_frame(frame) -> float | None:
    """L1-minus-S1 upper-endplate direction difference, if both are measured."""
    l1 = frame.vertebrae.get("L1")
    s1 = frame.vertebrae.get("S1")
    if (
        l1 is None
        or s1 is None
        or l1.direction_status != "measured"
        or s1.direction_status != "measured"
    ):
        return None
    return geometry.wrap_deg(float(l1.angle_deg) - float(s1.angle_deg))


def branch_u(alpha: float | None, alpha_start: float | None, alpha_end: float | None) -> float | None:
    if alpha is None or alpha_start is None or alpha_end is None:
        return None
    span = float(alpha_end) - float(alpha_start)
    if abs(span) < 1e-9:
        return None
    return (float(alpha) - float(alpha_start)) / span

