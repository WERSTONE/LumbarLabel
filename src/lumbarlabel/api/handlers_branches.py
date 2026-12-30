"""Action/phase branch listing and editing endpoints."""
from __future__ import annotations

from pathlib import Path
from typing import Any

from ..core import mcp_ops
from ..core.series import ACTIONS, PHASES, Branch
from ..core.session import Session
from .common import (
    ApiError,
    _body_optional_int,
    _body_required_int,
    _body_required_str,
    _query_value,
)
from .history import _capture_history_files, _record_history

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
            series=entry.name,
            frame=None,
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
        _record_history(
            state,
            root,
            "删除动作分支",
            history_before,
            series=entry.name,
            frame=None,
        )
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "index": index,
            "deleted": {**removed.to_dict(), "label": removed.label},
            "branches": _branch_rows(meta.branches),
        }
