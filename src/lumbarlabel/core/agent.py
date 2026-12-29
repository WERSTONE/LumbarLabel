"""Built-in, opt-in visual annotation agent runtime.

The runtime executes the same core operations as the MCP server, but is invoked
from the desktop UI through the local API sidecar.  Safety rules are enforced
here, not by the model prompt:

* all writes are ``review_state="draft"`` and ``source="llm"``;
* confirmed records are never overwritten or deleted;
* review jobs only receive read-only tools;
* render previews never leak primary annotations in repeat/blind scope;
* a job's writes are grouped into a single in-memory undo entry by the API.
"""
from __future__ import annotations

import base64
import io
import json
import logging
import os
import shutil
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable
from urllib import error as urlerror
from urllib import request as urlrequest
from urllib.parse import urlparse

from PIL import Image, ImageDraw

from . import mcp_ops
from .imaging import load_gray
from .models import (
    MissingRecord,
    VERTEBRAE,
    frame_status,
)
from .session import Session

logger = logging.getLogger("lumbarlabel.agent")

DEFAULT_BASE_URL = "https://api.openai.com/v1"
DEFAULT_MAX_STEPS = 12
DEFAULT_TIMEOUT_S = 90
MAX_JOBS = 24
DEFAULT_TRACK_FRAMES = 3
MAX_TRACK_FRAMES = 10

_TASKS = {"annotate_vertebra", "annotate_frame", "review", "track_frames"}


def _track_steps_per_frame(config: "AgentConfig") -> int:
    return max(2, min(int(config.max_steps), 5))


class ProviderError(RuntimeError):
    """Provider/network error with a user-safe message."""

    def __init__(self, message: str, *, status: int | None = None) -> None:
        super().__init__(message)
        self.status = status


# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------
@dataclass
class AgentConfig:
    enabled: bool = False
    provider: str = "openai_compatible"
    base_url: str = DEFAULT_BASE_URL
    model: str = ""
    api_key: str = ""
    api_key_source: str = "none"
    max_steps: int = DEFAULT_MAX_STEPS
    timeout_s: int = DEFAULT_TIMEOUT_S


def default_config_path() -> Path:
    raw = os.environ.get("LUMBARLABEL_AGENT_CONFIG")
    if raw:
        return Path(raw).expanduser()
    config_dir = os.environ.get("LUMBARLABEL_CONFIG_DIR")
    base = Path(config_dir).expanduser() if config_dir else Path.home() / ".lumbarlabel"
    return base / "agent.json"


def _env_bool(name: str, default: bool | None = None) -> bool | None:
    raw = os.environ.get(name)
    if raw is None or raw.strip() == "":
        return default
    return raw.strip().lower() in {"1", "true", "yes", "on"}


def _clamp_int(value: Any, low: int, high: int, fallback: int) -> int:
    try:
        number = int(value)
    except (TypeError, ValueError):
        return fallback
    return max(low, min(high, number))


def _read_config_file(path: Path | None = None) -> dict[str, Any]:
    target = path or default_config_path()
    try:
        raw = json.loads(target.read_text(encoding="utf-8"))
    except (FileNotFoundError, OSError, json.JSONDecodeError, UnicodeDecodeError):
        return {}
    return raw if isinstance(raw, dict) else {}


def _normalize_base_url(value: str) -> str:
    text = str(value).strip()
    if not text:
        raise ValueError("Base URL 不能为空")
    parsed = urlparse(text)
    if parsed.scheme not in {"http", "https"} or not parsed.netloc:
        raise ValueError("Base URL 必须是 http(s) 地址")
    return text.rstrip("/")


def load_config(path: Path | None = None) -> AgentConfig:
    data = _read_config_file(path)
    env_enabled = _env_bool("LUMBARLABEL_AGENT_ENABLED")
    enabled = env_enabled if env_enabled is not None else bool(data.get("enabled", False))
    base_url = os.environ.get("LUMBARLABEL_AGENT_BASE_URL") or str(
        data.get("base_url") or DEFAULT_BASE_URL
    )
    model = os.environ.get("LUMBARLABEL_AGENT_MODEL") or str(data.get("model") or "")
    env_key = os.environ.get("LUMBARLABEL_AGENT_API_KEY") or ""
    file_key = str(data.get("api_key") or "")
    api_key = env_key or file_key
    key_source = "env" if env_key else ("file" if file_key else "none")
    max_steps = _clamp_int(
        os.environ.get("LUMBARLABEL_AGENT_MAX_STEPS") or data.get("max_steps"),
        2,
        40,
        DEFAULT_MAX_STEPS,
    )
    timeout_s = _clamp_int(
        os.environ.get("LUMBARLABEL_AGENT_TIMEOUT_S") or data.get("timeout_s"),
        10,
        300,
        DEFAULT_TIMEOUT_S,
    )
    return AgentConfig(
        enabled=enabled,
        provider="openai_compatible",
        base_url=base_url.strip().rstrip("/") or DEFAULT_BASE_URL,
        model=model.strip(),
        api_key=api_key.strip(),
        api_key_source=key_source,
        max_steps=max_steps,
        timeout_s=timeout_s,
    )


def config_to_public(config: AgentConfig) -> dict[str, Any]:
    return {
        "enabled": bool(config.enabled),
        "configured": bool(config.enabled and config.base_url and config.model),
        "provider": config.provider,
        "base_url": config.base_url,
        "model": config.model,
        "has_api_key": bool(config.api_key),
        "key_source": config.api_key_source,
        "max_steps": int(config.max_steps),
        "timeout_s": int(config.timeout_s),
    }


def save_config(updates: dict[str, Any], path: Path | None = None) -> AgentConfig:
    target = path or default_config_path()
    data = _read_config_file(target)
    if "enabled" in updates and updates.get("enabled") is not None:
        if not isinstance(updates["enabled"], bool):
            raise ValueError("enabled 必须是布尔值")
        data["enabled"] = updates["enabled"]
    if "base_url" in updates and updates.get("base_url") is not None:
        if not isinstance(updates["base_url"], str):
            raise ValueError("base_url 必须是字符串")
        raw_url = updates["base_url"].strip()
        data["base_url"] = _normalize_base_url(raw_url) if raw_url else DEFAULT_BASE_URL
    if "model" in updates and updates.get("model") is not None:
        if not isinstance(updates["model"], str):
            raise ValueError("model 必须是字符串")
        model = updates["model"].strip()
        if len(model) > 200:
            raise ValueError("model 不能超过 200 个字符")
        data["model"] = model
    if "max_steps" in updates and updates.get("max_steps") is not None:
        data["max_steps"] = _clamp_int(updates["max_steps"], 2, 40, DEFAULT_MAX_STEPS)
    if "timeout_s" in updates and updates.get("timeout_s") is not None:
        data["timeout_s"] = _clamp_int(updates["timeout_s"], 10, 300, DEFAULT_TIMEOUT_S)
    if updates.get("clear_api_key"):
        data["api_key"] = ""
    elif "api_key" in updates and updates.get("api_key") is not None:
        if not isinstance(updates["api_key"], str):
            raise ValueError("api_key 必须是字符串")
        key = updates["api_key"].strip()
        if len(key) > 500:
            raise ValueError("api_key 过长")
        if key:
            data["api_key"] = key
        elif updates.get("clear_api_key"):
            data["api_key"] = ""
    target.parent.mkdir(parents=True, exist_ok=True)
    temp = target.with_suffix(target.suffix + ".tmp")
    temp.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
    try:
        os.chmod(temp, 0o600)
    except OSError:
        pass
    os.replace(temp, target)
    return load_config(target)


# ---------------------------------------------------------------------------
# OpenAI-compatible provider
# ---------------------------------------------------------------------------
def _chat_url(base_url: str) -> str:
    base = base_url.rstrip("/")
    if base.endswith("/chat/completions"):
        return base
    return f"{base}/chat/completions"


def _models_url(base_url: str) -> str:
    base = base_url.rstrip("/")
    if base.endswith("/chat/completions"):
        base = base[: -len("/chat/completions")]
    return f"{base}/models"


def _auth_headers(api_key: str) -> dict[str, str]:
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    return headers


def _http_json(
    url: str,
    *,
    payload: dict[str, Any] | None = None,
    api_key: str = "",
    timeout: float = 30.0,
    method: str | None = None,
) -> dict[str, Any]:
    data = None
    if payload is not None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    req = urlrequest.Request(
        url,
        data=data,
        headers=_auth_headers(api_key),
        method=method or ("POST" if data is not None else "GET"),
    )
    try:
        with urlrequest.urlopen(req, timeout=timeout) as response:
            raw = response.read()
    except urlerror.HTTPError as exc:
        detail = ""
        try:
            body = exc.read(4096).decode("utf-8", errors="replace")
            try:
                parsed = json.loads(body)
                if isinstance(parsed, dict):
                    err = parsed.get("error")
                    if isinstance(err, dict):
                        detail = str(err.get("message") or err.get("code") or "")
                    elif err:
                        detail = str(err)
                    detail = detail or str(parsed.get("message") or "")
            except json.JSONDecodeError:
                detail = body
        except OSError:
            detail = ""
        detail = detail.strip().replace("\n", " ")[:400]
        if exc.code in {401, 403}:
            message = "模型服务认证失败，请检查 API Key"
        elif exc.code == 404:
            message = "模型端点返回 404，请检查 Base URL 与模型名称"
        elif exc.code == 429:
            message = "模型服务请求过于频繁或额度不足"
        else:
            message = f"模型服务返回 HTTP {exc.code}"
        if detail:
            message = f"{message}：{detail}"
        raise ProviderError(message, status=exc.code) from exc
    except (urlerror.URLError, TimeoutError, OSError) as exc:
        reason = getattr(exc, "reason", exc)
        raise ProviderError(f"无法连接模型服务：{reason}") from exc
    try:
        parsed = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ProviderError("模型服务返回了无效 JSON") from exc
    if not isinstance(parsed, dict):
        raise ProviderError("模型服务返回格式不正确")
    return parsed


def _normalize_message(message: dict[str, Any]) -> dict[str, Any]:
    role = str(message.get("role") or "assistant")
    content = message.get("content")
    if isinstance(content, list):
        parts = []
        for part in content:
            if isinstance(part, dict) and part.get("type") == "text":
                parts.append(str(part.get("text") or ""))
            elif isinstance(part, str):
                parts.append(part)
        content = "\n".join(part for part in parts if part)
    if content is not None and not isinstance(content, str):
        content = str(content)
    normalized: dict[str, Any] = {"role": role, "content": content}
    tool_calls = message.get("tool_calls")
    if isinstance(tool_calls, list) and tool_calls:
        calls: list[dict[str, Any]] = []
        for index, call in enumerate(tool_calls):
            if not isinstance(call, dict):
                continue
            function = call.get("function") if isinstance(call.get("function"), dict) else {}
            name = str(function.get("name") or call.get("name") or "")
            args = function.get("arguments", call.get("arguments", "{}"))
            if not isinstance(args, str):
                args = json.dumps(args, ensure_ascii=False)
            calls.append(
                {
                    "id": str(call.get("id") or f"call_{index}"),
                    "type": "function",
                    "function": {"name": name, "arguments": args},
                }
            )
        if calls:
            normalized["tool_calls"] = calls
    return normalized


class OpenAICompatibleProvider:
    def __init__(self, config: AgentConfig) -> None:
        self.config = config

    def chat(
        self,
        messages: list[dict[str, Any]],
        tools: list[dict[str, Any]],
        *,
        timeout: float = DEFAULT_TIMEOUT_S,
    ) -> tuple[dict[str, Any], dict[str, int]]:
        payload: dict[str, Any] = {
            "model": self.config.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
        }
        response: dict[str, Any] | None = None
        last_error: ProviderError | None = None
        for attempt in range(3):
            try:
                response = _http_json(
                    _chat_url(self.config.base_url),
                    payload=payload,
                    api_key=self.config.api_key,
                    timeout=timeout,
                )
                break
            except ProviderError as exc:
                last_error = exc
                if attempt < 2 and exc.status in {429, 500, 502, 503, 504}:
                    time.sleep(2.0 * (attempt + 1))
                    continue
                raise
        if response is None:
            raise last_error or ProviderError("模型服务未返回响应")
        choices = response.get("choices")
        if not isinstance(choices, list) or not choices:
            raise ProviderError("模型服务未返回 choices")
        choice = choices[0] if isinstance(choices[0], dict) else {}
        message = choice.get("message") if isinstance(choice.get("message"), dict) else None
        if message is None:
            raise ProviderError("模型服务返回了无效消息")
        usage_raw = response.get("usage") if isinstance(response.get("usage"), dict) else {}
        usage = {
            "prompt_tokens": int(usage_raw.get("prompt_tokens") or 0),
            "completion_tokens": int(usage_raw.get("completion_tokens") or 0),
            "total_tokens": int(usage_raw.get("total_tokens") or 0),
        }
        return _normalize_message(message), usage


def _pending_levels_for_frame(
    subject: str,
    series: str,
    frame: str,
    data_root: str | Path | None = None,
) -> tuple[list[str], str]:
    context = mcp_ops.get_frame_context(
        subject,
        series,
        frame,
        data_root=str(data_root) if data_root is not None else None,
        include_annotations=True,
    )
    raw_unrecorded = context.get("unrecorded") or []
    if isinstance(raw_unrecorded, (list, tuple, set)):
        unrecorded = {str(level) for level in raw_unrecorded}
    else:
        unrecorded = set()
    raw_templates = context.get("templates") or {}
    if isinstance(raw_templates, dict):
        template_levels = {
            str(level)
            for level, variants in raw_templates.items()
            if variants
        }
    elif isinstance(raw_templates, (list, tuple)):
        template_levels = {
            str(item.get("vertebra"))
            for item in raw_templates
            if isinstance(item, dict) and item.get("vertebra")
        }
    else:
        template_levels = set()
    pending = [
        level
        for level in VERTEBRAE
        if level in unrecorded and level in template_levels
    ]
    if pending:
        return pending, ""
    reason = "already_recorded" if not unrecorded else "no_template"
    return [], reason


def preview_track_frames(
    subject: str,
    series: str,
    frame: str,
    frame_count: int | None = DEFAULT_TRACK_FRAMES,
    *,
    data_root: str | Path | None = None,
) -> dict[str, Any]:
    requested = _clamp_int(
        frame_count, 1, MAX_TRACK_FRAMES, DEFAULT_TRACK_FRAMES
    )
    root = mcp_ops.resolve_subject(subject, data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    index = entry.images.index(image_path)
    target_images = entry.images[index + 1 : index + 1 + requested]
    frames: list[dict[str, Any]] = []
    total_pending = 0
    skipped_frames = 0
    for target in target_images:
        pending, reason = _pending_levels_for_frame(
            root.name, entry.name, target.name, root.parent
        )
        skipped = not pending
        if skipped:
            skipped_frames += 1
        total_pending += len(pending)
        frames.append(
            {
                "frame": target.name,
                "pending": pending,
                "skipped": skipped,
                "reason": reason,
            }
        )
    return {
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "requested_frame_count": requested,
        "frame_count": len(target_images),
        "total_pending": total_pending,
        "skipped_frames": skipped_frames,
        "frames": frames,
    }


def test_vision_tool_calling(config: AgentConfig) -> dict[str, Any]:
    image = Image.new("RGB", (96, 96), (255, 255, 255))
    draw = ImageDraw.Draw(image)
    draw.ellipse((28, 28, 68, 68), fill=(255, 0, 0))
    buffer = io.BytesIO()
    image.save(buffer, format="PNG")
    encoded = base64.b64encode(buffer.getvalue()).decode("ascii")
    data_url = f"data:image/png;base64,{encoded}"
    tools = [
        _tool(
            "report_shape_color",
            "Report the color of the observed shape.",
            {"color": {"type": "string", "enum": ["red", "green", "blue"]}},
            ["color"],
        )
    ]
    messages = [
        {
            "role": "system",
            "content": (
                "You are validating image input and tool calling. "
                "You MUST call report_shape_color with the observed color."
            ),
        },
        {
            "role": "user",
            "content": [
                {
                    "type": "text",
                    "text": "What color is the shape? Call report_shape_color once.",
                },
                {
                    "type": "image_url",
                    "image_url": {"url": data_url, "detail": "low"},
                },
            ],
        },
    ]
    timeout = min(45, max(10, int(config.timeout_s)))
    try:
        response, _usage = OpenAICompatibleProvider(config).chat(
            messages, tools, timeout=timeout
        )
    except ProviderError as exc:
        message = str(exc)
        return {
            "ok": False,
            "tool_calling": False,
            "vision": False,
            "error": message,
            "message": message,
        }
    tool_calling = False
    color: str | None = None
    raw_calls = response.get("tool_calls") if isinstance(response, dict) else None
    if isinstance(raw_calls, list):
        for call in raw_calls:
            if not isinstance(call, dict):
                continue
            function = (
                call.get("function")
                if isinstance(call.get("function"), dict)
                else {}
            )
            name = str(function.get("name") or call.get("name") or "")
            if name != "report_shape_color":
                continue
            tool_calling = True
            raw_args = function.get("arguments", call.get("arguments", "{}"))
            args: Any = {}
            if isinstance(raw_args, str):
                try:
                    args = json.loads(raw_args)
                except (TypeError, json.JSONDecodeError):
                    args = {}
            elif isinstance(raw_args, dict):
                args = raw_args
            if isinstance(args, dict):
                value = args.get("color")
                if isinstance(value, str):
                    color = value
            break
    vision = color == "red"
    ok = tool_calling and vision
    if ok:
        message = "图像输入与工具调用正常"
    elif not tool_calling:
        message = "模型未调用工具，可能不支持 tool calling 或图像输入"
    else:
        message = "模型调用了工具，但未能正确识别测试图像颜色"
    return {
        "ok": ok,
        "tool_calling": tool_calling,
        "vision": vision,
        "detected_color": color or None,
        "message": message,
    }


def test_provider_connection(
    config: AgentConfig, overrides: dict[str, Any] | None = None
) -> dict[str, Any]:
    overrides = overrides or {}
    base_url = overrides.get("base_url")
    if isinstance(base_url, str) and base_url.strip():
        try:
            base_url = _normalize_base_url(base_url)
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
    else:
        base_url = config.base_url
    api_key = overrides.get("api_key")
    if not isinstance(api_key, str) or not api_key.strip():
        api_key = config.api_key
    else:
        api_key = api_key.strip()
    model = overrides.get("model")
    model = str(model).strip() if isinstance(model, str) and model.strip() else config.model
    try:
        data = _http_json(
            _models_url(base_url),
            api_key=api_key,
            timeout=15.0,
        )
    except ProviderError as exc:
        return {"ok": False, "error": str(exc)}
    ids: list[str] = []
    raw_list = data.get("data") if isinstance(data.get("data"), list) else data.get("models")
    if isinstance(raw_list, list):
        for item in raw_list:
            if isinstance(item, dict) and item.get("id"):
                ids.append(str(item["id"]))
            elif isinstance(item, str):
                ids.append(item)
            if len(ids) >= 50:
                break
    model_available: bool | None = None
    if model and ids:
        model_available = model in ids
    result: dict[str, Any] = {
        "ok": True,
        "models": ids[:20],
        "model_available": model_available,
    }
    if model and model_available is False:
        result["message"] = "连接成功，但未在模型列表中看到该模型"
    else:
        result["message"] = "连接成功"
    return result


# ---------------------------------------------------------------------------
# Tool schema
# ---------------------------------------------------------------------------
def _tool(
    name: str,
    description: str,
    properties: dict[str, Any] | None = None,
    required: list[str] | None = None,
) -> dict[str, Any]:
    schema: dict[str, Any] = {
        "type": "object",
        "properties": properties or {},
        "additionalProperties": False,
    }
    if required:
        schema["required"] = required
    return {
        "type": "function",
        "function": {"name": name, "description": description, "parameters": schema},
    }


_CANDIDATE_PROPS: dict[str, Any] = {
    "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
    "cx": {"type": "number", "description": "standard mode only: target centroid x"},
    "cy": {"type": "number", "description": "standard mode only: target centroid y"},
    "lam": {"type": "number", "description": "standard mode only: linear scale vs template"},
    "phi_deg": {
        "type": "number",
        "description": "standard mode only: rotation relative to template; never pass together with endplate_angle_deg",
    },
    "endplate_angle_deg": {
        "type": "number",
        "description": "alternative to phi_deg for bbox/quad; never pass together with phi_deg",
    },
    "sign": {"type": "integer", "enum": [1, -1]},
    "template_version": {"type": "integer"},
    "template_source": {"type": "string"},
    "bbox": {
        "type": "array",
        "items": {"type": "number"},
        "minItems": 4,
        "maxItems": 4,
        "description": "bbox mode only [x0,y0,x1,y1]; do not mix with quad/endplate_points/cx/cy",
    },
    "quad": {
        "type": "array",
        "items": {"type": "array", "items": {"type": "number"}},
        "description": "quad mode only; do not mix with bbox/endplate_points/cx/cy",
    },
    "endplate_points": {
        "type": "array",
        "items": {"type": "array", "items": {"type": "number"}},
        "description": "endplate_points mode only; do not mix with cx/cy/lam/phi_deg or bbox",
    },
}

_TOOL_DEFS: dict[str, dict[str, Any]] = {
    "get_annotation_guide": _tool(
        "get_annotation_guide",
        "Read the full anatomy, coordinate and visual annotation checklist before annotating.",
    ),
    "get_frame_context": _tool(
        "get_frame_context",
        "Read current frame size, status, existing annotations/missing, templates and nearby annotated frames.",
    ),
    "list_templates": _tool(
        "list_templates",
        "List template variants for this subject, optionally filtered to one vertebra.",
        {"vertebra": {"type": "string", "enum": list(VERTEBRAE)}},
    ),
    "get_qc_issues": _tool(
        "get_qc_issues",
        "Read QC suspicious-annotation issues for the subject (read-only).",
        {"limit": {"type": "integer", "minimum": 1, "maximum": 100}},
    ),
    "render_template": _tool(
        "render_template",
        "Render one template contour preview as an image.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "version": {"type": "integer"},
            "source": {"type": "string"},
        },
        ["vertebra"],
    ),
    "render_frame": _tool(
        "render_frame",
        "Render enhanced whole frame with optional grid and candidate overlays. Returns image + metadata.",
        {
            "candidates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": _CANDIDATE_PROPS,
                    "required": ["vertebra"],
                },
                "description": "candidate objects; each item must include vertebra and one complete candidate mode",
            },
            "show_existing": {"type": "boolean"},
            "grid": {"type": "boolean"},
            "enhance": {"type": "boolean"},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "invert": {"type": "boolean"},
            "crop_bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "zoom": {"type": "number"},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "grid_step": {"type": "number"},
            "title": {"type": "string"},
            "auto_crop": {"type": "boolean"},
        },
    ),
    "render_vertebra": _tool(
        "render_vertebra",
        "Render single-vertebra visual workbench (template + zoomed crop + candidate contour/grid). Returns image + metadata.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
            "zoom": {"type": "number"},
            "grid_step": {"type": "number"},
            "show_existing": {"type": "boolean"},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "focus_endplate": {"type": "boolean"},
        },
        ["vertebra"],
    ),
    "render_grid": _tool(
        "render_grid",
        "Render labeled coarse-to-fine coordinate grid over the frame or bbox. Returns image + cells.",
        {
            "bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "rows": {"type": "integer", "minimum": 1, "maximum": 12},
            "cols": {"type": "integer", "minimum": 1, "maximum": 12},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "title": {"type": "string"},
        },
    ),
    "render_landmarks": _tool(
        "render_landmarks",
        "Render labeled point markers (e.g. S1..L1 centers) to verify level order. Blind-safe, no writes.",
        {
            "landmarks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {"type": "string"},
                        "x": {"type": "number"},
                        "y": {"type": "number"},
                    },
                    "required": ["x", "y"],
                },
            },
            "bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "zoom": {"type": "number"},
            "grid": {"type": "boolean"},
            "grid_step": {"type": "number"},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
        },
        ["landmarks"],
    ),
    "adjust_candidate": _tool(
        "adjust_candidate",
        "Relatively adjust a standard candidate: cx+=dx, cy+=dy, lam*=scale_factor, phi_deg+=rotate_deg. No write.",
        {
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "dx": {"type": "number"},
            "dy": {"type": "number"},
            "scale_factor": {"type": "number"},
            "rotate_deg": {"type": "number"},
        },
        ["candidate"],
    ),
    "propose_chain_from_seed": _tool(
        "propose_chain_from_seed",
        "Propose rough initial placements for all levels from one seed vertebra using template atlas geometry. No write.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "cx": {"type": "number"},
            "cy": {"type": "number"},
            "lam": {"type": "number"},
            "phi_deg": {"type": "number"},
            "sign": {"type": "integer", "enum": [1, -1]},
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
        },
        ["vertebra"],
    ),
    "propose_chain_from_seeds": _tool(
        "propose_chain_from_seeds",
        "Propose rough placements from >=2 seed candidate objects using similarity fit. Read-only, blind-safe; always verify visually.",
        {
            "seeds": {
                "type": "array",
                "items": {"type": "object"},
                "minItems": 2,
                "maxItems": 6,
            },
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
        },
        ["seeds"],
    ),
    "track_from_previous": _tool(
        "track_from_previous",
        "Propose initial candidates for this frame by local similarity tracking from the nearest annotated neighbor frames. Read-only, never writes; unavailable in blind/repeat scope. Check trusted/low_confidence/untracked and re-render before saving.",
        {
            "vertebrae": {
                "type": "array",
                "items": {"type": "string", "enum": list(VERTEBRAE)},
            },
            "max_lookback": {"type": "integer", "minimum": 1, "maximum": 60},
        },
    ),
    "save_draft": _tool(
        "save_draft",
        "Save ONE candidate as a draft (review_state=draft, source=llm). Confirmed records are protected. Candidate modes: standard cx/cy/lam/phi_deg; bbox(+endplate_angle_deg); quad; endplate_points. Never mix modes. Call at most once per vertebra per run; after success reply with a short final message.",
        dict(_CANDIDATE_PROPS),
        ["vertebra"],
    ),
    "save_drafts": _tool(
        "save_drafts",
        "Save several candidates as drafts in one atomic frame write. Each candidate uses one of standard/bbox/quad/endplate_points; confirmed records are protected.",
        {
            "candidates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": _CANDIDATE_PROPS,
                    "required": ["vertebra"],
                },
                "minItems": 1,
                "maxItems": 6,
            }
        },
        ["candidates"],
    ),
    "mark_missing": _tool(
        "mark_missing",
        "Mark one vertebra as missing/not visible as a draft. Use for out_of_view, occluded, blurred, endplate_not_visible, template_fail, other. Call at most once per vertebra; after success reply with a short final message.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "reason": {
                "type": "string",
                "enum": [
                    "out_of_view",
                    "occluded",
                    "blurred",
                    "endplate_not_visible",
                    "template_fail",
                    "other",
                ],
            },
            "note": {"type": "string"},
        },
        ["vertebra"],
    ),
}

_REVIEW_TOOLS = {
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
}

_READ_ONLY_TOOLS = {
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
    "render_template",
    "render_frame",
    "render_vertebra",
    "render_grid",
    "render_landmarks",
    "adjust_candidate",
    "propose_chain_from_seed",
    "propose_chain_from_seeds",
    "track_from_previous",
}
_WRITE_TOOLS = {"save_draft", "save_drafts", "mark_missing"}

_TOOL_TITLES = {
    "get_annotation_guide": "读取标注指南",
    "get_frame_context": "读取帧上下文",
    "list_templates": "查看模板",
    "get_qc_issues": "读取 QC 提示",
    "render_template": "渲染模板",
    "render_frame": "渲染帧",
    "render_vertebra": "渲染候选",
    "render_grid": "渲染网格",
    "render_landmarks": "校验层级点位",
    "adjust_candidate": "调整候选",
    "propose_chain_from_seed": "生成链式初值",
    "propose_chain_from_seeds": "生成链式初值",
    "track_from_previous": "跟踪上一帧初值",
    "save_draft": "保存草稿",
    "save_drafts": "保存草稿",
    "mark_missing": "标记缺失",
}

_STRIP_META_KEYS = {"path", "contour", "subject_path"}


def _compact_meta(value: Any) -> Any:
    if isinstance(value, dict):
        return {
            key: _compact_meta(item)
            for key, item in value.items()
            if key not in _STRIP_META_KEYS
        }
    if isinstance(value, list):
        return [_compact_meta(item) for item in value]
    return value


def _tool_event_detail(name: str, args: dict[str, Any]) -> str:
    if name == "render_vertebra":
        return str(args.get("vertebra") or "")
    if name == "mark_missing":
        reason = str(args.get("reason") or "")
        return " · ".join(part for part in (str(args.get("vertebra") or ""), reason) if part)
    if name == "save_draft":
        return str(args.get("vertebra") or "")
    if name == "save_drafts":
        items = args.get("candidates")
        if isinstance(items, list):
            labels = [
                str(item.get("vertebra"))
                for item in items
                if isinstance(item, dict) and item.get("vertebra")
            ]
            return "、".join(labels)
        return ""
    if name == "list_templates":
        return str(args.get("vertebra") or "")
    if name in {"render_frame", "render_grid", "get_frame_context", "get_qc_issues"}:
        return ""
    if name == "adjust_candidate":
        cand = args.get("candidate") if isinstance(args.get("candidate"), dict) else {}
        return str(cand.get("vertebra") or "")
    if name == "propose_chain_from_seed":
        return str(args.get("vertebra") or "")
    if name == "track_from_previous":
        levels = args.get("vertebrae")
        return "、".join(str(level) for level in levels) if isinstance(levels, list) else ""
    return ""


# ---------------------------------------------------------------------------
# Job and toolbox
# ---------------------------------------------------------------------------
@dataclass
class AgentJob:
    id: str
    subject: str
    series: str
    frame: str
    repeat: str | None
    task: str
    vertebra: str | None
    created_at: float
    max_steps: int
    frame_count: int = 1
    target_frames: list[str] = field(default_factory=list)
    status: str = "queued"
    started_at: float | None = None
    finished_at: float | None = None
    step: int = 0
    events: list[dict[str, Any]] = field(default_factory=list)
    result: dict[str, Any] = field(default_factory=lambda: {
        "drafts": [],
        "missing": [],
        "warnings": [],
        "message": "",
        "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
        "history_recorded": False,
        "history_label": None,
        "frames": [],
    })
    error: str | None = None
    cancel_requested: bool = False
    preview_bytes: bytes | None = None
    preview_version: int = 0
    lock: threading.Lock = field(default_factory=threading.Lock, repr=False)
    cancel_event: threading.Event = field(default_factory=threading.Event, repr=False)
    seq: int = 0

    def add_event(
        self,
        kind: str,
        title: str,
        *,
        name: str = "",
        detail: str = "",
        status: str = "done",
    ) -> dict[str, Any]:
        with self.lock:
            self.seq += 1
            event = {
                "seq": self.seq,
                "kind": kind,
                "name": name,
                "title": title,
                "detail": detail,
                "status": status,
                "time": time.time(),
            }
            self.events.append(event)
            if len(self.events) > 120:
                del self.events[: len(self.events) - 120]
            return event

    def update_event(
        self,
        seq: int,
        *,
        status: str | None = None,
        detail: str | None = None,
    ) -> None:
        with self.lock:
            for event in reversed(self.events):
                if event.get("seq") == seq:
                    if status is not None:
                        event["status"] = status
                    if detail is not None:
                        event["detail"] = detail
                    break

    def add_warning(self, message: str) -> None:
        text = str(message).strip()
        if not text:
            return
        with self.lock:
            if text not in self.result["warnings"]:
                self.result["warnings"].append(text)

    def set_preview(self, data: bytes | None) -> None:
        if not data:
            return
        with self.lock:
            self.preview_bytes = data
            self.preview_version += 1

    def snapshot(self, after: int = 0) -> dict[str, Any]:
        with self.lock:
            events = [dict(event) for event in self.events if event["seq"] > after]
            payload = {
                "id": self.id,
                "subject": self.subject,
                "series": self.series,
                "frame": self.frame,
                "repeat": self.repeat,
                "task": self.task,
                "vertebra": self.vertebra,
                "frame_count": self.frame_count,
                "target_frames": list(self.target_frames),
                "status": self.status,
                "created_at": self.created_at,
                "started_at": self.started_at,
                "finished_at": self.finished_at,
                "step": self.step,
                "max_steps": self.max_steps,
                "cancel_requested": self.cancel_requested,
                "progress": 1.0 if self.status in {"completed", "failed", "cancelled"} else (
                    min(0.95, max(0.05, self.step / max(1, self.max_steps)))
                ),
                "events": events,
                "next_seq": self.seq,
                "result": {
                    **self.result,
                    "drafts": [dict(item) for item in self.result.get("drafts", [])],
                    "missing": [dict(item) for item in self.result.get("missing", [])],
                    "warnings": list(self.result.get("warnings", [])),
                    "usage": dict(self.result.get("usage", {})),
                    "frames": [dict(item) for item in self.result.get("frames", [])],
                },
                "error": self.error,
                "preview_version": self.preview_version,
                "has_preview": bool(self.preview_bytes),
            }
            return payload


class AgentToolbox:
    """Executes whitelisted tools bound to one job scope."""

    def __init__(
        self,
        *,
        manager: "AgentManager",
        job: AgentJob,
        config: AgentConfig,
        workdir: Path,
        frame_name: str | None = None,
        allowed_vertebrae: set[str] | None = None,
    ) -> None:
        self.manager = manager
        self.job = job
        self.config = config
        self.workdir = Path(workdir)
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.root = mcp_ops.resolve_subject(job.subject, manager.data_root)
        self.data_root = str(self.root.parent)
        self.subject_name = self.root.name
        entry = mcp_ops._resolve_series(self.root, job.series)
        self.entry = entry
        self.series_name = entry.name
        self.image_path = mcp_ops._resolve_frame(entry, frame_name or job.frame)
        self.frame_name = self.image_path.name
        self.repeat = job.repeat
        with Image.open(self.image_path) as image:
            self.width, self.height = image.size
        self.task = "annotate_frame" if job.task == "track_frames" else job.task
        self.target_vertebra = job.vertebra if job.task != "track_frames" else None
        self.allowed_write_vertebrae = (
            set(allowed_vertebrae) if allowed_vertebrae is not None else None
        )
        if self.task == "review":
            self.allowed = set(_REVIEW_TOOLS)
        else:
            self.allowed = set(_READ_ONLY_TOOLS) | set(_WRITE_TOOLS)
        if self.repeat:
            # track_from_previous reads primary neighbor annotations.
            self.allowed.discard("track_from_previous")
        self.drafts: list[dict[str, Any]] = []
        self.missing: list[dict[str, Any]] = []
        self.history_before: dict[Path, bytes | None] = {}
        self.wrote = False
        self.latest_preview: bytes | None = None
        self._render_counter = 0
        self._written_vertebrae: set[str] = set()
        self._candidate_cache: dict[str, dict[str, Any]] = {}
        self.last_write_summary = ""

    def tool_schemas(self) -> list[dict[str, Any]]:
        return [_TOOL_DEFS[name] for name in _TOOL_DEFS if name in self.allowed]

    def _render_path(self, suffix: str = "png") -> Path:
        self._render_counter += 1
        return self.workdir / f"render_{self._render_counter}.{suffix}"

    def _frame_scoped_data_root(self) -> str:
        return self.data_root

    def _capture_before(self, path: Path) -> None:
        if path in self.history_before:
            return
        try:
            self.history_before[path] = path.read_bytes() if path.exists() else None
        except OSError:
            self.history_before[path] = None

    def _write_target_path(self) -> Path:
        session = Session(self.root)
        if self.repeat:
            return session.store.repeat_path(self.image_path, self.repeat)
        return session.store.frame_path(self.image_path)

    def _check_write_scope(self, vertebra: str) -> None:
        if self.task == "review":
            raise ValueError("review task is read-only")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        if self.task == "annotate_vertebra" and self.target_vertebra:
            if vertebra != self.target_vertebra:
                raise ValueError(
                    f"this task only allows {self.target_vertebra}; refusing to write {vertebra}"
                )
        if (
            self.allowed_write_vertebrae is not None
            and vertebra not in self.allowed_write_vertebrae
        ):
            raise ValueError(
                f"{vertebra} is not a pending target level for {self.frame_name}"
            )

    def execute(self, name: str, args: dict[str, Any]) -> tuple[Any, list[bytes]]:
        if name not in self.allowed or name not in _DEFAULT_HANDLERS:
            raise ValueError(f"tool not available: {name}")
        if not isinstance(args, dict):
            raise ValueError("tool arguments must be an object")
        handler_name = _DEFAULT_HANDLERS[name]
        return getattr(self, handler_name)(args)

    def _remember_candidates(self, result: Any) -> None:
        if not isinstance(result, dict):
            return
        items = result.get("candidates")
        if not isinstance(items, list):
            return
        for item in items:
            if not isinstance(item, dict):
                continue
            level = str(item.get("vertebra") or "")
            if level not in VERTEBRAE:
                continue
            cached: dict[str, Any] = {"vertebra": level}
            for key in (
                "cx",
                "cy",
                "lam",
                "phi_deg",
                "sign",
                "template_version",
                "template_source",
            ):
                if item.get(key) is not None:
                    cached[key] = item[key]
            if all(key in cached for key in ("cx", "cy", "lam", "phi_deg")):
                self._candidate_cache[level] = cached

    @property
    def write_complete(self) -> bool:
        if self.task == "annotate_vertebra" and self.target_vertebra:
            return self.target_vertebra in self._written_vertebrae
        if self.allowed_write_vertebrae is not None:
            return bool(self.allowed_write_vertebrae) and self.allowed_write_vertebrae.issubset(
                self._written_vertebrae
            )
        return False

    def _upsert_draft(self, entry: dict[str, Any]) -> None:
        self.missing = [
            item
            for item in self.missing
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.drafts = [
            item
            for item in self.drafts
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.drafts.append(entry)

    def _upsert_missing(self, entry: dict[str, Any]) -> None:
        self.drafts = [
            item
            for item in self.drafts
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.missing = [
            item
            for item in self.missing
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.missing.append(entry)

    # -- read / render tools -------------------------------------------------
    def _tool_get_annotation_guide(self, args: dict[str, Any]):
        return mcp_ops.get_annotation_guide(), []

    def _repeat_annotation(self):
        session = Session(self.root)
        return session.store.load_repeat(
            self.image_path, self.repeat, self.width, self.height
        )

    def _tool_get_frame_context(self, args: dict[str, Any]):
        if not self.repeat:
            context = mcp_ops.get_frame_context(
                self.subject_name,
                self.series_name,
                self.frame_name,
                data_root=self._frame_scoped_data_root(),
                include_annotations=True,
            )
            return context, []
        # Repeat scope: only repeat files may be inspected; primary annotations
        # are never read.  Annotation tasks treat the repeat as blind.
        annotation = self._repeat_annotation()
        templates = mcp_ops.list_templates(
            self.subject_name, data_root=self._frame_scoped_data_root()
        )["templates"]
        if self.task == "annotate_vertebra" or self.task == "annotate_frame":
            return {
                "subject": self.subject_name,
                "series": self.series_name,
                "frame": self.frame_name,
                "image_size": [self.width, self.height],
                "frame_status": "hidden",
                "existing_hidden": True,
                "blind_repeat": self.repeat,
                "required_vertebrae": list(VERTEBRAE),
                "unrecorded": list(VERTEBRAE),
                "annotations": {},
                "missing": {},
                "previous_annotated_frames": [],
                "next_annotated_frames": [],
                "templates": templates,
            }, []
        recorded = set(annotation.vertebrae) | set(annotation.missing)
        return {
            "subject": self.subject_name,
            "series": self.series_name,
            "frame": self.frame_name,
            "image_size": [self.width, self.height],
            "frame_status": frame_status(annotation),
            "blind_repeat": self.repeat,
            "required_vertebrae": list(VERTEBRAE),
            "unrecorded": [level for level in VERTEBRAE if level not in recorded],
            "annotations": {
                level: mcp_ops._measurement_summary(measurement)
                for level, measurement in annotation.vertebrae.items()
            },
            "missing": {
                level: record.to_dict()
                for level, record in annotation.missing.items()
            },
            "previous_annotated_frames": [],
            "next_annotated_frames": [],
            "templates": templates,
        }, []

    def _tool_list_templates(self, args: dict[str, Any]):
        vertebra = args.get("vertebra")
        if vertebra is not None and str(vertebra) not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        result = mcp_ops.list_templates(
            self.subject_name,
            str(vertebra) if vertebra else None,
            data_root=self._frame_scoped_data_root(),
        )
        return result, []

    def _tool_get_qc_issues(self, args: dict[str, Any]):
        limit = _clamp_int(args.get("limit"), 1, 100, 100)
        return mcp_ops.get_qc_issues(
            self.subject_name,
            data_root=self._frame_scoped_data_root(),
            limit=limit,
        ), []

    def _tool_render_template(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        path = self._render_path()
        meta = mcp_ops.render_template(
            self.subject_name,
            vertebra,
            version=args.get("version"),
            source=args.get("source"),
            data_root=self._frame_scoped_data_root(),
            output_path=str(path),
        )
        return self._image_result(meta, path)

    def _tool_render_frame(self, args: dict[str, Any]):
        path = self._render_path()
        show_existing = bool(args.get("show_existing", True)) and not self.repeat
        candidate_arg = args.get("candidates")
        if candidate_arg is not None and not isinstance(candidate_arg, (list, dict)):
            raise ValueError("candidates must be a list or object")
        meta = mcp_ops.render_frame(
            self.subject_name,
            self.series_name,
            self.frame_name,
            candidates=candidate_arg,
            show_existing=show_existing,
            grid=bool(args.get("grid", True)),
            enhance=bool(args.get("enhance", True)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            invert=args.get("invert"),
            crop_bbox=args.get("crop_bbox"),
            zoom=args.get("zoom"),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 1100),
            grid_step=args.get("grid_step"),
            title=str(args.get("title") or ""),
            auto_crop=bool(args.get("auto_crop", False)),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_vertebra(self, args: dict[str, Any]):
        candidate_arg = (
            args.get("candidate") if isinstance(args.get("candidate"), dict) else None
        )
        vertebra = str(args.get("vertebra") or "")
        if not vertebra and candidate_arg is not None:
            vertebra = str(candidate_arg.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(
                f"unknown vertebra: {vertebra!r}; pass vertebra (L1..S1) or candidate.vertebra"
            )
        path = self._render_path()
        show_existing = bool(args.get("show_existing", True)) and not self.repeat
        if candidate_arg is None and vertebra in self._candidate_cache:
            candidate_arg = dict(self._candidate_cache[vertebra])
        meta = mcp_ops.render_vertebra(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebra,
            candidate=candidate_arg,
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            zoom=float(args.get("zoom", 3.0)),
            grid_step=float(args.get("grid_step", 25.0)),
            show_existing=show_existing,
            focus_endplate=bool(args.get("focus_endplate", False)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            max_size=768,
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_grid(self, args: dict[str, Any]):
        path = self._render_path()
        meta = mcp_ops.render_grid(
            self.subject_name,
            self.series_name,
            self.frame_name,
            bbox=args.get("bbox"),
            rows=_clamp_int(args.get("rows"), 1, 12, 4),
            cols=_clamp_int(args.get("cols"), 1, 12, 4),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 900),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            title=str(args.get("title") or ""),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_landmarks(self, args: dict[str, Any]):
        landmarks = args.get("landmarks")
        if not isinstance(landmarks, list) or not landmarks:
            raise ValueError("landmarks must be a non-empty list")
        path = self._render_path()
        meta = mcp_ops.render_landmarks(
            self.subject_name,
            self.series_name,
            self.frame_name,
            landmarks,
            bbox=args.get("bbox"),
            zoom=args.get("zoom"),
            grid=bool(args.get("grid", True)),
            grid_step=args.get("grid_step"),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 1000),
            temporal_window=args.get("temporal_window"),
            denoise=bool(args.get("denoise", True)),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _image_result(self, meta: dict[str, Any], path: Path):
        try:
            data = path.read_bytes()
        except OSError as exc:
            raise ValueError(f"render output missing: {exc}") from exc
        finally:
            try:
                path.unlink()
            except OSError:
                pass
        self.latest_preview = data
        return _compact_meta(meta), [data]

    def _tool_adjust_candidate(self, args: dict[str, Any]):
        candidate = args.get("candidate")
        if not isinstance(candidate, dict):
            raise ValueError("candidate must be an object")
        result = mcp_ops.adjust_candidate(
            candidate,
            dx=float(args.get("dx", 0.0) or 0.0),
            dy=float(args.get("dy", 0.0) or 0.0),
            scale_factor=float(args.get("scale_factor", 1.0) or 1.0),
            rotate_deg=float(args.get("rotate_deg", 0.0) or 0.0),
        )
        return result, []

    def _tool_propose_chain_from_seed(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        result = mcp_ops.propose_chain_from_seed(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebra,
            candidate=args.get("candidate") if isinstance(args.get("candidate"), dict) else None,
            cx=args.get("cx"),
            cy=args.get("cy"),
            lam=args.get("lam"),
            phi_deg=args.get("phi_deg"),
            sign=args.get("sign"),
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            data_root=self._frame_scoped_data_root(),
        )
        self._remember_candidates(result)
        return result, []

    def _tool_propose_chain_from_seeds(self, args: dict[str, Any]):
        seeds = args.get("seeds")
        if not isinstance(seeds, list) or len(seeds) < 2:
            raise ValueError("seeds must be a list of at least 2 candidates")
        result = mcp_ops.propose_chain_from_seeds(
            self.subject_name,
            self.series_name,
            self.frame_name,
            seeds,
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            data_root=self._frame_scoped_data_root(),
        )
        self._remember_candidates(result)
        return result, []

    def _tool_track_from_previous(self, args: dict[str, Any]):
        if self.repeat:
            raise ValueError("track_from_previous is not available in blind/repeat scope")
        vertebrae = args.get("vertebrae")
        if vertebrae is not None:
            if not isinstance(vertebrae, list) or any(
                str(level) not in VERTEBRAE for level in vertebrae
            ):
                raise ValueError("vertebrae must be a list of L1..S1")
            vertebrae = [str(level) for level in vertebrae]
        result = mcp_ops.track_from_previous(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebrae=vertebrae,
            data_root=self._frame_scoped_data_root(),
            max_lookback=_clamp_int(args.get("max_lookback"), 1, 60, 30),
        )
        self._remember_candidates(result)
        return result, []

    # -- write tools ---------------------------------------------------------
    def _clean_candidate(self, raw: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(raw, dict):
            raise ValueError("candidate must be an object")
        candidate: dict[str, Any] = {}
        for key in (
            "vertebra",
            "cx",
            "cy",
            "lam",
            "phi_deg",
            "sign",
            "template_version",
            "template_source",
            "bbox",
            "quad",
            "endplate_points",
            "endplate_angle_deg",
        ):
            if key in raw and raw[key] is not None:
                candidate[key] = raw[key]
        vertebra = str(candidate.get("vertebra") or "")
        self._check_write_scope(vertebra)
        # Explicitly never allow the model to smuggle overwrite_confirmed.
        candidate.pop("overwrite_confirmed", None)
        return candidate

    def _save_candidates_primary(self, candidates: list[dict[str, Any]]) -> dict[str, Any]:
        return mcp_ops.save_drafts(
            self.subject_name,
            self.series_name,
            self.frame_name,
            candidates,
            source="llm",
            overwrite_confirmed=False,
            data_root=self._frame_scoped_data_root(),
        )

    def _save_candidates_repeat(self, candidates: list[dict[str, Any]]) -> dict[str, Any]:
        assert self.repeat
        session = Session(self.root)
        session.open_repeat(
            self.image_path, self.repeat, self.width, self.height
        )
        annotation = session.frame
        seen: set[str] = set()
        for index, candidate in enumerate(candidates):
            vertebra = str(candidate.get("vertebra") or "")
            if vertebra not in VERTEBRAE:
                raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
            if vertebra in seen:
                raise ValueError(f"duplicate candidate for vertebra {vertebra}")
            seen.add(vertebra)
        conflicts = [
            message
            for message in (mcp_ops._conflict_for(annotation, level) for level in seen)
            if message
        ]
        if conflicts:
            raise ValueError(
                "refusing to overwrite confirmed annotation(s): "
                + ", ".join(conflicts)
                + "; confirmed records are never overwritten by the agent"
            )
        prepared = []
        for index, candidate in enumerate(candidates):
            vertebra = str(candidate["vertebra"])
            template = mcp_ops._pick_template(
                session,
                vertebra,
                candidate.get("template_version"),
                candidate.get("template_source"),
            )
            resolved = mcp_ops._resolve_candidate(
                candidate, template, context=f"candidate {index} ({vertebra})"
            )
            prepared.append((vertebra, template, resolved))
        gray = load_gray(self.image_path)
        measurements = []
        for index, (vertebra, template, resolved) in enumerate(prepared):
            measurement = mcp_ops._draft_measurement(
                session,
                vertebra,
                resolved["cx"],
                resolved["cy"],
                resolved["lam"],
                resolved["phi_deg"],
                sign=resolved["sign"],
                template_version=resolved["template_version"],
                template_source=resolved["template_source"],
                source="llm",
                gray=gray,
                context=f"candidate {index} ({vertebra})",
                template=template,
            )
            measurements.append((vertebra, measurement, resolved, template))
        snapshot = annotation.to_dict()
        try:
            for vertebra, measurement, _resolved, _template in measurements:
                annotation.missing.pop(vertebra, None)
                annotation.vertebrae[vertebra] = measurement
            session.save_frame()
        except OSError:
            from .models import FrameAnnotation
            session.frame = FrameAnnotation.from_dict(snapshot)
            raise
        status = frame_status(session.frame)
        results = []
        for vertebra, measurement, resolved, _template in measurements:
            row = mcp_ops._draft_result(
                self.root, self.entry, self.image_path, vertebra, measurement, status
            )
            row.update(
                {
                    "bbox": resolved["bbox"],
                    "endplate_angle_deg": resolved["endplate_angle_deg"],
                    "input_mode": resolved["input_mode"],
                    "lam_clamped": bool(resolved["lam_clamped"]),
                }
            )
            results.append(row)
        return {
            "ok": True,
            "subject": self.root.name,
            "series": self.entry.name,
            "frame": self.image_path.name,
            "saved": len(results),
            "frame_status": status,
            "results": results,
        }

    def _save_candidates(self, raw_candidates: list[dict[str, Any]]) -> dict[str, Any]:
        if not raw_candidates:
            raise ValueError("candidates must not be empty")
        if len(raw_candidates) > 6:
            raise ValueError("at most 6 candidates per call")
        candidates = [self._clean_candidate(raw) for raw in raw_candidates]
        for candidate in candidates:
            vertebra = str(candidate["vertebra"])
            if vertebra in self._written_vertebrae:
                raise ValueError(
                    f"{vertebra} was already saved or marked missing in this run; "
                    "do not write the same vertebra twice"
                )
        if self.repeat:
            result = self._save_candidates_repeat(candidates)
        else:
            result = self._save_candidates_primary(candidates)
        saved_levels: list[str] = []
        for row in result.get("results", []):
            level = str(row.get("vertebra"))
            entry = {
                "vertebra": level,
                "frame": row.get("frame") or self.frame_name,
                "series": row.get("series") or self.series_name,
                "angle_deg": row.get("angle_deg"),
                "lam": row.get("lam"),
                "cx": row.get("cx"),
                "cy": row.get("cy"),
                "review_state": row.get("review_state", "draft"),
                "source": row.get("source", "llm"),
                "template_version": row.get("template_version"),
                "template_source": row.get("template_source"),
                "edge_score": row.get("edge_score"),
                "input_mode": row.get("input_mode"),
            }
            self._upsert_draft(entry)
            self._written_vertebrae.add(level)
            saved_levels.append(level)
        self.last_write_summary = f"已保存 {'、'.join(saved_levels)} 草稿"
        self.wrote = True
        return result

    def _tool_save_draft(self, args: dict[str, Any]):
        result = self._save_candidates([args])
        saved = result["results"][0]
        return {
            "ok": True,
            "saved": True,
            "result": saved,
            "frame_status": result.get("frame_status"),
        }, []

    def _tool_save_drafts(self, args: dict[str, Any]):
        raw = args.get("candidates")
        if not isinstance(raw, list):
            raise ValueError("candidates must be a list")
        result = self._save_candidates([item for item in raw if isinstance(item, dict)])
        return {
            "ok": True,
            "saved": result.get("saved", 0),
            "results": result.get("results", []),
            "frame_status": result.get("frame_status"),
        }, []

    def _tool_mark_missing(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        self._check_write_scope(vertebra)
        if vertebra in self._written_vertebrae:
            raise ValueError(
                f"{vertebra} was already saved or marked missing in this run; "
                "do not write the same vertebra twice"
            )
        reason = str(args.get("reason") or "occluded")
        note = str(args.get("note") or "")[:240]
        if reason not in {
            "out_of_view",
            "occluded",
            "blurred",
            "endplate_not_visible",
            "template_fail",
            "other",
        }:
            raise ValueError(f"unknown missing reason: {reason}")
        if self.repeat:
            session = Session(self.root)
            session.open_repeat(
                self.image_path, self.repeat, self.width, self.height
            )
            annotation = session.frame
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ValueError(
                    f"refusing to overwrite confirmed annotation: {conflict}; "
                    "confirmed records are never overwritten by the agent"
                )
            record = MissingRecord(
                vertebra=vertebra,
                reason=reason,
                position="missing",
                direction="missing",
                note=note,
                review_state="draft",
                source="llm",
            )
            session.mark_missing(record)
            result = {
                "ok": True,
                "subject": self.root.name,
                "series": self.entry.name,
                "frame": self.image_path.name,
                "vertebra": vertebra,
                "reason": reason,
                "note": note,
                "review_state": record.review_state,
                "source": record.source,
                "frame_status": frame_status(session.frame),
            }
        else:
            result = mcp_ops.mark_missing(
                self.subject_name,
                self.series_name,
                self.frame_name,
                vertebra,
                reason=reason,
                note=note,
                overwrite_confirmed=False,
                source="llm",
                data_root=self._frame_scoped_data_root(),
            )
        self._upsert_missing(
            {
                "vertebra": result.get("vertebra", vertebra),
                "frame": self.frame_name,
                "reason": result.get("reason", reason),
                "note": result.get("note", note),
                "review_state": result.get("review_state", "draft"),
                "source": result.get("source", "llm"),
            }
        )
        self._written_vertebrae.add(vertebra)
        self.last_write_summary = f"已标记 {vertebra} 缺失"
        self.wrote = True
        return result, []


_DEFAULT_HANDLERS: dict[str, str] = {
    "get_annotation_guide": "_tool_get_annotation_guide",
    "get_frame_context": "_tool_get_frame_context",
    "list_templates": "_tool_list_templates",
    "get_qc_issues": "_tool_get_qc_issues",
    "render_template": "_tool_render_template",
    "render_frame": "_tool_render_frame",
    "render_vertebra": "_tool_render_vertebra",
    "render_grid": "_tool_render_grid",
    "render_landmarks": "_tool_render_landmarks",
    "adjust_candidate": "_tool_adjust_candidate",
    "propose_chain_from_seed": "_tool_propose_chain_from_seed",
    "propose_chain_from_seeds": "_tool_propose_chain_from_seeds",
    "track_from_previous": "_tool_track_from_previous",
    "save_draft": "_tool_save_draft",
    "save_drafts": "_tool_save_drafts",
    "mark_missing": "_tool_mark_missing",
}


# ---------------------------------------------------------------------------
# Prompting
# ---------------------------------------------------------------------------
_SYSTEM_PROMPT = """You are the built-in visual annotation assistant inside LumbarLabel, a lumbar lateral X-ray templating tool.

SAFETY (non-negotiable)
- All writes are drafts only (source=llm, review_state=draft). Never confirm. Never overwrite or delete confirmed records; if a write is rejected due to a confirmed record, skip that level and report it.
- Review tasks are read-only. Do not attempt writes in review tasks.
- In blind/repeat scope, do not rely on or request primary annotations.

COORDINATES AND CANDIDATE MODES
- Original-image pixels: x right, y down. Transform: centroid (cx, cy), linear scale lam relative to the template, rotation phi_deg relative to the template. Absolute endplate angle = wrap(template.endplate.angle_deg + phi_deg). sign only flips the direction arrow.
- Candidate modes (choose ONE per candidate, never mix):
  A) standard: {vertebra, cx, cy, lam, phi_deg} (endplate_angle_deg may replace phi_deg)
  B) bbox: {vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?} (omitting endplate_angle_deg means phi_deg=0)
  C) quad: {vertebra, quad:[[x,y]x4]} ordered superior-anterior, superior-posterior, inferior-posterior, inferior-anterior
  D) endplate_points: {vertebra, endplate_points:[[x1,y1],[x2,y2]]} = two visible endpoints of the superior endplate
- With multiple template variants, pass template_version and template_source explicitly. lam depends on the variant.
- CRITICAL candidate rules: never pass both phi_deg and endplate_angle_deg; never mix bbox/quad/endplate_points with cx/cy/lam/phi_deg. For standard mode pass exactly {vertebra,cx,cy,lam,phi_deg} plus optional sign/template_version/template_source. After track_from_previous/propose_chain, copy one returned candidate object directly without inventing fields. Save or mark_missing at most once per level, then reply with one short sentence.

ANATOMY AND WORKFLOW
- Contour encloses the vertebral BODY only, not discs or posterior elements. Anchor from S1 upward to avoid T12/L1 off-by-one errors. Adjacent bodies follow a smooth lumbar curve.
- Inspect the rendered images before every save. Use get_frame_context -> list_templates/render_template if needed -> render_frame (grid) -> render_vertebra per level with a candidate -> adjust_candidate (small dx/dy/scale/rotate) -> re-render same vertebra -> save_draft when the contour matches cortex and endplates, else mark_missing if evidence is insufficient.
- edge_score is a weak diagnostic, never an acceptance gate. If two rounds show no visible improvement, stop and reconsider level/template/visibility.
- Optional initializers: track_from_previous can propose initial candidates from the nearest annotated neighbor frames (read-only; unavailable in blind/repeat scope). propose_chain_from_seed(s) gives rough chain geometry. Always check trusted/low_confidence/untracked/warnings and visually verify before saving.
- Batch tracking tasks: only write the listed pending vertebrae for the given frame. Start from track_from_previous (read-only), then pass one returned candidate object to render_vertebra(candidate=...) and save_draft. Never call render_vertebra with only a vertebra if there is no existing annotation and no candidate. Levels listed as untracked need independent visual placement or mark_missing. Never write other levels.
- Review tasks should inspect context and rendered frames, not propose template chains. Keep final review to at most 5 concise Chinese bullets.
- Call get_annotation_guide if you need the full anatomy teaching guide.

FINAL RESPONSE
- Reply in concise Chinese. For annotation tasks: one short sentence listing saved/missing/skipped levels. For review tasks: at most 5 concise bullets, each with level/frame and a concrete human action. No long preamble."""


def _task_prompt(
    job: AgentJob,
    *,
    frame: str | None = None,
    pending: list[str] | None = None,
) -> str:
    scope = f"{job.subject} / {job.series} / {frame or job.frame}"
    blind = (
        f"\nScope: blind repeat {job.repeat!r}; only repeat-scoped draft writes are allowed and primary annotations are hidden."
        if job.repeat
        else ""
    )
    if job.task == "track_frames":
        levels = "、".join(pending or [])
        return (
            f"Task: initialize drafts for frame {frame} ({scope}) by local tracking from neighboring annotated frames.\n"
            f"Only these pending levels may be written: {levels}. Steps: (1) call track_from_previous; "
            "(2) render_frame(candidates=<returned candidates list, each item keeps its vertebra field>) once as an overview, and only call render_vertebra for a specific low_confidence/uncertain level; "
            "(3) if the overview looks acceptable, call save_drafts with the returned candidate objects (copy their fields, do not invent extra fields); "
            "use mark_missing for genuinely out-of-view/occluded/unclear levels. Never write other levels or confirmed records. "
            "After a successful write, stop and reply with one short Chinese sentence."
        )
    if job.task == "annotate_vertebra":
        target = job.vertebra or "target vertebra"
        return (
            f"Task: annotate ONLY {target} on the current frame ({scope}).{blind}\n"
            "Inspect the frame and template, render candidates, refine with visual evidence, then save at most one draft for "
            f"{target} (or mark_missing with a reason if it is genuinely not annotatable). Do not write other levels. "
            "Final response: one short Chinese sentence."
        )
    if job.task == "annotate_frame":
        return (
            f"Task: annotate the lumbar vertebrae on the current frame ({scope}).{blind}\n"
            "Inspect the frame, verify level order, and save drafts for levels whose contours you can verify visually. "
            "Use mark_missing for genuinely out-of-view/occluded/unclear levels. Do not touch confirmed records. "
            "Final response: one short Chinese sentence."
        )
    return (
        f"Task: review the current frame annotations, missing records and QC risks ({scope}), read-only.{blind}\n"
        "Call get_frame_context and get_qc_issues once each, then stop calling tools and give the final answer. Do not write. "
        "Return at most 5 concise Chinese bullets identifying concrete issues and the human action needed; if nothing stands out, say 未发现明显异常。"
    )


def _safe_error(exc: BaseException) -> str:
    text = str(exc).strip() or type(exc).__name__
    return text[:600]


def _serialize_tool_result(result: Any) -> str:
    if isinstance(result, str):
        return result
    return json.dumps(_compact_meta(result), ensure_ascii=False, separators=(",", ":"))


# ---------------------------------------------------------------------------
# Manager
# ---------------------------------------------------------------------------
class AgentManager:
    def __init__(
        self,
        data_root: str | Path,
        *,
        mutation_lock: threading.Lock | None = None,
        history_callback: Callable[[Path, str, dict[Path, bytes | None]], Any] | None = None,
        provider_factory: Callable[[AgentConfig], Any] | None = None,
        config_path: Path | None = None,
    ) -> None:
        self.data_root = Path(data_root).expanduser().resolve()
        self.mutation_lock = mutation_lock or threading.Lock()
        self.history_callback = history_callback
        self.provider_factory = provider_factory or (
            lambda config: OpenAICompatibleProvider(config)
        )
        self.config_path = config_path
        self._jobs_lock = threading.Lock()
        self._jobs: dict[str, AgentJob] = {}
        self._threads: dict[str, threading.Thread] = {}

    # -- config --------------------------------------------------------------
    def config(self) -> AgentConfig:
        return load_config(self.config_path)

    def public_config(self) -> dict[str, Any]:
        return config_to_public(self.config())

    def update_config(self, updates: dict[str, Any]) -> dict[str, Any]:
        save_config(updates, self.config_path)
        return self.public_config()

    def test_connection(self, overrides: dict[str, Any] | None = None) -> dict[str, Any]:
        return test_provider_connection(self.config(), overrides or {})

    # -- jobs ----------------------------------------------------------------
    def active_job_for_subject(self, subject: str) -> dict[str, Any] | None:
        with self._jobs_lock:
            for job in self._jobs.values():
                if job.subject == subject and job.status in {"queued", "running"}:
                    return job.snapshot()
        return None

    def start_job(self, payload: dict[str, Any]) -> dict[str, Any]:
        config = self.config()
        if not config.enabled:
            raise ValueError("助手未启用，请先在设置中启用")
        if not config.base_url or not config.model:
            raise ValueError("助手尚未配置模型和端点")
        subject = str(payload.get("subject") or "")
        series = str(payload.get("series") or "")
        frame = str(payload.get("frame") or "")
        task = str(payload.get("task") or "")
        vertebra = payload.get("vertebra")
        repeat = payload.get("repeat")
        if task not in _TASKS:
            raise ValueError(f"unknown agent task: {task!r}")
        if task == "annotate_vertebra":
            if not vertebra or str(vertebra) not in VERTEBRAE:
                raise ValueError("annotate_vertebra requires a valid vertebra")
            vertebra = str(vertebra)
        else:
            vertebra = None
        root = mcp_ops.resolve_subject(subject, self.data_root)
        entry = mcp_ops._resolve_series(root, series)
        image_path = mcp_ops._resolve_frame(entry, frame)
        repeat_id = None
        if repeat is not None and str(repeat).strip() != "":
            repeat_id = str(repeat).strip()
            if len(repeat_id) > 64:
                raise ValueError("repeat id is too long")
        target_frames: list[str] = []
        frame_count = 1
        max_steps = config.max_steps
        if task == "review":
            max_steps = min(config.max_steps, 4)
        if task == "track_frames":
            if repeat_id:
                raise ValueError("盲标副本内不支持批量跟踪")
            requested = _clamp_int(
                payload.get("frame_count"), 1, MAX_TRACK_FRAMES, DEFAULT_TRACK_FRAMES
            )
            index = entry.images.index(image_path)
            target_images = entry.images[index + 1 : index + 1 + requested]
            if not target_images:
                raise ValueError("当前帧之后没有可跟踪的帧")
            target_frames = [item.name for item in target_images]
            frame_count = len(target_frames)
            max_steps = _track_steps_per_frame(config) * frame_count
        job = AgentJob(
            id=f"agent_{int(time.time() * 1000)}_{os.urandom(3).hex()}",
            subject=root.name,
            series=entry.name,
            frame=image_path.name,
            repeat=repeat_id,
            task=task,
            vertebra=vertebra,
            created_at=time.time(),
            max_steps=max_steps,
            frame_count=frame_count,
            target_frames=target_frames,
        )
        with self._jobs_lock:
            for existing in self._jobs.values():
                if existing.subject == root.name and existing.status in {"queued", "running"}:
                    raise RuntimeError("该对象已有助手任务正在运行")
            self._jobs[job.id] = job
            self._prune_jobs_locked()
        thread = threading.Thread(
            target=self._run_job,
            args=(job, config),
            name=f"agent-{job.id}",
            daemon=True,
        )
        with self._jobs_lock:
            self._threads[job.id] = thread
        thread.start()
        return job.snapshot()

    def list_jobs(
        self,
        *,
        subject: str | None = None,
        limit: int = 20,
    ) -> list[dict[str, Any]]:
        limit = _clamp_int(limit, 1, 50, 20)
        with self._jobs_lock:
            jobs = list(self._jobs.values())
        if subject:
            jobs = [job for job in jobs if job.subject == subject]
        jobs.sort(key=lambda job: job.created_at, reverse=True)
        return [job.snapshot() for job in jobs[:limit]]

    def get_job(self, job_id: str, *, after: int = 0) -> dict[str, Any] | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        return job.snapshot(after=max(0, int(after)))

    def get_preview(self, job_id: str) -> bytes | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        with job.lock:
            return job.preview_bytes

    def cancel_job(self, job_id: str) -> dict[str, Any] | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        with job.lock:
            job.cancel_requested = True
            job.cancel_event.set()
            if job.status == "queued":
                job.status = "cancelled"
                job.finished_at = time.time()
                job.error = "已取消"
        return job.snapshot()

    def _prune_jobs_locked(self) -> None:
        if len(self._jobs) <= MAX_JOBS:
            return
        finished = [
            job for job in self._jobs.values()
            if job.status not in {"queued", "running"}
        ]
        finished.sort(key=lambda job: job.finished_at or job.created_at)
        while len(self._jobs) > MAX_JOBS and finished:
            victim = finished.pop(0)
            self._jobs.pop(victim.id, None)
            self._threads.pop(victim.id, None)

    def shutdown(self) -> None:
        with self._jobs_lock:
            jobs = list(self._jobs.values())
            threads = list(self._threads.values())
        for job in jobs:
            with job.lock:
                job.cancel_requested = True
                job.cancel_event.set()
        for thread in threads:
            if thread.is_alive():
                thread.join(timeout=2.0)

    # -- runner --------------------------------------------------------------
    def _run_conversation(
        self,
        provider: Any,
        job: AgentJob,
        config: AgentConfig,
        toolbox: AgentToolbox,
        messages: list[dict[str, Any]],
        *,
        max_steps: int,
        frame_label: str = "",
    ) -> tuple[str, str, bool]:
        tools = toolbox.tool_schemas()
        final_message = ""
        exhausted = False
        failed_signatures: dict[str, int] = {}
        steps = max(2, int(max_steps))
        for _step in range(1, steps + 1):
            if job.cancel_event.is_set():
                return final_message, "cancelled", exhausted
            with job.lock:
                job.step += 1
            assistant, usage = provider.chat(
                messages,
                tools,
                timeout=float(config.timeout_s),
            )
            with job.lock:
                total = job.result["usage"]
                total["prompt_tokens"] = int(total.get("prompt_tokens", 0)) + int(
                    usage.get("prompt_tokens", 0)
                )
                total["completion_tokens"] = int(
                    total.get("completion_tokens", 0)
                ) + int(usage.get("completion_tokens", 0))
                total["total_tokens"] = int(total.get("total_tokens", 0)) + int(
                    usage.get("total_tokens", 0)
                )
            if job.cancel_event.is_set():
                return final_message, "cancelled", exhausted
            messages.append(assistant)
            tool_calls = assistant.get("tool_calls") or []
            if not tool_calls:
                final_message = str(assistant.get("content") or "").strip()
                break
            for call in tool_calls:
                if job.cancel_event.is_set():
                    return final_message, "cancelled", exhausted
                function = call.get("function") if isinstance(call.get("function"), dict) else {}
                name = str(function.get("name") or "")
                raw_args = function.get("arguments", "{}")
                try:
                    args = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
                except json.JSONDecodeError:
                    args = None
                event = job.add_event(
                    "tool",
                    _TOOL_TITLES.get(name, name or "工具调用"),
                    name=name,
                    detail="",
                    status="running",
                )
                event_seq = int(event["seq"])
                if not isinstance(args, dict):
                    message = "invalid tool arguments JSON"
                    job.update_event(event_seq, status="error", detail=message)
                    messages.append(
                        {
                            "role": "tool",
                            "tool_call_id": call.get("id", ""),
                            "name": name,
                            "content": json.dumps({"error": message}, ensure_ascii=False),
                        }
                    )
                    continue
                detail = _tool_event_detail(name, args)
                if frame_label:
                    detail = f"{frame_label} · {detail}" if detail else frame_label
                if detail:
                    job.update_event(event_seq, detail=detail)
                try:
                    if name in _WRITE_TOOLS:
                        with self.mutation_lock:
                            self._capture_write_history(toolbox)
                            result, images = toolbox.execute(name, args)
                    else:
                        result, images = toolbox.execute(name, args)
                except Exception as exc:  # tool errors go back to model
                    message = _safe_error(exc)
                    job.update_event(event_seq, status="error", detail=message)
                    if "confirmed" in message.lower() or "已确认" in message:
                        job.add_warning(f"已确认记录未覆盖：{message}")
                    signature = f"{name}:{json.dumps(args, ensure_ascii=False, sort_keys=True)}"
                    failed_signatures[signature] = failed_signatures.get(signature, 0) + 1
                    if failed_signatures[signature] >= 3:
                        prefix = f"{frame_label}：" if frame_label else ""
                        job.add_warning(
                            prefix + f"模型重复调用无效工具 {name}，已停止该任务"
                        )
                        return (
                            f"工具调用失败：{message}",
                            "completed",
                            exhausted,
                        )
                    messages.append(
                        {
                            "role": "tool",
                            "tool_call_id": call.get("id", ""),
                            "name": name,
                            "content": json.dumps({"error": message}, ensure_ascii=False),
                        }
                    )
                    continue
                job.update_event(event_seq, status="done")
                if toolbox.latest_preview:
                    job.set_preview(toolbox.latest_preview)
                    toolbox.latest_preview = None
                text_result = _serialize_tool_result(result)
                messages.append(
                    {
                        "role": "tool",
                        "tool_call_id": call.get("id", ""),
                        "name": name,
                        "content": text_result,
                    }
                )
                if images:
                    parts: list[dict[str, Any]] = [
                        {
                            "type": "text",
                            "text": f"Rendered image from {name}. Inspect visible evidence before acting.",
                        }
                    ]
                    for image_bytes in images[:2]:
                        encoded = base64.b64encode(image_bytes).decode("ascii")
                        parts.append(
                            {
                                "type": "image_url",
                                "image_url": {
                                    "url": f"data:image/png;base64,{encoded}",
                                    "detail": "auto",
                                },
                            }
                        )
                    messages.append({"role": "user", "content": parts})
            if toolbox.write_complete:
                return (
                    toolbox.last_write_summary or "已完成写入",
                    "completed",
                    exhausted,
                )
        else:
            exhausted = True
            final_message = final_message or "已达到最大步骤上限"
            prefix = f"{frame_label}：" if frame_label else ""
            job.add_warning(prefix + "已达到最大步骤上限，结果可能不完整")
        return final_message, "completed", exhausted

    def _run_job(self, job: AgentJob, config: AgentConfig) -> None:
        workdir = Path(tempfile.mkdtemp(prefix="lumbarlabel_agent_"))
        toolboxes: list[AgentToolbox] = []
        frame_summaries: list[dict[str, Any]] = []
        status = "completed"
        error: str | None = None
        try:
            with job.lock:
                if job.cancel_event.is_set():
                    job.status = "cancelled"
                    job.finished_at = time.time()
                    job.error = "已取消"
                    return
                job.status = "running"
                job.started_at = time.time()
            provider = self.provider_factory(config)
            if job.task == "track_frames":
                frames = list(job.target_frames)
                per_frame_steps = _track_steps_per_frame(config)
                for frame_name in frames:
                    if job.cancel_event.is_set():
                        status = "cancelled"
                        error = "已取消"
                        break
                    pending, _skip_reason = _pending_levels_for_frame(
                        job.subject,
                        job.series,
                        frame_name,
                        self.data_root,
                    )
                    if not pending:
                        job.add_event(
                            "status",
                            f"跳过 {frame_name}",
                            detail="无待标注模板/已记录",
                            status="done",
                        )
                        frame_summaries.append(
                            {
                                "frame": frame_name,
                                "pending": [],
                                "drafts": 0,
                                "missing": 0,
                                "skipped": True,
                            }
                        )
                        with job.lock:
                            job.result["frames"] = [dict(item) for item in frame_summaries]
                        continue
                    toolbox = AgentToolbox(
                        manager=self,
                        job=job,
                        config=config,
                        workdir=workdir,
                        frame_name=frame_name,
                        allowed_vertebrae=set(pending),
                    )
                    toolboxes.append(toolbox)
                    messages: list[dict[str, Any]] = [
                        {"role": "system", "content": _SYSTEM_PROMPT},
                        {
                            "role": "user",
                            "content": _task_prompt(
                                job, frame=frame_name, pending=pending
                            ),
                        },
                    ]
                    _final, conv_status, exhausted = self._run_conversation(
                        provider,
                        job,
                        config,
                        toolbox,
                        messages,
                        max_steps=per_frame_steps,
                        frame_label=frame_name,
                    )
                    frame_summaries.append(
                        {
                            "frame": frame_name,
                            "pending": pending,
                            "drafts": len(toolbox.drafts),
                            "missing": len(toolbox.missing),
                            "skipped": False,
                        }
                    )
                    with job.lock:
                        job.result["frames"] = [dict(item) for item in frame_summaries]
                    if conv_status == "cancelled":
                        status = "cancelled"
                        error = "已取消"
                        break
                    if exhausted:
                        break
                if status == "completed":
                    total_drafts = sum(len(tb.drafts) for tb in toolboxes)
                    total_missing = sum(len(tb.missing) for tb in toolboxes)
                    message = f"已处理 {len(frames)} 帧：草稿 {total_drafts}"
                    if total_missing:
                        message += f" · 缺失 {total_missing}"
                    with job.lock:
                        job.result["drafts"] = [
                            dict(item) for tb in toolboxes for item in tb.drafts
                        ]
                        job.result["missing"] = [
                            dict(item) for tb in toolboxes for item in tb.missing
                        ]
                        job.result["message"] = message
            else:
                toolbox = AgentToolbox(
                    manager=self,
                    job=job,
                    config=config,
                    workdir=workdir,
                )
                toolboxes.append(toolbox)
                messages = [
                    {"role": "system", "content": _SYSTEM_PROMPT},
                    {"role": "user", "content": _task_prompt(job)},
                ]
                final_message, conv_status, _exhausted = self._run_conversation(
                    provider,
                    job,
                    config,
                    toolbox,
                    messages,
                    max_steps=job.max_steps,
                )
                if conv_status == "cancelled":
                    status = "cancelled"
                    error = "已取消"
                elif not final_message:
                    final_message = (
                        "已生成草稿"
                        if (toolbox.drafts or toolbox.missing)
                        else "未执行任何写入"
                    )
                with job.lock:
                    job.result["drafts"] = [dict(item) for item in toolbox.drafts]
                    job.result["missing"] = [dict(item) for item in toolbox.missing]
                    job.result["message"] = final_message
        except ProviderError as exc:
            status = "failed"
            error = _safe_error(exc)
        except Exception as exc:  # noqa: BLE001 - surfaced to UI
            status = "failed"
            error = _safe_error(exc)
            logger.exception("agent job failed: %s", job.id)
        finally:
            history_before: dict[Path, bytes | None] = {}
            drafts_all: list[dict[str, Any]] = []
            missing_all: list[dict[str, Any]] = []
            wrote_any = False
            root_ref: Path | None = None
            for tb in toolboxes:
                root_ref = tb.root
                for path, data in tb.history_before.items():
                    history_before.setdefault(path, data)
                drafts_all.extend(tb.drafts)
                missing_all.extend(tb.missing)
                wrote_any = wrote_any or tb.wrote
            if toolboxes:
                with job.lock:
                    job.result["drafts"] = [dict(item) for item in drafts_all]
                    job.result["missing"] = [dict(item) for item in missing_all]
                    if job.task == "track_frames":
                        job.result["frames"] = [
                            dict(item) for item in frame_summaries
                        ]
            if wrote_any and history_before and root_ref is not None:
                if job.task == "track_frames":
                    label = "Agent：批量跟踪草稿"
                elif job.task == "annotate_vertebra" and job.vertebra:
                    label = f"Agent：{job.vertebra} 草稿"
                else:
                    label = "Agent：草稿"
                try:
                    if self.history_callback is not None:
                        with self.mutation_lock:
                            self.history_callback(root_ref, label, history_before)
                        with job.lock:
                            job.result["history_recorded"] = True
                            job.result["history_label"] = label
                    else:
                        with job.lock:
                            job.result["history_recorded"] = False
                except Exception as exc:  # noqa: BLE001
                    logger.warning("agent history record failed: %s", exc)
                    job.add_warning(f"无法记录撤销历史：{_safe_error(exc)}")
            shutil.rmtree(workdir, ignore_errors=True)
            with job.lock:
                job.status = status
                job.finished_at = time.time()
                job.error = error
                if job.cancel_event.is_set() and status == "running":
                    job.status = "cancelled"
                    job.error = "已取消"

    def _capture_write_history(self, toolbox: AgentToolbox) -> None:
        path = toolbox._write_target_path()
        if path not in toolbox.history_before:
            toolbox.history_before[path] = path.read_bytes() if path.exists() else None

    @staticmethod
    def root_for_history(toolbox: AgentToolbox) -> Path:
        return toolbox.root


__all__ = [
    "AgentConfig",
    "AgentManager",
    "AgentJob",
    "AgentToolbox",
    "ProviderError",
    "OpenAICompatibleProvider",
    "config_to_public",
    "default_config_path",
    "load_config",
    "preview_track_frames",
    "save_config",
    "test_provider_connection",
    "test_vision_tool_calling",
]
