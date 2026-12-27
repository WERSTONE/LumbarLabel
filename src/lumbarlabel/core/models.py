"""Typed data objects shared by the core and the UI."""
from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime
import math
from typing import Any

import numpy as np

from . import geometry

VERTEBRAE = ["L1", "L2", "L3", "L4", "L5", "S1"]


def now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _xy(points) -> list[list[float]]:
    return [[float(x), float(y)] for x, y in np.asarray(points, dtype=float)]


@dataclass
class Endplate:
    angle_deg: float
    sign: int
    rms_px: float
    span_px: float
    arc_indices: list[int]
    arc_points: list[list[float]]

    def to_dict(self) -> dict[str, Any]:
        return {
            "angle_deg": round(float(self.angle_deg), 6),
            "sign": int(self.sign),
            "rms_px": round(float(self.rms_px), 4),
            "span_px": round(float(self.span_px), 4),
            "arc_indices": [int(i) for i in self.arc_indices],
            "arc_points": _xy(self.arc_points),
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Endplate":
        return cls(
            angle_deg=float(data["angle_deg"]),
            sign=int(data.get("sign", 1)),
            rms_px=float(data.get("rms_px", 0.0)),
            span_px=float(data.get("span_px", 0.0)),
            arc_indices=[int(i) for i in data.get("arc_indices", [])],
            arc_points=[[float(x), float(y)] for x, y in data.get("arc_points", [])],
        )


@dataclass
class Template:
    vertebra: str
    contour: list[list[float]]
    centroid: list[float]
    area_px2: float
    linear_size_px: float
    endplate: Endplate
    source_image: str
    version: int = 1
    created_at: str = field(default_factory=now_iso)

    @classmethod
    def build(
        cls,
        vertebra: str,
        contour,
        arc_indices: list[int],
        source_image: str,
        sign: int = 1,
        step: float = 2.0,
    ) -> "Template":
        pts = geometry.as_points(contour)
        area = geometry.polygon_area(pts)
        centroid = geometry.polygon_centroid(pts)
        arc_pts = geometry.resample_polyline(
            geometry.arc_points(pts, arc_indices), step=step
        )
        line = geometry.fit_line(arc_pts)
        angle = geometry.wrap_deg(math.degrees(line.angle_rad))
        endplate = Endplate(
            angle_deg=angle,
            sign=int(sign),
            rms_px=float(line.rms),
            span_px=float(line.span),
            arc_indices=[int(i) for i in arc_indices],
            arc_points=_xy(geometry.arc_points(pts, arc_indices)),
        )
        return cls(
            vertebra=vertebra,
            contour=_xy(pts),
            centroid=[float(centroid[0]), float(centroid[1])],
            area_px2=float(area),
            linear_size_px=float(math.sqrt(max(area, 1e-9))),
            endplate=endplate,
            source_image=source_image,
            version=1,
        )

    def contour_array(self) -> np.ndarray:
        return geometry.as_points(self.contour)

    def centroid_array(self) -> np.ndarray:
        return np.asarray(self.centroid, dtype=float)

    def to_dict(self) -> dict[str, Any]:
        directed = float(geometry.directed_angle_deg(self.endplate.angle_deg, self.endplate.sign))
        theta = math.radians(directed)
        return {
            "version": int(self.version),
            "source_image": self.source_image,
            "contour": _xy(self.contour),
            "centroid": [float(self.centroid[0]), float(self.centroid[1])],
            "area_px2": round(float(self.area_px2), 4),
            "linear_size_px": round(float(self.linear_size_px), 4),
            "scale_percent": 100.0,
            "angle_deg": round(float(self.endplate.angle_deg), 6),
            "sign": int(self.endplate.sign),
            "directed_angle_deg": round(directed, 6),
            "direction_unit": [round(math.cos(theta), 8), round(math.sin(theta), 8)],
            "endplate": self.endplate.to_dict(),
            "created_at": self.created_at,
        }

    @classmethod
    def from_dict(cls, vertebra: str, data: dict[str, Any]) -> "Template":
        area = float(data.get("area_px2", 0.0))
        return cls(
            vertebra=vertebra,
            contour=[[float(x), float(y)] for x, y in data["contour"]],
            centroid=[float(data["centroid"][0]), float(data["centroid"][1])],
            area_px2=area,
            linear_size_px=float(data.get("linear_size_px", math.sqrt(max(area, 1e-9)))),
            endplate=Endplate.from_dict(data["endplate"]),
            source_image=str(data.get("source_image", "")),
            version=int(data.get("version", 1)),
            created_at=str(data.get("created_at", now_iso())),
        )


@dataclass
class Transform:
    cx: float
    cy: float
    lam: float = 1.0
    phi_deg: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "cx": round(float(self.cx), 4),
            "cy": round(float(self.cy), 4),
            "lam": round(float(self.lam), 6),
            "phi_deg": round(float(self.phi_deg), 4),
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Transform":
        return cls(
            cx=float(data["cx"]),
            cy=float(data["cy"]),
            lam=float(data.get("lam", 1.0)),
            phi_deg=float(data.get("phi_deg", 0.0)),
        )

    def interpolate(self, other: "Transform", t: float) -> "Transform":
        delta_phi = (float(other.phi_deg) - float(self.phi_deg) + 180.0) % 360.0 - 180.0
        return Transform(
            cx=float(self.cx) + (float(other.cx) - float(self.cx)) * float(t),
            cy=float(self.cy) + (float(other.cy) - float(self.cy)) * float(t),
            lam=float(self.lam) + (float(other.lam) - float(self.lam)) * float(t),
            phi_deg=float(self.phi_deg) + delta_phi * float(t),
        )


@dataclass
class Measurement:
    vertebra: str
    contour: list[list[float]]
    centroid: list[float]
    angle_deg: float
    sign: int
    area_px2: float
    source: str = "template"
    template_version: int = 1
    template_source: str = ""
    transform: Transform | None = None
    position_status: str = "measured"
    direction_status: str = "measured"
    missing_reason: str | None = None
    missing_note: str = ""
    review_state: str = "confirmed"
    template_area_px2: float = 0.0
    template_linear_size_px: float = 0.0
    edge_score: float | None = None

    @classmethod
    def from_template(cls, template: Template, transform: Transform) -> "Measurement":
        src = template.contour_array()
        dst = geometry.similarity_apply(
            src,
            template.centroid_array(),
            (transform.cx, transform.cy),
            transform.lam,
            transform.phi_deg,
        )
        area = float(template.area_px2) * float(transform.lam) ** 2
        angle = geometry.wrap_deg(float(template.endplate.angle_deg) + float(transform.phi_deg))
        return cls(
            vertebra=template.vertebra,
            contour=_xy(dst),
            centroid=[float(transform.cx), float(transform.cy)],
            angle_deg=angle,
            sign=int(template.endplate.sign),
            area_px2=area,
            source="template",
            template_version=int(template.version),
            template_source=str(template.source_image),
            transform=transform,
            template_area_px2=float(template.area_px2),
            template_linear_size_px=float(template.linear_size_px),
        )

    @property
    def linear_size_px(self) -> float:
        return math.sqrt(max(float(self.area_px2), 0.0))

    @property
    def directed_angle_deg(self) -> float:
        return float(geometry.directed_angle_deg(self.angle_deg, self.sign))

    @property
    def direction_unit(self) -> list[float]:
        theta = math.radians(self.directed_angle_deg)
        return [math.cos(theta), math.sin(theta)]

    @property
    def scale_percent(self) -> float:
        lam = float(self.transform.lam) if self.transform is not None else 1.0
        return lam * 100.0

    @property
    def area_ratio(self) -> float:
        template_area = float(self.template_area_px2)
        if template_area <= 0:
            lam = float(self.transform.lam) if self.transform is not None else 1.0
            template_area = float(self.area_px2) / (lam * lam) if lam else 0.0
        return float(self.area_px2) / template_area if template_area > 0 else 0.0

    def to_dict(self) -> dict[str, Any]:
        lam = float(self.transform.lam) if self.transform is not None else 1.0
        template_area = float(self.template_area_px2)
        if template_area <= 0:
            template_area = float(self.area_px2) / (lam * lam) if lam else float(self.area_px2)
        template_linear = float(self.template_linear_size_px) or math.sqrt(
            max(template_area, 0.0)
        )
        data = {
            "source": self.source,
            "template_version": int(self.template_version),
            "template_source": self.template_source,
            "contour": _xy(self.contour),
            "centroid": [float(self.centroid[0]), float(self.centroid[1])],
            "angle_deg": round(float(self.angle_deg), 6),
            "sign": int(self.sign),
            "area_px2": round(float(self.area_px2), 4),
            "position_status": self.position_status,
            "direction_status": self.direction_status,
            "missing_reason": self.missing_reason,
            "missing_note": self.missing_note,
            "review_state": self.review_state,
            "directed_angle_deg": (
                round(self.directed_angle_deg, 6)
                if self.direction_status == "measured"
                else None
            ),
            "direction_unit": (
                [round(value, 8) for value in self.direction_unit]
                if self.direction_status == "measured"
                else None
            ),
            "linear_size_px": round(self.linear_size_px, 4),
            "scale_percent": round(self.scale_percent, 4),
            "area_ratio": round(self.area_ratio, 6),
            "template_area_px2": round(template_area, 4),
            "template_linear_size_px": round(template_linear, 4),
            "edge_score": (
                round(float(self.edge_score), 6)
                if self.edge_score is not None
                else None
            ),
        }
        if self.transform is not None:
            data["transform"] = self.transform.to_dict()
        return data

    @classmethod
    def from_dict(cls, vertebra: str, data: dict[str, Any]) -> "Measurement":
        transform = data.get("transform")
        return cls(
            vertebra=vertebra,
            contour=[[float(x), float(y)] for x, y in data["contour"]],
            centroid=[float(data["centroid"][0]), float(data["centroid"][1])],
            angle_deg=float(data["angle_deg"]),
            sign=int(data.get("sign", 1)),
            area_px2=float(data.get("area_px2", 0.0)),
            source=str(data.get("source", "template")),
            template_version=int(data.get("template_version", 1)),
            template_source=str(data.get("template_source", "")),
            transform=Transform.from_dict(transform) if transform else None,
            position_status=str(data.get("position_status", "measured")),
            direction_status=str(data.get("direction_status", "measured")),
            missing_reason=str(data["missing_reason"]) if data.get("missing_reason") else None,
            missing_note=str(data.get("missing_note", "")),
            review_state=str(data.get("review_state", "confirmed")),
            template_area_px2=float(data.get("template_area_px2", 0.0)),
            template_linear_size_px=float(data.get("template_linear_size_px", 0.0)),
            edge_score=(
                float(data["edge_score"])
                if data.get("edge_score") is not None
                else None
            ),
        )


@dataclass
class MissingRecord:
    vertebra: str
    reason: str = "occluded"
    position: str = "missing"
    direction: str = "missing"
    note: str = ""
    anchor: list[float] | None = None
    review_state: str = "confirmed"
    source: str = "human"

    def to_dict(self) -> dict[str, Any]:
        data = {
            "reason": self.reason,
            "position": self.position,
            "direction": self.direction,
            "note": self.note,
            "review_state": self.review_state,
            "source": self.source,
        }
        if self.anchor is not None:
            data["anchor"] = [float(self.anchor[0]), float(self.anchor[1])]
        return data

    @classmethod
    def from_dict(cls, vertebra: str, data: dict[str, Any]) -> "MissingRecord":
        anchor = data.get("anchor")
        return cls(
            vertebra=vertebra,
            reason=str(data.get("reason", "occluded")),
            position=str(data.get("position", "missing")),
            direction=str(data.get("direction", "missing")),
            note=str(data.get("note", "")),
            anchor=[float(anchor[0]), float(anchor[1])] if anchor else None,
            review_state=str(data.get("review_state", "confirmed")),
            source=str(data.get("source", "human")),
        )


@dataclass
class FrameAnnotation:
    image: str
    width: int
    height: int
    vertebrae: dict[str, Measurement] = field(default_factory=dict)
    missing: dict[str, MissingRecord] = field(default_factory=dict)
    updated_at: str = field(default_factory=now_iso)

    def touch(self) -> None:
        self.updated_at = now_iso()

    def to_dict(self) -> dict[str, Any]:
        recorded = set(self.vertebrae) | set(self.missing)
        return {
            "schema": "lumbarlabel/frame/2",
            "spec_version": "measure-v3",
            "image": self.image,
            "width": int(self.width),
            "height": int(self.height),
            "updated_at": self.updated_at,
            "frame_status": frame_status(self),
            "summary": {
                "recorded": len(recorded),
                "total": len(VERTEBRAE),
                "unrecorded": [v for v in VERTEBRAE if v not in recorded],
                "draft": sum(
                    1 for m in self.vertebrae.values() if m.review_state == "draft"
                )
                + sum(
                    1 for r in self.missing.values() if r.review_state == "draft"
                ),
                "draft_missing": sum(
                    1 for r in self.missing.values() if r.review_state == "draft"
                ),
                "missing": len(self.missing),
            },
            "vertebrae": {k: v.to_dict() for k, v in self.vertebrae.items()},
            "missing": {k: v.to_dict() for k, v in self.missing.items()},
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "FrameAnnotation":
        verts = {
            str(k): Measurement.from_dict(str(k), v)
            for k, v in data.get("vertebrae", {}).items()
        }
        missing = {
            str(k): MissingRecord.from_dict(str(k), v)
            for k, v in data.get("missing", {}).items()
        }
        return cls(
            image=str(data.get("image", "")),
            width=int(data.get("width", 0)),
            height=int(data.get("height", 0)),
            vertebrae=verts,
            missing=missing,
            updated_at=str(data.get("updated_at", now_iso())),
        )


def frame_status(frame: FrameAnnotation) -> str:
    """none | partial | draft | confirmed.

    A frame is complete only when every protocol vertebra has either a
    measurement or a missing record; draft measurements take precedence.
    """
    recorded = set(frame.vertebrae) | set(frame.missing)
    if not recorded:
        return "none"
    if any(m.review_state == "draft" for m in frame.vertebrae.values()) or any(
        r.review_state == "draft" for r in frame.missing.values()
    ):
        return "draft"
    if any(vertebra not in recorded for vertebra in VERTEBRAE):
        return "partial"
    return "confirmed"
