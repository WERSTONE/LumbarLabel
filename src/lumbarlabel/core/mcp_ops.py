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
    rows = []
    for image in entry.images[int(offset):]:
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
        "next_annotated_frames": following,
        "templates": list_templates(str(root), data_root=str(root.parent))["templates"],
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
    if candidates is not None:
        if isinstance(candidates, dict):
            candidates = [candidates]
        for index, candidate in enumerate(candidates):
            if not isinstance(candidate, dict):
                raise ValueError(f"candidate {index} must be an object")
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
            cx, cy, lam, phi = _normalize_transform(
                candidate["cx"],
                candidate["cy"],
                candidate["lam"],
                candidate["phi_deg"],
                context=f"candidate {index} ({vertebra})",
            )
            sign = _normalize_sign(
                candidate.get("sign"),
                template.endplate.sign,
                context=f"candidate {index} ({vertebra})",
            )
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
                )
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
    for level, record in annotation.missing.items():
        state = record.review_state
        if str(record.source).lower().startswith("llm"):
            state += " ai"
        missing_notes.append(f"missing {level}: {record.reason} [{state}]")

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
        notes=missing_notes,
    )
    meta.update(
        {
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "frame_stem": image_path.stem,
            "frame_status": frame_status(annotation),
            "crop_source": crop_source,
            "missing": {
                level: record.to_dict() for level, record in annotation.missing.items()
            },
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
) -> Measurement:
    template = _pick_template(session, vertebra, template_version, template_source)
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
    cx: float,
    cy: float,
    lam: float,
    phi_deg: float,
    *,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    source: str = "llm",
    overwrite_confirmed: bool = False,
    data_root: str | None = None,
) -> dict:
    result = save_drafts(
        subject,
        series,
        frame,
        [
            {
                "vertebra": vertebra,
                "cx": cx,
                "cy": cy,
                "lam": lam,
                "phi_deg": phi_deg,
                "sign": sign,
                "template_version": template_version,
                "template_source": template_source,
            }
        ],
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
        for key in ("cx", "cy", "lam", "phi_deg"):
            if key not in candidate:
                raise ValueError(f"candidate {index} missing field {key!r}")
        normalized.append(candidate)
    _raise_on_conflicts(annotation, list(seen), overwrite_confirmed)
    gray = load_gray(image_path)

    prepared: list[tuple[str, Measurement]] = []
    for index, candidate in enumerate(normalized):
        vertebra = str(candidate["vertebra"])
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
            source=str(source),
            gray=gray,
            context=f"candidate {index} ({vertebra})",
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
