"""Per-subject in-memory undo/redo history and snapshot helpers."""
from __future__ import annotations

from contextlib import ExitStack
from dataclasses import dataclass, field
import os
from pathlib import Path
from typing import Any
import uuid

from ..core import mcp_ops
from ..core.models import now_iso
from ..core.session import Session
from ..core.store import file_lock, remove_annotation_file, scan_subject
from .common import (
    ApiError,
    _body_required_int,
    _body_required_str,
    _parse_repeat,
    _query_value,
)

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
    created_at: str = field(default_factory=now_iso)
    series: str | None = None
    frame: str | None = None


class _HistoryState:
    def __init__(self) -> None:
        self.undo: list[_HistoryEntry] = []
        self.redo: list[_HistoryEntry] = []


HISTORY_LIMIT = 30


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


def _restore_history_files(
    snapshots: list[_FileSnapshot], *, locked: bool = False
) -> None:
    for snapshot in snapshots:
        path = snapshot.path
        stack = ExitStack()
        if not locked:
            stack.enter_context(file_lock(path))
        try:
            with stack:
                if snapshot.existed:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    temp = path.with_name(
                        f".{path.name}.restore-{uuid.uuid4().hex}"
                    )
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
    *,
    series: str | None = None,
    frame: str | None = None,
) -> bool:
    after = _capture_history_files([snapshot.path for snapshot in before])
    if _snapshots_match(before, after):
        return False
    entry = _HistoryEntry(
        label=label,
        before=before,
        after=after,
        series=series,
        frame=frame,
    )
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


def _history_apply_step(
    state: ApiState, root: Path, direction: str
) -> tuple[_HistoryEntry, dict[str, Any]]:
    """Apply one undo/redo step; caller must hold ``state.mutation_lock``."""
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
    expected = entry.after if direction == "undo" else entry.before
    target_snapshots = entry.before if direction == "undo" else entry.after
    paths = [snapshot.path for snapshot in expected]
    with ExitStack() as locks:
        for path in paths:
            locks.enter_context(file_lock(path))
        current = _capture_history_files(paths)
        if not _snapshots_match(expected, current):
            raise ApiError(
                409,
                "标注文件已被外部修改，无法撤销/重做；请先重新载入当前帧",
                "annotation files changed since this history step; "
                "history preserved, reload and retry",
            )
        _restore_history_files(target_snapshots, locked=True)
    with state._history_lock:
        source.pop()
        target.append(entry)
        summary = _history_state_payload(history)
    return entry, summary


def _history_step_payload(
    state: ApiState, body: dict[str, Any], direction: str
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        entry, summary = _history_apply_step(state, root, direction)
        return {
            "ok": True,
            "subject": root.name,
            "action": entry.label,
            "history": summary,
        }


def _history_log_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    history = state.history_for(root)
    with state._history_lock:
        undo_entries = list(history.undo)
        redo_entries = list(history.redo)
        summary = _history_state_payload(history)
    entries: list[dict[str, Any]] = []
    for entry in undo_entries:
        entries.append(
            {
                "index": len(entries),
                "label": entry.label,
                "created_at": entry.created_at,
                "state": "applied",
                "series": entry.series,
                "frame": entry.frame,
            }
        )
    for entry in reversed(redo_entries):
        entries.append(
            {
                "index": len(entries),
                "label": entry.label,
                "created_at": entry.created_at,
                "state": "undone",
                "series": entry.series,
                "frame": entry.frame,
            }
        )
    return {
        "subject": root.name,
        **summary,
        "position": len(undo_entries),
        "entries": entries,
    }


def _history_jump_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    position = _body_required_int(body, "position")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        history = state.history_for(root)
        with state._history_lock:
            total = len(history.undo) + len(history.redo)
            current = len(history.undo)
        if position < 0 or position > total:
            raise ApiError(
                400,
                f"历史位置超出范围：{position}",
                f"valid range: 0..{total}",
            )
        while current != position:
            direction = "undo" if current > position else "redo"
            _history_apply_step(state, root, direction)
            with state._history_lock:
                current = len(history.undo)
        summary = _history_summary(state, root)
        return {
            "ok": True,
            "subject": root.name,
            "action": f"跳到历史位置 {position}",
            "history": summary,
            "position": position,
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
            remove_annotation_file(path)
        _record_history(state, root, f"删除盲标 {repeat}", before)
        return {
            "ok": True,
            "subject": root.name,
            "repeat": repeat,
            "deleted": len(paths),
            "history": _history_summary(state, root),
        }
