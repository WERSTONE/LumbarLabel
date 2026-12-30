//! Embedded multi-round visual annotation guide text.
//!
//! Mirrors ``lumbarlabel/core/mcp_guide.py``.  The guide is stored verbatim in
//! a raw string so long Chinese/English text is never truncated.

pub const ANNOTATION_GUIDE: &str = r###"LumbarLabel 多轮视觉标注指南 / VLM annotation guide
========================================================

0. 目标与原则
- 目标是得到可供人工确认的 draft，而不是单轮猜测或强行补齐所有椎体。像人工一样：先定位层级和脊柱曲线 → 给每节粗初值 → 看渲染 → 依据局部可见证据小幅调整 → 重渲染 → 保存草稿或弃权。
- 任何工具写入都只是 draft（review_state="draft", source="llm"）；最终由桌面端人工确认。默认拒绝覆盖 confirmed；除非用户明确要求，不要传 overwrite_confirmed=True。
- 多轮是正常流程；没有看到最新渲染图之前不要保存。看不清、遮挡、低剂量模糊或证据不足时，标记 missing 或报告 unsure/needs_review，不能编造精确坐标。

1. 坐标、变换与角度语义
- 原图像素坐标：x 向右、y 向下；角度单位为度。
- 模板轮廓有固定质心和模板基础终板角 template.endplate.angle_deg（无向直线角，wrap 到 [-90, 90]）。
- 测量变换：p' = (cx, cy) + lam * R(phi_deg) * (p - template.centroid)。
  - cx/cy：模板质心落在目标帧的位置，应位于目标椎体主体内部中心，不是终板弦中点。
  - lam：相对所选模板的线性缩放（面积按 lam² 变化），不是毫米绝对值。不同模板变体（尤其高/低剂量或不同来源）尺寸可能差很多，不能跨变体复用 lam。
  - phi_deg：相对模板基础角的旋转角。
  - 目标绝对终板角 angle_deg = wrap(template.endplate.angle_deg + phi_deg)。
  - sign (+1/-1) 只改变方向箭头朝向，不改变轮廓和终板倾角。
- 姿势会改变绝对终板角和像素位置：上腰段在屈曲/后伸时可明显上倾或变平，下腰段也可变平或负倾。不要把任何单帧的固定角度、坐标或中心线写成通用规律，也不要照搬 atlas 源图坐标。
- 模板 centroid/bbox/angle 属于模板源图坐标系，不能直接当作目标帧坐标。

2. 解剖层次与椎体识别（侧位腰椎）
- 椎体主体：位于前方的较大矩形/梯形骨块，由上下终板（cortical endplates）和前后骨皮质围成，内部可为骨小梁纹理。模板轮廓只包围椎体主体。
- 椎间盘：相邻两个终板之间的较暗带。轮廓上下缘应落在终板皮质线上，不要把暗椎间盘整个包进主体，也不要把终板读到暗带中间。
- 后方附件：椎弓根、关节突、椎板、棘突位于主体后方；椎间孔是椎弓根之间的暗椭圆/圆形透亮区。不要把轮廓扩到椎间孔、椎弓根、棘突或横突。
- 肋骨/横膈/肺底：上腰段（尤其 L1/L2 附近）有斜行肋骨影和膈肌重叠，容易伪装成终板或椎体边缘；沿结构追踪到椎体之外确认是肋骨后忽略。
- 软组织/肠气/腰大肌影：低对比条带或亮暗影，不是骨皮质。低剂量时用整帧概览与时域平均先找大结构，再局部核对。
- 脊柱是弯曲链：L1–L5 相邻、大小相近、质心沿平滑弯曲排列（不是竖直直线），相邻椎体间距大致协调。每节终板倾角不同，并随姿势整体变化；不要给所有椎体设同一 phi_deg，也不要用直线中心线硬套。
- 层级必须从骶骨/S1 向上数：S1 是下方较大的融合/三角形骶骨结构，其正上方紧邻 L5（常呈楔形、靠近髂嵴/骶骨），再向上 L4、L3、L2、L1。不要从顶部肋骨/胸椎向下数：T12 常带肋骨，极易被当成 L1 导致整链错一节。画面最下方可见骨块可能是骶骨而不是 L5。
- 可见序列不是总能完整读出：S1 可能模糊/被遮挡（可只作为锚点或按证据标 missing）；如果 L1 被肺底/肋骨严重遮挡或 L5/S1 边界不清，应说明不确定而不是强行猜。

3. 分椎体教学示例（合成教学例，非任何评测帧答案）
以下数值是虚构的例子，用来说明几何语义和判断方式；真实帧的角度、像素位置、lam 随对象、模板变体和姿势变化。

示例模板 T：基础终板角 template.endplate.angle_deg = -5°（模板源图的终板线略向下倾）。
- 若目标椎体上终板在图像中绝对倾角为 +20°（左端低右端高，y 随 x 增大而增大），则 phi_deg = wrap(20 - (-5)) = +25°。
- 若目标绝对终板角为 -15°，则 phi_deg = wrap(-15 - (-5)) = -10°。
- 不要直接把 phi_deg 当成图上量到的绝对角；工具返回的 angle_deg 才是绝对终板角。
- 若合成帧中目标椎体约 x=300..390, y=220..310（仅示例），bbox=[300,220,390,310] 的中心是 (345,265)；若模板旋转后外接框约 50×60 px，则 lam≈((90*50+90*60)/(50²+60²))≈0.82，中心不是终板端点。
- 错误初值示例：把模板基础角 -5° 当成目标角，phi=0，会把上终板摆平；或把 bbox 只框住明亮骨小梁核心（漏掉四周皮质），lam 会小 10–20%，轮廓盖不住皮质；或用脊椎直线中心线放 L1，会水平偏到前方软组织。
- 正确做法：先给粗位置/角度，渲染后观察上终板线与皮质线是否重合，再用小步 adjust_candidate 修正；必要时改用 endplate_points 从上终板两端反推。

逐节教学提示（形态是趋势，不是固定坐标/角度）：
- S1：融合骶骨，三角形/楔形，骶骨岬为前上缘；常作计数锚点。若严重模糊或 endplate 不可辨，不要伪造轮廓；可标 missing(blurred/endplate_not_visible) 或明确标注仅作锚点。
- L5：紧邻 S1 上方，最后一个活动椎体，常楔形且靠近髂嵴；上下终板倾角常与上腰段明显不同（随屈伸变化）。验算：L5 下方必须是 S1/骶骨，不能把 L5 放到骶骨上或漏掉 L5。
- L4：腰椎中部，椎体较大、近矩形；与 L3/L5 间距相近，质心沿弧线。确认前后皮质完整，别把后方椎间孔/棘突算进轮廓。
- L3：中部常见最清楚的一节，可作为种子；模板变体可能很多，必须显式 template_version/template_source。不要把高剂量模板的 lam 直接用于其他变体。
- L2：上腰段，上方接近肋骨/膈肌影；终板倾角通常处在腰椎过渡区，必须逐帧观察。与 L3 大小协调，注意不要整体上移到 L2–L3 椎间盘带。
- L1：最难之一，位于肺底/肋骨重叠处；上方是 T12（带肋骨）而非 L1。先确认 L1 与 L2 相邻、再验证 T12 不计入。上终板可能被肋骨/膈肌掩盖，仅凭模糊边缘不要强行给出高置信坐标；可换 raw/t8/denoise 视图、局部放大或 endplate_points，再决定微调或弃权。
- 相邻关系检查：确认每节轮廓中心连成平滑曲线、间距合理、相邻轮廓不过度重叠；但几何连贯不能替代对每节皮质的视觉核对。

4. 候选输入方式（每候选只选一种，不要混用）
A. 标准参数：{vertebra, cx, cy, lam, phi_deg, sign?, template_version?, template_source?}
   可用 endplate_angle_deg 代替 phi_deg（绝对值；不能与 phi_deg 同时给）。
B. bbox：{vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?, sign?, template_version?, template_source?}
   cx/cy=bbox 中心；phi=wrap(endplate_angle_deg - template.endplate.angle_deg)（省略时 0）；旋转模板外接框按最小二乘拟合 lam，钳位 [0.15,8.0]。bbox 须 x1>x0,y1>y0。
C. quad：{vertebra, quad:[[x,y]×4], endplate_angle_deg?, ...}，顺序 [上-前, 上-后, 下-后, 下-前]；上下边估计终板方向，端板对齐框拟合 lam。
D. 上终板两端点（角度/尺度精修推荐）：{vertebra, endplate_points:[[x1,y1],[x2,y2]], template_version?, template_source?}
   两点是目标椎体上终板可见的左右两端（顺序可反）；服务端由弦长求 lam、直线角差求 phi，并由模板质心相对弦中点偏移反推 cx/cy。render_vertebra(focus_endplate=True, grid_step=10) 用橙色上终板线 + A/B 端点放大检查。
E. 相对微调：adjust_candidate(candidate, dx, dy, scale_factor, rotate_deg) 返回新候选与 deltas，不写盘；保留模板/来源/sign。
- 多模板变体时必须显式 template_version 和 template_source；否则工具报错列出可用变体。
- 单条 save_draft 与批量 save_drafts 都支持 standard / bbox / quad / endplate_points；不要混用同一候选里的多种几何输入。
- 解析后的 cx/cy/lam/phi/angle/input_mode/lam_clamped 会回显在渲染和保存结果中；保存与渲染使用解析后的同一组参数。

5. 多轮流程（建议按阶段执行）
阶段 0：当前帧与模板
- 调用 get_annotation_guide 获取本指南；get_frame_context 看图像尺寸/模板/（非盲时）已有标注；list_templates / render_template / render_template_atlas 选模板版本和了解形态。盲评传 include_annotations=False。
阶段 1：先建立 S1→L1 层级与曲线（不要先抠轮廓）
- 用 render_frame(..., grid=True) 看整帧增强图；低剂量可对比 temporal_window=8（降噪但可能模糊细终板）与 temporal_window=0/3–5（保细节）；denoise 可开关对比。
- 提出 S1、L5、L4、L3、L2、L1 中心点，用 render_landmarks 画出并检查：S1 在 L5 下方、L5 紧邻 S1、五节腰椎完整、没有 T12 误计导致整体错位、中心沿弯曲链。render_landmarks 只验证点顺序，不验证点是否落在椎体主体内；必须继续用局部图确认每个点确实在目标椎体内。
- 发现层级问题先改层级/锚点并重渲染；层级未定时不要开始精修轮廓，更不要保存。
阶段 2：给每节初值
- 可用 bbox/quad/endplate_points 或粗略 cx/cy/lam/phi；已有可靠种子时 propose_chain_from_seed(s) 给出粗链初值（仅几何先验，不能照抄）。
- 用 render_frame(candidates=..., auto_crop=True) 看整链覆盖；逐节用 render_vertebra(zoom=3, grid_step=10–25) 看单椎体工作台。
阶段 3：逐节“观察→微调→重渲染”
- 每次看最新渲染后，先说出具体可见依据（例如“轮廓前缘比皮质短 15px”“上终板线比亮线平，右端低 6px”“质心偏到椎间盘带”），再做一次小幅 adjust_candidate（dx/dy 数像素、scale_factor 约 0.95–1.05、rotate_deg 约 2–5）或修正 bbox/端点。
- 微调后必须重新渲染同一椎体并重新看图比较；不要凭计算连续改多轮而不看反馈。
- render_candidate_sweep 只用于生成角度/尺度假设供视觉比较，不是自动验收；edge_score 在该低剂量数据上区分度弱，只作附注，不能单独作为接受门槛。
- track_from_previous 只是初值：检查 trusted/low_confidence/untracked/warnings；trusted=true 也要看图核对，low_confidence/trusted=false 必须重查，untracked 不能保存。
阶段 4：继续 / 停止 / 弃权
- 继续（CONTINUE）：最新图显示明确、可用图像证据描述的方向性误差，且下一小步能改善时继续；若连续两轮同向调整无改善，停止微调，重查层级、模板变体、视图或可见性，不要无限循环。
- 停止并保存（SAVE DRAFT）：轮廓完整覆盖该椎体主体四周皮质；上下终板贴合皮质/终板线；质心在主体内；相邻椎体大小、间距、顺序和弯曲链合理；上终板方向/端点与可见线一致；模板版本/来源正确；并且你确实看过最新渲染图。然后 save_draft/save_drafts 保存 draft。
- 弃权（ABSTAIN）：确实出视野/遮挡/模糊/终板不可见/模板失败时用 mark_missing 并给准确 reason（out_of_view/occluded/blurred/endplate_not_visible/template_fail/other）；证据不足但不确定是否应缺失时，明确报告 unsure/needs_review，不保存该椎体，不要为了凑齐 6 节编造坐标。缺失/草稿也需人工确认。
- 注：S1 在部分帧仅作层级锚点时，若其自身不可见也按证据标明，不要假设它自动正确。

6. 逐轮检查清单（每次保存前）
[ ] 层级：S1 锚定、L5-S1 相邻、L1–L5 计数正确、T12/肋骨未误算。
[ ] 主体：轮廓在椎体主体上，未包含椎间盘/椎间孔/椎弓根/棘突/软组织。
[ ] 边界：前/后/上/下缘贴合皮质；终板线在上终板亮线/暗带界面而非暗带中央。
[ ] 中心与尺度：质心在主体内合理位置；lam 与相邻节段和模板变体一致；bbox 覆盖完整皮质而不只是亮核。
[ ] 曲线：相邻质心沿平滑弯曲链、间距合理、未与邻节严重重叠。
[ ] 角度：angle_deg 为绝对终板角、phi 相对模板；与当前帧可见终板一致（不照搬其他帧/atlas 角度）。
[ ] 反馈：本轮做过渲染并看过最新图；必要时对比 raw/t8/denoise；未用 edge_score 或 sweep 单独宣称通过。
[ ] 安全：仅写 draft；模板 version/source 保留；未未授权 overwrite_confirmed。

7. 工具速查
- 观察：get_frame_context, list_templates, render_template, render_template_atlas, render_grid, render_frame, render_vertebra, render_landmarks
- 候选：bbox / quad / endplate_points / 标准参数；adjust_candidate；render_candidate_sweep（假设对比）
- 初值：propose_chain_from_seed / propose_chain_from_seeds；track_from_previous（均需视觉核对）
- 写入：save_draft / save_drafts（仅 draft）, mark_missing（缺失草稿）
- 质检：get_qc_issues；盲评时所有观察工具传 show_existing=False / include_annotations=False，且不要读取任何 GT 文件。
"###;

/// Return the complete visual annotation guide/checklist as plain text.
pub fn get_annotation_guide() -> String {
    ANNOTATION_GUIDE.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_preserves_full_text_and_key_phrases() {
        let guide = get_annotation_guide();
        assert_eq!(guide, ANNOTATION_GUIDE);
        assert!(guide.len() > 4000);
        for phrase in [
            "多轮视觉标注指南",
            "endplate_points",
            "adjust_candidate",
            "propose_chain_from_seed / propose_chain_from_seeds",
            "get_qc_issues",
            "raw/t8/denoise",
            "未未授权 overwrite_confirmed",
            "track_from_previous",
        ] {
            assert!(guide.contains(phrase), "missing phrase: {phrase}");
        }
        assert!(guide.ends_with("且不要读取任何 GT 文件。\n"));
    }
}
