# LumbarLabel MCP Server

把 LumbarLabel 的模板/标注能力暴露给支持 MCP 的 LLM 客户端（Claude Desktop、Cursor、其他 Agent），让模型通过“看图 → 提出候选 → 看叠加图 → 微调 → 保存草稿”的视觉闭环参与标注。默认 **stdio** 传输，只在本机进程间通信，不开放端口。

## 安装与启动

### 应用内配置向导（推荐）

在桌面应用“设置 → MCP 服务”中点击“配置向导”，选择 Claude Desktop / Cursor / VS Code / 通用 JSON：

- 可直接复制或下载对应客户端的 JSON 配置；仅写入 `LUMBARLABEL_DATA_ROOT` 与可选 `LUMBARLABEL_CONFIG_DIR`，不包含任何 API Key 或 token。客户端重启/重新加载后生效。
- MCP server 为 Rust 独立二进制 `lumbarlabel-mcp(.exe)`，源码位于 `backend/crates/lumbarlabel-mcp`。桌面安装包会携带与 API sidecar 同目录的该程序；从仓库直接运行 debug API 时，也会识别同目录的 `backend/target/debug/lumbarlabel-mcp(.exe)`。若找不到该二进制，请先用 Cargo 构建（见下），或使用 `LUMBARLABEL_MCP_COMMAND`。
- 可用环境变量 `LUMBARLABEL_MCP_COMMAND` 显式指定自定义 MCP 启动命令。

### 开发模式手动启动

```powershell
cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-mcp
$env:LUMBARLABEL_DATA_ROOT = "D:\path\to\data"
.\backend\target\debug\lumbarlabel-mcp.exe --stdio --data-root $env:LUMBARLABEL_DATA_ROOT
```

MCP 二进制支持 `--stdio` 与 `--data-root <PATH>`，并识别 `LUMBARLABEL_DATA_ROOT` / `LUMBARLABEL_CONFIG_DIR` 环境变量。也可以直接运行：

```bash
cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-mcp -- --stdio --data-root "$LUMBARLABEL_DATA_ROOT"
```

打包独立 MCP server 使用与 API sidecar 相同的 Rust 构建流程：

```powershell
cargo build --release --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp
.\scripts\build_rust_binaries.ps1   # 构建 release 二进制并复制到 src-tauri/bin/lumbarlabel-mcp(.exe)
```

Tauri 资源会随安装包携带 `src-tauri/bin/lumbarlabel-mcp(.exe)`，无需额外语言运行时。

客户端配置示例（路径按实际修改，也可直接使用应用内配置向导）：

```json
{
  "mcpServers": {
    "lumbarlabel": {
      "command": "D:\\lumberlabel\\backend\\target\\debug\\lumbarlabel-mcp.exe",
      "args": ["--stdio"],
      "env": {
        "LUMBARLABEL_DATA_ROOT": "D:\\lumber\\data\\raw"
      }
    }
  }
}
```

`subject` 可传对象名（从 `LUMBARLABEL_DATA_ROOT` 解析）或根目录内的绝对路径；默认拒绝根目录外路径，确需访问可显式设置 `LUMBARLABEL_ALLOW_ANY_PATH=1`。

## 工具列表（22 个）

| 工具 | 作用 |
|---|---|
| `list_subjects` | 列出数据目录下的对象 |
| `list_series` | 列出对象的序列（高剂量/低剂量/其他） |
| `list_frames` | 分页列出帧及完成状态，可按 status 过滤；可选 `repeat` 按盲标副本统计状态（不回落主标注） |
| `list_templates` | 列出某椎体的全部模板变体（版本、来源、角度、面积、质心、bbox） |
| `get_annotation_guide` | 返回完整可读的视觉标注教学/流程/checklist（纯文本），任何客户端可主动获取 |
| `get_frame_context` | 当前帧尺寸、已有标注/缺失、模板摘要、附近已标注帧；盲评/盲标场景用 `include_annotations=False`；可选 `repeat` 只读取该副本 |
| `render_template` | 渲染单个模板轮廓预览 |
| `render_template_atlas` | 把所选模板叠加到其源图（如高剂量 R01），显示 L1–S1 形状/角度/顺序；盲标安全 |
| `render_frame` | 增强帧（反相+对比度增强+CLAHE 可选+坐标网格），叠加已有标注和候选，支持 crop/zoom、`auto_crop`；可选 `repeat` 只叠加/读取该副本。`show_existing=False` 时完全跳过读取主标注文件，也不会改动/隔离任何标注文件 |
| `render_grid` | 粗到细网格定位：返回带 `cells` bbox 的网格图，可递归放大子区域 |
| `render_landmarks` | 在增强图上画输入点（如 S1/L5..L1 中心）校验层级顺序；只画点、不验证是否落在正确椎体 |
| `render_vertebra` | 单椎体视觉工作台：模板预览 + 局部高倍裁剪 + 候选/质心/方向箭头/网格 + 当前参数；支持 `focus_endplate=True`；可选 `repeat` 隔离已有标注 |
| `render_candidate_sweep` | 同一候选按角度/尺度偏移生成 contact sheet，用于生成/比较假设（非自动验收） |
| `adjust_candidate` | 对标准候选做相对微调：`dx/dy/scale_factor/rotate_deg`，返回新候选与 deltas（不写盘） |
| `fit_template` | 在粗糙候选附近按增强图边缘自动拟合模板轮廓/终板（`search_radius`/`scale_range`/`angle_range_deg`，可返回 top 备选候选与分数，不写盘）；低剂量可配合 `temporal_window`，拟合后仍需看图确认 |
| `propose_chain_from_seed` | 从单个较可靠种子候选按模板 atlas 相对几何推导整链粗略初值（只读模板，盲标安全） |
| `propose_chain_from_seeds` | 从 >=2 个种子拟合相似变换并线性外推角度趋势，生成整链初值（盲标安全） |
| `track_from_previous` | 从最近前后已标注帧做局部相似变换跟踪，返回候选与置信度/守卫信息（不写盘）；`repeat` 模式下拒绝调用 |
| `save_draft` | 把单个候选保存为草稿（`review_state="draft"`, `source="llm"`）；支持四种候选模式；默认拒绝覆盖已确认记录；可选 `repeat` 写入该副本 |
| `save_drafts` | 批量保存多个候选，单次事务写一次 JSON；重复椎体/已确认冲突报错；不自动确认；可选 `repeat` 写入该副本 |
| `mark_missing` | 标记椎体缺失/出视野（`reason` + `note`），写入 draft 记录；默认拒绝覆盖已确认记录；可选 `repeat` 写入该副本 |
| `get_qc_issues` | 扫描对象内可疑标注（角度/质心/λ/sign/edge）；可选 `repeat` 只扫描该副本 |

## 候选输入模式（四选一，不可混用）

通用语义：原图像素坐标（x 向右、y 向下），角度单位为度；`lam` 相对模板线性缩放（钳位 `[0.15, 8.0]`），`phi_deg` 相对模板旋转角；目标绝对终板角 = `wrap(template.endplate.angle_deg + phi_deg)`；`sign` 只控制方向箭头，不改变轮廓/角度。多模板变体必须显式提供 `template_version` 与 `template_source`；省略时使用当前激活模板，存在歧义会报错。

```jsonc
// 1) 标准参数（可用 endplate_angle_deg 代替 phi_deg，二者不可同时给）
{"vertebra":"L3","cx":300.0,"cy":520.0,"lam":0.42,"phi_deg":12.5,"sign":-1,"template_version":1}

// 2) bbox（目标椎体主体外接框）
{"vertebra":"L3","bbox":[220,470,360,590],"endplate_angle_deg":12.5,"template_version":1}

// 3) quad（四角顺序：上-前、上-后、下-后、下-前）
{"vertebra":"L3","quad":[[220,470],[360,470],[365,590],[215,590]],"endplate_angle_deg":12.5}

// 4) endplate_points（上终板可见左右两端点，顺序可反；角度/尺度精修推荐）
{"vertebra":"L3","endplate_points":[[220,480],[360,495]],"template_version":1,"template_source":"高剂量X线/R01.jpg"}
```

- `bbox`：`cx/cy` 取框中心；`phi_deg = wrap(endplate_angle_deg - template.angle_deg)`，**省略 `endplate_angle_deg` 时 `phi_deg=0`（沿用模板基础角），这是易踩坑的默认行为**；`lam` 用旋转后模板外接框宽高与目标框宽高做最小二乘拟合。不要与 `cx/cy/lam/phi_deg` 混用。
- `quad`：由上下边估计终板方向，按端板对齐框拟合 `lam`。
- `endplate_points`：服务端用模板 endplate 弧端点弦长比求 `lam`、直线角差求 `phi_deg`，并按模板质心相对弦中点偏移反推 `cx/cy`。
- 解析后的 `cx/cy/lam/phi_deg`、`input_mode`、`lam_clamped` 会回显在 `render_frame` 的 `meta["candidates"]`、`render_vertebra` 的 `meta["candidate"]` 和 `save_drafts` 的 `results[*]` 中；渲染与保存均使用最终参数。
- `adjust_candidate`：`cx += dx`、`cy += dy`、`lam = clip(lam * scale_factor, 0.15, 8.0)`、`phi_deg = wrap(phi_deg + rotate_deg)`，保留 `template_version`/`template_source`/`sign`，不写盘。

## 推荐多轮视觉流程

完整分椎体解剖教学示例、合成候选示例与逐轮检查清单在 `get_annotation_guide()` 中；`mcp_server.instructions` 与其保持一致。要点：

1. **当前帧与模板**：`get_annotation_guide()` → `get_frame_context()`（盲标/盲评场景传 `include_annotations=False`）→ `list_templates` / `render_template` / `render_template_atlas` 确认模板版本与来源。
2. **先层级、后轮廓**：用 `render_frame(grid=True)` 看整帧增强图（低剂量默认 `temporal_window=8` 时域平均，可对比 `temporal_window=0`/3–5 与 `denoise`）；用 `render_landmarks` 画 S1/L5/L4/L3/L2/L1 候选中心校验顺序（S1→L5 相邻、五节完整、无 T12/L1 错位、中心沿弯曲链）。层级不清时不要保存精修轮廓。
3. **给每节初值**：用 `bbox` / `quad` / `endplate_points` 或粗略标准参数；有可靠种子时用 `propose_chain_from_seed(s)` 生成粗链作参照；`render_grid` 可做粗到细网格定位。整帧用 `render_frame(candidates=..., auto_crop=True)`，局部用 `render_vertebra(..., zoom=3, grid_step=10–25)`；需要精修终板时用 `focus_endplate=True` 或 `endplate_points`。
4. **逐轮观察→拟合/微调→重渲染**：对有可见皮质/终板边缘的椎体，先传粗略候选调用 `fit_template`（可比较 `candidates`/`alternatives` 与 score），再用 `render_vertebra` 检查拟合轮廓是否贴合；之后每轮可做小幅 `adjust_candidate`（典型 dx/dy 几 px、scale 0.95–1.05、rotate 2–5°）或修正 bbox/quad/endplate_points，然后**必须重新 render 并看图**。`render_candidate_sweep` 只生成假设，`edge_score` 区分度弱，二者都不能单独作为自动验收。
5. **停止 / 保存 / 弃权**：连续两轮无可见改善应重查层级/模板/可见性；通过标准（轮廓贴合主体四周皮质、质心在主体内、相邻顺序/间距/曲率合理、终板方向合理、模板版本正确、看过最新图）后 `save_draft` / `save_drafts` 保存草稿（始终由人工在桌面端确认）。确实出视野/遮挡/模糊/终板不可见/模板失败时用 `mark_missing(reason=...)`；证据不足时报告 unsure/needs_review，不强行补齐 6 节。
6. **跟踪模式**：`track_from_previous` 只作初值。读取 `trusted` / `low_confidence` / `untracked` / `warnings`；`untracked` 不能保存，`low_confidence`/`trusted=false` 必须视觉核对；即使 `trusted=true` 保存前也要 render 看图。

## 跟踪、盲标与安全

- **跟踪守卫**：相邻帧步长/累计尺度漂移超阈值会中止该椎体链并记入 `untracked`；候选附带 `confidence`、`min_confidence`、`mean_confidence`、`max_step_*`、`lam_drift_ratio`、`low_confidence`、`trusted`、`anchor_is_draft`，多椎体候选会做 bbox 重叠检查。高 NCC 不代表正确（漂移后仍可能 0.97–0.99）；`edge_score` 整体偏低且相关性弱。长序列建议每 20–30 帧确认关键帧作为新锚点，跨大运动时分段重锚，不要依赖跨全序列的单链。
- **盲标副本模式（显式 repeat）**：对 `list_frames`、`get_frame_context`、`render_frame`、`render_vertebra`、`get_qc_issues`、`save_draft`、`save_drafts`、`mark_missing` 传入同一个 `repeat=<id>` 参数，服务端会严格只读写该副本文件并隐藏主标注（`render_*` 强制不叠加主标注）；`track_from_previous` 在 `repeat` 下直接拒绝。`get_qc_issues` 的 `repeat` 只扫描副本。无 `repeat` 的调用保持传统主标注行为；盲标客户端必须显式传 `repeat`，不要把 `include_annotations=False` 当作唯一隔离手段。`render_template_atlas`、`render_landmarks`、`render_grid`、`propose_chain_*` 只读图像/模板，盲标安全。不要读取 GT 或参考标注文件。
- **写入安全**：所有写操作只生成草稿（`review_state="draft"`, `source="llm"`），沿用 `Session` 事务/备份/回滚，不自动确认；默认拒绝覆盖 `review_state="confirmed"` 的人工标注/缺失记录，只有显式 `overwrite_confirmed=True` 才允许，除非用户明确要求不要传。`mark_missing` 的 `reason` 支持 `out_of_view`、`occluded`、`blurred`、`endplate_not_visible`、`template_fail`、`other`。缺失记录也区分草稿/确认，AI 写入的缺失同样需人工确认。
- **图像模型要求**：宿主 LLM 必须支持图像输入；工具返回 MCP 图片内容与元数据（含渲染 PNG 的 `path`）。不支持展示工具图片的客户端仍可从 `path` 打开本地渲染 PNG；渲染预览位于系统临时目录 `lumbarlabel_mcp`，只保留最近约 200 张，不是数据目录内文件。

## 评测说明

- 早期多轮提示词评测为历史探索（单模型/少量帧），不适合作为当前准确率结论；相关历史结果与脚本已从仓库移除，避免提交真实参考标注派生数据。
