# LumbarLabel NSIS installer

This directory contains the custom Tauri NSIS template, the open-source MIT
UI plugin, and the original LumbarLabel 960×680 dark X-ray theme.

- `installer.nsi` — Tauri custom NSIS template (selected through
  `bundle.windows.nsis.template` in `tauri.windows.conf.json`). It implements
  per-user install/uninstall, shortcuts, registry entries, WebView2 detection,
  silent mode, failure/retry handling, and the custom modern UI workflow.
- `theme/lumbarlabel-dark/` — theme for the plugin:
  - `assets/` — 49 original 960×680 PNG assets (`bg_*.png` screens with a
    dark title-bar scrim for readable title/icon, spine hero, card shadows,
    buttons, checkboxes, progress images, marker sprites and step icons).
    Regenerate with `python scripts/build_installer_skin.py`
    (Pillow/numpy/scipy); the script no longer writes an unused `icon.png`.
  - `pages/*.xml` — welcome/install-path, installing, finish, exit-confirm,
    error, uninstall-confirm, uninstalling, uninstall-complete and error pages.
    Card content is horizontally centered (`x 376..856` inside the
    `336..896` card). The welcome path is a read-only `Label` (no focus ring
    or caret); both finish checkboxes and the uninstall config checkbox are
    whole-row hit targets with the icon/text at their original offsets.
  - `theme.json`, `tokens.json`, `locales/*.json` — theme metadata/localization
    (locales keep only LumbarLabel keys; unused OneKey feature/scope/upgrade
    keys were removed).
- `plugins/x86-unicode/nsis-duilib-ui.dll` — rebuilt Win32/x86 plugin
  (SHA-256 `bb87ebc2b745fdeb6bbdadff6aaa3fe4fe531f63daf9c56788abf7ce808c0c41`).
- `patches/nsis-duilib-ui-lumbarlabel.patch` — full local patch against the
  upstream commit below (includes DuiLib progress fix and preview helper).
- `licenses/` — MIT license and third-party notices for the plugin, bundled
  DuiLib, nlohmann/json and NSIS plug-in headers, plus source/commit provenance
  and local modification notes.

## Open-source UI plugin

The installer UI uses **nsis-duilib-ui** (MIT License):

- Source: <https://github.com/huhuanming/nsis-duilib-ui>
- Commit: `a35a32a6c4ec1737296b9e52eca77064492ffd00`
- Built from source on Windows with MSVC 14.44
  (`scripts/build.ps1 -Configuration Release -SkipTests`, Win32/x86).
- Local modifications (see `patches/nsis-duilib-ui-lumbarlabel.patch`):
  resolve images from the theme `assets/` folder (falling back to the theme
  root), update progress marker sprites `m1..m6` from the percentage
  (`marker_on.png` / `marker_off.png`), capture and expose checkbox state via
  `GetCheckboxState` (`chkRun` / `chkShortcut` / `chkDeleteConfig`), set the
  window title to `LumbarLabel Setup`, wire the shared `confirmExit` page
  (`exit-stay` / `exit-confirm`) and block closing on operation pages, update
  the `tbTitle` control for uninstall/confirm pages, and fix the DuiLib
  progress fill DPI scaling so the fill width matches the displayed percent, and scale explicit image `dest` rects by DPI so checkbox sprites align with their labels.
  The preview helper also accepts `--status` and `--install-dir`.
- Third-party notices (MIT/zlib) are in `licenses/`.

The old `nsDuiSkin`/`nsProcess` plugins remain removed; running-process
detection uses standard NSIS `nsExec`.

## Previewing the theme

After building the plugin's `ThemePreview.exe`, render pages without packing an
installer (from the plugin source checkout):

```powershell
.\out\build\windows-x86-ninja\Release\ThemePreview.exe `
  --theme D:\lumberlabel\src-tauri\nsis\theme\lumbarlabel-dark `
  --locale zh-CN --page welcome --version 0.2.2 --progress 42 --screenshot preview.png
```

Pages: `welcome`, `installing`, `finish`, `confirmExit`, `error`,
`uninstallWelcome`, `uninstalling`, `uninstallFinish`, `uninstallError`.
`--progress 0..100` drives the progress bar, percent text and `m1..m6`
markers; optional `--status "text"` and `--install-dir "path"` override the
preview status/path.

## UI event contract

- `WaitForEvent` returns one of `primary`, `primary-current`, `primary-all`,
  `browse`, `browse-current`, `browse-all`, `cancel`, `closed`, or `none`.
  Every script loop handles these explicitly; unknown/none values wait again.
- `finish`: primary window button or `primary*` event runs the “运行
  LumbarLabel” / “创建桌面快捷方式” choices. `closebtn` / `cancel` / window
  close (`closed`) reads `chkShortcut` (removes the desktop shortcut when
  unchecked) and reads `chkRun` without launching the app.
- `error` / `uninstallError`: `primary*` retries, `cancel`/`closed` exits.
  `SetPage` is followed by `SetStatus` so the actual `$InstallError` text is
  shown on the error page.
- `confirmExit` is shared by `welcome` and `uninstallWelcome`: `exit-stay`
  restores the suspended page, `exit-confirm` returns `cancel` and exits.
- `installing` / `uninstalling` are operation pages: their `closebtn` is
  disabled and the plugin blocks window close, `cancel` and `alt-f4` until the
  script moves on to finish/error or clean shutdown.

## Installer behavior

- Default install path: `%LOCALAPPDATA%\Programs\LumbarLabel` (per-user).
- Install copies `lumbarlabel.exe`, `lumbarlabel-api.exe`,
  `lumbarlabel-mcp.exe`, writes `uninstall.exe`, and creates both the Start
  Menu and desktop shortcuts (`$DESKTOP\LumbarLabel.lnk`) by default — this is
  also true for silent installs.
- Finish page offers “运行 LumbarLabel” and “创建桌面快捷方式” (both checked
  by default). Unchecking the desktop shortcut removes it when the page closes.
- Uninstall removes program files first and verifies the main executable and
  both sidecars are gone. Only on success does it remove shortcuts, registry
  entries, and optional config. On failure it keeps the uninstall registry
  entry and shows `uninstallError` with retry/exit.
- Uninstall confirmation offers “同时删除用户配置和 API Key” (default
  unchecked). When checked (or when `/DELETEAPPDATA` is passed) it removes
  `%APPDATA%\LumbarLabel` plus the WebView/cache directories
  `%APPDATA%\com.lumbarlabel.desktop` and
  `%LOCALAPPDATA%\com.lumbarlabel.desktop`; it never touches the selected data
  root or annotations.
- Silent mode (`/S`) performs installation/uninstallation without the custom
  UI and without blocking message boxes; failures return a non-zero exit code
  (2 for copy/WebView/setup failure, 3 when LumbarLabel is still running).
  Running-process checks run in both interactive and silent modes.
- `/DELETEAPPDATA` forces config deletion on uninstall. In interactive mode it
  overrides the checkbox (the forced flag is recorded in `un.onInit`);
  combined with `/S` it can be used for unattended cleanup:
  `uninstall.exe /S /DELETEAPPDATA`.
- `EstimatedSize` uses Tauri's computed `${ESTIMATEDSIZE}` value (about 45 MB
  for the app plus sidecars) instead of a hard-coded 36000 KB.
