"""Local HTTP API for the LumbarLabel Tauri/React frontend.

Run:
    python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <dir> \
        [--static frontend/dist]

The server binds loopback only, uses only the Python standard library for
HTTP handling, and delegates all annotation storage/geometry work to the
existing core modules (``Session``, ``SubjectStore``, ``geometry``,
``imaging``, ``guidance`` and ``mcp_ops``).  Every request uses a short-lived
``Session`` so external MCP writes are visible immediately on the next read.
"""
from __future__ import annotations

import argparse
from collections import OrderedDict
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hmac
import io
import json
import logging
import math
import mimetypes
import os
from pathlib import Path
import re
import shutil
import tempfile
import threading
import traceback
from typing import Any
import uuid
from urllib.parse import parse_qs, quote, unquote, urlsplit
import zipfile

from PIL import Image

from .. import __version__
from ..core import agent as core_agent
from ..core import geometry, guidance, imaging, mcp_ops
from ..core import export as core_export
from ..core.models import (
    FrameAnnotation,
    Measurement,
    MissingRecord,
    Template,
    Transform,
    VERTEBRAE,
    frame_status,
)
from ..core.qc import scan_subject_qc
from ..core.repeatability import aggregate_repeatability, compare_frames
from ..core.series import ACTIONS, PHASES, Branch
from ..core.session import Session
from ..core.store import SubjectStore, scan_subject

logger = logging.getLogger("lumbarlabel.api")

MAX_BODY_BYTES = 16 * 1024 * 1024
IMAGE_CACHE_SIZE = 48

_IMAGE_CONTENT_TYPES = {
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".png": "image/png",
    ".bmp": "image/bmp",
    ".webp": "image/webp",
    ".tif": "image/tiff",
    ".tiff": "image/tiff",
}

_STATIC_CONTENT_TYPES = {
    ".html": "text/html; charset=utf-8",
    ".htm": "text/html; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".mjs": "text/javascript; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".json": "application/json; charset=utf-8",
    ".svg": "image/svg+xml",
    ".txt": "text/plain; charset=utf-8",
    ".map": "application/json; charset=utf-8",
    ".wasm": "application/wasm",
    ".ico": "image/x-icon",
    ".png": "image/png",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".webp": "image/webp",
    ".woff": "font/woff",
    ".woff2": "font/woff2",
    ".ttf": "font/ttf",
}

_MISSING_POSITIONS = {"measured", "missing", "not_attempted"}

_TOKEN_QUERY_RE = re.compile(r"(?i)([?&]token=)[^&\s]*")
_ALLOWED_EXACT_ORIGINS = {
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
}
_LOOPBACK_ORIGIN_RE = re.compile(
    r"^http://(127\.0\.0\.1|localhost)(?::(\d{1,5}))?$", re.IGNORECASE
)


def _configured_api_token() -> str | None:
    raw = os.environ.get("LUMBARLABEL_API_TOKEN")
    if raw is None or raw == "":
        return None
    return raw


def _is_allowed_origin(origin: str) -> bool:
    value = str(origin).strip()
    if not value:
        return False
    if value.lower() in _ALLOWED_EXACT_ORIGINS:
        return True
    match = _LOOPBACK_ORIGIN_RE.match(value)
    if match is None:
        return False
    port = match.group(2)
    if port is not None:
        try:
            port_number = int(port)
        except ValueError:
            return False
        if port_number < 1 or port_number > 65535:
            return False
    return True


class ApiError(Exception):
    """HTTP error with an explicit status and JSON-friendly message."""

    def __init__(self, status: int, message: str, detail: str = "") -> None:
        super().__init__(message)
        self.status = int(status)
        self.message = str(message)
        self.detail = str(detail) if detail else self.message


@dataclass(frozen=True)
class _FileSnapshot:
    path: Path
    existed: bool
    data: bytes


@dataclass
class _HistoryEntry:
    label: str
    before: list[_FileSnapshot]
    after: list[_FileSnapshot]


class _HistoryState:
    def __init__(self) -> None:
        self.undo: list[_HistoryEntry] = []
        self.redo: list[_HistoryEntry] = []


HISTORY_LIMIT = 30


class ApiState:
    """Shared server configuration and small in-memory image cache."""

    def __init__(
        self,
        data_root: str | Path | None = None,
        static_dir: str | Path | None = None,
    ) -> None:
        root = data_root if data_root is not None else mcp_ops.default_data_root()
        self.data_root = Path(root).expanduser().resolve()
        self.static_dir = (
            Path(static_dir).expanduser().resolve() if static_dir else None
        )
        # Serialize sidecar-side mutations; external MCP writers are still
        # detected by Session's frame file signature check.
        self.mutation_lock = threading.Lock()
        self.agent_manager = core_agent.AgentManager(
            self.data_root,
            mutation_lock=self.mutation_lock,
            history_callback=self._record_agent_history,
        )
        self._cache_lock = threading.Lock()
        self._history_lock = threading.Lock()
        self._histories: dict[str, _HistoryState] = {}
        self._image_cache: OrderedDict[tuple[Any, ...], bytes] = OrderedDict()

    def history_for(self, root: Path) -> _HistoryState:
        key = str(Path(root).resolve())
        with self._history_lock:
            return self._histories.setdefault(key, _HistoryState())

    def _record_agent_history(
        self, root: Path, label: str, before: dict[Path, bytes | None]
    ) -> None:
        snapshots = [
            _FileSnapshot(
                path=Path(path),
                existed=data is not None,
                data=bytes(data or b""),
            )
            for path, data in before.items()
        ]
        if snapshots:
            _record_history(self, root, label, snapshots)

    def cache_get(self, key: tuple[Any, ...]) -> bytes | None:
        with self._cache_lock:
            value = self._image_cache.get(key)
            if value is not None:
                self._image_cache.move_to_end(key)
            return value

    def cache_put(self, key: tuple[Any, ...], value: bytes) -> None:
        with self._cache_lock:
            self._image_cache[key] = value
            self._image_cache.move_to_end(key)
            while len(self._image_cache) > IMAGE_CACHE_SIZE:
                self._image_cache.popitem(last=False)


# ---------------------------------------------------------------------------
# small parsing / response helpers
# ---------------------------------------------------------------------------
def _json_default(value: Any):
    if isinstance(value, Path):
        return str(value)
    item = getattr(value, "item", None)
    if callable(item):
        try:
            return item()
        except Exception:
            pass
    tolist = getattr(value, "tolist", None)
    if callable(tolist):
        return tolist()
    raise TypeError(f"Object of type {type(value).__name__} is not JSON serializable")


def _query_value(
    query: dict[str, list[str]],
    name: str,
    *,
    required: bool = False,
    default: Any = None,
) -> Any:
    values = query.get(name)
    if not values:
        if required:
            raise ApiError(
                400,
                f"missing required query parameter: {name}",
                f"query parameter {name!r} is required",
            )
        return default
    value = values[-1]
    if value == "":
        if required:
            raise ApiError(
                400,
                f"missing required query parameter: {name}",
                f"query parameter {name!r} must not be empty",
            )
        return default
    return value


def _query_int(
    query: dict[str, list[str]],
    name: str,
    *,
    default: int | None = None,
) -> int | None:
    raw = _query_value(query, name, required=False, default=None)
    if raw is None:
        return default
    try:
        return int(str(raw).strip())
    except (TypeError, ValueError) as exc:
        raise ApiError(
            400,
            f"query parameter {name!r} must be an integer",
            f"got {raw!r}",
        ) from exc


def _query_bool(
    query: dict[str, list[str]],
    name: str,
    *,
    default: bool | None = None,
) -> bool | None:
    raw = _query_value(query, name, required=False, default=None)
    if raw is None:
        return default
    value = str(raw).strip().lower()
    if value in {"1", "true", "yes", "on"}:
        return True
    if value in {"0", "false", "no", "off"}:
        return False
    raise ApiError(
        400,
        f"query parameter {name!r} must be 0 or 1",
        f"got {raw!r}",
    )


def _body_required_str(body: dict[str, Any], name: str) -> str:
    if name not in body or body.get(name) is None:
        raise ApiError(
            400, f"missing required field: {name}", f"field {name!r} is required"
        )
    value = body[name]
    if not isinstance(value, str):
        raise ApiError(
            400,
            f"field {name!r} must be a string",
            f"got {type(value).__name__}",
        )
    if value == "":
        raise ApiError(
            400, f"field {name!r} must not be empty", f"field {name!r} is empty"
        )
    return value


def _require_vertebra(body: dict[str, Any], name: str = "vertebra") -> str:
    value = _body_required_str(body, name)
    if value not in VERTEBRAE:
        raise ApiError(
            400,
            f"unknown vertebra: {value!r}",
            f"available: {', '.join(VERTEBRAE)}",
        )
    return value


def _body_optional_int(body: dict[str, Any], name: str) -> int | None:
    value = body.get(name)
    if value is None:
        return None
    if isinstance(value, bool):
        raise ApiError(400, f"field {name!r} must be an integer", "got boolean")
    if isinstance(value, float):
        if not math.isfinite(value) or not value.is_integer():
            raise ApiError(
                400, f"field {name!r} must be an integer", f"got {value!r}"
            )
        return int(value)
    if isinstance(value, str):
        text = value.strip()
        if not text:
            raise ApiError(400, f"field {name!r} must be an integer", "got empty string")
        try:
            return int(text)
        except ValueError as exc:
            raise ApiError(
                400, f"field {name!r} must be an integer", f"got {value!r}"
            ) from exc
    try:
        return int(value)
    except (TypeError, ValueError) as exc:
        raise ApiError(
            400, f"field {name!r} must be an integer", f"got {value!r}"
        ) from exc


def _body_optional_str(
    body: dict[str, Any], name: str, default: str | None = None
) -> str | None:
    value = body.get(name)
    if value is None:
        return default
    if not isinstance(value, str):
        raise ApiError(
            400,
            f"field {name!r} must be a string",
            f"got {type(value).__name__}",
        )
    return value


def _body_required_int(body: dict[str, Any], name: str) -> int:
    if name not in body or body.get(name) is None:
        raise ApiError(
            400, f"missing required field: {name}", f"field {name!r} is required"
        )
    value = _body_optional_int(body, name)
    assert value is not None
    return int(value)


def _body_alias_str(
    body: dict[str, Any], names: tuple[str, ...], default: str | None = None
) -> str | None:
    """Read the first present alias field, validating string type."""
    for name in names:
        if name in body and body.get(name) is not None:
            value = body[name]
            if not isinstance(value, str):
                raise ApiError(
                    400,
                    f"field {name!r} must be a string",
                    f"got {type(value).__name__}",
                )
            return value
    return default


def _parse_repeat(value: Any, label: str = "repeat") -> str | None:
    if value is None:
        return None
    if not isinstance(value, str):
        raise ApiError(
            400,
            f"{label} must be a string",
            f"got {type(value).__name__}",
        )
    text = value.strip()
    return text or None


def _parse_contour(raw: Any) -> list[list[float]]:
    if not isinstance(raw, (list, tuple)):
        raise ApiError(
            400,
            "field 'contour' must be a list of [x, y] points",
            f"got {type(raw).__name__}",
        )
    if len(raw) < 3:
        raise ApiError(
            400,
            "contour must contain at least 3 points",
            f"got {len(raw)} point(s)",
        )
    points: list[list[float]] = []
    for index, point in enumerate(raw):
        if not isinstance(point, (list, tuple)) or len(point) != 2:
            raise ApiError(
                400,
                f"contour[{index}] must be [x, y]",
                f"got {point!r}",
            )
        try:
            x = float(point[0])
            y = float(point[1])
        except (TypeError, ValueError) as exc:
            raise ApiError(
                400,
                f"contour[{index}] must contain numeric coordinates",
                f"got {point!r}",
            ) from exc
        if not (math.isfinite(x) and math.isfinite(y)):
            raise ApiError(
                400,
                f"contour[{index}] coordinates must be finite",
                f"got {point!r}",
            )
        points.append([x, y])
    if geometry.polygon_area(points) <= 1e-6:
        raise ApiError(
            400,
            "contour is degenerate (zero area)",
            "contour points must form a non-degenerate polygon",
        )
    if geometry.is_self_intersecting(points):
        raise ApiError(
            400,
            "contour must not self-intersect",
            "reorder contour points to form a simple polygon",
        )
    return points


def _parse_arc_indices(raw: Any, point_count: int) -> list[int]:
    if not isinstance(raw, (list, tuple)) or len(raw) != 2:
        raise ApiError(
            400,
            "field 'arc_indices' must contain exactly two contour vertex indices",
            f"got {raw!r}",
        )
    indices: list[int] = []
    for position, value in enumerate(raw):
        if isinstance(value, bool) or not isinstance(value, int):
            raise ApiError(
                400,
                f"arc_indices[{position}] must be an integer",
                f"got {value!r}",
            )
        if value < 0 or value >= point_count:
            raise ApiError(
                400,
                f"arc_indices[{position}] out of range for contour with {point_count} points",
                f"got {value}",
            )
        indices.append(int(value))
    if indices[0] == indices[1]:
        raise ApiError(
            400,
            "arc_indices must reference two different contour vertices",
            f"got {indices}",
        )
    return indices


def _content_disposition(filename: str) -> str:
    if filename.isascii():
        safe = filename.replace("\\", "\\\\").replace('"', '\\"')
        return f'attachment; filename="{safe}"'
    fallback = filename.encode("ascii", "ignore").decode("ascii") or "export.zip"
    quoted = quote(filename, safe="")
    return f'attachment; filename="{fallback}"; filename*=UTF-8\'\'{quoted}'

def _body_bool(
    body: dict[str, Any], name: str, *, default: bool = False
) -> bool:
    if name not in body or body.get(name) is None:
        return default
    value = body[name]
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)) and value in (0, 1):
        return bool(value)
    if isinstance(value, str):
        text = value.strip().lower()
        if text in {"1", "true", "yes", "on"}:
            return True
        if text in {"0", "false", "no", "off"}:
            return False
    raise ApiError(
        400, f"field {name!r} must be a boolean", f"got {value!r}"
    )


def _body_anchor(body: dict[str, Any]) -> list[float] | None:
    raw = body.get("anchor")
    if raw is None:
        return None
    if not isinstance(raw, (list, tuple)) or len(raw) != 2:
        raise ApiError(
            400, "field 'anchor' must be [x, y]", f"got {raw!r}"
        )
    try:
        x = float(raw[0])
        y = float(raw[1])
    except (TypeError, ValueError) as exc:
        raise ApiError(
            400, "field 'anchor' must be [x, y]", f"got {raw!r}"
        ) from exc
    if not (math.isfinite(x) and math.isfinite(y)):
        raise ApiError(400, "field 'anchor' must be finite", f"got {raw!r}")
    return [x, y]


def _content_type_for_image(path: Path) -> str:
    suffix = path.suffix.lower()
    if suffix in _IMAGE_CONTENT_TYPES:
        return _IMAGE_CONTENT_TYPES[suffix]
    guessed, _ = mimetypes.guess_type(str(path))
    return guessed or "application/octet-stream"


def _content_type_for_static(path: Path) -> str:
    suffix = path.suffix.lower()
    if suffix in _STATIC_CONTENT_TYPES:
        return _STATIC_CONTENT_TYPES[suffix]
    guessed, _ = mimetypes.guess_type(str(path))
    if not guessed:
        return "application/octet-stream"
    if guessed.startswith("text/") or guessed in {
        "application/javascript",
        "application/json",
        "image/svg+xml",
    }:
        return f"{guessed}; charset=utf-8"
    return guessed


def _file_signature(path: Path) -> tuple[int, int]:
    try:
        stat = path.stat()
    except OSError:
        return (0, 0)
    return (int(stat.st_mtime_ns), int(stat.st_size))


# ---------------------------------------------------------------------------
# API payload builders (operate on a short-lived Session)
# ---------------------------------------------------------------------------
def _template_summary_payload(template: Any, *, active: bool) -> dict[str, Any]:
    """Full template summary with contour/centroid/endplate for overlays."""
    payload = template.to_dict()
    payload["active"] = bool(active)
    contour = template.contour_array()
    if len(contour):
        payload["bbox"] = [
            round(float(contour[:, 0].min()), 3),
            round(float(contour[:, 1].min()), 3),
            round(float(contour[:, 0].max()), 3),
            round(float(contour[:, 1].max()), 3),
        ]
    else:
        payload["bbox"] = None
    payload["endplate_rms_px"] = round(float(template.endplate.rms_px), 3)
    payload["endplate_span_px"] = round(float(template.endplate.span_px), 3)
    return payload


def _templates_payload(session: Session) -> dict[str, list[dict[str, Any]]]:
    result: dict[str, list[dict[str, Any]]] = {}
    for level in VERTEBRAE:
        active = session.template(level)
        variants = session.template_variants_for(level)
        if not variants and active is not None:
            variants = [active]
        result[level] = [
            _template_summary_payload(
                item,
                active=(
                    active is not None
                    and item.source_image == active.source_image
                    and int(item.version) == int(active.version)
                ),
            )
            for item in variants
        ]
    return result


def _frame_detail(
    frame: FrameAnnotation, store: Any, image_path: Path
) -> dict[str, Any]:
    return {
        "width": int(frame.width),
        "height": int(frame.height),
        "image": frame.image or store.rel(image_path),
        "updated_at": frame.updated_at,
        "vertebrae": {
            str(level): {**measurement.to_dict(), "vertebra": str(level)}
            for level, measurement in frame.vertebrae.items()
        },
        "missing": {
            str(level): record.to_dict()
            for level, record in frame.missing.items()
        },
    }


def _load_frame_session(
    state: ApiState,
    subject: str,
    series: str,
    frame: str,
    repeat: str | None = None,
):
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as image:
        width, height = image.size
    if repeat is not None:
        annotation = session.open_repeat(
            image_path, repeat, int(width), int(height)
        )
    else:
        annotation = session.open_image(image_path, int(width), int(height))
    return root, entry, image_path, session, annotation, (int(width), int(height))


def _repeat_payload_fields(session: Session) -> dict[str, Any]:
    return {
        "active_repeat": session.active_repeat,
        "repeat_ids": session.repeat_ids(),
    }


def _save_frame_transactionally(
    session: Session, annotation: FrameAnnotation, mutate
) -> None:
    snapshot = annotation.to_dict()
    try:
        mutate()
        session.save_frame()
    except BaseException:
        session.frame = FrameAnnotation.from_dict(snapshot)
        raise


# ---------------------------------------------------------------------------
# In-memory undo/redo history (per subject, latest N mutations)
# ---------------------------------------------------------------------------
def _frame_history_paths(
    session: Session, image_path: Path, repeat: str | None
) -> list[Path]:
    if repeat is not None:
        return [session.store.repeat_path(image_path, repeat)]
    return [session.store.frame_path(image_path)]


def _capture_history_files(paths: list[Path]) -> list[_FileSnapshot]:
    snapshots: list[_FileSnapshot] = []
    seen: set[str] = set()
    for raw_path in paths:
        path = Path(raw_path)
        key = str(path)
        if key in seen:
            continue
        seen.add(key)
        try:
            data = path.read_bytes()
            snapshots.append(_FileSnapshot(path=path, existed=True, data=data))
        except FileNotFoundError:
            snapshots.append(_FileSnapshot(path=path, existed=False, data=b""))
        except OSError as exc:
            raise ApiError(
                500,
                "failed to capture undo snapshot",
                f"{path}: {exc}",
            ) from exc
    return snapshots


def _restore_history_files(snapshots: list[_FileSnapshot]) -> None:
    for snapshot in snapshots:
        path = snapshot.path
        try:
            if snapshot.existed:
                path.parent.mkdir(parents=True, exist_ok=True)
                temp = path.with_name(f".{path.name}.restore-{uuid.uuid4().hex}")
                try:
                    temp.write_bytes(snapshot.data)
                    os.replace(temp, path)
                finally:
                    try:
                        temp.unlink()
                    except FileNotFoundError:
                        pass
            else:
                path.unlink()
        except FileNotFoundError:
            continue
        except OSError as exc:
            raise ApiError(
                500,
                "failed to restore history snapshot",
                f"{path}: {exc}",
            ) from exc


def _snapshots_match(
    first: list[_FileSnapshot], second: list[_FileSnapshot]
) -> bool:
    return len(first) == len(second) and all(
        left.path == right.path
        and left.existed == right.existed
        and left.data == right.data
        for left, right in zip(first, second)
    )


def _record_history(
    state: ApiState,
    root: Path,
    label: str,
    before: list[_FileSnapshot],
) -> bool:
    after = _capture_history_files([snapshot.path for snapshot in before])
    if _snapshots_match(before, after):
        return False
    entry = _HistoryEntry(label=label, before=before, after=after)
    history = state.history_for(root)
    with state._history_lock:
        history.undo.append(entry)
        if len(history.undo) > HISTORY_LIMIT:
            del history.undo[: len(history.undo) - HISTORY_LIMIT]
        history.redo.clear()
    return True


def _history_state_payload(history: _HistoryState) -> dict[str, Any]:
    return {
        "can_undo": bool(history.undo),
        "can_redo": bool(history.redo),
        "undo_label": history.undo[-1].label if history.undo else None,
        "redo_label": history.redo[-1].label if history.redo else None,
        "undo_count": len(history.undo),
        "redo_count": len(history.redo),
    }


def _history_summary(state: ApiState, root: Path) -> dict[str, Any]:
    history = state.history_for(root)
    with state._history_lock:
        return _history_state_payload(history)


def _history_get_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    return {
        "subject": root.name,
        **_history_summary(state, root),
    }


def _history_step_payload(
    state: ApiState, body: dict[str, Any], direction: str
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        history = state.history_for(root)
        with state._history_lock:
            source = history.undo if direction == "undo" else history.redo
            target = history.redo if direction == "undo" else history.undo
            if not source:
                raise ApiError(
                    409,
                    f"nothing to {direction}",
                    f"{direction} stack is empty",
                )
            entry = source[-1]
        # Restore outside the narrow stack read, still under mutation_lock.
        snapshots = entry.before if direction == "undo" else entry.after
        _restore_history_files(snapshots)
        with state._history_lock:
            source.pop()
            target.append(entry)
            summary = _history_state_payload(history)
        return {
            "ok": True,
            "subject": root.name,
            "action": entry.label,
            "history": summary,
        }


def _repeat_history_paths(root: Path, repeat: str) -> list[Path]:
    session = Session(root)
    paths: list[Path] = []
    for series in scan_subject(root):
        for image in series.images:
            if repeat in session.store.list_repeats(image):
                paths.append(session.store.repeat_path(image, repeat))
    return paths


def _delete_repeat_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    if not repeat:
        raise ApiError(
            400,
            "field 'repeat' is required",
            "repeat must not be empty",
        )
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        paths = _repeat_history_paths(root, repeat)
        if not paths:
            raise ApiError(
                404,
                f"repeat not found: {repeat}",
                "no blind repeat files exist for this subject",
            )
        before = _capture_history_files(paths)
        for path in paths:
            try:
                path.unlink()
            except FileNotFoundError:
                continue
        _record_history(state, root, f"删除盲标 {repeat}", before)
        return {
            "ok": True,
            "subject": root.name,
            "repeat": repeat,
            "deleted": len(paths),
            "history": _history_summary(state, root),
        }


def _health_payload(state: ApiState) -> dict[str, Any]:
    return {
        "ok": True,
        "version": str(__version__),
        "data_root": str(state.data_root),
    }


def _subjects_payload(state: ApiState) -> dict[str, Any]:
    return {
        "subjects": mcp_ops.list_subjects(data_root=str(state.data_root))
    }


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
    cached = state.cache_get(cache_key)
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
    buffer = io.BytesIO()
    Image.fromarray(display).save(buffer, format="PNG")
    data = buffer.getvalue()
    state.cache_put(cache_key, data)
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


def _guidance_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    transform_obj = body.get("transform")
    if not isinstance(transform_obj, dict):
        raise ApiError(
            400,
            "field 'transform' must be an object",
            f"got {type(transform_obj).__name__}",
        )
    for key in ("cx", "cy", "lam", "phi_deg"):
        if key not in transform_obj or transform_obj.get(key) is None:
            raise ApiError(
                400,
                f"transform missing field {key!r}",
                "transform requires {cx, cy, lam, phi_deg}",
            )
    template_version = _body_optional_int(body, "template_version")
    template_source = _body_optional_str(body, "template_source")
    if template_source == "":
        template_source = None
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    template = mcp_ops._pick_template(
        session, vertebra, template_version, template_source
    )
    cx, cy, lam, phi = mcp_ops._normalize_transform(
        transform_obj.get("cx"),
        transform_obj.get("cy"),
        transform_obj.get("lam"),
        transform_obj.get("phi_deg"),
        context=vertebra,
    )
    contour = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (cx, cy),
        lam,
        phi,
    )
    gray = imaging.load_gray(image_path)
    suggestion = guidance.suggest_translation(gray, contour, search=8)
    current_transform = {
        "cx": round(float(cx), 4),
        "cy": round(float(cy), 4),
        "lam": round(float(lam), 6),
        "phi_deg": round(float(phi), 4),
    }
    if suggestion is None:
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "applied": False,
            "read_only": True,
            "suggestion": None,
            "current_transform": current_transform,
        }
    dx, dy, score, gain = suggestion
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "vertebra": vertebra,
        "applied": False,
        "read_only": True,
        "suggestion": {
            "dx": int(dx),
            "dy": int(dy),
            "baseline_score": round(float(score - gain), 5),
            "best_score": round(float(score), 5),
            "gain": round(float(gain), 5),
        },
        "current_transform": current_transform,
        "suggested_transform": {
            **current_transform,
            "cx": round(float(cx + dx), 4),
            "cy": round(float(cy + dy), 4),
        },
    }


def _resolve_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    candidate_raw = body.get("candidate")
    if not isinstance(candidate_raw, dict):
        raise ApiError(
            400,
            "field 'candidate' must be an object",
            f"got {type(candidate_raw).__name__}",
        )
    candidate = dict(candidate_raw)
    candidate_vertebra = candidate.get("vertebra")
    if candidate_vertebra is not None and str(candidate_vertebra) != vertebra:
        raise ApiError(
            400,
            f"candidate vertebra {candidate_vertebra!r} does not match {vertebra!r}",
            "remove candidate.vertebra or make it match the request vertebra",
        )
    candidate["vertebra"] = vertebra

    template_version = body.get("template_version")
    if template_version is None:
        template_version = candidate.get("template_version")
    template_source = body.get("template_source")
    if template_source is None:
        template_source = candidate.get("template_source")
    template_version = _body_optional_int(
        {"template_version": template_version}, "template_version"
    )
    template_source = _body_optional_str(
        {"template_source": template_source}, "template_source"
    )
    if template_version is not None:
        candidate["template_version"] = template_version
    if template_source is not None:
        candidate["template_source"] = template_source

    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    template = mcp_ops._pick_template(
        session, vertebra, template_version, template_source
    )
    resolved = mcp_ops._resolve_candidate(
        candidate, template, context=f"{vertebra} candidate"
    )

    cx = float(resolved["cx"])
    cy = float(resolved["cy"])
    lam = float(resolved["lam"])
    phi = float(resolved["phi_deg"])
    sign = int(resolved["sign"])
    contour = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (cx, cy),
        lam,
        phi,
    )
    angle = geometry.wrap_deg(float(template.endplate.angle_deg) + phi)
    area = float(template.area_px2) * lam * lam
    if len(contour):
        low = contour.min(axis=0)
        high = contour.max(axis=0)
        contour_bbox = [
            round(float(low[0]), 4),
            round(float(low[1]), 4),
            round(float(high[0]), 4),
            round(float(high[1]), 4),
        ]
    else:
        contour_bbox = None
    resolved_bbox = resolved.get("bbox")
    if resolved_bbox is not None:
        bbox = [round(float(value), 4) for value in resolved_bbox]
    else:
        bbox = contour_bbox
    endplate_points = None
    arc = template.endplate.arc_points
    if arc:
        transformed = geometry.similarity_apply(
            arc, template.centroid_array(), (cx, cy), lam, phi
        )
        endplate_points = [
            [float(point[0]), float(point[1])] for point in transformed
        ]
    return {
        "candidate": {
            "vertebra": template.vertebra,
            "cx": round(cx, 4),
            "cy": round(cy, 4),
            "lam": round(lam, 6),
            "phi_deg": round(phi, 4),
            "angle_deg": round(float(angle), 4),
            "sign": sign,
            "area_px2": round(float(area), 4),
            "contour": [
                [float(point[0]), float(point[1])] for point in contour
            ],
            "centroid": [round(cx, 4), round(cy, 4)],
            "bbox": bbox,
            "contour_bbox": contour_bbox,
            "endplate_points": endplate_points,
            "endplate_angle_deg": round(float(angle), 4),
            "input_mode": resolved["input_mode"],
            "lam_clamped": bool(resolved["lam_clamped"]),
            "lam_raw": round(float(resolved.get("lam_raw", lam)), 6),
            "template_version": int(template.version),
            "template_source": template.source_image,
        }
    }


def _save_measurement_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    transform_obj = body.get("transform")
    if not isinstance(transform_obj, dict):
        raise ApiError(
            400,
            "field 'transform' must be an object",
            f"got {type(transform_obj).__name__}",
        )
    for key in ("cx", "cy", "lam", "phi_deg"):
        if key not in transform_obj or transform_obj.get(key) is None:
            raise ApiError(
                400,
                f"transform missing field {key!r}",
                "transform requires {cx, cy, lam, phi_deg}",
            )
    review_state = body.get("review_state")
    if review_state is None:
        review_state = "draft"
    if review_state not in {"draft", "confirmed"}:
        raise ApiError(
            400,
            f"invalid review_state: {review_state!r}",
            "available: draft, confirmed",
        )
    source = _body_optional_str(body, "source", "web")
    if source is None:
        source = "web"
    template_version = _body_optional_int(body, "template_version")
    template_source = _body_optional_str(body, "template_source", None)
    if template_source is not None and template_source == "":
        template_source = None
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    sign_raw = body.get("sign")

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        if review_state == "draft" and not overwrite_confirmed:
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ApiError(
                    409,
                    f"refusing to overwrite confirmed annotation: {conflict}",
                    "pass overwrite_confirmed=true to override explicitly",
                )
        template = mcp_ops._pick_template(
            session, vertebra, template_version, template_source
        )
        cx, cy, lam, phi = mcp_ops._normalize_transform(
            transform_obj.get("cx"),
            transform_obj.get("cy"),
            transform_obj.get("lam"),
            transform_obj.get("phi_deg"),
            context=vertebra,
        )
        sign = mcp_ops._normalize_sign(
            sign_raw, template.endplate.sign, context=vertebra
        )
        measurement = Measurement.from_template(
            template,
            Transform(cx=cx, cy=cy, lam=lam, phi_deg=phi),
        )
        measurement.sign = int(sign)
        measurement.review_state = str(review_state)
        measurement.source = str(source)
        gray = imaging.load_gray(image_path)
        measurement.edge_score = float(
            guidance.edge_score(gray, measurement.contour)
        )
        session.add_measurement(measurement)
        _record_history(state, root, f"保存 {vertebra}", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "measurement": {**measurement.to_dict(), "vertebra": vertebra},
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _confirm_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    vertebrae_raw = body.get("vertebrae")
    targets: list[str] | None = None
    if vertebrae_raw is not None:
        if not isinstance(vertebrae_raw, list) or any(
            not isinstance(item, str) for item in vertebrae_raw
        ):
            raise ApiError(
                400,
                "field 'vertebrae' must be a list of strings",
                f"got {vertebrae_raw!r}",
            )
        for item in vertebrae_raw:
            if item not in VERTEBRAE:
                raise ApiError(
                    400,
                    f"unknown vertebra: {item!r}",
                    f"available: {', '.join(VERTEBRAE)}",
                )
        targets = list(dict.fromkeys(vertebrae_raw))

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        if targets is None:
            confirmed_targets = list(annotation.vertebrae.keys()) + [
                level
                for level in annotation.missing.keys()
                if level not in annotation.vertebrae
            ]
        else:
            confirmed_targets = [
                level
                for level in targets
                if level in annotation.vertebrae or level in annotation.missing
            ]
        if confirmed_targets:
            def mutate() -> None:
                gray = None
                for level in confirmed_targets:
                    measurement = annotation.vertebrae.get(level)
                    if measurement is not None:
                        if measurement.edge_score is None:
                            if gray is None:
                                gray = imaging.load_gray(image_path)
                            measurement.edge_score = float(
                                guidance.edge_score(gray, measurement.contour)
                            )
                        measurement.review_state = "confirmed"
                    record = annotation.missing.get(level)
                    if record is not None:
                        record.review_state = "confirmed"

            _save_frame_transactionally(session, annotation, mutate)
            _record_history(state, root, "确认标注", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "confirmed": confirmed_targets,
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _delete_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        measurement = annotation.vertebrae.get(vertebra)
        record = annotation.missing.get(vertebra)
        confirmed_kinds = [
            kind
            for kind, item in (("measurement", measurement), ("missing", record))
            if item is not None and item.review_state == "confirmed"
        ]
        if confirmed_kinds and not overwrite_confirmed:
            raise ApiError(
                409,
                f"refusing to delete confirmed annotation: {vertebra} {confirmed_kinds[0]}",
                "pass overwrite_confirmed=true to delete explicitly",
            )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        existed = vertebra in annotation.vertebrae or vertebra in annotation.missing
        if existed:
            def mutate() -> None:
                annotation.vertebrae.pop(vertebra, None)
                annotation.missing.pop(vertebra, None)

            _save_frame_transactionally(session, annotation, mutate)
            _record_history(state, root, f"删除 {vertebra}", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "deleted": bool(existed),
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _select_template_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    vertebra = _require_vertebra(body)
    template_source = _body_required_str(body, "template_source")
    template_version = _body_optional_int(body, "template_version")
    root = mcp_ops.resolve_subject(subject, state.data_root)
    # Optional series/frame validation keeps the endpoint contract strict for
    # the frontend while template activation itself is subject-scoped.
    series = _body_optional_str(body, "series")
    frame = _body_optional_str(body, "frame")
    if series:
        entry = mcp_ops._resolve_series(root, series)
        if frame:
            mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    variants = session.template_variants_for(vertebra)
    match = next(
        (
            variant
            for variant in variants
            if variant.source_image == template_source
            and (
                template_version is None
                or int(variant.version) == int(template_version)
            )
        ),
        None,
    )
    if match is None:
        available = [
            {
                "version": int(variant.version),
                "source_image": variant.source_image,
            }
            for variant in variants
        ]
        raise ApiError(
            404,
            f"{vertebra}: template variant not found",
            f"source={template_source!r} version={template_version!r}; "
            f"available={available}",
        )
    history_before = _capture_history_files([session.store.templates_path])
    if not session.select_template(vertebra, template_source, int(match.version)):
        raise ApiError(500, "failed to select template variant")
    _record_history(state, root, f"切换 {vertebra} 模板", history_before)
    return {
        "ok": True,
        "subject": root.name,
        "vertebra": vertebra,
        "selected": {
            "version": int(match.version),
            "source_image": match.source_image,
            "angle_deg": round(float(match.endplate.angle_deg), 4),
            "sign": int(match.endplate.sign),
        },
        "templates": _templates_payload(session),
    }


def _mark_missing_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    reason = _body_optional_str(body, "reason", "occluded")
    if reason in (None, ""):
        reason = "occluded"
    if reason not in mcp_ops._MISSING_REASONS:
        raise ApiError(
            400,
            f"unknown reason: {reason!r}",
            f"available: {', '.join(sorted(mcp_ops._MISSING_REASONS))}",
        )
    note = _body_optional_str(body, "note", "")
    if note is None:
        note = ""
    review_state_raw = body.get("review_state")
    review_state_provided = review_state_raw is not None
    review_state = "confirmed" if review_state_raw is None else review_state_raw
    if not isinstance(review_state, str) or review_state not in {
        "draft",
        "confirmed",
    }:
        raise ApiError(
            400,
            f"invalid review_state: {review_state!r}",
            "available: draft, confirmed",
        )
    source = _body_optional_str(body, "source", "human")
    if source in (None, ""):
        source = "human"
    anchor = _body_anchor(body)
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    position_raw = _body_alias_str(body, ("position", "position_status"))
    direction_raw = _body_alias_str(body, ("direction", "direction_status"))

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        existing_measurement = annotation.vertebrae.get(vertebra)
        if position_raw is None or position_raw == "":
            if (
                direction_raw in {"missing", "not_attempted"}
                and existing_measurement is not None
            ):
                position = "measured"
            else:
                position = "missing"
        else:
            position = position_raw
        if position not in _MISSING_POSITIONS:
            raise ApiError(
                400,
                f"invalid position: {position!r}",
                f"available: {', '.join(sorted(_MISSING_POSITIONS))}",
            )
        if direction_raw is None or direction_raw == "":
            direction = (
                "not_attempted" if position == "not_attempted" else "missing"
            )
        else:
            direction = direction_raw
        if direction not in _MISSING_POSITIONS:
            raise ApiError(
                400,
                f"invalid direction: {direction!r}",
                f"available: {', '.join(sorted(_MISSING_POSITIONS))}",
            )
        if review_state == "draft" and not overwrite_confirmed:
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ApiError(
                    409,
                    f"refusing to overwrite confirmed annotation: {conflict}",
                    "pass overwrite_confirmed=true to override explicitly",
                )

        if position == "measured":
            measurement = existing_measurement
            if measurement is None:
                raise ApiError(
                    400,
                    f"{vertebra} has no measurement on this frame",
                    "apply a template measurement before setting direction-only missing",
                )

            def mutate_visibility() -> None:
                measurement.position_status = "measured"
                measurement.direction_status = direction
                if direction == "measured":
                    measurement.missing_reason = None
                    measurement.missing_note = ""
                else:
                    measurement.missing_reason = reason
                    measurement.missing_note = str(note)
                if review_state_provided:
                    measurement.review_state = str(review_state)
                annotation.missing.pop(vertebra, None)
                annotation.vertebrae[vertebra] = measurement

            _save_frame_transactionally(
                session, annotation, mutate_visibility
            )
            _record_history(state, root, f"设置 {vertebra} 可见性", history_before)
            synthetic = {
                **MissingRecord(
                    vertebra=vertebra,
                    reason=reason,
                    position="measured",
                    direction=direction,
                    note=str(note),
                    anchor=anchor,
                    review_state=measurement.review_state,
                    source=str(source),
                ).to_dict(),
                "vertebra": vertebra,
            }
            detail = _frame_detail(session.frame, session.store, image_path)
            return {
                "ok": True,
                "subject": root.name,
                "series": entry.name,
                "frame": image_path.name,
                "vertebra": vertebra,
                "kind": "direction_only",
                "measurement": {
                    **measurement.to_dict(),
                    "vertebra": vertebra,
                },
                "missing": synthetic,
                "frame": detail,
                "frame_status": frame_status(session.frame),
                **_repeat_payload_fields(session),
            }

        record = MissingRecord(
            vertebra=vertebra,
            reason=reason,
            position=position,
            direction=direction,
            note=str(note),
            anchor=anchor,
            review_state=str(review_state),
            source=str(source),
        )
        session.mark_missing(record)
        _record_history(state, root, f"标记 {vertebra} 缺失", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "kind": "missing",
            "missing": {**record.to_dict(), "vertebra": vertebra},
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _clear_missing_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        measurement = annotation.vertebrae.get(vertebra)
        record = annotation.missing.get(vertebra)
        needs_measurement_clear = measurement is not None and (
            measurement.position_status != "measured"
            or measurement.direction_status != "measured"
            or measurement.missing_reason is not None
            or bool(measurement.missing_note)
        )
        cleared = record is not None or needs_measurement_clear

        if cleared:
            def mutate_clear() -> None:
                annotation.missing.pop(vertebra, None)
                if measurement is not None:
                    measurement.position_status = "measured"
                    measurement.direction_status = "measured"
                    measurement.missing_reason = None
                    measurement.missing_note = ""
                    annotation.vertebrae[vertebra] = measurement

            _save_frame_transactionally(session, annotation, mutate_clear)
            _record_history(state, root, f"清除 {vertebra} 缺失", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "cleared": bool(cleared),
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _save_template_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    points = _parse_contour(body.get("contour"))
    indices = _parse_arc_indices(body.get("arc_indices"), len(points))
    long_arc = _body_bool(body, "long_arc", default=False)
    sign_raw = body.get("sign")

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        entry = mcp_ops._resolve_series(root, series)
        image_path = mcp_ops._resolve_frame(entry, frame)
        session = Session(root)
        existing = session.template(vertebra)
        default_sign = (
            int(existing.endplate.sign) if existing is not None else 1
        )
        sign = mcp_ops._normalize_sign(
            sign_raw, default_sign, context="template"
        )
        try:
            ordered = geometry.arc_indices(
                points, indices[0], indices[1], long=long_arc
            )
        except ValueError as exc:
            raise ApiError(
                400, f"invalid endplate arc: {exc}", str(exc)
            ) from exc
        if len(ordered) < 2:
            raise ApiError(
                400,
                "endplate arc is too short",
                f"resolved arc indices: {ordered}",
            )
        source_image = session.store.rel(image_path)
        try:
            template = Template.build(
                vertebra,
                points,
                ordered,
                source_image=source_image,
                sign=sign,
            )
        except (ValueError, TypeError) as exc:
            raise ApiError(
                400, f"failed to build template: {exc}", str(exc)
            ) from exc
        history_before = _capture_history_files([session.store.templates_path])
        saved = session.save_template(template)
        _record_history(state, root, f"保存 {vertebra} 模板", history_before)
        summary = _template_summary_payload(saved, active=True)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "template": summary,
            "templates": _templates_payload(session),
        }


def _delete_template_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    vertebra = _require_vertebra(body)
    source_image = _body_required_str(body, "source_image")

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        session = Session(root)
        variants = session.template_variants_for(vertebra)
        if not variants and session.template(vertebra) is not None:
            variants = [session.template(vertebra)]
        match = next(
            (item for item in variants if item.source_image == source_image),
            None,
        )
        if match is None:
            key = mcp_ops._norm_source(source_image)
            candidates = [
                item
                for item in variants
                if mcp_ops._norm_source(item.source_image) == key
            ]
            if not candidates:
                candidates = [
                    item
                    for item in variants
                    if mcp_ops._template_matches_source(item, key)
                ]
            if len(candidates) == 1:
                match = candidates[0]
            elif len(candidates) > 1:
                raise ApiError(
                    400,
                    f"{vertebra}: ambiguous template source",
                    f"matches: {[item.source_image for item in candidates]}",
                )
        if match is None:
            available = [
                {
                    "version": int(item.version),
                    "source_image": item.source_image,
                }
                for item in variants
            ]
            raise ApiError(
                404,
                f"{vertebra}: template variant not found",
                f"source_image={source_image!r}; available={available}",
            )
        history_before = _capture_history_files([session.store.templates_path])
        session.delete_template(vertebra, match.source_image)
        _record_history(
            state, root, f"删除 {vertebra} 模板", history_before
        )
        return {
            "ok": True,
            "subject": root.name,
            "vertebra": vertebra,
            "deleted": match.source_image,
            "templates": _templates_payload(session),
        }


def _batch_apply_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    count = _body_required_int(body, "count")
    if count <= 0:
        raise ApiError(
            400, "field 'count' must be > 0", f"got {count}"
        )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    all_templates = _body_bool(body, "all_templates", default=False)

    with state.mutation_lock:
        root, entry, image_path, session, annotation, (width, height) = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        if all_templates:
            levels = [
                level
                for level in VERTEBRAE
                if session.template(level) is not None
            ]
            if not levels:
                raise ApiError(
                    400,
                    "no active templates available",
                    "create at least one template before batch applying",
                )
        else:
            if session.template(vertebra) is None:
                raise ApiError(
                    400,
                    f"{vertebra} has no active template",
                    "create or select a template first",
                )
            levels = [vertebra]
        current_index = entry.images.index(image_path)
        target_images = entry.images[
            current_index + 1 : current_index + 1 + count
        ]
        history_paths: list[Path] = []
        for image in target_images:
            history_paths.extend(
                _frame_history_paths(session, image, repeat)
            )
        history_before = _capture_history_files(history_paths)

        def load_target_frame(
            image: Path,
        ) -> FrameAnnotation:
            if repeat is not None:
                target = session.store.load_repeat(
                    image, repeat, width, height
                )
            else:
                target = session.store.load_frame(image, width, height)
            if target.width <= 0:
                target.width = width
            if target.height <= 0:
                target.height = height
            return target

        total_created = 0
        total_skipped = 0
        total_failed = 0
        all_anchors: list[str] = []
        by_vertebra: dict[str, dict[str, Any]] = {}

        for level in levels:
            template = session.template(level)
            assert template is not None
            seed: Transform | None = None
            current_measurement = annotation.vertebrae.get(level)
            if (
                current_measurement is not None
                and current_measurement.transform is not None
            ):
                seed = Transform.from_dict(
                    current_measurement.transform.to_dict()
                )
            elif current_index > 0:
                previous_image = entry.images[current_index - 1]
                previous_frame = load_target_frame(previous_image)
                previous_measurement = previous_frame.vertebrae.get(level)
                if (
                    previous_measurement is not None
                    and previous_measurement.transform is not None
                ):
                    seed = Transform.from_dict(
                        previous_measurement.transform.to_dict()
                    )
            if seed is None:
                seed = Transform(
                    cx=float(width) * 0.5,
                    cy=float(height) * 0.5,
                    lam=1.0,
                    phi_deg=0.0,
                )

            target_frames: list[tuple[Path, FrameAnnotation]] = []
            for image in target_images:
                target_frames.append((image, load_target_frame(image)))

            created = 0
            skipped = 0
            failed = 0
            anchor_names: list[str] = []
            pending: list[tuple[int, Path, FrameAnnotation]] = []
            aborted = False
            seed_pos = -1

            def write_draft(
                image: Path, target: FrameAnnotation, placement: Transform
            ) -> bool:
                nonlocal created, failed
                measurement = Measurement.from_template(template, placement)
                measurement.review_state = "draft"
                target.vertebrae[level] = measurement
                try:
                    if repeat is not None:
                        session.store.save_repeat(image, repeat, target)
                    else:
                        session.store.save_frame(image, target)
                except OSError:
                    failed += 1
                    return False
                created += 1
                return True

            for target_index, (image, target) in enumerate(target_frames):
                existing = target.vertebrae.get(level)
                if existing is not None or level in target.missing:
                    skipped += 1
                    if (
                        existing is not None
                        and existing.review_state == "confirmed"
                        and existing.transform is not None
                    ):
                        anchor_transform = Transform.from_dict(
                            existing.transform.to_dict()
                        )
                        span = float(target_index - seed_pos)
                        for pindex, pimage, pframe in pending:
                            step = float(pindex - seed_pos) / span
                            placement = seed.interpolate(
                                anchor_transform, step
                            )
                            if not write_draft(pimage, pframe, placement):
                                aborted = True
                                break
                        pending = []
                        if aborted:
                            break
                        anchor_names.append(image.name)
                        seed = anchor_transform
                        seed_pos = target_index
                    continue
                pending.append((target_index, image, target))

            if not aborted:
                for _pindex, pimage, pframe in pending:
                    placement = Transform.from_dict(seed.to_dict())
                    if not write_draft(pimage, pframe, placement):
                        break

            by_vertebra[level] = {
                "created": created,
                "skipped": skipped,
                "failed": failed,
                "anchors": anchor_names,
            }
            total_created += created
            total_skipped += skipped
            total_failed += failed
            for anchor in anchor_names:
                if anchor not in all_anchors:
                    all_anchors.append(anchor)

        _record_history(
            state,
            root,
            "批量应用全部模板" if all_templates else f"批量应用 {vertebra}",
            history_before,
        )
        detail = _frame_detail(annotation, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "vertebrae": levels,
            "all_templates": bool(all_templates),
            "count": count,
            "targets": [image.name for image in target_images],
            "created": total_created,
            "skipped": total_skipped,
            "failed": total_failed,
            "anchors": all_anchors,
            "by_vertebra": by_vertebra,
            "frame": detail,
            "frame_status": frame_status(annotation),
            **_repeat_payload_fields(session),
        }

def _carry_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")

    with state.mutation_lock:
        root, entry, image_path, session, annotation, (width, height) = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        current_index = entry.images.index(image_path)
        copies: dict[str, Measurement] = {}
        skipped = 0
        previous_name: str | None = None
        if current_index > 0:
            previous_image = entry.images[current_index - 1]
            previous_name = previous_image.name
            if repeat is not None:
                previous_frame = session.store.load_repeat(
                    previous_image, repeat, width, height
                )
            else:
                previous_frame = session.store.load_frame(
                    previous_image, width, height
                )
            for vertebra in VERTEBRAE:
                source = previous_frame.vertebrae.get(vertebra)
                if source is None:
                    continue
                if (
                    vertebra in annotation.vertebrae
                    or vertebra in annotation.missing
                ):
                    skipped += 1
                    continue
                copied = Measurement.from_dict(
                    vertebra, source.to_dict()
                )
                copied.review_state = "draft"
                copied.source = "carry"
                copies[vertebra] = copied
        if copies:
            def mutate_carry() -> None:
                annotation.vertebrae.update(copies)

            _save_frame_transactionally(session, annotation, mutate_carry)
            _record_history(state, root, "沿用上一帧", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "previous_frame": previous_name,
            "copied": list(copies.keys()),
            "created": len(copies),
            "skipped": skipped,
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _branch_rows(branches: list[Branch]) -> list[dict[str, Any]]:
    return [
        {**branch.to_dict(), "label": branch.label}
        for branch in branches
    ]


def _branches_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    session = Session(root)
    meta = session.series_meta_for(entry.name)
    return {
        "subject": root.name,
        "series": entry.name,
        "branches": _branch_rows(meta.branches),
    }


def _validate_branch_fields(action: str, phase: str) -> None:
    action_values = {value for _label, value in ACTIONS}
    phase_values = {value for _label, value in PHASES}
    if action not in action_values:
        raise ApiError(
            400,
            f"invalid action: {action!r}",
            f"available: {', '.join(sorted(action_values))}",
        )
    if phase not in phase_values:
        raise ApiError(
            400,
            f"invalid phase: {phase!r}",
            f"available: {', '.join(sorted(phase_values))}",
        )


def _resolve_branch_stem(entry: Any, value: str) -> tuple[str, int]:
    stems = {image.stem: index for index, image in enumerate(entry.images)}
    names = {image.name: image.stem for image in entry.images}
    if value in stems:
        return value, stems[value]
    if value in names:
        stem = names[value]
        return stem, stems[stem]
    stem = Path(value).stem
    if stem in stems:
        return stem, stems[stem]
    raise ApiError(
        400,
        f"frame not found in series {entry.name}: {value}",
        f"available stems: {', '.join(stems)}",
    )


def _save_branch_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    action = _body_required_str(body, "action")
    phase = _body_required_str(body, "phase")
    start = _body_required_str(body, "start")
    end = _body_required_str(body, "end")
    index = _body_optional_int(body, "index")
    _validate_branch_fields(action, phase)

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        entry = mcp_ops._resolve_series(root, series)
        start_stem, start_index = _resolve_branch_stem(entry, start)
        end_stem, end_index = _resolve_branch_stem(entry, end)
        if end_index < start_index:
            start_stem, end_stem = end_stem, start_stem
        branch = Branch(
            action=action,
            phase=phase,
            start=start_stem,
            end=end_stem,
        )
        session = Session(root)
        meta = session.series_meta_for(entry.name)
        if index is not None:
            if index < 0 or index >= len(meta.branches):
                raise ApiError(
                    404,
                    f"branch index not found: {index}",
                    f"branches: {len(meta.branches)}",
                )
            meta.branches[index] = branch
            saved_index = int(index)
            created = False
        else:
            meta.branches.append(branch)
            saved_index = len(meta.branches) - 1
            created = True
        history_before = _capture_history_files(
            [session.store.series_meta_path]
        )
        session.save_series_meta(meta)
        _record_history(
            state,
            root,
            "更新动作分支" if not created else "新建动作分支",
            history_before,
        )
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "index": saved_index,
            "created": created,
            "branch": {**branch.to_dict(), "label": branch.label},
            "branches": _branch_rows(meta.branches),
        }


def _delete_branch_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    index = _body_required_int(body, "index")

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        entry = mcp_ops._resolve_series(root, series)
        session = Session(root)
        meta = session.series_meta_for(entry.name)
        if index < 0 or index >= len(meta.branches):
            raise ApiError(
                404,
                f"branch index not found: {index}",
                f"branches: {len(meta.branches)}",
            )
        removed = meta.branches.pop(index)
        history_before = _capture_history_files(
            [session.store.series_meta_path]
        )
        session.save_series_meta(meta)
        _record_history(state, root, "删除动作分支", history_before)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "index": index,
            "deleted": {**removed.to_dict(), "label": removed.label},
            "branches": _branch_rows(meta.branches),
        }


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


# ---------------------------------------------------------------------------
# Agent endpoints
# ---------------------------------------------------------------------------
def _agent_config_payload(state: ApiState) -> dict[str, Any]:
    return state.agent_manager.public_config()


def _agent_config_update_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    updates: dict[str, Any] = {}
    for key in ("enabled", "base_url", "model", "max_steps", "timeout_s"):
        if key in body and body.get(key) is not None:
            updates[key] = body[key]
    if body.get("clear_api_key") is True:
        updates["clear_api_key"] = True
    if "api_key" in body and body.get("api_key") is not None:
        updates["api_key"] = body["api_key"]
    return state.agent_manager.update_config(updates)


def _agent_test_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    overrides: dict[str, Any] = {}
    for key in ("base_url", "model", "api_key"):
        value = body.get(key)
        if isinstance(value, str) and value.strip():
            overrides[key] = value
    return state.agent_manager.test_connection(overrides)


def _agent_track_preflight_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    frame_count = _query_int(query, "frame_count", default=None)
    if frame_count is not None and int(frame_count) < 1:
        raise ApiError(
            400,
            "query parameter 'frame_count' must be >= 1",
            f"got frame_count={frame_count}",
        )
    return core_agent.preview_track_frames(
        subject,
        series,
        frame,
        frame_count,
        data_root=state.data_root,
    )


def _agent_test_capabilities_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    base = state.agent_manager.config()
    base_url = base.base_url
    raw_base_url = body.get("base_url")
    if isinstance(raw_base_url, str) and raw_base_url.strip():
        base_url = core_agent._normalize_base_url(raw_base_url)
    model = base.model
    raw_model = body.get("model")
    if isinstance(raw_model, str) and raw_model.strip():
        model = raw_model.strip()
    api_key = base.api_key
    raw_api_key = body.get("api_key")
    if isinstance(raw_api_key, str) and raw_api_key.strip():
        api_key = raw_api_key.strip()
    config = core_agent.AgentConfig(
        enabled=base.enabled,
        provider=base.provider,
        base_url=base_url,
        model=model,
        api_key=api_key,
        api_key_source=base.api_key_source,
        max_steps=base.max_steps,
        timeout_s=base.timeout_s,
    )
    return core_agent.test_vision_tool_calling(config)


def _agent_jobs_list_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=False)
    limit = _query_int(query, "limit", default=20) or 20
    jobs = state.agent_manager.list_jobs(subject=subject, limit=limit)
    return {"jobs": jobs}


def _agent_job_create_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    task = _body_required_str(body, "task")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    frame_count = _body_optional_int(body, "frame_count")
    vertebra = None
    if task == "annotate_vertebra":
        vertebra = _require_vertebra(body)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    active = state.agent_manager.active_job_for_subject(root.name)
    if active is not None:
        raise ApiError(
            409,
            "该对象已有助手任务正在运行",
            f"active job: {active.get('id')}",
        )
    try:
        return state.agent_manager.start_job(
            {
                "subject": root.name,
                "series": entry.name,
                "frame": image_path.name,
                "repeat": repeat,
                "task": task,
                "vertebra": vertebra,
                "frame_count": frame_count,
            }
        )
    except RuntimeError as exc:
        raise ApiError(409, str(exc), "agent job already running for subject") from exc


def _agent_job_get_payload(
    state: ApiState, job_id: str, query: dict[str, list[str]]
) -> dict[str, Any]:
    after = _query_int(query, "after", default=0) or 0
    job = state.agent_manager.get_job(job_id, after=after)
    if job is None:
        raise ApiError(404, "agent job not found", f"job id: {job_id}")
    return job


def _agent_job_cancel_payload(
    state: ApiState, job_id: str
) -> dict[str, Any]:
    job = state.agent_manager.cancel_job(job_id)
    if job is None:
        raise ApiError(404, "agent job not found", f"job id: {job_id}")
    return job


# ---------------------------------------------------------------------------
# HTTP server
# ---------------------------------------------------------------------------
class ApiRequestHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "LumbarLabelAPI/1.0"

    @property
    def api_state(self) -> ApiState:
        return self.server.api_state  # type: ignore[attr-defined]

    def log_message(self, format: str, *args: Any) -> None:
        text = format % args
        text = _TOKEN_QUERY_RE.sub(r"\1<redacted>", text)
        logger.debug("%s - %s", self.address_string(), text)

    # -- auth / CORS helpers ------------------------------------------------
    def _authorize_api_request(
        self, method: str, path: str, parsed: Any
    ) -> None:
        expected = _configured_api_token()
        if expected is None:
            return
        if method == "GET" and path == "/api/health":
            return
        if not (path == "/api" or path.startswith("/api/")):
            return
        candidates: list[str] = []
        header = self.headers.get("X-LumbarLabel-Token")
        if header is not None:
            candidates.append(header)
        query = parse_qs(parsed.query, keep_blank_values=True)
        candidates.extend(query.get("token", []))
        expected_bytes = expected.encode("utf-8")
        for candidate in candidates:
            if hmac.compare_digest(candidate.encode("utf-8"), expected_bytes):
                return
        raise ApiError(
            401,
            "unauthorized",
            "missing or invalid API token (X-LumbarLabel-Token or token query parameter)",
        )

    def _send_cors_headers(self) -> None:
        self.send_header("Vary", "Origin")
        origin = self.headers.get("Origin")
        if not origin or not _is_allowed_origin(origin):
            return
        self.send_header("Access-Control-Allow-Origin", origin)
        self.send_header(
            "Access-Control-Allow-Methods", "GET, POST, OPTIONS"
        )
        self.send_header(
            "Access-Control-Allow-Headers",
            "Content-Type, X-LumbarLabel-Token",
        )
        self.send_header("Access-Control-Max-Age", "86400")

    def _send_bytes(
        self,
        status: int,
        body: bytes,
        content_type: str,
        extra_headers: dict[str, str] | None = None,
    ) -> None:
        self.send_response(int(status))
        self._send_cors_headers()
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        if extra_headers:
            for key, value in extra_headers.items():
                self.send_header(key, value)
        self.end_headers()
        if self.command != "HEAD" and body:
            self.wfile.write(body)

    def _send_json(self, status: int, payload: Any) -> None:
        body = json.dumps(
            payload,
            ensure_ascii=False,
            allow_nan=False,
            default=_json_default,
        ).encode("utf-8")
        self._send_bytes(
            status,
            body,
            "application/json; charset=utf-8",
            {"Cache-Control": "no-store"},
        )

    def _send_error_payload(self, status: int, exc: BaseException) -> None:
        if isinstance(exc, ApiError):
            payload = {"error": exc.message, "detail": exc.detail}
        elif isinstance(exc, FileNotFoundError):
            payload = {
                "error": str(exc) or "not found",
                "detail": "resource not found",
            }
        elif isinstance(exc, PermissionError):
            payload = {
                "error": str(exc) or "permission denied",
                "detail": "access denied",
            }
        elif isinstance(exc, ValueError):
            payload = {
                "error": str(exc) or "invalid request",
                "detail": "invalid request",
            }
        elif isinstance(exc, OSError):
            text = str(exc) or "I/O error"
            if "外部修改" in text or "external" in text.lower():
                payload = {
                    "error": text,
                    "detail": "annotation file changed externally; reload the frame and retry",
                }
            else:
                payload = {"error": text, "detail": "internal I/O error"}
        else:
            message = str(exc) or type(exc).__name__
            payload = {
                "error": "internal server error",
                "detail": f"{type(exc).__name__}: {message}",
            }
        try:
            self._send_json(status, payload)
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass

    def _handle_exception(self, exc: BaseException) -> None:
        if isinstance(exc, (BrokenPipeError, ConnectionResetError)):
            return
        if isinstance(exc, ApiError):
            status = exc.status
        elif isinstance(exc, FileNotFoundError):
            status = 404
        elif isinstance(exc, PermissionError):
            status = 403
        elif isinstance(exc, ValueError):
            status = 400
        elif isinstance(exc, OSError):
            text = str(exc)
            status = (
                409
                if ("外部修改" in text or "external" in text.lower())
                else 500
            )
        else:
            status = 500
        if status >= 500:
            logger.error("API request failed: %s", exc)
            logger.debug("%s", traceback.format_exc())
        self._send_error_payload(status, exc)

    def _read_json_body(self) -> dict[str, Any]:
        raw_length = self.headers.get("Content-Length")
        if raw_length is None:
            raise ApiError(
                400,
                "request body is required",
                "Content-Length header is missing",
            )
        try:
            length = int(raw_length)
        except (TypeError, ValueError) as exc:
            raise ApiError(
                400, "invalid Content-Length header", f"got {raw_length!r}"
            ) from exc
        if length < 0:
            raise ApiError(
                400, "invalid Content-Length header", f"got {length}"
            )
        if length > MAX_BODY_BYTES:
            raise ApiError(
                413,
                "request body too large",
                f"maximum {MAX_BODY_BYTES} bytes",
            )
        raw = self.rfile.read(length) if length else b""
        if not raw:
            raise ApiError(
                400, "request body must be a JSON object", "empty request body"
            )
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ApiError(
                400, "request body must be UTF-8", str(exc)
            ) from exc
        try:
            data = json.loads(text)
        except json.JSONDecodeError as exc:
            raise ApiError(400, "invalid JSON request body", str(exc)) from exc
        if not isinstance(data, dict):
            raise ApiError(
                400,
                "request body must be a JSON object",
                f"got {type(data).__name__}",
            )
        return data

    # -- HTTP verbs ---------------------------------------------------------
    def do_OPTIONS(self) -> None:  # noqa: N802
        self.send_response(204)
        self._send_cors_headers()
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802
        try:
            parsed = urlsplit(self.path)
            path = parsed.path or "/"
            if path != "/":
                path = path.rstrip("/") or "/"
            if path == "/api" or path.startswith("/api/"):
                if path == "/api":
                    self._authorize_api_request("GET", path, parsed)
                    raise ApiError(404, "not found", f"unknown API endpoint: {path}")
                self._authorize_api_request("GET", path, parsed)
                query = parse_qs(parsed.query, keep_blank_values=True)
                self._handle_api_get(path, query)
            else:
                self._serve_static(parsed.path or "/")
        except (BrokenPipeError, ConnectionResetError):
            pass
        except BaseException as exc:  # noqa: BLE001 - converted to JSON errors
            self._handle_exception(exc)

    def do_POST(self) -> None:  # noqa: N802
        try:
            parsed = urlsplit(self.path)
            path = parsed.path or "/"
            if path != "/":
                path = path.rstrip("/") or "/"
            if not (path == "/api" or path.startswith("/api/")):
                raise ApiError(
                    404, "not found", f"unknown endpoint: {path}"
                )
            if path == "/api":
                self._authorize_api_request("POST", path, parsed)
                raise ApiError(404, "not found", f"unknown API endpoint: {path}")
            self._authorize_api_request("POST", path, parsed)
            body = self._read_json_body()
            self._handle_api_post(path, body)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except BaseException as exc:  # noqa: BLE001 - converted to JSON errors
            self._handle_exception(exc)

    # -- API routes ---------------------------------------------------------
    def _handle_api_get(
        self, path: str, query: dict[str, list[str]]
    ) -> None:
        state = self.api_state
        if path == "/api/health":
            self._send_json(200, _health_payload(state))
            return
        if path == "/api/subjects":
            self._send_json(200, _subjects_payload(state))
            return
        if path == "/api/series":
            self._send_json(200, _series_payload(state, query))
            return
        if path == "/api/frames":
            self._send_json(200, _frames_payload(state, query))
            return
        if path == "/api/context":
            self._send_json(200, _context_payload(state, query))
            return
        if path == "/api/image":
            data, content_type = _image_response(state, query)
            self._send_bytes(
                200,
                data,
                content_type,
                {"Cache-Control": "no-cache"},
            )
            return
        if path == "/api/template_atlas":
            data, content_type = _template_atlas_response(state, query)
            self._send_bytes(
                200, data, content_type, {"Cache-Control": "no-store"}
            )
            return
        if path == "/api/branches":
            self._send_json(200, _branches_payload(state, query))
            return
        if path == "/api/qc":
            self._send_json(200, _qc_payload(state, query))
            return
        if path == "/api/review/queue":
            self._send_json(200, _review_queue_payload(state, query))
            return
        if path == "/api/export/summary":
            self._send_json(200, _export_summary_payload(state, query))
            return
        if path == "/api/export":
            data, filename = _export_response(state, query)
            self._send_bytes(
                200,
                data,
                "application/zip",
                {
                    "Content-Disposition": _content_disposition(filename),
                    "Cache-Control": "no-store",
                },
            )
            return
        if path == "/api/repeats":
            self._send_json(200, _repeats_payload(state, query))
            return
        if path == "/api/repeats/compare":
            self._send_json(200, _repeat_compare_payload(state, query))
            return
        if path == "/api/repeats/aggregate":
            self._send_json(200, _repeat_aggregate_payload(state, query))
            return
        if path == "/api/history":
            self._send_json(200, _history_get_payload(state, query))
            return
        if path == "/api/agent/config":
            self._send_json(200, _agent_config_payload(state))
            return
        if path == "/api/agent/track_preflight":
            self._send_json(200, _agent_track_preflight_payload(state, query))
            return
        if path == "/api/agent/jobs":
            self._send_json(200, _agent_jobs_list_payload(state, query))
            return
        preview_match = re.fullmatch(r"/api/agent/jobs/([^/]+)/preview", path)
        if preview_match:
            job_id = unquote(preview_match.group(1))
            data = state.agent_manager.get_preview(job_id)
            if data is None:
                raise ApiError(
                    404,
                    "agent preview not available",
                    f"job id: {job_id}",
                )
            self._send_bytes(
                200,
                data,
                "image/png",
                {"Cache-Control": "no-store"},
            )
            return
        job_match = re.fullmatch(r"/api/agent/jobs/([^/]+)", path)
        if job_match:
            job_id = unquote(job_match.group(1))
            self._send_json(
                200, _agent_job_get_payload(state, job_id, query)
            )
            return
        raise ApiError(404, "not found", f"unknown API endpoint: {path}")

    def _handle_api_post(self, path: str, body: dict[str, Any]) -> None:
        state = self.api_state
        if path == "/api/resolve":
            self._send_json(200, _resolve_payload(state, body))
            return
        if path == "/api/guidance/suggest":
            self._send_json(200, _guidance_payload(state, body))
            return
        if path == "/api/measurements/save":
            self._send_json(200, _save_measurement_payload(state, body))
            return
        if path == "/api/measurements/confirm":
            self._send_json(200, _confirm_payload(state, body))
            return
        if path == "/api/measurements/delete":
            self._send_json(200, _delete_payload(state, body))
            return
        if path == "/api/measurements/batch_apply":
            self._send_json(200, _batch_apply_payload(state, body))
            return
        if path == "/api/measurements/carry":
            self._send_json(200, _carry_payload(state, body))
            return
        if path == "/api/missing":
            self._send_json(200, _mark_missing_payload(state, body))
            return
        if path == "/api/missing/clear":
            self._send_json(200, _clear_missing_payload(state, body))
            return
        if path == "/api/templates":
            self._send_json(200, _save_template_payload(state, body))
            return
        if path == "/api/templates/delete":
            self._send_json(200, _delete_template_payload(state, body))
            return
        if path == "/api/templates/select":
            with state.mutation_lock:
                self._send_json(200, _select_template_payload(state, body))
            return
        if path == "/api/branches":
            self._send_json(200, _save_branch_payload(state, body))
            return
        if path == "/api/branches/delete":
            self._send_json(200, _delete_branch_payload(state, body))
            return
        if path == "/api/repeats/delete":
            self._send_json(200, _delete_repeat_payload(state, body))
            return
        if path == "/api/history/undo":
            self._send_json(200, _history_step_payload(state, body, "undo"))
            return
        if path == "/api/history/redo":
            self._send_json(200, _history_step_payload(state, body, "redo"))
            return
        if path == "/api/agent/config":
            self._send_json(200, _agent_config_update_payload(state, body))
            return
        if path == "/api/agent/test":
            self._send_json(200, _agent_test_payload(state, body))
            return
        if path == "/api/agent/test_capabilities":
            self._send_json(200, _agent_test_capabilities_payload(state, body))
            return
        if path == "/api/agent/jobs":
            self._send_json(200, _agent_job_create_payload(state, body))
            return
        cancel_match = re.fullmatch(r"/api/agent/jobs/([^/]+)/cancel", path)
        if cancel_match:
            job_id = unquote(cancel_match.group(1))
            self._send_json(200, _agent_job_cancel_payload(state, job_id))
            return
        raise ApiError(404, "not found", f"unknown API endpoint: {path}")

    # -- static frontend ----------------------------------------------------
    def _serve_static(self, raw_path: str) -> None:
        state = self.api_state
        if state.static_dir is None:
            raise ApiError(
                404,
                "not found",
                "static frontend is not configured (start with --static)",
            )
        try:
            decoded = unquote(raw_path, encoding="utf-8", errors="strict")
        except UnicodeDecodeError as exc:
            raise ApiError(400, "invalid URL encoding", str(exc)) from exc
        if "\x00" in decoded:
            raise ApiError(400, "invalid URL path", "null byte in path")
        static_root = state.static_dir.resolve()
        relative = decoded.lstrip("/")
        if relative == "":
            target = (static_root / "index.html").resolve()
        else:
            candidate = (static_root / relative).resolve()
            try:
                candidate.relative_to(static_root)
            except ValueError as exc:
                raise ApiError(
                    403,
                    "forbidden static path",
                    f"path escapes static root: {decoded!r}",
                ) from exc
            if candidate.is_dir():
                target = (candidate / "index.html").resolve()
                try:
                    target.relative_to(static_root)
                except ValueError as exc:
                    raise ApiError(
                        403, "forbidden static path", "index escapes static root"
                    ) from exc
            else:
                target = candidate
        if target.is_file():
            self._send_static_file(target)
            return
        # SPA fallback for client-side routes (never for /api).
        index = (static_root / "index.html").resolve()
        if index.is_file():
            self._send_static_file(index)
            return
        raise ApiError(404, "not found", f"static file not found: {decoded!r}")

    def _send_static_file(self, path: Path) -> None:
        data = path.read_bytes()
        self._send_bytes(
            200,
            data,
            _content_type_for_static(path),
            {"Cache-Control": "no-cache"},
        )


class ApiHTTPServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, server_address, RequestHandlerClass, state: ApiState):
        self.api_state = state
        super().__init__(server_address, RequestHandlerClass)

    def server_close(self) -> None:
        try:
            self.api_state.agent_manager.shutdown()
        finally:
            super().server_close()


def create_server(
    state: ApiState,
    host: str = "127.0.0.1",
    port: int = 8765,
) -> ApiHTTPServer:
    if host not in {"127.0.0.1", "localhost"}:
        raise ValueError(
            "the LumbarLabel API only binds loopback addresses (127.0.0.1)"
        )
    return ApiHTTPServer((host, int(port)), ApiRequestHandler, state)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m lumbarlabel.api",
        description="Run the local LumbarLabel HTTP API sidecar (loopback only).",
    )
    parser.add_argument(
        "--host",
        default="127.0.0.1",
        help="loopback host to bind (default: 127.0.0.1)",
    )
    parser.add_argument(
        "--port",
        type=int,
        default=8765,
        help="port to listen on, 0 for an ephemeral port (default: 8765)",
    )
    parser.add_argument(
        "--data-root",
        default=None,
        help="subject data root (default: LUMBARLABEL_DATA_ROOT or project default)",
    )
    parser.add_argument(
        "--static",
        default=None,
        help="optional static frontend directory (e.g. frontend/dist)",
    )
    parser.add_argument(
        "--log-level",
        default="INFO",
        help="logging level (default: INFO)",
    )
    args = parser.parse_args(argv)
    if args.host not in {"127.0.0.1", "localhost"}:
        parser.error(
            "the API sidecar only binds loopback addresses (--host 127.0.0.1)"
        )
    if args.port < 0 or args.port > 65535:
        parser.error("--port must be between 0 and 65535")
    logging.basicConfig(
        level=getattr(logging, str(args.log_level).upper(), logging.INFO),
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )
    state = ApiState(data_root=args.data_root, static_dir=args.static)
    server = create_server(state, host=args.host, port=args.port)
    host, port = server.server_address[:2]
    print(
        f"LumbarLabel API listening on http://{host}:{port} "
        f"(data_root={state.data_root})",
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0
