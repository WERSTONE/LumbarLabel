# UI / 工作流审计（2026-10-30）

## 1. 目的与方法

- 对象：当前 `README` / `specs/001` 声明的功能。
- 方法：
  1. 先在**真实窗口**里用 `QTest` 发送鼠标/键盘事件（不是直接调 controller）；
  2. 再用 `scripts/ui_audit.py` 跑完整链路；
  3. 核心/存储/导出用 `pytest` 与 CLI 复核；
  4. 对无法自动化的模态对话框（缺失、批量、盲标、导出）做“controller + 对话框构造”验证，并在文中标注。
- 环境：Windows，PySide6 6.12.0，Python 3.11，对象 D01。

## 2. 功能核实矩阵

| 声明功能 | 结果 | 证据 / 说明 |
|---|---|---|
| 打开对象、识别 high/low 序列 | ✅ 可用 | 真实打开 D01/合成对象；左右栏、标题正确 |
| 拖入文件夹 / 最近打开 | ✅ 代码路径 | `dragEnterEvent/dropEvent`、最近菜单；未做真实拖拽自动化 |
| 帧导航（←/→、按钮、树、胶片） | ✅ 可用 | 真实点击树/按钮；序列内不跨模态 |
| 任意多边形绘制 | ✅ 可用 | 真实按钮 + 7 次画布点击加点 |
| 点击起点/双击/回车闭合 | ✅ 可用 | 真实点击起点闭合；回车路径在模板保存中验证 |
| 拖顶点 | ✅ 可用 | 真实 press/move/release，坐标变化 |
| Alt+点击边插入 / 顶点删除 | ✅ 可用 | 真实 Alt 点击，点数 +1/-1 |
| 上终板起点/终点、弧段拟合 | ✅ 可用 | 真实两次端点点击；模板角度生成 |
| 模板保存/版本/再编辑 | ✅ 可用 | 真实 Enter 保存；pytest 往返；再编辑代码路径 |
| 应用模板、放置、λ | ✅ 可用 | 真实按钮 + 画布点击 + 读数 |
| R 旋转 / S 缩放 | ✅ 可用 | 真实手柄拖动，φ/λ 变化 |
| Shift+Enter 确认并下一帧 | ✅ 可用 | controller 测试；键盘事件路径 |
| 撤销/重做 | ✅ 可用 | 真实按钮点击 |
| 缺失/可见性、仅方向缺失 | ✅ 可用 | controller + 对话框构造；模态交互未完全自动化 |
| 帧完成度 6/6、partial/draft | ✅ 可用 | core 单测 + GUI smoke；橙/黄/绿状态 |
| 批量草稿/确认 | ✅ 可用 | controller + GUI smoke；对话框为模态 |
| 盲标副本/对比 | ✅ 可用 | controller + 对比对话框截图 |
| 训练 CSV / LabelMe 导出 | ✅ 可用 | pytest + CLI 实际导出；文件选择框未自动化 |
| 显示/隐藏、反色、十字线 | ✅ 可用 | “显示”按钮真实点击；其余代码路径 |
| 搜索/过滤 | ✅ 可用 | 树筛选与搜索框输入验证 |
| 缩放/平移 | ✅ 代码路径 | `mapToScene` 已修复；滚轮/中键未做自动化 |
| 原子保存/备份/空帧删除 | ✅ 可用 | pytest 31 项 |

## 3. 本轮发现并修复的缺陷

### D1（严重）画布鼠标事件完全没接上

- 现象：点“画轮廓/应用模板”后，点画布完全无反应。
- 根因：`CanvasView.controller` 从未赋值，`mousePressEvent` 里的 `if self.controller is not None` 永远跳过。
- 修复：`Controller.__init__` 中 `view.controller = self`。
- 回归：`ui_audit.py` 用真实 `QTest.mouseClick` 点按钮 + 画布。

### D2（严重）`mapToScene(QPointF)` 在 PySide6 6.12 不兼容

- 现象：鼠标事件抛 `TypeError`，事件中断/进程崩溃。
- 修复：4 处改为 `event.position().toPoint()`。
- 回归：真实鼠标点击不再报错。

### D3（体验）按钮“标注”被误解为开始标注

- 修复：改名“显示”；点击时 Toast 说明；空白画布点击给出下一步提示。
- 限制：它仍然只是显示开关，不是标注入口。

## 4. 仍存在的流程负担 / 风险

### W1（已解决）帧“已确认”只看有没有任意一条测量

- 原状：只要有一个 measurement 就 `confirmed`，`N` 跳过未完成帧。
- 已按确认后的需求改为：**L1–S1 六个椎体都有测量或缺失才是 `confirmed`**；否则 `partial`（橙色），`N` 会回来。
- 中途离开不会丢：部分测量已写 JSON，重开仍为 partial。
- 草稿仍优先为 `draft`（黄色）；确认草稿后如果仍缺椎体，回到 partial。
- 导出 CSV 增加 `frame_status`。

### W2（高）批量应用一次只处理一个椎体，且不能整批回滚

- 6 个椎体 × 多帧需要重复 6 次批量操作。
- 草稿只能逐条删除；误批量后清理成本高。
- 已加高剂量序列警告（避免把草稿写到参考帧）。

### W3（中）确认一条测量后不会自动切到下一个未标注椎体

- 每帧 6 个椎体需要重复“选椎体 → 应用模板 → 放置 → 回车”6 次。
- 建议：`Ctrl+Enter` 确认并切到下一个未标注椎体，或提供“应用全部模板”。

### W4（中）盲标副本没有删除入口、没有汇总报表

- 只能进入/编辑/退出副本；建错或重复度差时无法在 UI 删除。
- 对比只针对当前帧，没有跨帧/多读者均值。
- 盲标模式禁止切帧，做多帧重复需要反复进出。

### W5（中）缺失/不可见椎体逐个弹窗

- 对视野外/遮挡的多个椎体，要逐条 `M` → 选原因 → 确定。
- 建议：支持“本帧批量缺失”或从模板选择器多选。

### W6（中）LabelMe 导出不是四边 schema

- 当前是 polygon + direction axis + missing flags；训练以 CSV 为准。
- 若下游必须 LabelMe 四边，需要在 Measurement 里保存 SUP/INF/ANT/POST 或后处理。

### W7（中）大序列性能

- `frame_status()` 每次刷新会逐帧读 JSON；左栏/胶片/进度会重复解析。
- 缩略图同步读取，大序列打开/切帧可能卡顿。
- 建议：状态缓存 + 懒加载缩略图。

## 5. 建议优先级

1. ~~确认 W1 协议 / 增加 partial~~ **已完成**：6/6 椎体才算 confirmed，部分帧橙色。
2. 批量：支持“所有已有模板”一次生成，加整批撤销/清理。
3. 自动下一个椎体：`Ctrl+Enter` 确认并选中下一个未标注椎体。
4. 盲标：删除副本、跨帧汇总报表、重复标注 CSV。
5. 缺失：本帧批量缺失。
6. 性能：状态缓存 + 缩略图懒加载。

## 6. 复现命令

```bat
set PYTHONPATH=D:\lumberlabel\src
D:\Anaconda3\envs\lumbarlabel\python.exe -m pytest -q
D:\Anaconda3\envs\lumbarlabel\python.exe scripts\smoke_core.py
D:\Anaconda3\envs\lumbarlabel\python.exe scripts\ui_audit.py
D:\Anaconda3\envs\lumbarlabel\python.exe scripts\gui_smoke.py
```
