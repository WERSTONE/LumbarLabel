"""Repeatability comparison between primary and blind-repeat annotations."""
from __future__ import annotations

import math

from . import geometry
from .models import FrameAnnotation

VERTEBRAE = ["L1", "L2", "L3", "L4", "L5", "S1"]


def compare_frames(primary: FrameAnnotation, repeat: FrameAnnotation) -> dict:
    rows = []
    distances = []
    angles = []
    area_ratios = []
    for vertebra in VERTEBRAE:
        p = primary.vertebrae.get(vertebra)
        r = repeat.vertebrae.get(vertebra)
        if p is None and r is None:
            continue
        if p is None or r is None:
            rows.append(
                {
                    "vertebra": vertebra,
                    "status": "missing_in_repeat" if r is None else "missing_in_primary",
                    "distance_px": None,
                    "angle_diff_deg": None,
                    "area_ratio": None,
                    "primary_angle": p.angle_deg if p is not None else None,
                    "repeat_angle": r.angle_deg if r is not None else None,
                }
            )
            continue
        distance = float(
            math.hypot(
                r.centroid[0] - p.centroid[0],
                r.centroid[1] - p.centroid[1],
            )
        )
        angle_diff = None
        if p.direction_status == "measured" and r.direction_status == "measured":
            angle_diff = abs(geometry.wrap_deg(r.angle_deg - p.angle_deg))
            angles.append(angle_diff)
        area_ratio = float(r.area_px2 / p.area_px2) if p.area_px2 > 0 else None
        distances.append(distance)
        if area_ratio is not None:
            area_ratios.append(area_ratio)
        rows.append(
            {
                "vertebra": vertebra,
                "status": "both",
                "distance_px": distance,
                "angle_diff_deg": angle_diff,
                "area_ratio": area_ratio,
                "primary_angle": p.angle_deg,
                "repeat_angle": r.angle_deg,
                "primary_review": p.review_state,
                "repeat_review": r.review_state,
            }
        )
    summary = {
        "n": len(distances),
        "mean_distance_px": sum(distances) / len(distances) if distances else None,
        "max_distance_px": max(distances) if distances else None,
        "mean_angle_diff_deg": sum(angles) / len(angles) if angles else None,
        "max_angle_diff_deg": max(angles) if angles else None,
        "mean_area_ratio": sum(area_ratios) / len(area_ratios) if area_ratios else None,
        "missing_in_repeat": sum(1 for row in rows if row["status"] == "missing_in_repeat"),
        "missing_in_primary": sum(1 for row in rows if row["status"] == "missing_in_primary"),
    }
    return {"rows": rows, "summary": summary}
