# LumbarLabel 交接提示词

## 项目现状（交接时点：main / dd36adb）

LumbarLabel 是腰椎侧位 X 线模板标注与 LLM 多轮辅助标注工具。当前主程序已经完成从
PySide6 到 **Tauri v2 + React/TypeScript + Python API sidecar** 的迁移，旧 Qt 界面已退役
（代码保留在 git 历史和 `ui/qt-polish-experiment` 分支），不再是运行入口或回退方案。

- Python 环境由 **uv** 管理（`.python-version`、`uv.lock`、`.venv`），不使用 conda。
- Python 核心：`src/lumbarlabel/core/`（几何、模型、Store、Session、导出、QC、跟踪、盲测、
  MCP ops），不依赖 Qt。
- API sidecar：`src/lumbarlabel/api/server.py`，标准库 HTTP，绑定 `127.0.0.1`。
- 前端：`frontend/`，React 19 + TypeScript + Vite，macOS 风格深色界面。
- Tauri 外壳：`src-tauri/`，启动并清理 sidecar；每次启动生成随机 token、选择空闲 loopback
  端口，通过 `get_api_config` 把 `{api_base, token}` 给前端；不会复用未知服务。
- 打包：`scripts/build_sidecar.ps1` 用 PyInstaller 构建独立 `lumbarlabel-api.exe`；
  Tauri NSIS 安装包内置 sidecar，已验证无仓库 Python 可启动：
  `src-tauri\target\release\bundle\nsis\LumbarLabel_0.1.0_x64-setup.exe`。
- 安全：除 `/api/health` 外都需要 token（`X-LumbarLabel-Token` 或 `?token=`）；
  CORS 仅允许 loopback/Tauri 来源；confirmed 保护、MCP 只写 draft、盲测防泄漏保持不变。

### 已实现功能

- 对象/序列/帧浏览、状态（未标注/部分/草稿/已确认）、搜索/虚拟化侧栏。
- 增强显示、缩放/平移/适合窗口、轮廓/质心/方向/读数叠加。
- 模板创建/编辑/删除：多边形绘制、顶点拖动、Alt 插入/删除、上终板两端点选弧、短/长弧、
  反转、多模板变体选择。
- 标注放置/移动/旋转/缩放；标准参数及 bbox/quad/endplate_points 解析。
- 完整缺失、仅方向缺失、原因/备注/清除恢复；草稿/确认/删除；confirmed 保护。
- 批量应用、沿用上一帧（含盲标副本内的 repeat 支持）、动作分支 CRUD、QC 列表、
  CSV/LabelMe/分支 ZIP 导出。
- 盲标副本：创建/切换、当前帧对比、全对象重复性汇总。
- MCP：21 个工具（帧上下文、模板、渲染/网格/端点工作台、候选 sweep、链式初值、草稿保存等）。
- 多轮提示词 guide、解剖示例、盲测对照报告；当前评测报告保留在
  `scripts/llm_visual_multiturn_eval_report.md`，数据在 `scripts/llm_visual_multiturn_eval_results.json`。

### 已安装工具链（当前 Windows 机器）

- Rust stable 1.101.0（rustup，`~/.cargo/bin` 在用户 PATH）
- Visual Studio Build Tools 2022（MSVC x64 + Windows SDK 10.0.26100）
- WebView2 Runtime 159
- Node 24 / npm 11；`frontend` 含 `@tauri-apps/cli` 2.13.1
- uv 0.11.21；`.venv` 为 uv 管理的 Python 3.11.15（numpy、Pillow、mcp、pytest、PyInstaller）

### 常用命令

```powershell
uv sync --dev
uv run pytest -q
npm --prefix frontend run build
npm --prefix frontend run test

# 浏览器模式（API + 构建后的前端，默认 127.0.0.1:8765）
.\run-web.ps1

# Tauri 开发模式
.\run-tauri.ps1

# 重新打包（顺序不能反）
.\scripts\build_sidecar.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

## 当前验证状态

- Python：115 passed
- 前端：47 passed + build 通过
- `cargo check` 通过
- Windows NSIS 安装包与内置 sidecar 已实际构建、安装、启动验证
- 已验证：占用 8765 时自动选择 8766、内置 sidecar 启动、`/api/health` 200、
  无 token 请求返回 401、Tauri 前端通过 `get_api_config` 正常加载 `0001` 数据

## 后续需要做的事情（按必要性，不要擅自扩大范围）

1. **发布前检查**
   - 如需对外分发：配置 Windows 代码签名证书并签 NSIS 安装包；当前安装包未签名。
   - 如需 macOS/Linux：另行构建对应平台 sidecar 与 Tauri 包并实机验证；当前只验证 Windows x64。
   - 推送后在 GitHub Actions 实际观察 `.github/workflows/ci.yml` 的 python/frontend/tauri-check
     三个 job 是否通过，必要时修正 runner 环境问题。
2. **按需处理真实使用反馈**
   - 当前数据目录默认 `D:/lumber/data/raw`，跨机器需设置 `LUMBARLABEL_DATA_ROOT` 或启动参数。
   - 若用户反馈具体 UI/交互问题，再针对性修复；不要做未被要求的重构。
3. **可选的后续功能（仅在用户明确要求时做）**
   - 确定性局部模板候选、端点吸附/切片配准；多对象/多姿态 LLM 评测。
   - 更多 Qt 时代便利功能（洋葱皮、参考线吸附、拖入目录、完整撤销历史等）——**当前未要求，默认不做**。
   - 代码体量较大的模块拆分（`api/server.py`、`useAppState.ts`、`Canvas.tsx`）和 lint/type-check 配置。

## 工作约束（务必保留）

- 不要重新引入 PySide6/Qt 或 conda；Python 一律使用 `uv`/`.venv`。
- 不要在真实数据根目录 `D:/lumber/data/raw` 上保存/修改/确认标注；需要写入测试时复制到临时
  clean subject（只复制图像与 `.annos/templates.json`，不含 `.annotations/frames`）。
- 盲测/评测前不得读取参考 GT；先锁定预测 JSON 和图，再解封参考。
- 保留安全边界：MCP/API 写入只能生成 draft；confirmed 保护；盲测 `show_existing=false` /
  `include_annotations=false`；API 仅 loopback、token 鉴权、CORS 白名单。
- 不提交任何真实患者数据或临时截图/验证目录；改完跑测试并清理临时进程（尤其 8765/8766 端口）。
- 前端修改前先读 `C:/Users/35297/.agents/skills/apple-design-skill/SKILL.md`，保持简洁 macOS 风格。

## 给下一位 Agent 的启动提示词

```text
你在 D:/lumberlabel 继续维护 LumbarLabel（main 分支，当前最新提交 dd36adb）。
先读 README.md、docs/tauri_setup.md、docs/tauri_migration.md、docs/mcp.md，并检查 git status。
项目已完成 Tauri v2 + React/TS + Python API sidecar 迁移；PySide6/Qt 已退役，不要重新引入。
Python 用 uv/.venv；运行/打包用 run-web.ps1、run-tauri.ps1、scripts/build_sidecar.ps1。
先运行 uv run pytest -q 和 npm --prefix frontend run test / build 确认基线。

当前目标是按用户实际提出的需求做小而准确的维护，不要实现未要求的功能：
- 仅修复用户明确反馈的问题或发布必需项（签名、平台构建、CI 实跑验证等）。
- 保留现有安全语义：confirmed 保护、MCP 只写 draft、盲测隔离、API loopback + token 鉴权、
  CORS 白名单、依赖 uv、不读取真实标注做写入测试。
- 改前端前读 apple-design-skill（C:/Users/35297/.agents/skills/apple-design-skill/SKILL.md），
  保持简洁的 macOS 原生风格和现有设计系统，不做无依据的视觉重构。
- 任何会写盘/构建的操作结束后检查并清理 lumbarlabel-api/lumbarlabel 临时进程与临时文件；
  不要提交真实数据、临时截图或把 sidecar 构建物纳入 git。
- 完成后报告：修改内容、测试/构建结果、仍未验证的边界；如未完成，明确下一步。
```
