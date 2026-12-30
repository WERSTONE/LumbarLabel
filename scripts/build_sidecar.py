#!/usr/bin/env python3
"""Build and verify the standalone LumbarLabel API sidecar cross-platform.

Run from the repository root (or through scripts/build_sidecar.ps1 / .sh):

    uv run python scripts/build_sidecar.py
    uv run python scripts/build_sidecar.py --skip-verify
    uv run python scripts/build_sidecar.py --data-root D:/data/objects
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _health_ok(port: int) -> str | None:
    url = f"http://127.0.0.1:{port}/api/health"
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            if response.status == 200:
                return response.read().decode("utf-8", "replace")
    except (OSError, urllib.error.URLError, TimeoutError):
        return None
    return None


def _http_status(url: str, headers: dict[str, str] | None = None) -> int | None:
    request = urllib.request.Request(url, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            response.read()
            return int(response.status)
    except urllib.error.HTTPError as exc:
        try:
            exc.read()
        except Exception:
            pass
        return int(exc.code)
    except (OSError, urllib.error.URLError, TimeoutError):
        return None


def _kill_tree(proc: subprocess.Popen[bytes]) -> None:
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


def verify_sidecar(exe: Path, data_root: str | None) -> None:
    verify_dir = Path(tempfile.mkdtemp(prefix="lumbarlabel-sidecar-verify-"))
    verify_data = verify_dir / "data-root"
    verify_data.mkdir()
    verify_config = verify_dir / "config"
    verify_config.mkdir()
    effective_root = data_root or str(verify_data)
    port = _free_port()
    token = secrets.token_urlsafe(24)
    child_env = os.environ.copy()
    for key in ("PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP"):
        child_env.pop(key, None)
    child_env["LUMBARLABEL_API_TOKEN"] = token
    child_env["LUMBARLABEL_CONFIG_DIR"] = str(verify_config)
    out_log = verify_dir / "sidecar.out.log"
    err_log = verify_dir / "sidecar.err.log"
    print(
        f"[build_sidecar] Verifying sidecar on http://127.0.0.1:{port} "
        f"(data-root={effective_root})"
    )
    proc: subprocess.Popen[bytes] | None = None
    verified = False
    try:
        with open(out_log, "wb") as stdout, open(err_log, "wb") as stderr:
            kwargs: dict = {}
            if os.name == "nt":
                kwargs["creationflags"] = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            else:
                kwargs["start_new_session"] = True
            proc = subprocess.Popen(
                [
                    str(exe),
                    "--host",
                    "127.0.0.1",
                    "--port",
                    str(port),
                    "--data-root",
                    effective_root,
                ],
                cwd=str(verify_dir),
                stdin=subprocess.DEVNULL,
                stdout=stdout,
                stderr=stderr,
                env=child_env,
                **kwargs,
            )
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    err = err_log.read_text(encoding="utf-8", errors="replace")
                    raise RuntimeError(
                        f"Sidecar exited early with code {proc.returncode}. stderr: {err}"
                    )
                body = _health_ok(port)
                if body is not None:
                    print(f"[build_sidecar] Health 200 OK: {body}")
                    subjects_url = f"http://127.0.0.1:{port}/api/subjects"
                    auth_status = _http_status(
                        subjects_url, {"X-LumbarLabel-Token": token}
                    )
                    if auth_status != 200:
                        raise RuntimeError(
                            "Authenticated /api/subjects returned "
                            f"{auth_status}, expected 200"
                        )
                    unauth_status = _http_status(subjects_url)
                    if unauth_status != 401:
                        raise RuntimeError(
                            "Unauthenticated /api/subjects returned "
                            f"{unauth_status}, expected 401"
                        )
                    print(
                        "[build_sidecar] Token auth verified "
                        "(200 with token, 401 without)"
                    )
                    verified = True
                    break
                time.sleep(0.3)
        if not verified:
            out = out_log.read_text(encoding="utf-8", errors="replace")
            err = err_log.read_text(encoding="utf-8", errors="replace")
            raise RuntimeError(
                f"Sidecar health check did not return 200 within 45s. "
                f"stdout: {out} stderr: {err}"
            )
    finally:
        if proc is not None:
            _kill_tree(proc)
        # Give the port a moment to close before removing the temp directory.
        for _ in range(10):
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.25):
                    time.sleep(0.2)
            except OSError:
                break
        shutil.rmtree(verify_dir, ignore_errors=True)
    if not verified:
        raise RuntimeError("Sidecar verification failed.")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", default="", help="output directory (default: src-tauri/bin)")
    parser.add_argument("--name", default="lumbarlabel-api", help="executable base name")
    parser.add_argument("--data-root", default="", help="data root used during verification")
    parser.add_argument("--skip-verify", action="store_true", help="build without health check")
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="keep the PyInstaller intermediate build directory",
    )
    args = parser.parse_args(argv)

    out_dir = Path(args.out_dir).expanduser().resolve() if args.out_dir else ROOT / "src-tauri" / "bin"
    pyi_root = ROOT / "src-tauri" / "target" / "pyinstaller"
    build_dir = pyi_root / "build"
    spec_dir = pyi_root / "spec"
    launcher = spec_dir / "lumbarlabel_api_launcher.py"
    out_dir.mkdir(parents=True, exist_ok=True)
    build_dir.mkdir(parents=True, exist_ok=True)
    spec_dir.mkdir(parents=True, exist_ok=True)
    if not (SRC / "lumbarlabel" / "api" / "server.py").is_file():
        raise RuntimeError(f"src/lumbarlabel/api/server.py not found under {ROOT}")

    launcher.write_text(
        "from lumbarlabel.api.server import main\n\n"
        "if __name__ == '__main__':\n"
        "    raise SystemExit(main())\n",
        encoding="ascii",
    )
    exe_name = f"{args.name}.exe" if os.name == "nt" else args.name
    exe_path = out_dir / exe_name

    try:
        import PyInstaller  # noqa: F401
    except ImportError as exc:
        raise RuntimeError(
            "PyInstaller not installed. Run 'uv sync --dev' in the repository root."
        ) from exc

    print(f"[build_sidecar] Repo root : {ROOT}")
    print(f"[build_sidecar] Output    : {exe_path}")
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
        "lumbarlabel.api",
        "--collect-submodules",
        "lumbarlabel.core",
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
        "mcp",
        "--exclude-module",
        "pytest",
        "--exclude-module",
        "matplotlib",
        str(launcher),
    ]
    print("[build_sidecar] Running PyInstaller ...")
    subprocess.run(
        [sys.executable, "-m", "PyInstaller", *pyi_args],
        cwd=str(ROOT),
        check=True,
    )
    if not exe_path.is_file():
        raise RuntimeError(f"Expected sidecar executable was not produced: {exe_path}")
    size_mb = exe_path.stat().st_size / (1024 * 1024)
    print(f"[build_sidecar] Built {exe_path} ({size_mb:.2f} MB)")
    if not args.keep_work:
        shutil.rmtree(build_dir, ignore_errors=True)
    if args.skip_verify:
        print("[build_sidecar] --skip-verify set; skipping health verification.")
        return 0
    verify_sidecar(exe_path, args.data_root or None)
    print("[build_sidecar] Sidecar verified and temporary server stopped.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
