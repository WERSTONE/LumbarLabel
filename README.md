# LumbarLabel — 腰椎 X 线标注工具

按开题报告 4.1 / 5.1 的标注流程实现的 Windows 单机工具：

- 打开一个**采集对象文件夹**，自动识别 `high_dose` / `low_dose` / 其他模态子文件夹；
- 逐帧浏览侧位 X 线，画椎体**闭合轮廓**，自动得到**质心**（模板中心）与面积；
- 在轮廓上选**上终板两个端点**（移动时实时高亮弧段），对弧段拟合直线得到**方向**，从质心画出箭头，可反转；
- 保存为**对象特异性椎体模板**；
- 在低剂量序列上**应用模板**：平移/旋转/缩放，实时显示线性缩放比例 λ；
- 标注结果与模板保存为 JSON，随对象文件夹走。

需求与验收标准见 [`specs/001-annotation-tool.md`](specs/001-annotation-tool.md)；真实鼠标/键盘审计见 [`specs/003-ui-audit.md`](specs/003-ui-audit.md)。

## Tauri + React/TS + Python sidecar 迁移（进行中）

新的跨平台桌面前端位于 `frontend/`（React + TypeScript + Vite，macOS 原生深色风格），通过本地 Python API sidecar（`src/lumbarlabel/api/`）复用全部核心几何、存储、Session、MCP 与安全逻辑；Tauri v2 外壳位于 `src-tauri/`。原 PySide6 桌面端 `src/lumbarlabel/ui/` 仍保留可用，Qt 实验润色备份在分支 `ui/qt-polish-experiment`。

```powershell
# 浏览器模式：Python API + 构建后的 React 前端
.\run-web.ps1

# Tauri 桌面模式（需 Rust/Cargo + MSVC Build Tools + WebView2）
.\run-tauri.ps1
```

- 迁移设计/API 契约：[`docs/tauri_migration.md`](docs/tauri_migration.md)
- 环境/运行/打包说明：[`docs/tauri_setup.md`](docs/tauri_setup.md)
- 前端验证：`npm --prefix frontend run build`、`npm --prefix frontend run test`
- Python API 测试：`tests/test_api_server.py`

已在本机安装 Rust 1.101、VS Build Tools 2022（MSVC）、WebView2、@tauri-apps/cli 2.13.1 与 Pillow 13，已验证 `cargo check`、`tauri build --debug --no-bundle` 并实际启动 Tauri 窗口与 Python sidecar。完整打包仍需将 Python 运行时作为 sidecar 打包。

## 界面

空状态：拖入或打开对象文件夹。

![空状态](docs/screenshot_empty.png)

主界面：对象/序列树、画布、模板与读数、帧胶片。

![主界面](docs/screenshot_main.png)

任意多边形绘制：顶点数不限，靠起点时出现“点击闭合”提示。

![多边形绘制](docs/screenshot_polygon.png)

模板创建（上终板弧段 + 拟合方向 + 质心）：

![模板创建](docs/screenshot_template.png)

模板应用（拖动旋转/缩放手柄，HUD 实时显示 λ）：

![模板应用](docs/screenshot_transform.png)

## 多边形与编辑

- 轮廓是**任意多边形**，不是矩形：左键逐点绘制，点数不限。
- 闭合方式：点击第一个顶点、双击、或回车。靠近起点时画布上会显示 `点击闭合` 提示。
- 闭合后进入“轮廓调整”：顶点显示为圆点；**拖顶点**微调；**Alt+点击边**插入顶点；**Alt+点击顶点**删除顶点（至少保留 3 点）。
- 已保存的模板可点模板卡片右上角的铅笔图标重新载入轮廓编辑（需在创建模板的源图像上），保存后 version+1；编辑时当前椎体的旧标注会隐藏，保存后替换。
- **同一椎体可保存多个模板变体**：在三张高剂量上分别创建，模板卡片下方下拉框会列出 `来源图像 · vN`；应用/批量使用当前选中的变体，删除只删当前来源，其他保留。
- 按 `Esc` 可从“选上终板”退回“轮廓调整”，不会丢掉已画的多边形；再按一次 `Esc` 才取消。
- `Ctrl+Z` / `Ctrl+Y` 撤销/重做已提交的标注、模板保存/删除、方向反转；绘制中 `Ctrl+Z` 只退当前轮廓的点；在放置/调整第二个椎体时 `Ctrl+Z` 只取消当前放置，不会撤销上一个已确认椎体；轮廓编辑中撤销顶点拖动/插入/删除。

这些约定参考了 LabelMe 的多边形交互（点击起点闭合、Alt+点击边加点、拖动顶点、Undo）[LabelMe shape tools](https://labelme.io/docs/shape-tools)，以及 X-AnyLabeling 等开源标注工具的快捷键优先做法。

### 缺失 / 可见性

![缺失标记](docs/screenshot_missing.png)

- 选中椎体按 `M`，或点“当前帧”卡片的“缺失”按钮：分别记录位置、方向的可见性（已测量/缺失/未尝试）和原因（出视野、遮挡、模糊、终板不可见、模板适配失败、其他）。
- 位置选“缺失”会移除该椎体的测量（可撤销）；只把**方向**设为缺失会保留轮廓/质心/面积，只隐藏方向箭头并在读数区显示“方向缺失”。再次打开可修改或“清除缺失”。
- 缺失记录写入帧 JSON 的 `missing` 字段；部分可见性写入测量本身的 `position_status/direction_status`；只有缺失记录的帧也算已记录，训练导出时可据此区分“未标”和“缺失”。

### 帧完成度

- 一帧只有在 **L1、L2、L3、L4、L5、S1 六个椎体**都有测量或“缺失”记录时，才算**已确认（绿色）**。
- 只标了一部分：橙色点/“部分”，帧 JSON 已经保存，中途离开不会丢；按 `N` 会回到该帧继续。
- 有未确认草稿：黄色点/“草稿”；确认草稿后若仍缺椎体，仍显示橙色“部分”。
- 测量卡片显示 `已记录 X/6 椎体`，tooltip 列出未记录椎体。

### 整帧沿用（连续帧提速）

- 在低剂量帧点工具条 **“沿用”**：把上一帧所有椎体的测量复制到当前帧，作为草稿；
- 微调不对的椎体，按 **`Ctrl+Enter`** 确认整帧（把所有草稿变 confirmed）；
- 确认一条椎体后，如果还有“有模板但未记录”的下一个椎体，会自动选中它，按 `T` 即可继续；
- `Ctrl+L` 直接输入 λ（如 1.32），方向键 1 px / `Shift+方向键` 10 px 微调。

### 动作分支

![动作分支标识](docs/screenshot_main.png)

- 胶片条左上角 **“分支”**：进入选择模式；
- 在胶片上**直接拖动**选起止帧，或点第一张后 `Shift`+点最后一张；
- 选好后点 **“建分支”**，选择前屈/后伸/中立与去程/回程/整体；
- 分支标识**直接画在每张缩略图上**：
  - 缩略图下沿的色带表示该帧属于哪个分支；
  - 当前帧缩略图下方显示分支名（如 `前屈去程`）；
  - 边界帧同时属于两支时色带分两段；
  - 胶片滚动时色带跟着缩略图一起滚动，始终对齐；
- 胶片标题栏显示 `当前：前屈去程`；右侧 **“总览”** 菜单列出所有分支及起止帧，点击跳到分支起点；
- 缩略图下方还有一条**与胶片同步的分支条带**：每条分支一行，横坐标取当前可见缩略图**图像本身的左右边缘**（不含单元格 padding）；左/右滚出视口的分支显示为带箭头的边缘色块，不会伪造跨越全屏的条；
- 编辑/删除分支请用“总览”或重新建分支；
- 保存到 `.anno/series.json`，不修改帧 JSON；
- 计算 `α = θ_L1 − θ_S1`、`u=(α−α_start)/(α_end−α_start)`，导出 `branches.csv` 与 `branch_u.csv`；L1/S1 方向缺失时 u 留空并标 `unavailable`。

### 洋葱皮

`视图 → 洋葱皮`：把上一帧所有椎体轮廓以紫色虚线叠加到当前帧，便于连续帧对照；默认关闭，设置会记住。只显示上一帧，不加载整段历史。

### 可疑帧检查

`视图 → 可疑帧检查…` 会扫描当前对象所有序列，按帧序对比同椎体上一已标注帧：

- 角度跳变 > 25°；
- 质心位移 > 0.35 × 线性尺寸；
- λ 相对变化 > 15%；
- sign 翻转；
- `edge_score < 0.25`。

表格列出序列/帧/椎体/类型/当前/参考；双击一行跳到该帧。它是提示，不自动改标注。

### 方向与吸附

- 默认“前方=图像左侧”：新模板自动选 sign；`F` 仍可手动反转；`视图 → 前方在图像左侧` 可切换。
- 放置/调整时显示过质心的水平/垂直线、最近椎体连线与像素距离；靠近图像中心 6 px 自动吸附。
- 鼠标释放后沿模板轮廓搜索 ±8 px 的图像边缘，显示绿色虚线建议与贴合分；按 `A` 接受，不会自动提交。
- 每个测量保存 `edge_score`（0–1，轮廓与图像梯度法向的贴合程度），可用于质控排序。

### 批量应用与草稿

![批量草稿](docs/screenshot_draft.png)

- 模板卡片右上角的“批量”按钮：选择后续帧数，从当前帧的下一帧开始，沿用上一帧结果生成**草稿**；如果后续范围内有同椎体的已确认帧，会以它为锚点，对 `(cx,cy,λ,φ)` 做线性插值，而不是复制同一位置；已有该椎体标注/缺失的帧跳过。
- 草稿在左栏/胶片显示黄色点，测量列表黄色行；点“确认”或编辑后回车才变为已确认。确认后若该帧仍缺椎体，会继续显示橙色“部分”。
- `N` 会跳到“未完成帧”（未标注、部分或草稿）；导出 CSV 带 `review_state` 与 `frame_status`，训练时通常只取 `frame_status=confirmed`。
- 批量结果不会自动确认，避免把未复核的初值带进训练集；草稿可逐条删除（暂不支持整批回滚）。

### 盲标 / 重复性

![盲标模式](docs/screenshot_blind.png)

- 菜单 **编辑 → 盲标/重复性 → 进入/新建盲标…**：输入副本 ID（默认 R2），当前帧打开独立空白副本，**原始标注隐藏**；模板仍可用来按同一流程标注。盲标内应用模板从居中开始，不沿用上一帧初值，减少相关性。
- 盲标保存到 `.anno/repeats/<series>__<stem>__<R2>.json`，与原始帧完全分离；编辑/撤销/保存都在副本内。
- “对比盲标…”：按椎体列出质心距离、角度差、面积比和均值；用于重复性/误差评估。
- “全部盲标汇总…”：跨所有帧/副本汇总质心距离、角度差、面积比的均值±SD、最大值，并按椎体分层；缺失副本单独计数。

![重复性对比](docs/screenshot_repeat.png)
- 盲标模式下不能切帧、批量应用或导出；先“退出盲标”回到原始标注。
- 同一帧可建多个副本（R2/R3…），用于不同读者/不同时间的重复标注。

## 界面设计

- **单层顶部**：无 Windows 原生白条；深色自绘标题栏（应用名 + 当前对象/序列/帧 + 菜单 + 最小化/最大化/关闭），保留拖动、四边缩放、双击最大化。无 logo、无第二层 header。
- **菜单**：应用（打开/最近/保存/导出/退出）、编辑（撤销/重做/删除/缺失/盲标）、视图（适合/1:1/显示/反色/十字/胶片）、帮助（快捷键）。
- **设计系统**：`ui/theme.py` 统一颜色、字体、圆角、QSS 与 QPalette；`ui/icons.py` 用内联 SVG 渲染图标（无外部图标字体依赖，任意 DPI 清晰）。
- **可复用组件**（`ui/widgets.py`）：`Card`（卡片）、`Filmstrip`（帧胶片 + 标注进度）、`VertebraSelector`（L1–S1 的 3×2 选择器）、`TemplatePreview`（模板缩略预览）、`Toast`（非阻塞提示）。
- **画布浮层**（`ui/canvas.py`）：模式徽章（当前处于“画轮廓/选上终板/放置/调整”）、缩放面板（+/−/适合/1:1）、空状态、带底色的标注 chip、橡皮筋预览、旋转/缩放手柄。
- **交互细节**：序列内帧导航（←/→ 不会跨模态）、搜索/仅看未标注、右键上下文菜单、拖入文件夹打开、最近打开列表、分割条与窗口布局记忆、无对象时自动禁用操作、误操作提示走 Toast；“当前帧”卡片随窗口拉伸，底部显示未记录椎体。
- **为什么没有直接上 QML**：画布是 QGraphicsView + 图像像素坐标的精确命中测试（顶点吸附、手柄、弧段高亮），改成 QML 需要重写缩放/平移/命中/变换并冒着破坏已跑通交互的风险。本次保留 QGraphicsView，把外壳做成自绘组件；`core` 完全不依赖 Qt，若以后要做 QML 或 Web 外壳，可以只替换 `ui/`。也没有引入 qfluentwidgets 等第三方组件库，避免额外依赖与 QSS 冲突，视觉由本项目自己的设计系统控制。

## MCP / LLM 辅助标注

项目提供一个可选的 MCP Server，把模板、帧上下文、图像渲染和草稿写入暴露给支持 MCP 的多模态 LLM：

- 安装：`pip install -e ".[mcp]"`
- 启动：`python -m lumbarlabel.mcp_server`（stdio）
- 工具包括 `render_frame`、`render_template`、`get_frame_context`、`list_templates`、`save_draft`、`get_qc_issues`
- 渲染图会自动反相/增强对比度并带坐标网格、模板叠加和候选参数；LLM 通过“渲染 → 看图 → 调整 → 再渲染”迭代
- 所有 LLM 写入只保存为 `review_state=draft`，需要在桌面端人工确认

详见 [`docs/mcp.md`](docs/mcp.md)。

## 环境

已创建 conda 环境 `lumbarlabel`（Python 3.11.18 + PySide6 6.12.0 + NumPy 2.4.6）。

```bat
:: 直接运行（自动使用 D:\Anaconda3\envs\lumbarlabel）
run.bat
:: 指定对象目录
run.bat "D:\lumber\data\raw\0001"
```

或手动：

```bat
conda activate lumbarlabel
set PYTHONPATH=D:\lumberlabel\src
python -m lumbarlabel
```

从零建环境：

```bat
conda env create -f environment.yml
```

`run.bat` / `run.ps1` 会设置 `PYTHONNOUSERSITE=1`，避免 conda 环境读到用户级 site-packages 里的旧包。

## 标注流程

### 1. 创建椎体模板（高剂量参考片）

1. 左栏选择 `high_dose/D01-R01.jpg`。
2. 右侧 3×2 选择器选椎体（或按 `1`–`6`），点 **创建**。
3. 沿椎体骨轮廓依次左键点击（任意多边形，点数不限）；**点击起点 / 双击 / 回车**闭合。右键退点，`Esc` 取消。
4. 闭合后自动计算**质心**（模板中心）并显示面积；此时可拖顶点微调、Alt+点击边插入、Alt+点击顶点删除。
5. 在轮廓上点击**上终板起点**；移动鼠标时橙色弧段实时预览（`Tab`/`X` 切换长短弧）；点击**终点**。按 `Esc` 可退回轮廓调整。
6. 程序对弧段做 2 px 弧长重采样后做总体最小二乘拟合，从质心画出方向箭头。
7. 方向不对按 `F` 反转；**回车**保存模板（同椎体重复保存 version+1）。
8. 对 L1–L5、S1 重复。已创建模板的椎体在选择器上显示绿点与角度。

### 2. 用模板标注低剂量帧

1. 左栏选择 `low_dose/D01_f0110.jpg`（底部胶片也可直接点）。
2. 选椎体，点 **应用模板**（`T`）。
3. 移动鼠标定位中心，单击放置。
4. 拖动轮廓内部平移；拖 **R** 手柄旋转；拖 **S** 手柄缩放。
   画布 HUD、右上“读数”和“当前帧”列表实时显示 `×1.320（132.0%）`、方向角 θ 和面积。
5. 回车确认写入当前帧；`Shift+Enter` 确认并跳到下一帧；`Esc` 取消。
6. 下一帧应用模板时会**自动沿用上一帧同椎体**的中心/缩放/角度，只需微调；`N` 可直接跳到下一个未完成帧（未标注/部分/草稿）。已确认帧在左栏显示绿点，部分帧橙色，草稿黄色。

### 3. 编辑 / 删除

- 画布上点击轮廓或右侧“当前帧”列表选中；`E` 或双击重新变换；`Delete` 删除（有确认）。
- 右键画布上的标注可直接编辑/反转/删除。
- `F` 反转选中标注的箭头方向。

## 快捷键

| 键 | 功能 | 键 | 功能 |
|---|---|---|---|
| `1`–`6` | 选择 L1–L5 / S1 | `C` | 画轮廓 |
| 点击起点 / 双击 / `Enter` | 闭合轮廓 | `Tab` / `X` | 切换端板长短弧 |
| 拖顶点 | 微调轮廓 | `Alt`+点击边 | 插入顶点 |
| `Alt`+点击顶点 | 删除顶点 | `Esc` | 端板选择→轮廓调整 / 取消 |
| `Enter` | 保存模板 / 确认放置 | `Shift+Enter` | 确认并下一帧 |
| `F` | 反转方向 | `T` | 应用模板 |
| `E` | 编辑选中 | `Delete` | 删除选中 |
| `N` | 下一未完成帧 | `M` | 标记/修改缺失 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 | `[` / `]` | 缩放 ±1% |
| `,` / `.` | 旋转 ±1° | `Ctrl+F` | 搜索帧 |
| `Ctrl+Enter` | 确认整帧草稿 | `Ctrl+L` | 输入 λ |
| 方向键 | 放置时 1 px 微调 | `Shift`+方向键 | 10 px 微调 |
| `Ctrl+O` | 打开文件夹 | `Ctrl+S` | 保存 |
| `Ctrl+0` | 适合窗口 | `Ctrl+1` | 1:1 |
| `F1` | 快捷键帮助 | `I` | 反色 |
| `H` | 显示/隐藏标注 | `G` | 十字参考线 |
| `←` / `→` | 空闲时上一帧/下一帧 |  |  |

## 常见问题

### 点“显示”没反应？

“显示”（眼睛图标，旧版按钮文字为“标注”）是**显示/隐藏已有标注**的开关，不是开始标注。当前帧还没有标注时，点击它只会提示，不会进入画图模式；有标注时它会切换显示。

> 此前版本存在画布鼠标事件未接线的缺陷，表现为点画布完全无反应；已在 2026-10-30 修复（`view.controller` 未赋值 + `mapToScene(QPointF)` 不兼容）。如果仍用旧进程，请重启软件。

开始标注：

1. 左栏选帧，右侧 3×2 选择椎体（或按 `1`–`6`）。
2. 在**高剂量参考帧**：点“画轮廓”（`C`）→ 沿骨轮廓逐点点击 → 点击起点/双击/回车闭合 → 点上终板起点/终点 → 回车保存模板。
3. 在**低剂量帧**：点“应用模板”（`T`）→ 鼠标定位中心单击 → 拖 `R`/`S` 手柄微调 → 回车确认。
4. 若“应用模板”是灰的，说明该椎体还没有模板，先在参考帧创建。

### 模板画好、方向也出现了，为什么突然没了？

- **方向出现只代表“模板就绪”，还没有写入磁盘**；必须按 **回车** 或点 **“保存模板”** 才会写 `templates.json`。
- 这一步按 `Esc` 会放弃方向（旧版直接丢，现已改为确认框）；点“画轮廓/应用模板/切换椎体”也会被拦截并提示先保存/放弃。
- 如果 `.anno/templates.json` 不存在，说明模板从未保存，无法从磁盘恢复，需要重新画；`.anno/frames/` 里也不会有该模板的源帧记录。
- 正常保存后，模板卡片右上角会显示铅笔/删除图标，3×2 选择器对应椎体出现绿点，`templates.json` 里有 `version`。

### 可以退出吗？怎么确认已经保存？

- 每条确认的标注/缺失/模板都是**立即写盘**，不依赖“退出时保存”。
- 左栏绿点=`confirmed`（6/6），橙点=`partial`（已保存但未满 6 个），黄点=`draft`；橙/黄也是已保存，只是未完成。
- 关闭窗口时，只有当前正在画/放置且未回车时才会提示“当前操作尚未确认”；没有提示就可以安全退出。
- 想再确认：`Ctrl+S` 会保存当前帧；或查看 `.anno/frames/` 里对应 JSON 的 `updated_at`。
- `.bak` 是上一版备份，不是当前生效标注；主 JSON 不存在时不会加载 `.bak`。

## 数据与口径

- 存储位置：`<对象文件夹>/.anno/`
  - `templates.json`：每椎体当前模板 + 所有来源变体（`template_variants`）
  - `frames/<series>__<stem>.json`：每帧每椎体的轮廓、质心、角度、符号、面积、变换参数、可见性状态、`review_state`；`missing` 记录纯缺失
  - `repeats/<series>__<stem>__<id>.json`：盲标副本，结构与 frames 相同，独立保存
  - `series.json`：序列级元数据与动作分支（边界帧、动作/阶段）
- 空帧不落盘：删除最后一条测量/缺失记录后，帧 JSON 自动删除。
- 对象文件夹不可写时自动落到 `%LOCALAPPDATA%\lumbarlabel\<对象名>-<hash>`。
- 所有写入为“临时文件 + 原子替换”，并保留上一版 `.bak`。
- 位置：轮廓面积加权质心（像素坐标，y 向下）。
- 方向：上终板弧段的 TLS/PCA 拟合直线，角度 wrap 到 [-90°, 90°]，`sign` 表示箭头指向；`F` 只改 sign。
- 尺度：**线性尺度 λ**（目标线性尺寸 / 模板线性尺寸），面积比 = λ²。模板的 `linear_size_px = sqrt(area_px2)`。
- 模板应用变换：`p' = c + λ·R(φ)·(p − c_template)`，`θ' = wrap(θ_template + φ)`，`A' = λ²·A_template`。

### 每帧保存的指标

`frames/*.json` 的每个椎体同时保存原始标注和派生指标，后续处理不需要再算：

| 字段 | 含义 |
|---|---|
| `contour` | 原始闭合多边形（像素坐标） |
| `centroid` | 面积加权质心 |
| `angle_deg` / `sign` | 上终板拟合角（wrap）/ 箭头指向 |
| `directed_angle_deg` | 带 sign 的实际方向角 |
| `direction_unit` | 单位方向向量 `[dx, dy]`（y 向下） |
| `area_px2` / `linear_size_px` | 面积 / 等效线性尺寸 `sqrt(area)` |
| `transform` | `cx, cy, lam, phi_deg` |
| `scale_percent` | 线性缩放百分比 `lam×100` |
| `area_ratio` | 目标面积 / 模板面积（≈λ²） |
| `template_area_px2` / `template_linear_size_px` | 模板参考尺寸 |
| `position_status` / `direction_status` | 可见性 |
| `review_state` | confirmed/draft |
| `edge_score` | 0–1，轮廓与图像边缘法向的贴合分 |
| `frame_status` / `summary` | 帧级完成度、已记录/未记录椎体 |

模板 `templates.json` 同样保存轮廓、质心、面积、线性尺寸、角度/符号、方向向量、RMS/跨度、弧段点。

## 导出

- 菜单 **应用 → 导出**：训练 CSV、LabelMe 多边形、或两者。
- CLI（适合批量/服务器）：

```bat
set PYTHONPATH=D:\lumberlabel\src
D:\Anaconda3\envs\lumbarlabel\python.exe -m lumbarlabel.cli export "D:\lumber\data\raw\0001" --out "D:\lumberlabel_export\0001" --format all
```

- `annotations.csv`（UTF-8 BOM）每行一个“椎体 × 帧”记录：质心、角度/符号、带符号方向角、方向向量、面积/线性尺寸、λ/缩放百分比、面积比、模板面积/线性尺寸、可见性、`review_state`、`frame_status`、`edge_score`、缺失原因、模板版本；纯缺失记录也会有一行。
- `labelme/` 输出多边形 + 方向轴 + `missing_*` flags，便于可视化/QC；LabelMe 的四边（SUP/INF/ANT/POST）schema 未伪造，训练请用 CSV。
- `branches.csv`：每个动作分支的动作/阶段/起止帧/α_start/α_end/状态；`branch_u.csv`：每帧每分支的 α 与 u。
- 标注原始文件始终在对象目录的 `.anno/`；导出目录在 UI 里自选（默认 `<对象父目录>/<对象名>_export`，会记住上次选择），CLI 用 `--out` 指定。
- LabelMe JSON 位于 `<导出目录>/labelme/<序列>/<帧>.json`，`imagePath` 写原图绝对路径、`imageData=null`；把 LabelMe 的 `--output` 指到这个 `labelme/` 目录即可打开这些 JSON。
- 典型输出：

```text
D01_export/
  annotations.csv
  labelme/
    high_dose/D01-R01.json
    low_dose/D01_f0015.json
```
- 导出目录会记忆在设置中，“导出”菜单可直接打开。

## 测试

```bat
set PYTHONPATH=D:\lumberlabel\src
D:\Anaconda3\envs\lumbarlabel\python.exe -m pytest
```

- `tests/test_geometry.py`：面积/质心/自交/弧段/拟合/角度/相似变换；
- `tests/test_store.py`：对象扫描、模板与帧 JSON 往返、版本号、缺失/可见性、帧完成度、损坏文件容错；
- `tests/test_export.py`：CSV 字段、缺失行、LabelMe 多边形/flags、全量导出、分支 u；
- `tests/test_series.py`：分支包含关系/重叠、series.json 往返；
- `tests/test_guidance.py`：合成边缘的贴合建议、空图安全；
- `tests/test_qc.py`：角度/质心/λ/sign/edge 五类可疑记录；
- `tests/test_repeat.py`：盲标副本往返、原始/副本隔离、重复性差异、跨帧汇总；
- `scripts/ui_audit.py`：**真实鼠标/键盘事件**审计（按钮、画布加点、顶点拖动/Alt 增删、端点、模板、放置、R/S 手柄、撤销/重做）；
- `scripts/smoke_core.py`：不依赖 pytest 的核心冒烟测试；
- `scripts/gui_smoke.py`：**offscreen 驱动真实 UI 状态机**，覆盖画任意多边形→拖顶点/Alt 插入/删除→选端点→拟合→保存模板→模板再编辑→应用模板（沿用上一帧）→拖手柄缩放/旋转→确认→撤销/重做→缺失/方向缺失→落盘→重载→下一未完成→Shift+Enter→十字线→批量草稿→确认草稿→导出→盲标→对比→分支条→真实鼠标事件，并输出 `docs/` 截图；当前在 300 帧 `0001` 数据上运行。

## 当前范围与限制

已实现：对象/序列/帧导航、**任意多边形**与顶点编辑（拖动/Alt 插入/Alt 删除/点击起点闭合）、**已保存模板的轮廓再编辑**、**一椎体多来源模板**、**动作分支时间轴 + u 导出**、**缺失/可见性记录（含仅方向缺失）**、**帧完成度（6/6 椎体，部分/草稿状态）**、**批量草稿与逐帧确认**、**整帧沿用**、**盲标副本与重复性对比**、质心、上终板弧段选择与拟合、方向箭头与反转、**默认左前方 sign**、模板保存/加载/版本、模板应用（**沿用上一帧初值**）与实时 λ、**λ 输入/方向键微调**、测量编辑/删除、**撤销/重做**、**下一未完成帧**、**几何参考线/中心吸附**、**十字参考线**、**训练 CSV / LabelMe / 分支导出**、右键菜单、胶片条、搜索/过滤、拖入打开、最近列表、原子保存与备份、反色/缩放/平移、布局记忆。

尚未实现（下一阶段）：旋转/尺度边缘搜索、分支内批量+QC 联动、DICOM、自动配准。

## 目录

```
src/lumbarlabel/
  core/     geometry.py  models.py  store.py  session.py  export.py  repeatability.py   # 纯 Python，可脚本调用
  ui/       app.py  canvas.py  controller.py  main_window.py
            theme.py  icons.py  widgets.py  dialogs.py              # 设计系统/图标/组件/对话框
  cli.py                                                            # 批量导出
tests/
scripts/
specs/
docs/
```


