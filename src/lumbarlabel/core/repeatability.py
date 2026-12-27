"""Repeatability comparison between primary and blind-repeat annotations."""
from __future__ import annotations

import math
from pathlib import Path

from .models import FrameAnnotation
from .store import SubjectStore, scan_subject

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
                    "sign_match": None,
                    "sign_mismatch": None,
                }
            )
            continue
        distance = float(
            math.hypot(
                r.centroid[0] - p.centroid[0],
                r.centroid[1] - p.centroid[1],
            )
        )
        sign_match = int(p.sign) == int(r.sign)
        angle_diff = None
        if p.direction_status == "measured" and r.direction_status == "measured":
            delta = (
                float(r.directed_angle_deg) - float(p.directed_angle_deg) + 180.0
            ) % 360.0 - 180.0
            angle_diff = abs(delta)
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
                "sign_match": sign_match,
                "sign_mismatch": not sign_match,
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
        "sign_mismatch": sum(
            1 for row in rows if row["status"] == "both" and row.get("sign_mismatch")
        ),
    }
    return {"rows": rows, "summary": summary}


def _stats(values: list[float]) -> dict:
    if not values:
        return {"n": 0, "mean": None, "std": None, "max": None}
    mean = sum(values) / len(values)
    variance = (
        sum((value - mean) ** 2 for value in values) / (len(values) - 1)
        if len(values) > 1
        else 0.0
    )
    return {
        "n": len(values),
        "mean": mean,
        "std": math.sqrt(variance),
        "max": max(values),
    }


def aggregate_repeatability(root: Path) -> dict:
    """Aggregate all blind-repeat comparisons of a subject across frames."""
    root = Path(root)
    store = SubjectStore(root)
    rows = []
    frames = set()
    repeats = set()
    for series in scan_subject(root):
        for image in series.images:
            repeat_ids = store.list_repeats(image)
            if not repeat_ids:
                continue
            primary = store.load_frame(image, 0, 0)
            for repeat_id in repeat_ids:
                repeat = store.load_repeat(image, repeat_id, 0, 0)
                repeats.add(repeat_id)
                result = compare_frames(primary, repeat)
                for row in result["rows"]:
                    rows.append(
                        {
                            **row,
                            "series": series.name,
                            "frame": image.name,
                            "repeat": repeat_id,
                        }
                    )
                frames.add((series.name, image.stem))
    distances = [row["distance_px"] for row in rows if row["distance_px"] is not None]
    angles = [row["angle_diff_deg"] for row in rows if row["angle_diff_deg"] is not None]
    ratios = [row["area_ratio"] for row in rows if row["area_ratio"] is not None]
    by_vertebra = {}
    for vertebra in VERTEBRAE:
        subset = [row for row in rows if row["vertebra"] == vertebra]
        by_vertebra[vertebra] = {
            "pairs": sum(1 for row in subset if row["status"] == "both"),
            "sign_mismatch": sum(
                1 for row in subset if row.get("sign_mismatch")
            ),
            "distance": _stats(
                [row["distance_px"] for row in subset if row["distance_px"] is not None]
            ),
            "angle": _stats(
                [row["angle_diff_deg"] for row in subset if row["angle_diff_deg"] is not None]
            ),
            "area_ratio": _stats(
                [row["area_ratio"] for row in subset if row["area_ratio"] is not None]
            ),
        }
    summary = {
        "frames": len(frames),
        "repeats": len(repeats),
        "pairs": len(distances),
        "distance": _stats(distances),
        "angle": _stats(angles),
        "area_ratio": _stats(ratios),
        "missing_in_repeat": sum(1 for row in rows if row["status"] == "missing_in_repeat"),
        "missing_in_primary": sum(1 for row in rows if row["status"] == "missing_in_primary"),
        "sign_mismatch": sum(1 for row in rows if row.get("sign_mismatch")),
    }
    return {"summary": summary, "by_vertebra": by_vertebra, "rows": rows}

