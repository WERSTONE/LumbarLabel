# LumbarLabel AI 助手（Agent）

AI 助手是可选的、任务型、**只生成草稿**的视觉标注助手。它复用 Rust core（`backend/crates/lumbarlabel-core` 的 `mcp_ops` 模块）的核心能力，在桌面端直接运行，不需要外部 MCP 客户端；外部 MCP 服务器（`lumbarlabel-mcp`）仍保留给高级用户。

## 定位与安全边界

- 仅由用户在检查器“AI 助手”页主动发起，不后台扫描，不自动确认。
- 所有写入为 `review_state="draft"`、`source="llm"`。
- 永不覆盖、删除或修改 confirmed 标注/缺失；遇到 confirmed 冲突时拒绝本次写入（整批不写），并在结果/警告中提示“已确认记录未覆盖”。
- 不覆盖已有非 LLM 人工草稿：单条报错；批量写入跳过人工草稿并记录 warning，其余候选继续写入（人工草稿仍可经人工确认流程处理）。
- 复核任务（`review`）只开放只读/渲染/候选工具，不开放写入工具。
- 盲标副本（`repeat`）作用域内只读写该 repeat，当前帧数据隐藏已有标注，渲染不叠加主标注；`annotate_*` 任务按盲标副本处理；repeat 下工具集移除 `get_qc_issues` 与 `track_from_previous`，预检/批量跟踪被拒绝，模板写操作在 UI 禁用。
- 单次运行的写入合并为一条撤销历史（label 形如 `Agent：L3 草稿` / `Agent：草稿`），可在结果卡片中一次撤销。
- 每个对象（按解析后的对象目录）同一时间只允许一个运行中的 AI 助手任务；根目录切换会取消运行中的任务，任务绑定启动时的数据根，不随根切换写到其他数据集。任务有最大步骤、模型超时和取消控制；取消会主动关闭进行中的 HTTP 连接/socket 并及时返回（ProviderError "已取消"）。任务快照提供显式 `step_limit_reached`，前端据此区分 `partial`（达到步骤上限）与正常完成。暂停是协作式的：`pause` 请求立即返回 `paused=true`，若 worker 仍在等待 provider 响应或执行当前步骤，则同时返回 `pause_pending=true`；worker 到达 `wait_while_paused` 边界并实际进入等待后 `pause_pending` 变为 `false`（并已有“已暂停”状态事件）。`resume` 或 `cancel` 会立即清除 `paused` 与 `pause_pending`。
- 终态任务（失败/取消/达到步骤上限）可在结果卡片中重试；`track_frames` 显示“继续剩余帧”，会跳过已记录帧；有结果草稿/缺失时可直接“前往待复核队列”。

## 支持的任务

| 任务值 | 前端名称 | 行为 |
| --- | --- | --- |
| `annotate_vertebra` | 标注 L1–S1 当前椎体 | 仅允许保存/标记当前椎体草稿 |
| `annotate_frame` | 标注当前帧 | 可保存/标记当前帧各椎体草稿；所需目标仅包含当前帧（盲标 repeat 下仅检查该 repeat 记录）尚未记录且有模板的椎体，全部已记录时直接跳过模型请求并完成 |
| `review` | 复核当前帧 | 只读检查当前帧标注、缺失与 QC（repeat 下不调用主标注 QC），返回简短中文要点 |
| `track_frames` | 批量跟踪后续帧 | 对当前帧之后的 1–10 帧逐帧生成初值草稿；只写各帧尚未记录的椎体，每帧需要视觉核对；可选 `frame_count`（默认 3，盲标 repeat 内禁用） |
| `adjust_annotation` | 微调选中的 AI 草稿 | 只对当前范围中已选中的 AI 草稿做局部平移/旋转/缩放/拟合；`instruction` 为自然语言描述；不改变层级、不触碰其他椎体，最多 8 步 |

标注任务优先使用确定性定位与只读验证工具：`locate_vertebrae`（确定性全局模板定位 + 整链偏移多假设锚定 + 链式约束；返回高精度候选链、置信度/分数、叠加预览 PNG，以及可选的 `level_anchor` / `offset_confidence` / `s1_classification` 元数据；只读，每任务至多 1 次）和 `render_bone_enhanced`（骨增强 + 脊柱带遮罩视图，压制软组织/背景、突出椎体与终板；坐标与原图 1:1；只读，每任务至多 1 次）。返回候选可直接传给 `render_vertebra(candidate=...)`、`save_draft`、`save_drafts`（额外的 `score/confidence/source/angle_deg` 等元数据会安全保留于预览/事件或被保存清理剥离，不会导致校验失败）。

仍保留只读备选/微调工具：`fit_template`（仅在预览明显偏差时在候选附近按轮廓/终板边缘自动拟合 `cx/cy/lam/phi_deg`，返回分数与 top 备选，不写盘）、`adjust_candidate`（小幅平移/缩放/旋转）、`track_from_previous`（仅主标注/非盲标可用，repeat 作用域自动隐藏；locate 缺失某层或失败时才作为备选补充）、`propose_chain_from_seed(s)`；`render_frame` 降级为仅需要全帧概览时的 fallback。`edge_score`、拟合分数与定位/跟踪置信度均不作为自动验收门槛，仍需渲染看图并人工复核。

`track_frames` 以当前帧之后的剩余帧为上限自动截断；每帧最多 5 个模型步骤，已有记录/缺失的椎体不会被改写；整批写入合并为一条撤销历史（`Agent：批量跟踪草稿`）。缺少可跟踪后续帧或处于盲标 repeat 时 API 返回 400。`annotate_frame` 也会排除当前作用域已有记录（measurement 或 missing，含 confirmed/draft）的椎体，只把尚未记录且有模板的节段作为必需目标；盲标 repeat 只读取 repeat 记录，不读取主标注。

## 工作流与观察护栏（Prompt 对齐契约）

System/Task Prompt 要求模型采用**精度优先、使用确定性定位**的流程（`ACCURACY-FIRST / USE DETERMINISTIC LOCALIZER`）：**`locate_vertebrae` → 查看叠加预览 → 视觉核对 → 必要时最小微调 → 立即写入**，避免凭感觉重写坐标或只观察不写入：

- 观察是昂贵的：渲染图片会自动进入模型上下文；同一工具 + 相同参数的紧邻重复调用会被运行时拒绝（返回中文错误，提示改走 `fit_template` / `render_vertebra` / `adjust_candidate` / 保存 / `mark_missing`）。模型遇到重复或超预算错误时应立即换动作，而不是重试相同调用。
- 先取上下文/模板（`get_frame_context` + `list_templates` 可并行），再调用 `locate_vertebrae`（通常一次，可省略参数返回所有检测层，或传 `vertebrae` 只请求目标/指定层级）获取确定性全局候选链与叠加预览；优先直接信任/复用返回的 `cx/cy/lam/phi_deg` 候选，不要凭感觉另造坐标或丢弃高质量候选重猜。随后查看叠加预览；覆盖目标且轮廓合理时，用 `render_vertebra(candidate=...)` 或 `render_bone_enhanced` 做一次视觉核对（低对比/终板看不清时用骨增强视图），仅在预览明显偏差时用 `fit_template` 拟合或 `adjust_candidate` 小幅修正，最后必须 `save_draft/save_drafts` 或 `mark_missing`。若 locate 缺失某层/警告低置信/轮廓明显不对，再回退到 `render_vertebra`/`fit_template` 或 `track_from_previous`（仅作备选）或 `mark_missing`。`render_frame` 仅作 fallback 全帧概览（最多一次，最好带 grid/candidates），之后用 `render_vertebra` 局部裁剪/放大/终板视图，不再反复全帧检查。
- 观察硬上限（每任务；`track_frames` 每帧独立计数）：

| 任务 | locate_vertebrae | render_bone_enhanced | render_frame | render_template | render_vertebra | render_grid + render_landmarks | fit_template | adjust_candidate |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `annotate_vertebra` | ≤1 | ≤1 | ≤1 | ≤1 | ≤3 | ≤1 | ≤2 | ≤2 |
| `annotate_frame` | ≤1 | ≤1 | ≤2 | ≤1 | ≤4 | ≤1 | ≤8（同椎体≤2） | ≤6 |
| `review` | ≤1 | ≤1（若暴露） | ≤1 | ≤1 | ≤2 | ≤1 | — | — |
| `track_frames`（每帧） | ≤1 | ≤1 | ≤1 | ≤1 | ≤2 | ≤1 | ≤4 | — |
| `adjust_annotation` | — | ≤1 | — | ≤1 | ≤2 | — | ≤2 | ≤2 |

- 单节段任务应在约 6–10 步内收敛；两次局部观察无改善必须决策（保存最佳候选或标记缺失），不能耗尽步数或只观察不写入。
- 候选质量：尊重 `locate_vertebrae` / `track_from_previous` / `propose_chain` 返回的 `trusted`、`low_confidence`、`untracked`、`conflict`、`conflict_vertebra`、`warnings`、`confidence`。若候选与当前帧已有测量（例如其他已确认椎体）显著重叠，会返回 `trusted=false`、`low_confidence=true`、`conflict="existing_measurement_overlap"`、`conflict_vertebra` 及 warnings；此类冲突候选**不可直接保存**，必须改为独立放置 + 拟合，或 `mark_missing` 并说明原因。`fit_template` 低分或备选冲突不是自动失败，但需要局部核对或标记缺失。
- `review` 只读：先取 context/QC（blind repeat 仅 context），仅在信息不足且暴露了渲染工具时允许一次 `render_frame`；若 `render_bone_enhanced` 可用可额外使用一次（只读、1:1 坐标、骨增强视图），随后给出 ≤5 条中文要点，不循环观察。
- 运行时另有 token 预算与错误熔断；Prompt 主动减少无效观察与重复调用，模型应尽早写入或标记缺失。

### 示例（标注任务精度流程）

1. `get_frame_context` + `list_templates`（可并行）：确认模板 variant、`source_image_size`、`initial_lam_hint`。
2. `locate_vertebrae`（可带 `{"vertebrae":["L3"]}` 或省略返回全链）：读取返回的 `candidates` 与叠加预览。
3. 预览合理：`render_vertebra({"vertebra":"L3","candidate":<候选>})` 或低对比时 `render_bone_enhanced({"spine_mask":true})` 核对一次。
4. 预览明显偏差：`fit_template({"vertebra":"L3","candidate":<候选>})`（≤2 次）→ 必要时 `adjust_candidate` 小幅修正。
5. 立即 `save_draft(<候选含 vertebra/cx/cy/lam/phi_deg>)` 或批量 `save_drafts({"candidates":[...]})`；不可标注的层用 `mark_missing`。

工具事件 `data` 会携带 `action`（`locate_vertebrae` → `locate`、`render_bone_enhanced` → `observe_bone`）、`candidates`（含 `angle_deg/sign/score/confidence/source` 等紧凑字段）、`preview_version`、`round`、`model_ms`、`tool_ms`、`status` 等字段，供时间线与幽灵图层使用。

## 选中标注微调（adjust_annotation）

- 入口：在画布/检查器选中一个 **AI 草稿** 标注后，标注旁出现浮动输入胶囊（不是侧边聊天栏）。输入自然语言描述（例如“往左偏了一些”“有点偏大”“再贴近终板一点”）并发送，Enter 提交、Esc 清空；confirmed / 人工草稿显示锁定提示，不可由 AI 覆盖。
- 描述通常是定性/相对判断，不要求用户输入像素或角度；Prompt 明确要求模型先看 `render_vertebra` 局部图，再选择小幅 `adjust_candidate(dx/dy/scale_factor/rotate_deg)` 或 `fit_template`，复核一次后 `save_draft` 写回该层 AI 草稿；不能改变层级标签、拓扑或其他椎体，最多 8 步。
- 允许工具仅限：`get_annotation_guide`、`get_frame_context`、`list_templates`、`render_template`、`render_bone_enhanced`、`render_vertebra`、`fit_template`、`adjust_candidate`、`save_draft`；仅允许写目标层，且启动与写入前都会再次校验目标仍是 AI 草稿。盲标 repeat 只读写 repeat 标注。
- 手动运行时写入合并为一条撤销历史（`Agent：调整 L3 草稿`），支持撤销恢复原几何；`adjust_candidate` / `fit_template` 事件保留 `before/transform/delta`。
- 画布反馈：活动 adjust 任务期间目标标注显示呼吸高亮/状态标签（`AI 调整中 · L3` / 暂停琥珀态 / 完成绿色闪示），并根据事件实时绘制调整后轮廓、before 轨迹与 200ms 平滑过渡；活动任务轮询间隔 350ms。`prefers-reduced-motion` 下关闭脉冲与过渡。
- 说明：S1 定位采用 L5 先验 + 组合轮廓/终板/前缘评分 + 几何先验分级（`high/auto_fill`、`medium/fill_with_review`、`low/default_missing_review`、`very_low/do_not_fill_missing`、`out_of_fov`）。低置信 S1 不自动补；`locate_vertebrae` 的 `warnings` 会包含层级/S1 风险，Prompt 禁止模型把 S1 放到最后一个可见腰椎或手工改层号。

## 配置

设置弹窗分“AI 助手 / 数据 / MCP 服务”三部分：启用开关、服务预设（自定义 / OpenAI / BigModel / DashScope / Ollama 本地）、Base URL、模型、最大步骤、API Key、测试连接、测试图像与工具（`/api/agent/test_capabilities` 用合成图 + tool calling 验证）、数据目录（可复制，更改立即生效并记住，未保存的 AI 设置不会丢失）、MCP stdio 启动命令（可复制）与版本。切换预设或修改 Base URL 会清空 Key 输入并提示重新输入；修改 Base URL 保存且不提供新 Key 时后端自动清除旧 Key；测试覆盖到不同服务地址时不会回退使用旧 Key；清除 Key 需二次确认，provider 错误信息会脱敏 Key/Bearer。

也可用环境变量（优先级高于界面配置）：

> 环境变量 `LUMBARLABEL_AGENT_BASE_URL` 与配置文件中的 Base URL 不同时，不会复用文件里保存的 API Key；需同时提供 `LUMBARLABEL_AGENT_API_KEY`。

| 变量 | 作用 |
| --- | --- |
| `LUMBARLABEL_AGENT_ENABLED` | 覆盖启用状态（`1/0`） |
| `LUMBARLABEL_AGENT_BASE_URL` | OpenAI 兼容 Base URL（如 `https://api.openai.com/v1`、`https://opencode.ai/inference/go/openai/v1` 或本地 `http://127.0.0.1:11434/v1`） |
| `LUMBARLABEL_AGENT_MODEL` | 支持图像输入的模型名 |
| `LUMBARLABEL_AGENT_API_KEY` | API Key；设置后界面显示由环境变量提供，日志/接口不回显 |
| `LUMBARLABEL_AGENT_MAX_STEPS` | 最大模型轮次（2–40，默认 24） |
| `LUMBARLABEL_AGENT_TIMEOUT_S` | 单次模型请求超时（10–300s，默认 90） |
| `LUMBARLABEL_CONFIG_DIR` | 配置目录（Windows 默认 `%APPDATA%\LumbarLabel`；Linux 默认 `$XDG_CONFIG_HOME/lumbarlabel` 或 `~/.config/lumbarlabel`） |

界面保存的配置写入 `<配置目录>/agent.json`（Unix 下尽量 `0600`）；API Key 不通过任何接口返回，只显示 `has_api_key` / `key_source`。旧版 `~/.lumbarlabel` 目录不再读取，也不做迁移；升级后需重新配置 AI 助手。生产环境更建议用环境变量提供 Key；后续可接入系统凭据存储。

当前只实现 OpenAI 兼容 Chat Completions（tool calling + `image_url` data URL），支持 OpenAI 兼容网关、Ollama/vLLM/LM Studio 等本地服务；Anthropic/Responses API 等协议暂未适配。设置中的“OpenCode Go”预设使用 `https://opencode.ai/inference/go/openai/v1`，后端会在请求中自动附带 `x-opencode-session` 路由头；请选择 OpenCode Go 中标记为 OpenAI Completions 且支持图片输入的模型（如 `deepseek-v4.1-flash`、`glm-5.4`、`kimi-k3`），不要选 Anthropic/Responses 类模型。内置“测试图像与工具”可验证视觉与工具调用能力。

## HTTP API（loopback + 现有 token 鉴权）

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/agent/config` | 返回 `enabled/configured/provider/base_url/model/has_api_key/key_source/max_steps/timeout_s`，不含密钥 |
| POST | `/api/agent/config` | 更新启用、Base URL、模型、Key（`clear_api_key` 清除）、最大步骤/超时；base_url 变更且未提供新 Key 时自动清除已存 Key |
| POST | `/api/agent/test` | 用当前/覆盖的 Base URL、模型、Key 请求 `/models` 验证连接；覆盖的 Base URL 与已存服务地址不同时绝不使用已存 Key；错误脱敏 |
| POST | `/api/agent/test_capabilities` | 用合成图 + tool calling 检查视觉/工具能力；Key/服务地址规则同上且错误脱敏 |
| GET | `/api/agent/track_preflight?subject=&series=&frame=&frame_count=` | 批量跟踪目标预检（目标帧/待标注/跳过原因）；`repeat` 非空返回 400 |
| GET | `/api/agent/jobs?subject=&limit=` | 某对象最近任务（内存中保留最近 24 个） |
| POST | `/api/agent/jobs` | 创建任务：`subject/series/frame/task/vertebra?/instruction?/repeat?/frame_count?`；`adjust_annotation` 需 `vertebra` 与 `instruction`（≤500 字符） |
| GET | `/api/agent/jobs/<id>?after=` | 轮询任务状态、事件序、结果、预览版本；含 `step_limit_reached`、`paused`、`pause_pending`；工具事件含结构化 `data`（动作、几何变换、预览版本、冲突、1-based 模型轮次 `round`）与 `updated_seq`；状态事件不带 `data` |
| POST | `/api/agent/jobs/<id>/cancel` | 请求取消，关闭进行中的 provider HTTP 连接；已完成写入仍可撤销 |
| POST | `/api/agent/jobs/<id>/pause` | 请求在下一个模型/工具边界暂停（当前步骤结束后停住），返回含 `paused=true` 的快照；尚未停稳时 `pause_pending=true`（queued 任务在 worker 实际进入暂停边界前同样为 true），worker 进入等待后变 false；人工操作不受阻塞 |
| POST | `/api/agent/jobs/<id>/resume` | 继续已暂停任务，返回 `paused=false`、`pause_pending=false` 快照 |
| POST | `/api/agent/jobs/<id>/retry` | 重试终态任务，创建新任务并记录 `retry_of`；运行中返回 409；`track_frames` 会跳过已记录帧 |
| GET | `/api/agent/jobs/<id>/preview` | 最近一次渲染预览 PNG；`?v=<version>` 可取保留的最近 32 个历史快照（供过程时间线缩略图），更早版本返回 404 |

任务状态为内存态，重启 sidecar 后清空；预览图只保存在内存中，不写入数据目录。导出摘要与导出 ZIP 只扫描主标注，不统计 AI 助手运行记录。

## 前端交互

- 右侧检查器顶部切换“标注 / AI 助手”；AI 助手运行中切换页签仍显示状态点。
- AI 助手页：模型与“仅草稿/只读”状态、任务下拉、开始/暂停/继续/接管/停止、过程时间线（每步工具动作、变换摘要、渲染缩略图、冲突/错误提示，可点击回放/上一步/下一步/实时）、最新渲染预览、结果条目（点击定位到对应帧/椎体）、警告、撤销本次运行；最近运行 ≥1 条即显示，按当前对象+repeat 作用域隔离，区分完成/达到上限(partial)/失败/取消，轮询失败可重试/停止。切换对象或盲标时，运行中的任务不会丢失：若任务属于其他范围，面板显示“其他范围任务运行中”并可直接停止。
- 过程可视化与人工优先：主画布以只读幽灵层显示当前步骤的候选/拟合变换（紫色虚线，含移动轨迹）和已保存 AI 草稿（琥珀虚线），不参与点选/拖拽；用户正在编辑的椎体自动隐藏对应幽灵，人工操作始终优先。面板提供“显示 AI 过程”“跟随 AI”（默认关闭，避免抢视图）；运行中画布顶部显示 AI 状态条，可查看目标帧或一键接管（停止 AI 并切到人工标注）。Agent 仍只写 LLM 草稿，冲突在时间线中标出且不覆盖人工草稿/已确认记录。
- 结果按草稿/缺失/提示计数；定位会跳到对应帧、盲标作用域和椎体并切回标注页。终态结果卡片提供“重试任务/继续剩余帧”和“前往待复核队列（N）”。
- 任务下拉含“批量跟踪后续帧”与帧数选择（1/3/5/10 帧）；盲标副本内该任务自动隐藏。开始前调用 `/api/agent/track_preflight` 显示目标帧数、待标注数、跳过数（悬停查看每帧待标注/跳过原因）；全部目标无待标注时禁用开始；批量结果按帧分组（帧头显示草稿/缺失计数或跳过），时间线事件带帧名标注；若查看的是其他对象任务会显示对象与帧标识。
- 真实模型验证：使用桌面端 AI 助手页的“测试连接 / 测试图像与工具”（`/api/agent/test`、`/api/agent/test_capabilities`，使用合成图且不接触真实对象）。
- 任务/目标选择：任务下拉带简短说明（单椎体/当前帧/批量跟踪/只读复核）；单椎体任务提供 L1–S1 目标选择器（跟随工具栏或手动固定、状态点与状态卡、confirmed/人工草稿/无模板/全部已记录禁用原因、盲标隔离）；`标注当前帧` 在全部已记录时禁用并提示无待标注节段；只读复核按钮明确标注“只读，不保存草稿”。
- 任务卡/结果：撤销本次运行后隐藏过期计数与结果并显示“已撤销”，重做/新任务恢复同步；警告中文化（`low_confidence`、缺层、S1 未补出等）；locate 时间线展示各候选置信度条，多候选时画布定位标签精简；支持 ARIA 说明、键盘操作与 reduced-motion。
- 选中标注浮动胶囊与 adjust 高亮见上文“选中标注微调”；活动任务状态可在画布、胶囊与 LiveBar 同时看到。
