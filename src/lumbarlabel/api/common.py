"""HTTP API error type, request parsing/validation helpers and content helpers."""
from __future__ import annotations

import math
import mimetypes
from pathlib import Path
from typing import Any
from urllib.parse import quote

from ..core import geometry
from ..core.models import VERTEBRAE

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


class ApiError(Exception):
    """HTTP error with an explicit status and JSON-friendly message."""

    def __init__(self, status: int, message: str, detail: str = "") -> None:
        super().__init__(message)
        self.status = int(status)
        self.message = str(message)
        self.detail = str(detail) if detail else self.message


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
