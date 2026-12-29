"""Template, landmark, grid and candidate-sweep rendering operations."""
from __future__ import annotations

import tempfile
from pathlib import Path
from typing import Sequence

import numpy as np
from PIL import Image

from . import geometry
from .imaging import (
    OverlayShape,
    render_annotation_png,
    render_contact_sheet,
    render_grid_png,
    render_template_png,
)
from .models import Template, VERTEBRAE
from .session import Session
from .mcp_candidates import _finite_number, adjust_candidate, _resolve_candidate
from .mcp_data import (
    _norm_source,
    _pick_template,
    _resolve_frame,
    _resolve_series,
    _resolve_temporal_window,
    _template_details,
    _template_matches_source,
    resolve_subject,
)

def render_template_atlas(
    subject: str,
    *,
    template_version: int | None = None,
    template_source: str | None = None,
    max_size: int = 1100,
    grid: bool = False,
    denoise: bool = True,
    output_path: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Render all selected templates on their source image (or a preview contact sheet).

    Useful for visual models to learn the expected vertebral-body shapes,
    relative angles/sizes and level order. Only templates are shown; frame
    annotations are never read, so this is safe in blind mode.
    """
    root = resolve_subject(subject, data_root)
    session = Session(root)
    selected: list[tuple[str, Template]] = []
    skipped: list[str] = []
    for level in VERTEBRAE:
        variants = session.template_variants_for(level)
        active = session.template(level)
        if not variants:
            if active is not None:
                variants = [active]
            else:
                skipped.append(level)
                continue
        matches = list(variants)
        if template_version is not None:
            matches = [v for v in matches if v.version == int(template_version)]
        if template_source:
            key = _norm_source(template_source)
            exact = [v for v in matches if _norm_source(v.source_image) == key]
            matches = exact or [v for v in matches if _template_matches_source(v, key)]
        if not matches:
            skipped.append(level)
            continue
        if template_version is None and not template_source and active is not None:
            chosen = next(
                (
                    v
                    for v in matches
                    if v.source_image == active.source_image and v.version == active.version
                ),
                matches[0],
            )
        else:
            chosen = matches[0]
        selected.append((level, chosen))
    if not selected:
        raise ValueError("no templates available for atlas")
    template_meta = [
        {"vertebra": level, **_template_details(root, tpl, active=False)}
        for level, tpl in selected
    ]
    sources = {tpl.source_image for _, tpl in selected}
    if len(sources) == 1:
        source_rel = next(iter(sources))
        source_path = root / source_rel
        if source_path.exists():
            overlays = []
            all_pts = []
            palette = ["#f87171", "#fb923c", "#facc15", "#4ade80", "#22d3ee", "#a78bfa"]
            for index, (level, tpl) in enumerate(selected):
                contour = tpl.contour_array()
                all_pts.append(contour)
                overlays.append(
                    OverlayShape(
                        label=level,
                        contour=contour,
                        centroid=(float(tpl.centroid[0]), float(tpl.centroid[1])),
                        angle_deg=float(tpl.endplate.angle_deg),
                        sign=int(tpl.endplate.sign),
                        color=palette[index % len(palette)],
                        detail=f"v{tpl.version} angle={tpl.endplate.angle_deg:+.1f}",
                        width=2.2,
                    )
                )
            pts = np.vstack(all_pts)
            low = pts.min(axis=0)
            high = pts.max(axis=0)
            pad = 0.08 * max(float(high[0] - low[0]), float(high[1] - low[1]))
            crop = [
                max(0.0, float(low[0]) - pad),
                max(0.0, float(low[1]) - pad),
                float(high[0]) + pad,
                float(high[1]) + pad,
            ]
            meta = render_annotation_png(
                source_path,
                overlays,
                grid=grid,
                crop_bbox=crop,
                max_size=max_size,
                denoise=denoise,
                output_path=output_path,
                title=f"template atlas: {len(selected)} templates on {Path(source_rel).name}",
                notes=[
                    "ANTERIOR (vertebral bodies) on left; POSTERIOR elements/foramina on right (default orientation)",
                    "START AT S1/SACRUM at the bottom and count UP: L5, L4, L3, L2, L1. T12 above L1 (often with ribs) is NOT L1.",
                    "Use this atlas for shape/angle/level order reference only; do not copy coordinates/lam to other frames",
                ],
            )
            meta.update(
                {
                    "subject": root.name,
                    "mode": "source_image_overlay",
                    "source_image": source_rel,
                    "templates": template_meta,
                    "skipped": skipped,
                    "template_coordinate_frame": "source_image",
                }
            )
            return meta
    cards = []
    temp_outputs = []
    for index, (level, tpl) in enumerate(selected):
        temp_path = (
            Path(output_path).parent / f".atlas_{index}.png"
            if output_path
            else None
        )
        preview = render_template_png(
            tpl.contour_array(),
            tpl.centroid_array(),
            tpl.endplate.angle_deg,
            tpl.endplate.sign,
            label=level,
            detail=(
                f"v{tpl.version} {Path(tpl.source_image).name} "
                f"area={tpl.area_px2:.0f} angle={tpl.endplate.angle_deg:+.1f}"
            ),
            output_path=temp_path,
        )
        temp_outputs.append(Path(preview["path"]))
        cards.append((preview["path"], f"{level} v{tpl.version} {Path(tpl.source_image).name}"))
    sheet = render_contact_sheet(
        cards,
        columns=3,
        tile_size=340,
        max_size=max_size,
        output_path=output_path,
        title="template atlas preview sheet",
    )
    for path in temp_outputs:
        try:
            path.unlink()
        except OSError:
            pass
    sheet.update(
        {
            "subject": root.name,
            "mode": "contact_sheet",
            "templates": template_meta,
            "skipped": skipped,
            "template_coordinate_frame": "source_image",
        }
    )
    return sheet


def render_landmarks(
    subject: str,
    series: str,
    frame: str,
    landmarks: Sequence[dict],
    *,
    bbox: Sequence[float] | None = None,
    zoom: float | None = None,
    grid: bool = True,
    grid_step: float | None = None,
    max_size: int = 1000,
    temporal_window: int | None = None,
    denoise: bool = True,
    output_path: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Render the frame with labeled point markers (e.g. S1, L5..L1 centers).

    Useful before placing templates to verify vertebral level count/order and
    avoid off-by-one errors.  Blind-safe: only the given points are drawn; no
    existing annotations are read.
    """
    if not landmarks:
        raise ValueError("landmarks must not be empty")
    clean = []
    for index, item in enumerate(landmarks):
        if not isinstance(item, dict):
            raise ValueError(f"landmark {index} must be an object {{label,x,y}}")
        for key in ("x", "y"):
            if key not in item:
                raise ValueError(f"landmark {index} missing field {key!r}")
        clean.append(
            {
                "label": str(item.get("label", f"P{index + 1}")),
                "x": _finite_number(item["x"], f"landmark[{index}].x"),
                "y": _finite_number(item["y"], f"landmark[{index}].y"),
            }
        )
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    temporal = _resolve_temporal_window(entry, temporal_window)
    image_index = entry.images.index(image_path)
    meta = render_annotation_png(
        image_path,
        [],
        grid=grid,
        grid_step=grid_step,
        crop_bbox=bbox,
        zoom=zoom,
        max_size=max_size,
        denoise=denoise,
        output_path=output_path,
        title="landmark check",
        markers=clean,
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
            "temporal_window": temporal,
        }
    )
    return meta


def render_grid(
    subject: str,
    series: str,
    frame: str,
    *,
    bbox: Sequence[float] | None = None,
    rows: int = 4,
    cols: int = 4,
    max_size: int = 900,
    enhance: bool = True,
    denoise: bool = True,
    temporal_window: int | None = None,
    invert: bool | None = None,
    output_path: str | None = None,
    title: str = "",
    data_root: str | None = None,
) -> dict:
    """Render a coarse-to-fine labeled grid over the whole frame or a sub-region.

    Use the returned ``cells`` list (id -> original-image bbox) to pick a cell
    and call render_grid again with ``bbox=cell['bbox']`` to zoom in.  Repeat
    until the target landmark/vertebra fits one or a few cells, then use the
    cell coordinate labels to propose bbox/quad/transform candidates.
    """
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    temporal = _resolve_temporal_window(entry, temporal_window)
    index = entry.images.index(image_path)
    meta = render_grid_png(
        image_path,
        bbox=bbox,
        rows=rows,
        cols=cols,
        max_size=max_size,
        enhance=enhance,
        denoise=denoise,
        invert=invert,
        output_path=output_path,
        title=title,
        temporal_paths=entry.images,
        temporal_index=index,
        temporal_window=temporal,
    )
    meta.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "temporal_window": temporal,
        }
    )
    return meta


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
    active_template = session.template(vertebra)
    active = bool(
        active_template is not None
        and active_template.source_image == template.source_image
        and active_template.version == template.version
    )
    template_meta = _template_details(root, template, active=active)
    meta.update(
        {
            "subject": root.name,
            "vertebra": vertebra,
            "version": int(template.version),
            "source_image": template.source_image,
            "template_coordinate_frame": "source_image",
            "template_centroid_in_source_image": [
                float(template.centroid[0]),
                float(template.centroid[1]),
            ],
            "template": template_meta,
            "note": (
                "centroid/bbox/angle are in the template source-image frame, "
                "not the target-frame coordinate system"
            ),
        }
    )
    return meta


def render_candidate_sweep(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    *,
    candidate: dict,
    angle_offsets: Sequence[float] = (-25.0, 0.0, 25.0),
    scale_factors: Sequence[float] = (0.92, 1.0, 1.08),
    temporal_window: int | None = None,
    denoise: bool = True,
    grid: bool = False,
    grid_step: float | None = 25.0,
    tile_size: int = 300,
    max_size: int = 1100,
    output_path: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Render a contact sheet of angle/scale variants of a candidate for visual selection.

    Each tile uses the same crop/scale and shows one variant with its global
    endplate angle and lam; choose the best tile id and use its candidate.
    """
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    if not isinstance(candidate, dict):
        raise ValueError("candidate must be an object")
    if not angle_offsets or len(angle_offsets) * len(scale_factors) > 16:
        raise ValueError("too many sweep variants (max 16)")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    cand = dict(candidate)
    cand["vertebra"] = vertebra
    template = _pick_template(
        session,
        vertebra,
        cand.get("template_version"),
        cand.get("template_source"),
    )
    base_resolved = _resolve_candidate(cand, template, context=f"candidate ({vertebra})")
    base = {
        "vertebra": vertebra,
        "cx": base_resolved["cx"],
        "cy": base_resolved["cy"],
        "lam": base_resolved["lam"],
        "phi_deg": base_resolved["phi_deg"],
        "sign": base_resolved["sign"],
        "template_version": int(template.version),
        "template_source": template.source_image,
    }
    temporal = _resolve_temporal_window(entry, temporal_window)
    image_index = entry.images.index(image_path)
    variants = []
    for angle_offset in angle_offsets:
        for scale_factor in scale_factors:
            adjusted = adjust_candidate(
                base,
                scale_factor=float(scale_factor),
                rotate_deg=float(angle_offset),
            )
            variants.append((float(angle_offset), float(scale_factor), adjusted))
    # Union bbox of all variants, same crop for every tile
    contours = []
    for _, _, variant in variants:
        contours.append(
            geometry.similarity_apply(
                template.contour_array(),
                template.centroid_array(),
                (variant["cx"], variant["cy"]),
                variant["lam"],
                variant["phi_deg"],
            )
        )
    all_pts = np.vstack(contours)
    low = all_pts.min(axis=0)
    high = all_pts.max(axis=0)
    pad = max(8.0, 0.28 * max(float(high[0] - low[0]), float(high[1] - low[1])))
    crop_bbox = [
        max(0.0, float(low[0]) - pad),
        max(0.0, float(low[1]) - pad),
        min(float(width), float(high[0]) + pad),
        min(float(height), float(high[1]) + pad),
    ]
    tiles_meta = []
    import tempfile

    with tempfile.TemporaryDirectory(prefix="lumbarlabel_sweep_") as temp_dir:
        temp = Path(temp_dir)
        cards = []
        for index, (angle_offset, scale_factor, variant) in enumerate(variants):
            contour_pts = geometry.similarity_apply(
                template.contour_array(),
                template.centroid_array(),
                (variant["cx"], variant["cy"]),
                variant["lam"],
                variant["phi_deg"],
            )
            angle = geometry.wrap_deg(
                float(template.endplate.angle_deg) + float(variant["phi_deg"])
            )
            overlay = OverlayShape(
                label="",
                contour=contour_pts,
                centroid=(variant["cx"], variant["cy"]),
                angle_deg=float(angle),
                sign=int(variant["sign"]),
                color="#f43f5e",
                detail="",
                width=2.6,
            )
            tile_path = temp / f"tile_{index}.png"
            render_annotation_png(
                image_path,
                [overlay],
                grid=grid,
                grid_step=grid_step,
                crop_bbox=crop_bbox,
                max_size=tile_size,
                enhance=True,
                denoise=denoise,
                output_path=tile_path,
                temporal_paths=entry.images,
                temporal_index=image_index,
                temporal_window=temporal,
            )
            tile_id = f"T{index + 1}"
            label = (
                f"{tile_id} angle={angle:+.1f} lam={variant['lam']:.3f} "
                f"dphi={angle_offset:+.1f} x{scale_factor:.2f}"
            )
            cards.append((str(tile_path), label))
            tiles_meta.append(
                {
                    "tile_id": tile_id,
                    "angle_deg": round(float(angle), 4),
                    "angle_offset_deg": float(angle_offset),
                    "scale_factor": float(scale_factor),
                    "candidate": {
                        "vertebra": vertebra,
                        **variant,
                    },
                }
            )
        sheet = render_contact_sheet(
            cards,
            columns=min(len(scale_factors), len(variants)),
            tile_size=tile_size,
            max_size=max_size,
            output_path=output_path,
            title=f"{vertebra} candidate sweep (same crop)",
        )
    sheet.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "tiles": tiles_meta,
            "candidate": base,
            "template": _template_details(
                root, template, active=False
            ),
            "temporal_window": temporal,
            "note": "choose the best-fitting tile_id, then feed its candidate back to render_vertebra/adjust_candidate",
        }
    )
    return sheet
