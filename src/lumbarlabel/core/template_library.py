"""Shared local template library stored in the app config directory.

The library is intentionally independent of any single data root or subject.
It lives at ``config_dir()/template_library.json`` and stores snapshots of
templates exported from subjects, so they can be imported into other subjects.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import threading
from typing import Any
import uuid

from .app_settings import config_dir
from .models import Template, VERTEBRAE, now_iso
from .session import Session

LIBRARY_SCHEMA = "lumbarlabel/template-library/1"
LIBRARY_FILENAME = "template_library.json"
MAX_NAME_LENGTH = 80
MAX_ENTRIES = 100

_LIBRARY_LOCK = threading.RLock()


class TemplateLibraryConflictError(ValueError):
    """Raised when saving a duplicate name without ``overwrite=True``."""


def library_path() -> Path:
    return config_dir() / LIBRARY_FILENAME


def _empty_library() -> dict[str, Any]:
    return {"schema": LIBRARY_SCHEMA, "entries": []}


def _normalize_entry(raw: Any) -> dict[str, Any] | None:
    if not isinstance(raw, dict):
        return None
    entry_id = raw.get("id")
    name = raw.get("name")
    if not isinstance(entry_id, str) or not entry_id:
        return None
    if not isinstance(name, str) or not name:
        return None
    templates = raw.get("templates")
    if not isinstance(templates, dict):
        return None
    vertebrae = raw.get("vertebrae")
    if not isinstance(vertebrae, list):
        vertebrae = []
    normalized_templates: dict[str, list[dict[str, Any]]] = {}
    for level, items in templates.items():
        if not isinstance(level, str) or not isinstance(items, list):
            continue
        valid_items = [item for item in items if isinstance(item, dict)]
        if valid_items:
            normalized_templates[level] = valid_items
    if not normalized_templates:
        return None
    source_subject = raw.get("source_subject")
    created_at = raw.get("created_at")
    return {
        "id": entry_id,
        "name": name,
        "source_subject": source_subject if isinstance(source_subject, str) else "",
        "created_at": created_at if isinstance(created_at, str) else "",
        "vertebrae": [str(level) for level in vertebrae if isinstance(level, str)],
        "templates": normalized_templates,
    }


def _load_library_unlocked() -> dict[str, Any]:
    path = library_path()
    try:
        text = path.read_text(encoding="utf-8")
    except (FileNotFoundError, OSError, UnicodeDecodeError):
        return _empty_library()
    try:
        payload = json.loads(text)
    except (json.JSONDecodeError, ValueError, RecursionError):
        return _empty_library()
    if not isinstance(payload, dict):
        return _empty_library()
    if payload.get("schema") != LIBRARY_SCHEMA:
        return _empty_library()
    raw_entries = payload.get("entries")
    if not isinstance(raw_entries, list):
        return _empty_library()
    entries: list[dict[str, Any]] = []
    for raw in raw_entries:
        entry = _normalize_entry(raw)
        if entry is not None:
            entries.append(entry)
    return {"schema": LIBRARY_SCHEMA, "entries": entries}


def _write_library_unlocked(entries: list[dict[str, Any]]) -> None:
    path = library_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = {"schema": LIBRARY_SCHEMA, "entries": entries}
    temp = path.with_name(f"{path.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp")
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


def load_library() -> dict[str, Any]:
    """Return the library payload; missing/corrupt files yield empty entries."""
    with _LIBRARY_LOCK:
        return _load_library_unlocked()


def list_entries() -> list[dict[str, Any]]:
    """List entries newest first by ``created_at`` (then id for stability)."""
    with _LIBRARY_LOCK:
        entries = _load_library_unlocked()["entries"]
    return sorted(
        entries,
        key=lambda item: (str(item.get("created_at") or ""), str(item.get("id") or "")),
        reverse=True,
    )


def get_entry(entry_id: str) -> dict[str, Any] | None:
    with _LIBRARY_LOCK:
        for entry in _load_library_unlocked()["entries"]:
            if entry.get("id") == entry_id:
                return entry
    return None


def _validate_name(name: Any) -> str:
    if not isinstance(name, str):
        raise ValueError("template library name must be a string")
    cleaned = name.strip()
    if not cleaned:
        raise ValueError("template library name must not be empty")
    if len(cleaned) > MAX_NAME_LENGTH:
        raise ValueError(
            f"template library name is too long (max {MAX_NAME_LENGTH} characters)"
        )
    return cleaned


def _validate_vertebrae(vertebrae: list[str] | None) -> list[str]:
    if vertebrae is None:
        return list(VERTEBRAE)
    if not isinstance(vertebrae, (list, tuple)):
        raise ValueError("vertebrae must be a list of vertebra names")
    levels: list[str] = []
    for item in vertebrae:
        if not isinstance(item, str) or item not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {item!r}")
        if item not in levels:
            levels.append(item)
    return levels


def _collect_templates(
    session: Session, levels: list[str]
) -> tuple[list[str], dict[str, list[dict[str, Any]]]]:
    vertebrae: list[str] = []
    templates: dict[str, list[dict[str, Any]]] = {}
    for level in levels:
        active = session.template(level)
        variants = session.template_variants_for(level)
        if not variants and active is not None:
            variants = [active]
        if not variants:
            continue
        rows: list[dict[str, Any]] = []
        for item in variants:
            payload = item.to_dict()
            payload["active"] = bool(
                active is not None
                and item.source_image == active.source_image
                and int(item.version) == int(active.version)
            )
            rows.append(payload)
        vertebrae.append(level)
        templates[level] = rows
    return vertebrae, templates


def save_entry(
    root_or_session: Session | Path | str,
    name: str,
    vertebrae: list[str] | None = None,
    overwrite: bool = False,
) -> dict[str, Any]:
    """Save a snapshot of a subject's templates into the shared library.

    ``overwrite=True`` replaces the existing entry with the same trimmed name
    while keeping its original ``id``.
    """
    cleaned_name = _validate_name(name)
    levels = _validate_vertebrae(vertebrae)
    if isinstance(root_or_session, Session):
        session = root_or_session
    else:
        root = Path(root_or_session).resolve()
        session = Session(root)
    selected_vertebrae, templates = _collect_templates(session, levels)
    if not selected_vertebrae:
        raise ValueError("no templates selected for the requested vertebrae")

    with _LIBRARY_LOCK:
        payload = _load_library_unlocked()
        entries = list(payload["entries"])
        existing_index = next(
            (
                index
                for index, item in enumerate(entries)
                if str(item.get("name") or "").strip() == cleaned_name
            ),
            None,
        )
        if existing_index is not None and not overwrite:
            raise TemplateLibraryConflictError(
                f"template library entry already exists: {cleaned_name}"
            )
        if existing_index is None:
            if len(entries) >= MAX_ENTRIES:
                raise ValueError(
                    f"template library is full (max {MAX_ENTRIES} entries)"
                )
            entry: dict[str, Any] = {
                "id": uuid.uuid4().hex[:10],
                "name": cleaned_name,
                "source_subject": session.root.name,
                "created_at": now_iso(),
                "vertebrae": selected_vertebrae,
                "templates": templates,
            }
            entries.append(entry)
        else:
            previous = entries[existing_index]
            entry = {
                "id": previous["id"],
                "name": cleaned_name,
                "source_subject": session.root.name,
                "created_at": now_iso(),
                "vertebrae": selected_vertebrae,
                "templates": templates,
            }
            entries[existing_index] = entry
        _write_library_unlocked(entries)
    return entry


def delete_entry(entry_id: str) -> bool:
    """Delete an entry by id; return False when it does not exist."""
    with _LIBRARY_LOCK:
        payload = _load_library_unlocked()
        entries = payload["entries"]
        remaining = [entry for entry in entries if entry.get("id") != entry_id]
        if len(remaining) == len(entries):
            return False
        _write_library_unlocked(remaining)
        return True
