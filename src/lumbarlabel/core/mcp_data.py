"""Data-root, subject/series/frame resolution, template lookup and context queries."""
from __future__ import annotations

import os
from pathlib import Path

from PIL import Image

from .app_settings import read_data_root_setting
from .models import (
    Measurement,
    Template,
    VERTEBRAE,
    frame_status,
)
from .qc import scan_subject_qc
from .session import Session
from .store import SubjectStore, normalize_repeat_id, scan_subject

def default_data_root() -> Path:
    raw = os.environ.get("LUMBARLABEL_DATA_ROOT")
    if raw:
        return Path(raw).expanduser()
    persisted = read_data_root_setting()
    if persisted is not None:
        return persisted
    return Path.home() / "Documents" / "LumbarLabel"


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
    if candidate == root:
        raise ValueError(
            "subject must be a subject folder inside the data root, not the data root itself"
        )
    if not allow_any:
        try:
            candidate.relative_to(root)
        except ValueError as exc:
            raise ValueError(
                f"subject must be inside data root {root}: {candidate}; "
                "set LUMBARLABEL_ALLOW_ANY_PATH=1 to allow other paths"
            ) from exc
        if candidate.parent != root:
            raise ValueError(
                f"subject must be a direct child folder of data root {root}: {candidate}"
            )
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
    root_resolved = root.resolve()
    for child in sorted(root.iterdir()):
        if not child.is_dir() or child.name.startswith("."):
            continue
        try:
            resolved_child = child.resolve()
        except OSError:
            continue
        # Reject symlinks/junctions that escape the data root.
        if resolved_child.parent != root_resolved:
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
    repeat_id = normalize_repeat_id(repeat, label="repeat")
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
    repeat: str | None = None,
) -> dict:
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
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
            "repeat": repeat_id,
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
    if repeat_id is not None:
        annotation = session.open_repeat(
            image_path, repeat_id, width, height
        )
    else:
        annotation = session.open_image(image_path, width, height)
    store = session.store
    index = entry.images.index(image_path)

    def _annotated_neighbors(indices) -> list[dict]:
        rows = []
        for neighbor_index in indices:
            neighbor_image = entry.images[neighbor_index]
            if repeat_id is not None:
                neighbor_frame = store.load_repeat(
                    neighbor_image, repeat_id, width, height
                )
            else:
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
        "repeat": repeat_id,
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


def get_qc_issues(
    subject: str,
    *,
    data_root: str | None = None,
    limit: int = 100,
    repeat: str | None = None,
    series: str | None = None,
) -> dict:
    root = resolve_subject(subject, data_root)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    issues = scan_subject_qc(root, series=series, repeat=repeat_id)
    total = len(issues)
    page = issues[: max(1, int(limit))]
    return {
        "subject": root.name,
        "repeat": repeat_id,
        "count": total,
        "total": total,
        "truncated": total > len(page),
        "issues": [issue.to_dict() for issue in page],
    }
