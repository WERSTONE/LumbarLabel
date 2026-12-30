"""Lightweight checks for MCP/release infrastructure wiring."""
from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import textwrap

ROOT = Path(__file__).resolve().parents[1]


def test_ci_has_linux_tauri_check_and_mcp_placeholders() -> None:
    ci = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    assert "tauri-check-linux:" in ci
    assert "runs-on: ubuntu-latest" in ci
    assert "libwebkit2gtk-4.1-dev" in ci
    assert "dtolnay/rust-toolchain@stable" in ci
    assert "cargo check --manifest-path src-tauri/Cargo.toml" in ci
    assert "src-tauri/bin/lumbarlabel-api" in ci
    assert "src-tauri/bin/lumbarlabel-mcp" in ci
    assert "src-tauri/bin/lumbarlabel-api.exe" in ci
    assert "src-tauri/bin/lumbarlabel-mcp.exe" in ci
    # Existing jobs remain present.
    for job in ("python:", "python-linux:", "frontend:", "tauri-check:"):
        assert job in ci


def test_release_workflow_builds_mcp_and_checks_versions() -> None:
    release = (
        ROOT / ".github" / "workflows" / "release.yml"
    ).read_text(encoding="utf-8")
    assert "verify-version:" in release
    assert "scripts/build_mcp_server.py" in release
    assert "needs: verify-version" in release
    assert "needs: [build, verify-version]" in release
    assert "permissions:\n  contents: read" in release
    assert "permissions:\n      contents: write" in release
    for path in (
        "pyproject.toml",
        "src/lumbarlabel/__init__.py",
        "frontend/package.json",
        "src-tauri/tauri.conf.json",
        "src-tauri/Cargo.toml",
    ):
        assert path in release


def test_release_version_check_script_is_executable_and_strict() -> None:
    release = (
        ROOT / ".github" / "workflows" / "release.yml"
    ).read_text(encoding="utf-8")
    match = re.search(r"python3 - <<'PY'\n(.*?)\n\s*PY\n", release, re.S)
    assert match, "verify-version inline Python script not found"
    script = textwrap.dedent(match.group(1))
    versions = _project_versions()
    assert len(set(versions.values())) == 1
    version = next(iter(versions.values()))
    env = os.environ.copy()
    env["TAG"] = f"v{version}"
    ok = subprocess.run(
        [sys.executable, "-c", script],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert ok.returncode == 0, ok.stderr + ok.stdout
    env["TAG"] = "v999.999.999"
    bad = subprocess.run(
        [sys.executable, "-c", script],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert bad.returncode != 0
    assert "mismatch" in (bad.stderr + bad.stdout).lower()


def _project_versions() -> dict[str, str]:
    def section_version(path: Path, header: str) -> str:
        text = path.read_text(encoding="utf-8")
        section = re.search(
            rf"(?ms)^\[{re.escape(header)}\]\s*(.*?)(?=^\[|\Z)", text
        )
        assert section, path
        version = re.search(r'(?m)^version\s*=\s*"([^"]+)"', section.group(1))
        assert version, path
        return version.group(1)

    init_text = (ROOT / "src" / "lumbarlabel" / "__init__.py").read_text(
        encoding="utf-8"
    )
    init_version = re.search(
        r'__version__\s*=\s*["\']([^"\']+)["\']', init_text
    )
    assert init_version
    return {
        "pyproject": section_version(ROOT / "pyproject.toml", "project"),
        "init": init_version.group(1),
        "frontend": json.loads(
            (ROOT / "frontend" / "package.json").read_text(encoding="utf-8")
        )["version"],
        "tauri": json.loads(
            (ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8")
        )["version"],
        "cargo": section_version(ROOT / "src-tauri" / "Cargo.toml", "package"),
    }


def test_tauri_configs_bundle_mcp_binary() -> None:
    cases = [
        ("tauri.windows.conf.json", "lumbarlabel-mcp.exe"),
        ("tauri.linux.conf.json", "lumbarlabel-mcp"),
    ]
    for filename, binary in cases:
        data = json.loads(
            (ROOT / "src-tauri" / filename).read_text(encoding="utf-8")
        )
        resources = data["bundle"]["resources"]
        assert f"bin/{binary}" in resources
        assert resources[f"bin/{binary}"] == binary
        api_binary = "lumbarlabel-api.exe" if binary.endswith(".exe") else "lumbarlabel-api"
        assert f"bin/{api_binary}" in resources


def test_build_sidecar_verifies_token_auth() -> None:
    source = (ROOT / "scripts" / "build_sidecar.py").read_text(encoding="utf-8")
    for needle in (
        "LUMBARLABEL_API_TOKEN",
        "X-LumbarLabel-Token",
        "secrets.token_urlsafe",
        "/api/subjects",
        "401",
        "PYTHONHOME",
        "PYTHONPATH",
    ):
        assert needle in source, needle


def test_build_mcp_server_help_and_expected_flags() -> None:
    script = ROOT / "scripts" / "build_mcp_server.py"
    result = subprocess.run(
        [sys.executable, str(script), "--help"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 0, result.stderr
    for flag in (
        "--out-dir",
        "--name",
        "--data-root",
        "--skip-verify",
        "--keep-work",
    ):
        assert flag in result.stdout
    assert "Python:" in result.stdout
    assert "Windows PowerShell:" in result.stdout
    assert "Linux / macOS / Unix shell:" in result.stdout
    assert "scripts/build_mcp_server.py" in result.stdout
    assert "scripts\\build_mcp_server.ps1" in result.stdout
    assert "scripts/build_mcp_server.sh" in result.stdout
    source = script.read_text(encoding="utf-8")
    assert "--collect-all" in source
    assert '"mcp"' in source
    assert "lumbarlabel.mcp_server" in source
    assert "2024-11-05" in source
    assert (ROOT / "scripts" / "build_mcp_server.ps1").is_file()
    assert (ROOT / "scripts" / "build_mcp_server.sh").is_file()


def test_build_mcp_server_initialize_response_detection() -> None:
    spec = importlib.util.spec_from_file_location(
        "build_mcp_server", ROOT / "scripts" / "build_mcp_server.py"
    )
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    assert module._is_initialize_response(
        '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"lumbarlabel"}}}'
    )
    assert module._is_initialize_response(
        "Content-Length: 2\r\n\r\n{\"protocolVersion\":\"2024-11-05\"}"
    )
    assert not module._is_initialize_response(
        '{"jsonrpc":"2.0","id":1,"error":{"message":"bad"}}'
    )
    assert not module._is_initialize_response("")


def test_local_packaging_docs_require_mcp_build_before_tauri_build() -> None:
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    readme_section = readme.split("### 本地打包", 1)[1].split("## 文档", 1)[0]
    assert "build_sidecar.ps1" in readme_section
    assert "build_mcp_server.ps1" in readme_section
    assert "build_sidecar.sh" in readme_section
    assert "build_mcp_server.sh" in readme_section
    assert "build_mcp_server.py" in readme_section
    assert "lumbarlabel-mcp" in readme_section

    docs = (ROOT / "docs" / "tauri_setup.md").read_text(encoding="utf-8")
    docs_section = docs.split("## Build and package", 1)[1].split(
        "## Running", 1
    )[0]
    assert "build_sidecar.ps1" in docs_section
    assert "build_mcp_server.ps1" in docs_section
    assert "build_sidecar.sh" in docs_section
    assert "build_mcp_server.sh" in docs_section
    assert "build_mcp_server.py" in docs_section
    assert "lumbarlabel-mcp" in docs_section
    assert "missing" in docs_section.lower()
