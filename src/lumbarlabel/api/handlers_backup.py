"""Backup status, create and restore endpoints for subject annotations."""
from __future__ import annotations

from typing import Any

from ..core import mcp_ops
from ..core.backup import (
    active_annotation_paths,
    backup_restore_paths,
    create_subject_backup,
    restore_subject_backup,
    subject_health,
)
from .common import ApiError, _body_required_str, _query_value


def _backup_status_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    health = subject_health(root)
    return {
        "subject": root.name,
        "health": {
            "ok": health["ok"],
            "issue_count": health["issue_count"],
            "issues": health["issues"],
            "truncated": health["truncated"],
        },
        "backups": health["backups"],
        "last_backup": health["last_backup"],
    }


def _backup_create_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        backup = create_subject_backup(root)
    return {
        "ok": True,
        "subject": root.name,
        "backup": backup,
    }


def _backup_restore_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    name = _body_required_str(body, "name")
    if body.get("overwrite_confirmed") is not True:
        raise ApiError(
            409,
            "恢复备份会覆盖当前标注（包括已确认记录）",
            "请显式传入 overwrite_confirmed: true 以确认覆盖已确认记录",
        )
    # Local import avoids an import cycle between handler modules.
    from .history import _capture_history_files, _history_summary, _record_history

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        try:
            target_paths = backup_restore_paths(root, name)
        except FileNotFoundError as exc:
            raise ApiError(404, "备份不存在", str(exc)) from exc
        except ValueError as exc:
            raise ApiError(400, "无效的备份", str(exc)) from exc
        paths = list(active_annotation_paths(root))
        paths.extend(target_paths)
        history_before = _capture_history_files(paths)
        try:
            result = restore_subject_backup(root, name, auto_backup=True)
        except FileNotFoundError as exc:
            raise ApiError(404, "备份不存在", str(exc)) from exc
        except ValueError as exc:
            raise ApiError(400, "无法恢复备份", str(exc)) from exc
        _record_history(state, root, f"恢复备份：{name}", history_before)
        history = _history_summary(state, root)
        return {
            "ok": True,
            "subject": root.name,
            "restored_from": result["restored_from"],
            "restored_files": result["restored_files"],
            "safety_backup": result["safety_backup"],
            "files": result["files"],
            "history": history,
        }
