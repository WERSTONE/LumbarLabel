# LumbarLabel 交接提示词

## 项目现状（交接时点：`main` 分支，最新提交以 `git log -1` 为准）

LumbarLabel 是面向腰椎侧位 X 线片的模板化标注、人工复核与多模态 LLM 辅助标注工具。当前主程序已经完成从 PySide6 到 **Tauri v2 + React/TypeScript + Python API sidecar** 的迁移，旧 Qt 界面已退役（保留在 git 历史），不是运行入口或回退方案。

- Python 环境由 **uv** 管理（`.python-version`、`uv.lock`、`.venv`），不要使用 conda。
- Python 核心：`src/lumbarlabel/core/`（几何、模型、Store、Session、导出、QC、跟踪、盲测、MCP ops），不依赖 Qt。
- API sidecar：`src/lumbarlabel/api/server.py`，标准库 HTTP，仅绑定 `127.0.0.1`，每请求短生命周期 `Session`。
- 前端：`frontend/`，React 19 + TypeScript + Vite，macOS 原生风格深色界面，遵循 `apple-design-skill`。
- Tauri 外壳：`src-tauri/`，启动/清理 sidecar，每次启动生成随机 64-hex token、选择空闲 loopback 端口，经 `get_api_config` 返回 `{api_base, token}`；不复用未知服务。
- 打包：`scripts/build_sidecar.ps1` 用 PyInstaller 构建独立 `lumbarlabel-api.exe`；`tauri build --bundles nsis` 生成 NSIS 安装包。

### 已完成功能

- 对象 / 序列（高剂量、低剂量、其他）/ 帧浏览与状态（未标注、部分、草稿、已确认）；搜索、未完成筛选、AI 草稿筛选、AI 标记与计数。
- 增强显示、缩放/平移/适合窗口/1:1、反色、十字线、标签密度、低剂量图像处理预设（增强、去噪、时域 3/8 帧、原图）。
- 模板创建/编辑/删除：多边形轮廓、顶点拖动、Alt 插入/删除、上终板两端点定向、短/长弧切换、反转、多来源模板变体选择。
- 标注放置/移动/旋转/缩放；标准参数及 `bbox` / `quad` / `endplate_points` 解析；边缘贴合建议（只读提示，需按 A/点击应用，不自动保存）。
- 完整缺失、仅方向缺失、原因/备注、恢复；草稿/确认流程；confirmed 保护（覆盖和删除都需要显式 `overwrite_confirmed`）。
- 批量应用（当前椎体或全部已有模板，单条历史可一次撤销）、沿用上一帧（锚点插值）、动作分支管理、QC 可疑帧检查。
- 导出 CSV / LabelMe / 动作分支 / ZIP；导出前摘要显示帧状态、confirmed/draft/AI 草稿计数并提示未确认记录；支持仅导出已确认记录。
- 盲标/重复性：副本创建/切换/删除（整对象所有帧）、当前帧对比、全对象重复性汇总；`/api/frames`、`/api/context`（含洋葱皮上一帧）、写入/读取均按 repeat 作用域隔离，不混入主标注。
- 洋葱皮（上一帧轮廓，同 repeat 作用域）、胶片折叠记忆、快捷键帮助。
- 当前会话撤销/重做：覆盖帧标注保存/确认/删除、缺失、批量应用、沿用、模板保存/删除/选择、分支、盲标副本删除；每对象内存保留最近 30 次。
- MCP：21 个工具（帧上下文、模板/渲染/网格/端点工作台、候选 sweep/链式初值/跟踪、草稿保存等），所有 LLM 写入仅 draft，不自动确认；盲测防泄漏。
- 内置视觉助手：检查器“标注 / 助手”切换；当前椎体标注、当前帧标注、当前帧只读复核、批量跟踪后续帧（1/3/5/10 帧，逐帧视觉核对、只写 pending、整批分组撤销、repeat 禁用、启动前 target/pending/skip 预检）；可选只读初值（track_from_previous / propose_chain_from_seed(s)）；OpenAI 兼容端点；设置弹窗（服务预设、启用/Base URL/模型/最大步骤/API Key/测试连接/图像与工具能力测试/数据目录/版本）；时间线、渲染预览、结果定位、最近运行、单次运行分组撤销；盲标 repeat 隔离与 reviewer 只读工具白名单。
- 审核与导出：待复核队列（AI/人工/缺失筛选、跳转、接受/拒绝）；盲标切换对象/序列确认；QC 按序列/类型筛选；仅导出已确认记录；确认整帧摘要对话框。
- 设置弹窗：标题栏齿轮或 `Ctrl/⌘ + ,` 打开；标签/图像处理等显示偏好持久化到 localStorage。
- 多轮提示词 guide、解剖示例、盲测对照报告在 `scripts/llm_visual_multiturn_eval_report.md` 与 `scripts/llm_visual_multiturn_eval_results.json`。

### 本轮审计修复（fix/audit-findings）
- confirmed 保护：measurements/save、missing、missing/clear 任何覆盖/修改/删除 confirmed 都要求显式 `overwrite_confirmed`，前端确认/反转/缺失/清除有二次确认；缺失支持草稿/确认双路径。
- 盲标隔离：复核队列支持全局/序列/分页/repeat；QC 支持 series/repeat/total/truncated；盲标导出入口禁用；Agent/MCP repeat 工具集与 get_qc_issues/track 限制；盲标模板写操作禁用；对象级 `/api/repeats` 与跨帧副本对比。
- 数据安全：API Key 错误脱敏、base_url 变更清旧 Key、测试覆盖端点不回退旧 Key；undo/redo 外部修改 409；batch/carry 写入锁；Agent 不覆盖人工 draft；Agent 可中断 HTTP 取消；job 显式 `step_limit_reached`。
- 体验与导出：待复核队列角标/分页/筛选/拒绝确认；QC 列名/本地化/说明去重；导出 summary.json、LabelMe 相对路径、frame_index 回退、格式区分文件名与成功提示；Modal+Dropdown Esc 分层、F1 开关、Toast portal、重复性/模板/助手设置交互与 Apple 风格细节。
- 结构：后端 API/agent/mcp 模块化，前端 styles/hooks/types/Canvas 模块化；详细契约见 docs/tauri_migration.md、docs/mcp.md、docs/agent.md。

### 最近验证状态

- Python：**163 passed**（`uv run pytest -q -o addopts=""`）
- 前端：**95 passed / 12 个测试文件**（`npm --prefix frontend run test`），`npm --prefix frontend run build` 通过
- 浏览器实测（合成临时数据，1280×800）：盲标队列/QC 作用域与按副本写入、盲标导出/模板写保护、对象级跨帧副本列表、缺失草稿/确认与覆盖弹窗、Modal 中 Dropdown Esc 分层、设置预设清 Key 提示、全局复核队列与角标、QC 列名/参考、导出按钮与摘要；1024×640 无横向溢出。
- sidecar：已用当前源码重新执行 `scripts/build_sidecar.ps1`（PyInstaller `--onefile`，约 27.4 MB），构建脚本自带临时 loopback 启动与 `/api/health` 200 验证通过
- 安装包：已用当前源码重新执行 `tauri build --bundles nsis`，重新生成 `src-tauri/target/release/bundle/nsis/LumbarLabel_0.1.0_x64-setup.exe`（约 28.5 MiB）与 release 可执行文件；release 可执行文件启动内置 sidecar 验证通过（`127.0.0.1:8765`，`/api/health` 200 / 当前版本 `{ok, version, data_root}`），未在本轮执行 NSIS 静默安装/卸载
- 安装包仍未做 Authenticode 代码签名；macOS/Linux 未实机验证
- 内置助手当前仅 OpenAI 兼容协议；API Key 默认存本地配置文件（建议用环境变量），尚未接入系统凭据存储；任务/预览/最近运行仅存 sidecar 内存；真实模型验证已用 `glm-4.6v-flash`（BigModel 端点）在临时合成数据上实跑通过（review 只读、L2 草稿、2 帧批量跟踪 4 条草稿、安全断言全部通过）；验证脚本 `scripts/validate_agent_real.py` 支持重试/间隔/帧数。

### 常用命令

```powershell
uv sync --dev
uv run pytest -q -o addopts=""
npm --prefix frontend run test
npm --prefix frontend run build

# 浏览器模式（API + 构建后的前端，默认 127.0.0.1:8765）
.\run-web.ps1

# Tauri 开发模式
.\run-tauri.ps1

# 重新打包（顺序不能反；cargo 需在 PATH，如 $HOME/.cargo/bin）
.\scripts\build_sidecar.ps1
cd src-tauri
..\frontend\node_modules\.bin\tauri.cmd build --bundles nsis
```

## 工作约束（务必保留）

- 不要重新引入 PySide6/Qt 或 conda；Python 一律使用 `uv`/`.venv`。
- 不要在真实数据根目录 `D:/lumber/data/raw` 上保存/修改/确认标注；写入测试/截图使用临时合成 clean subject（只复制/生成图像与 `.annos/templates.json` 风格数据，不接触真实患者数据）。
- 盲测/评测前不得读取参考 GT；先锁定预测 JSON 和图，再解封参考。
- 保留安全边界：MCP/API 写入只能生成 draft；confirmed 保护；盲测用显式 `repeat` / `include_annotations=false` / `show_existing=false` 隔离；复核队列/QC/Agent/MCP repeat 与导出均不得泄漏主标注（盲标导出入口禁用）；API 仅 loopback、token 鉴权、CORS 白名单；导出摘要不统计 repeat；外部修改撤销/重做返回 409。
- 不提交真实数据、临时截图、测试目录或 sidecar 构建物到 git（`src-tauri/bin` 已忽略）。
- 改前端前读 `C:/Users/35297/.agents/skills/apple-design-skill/SKILL.md`，保持简洁 macOS 原生风格和现有设计系统；Dropdown 需同时检查闭合和展开态。
- 任何写盘/构建/启动服务后检查并清理 `lumbarlabel-api` / `python` / `lumbarlabel` 临时进程、端口与临时目录。
- 撤销/重做是 sidecar 进程内内存栈，不持久化，不包含外部 MCP 写入；不要把此语义改成静默持久化或绕过 confirmed 保护。
- 子 agent 工具由宿主注入：若当前线程暴露 `mcp__t3-code__delegate_task` 等 T3 委托工具，用于并行前后端/测试/打包子任务；若未暴露，不要查找仓库脚本，可由主 agent 直接完成，或使用宿主提供的本地只读子进程评审。子 agent 不应在共享工作区并发写同一文件。

## 后续展望（按建议优先级）

1. **内置助手下一阶段**
   - 用更强/稳定的真实模型复验 `scripts/validate_agent_real.py`，并继续校准免费模型在只读复核中的步数循环与多帧限流问题；
   - 系统凭据存储（Windows Credential Manager / macOS Keychain）与 Anthropic/本地端点适配；
   - provenance 持久化（provider/model/tool steps/显示配置/人工修正差异）与真实模型压测。
2. **发布与交付**
   - 配置 Windows 代码签名证书并签 NSIS 安装包；补一次真实静默安装→启动→卸载回归。
   - 推送后在 CI 实跑验证 `.github/workflows/ci.yml` 的 Python/frontend/Tauri-check；确认跨平台 runner 所需 Rust/PyInstaller/WebView2 条件。
   - 如需 macOS/Linux：分别构建对应平台 sidecar 与 Tauri 包并实机验证。
3. **标注质量与算法**
   - 确定性局部模板 top-k 候选生成、端点梯度吸附/局部配准、多候选评分与脊柱曲线一致性约束；LLM 只做候选选择/异常复核，人工最终确认。
   - 建立多对象、多姿势、多清晰度双人参考基准，按 L1–L5/S1 分层报告质心/角度/IoU/λ/弃权率/人工修正幅度；`edge_score` 和贴合建议阈值需在该基准上校准，不能作为自动验收门槛。
4. **审核与协作工作流**
   - 在现有分页/筛选/角标基础上评估批量接受/拒绝与跨对象状态视图；可选 provenance 记录（模型/客户端标识、工具版本、初始/最终候选、显示配置、人工修改差异）。
   - 批量缺失（本帧多椎体一次标记）与更细的画布显示过滤。
5. **导出与数据质控**
   - 重复性结果/QC 报告进入导出包，或提供对象级汇总报表；在现有 summary.json 基础上扩展报告字段。
6. **性能与 UI 打磨**
   - 大序列帧草稿/AI 计数缓存与状态增量更新，避免每次改动重读大量 JSON。
   - 窄屏（1024×640）与 Tauri WebView2 视觉回归；可收起侧栏/检查器、聚焦选中椎体、更多可访问性（截图需使用临时合成数据）。
   - 撤销栈可考虑按操作组持久化（需明确版本/清理策略），但不改变 draft/confirmed 安全边界。

## 给下一位 Agent 的启动提示词

```text
你在 D:/lumberlabel 继续维护 LumbarLabel（main 分支，当前最新提交见 git log -1）。
先读 README.md、docs/tauri_setup.md、docs/tauri_migration.md、docs/mcp.md、docs/handoff_prompt.md，并检查 git status。
项目已完成 Tauri v2 + React/TS + Python API sidecar 迁移；PySide6/Qt 已退役，不要重新引入。
Python 用 uv/.venv；运行/打包用 run-web.ps1、run-tauri.ps1、scripts/build_sidecar.ps1；
先运行 uv run pytest -q -o addopts=""、npm --prefix frontend run test、npm --prefix frontend run build 确认基线。
当前验证基线：163 Python / 95 frontend；sidecar 与 NSIS 安装包此前已构建验证（本轮代码修改后未重新打包发布）。

当前目标：按用户明确需求做小而准确的维护，只修复用户反馈的问题或发布必需项，不实现未要求的重构。
保留安全语义：confirmed 保护（保存/更新/删除/清除的任何覆盖都必须显式 overwrite_confirmed，404/409 映射中文）、MCP/Agent 写入只生成 draft、
盲测隔离（frames/context/洋葱皮/写入/复核队列/QC/导出/Agent/MCP repeat 严格隔离，不读取或修改主标注）、API loopback + token 鉴权、
CORS 白名单、uv 依赖、不读取真实标注做写入测试、导出摘要不含 repeat、外部修改撤销/重做返回 409。
改前端前读 C:/Users/35297/.agents/skills/apple-design-skill/SKILL.md，保持简洁 macOS 风格；
Dropdown 变更必须检查闭合与展开态。任何写盘/构建操作后清理 lumbarlabel-api/python/lumbarlabel
临时进程、端口与临时目录；不要提交真实数据、临时截图或 sidecar 构建物。
若当前线程有 mcp__t3-code__delegate_task 可并行分派前后端/测试/打包；没有则不要查仓库脚本，由主 agent 直接完成。

近期已完成（可参考，不要无意回退）：
- 撤销/重做（各对象最近 30 次 sidecar 内存历史，含帧/模板/分支/盲标删除）
- 低剂量图像预设（增强/去噪/时域 3/8 帧/原图）、胶片折叠记忆
- 盲标副本删除、AI 草稿筛选与计数、洋葱皮、只读边缘贴合建议（A 应用）、导出前摘要、
  批量应用全部已有模板（单次撤销）
- 发布前需按顺序重跑 build_sidecar.ps1 与 tauri build，并检查安装包产物。

后续优先级：完成发布必需项（代码签名/CI 实跑/跨平台验证）；随后按需推进 LLM 候选生成与
多对象基准、复核队列/provenance、confirmed-only 导出、性能与窄屏视觉回归。
完成后报告：修改内容、测试/构建结果、未验证的边界；如未完成，明确下一步。
```
