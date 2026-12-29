"""OpenAI-compatible provider client and connectivity/capability probes."""
from __future__ import annotations

import base64
import io
import json
import time
from typing import Any
from urllib import error as urlerror
from urllib import request as urlrequest

from PIL import Image, ImageDraw

from .config import (
    DEFAULT_TIMEOUT_S,
    AgentConfig,
    ProviderError,
    _normalize_base_url,
)
from .tools import _tool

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
