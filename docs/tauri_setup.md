# LumbarLabel Tauri v2 Desktop Setup

The desktop app lives in `src-tauri/` (Tauri v2, Rust) and loads the React/TS frontend in
`frontend/` (Vite). It launches a local Rust API sidecar (`backend/crates/lumbarlabel-api`) on
`127.0.0.1` using a free per-launch loopback port (preferring `8765`), authenticated with a
random per-launch token. Release builds bundle native Rust executables (`lumbarlabel-api` and
`lumbarlabel-mcp` on Linux, `.exe` on Windows), so the installed app needs no separate language
runtime on the target machine. Development runs fall back to the repository checkout's
Rust binaries under `backend/target/{debug,release}/lumbarlabel-api(.exe)` when no bundled sidecar is
present.

Supported desktop targets: Windows x64 (NSIS) and Linux x64 (deb/AppImage).
The release workflow builds both targets on their native GitHub-hosted runners.

## Prerequisites

### Windows x64 / PowerShell

| Component | Requirement | Notes |
| --- | --- | --- |
| Rust | stable via rustup | `cargo` / `rustc` on `PATH`; builds the `backend/` workspace and `src-tauri/`. |
| Node.js / npm | Node 20+ | Needed for Vite dev server, `frontend/dist`, and local Tauri CLI. |
| MSVC Build Tools | VS Build Tools 2022, "Desktop development with C++" + Windows SDK | Required for linking on Windows. |
| Linux build dependencies | Ubuntu: `libwebkit2gtk-4.1-dev build-essential curl wget file patchelf libfuse2 libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` | Required for native Linux Tauri builds. |
| WebView2 | Evergreen Runtime | Preinstalled on current Windows 11; install on older systems. |
| Tauri CLI | `@tauri-apps/cli` 2.x in `frontend/` devDependencies | `run-tauri.ps1` auto-detects `frontend/node_modules/.bin/tauri(.cmd)`; `cargo install tauri-cli --version "^2"` is an alternative. |
| NSIS | Downloaded automatically by Tauri CLI on first `tauri build` | Needs GitHub access; cached under `%LOCALAPPDATA%\tauri`. First download can time out on a flaky network — retry. |

No separate language runtime or global package manager is required. `tauri-plugin-shell` is not
used: the Rust shell spawns the sidecar with `std::process::Command` and a Windows Job Object for
cleanup.

## Key files

- `backend/Cargo.toml`, `backend/crates/lumbarlabel-core`, `backend/crates/lumbarlabel-api`, `backend/crates/lumbarlabel-mcp` — Rust workspace (core geometry/store/agent, HTTP API, stdio MCP server)
- `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `src-tauri/src/{main,lib}.rs`
- `src-tauri/icons/` — application icons (32/128/256/512 PNG and multi-size ICO)
- `src-tauri/nsis/` — custom NSIS template + MIT-licensed `nsis-duilib-ui` plugin + original 960×680 dark X-ray theme for the Windows installer (`installer.nsi`, `theme/lumbarlabel-dark/` with `assets/` and `pages/`, `plugins/x86-unicode/nsis-duilib-ui.dll`, `patches/nsis-duilib-ui-lumbarlabel.patch`, `licenses/`); regenerate theme images with `python scripts/build_installer_skin.py`
- `run-tauri.ps1` / `run-tauri.sh` — Windows/Linux dev launch wrappers (build Rust API + MCP, then start Tauri dev)
- `run-web.ps1` / `run-web.sh` — browser mode wrappers (build and launch the Rust API)
- `scripts/build_rust_binaries.ps1` / `.sh` — build release `lumbarlabel-api` and `lumbarlabel-mcp` and copy them to `src-tauri/bin` for bundling
- `tauri.windows.conf.json`, `tauri.linux.conf.json` — platform bundle resources and targets
- `.github/workflows/ci.yml` — Rust, frontend and Tauri check jobs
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
   3. Dev fallback: repository checkout's `backend/target/debug/lumbarlabel-api(.exe)`, then
      `backend/target/release/lumbarlabel-api(.exe)`. The repo root comes from `LUMBARLABEL_REPO_ROOT`,
      exe ancestors, or cwd and must contain `backend/Cargo.toml` plus `src-tauri/` or `frontend/`.
4. Spawns it with `--host 127.0.0.1 --port <chosen-port> --data-root <root>` and environment
   `LUMBARLABEL_API_TOKEN=<token>`. All sidecars (bundled and dev) use the same Rust CLI and
   environment contract.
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
| `LUMBARLABEL_DATA_ROOT` | Subject data root override. Without it, the app uses the directory selected in Settings (persisted in the user config directory's `settings.json`), otherwise `~/Documents/LumbarLabel` on both Windows and Linux. |
| `LUMBARLABEL_CONFIG_DIR` | Config directory override (Windows default `%APPDATA%\LumbarLabel`; Linux default `$XDG_CONFIG_HOME/lumbarlabel` or `~/.config/lumbarlabel`); holds agent config and selected data directory. The legacy `~/.lumbarlabel` path is no longer read or migrated. |
| `LUMBARLABEL_REPO_ROOT` | Explicit repository root containing `backend/Cargo.toml` and `src-tauri/` or `frontend/` (dev fallback). |
| `LUMBARLABEL_API_TOKEN` | Generated per launch by Rust and passed to the sidecar (overrides any inherited value for the child). For browser/`run-web` mode, setting it enables backend token auth for direct API clients; the browser frontend has no token input, so do not set it when using `run-web` in a browser (otherwise `/api/*` returns 401), or use the desktop app for token-protected operation. |

Tauri config highlights: `productName`/`identifier` = `LumbarLabel` / `com.lumbarlabel.desktop`,
version `0.2.2`; window `main` 1440x920 (min 1024x640, `decorations: false`, custom titlebar);
`frontendDist: ../frontend/dist`; `devUrl: http://localhost:5173`; bundle resources copy
`bin/lumbarlabel-api.exe` / `bin/lumbarlabel-mcp.exe` (Windows) or `bin/lumbarlabel-api` /
`bin/lumbarlabel-mcp` (Linux) into the installed app resources. Capabilities grant only `main`
window controls (minimize/maximize/unmaximize/toggle-maximize/close/start-dragging), the native
directory picker (`dialog:allow-open`), plus `core:default`; the app command `get_api_config` is a
custom `invoke_handler` command and needs no extra capability. No shell/filesystem/HTTP plugin
permissions. Production CSP allows `'self'`, Tauri IPC (`ipc: http://ipc.localhost`), any loopback
API port (`http://127.0.0.1:*`, `http://localhost:*`) for connect/img, and `data:`/`blob:` images;
inline styles are allowed for React, scripts are `'self'` (Tauri adds asset hashes). `devCsp`
additionally allows Vite HMR (`ws://localhost:5173`, `ws://127.0.0.1:5173`, inline/eval scripts).
`freezePrototype` remains default `false`.

## Build and package

Build both release Rust binaries and copy them under `src-tauri/bin` before `tauri build`; the
Tauri bundle configuration expects both `lumbarlabel-api(.exe)` and `lumbarlabel-mcp(.exe)`.
Building without the MCP binary fails when Tauri tries to bundle the missing
`lumbarlabel-mcp(.exe)` resource.

```powershell
# Windows
.\scripts\build_rust_binaries.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

```bash
# Linux
./scripts/build_rust_binaries.sh
cd src-tauri
../frontend/node_modules/.bin/tauri build --bundles deb,appimage
```

The helper scripts run the equivalent of:

```bash
cargo build --release --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp
# copy backend/target/release/lumbarlabel-api(.exe) and lumbarlabel-mcp(.exe) to src-tauri/bin/
# chmod +x on Linux
```

The sidecars are native Rust executables built from the `backend/` workspace; they do not require any
additional runtime or packer. Build each target OS/architecture natively; the release workflow
produces both Windows x64 and Linux x64 assets from the same tag.

Artifacts:

| Artifact | Path |
| --- | --- |
| Standalone sidecar / MCP server | `src-tauri/bin/lumbarlabel-api.exe` + `lumbarlabel-mcp.exe` (Windows) / `src-tauri/bin/lumbarlabel-api` + `lumbarlabel-mcp` (Linux) |
| Release app | `src-tauri\target\release\lumbarlabel.exe` |
| Release resource copy | `src-tauri/target/release/lumbarlabel-api(.exe)` and `lumbarlabel-mcp(.exe)` |
| NSIS installer (Windows) | `src-tauri/target/release/bundle/nsis/LumbarLabel_0.2.2_x64-setup.exe` |
| Linux bundle | `src-tauri/target/release/bundle/deb/*.deb` / `bundle/appimage/*.AppImage` |

The Windows installer is a per-user NSIS install containing `lumbarlabel.exe`, `lumbarlabel-api.exe`,
`lumbarlabel-mcp.exe`, and `uninstall.exe`. It uses the MIT-licensed
`nsis-duilib-ui` plugin and the original LumbarLabel 960×680 dark X-ray theme in
`src-tauri/nsis/theme/lumbarlabel-dark/` (glowing spine hero, card layout at `x 376..856`,
dark title-bar scrim for readable title/icon, read-only install-path display, whole-row
checkbox hit targets, progress fill synchronized with the percentage and `m1..m6` markers,
and the welcome/installing/finish/confirm-exit/error/uninstall pages). Plugin/DuiLib/
nlohmann-json/NSIS notices, build provenance, the local patch
(`src-tauri/nsis/patches/nsis-duilib-ui-lumbarlabel.patch`), DLL SHA-256 and modification
notes are in `src-tauri/nsis/` and `src-tauri/nsis/licenses/`. Interactive and silent install
default to creating the Start Menu and desktop shortcut (`%USERPROFILE%\Desktop\LumbarLabel.lnk`);
the finish page keeps “运行 LumbarLabel” / “创建桌面快捷方式” checkboxes, and closing the finish
page with the shortcut unchecked removes it. The uninstall page keeps “同时删除用户配置和 API Key”
(default unchecked); when checked it removes `%APPDATA%\LumbarLabel` plus the WebView/cache
directories `%APPDATA%\com.lumbarlabel.desktop` and `%LOCALAPPDATA%\com.lumbarlabel.desktop`,
without touching the selected data root or annotations. Uninstall deletes program files first
and only removes shortcuts/registry/config on success; failures keep the registry entry and show
a retryable error page. Silent install/uninstall is supported (`/S`) without blocking message
boxes and returns non-zero on failure; `/DELETEAPPDATA` forces config removal and overrides the
interactive checkbox (e.g. `uninstall.exe /S /DELETEAPPDATA`). The installer is unsigned.
Build the Rust binaries first; `src-tauri/bin/` is generated and git-ignored. Build each target
on its native OS; the release workflow produces both Windows x64 and Linux x64 assets from the
same tag.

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

`run-tauri.ps1` checks npm/cargo, installs `frontend/node_modules` if missing, builds the Rust API
and MCP binaries (`cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp`),
sets `LUMBARLABEL_REPO_ROOT`, `LUMBARLABEL_API_SIDECAR` (to the debug Rust API binary), and the
optional data root, then runs the local Tauri CLI `dev`. In dev, the debug binary has no bundled
sidecar next to it, so it uses the debug Rust binary under `backend/target/debug` unless
`LUMBARLABEL_API_SIDECAR` points elsewhere. `run-web.ps1` builds the Rust API with Cargo, launches
`backend/target/debug/lumbarlabel-api(.exe)`, and stops a background API in `-Dev` mode via `finally`.

> 验证状态与测试数量不写入本开发文档；发布前请以仓库测试与构建结果为准。

## Security and known limitations

- Loopback only: the Rust API binds `127.0.0.1`; no LAN exposure.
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
- User config lives in the platform config directory (Windows `%APPDATA%\LumbarLabel`, Linux
  `$XDG_CONFIG_HOME/lumbarlabel` or `~/.config/lumbarlabel`). The legacy `~/.lumbarlabel` directory
  is intentionally not read or migrated.
- Rust sidecars are native executables and start quickly; the launcher health timeout remains 25s.
- The app never reuses an existing server: if `8765` is busy it launches on `8766+` (or an
  ephemeral port) and never stops a server it did not spawn. Stale servers from older builds must
  be stopped manually (`taskkill /PID <pid> /T /F` on Windows; `kill -TERM -<pgid>` on POSIX).
- Source images are never modified; annotation persistence goes through the Rust API store rules. MCP render previews are written only to the system temp directory and pruned automatically.

## Troubleshooting

| Symptom | Check / fix |
| --- | --- |
| `cargo` not recognized / `link.exe not found` | Windows: install Rust stable via rustup + VS Build Tools 2022 C++ workload & Windows SDK; reopen terminal; `rustup default stable-msvc`. Linux: install Rust via rustup and the platform compiler toolchain. |
| Blank window / WebView2 error | Install Microsoft Edge WebView2 Evergreen Runtime. |
| `Tauri CLI not found` | `npm --prefix frontend install` (local `@tauri-apps/cli`), or `cargo install tauri-cli --version "^2"`. |
| `tauri build` fails: sidecar or MCP resource missing | Run `.\scripts\build_rust_binaries.ps1` / `./scripts/build_rust_binaries.sh` (or `cargo build --release --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp` and copy both binaries to `src-tauri/bin`) first; binary resources are git-ignored and platform-specific. |
| NSIS download fails (`timeout: global`) | Retry `tauri build --bundles nsis`; cache lives in `%LOCALAPPDATA%\tauri` and needs GitHub access. |
| `failed to spawn API sidecar` | Verify `lumbarlabel-api.exe` (Windows) or `lumbarlabel-api` (Linux) exists next to the main binary / in resources, or set `LUMBARLABEL_API_SIDECAR`; Windows may block an unsigned downloaded exe. |
| Dev mode: no API sidecar found | Build the Rust binaries with `cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp`; the launcher searches `backend/target/debug/lumbarlabel-api(.exe)` then `backend/target/release/...`, or set `LUMBARLABEL_API_SIDECAR`. |
| Window opens but frontend says API unavailable | Check stderr lines prefixed `[lumbarlabel][api]` and the logged `selected loopback API port <N>`; `curl http://127.0.0.1:<N>/api/health`; verify sidecar resolution. |
| API health timeout (25s) | Run `cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-api -- --host 127.0.0.1 --port 8765 --data-root <data-dir> --log-level DEBUG` (or the debug/release binary directly) and read the logs; also check the logged chosen port. |
| `401 unauthorized` / frontend can't call API | Desktop: frontend must fetch `get_api_config` and send `X-LumbarLabel-Token` (or `?token=`) on every `/api/*` request except `/api/health`; ensure the sidecar/installer were rebuilt after backend changes. Browser mode (`run-web`) has no client token input: leave `LUMBARLABEL_API_TOKEN` unset for the browser UI. To test a token-protected backend directly, pass `X-LumbarLabel-Token` with curl/scripts. |
| Port `8765` already in use | Expected if another app/dev server owns it: the launcher probes and picks `8766+` or an ephemeral port, and the frontend uses the returned `api_base`. Nothing to fix; check logs for the chosen port. |
| Wrong data root in app | The app always launches its own sidecar (no reuse); check `LUMBARLABEL_DATA_ROOT`, the path shown in Settings, and restart. |
| Vite dev server port mismatch | `devUrl` is fixed at `http://localhost:5173` (`strictPort: true`); `run-web.ps1 -Dev -Port <n>` passes the API port to Vite via `LUMBARLABEL_API_PORT`. Avoid running two dev servers. |
| `scripts/build_rust_binaries.*` fails: `cargo not found` | Install Rust stable from https://rustup.rs/ and reopen the terminal; run `cargo build --manifest-path backend/Cargo.toml --workspace` to verify the workspace. |
| PowerShell execution policy blocks scripts | `powershell -ExecutionPolicy Bypass -File .\scripts\build_rust_binaries.ps1` (or `Set-ExecutionPolicy -Scope Process Bypass`). |
| `tauri.conf.json` icon errors | Ensure `src-tauri/icons/` contains `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, `icon.ico` (RGBA). |
| Sidecar lingers / loopback port bound | Windows builds use a kill-on-close Job Object; POSIX builds signal the sidecar process group. For stale processes from older builds use `tasklist | findstr lumbarlabel-api` + `taskkill /PID <pid> /T /F` on Windows, or `pkill -f lumbarlabel-api` on POSIX. |
