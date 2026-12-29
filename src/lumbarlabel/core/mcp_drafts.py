"""Draft and missing-record writes with confirmed-record protection."""
from __future__ import annotations

from pathlib import Path
from typing import Any, Sequence

import numpy as np
from PIL import Image

from .guidance import edge_score
from .imaging import load_gray
from .models import (
    FrameAnnotation,
    Measurement,
    MissingRecord,
    Template,
    Transform,
    VERTEBRAE,
    frame_status,
)
from .session import Session
from .store import normalize_repeat_id
from .mcp_candidates import (
    _normalize_sign,
    _normalize_transform,
    _resolve_candidate,
)
from .mcp_data import (
    _pick_template,
    _resolve_frame,
    _resolve_series,
    resolve_subject,
)

def _conflict_for(annotation: FrameAnnotation, vertebra: str) -> str | None:
    measurement = annotation.vertebrae.get(vertebra)
    if measurement is not None and measurement.review_state == "confirmed":
        return f"{vertebra}: confirmed measurement"
    record = annotation.missing.get(vertebra)
    if record is not None and record.review_state == "confirmed":
        return f"{vertebra}: confirmed missing record"
    return None


def _raise_on_conflicts(
    annotation: FrameAnnotation, vertebrae: Sequence[str], overwrite_confirmed: bool
) -> None:
    if overwrite_confirmed:
        return
    conflicts = [
        message
        for message in (_conflict_for(annotation, level) for level in vertebrae)
        if message
    ]
    if conflicts:
        raise ValueError(
            "refusing to overwrite confirmed annotation(s): "
            + ", ".join(conflicts)
            + "; pass overwrite_confirmed=True to override explicitly"
        )


def _draft_measurement(
    session: Session,
    vertebra: str,
    cx: float,
    cy: float,
    lam: float,
    phi_deg: float,
    *,
    sign: int | None,
    template_version: int | None,
    template_source: str | None,
    source: str,
    gray: np.ndarray,
    context: str = "",
    template: Template | None = None,
) -> Measurement:
    template = template or _pick_template(
        session, vertebra, template_version, template_source
    )
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        cx, cy, lam, phi_deg, context=context or vertebra
    )
    sign_i = _normalize_sign(
        sign, template.endplate.sign, context=context or vertebra
    )
    measurement = Measurement.from_template(
        template,
        Transform(cx=cx_f, cy=cy_f, lam=lam_f, phi_deg=phi_f),
    )
    measurement.sign = sign_i
    measurement.review_state = "draft"
    measurement.source = str(source)
    measurement.edge_score = float(edge_score(gray, measurement.contour))
    return measurement


def _draft_result(
    root: Path,
    entry,
    image_path: Path,
    vertebra: str,
    measurement: Measurement,
    status: str,
) -> dict:
    transform = measurement.transform
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "vertebra": vertebra,
        "review_state": measurement.review_state,
        "source": measurement.source,
        "template_version": int(measurement.template_version),
        "template_source": measurement.template_source,
        "cx": round(float(transform.cx), 4) if transform else round(float(measurement.centroid[0]), 4),
        "cy": round(float(transform.cy), 4) if transform else round(float(measurement.centroid[1]), 4),
        "lam": round(float(transform.lam), 6) if transform else 1.0,
        "phi_deg": round(float(transform.phi_deg), 4) if transform else 0.0,
        "centroid": [round(float(v), 3) for v in measurement.centroid],
        "angle_deg": round(float(measurement.angle_deg), 4),
        "sign": int(measurement.sign),
        "area_px2": round(float(measurement.area_px2), 3),
        "edge_score": (
            round(float(measurement.edge_score), 5)
            if measurement.edge_score is not None
            else None
        ),
        "frame_status": status,
    }


def save_draft(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    cx: float | None = None,
    cy: float | None = None,
    lam: float | None = None,
    phi_deg: float | None = None,
    *,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    bbox: Sequence[float] | None = None,
    quad: Sequence[Sequence[float]] | None = None,
    endplate_points: Sequence[Sequence[float]] | None = None,
    endplate_angle_deg: float | None = None,
    source: str = "llm",
    overwrite_confirmed: bool = False,
    data_root: str | None = None,
    repeat: str | None = None,
) -> dict:
    if phi_deg is not None and endplate_angle_deg is not None:
        raise ValueError(
            "provide either phi_deg or endplate_angle_deg, not both"
        )
    candidate: dict[str, Any] = {
        "vertebra": vertebra,
        "sign": sign,
        "template_version": template_version,
        "template_source": template_source,
    }
    visual_modes = (
        ("bbox", bbox),
        ("quad", quad),
        ("endplate_points", endplate_points),
    )
    has_visual_mode = any(value is not None for _key, value in visual_modes)
    if has_visual_mode:
        for key, value in visual_modes:
            if value is not None:
                candidate[key] = value
        if endplate_angle_deg is not None:
            candidate["endplate_angle_deg"] = endplate_angle_deg
        # Keep conflicting explicit fields so the shared resolver rejects
        # mixed visual-geometry + transform input instead of ignoring them.
        for key, value in (
            ("cx", cx),
            ("cy", cy),
            ("lam", lam),
            ("phi_deg", phi_deg),
        ):
            if value is not None:
                candidate[key] = value
    else:
        candidate.update(
            {
                "cx": cx,
                "cy": cy,
                "lam": lam,
                "phi_deg": phi_deg,
            }
        )
        if endplate_angle_deg is not None:
            candidate["endplate_angle_deg"] = endplate_angle_deg
            candidate.pop("phi_deg", None)
    result = save_drafts(
        subject,
        series,
        frame,
        [candidate],
        source=source,
        overwrite_confirmed=overwrite_confirmed,
        data_root=data_root,
        repeat=repeat,
    )
    row = result["results"][0]
    row["repeat"] = result.get("repeat")
    return row


def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: Sequence[dict],
    *,
    source: str = "llm",
    overwrite_confirmed: bool = False,
    data_root: str | None = None,
    repeat: str | None = None,
) -> dict:
    """Save several draft measurements to one frame atomically (one JSON write)."""
    if not candidates:
        raise ValueError("candidates must not be empty")
    if not isinstance(candidates, Sequence) or isinstance(candidates, (str, bytes)):
        raise ValueError("candidates must be a list of objects")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    if repeat_id is not None:
        annotation = session.open_repeat(
            image_path, repeat_id, width, height
        )
    else:
        annotation = session.open_image(image_path, width, height)

    seen: set[str] = set()
    normalized: list[dict] = []
    for index, candidate in enumerate(candidates):
        if not isinstance(candidate, dict):
            raise ValueError(f"candidate {index} must be an object")
        vertebra = str(candidate.get("vertebra", ""))
        if vertebra not in VERTEBRAE:
            raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
        if vertebra in seen:
            raise ValueError(f"duplicate candidate for vertebra {vertebra}")
        seen.add(vertebra)
        normalized.append(candidate)
    _raise_on_conflicts(annotation, list(seen), overwrite_confirmed)
    # Resolve and validate every candidate before any write happens.
    resolved_candidates: list[tuple[str, Template, dict]] = []
    for index, candidate in enumerate(normalized):
        vertebra = str(candidate["vertebra"])
        template = _pick_template(
            session,
            vertebra,
            candidate.get("template_version"),
            candidate.get("template_source"),
        )
        resolved = _resolve_candidate(
            candidate, template, context=f"candidate {index} ({vertebra})"
        )
        resolved_candidates.append((vertebra, template, resolved))
    gray = load_gray(image_path)

    prepared: list[tuple[str, Measurement, dict]] = []
    for index, (vertebra, template, resolved) in enumerate(resolved_candidates):
        measurement = _draft_measurement(
            session,
            vertebra,
            resolved["cx"],
            resolved["cy"],
            resolved["lam"],
            resolved["phi_deg"],
            sign=resolved["sign"],
            template_version=resolved["template_version"],
            template_source=resolved["template_source"],
            source=str(source),
            gray=gray,
            context=f"candidate {index} ({vertebra})",
            template=template,
        )
        prepared.append((vertebra, measurement, resolved))

    snapshot = annotation.to_dict()
    try:
        for vertebra, measurement, _resolved in prepared:
            annotation.missing.pop(vertebra, None)
            annotation.vertebrae[vertebra] = measurement
        session.save_frame()
    except OSError:
        session.frame = FrameAnnotation.from_dict(snapshot)
        raise
    status = frame_status(session.frame)
    results = []
    for vertebra, measurement, resolved in prepared:
        row = _draft_result(root, entry, image_path, vertebra, measurement, status)
        row.update(
            {
                "bbox": resolved["bbox"],
                "endplate_angle_deg": resolved["endplate_angle_deg"],
                "input_mode": resolved["input_mode"],
                "lam_clamped": bool(resolved["lam_clamped"]),
            }
        )
        results.append(row)
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "repeat": repeat_id,
        "saved": len(results),
        "frame_status": status,
        "results": results,
    }


_MISSING_REASONS = {
    "out_of_view",
    "occluded",
    "blurred",
    "endplate_not_visible",
    "template_fail",
    "other",
}


def mark_missing(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    reason: str = "occluded",
    note: str = "",
    *,
    overwrite_confirmed: bool = False,
    source: str = "llm",
    data_root: str | None = None,
    repeat: str | None = None,
) -> dict:
    """Mark a vertebra as missing/not visible on this frame (draft unless confirmed)."""
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    if reason not in _MISSING_REASONS:
        raise ValueError(
            f"unknown reason: {reason}; available: {sorted(_MISSING_REASONS)}"
        )
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    if repeat_id is not None:
        annotation = session.open_repeat(
            image_path, repeat_id, width, height
        )
    else:
        annotation = session.open_image(image_path, width, height)
    _raise_on_conflicts(annotation, [vertebra], overwrite_confirmed)
    record = MissingRecord(
        vertebra=vertebra,
        reason=reason,
        position="missing",
        direction="missing",
        note=str(note),
        review_state="draft",
        source=str(source),
    )
    session.mark_missing(record)
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "repeat": repeat_id,
        "vertebra": vertebra,
        "reason": reason,
        "note": str(note),
        "review_state": record.review_state,
        "source": record.source,
        "frame_status": frame_status(annotation),
    }
