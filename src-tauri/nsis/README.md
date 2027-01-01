# LumbarLabel NSIS installer

This directory contains the custom Tauri NSIS template, the open-source UI plugin
and the dark theme used by the Windows installer.

- `installer.nsi` — Tauri custom NSIS template (selected through
  `bundle.windows.nsis.template` in `tauri.windows.conf.json`). It implements
  per-user install/uninstall, shortcuts, registry entries, WebView2 detection,
  silent mode, and the custom modern UI workflow.
- `theme/lumbarlabel-dark/` — dark LumbarLabel theme (`theme.json`,
  `tokens.json`, `pages/*.xml`, `locales/*.json`) rendered by the plugin.
- `plugins/x86-unicode/nsis-duilib-ui.dll` — prebuilt Win32/x86 plugin.
- `licenses/` — MIT license and third-party notices for the plugin, bundled
  DuiLib, nlohmann/json, and NSIS plug-in headers, plus source/commit provenance.

## Open-source UI plugin

The installer UI uses **nsis-duilib-ui** (MIT License):

- Source: <https://github.com/huhuanming/nsis-duilib-ui>
- Commit: `a35a32a6c4ec1737296b9e52eca77064492ffd00`
- Built from source on Windows with MSVC 14.44 (`scripts/build.ps1 -Configuration Release -SkipTests`, Win32/x86).
- Dependencies (all MIT/zlib, notices in `licenses/`): DuiLib Ultimate (MIT),
  nlohmann/json (MIT), NSIS plug-in ABI headers (zlib/libpng).
- The theme pages/layouts are adapted from the project's MIT-licensed
  `themes/onekey-modern` sample with LumbarLabel branding, copy and dark tokens.

The old `nsDuiSkin`/`nsProcess` third-party plugins and generated PNG skin were
removed; running-process detection uses standard NSIS `nsExec`.

## Previewing the theme

After building the plugin's `ThemePreview.exe`, render pages without packing an
installer (from the plugin source checkout):

```powershell
.\out\build\windows-x86-ninja\Release\ThemePreview.exe `
  --theme D:\lumberlabel\src-tauri\nsis\theme\lumbarlabel-dark `
  --locale zh-CN --page welcome --version 0.2.1 --screenshot preview.png
```

Pages: `welcome`, `installing`, `finish`, `confirmExit`, `error`,
`uninstallWelcome`, `uninstalling`, `uninstallFinish`, `uninstallError`.

## Installer behavior

- Default install path: `%LOCALAPPDATA%\Programs\LumbarLabel` (per-user).
- Creates Start Menu and Desktop shortcuts; writes uninstall registration under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\LumbarLabel`.
- Does not modify the selected LumbarLabel data root or annotation files.
- Uninstall removes application files/shortcuts/registry; after confirmation it
  asks whether to also delete user configuration and saved API key
  (`%APPDATA%\LumbarLabel`), defaulting to keeping them.
- Silent mode (`/S`) performs installation/uninstallation without the custom
  UI; `/DELETEAPPDATA` may be passed to the silent uninstaller to remove config.
