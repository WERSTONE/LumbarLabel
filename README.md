<div align="center">

<img src="src-tauri/icons/icon.png" width="112" height="112" alt="LumbarLabel 图标">

# LumbarLabel

**面向腰椎侧位 X 线片的本地标注、复核与导出工具**

[![平台](https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Windows%20x64%20%2F%20Linux%20x64-0078D4)](#安装)
[![许可证](https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF%E8%AF%81-MIT-2EA44F)](LICENSE)

[特性](#特性) · [安装](#安装) · [使用](#使用) · [开发与测试](#开发与测试) · [文档](#文档)

</div>

<p align="center">
  <img src="docs/images/demo.gif" alt="LumbarLabel 界面演示：主标注、待复核队列、盲标对比与结果导出" width="100%">
</p>

LumbarLabel 把模板化椎体标注、人工确认与复核、盲标重复性评估和结果导出放在同一个本地桌面应用里。桌面端基于 Tauri v2 + React/TypeScript，本地 Rust API 进程负责几何、存储、导出与模型调用；数据与标注文件始终保存在本机。

## 特性

<table>
<tr>
<td width="50%" valign="top"><b>模板化标注</b><br>对象、序列与帧管理；模板创建、多版本、跨对象导入、共享模板库与轮廓变换；批量应用前预览；缺失记录、撤销/重做、操作历史与快捷键操作。</td>
<td width="50%" valign="top"><b>复核与质控</b><br>草稿与已确认记录保护；待复核队列批量/键盘处理；可疑帧检查与可配置 QC 规则/忽略；角度曲线仪表盘；质控报告；数据备份/恢复与损坏标注提示。</td>
</tr>
<tr>
<td width="50%" valign="top"><b>盲标重复性</b><br>独立盲标副本与主标注隔离；当前帧对比与全对象重复性汇总。</td>
<td width="50%" valign="top"><b>结果导出</b><br>CSV、LabelMe JSON、动作分支、质控报告 HTML 与全部结果 ZIP；支持导出范围预设、仅导出已确认记录与导出历史。</td>
</tr>
<tr>
<td width="50%" valign="top"><b>AI 助手</b><br>连接 OpenAI 兼容视觉模型，支持确定性整链定位、单椎体/当前帧/批量跟踪/只读复核，以及选中 AI 草稿的自然语言局部微调；仅生成草稿。</td>
<td width="50%" valign="top"><b>MCP</b><br>提供 22 个视觉标注工具（含模板边缘自动拟合），支持候选与盲标作用域；应用内配置向导可生成 Claude Desktop / Cursor / VS Code 配置；独立 MCP server 为 Rust 二进制并随桌面安装包分发。</td>
</tr>
</table>

## 安装

从 [GitHub Releases](https://github.com/WERSTONE/LumberLabel/releases/latest) 下载对应平台的安装包：

| 平台 | 文件 | 使用方式 |
| --- | --- | --- |
| Windows x64 | `LumbarLabel_0.3.0_x64-setup.exe` | 运行安装程序 |
| Linux x64 | `.deb` / `.AppImage` | `sudo apt install ./<下载的 .deb 文件>`，或为 AppImage 添加执行权限后运行 |

每个 Release 同时提供 `SHA256SUMS.txt` 用于校验下载文件。

## 使用

1. 启动应用，将数据按 `<数据目录>/<对象>/<序列>/<图像文件>` 放置。Windows 默认数据目录为 `%USERPROFILE%\Documents\LumbarLabel`，Linux 默认 `~/Documents/LumbarLabel`；也可以在空数据页或设置中选择已有数据目录，或通过 `LUMBARLABEL_DATA_ROOT` 指定。
2. 在左侧选择对象、序列与帧，在工具栏选择椎体并创建或放置模板。
3. 调整轮廓后保存草稿；在待复核队列接受/拒绝草稿，或确认整帧。
4. 在标题栏导出结果或打开备份与恢复，或在设置中配置 AI 助手；需要盲评时通过“盲标”进入独立副本。
5. 常用快捷键可在应用内按 `F1` 查看；按 `Ctrl+K` 打开命令面板快速跳转帧、椎体、对象与功能。

## 开发与测试

需要 Rust stable 与 Node.js 20+；桌面开发还需要 VS Build Tools 2022（Windows）或 Linux 系统依赖。后端为 Rust workspace（`backend/Cargo.toml`）：

- `backend/crates/lumbarlabel-core` — 几何、存储、导出、QC、跟踪、AI 助手与 MCP 操作
- `backend/crates/lumbarlabel-api` — 本地 HTTP API sidecar（`lumbarlabel-api`）
- `backend/crates/lumbarlabel-mcp` — 独立 MCP stdio server（`lumbarlabel-mcp`）
- `src-tauri/` — Tauri v2 桌面外壳，启动并守护本机 API sidecar

```powershell
# Windows PowerShell
cargo test --manifest-path backend/Cargo.toml --workspace
npm --prefix frontend install
npm --prefix frontend run test
npm --prefix frontend run build

.\run-web.ps1      # 浏览器模式（自动构建并启动 Rust API）
.\run-tauri.ps1    # 桌面开发模式（自动构建 Rust API/MCP）
```

```bash
# Linux
cargo test --manifest-path backend/Cargo.toml --workspace
npm --prefix frontend install
npm --prefix frontend run test
npm --prefix frontend run build

./run-web.sh       # 浏览器模式（自动构建 Rust API/MCP 并启动）
./run-tauri.sh     # 桌面开发模式（自动构建 Rust API/MCP）
```

`run-web` 使用 `backend/target/debug/lumbarlabel-api(.exe)`；`run-tauri` 会先执行 `cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp`，再通过 `LUMBARLABEL_API_SIDECAR` 指向 debug API 二进制启动桌面壳。

### 本地打包

在 `tauri build` 之前必须同时构建发布模式的 API sidecar 和 MCP server（`lumbarlabel-api(.exe)` / `lumbarlabel-mcp(.exe)`），并把它们放到 `src-tauri/bin`，否则缺少打包资源会导致构建失败。

```powershell
# Windows x64
.\scripts\build_rust_binaries.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

```bash
# Linux x64（Ubuntu 需先安装 libwebkit2gtk-4.1-dev、librsvg2-dev、libayatana-appindicator3-dev 等依赖）
./scripts/build_rust_binaries.sh
cd src-tauri
../frontend/node_modules/.bin/tauri build --bundles deb,appimage
```

`build_rust_binaries` 脚本等价于执行 `cargo build --release --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp` 并将产物复制到 `src-tauri/bin`（Linux 同时 `chmod +x`）。

## 文档

- [`docs/agent.md`](docs/agent.md) — AI 助手配置、任务与安全边界
- [`docs/mcp.md`](docs/mcp.md) — MCP 工具、候选模式与使用流程
- [`docs/tauri_setup.md`](docs/tauri_setup.md) — 桌面构建、运行与故障排查
- [`docs/tauri_migration.md`](docs/tauri_migration.md) — 架构与本地 API 契约

## 许可证

本项目采用 [MIT License](LICENSE)。
