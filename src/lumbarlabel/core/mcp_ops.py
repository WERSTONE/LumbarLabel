"""Headless operations exposed through MCP for LLM-assisted annotation.

All state-changing functions go through :class:`Session` so they share the
desktop app's persistence, backup, and rollback behaviour.  LLM writes are
always draft (``review_state="draft"``) and never auto-confirm.
"""
from __future__ import annotations

import math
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
    render_contact_sheet,
    render_grid_png,
    render_template_png,
    render_vertebra_workspace,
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
    root = Path(data_root).expanduser() if data_root else default_data_root()
    root = root.resolve()
    raw = Path(subject).expanduser()
    candidate = raw.resolve() if raw.is_absolute() else (root / raw).resolve()
    if not candidate.is_dir():
        raise FileNotFoundError(f"subject not found: {subject} (data_root={root})")
    allow_any = os.environ.get("LUMBARLABEL_ALLOW_ANY_PATH", "").lower() in {
        "1",
        "true",
        "yes",
        "on",
    }
    if not allow_any:
        try:
            candidate.relative_to(root)
        except ValueError as exc:
            raise ValueError(
                f"subject must be inside data root {root}: {candidate}; "
                "set LUMBARLABEL_ALLOW_ANY_PATH=1 to allow other paths"
            ) from exc
    return candidate


def _resolve_temporal_window(entry, value: int | None) -> int:
    if value is None:
        return 8 if entry.kind == "low_dose" and entry.count > 1 else 0
    return max(0, min(30, int(value)))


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
    name = Path(raw).name
    for image in series.images:
        if image.name == raw or image.name == name:
            return image
    stem = Path(raw).stem
    matches = [image for image in series.images if image.stem == stem]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        raise ValueError(
            f"ambiguous frame stem {stem!r} in {series.name}: "
            f"{[image.name for image in matches]}"
        )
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
    repeat: str | None = None,
    limit: int = 40,
    offset: int = 0,
) -> dict:
    if status is not None and status not in {
        "none",
        "partial",
        "draft",
        "confirmed",
    }:
        raise ValueError(
            f"invalid status: {status!r}; available: none, partial, draft, confirmed"
        )
    if int(offset) < 0:
        raise ValueError("offset must be >= 0")
    if int(limit) <= 0:
        raise ValueError("limit must be > 0")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    store = SubjectStore(root)
    repeat_id = str(repeat).strip() if repeat is not None else None
    if repeat_id == "":
        repeat_id = None
    rows = []
    for image in entry.images[int(offset):]:
        frame = None
        if repeat_id is not None:
            if repeat_id in store.list_repeats(image):
                frame = store.load_repeat(image, repeat_id)
        elif store.is_annotated(image):
            frame = store.load_frame(image)
        if frame is None:
            state = "none"
            drafts = 0
            ai_drafts = 0
        else:
            state = frame_status(frame)
            drafts = 0
            ai_drafts = 0
            records = list(frame.vertebrae.values()) + list(frame.missing.values())
            for record in records:
                if record.review_state != "draft":
                    continue
                drafts += 1
                if str(record.source or "").lower().startswith("llm"):
                    ai_drafts += 1
        if status and state != status:
            continue
        rows.append(
            {
                "name": image.name,
                "stem": image.stem,
                "status": state,
                "drafts": drafts,
                "ai_drafts": ai_drafts,
            }
        )
        if len(rows) >= max(1, int(limit)):
            break
    return {
        "subject": root.name,
        "series": entry.name,
        "kind": entry.kind,
        "count": entry.count,
        "offset": int(offset),
        "repeat": repeat_id,
        "frames": rows,
    }


def _template_details(
    root: Path, template: Template, *, active: bool = False
) -> dict:
    contour = template.contour_array()
    source_path = root / template.source_image
    try:
        with Image.open(source_path) as source_image:
            source_size = [int(source_image.width), int(source_image.height)]
    except (OSError, ValueError, KeyError):
        source_size = None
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
        "source_image_size": source_size,
        "template_coordinate_frame": "source_image",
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


def _norm_source(source: str | Path) -> str:
    return str(source).replace("\\", "/").strip("/")


def _template_matches_source(item: Template, source_key: str) -> bool:
    item_key = _norm_source(item.source_image)
    if item_key == source_key:
        return True
    if Path(item_key).name == Path(source_key).name:
        return True
    return False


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
    if not variants:
        raise ValueError(f"{vertebra} has no template")
    if template_version is None and not template_source and len(variants) > 1:
        available = [
            {
                "version": v.version,
                "source": v.source_image,
                "area_px2": round(float(v.area_px2), 2),
                "active": active is not None
                and v.source_image == active.source_image
                and v.version == active.version,
            }
            for v in variants
        ]
        raise ValueError(
            f"{vertebra} has multiple template variants; specify template_version "
            f"and template_source explicitly: {available}"
        )

    matches = list(variants)
    if template_version is not None:
        matches = [item for item in matches if item.version == int(template_version)]
    if template_source:
        source_key = _norm_source(template_source)
        exact = [item for item in matches if _norm_source(item.source_image) == source_key]
        if exact:
            matches = exact
        else:
            matches = [
                item for item in matches if _template_matches_source(item, source_key)
            ]
    if template_version is not None or template_source:
        if not matches:
            available = [
                {"version": v.version, "source": v.source_image} for v in variants
            ]
            raise ValueError(
                f"{vertebra} template not found "
                f"(version={template_version}, source={template_source}); "
                f"available: {available}"
            )
        if len(matches) > 1:
            # Ambiguous legacy data (duplicate versions across variants).
            filtered = list(matches)
            if template_version is not None and template_source is None:
                # Prefer active/variant with a unique source if only one match;
                # otherwise explicitly report the ambiguity.
                if len({_norm_source(i.source_image) for i in filtered}) > 1:
                    raise ValueError(
                        f"{vertebra} template version {template_version} is ambiguous "
                        f"across sources: {[i.source_image for i in filtered]}"
                    )
            raise ValueError(
                f"{vertebra} template selection is ambiguous: "
                f"{[(i.version, i.source_image) for i in filtered]}"
            )
        return matches[0]
    if active is None:
        raise ValueError(f"{vertebra} has no active template")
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
        "template_source": measurement.template_source,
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
    include_annotations: bool = True,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    if not include_annotations:
        return {
            "subject": root.name,
            "subject_path": str(root),
            "series": entry.name,
            "kind": entry.kind,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "frame_index": entry.images.index(image_path) + 1,
            "frame_count": entry.count,
            "image_size": [int(width), int(height)],
            "frame_status": "hidden",
            "existing_hidden": True,
            "required_vertebrae": list(VERTEBRAE),
            "unrecorded": list(VERTEBRAE),
            "annotations": {},
            "missing": {},
            "previous_annotated_frames": [],
            "next_annotated_frames": [],
            "templates": list_templates(
                str(root), data_root=str(root.parent)
            )["templates"],
        }
    annotation = session.open_image(image_path, width, height)
    store = session.store
    index = entry.images.index(image_path)

    def _annotated_neighbors(indices) -> list[dict]:
        rows = []
        for neighbor_index in indices:
            neighbor_image = entry.images[neighbor_index]
            neighbor_frame = store.load_frame(neighbor_image, width, height)
            if not (neighbor_frame.vertebrae or neighbor_frame.missing):
                continue
            rows.append(
                {
                    "frame": neighbor_image.name,
                    "stem": neighbor_image.stem,
                    "annotations": {
                        level: _measurement_summary(m)
                        for level, m in neighbor_frame.vertebrae.items()
                    },
                    "missing": {
                        level: record.to_dict()
                        for level, record in neighbor_frame.missing.items()
                    },
                }
            )
            if all(
                level in neighbor_frame.vertebrae
                or level in neighbor_frame.missing
                for level in VERTEBRAE
            ):
                break
        return rows

    lookback = max(1, int(previous_lookback))
    previous = _annotated_neighbors(
        range(index - 1, max(-1, index - 1 - lookback), -1)
    )
    following = _annotated_neighbors(
        range(index + 1, min(len(entry.images), index + 1 + lookback))
    )
    recorded_levels = set(annotation.vertebrae) | set(annotation.missing)
    unrecorded = [level for level in VERTEBRAE if level not in recorded_levels]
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
        "required_vertebrae": list(VERTEBRAE),
        "unrecorded": unrecorded,
        "annotations": {
            level: _measurement_summary(m)
            for level, m in annotation.vertebrae.items()
        },
        "missing": {
            level: record.to_dict() for level, record in annotation.missing.items()
        },
        "previous_annotated_frames": previous,
        "next_annotated_frames": following,
        "templates": list_templates(str(root), data_root=str(root.parent))["templates"],
    }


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


def _finite_number(value, name: str, context: str = "") -> float:
    try:
        number = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{context + ': ' if context else ''}{name} must be numeric") from exc
    if not math.isfinite(number):
        raise ValueError(f"{context + ': ' if context else ''}{name} must be finite")
    return number


def _normalize_transform(
    cx, cy, lam, phi_deg, *, context: str = ""
) -> tuple[float, float, float, float]:
    cx_f = _finite_number(cx, "cx", context)
    cy_f = _finite_number(cy, "cy", context)
    lam_f = _finite_number(lam, "lam", context)
    phi_f = _finite_number(phi_deg, "phi_deg", context)
    if lam_f <= 0:
        raise ValueError(f"{context + ': ' if context else ''}lam must be > 0")
    lam_f = max(0.15, min(8.0, lam_f))
    return cx_f, cy_f, lam_f, phi_f


def _normalize_sign(sign, default: int, *, context: str = "") -> int:
    if sign is None:
        return int(default)
    try:
        value = int(sign)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{context + ': ' if context else ''}sign must be +1 or -1") from exc
    if value not in (-1, 1):
        raise ValueError(f"{context + ': ' if context else ''}sign must be +1 or -1")
    return value


def candidate_from_bbox(
    bbox: Sequence[float],
    template: Template,
    endplate_angle_deg: float | None = None,
    *,
    context: str = "",
) -> dict:
    """Resolve an image-space bounding box into standard template parameters.

    Parameters
    ----------
    bbox:
        ``[x0, y0, x1, y1]`` in original image pixels (x right, y down),
        the approximate axis-aligned outer box of the target vertebral body.
        ``x1 > x0`` and ``y1 > y0`` are required.
    template:
        Template whose contour and endplate angle define the transform.
    endplate_angle_deg:
        Optional target upper-endplate line direction in degrees, with the
        same undirected-line convention as ``template.endplate.angle_deg``.
        It may be any finite angle and is wrapped internally.  When omitted,
        the target rotation ``phi_deg`` defaults to 0.

    Formula
    -------
    * ``cx = (x0 + x1) / 2``, ``cy = (y0 + y1) / 2``.
    * ``phi_deg = geometry.wrap_deg(endplate_angle_deg - template.endplate.angle_deg)``
      when ``endplate_angle_deg`` is given, otherwise ``0``.
    * Rotate the template contour around its centroid by ``phi_deg`` (no
      scale) and take the width/height ``(tw, th)`` of its axis-aligned
      bounding box.  Let the target box be ``w = x1 - x0``, ``h = y1 - y0``.
      The least-squares fit minimizing ``(lam*tw - w)^2 + (lam*th - h)^2``
      is::

          lam = (w*tw + h*th) / (tw**2 + th**2)

      The result is finally passed through the same validation/clamping
      (finite numbers, ``lam`` clipped to ``[0.15, 8.0]``) as explicit
      ``cx/cy/lam/phi_deg`` candidates.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(bbox, (str, bytes)):
        raise ValueError(f"{prefix}bbox must be a list of 4 numbers [x0, y0, x1, y1]")
    try:
        values = list(bbox)
    except TypeError as exc:
        raise ValueError(
            f"{prefix}bbox must be a list of 4 numbers [x0, y0, x1, y1]"
        ) from exc
    if len(values) != 4:
        raise ValueError(
            f"{prefix}bbox must contain 4 numbers [x0, y0, x1, y1], got {len(values)}"
        )
    x0, y0, x1, y1 = (
        _finite_number(v, name, context)
        for v, name in zip(values, ("bbox x0", "bbox y0", "bbox x1", "bbox y1"))
    )
    width = x1 - x0
    height = y1 - y0
    if width <= 0 or height <= 0:
        raise ValueError(
            f"{prefix}bbox must satisfy x1 > x0 and y1 > y0; got {values}"
        )

    angle = None
    if endplate_angle_deg is not None:
        angle = _finite_number(
            endplate_angle_deg, "endplate_angle_deg", context
        )
        phi = geometry.wrap_deg(angle - float(template.endplate.angle_deg))
    else:
        phi = 0.0

    local = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (0.0, 0.0),
        1.0,
        phi,
    )
    low = local.min(axis=0)
    high = local.max(axis=0)
    tw = float(high[0] - low[0])
    th = float(high[1] - low[1])
    if tw <= 1e-9 or th <= 1e-9:
        raise ValueError(f"{prefix}template has degenerate bounding box")
    lam_raw = (width * tw + height * th) / (tw * tw + th * th)
    cx = 0.5 * (x0 + x1)
    cy = 0.5 * (y0 + y1)
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        cx, cy, lam_raw, phi, context=context
    )
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "bbox": [x0, y0, x1, y1],
        "endplate_angle_deg": angle,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "bbox",
    }


def candidate_from_quad(
    quad: Sequence[Sequence[float]],
    template: Template,
    endplate_angle_deg: float | None = None,
    *,
    context: str = "",
) -> dict:
    """Fit a similarity transform from four approximate vertebral body corners.

    ``quad`` order is expected to be
    ``[superior-anterior, superior-posterior, inferior-posterior, inferior-anterior]``
    in image pixels.  The superior/bottom edges define the target endplate
    direction; width/height ratios are fitted to the template's endplate-aligned
    bounding box by least squares.  An optional ``endplate_angle_deg`` overrides
    the angle estimated from the quad's superior/inferior edges.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(quad, (str, bytes)):
        raise ValueError(f"{prefix}quad must be 4 points [[x,y], ...]")
    try:
        rows = list(quad)
    except TypeError as exc:
        raise ValueError(f"{prefix}quad must be 4 points [[x,y], ...]") from exc
    if len(rows) != 4:
        raise ValueError(f"{prefix}quad must contain exactly 4 points, got {len(rows)}")
    points = []
    for index, point in enumerate(rows):
        if isinstance(point, (str, bytes)):
            raise ValueError(f"{prefix}quad point {index} must be [x, y]")
        try:
            coords = list(point)
        except TypeError as exc:
            raise ValueError(f"{prefix}quad point {index} must be [x, y]") from exc
        if len(coords) != 2:
            raise ValueError(f"{prefix}quad point {index} must be [x, y]")
        points.append(
            (
                _finite_number(coords[0], f"quad[{index}].x", context),
                _finite_number(coords[1], f"quad[{index}].y", context),
            )
        )
    q0, q1, q2, q3 = points
    center_x = sum(p[0] for p in points) / 4.0
    center_y = sum(p[1] for p in points) / 4.0
    top = (q1[0] - q0[0], q1[1] - q0[1])
    bottom = (q2[0] - q3[0], q2[1] - q3[1])
    left = (q3[0] - q0[0], q3[1] - q0[1])
    right = (q2[0] - q1[0], q2[1] - q1[1])
    width = 0.5 * (math.hypot(*top) + math.hypot(*bottom))
    height = 0.5 * (math.hypot(*left) + math.hypot(*right))
    if width <= 1e-6 or height <= 1e-6:
        raise ValueError(f"{prefix}quad has degenerate width/height")
    if endplate_angle_deg is not None:
        target_angle = _finite_number(
            endplate_angle_deg, "endplate_angle_deg", context
        )
    else:
        angles = []
        for vector in (top, bottom):
            if math.hypot(*vector) > 1e-6:
                angles.append(math.atan2(vector[1], vector[0]))
        if not angles:
            target_angle = 0.0
        else:
            sum_c = sum(math.cos(2.0 * a) for a in angles)
            sum_s = sum(math.sin(2.0 * a) for a in angles)
            target_angle = math.degrees(0.5 * math.atan2(sum_s, sum_c))
    target_angle = float(geometry.wrap_deg(target_angle))
    phi = geometry.wrap_deg(target_angle - float(template.endplate.angle_deg))
    # Canonical template dimensions with endplate aligned horizontally.
    aligned = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (0.0, 0.0),
        1.0,
        -float(template.endplate.angle_deg),
    )
    low = aligned.min(axis=0)
    high = aligned.max(axis=0)
    tw = float(high[0] - low[0])
    th = float(high[1] - low[1])
    if tw <= 1e-9 or th <= 1e-9:
        raise ValueError(f"{prefix}template has degenerate bounding box")
    lam_raw = (width * tw + height * th) / (tw * tw + th * th)
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        center_x, center_y, lam_raw, phi, context=context
    )
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "bbox": [min(xs), min(ys), max(xs), max(ys)],
        "quad": [[float(x), float(y)] for x, y in points],
        "endplate_angle_deg": target_angle,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "quad",
    }


def candidate_from_endplate_points(
    points: Sequence[Sequence[float]],
    template: Template,
    *,
    context: str = "",
) -> dict:
    """Derive full similarity transform from the two endpoints of the upper endplate.

    ``points`` = ``[[x1, y1], [x2, y2]]`` in original image pixels, the two
    visible ends of the superior endplate.  The template endplate arc endpoints
    define a chord; the target chord gives ``lam`` (chord length ratio) and
    ``phi_deg`` (line angle difference, wrapped to [-90, 90], so endpoint order
    reversal yields the same transform).  The template centroid offset from the
    template arc midpoint is transformed the same way to obtain ``cx/cy``.
    This avoids asking the model to estimate absolute angles or lam directly.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(points, (str, bytes)):
        raise ValueError(f"{prefix}endplate_points must be 2 points [[x1,y1],[x2,y2]]")
    try:
        rows = list(points)
    except TypeError as exc:
        raise ValueError(
            f"{prefix}endplate_points must be 2 points [[x1,y1],[x2,y2]]"
        ) from exc
    if len(rows) != 2:
        raise ValueError(
            f"{prefix}endplate_points must contain exactly 2 points, got {len(rows)}"
        )
    coords = []
    for index, point in enumerate(rows):
        if isinstance(point, (str, bytes)):
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]")
        try:
            pair = list(point)
        except TypeError as exc:
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]") from exc
        if len(pair) != 2:
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]")
        coords.append(
            (
                _finite_number(pair[0], f"endplate_points[{index}].x", context),
                _finite_number(pair[1], f"endplate_points[{index}].y", context),
            )
        )
    p1, p2 = coords
    target_chord = np.array([p2[0] - p1[0], p2[1] - p1[1]], dtype=float)
    target_len = float(np.linalg.norm(target_chord))
    if target_len < 1e-6:
        raise ValueError(f"{prefix}endplate_points must be distinct points")
    arc = np.asarray(template.endplate.arc_points, dtype=float)
    if arc.ndim != 2 or len(arc) < 2:
        raise ValueError(f"{prefix}template has no endplate arc points")
    t1, t2 = arc[0], arc[-1]
    template_chord = np.asarray(t2 - t1, dtype=float)
    template_len = float(np.linalg.norm(template_chord))
    if template_len < 1e-6:
        raise ValueError(f"{prefix}template endplate arc chord is degenerate")
    template_angle = math.degrees(math.atan2(template_chord[1], template_chord[0]))
    target_angle = math.degrees(math.atan2(target_chord[1], target_chord[0]))
    phi = geometry.wrap_deg(target_angle - template_angle)
    lam_raw = target_len / template_len
    phi_rad = math.radians(float(phi))
    rot = np.array(
        [
            [math.cos(phi_rad), -math.sin(phi_rad)],
            [math.sin(phi_rad), math.cos(phi_rad)],
        ]
    )
    template_mid = 0.5 * (t1 + t2)
    target_mid = np.array([(p1[0] + p2[0]) / 2.0, (p1[1] + p2[1]) / 2.0])
    offset = template.centroid_array() - template_mid
    target_centroid = target_mid + (rot @ offset) * lam_raw
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        target_centroid[0], target_centroid[1], lam_raw, phi, context=context
    )
    tilt = geometry.wrap_deg(
        float(template.endplate.angle_deg) + float(phi_f)
    )
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "endplate_points": [[p1[0], p1[1]], [p2[0], p2[1]]],
        "endplate_angle_deg": float(tilt),
        "target_endplate_line_angle_deg": float(geometry.wrap_deg(target_angle)),
        "bbox": None,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "endplate_points",
    }


def _resolve_candidate(
    candidate: dict,
    template: Template,
    *,
    context: str = "",
) -> dict:
    """Validate one candidate and resolve it to canonical transform params.

    Accepts either ``{cx, cy, lam, phi_deg}`` (``endplate_angle_deg`` may
    replace ``phi_deg``) or ``{bbox, optional endplate_angle_deg}``.  Mixing
    both input styles is rejected to avoid silently ignoring a field.
    """
    if not isinstance(candidate, dict):
        raise ValueError(f"{context + ': ' if context else ''}candidate must be an object")
    prefix = f"{context + ': ' if context else ''}"
    allowed_keys = {
        "vertebra",
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "sign",
        "template_version",
        "template_source",
        "bbox",
        "quad",
        "endplate_points",
        "endplate_angle_deg",
        "label",
        "color",
        "detail",
        "width",
        "source",
        # diagnostic fields returned by track_from_previous; accepted so pending
        # candidates can be passed straight into render_frame/save_drafts
        "confidence",
        "min_confidence",
        "mean_confidence",
        "low_confidence",
        "trusted",
        "chain_broken",
        "geometry_warning",
        "anchor_frame",
        "anchor_direction",
        "anchor_review_state",
        "anchor_source",
        "anchor_is_draft",
        "frames_tracked",
        "max_step_px",
        "max_step_scale_pct",
        "max_step_rot_deg",
        "lam_drift_ratio",
        # read-only metadata accepted when passing previous outputs back in
        "deltas",
        "angle_deg",
        "area_px2",
        "contour_bbox",
        "input_mode",
        "lam_clamped",
        "lam_raw",
        "resolution",
        "template",
        "warnings",
        "is_seed",
        "seed_vertebra",
        "source_image",
    }
    unknown = sorted(k for k in candidate if k not in allowed_keys)
    if unknown:
        hints = {
            "version": "template_version",
            "template": "template_version",
            "source_image": "template_source",
            "rotation": "phi_deg",
            "rotate": "phi_deg",
            "theta": "phi_deg",
            "angle_deg": "endplate_angle_deg",
            "scale": "lam",
            "center": "cx, cy",
        }
        hint_text = "; ".join(
            f"{key} -> {hints[key]}" for key in unknown if key in hints
        )
        raise ValueError(
            f"{prefix}unknown candidate field(s): {', '.join(unknown)}"
            + (f" ({hint_text})" if hint_text else "")
            + f"; allowed: {', '.join(sorted(allowed_keys))}"
        )
    has_bbox = candidate.get("bbox") is not None
    has_quad = candidate.get("quad") is not None
    has_endplate = candidate.get("endplate_points") is not None
    present = [
        key
        for key in ("cx", "cy", "lam", "phi_deg")
        if candidate.get(key) is not None
    ]
    angle = candidate.get("endplate_angle_deg")
    modes = sum((bool(has_bbox), bool(has_quad), bool(has_endplate)))
    if modes > 1:
        raise ValueError(f"{prefix}provide only one of bbox / quad / endplate_points")
    if modes >= 1:
        if present:
            kind = (
                "bbox"
                if has_bbox
                else "quad"
                if has_quad
                else "endplate_points"
            )
            raise ValueError(
                f"{prefix}provide either {kind} (+ optional endplate_angle_deg) "
                f"or cx/cy/lam/phi_deg, not both (got {', '.join(present)} with {kind})"
            )
        if has_endplate:
            if angle is not None:
                raise ValueError(
                    f"{prefix}endplate_points already defines the endplate angle; "
                    "do not pass endplate_angle_deg"
                )
            resolved = candidate_from_endplate_points(
                candidate["endplate_points"], template, context=context
            )
        elif has_quad:
            resolved = candidate_from_quad(
                candidate["quad"], template, angle, context=context
            )
        else:
            resolved = candidate_from_bbox(
                candidate["bbox"], template, angle, context=context
            )
    else:
        if angle is not None and candidate.get("phi_deg") is not None:
            raise ValueError(
                f"{prefix}provide either phi_deg or endplate_angle_deg, not both"
            )
        for key in ("cx", "cy", "lam"):
            if candidate.get(key) is None:
                raise ValueError(
                    f"{prefix}missing field {key!r} (provide bbox/quad or cx/cy/lam/phi_deg)"
                )
        phi_value = candidate.get("phi_deg")
        if phi_value is None:
            if angle is None:
                raise ValueError(
                    f"{prefix}missing field 'phi_deg' "
                    "(provide bbox/quad, phi_deg, or endplate_angle_deg)"
                )
            angle_f = _finite_number(angle, "endplate_angle_deg", context)
            phi_value = geometry.wrap_deg(
                angle_f - float(template.endplate.angle_deg)
            )
        cx, cy, lam, phi = _normalize_transform(
            candidate["cx"],
            candidate["cy"],
            candidate["lam"],
            phi_value,
            context=context,
        )
        resolved = {
            "cx": cx,
            "cy": cy,
            "lam": lam,
            "phi_deg": phi,
            "bbox": None,
            "endplate_angle_deg": (
                _finite_number(angle, "endplate_angle_deg", context)
                if angle is not None
                else None
            ),
            "lam_raw": lam,
            "lam_clamped": False,
            "input_mode": "transform",
        }
    resolved["sign"] = _normalize_sign(
        candidate.get("sign"), template.endplate.sign, context=context
    )
    resolved["vertebra"] = template.vertebra
    resolved["template_version"] = int(template.version)
    resolved["template_source"] = template.source_image
    return resolved


def adjust_candidate(
    candidate: dict,
    dx: float = 0.0,
    dy: float = 0.0,
    scale_factor: float = 1.0,
    rotate_deg: float = 0.0,
) -> dict:
    """Apply relative adjustments to a standard candidate (pure, no I/O).

    ``cx += dx``, ``cy += dy``, ``lam = clip(lam * scale_factor, 0.15, 8.0)``
    and ``phi_deg = wrap_deg(phi_deg + rotate_deg)``.  Template selection and
    sign fields from the input are preserved so the result can be fed
    directly back into ``render_frame`` / ``render_vertebra`` / ``save_drafts``.
    The returned ``deltas`` dict reports both requested and actual changes,
    including whether ``lam`` was clamped.
    """
    if not isinstance(candidate, dict):
        raise ValueError("candidate must be an object")
    vertebra = str(candidate.get("vertebra", ""))
    if vertebra not in VERTEBRAE:
        raise ValueError(f"invalid vertebra: {vertebra!r}")
    for key in ("cx", "cy", "lam", "phi_deg"):
        if candidate.get(key) is None:
            raise ValueError(f"candidate missing field {key!r}")
    cx, cy, lam, phi = _normalize_transform(
        candidate["cx"],
        candidate["cy"],
        candidate["lam"],
        candidate["phi_deg"],
        context="candidate",
    )
    dx_f = _finite_number(dx, "dx")
    dy_f = _finite_number(dy, "dy")
    scale_f = _finite_number(scale_factor, "scale_factor")
    if scale_f <= 0:
        raise ValueError("scale_factor must be > 0")
    rotate_f = _finite_number(rotate_deg, "rotate_deg")
    new_cx = cx + dx_f
    new_cy = cy + dy_f
    lam_unclamped = lam * scale_f
    lam_clamped = not (0.15 <= lam_unclamped <= 8.0)
    new_lam = max(0.15, min(8.0, lam_unclamped))
    new_phi = geometry.wrap_deg(phi + rotate_f)
    result: dict[str, Any] = {
        "vertebra": vertebra,
        "cx": round(float(new_cx), 4),
        "cy": round(float(new_cy), 4),
        "lam": round(float(new_lam), 6),
        "phi_deg": round(float(new_phi), 4),
        "deltas": {
            "dx": dx_f,
            "dy": dy_f,
            "scale_factor": scale_f,
            "rotate_deg": rotate_f,
            "cx_before": round(float(cx), 4),
            "cy_before": round(float(cy), 4),
            "lam_before": round(float(lam), 6),
            "phi_deg_before": round(float(phi), 4),
            "lam_effective_scale": round(float(new_lam / lam), 6),
            "phi_delta_effective": round(
                float((new_phi - phi + 180.0) % 360.0 - 180.0), 4
            ),
            "lam_clamped": bool(lam_clamped),
        },
    }
    if "sign" in candidate and candidate.get("sign") is not None:
        result["sign"] = _normalize_sign(candidate.get("sign"), 1, context="candidate")
    for key in ("template_version", "template_source"):
        if key in candidate:
            result[key] = candidate[key]
    for key in ("color", "label", "detail", "width"):
        if key in candidate:
            result[key] = candidate[key]
    return result


def propose_chain_from_seed(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    *,
    candidate: dict | None = None,
    cx: float | None = None,
    cy: float | None = None,
    lam: float | None = None,
    phi_deg: float | None = None,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Propose rough placements for all vertebrae from one confident seed vertebra.

    All templates that share the seed template's ``source_image`` live in the
    same source-image coordinate frame, so applying the seed's similarity
    transform to the other templates' centroids preserves their relative
    layout (including the curve of the spine).  Only templates are read; frame
    annotations are never accessed, so this is safe in blind mode.  Posture and
    per-level angles may differ from the anchor source image — always render and
    visually verify/adjust before saving.
    """
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    seed_template = _pick_template(
        session, vertebra, template_version, template_source
    )
    if candidate is not None:
        if not isinstance(candidate, dict):
            raise ValueError("candidate must be an object")
        seed_cand = dict(candidate)
        seed_cand.setdefault("vertebra", vertebra)
        resolved = _resolve_candidate(
            seed_cand, seed_template, context=f"seed candidate ({vertebra})"
        )
        seed_cx = resolved["cx"]
        seed_cy = resolved["cy"]
        seed_lam = resolved["lam"]
        seed_phi = resolved["phi_deg"]
        seed_sign = resolved["sign"]
    else:
        for name, value in (
            ("cx", cx),
            ("cy", cy),
            ("lam", lam),
            ("phi_deg", phi_deg),
        ):
            if value is None:
                raise ValueError(
                    f"provide candidate or explicit cx/cy/lam/phi_deg (missing {name})"
                )
        seed_cx, seed_cy, seed_lam, seed_phi = _normalize_transform(
            cx, cy, lam, phi_deg, context=f"seed ({vertebra})"
        )
        seed_sign = _normalize_sign(
            sign, seed_template.endplate.sign, context=f"seed ({vertebra})"
        )
    angle = geometry.wrap_deg(
        float(seed_template.endplate.angle_deg) + float(seed_phi)
    )
    phi_rad = math.radians(float(seed_phi))
    c, s_ang = math.cos(phi_rad), math.sin(phi_rad)
    rot = np.array([[c, -s_ang], [s_ang, c]], dtype=float)
    seed_center = seed_template.centroid_array()
    source_image = seed_template.source_image
    candidates = []
    skipped = []
    for level in VERTEBRAE:
        variants = session.template_variants_for(level)
        same_source = [
            item
            for item in variants
            if item.source_image == source_image
        ]
        if not same_source:
            skipped.append(level)
            continue
        template = next(
            (item for item in same_source if item.version == seed_template.version),
            same_source[0],
        )
        delta = np.asarray(template.centroid, dtype=float) - seed_center
        target_delta = (rot @ delta) * seed_lam
        pred_cx = float(seed_cx + target_delta[0])
        pred_cy = float(seed_cy + target_delta[1])
        pred_angle = geometry.wrap_deg(
            float(template.endplate.angle_deg) + float(seed_phi)
        )
        candidates.append(
            {
                "vertebra": level,
                "cx": round(pred_cx, 4),
                "cy": round(pred_cy, 4),
                "lam": round(float(seed_lam), 6),
                "phi_deg": round(float(seed_phi), 4),
                "angle_deg": round(float(pred_angle), 4),
                "sign": int(
                    seed_sign if level == vertebra else template.endplate.sign
                ),
                "template_version": int(template.version),
                "template_source": template.source_image,
                "input_mode": "chain_seed",
                "is_seed": level == vertebra,
            }
        )
    return {
        "found": bool(candidates),
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "seed_vertebra": vertebra,
        "source_image": source_image,
        "candidates": candidates,
        "skipped": skipped,
        "note": (
            "proposed by mapping template atlas geometry through the seed transform; "
            "relative layout is preserved but posture/angles may differ — render and "
            "visually adjust every vertebra before saving"
        ),
    }


def propose_chain_from_seeds(
    subject: str,
    series: str,
    frame: str,
    seeds: Sequence[dict],
    *,
    template_version: int | None = None,
    template_source: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Propose rough placements for all vertebrae from two or more seed candidates.

    Fits a similarity transform from template source coordinates (seed
    template centroids) to the seed target centroids and fits a linear
    per-level rotation trend from the seed phi values. Only templates are read;
    frame annotations are never accessed (blind-safe). Always verify/adjust the
    proposals visually — posture changes are non-rigid and angles may differ.
    """
    if not seeds:
        raise ValueError("seeds must not be empty")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    resolved_seeds: list[tuple[str, dict, Template]] = []
    for index, seed in enumerate(seeds):
        if not isinstance(seed, dict):
            raise ValueError(f"seed {index} must be an object")
        level = str(seed.get("vertebra", ""))
        if level not in VERTEBRAE:
            raise ValueError(f"seed {index} has invalid vertebra: {level!r}")
        tpl = _pick_template(
            session,
            level,
            seed.get("template_version", template_version),
            seed.get("template_source", template_source),
        )
        resolved = _resolve_candidate(
            seed, tpl, context=f"seed {index} ({level})"
        )
        resolved_seeds.append((level, resolved, tpl))
    if not resolved_seeds:
        raise ValueError("no usable seeds")
    source_image = resolved_seeds[0][2].source_image
    resolved_seeds = [
        item for item in resolved_seeds if item[2].source_image == source_image
    ]
    if not resolved_seeds:
        raise ValueError("seeds must share the same template source_image")

    # Fit similarity mapping template source coordinates -> target coordinates.
    source_pts = np.array([item[2].centroid for item in resolved_seeds], dtype=float)
    target_pts = np.array(
        [[item[1]["cx"], item[1]["cy"]] for item in resolved_seeds], dtype=float
    )
    if len(resolved_seeds) >= 2:
        # Procrustes/least-squares similarity: dst = lam R src + t
        src_c = source_pts.mean(axis=0)
        dst_c = target_pts.mean(axis=0)
        src_centered = source_pts - src_c
        dst_centered = target_pts - dst_c
        denominator = float(np.sum(src_centered * src_centered))
        if denominator < 1e-9:
            raise ValueError("seed template centroids are degenerate")
        # complex / 2D similarity fit
        a = float(
            np.sum(
                src_centered[:, 0] * dst_centered[:, 0]
                + src_centered[:, 1] * dst_centered[:, 1]
            )
            / denominator
        )
        b = float(
            np.sum(
                src_centered[:, 0] * dst_centered[:, 1]
                - src_centered[:, 1] * dst_centered[:, 0]
            )
            / denominator
        )
        fit_rot = np.array([[a, -b], [b, a]])

        def map_center(point: Sequence[float]) -> list[float]:
            delta = np.asarray(point, dtype=float) - src_c
            mapped = fit_rot @ delta + dst_c
            return [float(mapped[0]), float(mapped[1])]

        scale_fit = math.hypot(a, b)
    else:
        level, resolved, template = resolved_seeds[0]
        seed_c = np.asarray(template.centroid, dtype=float)
        target_c = np.array([resolved["cx"], resolved["cy"]], dtype=float)
        phi_rad = math.radians(float(resolved["phi_deg"]))
        rot = np.array(
            [
                [math.cos(phi_rad), -math.sin(phi_rad)],
                [math.sin(phi_rad), math.cos(phi_rad)],
            ]
        ) * float(resolved["lam"])

        def map_center(point: Sequence[float]) -> list[float]:
            mapped = rot @ (np.asarray(point, dtype=float) - seed_c) + target_c
            return [float(mapped[0]), float(mapped[1])]

        scale_fit = float(resolved["lam"])

    # Linear trend for phi across vertebral levels from the seed rotations.
    seed_levels = [VERTEBRAE.index(level) for level, _, _ in resolved_seeds]
    seed_phis = [float(item[1]["phi_deg"]) for item in resolved_seeds]
    if len(set(seed_levels)) >= 2:
        coeffs = np.polyfit(np.array(seed_levels, float), np.array(seed_phis, float), 1)

        def predict_phi(level: str) -> float:
            level_index = VERTEBRAE.index(level)
            return float(geometry.wrap_deg(coeffs[0] * level_index + coeffs[1]))
    else:
        constant_phi = float(sum(seed_phis) / len(seed_phis))

        def predict_phi(level: str) -> float:
            return constant_phi

    candidates = []
    skipped = []
    seed_by_level = {level: resolved for level, resolved, _ in resolved_seeds}
    for level in VERTEBRAE:
        variants = session.template_variants_for(level)
        same_source = [item for item in variants if item.source_image == source_image]
        if not same_source:
            skipped.append(level)
            continue
        template = next(
            (item for item in same_source if item.version == resolved_seeds[0][2].version),
            same_source[0],
        )
        if level in seed_by_level:
            seed = seed_by_level[level]
            candidates.append(
                {
                    "vertebra": level,
                    "cx": round(float(seed["cx"]), 4),
                    "cy": round(float(seed["cy"]), 4),
                    "lam": round(float(seed["lam"]), 6),
                    "phi_deg": round(float(seed["phi_deg"]), 4),
                    "angle_deg": round(
                        float(
                            geometry.wrap_deg(
                                template.endplate.angle_deg + seed["phi_deg"]
                            )
                        ),
                        4,
                    ),
                    "sign": int(seed["sign"]),
                    "template_version": int(template.version),
                    "template_source": template.source_image,
                    "input_mode": "chain_seed",
                    "is_seed": True,
                }
            )
            continue
        center = map_center(template.centroid)
        phi_deg = predict_phi(level)
        candidates.append(
            {
                "vertebra": level,
                "cx": round(center[0], 4),
                "cy": round(center[1], 4),
                "lam": round(float(scale_fit), 6),
                "phi_deg": round(float(phi_deg), 4),
                "angle_deg": round(
                    float(
                        geometry.wrap_deg(
                            template.endplate.angle_deg + phi_deg
                        )
                    ),
                    4,
                ),
                "sign": int(template.endplate.sign),
                "template_version": int(template.version),
                "template_source": template.source_image,
                "input_mode": "chain_seeds",
                "is_seed": False,
            }
        )
    return {
        "found": bool(candidates),
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "source_image": source_image,
        "seeds": [level for level, _, _ in resolved_seeds],
        "candidates": candidates,
        "skipped": skipped,
        "note": (
            "proposed by fitting template atlas coordinates to >=2 seed placements and "
            "a linear angle trend; posture is non-rigid — render and refine every vertebra"
        ),
    }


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
                    "endplate_angle_deg": resolved["endplate_angle_deg"],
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
    if show_existing:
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
            "frame_status": frame_status(annotation) if show_existing else "hidden",
            "crop_source": crop_source,
            "temporal_window": temporal,
            "candidates": candidate_meta,
            "missing": (
                {level: record.to_dict() for level, record in annotation.missing.items()}
                if show_existing
                else {}
            ),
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
) -> dict:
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
        if endplate_angle_deg is not None and phi_deg is None:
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
    )
    return result["results"][0]


def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: Sequence[dict],
    *,
    source: str = "llm",
    overwrite_confirmed: bool = False,
    data_root: str | None = None,
) -> dict:
    """Save several draft measurements to one frame atomically (one JSON write)."""
    if not candidates:
        raise ValueError("candidates must not be empty")
    if not isinstance(candidates, Sequence) or isinstance(candidates, (str, bytes)):
        raise ValueError("candidates must be a list of objects")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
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
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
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
        "vertebra": vertebra,
        "reason": reason,
        "note": str(note),
        "review_state": record.review_state,
        "source": record.source,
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
    """Track template placements from the nearest annotated anchor frame.

    Each requested vertebra is resolved independently: prefer the nearest
    confirmed annotation anchor within ``max_lookback`` frames; if none exists
    fall back to a draft anchor and mark ``anchor_is_draft``. Returns candidate
    transforms plus per-anchor confidence statistics (does not write).
    """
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
            result, confidence = track_similarity(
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
    session = Session(root)
    with Image.open(image_path) as im:
        width, height = im.size
    annotation = session.open_image(image_path, width, height)

    existing_measurement = annotation.vertebrae.get(vertebra) if show_existing else None
    existing_missing = annotation.missing.get(vertebra) if show_existing else None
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
    if show_existing:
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


ANNOTATION_GUIDE = """LumbarLabel 多轮视觉标注指南 / VLM annotation guide
========================================================

0. 目标与原则
- 目标是得到可供人工确认的 draft，而不是单轮猜测或强行补齐所有椎体。像人工一样：先定位层级和脊柱曲线 → 给每节粗初值 → 看渲染 → 依据局部可见证据小幅调整 → 重渲染 → 保存草稿或弃权。
- 任何工具写入都只是 draft（review_state="draft", source="llm"）；最终由桌面端人工确认。默认拒绝覆盖 confirmed；除非用户明确要求，不要传 overwrite_confirmed=True。
- 多轮是正常流程；没有看到最新渲染图之前不要保存。看不清、遮挡、低剂量模糊或证据不足时，标记 missing 或报告 unsure/needs_review，不能编造精确坐标。

1. 坐标、变换与角度语义
- 原图像素坐标：x 向右、y 向下；角度单位为度。
- 模板轮廓有固定质心和模板基础终板角 template.endplate.angle_deg（无向直线角，wrap 到 [-90, 90]）。
- 测量变换：p' = (cx, cy) + lam * R(phi_deg) * (p - template.centroid)。
  - cx/cy：模板质心落在目标帧的位置，应位于目标椎体主体内部中心，不是终板弦中点。
  - lam：相对所选模板的线性缩放（面积按 lam² 变化），不是毫米绝对值。不同模板变体（尤其高/低剂量或不同来源）尺寸可能差很多，不能跨变体复用 lam。
  - phi_deg：相对模板基础角的旋转角。
  - 目标绝对终板角 angle_deg = wrap(template.endplate.angle_deg + phi_deg)。
  - sign (+1/-1) 只改变方向箭头朝向，不改变轮廓和终板倾角。
- 姿势会改变绝对终板角和像素位置：上腰段在屈曲/后伸时可明显上倾或变平，下腰段也可变平或负倾。不要把任何单帧的固定角度、坐标或中心线写成通用规律，也不要照搬 atlas 源图坐标。
- 模板 centroid/bbox/angle 属于模板源图坐标系，不能直接当作目标帧坐标。

2. 解剖层次与椎体识别（侧位腰椎）
- 椎体主体：位于前方的较大矩形/梯形骨块，由上下终板（cortical endplates）和前后骨皮质围成，内部可为骨小梁纹理。模板轮廓只包围椎体主体。
- 椎间盘：相邻两个终板之间的较暗带。轮廓上下缘应落在终板皮质线上，不要把暗椎间盘整个包进主体，也不要把终板读到暗带中间。
- 后方附件：椎弓根、关节突、椎板、棘突位于主体后方；椎间孔是椎弓根之间的暗椭圆/圆形透亮区。不要把轮廓扩到椎间孔、椎弓根、棘突或横突。
- 肋骨/横膈/肺底：上腰段（尤其 L1/L2 附近）有斜行肋骨影和膈肌重叠，容易伪装成终板或椎体边缘；沿结构追踪到椎体之外确认是肋骨后忽略。
- 软组织/肠气/腰大肌影：低对比条带或亮暗影，不是骨皮质。低剂量时用整帧概览与时域平均先找大结构，再局部核对。
- 脊柱是弯曲链：L1–L5 相邻、大小相近、质心沿平滑弯曲排列（不是竖直直线），相邻椎体间距大致协调。每节终板倾角不同，并随姿势整体变化；不要给所有椎体设同一 phi_deg，也不要用直线中心线硬套。
- 层级必须从骶骨/S1 向上数：S1 是下方较大的融合/三角形骶骨结构，其正上方紧邻 L5（常呈楔形、靠近髂嵴/骶骨），再向上 L4、L3、L2、L1。不要从顶部肋骨/胸椎向下数：T12 常带肋骨，极易被当成 L1 导致整链错一节。画面最下方可见骨块可能是骶骨而不是 L5。
- 可见序列不是总能完整读出：S1 可能模糊/被遮挡（可只作为锚点或按证据标 missing）；如果 L1 被肺底/肋骨严重遮挡或 L5/S1 边界不清，应说明不确定而不是强行猜。

3. 分椎体教学示例（合成教学例，非任何评测帧答案）
以下数值是虚构的例子，用来说明几何语义和判断方式；真实帧的角度、像素位置、lam 随对象、模板变体和姿势变化。

示例模板 T：基础终板角 template.endplate.angle_deg = -5°（模板源图的终板线略向下倾）。
- 若目标椎体上终板在图像中绝对倾角为 +20°（左端低右端高，y 随 x 增大而增大），则 phi_deg = wrap(20 - (-5)) = +25°。
- 若目标绝对终板角为 -15°，则 phi_deg = wrap(-15 - (-5)) = -10°。
- 不要直接把 phi_deg 当成图上量到的绝对角；工具返回的 angle_deg 才是绝对终板角。
- 若合成帧中目标椎体约 x=300..390, y=220..310（仅示例），bbox=[300,220,390,310] 的中心是 (345,265)；若模板旋转后外接框约 50×60 px，则 lam≈((90*50+90*60)/(50²+60²))≈0.82，中心不是终板端点。
- 错误初值示例：把模板基础角 -5° 当成目标角，phi=0，会把上终板摆平；或把 bbox 只框住明亮骨小梁核心（漏掉四周皮质），lam 会小 10–20%，轮廓盖不住皮质；或用脊椎直线中心线放 L1，会水平偏到前方软组织。
- 正确做法：先给粗位置/角度，渲染后观察上终板线与皮质线是否重合，再用小步 adjust_candidate 修正；必要时改用 endplate_points 从上终板两端反推。

逐节教学提示（形态是趋势，不是固定坐标/角度）：
- S1：融合骶骨，三角形/楔形，骶骨岬为前上缘；常作计数锚点。若严重模糊或 endplate 不可辨，不要伪造轮廓；可标 missing(blurred/endplate_not_visible) 或明确标注仅作锚点。
- L5：紧邻 S1 上方，最后一个活动椎体，常楔形且靠近髂嵴；上下终板倾角常与上腰段明显不同（随屈伸变化）。验算：L5 下方必须是 S1/骶骨，不能把 L5 放到骶骨上或漏掉 L5。
- L4：腰椎中部，椎体较大、近矩形；与 L3/L5 间距相近，质心沿弧线。确认前后皮质完整，别把后方椎间孔/棘突算进轮廓。
- L3：中部常见最清楚的一节，可作为种子；模板变体可能很多，必须显式 template_version/template_source。不要把高剂量模板的 lam 直接用于其他变体。
- L2：上腰段，上方接近肋骨/膈肌影；终板倾角通常处在腰椎过渡区，必须逐帧观察。与 L3 大小协调，注意不要整体上移到 L2–L3 椎间盘带。
- L1：最难之一，位于肺底/肋骨重叠处；上方是 T12（带肋骨）而非 L1。先确认 L1 与 L2 相邻、再验证 T12 不计入。上终板可能被肋骨/膈肌掩盖，仅凭模糊边缘不要强行给出高置信坐标；可换 raw/t8/denoise 视图、局部放大或 endplate_points，再决定微调或弃权。
- 相邻关系检查：确认每节轮廓中心连成平滑曲线、间距合理、相邻轮廓不过度重叠；但几何连贯不能替代对每节皮质的视觉核对。

4. 候选输入方式（每候选只选一种，不要混用）
A. 标准参数：{vertebra, cx, cy, lam, phi_deg, sign?, template_version?, template_source?}
   可用 endplate_angle_deg 代替 phi_deg（绝对值；不能与 phi_deg 同时给）。
B. bbox：{vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?, sign?, template_version?, template_source?}
   cx/cy=bbox 中心；phi=wrap(endplate_angle_deg - template.endplate.angle_deg)（省略时 0）；旋转模板外接框按最小二乘拟合 lam，钳位 [0.15,8.0]。bbox 须 x1>x0,y1>y0。
C. quad：{vertebra, quad:[[x,y]×4], endplate_angle_deg?, ...}，顺序 [上-前, 上-后, 下-后, 下-前]；上下边估计终板方向，端板对齐框拟合 lam。
D. 上终板两端点（角度/尺度精修推荐）：{vertebra, endplate_points:[[x1,y1],[x2,y2]], template_version?, template_source?}
   两点是目标椎体上终板可见的左右两端（顺序可反）；服务端由弦长求 lam、直线角差求 phi，并由模板质心相对弦中点偏移反推 cx/cy。render_vertebra(focus_endplate=True, grid_step=10) 用橙色上终板线 + A/B 端点放大检查。
E. 相对微调：adjust_candidate(candidate, dx, dy, scale_factor, rotate_deg) 返回新候选与 deltas，不写盘；保留模板/来源/sign。
- 多模板变体时必须显式 template_version 和 template_source；否则工具报错列出可用变体。
- 单条 save_draft 与批量 save_drafts 都支持 standard / bbox / quad / endplate_points；不要混用同一候选里的多种几何输入。
- 解析后的 cx/cy/lam/phi/angle/input_mode/lam_clamped 会回显在渲染和保存结果中；保存与渲染使用解析后的同一组参数。

5. 多轮流程（建议按阶段执行）
阶段 0：上下文与模板
- 调用 get_annotation_guide 获取本指南；get_frame_context 看图像尺寸/模板/（非盲时）已有标注；list_templates / render_template / render_template_atlas 选模板版本和了解形态。盲测传 include_annotations=False。
阶段 1：先建立 S1→L1 层级与曲线（不要先抠轮廓）
- 用 render_frame(..., grid=True) 看整帧增强图；低剂量可对比 temporal_window=8（降噪但可能模糊细终板）与 temporal_window=0/3–5（保细节）；denoise 可开关对比。
- 提出 S1、L5、L4、L3、L2、L1 中心点，用 render_landmarks 画出并检查：S1 在 L5 下方、L5 紧邻 S1、五节腰椎完整、没有 T12 误计导致整体错位、中心沿弯曲链。render_landmarks 只验证点顺序，不验证点是否落在椎体主体内；必须继续用局部图确认每个点确实在目标椎体内。
- 发现层级问题先改层级/锚点并重渲染；层级未定时不要开始精修轮廓，更不要保存。
阶段 2：给每节初值
- 可用 bbox/quad/endplate_points 或粗略 cx/cy/lam/phi；已有可靠种子时 propose_chain_from_seed(s) 给出粗链初值（仅几何先验，不能照抄）。
- 用 render_frame(candidates=..., auto_crop=True) 看整链覆盖；逐节用 render_vertebra(zoom=3, grid_step=10–25) 看单椎体工作台。
阶段 3：逐节“观察→微调→重渲染”
- 每次看最新渲染后，先说出具体可见依据（例如“轮廓前缘比皮质短 15px”“上终板线比亮线平，右端低 6px”“质心偏到椎间盘带”），再做一次小幅 adjust_candidate（dx/dy 数像素、scale_factor 约 0.95–1.05、rotate_deg 约 2–5）或修正 bbox/端点。
- 微调后必须重新渲染同一椎体并重新看图比较；不要凭计算连续改多轮而不看反馈。
- render_candidate_sweep 只用于生成角度/尺度假设供视觉比较，不是自动验收；edge_score 在该低剂量数据上区分度弱，只作附注，不能单独作为接受门槛。
- track_from_previous 只是初值：检查 trusted/low_confidence/untracked/warnings；trusted=true 也要看图核对，low_confidence/trusted=false 必须重查，untracked 不能保存。
阶段 4：继续 / 停止 / 弃权
- 继续（CONTINUE）：最新图显示明确、可用图像证据描述的方向性误差，且下一小步能改善时继续；若连续两轮同向调整无改善，停止微调，重查层级、模板变体、视图或可见性，不要无限循环。
- 停止并保存（SAVE DRAFT）：轮廓完整覆盖该椎体主体四周皮质；上下终板贴合皮质/终板线；质心在主体内；相邻椎体大小、间距、顺序和弯曲链合理；上终板方向/端点与可见线一致；模板版本/来源正确；并且你确实看过最新渲染图。然后 save_draft/save_drafts 保存 draft。
- 弃权（ABSTAIN）：确实出视野/遮挡/模糊/终板不可见/模板失败时用 mark_missing 并给准确 reason（out_of_view/occluded/blurred/endplate_not_visible/template_fail/other）；证据不足但不确定是否应缺失时，明确报告 unsure/needs_review，不保存该椎体，不要为了凑齐 6 节编造坐标。缺失/草稿也需人工确认。
- 注：S1 在部分帧仅作层级锚点时，若其自身不可见也按证据标明，不要假设它自动正确。

6. 逐轮检查清单（每次保存前）
[ ] 层级：S1 锚定、L5-S1 相邻、L1–L5 计数正确、T12/肋骨未误算。
[ ] 主体：轮廓在椎体主体上，未包含椎间盘/椎间孔/椎弓根/棘突/软组织。
[ ] 边界：前/后/上/下缘贴合皮质；终板线在上终板亮线/暗带界面而非暗带中央。
[ ] 中心与尺度：质心在主体内合理位置；lam 与相邻节段和模板变体一致；bbox 覆盖完整皮质而不只是亮核。
[ ] 曲线：相邻质心沿平滑弯曲链、间距合理、未与邻节严重重叠。
[ ] 角度：angle_deg 为绝对终板角、phi 相对模板；与当前帧可见终板一致（不照搬其他帧/atlas 角度）。
[ ] 反馈：本轮做过渲染并看过最新图；必要时对比 raw/t8/denoise；未用 edge_score 或 sweep 单独宣称通过。
[ ] 安全：仅写 draft；模板 version/source 保留；未未授权 overwrite_confirmed。

7. 工具速查
- 观察：get_frame_context, list_templates, render_template, render_template_atlas, render_grid, render_frame, render_vertebra, render_landmarks
- 候选：bbox / quad / endplate_points / 标准参数；adjust_candidate；render_candidate_sweep（假设对比）
- 初值：propose_chain_from_seed / propose_chain_from_seeds；track_from_previous（均需视觉核对）
- 写入：save_draft / save_drafts（仅 draft）, mark_missing（缺失草稿）
- 质检：get_qc_issues；盲测时所有观察工具传 show_existing=False / include_annotations=False，且不要读取任何 GT 文件。
"""



def get_annotation_guide() -> str:
    """Return the complete visual annotation guide/checklist as plain text."""
    return ANNOTATION_GUIDE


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
