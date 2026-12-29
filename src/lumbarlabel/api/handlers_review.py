"""QC, review queue, export and repeatability read/delete endpoints."""
from __future__ import annotations

import io
from pathlib import Path
import shutil
import tempfile
from typing import Any
import zipfile

from PIL import Image

from ..core import export as core_export
from ..core import mcp_ops
from ..core.models import FrameAnnotation, VERTEBRAE, frame_status
from ..core.qc import scan_subject_qc
from ..core.repeatability import aggregate_repeatability, compare_frames
from ..core.session import Session
from ..core.store import SubjectStore, scan_subject
from .common import (
    ApiError,
    _parse_repeat,
    _query_bool,
    _query_int,
    _query_value,
)

def _qc_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=False, default=None)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    limit = _query_int(query, "limit", default=1000)
    if limit is None:
        limit = 1000
    if int(limit) < 1 or int(limit) > 5000:
        raise ApiError(
            400,
            "query parameter 'limit' must be between 1 and 5000",
            f"got limit={limit}",
        )
    limit = int(limit)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    issues = scan_subject_qc(root, series=series, repeat=repeat)
    total = len(issues)
    page = issues[:limit]
    return {
        "subject": root.name,
        "count": total,
        "total": total,
        "truncated": total > len(page),
        "issues": [issue.to_dict() for issue in page],
    }


def _review_queue_item_records(
    root: Path, store: SubjectStore, series, image: Path, repeat: str | None
) -> list[dict[str, Any]]:
    if repeat is not None:
        if not store.repeat_path(image, repeat).exists():
            return []
        frame = store.load_repeat(image, repeat)
    else:
        if not store.is_annotated(image):
            return []
        frame = store.load_frame(image)
    frame_items: list[dict[str, Any]] = []
    vertebra_keys = sorted(
        set(frame.vertebrae) | set(frame.missing),
        key=lambda v: (
            VERTEBRAE.index(v) if v in VERTEBRAE else len(VERTEBRAE),
            v,
        ),
    )
    for vertebra in vertebra_keys:
        measurement = frame.vertebrae.get(vertebra)
        if measurement is not None and measurement.review_state == "draft":
            source = str(measurement.source or "")
            is_ai = source.lower().startswith("llm")
            lam = (
                float(measurement.transform.lam)
                if measurement.transform is not None
                else 1.0
            )
            frame_items.append(
                {
                    "subject": root.name,
                    "record_type": "measurement",
                    "series": series.name,
                    "frame": image.name,
                    "vertebra": vertebra,
                    "source": measurement.source,
                    "ai": is_ai,
                    "review_state": measurement.review_state,
                    "angle_deg": float(measurement.angle_deg),
                    "lam": lam,
                    "centroid": [
                        float(measurement.centroid[0]),
                        float(measurement.centroid[1]),
                    ],
                    "edge_score": measurement.edge_score,
                    "template_version": int(measurement.template_version),
                    "template_source": measurement.template_source,
                }
            )
        record = frame.missing.get(vertebra)
        if record is not None and record.review_state == "draft":
            source = str(record.source or "")
            is_ai = source.lower().startswith("llm")
            frame_items.append(
                {
                    "subject": root.name,
                    "record_type": "missing",
                    "series": series.name,
                    "frame": image.name,
                    "vertebra": vertebra,
                    "source": record.source,
                    "ai": is_ai,
                    "review_state": record.review_state,
                    "missing_reason": record.reason,
                    "note": record.note,
                }
            )
    return frame_items


def _review_queue_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=False, default=None)
    series_filter = _query_value(query, "series", required=False, default=None)
    kind_filter = (_query_value(query, "kind", required=False, default=None) or "all").strip().lower()
    if kind_filter not in {"all", "ai", "manual", "missing"}:
        raise ApiError(
            400,
            "query parameter 'kind' must be one of: all, ai, manual, missing",
            f"got kind={kind_filter!r}",
        )
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    if repeat is not None and not subject:
        raise ApiError(
            400,
            "query parameter 'repeat' requires 'subject'",
            "repeat scope is per-subject; pass subject together with repeat",
        )
    limit = _query_int(query, "limit", default=500)
    if limit is None:
        limit = 500
    if int(limit) < 1 or int(limit) > 2000:
        raise ApiError(
            400,
            "query parameter 'limit' must be between 1 and 2000",
            f"got limit={limit}",
        )
    offset = _query_int(query, "offset", default=0)
    if offset is None:
        offset = 0
    if int(offset) < 0:
        raise ApiError(
            400,
            "query parameter 'offset' must be >= 0",
            f"got offset={offset}",
        )
    limit = int(limit)
    offset = int(offset)

    if subject:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        roots = [root]
        response_subject: str | None = root.name
    else:
        data_root = Path(state.data_root)
        resolved_root = data_root.resolve() if data_root.is_dir() else None
        roots = []
        if resolved_root is not None:
            for child in sorted(data_root.iterdir(), key=lambda p: p.name):
                if not child.is_dir() or child.name.startswith("."):
                    continue
                try:
                    resolved_child = child.resolve()
                except OSError:
                    continue
                # Never walk into junctions/symlinks outside the data root.
                if resolved_child.parent != resolved_root:
                    continue
                roots.append(resolved_child)
        response_subject = None

    all_items: list[dict[str, Any]] = []
    for root in roots:
        series_list = scan_subject(root)
        if not series_list:
            continue
        store = SubjectStore(root)
        for series in series_list:
            for image in series.images:
                frame_items = _review_queue_item_records(
                    root, store, series, image, repeat
                )
                if frame_items:
                    all_items.extend(frame_items)

    if series_filter:
        filtered_items = [
            item for item in all_items if item["series"] == series_filter
        ]
    else:
        filtered_items = all_items
    counts = {
        "all": len(filtered_items),
        "ai_drafts": sum(1 for item in filtered_items if item["ai"]),
        "manual_drafts": sum(1 for item in filtered_items if not item["ai"]),
        "missing_drafts": sum(
            1 for item in filtered_items if item["record_type"] == "missing"
        ),
        "frames": len(
            {
                (item["subject"], item["series"], item["frame"])
                for item in filtered_items
            }
        ),
    }
    if kind_filter == "ai":
        type_items = [item for item in filtered_items if item["ai"]]
    elif kind_filter == "manual":
        type_items = [item for item in filtered_items if not item["ai"]]
    elif kind_filter == "missing":
        type_items = [
            item for item in filtered_items if item["record_type"] == "missing"
        ]
    else:
        type_items = filtered_items
    total = len(type_items)
    page = type_items[offset : offset + limit]
    return {
        "subject": response_subject,
        "count": len(page),
        "offset": offset,
        "total": total,
        "truncated": offset + len(page) < total,
        "counts": counts,
        "items": page,
    }


def _export_summary_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    session = Session(root)
    frame_counts = {
        "total": 0,
        "confirmed": 0,
        "partial": 0,
        "draft": 0,
        "none": 0,
        "with_drafts": 0,
        "with_ai_drafts": 0,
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
    for series in scan_subject(root):
        for image in series.images:
            frame_counts["total"] += 1
            if not session.store.is_annotated(image):
                frame_counts["none"] += 1
                continue
            frame = session.store.load_frame(image)
            status = frame_status(frame)
            frame_counts[status] += 1
            has_draft = False
            has_ai_draft = False
            for measurement in frame.vertebrae.values():
                measurement_counts["total"] += 1
                is_ai = str(measurement.source or "").lower().startswith("llm")
                if measurement.review_state == "draft":
                    measurement_counts["draft"] += 1
                    has_draft = True
                    if is_ai:
                        measurement_counts["ai_drafts"] += 1
                        has_ai_draft = True
                else:
                    measurement_counts["confirmed"] += 1
            for record in frame.missing.values():
                missing_counts["total"] += 1
                is_ai = str(record.source or "").lower().startswith("llm")
                if record.review_state == "draft":
                    missing_counts["draft"] += 1
                    has_draft = True
                    if is_ai:
                        missing_counts["ai_drafts"] += 1
                        has_ai_draft = True
                else:
                    missing_counts["confirmed"] += 1
            if has_draft:
                frame_counts["with_drafts"] += 1
            if has_ai_draft:
                frame_counts["with_ai_drafts"] += 1
    return {
        "subject": root.name,
        "frames": frame_counts,
        "measurements": measurement_counts,
        "missing": missing_counts,
        "drafts_total": measurement_counts["draft"] + missing_counts["draft"],
        "ai_drafts_total": (
            measurement_counts["ai_drafts"] + missing_counts["ai_drafts"]
        ),
    }


def _export_response(
    state: ApiState, query: dict[str, list[str]]
) -> tuple[bytes, str]:
    subject = _query_value(query, "subject", required=True)
    format_name = _query_value(
        query, "format", required=False, default="all"
    )
    if format_name not in {"csv", "labelme", "branches", "all"}:
        raise ApiError(
            400,
            f"invalid format: {format_name!r}",
            "available: csv, labelme, branches, all",
        )
    confirmed_only = bool(
        _query_bool(query, "confirmed_only", default=False)
    )
    root = mcp_ops.resolve_subject(subject, state.data_root)
    temp_parent = Path(tempfile.mkdtemp(prefix="lumbarlabel_export_"))
    try:
        out_dir = temp_parent / "export"
        out_dir.mkdir(parents=True, exist_ok=True)
        if format_name == "csv":
            core_export.export_csv(
                root, out_dir, confirmed_only=confirmed_only
            )
        elif format_name == "labelme":
            core_export.export_labelme(
                root, out_dir, confirmed_only=confirmed_only
            )
        elif format_name == "branches":
            core_export.export_branch_csv(
                root, out_dir, confirmed_only=confirmed_only
            )
        else:
            core_export.export_all(
                root, out_dir, confirmed_only=confirmed_only
            )
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(out_dir.rglob("*")):
                if path.is_file():
                    archive.write(
                        path, path.relative_to(out_dir).as_posix()
                    )
        return buffer.getvalue(), f"{root.name}_export.zip"
    finally:
        shutil.rmtree(temp_parent, ignore_errors=True)


def _repeats_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    return {
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "repeat_ids": session.store.list_subject_repeats(),
    }


def _repeat_compare_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=True),
        "query parameter 'repeat'",
    )
    assert repeat is not None
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    subject_repeat_ids = session.store.list_subject_repeats()
    if repeat not in subject_repeat_ids:
        raise ApiError(
            404,
            f"repeat not found: {repeat}",
            f"available repeat_ids: {subject_repeat_ids}",
        )
    with Image.open(image_path) as image:
        width, height = image.size
    primary = session.store.load_frame(image_path, width, height)
    repeat_path = session.store.repeat_path(image_path, repeat)
    repeated = (
        session.store.load_repeat(image_path, repeat, width, height)
        if repeat_path.exists()
        else FrameAnnotation(
            image=session.store.rel(image_path),
            width=width,
            height=height,
        )
    )
    return compare_frames(primary, repeated)


def _repeat_aggregate_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    return aggregate_repeatability(root)
