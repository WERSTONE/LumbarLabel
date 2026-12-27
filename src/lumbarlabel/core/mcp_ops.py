"""Headless operations exposed through MCP for LLM-assisted annotation.

All state-changing functions go through :class:`Session` so they share the
desktop app's persistence, backup, and rollback behaviour.  LLM writes are
always draft (``review_state="draft"``) and never auto-confirm.
"""
from __future__ import annotations

import os
from pathlib import Path
from typing import Any, Iterable, Sequence

import numpy as np
from PIL import Image

from . import geometry
from .guidance import edge_score
from .imaging import (
    OVERLAY_CANDIDATE_COLORS,
    OVERLAY_EXISTING_COLOR,
    OverlayShape,
    load_gray,
    load_tracking_image,
    render_annotation_png,
    render_template_png,
)
from .models import (
    FrameAnnotation,
    Measurement,
    MissingRecord,
    Template,
    Transform,
    VERTEBRAE,
    frame_status,
)
from .qc import scan_subject_qc
from .session import Session
from .store import SubjectStore, scan_subject
from .tracking import track_similarity


def default_data_root() -> Path:
    raw = os.environ.get("LUMBARLABEL_DATA_ROOT")
    if raw:
        return Path(raw).expanduser()
    fallback = Path(r"D:\lumber\data\raw")
    if fallback.is_dir():
        return fallback
    return Path.cwd()


def resolve_subject(subject: str | Path, data_root: str | Path | None = None) -> Path:
    candidate = Path(subject).expanduser()
    if candidate.is_dir():
        return candidate.resolve()
    root = Path(data_root).expanduser() if data_root else default_data_root()
    candidate = root / str(subject)
    if candidate.is_dir():
        return candidate.resolve()
    raise FileNotFoundError(f"subject not found: {subject} (data_root={root})")


def _resolve_series(root: Path, series: str):
    entries = scan_subject(root)
    for entry in entries:
        if entry.name == series:
            return entry
    matches = [entry for entry in entries if entry.kind == series]
    if len(matches) == 1:
        return matches[0]
    if not entries:
        raise FileNotFoundError(f"no image series found in {root}")
    names = ", ".join(f"{e.name}({e.kind})" for e in entries)
    raise ValueError(f"series not found: {series}; available: {names}")


def _resolve_frame(series, frame: str) -> Path:
    raw = str(frame)
    candidates = {raw, Path(raw).name, Path(raw).stem}
    for image in series.images:
        if image.name in candidates or image.stem in candidates:
            return image
    raise FileNotFoundError(f"frame not found in {series.name}: {frame}")


def list_subjects(data_root: str | Path | None = None) -> list[dict]:
    root = Path(data_root).expanduser() if data_root else default_data_root()
    if not root.is_dir():
        raise FileNotFoundError(f"data root not found: {root}")
    results = []
    for child in sorted(root.iterdir()):
        if not child.is_dir() or child.name.startswith("."):
            continue
        series = scan_subject(child)
        if not series:
            continue
        results.append(
            {
                "name": child.name,
                "path": str(child.resolve()),
                "series": [
                    {"name": s.name, "kind": s.kind, "count": s.count} for s in series
                ],
                "total_images": sum(s.count for s in series),
            }
        )
    return results


def list_series(subject: str, data_root: str | None = None) -> list[dict]:
    root = resolve_subject(subject, data_root)
    return [
        {
            "name": entry.name,
            "kind": entry.kind,
            "count": entry.count,
            "path": str(entry.path),
            "first": entry.images[0].name,
            "last": entry.images[-1].name,
        }
        for entry in scan_subject(root)
    ]


def list_frames(
    subject: str,
    series: str,
    *,
    data_root: str | None = None,
    status: str | None = None,
    limit: int = 40,
    offset: int = 0,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    store = SubjectStore(root)
    rows = []
    for image in entry.images[offset:]:
        state = store.frame_status(image)
        if status and state != status:
            continue
        rows.append({"name": image.name, "stem": image.stem, "status": state})
        if len(rows) >= max(1, int(limit)):
            break
    return {
        "subject": root.name,
        "series": entry.name,
        "kind": entry.kind,
        "count": entry.count,
        "offset": int(offset),
        "frames": rows,
    }


def _summary_template(template: Template, *, active: bool) -> dict:
    contour = template.contour_array()
    return {
        "version": int(template.version),
        "source_image": template.source_image,
        "active": bool(active),
        "angle_deg": round(float(template.endplate.angle_deg), 4),
        "sign": int(template.endplate.sign),
        "area_px2": round(float(template.area_px2), 3),
        "linear_size_px": round(float(template.linear_size_px), 3),
        "centroid": [round(float(v), 3) for v in template.centroid],
        "bbox": [
            round(float(contour[:, 0].min()), 3),
            round(float(contour[:, 1].min()), 3),
            round(float(contour[:, 0].max()), 3),
            round(float(contour[:, 1].max()), 3),
        ],
        "endplate_rms_px": round(float(template.endplate.rms_px), 3),
        "endplate_span_px": round(float(template.endplate.span_px), 3),
    }


def list_templates(
    subject: str,
    vertebra: str | None = None,
    *,
    data_root: str | None = None,
) -> dict:
    root = resolve_subject(subject, data_root)
    session = Session(root)
    wanted = [vertebra] if vertebra else VERTEBRAE
    result: dict[str, list[dict]] = {}
    for level in wanted:
        if level not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {level}")
        active = session.template(level)
        variants = session.template_variants_for(level)
        if not variants and active is not None:
            variants = [active]
        result[level] = [
            _summary_template(
                item,
                active=active is not None and item.source_image == active.source_image
                and item.version == active.version,
            )
            for item in variants
        ]
    return {"subject": root.name, "templates": result}


def _pick_template(
    session: Session,
    vertebra: str,
    template_version: int | None = None,
    template_source: str | None = None,
) -> Template:
    variants = session.template_variants_for(vertebra)
    active = session.template(vertebra)
    if not variants and active is not None:
        variants = [active]
    if template_version is not None:
        for item in variants:
            if item.version == int(template_version):
                return item
        raise ValueError(
            f"{vertebra} template version {template_version} not found; "
            f"available: {[v.version for v in variants]}"
        )
    if template_source:
        source_key = str(template_source).replace("\\", "/")
        for item in variants:
            item_source = item.source_image.replace("\\", "/")
            if item_source == source_key or item_source.endswith("/" + source_key) or Path(item_source).name == Path(source_key).name:
                return item
        raise ValueError(f"template source not found for {vertebra}: {template_source}")
    if active is None:
        raise ValueError(f"{vertebra} has no template")
    return active


def _measurement_summary(measurement: Measurement) -> dict:
    return {
        "centroid": [round(float(v), 3) for v in measurement.centroid],
        "angle_deg": round(float(measurement.angle_deg), 4),
        "sign": int(measurement.sign),
        "area_px2": round(float(measurement.area_px2), 3),
        "linear_size_px": round(float(measurement.linear_size_px), 3),
        "transform": (
            measurement.transform.to_dict() if measurement.transform is not None else None
        ),
        "template_version": int(measurement.template_version),
        "position_status": measurement.position_status,
        "direction_status": measurement.direction_status,
        "review_state": measurement.review_state,
        "source": measurement.source,
        "edge_score": (
            round(float(measurement.edge_score), 5)
            if measurement.edge_score is not None
            else None
        ),
    }


def get_frame_context(
    subject: str,
    series: str,
    frame: str,
    *,
    data_root: str | None = None,
    previous_lookback: int = 20,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)
    store = session.store
    index = entry.images.index(image_path)

    previous: list[dict] = []
    for prev_index in range(index - 1, max(-1, index - 1 - int(previous_lookback)), -1):
        prev_image = entry.images[prev_index]
        prev_frame = store.load_frame(prev_image, width, height)
        if prev_frame.vertebrae or prev_frame.missing:
            previous.append(
                {
                    "frame": prev_image.name,
                    "stem": prev_image.stem,
                    "annotations": {
                        level: _measurement_summary(m)
                        for level, m in prev_frame.vertebrae.items()
                    },
                    "missing": {
                        level: record.to_dict()
                        for level, record in prev_frame.missing.items()
                    },
                }
            )
            if all(level in prev_frame.vertebrae or level in prev_frame.missing for level in VERTEBRAE):
                break
    return {
        "subject": root.name,
        "subject_path": str(root),
        "series": entry.name,
        "kind": entry.kind,
        "frame": image_path.name,
        "frame_stem": image_path.stem,
        "frame_index": index + 1,
        "frame_count": entry.count,
        "image_size": [int(width), int(height)],
        "frame_status": frame_status(annotation),
        "annotations": {
            level: _measurement_summary(m)
            for level, m in annotation.vertebrae.items()
        },
        "missing": {
            level: record.to_dict() for level, record in annotation.missing.items()
        },
        "previous_annotated_frames": previous,
        "templates": list_templates(str(root))["templates"],
    }


def render_template(
    subject: str,
    vertebra: str,
    *,
    version: int | None = None,
    source: str | None = None,
    data_root: str | None = None,
    output_path: str | None = None,
) -> dict:
    root = resolve_subject(subject, data_root)
    session = Session(root)
    template = _pick_template(session, vertebra, version, source)
    contour = template.contour_array()
    detail = f"v{template.version} area={template.area_px2:.0f} angle={template.endplate.angle_deg:+.1f}"
    meta = render_template_png(
        contour,
        template.centroid_array(),
        template.endplate.angle_deg,
        template.endplate.sign,
        label=vertebra,
        detail=detail,
        output_path=output_path,
    )
    meta.update(
        {
            "subject": root.name,
            "vertebra": vertebra,
            "version": int(template.version),
            "source_image": template.source_image,
        }
    )
    return meta


def render_frame(
    subject: str,
    series: str,
    frame: str,
    *,
    candidates: Sequence[dict] | dict | None = None,
    data_root: str | None = None,
    show_existing: bool = True,
    grid: bool = True,
    enhance: bool = True,
    invert: bool | None = None,
    crop_bbox: Sequence[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    grid_step: float | None = None,
    output_path: str | None = None,
    title: str = "",
    auto_crop: bool = False,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)

    overlays: list[OverlayShape] = []
    if show_existing:
        for level, measurement in annotation.vertebrae.items():
            detail = f"lam={measurement.transform.lam:.3f}" if measurement.transform else ""
            direction_missing = measurement.direction_status != "measured"
            if direction_missing:
                detail = (detail + " dir-missing").strip()
            overlays.append(
                OverlayShape(
                    label=level,
                    contour=np.asarray(measurement.contour, dtype=float),
                    centroid=(float(measurement.centroid[0]), float(measurement.centroid[1])),
                    angle_deg=float(measurement.angle_deg),
                    sign=int(measurement.sign),
                    color=OVERLAY_EXISTING_COLOR,
                    detail=detail,
                    width=2.0,
                    draw_arrow=not direction_missing,
                )
            )

    if candidates is not None:
        if isinstance(candidates, dict):
            candidates = [candidates]
        for index, candidate in enumerate(candidates):
            vertebra = str(candidate.get("vertebra", ""))
            if vertebra not in VERTEBRAE:
                raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
            for key in ("cx", "cy", "lam", "phi_deg"):
                if key not in candidate:
                    raise ValueError(f"candidate {index} missing field {key!r}")
            template = _pick_template(
                session,
                vertebra,
                candidate.get("template_version"),
                candidate.get("template_source"),
            )
            cx = float(candidate["cx"])
            cy = float(candidate["cy"])
            lam = float(candidate["lam"])
            phi = float(candidate["phi_deg"])
            sign = int(candidate.get("sign", template.endplate.sign))
            contour = geometry.similarity_apply(
                template.contour_array(),
                template.centroid_array(),
                (cx, cy),
                lam,
                phi,
            )
            angle = geometry.wrap_deg(float(template.endplate.angle_deg) + phi)
            color = str(
                candidate.get(
                    "color",
                    OVERLAY_CANDIDATE_COLORS[index % len(OVERLAY_CANDIDATE_COLORS)],
                )
            )
            detail = candidate.get("detail")
            if detail is None:
                detail = f"lam={lam:.3f} phi={phi:+.1f}"
            overlays.append(
                OverlayShape(
                    label=str(candidate.get("label", vertebra)),
                    contour=contour,
                    centroid=(cx, cy),
                    angle_deg=float(angle),
                    sign=sign,
                    color=color,
                    detail=str(detail),
                    width=float(candidate.get("width", 2.6)),
                )
            )

    if crop_bbox is None and auto_crop and overlays:
        all_pts = np.vstack([np.asarray(item.contour, dtype=float) for item in overlays])
        low = all_pts.min(axis=0)
        high = all_pts.max(axis=0)
        pad = max(8.0, 0.22 * max(float(high[0] - low[0]), float(high[1] - low[1])))
        crop_bbox = [
            max(0.0, float(low[0]) - pad),
            max(0.0, float(low[1]) - pad),
            min(float(width), float(high[0]) + pad),
            min(float(height), float(high[1]) + pad),
        ]

    meta = render_annotation_png(
        image_path,
        overlays,
        grid=grid,
        grid_step=grid_step,
        crop_bbox=crop_bbox,
        zoom=zoom,
        max_size=max_size,
        enhance=enhance,
        invert=invert,
        output_path=output_path,
        title=title,
    )
    meta.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "frame_status": frame_status(annotation),
        }
    )
    return meta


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
) -> Measurement:
    template = _pick_template(session, vertebra, template_version, template_source)
    transform = Transform(
        cx=float(cx),
        cy=float(cy),
        lam=max(0.15, min(8.0, float(lam))),
        phi_deg=float(phi_deg),
    )
    measurement = Measurement.from_template(template, transform)
    if sign is not None:
        measurement.sign = int(sign)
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
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "vertebra": vertebra,
        "review_state": measurement.review_state,
        "source": measurement.source,
        "template_version": int(measurement.template_version),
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
    cx: float,
    cy: float,
    lam: float,
    phi_deg: float,
    *,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    source: str = "llm",
    data_root: str | None = None,
) -> dict:
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)
    measurement = _draft_measurement(
        session,
        vertebra,
        cx,
        cy,
        lam,
        phi_deg,
        sign=sign,
        template_version=template_version,
        template_source=template_source,
        source=source,
        gray=load_gray(image_path),
    )
    session.add_measurement(measurement)
    return _draft_result(
        root,
        entry,
        image_path,
        vertebra,
        session.measurement(vertebra) or measurement,
        frame_status(annotation),
    )


def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: Sequence[dict],
    *,
    source: str = "llm",
    data_root: str | None = None,
) -> dict:
    """Save several draft measurements to one frame atomically (one JSON write)."""
    if not candidates:
        raise ValueError("candidates must not be empty")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)
    gray = load_gray(image_path)

    prepared: list[tuple[str, Measurement]] = []
    for index, candidate in enumerate(candidates):
        vertebra = str(candidate.get("vertebra", ""))
        if vertebra not in VERTEBRAE:
            raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
        for key in ("cx", "cy", "lam", "phi_deg"):
            if key not in candidate:
                raise ValueError(f"candidate {index} missing field {key!r}")
        measurement = _draft_measurement(
            session,
            vertebra,
            candidate["cx"],
            candidate["cy"],
            candidate["lam"],
            candidate["phi_deg"],
            sign=candidate.get("sign"),
            template_version=candidate.get("template_version"),
            template_source=candidate.get("template_source"),
            source=str(candidate.get("source", source)),
            gray=gray,
        )
        prepared.append((vertebra, measurement))

    snapshot = annotation.to_dict()
    try:
        for vertebra, measurement in prepared:
            annotation.missing.pop(vertebra, None)
            annotation.vertebrae[vertebra] = measurement
        session.save_frame()
    except OSError:
        session.frame = FrameAnnotation.from_dict(snapshot)
        raise
    status = frame_status(session.frame)
    results = [
        _draft_result(root, entry, image_path, vertebra, measurement, status)
        for vertebra, measurement in prepared
    ]
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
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
    data_root: str | None = None,
) -> dict:
    """Mark a vertebra as missing/not visible on this frame."""
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    if reason not in _MISSING_REASONS:
        raise ValueError(
            f"unknown reason: {reason}; available: {sorted(_MISSING_REASONS)}"
        )
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)
    record = MissingRecord(
        vertebra=vertebra,
        reason=reason,
        position="missing",
        direction="missing",
        note=str(note),
    )
    session.mark_missing(record)
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "vertebra": vertebra,
        "reason": reason,
        "note": str(note),
        "frame_status": frame_status(annotation),
    }


def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    *,
    vertebrae: Sequence[str] | None = None,
    data_root: str | None = None,
    max_lookback: int = 30,
) -> dict:
    """Track template placements from the nearest previous annotated frame.

    Returns candidate transforms (not written) with an NCC confidence value.
    The caller should inspect the rendered overlay and adjust before saving.
    """
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    index = entry.images.index(image_path)
    targets = list(vertebrae) if vertebrae else list(VERTEBRAE)
    for level in targets:
        if level not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {level}")
    session = Session(root)
    store = session.store

    anchor_index = None
    anchor_annotations = None
    # Prefer the nearest *previous* annotated frame; if none, allow the
    # nearest following annotated frame and track backwards.
    for j in range(index - 1, max(-1, index - 1 - int(max_lookback)), -1):
        frame_annotation = store.load_frame(entry.images[j], 0, 0)
        if any(
            level in frame_annotation.vertebrae
            and frame_annotation.vertebrae[level].transform is not None
            for level in targets
        ):
            anchor_index = j
            anchor_annotations = frame_annotation
            break
    if anchor_index is None:
        for j in range(index + 1, min(len(entry.images), index + 1 + int(max_lookback))):
            frame_annotation = store.load_frame(entry.images[j], 0, 0)
            if any(
                level in frame_annotation.vertebrae
                and frame_annotation.vertebrae[level].transform is not None
                for level in targets
            ):
                anchor_index = j
                anchor_annotations = frame_annotation
                break
    if anchor_index is None or anchor_annotations is None:
        return {
            "found": False,
            "candidates": [],
            "message": f"no annotated nearby frame within {max_lookback} frames",
        }
    prev_index = anchor_index
    prev_annotations = anchor_annotations

    states: dict[str, dict[str, Any]] = {}
    for level in targets:
        measurement = prev_annotations.vertebrae.get(level)
        if measurement is None or measurement.transform is None:
            continue
        try:
            template = _pick_template(
                session, level, template_version=measurement.template_version
            )
        except ValueError:
            continue
        states[level] = {
            "transform": Transform.from_dict(measurement.transform.to_dict()),
            "template": template,
            "sign": int(measurement.sign),
            "confidence": 1.0,
        }
    if not states:
        return {
            "found": False,
            "candidates": [],
            "message": "previous annotated frame has no trackable measurements",
        }

    image_cache: dict[Path, np.ndarray] = {}

    def tracking_image(path: Path) -> np.ndarray:
        if path not in image_cache:
            image_cache[path] = load_tracking_image(path)
        return image_cache[path]

    previous_path = entry.images[anchor_index]
    direction = 1 if anchor_index < index else -1
    current_image = tracking_image(previous_path)
    for current_index in range(anchor_index + direction, index + direction, direction):
        next_path = entry.images[current_index]
        next_image = tracking_image(next_path)
        for level, state in states.items():
            template = state["template"]
            result, confidence = track_similarity(
                current_image,
                next_image,
                template.contour_array(),
                template.centroid_array(),
                [
                    state["transform"].cx,
                    state["transform"].cy,
                    state["transform"].lam,
                    state["transform"].phi_deg,
                ],
            )
            state["transform"] = Transform(
                cx=result["cx"],
                cy=result["cy"],
                lam=result["lam"],
                phi_deg=result["phi_deg"],
            )
            state["confidence"] = confidence
        current_image = next_image

    candidates = []
    for level, state in states.items():
        transform = state["transform"]
        candidates.append(
            {
                "vertebra": level,
                "cx": round(float(transform.cx), 4),
                "cy": round(float(transform.cy), 4),
                "lam": round(float(transform.lam), 6),
                "phi_deg": round(float(transform.phi_deg), 4),
                "sign": int(state["sign"]),
                "template_version": int(state["template"].version),
                "template_source": state["template"].source_image,
                "confidence": round(float(state["confidence"]), 4),
                "low_confidence": bool(state["confidence"] < 0.30),
            }
        )
    return {
        "found": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "previous_frame": previous_path.name,
        "anchor_frame": previous_path.name,
        "frames_tracked": abs(index - anchor_index),
        "candidates": candidates,
        "message": "candidates are proposals only; render and review before save_drafts",
    }


def get_qc_issues(
    subject: str,
    *,
    data_root: str | None = None,
    limit: int = 100,
) -> dict:
    root = resolve_subject(subject, data_root)
    issues = scan_subject_qc(root)
    return {
        "subject": root.name,
        "count": len(issues),
        "issues": [issue.to_dict() for issue in issues[: max(1, int(limit))]],
    }
