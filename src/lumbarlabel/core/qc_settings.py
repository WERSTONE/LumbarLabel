"""Per-subject QC thresholds and ignored QC issues.

Storage lives next to the other subject annotations in
``<subject>/.anno/qc_settings.json``.  Reads are deliberately tolerant: a
missing or corrupt file falls back to defaults without renaming/removing the
existing file.
"""
from __future__ import annotations

import json
import math
import os
from pathlib import Path
import threading
from typing import Any, Iterable
import uuid

from .models import now_iso

SCHEMA = "lumbarlabel/qc-settings/1"

DEFAULT_THRESHOLDS: dict[str, float] = {
    "angle_threshold": 25.0,
    "shift_ratio": 0.35,
    "lam_ratio": 0.15,
    "edge_threshold": 0.25,
}

THRESHOLD_RANGES: dict[str, tuple[float, float]] = {
    "angle_threshold": (1.0, 120.0),
    "shift_ratio": (0.05, 2.0),
    "lam_ratio": (0.02, 2.0),
    "edge_threshold": (0.0, 1.0),
}

_IGNORE_KEY_FIELDS = ("series", "frame", "vertebra", "kind")

_SETTINGS_LOCK = threading.RLock()


def settings_path(root: Path) -> Path:
    return Path(root) / ".anno" / "qc_settings.json"


def _validate_threshold(name: str, value: Any) -> float:
    if name not in DEFAULT_THRESHOLDS:
        raise ValueError(f"未知阈值字段：{name}")
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"阈值 {name} 必须是数字")
    try:
        number = float(value)
    except (OverflowError, ValueError, TypeError) as exc:
        raise ValueError(f"阈值 {name} 必须是有限数字") from exc
    if not math.isfinite(number):
        raise ValueError(f"阈值 {name} 必须是有限数字")
    low, high = THRESHOLD_RANGES[name]
    if number < low or number > high:
        raise ValueError(
            f"阈值 {name} 超出范围 {low:g}..{high:g}：{number:g}"
        )
    return number


def _normalize_thresholds(raw: Any) -> dict[str, float]:
    thresholds = dict(DEFAULT_THRESHOLDS)
    if isinstance(raw, dict):
        for key in DEFAULT_THRESHOLDS:
            if key not in raw:
                continue
            try:
                thresholds[key] = _validate_threshold(key, raw[key])
            except (ValueError, TypeError, OverflowError):
                continue
    return thresholds


def _normalize_ignored(raw: Any) -> list[dict[str, str]]:
    if not isinstance(raw, list):
        return []
    ignored: list[dict[str, str]] = []
    seen: set[tuple[str, ...]] = set()
    for item in raw:
        if not isinstance(item, dict):
            continue
        values: dict[str, str] = {}
        for field in _IGNORE_KEY_FIELDS:
            value = item.get(field)
            if not isinstance(value, str) or not value:
                break
            values[field] = value
        else:
            key = tuple(values[field] for field in _IGNORE_KEY_FIELDS)
            if key in seen:
                continue
            seen.add(key)
            note = item.get("note")
            created_at = item.get("created_at")
            ignored.append(
                {
                    "series": values["series"],
                    "frame": values["frame"],
                    "vertebra": values["vertebra"],
                    "kind": values["kind"],
                    "note": note if isinstance(note, str) else "",
                    "created_at": (
                        created_at
                        if isinstance(created_at, str) and created_at
                        else now_iso()
                    ),
                }
            )
    return ignored


def _load_settings_unlocked(root: Path) -> dict[str, Any]:
    path = settings_path(root)
    raw: Any = None
    try:
        if path.exists():
            raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError):
        raw = None
    if not isinstance(raw, dict):
        raw = {}
    return {
        "schema": SCHEMA,
        "thresholds": _normalize_thresholds(raw.get("thresholds")),
        "ignored": _normalize_ignored(raw.get("ignored")),
    }


def _write_settings_unlocked(root: Path, settings: dict[str, Any]) -> None:
    path = settings_path(root)
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(f".{path.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp")
    payload = {
        "schema": SCHEMA,
        "thresholds": dict(settings["thresholds"]),
        "ignored": [dict(item) for item in settings["ignored"]],
    }
    try:
        with open(temp, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False, indent=2)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temp, path)
    except BaseException:
        try:
            temp.unlink()
        except OSError:
            pass
        raise


def get_settings(root: Path) -> dict[str, Any]:
    """Return normalized settings (schema + thresholds + ignored list)."""
    with _SETTINGS_LOCK:
        return _load_settings_unlocked(Path(root))


def save_thresholds(root: Path, updates: dict[str, Any]) -> dict[str, Any]:
    """Validate and persist a partial threshold update, returning settings."""
    if not isinstance(updates, dict):
        raise ValueError("thresholds 必须是对象")
    validated: dict[str, float] = {}
    for name, value in updates.items():
        validated[str(name)] = _validate_threshold(str(name), value)
    with _SETTINGS_LOCK:
        settings = _load_settings_unlocked(Path(root))
        settings["thresholds"].update(validated)
        _write_settings_unlocked(Path(root), settings)
        return settings


def add_ignored(root: Path, item: dict[str, Any]) -> dict[str, Any]:
    """Add an ignored-QC rule; duplicate keys are idempotent."""
    if not isinstance(item, dict):
        raise ValueError("ignore 项必须是对象")
    values: dict[str, str] = {}
    for field in _IGNORE_KEY_FIELDS:
        value = item.get(field)
        if not isinstance(value, str) or not value.strip():
            raise ValueError(f"忽略项缺少必填字段：{field}")
        values[field] = value
    note = item.get("note")
    if note is None:
        note = ""
    if not isinstance(note, str):
        raise ValueError("忽略项 note 必须是字符串")
    entry = {
        "series": values["series"],
        "frame": values["frame"],
        "vertebra": values["vertebra"],
        "kind": values["kind"],
        "note": note,
        "created_at": now_iso(),
    }
    key = tuple(values[field] for field in _IGNORE_KEY_FIELDS)
    with _SETTINGS_LOCK:
        settings = _load_settings_unlocked(Path(root))
        existing = {
            tuple(str(skip.get(field, "")) for field in _IGNORE_KEY_FIELDS)
            for skip in settings["ignored"]
        }
        if key not in existing:
            settings["ignored"].append(entry)
            _write_settings_unlocked(Path(root), settings)
        return settings


def clear_ignored(root: Path) -> dict[str, Any]:
    with _SETTINGS_LOCK:
        settings = _load_settings_unlocked(Path(root))
        if settings["ignored"]:
            settings["ignored"] = []
            _write_settings_unlocked(Path(root), settings)
        else:
            settings["ignored"] = []
        return settings


def _issue_key(issue: Any) -> tuple[str, ...]:
    if isinstance(issue, dict):
        raw = [issue.get(field) for field in _IGNORE_KEY_FIELDS]
    else:
        raw = [getattr(issue, field, None) for field in _IGNORE_KEY_FIELDS]
    return tuple("" if value is None else str(value) for value in raw)


def filter_issues(
    issues: Iterable[Any], ignored: Iterable[dict[str, Any]]
) -> list[Any]:
    ignored_keys = set()
    for item in ignored or []:
        if not isinstance(item, dict):
            continue
        key = tuple(str(item.get(field, "")) for field in _IGNORE_KEY_FIELDS)
        if all(key):
            ignored_keys.add(key)
    return [issue for issue in issues if _issue_key(issue) not in ignored_keys]


def threshold_kwargs(thresholds: dict[str, Any] | None) -> dict[str, float]:
    values = _normalize_thresholds(thresholds)
    return {name: values[name] for name in DEFAULT_THRESHOLDS}
