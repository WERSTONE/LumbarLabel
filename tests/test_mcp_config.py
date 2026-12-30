"""Tests for MCP client config generation and API payload handling."""
from __future__ import annotations

import json
import os
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_mcp_config import _mcp_config_payload
from lumbarlabel.core.mcp_config import build_mcp_config


@pytest.fixture(autouse=True)
def _isolate_mcp_env(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in (
        "LUMBARLABEL_MCP_COMMAND",
        "LUMBARLABEL_CONFIG_DIR",
        "LUMBARLABEL_REPO_ROOT",
        "LUMBARLABEL_API_TOKEN",
    ):
        monkeypatch.delenv(name, raising=False)


def _make_repo(tmp_path: Path, *, with_venv: bool = True) -> Path:
    repo = tmp_path / "repo"
    (repo / "src").mkdir(parents=True)
    if with_venv:
        if os.name == "nt":
            python = repo / ".venv" / "Scripts" / "python.exe"
        else:
            python = repo / ".venv" / "bin" / "python"
        python.parent.mkdir(parents=True)
        python.write_text("", encoding="utf-8")
    return repo


def _sibling_mcp_name() -> str:
    return "lumbarlabel-mcp.exe" if os.name == "nt" else "lumbarlabel-mcp"


def test_build_mcp_config_clients_structure_and_json_escape(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo = _make_repo(tmp_path)
    fake_python = tmp_path / "runtime" / "python.exe"
    fake_python.parent.mkdir()
    fake_python.write_text("", encoding="utf-8")
    monkeypatch.setattr(sys, "executable", str(fake_python))
    data_root = tmp_path / "data root" / "中文"
    config_dir = tmp_path / "config dir"
    env = {
        "LUMBARLABEL_CONFIG_DIR": str(config_dir),
        "LUMBARLABEL_API_TOKEN": "must-not-leak",
        "OPENAI_API_KEY": "must-not-leak",
    }

    for client, label in (
        ("claude", "Claude Desktop"),
        ("cursor", "Cursor"),
        ("vscode", "VS Code"),
        ("generic", "通用 JSON"),
    ):
        result = build_mcp_config(
            data_root, client, env=env, repo_root=repo
        )
        assert result["client"] == client
        assert result["client_label"] == label
        assert result["mode"] == "dev"
        assert result["packaged_available"] is False
        assert result["command"] == str(
            (
                repo / ".venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
            ).resolve()
        )
        assert result["args"] == ["-m", "lumbarlabel.mcp_server"]
        assert result["env"] == {
            "LUMBARLABEL_DATA_ROOT": str(data_root.resolve()),
            "LUMBARLABEL_CONFIG_DIR": str(config_dir.resolve()),
            "PYTHONPATH": str((repo / "src").resolve()),
        }
        assert "LUMBARLABEL_API_TOKEN" not in result["env"]
        assert "OPENAI_API_KEY" not in result["env"]
        assert any("未找到打包的 lumbarlabel-mcp" in w for w in result["warnings"])
        assert result["config_json"] == json.dumps(
            result["config"], ensure_ascii=False, indent=2
        )
        assert json.loads(result["config_json"]) == result["config"]
        # Chinese characters in paths must stay unescaped for copy/paste.
        assert "中文" in result["config_json"]
        if client == "vscode":
            server = result["config"]["servers"]["lumbarlabel"]
            assert server["type"] == "stdio"
            assert "mcpServers" not in result["config"]
        else:
            server = result["config"]["mcpServers"]["lumbarlabel"]
            assert server["command"] == result["command"]
            assert server["args"] == result["args"]
            assert server["env"] == result["env"]
            assert "type" not in server


def test_build_mcp_config_config_paths(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo = _make_repo(tmp_path)
    fake_python = tmp_path / "python.exe"
    fake_python.write_text("", encoding="utf-8")
    monkeypatch.setattr(sys, "executable", str(fake_python))
    env: dict[str, str] = {}
    if os.name == "nt":
        appdata = tmp_path / "AppData" / "Roaming"
        appdata.mkdir(parents=True)
        env["APPDATA"] = str(appdata)

    claude = build_mcp_config(tmp_path / "data", "claude", env=env, repo_root=repo)
    assert len(claude["config_paths"]) == 1
    assert claude["config_paths"][0].endswith("claude_desktop_config.json")
    if os.name == "nt":
        assert claude["config_paths"][0] == str(
            Path(env["APPDATA"]) / "Claude" / "claude_desktop_config.json"
        )
    else:
        assert claude["config_paths"][0] == str(
            Path.home() / ".config" / "Claude" / "claude_desktop_config.json"
        )

    cursor = build_mcp_config(tmp_path / "data", "cursor", env=env, repo_root=repo)
    assert cursor["config_paths"][0] == str(
        Path.home() / ".cursor" / "mcp.json"
    )
    assert any(".cursor/mcp.json" in p for p in cursor["config_paths"])

    vscode = build_mcp_config(tmp_path / "data", "vscode", env=env, repo_root=repo)
    assert len(vscode["config_paths"]) == 1
    assert ".vscode/mcp.json" in vscode["config_paths"][0]

    generic = build_mcp_config(tmp_path / "data", "generic", env=env, repo_root=repo)
    assert generic["config_paths"] == []


def test_build_mcp_config_bundled_branch(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    runtime = tmp_path / "runtime"
    runtime.mkdir()
    fake_python = runtime / ("python.exe" if os.name == "nt" else "python")
    fake_python.write_text("", encoding="utf-8")
    sibling = runtime / _sibling_mcp_name()
    sibling.write_text("", encoding="utf-8")
    monkeypatch.setattr(sys, "executable", str(fake_python))

    data_root = tmp_path / "data"
    config_dir = tmp_path / "config"
    result = build_mcp_config(
        data_root,
        "claude",
        env={"LUMBARLABEL_CONFIG_DIR": str(config_dir)},
        repo_root=tmp_path / "does-not-matter",
    )
    assert result["mode"] == "bundled"
    assert result["packaged_available"] is True
    assert result["command"] == str(sibling.resolve())
    assert result["args"] == []
    assert result["env"] == {
        "LUMBARLABEL_DATA_ROOT": str(data_root.resolve()),
        "LUMBARLABEL_CONFIG_DIR": str(config_dir.resolve()),
    }
    assert "PYTHONPATH" not in result["env"]
    assert not any(
        "未找到打包的 lumbarlabel-mcp" in w for w in result["warnings"]
    )


def test_build_mcp_config_env_command_override(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo = _make_repo(tmp_path)
    runtime = tmp_path / "runtime"
    runtime.mkdir()
    fake_python = runtime / "python.exe"
    fake_python.write_text("", encoding="utf-8")
    monkeypatch.setattr(sys, "executable", str(fake_python))
    custom = tmp_path / "bin" / "custom mcp server"
    custom.parent.mkdir()
    custom.write_text("", encoding="utf-8")
    env = {"LUMBARLABEL_MCP_COMMAND": f'"{custom}" --stdio'}

    result = build_mcp_config(tmp_path / "data", "cursor", env=env, repo_root=repo)
    assert result["mode"] == "dev"
    assert result["command"] == str(custom.resolve())
    assert result["args"] == ["--stdio"]
    assert result["env"] == {
        "LUMBARLABEL_DATA_ROOT": str((tmp_path / "data").resolve())
    }
    assert any("LUMBARLABEL_MCP_COMMAND" in w for w in result["warnings"])

    # A full path with spaces that exists is kept as one command.
    direct = build_mcp_config(
        tmp_path / "data",
        "generic",
        env={"LUMBARLABEL_MCP_COMMAND": str(custom)},
        repo_root=repo,
    )
    assert direct["command"] == str(custom.resolve())
    assert direct["args"] == []


def test_build_mcp_config_invalid_client(tmp_path: Path) -> None:
    with pytest.raises(ValueError):
        build_mcp_config(tmp_path, "unknown")


def test_mcp_config_payload_defaults_and_invalid_client(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    repo = _make_repo(tmp_path)
    runtime = tmp_path / "runtime"
    runtime.mkdir()
    fake_python = runtime / "python.exe"
    fake_python.write_text("", encoding="utf-8")
    monkeypatch.setattr(sys, "executable", str(fake_python))
    monkeypatch.setenv("LUMBARLABEL_REPO_ROOT", str(repo))
    state = SimpleNamespace(data_root=tmp_path / "data")

    default = _mcp_config_payload(state, {})
    assert default["client"] == "claude"
    assert default["client_label"] == "Claude Desktop"
    assert default["env"]["LUMBARLABEL_DATA_ROOT"] == str(
        (tmp_path / "data").resolve()
    )

    vscode = _mcp_config_payload(state, {"client": ["vscode"]})
    assert vscode["client"] == "vscode"
    assert "servers" in vscode["config"]

    with pytest.raises(ApiError) as exc_info:
        _mcp_config_payload(state, {"client": ["not-a-client"]})
    assert exc_info.value.status == 400
    assert exc_info.value.message == "invalid client"
