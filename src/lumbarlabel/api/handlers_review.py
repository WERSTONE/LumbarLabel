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
from ..core.models import VERTEBRAE, frame_status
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
    limit = _query_int(query, "limit", default=100)
    if limit is None:
        limit = 100
    if limit <= 0:
        raise ApiError(
            400, "query parameter 'limit' must be > 0", f"got {limit}"
        )
    root = mcp_ops.resolve_subject(subject, state.data_root)
    issues = scan_subject_qc(root)
    return {
        "subject": root.name,
        "count": len(issues),
        "issues": [issue.to_dict() for issue in issues[:limit]],
    }


def _review_queue_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    limit = _query_int(query, "limit", default=500)
    if limit is None:
        limit = 500
    if int(limit) < 1:
        raise ApiError(
            400,
            "query parameter 'limit' must be >= 1",
            f"got limit={limit}",
        )
    limit = min(2000, int(limit))
    root = mcp_ops.resolve_subject(subject, state.data_root)
    store = SubjectStore(root)
    items: list[dict[str, Any]] = []
    counts = {
        "all": 0,
        "ai_drafts": 0,
        "manual_drafts": 0,
        "missing_drafts": 0,
        "frames": 0,
    }
    for series in scan_subject(root):
        for image in series.images:
            frame = store.load_frame(image, 0, 0)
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
                if (
                    measurement is not None
                    and measurement.review_state == "draft"
                ):
                    source = str(measurement.source or "")
                    is_ai = source.lower().startswith("llm")
                    lam = (
                        float(measurement.transform.lam)
                        if measurement.transform is not None
                        else 1.0
                    )
                    frame_items.append(
                        {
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
                            "template_version": int(
                                measurement.template_version
                            ),
                            "template_source": measurement.template_source,
                        }
                    )
                record = frame.missing.get(vertebra)
                if record is not None and record.review_state == "draft":
                    source = str(record.source or "")
                    is_ai = source.lower().startswith("llm")
                    frame_items.append(
                        {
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
            if frame_items:
                counts["frames"] += 1
            for item in frame_items:
                counts["all"] += 1
                if item["ai"]:
                    counts["ai_drafts"] += 1
                else:
                    counts["manual_drafts"] += 1
                if item["record_type"] == "missing":
                    counts["missing_drafts"] += 1
            items.extend(frame_items)
    total = len(items)
    page = items[:limit]
    return {
        "subject": root.name,
        "count": len(page),
        "truncated": total > len(page),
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
        "repeat_ids": session.store.list_repeats(image_path),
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
    repeat_ids = session.store.list_repeats(image_path)
    if repeat not in repeat_ids:
        raise ApiError(
            404,
            f"repeat not found: {repeat}",
            f"available repeat_ids: {repeat_ids}",
        )
    with Image.open(image_path) as image:
        width, height = image.size
    primary = session.store.load_frame(image_path, width, height)
    repeated = session.store.load_repeat(
        image_path, repeat, width, height
    )
    return compare_frames(primary, repeated)


def _repeat_aggregate_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    return aggregate_repeatability(root)
