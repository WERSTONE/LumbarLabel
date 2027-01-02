# Changelog

## [Unreleased]

### 破坏性变更
- 配置目录迁移到平台规范路径：Windows `%APPDATA%\LumbarLabel`，Linux `$XDG_CONFIG_HOME/lumbarlabel` 或 `~/.config/lumbarlabel`。不再读取旧版 `~/.lumbarlabel`，也不自动迁移；升级后需重新配置 AI 助手（含 API Key）和数据目录，旧目录可手动删除。

### Windows 安装器
- Windows 安装器改用 MIT 许可的开源 `nsis-duilib-ui` 插件，并通过兼容层与自定义资源完整保留原 960×680 暗色影像风界面：蓝色发光椎体主视觉、卡片布局、原按钮/复选框/进度条/椎体节点标记样式，以及欢迎、安装中、完成、退出确认、卸载确认、卸载中、卸载完成与错误页面；当前用户安装模式，默认路径 `%LOCALAPPDATA%\Programs\LumbarLabel`。
- 随仓库附带插件及 DuiLib/nlohmann-json/NSIS 头文件的许可证与来源声明（`src-tauri/nsis/licenses/`），并记录对插件的本地修改（资源路径、进度节点标记、复选框状态读取、窗口标题）；移除许可不明的 `nsDuiSkin`/`nsProcess`，进程检测改用标准 NSIS `nsExec`。
- 完成页保留“运行 LumbarLabel”“创建桌面快捷方式”选项；卸载页保留“同时删除用户配置和 API Key”复选框（默认不勾选，仅移除 `%APPDATA%\LumbarLabel`，不触碰数据目录与标注文件）。
- 主题图片资产由 `scripts/build_installer_skin.py` 从应用图标派生并重新生成；设置发布者/版权/描述元信息。

## [0.2.1] - 2027-01-01

### Agent 定位与精度
- 新增确定性全局定位 `locate_vertebrae`：多尺度/多角度模板候选、链式 DP、整链偏移多假设 + 肋骨/解剖锚定、斜位/前屈保守门控与 Powell 细化；返回 `level_anchor`、`offset_confidence`、`s1_classification` 及 warnings。
- 新增骨增强/脊柱带遮罩视图 `render_bone_enhanced`，低对比/低剂量帧用于终板与皮质核对。
- 新增局部模板边缘拟合 `fit_template` 与模板拟合 alternatives。
- S1 专项定位：L5 先验 + 组合轮廓/终板/前缘评分 + 几何先验 + `high/medium/low/very_low/out_of_fov` 分级与写入策略；低剂量/低置信默认不补出 S1。
- 真实 GT 基准：`f0233` 平均中心 2.36px（IoU 0.8998）、`f0003` 2.95px（0.8689）、`R01` 5.22px（0.9260）；20 帧合成整链偏移全部正确层级。

### Agent 运行时与安全
- Agent 任务体系完善：`annotate_vertebra`、`annotate_frame`、`track_frames`、`review`；观察预算、重复调用拦截、冲突检测、超时重试、token 预算、步骤上限与结构化 `model_rounds`。
- 新增 `adjust_annotation` 任务：选中已有 AI 草稿 + 自然语言描述（如“往左偏了一些”）做局部平移/旋转/缩放/拟合；受限工具集、仅可写目标层、保留模板来源/版本、支持撤销（`Agent：调整 L3 草稿`）。
- 安全不变量：仅写 `draft/source=llm`、不覆盖 confirmed/人工草稿、盲标 repeat 隔离、review 只读、每对象同时仅一个活动任务；OpenCode Go provider 支持（`x-opencode-session`）。
- 暂停/继续/取消/重试/接管完善；暂停等待当前步骤边界（`pause_pending`）；track_frames 预检、跳过已记录帧与按帧分组结果；任务历史与预览版本（32 个）可回放。

### 前端与交互
- AI 助手页：任务下拉说明、单椎体 L1–S1 目标选择器与阻断原因、批量跟踪预检、模型/草稿/只读/盲标状态、过程时间线（步骤回放/缩略图/耗时/token/定位候选置信度）、预览、结果跳转、待复核队列、撤销运行同步。
- 选中 AI 草稿标注后显示画布锚定浮动输入胶囊；confirmed/人工草稿显示锁定原因；Enter 发送/失败内联提示。
- Agent 调整标注时目标呼吸高亮，按 `adjust_candidate`/`fit_template` 事件实时绘制轮廓、before 轨迹与平滑过渡，暂停/完成状态区分，支持 reduced-motion；adjust 任务轮询 350ms。
- 视觉/可访问性：深色桌面风格、1024×640 无横向溢出、ARIA 状态与键盘操作、警告中文化、状态点形状+颜色双编码、定位标签拥挤时精简。

### 质量与文档
- Rust 测试：core 310 + api 31 + 2 integration + mcp 5 全通过；前端 42 个测试文件 / 340 项测试、typecheck 与 build 通过。
- 更新 `docs/agent.md`、`docs/tauri_setup.md`、`README.md`；版本统一提升至 `0.2.1`。
