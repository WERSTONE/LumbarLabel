# LumbarLabel MCP Server

把 LumbarLabel 的模板/标注能力暴露给支持 MCP 的 LLM 客户端（Claude Desktop、Cursor、各种 Agent 等），让模型可以通过“看图 → 提出参数 → 看叠加图 → 微调 → 保存草稿”的视觉闭环直接参与标注。

## 安装

MCP 是可选依赖：

```bat
D:\Anaconda3\envs\lumbarlabel\python.exe -m pip install -e ".[mcp]"
```

桌面端依赖（Pillow）已加入基础依赖。

## 启动

```bat
set PYTHONPATH=D:\lumberlabel\src
set LUMBARLABEL_DATA_ROOT=D:\lumber\data\raw
D:\Anaconda3\envs\lumbarlabel\python.exe -m lumbarlabel.mcp_server
```

默认使用 **stdio** 传输，只在本机进程间通信，不开放端口。

客户端配置示例（路径按实际修改）：

```json
{
  "mcpServers": {
    "lumbarlabel": {
      "command": "D:\\Anaconda3\\envs\\lumbarlabel\\python.exe",
      "args": ["-m", "lumbarlabel.mcp_server"],
      "env": {
        "PYTHONPATH": "D:\\lumberlabel\\src",
        "LUMBARLABEL_DATA_ROOT": "D:\\lumber\\data\\raw"
      }
    }
  }
}
```

`subject` 可以传对象名（如 `0001`，从 `LUMBARLABEL_DATA_ROOT` 下解析），也可以传位于该根目录内的绝对路径。默认**不允许访问根目录外的路径**；如确需访问其他目录，可显式设置环境变量 `LUMBARLABEL_ALLOW_ANY_PATH=1`。

## 工具列表

| 工具 | 作用 |
|---|---|
| `list_subjects` | 列出数据根目录下的对象 |
| `list_series` | 列出对象的序列（高剂量/低剂量/其他） |
| `list_frames` | 分页列出帧及完成状态，可按 status 过滤 |
| `list_templates` | 列出某椎体的全部模板变体（版本、来源、角度、面积、质心、bbox） |
| `get_frame_context` | 当前帧尺寸、已有标注/缺失、全部模板摘要、之前最近若干已标注帧 |
| `render_template` | 渲染单个模板轮廓预览 |
| `render_frame` | 渲染增强后的帧（自动反相+对比度增强+CLAHE可选+坐标网格），叠加已有标注和候选模板位置，支持 crop/zoom、bbox/quad/endplate_points 自动反推参数 |
| `render_vertebra` | **单椎体视觉工作台**：左侧模板轮廓预览，右侧局部高倍裁剪（候选轮廓 25% padding）+ 候选/质心/方向箭头/原图坐标网格 + 当前参数与已有标注状态；返回单张合成图 + 元数据 |
| `adjust_candidate` | 对标准候选做相对微调：`dx/dy/scale_factor/rotate_deg`，返回调整后的候选与 deltas（不写盘） |
| `get_annotation_guide` | 返回完整可读的视觉标注 system prompt/checklist（纯文本），任何客户端可主动获取 |
| `save_draft` | 把单个候选保存为**草稿**（`review_state="draft"`、`source="llm"`）；支持标准参数、`bbox`、`quad` 或 `endplate_points`（四选一）；默认拒绝覆盖已确认记录 |
| `save_drafts` | 批量保存多个候选，一次事务只写一次 JSON；每个候选同样支持标准参数/bbox/quad/endplate_points；重复椎体/已确认冲突会报错；不自动确认 |
| `mark_missing` | 标记某椎体缺失/出视野（带原因与备注）；写入 `review_state="draft"`、`source="llm"`；默认拒绝覆盖已确认记录 |
| `track_from_previous` | 从最近的前/后已标注帧做局部相似变换跟踪，返回候选与 NCC 置信度（不写盘） |
| `get_qc_issues` | 扫描可疑标注 |

### 候选参数（标准参数 / bbox / quad / endplate_points 四选一）

标准参数：

```json
{
  "vertebra": "L3",
  "cx": 300.0,
  "cy": 520.0,
  "lam": 0.42,
  "phi_deg": 12.5,
  "sign": -1,
  "template_version": 1
}
```

视觉地标/框（适合 VLM 直接框选，不需要心算 cx/cy/lam/phi）：

```json
{
  "vertebra": "L3",
  "bbox": [220, 470, 360, 590],
  "endplate_angle_deg": 12.5,
  "sign": -1,
  "template_version": 1
}
```

bbox 自动反推公式（`candidate_from_bbox` / `_resolve_candidate` 统一实现）：

- `cx = (x0 + x1) / 2`，`cy = (y0 + y1) / 2`
- `phi_deg = wrap_deg(endplate_angle_deg - template.endplate.angle_deg)`；省略 `endplate_angle_deg` 时 `phi_deg = 0`
- 将模板轮廓绕自身质心旋转 `phi_deg` 后取轴对齐外接框宽高 `(tw, th)`，目标框宽高 `w = x1 - x0, h = y1 - y0`，
  按最小二乘拟合 `lam = (w*tw + h*th) / (tw**2 + th**2)`，并统一钳位到 `[0.15, 8.0]`
- `bbox` 需要 4 个有限数且 `x1 > x0, y1 > y0`；不要和 `cx/cy/lam/phi_deg` 混在同一个候选里
- 解析后的 `cx/cy/lam/phi_deg` 与输入 `bbox`、`input_mode`、`lam_clamped` 会回显在
  `render_frame` 的 `meta["candidates"]`、`save_drafts` 的 `results[*]` 与 `render_vertebra` 的 `meta["candidate"]` 中；
  渲染与保存均使用解析后的最终参数

quad 候选：`{"vertebra":"L3","quad":[[x,y],[x,y],[x,y],[x,y]],"endplate_angle_deg":12.5}`，四角顺序
`[上-前, 上-后, 下-后, 下-前]`；由上下边估计终板方向，端板对齐框拟合 `lam`。

上终板两端点候选（角度/尺度精修推荐）：
`{"vertebra":"L3","endplate_points":[[x1,y1],[x2,y2]],"template_version":1,"template_source":"高剂量X线/R01.jpg"}`。
两点是目标椎体**上终板可见的左右两端点**（顺序可反）。服务端用模板 endplate 弧端点弦长比求 `lam`、
直线角差求 `phi_deg`，并按模板质心相对弦中点的偏移反推 `cx/cy`。`render_vertebra(..., focus_endplate=True, grid_step=10)`
会用橙色上终板线 + A/B 端点放大检查。不要在同一候选里混用标准参数与 bbox/quad/endplate_points；
`save_draft` 与 `save_drafts` 均支持以上四种模式。

通用说明：

- 坐标是原图像素：x 向右，y 向下；角度单位为度
- `lam` 相对模板的线性缩放；`phi_deg` 相对模板的旋转角；目标终板角 = `wrap(template.angle_deg + phi_deg)`
- `sign` 可选，默认使用模板方向；`template_version` / `template_source` 可选，默认当前激活模板
- 已有标注：confirmed 绿色实线，draft 黄色虚线，候选为彩色实线；缺失记录写在图片顶部 notes 与返回元数据 `missing`
- `auto_crop=True` 只根据**候选**模板轮廓自动裁剪并放大（没有候选时才回退到已有标注）
- 无论是否裁剪/缩放，最终输出尺寸都被 `max_size` 上限限制
- 返回 **图片 + JSON 元数据**（`path`、`view_bbox`、`scale`、`grid_step`、`crop_source`、`candidates` 等）

### adjust_candidate 相对微调

```json
adjust_candidate(
  candidate={"vertebra": "L3", "cx": 300.0, "cy": 520.0, "lam": 0.42, "phi_deg": 12.5},
  dx=4, dy=-2, scale_factor=1.03, rotate_deg=-2
)
```

- `cx += dx`、`cy += dy`、`lam = clip(lam * scale_factor, 0.15, 8.0)`、`phi_deg = wrap_deg(phi_deg + rotate_deg)`
- 保留 `template_version` / `template_source` / `sign`，不写盘
- 返回调整后的标准候选 + `deltas`（包含前后值、实际缩放、`phi_delta_effective`、`lam_clamped`）

### render_vertebra 单椎体视觉工作台

```json
render_vertebra(
  subject="S01", series="低剂量X线序列", frame="f0100.jpg", vertebra="L3",
  candidate={"bbox": [220, 470, 360, 590], "endplate_angle_deg": 12.5},
  zoom=3, grid_step=25, show_existing=True
)
```

- 适合 VLM 精调：左侧模板轮廓预览（版本/角度/面积），右侧该椎体局部高倍裁剪 + 候选轮廓/质心/方向箭头/原图坐标网格
- 裁剪框基于候选轮廓外接框四周各加 25% padding（钳位到图像边界）
- 顶部/图内文字显示当前 `cx/cy/lam/phi`、计算终板角/面积、模板信息与已有标注状态
- 返回单张合成图（最大边不超过 1200px）+ 元数据：`path`、`view_bbox`、`candidate`（解析后的最终参数与 bbox）、`template`、`existing`、`overlays` 等
- 不传 `candidate` 时会尝试使用该椎体已有标注的 transform 作为起点；两者都没有则报错

## 推荐视觉标注流程

### A. 已有附近标注帧（推荐，最快）

1. `get_frame_context(subject, series, frame)` 看当前帧和附近已标注帧
2. 调用 `track_from_previous(subject, series, frame)`
   - 自动找最近的前/后已标注帧
   - 逐帧链式跟踪得到候选 `(cx,cy,lam,phi_deg)` 和 NCC 置信度
   - 不会写盘
3. `render_frame(..., candidates=tracked.candidates, auto_crop=True, grid=True)` 查看候选叠加图
4. 让 LLM 重点检查 `low_confidence` 或视觉上偏离的椎体，单独调整参数并重新渲染
5. 对整组候选调用 `save_drafts(subject, series, frame, candidates=[...])`
6. 回到桌面端人工确认（草稿 -> confirmed）

### B. 首次标注 / 跟踪失效 / 需要 VLM 直接视觉标注（多轮闭环）

1. `get_annotation_guide()` + `get_frame_context(..., include_annotations=False/True 按是否盲测)` +
   `list_templates` / `render_template` / `render_template_atlas`：确认图像尺寸、模板变体和 version/source。
2. **先层级、后轮廓**：`render_frame(..., grid=True)` 看整帧增强图（低剂量可对比 temporal_window 8 与 0/3–5，
   denoise 开关）；用 `render_landmarks` 画 S1/L5/L4/L3/L2/L1 候选中心，确认 S1→L5 相邻、五节完整、无 T12/L1 错位、
   中心沿弯曲链；再逐点核对标记确实落在椎体主体内。层级不清时不要保存精修轮廓。
3. **给每节初值**：用 `bbox` / `quad` / `endplate_points` 或粗略 `cx/cy/lam/phi_deg`；有可靠种子时可用
   `propose_chain_from_seed(s)` 生成粗链作参照。整帧用 `render_frame(candidates=..., auto_crop=True)`，
   局部用 `render_vertebra(..., zoom=3, grid_step=10–25)` 单椎体工作台（必要时 `focus_endplate=True`）。
4. **逐轮观察→微调→重渲染**：每次依据最新渲染图指出具体可见差异，再用
   `adjust_candidate(candidate, dx=..., dy=..., scale_factor=..., rotate_deg=...)` 做小幅调整，或修正
   bbox/quad/endplate_points；**每轮必须重新 render 并重新看图**。`render_candidate_sweep` 只用于生成假设，
   `edge_score` 区分度弱，二者都不能单独充当自动验收。
5. **停止 / 继续 / 弃权**：有明确可描述的误差且下一小步能改善时继续；连续两轮无改善应重查层级/模板/可见性；
   轮廓贴合主体四周皮质、质心在主体内、相邻顺序/间距/曲率合理、终板方向合理且看过最新图后，
   调用 `save_draft` / `save_drafts` 保存 **draft**（始终由桌面端人工确认）。
   确实出视野/遮挡/模糊/终板不可见/模板失败时用 `mark_missing(reason=...)`；证据不足时报告 unsure/needs_review，
   不要把 6 节强行补齐。
6. 回到桌面端人工确认（F5 刷新外部写入）。

### 使用 `track_from_previous` 时

- 读取返回的 `trusted` / `low_confidence` / `untracked` / `warnings`
- `low_confidence=true` 或 `trusted=false` 只是提示，必须视觉核对/调整后才能保存
- `untracked` 中的椎体不能直接保存，必须视觉标注或换锚点帧重试
- 即使 `trusted=true`，保存前也要 render 看图核对

## 推荐的 System Prompt 示例（可直接复制给 Claude / GPT / Qwen-VL 等）

```text
你是 LumbarLabel 的视觉标注助手，通过 MCP 工具在腰椎 X 光片上标注椎体轮廓，并只写入 draft 供人工确认。

几何语义：
- 原图像素坐标（x 右、y 下），角度单位度；p' = (cx, cy) + lam * R(phi_deg) * (p - template.centroid)。
- cx/cy 是模板质心落点（目标椎体主体中心）；lam 是相对所选模板的线性缩放；phi_deg 是相对模板基础角的旋转。
- 目标绝对终板角 = wrap(template.endplate.angle_deg + phi_deg)；sign 只控制方向箭头，不改变轮廓/终板角。
- 多模板变体必须显式 template_version + template_source；不要跨模板复用 lam 或照搬 atlas 源图坐标/角度。

候选与微调：
- 候选四选一：标准参数 {vertebra,cx,cy,lam,phi_deg}；bbox:[x0,y0,x1,y1]；
  quad:[[x,y]×4]（顺序上-前、上-后、下-后、下-前）；endplate_points:[[x1,y1],[x2,y2]]（上终板两端点）。
  不要混用；单条 save_draft 与批量 save_drafts 均支持这四种模式。
- 先查看最新渲染图，再用 adjust_candidate(candidate, dx, dy, scale_factor, rotate_deg) 做小幅相对微调并重新渲染。

多轮工作流程：
1. 先调用 get_annotation_guide() 阅读分椎体解剖示例；get_frame_context()/list_templates/render_template 确认模板。
2. 先从 S1 向上建立 L5…L1 层级与弯曲脊柱曲线，用 render_frame + render_landmarks 验证（T12 不是 L1）；
   再给每节初值，用 render_vertebra 查看单椎体高倍工作台。
3. 每轮只根据最新图中具体可见证据小幅调整（平移/旋转/缩放或端点），随后重新渲染同一椎体并对照。
   render_candidate_sweep 只是假设对比，edge_score 只是弱诊断，不能当作自动验收。
4. 通过标准：轮廓完整贴合椎体主体四周皮质（不含椎间盘/椎间孔/后方附件/软组织），质心在主体内，
   相邻节段大小/间距/顺序/弯曲链合理，终板方向与可见皮质一致，模板版本正确，且确实看过最新渲染图。
   满足后 save_draft/save_drafts 保存草稿。继续多轮直到满足；若两轮同向调整无改善则停止重查。
5. 看不清/遮挡/模糊/终板不可见/模板失败时 mark_missing 并给出原因；证据不足时报告 unsure，不要猜测补齐。
6. 盲测时 include_annotations=False 且 show_existing=False；不要读取 GT/标注文件。
7. 除非用户明确要求，不要传 overwrite_confirmed=True；永远不自动确认。
```

`mcp_server.py` 里的 `instructions` 与 `get_annotation_guide` 使用同一套流程；后者包含完整分椎体教学示例和逐轮检查清单。


## 跟踪可靠性与分段策略（实测结论）

在真实 `0001` 低剂量 300 帧序列上从 `f0233` 人工标注出发做全序列链式跟踪评测（脚本 `scripts/tracker_full_bench.py`）：

- 向前 `f0234..f0270` 左右总体稳定；约 `f0272` 后开始出现累计尺度漂移
- 向后 `f0232..f0170` 左右基本稳定；约 `f0167` 后尺度开始漂移，`f0149` 之后加速，`f0134..f0001` 已明显错乱
- **NCC 高不代表正确**：漂移后局部 NCC 仍可能 0.97–0.99（会锁到背景/软组织纹理）
- `edge_score` 在该低剂量数据上整体偏低且与正确性相关性弱，不能单独做质量门禁

`track_from_previous` 现内置安全守卫：

- 每次相邻帧跟踪检查中心步长、尺度步长、旋转步长以及相对锚点的累计尺度漂移
- 超出阈值立即中止该椎体链并记入 `untracked`（附 `tracking anomaly at fXXXX` 原因），不会把明显失控的候选当正常结果返回
- 每个候选返回 `confidence`、`min_confidence`、`mean_confidence`、`max_step_*`、`lam_drift_ratio`、`low_confidence`、`trusted`、`anchor_is_draft`
- 多椎体候选会做 bbox 重叠几何检查，严重重叠会降低 `trusted` 并在 `warnings` 中说明
- 优先使用 `confirmed` 锚点；只有 draft 锚点时 `anchor_is_draft=True`、`trusted=False`

实践建议：

1. 每 20–30 帧确认一次关键帧作为新锚点（或运动方向切换/姿态分支点）
2. 调用 `track_from_previous` 后先看 `untracked` / `warnings` / `trusted`，只对可信候选 `render_frame(auto_crop=True)` 抽查
3. 长序列跨越大运动时必须分段重锚，不要依赖一条跨全序列的链式跟踪

## 关于视觉模型的说明

- 宿主 LLM 必须支持图像输入；纯文本模型无法利用返回的图片，只能拿到 JSON 元数据
- 工具返回的 MCP 图片内容会被客户端转成多模态输入；如果客户端不支持展示工具图片，仍可从元数据里的 `path` 打开本地渲染 PNG
- 所有写操作只写草稿，沿用 `Session` 的事务/备份/回滚逻辑；不会自动确认标注
- 缺失记录也支持草稿/确认状态；只有 `review_state="confirmed"` 的缺失/测量才算人工确认，AI 写入的缺失记录也必须人工确认
- 默认拒绝静默覆盖已确认的人工标注；只有显式传 `overwrite_confirmed=True` 才会覆盖
- 模板选择同时支持 `template_version` 和 `template_source`；模板版本在同一椎体内全局递增且唯一

## 候选输入：标准参数 / bbox / quad / endplate_points

- 标准参数：`{vertebra, cx, cy, lam, phi_deg, sign?, template_version?, template_source?}`；也可用 `endplate_angle_deg` 代替 `phi_deg`（二者不能同时给）。
- bbox：`{vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?, ...}`，按旋转模板外接框最小二乘求 `lam`。**注意：省略 `endplate_angle_deg` 时会默认 `phi_deg=0`（沿用模板基础角）；需要按当前帧终板旋转时必须显式给出 `endplate_angle_deg`，或改用 `quad`/`endplate_points`。**
- quad：`{vertebra, quad:[[x,y],[x,y],[x,y],[x,y]], endplate_angle_deg?, ...}`，四角顺序 `[上-前, 上-后, 下-后, 下-前]`；由上下边估计终板方向、按端板对齐框求 `lam`。
- endplate_points：`{vertebra, endplate_points:[[x1,y1],[x2,y2]], template_version?, template_source?}`，上终板两端点反推 `lam/phi/cx/cy`。
- 同一候选只能选一种模式；同一椎体存在多模板变体时必须显式提供 `template_version` + `template_source`，否则报错并列出可用变体。
- 模板预览/渲染元数据会返回完整模板信息（面积、线性尺寸、源图尺寸、source_image、坐标参考系）；模板 centroid/bbox 是**源图坐标系**，不能直接当目标帧 cx/cy。
- 单条 `save_draft` 与批量 `save_drafts` schema 已统一支持以上四种候选模式；`endplate_angle_deg` 是绝对角，`phi_deg` 是相对模板角。

## 盲测基线（改进工具前）

独立视觉模型在看不到人工标注的前提下，仅靠增强渲染图和 3 轮视觉迭代标注 `f0233` L1–L5，随后与人工参考对比：

- 质心误差 mean 28.47 px / max 46.50 px
- 角度误差 mean abs 15.26° / max 23.35°
- λ 误差 mean 5.29% / max 11.8%
- IoU mean 0.438 / min 0.232
- `edge_score` 参考均值 0.0660、预测均值 0.0668，几乎无区分度

主要限制来自：无 bbox/quad 反推、参数随模板变体尺度变化（L3 active v3 与 v1 相差约 10 倍）、整帧/多候选标签遮挡、没有单椎体工作台、`phi_deg` 是相对角且未在图上说明、缺少验收 checklist。这些已在本轮工具中改进，完整报告见 `scripts/llm_visual_blind_eval.md`。

## 由粗到细网格定位法（推荐用于直接视觉标注）

1. `render_grid(subject, series, frame, rows=4, cols=4)`：整帧增强图 + 标有 `A1..` 的格子，元数据 `cells` 给出每格原图 bbox。
2. 选包含目标椎体的格子，调用 `render_grid(bbox=cells[id].bbox, rows=4, cols=4)` 放大。
3. 重复 2–4 级，直到 1–2 个格子（原图约 20–40 px）包住椎体/角点。
4. 根据格子边界上的原图坐标刻度/格子 bbox 读出四角坐标（约 ±2–5 px），组成送 `quad`（顺序：上-前、上-后、下-后、下-前）。
5. 把 `quad + template_version + template_source` 传给 `render_vertebra` 检查，用 `adjust_candidate(dx, dy, scale_factor, rotate_deg)` 微调并重新渲染。
6. 仍看不清就继续细化网格或换裁剪，不要硬保存。

## 盲测/盲标与去噪

- 盲测时请传 `get_frame_context(..., include_annotations=False)`，并调用 `render_frame(..., show_existing=False)` / `render_vertebra(..., show_existing=False)`；此时已有标注、缺失记录、状态与最近标注帧都会被隐藏，`render_vertebra` 不再回退使用已有标注。
- 低剂量放大后噪声明显，可给 `render_grid` / `render_frame` / `render_vertebra` 传 `denoise=True`（高斯平滑 + 温和锐化），在精调时对比原始与去噪视图。
- `render_grid` 返回格子集合 `cells`，可用选中格子的 `bbox` 递归调用 `render_grid` 放大；每级格子边界带原图坐标刻度。

## 模板解剖参考图

`render_template_atlas(subject, template_version=1)` 将所选模板轮廓叠加到其源图（如高剂量 R01）上，显示 L1–S1 的形状、角度与相对顺序；仅读取模板、不读帧标注，盲标时也安全。可用于帮助模型判断椎体层级和形状/角度参考。

## 解剖与分椎体教学示例（非单帧答案）

- 椎体主体是前方较大矩形/梯形骨块，由上/下终板和前后骨皮质围成；椎间盘是相邻终板之间的暗带；后方附件（椎弓根、关节突、椎板、棘突）与暗椭圆椎间孔在主体后方；肋骨/膈肌影在上腰段重叠；软组织/肠气不是皮质。模板只包主体，不包椎间盘、椎间孔或后方附件。
- **必须从骶骨/S1 开始向上计数**：S1（融合/三角形骶骨）→ 正上方 L5 → L4 → L3 → L2 → L1；不要从顶部肋骨/T12 向下数，T12 常带肋骨，最易造成整链错一节。画面最下方可见骨块可能是骶骨而非 L5。
- 相邻椎体大小相近，质心沿弯曲的腰椎链排列（不是竖直直线）；每个椎体的绝对终板角不同并随姿势改变。不要硬编码固定角度、像素坐标或形状比例；具体帧需用整帧概览 + 单椎体工作台观察。
- 分椎体要点（完整教学例与合成 bbox/端点示例见 `get_annotation_guide()`）：
  - S1：骶骨/骶骨岬锚点，常模糊；不可辨时按证据标 missing 或仅作锚点，不伪造轮廓。
  - L5：紧邻 S1 上方、常楔形、近髂嵴；确认 L5 下方是 S1 而非把骶骨当 L5。
  - L4/L3：中腰段主体较大、近矩形，适合作为可靠种子；仍要核对四周皮质与弯曲链。
  - L2：上腰段过渡区，注意肋骨/膈肌重叠与相邻椎间隙。
  - L1：最易与 T12 混淆且常受肺底/肋骨遮挡；先确认 L1 与 L2 相邻并排除 T12；看不清时换视图、局部放大或弃权，不强行给高置信坐标。
- `render_template_atlas(subject, template_version=1)` 可看模板源图上的 L1–S1 形状/顺序，仅作形态参考，禁止照搬坐标/lam/角度。
- 层级校验用 `render_landmarks` 画 S1/L5..L1 中心点，但该工具只画点、只校验输入顺序，不证明点落在正确椎体上；必须继续用 render_frame/render_vertebra 对主体皮质逐点核对。

## 低剂量多帧时域平均

`render_grid` / `render_frame` / `render_vertebra` 新增 `temporal_window` 参数：对低剂量序列默认自动使用 `temporal_window=8`（取目标帧前后各 8 帧，经 ECC/相位相关对齐后平均；只使用图像，不读取任何标注，因此盲测安全）。结果带缓存，首帧稍慢但后续快。运动较快时可用 3–5，查看原始帧可传 0；同时可用 `denoise=True/False` 对比。

## 单椎体种子推导全链初始位置

`propose_chain_from_seed(subject, series, frame, vertebra, candidate=...)`：如果某个椎体（例如 L3）已有较可靠候选，可利用模板 atlas 中同一源图上的相对位置，经该候选的相似变换推导其余椎体的粗略初始位置（保持脊柱曲度/间距，只读模板不读帧标注，盲测安全）。目标帧屈曲时各节段旋转/尺度仍与源图不同，必须逐个渲染核对调整，不能直接当真值。

## 多种子链式初值与角度/尺度候选拼图

- `propose_chain_from_seed`：一个可靠椎体按模板 atlas 相对几何生成整链粗位置。
- `propose_chain_from_seeds`：2 个以上可靠椎体（如 L3+L4）拟合相似变换，并用种子 phi 线性外推各节段角度趋势（都只读模板、盲测安全）。任何链式结果都必须逐个渲染核对调整。
- `render_candidate_sweep`：对同一候选按 `angle_offsets` 与 `scale_factors` 生成同裁剪的 contact sheet，每个 tile 标注 `angle/lam/dphi/scale` 并返回对应 `candidate`；模型选最佳 tile 后继续用 `adjust_candidate` 微调。适合解决逐节终板倾角和 λ 估计不确定问题。

## 上终板两端点输入（推荐用于角度/尺度精修）

当直接猜 `phi_deg/lam` 不准时，用候选：
```json
{"vertebra":"L3","endplate_points":[[x1,y1],[x2,y2]],"template_version":1,"template_source":"高剂量X线/R01.jpg"}
```
两点是目标椎体**上终板可见的左右两端点**（顺序不限）。服务端会从模板 endplate 弧端点弦计算 `lam`、直线角差计算 `phi_deg`，并反推 `cx/cy`；`render_vertebra(..., candidate=..., focus_endplate=True, grid_step=10)` 会把上终板用橙色粗线 + A/B 标出并放大该区域，便于检查端点是否踩在终板两端。角度语义：`angle_deg` 是终板直线绝对倾角，`phi_deg` 是相对模板角度，`sign` 仅控制方向箭头、不改变倾角。

## 层级锚点校验 `render_landmarks`

在标上终板端点之前，先用 `render_landmarks(subject, series, frame, landmarks=[{"label":"S1","x":..,"y":..}, {"label":"L5",...}, ...])` 把判定的 S1/L5/L4/L3/L2/L1 中心点画在时域平均增强图上，确认 S1 在 L5 下方、L5 紧邻 S1、无漏椎/多椎（尤其不要把 T12 当 L1），再进入网格/上终板端点标注。该工具盲测安全（只画输入点，不读帧标注）；它只验证顺序与计数，不验证点是否位于正确椎体主体内，仍需局部高倍图核对。


## 多轮提示词对照实验（本轮）

固定模型 `gpt-6-astra`、模板 v1/R01、输入帧与评估口径，对比原 guide 与当前精简多轮 guide；输出先锁定再解封参考。完整方法与结果见 `scripts/llm_visual_multiturn_eval_report.md`，锁定后的逐项指标 JSON 见 `scripts/llm_visual_multiturn_eval_results.json`。复现脚本：`scripts/llm_visual_multiturn_eval.py`（`run` 阶段只读干净副本且不接触 GT，`evaluate` 阶段才读取参考）。本轮实验显示提示词改进可改善层级锚定与 S1 弃权，但尚未稳定改善视觉落盘精度；bbox 默认 `phi_deg=0` 是已观察到的高风险接口行为。
