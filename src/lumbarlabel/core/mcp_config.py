"""Generate stdio MCP client configuration snippets for external hosts.

The generated configuration never contains API keys or tokens; only the data
root, an optional app config directory, and (for source checkouts) the Python
module search path are exposed to the MCP server process.
"""
from __future__ import annotations

import json
import os
from collections.abc import Mapping
from pathlib import Path
import shlex
import sys
from typing import Any

_CLIENTS: dict[str, str] = {
    "claude": "Claude Desktop",
    "cursor": "Cursor",
    "vscode": "VS Code",
    "generic": "通用 JSON",
}

_MCP_BINARY_NAME = "lumbarlabel-mcp.exe" if os.name == "nt" else "lumbarlabel-mcp"


def _resolve_path(value: str | Path) -> Path:
    return Path(value).expanduser().resolve()


def _resolve_repo_root(
    environ: Mapping[str, str], repo_root: str | Path | None
) -> Path:
    if repo_root is not None:
        return _resolve_path(repo_root)
    raw = str(environ.get("LUMBARLABEL_REPO_ROOT", "")).strip()
    if raw:
        return _resolve_path(raw)
    # .../src/lumbarlabel/core/mcp_config.py -> repository root
    return Path(__file__).resolve().parents[3]


def _base_env(data_root: Path, environ: Mapping[str, str]) -> dict[str, str]:
    env: dict[str, str] = {"LUMBARLABEL_DATA_ROOT": str(data_root)}
    config_dir = str(environ.get("LUMBARLABEL_CONFIG_DIR", "")).strip()
    if config_dir:
        env["LUMBARLABEL_CONFIG_DIR"] = str(_resolve_path(config_dir))
    return env


def _parse_custom_command(raw: str) -> tuple[str, list[str]]:
    candidate = Path(raw).expanduser()
    if candidate.exists():
        return str(candidate.resolve()), []
    if any(ch.isspace() for ch in raw):
        try:
            parts = shlex.split(raw)
        except ValueError:
            parts = [raw]
        if parts:
            command = parts[0]
            command_path = Path(command).expanduser()
            if command_path.exists():
                command = str(command_path.resolve())
            return command, parts[1:]
    if candidate.exists():
        return str(candidate.resolve()), []
    return raw, []


def _config_paths(client: str, environ: Mapping[str, str]) -> list[str]:
    if client == "claude":
        if os.name == "nt":
            appdata = str(environ.get("APPDATA", "")).strip()
            if appdata:
                return [
                    str(Path(appdata) / "Claude" / "claude_desktop_config.json")
                ]
            return ["%APPDATA%\\Claude\\claude_desktop_config.json"]
        return [
            str(Path.home() / ".config" / "Claude" / "claude_desktop_config.json")
        ]
    if client == "cursor":
        return [
            str(Path.home() / ".cursor" / "mcp.json"),
            "<项目根>/.cursor/mcp.json",
        ]
    if client == "vscode":
        return ["<项目根>/.vscode/mcp.json"]
    return []


def _client_config(
    client: str, command: str, args: list[str], env: dict[str, str]
) -> dict[str, Any]:
    if client == "vscode":
        return {
            "servers": {
                "lumbarlabel": {
                    "type": "stdio",
                    "command": command,
                    "args": args,
                    "env": env,
                }
            }
        }
    return {
        "mcpServers": {
            "lumbarlabel": {
                "command": command,
                "args": args,
                "env": env,
            }
        }
    }


def build_mcp_config(
    data_root: str | Path,
    client: str = "claude",
    *,
    env: Mapping[str, str] | None = None,
    repo_root: str | Path | None = None,
) -> dict[str, Any]:
    """Build a copy/pasteable MCP stdio configuration for ``client``.

    ``env`` and ``repo_root`` are injectable for tests; by default the current
    process environment and the source checkout root are used. Only explicitly
    selected environment variables are copied into the generated config.
    """
    if not isinstance(client, str):
        raise ValueError(f"unsupported client: {client!r}")
    client_key = client.strip().lower()
    if client_key not in _CLIENTS:
        raise ValueError(
            f"unsupported client {client!r}; expected one of: "
            + ", ".join(_CLIENTS)
        )

    environ = os.environ if env is None else env
    root = _resolve_path(data_root)
    warnings: list[str] = []

    executable = Path(sys.executable or "python").expanduser()
    try:
        executable = executable.resolve()
    except OSError:
        executable = executable.absolute()
    bundled_path = executable.with_name(_MCP_BINARY_NAME)
    packaged_available = bundled_path.is_file()

    base_env = _base_env(root, environ)
    custom_command = str(environ.get("LUMBARLABEL_MCP_COMMAND", "")).strip()
    if custom_command:
        command, args = _parse_custom_command(custom_command)
        mode = "dev"
        warnings.append("使用环境变量 LUMBARLABEL_MCP_COMMAND 指定的 MCP 命令")
        command_env = base_env
    elif packaged_available:
        command = str(bundled_path.resolve())
        args = []
        mode = "bundled"
        command_env = base_env
    else:
        mode = "dev"
        warnings.append(
            "未找到打包的 lumbarlabel-mcp，将使用开发环境 Python 与源码启动"
        )
        repo = _resolve_repo_root(environ, repo_root)
        if os.name == "nt":
            venv_python = repo / ".venv" / "Scripts" / "python.exe"
        else:
            venv_python = repo / ".venv" / "bin" / "python"
        if venv_python.is_file():
            python_path = venv_python.resolve()
        else:
            python_path = executable
            warnings.append("未找到项目虚拟环境 Python，将使用当前 Python 解释器")
        command = str(python_path)
        args = ["-m", "lumbarlabel.mcp_server"]
        command_env = dict(base_env)
        command_env["PYTHONPATH"] = str((repo / "src").resolve())

    config = _client_config(client_key, command, args, command_env)
    config_json = json.dumps(config, ensure_ascii=False, indent=2)
    return {
        "client": client_key,
        "client_label": _CLIENTS[client_key],
        "command": command,
        "args": args,
        "env": command_env,
        "config": config,
        "config_json": config_json,
        "config_paths": _config_paths(client_key, environ),
        "mode": mode,
        "packaged_available": bool(packaged_available),
        "warnings": warnings,
    }
