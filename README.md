# LumbarLabel

面向腰椎侧位 X 线片的本地标注与复核工具：模板化椎体标注、人工确认、质控、盲标重复性、批量导出，以及可选的多模态 LLM 辅助标注。桌面端基于 **Tauri v2 + React/TypeScript**，本地 Python API 进程负责几何、存储、导出与模型调用。

当前版本：**0.1.0**。已提供 Windows x64 安装包构建与验证；macOS/Linux 的源码、打包配置和脚本已适配，需在对应系统上构建并实机验证。

## 功能特性

- **标注**：对象/序列/帧管理、模板创建与多版本、轮廓放置与变换、缺失记录、草稿/确认、撤销/重做。
- **复核与质控**：可疑帧检查、待复核队列、确认整帧前草稿摘要、帧状态与搜索筛选。
- **盲标与重复性**：独立盲标副本、当前帧对比、全对象重复性汇总，主标注与副本隔离。
- **导出**：CSV、LabelMe、动作分支、全部结果 ZIP；支持仅导出已确认记录。
- **AI 助手**：OpenAI 兼容视觉模型，支持当前椎体/当前帧标注、只读复核、批量跟踪后续帧，只生成草稿。
- **MCP**：提供 21 个视觉标注工具，支持标准/bbox/quad/endplate_points 候选与可选 `repeat` 作用域。

## 安装

### 使用安装包（Windows）

Windows 安装包为 `LumbarLabel_0.1.0_x64-setup.exe`（如已在 GitHub Releases 发布可直接下载；也可按下文从源码构建）。运行安装包后为当前用户安装，无需 Python；安装版自带 `lumbarlabel.exe` 与内置 API sidecar，并提供卸载程序。

macOS 生成 `.app`/`.dmg`，Linux 生成 `.deb`/`.AppImage`；两者需在对应操作系统上构建，详见下方“开发与测试”。

安装包未做 Authenticode 签名，Windows SmartScreen 可能提示；macOS/Linux 安装包需在对应系统上自行构建。

### 从源码运行

需要 Python 3.11（使用 uv）、Node.js 20+；桌面开发另需 Rust stable、VS Build Tools 2022 与 WebView2。

```powershell
# Windows PowerShell
git clone https://github.com/WERSTONE/LumberLabel.git
cd LumberLabel
uv sync --dev
.\run-web.ps1      # 浏览器模式
.\run-tauri.ps1    # 桌面开发模式
```

```bash
# macOS / Linux
git clone https://github.com/WERSTONE/LumberLabel.git
cd LumberLabel
uv sync --dev
./run-web.sh       # 浏览器模式
./run-tauri.sh     # 桌面开发模式
```

## 使用方法

1. 启动应用，将数据放在 `<数据目录>/<对象>/<序列>/<图像文件>`，再选择对象与序列。Windows 默认数据目录为 `D:/lumber/data/raw`，macOS/Linux 默认 `~/Documents/LumbarLabel`；可随时用环境变量 `LUMBARLABEL_DATA_ROOT` 覆盖。
2. 选择或创建模板，在画布上放置、调整并保存标注；需要时标记整椎缺失或方向缺失。
3. 保存草稿后在待复核队列确认，或直接确认；使用可疑帧检查排查异常。
4. 在标题栏导出结果，或在设置（`Ctrl/⌘ + ,`）中配置 AI 助手。
5. 需要盲标复测时，通过标题栏的“盲标与重复性”新建/切换盲标副本，完成后可做当前帧对比或全量重复性汇总。

标注保存在对象目录下的 `.anno/`（`templates.json`、`frames/`、`repeats/`），不会修改原始图像。常用快捷键见应用内 `F1`。

### 命令行导出

```powershell
uv run python -m lumbarlabel export D:/data/objects/0001 --out D:/tmp/export --format all
```

`--format` 可选 `csv`、`labelme`、`branches`、`all`；命令行暂不支持“仅导出已确认记录”。

## 项目结构

```text
frontend/               React + TypeScript 界面
src/lumbarlabel/api/    本地 HTTP API（标准库）
src/lumbarlabel/core/   几何、模板、存储、导出、质控、盲标、MCP、AI 助手
src-tauri/              Tauri v2 桌面外壳与图标
tests/                  Python 测试
scripts/                构建、验证与评测脚本
docs/                   使用与技术文档
```

## 开发与测试

```powershell
uv run pytest
npm --prefix frontend run test
npm --prefix frontend run build
```

### 构建 Windows 安装包

```powershell
# Windows
.\scripts\build_sidecar.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

```bash
# macOS / Linux（需 Xcode CLT / WebKitGTK 等系统构建依赖）
./scripts/build_sidecar.sh
cd src-tauri
../frontend/node_modules/.bin/tauri build --bundles dmg      # macOS
# ../frontend/node_modules/.bin/tauri build --bundles deb,appimage  # Linux
```

产物：

- `src-tauri/bin/lumbarlabel-api(.exe)`：本地 API sidecar（PyInstaller onefile；Unix 无 `.exe` 后缀）
- `src-tauri/target/release/lumbarlabel(.exe)`：Tauri 桌面主程序
- 安装包：`src-tauri/target/release/bundle/nsis/LumbarLabel_0.1.0_x64-setup.exe`（Windows）；macOS 为 `bundle/dmg/*.dmg`，Linux 为 `bundle/deb/*.deb` 与 `bundle/appimage/*.AppImage`

## 文档

- [`docs/agent.md`](docs/agent.md) — AI 助手配置、任务、安全边界与 API
- [`docs/mcp.md`](docs/mcp.md) — MCP 工具、候选模式与使用流程
- [`docs/tauri_setup.md`](docs/tauri_setup.md) — 桌面构建、运行与故障排查（英文开发参考）
- [`docs/tauri_migration.md`](docs/tauri_migration.md) — 架构与本地 API 契约（英文开发参考）

## 注意与限制

- API 仅监听 loopback，桌面模式每次启动生成随机 token；浏览器模式只有手动设置 `LUMBARLABEL_API_TOKEN` 时才启用 token。
- 撤销/重做历史保存在本次运行的 sidecar 内存中（每对象最近 30 次修改）；检测到外部文件修改时会拒绝覆盖并返回冲突。
- 盲标副本与主标注隔离，盲标模式下禁止修改共享模板与导出主标注；导出不包含盲标副本。
- AI 助手仅支持 OpenAI 兼容服务；API Key 存在本地配置文件（建议使用环境变量 `LUMBARLABEL_AGENT_API_KEY`），任务、预览与最近运行仅保存在内存中。
- 已在 Windows x64 上完成构建与验证；macOS/Linux 的源码、资源/图标/脚本与进程清理已适配，但仍需在对应系统上实机构建并验证（含签名/公证与系统依赖）。

## 贡献与反馈

欢迎通过 [GitHub Issues](https://github.com/WERSTONE/LumberLabel/issues) 反馈问题或提交改进。提交代码前请运行完整测试与前端构建，并保持现有的标注安全约束（confirmed 保护、盲标隔离、Agent/MCP 只写草稿）。

## 许可证

本项目尚未指定开源许可证；如需对外分发，请先补充 `LICENSE` 文件。
