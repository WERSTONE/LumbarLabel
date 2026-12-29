"""Whole-frame and single-vertebra overlay rendering operations."""
from __future__ import annotations

from typing import Sequence

import numpy as np
from PIL import Image

from . import geometry
from .imaging import (
    OVERLAY_CANDIDATE_COLORS,
    OVERLAY_EXISTING_COLOR,
    OverlayShape,
    render_annotation_png,
    render_vertebra_workspace,
)
from .models import (
    Template,
    VERTEBRAE,
    frame_status,
)
from .session import Session
from .store import normalize_repeat_id
from .mcp_candidates import (
    _finite_number,
    _resolve_candidate,
)
from .mcp_data import (
    _measurement_summary,
    _pick_template,
    _resolve_frame,
    _resolve_series,
    _resolve_temporal_window,
    _template_details,
    resolve_subject,
)

def _transformed_endplate_points(
    template: Template, cx: float, cy: float, lam: float, phi: float
) -> list[list[float]] | None:
    arc = np.asarray(template.endplate.arc_points, dtype=float)
    if arc.ndim != 2 or len(arc) < 2:
        return None
    pts = geometry.similarity_apply(
        arc, template.centroid_array(), (cx, cy), lam, phi
    )
    return [[float(p[0]), float(p[1])] for p in pts]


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
    denoise: bool = True,
    temporal_window: int | None = None,
    invert: bool | None = None,
    crop_bbox: Sequence[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    grid_step: float | None = None,
    output_path: str | None = None,
    title: str = "",
    auto_crop: bool = False,
    repeat: str | None = None,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = None
    if show_existing:
        if repeat_id is not None:
            annotation = session.open_repeat(
                image_path, repeat_id, width, height
            )
        else:
            annotation = session.open_image(image_path, width, height)

    overlays: list[OverlayShape] = []
    if show_existing and annotation is not None:
        for level, measurement in annotation.vertebrae.items():
            is_draft = measurement.review_state != "confirmed"
            is_ai = str(measurement.source).lower().startswith("llm")
            detail = (
                f"lam={measurement.transform.lam:.3f}"
                if measurement.transform is not None
                else ""
            )
            direction_missing = measurement.direction_status != "measured"
            if direction_missing:
                detail = (detail + " dir-missing").strip()
            if is_draft:
                detail = (detail + " draft").strip()
            if is_ai:
                detail = (detail + " ai").strip()
            overlays.append(
                OverlayShape(
                    label=level,
                    contour=np.asarray(measurement.contour, dtype=float),
                    centroid=(
                        float(measurement.centroid[0]),
                        float(measurement.centroid[1]),
                    ),
                    angle_deg=float(measurement.angle_deg),
                    sign=int(measurement.sign),
                    color="#eab308" if is_draft else OVERLAY_EXISTING_COLOR,
                    detail=detail,
                    width=2.0,
                    dashed=is_draft,
                    draw_arrow=not direction_missing,
                    review_state=measurement.review_state,
                    source=measurement.source,
                    template_version=int(measurement.template_version),
                )
            )

    candidate_overlays: list[OverlayShape] = []
    candidate_meta: list[dict] = []
    if candidates is not None:
        if isinstance(candidates, dict):
            candidates = [candidates]
        for index, candidate in enumerate(candidates):
            if not isinstance(candidate, dict):
                raise ValueError(f"candidate {index} must be an object")
            vertebra = str(candidate.get("vertebra", ""))
            if vertebra not in VERTEBRAE:
                raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
            template = _pick_template(
                session,
                vertebra,
                candidate.get("template_version"),
                candidate.get("template_source"),
            )
            ctx = f"candidate {index} ({vertebra})"
            resolved = _resolve_candidate(candidate, template, context=ctx)
            cx = resolved["cx"]
            cy = resolved["cy"]
            lam = resolved["lam"]
            phi = resolved["phi_deg"]
            sign = resolved["sign"]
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
            candidate_overlays.append(
                OverlayShape(
                    label=str(candidate.get("label", vertebra)),
                    contour=contour,
                    centroid=(cx, cy),
                    angle_deg=float(angle),
                    sign=sign,
                    color=color,
                    detail=str(detail),
                    width=float(candidate.get("width", 2.6)),
                    review_state="candidate",
                    source="",
                    template_version=int(template.version),
                    endplate_points=_transformed_endplate_points(
                        template, cx, cy, lam, phi
                    ),
                )
            )
            low = contour.min(axis=0)
            high = contour.max(axis=0)
            candidate_meta.append(
                {
                    "vertebra": vertebra,
                    "label": str(candidate.get("label", vertebra)),
                    "cx": round(float(cx), 4),
                    "cy": round(float(cy), 4),
                    "lam": round(float(lam), 6),
                    "phi_deg": round(float(phi), 4),
                    "angle_deg": round(float(angle), 4),
                    "sign": int(sign),
                    "bbox": resolved["bbox"],
                    "contour_bbox": [
                        round(float(low[0]), 3),
                        round(float(low[1]), 3),
                        round(float(high[0]), 3),
                        round(float(high[1]), 3),
                    ],
                    "input_mode": resolved["input_mode"],
                    "lam_clamped": bool(resolved["lam_clamped"]),
                    "template_version": int(template.version),
                    "template_source": template.source_image,
                    "endplate_angle_deg": round(float(angle), 4),
                    "endplate_points": _transformed_endplate_points(
                        template, cx, cy, lam, phi
                    ),
                    "color": color,
                    "resolution": {
                        "cx": round(float(cx), 4),
                        "cy": round(float(cy), 4),
                        "lam": round(float(lam), 6),
                        "phi_deg": round(float(phi), 4),
                        "sign": int(sign),
                    },
                    "template": _template_details(
                        root,
                        template,
                        active=(
                            session.template(vertebra) is not None
                            and session.template(vertebra).source_image
                            == template.source_image
                            and session.template(vertebra).version
                            == template.version
                        ),
                    ),
                    "warnings": (
                        [f"lam clamped to {resolved['lam']:.4f}"]
                        if resolved["lam_clamped"]
                        else []
                    ),
                }
            )
    overlays.extend(candidate_overlays)

    crop_source = None
    if crop_bbox is None and auto_crop:
        crop_overlays = candidate_overlays if candidate_overlays else overlays
        if crop_overlays:
            all_pts = np.vstack(
                [np.asarray(item.contour, dtype=float) for item in crop_overlays]
            )
            low = all_pts.min(axis=0)
            high = all_pts.max(axis=0)
            pad = max(
                8.0,
                0.22 * max(float(high[0] - low[0]), float(high[1] - low[1])),
            )
            crop_bbox = [
                max(0.0, float(low[0]) - pad),
                max(0.0, float(low[1]) - pad),
                min(float(width), float(high[0]) + pad),
                min(float(height), float(high[1]) + pad),
            ]
            crop_source = "candidates" if candidate_overlays else "existing"

    missing_notes = []
    if show_existing and annotation is not None:
        for level, record in annotation.missing.items():
            state = record.review_state
            if str(record.source).lower().startswith("llm"):
                state += " ai"
            missing_notes.append(f"missing {level}: {record.reason} [{state}]")

    temporal = _resolve_temporal_window(entry, temporal_window)
    image_index = entry.images.index(image_path)
    meta = render_annotation_png(
        image_path,
        overlays,
        grid=grid,
        grid_step=grid_step,
        crop_bbox=crop_bbox,
        zoom=zoom,
        max_size=max_size,
        enhance=enhance,
        denoise=denoise,
        invert=invert,
        output_path=output_path,
        title=title,
        notes=missing_notes,
        temporal_paths=entry.images,
        temporal_index=image_index,
        temporal_window=temporal,
    )
    meta.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "repeat": repeat_id,
            "frame_status": (
                frame_status(annotation)
                if show_existing and annotation is not None
                else "hidden"
            ),
            "crop_source": crop_source,
            "temporal_window": temporal,
            "candidates": candidate_meta,
            "missing": (
                {
                    level: record.to_dict()
                    for level, record in annotation.missing.items()
                }
                if show_existing and annotation is not None
                else {}
            ),
        }
    )
    return meta


def render_vertebra(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    *,
    candidate: dict | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    zoom: float = 3.0,
    grid_step: float = 25.0,
    show_existing: bool = True,
    focus_endplate: bool = False,
    max_size: int = 768,
    grid: bool = True,
    enhance: bool = True,
    denoise: bool = True,
    temporal_window: int | None = None,
    invert: bool | None = None,
    output_path: str | None = None,
    data_root: str | None = None,
    repeat: str | None = None,
) -> dict:
    """Render a single-vertebra visual workbench image for VLM refinement.

    The workspace combines a template contour preview on the left with a
    zoomed local crop of the target vertebra on the right.  The crop is the
    candidate contour bounding box padded by 25% of its width/height on each
    side (clamped to image bounds).  Overlays include the candidate contour,
    centroid, direction arrow, original-pixel grid and optional existing
    annotations; header text echoes the resolved parameters and existing
    annotation status.  ``candidate`` accepts either standard
    ``cx/cy/lam/phi_deg`` fields or ``bbox`` (+ optional
    ``endplate_angle_deg``).  When omitted, an existing annotation's
    transform is used as the starting candidate.
    """
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    zoom_f = _finite_number(zoom, "zoom")
    if zoom_f <= 0:
        raise ValueError("zoom must be > 0")
    step_f = _finite_number(grid_step, "grid_step")
    if step_f <= 0:
        raise ValueError("grid_step must be > 0")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = None
    if show_existing:
        if repeat_id is not None:
            annotation = session.open_repeat(
                image_path, repeat_id, width, height
            )
        else:
            annotation = session.open_image(image_path, width, height)

    existing_measurement = (
        annotation.vertebrae.get(vertebra)
        if show_existing and annotation is not None
        else None
    )
    existing_missing = (
        annotation.missing.get(vertebra)
        if show_existing and annotation is not None
        else None
    )
    if candidate is not None and not isinstance(candidate, dict):
        raise ValueError("candidate must be an object")

    cand = dict(candidate) if candidate is not None else None
    if cand is not None:
        cand_vertebra = str(cand.get("vertebra", vertebra))
        if cand_vertebra != vertebra:
            raise ValueError(
                f"candidate vertebra {cand_vertebra!r} does not match requested {vertebra!r}"
            )
        cand["vertebra"] = vertebra
        if template_version is None and cand.get("template_version") is not None:
            template_version = cand.get("template_version")
        if template_source is None and cand.get("template_source") is not None:
            template_source = cand.get("template_source")
    elif existing_measurement is not None:
        if existing_measurement.transform is None:
            raise ValueError(
                f"{vertebra}: existing annotation has no transform; provide a candidate"
            )
        if template_version is None:
            template_version = existing_measurement.template_version
        if template_source is None:
            template_source = existing_measurement.template_source or None
        transform = existing_measurement.transform
        cand = {
            "vertebra": vertebra,
            "cx": transform.cx,
            "cy": transform.cy,
            "lam": transform.lam,
            "phi_deg": transform.phi_deg,
            "sign": existing_measurement.sign,
        }
    else:
        raise ValueError(
            f"{vertebra}: no candidate provided and no existing annotation; "
            "pass candidate with bbox or cx/cy/lam/phi_deg"
        )

    template = _pick_template(
        session, vertebra, template_version, template_source
    )
    resolved = _resolve_candidate(
        cand, template, context=f"candidate ({vertebra})"
    )
    cx = resolved["cx"]
    cy = resolved["cy"]
    lam = resolved["lam"]
    phi = resolved["phi_deg"]
    sign = resolved["sign"]
    contour = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (cx, cy),
        lam,
        phi,
    )
    angle = geometry.wrap_deg(float(template.endplate.angle_deg) + phi)
    area = float(template.area_px2) * lam * lam

    overlays: list[OverlayShape] = []
    if show_existing and annotation is not None:
        for level, measurement in annotation.vertebrae.items():
            is_draft = measurement.review_state != "confirmed"
            is_ai = str(measurement.source).lower().startswith("llm")
            detail = (
                f"lam={measurement.transform.lam:.3f}"
                if measurement.transform is not None
                else ""
            )
            direction_missing = measurement.direction_status != "measured"
            if direction_missing:
                detail = (detail + " dir-missing").strip()
            if is_draft:
                detail = (detail + " draft").strip()
            if is_ai:
                detail = (detail + " ai").strip()
            overlays.append(
                OverlayShape(
                    label="",
                    contour=np.asarray(measurement.contour, dtype=float),
                    centroid=(
                        float(measurement.centroid[0]),
                        float(measurement.centroid[1]),
                    ),
                    angle_deg=float(measurement.angle_deg),
                    sign=int(measurement.sign),
                    color="#eab308" if is_draft else OVERLAY_EXISTING_COLOR,
                    detail="",
                    width=1.8,
                    dashed=is_draft,
                    draw_arrow=False if level != vertebra else not direction_missing,
                    review_state=measurement.review_state,
                    source=measurement.source,
                    template_version=int(measurement.template_version),
                )
            )

    candidate_detail = cand.get("detail")
    if candidate_detail is None:
        candidate_detail = ""
    endplate_pts = _transformed_endplate_points(template, cx, cy, lam, phi)
    overlays.append(
        OverlayShape(
            label="",
            contour=contour,
            centroid=(cx, cy),
            angle_deg=float(angle),
            sign=sign,
            color=str(cand.get("color", OVERLAY_CANDIDATE_COLORS[0])),
            detail=str(candidate_detail),
            width=float(cand.get("width", 2.8)),
            review_state="candidate",
            source="",
            template_version=int(template.version),
            endplate_points=endplate_pts,
        )
    )

    low = contour.min(axis=0)
    high = contour.max(axis=0)
    if focus_endplate and endplate_pts:
        ep = np.asarray(endplate_pts, dtype=float)
        # Include centroid and endplate endpoints; focus strip around the superior endplate
        union = np.vstack([ep, np.asarray([(cx, cy)], dtype=float)])
        low = union.min(axis=0)
        high = union.max(axis=0)
        pad_x = max(8.0, 0.35 * float(high[0] - low[0]))
        pad_y = max(8.0, 0.35 * float(high[1] - low[1]))
    else:
        pad_x = 0.25 * max(float(high[0] - low[0]), 8.0)
        pad_y = 0.25 * max(float(high[1] - low[1]), 8.0)
    view_bbox = [
        max(0.0, float(low[0]) - pad_x),
        max(0.0, float(low[1]) - pad_y),
        min(float(width), float(high[0]) + pad_x),
        min(float(height), float(high[1]) + pad_y),
    ]
    if view_bbox[2] - view_bbox[0] < 4.0 or view_bbox[3] - view_bbox[1] < 4.0:
        raise ValueError(
            f"{vertebra}: candidate contour lies outside image bounds; "
            "cannot build a local workspace view"
        )

    if not show_existing:
        existing_text = "existing=hidden"
    elif existing_measurement is not None:
        existing_text = (
            f"existing={existing_measurement.review_state} "
            f"source={existing_measurement.source} "
            f"area={existing_measurement.area_px2:.0f} "
            f"angle={existing_measurement.angle_deg:+.1f}deg"
        )
    elif existing_missing is not None:
        existing_text = (
            f"existing=missing({existing_missing.review_state}) "
            f"reason={existing_missing.reason}"
        )
    else:
        existing_text = "existing=none"

    header_lines = [
        f"{vertebra} workspace | frame {image_path.name} | {existing_text}",
        (
            f"candidate: cx={cx:.1f} cy={cy:.1f} lam={lam:.4f} "
            f"phi={phi:+.2f}deg sign={sign} | angle={angle:+.2f}deg "
            f"area={area:.0f}px2"
        ),
        (
            f"template: v{template.version} src={template.source_image} "
            f"angle={template.endplate.angle_deg:+.2f}deg "
            f"area={template.area_px2:.0f}px2 sign={template.endplate.sign}"
        ),
        "legend: red=candidate; green=confirmed; yellow dashed=draft; "
        "arrow=endplate direction; grid=original px",
    ]
    if resolved["bbox"] is not None:
        bbox_text = ",".join(f"{v:.1f}" for v in resolved["bbox"])
        header_lines.append(
            f"bbox=[{bbox_text}] endplate_angle_deg={resolved['endplate_angle_deg']}"
        )

    temporal = _resolve_temporal_window(entry, temporal_window)
    image_index = entry.images.index(image_path)
    workspace = render_vertebra_workspace(
        image_path,
        overlays,
        template_contour=template.contour_array(),
        template_centroid=template.centroid_array(),
        template_angle_deg=float(template.endplate.angle_deg),
        template_sign=int(template.endplate.sign),
        template_label=vertebra,
        template_detail=(
            f"v{template.version} area={template.area_px2:.0f} "
            f"angle={template.endplate.angle_deg:+.1f}"
        ),
        crop_bbox=view_bbox,
        zoom=zoom_f,
        grid=grid,
        grid_step=step_f,
        max_size=max_size,
        enhance=enhance,
        denoise=denoise,
        invert=invert,
        output_path=output_path,
        header_lines=header_lines,
        temporal_paths=entry.images,
        temporal_index=image_index,
        temporal_window=temporal,
    )
    workspace.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "repeat": repeat_id,
            "frame_status": frame_status(annotation) if show_existing else "hidden",
            "vertebra": vertebra,
            "zoom": zoom_f,
            "grid_step": step_f,
            "temporal_window": temporal,
            "candidate": {
                "vertebra": vertebra,
                "cx": round(float(cx), 4),
                "cy": round(float(cy), 4),
                "lam": round(float(lam), 6),
                "phi_deg": round(float(phi), 4),
                "angle_deg": round(float(angle), 4),
                "sign": int(sign),
                "area_px2": round(float(area), 3),
                "bbox": resolved["bbox"],
                "endplate_angle_deg": round(float(angle), 4),
                "endplate_points": endplate_pts,
                "contour_bbox": [
                    round(float(low[0]), 3),
                    round(float(low[1]), 3),
                    round(float(high[0]), 3),
                    round(float(high[1]), 3),
                ],
                "input_mode": resolved["input_mode"],
                "lam_clamped": bool(resolved["lam_clamped"]),
                "template_version": int(template.version),
                "template_source": template.source_image,
            },
            "template": _template_details(
                root,
                template,
                active=(
                    session.template(vertebra) is not None
                    and session.template(vertebra).source_image
                    == template.source_image
                    and session.template(vertebra).version == template.version
                ),
            ),
            "existing": (
                _measurement_summary(existing_measurement)
                if existing_measurement is not None
                else (
                    {"missing": existing_missing.to_dict()}
                    if existing_missing is not None
                    else None
                )
            ),
            "missing": (
                {
                    level: record.to_dict()
                    for level, record in annotation.missing.items()
                }
                if show_existing
                else {}
            ),
            "existing_hidden": not show_existing,
        }
    )
    return workspace
