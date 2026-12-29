# LumbarLabel Tauri v2 Desktop Setup

The desktop app lives in `src-tauri/` (Tauri v2, Rust) and loads the React/TS frontend in
`frontend/` (Vite). It launches a local Python API sidecar on `127.0.0.1` using a free
per-launch loopback port (preferring `8765`), authenticated with a random per-launch token.
Release builds bundle a standalone PyInstaller executable (`lumbarlabel-api.exe`), so the
installed app needs no Python on the target machine. Development runs fall back to the
repository's uv-managed `.venv` (`python -m lumbarlabel.api`) when no bundled sidecar is present.

## Prerequisites (Windows x64 / PowerShell)

| Component | Requirement | Notes |
| --- | --- | --- |
| Python + uv | Python 3.11, uv installed | Run `uv sync --dev` at repo root; creates `.venv\Scripts\python.exe` and installs pytest, mcp, pyinstaller. |
| Node.js / npm | Node 20+ | Needed for Vite dev server, `frontend/dist`, and local Tauri CLI. |
| Rust | stable via rustup | `cargo` / `rustc` on `PATH`. |
| MSVC Build Tools | VS Build Tools 2022, "Desktop development with C++" + Windows SDK | Required for linking on Windows. |
| WebView2 | Evergreen Runtime | Preinstalled on current Windows 11; install on older systems. |
| Tauri CLI | `@tauri-apps/cli` 2.x in `frontend/` devDependencies | `run-tauri.ps1` auto-detects `frontend/node_modules/.bin/tauri(.cmd)`; `cargo install tauri-cli --version "^2"` is an alternative. |
| NSIS | Downloaded automatically by Tauri CLI on first `tauri build` | Needs GitHub access; cached under `%LOCALAPPDATA%\tauri`. First download can time out on a flaky network — retry. |

No global Python packages are required. `tauri-plugin-shell` is not used: the Rust shell spawns the
sidecar with `std::process::Command` and a Windows Job Object for cleanup.

## Key files

- `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `src-tauri/src/{main,lib}.rs`
- `src-tauri/icons/` (placeholder app icons)
- `scripts/build_sidecar.ps1` — builds and verifies `src-tauri/bin/lumbarlabel-api.exe` (git-ignored)
- `run-web.ps1` — browser mode (API + built frontend, or Vite dev server)
- `run-tauri.ps1` — Tauri desktop dev mode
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
   2. Bundled executable `lumbarlabel-api.exe`, searched next to the app executable, in
      `resource_dir`, and in `bin/` / `resources/` subfolders of those.
   3. Dev fallback: `LUMBARLABEL_PYTHON`, then `<repo>/.venv/Scripts/python.exe` (from `uv sync`),
      then `python` on `PATH`; repo root comes from `LUMBARLABEL_REPO_ROOT`, exe ancestors, or cwd.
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
| `LUMBARLABEL_DATA_ROOT` | Subject data root (default `D:/lumber/data/raw`). |
| `LUMBARLABEL_REPO_ROOT` | Explicit repository root containing `src/lumbarlabel` (dev fallback). |
| `LUMBARLABEL_API_TOKEN` | Generated per launch by Rust and passed to the sidecar (overrides any inherited value for the child). For browser/`run-web.ps1` mode, setting it enables token auth on the backend. |

Tauri config highlights: `productName`/`identifier` = `LumbarLabel` / `com.lumbarlabel.desktop`,
version `0.1.0`; window `main` 1440x920 (min 1024x640, `decorations: false`, custom titlebar);
`frontendDist: ../frontend/dist`; `devUrl: http://localhost:5173`; bundle resource copies
`bin/lumbarlabel-api.exe` next to the installed app. Capabilities grant only `main` window controls
(minimize/maximize/unmaximize/toggle-maximize/close/start-dragging) plus `core:default`; the app
command `get_api_config` is a custom `invoke_handler` command and needs no extra capability. No
shell/filesystem/HTTP plugin permissions. Production CSP allows `'self'`, Tauri IPC
(`ipc: http://ipc.localhost`), any loopback API port (`http://127.0.0.1:*`, `http://localhost:*`)
for connect/img, and `data:`/`blob:` images; inline styles are allowed for React, scripts are
`'self'` (Tauri adds asset hashes). `devCsp` additionally allows Vite HMR
(`ws://localhost:5173`, `ws://127.0.0.1:5173`, inline/eval scripts). `freezePrototype` remains
default `false`.

## Build and package

```powershell
# 1. From repo root: build + verify standalone sidecar
.\scripts\build_sidecar.ps1
# Options: -DataRoot D:/lumber/data/raw, -SkipVerify, -OutDir <dir>, -Name <name>

# 2. From src-tauri: build frontend + release binary + NSIS installer
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
# Alternative: cargo tauri build --bundles nsis (if cargo-tauri is installed)
```

`build_sidecar.ps1` uses `uv run pyinstaller --onefile` with `--paths src`, collecting
`lumbarlabel.api` + `lumbarlabel.core`, hidden imports for `PIL.Image*`, and excluding heavy/unused
modules. Unless `-SkipVerify`, it launches the exe on a free loopback port with a temp data root,
polls `/api/health` for HTTP 200, then kills the process tree and removes the temp directory.

Artifacts:

| Artifact | Path |
| --- | --- |
| Standalone sidecar | `src-tauri\bin\lumbarlabel-api.exe` (~27 MiB) |
| Release app | `src-tauri\target\release\lumbarlabel.exe` |
| Release resource copy | `src-tauri\target\release\lumbarlabel-api.exe` |
| NSIS installer | `src-tauri\target\release\bundle\nsis\LumbarLabel_0.1.0_x64-setup.exe` |

NSIS default is a per-user install containing `lumbarlabel.exe`, `lumbarlabel-api.exe`, and
`uninstall.exe`. The installer is unsigned. `tauri build` requires the sidecar to be built first;
the exe is generated and git-ignored. Only Windows x64 artifacts are produced/verified.

## Running

```powershell
# Tauri desktop dev
.\run-tauri.ps1
.\run-tauri.ps1 -DataRoot D:/lumber/data/raw -Python .\.venv\Scripts\python.exe -NoInstall

# Browser mode: serves API + frontend/dist at http://127.0.0.1:8765/
.\run-web.ps1
.\run-web.ps1 -Build              # rebuild frontend/dist first
.\run-web.ps1 -Dev                # API + Vite dev server (http://localhost:5173/, proxies /api)
.\run-web.ps1 -Port 8765 -NoBrowser
```

`run-tauri.ps1` checks npm/cargo, installs `frontend/node_modules` if missing, ensures `.venv`
(`uv sync` if missing), sets `LUMBARLABEL_REPO_ROOT` / `PYTHONPATH` / data root, and runs the local
Tauri CLI `dev`. In dev, the debug binary has no bundled sidecar next to it, so it uses `.venv`
Python unless `LUMBARLABEL_API_SIDECAR` points to one. `run-web.ps1` prefers repo `.venv`, runs
`uv sync` if missing, and stops a background API in `-Dev` mode via `finally`.

> **Current status (verified):** per-launch token auth, dynamic loopback port selection,
> `get_api_config`, CORS allow-listing, repeat-aware batch/carry, undo/redo history and the
> guidance/export-summary endpoints are implemented. The standalone sidecar and NSIS installer
> were rebuilt from current sources. Launching `src-tauri\target\release\lumbarlabel.exe` with a
> temp data root started the bundled sidecar on `127.0.0.1:8765`; `/api/health` returned 200 and
> unauthenticated `/api/subjects` returned 401. The rebuilt sidecar was also smoke-tested with token
> auth for repeat-scoped frames and export summary. Frontend/backend tests: 100 frontend + 175 Python.

## Security and known limitations

- Loopback only: Python API binds `127.0.0.1`; no LAN exposure.
- **Per-launch token auth:** Rust generates a random 64-hex token each launch and passes
  `LUMBARLABEL_API_TOKEN` to the sidecar. `/api/health` stays open for the launcher probe; all
  other `/api/*` endpoints require `X-LumbarLabel-Token` or `?token=` .
  The frontend obtains `{ api_base, token }` only through the Tauri `get_api_config` command; the
  token is not logged. Backend CORS is restricted to loopback/Tauri origins .  Browser
  mode (`run-web.ps1`) has no token unless `LUMBARLABEL_API_TOKEN` is exported manually.
- Production CSP is strict (scripts `'self'` + Tauri hashes; connect/img only self, IPC and any
  loopback port); `devCsp` (Vite HMR) is dev-only. `freezePrototype` stays `false`.
- Installer is unsigned (no Authenticode certificate / signing command configured); SmartScreen
  may warn. macOS/Linux builds are unverified and need their own PyInstaller sidecar.
- PyInstaller `--onefile` extracts to temp on launch: first startup ~2–3s (Rust health timeout 25s).
- The app never reuses an existing server: if `8765` is busy it launches on `8766+` (or an
  ephemeral port) and never stops a server it did not spawn. Stale servers from older builds must
  be stopped manually (`taskkill /PID <pid> /T /F`).
- No image files are written by the shell; persistence goes through the Python API store rules.

## Troubleshooting

| Symptom | Check / fix |
| --- | --- |
| `cargo` not recognized / `link.exe not found` | Install Rust stable via rustup + VS Build Tools 2022 C++ workload & Windows SDK; reopen terminal; `rustup default stable-msvc`. |
| Blank window / WebView2 error | Install Microsoft Edge WebView2 Evergreen Runtime. |
| `Tauri CLI not found` | `npm --prefix frontend install` (local `@tauri-apps/cli`), or `cargo install tauri-cli --version "^2"`. |
| `tauri build` fails: `bin/lumbarlabel-api.exe` missing | Run `.\scripts\build_sidecar.ps1` first; the exe is git-ignored. |
| NSIS download fails (`timeout: global`) | Retry `tauri build --bundles nsis`; cache lives in `%LOCALAPPDATA%\tauri` and needs GitHub access. |
| `failed to spawn bundled API sidecar` | Verify `lumbarlabel-api.exe` exists next to `lumbarlabel.exe` or set `LUMBARLABEL_API_SIDECAR`; Windows may block an unsigned downloaded exe. |
| `failed to spawn Python API sidecar` (dev) | Run `uv sync --dev`; test `uv run python -c "import PIL, numpy"`; or set `LUMBARLABEL_PYTHON`. |
| Window opens but frontend says API unavailable | Check stderr lines prefixed `[lumbarlabel][api]` and the logged `selected loopback API port <N>`; `curl http://127.0.0.1:<N>/api/health`; verify sidecar resolution. |
| API health timeout (25s) | Run `uv run python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root D:/lumber/data/raw` (add `--log-level DEBUG`) or the frozen exe manually and read the traceback; check the logged chosen port. |
| `401 unauthorized` / frontend can't call API | Frontend must fetch `get_api_config` and send `X-LumbarLabel-Token` (or `?token=`) on every `/api/*` request except `/api/health`; ensure the sidecar/installer were rebuilt after backend changes. In browser mode set `LUMBARLABEL_API_TOKEN` consistently for server + client. If the token is unset, auth is disabled for local development. |
| Port `8765` already in use | Expected if another app/dev server owns it: the launcher probes and picks `8766+` or an ephemeral port, and the frontend uses the returned `api_base`. Nothing to fix; check logs for the chosen port. |
| Wrong data root in app | The app always launches its own sidecar (no reuse); verify `LUMBARLABEL_DATA_ROOT` in the environment and restart. |
| Vite dev server port mismatch | `devUrl` is fixed at `http://localhost:5173` (`strictPort: true`); avoid running two dev servers. |
| `scripts/build_sidecar.ps1` fails: `uv not found` | Install uv, run `uv sync --dev` at repo root (PyInstaller is a dev dependency). |
| PowerShell execution policy blocks scripts | `powershell -ExecutionPolicy Bypass -File .\scripts\build_sidecar.ps1` (or `Set-ExecutionPolicy -Scope Process Bypass`). |
| `tauri.conf.json` icon errors | Ensure `src-tauri/icons/` contains `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, `icon.ico` (RGBA). |
| Sidecar lingers / loopback port bound | Current builds clean up via kill-on-close Job Object; for stale processes from older builds use `tasklist | findstr lumbarlabel-api` then `taskkill /PID <pid> /T /F`. |
