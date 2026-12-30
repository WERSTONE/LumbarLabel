"""Read-only workspace endpoints: health, listings, context, image and atlas."""
from __future__ import annotations

import io
import os
from pathlib import Path
import tempfile
from typing import Any

from PIL import Image

from .. import __version__
from ..core import imaging, mcp_ops
from ..core.models import VERTEBRAE, frame_status
from ..core.store import scan_subject
from .common import (
    ApiError,
    _body_required_str,
    _content_type_for_image,
    _file_signature,
    _parse_repeat,
    _query_bool,
    _query_int,
    _query_value,
)
from .frame_store import (
    _frame_detail,
    _load_frame_session,
    _repeat_payload_fields,
    _templates_payload,
)
from .history import _history_summary

def _data_root_scan_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    raw_path = _query_value(query, "path", required=False, default=None)
    if raw_path is not None and str(raw_path).strip():
        raw_target = Path(str(raw_path).strip()).expanduser()
        try:
            path = raw_target.resolve()
        except (OSError, RuntimeError, ValueError):
            path = raw_target
    else:
        path = state.data_root

    payload: dict[str, Any] = {
        "path": str(path),
        "exists": False,
        "is_dir": False,
        "readable": False,
        "writable": False,
        "subject_count": 0,
        "series_count": 0,
        "total_images": 0,
        "subjects": [],
        "error": None,
    }
    try:
        exists = path.exists()
    except OSError:
        payload["error"] = f"无法访问路径，请检查路径或权限：{path}"
        return payload
    payload["exists"] = bool(exists)
    if not exists:
        payload["error"] = f"路径不存在：{path}"
        return payload
    try:
        is_dir = path.is_dir()
    except OSError:
        payload["error"] = f"无法访问路径，请检查路径或权限：{path}"
        return payload
    payload["is_dir"] = bool(is_dir)
    if not is_dir:
        payload["error"] = f"路径不是目录：{path}"
        return payload
    try:
        payload["writable"] = bool(os.access(path, os.W_OK))
    except OSError:
        payload["writable"] = False
    # Pure read-only listing; no mkdir/write happens anywhere in this scan.
    try:
        with os.scandir(path) as iterator:
            entries = sorted(iterator, key=lambda entry: entry.name)
    except OSError:
        payload["readable"] = False
        payload["error"] = f"无法读取目录，请检查路径或权限：{path}"
        return payload
    payload["readable"] = True
    try:
        resolved_root = path.resolve()
    except OSError:
        resolved_root = path
    subjects: list[dict[str, Any]] = []
    subject_count = 0
    series_count = 0
    total_images = 0
    for entry in entries:
        name = entry.name
        if name.startswith("."):
            continue
        try:
            if not entry.is_dir():
                continue
            child = path / name
            resolved_child = child.resolve()
        except OSError:
            continue
        # Never count symlinks/junctions that point outside this root.
        if resolved_child.parent != resolved_root:
            continue
        try:
            series = scan_subject(child)
        except OSError:
            continue
        if not series:
            continue
        subject_series = [
            {"name": item.name, "kind": item.kind, "count": item.count}
            for item in series
        ]
        image_count = sum(int(item["count"]) for item in subject_series)
        subject_count += 1
        series_count += len(subject_series)
        total_images += image_count
        if len(subjects) < 50:
            subjects.append(
                {
                    "name": name,
                    "series_count": len(subject_series),
                    "image_count": image_count,
                    "series": subject_series,
                }
            )
    payload["subject_count"] = subject_count
    payload["series_count"] = series_count
    payload["total_images"] = total_images
    payload["subjects"] = subjects
    return payload


def _health_payload(state: ApiState) -> dict[str, Any]:
    return {
        "ok": state.data_root_error is None,
        "version": str(__version__),
        "data_root": str(state.data_root),
        "data_root_error": state.data_root_error,
    }


def _subjects_payload(state: ApiState) -> dict[str, Any]:
    root = state.data_root
    if state.data_root_error is not None or not root.is_dir():
        detail = state.data_root_error or f"数据目录不可用：{root}"
        raise ApiError(400, "数据目录不可用", detail)
    return {
        "subjects": mcp_ops.list_subjects(data_root=str(root)),
        "data_root": str(root),
    }


def _data_root_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    raw = _body_required_str(body, "data_root")
    try:
        root = state.set_data_root(raw)
    except (OSError, ValueError) as exc:
        detail = str(exc).strip()
        if not detail or "[WinError" in detail or "[Errno" in detail:
            detail = f"无法使用该数据目录，请检查路径或权限：{raw}"
        raise ApiError(400, "无法使用该数据目录", detail) from None
    return {"ok": True, "data_root": str(root)}


def _series_payload(state: ApiState, query: dict[str, list[str]]) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    rows = mcp_ops.list_series(subject, data_root=str(state.data_root))
    return {
        "subject": root.name,
        "series": [
            {
                "name": row["name"],
                "kind": row["kind"],
                "count": row["count"],
                "first": row["first"],
                "last": row["last"],
            }
            for row in rows
        ],
    }


def _frames_payload(state: ApiState, query: dict[str, list[str]]) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    offset = _query_int(query, "offset", default=0)
    limit = _query_int(query, "limit", default=5000)
    status = _query_value(query, "status", required=False, default=None)
    if status is not None:
        status = str(status).strip()
        if status == "":
            status = None
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None)
    )
    return mcp_ops.list_frames(
        subject,
        series,
        data_root=str(state.data_root),
        status=status,
        repeat=repeat,
        limit=int(limit or 0),
        offset=int(offset or 0),
    )


def _context_payload(state: ApiState, query: dict[str, list[str]]) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None)
    )
    root, entry, image_path, session, annotation, (width, height) = (
        _load_frame_session(state, subject, series, frame, repeat=repeat)
    )
    index = entry.images.index(image_path)
    recorded = set(annotation.vertebrae) | set(annotation.missing)
    meta = session.series_meta_for(entry.name)
    order = {image.stem: idx for idx, image in enumerate(entry.images)}
    active_branches = meta.branches_for(image_path.stem, order=order)
    previous_frame: str | None = None
    previous_annotations: dict[str, Any] = {}
    if index > 0:
        previous_image = entry.images[index - 1]
        previous_frame = previous_image.name
        if repeat is not None:
            previous = session.store.load_repeat(
                previous_image, repeat, int(width), int(height)
            )
        else:
            previous = session.store.load_frame(
                previous_image, int(width), int(height)
            )
        previous_annotations = {
            str(level): {**measurement.to_dict(), "vertebra": str(level)}
            for level, measurement in previous.vertebrae.items()
        }
    return {
        "subject": root.name,
        **_repeat_payload_fields(session),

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
        "unrecorded": [level for level in VERTEBRAE if level not in recorded],
        "annotations": {
            str(level): mcp_ops._measurement_summary(measurement)
            for level, measurement in annotation.vertebrae.items()
        },
        "missing": {
            str(level): record.to_dict()
            for level, record in annotation.missing.items()
        },
        "templates": _templates_payload(session),
        "frame_detail": _frame_detail(annotation, session.store, image_path),
        "previous_frame": previous_frame,
        "previous_annotations": previous_annotations,
        "branches": [
            {**branch.to_dict(), "label": branch.label}
            for branch in meta.branches
        ],
        "active_branches": [
            {**branch.to_dict(), "label": branch.label}
            for branch in active_branches
        ],
        "history": _history_summary(state, root),
    }


def _image_response(state: ApiState, query: dict[str, list[str]]) -> tuple[bytes, str]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    mode = _query_value(query, "mode", required=False, default="display")
    if mode not in {"display", "raw"}:
        raise ApiError(
            400,
            f"invalid mode: {mode!r}",
            "available: display, raw",
        )
    max_size = _query_int(query, "max_size", default=None)
    if max_size is not None:
        max_size = int(max_size)
        if max_size < 32 or max_size > 512:
            raise ApiError(
                400,
                "query parameter 'max_size' must be between 32 and 512",
                f"got max_size={max_size}",
            )
    # Repeat selection does not change the source image; accept/validate the
    # parameter so clients can use one shared query builder.
    _parse_repeat(_query_value(query, "repeat", required=False, default=None))
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)

    if mode == "raw":
        return image_path.read_bytes(), _content_type_for_image(image_path)

    invert = _query_bool(query, "invert", default=None)
    enhance = _query_bool(query, "enhance", default=True)
    denoise = _query_bool(query, "denoise", default=False)
    temporal_window = _query_int(query, "temporal_window", default=0) or 0
    temporal_window = max(0, min(30, int(temporal_window)))
    index = entry.images.index(image_path)

    key_parts: list[Any] = [
        str(image_path),
        _file_signature(image_path),
        invert,
        bool(enhance),
        bool(denoise),
        temporal_window,
        max_size,
    ]
    if temporal_window > 0:
        start = max(0, index - temporal_window)
        end = min(len(entry.images), index + temporal_window + 1)
        key_parts.append(
            tuple(
                (str(path), _file_signature(path))
                for path in entry.images[start:end]
            )
        )
    cache_key = tuple(key_parts)
    cache_kind = "thumbnail" if max_size is not None else "image"
    cached = state.cache_get(cache_key, kind=cache_kind)
    if cached is not None:
        return cached, "image/png"

    gray = imaging._source_gray(
        image_path,
        temporal_paths=entry.images,
        temporal_index=index,
        temporal_window=temporal_window,
    )
    display, _was_inverted = imaging.normalize_display(
        gray,
        invert=invert,
        enhance=bool(enhance),
        denoise=bool(denoise),
    )
    canvas = Image.fromarray(display)
    if max_size is not None:
        canvas.thumbnail((max_size, max_size), Image.Resampling.LANCZOS)
    buffer = io.BytesIO()
    canvas.save(buffer, format="PNG")
    data = buffer.getvalue()
    state.cache_put(cache_key, data, kind=cache_kind)
    return data, "image/png"


def _template_atlas_response(
    state: ApiState, query: dict[str, list[str]]
) -> tuple[bytes, str]:
    subject = _query_value(query, "subject", required=True)
    template_version = _query_int(query, "template_version", default=None)
    template_source = _query_value(
        query, "template_source", required=False, default=None
    )
    max_size = _query_int(query, "max_size", default=1100) or 1100
    max_size = max(64, min(4096, int(max_size)))
    handle = tempfile.NamedTemporaryFile(
        prefix="lumbarlabel_atlas_", suffix=".png", delete=False
    )
    output_path = Path(handle.name)
    handle.close()
    try:
        mcp_ops.render_template_atlas(
            subject,
            template_version=template_version,
            template_source=template_source,
            max_size=max_size,
            output_path=str(output_path),
            data_root=str(state.data_root),
        )
        return output_path.read_bytes(), "image/png"
    finally:
        try:
            output_path.unlink()
        except OSError:
            pass
