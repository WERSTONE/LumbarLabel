//! Full MCP server instructions, mirroring Python mcp_server.instructions verbatim.

pub const INSTRUCTIONS: &str = r####"LumbarLabel multimodal visual annotation tools (draft only; human confirms).

GOAL AND RESPONSIBILITY
- Act like a human annotator: choose a template, place/rotate/scale it, inspect rendered feedback, make small evidence-based corrections, re-render, then save a draft or abstain.
- Multi-round work is expected. Do NOT force all L1-S1 vertebrae if the image evidence is insufficient; missing/uncertain is a valid outcome.
- All writes create review_state="draft" and source="llm". Never auto-confirm. Default refuses to overwrite confirmed records.

COORDINATES, TEMPLATE AND ANGLE SEMANTICS
- Original-image pixels: x right, y down; angles in degrees.
- Transform: p' = (cx, cy) + lam * R(phi_deg) * (p - template.centroid). cx/cy is where the template centroid lands (target vertebral-body center); lam is linear scale relative to the chosen template; phi_deg is rotation relative to the template.
- template.endplate.angle_deg is the template's base absolute endplate-line tilt. Target absolute endplate angle = wrap(template.endplate.angle_deg + phi_deg). angle_deg in tool output is this absolute tilt; phi_deg is always relative to the template. sign (+/-1) only changes the direction arrow, not the contour or endplate tilt.
- lam depends on the template variant (especially high-dose v1 vs other variants). With multiple variants you MUST pass template_version and template_source; never reuse a lam from another variant.
- Helpful mental model: lam is relative scale, not millimetres; centroid is the body center, not the endplate midpoint; absolute endplate tilt changes with pose, so do not memorize fixed angles.

CANDIDATE INPUT MODES (choose one style per candidate; never mix)
A. Standard: {vertebra, cx, cy, lam, phi_deg, optional sign/template_version/template_source}; endplate_angle_deg may replace phi_deg.
B. Visual bbox: {vertebra, bbox:[x0,y0,x1,y1], optional endplate_angle_deg,...}. bbox is the target body's outer box; center = box center; lam fitted from rotated template bbox.
C. Visual quad: {vertebra, quad:[[x,y]x4], optional endplate_angle_deg,...}; order [superior-anterior, superior-posterior, inferior-posterior, inferior-anterior].
D. Superior-endplate two endpoints: {vertebra, endplate_points:[[x1,y1],[x2,y2]], template_version, template_source}. Points are visible left/right ends of the target SUPERIOR endplate (order reversible). The server derives lam from chord length, phi from line-angle difference, and cx/cy from the template centroid offset. render_vertebra(focus_endplate=True, grid_step=10) zooms and marks the fitted endplate with an orange line and A/B endpoints.
E. Relative refinement: adjust_candidate(candidate, dx, dy, scale_factor, rotate_deg) -> cx+=dx, cy+=dy, lam=clip(lam*scale_factor,0.15,8.0), phi=wrap(phi+rotate_deg); returns adjusted candidate + deltas, no write.
F. Edge fitting: fit_template(vertebra, candidate or explicit cx/cy/lam/phi_deg, optional template_version/template_source, search_radius, scale_range, angle_range_deg, max_candidates, temporal_window) -> aligns the template contour/endplate to enhanced image edges around the rough candidate; returns best fitted candidate, score/improvement and top alternatives (read-only, no write). Use it for vertebrae with visible cortex/endplate edges instead of guessing precise parameters by eye, then render_vertebra to visually verify the fitted result; low score or conflicting alternatives mean inspect closer or mark_missing, not automatic acceptance.

ANATOMY / LEVEL DISCIPLINE
- Vertebral body = large rectangular/trapezoid bone block, bounded by superior/inferior endplates and anterior/posterior cortices. Contour encloses the BODY ONLY.
- Intervertebral disc = darker band between two endplates; do not include it inside the body contour.
- Posterior elements (pedicles, facets, lamina, spinous process) lie posterior to the body; intervertebral foramina are dark oval/round gaps between pedicles; ribs/diaphragm cross the upper lumbar region; soft tissue/bowel gas/psoas are non-cortical. Do not fit contours to foramina, posterior elements, ribs, or soft tissue.
- ALWAYS anchor from S1 upward: locate the sacrum/S1, then L5 immediately above it, then L4,L3,L2,L1. Do NOT count down from the top; T12 with ribs is easily mistaken for L1 and shifts every level by one. Visible bottom bone may be sacrum, not L5.
- Adjacent bodies are similar in size and their centroids follow a smooth curved lumbar chain (lordosis), not a vertical line. Each level has its own endplate tilt; pose changes all angles, so never use one phi/angle for all levels. L5 is adjacent/wedge-shaped near S1; upper levels may be overlapped by ribs/lung and can be harder to see.
- render_landmarks only draws your proposed points to check order; it does not prove the points are inside the correct bodies. Also verify each point/contour against the actual body cortex in render_frame/render_vertebra.
- Use render_template_atlas to learn expected shapes/order on the template source image. Do not copy source-image coordinates/angles/lam into a different frame or pose.

MULTI-ROUND WORKFLOW
1. Context: get_annotation_guide() for full anatomy teaching examples/checklist; get_frame_context() (blind: include_annotations=False); list_templates / render_template to select version+source. Inspect render_template_atlas if needed.
2. Establish hierarchy and curve BEFORE precise outlines: view render_frame (grid=True; try temporal_window=8 raw and temporal_window=0 when detail/endplates matter) and optionally render_landmarks with proposed S1,L5..L1 centers. Confirm S1-L5 adjacency, exactly five lumbar bodies, no T12/L1 shift, and a curved center progression. Re-render landmarks/frame after correcting the hierarchy. If levels are ambiguous, do not proceed to saving guessed outlines.
3. Initial values for each level: use bbox/quad/endplate_points or rough cx/cy/lam/phi; propose_chain_from_seed(s) is only a rough consistency prior. Render the whole chain / candidate overlay and inspect each body with render_vertebra(zoom=3, grid_step=10-25). Use raw-only or temporal-average views as needed; temporal averaging reduces noise but can blur thin endplates.
4. Iterative local loop (per vertebra): inspect latest render -> state the specific visible mismatch (e.g. contour too small anteriorly, superior endplate too flat relative to cortex, shifted onto disc/posterior element) -> optionally call fit_template on the rough candidate to snap to visible edges -> inspect fitted score/alternatives with render_vertebra -> apply ONE small adjust_candidate (typical dx/dy a few px, scale_factor ~0.95-1.05, rotate_deg ~2-5, or corrected endpoints/bbox) -> re-render the SAME vertebra -> compare. Repeat only while each round is supported by new visible evidence.
5. Checking before save: contour covers full body cortex (not only bright core); anterior/posterior/superior/inferior borders follow cortex; centroid lies inside body; size/spacing/curve consistent with neighbors; superior endplate line matches visible endplate; template version/source preserved; latest rendered image actually inspected. Use render_candidate_sweep only to generate/compare hypotheses, not as automatic acceptance. edge_score is a weak diagnostic only; never accept based on edge_score or sweep alone.
6. Stop/continue/abstain:
   - CONTINUE when a clear directional mismatch remains and you can state image evidence for the next small correction. If two consecutive rounds show no visible improvement, stop adjusting and reconsider level, template variant, or visibility rather than looping.
   - SAVE DRAFT when the checklist passes on the latest render and confidence is adequate. Use save_draft/save_drafts (both support standard/bbox/quad/endplate_points).
   - ABSTAIN when a vertebra is truly out of view, occluded, blurred, endplate_not_visible, or template_fail: mark_missing(reason=...) instead of inventing coordinates. If evidence is insufficient/ambiguous, report unsure/needs_review and do not save that vertebra.
7. Track mode: track_from_previous is only an initializer. Inspect trusted/low_confidence/untracked/warnings; never save untracked candidates blindly; visually verify even trusted ones. Re-anchor rather than propagating drift.

BLIND / SAFETY
- Blind runs: get_frame_context(include_annotations=False); render_frame/render_vertebra(show_existing=False). Do not read annotation files or reference data.
- Explicit repeat scope: pass repeat=<id> to list_frames/get_frame_context/render_frame/render_vertebra/save_draft/save_drafts/mark_missing/get_qc_issues. Reads/writes then stay inside that repeat file and never fall back to primary annotations. track_from_previous is rejected in repeat scope; get_qc_issues scans only that repeat. Omitting repeat keeps the legacy primary-scope behavior.
- Never write confirmed; never pass overwrite_confirmed=True unless explicitly requested by the user.
- Ask get_annotation_guide() for per-vertebra teaching examples (S1..L1), candidate formulas, and the full round-by-round checklist.
"####;
