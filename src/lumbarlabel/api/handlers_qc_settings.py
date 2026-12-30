"""QC threshold settings and ignored-issue endpoints."""
from __future__ import annotations

from typing import Any

from ..core import mcp_ops, qc_settings
from .common import (
    ApiError,
    _body_optional_str,
    _body_required_str,
    _query_value,
)


def _settings_payload(root, settings: dict[str, Any]) -> dict[str, Any]:
    return {
        "subject": root.name,
        "thresholds": dict(settings["thresholds"]),
        "ignored": [dict(item) for item in settings["ignored"]],
    }


def _qc_settings_get_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    return _settings_payload(root, qc_settings.get_settings(root))


def _qc_settings_update_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    thresholds = body.get("thresholds")
    if not isinstance(thresholds, dict):
        raise ApiError(
            400,
            "field 'thresholds' must be an object",
            f"got {type(thresholds).__name__}",
        )
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        try:
            settings = qc_settings.save_thresholds(root, thresholds)
        except (ValueError, TypeError) as exc:
            raise ApiError(400, "无效的 QC 阈值设置", str(exc)) from exc
    return _settings_payload(root, settings)


def _qc_ignore_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _body_required_str(body, "vertebra")
    kind = _body_required_str(body, "kind")
    note = _body_optional_str(body, "note", default="")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        try:
            settings = qc_settings.add_ignored(
                root,
                {
                    "series": series,
                    "frame": frame,
                    "vertebra": vertebra,
                    "kind": kind,
                    "note": note or "",
                },
            )
        except (ValueError, TypeError) as exc:
            raise ApiError(400, "无法添加 QC 忽略规则", str(exc)) from exc
    return _settings_payload(root, settings)


def _qc_ignore_clear_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        settings = qc_settings.clear_ignored(root)
    return _settings_payload(root, settings)
