# LumbarLabel NSIS installer

This directory contains the custom Tauri NSIS template, the open-source MIT
UI plugin, and the original LumbarLabel 960×680 dark X-ray theme.

- `installer.nsi` — Tauri custom NSIS template (selected through
  `bundle.windows.nsis.template` in `tauri.windows.conf.json`). It implements
  per-user install/uninstall, shortcuts, registry entries, WebView2 detection,
  silent mode, and the custom modern UI workflow.
- `theme/lumbarlabel-dark/` — theme for the plugin:
  - `assets/` — the original 960×680 screens (`bg_*.png`), glowing spine hero,
    card shadows, buttons, checkboxes, progress images and marker sprites.
    Regenerate with `python scripts/build_installer_skin.py` (Pillow/numpy/scipy).
  - `pages/*.xml` — welcome/install-path, installing, finish, exit-confirm,
    error, uninstall-confirm, uninstalling, uninstall-complete and error pages.
  - `theme.json`, `tokens.json`, `locales/*.json` — theme metadata/localization.
- `plugins/x86-unicode/nsis-duilib-ui.dll` — prebuilt Win32/x86 plugin.
- `licenses/` — MIT license and third-party notices for the plugin, bundled
  DuiLib, nlohmann/json and NSIS plug-in headers, plus source/commit provenance
  and local modification notes.

## Open-source UI plugin

The installer UI uses **nsis-duilib-ui** (MIT License):

- Source: <https://github.com/huhuanming/nsis-duilib-ui>
- Commit: `a35a32a6c4ec1737296b9e52eca77064492ffd00`
- Built from source on Windows with MSVC 14.44 (`scripts/build.ps1 -Configuration Release -SkipTests`, Win32/x86).
- Local modifications: resolve images from the theme `assets/` folder, update
  progress marker sprites, capture `chkRun` / `chkShortcut` / `chkDeleteConfig`
  selection state (exposed as `GetCheckboxState`), and set the window title.
- Third-party notices (MIT/zlib) are in `licenses/`.

The old `nsDuiSkin`/`nsProcess` plugins remain removed; running-process
detection uses standard NSIS `nsExec`.

## Previewing the theme

After building the plugin's `ThemePreview.exe`, render pages without packing an
installer (from the plugin source checkout):

```powershell
.\out\build\windows-x86-ninja\Release\ThemePreview.exe `
  --theme D:\lumberlabel\src-tauri\nsis\theme\lumbarlabel-dark `
  --locale zh-CN --page welcome --version 0.2.1 --progress 42 --screenshot preview.png
```

Pages: `welcome`, `installing`, `finish`, `confirmExit`, `error`,
`uninstallWelcome`, `uninstalling`, `uninstallFinish`, `uninstallError`.

## Installer behavior

- Default install path: `%LOCALAPPDATA%\Programs\LumbarLabel` (per-user).
- Start Menu shortcut is created during install; `finish` page offers
  “运行 LumbarLabel” and “创建桌面快捷方式” checkboxes (default checked).
- Uninstall confirmation page offers “同时删除用户配置和 API Key” (default
  unchecked); when checked, uninstall removes `%APPDATA%\LumbarLabel` without
  touching the selected data root or annotations.
- Silent mode (`/S`) performs installation/uninstallation without the custom
  UI; `/DELETEAPPDATA` may be passed to the silent uninstaller to remove config.
