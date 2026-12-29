# LumbarLabel

LumbarLabel 用于腰椎侧位 X 线片的模板化标注、人工复核与多模态 LLM 多轮辅助标注。当前主界面为 **Tauri v2 + React/TypeScript + Python API sidecar**，核心算法、存储、几何、MCP 与盲测逻辑共用 `src/lumbarlabel/core/`。

## 功能

- 对象 / 序列（高剂量、低剂量、其他）/ 帧导航与状态（未标注、部分、草稿、已确认）
- 增强显示、缩放/平移/适合窗口，轮廓、质心、方向箭头与读数叠加
- 模板创建与编辑：多边形轮廓、顶点拖动、Alt 插入/删除顶点、上终板两端点定向、短/长弧切换、多模板变体
- 标注放置/移动/旋转/缩放；支持标准参数及 bbox / quad / endplate_points 自动反推
- 完整缺失与仅方向缺失、原因/备注、恢复；草稿与确认流程；已确认记录保护（含删除需显式确认）
- 批量应用/沿用上一帧（锚点插值）、动作分支管理、QC 可疑帧检查、CSV / LabelMe / 分支 ZIP 导出
- 当前会话撤销/重做（标注、模板、分支、盲标副本删除）；低剂量图像处理切换（增强/去噪/时域平均/原图）；胶片可折叠
- 读图与复核辅助：洋葱皮（上一帧轮廓，盲标作用域隔离）、边缘贴合建议（只读提示，需按 A/点击应用）、侧栏 AI 草稿筛选与计数
- 批量应用支持“全部已有模板”并以单次撤销回滚；导出前显示 confirmed/draft/AI 草稿质控摘要，支持仅导出已确认记录
- 盲标重复性：副本切换/删除、当前帧对比、全对象重复性汇总；块状态/计数与上下文均按 repeat 作用域读取
- MCP/LLM 辅助标注：视觉工作台、候选 sweep、链式初值、网格定位、草稿保存；可视化工具可按显式 `repeat` 盲标隔离或传统主标注模式运行；外部写入与撤销/重做具备外部修改检测（冲突返回 409）
- 内置视觉助手：检查器“助手”页按任务发起（当前椎体/当前帧标注、当前帧复核、批量跟踪后续帧），OpenAI 兼容端点，只写草稿、单次运行/整批可整体撤销、运行预览与结果定位；批量结果按帧分组、跟踪前显示目标帧与待标注/跳过摘要；设置页支持服务预设、测试连接与测试图像/工具调用
- 待复核队列：标题栏入口与角标汇总全项目未确认草稿（AI/人工/缺失），支持对象/序列/类型筛选、分页加载、跳转、接受与拒绝；QC 支持按序列/类型筛选并可按盲标副本扫描；盲标下队列/QC/Agent/导出均按副本隔离或禁用主标注入口；批量跟踪启动前显示目标帧数、待标注数与跳过数；盲标状态下切换对象/序列前确认并保留盲标记录
- 确认整帧前显示草稿摘要确认（含 AI 标记）；显示偏好持久化；标题栏设置入口（Ctrl/⌘ + ,）

## 架构

```text
frontend/                 React 19 + TypeScript + Vite（macOS 风格深色界面）
        │  HTTP JSON / 图像（127.0.0.1:8765）
        ▼
src/lumbarlabel/api/      Python 标准库 HTTP sidecar（复用 core）
        ▲
src/lumbarlabel/core/     几何、模板、Session、Store、导出、QC、跟踪、盲测
        ▲
src-tauri/                Tauri v2 外壳：启动/清理 Python sidecar，打包前端与 sidecar
```

- `src/lumbarlabel/mcp_server.py` + `core/mcp_ops.py`：stdio MCP 工具与视觉标注流程
- `scripts/`：sidecar 构建、跟踪评测、多轮盲测；`tests/`：pytest（核心、API、MCP、安全、导出等）

## 快速开始

需要 Python 3.11（由 uv 管理）与 Node.js 20+；桌面模式另需 Rust stable、VS Build Tools 2022（MSVC C++）与 WebView2。当前主要验证环境为 Windows x64。

```powershell
uv sync --dev

# 浏览器模式：Python API + 构建后的 React 前端（http://127.0.0.1:8765/）
.\run-web.ps1

# Tauri 桌面模式（开发）
.\run-tauri.ps1
```

数据根目录默认 `D:/lumber/data/raw`，可用 `-DataRoot` / `LUMBARLABEL_DATA_ROOT` 指定。`run-web.ps1` 支持 `-Dev`（Vite 5173）、`-Build`、`-Port`、`-NoBrowser`；Tauri 与 `run-web.ps1` 默认使用仓库 `.venv`，缺失时自动执行 `uv sync`。详见 [`docs/tauri_setup.md`](docs/tauri_setup.md)。

## 打包 Windows 安装包

```powershell
# 1. 构建独立 Python API sidecar（PyInstaller onefile）
.\scripts\build_sidecar.ps1

# 2. 构建前端 + Tauri release + NSIS 安装包
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

产物：

- `src-tauri\bin\lumbarlabel-api.exe`（独立 sidecar，不依赖目标机 Python）
- `src-tauri\target\release\lumbarlabel.exe`
- `src-tauri\target\release\bundle\nsis\LumbarLabel_0.1.0_x64-setup.exe`

打包应用优先启动内置 sidecar，开发模式回退到 `.venv` Python；可用 `LUMBARLABEL_API_SIDECAR` 显式指定 sidecar。安装包未做 Authenticode 签名。

## 测试

```powershell
uv run pytest -q
npm --prefix frontend run test
npm --prefix frontend run build
```

## MCP / LLM 辅助标注

```powershell
$env:LUMBARLABEL_DATA_ROOT = "D:\lumber\data\raw"
uv run python -m lumbarlabel.mcp_server   # 默认 stdio，不开放端口
```

- 工具表、候选模式与安全约束：[`docs/mcp.md`](docs/mcp.md)
- 完整多轮流程、分椎体解剖示例与检查清单由 `get_annotation_guide()` 提供；所有写入只生成 **draft**，由人工确认
- 多轮提示词对照报告：[`scripts/llm_visual_multiturn_eval_report.md`](scripts/llm_visual_multiturn_eval_report.md)（结果 JSON：`scripts/llm_visual_multiturn_eval_results.json`）
  - 结论摘要：改进 guide 改善层级锚定与 S1 弃权，但单帧视觉定位/终板角度仍不可靠；`edge_score` 不能作为自动验收门槛

## 相关文档

- [`docs/tauri_setup.md`](docs/tauri_setup.md) — 开发环境、运行、sidecar/安装包构建与故障排查
- [`docs/tauri_migration.md`](docs/tauri_migration.md) — 架构与本地 API 契约
- [`docs/mcp.md`](docs/mcp.md) — MCP 工具与多轮标注参考
- [`docs/agent.md`](docs/agent.md) — 内置视觉助手配置、安全边界、API 与前端交互

## 已知限制

- API sidecar 仅监听 loopback；每次启动生成随机 token，前端经 Tauri `get_api_config` 获取动态端口与 token，`/api/health` 保持开放，CORS 仅允许 loopback/Tauri 来源。浏览器模式 `run-web.ps1` 默认无 token，除非手动设置 `LUMBARLABEL_API_TOKEN`。
- NSIS 安装包未做代码签名；目前仅验证 Windows x64
- PyInstaller onefile sidecar 首次启动解压约 2–3 秒（健康检查等待最长 25s）
- 盲测覆盖单模型/少量帧，不能外推跨对象准确率；多对象/多姿势评测仍待补充
- 撤销/重做历史保存在 API sidecar 内存（每对象最近 30 次修改），重启 sidecar 后清空；只能撤销通过 sidecar 执行的修改，外部 MCP 写入不进入撤销栈
- 跨平台 macOS/Linux 的 Tauri 构建与系统材质尚未实机验证
- 内置助手当前只支持 OpenAI 兼容接口；设置页保存的 API Key 存于本地配置文件（优先建议用环境变量），尚未接入系统凭据存储；运行记录/预览仅保存在 sidecar 内存中，重启后清空；切换 Base URL 时会清除旧 Key（重新输入后才能用于新端点）
