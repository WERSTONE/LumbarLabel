# LumbarLabel

LumbarLabel 是面向腰椎侧位 X 线片的桌面标注与复核工具：支持模板化椎体标注、人工确认与质控、盲标与重复性、批量导出，以及可选的多模态 LLM 辅助标注（AI 助手与 MCP）。桌面端采用 **Tauri v2 + React/TypeScript**，本地 Python API sidecar 负责几何、存储、导出与模型调用。

## 主要功能

- **标注工作流**：对象、序列、帧浏览与状态管理；模板创建/编辑/多来源变体；放置、移动、旋转、缩放、边缘贴合建议；草稿保存、人工确认、删除、整椎/方向缺失、撤销/重做。
- **影像查看**：缩放/平移、适合窗口、1:1、反色、十字参考线、上一帧轮廓、轮廓标签显示，以及低剂量增强/去噪/时域平均预设。
- **复核与质控**：可疑帧检查（QC，可按序列筛选）、待复核队列（全项目游标/分页、对象/序列/类型筛选、跳转、接受/拒绝）、确认整帧前草稿摘要。
- **盲标与重复性**：盲标副本创建/切换/删除、当前帧对比、全对象重复性汇总；副本数据与主标注隔离，盲标下禁止修改共享模板与导出主标注。
- **导出**：CSV、LabelMe、动作分支与全部结果 ZIP；支持“仅导出已确认记录”。导出只统计/包含主标注；全部结果包含 `summary.json`，LabelMe 使用相对路径；也可用命令行批量导出（见下）。
- **AI 助手与 MCP**：AI 助手按任务生成草稿（当前椎体/当前帧标注、只读复核、批量跟踪后续帧），支持 OpenAI 兼容服务、能力测试、运行预览与分组撤销；MCP 暴露完整的视觉标注工具，所有写入只生成 draft，由人工确认。

## 架构

```text
frontend/                 React 19 + TypeScript + Vite（macOS 风格深色界面）
        │  HTTP JSON / 图像（loopback；默认 8765，桌面模式动态端口）
        ▼
src/lumbarlabel/api/      本地 Python API sidecar（标准库 HTTP，复用 core）
src/lumbarlabel/core/     几何、模板、Session/Store、导出、质控、跟踪、盲标、MCP ops、AI 助手
        ▲
src-tauri/                Tauri v2 外壳：启动/清理 sidecar、加载前端并打包
```

- `sidecar` 指随桌面应用启动的本地 Python API 进程；仅绑定 `127.0.0.1`，桌面模式每次启动生成随机 token 与端口，不复用已有服务。
- 前端源码按 `components/`、`hooks/appState/`、`styles/`、`api/types/` 分域组织；后端 API、MCP 与 AI 助手均按职责拆分模块，旧导入入口保留兼容门面。

## 快速开始

环境要求：Python 3.11（使用 uv）、Node.js 20+。桌面开发/打包还需要 Rust stable、VS Build Tools 2022（C++）与 WebView2。

```powershell
uv sync --dev

# 浏览器模式：Python API + 构建后的前端（http://127.0.0.1:8765/）
.\run-web.ps1

# Tauri 桌面开发模式
.\run-tauri.ps1
```

`run-web.ps1` 支持 `-Dev`（Vite 5173）、`-Build`、`-Port`、`-NoBrowser`、`-DataRoot`；`-Dev` 会把 `-Port` 传给 Vite 代理。`run-tauri.ps1` 支持 `-DataRoot`、`-Python`、`-NoInstall`。开发脚本会优先使用仓库 `.venv` 和 `frontend/node_modules`，缺失时自动准备。

## 数据目录与存储

数据目录下按 `<对象>/<序列>/<图像文件>` 组织；支持的图像格式为 `.jpg/.jpeg/.png/.bmp/.tif/.tiff/.webp`。标注写入每个对象下的 `.anno/`：

```text
<data-root>/<subject>/<series>/<image>
<data-root>/<subject>/.anno/templates.json          模板与变体
<data-root>/<subject>/.anno/frames/<series>__<stem>.json   主标注
<data-root>/<subject>/.anno/repeats/...             盲标副本
```

- 原始图像不会被修改；写入采用临时文件替换、备份与损坏 JSON 隔离。
- 盲标编号允许 `[A-Za-z0-9._-]{1,64}`。
- **数据目录解析**：`LUMBARLABEL_DATA_ROOT` 优先；未设置时，Python API/MCP 采用 `D:/lumber/data/raw`（目录存在时），否则回退当前工作目录；`run-web.ps1` 与 Tauri 桌面模式默认使用 `D:/lumber/data/raw`（不会自动回退工作目录），可用 `-DataRoot`（仅脚本）或 `LUMBARLABEL_DATA_ROOT`（桌面安装版/脚本）覆盖。
- 同一序列内避免使用同名不同扩展名的图像（当前按 `<series>__<stem>` 作为标注键）。

## 安装与打包

```powershell
# 1. 构建并验证独立 sidecar（PyInstaller onefile）
.\scripts\build_sidecar.ps1

# 2. 构建前端、Tauri release 与 NSIS 安装包
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

产物：

| 产物 | 路径 |
| --- | --- |
| 独立 sidecar | `src-tauri\bin\lumbarlabel-api.exe` |
| Release 主程序 | `src-tauri\target\release\lumbarlabel.exe` |
| Windows 安装包 | `src-tauri\target\release\bundle\nsis\LumbarLabel_0.1.0_x64-setup.exe` |

- 安装包为当前用户安装，包含 `lumbarlabel.exe`、`lumbarlabel-api.exe` 与卸载程序；安装版无需 Python。
- 安装版优先启动内置 sidecar；开发模式回退到 `.venv` Python。可用 `LUMBARLABEL_API_SIDECAR` 显式指定 sidecar。
- 当前安装包未做 Authenticode 代码签名，Windows SmartScreen 可能提示；仅提供 Windows x64 构建。

## 导出

界面标题栏导出入口提供：测量表 CSV、LabelMe JSON、动作分支 CSV、全部结果 ZIP；ZIP 均包含对应 CSV/JSON，全部结果另含 `summary.json`（帧/测量/缺失/分支统计）。开启“仅导出已确认记录”后会排除草稿、AI 草稿与 AI 缺失草稿，并跳过无已确认记录的帧。盲标模式下禁止导出主标注；所有导出仅针对主标注，不含盲标副本与 AI 助手运行记录。

命令行批量导出（暂不支持 `confirmed_only`）：

```powershell
uv run python -m lumbarlabel export D:/data/objects/0001 --out D:/tmp/export --format all
```

## AI 助手（Agent）

在标题栏设置（`Ctrl/⌘ + ,`）→ AI 助手 中配置服务预设、Base URL、模型、API Key、最大步骤，并可“测试连接”“测试图像与工具”。设置页支持 OpenAI 兼容协议及 OpenAI / BigModel / DashScope / Ollama 本地预设；切换 Base URL 会清空旧 Key，错误信息会脱敏 Key。

也可用环境变量配置（优先于界面配置）：`LUMBARLABEL_AGENT_ENABLED`、`LUMBARLABEL_AGENT_BASE_URL`、`LUMBARLABEL_AGENT_MODEL`、`LUMBARLABEL_AGENT_API_KEY`、`LUMBARLABEL_AGENT_MAX_STEPS`、`LUMBARLABEL_AGENT_TIMEOUT_S`、`LUMBARLABEL_CONFIG_DIR`。AI 助手写入永远为 draft，不自动确认；详细任务、API 与安全边界见 [`docs/agent.md`](docs/agent.md)。

真实模型验证脚本（使用临时合成数据，需要配置服务地址/模型/Key）：

```powershell
uv run python scripts/validate_agent_real.py --base-url https://api.openai.com/v1 --model <vision-model> --frames 2
```

## MCP

```powershell
$env:LUMBARLABEL_DATA_ROOT = "D:\lumber\data\raw"
uv run python -m lumbarlabel.mcp_server
```

默认使用 stdio，不开放端口。工具支持四种候选模式、渲染工作台、批量草稿保存与可选的显式 `repeat` 盲标作用域；无 `repeat` 调用保持主标注兼容语义。工具清单、候选格式与安全约束见 [`docs/mcp.md`](docs/mcp.md)。

## 测试与 CI

```powershell
uv run pytest
npm --prefix frontend run test
npm --prefix frontend run build
```

GitHub Actions 配置见 `.github/workflows/ci.yml`（Python / 前端 / Tauri `cargo check`）。

## 文档

- [`docs/agent.md`](docs/agent.md) — AI 助手配置、任务、安全边界与 API
- [`docs/mcp.md`](docs/mcp.md) — MCP 工具、候选模式与使用流程
- [`docs/tauri_setup.md`](docs/tauri_setup.md) — 桌面构建、打包、运行与故障排查（英文开发参考）
- [`docs/tauri_migration.md`](docs/tauri_migration.md) — 架构与本地 API 契约（英文开发参考）

## 已知限制

- 仅验证 Windows x64；macOS/Linux 需各自构建 sidecar 与对应打包目标。
- API 仅监听 loopback；桌面模式依赖每次启动随机 token，浏览器模式仅在手动设置 `LUMBARLABEL_API_TOKEN` 时启用 token。
- 撤销/重做历史保存在 sidecar 内存中（每对象最近 30 次修改），重启后清空；外部 MCP 写入不进入撤销栈，检测到外部文件修改时返回 409。
- 盲标副本的模板为对象级共享，盲标模式下禁止修改模板；导出与队列统计不包含盲标副本数据。
- AI 助手只支持 OpenAI 兼容服务；API Key 默认保存在本地配置文件（建议使用环境变量），尚未接入系统凭据存储；任务、预览与最近运行仅保存在 sidecar 内存中。
- 多轮视觉评测仅覆盖历史单模型/少量帧样本，不能外推跨对象准确率；`edge_score` 与跟踪置信度仅作辅助，不作为自动验收门槛。
