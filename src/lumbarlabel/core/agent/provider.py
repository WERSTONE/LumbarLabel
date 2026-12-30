"""OpenAI-compatible provider client and connectivity/capability probes."""
from __future__ import annotations

import base64
import errno
import http.client
import io
import json
import os
import select
import socket
import ssl
import threading
import time
from typing import Any
from urllib.parse import urljoin, urlsplit

from PIL import Image, ImageDraw

from .config import (
    DEFAULT_TIMEOUT_S,
    AgentConfig,
    ProviderError,
    _normalize_base_url,
    redact_secrets,
)
from .tools import _tool

_CONNECT_IN_PROGRESS = {
    errno.EINPROGRESS,
    errno.EALREADY,
    errno.EWOULDBLOCK,
}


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


class _SocketHandle:
    """Tracks the active socket so cancellation can shut it down."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._sock: socket.socket | None = None
        self.aborted = False

    def set_socket(self, sock: socket.socket) -> None:
        with self._lock:
            aborted = self.aborted
            if not aborted:
                self._sock = sock
        if aborted:
            try:
                sock.close()
            except OSError:
                pass
            raise ProviderError("已取消")

    def clear_socket(self, sock: socket.socket | None = None) -> None:
        with self._lock:
            if sock is None or self._sock is sock:
                self._sock = None

    def abort(self) -> None:
        with self._lock:
            self.aborted = True
            sock = self._sock
        if sock is None:
            return
        try:
            sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        except Exception:  # noqa: BLE001 - socket may already be closed
            pass
        try:
            sock.close()
        except OSError:
            pass
        except Exception:  # noqa: BLE001
            pass
        # socket.close() defers the real close when a makefile() wrapper is
        # still active (as inside http.client). Force the OS handle shut so a
        # blocked recv/send wakes immediately on every platform.
        real_close = getattr(sock, "_real_close", None)
        if callable(real_close):
            try:
                real_close()
            except OSError:
                pass
            except Exception:  # noqa: BLE001
                pass


def _check_cancelled(
    cancel_event: threading.Event | None,
    handle: _SocketHandle | None,
) -> None:
    if (cancel_event is not None and cancel_event.is_set()) or (
        handle is not None and handle.aborted
    ):
        raise ProviderError("已取消")


def _connect_socket(
    host: str,
    port: int,
    timeout: float,
    deadline: float,
    cancel_event: threading.Event | None,
    handle: _SocketHandle | None,
) -> socket.socket:
    _check_cancelled(cancel_event, handle)
    infos = socket.getaddrinfo(host, port, 0, socket.SOCK_STREAM)
    last_exc: BaseException | None = None
    for af, socktype, proto, _canonname, sockaddr in infos:
        _check_cancelled(cancel_event, handle)
        raw = socket.socket(af, socktype, proto)
        try:
            if handle is not None:
                handle.set_socket(raw)
            raw.setblocking(False)
            err = raw.connect_ex(sockaddr)
            if err not in _CONNECT_IN_PROGRESS and err != 0:
                raise OSError(err, os.strerror(err))
            if err != 0:
                while True:
                    _check_cancelled(cancel_event, handle)
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError("timed out")
                    try:
                        _readable, writable, exceptional = select.select(
                            [], [raw], [raw], min(0.05, remaining)
                        )
                    except (OSError, ValueError) as exc:
                        _check_cancelled(cancel_event, handle)
                        raise exc
                    if writable or exceptional:
                        so_err = raw.getsockopt(
                            socket.SOL_SOCKET, socket.SO_ERROR
                        )
                        if so_err != 0:
                            raise OSError(so_err, os.strerror(so_err))
                        break
            _check_cancelled(cancel_event, handle)
            raw.setblocking(True)
            remaining = max(0.05, deadline - time.monotonic())
            raw.settimeout(remaining)
            return raw
        except BaseException as exc:
            if handle is not None:
                handle.clear_socket(raw)
            try:
                raw.close()
            except OSError:
                pass
            if isinstance(exc, ProviderError):
                raise
            if (cancel_event is not None and cancel_event.is_set()) or (
                handle is not None and handle.aborted
            ):
                raise ProviderError("已取消") from exc
            last_exc = exc
            if isinstance(exc, TimeoutError) or time.monotonic() >= deadline:
                break
            continue
    if last_exc is not None:
        raise last_exc
    raise OSError(f"no addresses found for {host}")


def _read_response_body(
    response: http.client.HTTPResponse,
    cancel_event: threading.Event | None,
) -> bytes:
    chunks: list[bytes] = []
    while True:
        if cancel_event is not None and cancel_event.is_set():
            raise ProviderError("已取消")
        chunk = response.read(65536)
        if not chunk:
            break
        chunks.append(chunk)
    return b"".join(chunks)


def _exchange(
    method: str,
    url: str,
    body: bytes | None,
    headers: dict[str, str],
    timeout: float,
    cancel_event: threading.Event | None,
    handle: _SocketHandle | None,
    redirects_left: int = 5,
) -> tuple[int, bytes]:
    _check_cancelled(cancel_event, handle)
    parsed = urlsplit(url)
    scheme = parsed.scheme.lower()
    if scheme not in {"http", "https"}:
        raise OSError(f"unsupported URL scheme: {scheme or '<none>'}")
    host = parsed.hostname
    if not host:
        raise OSError("URL has no host")
    try:
        port = parsed.port or (443 if scheme == "https" else 80)
    except ValueError as exc:
        raise OSError(str(exc)) from exc
    path = parsed.path or "/"
    if parsed.query:
        path = f"{path}?{parsed.query}"
    timeout_f = max(0.05, float(timeout))
    deadline = time.monotonic() + timeout_f
    sock: socket.socket | None = _connect_socket(
        host, port, timeout_f, deadline, cancel_event, handle
    )
    conn: http.client.HTTPConnection | None = None
    response: http.client.HTTPResponse | None = None
    try:
        if scheme == "https":
            context = ssl.create_default_context()
            raw_sock = sock
            ssl_sock = context.wrap_socket(
                raw_sock,
                server_hostname=host,
                do_handshake_on_connect=False,
            )
            if handle is not None:
                handle.clear_socket(raw_sock)
                handle.set_socket(ssl_sock)
            sock = ssl_sock
            ssl_sock.settimeout(timeout_f)
            ssl_sock.do_handshake()
        _check_cancelled(cancel_event, handle)
        conn = http.client.HTTPConnection(host, port, timeout=timeout_f)
        conn.sock = sock
        conn.request(method, path, body=body, headers=dict(headers))
        _check_cancelled(cancel_event, handle)
        response = conn.getresponse()
        status = int(response.status)
        _check_cancelled(cancel_event, handle)
        location = response.getheader("Location")
        if (
            status in {301, 302, 303, 307, 308}
            and location
            and redirects_left > 0
        ):
            next_url = urljoin(url, location)
            next_method = method
            next_body = body
            next_headers = dict(headers)
            if status == 303 or (
                status in {301, 302} and method.upper() == "POST"
            ):
                next_method = "GET"
                next_body = None
                next_headers.pop("Content-Type", None)
            response.close()
            conn.close()
            response = None
            conn = None
            if handle is not None:
                handle.clear_socket(sock)
            sock = None
            return _exchange(
                next_method,
                next_url,
                next_body,
                next_headers,
                timeout,
                cancel_event,
                handle,
                redirects_left - 1,
            )
        if 200 <= status < 300:
            raw_body = _read_response_body(response, cancel_event)
        else:
            raw_body = response.read(4096)
        _check_cancelled(cancel_event, handle)
        return status, raw_body
    finally:
        if response is not None:
            try:
                response.close()
            except Exception:  # noqa: BLE001
                pass
        if conn is not None:
            try:
                conn.close()
            except Exception:  # noqa: BLE001
                pass
        elif sock is not None:
            try:
                sock.close()
            except OSError:
                pass
        if handle is not None and sock is not None:
            handle.clear_socket(sock)


def _request_raw(
    method: str,
    url: str,
    body: bytes | None,
    headers: dict[str, str],
    timeout: float,
    cancel_event: threading.Event | None,
) -> tuple[int, bytes]:
    if cancel_event is None:
        return _exchange(
            method, url, body, headers, timeout, None, None
        )
    if cancel_event.is_set():
        raise ProviderError("已取消")
    handle = _SocketHandle()
    stop = threading.Event()

    def watch() -> None:
        while not stop.is_set():
            if cancel_event.wait(0.05):
                handle.abort()
                return

    watcher = threading.Thread(
        target=watch,
        name="lumbarlabel-agent-cancel",
        daemon=True,
    )
    watcher.start()
    try:
        try:
            result = _exchange(
                method, url, body, headers, timeout, cancel_event, handle
            )
        except ProviderError:
            if cancel_event.is_set() or handle.aborted:
                raise ProviderError("已取消")
            raise
        except (OSError, TimeoutError, http.client.HTTPException) as exc:
            if cancel_event.is_set() or handle.aborted:
                raise ProviderError("已取消") from exc
            raise
        if cancel_event.is_set() or handle.aborted:
            raise ProviderError("已取消")
        return result
    finally:
        stop.set()
        watcher.join(timeout=1.0)


def _connection_error_message(url: str, exc: BaseException) -> str:
    """Translate low-level socket/HTTP failures into an actionable message."""
    parsed = urlsplit(url)
    scheme = parsed.scheme.lower()
    host = parsed.hostname or ""
    try:
        port = parsed.port or (443 if scheme == "https" else 80)
    except ValueError:
        port = None
    if host and port:
        address = f"{host}:{port}"
    elif host:
        address = host
    else:
        address = url
    err_no = getattr(exc, "errno", None)
    refused_codes = {
        getattr(errno, "ECONNREFUSED", 111),
        10061,
        111,
    }
    timeout_codes = {
        getattr(errno, "ETIMEDOUT", 110),
        10060,
        110,
    }
    if isinstance(exc, ConnectionRefusedError) or err_no in refused_codes:
        return (
            f"无法连接模型服务：{address} 拒绝连接，"
            "请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
        )
    if isinstance(exc, (TimeoutError, socket.timeout)) or err_no in timeout_codes:
        return (
            f"无法连接模型服务：连接 {address} 超时，"
            "请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
        )
    is_dns_error = isinstance(exc, socket.gaierror) or (
        "no addresses found" in str(exc)
    )
    if is_dns_error:
        return (
            f"无法连接模型服务：无法解析地址 {address}，"
            "请检查 Base URL 中的主机名、网络和代理设置"
        )
    return (
        f"无法连接模型服务：无法连接到 {address}，"
        "请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
    )


def _http_json(
    url: str,
    *,
    payload: dict[str, Any] | None = None,
    api_key: str = "",
    timeout: float = 30.0,
    method: str | None = None,
    cancel_event: threading.Event | None = None,
) -> dict[str, Any]:
    data = None
    if payload is not None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    method_name = method or ("POST" if data is not None else "GET")
    headers = _auth_headers(api_key)
    try:
        status, raw = _request_raw(
            method_name,
            url,
            data,
            headers,
            timeout,
            cancel_event,
        )
    except ProviderError:
        raise
    except (
        TimeoutError,
        OSError,
        http.client.HTTPException,
    ) as exc:
        if cancel_event is not None and cancel_event.is_set():
            raise ProviderError("已取消") from exc
        raise ProviderError(
            redact_secrets(_connection_error_message(url, exc), api_key)
        ) from exc
    if status < 200 or status >= 300:
        detail = ""
        try:
            body = raw.decode("utf-8", errors="replace")
            try:
                parsed_error = json.loads(body)
                if isinstance(parsed_error, dict):
                    err = parsed_error.get("error")
                    if isinstance(err, dict):
                        detail = str(err.get("message") or err.get("code") or "")
                    elif err:
                        detail = str(err)
                    detail = detail or str(parsed_error.get("message") or "")
            except json.JSONDecodeError:
                detail = body
        except OSError:
            detail = ""
        detail = redact_secrets(
            detail.strip().replace("\n", " ")[:400], api_key
        )
        if status in {401, 403}:
            if not api_key:
                message = "模型服务要求认证，但当前未填写 API Key"
            else:
                message = "模型服务认证失败，请检查 API Key"
        elif status == 404:
            message = "模型服务返回 404，请检查 Base URL 与模型名称"
        elif status == 429:
            message = "模型服务请求过于频繁或额度不足"
        else:
            message = f"模型服务返回 HTTP {status}"
        if detail:
            message = f"{message}：{detail}"
        raise ProviderError(
            redact_secrets(message, api_key), status=status
        )
    if cancel_event is not None and cancel_event.is_set():
        raise ProviderError("已取消")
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
    def __init__(
        self,
        config: AgentConfig,
        *,
        cancel_event: threading.Event | None = None,
    ) -> None:
        self.config = config
        self.cancel_event = cancel_event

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
            if self.cancel_event is not None and self.cancel_event.is_set():
                raise ProviderError("已取消")
            try:
                response = _http_json(
                    _chat_url(self.config.base_url),
                    payload=payload,
                    api_key=self.config.api_key,
                    timeout=timeout,
                    cancel_event=self.cancel_event,
                )
                break
            except ProviderError as exc:
                last_error = exc
                if self.cancel_event is not None and self.cancel_event.is_set():
                    raise ProviderError("已取消") from exc
                if attempt < 2 and exc.status in {429, 500, 502, 503, 504}:
                    delay = 2.0 * (attempt + 1)
                    if self.cancel_event is not None:
                        if self.cancel_event.wait(delay):
                            raise ProviderError("已取消") from exc
                    else:
                        time.sleep(delay)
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
        message = redact_secrets(str(exc), config.api_key)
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
    base_url_changed = False
    if isinstance(base_url, str) and base_url.strip():
        try:
            base_url = _normalize_base_url(base_url)
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        base_url_changed = (
            str(base_url).rstrip("/")
            != str(config.base_url).strip().rstrip("/")
        )
    else:
        base_url = config.base_url
    raw_key = overrides.get("api_key")
    has_override_key = isinstance(raw_key, str) and bool(raw_key.strip())
    if has_override_key:
        api_key = raw_key.strip()
    elif base_url_changed:
        api_key = ""
    else:
        api_key = config.api_key
    model = overrides.get("model")
    model = str(model).strip() if isinstance(model, str) and model.strip() else config.model
    try:
        data = _http_json(
            _models_url(base_url),
            api_key=api_key,
            timeout=15.0,
        )
    except ProviderError as exc:
        return {
            "ok": False,
            "error": redact_secrets(
                str(exc),
                config.api_key,
                raw_key if isinstance(raw_key, str) else "",
            ),
        }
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
