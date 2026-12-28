# LumbarLabel Tauri v2 Desktop Setup

The desktop shell lives in `src-tauri/` (Tauri v2, Rust). It loads the React/TS frontend
(`frontend/`, Vite) and launches the Python API sidecar (`python -m lumbarlabel.api` on
`127.0.0.1:8765`). The existing PySide desktop app (`python -m lumbarlabel`) is unchanged.

> **Status note:** verified on the current Windows environment after installing Rust
> 1.101.0, VS Build Tools 2022 (MSVC x64), WebView2 Evergreen, `@tauri-apps/cli` 2.13.1 and
> Pillow 13.0.0 in the project Python env. `cargo check`, `tauri build --debug --no-bundle`
> and launching the built `lumbarlabel.exe` with the Python API sidecar all succeed. See
> [Validation status](#validation-status).

## Prerequisites

| Component | Requirement | Notes |
| --- | --- | --- |
| Node.js / npm | Node 20+ | Needed for Vite dev server and `frontend/dist` build. |
| Python | 3.11 with project deps (Pillow, numpy, etc.) | Default interpreter `D:\Anaconda3\envs\lumbarlabel\python.exe`; override with `LUMBARLABEL_PYTHON`. |
| Rust | stable via [rustup](https://rustup.rs) | `cargo` / `rustc` on `PATH`. MSRV 1.77.2. |
| MSVC Build Tools | Visual Studio Build Tools 2022, "Desktop development with C++" + Windows 10/11 SDK | Required by Rust on Windows for linking. |
| WebView2 | Evergreen Runtime | Preinstalled on current Windows 11; install runtime on older Windows. |
| Tauri CLI | `cargo install tauri-cli --version "^2"` | Or install `@tauri-apps/cli` in `frontend/` (see below); `run-tauri.ps1` auto-detects either. |

No global Python packages are installed by these scripts and `tauri-plugin-shell` is not
used: the sidecar is spawned with `std::process::Command`, which keeps capabilities minimal.

## Files added

- `src-tauri/Cargo.toml`, `src-tauri/build.rs`, `src-tauri/src/main.rs`, `src-tauri/src/lib.rs`
- `src-tauri/tauri.conf.json`
- `src-tauri/capabilities/default.json`
- `src-tauri/icons/{32x32.png,128x128.png,128x128@2x.png,icon.png,icon.ico}` (placeholder app icon)
- `run-web.ps1` — run API + frontend in a browser
- `run-tauri.ps1` — run the Tauri desktop shell in dev mode
- `docs/tauri_setup.md` — this file

## Tauri configuration

- `productName`: `LumbarLabel`, `identifier`: `com.lumbarlabel.desktop`, version `0.1.0`
- Main window (`label: "main"`): 1440x920, min 1024x640, `decorations: false`,
  `title: "LumbarLabel"`, `resizable`, centered, initially visible.
- `build.frontendDist`: `../frontend/dist`
- `build.devUrl`: `http://localhost:5173`
- `build.beforeDevCommand`: `npm --prefix frontend run dev`
- `build.beforeBuildCommand`: `npm --prefix frontend run build`

The Tauri CLI changes its working directory to `src-tauri/` before running
`beforeDevCommand` / `beforeBuildCommand`, so the `../frontend` prefix resolves to
`<repo>/frontend`.

### Capabilities (`src-tauri/capabilities/default.json`)

Only the `main` window is granted: `core:default` plus explicit window permissions
`allow-minimize`, `allow-maximize`, `allow-unmaximize`, `allow-toggle-maximize`,
`allow-close`, `allow-start-dragging`, `allow-is-maximized`. This covers the custom
traffic-light titlebar using `@tauri-apps/api/window`
(`getCurrentWindow().minimize()/toggleMaximize()/close()/startDragging()`).
No filesystem, shell, dialog, or HTTP plugin permissions are granted.

Frontend note (frontend owner): `@tauri-apps/api` must be in `frontend/package.json`
dependencies. `@tauri-apps/cli` in devDependencies is optional; if present,
`run-tauri.ps1` uses `frontend/node_modules/.bin/tauri(.cmd)` automatically. A
`"tauri": "tauri"` npm script is **not required** — running the Tauri CLI with cwd
`frontend/` would not find the sibling `src-tauri/`, so `run-tauri.ps1` always runs the
CLI from `src-tauri/`.

## Python sidecar behavior (Rust)

On startup (`setup`), `src-tauri/src/lib.rs`:

1. Probes `GET /api/health` on `http://127.0.0.1:8765` using a plain `std::net::TcpStream`
   (no `reqwest`/HTTP crate dependency).
2. If healthy, reuses the existing server and does **not** spawn or later kill it.
3. Otherwise spawns:
   ```
   <python> -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <data_root>
   ```
   with environment:
   - `PYTHONPATH=<repo>/src` (prepended to any existing `PYTHONPATH`)
   - `PYTHONNOUSERSITE=1`, `PYTHONIOENCODING=utf-8`, `PYTHONUNBUFFERED=1`
   - cwd = repo root
   - `CREATE_NO_WINDOW` on Windows so no console flashes
   - stdout/stderr are piped and forwarded to the app's stderr with a
     `[lumbarlabel][api]` prefix.
4. Waits for `/api/health` in a background thread (up to 10s), logging progress/failure.
   The window is shown immediately (`visible: true`); if the API is still starting or
   fails, the frontend's API-unavailable state handles it and the window does not crash.
5. Stores the `Child` in Tauri managed state (`SidecarState`) and kills + waits for it on
   `RunEvent::Exit` / `ExitRequested`. Only a child spawned by this app instance is killed.

### Sidecar path resolution

Repository root is resolved in this order:

1. `LUMBARLABEL_REPO_ROOT` (if it contains `src/lumbarlabel/`).
2. Ancestors of the running executable (covers `src-tauri/target/debug/lumbarlabel.exe` in dev)
   that contain `src/lumbarlabel/` and either `src-tauri/` or `pyproject.toml`.
3. Ancestors of the current working directory.

Python interpreter is resolved in this order:

1. `LUMBARLABEL_PYTHON` (if non-empty).
2. `<repo>/.venv/Scripts/python.exe` or `<repo>/.venv/bin/python` (if present).
3. `%CONDA_PREFIX%/python.exe` or `%CONDA_PREFIX%/bin/python` (if set/present).
4. `D:\Anaconda3\envs\lumbarlabel\python.exe` (if present).
5. `python` on Windows / `python3` elsewhere from `PATH`.

Data root: `LUMBARLABEL_DATA_ROOT` if set and non-empty, else `D:/lumber/data/raw`.

### Environment variables

| Variable | Used by | Purpose |
| --- | --- | --- |
| `LUMBARLABEL_PYTHON` | Rust sidecar, `run-web.ps1` | Python interpreter path/name. |
| `LUMBARLABEL_DATA_ROOT` | Rust sidecar, `run-web.ps1` | Subject data root (default `D:/lumber/data/raw`). |
| `LUMBARLABEL_REPO_ROOT` | Rust sidecar | Explicit repository root containing `src/lumbarlabel`. |
| `PYTHONPATH` | `run-web.ps1`, Rust sidecar | Set/prepended with `<repo>/src`. |

## Running (browser mode): `run-web.ps1`

```powershell
# Build frontend if needed, then serve API + frontend/dist at http://127.0.0.1:8765/
.\run-web.ps1

# Force rebuild of frontend/dist first
.\run-web.ps1 -Build

# API + Vite dev server (http://localhost:5173/, Vite proxies /api to 127.0.0.1:8765)
.\run-web.ps1 -Dev

# Custom interpreter/data root/port, no browser auto-open
.\run-web.ps1 -Python D:\Anaconda3\envs\lumbarlabel\python.exe -DataRoot D:\lumber\data\raw -Port 8765 -NoBrowser
```

Parameters: `-Port` (default 8765), `-DataRoot`, `-Python`, `-Dev`, `-Build`, `-NoBrowser`.
Default mode starts `python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <root> --static frontend/dist`
in the foreground (Ctrl+C stops it). `-Dev` starts the API hidden in the background with
stdout/stderr redirected to `%TEMP%\lumbarlabel-api-<port>-<timestamp>.{out,err}.log`, runs
Vite in the foreground, and stops the API in a `finally` block. Both modes set
`PYTHONPATH=<repo>/src` and `PYTHONNOUSERSITE=1`.

## Running (Tauri desktop): `run-tauri.ps1`

```powershell
.\run-tauri.ps1
.\run-tauri.ps1 -Python D:\Anaconda3\envs\lumbarlabel\python.exe -DataRoot D:/lumber/data/raw
```

The script:

1. Checks `frontend/package.json`, `npm`, and `cargo` on `PATH`.
2. Runs `npm --prefix frontend install` if `frontend/node_modules` is missing (skip with
   `-NoInstall`).
3. Sets `LUMBARLABEL_REPO_ROOT=<repo>`, `PYTHONPATH=<repo>/src`, and forwards `-DataRoot` /
   `-Python` to `LUMBARLABEL_DATA_ROOT` / `LUMBARLABEL_PYTHON`.
4. From `src-tauri/`, runs the local `frontend/node_modules/.bin/tauri(.cmd) dev` if
   installed, otherwise `cargo tauri dev`.

Manual equivalents (from `src-tauri/`):

```powershell
# with cargo-tauri
cd D:\lumberlabel\src-tauri
$env:LUMBARLABEL_REPO_ROOT = "D:\lumberlabel"
cargo tauri dev

# build (frontend is built by beforeBuildCommand)
cargo tauri build
```

If you prefer the npm CLI instead of `cargo install tauri-cli`, add `@tauri-apps/cli` to
`frontend/` devDependencies, `npm --prefix frontend install`, then either run
`.\run-tauri.ps1` (auto-detects the local binary) or run from `src-tauri/`:
`..\frontend\node_modules\.bin\tauri.cmd dev`.

## Security notes

- The Python API binds **127.0.0.1 only** (loopback); it is not exposed to the LAN.
  `--host` is hardcoded to `127.0.0.1` in both the Rust sidecar launcher and `run-web.ps1`.
- Per the API spec, the sidecar sends permissive CORS headers (`*`) on loopback. Any local
  process/browser page can reach `127.0.0.1:8765`; do not bind to `0.0.0.0`. If stronger
  isolation is needed later, add a per-launch token header or restrictive CORS/origin checks
  in the Python API.
- `tauri.conf.json` currently sets `app.security.csp` to `null` for MVP compatibility with
  Vite dev/HMR and inline styles. Tighten before shipping a production build (allow
  `connect-src`/`img-src` to `http://127.0.0.1:8765` and `'unsafe-inline'` styles only).
- No `tauri-plugin-shell` / filesystem plugin permissions are enabled. Window operations are
  limited to the `main` window capability list above.
- The sidecar reuses an already-running healthy server on port 8765. If another process (or a
  dev server with a different `--data-root`) already owns 8765, the app will talk to it and
  will not stop it on exit. Stop stale servers before switching data roots.
- Image files are never written by the shell; all persistence happens through the Python API
  under the configured data root (existing store safety rules apply).

## Packaging limitation (no bundled Python yet)

`cargo tauri build` bundles the frontend and Rust binary, but the Python runtime,
site-packages and `src/lumbarlabel` are **not** bundled in this MVP. As shipped, a built
installer expects a repo checkout (or `LUMBARLABEL_REPO_ROOT`) and a Python 3.11 interpreter
with project deps. A fully standalone installer would require packaging the API sidecar
(e.g. PyInstaller) as a Tauri resource/sidecar binary and resolving it from `resource_dir`
— future work, out of scope for the migration MVP.

## Troubleshooting

| Symptom | Check / fix |
| --- | --- |
| `cargo` not recognized | Install Rust stable with rustup, install VS Build Tools 2022 C++ workload, reopen terminal. |
| `link.exe not found` / linker errors | Install MSVC Build Tools + Windows SDK, run from a Developer PowerShell or ensure rustup's MSVC toolchain is default (`rustup default stable-msvc`). |
| Blank window / WebView2 error | Install Microsoft Edge WebView2 Evergreen Runtime. |
| `Tauri CLI not found` from `run-tauri.ps1` | Run `cargo install tauri-cli --version "^2"`, or add `@tauri-apps/cli` to frontend devDependencies and reinstall. |
| Window opens but frontend shows API unavailable | Check logs prefixed `[lumbarlabel][api]`; verify `python -m lumbarlabel.api` works with `PYTHONPATH=<repo>/src`; test `curl http://127.0.0.1:8765/api/health`. |
| `failed to spawn Python API sidecar` | Set `LUMBARLABEL_PYTHON` to an existing interpreter (e.g. `D:\Anaconda3\envs\lumbarlabel\python.exe`); verify `python -c "import PIL, numpy"` works. |
| API health timeout (10s) | Run the API manually: `$env:PYTHONPATH="D:\lumberlabel\src"; python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root D:/lumber/data/raw` and read the traceback. |
| Sidecar exits immediately | Usually missing `src/lumbarlabel/api/__main__.py`, missing `PYTHONPATH`, or port 8765 already in use by an unhealthy process (`netstat -ano | findstr :8765`, then stop the PID). |
| Wrong data root in running app | A healthy server may already be on 8765; app reuses it. Stop that process, then relaunch with the desired `LUMBARLABEL_DATA_ROOT`. |
| Vite dev server port mismatch | `devUrl` is fixed to `http://localhost:5173`; keep Vite on 5173 (`strictPort: true` recommended) and avoid running two dev servers. |
| `frontend/package.json` not found | Frontend agent has not created `frontend/` yet, or you are not in the repo root. |
| PowerShell execution policy blocks scripts | Run `powershell -ExecutionPolicy Bypass -File .\run-web.ps1` (or `Set-ExecutionPolicy -Scope Process Bypass`). |
| `tauri.conf.json` icon errors | Ensure `src-tauri/icons/` contains `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, `icon.ico` (RGBA). |

## Validation status

Verified in the current Windows environment (Rust 1.101.0, VS Build Tools 2022 MSVC x64,
Windows SDK 10.0.26100, WebView2 Runtime 159, Node 24, `@tauri-apps/cli` 2.13.1):

- `npm --prefix frontend run build` / `run test` — passed (26 frontend tests).
- `PYTHONPATH=src python -m pytest -q` — 128 passed, including API sidecar tests.
- `cargo check` in `src-tauri/` — passed.
- `tauri build --debug --no-bundle` — produced `src-tauri/target/debug/lumbarlabel.exe`.
- Launched the built Tauri binary; it spawned `python -m lumbarlabel.api` on `127.0.0.1:8765`,
  `/api/health` returned 200, and the real desktop window displayed subject `0001` with the
  React UI (verified via desktop screenshot).
- Browser mode (API serving `frontend/dist`) verified at 1440×920 and 1024×640 with Edge.
- Fixed beforeBuildCommand/beforeDevCommand paths to run `npm --prefix frontend ...` from the
  repository root (Tauri CLI's command working directory), and added frontend boot retry for
  the short window while the sidecar starts.

### Packaging limitations

- `tauri build` currently bundles the frontend and Rust shell but **not** Python runtime,
  site-packages or `src/lumbarlabel`; the app expects a repo checkout (or
  `LUMBARLABEL_REPO_ROOT`) and Python 3.11 with Pillow/numpy. Standalone packaging needs a
  PyInstaller sidecar or equivalent (future work).
- Installer bundling (MSI/NSIS) has not been produced yet; `--no-bundle` debug binary was
  used for verification.
