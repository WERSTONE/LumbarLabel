"""Configuration loading, validation and error types for the annotation agent."""
from __future__ import annotations

import json
import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

DEFAULT_BASE_URL = "https://api.openai.com/v1"

_AUTH_HEADER_RE = re.compile(
    r"(?i)(authorization\s*[:=]\s*)(?:bearer\s+)?[^\s\"',;]+"
)
_BEARER_RE = re.compile(
    r"(?i)\b(bearer)\s+(?!(?:token|auth|authentication|credentials?)\b)[^\s\"',;]+"
)


def redact_secrets(text: Any, *secrets: str) -> str:
    """Remove raw API keys, Bearer tokens and Authorization values from text."""
    result = str(text)
    for secret in secrets:
        if isinstance(secret, str) and secret.strip():
            result = result.replace(secret.strip(), "[REDACTED]")
            if secret != secret.strip():
                result = result.replace(secret, "[REDACTED]")
    result = _AUTH_HEADER_RE.sub(lambda m: f"{m.group(1)}[REDACTED]", result)
    result = _BEARER_RE.sub(lambda m: f"{m.group(1)} [REDACTED]", result)
    return result
DEFAULT_MAX_STEPS = 12
DEFAULT_TIMEOUT_S = 90
MAX_JOBS = 24
DEFAULT_TRACK_FRAMES = 3
MAX_TRACK_FRAMES = 10


class ProviderError(RuntimeError):
    """Provider/network error with a user-safe message."""

    def __init__(self, message: str, *, status: int | None = None) -> None:
        super().__init__(message)
        self.status = status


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
    file_base_url = str(data.get("base_url") or DEFAULT_BASE_URL).strip().rstrip("/")
    env_base_url = os.environ.get("LUMBARLABEL_AGENT_BASE_URL") or ""
    base_url = (env_base_url or file_base_url).strip().rstrip("/") or DEFAULT_BASE_URL
    model = os.environ.get("LUMBARLABEL_AGENT_MODEL") or str(data.get("model") or "")
    env_key = os.environ.get("LUMBARLABEL_AGENT_API_KEY") or ""
    file_key = str(data.get("api_key") or "")
    # Never forward a key saved for the file-configured endpoint to a different
    # endpoint selected through the environment.
    if env_base_url and env_base_url.strip().rstrip("/") != file_base_url:
        file_key = ""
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
    old_base_url = str(data.get("base_url") or DEFAULT_BASE_URL).strip().rstrip("/")
    base_url_changed = False
    if "enabled" in updates and updates.get("enabled") is not None:
        if not isinstance(updates["enabled"], bool):
            raise ValueError("enabled 必须是布尔值")
        data["enabled"] = updates["enabled"]
    if "base_url" in updates and updates.get("base_url") is not None:
        if not isinstance(updates["base_url"], str):
            raise ValueError("base_url 必须是字符串")
        raw_url = updates["base_url"].strip()
        new_base_url = _normalize_base_url(raw_url) if raw_url else DEFAULT_BASE_URL
        base_url_changed = new_base_url != old_base_url
        data["base_url"] = new_base_url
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
        elif base_url_changed:
            data["api_key"] = ""
    elif base_url_changed:
        # Never forward a saved key to a different endpoint implicitly.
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
