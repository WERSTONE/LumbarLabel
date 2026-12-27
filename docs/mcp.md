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
| `render_frame` | 渲染增强后的帧（自动反相+对比度增强+CLAHE可选+坐标网格），叠加已有标注和候选模板位置，支持 crop/zoom |
| `save_draft` | 把单个候选参数保存为**草稿**（`review_state="draft"`、`source="llm"`）；默认拒绝覆盖已确认记录 |
| `save_drafts` | 批量保存多个候选，一次事务只写一次 JSON；重复椎体/已确认冲突会报错；不自动确认 |
| `mark_missing` | 标记某椎体缺失/出视野（带原因与备注）；写入 `review_state="draft"`、`source="llm"`；默认拒绝覆盖已确认记录 |
| `track_from_previous` | 从最近的前/后已标注帧做局部相似变换跟踪，返回候选与 NCC 置信度（不写盘） |
| `get_qc_issues` | 扫描可疑标注 |

### render_frame 的候选参数

```json
{
  "vertebra": "L3",
  "cx": 262.6,
  "cy": 535.8,
  "lam": 0.351,
  "phi_deg": 11.6,
  "sign": -1,
  "template_version": 1
}
```

- 坐标是原图像素：x 向右，y 向下
- `lam` 相对模板的线性缩放；`phi_deg` 相对模板的旋转角
- `sign` 可选，默认使用模板方向；`template_version` / `template_source` 可选，默认当前激活模板
- `auto_crop=True` 只根据**候选**模板轮廓自动裁剪并放大（没有候选时才回退到已有标注）
- 无论是否裁剪/缩放，最终输出尺寸都被 `max_size` 上限限制
- 已确认标注为绿色实线，草稿为黄色虚线；缺失记录会写在图片顶部提示和返回元数据的 `missing` 字段中
- 返回 **图片 + JSON 元数据**（`path`、`view_bbox`、`scale`、`grid_step`、`crop_source` 等）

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

### B. 首次标注 / 跟踪失效（视觉从零估计）

1. `list_templates(subject)` 或 `get_frame_context(subject, series, frame)`，确认模板变体和图像大小
2. `render_frame(..., show_existing=False, grid=True)` 查看增强后的整帧
3. 对每个椎体给出一组初始 `(cx, cy, lam, phi_deg)`
4. `render_frame(..., candidates=[...], crop_bbox=[x0,y0,x1,y1], zoom=2~3, grid_step=25)` 查看局部放大叠加图
   或 `auto_crop=True` 自动裁剪
5. 根据叠加图迭代调整参数（通常 2–3 轮）
6. 对确认的椎体调用 `save_drafts(...)` / `save_draft(...)`
7. 无法看到的椎体调用 `mark_missing(...)`
8. 回到桌面端人工确认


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
