"""Dataset export: training CSV and LabelMe-style polygon JSON.

Pure Python (no Qt), so the same routines can be used from the CLI and tests.
"""
from __future__ import annotations

import csv
import json
import math
import re
from pathlib import Path

from . import geometry
from .models import FrameAnnotation, Measurement, MissingRecord, frame_status
from .series import alpha_for_frame, branch_u
from .store import SubjectStore, scan_subject

CSV_FIELDS = [
    "subject",
    "series",
    "image",
    "frame_index",
    "vertebra",
    "record_type",
    "x_px",
    "y_px",
    "angle_deg",
    "sign",
    "directed_angle_deg",
    "direction_x",
    "direction_y",
    "area_px2",
    "linear_size_px",
    "lambda",
    "scale_percent",
    "phi_deg",
    "area_ratio",
    "template_area_px2",
    "template_linear_size_px",
    "position_status",
    "direction_status",
    "missing_reason",
    "missing_note",
    "review_state",
    "frame_status",
    "edge_score",
    "source",
    "template_version",
    "template_source",
]

VERTEBRAE = ["L1", "L2", "L3", "L4", "L5", "S1"]


def _subject_name(root: Path) -> str:
    return Path(root).name


def _frame_index(image: Path, fallback: int | None = None) -> str:
    match = re.search(r"(?:^|_)f(\d+)$", image.stem)
    if match:
        return match.group(1)
    if fallback is not None:
        return str(int(fallback))
    return ""


def _resolve_scope_frame(series, value: str) -> int:
    raw = str(value)
    if not raw:
        raise ValueError("frame_start/frame_end must not be empty")
    for index, image in enumerate(series.images):
        if image.name == raw:
            return index
    base = Path(raw).name
    if base != raw:
        for index, image in enumerate(series.images):
            if image.name == base:
                return index
    stem = Path(raw).stem
    matches = [
        index
        for index, image in enumerate(series.images)
        if image.stem == stem
    ]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        raise ValueError(
            f"ambiguous frame stem in series {series.name}: {raw!r}"
        )
    raise ValueError(f"frame not found in series {series.name}: {raw}")


def _scope_series(
    root: Path,
    *,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
):
    """Resolve export scope into ``(series, images, start_idx, end_idx)``."""
    entries = scan_subject(root)
    if series is None:
        if frame_start is not None or frame_end is not None:
            raise ValueError(
                "frame_start/frame_end require an explicit series"
            )
        return [
            (entry, list(entry.images), 0, len(entry.images) - 1)
            for entry in entries
        ]
    matched = [entry for entry in entries if entry.name == series]
    if not matched:
        available = ", ".join(entry.name for entry in entries) or "none"
        raise ValueError(
            f"series not found: {series}; available: {available}"
        )
    entry = matched[0]
    images = list(entry.images)
    start_index = (
        _resolve_scope_frame(entry, frame_start)
        if frame_start is not None
        else 0
    )
    end_index = (
        _resolve_scope_frame(entry, frame_end)
        if frame_end is not None
        else len(images) - 1
    )
    if start_index > end_index:
        raise ValueError(
            f"frame_start is after frame_end: {frame_start!r} > {frame_end!r}"
        )
    return [(entry, images[start_index : end_index + 1], start_index, end_index)]


def _filter_frame(frame: FrameAnnotation, confirmed_only: bool) -> FrameAnnotation:
    """Return a frame copy restricted to confirmed records when requested."""
    if not confirmed_only:
        return frame
    return FrameAnnotation(
        image=frame.image,
        width=frame.width,
        height=frame.height,
        vertebrae={
            key: value
            for key, value in frame.vertebrae.items()
            if value.review_state == "confirmed"
        },
        missing={
            key: value
            for key, value in frame.missing.items()
            if value.review_state == "confirmed"
        },
        updated_at=frame.updated_at,
    )


def _annotated_frames(
    root: Path,
    *,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
):
    store = SubjectStore(root)
    scoped = _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    for series_entry, images, start_index, _end_index in scoped:
        for offset, image in enumerate(images):
            frame = _filter_frame(store.load_frame(image, 0, 0), confirmed_only)
            if frame.vertebrae or frame.missing:
                yield (
                    store,
                    series_entry,
                    image,
                    frame,
                    start_index + offset + 1,
                )


def _measurement_row(
    subject: str,
    series: str,
    image: Path,
    frame: FrameAnnotation,
    vertebra: str,
    m: Measurement,
    *,
    fallback_index: int | None = None,
) -> dict:
    transform = m.transform
    direction_measured = m.direction_status == "measured"
    lam = transform.lam if transform is not None else 1.0
    template_area = float(m.template_area_px2)
    if template_area <= 0:
        template_area = float(m.area_px2) / (lam * lam) if lam else float(m.area_px2)
    template_linear = float(m.template_linear_size_px) or math.sqrt(
        max(template_area, 0.0)
    )
    direction = m.direction_unit
    return {
        "subject": subject,
        "series": series,
        "image": image.name,
        "frame_index": _frame_index(image, fallback_index),
        "vertebra": vertebra,
        "record_type": "measurement",
        "x_px": f"{m.centroid[0]:.4f}",
        "y_px": f"{m.centroid[1]:.4f}",
        "angle_deg": f"{m.angle_deg:.6f}" if direction_measured else "",
        "sign": m.sign if direction_measured else "",
        "directed_angle_deg": f"{m.directed_angle_deg:.6f}" if direction_measured else "",
        "direction_x": f"{direction[0]:.8f}" if direction_measured else "",
        "direction_y": f"{direction[1]:.8f}" if direction_measured else "",
        "area_px2": f"{m.area_px2:.4f}",
        "linear_size_px": f"{m.linear_size_px:.4f}",
        "lambda": f"{lam:.6f}",
        "scale_percent": f"{lam * 100.0:.4f}",
        "phi_deg": f"{transform.phi_deg:.6f}" if transform is not None else "",
        "area_ratio": f"{m.area_ratio:.6f}",
        "template_area_px2": f"{template_area:.4f}",
        "template_linear_size_px": f"{template_linear:.4f}",
        "position_status": m.position_status,
        "direction_status": m.direction_status,
        "missing_reason": m.missing_reason or "",
        "missing_note": m.missing_note or "",
        "review_state": m.review_state,
        "frame_status": frame_status(frame),
        "edge_score": (
            f"{m.edge_score:.6f}" if m.edge_score is not None else ""
        ),
        "source": m.source,
        "template_version": m.template_version,
        "template_source": m.template_source,
    }


def _missing_row(
    subject: str,
    series: str,
    image: Path,
    frame: FrameAnnotation,
    vertebra: str,
    record: MissingRecord,
    *,
    fallback_index: int | None = None,
) -> dict:
    return {
        "subject": subject,
        "series": series,
        "image": image.name,
        "frame_index": _frame_index(image, fallback_index),
        "vertebra": vertebra,
        "record_type": "missing",
        "x_px": "",
        "y_px": "",
        "angle_deg": "",
        "sign": "",
        "directed_angle_deg": "",
        "direction_x": "",
        "direction_y": "",
        "area_px2": "",
        "linear_size_px": "",
        "lambda": "",
        "scale_percent": "",
        "phi_deg": "",
        "area_ratio": "",
        "template_area_px2": "",
        "template_linear_size_px": "",
        "position_status": record.position,
        "direction_status": record.direction,
        "missing_reason": record.reason,
        "missing_note": record.note,
        "review_state": record.review_state,
        "frame_status": frame_status(frame),
        "edge_score": "",
        "source": record.source,
        "template_version": "",
        "template_source": "",
    }


def export_csv(
    root: Path,
    out_dir: Path,
    *,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> tuple[Path, int]:
    root = Path(root)
    out_dir = Path(out_dir)
    _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    path = out_dir / "annotations.csv"
    subject = _subject_name(root)
    count = 0
    with open(path, "w", encoding="utf-8-sig", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=CSV_FIELDS)
        writer.writeheader()
        for _, series_entry, image, frame, index in _annotated_frames(
            root,
            confirmed_only=confirmed_only,
            series=series,
            frame_start=frame_start,
            frame_end=frame_end,
        ):
            for vertebra in VERTEBRAE:
                measurement = frame.vertebrae.get(vertebra)
                if measurement is not None:
                    writer.writerow(
                        _measurement_row(
                            subject,
                            series_entry.name,
                            image,
                            frame,
                            vertebra,
                            measurement,
                            fallback_index=index,
                        )
                    )
                    count += 1
                    continue
                record = frame.missing.get(vertebra)
                if record is not None:
                    writer.writerow(
                        _missing_row(
                            subject,
                            series_entry.name,
                            image,
                            frame,
                            vertebra,
                            record,
                            fallback_index=index,
                        )
                    )
                    count += 1
    return path, count


def _axis_points(measurement: Measurement) -> list[list[float]]:
    length = max(0.4 * math.sqrt(max(measurement.area_px2, 1.0)), 12.0)
    center = measurement.centroid
    angle = geometry.directed_angle_deg(measurement.angle_deg, measurement.sign)
    u = geometry.unit_vector(angle)
    half = length / 2.0
    return [
        [center[0] - u[0] * half, center[1] - u[1] * half],
        [center[0] + u[0] * half, center[1] + u[1] * half],
    ]


def _labelme_filename(series_entry, image: Path) -> str:
    stem_key = image.stem.casefold()
    stem_count = sum(
        1
        for item in series_entry.images
        if item.stem.casefold() == stem_key
    )
    if stem_count > 1:
        return f"{image.name}.json"
    return f"{image.stem}.json"


def export_labelme(
    root: Path,
    out_dir: Path,
    *,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> tuple[Path, int]:
    """Polygon + direction-axis JSON for viewing/QC.

    LabelMe's four-edge schema is not reproduced because the template only
    stores the fitted upper endplate line, not ant/post/inf edges; the training
    table CSV is the authoritative export.
    """
    root = Path(root)
    _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    labelme_dir = Path(out_dir) / "labelme"
    labelme_dir.mkdir(parents=True, exist_ok=True)
    count = 0
    for store, series_entry, image, frame, _index in _annotated_frames(
        root,
        confirmed_only=confirmed_only,
        series=series,
        frame_start=frame_start,
        frame_end=frame_end,
    ):
        series_dir = labelme_dir / re.sub(r'[<>:"/\\|?*]', "_", series_entry.name)
        series_dir.mkdir(parents=True, exist_ok=True)
        shapes = []
        flags = {}
        missing = {}
        measurements_meta = {}
        for index, vertebra in enumerate(VERTEBRAE):
            measurement = frame.vertebrae.get(vertebra)
            if measurement is not None:
                measurements_meta[vertebra] = {
                    "centroid": [round(float(v), 4) for v in measurement.centroid],
                    "angle_deg": round(float(measurement.angle_deg), 6),
                    "sign": int(measurement.sign),
                    "directed_angle_deg": round(measurement.directed_angle_deg, 6),
                    "direction_unit": [round(v, 8) for v in measurement.direction_unit],
                    "area_px2": round(float(measurement.area_px2), 4),
                    "linear_size_px": round(measurement.linear_size_px, 4),
                    "lambda": (
                        round(float(measurement.transform.lam), 6)
                        if measurement.transform is not None
                        else 1.0
                    ),
                    "scale_percent": round(measurement.scale_percent, 4),
                    "area_ratio": round(measurement.area_ratio, 6),
                    "position_status": measurement.position_status,
                    "direction_status": measurement.direction_status,
                    "review_state": measurement.review_state,
                    "template_source": measurement.template_source,
                    "edge_score": measurement.edge_score,
                }
                description = (
                    f"position={measurement.position_status};"
                    f"direction={measurement.direction_status};"
                    f"angle_deg={measurement.angle_deg:.4f};"
                    f"sign={measurement.sign};"
                    f"review={measurement.review_state};"
                    f"lambda={measurement.transform.lam if measurement.transform else ''}"
                )
                shapes.append(
                    {
                        "label": vertebra,
                        "points": [[float(x), float(y)] for x, y in measurement.contour],
                        "group_id": index + 1,
                        "description": description,
                        "shape_type": "polygon",
                        "flags": {},
                        "mask": None,
                    }
                )
                if measurement.direction_status == "measured":
                    shapes.append(
                        {
                            "label": f"{vertebra}_axis",
                            "points": _axis_points(measurement),
                            "group_id": index + 1,
                            "description": f"sign={measurement.sign}",
                            "shape_type": "linestrip",
                            "flags": {},
                            "mask": None,
                        }
                    )
                continue
            record = frame.missing.get(vertebra)
            if record is not None:
                flags[f"missing_{vertebra}"] = True
                missing[vertebra] = {
                    "position": record.position,
                    "direction": record.direction,
                    "reason": record.reason,
                    "note": record.note,
                    "review_state": record.review_state,
                    "source": record.source,
                }
        document = {
            "version": "5.0.1",
            "flags": flags,
            "shapes": shapes,
            "imagePath": store.rel(image),
            "imageData": None,
            "imageHeight": frame.height,
            "imageWidth": frame.width,
            "lumbarlabel": {
                "schema": "lumbarlabel/labelme-export/1",
                "spec_version": "measure-v3",
                "frame_status": frame_status(frame),
                "missing": missing,
                "measurements": measurements_meta,
            },
        }
        (series_dir / _labelme_filename(series_entry, image)).write_text(
            json.dumps(document, ensure_ascii=False, indent=2), encoding="utf-8"
        )
        count += 1
    return labelme_dir, count


BRANCH_FIELDS = [
    "series",
    "action",
    "phase",
    "start",
    "end",
    "frames",
    "alpha_start",
    "alpha_end",
    "status",
]
BRANCH_U_FIELDS = [
    "series",
    "frame",
    "branch_action",
    "branch_phase",
    "branch_start",
    "branch_end",
    "alpha",
    "u",
    "status",
]


def export_branch_csv(
    root: Path,
    out_dir: Path,
    *,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> tuple[Path, Path, int]:
    """Write branch definitions and per-frame u values (no recomputation downstream)."""
    root = Path(root)
    out_dir = Path(out_dir)
    scoped = _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    store = SubjectStore(root)
    metas = store.load_series_meta()
    branch_rows = []
    u_rows = []
    for series_entry, _scoped_images, scope_start, scope_end in scoped:
        meta = metas.get(series_entry.name)
        if meta is None or not meta.branches:
            continue
        frames = {
            image.stem: _filter_frame(store.load_frame(image, 0, 0), confirmed_only)
            for image in series_entry.images
        }
        order = {
            image.stem: index for index, image in enumerate(series_entry.images)
        }
        for branch in meta.branches:
            start_index = order.get(branch.start)
            end_index = order.get(branch.end)
            if start_index is None or end_index is None:
                continue
            low, high = (
                (start_index, end_index)
                if start_index <= end_index
                else (end_index, start_index)
            )
            if low < scope_start or high > scope_end:
                continue
            if end_index < start_index:
                start_index, end_index = end_index, start_index
            start_frame = frames.get(branch.start)
            end_frame = frames.get(branch.end)
            alpha_start = alpha_for_frame(start_frame) if start_frame is not None else None
            alpha_end = alpha_for_frame(end_frame) if end_frame is not None else None
            valid = alpha_start is not None and alpha_end is not None
            if not valid:
                branch_status = "missing_L1_S1_direction"
            elif abs(float(alpha_end) - float(alpha_start)) < 1e-9:
                branch_status = "unavailable"
            else:
                branch_status = "ok"
            branch_rows.append(
                {
                    "series": series_entry.name,
                    "action": branch.action,
                    "phase": branch.phase,
                    "start": branch.start,
                    "end": branch.end,
                    "frames": end_index - start_index + 1,
                    "alpha_start": "" if alpha_start is None else f"{alpha_start:.6f}",
                    "alpha_end": "" if alpha_end is None else f"{alpha_end:.6f}",
                    "status": branch_status,
                }
            )
            for image in series_entry.images[start_index:end_index + 1]:
                frame = frames[image.stem]
                alpha = alpha_for_frame(frame)
                u = branch_u(alpha, alpha_start, alpha_end)
                u_rows.append(
                    {
                        "series": series_entry.name,
                        "frame": image.stem,
                        "branch_action": branch.action,
                        "branch_phase": branch.phase,
                        "branch_start": branch.start,
                        "branch_end": branch.end,
                        "alpha": "" if alpha is None else f"{alpha:.6f}",
                        "u": "" if u is None else f"{u:.6f}",
                        "status": "ok" if u is not None else "unavailable",
                    }
                )
    branch_path = out_dir / "branches.csv"
    u_path = out_dir / "branch_u.csv"
    with open(branch_path, "w", encoding="utf-8-sig", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=BRANCH_FIELDS)
        writer.writeheader()
        writer.writerows(branch_rows)
    with open(u_path, "w", encoding="utf-8-sig", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=BRANCH_U_FIELDS)
        writer.writeheader()
        writer.writerows(u_rows)
    return branch_path, u_path, len(branch_rows)


def _export_summary_stats(
    root: Path,
    *,
    confirmed_only: bool,
    branch_path: Path,
    branch_u_path: Path,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> dict:
    scoped = _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    store = SubjectStore(root)
    frame_counts = {
        "total": 0,
        "annotated": 0,
        "confirmed": 0,
        "partial": 0,
        "draft": 0,
        "none": 0,
    }
    measurement_counts = {
        "total": 0,
        "confirmed": 0,
        "draft": 0,
        "ai_drafts": 0,
    }
    missing_counts = {
        "total": 0,
        "confirmed": 0,
        "draft": 0,
        "ai_drafts": 0,
    }
    for _series_entry, scoped_images, _scope_start, _scope_end in scoped:
        for image in scoped_images:
            frame_counts["total"] += 1
            frame = _filter_frame(
                store.load_frame(image, 0, 0), confirmed_only
            )
            if not frame.vertebrae and not frame.missing:
                frame_counts["none"] += 1
                continue
            frame_counts["annotated"] += 1
            status = frame_status(frame)
            if status in frame_counts:
                frame_counts[status] += 1
            for measurement in frame.vertebrae.values():
                measurement_counts["total"] += 1
                if measurement.review_state == "draft":
                    measurement_counts["draft"] += 1
                    if str(measurement.source or "").lower().startswith("llm"):
                        measurement_counts["ai_drafts"] += 1
                else:
                    measurement_counts["confirmed"] += 1
            for record in frame.missing.values():
                missing_counts["total"] += 1
                if record.review_state == "draft":
                    missing_counts["draft"] += 1
                    if str(record.source or "").lower().startswith("llm"):
                        missing_counts["ai_drafts"] += 1
                else:
                    missing_counts["confirmed"] += 1
    branch_counts = {"total": 0}
    with open(branch_path, encoding="utf-8-sig", newline="") as handle:
        for row in csv.DictReader(handle):
            branch_counts["total"] += 1
            status = row.get("status") or "unknown"
            branch_counts[status] = branch_counts.get(status, 0) + 1
    with open(branch_u_path, encoding="utf-8-sig", newline="") as handle:
        branch_u_rows = sum(1 for _ in csv.DictReader(handle))
    branch_counts["u_rows"] = branch_u_rows
    return {
        "subject": root.name,
        "confirmed_only": bool(confirmed_only),
        "frames": frame_counts,
        "measurements": measurement_counts,
        "missing": missing_counts,
        "branches": branch_counts,
        "drafts_total": measurement_counts["draft"] + missing_counts["draft"],
        "ai_drafts_total": (
            measurement_counts["ai_drafts"] + missing_counts["ai_drafts"]
        ),
    }


def export_all(
    root: Path,
    out_dir: Path,
    *,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> dict:
    root = Path(root)
    out_dir = Path(out_dir)
    _scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    csv_path, rows = export_csv(
        root,
        out_dir,
        confirmed_only=confirmed_only,
        series=series,
        frame_start=frame_start,
        frame_end=frame_end,
    )
    labelme_dir, images = export_labelme(
        root,
        out_dir,
        confirmed_only=confirmed_only,
        series=series,
        frame_start=frame_start,
        frame_end=frame_end,
    )
    branch_path, u_path, branch_rows = export_branch_csv(
        root,
        out_dir,
        confirmed_only=confirmed_only,
        series=series,
        frame_start=frame_start,
        frame_end=frame_end,
    )
    summary = _export_summary_stats(
        root,
        confirmed_only=confirmed_only,
        branch_path=branch_path,
        branch_u_path=u_path,
        series=series,
        frame_start=frame_start,
        frame_end=frame_end,
    )
    summary_path = out_dir / "summary.json"
    summary_path.write_text(
        json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return {
        "csv": str(csv_path),
        "csv_rows": rows,
        "labelme_dir": str(labelme_dir),
        "labelme_images": images,
        "branches": str(branch_path),
        "branch_u": str(u_path),
        "branch_rows": branch_rows,
        "summary": str(summary_path),
        "summary_data": summary,
    }
