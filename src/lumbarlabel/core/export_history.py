"""Persistent export history stored in the app config directory."""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import threading
from typing import Any
import uuid

from .app_settings import config_dir
from .models import now_iso

SCHEMA = "lumbarlabel/export-history/1"
MAX_ENTRIES = 100

_HISTORY_LOCK = threading.Lock()


def safe_subject_name(subject: str) -> str:
    """Return a filesystem-safe subject name matching the frontend rules."""
    text = str(subject)
    text = re.sub(r'[\\/:*?"<>|\x00-\x1f]+', "_", text)
    text = re.sub(r"^[.\s]+|[.\s]+$", "", text)
    return text or "export"


def export_filename(
    subject: str, format_name: str, confirmed_only: bool = False
) -> str:
    """Build the download/export-history filename for one export request."""
    safe = safe_subject_name(subject)
    suffix = "_confirmed" if confirmed_only else ""
    if format_name == "qc_report":
        return f"{safe}_qc_report.html"
    if format_name == "csv":
        return f"{safe}{suffix}_measurements.csv.zip"
    if format_name == "labelme":
        return f"{safe}{suffix}_labelme.zip"
    if format_name == "branches":
        return f"{safe}{suffix}_branches.csv.zip"
    return f"{safe}{suffix}_all.zip"


def history_path() -> Path:
    return config_dir() / "export_history.json"


def _read_entries_unlocked() -> list[dict[str, Any]]:
    path = history_path()
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (FileNotFoundError, OSError, json.JSONDecodeError, UnicodeDecodeError, ValueError):
        return []
    if not isinstance(payload, dict):
        return []
    raw = payload.get("entries")
    if not isinstance(raw, list):
        return []
    entries: list[dict[str, Any]] = []
    for item in raw:
        if isinstance(item, dict):
            entries.append(dict(item))
    return entries[:MAX_ENTRIES]


def _write_entries_unlocked(entries: list[dict[str, Any]]) -> None:
    path = history_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(f".{path.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp")
    payload = {"schema": SCHEMA, "entries": entries[:MAX_ENTRIES]}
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


def append_entry(
    subject: str,
    format: str,
    filename: str,
    confirmed_only: bool = False,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> dict[str, Any]:
    """Append one export entry (newest first). Never raises on IO failure."""
    entry: dict[str, Any] = {
        "id": str(uuid.uuid4()),
        "subject": str(subject),
        "format": str(format),
        "series": series,
        "frame_start": frame_start,
        "frame_end": frame_end,
        "confirmed_only": bool(confirmed_only),
        "filename": str(filename),
        "created_at": now_iso(),
    }
    try:
        with _HISTORY_LOCK:
            entries = _read_entries_unlocked()
            entries.insert(0, entry)
            _write_entries_unlocked(entries[:MAX_ENTRIES])
    except Exception:
        # History is best-effort; export must still succeed.
        pass
    return entry


def list_entries(
    subject: str | None = None, limit: int = 20
) -> list[dict[str, Any]]:
    """Return newest-first history entries, optionally filtered by subject."""
    try:
        with _HISTORY_LOCK:
            entries = _read_entries_unlocked()
    except Exception:
        return []
    if subject is not None:
        entries = [item for item in entries if item.get("subject") == subject]
    try:
        count = int(limit)
    except (TypeError, ValueError):
        count = 20
    if count <= 0:
        return []
    return [dict(item) for item in entries[:count]]
