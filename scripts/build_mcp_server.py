#!/usr/bin/env python3
"""Build and verify the standalone LumbarLabel MCP stdio server.

Run from the repository root (or through scripts/build_mcp_server.ps1 / .sh):

    uv run python scripts/build_mcp_server.py
    uv run python scripts/build_mcp_server.py --skip-verify
    uv run python scripts/build_mcp_server.py --out-dir src-tauri/bin
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
from pathlib import Path
import queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"

INITIALIZE_REQUEST = {
    "jsonrpc": "2.0",
    "id": 1,
    "method": "initialize",
    "params": {
        "protocolVersion": "2024-11-05",
        "capabilities": {},
        "clientInfo": {"name": "lumbarlabel-verify", "version": "1"},
    },
}


def _kill_tree(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
    else:
        try:
            os.killpg(proc.pid, signal.SIGTERM)
        except (ProcessLookupError, PermissionError):
            pass
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        try:
            proc.kill()
        except OSError:
            pass


def _is_initialize_response(text: str) -> bool:
    stripped = text.strip()
    if not stripped:
        return False
    if stripped.startswith("{"):
        try:
            payload = json.loads(stripped)
        except json.JSONDecodeError:
            payload = None
        if isinstance(payload, dict):
            if "result" in payload:
                return True
            result = payload.get("result")
            if isinstance(result, dict) and (
                "serverInfo" in result or "protocolVersion" in result
            ):
                return True
    # Fallback for Content-Length framed or pretty-printed responses.
    return (
        '"result"' in stripped
        or '"serverInfo"' in stripped
        or '"protocolVersion"' in stripped
    )


def verify_mcp_server(exe: Path, data_root: str | None) -> None:
    verify_dir = Path(tempfile.mkdtemp(prefix="lumbarlabel-mcp-verify-"))
    verify_config = verify_dir / "config"
    verify_config.mkdir(parents=True, exist_ok=True)
    if data_root:
        effective_root = str(Path(data_root).expanduser().resolve())
    else:
        temp_data = verify_dir / "data-root"
        temp_data.mkdir(parents=True, exist_ok=True)
        effective_root = str(temp_data)
    err_log = verify_dir / "mcp.err.log"
    out_lines: list[str] = []
    proc: subprocess.Popen | None = None
    verified = False
    print(
        f"[build_mcp_server] Verifying MCP initialize handshake "
        f"(data-root={effective_root})"
    )
    try:
        env = os.environ.copy()
        for key in ("PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP"):
            env.pop(key, None)
        env["LUMBARLABEL_DATA_ROOT"] = effective_root
        env["LUMBARLABEL_CONFIG_DIR"] = str(verify_config)
        env["PYTHONIOENCODING"] = "utf-8"
        env.pop("LUMBARLABEL_API_TOKEN", None)
        kwargs: dict = {}
        if os.name == "nt":
            kwargs["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        else:
            kwargs["start_new_session"] = True
        with open(err_log, "wb") as stderr:
            proc = subprocess.Popen(
                [str(exe)],
                cwd=str(verify_dir),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=stderr,
                env=env,
                **kwargs,
            )
        lines: queue.Queue[bytes | None] = queue.Queue()

        def _read_stdout() -> None:
            assert proc is not None and proc.stdout is not None
            try:
                for raw_line in proc.stdout:
                    lines.put(raw_line)
            except (OSError, ValueError):
                pass
            finally:
                lines.put(None)

        threading.Thread(target=_read_stdout, daemon=True).start()
        try:
            assert proc.stdin is not None
            proc.stdin.write(
                (json.dumps(INITIALIZE_REQUEST) + "\n").encode("utf-8")
            )
            proc.stdin.flush()
        except (BrokenPipeError, OSError, AssertionError):
            pass
        deadline = time.monotonic() + 15.0
        while time.monotonic() < deadline:
            remaining = deadline - time.monotonic()
            try:
                raw = lines.get(timeout=min(0.25, max(0.01, remaining)))
            except queue.Empty:
                if proc.poll() is not None:
                    try:
                        raw = lines.get_nowait()
                    except queue.Empty:
                        break
                else:
                    continue
            if raw is None:
                break
            text = raw.decode("utf-8", errors="replace").strip()
            if text:
                out_lines.append(text)
                if _is_initialize_response(text):
                    verified = True
                    break
        if verified:
            print("[build_mcp_server] MCP initialize handshake OK")
            return
        stderr_text = (
            err_log.read_text(encoding="utf-8", errors="replace")
            if err_log.is_file()
            else ""
        )
        exit_code = proc.poll() if proc is not None else None
        raise RuntimeError(
            "MCP initialize handshake failed within 15s. "
            f"exit_code={exit_code} stdout={' | '.join(out_lines[-5:])!r} "
            f"stderr={stderr_text!r}"
        )
    finally:
        if proc is not None:
            try:
                if proc.stdin is not None:
                    proc.stdin.close()
            except OSError:
                pass
            _kill_tree(proc)
            for stream in (proc.stdout, proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
        shutil.rmtree(verify_dir, ignore_errors=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Build and verify the standalone LumbarLabel MCP stdio server.\n\n"
            "Python:\n"
            "  uv run python scripts/build_mcp_server.py\n"
            "  uv run python scripts/build_mcp_server.py --skip-verify\n\n"
            "Windows PowerShell:\n"
            "  .\\scripts\\build_mcp_server.ps1\n"
            "  .\\scripts\\build_mcp_server.ps1 -SkipVerify\n\n"
            "Linux / macOS / Unix shell:\n"
            "  ./scripts/build_mcp_server.sh\n"
            "  ./scripts/build_mcp_server.sh --skip-verify\n"
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--out-dir", default="", help="output directory (default: src-tauri/bin)")
    parser.add_argument("--name", default="lumbarlabel-mcp", help="executable base name")
    parser.add_argument("--data-root", default="", help="data root used during verification")
    parser.add_argument(
        "--skip-verify",
        action="store_true",
        help="build without the MCP initialize handshake check",
    )
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="keep the PyInstaller intermediate build directory",
    )
    args = parser.parse_args(argv)

    out_dir = (
        Path(args.out_dir).expanduser().resolve()
        if args.out_dir
        else ROOT / "src-tauri" / "bin"
    )
    pyi_root = ROOT / "src-tauri" / "target" / "pyinstaller"
    build_dir = pyi_root / "mcp_build"
    spec_dir = pyi_root / "mcp_spec"
    launcher = spec_dir / "lumbarlabel_mcp_launcher.py"
    out_dir.mkdir(parents=True, exist_ok=True)
    build_dir.mkdir(parents=True, exist_ok=True)
    spec_dir.mkdir(parents=True, exist_ok=True)
    if not (SRC / "lumbarlabel" / "mcp_server.py").is_file():
        raise RuntimeError(
            f"src/lumbarlabel/mcp_server.py not found under {ROOT}"
        )

    launcher.write_text(
        "from lumbarlabel.mcp_server import main\n\n"
        "if __name__ == '__main__':\n"
        "    main()\n",
        encoding="ascii",
    )
    exe_name = f"{args.name}.exe" if os.name == "nt" else args.name
    exe_path = out_dir / exe_name

    try:
        import PyInstaller  # noqa: F401
        from PyInstaller.utils.hooks import collect_submodules
    except ImportError as exc:
        raise RuntimeError(
            "PyInstaller not installed. Run 'uv sync --dev' in the repository root."
        ) from exc

    # ``collect-all mcp`` imports every submodule and fails because mcp.cli
    # requires the optional typer CLI extra. Collect all other mcp submodules
    # explicitly instead (equivalent packaging for the stdio server).
    mcp_hiddenimports = collect_submodules(
        "mcp",
        filter=lambda name: name != "mcp.cli" and not name.startswith("mcp.cli."),
    )
    print(f"[build_mcp_server] Repo root : {ROOT}")
    print(f"[build_mcp_server] Output    : {exe_path}")
    pyi_args = [
        "--noconfirm",
        "--clean",
        "--onefile",
        "--name",
        args.name,
        "--distpath",
        str(out_dir),
        "--workpath",
        str(build_dir),
        "--specpath",
        str(spec_dir),
        "--paths",
        str(SRC),
        "--collect-submodules",
        "lumbarlabel.core",
        "--collect-submodules",
        "lumbarlabel.mcp_server",
        "--collect-data",
        "mcp",
        "--hidden-import",
        "lumbarlabel.mcp_server",
        "--hidden-import",
        "PIL.Image",
        "--hidden-import",
        "PIL.ImageDraw",
        "--hidden-import",
        "PIL.ImageEnhance",
        "--hidden-import",
        "PIL.ImageFilter",
        "--hidden-import",
        "PIL.ImageFont",
        "--exclude-module",
        "tkinter",
        "--exclude-module",
        "pytest",
        "--exclude-module",
        "matplotlib",
    ]
    for module_name in mcp_hiddenimports:
        pyi_args.extend(["--hidden-import", module_name])
    if importlib.util.find_spec("mcp_types") is not None:
        pyi_args.extend(["--collect-all", "mcp_types"])
    pyi_args.append(str(launcher))
    print("[build_mcp_server] Running PyInstaller ...")
    subprocess.run(
        [sys.executable, "-m", "PyInstaller", *pyi_args],
        cwd=str(ROOT),
        check=True,
    )
    if not exe_path.is_file():
        raise RuntimeError(
            f"Expected MCP server executable was not produced: {exe_path}"
        )
    size_mb = exe_path.stat().st_size / (1024 * 1024)
    print(f"[build_mcp_server] Built {exe_path} ({size_mb:.2f} MB)")
    if not args.keep_work:
        shutil.rmtree(build_dir, ignore_errors=True)
    if args.skip_verify:
        print(
            "[build_mcp_server] --skip-verify set; skipping MCP initialize verification."
        )
        return 0
    verify_mcp_server(exe_path, args.data_root or None)
    print("[build_mcp_server] MCP server verified and temporary process stopped.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
