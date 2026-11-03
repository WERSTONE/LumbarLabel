# Spec 002 — LumbarLabel 迭代优化

状态：进行中（2026-10-30）
关联：`001-annotation-tool.md`、`README.md`
目标：在不破坏已跑通标注流程的前提下，按优先级补齐工作流、修复缺陷、提升稳定性与体验；每轮更新本文件与 README，并保持测试全绿。

## 1. 原则

- 先修数据正确性，再谈效率，最后做视觉；
- 所有标注/模板写入必须可回滚（现有 undo 快照机制）；
- 不引入需要联网或大型运行时的依赖；
- 每轮结束必须：`pytest`、`scripts/smoke_core.py`、`scripts/gui_smoke.py`、真实窗口启动/关闭；
- 任何行为变化同步到 `001-annotation-tool.md` 的验收/状态表。

## 2. 待办（按优先级）

### P0 — 本轮完成

| # | 事项 | 验收 |
|---|---|---|
| P0-1 | 应用模板时**沿用上一帧同椎体**的变换（中心/λ/φ）作为初值，而不是固定 λ=1 居中 | 在 f0040 应用 L3 模板，初始 λ/φ/中心等于 f0015 的 L3 变换；无上一帧时仍居中 |
| P0-2 | 保存失败（文件被占用/只读）不再抛异常到 Qt 事件循环，改为 Toast 并保留编辑状态 | 模拟只读/占用时给出错误提示，应用不崩溃；见验收脚本说明 |
| P0-3 | 在搜索框按 `Esc`/`Enter` 回到画布，避免快捷键被搜索框吞掉 | 搜索框内 Esc 后画布获得焦点 |
| P0-4 | 空帧不落盘：标注被删空后删除帧 JSON，状态/下一未标注判断正确 | 撤销最后一条标注后 frame JSON 不存在，左栏/胶片回到未标注 |
| P0-5 | 模板轮廓再编辑进入 undo 体系；保存模板后可撤销回旧版本 | 再编辑并保存后 Ctrl+Z 恢复旧模板与旧测量 |
| P0-6 | 修复多边形闭合、顶点编辑、Alt 插入/删除与 `Esc` 回退之间的边界情况 | gui_smoke 覆盖：点击起点闭合不误选端点、Alt 操作后 release 不误选、Esc 从端点选择回轮廓 |

### P1 — 下一轮

| # | 事项 | 验收 |
|---|---|---|
| P1-1 | 缺失/可见性：每帧每椎体记录 position/direction 状态与缺失原因 | **完成**：`M` 标记；纯缺失 + 仅方向缺失（保留位置测量）；JSON 含状态；可撤销 |
| P1-2 | 连续标注：确认后可选择跳到下一帧/下一未标注；或“复制到下一帧” | **完成**：沿用上一帧初值、`N`、`Shift+Enter` |
| P1-3 | 模板批量应用（选中帧范围/整个序列） | **完成**：批量生成 draft，逐帧确认；黄点/黄行；导出 review_state |
| P1-4 | 保存/读取版本迁移（schema_version），旧文件兼容 | **部分**：`missing` 为可选字段，旧 JSON 可读；未升 schema |

### P2 — 后续

| # | 事项 |
|---|---|
| P2-1 | LabelMe/CSV 导出（**完成**：训练 CSV + LabelMe 多边形/方向轴/缺失 flags，UI + CLI） |
| P2-2 | DICOM 适配与窗宽窗位 |
| P2-3 | 盲标/重复性差异视图（**完成**：独立 repeats、隐藏原始、质心/角度/面积对比） |
| P2-4 | 缩略图懒加载、超大序列性能 |
| P2-5 | 自动配准/分割建议器 |

## 3. 本轮实现记录

### 2026-10-30 第 1 轮

- 应用模板初值：新增 `MainWindow.previous_frame_measurement()`，控制器在该序列上一帧有同椎体测量时复制其 `Transform`，否则居中。
- 保存失败：`Session`/控制器关键写入包裹 `OSError`，提示 Toast。
- 搜索框 Esc/Enter 返回画布。
- 空帧删除：`Session.save_frame()` 在无测量时删除帧 JSON；撤销到空帧同样生效。
- 模板再编辑进入 undo：保存模板快照覆盖 frame + templates。
- 多边形边界：点击起点闭合时抑制 release 误选；Alt 插入/删除后抑制 release；`Esc` 从端点选择返回轮廓调整。

### 2026-10-30 第 2 轮

- 缺失/可见性（P1-1）已完成：`MissingRecord` + `FrameAnnotation.missing`；`M`/“缺失”按钮打开对话框；位置/方向状态与原因；与测量互斥；撤销/重做；空帧删除；列表显示“缺失/原因”。见 `001` FR-13。
- 连续标注（P1-2）：应用模板自动沿用上一帧；`N` 下一未标注；`Shift+Enter` 确认并下一帧。
- 回归：pytest 27 项、core smoke、GUI smoke（含 missing 标记/撤销/重做/清除、方向缺失保留位置、模板沿用上一帧、Shift+Enter、模板再编辑）通过。

### 2026-10-30 第 3 轮

- 应用模板沿用上一帧：已实现并加入 GUI smoke（λ/φ/中心一致）。
- 保存失败防护：`_persist` 包装 frame/templates 写入；失败 Toast 并保留编辑状态。
- 搜索框 `Esc/Enter` 回到画布；`Ctrl+Z/Y` 在搜索框内优先撤销文本。
- 空帧删除：`Session.save_frame()` 无测量/无缺失时删除 JSON；pytest + GUI smoke 覆盖。
- 十字参考线：工具栏“十字”/`G`，随光标绘制全图虚线，状态持久化。
- 连续标注：`Shift+Enter` 确认并下一帧；`N` 下一未标注。
- 回归：pytest 27 项、core smoke、GUI smoke（含 Shift+Enter、crosshair、missing、方向缺失保留位置）通过。

### 2026-10-30 第 4 轮

- 导出：新增 `core/export.py`（训练 CSV + LabelMe 多边形/方向轴/缺失 flags）、`cli.py`（批量导出）、顶栏“导出”菜单。
- CSV 覆盖测量与纯缺失记录，含像素坐标/角度/λ/φ/可见性状态/模板版本；LabelMe 不伪造四边 schema，训练以 CSV 为准。
- GUI smoke 覆盖导出；pytest 新增 `tests/test_export.py`（CSV/缺失行/LabelMe/flags/全量）。
- 回归：pytest 30 项、core smoke、GUI smoke、CLI 导出、真实窗口通过。

### 2026-10-30 第 5 轮

- 批量草稿（P1-3）：模板卡片“批量”按钮/对话框，从当前帧下一帧开始沿用上一帧变换生成 `review_state=draft`；已有该椎体标注/缺失跳过。
- 审核状态：草稿黄点/黄行，确认按钮或编辑后回车变 confirmed；`N` 改为跳“未完成帧”（未标注或草稿）；导出 CSV 增加 `review_state`。
- 状态统计：左栏/胶片/工具条 chip 分“已确认/草稿”；`frame_status` 读 JSON 判断 none/draft/confirmed。
- 回归：pytest 30 项、core smoke、GUI smoke（批量草稿→下一未完成→确认→导出）、真实窗口通过。

### 2026-10-30 第 6 轮

- 盲标/重复性（P2-3）：`Session.open_repeat` + `.anno/repeats/` 独立文件；顶栏“盲标”菜单；隐藏原始标注；禁止切帧/批量/导出。
- 对比：`core/repeatability.py` 输出每椎体质心距离、角度差、面积比及均值；`RepeatCompareDialog` 表格展示。
- 测试：`tests/test_repeat.py` 覆盖副本往返/隔离/差异；GUI smoke 覆盖进入盲标→空白→标注→对比→退出→原始完整。
- 回归：pytest 31 项、core smoke、GUI smoke、真实窗口通过。

### 2026-10-30 第 7 轮（画布点击缺陷）

- 用户反馈“点击标注/画布无反应”，复现确认是真实缺陷，不是操作问题。
- 根因 1：`CanvasView.controller` 从未赋值，画布鼠标事件全部被忽略。
- 根因 2：PySide6 6.12 的 `QGraphicsView.mapToScene(QPointF)` 不再接受 QPointF，鼠标事件会抛 TypeError/崩溃。
- 修复：`Controller.__init__` 中 `view.controller = self`；`mapToScene(event.position().toPoint())`。
- 回归：GUI smoke 新增真实 `QTest.mouseClick`（按钮 + 画布）检查，不再只调用 controller。
- 体验：点“标注”开关/空白画布会提示下一步；按钮“标注”仍只是显示/隐藏开关。
- 回归：pytest 31 项、core smoke、GUI smoke（真实鼠标事件）、真实窗口通过。

### 2026-10-30 第 8 轮（全功能审计）

- 新增 `scripts/ui_audit.py`：真实鼠标/键盘事件覆盖按钮→多边形→顶点拖动/Alt 增删→端点→模板→应用→R/S 手柄→撤销/重做→显示开关。
- 新增 `specs/003-ui-audit.md`：功能矩阵、复现证据、流程负担与优先级。
- 修复/加固：批量应用在高剂量序列增加确认；低剂量帧创建模板增加提示；本帧已记录椎体数 tooltip。
- 尚未处理：W2 批量单椎体/无整批回滚、W3 不自动切下一个椎体、W4 盲标无删除/汇总、W5 缺失逐条弹窗、W7 大序列性能。（W1 已在第 9 轮解决。）

### 2026-10-30 第 9 轮（帧完成度）

- 按用户确认实现：L1–S1 六个椎体都有 measurement/missing 才 `confirmed`；否则 `partial`；draft 优先。
- 状态颜色：绿 confirmed、橙 partial、黄 draft；左栏/胶片/进度/`N` 全部统一；中途离开重开仍 partial。
- UI：测量卡片显示 `X/6 椎体`，tooltip 列出未记录椎体；草稿确认后仍缺椎体则回到 partial。
- 导出：CSV 增加 `frame_status`；LabelMe `lumbarlabel.frame_status`。
- 测试：`test_store` 增加“L3=partial，补齐 5 个 missing=confirmed”；GUI smoke 更新 batch 确认后 partial。
- 回归：pytest 32 项、core smoke、ui_audit、GUI smoke、真实窗口通过。

### 2026-10-30 第 10 轮（保存派生指标）

- 用户明确：标注目的是直接拿到位置/方向/缩放，避免下游重算。
- `Measurement` 保存/派生：`directed_angle_deg`、`direction_unit`、`linear_size_px`、`scale_percent`、`area_ratio`、`template_area_px2`、`template_linear_size_px`；保留 contour/centroid/angle/sign/transform/状态。
- 帧 JSON 升到 `frame/2` + `measure-v3`，增加 `frame_status`、`summary(recorded,total,unrecorded,draft,missing)`；模板 JSON 增加角度/方向/缩放字段。
- CSV 增加方向向量、线性尺寸、缩放百分比、面积比、模板参考尺寸；LabelMe `lumbarlabel.measurements` 带同一组指标。
- 测试：新增测量指标 roundtrip、帧 summary；pytest 33 项。
- 回归：pytest 33、core smoke、ui_audit、GUI smoke、真实窗口通过。

### 2026-11-02 第 11 轮（用户现场反馈）

- 现场数据核对：D01 已有 `templates.json`（6 个模板）与 4 个 `6/6 confirmed` 帧（R01/f0015/f0040/f0060）；其余 `.bak` 是备份，不是活动标注。
- 撤销作用域：PLACE/TRANSFORM 下 `Ctrl+Z` 只取消当前放置；CONTOUR 无点、ENDPOINT 无草稿历史时不再回退到上一条已确认标注。修复“标第二个时撤销把上一个也撤掉”。
- 模板编辑：进入 CONTOUR/ENDPOINT/TEMPLATE_READY 时隐藏当前椎体旧 measurement，避免旧轮廓干扰；保存后替换。
- 当前帧卡片：改为可拉伸，树最小高度 120，底部显示未记录椎体摘要；右侧空白利用更充分。
- GUI smoke 隔离：测试复制 D01 后删除 `.anno`，避免真实标注污染测试。
- 新增真实审计：放置中 Ctrl+Z 只取消当前、编辑模板隐藏旧轮廓。
- 待确认：顶部双层标题栏是否改为图三式（原生单层 + 应用/编辑菜单）或保留深色头做无边框；改动涉及窗口框架，先不擅自改。

### 2026-11-02 第 12 轮（单层菜单栏）

- 用户确认不要 logo；移除深色自定义 header/logo/breadcrumb，先改为原生标题栏 + `应用/编辑/视图/帮助` 菜单栏。
- 打开/保存/导出/盲标/撤销/视图开关全部移入菜单；高频标注动作仍在工具条；窗口标题保留对象/序列/帧。
- QSS 新增 QMenuBar 样式；右栏当前帧卡可拉伸 + 未记录摘要已保留。
- 回归：pytest 33、core smoke、ui_audit、GUI smoke、真实窗口通过。

### 2026-11-02 第 13 轮（去掉原生白条）

- 用户指出仍有 Windows 原生白条；改为 `FramelessWindowHint` + 自绘深色标题栏（应用名/上下文/菜单/最小化/最大化/关闭）。
- 保留拖动、双击最大化、`WM_NCHITTEST` 四边缩放；`showMaximized` 使用可用工作区，不覆盖任务栏。
- 无 logo、无双层 header；菜单、工具条、当前帧卡布局不变。
- 回归：pytest 33、core smoke、ui_audit（含菜单）、GUI smoke、真实窗口拖动/最大化/缩放通过。

### 2026-11-02 第 14 轮（一椎体多模板）

- 支持同一椎体保存多个来源模板：三张高剂量可各建一个；`templates.json` 增加 `template_variants`，保留当前 `templates` 兼容旧文件。
- 模板卡片新增来源下拉（`图像 · vN`）；应用/批量使用当前变体；删除只删当前来源并自动选择剩余。
- 版本号按椎体全局递增；同来源再编辑仍 version+1；旧单模板自动迁移为 1 个变体。
- 测试：`test_store` 增加多来源/切换/删除/重载；ui_audit 增加“两个变体下拉切换”。
- 回归：pytest 34、core smoke、ui_audit、GUI smoke、真实窗口通过。

### 2026-11-02 第 15 轮（外部审计落地）

- 采纳并修复 P0-1：`_frame_index` 支持 `f0001.jpg` 与 `D01_f0015.jpg`，CSV `frame_index` 不再整列为空。
- P1-1 整帧沿用：工具条“沿用”复制上一帧全部测量为 draft；`Ctrl+Enter` 确认整帧；不覆盖已有记录。
- P1-2：确认一条后自动选中下一个“有模板且当前帧未记录”的椎体。
- P1-4：`Ctrl+L` 输入 λ；P1-6：方向键 1 px / Shift 10 px。
- P0-3 部分：新模板默认沿用已有模板 sign；相邻帧 sign 不一致时提示，但不自动改医学方向。
- 测试：pytest 35；ui_audit 增加沿用/确认整帧/λ/方向键；gui_smoke 适配新目录与 `f0001` 命名（300 帧）。
- 未做（需协议/后续）：序列级元数据、前方 sign 自动判定、轮廓口径、锚点插值批量、洋葱皮、可疑帧/贴边分/盲标汇总。

### 2026-11-03 第 16 轮（动作分支 + 左侧 sign + 几何辅助）

- 动作分支：新增 `core/series.py`、`.anno/series.json`；胶片条“分支”模式，双端选择 + BranchDialog；胶片下方彩色 BranchBar；边界帧允许重叠。
- u：`α=θ_L1−θ_S1`；`branches.csv`、`branch_u.csv`；L1/S1 方向缺失标 unavailable；CLI `--format branches`。
- sign：默认前方=图像左侧，新模板自动 sign；视图菜单可切换左右；`F` 仍可手动反转；已有模板不强制改。
- 几何辅助：放置/调整显示质心水平/垂直线、最近椎体连线/距离；图像中心 6 px 吸附。
- 测试：`test_series`、`test_export_branch_u`；pytest 39；ui_audit 增加 guides/snap；gui_smoke 300 帧 + 分支条。
- 未做：图像梯度 ghost/edge_score、锚点插值、Q1 可疑帧、洋葱皮、盲标汇总。

### 2026-11-03 第 17 轮（边缘贴合 ghost）

- 新增 `core/guidance.py`：Sobel 梯度、轮廓法向 edge_score、±8 px 平移搜索；无梯度返回 None。
- 放置后/拖动释放后显示绿色虚线 ghost + “建议 dx,dy / 贴合分 / A 接受”；`A` 应用平移，不自动提交。
- `Measurement.edge_score` 保存并在 CSV/LabelMe 导出，作为 Q2 质控基础。
- 几何辅助线/中心吸附保留；方向键/λ/拖拽会清除过期 ghost。
- 测试：`test_guidance`（合成边缘、空图安全）；pytest 41；ui_audit/gui_smoke 通过。
- 未做：旋转/尺度搜索、锚点插值、Q1 可疑帧、洋葱皮、盲标汇总。

### 2026-11-03 第 18 轮（批量锚点插值）

- `batch_apply` 预加载目标帧；若后续有同椎体 confirmed 帧，作为锚点。
- 当前 transform → 锚点 transform 对 `(cx,cy,λ,φ)` 线性插值（φ 走最短角），中间帧生成 draft；锚点本身不覆盖；无锚点保持原行为。
- `Transform.interpolate` 核心函数 + 单元测试。
- 未做：旋转/尺度搜索、Q1 可疑帧、洋葱皮、盲标汇总。

### 2026-11-03 第 19 轮（Q1 可疑帧）

- 新增 `core/qc.py`：按帧序对比同椎体上一已标注帧；角度跳变 >25°、质心位移 >0.35×size、λ 相对变化 >15%、sign 翻转、edge_score <0.25。
- `QCDialog`：表格显示序列/帧/椎体/类型/当前/参考/说明；双击跳帧；`视图 → 可疑帧检查…`。
- 测试：`tests/test_qc.py` 五类问题；gui_smoke 构造 QC 对话框校验行数；pytest 43。
- 未做：洋葱皮、盲标汇总、旋转/尺度搜索。

### 2026-11-03 第 20 轮（洋葱皮）

- `CanvasState.onion_contours`；上一帧全部测量轮廓紫色虚线叠加；`视图 → 洋葱皮` 开关，默认关闭、QSettings 记忆。
- `Controller.refresh` 在开启时加载上一帧，`_push` 注入；不加载历史帧。
- 测试：gui_smoke 在 f0002 打开洋葱皮，校验上一帧轮廓非空。
- 未做：盲标汇总、旋转/尺度搜索。

### 2026-11-03 第 21 轮（盲标跨帧汇总）

- `aggregate_repeatability`：遍历全部序列/帧/副本，复用 `compare_frames`；汇总质心距离、角度差、面积比的 n/mean/SD/max，按 L1–S1 分层统计配对。
- `RepeatAggregateDialog` + 菜单“全部盲标汇总…”；无副本时提示，不改数据。
- 测试：`test_repeat_aggregate`；gui_smoke 建 R2 后打开汇总，校验 6 行；pytest 44。
- 未做：旋转/尺度搜索、分支内批量+QC 联动。

### 2026-11-03 第 22 轮（分支轨道重做）

- 用户反馈单行分支条无法直观看出“从哪到哪/当前帧属于哪支”，改为**多行轨道**：
  - 顶部帧标尺，每分支一行，颜色+名称+起止；
  - 当前帧黄色竖线，当前分支行加粗；标题显示“当前：分支名”；
  - 轨道高度按分支数动态增长。
- 胶片支持**直接拖动**选择起止帧（eventFilter + 自动横向滚动），Shift 点击仍可用。
- 分支对话框增加说明；双击轨道编辑/删除。
- 测试：gui_smoke 增加拖动选 0–3 帧断言；两条相邻分支渲染。
- 未做：旋转/尺度搜索、分支内批量+QC 联动。

### 2026-11-03 第 23 轮（分支标识与胶片对齐）

- 用户指出多行总时间轴与滚动胶片坐标不一致；改为**缩略图内分支标识**：
  - `FilmstripDelegate` 在每张缩略图下沿画分支色带；当前帧显示分支名 chip；边界帧分两段颜色；
  - 胶片滚动时色带随单元格滚动，天然对齐；
  - 标题栏“当前：分支名”；“总览”菜单列分支和起止，点击跳转；
  - 移除全局多行轨道，避免错误 x 映射。
- 保留拖动胶片选起止帧、建分支、`series.json` 和 u 导出。
- 测试：gui_smoke 拖动选择 0–3 帧、两条相邻分支、缩略图分支数据。
- 未做：旋转/尺度搜索、分支内批量+QC 联动。

### 2026-11-03 第 24 轮（缩略图对齐条带）

- 用户要求保留“条带”视觉，但必须和胶片对齐：
  - 保留缩略图下沿色带/当前帧分支名；
  - 新增 `FilmstripBranchStrip`：x 坐标取 `visualItemRect` 的可见缩略图位置，随水平滚动同步；
  - 每分支一行；视口外的分支以左右边缘色块+箭头显示，不做错误的全局压缩；
  - 当前帧黄色竖线；双击条带行编辑。
- 测试：gui_smoke 在两条相邻分支下渲染条带；缩略图分支数据；pytest 44。
- 未做：旋转/尺度搜索、分支内批量+QC 联动。

### 2026-11-03 第 25 轮（条带边缘精确对齐）

- 用户指出条带端点相对缩略图“多一点/少一点”：
  - 原因是条带用 `visualItemRect` 的**单元格**边界，而图像只占 72px，左右各有 padding；
  - 改为 `_image_span`：取单元格中心 ± `iconSize().width()/2`，用图像真实左右边缘；
  - 当前帧竖线也用图像中心；缩略图下沿色带/当前 chip 同步改为图像宽度。
- 测试：gui_smoke 校验条带中心与 `visualItemRect` 中心一致、宽度=icon width；仍通过拖动 0–3 帧测试。
- 未做：旋转/尺度搜索、分支内批量+QC 联动。

## 4. 缺失/可见性设计（P1-1）

`FrameAnnotation` 增加：

```json
"missing": {
  "L4": {"position": "missing", "direction": "measured", "reason": "occluded", "note": ""}
}
```

- 状态：`measured` / `missing` / `not_attempted`；
- 原因：`out_of_view`、`occluded`、`blurred`、`endplate_not_visible`、`template_fail`、`other`；
- 位置缺失：删除该椎体 measurement，写入 `missing` 记录；
- 仅方向缺失：保留 measurement（轮廓/质心/面积），设置 `direction_status=missing`、`missing_reason`、`missing_note`，画布隐藏箭头、读数显示“方向缺失”；
- UI：`M` 或“当前帧”卡片按钮打开对话框；列表显示“缺失/方向缺失”；画布可用；
- 导出/训练评估使用状态字段。

## 5. 回归清单（每轮）

- [ ] 任意多边形 3–20 点可绘制、闭合、编辑
- [ ] 上终板两端点、拟合、反转、保存模板、模板再编辑
- [ ] 应用模板（无上一帧/有上一帧）与实时 λ
- [ ] 撤销/重做（标注、模板、删除）
- [ ] 下一未标注、序列内导航
- [ ] 空帧删除、文件不存在时 UI 状态
- [ ] pytest / core smoke / GUI smoke / 真实窗口

