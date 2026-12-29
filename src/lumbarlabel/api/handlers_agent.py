"""Agent configuration, capability probe and job HTTP handlers."""
from __future__ import annotations

from typing import Any

from ..core import agent as core_agent
from ..core import mcp_ops
from .common import (
    ApiError,
    _body_optional_int,
    _body_required_str,
    _parse_repeat,
    _query_int,
    _query_value,
    _require_vertebra,
)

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
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    if repeat is not None:
        raise ApiError(
            400,
            "blind repeat scope does not support batch tracking preflight",
            "batch tracking is only available on primary annotations",
        )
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
    base_url_changed = False
    raw_base_url = body.get("base_url")
    if isinstance(raw_base_url, str) and raw_base_url.strip():
        base_url = core_agent._normalize_base_url(raw_base_url)
        base_url_changed = (
            base_url.rstrip("/") != base.base_url.strip().rstrip("/")
        )
    model = base.model
    raw_model = body.get("model")
    if isinstance(raw_model, str) and raw_model.strip():
        model = raw_model.strip()
    raw_api_key = body.get("api_key")
    if isinstance(raw_api_key, str) and raw_api_key.strip():
        api_key = raw_api_key.strip()
    elif base_url_changed:
        api_key = ""
    else:
        api_key = base.api_key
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
    active = state.agent_manager.active_job_for_subject(root.name, root=root)
    if active is not None:
        raise ApiError(
            409,
            "该对象已有 AI 助手任务正在运行",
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


def _agent_job_retry_payload(
    state: ApiState, job_id: str
) -> dict[str, Any]:
    try:
        job = state.agent_manager.retry_job(job_id)
    except RuntimeError as exc:
        raise ApiError(
            409, str(exc), "agent job cannot be retried"
        ) from exc
    except ValueError as exc:
        raise ApiError(
            400, str(exc), "agent job cannot be retried"
        ) from exc
    except FileNotFoundError as exc:
        raise ApiError(
            404, str(exc), "agent job cannot be retried"
        ) from exc
    if job is None:
        raise ApiError(404, "agent job not found", f"job id: {job_id}")
    return job
