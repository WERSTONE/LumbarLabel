# LumbarLabel — 腰椎 X 线标注工具

LumbarLabel 用于腰椎侧位 X 线片的模板化标注、人工复核与多模态 LLM 多轮辅助标注。

当前主界面为 **Tauri v2 + React/TypeScript + Python API sidecar**，采用简洁的 macOS 深色原生风格；Python 核心算法、存储、几何、MCP 与盲测逻辑全部复用 `src/lumbarlabel/core/`。旧的 PySide6 桌面端已在迁移达到功能对等后退役（保留在 git 历史与 `ui/qt-polish-experiment` 备份分支）。

## 架构

```text
frontend/                 React 19 + TypeScript + Vite（macOS 风格深色界面）
        │  HTTP JSON / 图像（127.0.0.1:8765）
        ▼
src/lumbarlabel/api/      Python 标准库 HTTP sidecar
        │  复用 core
        ▼
src/lumbarlabel/core/     几何、模板、Session、Store、导出、QC、盲测、跟踪
        ▲
src-tauri/                Tauri v2 外壳（启动/清理 Python sidecar；打包为 Windows 安装包）
```

### 目录

```text
frontend/                 React/TS 前端（组件、画布、检查器、胶片、对话框、测试）
src/lumbarlabel/api/      本地 API sidecar
src/lumbarlabel/core/     纯 Python 核心（不依赖 Qt）
src/lumbarlabel/mcp_server.py + core/mcp_ops.py   MCP 多轮视觉标注工具
src-tauri/                Tauri v2 Rust 外壳、sidecar 打包与权限配置
scripts/                  构建 sidecar、LLM 盲测、跟踪评测、核心冒烟测试
tests/                    pytest（核心、API、MCP、安全、几何、存储、导出、盲测）
docs/                     使用/迁移/评测文档
specs/                    需求与迭代记录
```

## 功能

- 对象 / 序列（高剂量、低剂量、其他）/ 帧导航，帧完成度状态（未标注/部分/草稿/已确认）。
- 图像增强显示、缩放/平移/适合窗口；标注轮廓、质心、方向箭头、读数叠加。
- **模板创建与编辑**：任意多边形轮廓、顶点拖动、Alt 插入/删除顶点、上终板两端点拟合方向、短/长弧切换、反转、多模板变体。
- **标注**：模板放置、移动、旋转、缩放；bbox/quad/endplate_points/标准参数解析；保存草稿、确认、删除。
- **缺失/可见性**：完整缺失与仅方向缺失；清除/恢复；原因与备注。
- **工作流**：沿用上一帧、批量应用模板（带确认锚点插值）、动作分支管理、QC 可疑帧检查、CSV/LabelMe/分支 ZIP 导出。
- **盲标重复性**：创建/切换盲标副本、当前帧对比、全对象重复性汇总。
- **MCP/LLM**：模板、帧上下文、图像渲染、候选解析、草稿保存、候选 sweep、链式初值、渲染工作台、缺失标记等。
- **安全**：MCP/API 写入只生成 draft；confirmed 保护；外部修改检测；盲测隐藏已有标注。

## 环境与依赖

Python 依赖由 **uv** 管理（`.python-version` = 3.11，锁文件 `uv.lock`）：

```powershell
uv sync --extra mcp --dev
```

- Python 3.11（uv 可自动下载/管理）
- numpy、Pillow；开发/测试另含 pytest、mcp、pyinstaller
- Node.js 20+ / npm（前端）
- Rust stable + Visual Studio Build Tools 2022（MSVC C++ + Windows SDK）+ WebView2（Tauri）
- `@tauri-apps/cli` 已在 `frontend` devDependencies 中

## 运行

```powershell
# 浏览器模式：Python API + 构建后的 React 前端
.\run-web.ps1

# Tauri 桌面模式（开发）
.\run-tauri.ps1
```

浏览器模式默认监听 `http://127.0.0.1:8765/`；数据目录默认 `D:/lumber/data/raw`，可通过 `-DataRoot` / `LUMBARLABEL_DATA_ROOT` 指定。Tauri sidecar 与 `run-web.ps1` 会自动使用仓库 `.venv`，缺失时自动执行 `uv sync`。

## 打包 Windows 安装包

```powershell
# 1. 构建独立 Python API sidecar（PyInstaller onefile）
.\scripts\build_sidecar.ps1

# 2. 构建 Tauri release + NSIS 安装包
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

已验证产物（当前 Windows x64 环境）：

- `src-tauri\bin\lumbarlabel-api.exe`（独立 sidecar，不依赖目标机 Python）
- `src-tauri\target\release\lumbarlabel.exe`
- `src-tauri\target\release\bundle\nsis\LumbarLabel_0.1.0_x64-setup.exe`

打包后的应用优先启动内置 `lumbarlabel-api.exe`，开发模式回退到 `.venv` Python；可用 `LUMBARLABEL_API_SIDECAR` 显式指定 sidecar。

详见 [`docs/tauri_setup.md`](docs/tauri_setup.md) 与 [`docs/tauri_migration.md`](docs/tauri_migration.md)。

## MCP / LLM 辅助标注

```powershell
uv run python -m lumbarlabel.mcp_server   # stdio MCP server
```

- 完整指南与工具说明：[`docs/mcp.md`](docs/mcp.md)
- 多轮流程与解剖示例内置在 `get_annotation_guide()` 与 `mcp_server.instructions` 中。
- 客户端配置示例中的 Python 路径使用仓库 `.venv\Scripts\python.exe`。
- 多轮视觉盲测对照报告：[`scripts/llm_visual_multiturn_eval_report.md`](scripts/llm_visual_multiturn_eval_report.md)
  - 固定模型/模板/输入帧对比原 guide 与改进 guide；先锁定输出再解封 GT。
  - 结果显示层级锚定/弃权改善，但单帧视觉定位与终板角度仍不可靠；`edge_score` 不能作为自动验收门槛。

## 测试

```powershell
uv run pytest -q
npm --prefix frontend run test
npm --prefix frontend run build
```

前端测试覆盖几何（与 Python `similarity_apply` 一致）、状态与 API client；后端测试覆盖核心、API sidecar、MCP 协议、confirmed 保护、盲测防泄漏、导出与几何。

## 已知限制与后续方向

- API sidecar 仅监听 loopback，但尚未启用 per-launch token 鉴权；CORS 目前为 `*`，正式发布前应收紧。
- Tauri 安装包未做 Authenticode 代码签名；当前只验证 Windows x64。
- PyInstaller onefile sidecar 首次启动解压约 2–3 秒；可在后续改为 onedir/优化启动。
- 批量应用/沿用上一帧当前在主盲标模式可用，盲标副本内暂未开放。
- 盲测实验只有单模型/少量帧，不能外推跨对象准确率；需继续多对象/多姿势评测。
- 跨平台 macOS/Linux 的 Tauri 构建与系统材质尚未实机验证。

## 相关文档

- [`docs/tauri_setup.md`](docs/tauri_setup.md) — Tauri/Python sidecar 依赖、构建、打包、故障排查
- [`docs/tauri_migration.md`](docs/tauri_migration.md) — API 契约与迁移设计
- [`docs/tauri_phase2.md`](docs/tauri_phase2.md) — Phase 2 对等与打包目标
- [`docs/mcp.md`](docs/mcp.md) — MCP 工具与多轮标注指南
- [`specs/001-annotation-tool.md`](specs/001-annotation-tool.md) — 原始需求
