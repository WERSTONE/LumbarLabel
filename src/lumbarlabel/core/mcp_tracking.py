"""Neighbor-frame similarity tracking proposals (read-only)."""
from __future__ import annotations

from typing import Any, Sequence

import numpy as np

from . import geometry
from .imaging import load_tracking_image
from .models import (
    FrameAnnotation,
    Transform,
    VERTEBRAE,
)
from .session import Session
from .mcp_data import (
    _pick_template,
    _resolve_frame,
    _resolve_series,
    resolve_subject,
)

def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    *,
    vertebrae: Sequence[str] | None = None,
    data_root: str | None = None,
    max_lookback: int = 30,
    similarity: Any = None,
    repeat: str | None = None,
) -> dict:
    """Track template placements from the nearest annotated anchor frame.

    Each requested vertebra is resolved independently: prefer the nearest
    confirmed annotation anchor within ``max_lookback`` frames; if none exists
    fall back to a draft anchor and mark ``anchor_is_draft``. Returns candidate
    transforms plus per-anchor confidence statistics (does not write).
    """
    if repeat is not None and str(repeat).strip():
        raise ValueError(
            "track_from_previous is not available in blind/repeat scope"
        )
    if int(max_lookback) < 1:
        raise ValueError("max_lookback must be >= 1")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    index = entry.images.index(image_path)
    targets = list(dict.fromkeys(vertebrae)) if vertebrae else list(VERTEBRAE)
    for level in targets:
        if level not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {level}")
    session = Session(root)
    store = session.store

    annotation_cache: dict[int, FrameAnnotation] = {}

    def annotation_at(j: int) -> FrameAnnotation:
        if j not in annotation_cache:
            annotation_cache[j] = store.load_frame(entry.images[j], 0, 0)
        return annotation_cache[j]

    def find_anchor(level: str):
        nearest_draft = None
        for distance in range(1, int(max_lookback) + 1):
            for direction, j in ((-1, index - distance), (1, index + distance)):
                if j < 0 or j >= len(entry.images):
                    continue
                frame_annotation = annotation_at(j)
                measurement = frame_annotation.vertebrae.get(level)
                if measurement is None or measurement.transform is None:
                    continue
                try:
                    template = _pick_template(
                        session,
                        level,
                        template_version=measurement.template_version,
                        template_source=measurement.template_source or None,
                    )
                except ValueError:
                    continue
                candidate = (j, measurement, template, direction)
                if measurement.review_state == "confirmed":
                    return candidate
                if nearest_draft is None:
                    nearest_draft = candidate
        return nearest_draft

    anchors = {}
    untracked: list[dict] = []
    for level in targets:
        anchor = find_anchor(level)
        if anchor is None:
            untracked.append(
                {
                    "vertebra": level,
                    "reason": f"no usable annotated anchor within {max_lookback} frames",
                }
            )
        else:
            anchors[level] = anchor

    image_cache: dict[Path, np.ndarray] = {}

    def tracking_image(path: Path) -> np.ndarray:
        if path not in image_cache:
            image_cache[path] = load_tracking_image(path)
        return image_cache[path]

    candidates = []
    low_threshold = 0.30
    for level, (anchor_index, anchor_measurement, template, direction) in anchors.items():
        transform = Transform.from_dict(anchor_measurement.transform.to_dict())
        anchor_lam = float(transform.lam)
        direction_step = 1 if anchor_index < index else -1
        current_image = tracking_image(entry.images[anchor_index])
        confidences: list[float] = [1.0]
        anomaly = None
        max_step_px = 0.0
        max_step_scale = 0.0
        max_step_rot = 0.0
        template_linear = float(template.linear_size_px)
        for current_index in range(
            anchor_index + direction_step, index + direction_step, direction_step
        ):
            next_image = tracking_image(entry.images[current_index])
            result, confidence = similarity(
                current_image,
                next_image,
                template.contour_array(),
                template.centroid_array(),
                [
                    transform.cx,
                    transform.cy,
                    transform.lam,
                    transform.phi_deg,
                ],
            )
            next_transform = Transform(
                cx=result["cx"],
                cy=result["cy"],
                lam=result["lam"],
                phi_deg=result["phi_deg"],
            )
            step_px = float(
                np.hypot(
                    next_transform.cx - transform.cx,
                    next_transform.cy - transform.cy,
                )
            )
            step_scale = (
                abs(next_transform.lam / max(transform.lam, 1e-9) - 1.0) * 100.0
            )
            step_rot = abs(
                (next_transform.phi_deg - transform.phi_deg + 180.0) % 360.0 - 180.0
            )
            max_step_px = max(max_step_px, step_px)
            max_step_scale = max(max_step_scale, step_scale)
            max_step_rot = max(max_step_rot, step_rot)
            body_span = template_linear * max(transform.lam, 1e-9)
            center_limit = max(16.0, 0.22 * body_span)
            if (
                step_px > center_limit
                or step_scale > 12.0
                or step_rot > 10.0
                or abs(next_transform.lam / anchor_lam - 1.0) > 0.20
            ):
                anomaly = (
                    f"tracking anomaly at {entry.images[current_index].name}: "
                    f"step={step_px:.1f}px scale_step={step_scale:.1f}% "
                    f"rot_step={step_rot:.1f}deg lam_ratio={next_transform.lam / anchor_lam:.2f}"
                )
                break
            transform = next_transform
            confidences.append(float(confidence))
            current_image = next_image
        if anomaly is not None:
            untracked.append(
                {
                    "vertebra": level,
                    "reason": anomaly,
                    "anchor_frame": entry.images[anchor_index].name,
                }
            )
            continue
        final_confidence = confidences[-1] if len(confidences) > 1 else 1.0
        min_confidence = min(confidences)
        mean_confidence = sum(confidences) / len(confidences)
        lam_drift = abs(float(transform.lam) / anchor_lam - 1.0)
        anchor_is_draft = anchor_measurement.review_state != "confirmed"
        low_confidence = bool(
            min_confidence < low_threshold
            or lam_drift > 0.15
            or max_step_px > 12.0
            or max_step_scale > 10.0
            or max_step_rot > 8.0
        )
        candidates.append(
            {
                "vertebra": level,
                "cx": round(float(transform.cx), 4),
                "cy": round(float(transform.cy), 4),
                "lam": round(float(transform.lam), 6),
                "phi_deg": round(float(transform.phi_deg), 4),
                "sign": int(anchor_measurement.sign),
                "template_version": int(template.version),
                "template_source": template.source_image,
                "confidence": round(float(final_confidence), 4),
                "min_confidence": round(float(min_confidence), 4),
                "mean_confidence": round(float(mean_confidence), 4),
                "low_confidence": low_confidence,
                "chain_broken": bool(
                    min_confidence < 0.15
                    or lam_drift > 0.20
                    or max_step_scale > 12.0
                    or max_step_rot > 10.0
                ),
                "trusted": bool(not low_confidence and not anchor_is_draft),
                "anchor_frame": entry.images[anchor_index].name,
                "anchor_direction": "previous" if anchor_index < index else "next",
                "anchor_review_state": str(anchor_measurement.review_state),
                "anchor_source": str(anchor_measurement.source),
                "anchor_is_draft": bool(anchor_is_draft),
                "frames_tracked": abs(index - anchor_index),
                "max_step_px": round(float(max_step_px), 3),
                "max_step_scale_pct": round(float(max_step_scale), 3),
                "max_step_rot_deg": round(float(max_step_rot), 3),
                "lam_drift_ratio": round(float(lam_drift), 4),
            }
        )

    # Joint geometric sanity check: overlapping/duplicate boxes indicate drift.
    warnings: list[str] = []
    boxes = {}
    for item in candidates:
        template = _pick_template(
            session,
            item["vertebra"],
            template_version=item["template_version"],
            template_source=item["template_source"],
        )
        contour = geometry.similarity_apply(
            template.contour_array(),
            template.centroid_array(),
            (item["cx"], item["cy"]),
            item["lam"],
            item["phi_deg"],
        )
        boxes[item["vertebra"]] = (
            float(contour[:, 0].min()),
            float(contour[:, 1].min()),
            float(contour[:, 0].max()),
            float(contour[:, 1].max()),
        )
    levels = [v for v in VERTEBRAE if v in boxes]
    for i, first in enumerate(levels):
        for second in levels[i + 1:]:
            a = boxes[first]
            b = boxes[second]
            ix = max(0.0, min(a[2], b[2]) - max(a[0], b[0]))
            iy = max(0.0, min(a[3], b[3]) - max(a[1], b[1]))
            inter = ix * iy
            if inter <= 0:
                continue
            area_a = max(1.0, (a[2] - a[0]) * (a[3] - a[1]))
            area_b = max(1.0, (b[2] - b[0]) * (b[3] - b[1]))
            ratio = inter / min(area_a, area_b)
            if ratio > 0.35:
                warnings.append(
                    f"{first}/{second} bounding boxes overlap {ratio:.2f}"
                )
                for level in (first, second):
                    for item in candidates:
                        if item["vertebra"] == level:
                            item["low_confidence"] = True
                            item["trusted"] = False
                            item["geometry_warning"] = True

    anchor_frames = {item["anchor_frame"] for item in candidates}
    single_anchor = next(iter(anchor_frames)) if len(anchor_frames) == 1 else None
    all_previous = bool(candidates) and all(
        item["anchor_direction"] == "previous" for item in candidates
    )
    return {
        "found": bool(candidates),
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "anchor_frame": single_anchor,
        "previous_frame": single_anchor if all_previous else None,
        "frames_tracked": max(
            (item["frames_tracked"] for item in candidates), default=0
        ),
        "candidates": candidates,
        "untracked": untracked,
        "warnings": warnings,
        "message": (
            "candidates are proposals only; check trusted/low_confidence/untracked and render before save_drafts"
            if candidates
            else f"no trackable vertebrae (check anchors/untracked within {max_lookback} frames)"
        ),
    }
