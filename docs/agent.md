# LumbarLabel 内置视觉助手（Agent）

内置助手是可选的、任务型、**只生成草稿**的视觉标注助手。它复用 `core/mcp_ops.py` 的核心能力，在桌面端直接运行，不需要外部 MCP 客户端；外部 MCP 服务器仍保留给高级用户。

## 定位与安全边界

- 仅由用户在检查器“助手”页主动发起，不后台扫描，不自动确认。
- 所有写入为 `review_state="draft"`、`source="llm"`。
- 永不覆盖、删除或修改 confirmed 标注/缺失；冲突时返回错误并跳过，结果中提示“已确认记录未覆盖”。
- 不覆盖已有非 LLM 人工草稿：单条报错、批量跳过并记录 warning（仍可经用户人工确认流程处理）。
- 复核任务（`review`）只开放只读/渲染/候选工具，不开放写入工具。
- 盲标副本（`repeat`）作用域内只读写该 repeat，上下文隐藏已有标注，渲染不叠加主标注；`annotate_*` 任务按盲测处理；repeat 下工具集移除 `get_qc_issues` 与 `track_from_previous`，预检/批量跟踪被拒绝，模板写操作在 UI 禁用。
- 单次运行的写入合并为一条撤销历史（label 形如 `Agent：L3 草稿` / `Agent：草稿`），可在结果卡片中一次撤销。
- 每个对象同一时间只允许一个运行中的助手任务；任务有最大步骤、模型超时和取消控制；取消可中断进行中的 provider HTTP 请求。任务快照提供显式 `step_limit_reached`，前端据此区分 `partial`（达到步骤上限）与正常完成。

## 支持的任务

| 任务值 | 前端名称 | 行为 |
| --- | --- | --- |
| `annotate_vertebra` | 标注 L1–S1 当前椎体 | 仅允许保存/标记当前椎体草稿 |
| `annotate_frame` | 标注当前帧 | 可保存/标记当前帧各椎体草稿 |
| `review` | 复核当前帧 | 只读检查当前帧标注、缺失与 QC（repeat 下不调用主标注 QC），返回简短中文要点 |
| `track_frames` | 批量跟踪后续帧 | 对当前帧之后的 1–10 帧逐帧生成初值草稿；只写各帧尚未记录的椎体，每帧需要视觉核对；可选 `frame_count`（默认 3，盲标 repeat 内禁用） |

标注任务可选使用只读初值工具：`track_from_previous`（仅主标注/非盲标可用，repeat 作用域自动隐藏）和 `propose_chain_from_seed(s)`；`edge_score` 与跟踪置信度均不作为自动验收门槛，仍需视觉复核。

`track_frames` 以当前帧之后的剩余帧为上限自动截断；每帧最多 5 个模型步骤，已有记录/缺失的椎体不会被改写；整批写入合并为一条撤销历史（`Agent：批量跟踪草稿`）。缺少可跟踪后续帧或处于盲标 repeat 时 API 返回 400。

## 配置

界面入口：标题栏设置齿轮（或 `Ctrl/⌘ + ,`）→ 助手 → 服务预设 / Base URL / 模型 / API Key / 最大步骤 / 启用开关，可测试连接与“测试图像与工具”。切换预设或修改 Base URL 会清空输入框并提示重新输入 Key；修改 Base URL 保存且不提供新 Key 时后端自动清除旧 Key，测试覆盖到不同端点时不会回退使用旧 Key；清除 Key 需二次确认。provider 返回的错误字符串会脱敏 Key/Bearer。

也可用环境变量（优先级高于界面配置）：

| 变量 | 作用 |
| --- | --- |
| `LUMBARLABEL_AGENT_ENABLED` | 覆盖启用状态（`1/0`） |
| `LUMBARLABEL_AGENT_BASE_URL` | OpenAI 兼容 Base URL（如 `https://api.openai.com/v1` 或本地 `http://127.0.0.1:11434/v1`） |
| `LUMBARLABEL_AGENT_MODEL` | 支持图像输入的模型名 |
| `LUMBARLABEL_AGENT_API_KEY` | API Key；设置后界面显示由环境变量提供，日志/接口不回显 |
| `LUMBARLABEL_AGENT_MAX_STEPS` | 最大模型轮次（2–40，默认 12） |
| `LUMBARLABEL_AGENT_TIMEOUT_S` | 单次模型请求超时（10–300s，默认 90） |
| `LUMBARLABEL_CONFIG_DIR` | 配置目录（默认 `~/.lumbarlabel`） |

界面保存的配置写入 `<配置目录>/agent.json`（尽量 `0600`）；API Key 不通过任何接口返回，只显示 `has_api_key` / `key_source`。生产环境更建议用环境变量提供 Key；后续可接入系统凭据存储。

当前只实现 OpenAI 兼容 Chat Completions（tool calling + `image_url` data URL），支持 OpenAI 兼容网关、Ollama/vLLM/LM Studio 等本地端点；Anthropic 等协议暂未适配。

## HTTP API（loopback + 现有 token 鉴权）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/agent/config` | 返回 `enabled/configured/provider/base_url/model/has_api_key/key_source/max_steps/timeout_s`，不含密钥 |
| POST | `/api/agent/config` | 更新启用、Base URL、模型、Key（`clear_api_key` 清除）、最大步骤；base_url 变更且未提供新 Key 时自动清除已存 Key |
| POST | `/api/agent/test` | 用当前/覆盖的 Base URL、模型、Key 请求 `/models` 验证连接；覆盖的 Base URL 与已存端点不同时绝不使用已存 Key；错误脱敏 |
| POST | `/api/agent/test_capabilities` | 用合成图 + tool calling 检查视觉/工具能力；Key/端点规则同上且错误脱敏 |
| GET | `/api/agent/jobs?subject=&limit=` | 某对象最近任务（内存中保留最近 24 个） |
| POST | `/api/agent/jobs` | 创建任务：`subject/series/frame/task/vertebra?/repeat?/frame_count?` |
| GET | `/api/agent/jobs/<id>?after=` | 轮询任务状态、事件序、结果、预览版本；含 `step_limit_reached` |
| POST | `/api/agent/jobs/<id>/cancel` | 请求取消；已完成写入仍可撤销 |
| GET | `/api/agent/jobs/<id>/preview` | 最近一次渲染预览 PNG |

任务状态为内存态，重启 sidecar 后清空；预览图只保存在内存中，不写入数据根目录。导出摘要与导出 ZIP 只扫描主标注，不统计助手运行记录。

## 前端交互

- 右侧检查器顶部切换“标注 / 助手”；助手运行中切换页签仍显示状态点。
- 助手页：模型与“仅草稿/只读”状态、任务下拉、开始/停止、时间线步骤、最新渲染预览、结果条目（点击定位到对应帧/椎体）、警告、撤销本次运行；最近运行 ≥1 条即显示，按当前对象+repeat 作用域隔离，区分完成/达到上限(partial)/失败/取消，连续重复事件折叠，轮询失败可重试/停止。
- 结果按草稿/缺失/提示计数；定位会跳到对应帧、盲标作用域和椎体并切回标注页。
- 任务下拉含“批量跟踪后续帧”与帧数选择（1/3/5/10 帧）；盲标副本内该任务自动隐藏。开始前调用 `/api/agent/track_preflight` 显示目标帧数、待标注数、跳过数（悬停查看每帧待标注/跳过原因）；全部目标无待标注时禁用开始；批量结果按帧分组（帧头显示草稿/缺失计数或跳过），时间线事件带帧名标注；若查看的是其他对象任务会显示对象与帧标识。
- 真实模型验证脚本：`uv run python scripts/validate_agent_real.py`（合成临时数据，默认依次执行 review、annotate_vertebra、track_frames 并检查安全断言；需通过设置或环境变量配置真实端点/模型/密钥）。

## 真实模型验证记录

- 已用真实 OpenAI 兼容视觉模型（`glm-4.6v-flash`，BigModel 端点，密钥仅通过环境变量传入，未写入仓库）对临时合成对象实测：
  `uv run python scripts/validate_agent_real.py --base-url https://open.bigmodel.cn/api/paas/v4 --model glm-4.6v-flash --frames 2`
- 结果：`review` 只读完成且无写入；`annotate_vertebra` 保存 1 条 L2 草稿；`track_frames` 2 帧保存 R02/R03 各 L1、L2 共 4 条草稿；所有草稿 `review_state=draft` / `source=llm`；R01 confirmed 锚点未变；批量跟踪仅作用于后续帧；`history_recorded=true` 且整批可撤销。
- 免费/轻量视觉模型仍可能在只读复核中多轮调用读工具或被限流；验证脚本内置任务重试和间隔参数，生产建议使用稳定的支持 tool calling 的视觉模型端点。
- 设置弹窗分“助手 / 数据”：启用开关、服务预设（自定义/OpenAI/BigModel/DashScope/Ollama 本地）、Base URL、模型、最大步骤、API Key、测试连接、测试图像与工具（`/api/agent/test_capabilities` 用小型合成图验证视觉 + tool calling）、数据目录与版本。
