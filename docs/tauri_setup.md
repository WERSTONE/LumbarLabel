# LumbarLabel Tauri v2 Desktop Setup

The desktop app lives in `src-tauri/` (Tauri v2, Rust) and loads the React/TS frontend in
`frontend/` (Vite). It launches a local Python API sidecar on `127.0.0.1` using a free
per-launch loopback port (preferring `8765`), authenticated with a random per-launch token.
Release builds bundle a standalone PyInstaller executable (`lumbarlabel-api` on Linux,
`lumbarlabel-api.exe` on Windows), so the installed app needs no Python on the target machine.
Development runs fall back to the repository's uv-managed `.venv` (`python -m lumbarlabel.api`)
when no bundled sidecar is present.

Supported desktop targets: Windows x64 (NSIS) and Linux x64 (deb/AppImage).
The release workflow builds both targets on their native GitHub-hosted runners.

## Prerequisites

### Windows x64 / PowerShell

| Component | Requirement | Notes |
| --- | --- | --- |
| Python + uv | Python 3.11, uv installed | Run `uv sync --dev` at repo root; creates `.venv\Scripts\python.exe` and installs pytest, mcp, pyinstaller. |
| Node.js / npm | Node 20+ | Needed for Vite dev server, `frontend/dist`, and local Tauri CLI. |
| Rust | stable via rustup | `cargo` / `rustc` on `PATH`. |
| MSVC Build Tools | VS Build Tools 2022, "Desktop development with C++" + Windows SDK | Required for linking on Windows. |
| Linux build dependencies | Ubuntu: `libwebkit2gtk-4.1-dev build-essential curl wget file patchelf libfuse2 libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` | Required for native Linux Tauri builds. |
| WebView2 | Evergreen Runtime | Preinstalled on current Windows 11; install on older systems. |
| Tauri CLI | `@tauri-apps/cli` 2.x in `frontend/` devDependencies | `run-tauri.ps1` auto-detects `frontend/node_modules/.bin/tauri(.cmd)`; `cargo install tauri-cli --version "^2"` is an alternative. |
| NSIS | Downloaded automatically by Tauri CLI on first `tauri build` | Needs GitHub access; cached under `%LOCALAPPDATA%\tauri`. First download can time out on a flaky network — retry. |

No global Python packages are required. `tauri-plugin-shell` is not used: the Rust shell spawns the
sidecar with `std::process::Command` and a Windows Job Object for cleanup.

## Key files

- `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `src-tauri/src/{main,lib}.rs`
- `src-tauri/icons/` — application icons (32/128/256/512 PNG and multi-size ICO)
- `run-tauri.ps1` / `run-tauri.sh` — Windows/Linux dev launch wrappers
- `scripts/build_mcp_server.py` / `.ps1` / `.sh` — PyInstaller build for the standalone `lumbarlabel-mcp` MCP server (bundled alongside the API sidecar resource)
- `scripts/build_sidecar.py` — cross-platform PyInstaller sidecar build/verification (Windows outputs `.exe`, Unix outputs `lumbarlabel-api`)
- `scripts/build_sidecar.ps1` / `scripts/build_sidecar.sh` — platform wrappers
- `run-web.ps1` / `run-tauri.ps1` (Windows PowerShell) and `run-web.sh` / `run-tauri.sh` (Linux)
- `tauri.windows.conf.json`, `tauri.linux.conf.json` — platform bundle resources and targets
- `.github/workflows/release.yml` — Windows x64 + Linux x64 draft release workflow
- `docs/tauri_migration.md` — architecture and local API contract

## Sidecar resolution, port and launch token

On startup `src-tauri/src/lib.rs` never reuses an existing server (an unknown server would not
know this launch's token). For every launch it:

1. Generates a random 64-character lowercase hex token (32 bytes from the OS RNG via `getrandom`).
2. Chooses a free loopback port: prefers `127.0.0.1:8765`, otherwise tries `8766..=8815`,
   otherwise an OS-assigned ephemeral loopback port (connect probe + bind probe so busy ports are
   skipped).
3. Resolves the sidecar in order:
   1. `LUMBARLABEL_API_SIDECAR` explicit executable path (if the file exists).
   2. Bundled executable `lumbarlabel-api.exe` (Windows) or `lumbarlabel-api` (Linux),
      searched next to the app executable, in `resource_dir`, and in `bin/` / `resources/`
      subfolders of those.
   3. Dev fallback: `LUMBARLABEL_PYTHON`, then `<repo>/.venv/bin/python` (Linux) or
      `<repo>/.venv/Scripts/python.exe` (Windows) (from `uv sync`), then `python3`/`python` on `PATH`;
      repo root comes from `LUMBARLABEL_REPO_ROOT`, exe ancestors, or cwd.
4. Spawns it with `--host 127.0.0.1 --port <chosen-port> --data-root <root>` and environment
   `LUMBARLABEL_API_TOKEN=<token>`. Bundled/explicit sidecars run without Python args and without
   `PYTHONPATH`/`PYTHONHOME`; the dev fallback runs
   `<python> -m lumbarlabel.api --host 127.0.0.1 --port <chosen-port> --data-root <root>` with
   `PYTHONPATH=<repo>/src`.
5. Polls `GET http://127.0.0.1:<chosen-port>/api/health` for up to 25s in a background thread.
   `/api/health` stays open (no token) so the probe works; every other `/api/*` request must send
   the token via the `X-LumbarLabel-Token` header or `?token=` query parameter.
6. Stores `{ api_base: "http://127.0.0.1:<port>/api", token }` in Tauri managed state and exposes
   it through the Tauri command `get_api_config` (registered with `invoke_handler`). The token is
   never logged; only the chosen port is logged.

stdout/stderr are forwarded with a `[lumbarlabel][api]` prefix. Windows assigns the child tree to a
kill-on-close Job Object; graceful exit and force-kill both terminate the sidecar. The window is
shown immediately and the frontend handles API startup errors.

| Variable | Purpose |
| --- | --- |
| `LUMBARLABEL_API_SIDECAR` | Explicit sidecar executable path (overrides bundled/dev resolution). |
| `LUMBARLABEL_PYTHON` | Dev Python interpreter path/name (also honored by `run-web.ps1`). |
| `LUMBARLABEL_DATA_ROOT` | Subject data root override. Without it, the app uses the directory selected in Settings (persisted in `~/.lumbarlabel/settings.json`), otherwise `~/Documents/LumbarLabel` on both Windows and Linux. |
| `LUMBARLABEL_CONFIG_DIR` | Config directory override (default `~/.lumbarlabel`); holds agent config and selected data directory. |
| `LUMBARLABEL_REPO_ROOT` | Explicit repository root containing `src/lumbarlabel` (dev fallback). |
| `LUMBARLABEL_API_TOKEN` | Generated per launch by Rust and passed to the sidecar (overrides any inherited value for the child). For browser/`run-web` mode, setting it enables backend token auth for direct API clients; the browser frontend has no token input, so do not set it when using `run-web` in a browser (otherwise `/api/*` returns 401), or use the desktop app for token-protected operation. |

Tauri config highlights: `productName`/`identifier` = `LumbarLabel` / `com.lumbarlabel.desktop`,
version `0.1.1`; window `main` 1440x920 (min 1024x640, `decorations: false`, custom titlebar);
`frontendDist: ../frontend/dist`; `devUrl: http://localhost:5173`; bundle resources copy
`bin/lumbarlabel-api.exe` / `bin/lumbarlabel-mcp.exe` (Windows) or `bin/lumbarlabel-api` / `bin/lumbarlabel-mcp` (Linux) into the installed app resources. Capabilities grant only `main` window controls
(minimize/maximize/unmaximize/toggle-maximize/close/start-dragging), the native directory picker
(`dialog:allow-open`), plus `core:default`; the app
command `get_api_config` is a custom `invoke_handler` command and needs no extra capability. No
shell/filesystem/HTTP plugin permissions. Production CSP allows `'self'`, Tauri IPC
(`ipc: http://ipc.localhost`), any loopback API port (`http://127.0.0.1:*`, `http://localhost:*`)
for connect/img, and `data:`/`blob:` images; inline styles are allowed for React, scripts are
`'self'` (Tauri adds asset hashes). `devCsp` additionally allows Vite HMR
(`ws://localhost:5173`, `ws://127.0.0.1:5173`, inline/eval scripts). `freezePrototype` remains
default `false`.

## Build and package

Run both the API sidecar build and the MCP server build before `tauri build`; the
Tauri bundle configuration expects both `lumbarlabel-api(.exe)` and
`lumbarlabel-mcp(.exe)` under `src-tauri/bin`. Building without the MCP binary fails
when Tauri tries to bundle the missing `lumbarlabel-mcp(.exe)` resource.

```powershell
# Windows
.\scripts\build_sidecar.ps1
.\scripts\build_mcp_server.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

```bash
# Linux
./scripts/build_sidecar.sh
./scripts/build_mcp_server.sh
cd src-tauri
../frontend/node_modules/.bin/tauri build --bundles deb,appimage
```

The Python entry points are equivalent: `uv run python scripts/build_sidecar.py` and
`uv run python scripts/build_mcp_server.py` (both accept `--skip-verify`).

`scripts/build_sidecar.py` accepts `--out-dir`, `--name`, `--data-root`, `--skip-verify`,
`--keep-work`; the PowerShell wrapper exposes the equivalent `-OutDir`, `-Name`, `-DataRoot`,
`-SkipVerify`, `-KeepWork`.

The sidecar build uses PyInstaller `--onefile` with `--paths src`, collecting `lumbarlabel.api`
and `lumbarlabel.core`, hidden imports for `PIL.Image*`, and excluding heavy/unused modules.
Unless verification is skipped, it launches the sidecar on a free loopback port with a temp data
root and per-launch token, checks unauthenticated `/api/health`, authenticated `/api/subjects`
with `X-LumbarLabel-Token`, and `401` without the token, then kills the process tree (Windows
`taskkill`; POSIX process group) and removes the temp directory. `scripts/build_mcp_server.py`
builds the standalone MCP server (`lumbarlabel-mcp`) and verifies an MCP `initialize` handshake.
PyInstaller cannot cross-compile: build sidecars on each target OS/architecture.

Artifacts:

| Artifact | Path |
| --- | --- |
| Standalone sidecar | `src-tauri/bin/lumbarlabel-api.exe` (Windows) / `src-tauri/bin/lumbarlabel-api` (Linux) |
| Release app | `src-tauri\target\release\lumbarlabel.exe` |
| Release resource copy | `src-tauri/target/release/lumbarlabel-api(.exe)` |
| NSIS installer (Windows) | `src-tauri/target/release/bundle/nsis/LumbarLabel_0.1.1_x64-setup.exe` |
| Linux bundle | `src-tauri/target/release/bundle/deb/*.deb` / `bundle/appimage/*.AppImage` |

NSIS default is a per-user install containing `lumbarlabel.exe`, `lumbarlabel-api.exe`, and
`uninstall.exe`. The installer is unsigned. Build the sidecar first; it is generated and
git-ignored. Build each target on its native OS; the release workflow produces both Windows x64
and Linux x64 assets from the same tag.

## Running

```powershell
# Windows PowerShell
.\run-tauri.ps1 -DataRoot D:/data/objects -NoInstall
.\run-web.ps1                    # API + frontend/dist at http://127.0.0.1:8765/
.\run-web.ps1 -Build
.\run-web.ps1 -Dev               # API + Vite (http://localhost:5173/, proxies /api)
.\run-web.ps1 -Port 8765 -NoBrowser
```

```bash
# Linux
./run-tauri.sh --data-root "$HOME/Documents/LumbarLabel"
./run-web.sh                    # API + frontend/dist
./run-web.sh --dev              # API + Vite
./run-web.sh --build --no-browser
```

`run-tauri.ps1` checks npm/cargo, installs `frontend/node_modules` if missing, ensures `.venv`
(`uv sync` if missing), sets `LUMBARLABEL_REPO_ROOT` / `PYTHONPATH` / data root, and runs the local
Tauri CLI `dev`. In dev, the debug binary has no bundled sidecar next to it, so it uses `.venv`
Python unless `LUMBARLABEL_API_SIDECAR` points to one. `run-web.ps1` prefers repo `.venv`, runs
`uv sync` if missing, and stops a background API in `-Dev` mode via `finally`.

> 验证状态与测试数量不写入本开发文档；发布前请以仓库测试与构建结果为准。

## Security and known limitations

- Loopback only: Python API binds `127.0.0.1`; no LAN exposure.
- **Per-launch token auth:** Rust generates a random 64-hex token each launch and passes
  `LUMBARLABEL_API_TOKEN` to the sidecar. `/api/health` stays open for the launcher probe; all
  other `/api/*` endpoints require `X-LumbarLabel-Token` or `?token=` .
  The frontend obtains `{ api_base, token }` only through the Tauri `get_api_config` command; the
  token is not logged. Backend CORS is restricted to loopback/Tauri origins. Browser mode
  (`run-web.ps1`/`.sh`) has no token and is intended for local development only: keep it bound to
  `127.0.0.1` and do not browse untrusted sites while it is running. Write requests require
  `Content-Type: application/json` and reject disallowed `Origin` values.
- Production CSP is strict (scripts `'self'` + Tauri hashes; connect/img only self, IPC and any
  loopback port); `devCsp` (Vite HMR) is dev-only. `freezePrototype` stays `false`.
- Installer is unsigned (no Authenticode certificate / signing command configured); SmartScreen
  may warn. Linux builds are unsigned but provide `SHA256SUMS.txt` in each draft Release.
- PyInstaller `--onefile` extracts to temp on launch: first startup ~2–3s (Rust health timeout 25s).
- The app never reuses an existing server: if `8765` is busy it launches on `8766+` (or an
  ephemeral port) and never stops a server it did not spawn. Stale servers from older builds must
  be stopped manually (`taskkill /PID <pid> /T /F` on Windows; `kill -TERM -<pgid>` on POSIX).
- Source images are never modified; annotation persistence goes through the Python API store rules. MCP render previews are written only to the system temp directory and pruned automatically.

## Troubleshooting

| Symptom | Check / fix |
| --- | --- |
| `cargo` not recognized / `link.exe not found` | Windows: install Rust stable via rustup + VS Build Tools 2022 C++ workload & Windows SDK; reopen terminal; `rustup default stable-msvc`. Linux: install Rust via rustup and the platform compiler toolchain. |
| Blank window / WebView2 error | Install Microsoft Edge WebView2 Evergreen Runtime. |
| `Tauri CLI not found` | `npm --prefix frontend install` (local `@tauri-apps/cli`), or `cargo install tauri-cli --version "^2"`. |
| `tauri build` fails: sidecar or MCP resource missing | Run both `scripts/build_sidecar.py` (or `build_sidecar.ps1` / `build_sidecar.sh`) and `scripts/build_mcp_server.py` (or `build_mcp_server.ps1` / `build_mcp_server.sh`) first; both binaries are git-ignored and platform-specific. |
| NSIS download fails (`timeout: global`) | Retry `tauri build --bundles nsis`; cache lives in `%LOCALAPPDATA%\tauri` and needs GitHub access. |
| `failed to spawn bundled API sidecar` | Verify `lumbarlabel-api.exe` (Windows) or `lumbarlabel-api` (Linux) exists next to the main binary / in resources, or set `LUMBARLABEL_API_SIDECAR`; Windows may block an unsigned downloaded exe. |
| `failed to spawn Python API sidecar` (dev) | Run `uv sync --dev`; test `uv run python -c "import PIL, numpy"`; or set `LUMBARLABEL_PYTHON`. |
| Window opens but frontend says API unavailable | Check stderr lines prefixed `[lumbarlabel][api]` and the logged `selected loopback API port <N>`; `curl http://127.0.0.1:<N>/api/health`; verify sidecar resolution. |
| API health timeout (25s) | Run `uv run python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <data-dir>` (add `--log-level DEBUG`) or the frozen exe manually and read the traceback; check the logged chosen port. |
| `401 unauthorized` / frontend can't call API | Desktop: frontend must fetch `get_api_config` and send `X-LumbarLabel-Token` (or `?token=`) on every `/api/*` request except `/api/health`; ensure the sidecar/installer were rebuilt after backend changes. Browser mode (`run-web`) has no client token input: leave `LUMBARLABEL_API_TOKEN` unset for the browser UI. To test a token-protected backend directly, pass `X-LumbarLabel-Token` with curl/scripts. |
| Port `8765` already in use | Expected if another app/dev server owns it: the launcher probes and picks `8766+` or an ephemeral port, and the frontend uses the returned `api_base`. Nothing to fix; check logs for the chosen port. |
| Wrong data root in app | The app always launches its own sidecar (no reuse); check `LUMBARLABEL_DATA_ROOT`, the path shown in Settings, and restart. |
| Vite dev server port mismatch | `devUrl` is fixed at `http://localhost:5173` (`strictPort: true`); `run-web.ps1 -Dev -Port <n>` passes the API port to Vite via `LUMBARLABEL_API_PORT`. Avoid running two dev servers. |
| `scripts/build_sidecar.ps1` fails: `uv not found` | Install uv, run `uv sync --dev` at repo root (PyInstaller is a dev dependency). |
| PowerShell execution policy blocks scripts | `powershell -ExecutionPolicy Bypass -File .\scripts\build_sidecar.ps1` (or `Set-ExecutionPolicy -Scope Process Bypass`). |
| `tauri.conf.json` icon errors | Ensure `src-tauri/icons/` contains `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, `icon.ico` (RGBA). |
| Sidecar lingers / loopback port bound | Windows builds use a kill-on-close Job Object; POSIX builds signal the sidecar process group. For stale processes from older builds use `tasklist | findstr lumbarlabel-api` + `taskkill /PID <pid> /T /F` on Windows, or `pkill -f lumbarlabel-api` on POSIX. |
