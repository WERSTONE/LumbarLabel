# Spec 001 — 腰椎 X 线标注工具（LumbarLabel）

状态：**已确认**（2026-10-29）
作者：常昊 + AI
关联文档：`D:\lumber\annotation_tool_design.md`（总体架构分析）

## 1. 目标

做一个 Windows 单机离线标注工具，覆盖开题报告 4.1/5.1 的标注流程：

1. 打开一个**采集对象文件夹**，自动识别下面的模态子文件夹（高剂量、低剂量、其他）。
2. 选择模态/序列，逐帧浏览图像。
3. 在高剂量片上**创建椎体模板**：闭合轮廓 → 自动质心（模板中心）→ 在轮廓上选上终板两端点 → 拟合直线得方向 → 质心上的箭头 → 可反转 → 保存。
4. 在低剂量序列上用模板标注：放置模板，拖拽/旋转/缩放，**实时显示缩放比例**，确认后得到该帧该椎体的位置、方向、面积。
5. 标注与模板落盘为 JSON，可重新打开继续。

非目标（今晚不做）：自动配准/深度学习建议、盲标与差异视图、DICOM、LabelMe 双向导出、多用户。

## 2. 关键产品决策

| 决策 | 结论 |
|---|---|
| 位置 | 闭合轮廓的面积加权质心（图像像素坐标，y 向下） |
| 方向 | 用一条直线**拟合**用户选定的上终板弧段（弧长重采样 + PCA/总体最小二乘） |
| 方向符号 | 角度按 `wrap` 到 (-90°, 90°]，另存 `sign ∈ {+1,−1}`；箭头反转改 sign |
| 尺度 r | **线性尺度** λ = 目标线性尺寸 / 模板线性尺寸 = √(面积比)；实时显示 λ 与百分比 |
| 模板范围 | 每对象 × 每椎体一个模板，带 version |
| 上终板选择 | 端点吸附到轮廓顶点；两点间取**短弧**，Tab 可切长弧；移动时实时高亮 |
| 数据存储 | 对象目录下 `.anno/`：`templates.json` + `frames/<series>__<stem>.json` + `repeats/<series>__<stem>__<id>.json` |

## 3. 功能需求与验收

### FR-1 打开对象
- 选择文件夹后，扫描一级子目录；含 `.jpg/.jpeg/.png/.bmp/.tif/.tiff` 的作为序列。
- 序列按名称分类：含 `high/ref/hd/高/参考` → 高剂量；含 `low/dyn/ld/低/动态/运动` → 低剂量；其余 → 其他。
- 若根目录本身有图像，作为单序列。
- 图像按文件名自然排序（数字段按数值）。
- 验收：打开 `D:\lumber\data\raw\0001`，左栏出现高剂量(3)与低剂量(300)，点击任一图像显示。

### FR-2 浏览
- 滚轮以光标为锚缩放；中键拖拽平移；`F` 适合窗口；`1` 100%。
- 显示/隐藏标注；反色显示。
- 验收：任一 2050×2874 图像缩放流畅，坐标栏显示光标像素坐标。

### FR-3 画任意多边形
- 选椎体（L1–L5、S1）→ `C` 或"创建模板"→ 左键逐点绘制，**点数不限**。
- 闭合：点击第一个顶点、双击或回车；右键退点，`Esc` 取消。靠近起点时画布显示"点击闭合"提示。
- 闭合时校验至少 3 点、非自交；计算面积与质心。
- 验收：能绘制 10+ 顶点的椎体轮廓；闭合后立即显示质心十字与面积；自交时拒绝并提示。

### FR-3b 轮廓顶点编辑
- 闭合后（ENDPOINT_A）显示所有顶点；拖动顶点微调，实时更新面积/质心。
- `Alt`+点击边插入顶点；`Alt`+点击顶点删除顶点（至少保留 3 点）。
- 从端点选择按 `Esc` 退回轮廓调整，不丢失多边形。
- 验收：拖动/插入/删除后面积与轮廓同步；仍可继续选上终板。

### FR-4 选上终板两端点 + 实时高亮
- 闭合后自动进入端点选择。
- 第一次点击吸附最近轮廓顶点（屏幕阈值 12 px）作为起点；点击（按下-抬起不移动）选择，拖动则移动顶点。
- 鼠标移动时实时高亮起点到当前点的短弧（Tab/X 切长弧），并预览端点。
- 第二次点击确定终点，对弧段按 2 px 弧长重采样后拟合直线。
- 弧长 < 20 px 或拟合 rms > 3 px 时提示，但允许用户确认。
- 验收：两个端点确定后，质心处出现沿拟合方向的箭头，角度面板更新。

### FR-5 反转方向
- `F` 键或"反转方向"按钮：`sign *= -1`，箭头反向，角度数值不变（模 180°）。
- 验收：反转后保存再打开，箭头方向保持。

### FR-6 保存/加载模板
- 回车或"保存模板"写入 `.anno/templates.json`，同椎体覆盖时 version+1。
- 同一椎体可保存多个**来源变体**（如三张高剂量各建一个）；模板卡片下拉框选择 `来源图像 · vN`。
- 应用/批量使用当前选中变体；删除只删除当前来源，其他变体保留并自动选一个。
- 保存时同时把该帧测量写入 `frames/`，源图像也被标注。
- 已保存模板可通过模板卡片铅笔按钮重新载入轮廓编辑（限源图像），保存后 version+1；编辑时当前椎体旧标注隐藏，避免与旧轮廓重叠。
- 验收：重启软件打开同一对象，模板仍在，可应用、可再编辑；三个来源各建模板后下拉有 3 项。

### FR-7 应用模板标注
- 选中椎体 → `T`/“应用模板” → 鼠标移动预览（λ=1，φ=0）→ 点击放置。
- 拖拽轮廓内部平移；拖 `R` 手柄旋转；拖 `S` 手柄缩放；`[`/`]` 微调缩放，`,`/`.` 微调旋转。
- 实时显示 `λ`（如 ×1.023）与百分比、旋转角；状态栏同步。
- 回车确认写入当前帧；`Shift+回车` 确认并跳到下一帧；Esc 取消。
- 验收：确认后该椎体出现在"当前帧"列表，保存并重开一致；缩放显示与几何一致（面积 = λ²·模板面积）。

### FR-8 编辑/删除
- 点击测量轮廓选中；双击或 `E` 重新进入变换；`Delete` 删除（需确认）。
- 验收：编辑后角度/位置更新并落盘。

### FR-9 序列导航
- `←/→` 上一帧/下一帧；工具栏按钮；左栏点击任意帧。
- 验收：切换帧 < 0.5 s，标注状态保留。

### FR-10 健壮性
- `.anno` 不可写时自动落到 `%LOCALAPPDATA%\lumbarlabel\<对象名>` 并提示。
- 所有 JSON 原子写入；写入前备份上一版 `.bak`。
- 图像尺寸与标注不一致时提示。

### FR-11 撤销/重做
- `Ctrl+Z` / `Ctrl+Y`，以及标题栏图标按钮。
- 覆盖：保存/覆盖模板、保存/编辑/删除标注、反转方向、删除模板、标记缺失。
- 绘制过程中 `Ctrl+Z` 退掉当前轮廓最后一个点；放置/调整当前椎体时只取消当前放置，不撤销上一条已确认标注；轮廓编辑中撤销顶点拖动/插入/删除。
- 验收：确认标注后撤销，测量消失且落盘；重做恢复；换帧后历史清空，避免跨帧污染。

### FR-12 下一未完成帧
- 工具栏“未完成”按钮或 `N`：在当前序列内跳到下一个不是 confirmed 的图像（未标注、部分或草稿）。
- 验收：确认当前帧后按 `N` 跳到下一未完成帧；全部完成时提示。

### FR-13 缺失/可见性
- 选中椎体按 `M` 或“当前帧”卡片“缺失”按钮：分别记录位置、方向状态（已测量/缺失/未尝试）与原因（出视野/遮挡/模糊/终板不可见/模板适配失败/其他），可备注。
- 位置缺失会移除该椎体测量（可撤销）；仅方向缺失时保留轮廓/质心/面积与 `position_status=measured`，隐藏箭头并在读数区显示“方向缺失”；已有缺失可修改或清除。
- 帧 JSON `missing` 保存纯缺失记录；部分可见性保存在 Measurement 的 `position_status/direction_status/missing_reason/missing_note`；仅含缺失记录的帧也算已标注。
- 验收：标记后列表显示"缺失/方向缺失/原因"，撤销/重做正确，清除后空帧自动删除。

### FR-14 导出
- 顶栏“导出”：训练 CSV、LabelMe 多边形、或全部；CLI `python -m lumbarlabel.cli export <subject> --out <dir> --format all`。
- CSV 每行一个“椎体 × 帧”，含像素坐标、角度/符号、面积、λ/φ、可见性状态、`review_state`、`frame_status`、缺失原因、模板版本；纯缺失也有行。
- LabelMe 输出多边形 + 方向轴 + `missing_*` flags，不伪造四边 schema；训练以 CSV 为准。
- 导出目录由用户选择（默认 `<对象父目录>/<对象名>_export`，UI 记忆上次；CLI `--out`）；LabelMe JSON 位于 `<out>/labelme/<series>/<stem>.json`，`imagePath` 为原图绝对路径、`imageData=null`，可直接把 LabelMe `--output` 指到该目录。平台不反向导入 LabelMe。
- 验收：导出目录生成 `annotations.csv` 与 `labelme/`；缺失/方向缺失记录字段正确。

### FR-15 批量草稿与确认
- 模板卡片“批量”按钮：选择后续帧数，从当前帧下一帧开始，沿用上一帧变换生成草稿；已有该椎体标注/缺失的帧跳过。
- 草稿 `review_state=draft`，在左栏/胶片显示黄色点、测量列表黄色行；点“确认”或编辑后回车变为 `confirmed`（绿色）。
- `N` 跳到未完成帧（未标注或草稿）；导出 CSV 含 `review_state`。
- 验收：批量生成 2 帧草稿，状态/颜色正确；确认一帧后状态变 confirmed；导出字段正确。

### FR-16 盲标 / 重复性
- 顶栏“盲标”菜单：进入/新建副本（默认 R2），当前帧打开独立空白副本，原始标注隐藏；模板仍可用。
- 副本保存到 `.anno/repeats/<series>__<stem>__<id>.json`；原始 frame 不受影响；副本内保存/撤销独立；应用模板不沿用上一帧初值，避免与原始标注相关。
- “对比盲标”按椎体输出质心距离、角度差、面积比及均值；盲标模式下禁止切帧/批量/导出。
- 验收：进入副本后原始标注不可见；保存后重复文件存在；对比返回配对行；退出后原始标注完整。

### FR-17 帧完成度
- 一帧只有在 L1、L2、L3、L4、L5、S1 六个椎体都有 measurement 或 missing 记录时才是 `confirmed`；部分记录为 `partial`；有未确认草稿优先为 `draft`。
- 部分帧/草稿已写入 JSON，中途离开不丢；`N` 回到未完成帧；左栏橙色=部分、黄色=草稿、绿色=已确认。
- 测量卡片显示 `X/6 椎体`，tooltip 列出未记录椎体；导出 CSV 带 `frame_status`。
- 验收：只标 L3 时为 partial；补齐其余 5 个 missing 后为 confirmed；导入导出字段一致。

### FR-18 保存派生指标
- 每椎体保存：原始 `contour`、`centroid`、`angle_deg`/`sign`、`directed_angle_deg`、`direction_unit`、`area_px2`、`linear_size_px`、`transform(cx,cy,lam,phi_deg)`、`scale_percent`、`area_ratio`、`template_area_px2`、`template_linear_size_px`、可见性/审核状态。
- 帧级保存 `frame_status` 与 `summary(recorded,total,unrecorded,draft,missing)`；模板保存角度/方向/面积/线性尺寸/endplate RMS/跨度/弧段。
- 验收：JSON/CSV 字段存在且与几何一致；下游不需要重新算质心/方向/缩放/面积比。

### FR-19 单层标题栏
- 移除 Windows 原生白条、logo 和深色自定义 header；使用无边框 + 自绘深色标题栏，内含应用名、当前对象/序列/帧、`应用/编辑/视图/帮助` 菜单、最小化/最大化/关闭。
- 保留窗口拖动、四边缩放、双击标题栏最大化；关闭仍走未完成操作确认。
- 高频标注动作保留在工具条；窗口标题显示 `对象 / 序列 / 帧`。
- 验收：无白色标题栏；菜单/拖动/缩放/最大化/关闭可用。

### FR-20 连续帧提速
- 工具条“沿用”：把上一帧全部椎体测量复制为当前帧 draft；不覆盖已有测量/缺失。
- `Ctrl+Enter` 确认整帧草稿；`Ctrl+L` 输入 λ；放置/调整时方向键 1 px、Shift 10 px 微调。
- 确认一条椎体后，若有“有模板且当前帧未记录”的下一个椎体，自动选中它，按 `T` 继续。
- 批量应用：若后续范围内存在同椎体的已确认帧，以它作为锚点，对 `(cx,cy,λ,φ)` 线性插值后再生成 draft；无锚点时才沿用当前 transform。
- 验收：沿用后草稿为 draft；Ctrl+Enter 后全部 confirmed；λ 输入与微调生效；自动选中不影响已选测量。

### FR-21 动作分支与 u
- 胶片条“分支”进入选择模式：点第一张、Shift+点最后一张，打开分支对话框。
- 分支记录 action（前屈/后伸/中立/其他）、phase（去程/回程/整体）、start/end；中间帧自动属于分支；边界帧允许重叠。
- 保存到 `.anno/series.json`；`α=θ_L1−θ_S1`，`u=(α−α_start)/(α_end−α_start)`。
- 导出 `branches.csv` 与 `branch_u.csv`；边界帧在两个分支各有一行；L1/S1 方向缺失时 u 为空并标 unavailable。
- 验收：选择两端建分支，胶片下方出现彩色条；导出 u=0/0.5/1 正确；双击分支可编辑/删除。

### FR-22 方向与几何辅助
- 默认前方=图像左侧，新模板自动 sign；`F` 可反转；视图菜单可切换前方左右。
- 放置/调整时显示过质心水平/垂直线、最近椎体连线/距离；靠近图像中心 6 px 吸附。
- 鼠标释放后沿轮廓搜索 ±8 px 图像边缘，绿色虚线 ghost + 贴合分；`A` 接受；结果保存 `edge_score`。
- 验收：左侧前方时新模板箭头默认朝左；辅助线在放置/调整时可见；中心吸附生效；边缘建议不自动提交。

### FR-23 可疑帧检查
- 菜单 `视图 → 可疑帧检查…`；扫描整个对象，按序列帧序对比同椎体上一已标注帧。
- 规则：角度跳变 >25°、质心位移 >0.35×线性尺寸、λ 相对变化 >15%、sign 翻转、edge_score <0.25。
- 表格显示序列/帧/椎体/类型/当前/参考/说明；双击跳到该帧。
- 验收：注入角度/位移/λ/sign/低 edge 的合成帧后，五类问题均出现；跳转打开正确帧；不修改数据。

### FR-24 洋葱皮
- `视图 → 洋葱皮` 开关，默认关闭，QSettings 记忆。
- 开启时加载上一帧全部测量轮廓，以紫色虚线叠加；不加载历史帧。
- 切换后立即刷新；上一帧无标注则不显示。
- 验收：在 f0002 打开时，若 f0001 有 L3，洋葱皮轮廓非空；关闭后清空。

## 4. 数据格式
### templates.json
```json
{
  "schema": "lumbarlabel/templates/2",
  "spec_version": "measure-v3",
  "subject": "D01",
  "anterior_sign": 1,
  "templates": {
    "L3": {
      "version": 1,
      "source_image": "high_dose/D01-R01.jpg",
      "contour": [[x, y], ...],
      "centroid": [x, y],
      "area_px2": 8421.3,
      "linear_size_px": 91.8,
      "scale_percent": 100.0,
      "angle_deg": -12.4,
      "sign": 1,
      "directed_angle_deg": -12.4,
      "direction_unit": [0.976, -0.215],
      "endplate": {
        "angle_deg": -12.4,
        "sign": 1,
        "rms_px": 0.6,
        "span_px": 93.4,
        "arc_indices": [3, 4, 5, 6],
        "arc_points": [[x, y], ...]
      },
      "created_at": "2026-10-29T23:59:00+08:00"
    }
  },
  "template_variants": {
    "L3": [
      {"version": 1, "source_image": "high_dose/D01-R01.jpg", "...": "..."},
      {"version": 2, "source_image": "high_dose/D01-R02.jpg", "...": "..."}
    ]
  }
}
```

### frames/<series>__<stem>.json
```json
{
  "schema": "lumbarlabel/frame/2",
  "spec_version": "measure-v3",
  "image": "low_dose/D01_f0110.jpg",
  "width": 2050,
  "height": 2874,
  "updated_at": "...",
  "frame_status": "partial",
  "summary": {"recorded": 1, "total": 6, "unrecorded": ["L1", "L2", "L4", "L5", "S1"], "draft": 0, "missing": 0},
  "vertebrae": {
    "L3": {
      "source": "template",
      "template_version": 1,
      "contour": [[x, y], ...],
      "centroid": [x, y],
      "angle_deg": -12.4,
      "sign": 1,
      "directed_angle_deg": -12.4,
      "direction_unit": [0.976, -0.215],
      "area_px2": 8421.3,
      "linear_size_px": 91.8,
      "scale_percent": 102.3,
      "area_ratio": 1.046,
      "template_area_px2": 8051.0,
      "template_linear_size_px": 89.7,
      "transform": {"cx": 510.0, "cy": 1020.0, "lam": 1.023, "phi_deg": -2.1},
      "position_status": "measured",
      "direction_status": "measured",
      "missing_reason": null,
      "missing_note": "",
      "review_state": "confirmed"
    }
  },
  "missing": {
    "L4": {"reason": "occluded", "position": "missing", "direction": "measured", "note": ""}
  }
}
```

### repeats/<series>__<stem>__<id>.json
与 frame JSON 同 schema，用于盲标副本；主帧与副本互不覆盖。

### series.json
```json
{
  "schema": "lumbarlabel/series/1",
  "series": {
    "低剂量X线序列": {
      "position": "standing",
      "visible_range": "L1-S1",
      "preprocessing": "",
      "order": 1,
      "branches": [
        {"action": "flexion", "phase": "outbound", "start": "f0001", "end": "f0150"},
        {"action": "flexion", "phase": "return", "start": "f0150", "end": "f0300"}
      ]
    }
  }
}
```

## 5. 架构

```
src/lumbarlabel/
  core/            # 纯 Python，不 import Qt
    geometry.py    # 面积/质心/自交/弧段/拟合/相似变换
    models.py      # Template / Endplate / Measurement / Transform / FrameAnnotation
    store.py       # 对象扫描、序列识别、.anno 原子读写、只读回退
    session.py     # 模板/当前帧状态与保存规则
  ui/              # 只依赖 core 的公开接口
    app.py         # QApplication 入口
    canvas.py      # QGraphicsView + 单个 OverlayItem 绘制所有标注
    controller.py  # 交互状态机（画轮廓/选端点/放置/变换）
    main_window.py # 布局、工具栏、左右面板、状态栏
  __main__.py
tests/
specs/001-annotation-tool.md
```

边界规则：
- `core` 可被 pytest 和脚本直接调用；不得出现 `PySide6`。
- UI 只做事件、绘制、面板同步；几何计算全部调 core。
- 一个对象一个 `SubjectStore`；一个打开的图像一个 `FrameAnnotation`；模板为对象级。

## 6. 验收清单（今晚）

- [x] 打开 D01，左栏显示两个序列与全部图像
- [x] 高剂量 R01 上为 L3 创建模板：闭合→质心→两端点高亮→拟合箭头→反转→保存
- [x] 重新打开软件，L3 模板存在
- [x] 低剂量任一帧应用 L3 模板：放置、旋转、缩放，比例实时显示
- [x] 确认后保存；重开该帧，测量与箭头恢复
- [x] `core` 单测通过（面积/质心/自交/弧段/拟合/变换/存储）
- [x] `pytest` 全绿；应用可双击 `run.bat` 启动

## 7. 实现状态（2026-10-30）

| 需求 | 状态 | 说明 |
|---|---|---|
| FR-1 对象/序列识别 | 完成 | 关键词分类 + 自然排序；根目录图像作为单序列 |
| FR-2 浏览 | 完成 | 滚轮缩放、中键平移、适合窗口、反色、显示开关、缩放浮层、空状态 |
| FR-3 画任意多边形 | 完成 | 点数不限；点击起点/双击/回车闭合；靠近起点显示"点击闭合" |
| FR-3b 顶点编辑 | 完成 | 拖顶点、Alt+点击边插入、Alt+点击顶点删除、Esc 回退 |
| FR-4 端点与实时高亮 | 完成 | 顶点吸附、短/长弧切换、弧长重采样后 PCA 拟合、悬停顶点环 |
| FR-5 反转 | 完成 | 只改 sign，角度保持模 180° |
| FR-6 模板保存/加载 | 完成 | 当前模板 + `template_variants`；同来源 version+1；多来源下拉选择 |
| FR-7 模板应用 | 完成 | 平移/旋转/缩放手柄，HUD + 读数卡 + 列表实时 λ |
| FR-8 编辑/删除 | 完成 | 双击/E/右键菜单；Delete 删除有确认 |
| FR-9 序列导航 | 完成 | 序列内 ←/→、胶片条、帧计数、标注进度 |
| FR-10 健壮性 | 完成 | 只读回退、原子写 + `.bak`、尺寸不一致提示、无对象禁用操作 |
| FR-11 撤销/重做 | 完成 | 快照覆盖标注与模板；绘制中 Ctrl+Z 退点；换帧清空历史 |
| FR-12 下一未标注 | 完成 | 工具栏按钮 / `N`，序列内循环查找 |
| FR-13 缺失/可见性 | 完成 | 位置/方向独立状态 + 原因；方向缺失保留测量；可撤销；空帧自动删除 |
| FR-14 导出 | 完成 | 训练 CSV + LabelMe 多边形/方向轴；CLI 与顶栏菜单 |
| FR-15 批量草稿 | 完成 | 批量应用生成 draft；黄点/黄行；逐帧确认；`review_state` 入 CSV |
| FR-16 盲标/重复性 | 完成 | 独立 repeats 文件；隐藏原始；对比质心/角度/面积；禁止切帧/导出 |
| FR-17 帧完成度 | 完成 | 6/6 椎体；partial/draft/confirmed；橙/黄/绿；`N` 回未完成帧 |
| FR-18 保存指标 | 完成 | frame/2 + measure-v3；质心/方向/λ/缩放/面积比/模板参考；CSV 同步 |
| FR-19 单层标题栏 | 完成 | 无边框深色标题栏；菜单/拖动/四边缩放/最大化/关闭 |
| FR-20 连续帧提速 | 完成 | 整帧沿用→draft/确认整帧；Ctrl+L；方向键微调；自动下一个椎体 |
| FR-21 动作分支/u | 完成 | 胶片双端选择/彩色条；series.json；branches.csv + branch_u.csv |
| FR-22 方向/辅助线 | 完成 | 默认左前方 sign；质心线/最近椎体距离；中心 6 px 吸附；边缘 ghost + edge_score |
| FR-23 可疑帧检查 | 完成 | 五类规则（角度/质心/λ/sign/edge）；表格双击跳帧；不改数据 |
| FR-24 洋葱皮 | 完成 | 上一帧轮廓紫色虚线叠加；视图开关；QSettings 记忆 |

已知限制（下一阶段）：自动配准/分割建议器、仅方向缺失的部分可见性、盲标与重复性、LabelMe/CSV 导出、DICOM、多椎体批量应用。

## 8. UI 打磨（2026-10-30）

| 项目 | 实现 |
|---|---|
| 设计系统 | `ui/theme.py`：颜色 token、QPalette、全局 QSS、字体注册；深色影像工作站风格 |
| 图标 | `ui/icons.py`：内联 SVG + QSvgRenderer，按主题色和 DPI 渲染，无外部字体依赖 |
| 组件 | `Card`、`Filmstrip`、`VertebraSelector`、`TemplatePreview`、`Toast` |
| 画布浮层 | 模式徽章、缩放面板、空状态、chip 文本、橡皮筋、顶点手柄、闭合提示、旋转/缩放手柄、悬停顶点环、十字参考线 |
| 多边形 | 任意点数；点击起点/双击/回车闭合；拖顶点；Alt+点击边插入/顶点删除 |
| 缺失 | `M` 对话框；位置/方向状态 + 原因 + 备注；与测量互斥；可撤销 |
| 历史 | 撤销/重做按钮与 `Ctrl+Z`/`Ctrl+Y`；绘制中退点；轮廓编辑撤销；换帧清空历史 |
| 导航 | 序列内 ←/→、胶片点击、帧计数、序列级标注进度、`N` 下一未标注、`Shift+Enter` 确认并下一帧 |
| 查找 | 帧号/文件名搜索，“仅看未标注”过滤 |
| 快捷操作 | 右键上下文菜单、拖入文件夹、最近打开列表 |
| 状态 | 无对象时禁用操作；空状态引导；保存/错误用 Toast；模式徽章提示下一步 |
| 持久化 | 窗口几何、分割条、胶片显隐、最近目录（QSettings） |
| 测试 | `scripts/gui_smoke.py` 覆盖新 UI 状态机并输出五张截图 |

**开源交互参考**：多边形闭合/编辑采用 LabelMe 的约定（点击起点闭合、Alt+点击边加点、拖动顶点、Undo），见 [LabelMe shape tools](https://labelme.io/docs/shape-tools)；同时参考 X-AnyLabeling 的快捷键优先交互。

**QML 评估**：Qt Quick 可用于外壳，但画布依赖 QGraphicsView 的图像坐标命中测试、手柄与弧段交互；重写为 QML 需要重做缩放/平移/命中/变换，风险高于收益。本次保留 QGraphicsView，把外壳组件化、自绘化；`core` 与 Qt 无关，未来若做 QML/Web 外壳可只替换 `ui/`。未引入第三方组件库，避免依赖与 QSS 冲突。





