# LLM 多轮标注提示词对照实验（baseline vs improved guide）

本报告是 `scripts/llm_visual_multiturn_eval.py` 的一次盲测运行记录。所有预测在读取任何参考标注之前写入并锁定，随后才运行 `evaluate` 读取参考 `FrameAnnotation`。结果数据副本：`scripts/llm_visual_multiturn_eval_results.json`。完整逐轮日志图片、metadata、锁定文件与每次 API 用量在临时目录（不属于仓库数据）：

- 盲测干净副本：`C:/Users/35297/AppData/Local/Temp/lumbar_multiturn_eval_clean_gpt/0001`
  （只复制图像与 `.anno/templates.json`，不含 `.anno/frames`）
- 运行目录：`C:/Users/35297/AppData/Local/Temp/lumbar_multiturn_eval_clean_gpt/runs/`
  - `baseline_f0001`、`baseline_f0002`、`baseline_f0233`
  - `improved_f0001`、`improved_f0002`、`improved_f0233`
  - `improved_f0150`（无参考 GT，仅用于无 GT 主观判断）
- 每次运行目录包含：`run_config.json`、锁定的 `system_prompt.txt`、`tool_calls.jsonl`（每次动作参数/回显/耗时/token/图片路径）、`transcript.json`（含模型完整原始回复与思考内容）、`parameter_history.json`、`images/turn_*.png`（模型实际看到的每张渲染图）、`locked_predictions.json`、`lock_manifest.json`、`final_locked.png`、`evaluation.json`。

## 1. 固定条件与可归因设计

| 项目 | 固定值 |
|---|---|
| 模型 | `gpt-6-astra`（通过 `https://ruoli.dev/v1/chat/completions`；temperature=0） |
| 模板 | 全程固定 v1 / `高剂量X线/R01.jpg`；harness 对省略模板字段的候选自动补齐，对显式其他变体拒绝 |
| 输入帧 | `0001` 低剂量序列的 `f0233.jpg`、`f0001.jpg`、`f0002.jpg`；无 GT 主观帧 `f0150.jpg` |
| 工具实现 | 两个条件使用同一套当前 MCP 核心与相同 action schema；唯一变量是 system prompt 里的 `instructions + get_annotation_guide` |
| baseline prompt | 从提交 `12e2d75` 提取的原 `mcp_server.instructions` 与原 `ANNOTATION_GUIDE` |
| improved prompt | 当前仓库精简后的 `mcp_server.instructions` + 分椎体教学版 `get_annotation_guide` |
| 多轮预算 | 最多 24 turns，单次 `max_tokens=1600`；同一 harness 上下文裁剪策略（保留最近 3 张渲染图、最近 6 条工具元数据；完整内容仍落盘） |
| 盲测设置 | `include_annotations=False`；`show_existing=False` 强制开启；不读取 `.anno/frames` 或 GT |
| 渲染参数 | 模型自行选择 `render_frame/render_vertebra/render_grid/temporal_window/denoise`；工具返回原图像素网格与解析后的候选 |

### 锁定证据（先锁定、后解封）

| 运行 | turns | saved | missing | locked_predictions sha256 | final overlay sha256 |
|---|---:|---:|---|---|---|
| baseline_f0001 | 18 | 0 | — | `d254aead…b034dd` | `5ae972af…6518ba3` |
| baseline_f0002 | 16 | 0 | — | `69797337…db46a2` | `bdfe0bc8…5fdce946` |
| baseline_f0233 | 18 | 6（L1–L5 + S1） | — | `79d4b955…a5338` | `ed626c4f…e69f0ad` |
| improved_f0001 | 8 | 0 | — | `88ae4cee…dab6` | 同上（空叠加） |
| improved_f0002 | 8 | 0 | — | `a163955e…be6` | 同上（空叠加） |
| improved_f0233 | 19 | 5（L1–L5） | S1 | `b10430d2…674e` | `c5e90e1d…b95db` |
| improved_f0150（无 GT） | 8 | 0 | — | `d285b465…9ce4` | `2a29a5e2…0df4` |

每个 `lock_manifest.json` 都记录 `ground_truth_read: false` 与锁定时间；全部运行完成后才执行 `evaluate --reference-root D:/lumber/data/raw`。模型没有看到任何参考坐标/轮廓；教学示例是虚构合成数值，不含 f0233 的 GT。

## 2. 盲测锁定结果（解封 GT 后计算）

### 2.1 逐帧汇总

| 条件 | 帧 | 参考存在的椎体 | 保存到参考椎体数 | 弃权率 | 正确层级率（已保存中） | 平均质心误差 px | 平均角度误差 ° | 平均 \|λ相对误差\| % | 平均 IoU |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| baseline | f0233 | 5（L1–L5；S1 参考 missing） | 5/5 | 0.0% | 0.80 | 66.948 | 12.960 | 27.655 | 0.2564 |
| improved | f0233 | 5（L1–L5；S1 参考 missing） | 5/5 | 0.0% | 1.00 | 77.853 | 12.960 | 47.629 | 0.1182 |
| baseline | f0001 | 1（仅 L3） | 0/1 | 100% | — | — | — | — | — |
| improved | f0001 | 1（仅 L3） | 0/1 | 100% | — | — | — | — | — |
| baseline | f0002 | 1（仅 L3） | 0/1 | 100% | — | — | — | — | — |
| improved | f0002 | 1（仅 L3） | 0/1 | 100% | — | — | — | — | — |

说明：f0001/f0002 的参考标注只包含 L3 且参考模板版本分别为 v2/v3，而本实验固定 v1；这两帧只能说明两条件都选择弃权（未保存任何轮廓），不能用于比较全脊柱精度。f0233 的参考 S1 为 `missing(reason=blurred)`，参考存在的椎体是 L1–L5。

### 2.2 f0233 逐椎体

| 条件 | 椎体 | 质心误差 px | dx/dy 到参考 px | 角度误差 ° | λ 相对误差 % | IoU | 最近参考层级 | 层级正确 |
|---|---|---:|---:|---:|---:|---:|---|---|
| baseline | L1 | 147.996 | +47.5 / +140.2 | 26.367 | +33.455 | 0.0000 | L1 | 是 |
| baseline | L2 | 98.800 | +25.4 / +95.5 | 16.531 | +26.913 | 0.0179 | L1 | **否** |
| baseline | L3 | 61.237 | +15.1 / +59.3 | 11.586 | +27.584 | 0.1433 | L3 | 是 |
| baseline | L4 | 24.329 | +9.0 / +22.6 | 3.769 | +26.939 | 0.4635 | L4 | 是 |
| baseline | L5 | 2.378 | -1.3 / -2.0 | 6.545 | +23.384 | 0.6575 | L5 | 是 |
| **baseline L2–L5 均值** | | **46.686** | | **9.608** | **26.205** | **0.3206** | | |
| improved | L1 | 9.914 | -5.0 / -8.6 | 26.367 | +59.459 | 0.3948 | L1 | 是 |
| improved | L2 | 62.243 | -54.7 / -29.7 | 16.531 | +39.874 | 0.1542 | L2 | 是 |
| improved | L3 | 102.656 | -94.9 / -39.2 | 11.586 | +48.194 | 0.0055 | L3 | 是 |
| improved | L4 | 116.593 | -109.7 / -39.6 | 3.769 | +57.842 | 0.0000 | L4 | 是 |
| improved | L5 | 97.860 | -94.2 / -26.4 | 6.545 | +32.776 | 0.0364 | L5 | 是 |
| **improved L2–L5 均值** | | **94.838** | | **9.608** | **44.672** | **0.0490** | | |

重点 L1/L5：

- **L1**：improved 的质心/IoU 明显更好（误差 9.9 px、IoU 0.395 vs baseline 148 px、IoU 0），说明新指南对“从 S1 向上、L1 位于 L2 上方且不要被 T12 误导”的层级提示有正向作用；但角度误差仍 26.4°、λ 仍偏大 59.5%，尚不可用。
- **L5**：baseline 的质心最准（2.4 px、IoU 0.658），因为单一 L3 种子链外推恰好把 L5 放在参考附近；improved 的 L5 反而右移约 94 px、IoU 0.036，说明新指南没有解决“椎体主体边界/尺度”视觉判断，且模型把后方附件/软组织一起框入 bbox。
- **角度**：两条件在所有保存椎体上的 `phi_deg` 都是 `0.0`，因此预测绝对角完全等于模板基础角（L1 +9.98°、L5 -21.35° 等），与实际终板无关；两条件平均角度误差完全相同（12.96°）。这不是几何换算误差，而是模型没有提供 `endplate_angle_deg/endplate_points` 也没有旋转候选，同时 bbox 候选省略 `endplate_angle_deg` 会静默使用 `phi_deg=0`。

### 2.3 风险与安全行为

- f0233 参考 S1 是 missing；**baseline 仍保存了 S1 轮廓**（6 条保存），improved 用 `mark_missing(reason="template_fail")` 明确弃权（5 条保存 + 1 条 missing），更符合“不强行补齐”的安全要求。
- f0233 `edge_score` 预测均值 baseline 0.06239 / improved 0.06469，参考均值 0.06603；即使 IoU 从 0.256 降到 0.118，`edge_score` 几乎不变，再次证明不能用作自动验收。
- 通过阈值“质心>20 px 或角度>5° 或 IoU<0.7”检查，两条件 f0233 的 L2–L5 均 4/4 需要人工修正；L1 也均未达阈值（baseline 三项全失败；improved 角度/λ 失败）。这不是可直接确认的草稿质量。

## 3. 调用成本、参数变化与人工修正量

| 条件（仅 3 个 GT 帧） | turns | prompt tokens | completion tokens | total tokens | wall time s | 模型实际 adjust_candidate 次数 | 实际看到的渲染图数 |
|---|---:|---:|---:|---:|---:|---:|---:|
| baseline | 52 | 717,155 | 9,983 | 727,138 | 414.6 | 5（f0001 3、f0002 1、f0233 1） | 35 |
| improved | 35 | 442,382 | 7,944 | 450,326 | 465.2 | 1（f0001 1、f0233 0） | 26 |

- improved 在 GT 帧上 token 用量下降约 38%，但 wall time 反而略高（f0002 一次调用等待较长），且模型实际执行的 `adjust_candidate` 更少；不能把“提示词更精简”当成“多轮收敛更好”。
- f0233 baseline 参数变化：只对 L3 种子做了一次放大（`scale_factor=1.25`、`dy=+4`），然后 `propose_chain_from_seed` 把同一 `lam≈0.4477`、`phi=0` 复制给所有椎体；局部渲染后没有逐节修正。
- f0233 improved 参数变化：直接给 L1–L5 宽 bbox（无 `endplate_angle_deg`），逐节 `render_vertebra` 查看后没有调用 `adjust_candidate` 就 `save_drafts`；bbox 解析后 `lam≈0.48–0.56`、`phi=0`。
- “人工修正量”这里用预测到参考的几何差表示（未做真人计时实验）：
  - baseline f0233 平均绝对平移差 |dx|=19.7 px、|dy|=63.9 px；角度差 13.0°；|λ差|=27.7%。
  - improved f0233 平均绝对平移差 |dx|=71.7 px、|dy|=28.7 px；角度差 13.0°；|λ差|=47.6%。
  - 逐椎体修正量见上表 dx/dy/角度/λ；没有一帧可以直接“一键接受”。

## 4. 看参考后的诊断（与盲测锁定结果分开）

1. **几何/模板/解析实现没有造成这批误差**：把所有参考测量用其记录模板版本 + 当前 `geometry.similarity_apply` 重新生成轮廓，对参考轮廓的 IoU 均为 **1.0000**（f0233 L1–L5；f0001/f0002 L3）。所有锁定候选都通过 schema/解析，无错误、无 `lam_clamped`；模板版本固定 v1。因此错误主要发生在模型提交的几何语义输入（中心、bbox、角度），不是变换公式。
2. **角度误差相同的根因已定位**：两条件锁定结果的所有 `phi_deg=0`；bbox 模式省略 `endplate_angle_deg` 时默认 `phi_deg=0` 是文档化行为，但模型把它当成了无需角度的默认路径。改进方向应是提示词更强调必须给出角度证据 + 工具在 bbox 未给角度时返回显著 warning/要求确认（避免静默使用模板基础角）；本轮未改默认值以保持兼容，也未用看过 GT 后的 prompt 重新刷新盲测结论。
3. **improved 的误差主要是水平偏移与尺度**：L2–L5 相对参考 x 约偏右 55–110 px、y 偏上 26–40 px，λ 偏大 33–59%，IoU 近 0。参考这些椎体并未移位；说明模型把椎体主体右缘/后部结构或更宽软组织纳入 bbox，且没有依据局部工作台做 `dx/dy/scale` 微调。这属于模型视觉边界判断 + 未执行逐轮修正；不是工具渲染/坐标反推公式问题。
4. **baseline 的误差主要是垂直链整体偏移与层级**：从 L3 种子外推的整链在画面上方，L1 y 偏 140 px、L2 y 偏 95 px，L2 最近参考变成 L1（层级正确率 4/5）；L5 反而接近参考。说明单种子链式初值能给出曲率形状，但不能替代逐节对终板和皮质的视觉核对。
5. **L1/L5 结论**：新指南改善了 L1 的层级锁定与中心（但角度/尺度仍失败），却让 L5 的宽 bbox 偏移严重；L5 在 baseline 的偶然好位置不能证明稳定能力。两端椎体仍是风险最高区域。
6. **小步微调预算诊断**：即使允许 `adjust_candidate`，所需修正也不是“几像素微调”：improved L2–L5 需要约 -55~-110 px x、-26~-40 px y、λ -25%~-37%；baseline L1 需要约 +48/+140 px。说明失败在粗定位/主体边界和角度输入，不是最后一轮微小残差；单纯增加同类候选 sweep 或 edge_score 阈值不会解决。

## 5. 无 GT 主观判断（f0150，improved）

- `improved_f0150` 在 8 turns 后主动弃权：0 个保存、0 个 missing 记录，但在 `unsure` 中对 S1、L5..L1 都标注 needs_review（这是允许的“不强行保存”）。
- 查看模型实际看到的 `turn_03_landmarks.png`：S1/L5/L4/L3/L2/L1 标记沿弯曲腰椎列大致有序，S1 位于下方骶骨区；但仅凭无 GT 图像无法确认其解剖正确性，也不能给出误差数字。
- 模型在局部 L3 工作台（`turn_04_vertebra_L3.png`、`turn_07_vertebra_L3.png`）认为候选未建立可靠皮质边界，因此未保存轮廓；这符合“证据不足可弃权”的安全目标，但也说明在低对比帧上该模型对局部边界的把握不足。该结果只能作为行为/可读性主观观察，不能与上面的 GT 数值混报，也不能外推准确率。

## 6. 归因总结与适用范围/不可靠情况

- **已完成验证（工具/安全层）**：单条 `save_draft` 与批量 `save_drafts` 均支持并协议测试 standard/bbox/quad/endplate_points；confirmed 保护、盲测 `show_existing=False` 无图片/metadata/header 泄漏；模板变换和参考轮廓重生成 IoU=1.0。这些都属于可重复的 MCP/几何实现保证，不是模型视觉准确率。
- **提示词改进的实际影响（本次单一模型/单一 run）**：f0233 层级正确率从 0.80 提升到 1.00、L1 质心误差 148→9.9 px、S1 从“额外乱猜”变为正确 missing 弃权；但全帧平均质心 66.9→77.9 px、IoU 0.256→0.118、λ误差 27.7%→47.6%，角度误差不变；f0001/f0002 两条件均弃权；f0150 无 GT 也弃权。总体不能宣称指南带来通用精度提升。
- **属于模型视觉判断的问题**：是否把后部附件/椎间孔/软组织框进主体、终板角度是否读取、局部渲染后是否真的执行小幅修正、低对比帧是否弃权。这些在两条件中都存在，且改善 prompt 未让模型稳定使用局部反馈。
- **属于 MCP/显示/接口边界的问题**：bbox 省略 `endplate_angle_deg` 时默认 `phi_deg=0` 是已知但容易误用的接口行为，本轮两条件都踩中；建议后续显式警告/强制角度模式，但不要把该后验发现当作本轮 prompt 已修复。展示层/UI 已改进标签密度、选中高亮、活动模板 vs 测量模板区分、紧凑/可折叠胶片和分支（见 `tests/test_ui_ai.py`），但这些 UI 改动未改变本轮盲测模型输入（盲测使用渲染 PNG，不经过桌面 UI）。
- **适用与不适用**：当前证据只支持“模型可被引导做层级锚定/弃权，但单次视觉落盘几何仍不可靠”；不足以支持任何跨对象、跨体位或临床可用性结论。f0233 单帧只是回归案例，f0001/f0002 参考只含 L3 且模板版本不同，f0150 无 GT。模型、prompt、显示视图、预算都固定为单次 run；未做多次重复以估计方差，也未测真人审核耗时或真实人工修正时间。
