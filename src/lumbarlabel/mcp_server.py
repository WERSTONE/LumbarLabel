"""MCP server exposing LumbarLabel tools to LLM hosts.

Run:
    python -m lumbarlabel.mcp_server

The server speaks over stdio and wraps the same pure-Python core used by the
desktop application.  Allowed subjects are restricted to LUMBARLABEL_DATA_ROOT
(unless LUMBARLABEL_ALLOW_ANY_PATH=1).  Writes are drafts only
(``review_state="draft"``, ``source="llm"``) and never auto-confirm; overwriting
a confirmed annotation requires explicit ``overwrite_confirmed=True``.
"""
from __future__ import annotations

from typing import Any

try:  # mcp >= 2.x
    from mcp.server.mcpserver import Image, MCPServer
except ImportError:  # pragma: no cover - mcp 1.x compatibility
    from mcp.server.fastmcp import FastMCP as MCPServer, Image  # type: ignore

from .core import mcp_ops


def _image(path: str):
    return Image(path=path)


instructions = """LumbarLabel visual annotation tools for multimodal models.

COORDINATES AND TRANSFORM
- All coordinates are original-image pixels: x increases to the right, y increases downward; angles are degrees.
- A measurement maps the template contour by p' = (cx, cy) + lam * R(phi_deg) * (p - template.centroid).
  cx/cy are the target vertebral-body center (template centroid landing point), lam is linear scale relative
  to the template, phi_deg is rotation relative to the template. target endplate angle = wrap(template angle + phi_deg).
  sign (+1/-1) only flips the direction arrow.
- Existing annotations render green solid = confirmed, yellow dashed = draft; candidates are colored solid lines.
  Missing records appear in image notes and returned metadata.

CANDIDATE INPUT MODES (choose one per candidate; do not mix)
A. Standard parameters: {vertebra, cx, cy, lam, phi_deg, optional sign/template_version/template_source}.
B. Visual box: {vertebra, bbox:[x0,y0,x1,y1], optional endplate_angle_deg, sign/template_version/template_source}.
   bbox is the approximate target outer box in original pixels (x1>x0, y1>y0). The server derives
   cx/cy from the box center, phi_deg = wrap(endplate_angle_deg - template.endplate.angle_deg) (0 if omitted),
   and fits lam from the rotated template bounding box dimensions vs the target box width/height with
   least squares, clamped to [0.15, 8.0].
C. Visual quad: {vertebra, quad:[[x,y] x4], optional endplate_angle_deg, sign/template_version/template_source}.
   Corner order = [superior-anterior, superior-posterior, inferior-posterior, inferior-anterior].
   Superior/inferior edges estimate endplate direction and lam is fitted to the endplate-aligned template box.
D. **Endplate two endpoints (recommended for angle accuracy)**:
   {vertebra, endplate_points:[[x1,y1],[x2,y2]], sign?, template_version, template_source}.
   The two points are the visible left/right ends of the SUPERIOR endplate line. The server computes
   lam from the endplate chord length ratio, phi_deg from the line-angle difference, and cx/cy by
   transforming the template centroid offset — so rotation, scale and center are all derived from one
   explicit line. Orange line with A/B endpoints in render_vertebra shows the fitted superior endplate;
   use render_vertebra(focus_endplate=True, grid_step=10) to zoom on it.
E. endplate_angle_deg may be paired with cx/cy/lam instead of phi_deg (absolute target endplate angle).
ANGLE SEMANTICS: angle_deg = absolute upper-endplate line tilt (wrapped -90..90); phi_deg = rotation
relative to template's base endplate angle; sign only flips the direction arrow and does NOT change the
contour or endplate tilt. Never confuse the arrow direction with the endplate tilt line.
- If a vertebra has multiple template variants, you MUST pass template_version and template_source; the tool
  raises an error listing available variants otherwise. Never reuse a lam value computed for a high-dose
  template on a low-dose template (their areas/linear sizes differ greatly).
- After any candidate exists, prefer adjust_candidate(candidate, dx, dy, scale_factor, rotate_deg) for relative
  refinement: cx+=dx, cy+=dy, lam=clip(lam*scale_factor, 0.15, 8.0), phi=wrap(phi+rotate_deg). It returns an
  adjusted standard candidate plus deltas (no write). Do not make the model recompute all numbers by hand.

RECOMMENDED VISUAL WORKFLOW (every frame)
1. get_frame_context(subject, series, frame) to read image size, existing annotations/missing records,
   templates, and nearby annotated frames.
2. list_templates / render_template to learn template shape, angle, area, bbox and (version, source).
   Never guess template versions; select explicit template_version/template_source when variants exist.
3. COARSE-TO-FINE GRID LOCALISATION (recommended when starting from vision):
   a) render_grid(subject, series, frame, rows=4, cols=4) returns an enhanced overview with labeled cells A1..
      and each cell's original-pixel bbox in metadata.
   b) Pick the cell containing the target vertebra; call render_grid(bbox=that cell's bbox, rows=4, cols=4)
      to zoom. Repeat 2-4 levels until 1-2 cells (~20-40 original px) cover the vertebral body or a corner.
   c) Read corner coordinates from the grid borders/labels and cell bboxes, then form a quad (4 corners) or bbox.
      Do not guess absolute coordinates from a downscaled full frame.
3b. render_vertebra(subject, series, frame, vertebra, candidate={quad/bbox/...}, zoom=3, grid_step=25) gives a
   single-vertebra workbench: template preview on the left, high-magnification local crop with candidate
   contour/centroid/direction arrow/original-pixel grid and current params/status on top. For fine checking set
   grid_step=10-15. Use quad/bbox candidates or cx/cy/lam/phi_deg.
3c. LEVEL ANCHOR CHECK (prevents off-by-one): before annotating endplates, call render_landmarks with your proposed centers for S1, L5, L4, L3, L2, L1 (e.g. [{"label":"S1","x":..,"y":..}, ...]) and inspect the rendered image: S1 must lie below L5, L5 immediately above S1 with a wedge shape, L1–L5 evenly connected, no missed/extra thoracic rib level above. Fix points and re-render until order is confirmed.
4. If using track_from_previous, inspect trusted/low_confidence/untracked/warnings: low_confidence or
   trusted=false candidates are only hints and must be visually checked/adjusted; untracked vertebrae must be
   annotated visually or re-anchored, never saved blindly.
5. ANATOMY: vertebral bodies are the large roughly rectangular blocks ANTERIOR to the posterior elements
   (pedicles, dark oval foramina, facets, spinous processes). Do not place contours on foramina/posterior
   elements/soft tissue. ALWAYS anchor levels from the BOTTOM: find the sacrum/S1 (large fused/triangular
   bone at the lower end) first; the vertebra immediately above it is L5, then count UP L4, L3, L2, L1.
   Do NOT count down from the top: T12 above L1 (often with ribs) is easy to mistake for L1 and causes an
   off-by-one shift. Adjacent vertebrae should be similar in size and form a smooth curved chain (the
   lumbar spine is not a straight vertical column). Each level has its own endplate angle (L1 often more
   upward/positive, L5 clearly tilted downward/negative) — never use the same phi for all levels.
   Use render_template_atlas(subject, template_version=1) as a shape/order reference: its notes say to
   start at S1 and count up (T12 is not in the atlas).
6. Inspect the rendered image carefully against the checklist: contour sits on the target vertebra (not a
   neighboring vertebra/soft tissue); anterior/posterior/superior/inferior edges follow the cortex; centroid is
   inside the vertebral body; size is consistent with adjacent vertebrae; endplate direction/arrow is reasonable.
6b. If one vertebra (e.g. L3) looks reliable, call propose_chain_from_seed with that candidate to generate rough initial placements for all levels from the template atlas layout (preserves spine curve/relative geometry; blind-safe). If 2-4 vertebrae are reliable, use propose_chain_from_seeds(seeds=[...]) which fits similarity + linear phi trend; re-run it with all reliable vertebrae to extrapolate L1/L5 starts. Then render/inspect and adjust every vertebra — do not trust chain angles/scales blindly because flexion changes each level differently.
6c. When angle/scale is uncertain, call render_candidate_sweep(vertebra, candidate, angle_offsets, scale_factors) to render a same-crop contact sheet (defaults -25/0/+25 deg x 0.92/1.0/1.08); pick the best tile_id and feed its candidate back. For L1/L2 in flexed/rotated frames use wider angles [-30,-15,0,15,30]: L1 upper endplate can be strongly upward-tilted (+20..40 deg); do not accept a flat angle or assume L1 is flatter than L2. Contour should cover the full vertebral body including cortex, not just the bright core (otherwise lam is ~10% too small).
7. Refine with adjust_candidate (small dx/dy/scale_factor/rotate_deg) or a corrected bbox, then render again.
   Every iteration must include a fresh look at the new image; do not guess blindly or reuse stale conclusions.
8. When the contour fits, call save_drafts(...) (or save_draft) to write drafts (review_state="draft",
   source="llm"). A human confirms in the desktop app (F5 reloads external MCP writes).
9. For vertebrae truly not visible/out of view/occluded/blurred/endplate_not_visible/template_fail, call
   mark_missing(...) with an appropriate reason; do not force-save a bad annotation.
10. If uncertain or unable to see clearly after refinement, report unsure/low confidence instead of saving.

SAFETY RULES
- Do not blindly guess. Look at the latest rendered image before every save.
- Unless the user explicitly requests it, never pass overwrite_confirmed=True; confirmed annotations are protected.
- All MCP writes are drafts only; missing records are drafts too and need desktop confirmation.
- Keep template_version/template_source when selected; invalid numbers (non-finite, lam<=0, bad bbox) must be fixed.
- Call render_template_atlas(subject, template_version=1) to see all selected templates overlaid on their source image (safe in blind mode); useful for level/shape identification.
- Call get_annotation_guide() for the complete visual annotation system prompt/checklist at any time.
"""
server = MCPServer("lumbarlabel", instructions=instructions)


@server.tool()
def list_subjects() -> list[dict]:
    """List subject folders under LUMBARLABEL_DATA_ROOT."""
    return mcp_ops.list_subjects()


@server.tool()
def list_series(subject: str) -> list[dict]:
    """List image series (folders) of a subject."""
    return mcp_ops.list_series(subject)


@server.tool()
def list_frames(
    subject: str,
    series: str,
    status: str | None = None,
    limit: int = 40,
    offset: int = 0,
) -> dict:
    """List frames with annotation status (none/partial/draft/confirmed); supports filter and paging."""
    return mcp_ops.list_frames(
        subject, series, status=status, limit=limit, offset=offset
    )


@server.tool()
def list_templates(subject: str, vertebra: str | None = None) -> dict:
    """List template variants (version, source image, angle, area, centroid, bbox, active flag)."""
    return mcp_ops.list_templates(subject, vertebra)


@server.tool()
def get_annotation_guide() -> str:
    """Return the full visual annotation guide/checklist (plain text) for any MCP client/model."""
    return mcp_ops.get_annotation_guide()


@server.tool()
def propose_chain_from_seed(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    candidate: dict | None = None,
    cx: float | None = None,
    cy: float | None = None,
    lam: float | None = None,
    phi_deg: float | None = None,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
) -> dict:
    """Propose rough placements for all vertebrae from one confident seed vertebra using template atlas geometry (blind-safe, no frame annotation read). Always render and refine each proposal visually."""
    return mcp_ops.propose_chain_from_seed(
        subject,
        series,
        frame,
        vertebra,
        candidate=candidate,
        cx=cx,
        cy=cy,
        lam=lam,
        phi_deg=phi_deg,
        sign=sign,
        template_version=template_version,
        template_source=template_source,
    )


@server.tool()
def adjust_candidate(
    candidate: dict,
    dx: float = 0.0,
    dy: float = 0.0,
    scale_factor: float = 1.0,
    rotate_deg: float = 0.0,
) -> dict:
    """Relatively adjust a standard candidate without writing: cx+=dx, cy+=dy, lam*=scale_factor (clamped 0.15..8), phi_deg+=rotate_deg (wrapped). Returns adjusted candidate + deltas."""
    return mcp_ops.adjust_candidate(
        candidate,
        dx=dx,
        dy=dy,
        scale_factor=scale_factor,
        rotate_deg=rotate_deg,
    )


@server.tool()
def get_frame_context(
    subject: str,
    series: str,
    frame: str,
    previous_lookback: int = 20,
    include_annotations: bool = True,
) -> dict:
    """Get image size, existing annotations/missing records, templates, and nearby annotated frames.

    Set include_annotations=False for blind visual annotation/evaluation: current
    annotations, missing records, status and nearby annotated frames are hidden.
    """
    return mcp_ops.get_frame_context(
        subject,
        series,
        frame,
        previous_lookback=previous_lookback,
        include_annotations=include_annotations,
    )


@server.tool()
def render_template(
    subject: str,
    vertebra: str,
    version: int | None = None,
    source: str | None = None,
) -> Any:
    """Render one vertebral template contour preview (returns image + metadata)."""
    meta = mcp_ops.render_template(subject, vertebra, version=version, source=source)
    return [_image(meta["path"]), meta]


@server.tool()
def propose_chain_from_seeds(
    subject: str,
    series: str,
    frame: str,
    seeds: list[dict],
) -> dict:
    """Propose rough placements from >=2 seed candidate dicts using similarity fit + linear angle trend (blind-safe, no write)."""
    return mcp_ops.propose_chain_from_seeds(subject, series, frame, seeds)


@server.tool()
def render_candidate_sweep(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    candidate: dict,
    angle_offsets: list[float] | None = None,
    scale_factors: list[float] | None = None,
    temporal_window: int | None = None,
    denoise: bool = True,
    grid: bool = False,
    tile_size: int = 300,
) -> Any:
    """Render a same-crop contact sheet of angle/scale variants for a candidate; returns image + tiles/candidates metadata."""
    kwargs = {
        "candidate": candidate,
        "temporal_window": temporal_window,
        "denoise": denoise,
        "grid": grid,
        "tile_size": tile_size,
    }
    if angle_offsets is not None:
        kwargs["angle_offsets"] = angle_offsets
    if scale_factors is not None:
        kwargs["scale_factors"] = scale_factors
    meta = mcp_ops.render_candidate_sweep(
        subject, series, frame, vertebra, **kwargs
    )
    return [_image(meta["path"]), meta]


@server.tool()
def render_frame(
    subject: str,
    series: str,
    frame: str,
    candidates: list[dict] | dict | None = None,
    show_existing: bool = True,
    grid: bool = True,
    enhance: bool = True,
    denoise: bool = True,
    temporal_window: int | None = None,
    invert: bool | None = None,
    crop_bbox: list[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    grid_step: float | None = None,
    title: str = "",
    auto_crop: bool = False,
) -> Any:
    """Render enhanced frame with optional grid, existing annotations, and candidate template placements.

    Each candidate is a dict: {vertebra, cx, cy, lam, phi_deg, optional sign/template_version/template_source/color/detail}
    or {vertebra, bbox:[x0,y0,x1,y1], optional endplate_angle_deg, sign, template_version, template_source}.
    bbox candidates are resolved to cx/cy/lam/phi_deg automatically and echoed in metadata["candidates"].
    Use crop_bbox=[x0,y0,x1,y1] in original pixels or auto_crop=True (crops around candidates only)
    for a zoomed inspection. Output is capped by max_size. Existence/draft/confirmed states are
    distinguished in the rendered image and returned metadata. Prefer render_vertebra for single-vertebra
    high-magnification visual workbench inspection.
    """
    meta = mcp_ops.render_frame(
        subject,
        series,
        frame,
        candidates=candidates,
        show_existing=show_existing,
        grid=grid,
        enhance=enhance,
        denoise=denoise,
        temporal_window=temporal_window,
        invert=invert,
        crop_bbox=crop_bbox,
        zoom=zoom,
        max_size=max_size,
        grid_step=grid_step,
        title=title,
        auto_crop=auto_crop,
    )
    return [_image(meta["path"]), meta]


@server.tool()
def render_template_atlas(
    subject: str,
    template_version: int | None = None,
    template_source: str | None = None,
    max_size: int = 1100,
    grid: bool = False,
    denoise: bool = True,
) -> Any:
    """Render all selected templates on their source image (or a preview contact sheet).

    Safe in blind mode (reads templates only, never frame annotations). Useful
    to learn expected vertebral shapes, angles, relative sizes and level order.
    """
    meta = mcp_ops.render_template_atlas(
        subject,
        template_version=template_version,
        template_source=template_source,
        max_size=max_size,
        grid=grid,
        denoise=denoise,
    )
    return [_image(meta["path"]), meta]


@server.tool()
def render_landmarks(
    subject: str,
    series: str,
    frame: str,
    landmarks: list[dict],
    bbox: list[float] | None = None,
    zoom: float | None = None,
    grid: bool = True,
    max_size: int = 1000,
    temporal_window: int | None = None,
    denoise: bool = True,
) -> Any:
    """Render labeled point markers (e.g. S1/L5/L4/L3/L2/L1 centers) on the enhanced frame to verify level order before template placement. Blind-safe, no write."""
    meta = mcp_ops.render_landmarks(
        subject,
        series,
        frame,
        landmarks,
        bbox=bbox,
        zoom=zoom,
        grid=grid,
        max_size=max_size,
        temporal_window=temporal_window,
        denoise=denoise,
    )
    return [_image(meta["path"]), meta]


@server.tool()
def render_grid(
    subject: str,
    series: str,
    frame: str,
    bbox: list[float] | None = None,
    rows: int = 4,
    cols: int = 4,
    max_size: int = 900,
    denoise: bool = True,
    temporal_window: int | None = None,
    title: str = "",
) -> Any:
    """Render a coarse-to-fine labeled grid over the frame or a sub-region.

    Cells are labeled A1.. and returned in metadata with original-image bboxes.
    Recursively call render_grid(bbox=chosen_cell.bbox) to zoom in until a
    single vertebral body or corner occupies a small grid area, then read
    coordinates from the cell labels and propose quad/bbox/transform candidates.
    """
    meta = mcp_ops.render_grid(
        subject,
        series,
        frame,
        bbox=bbox,
        rows=rows,
        cols=cols,
        max_size=max_size,
        denoise=denoise,
        temporal_window=temporal_window,
        title=title,
    )
    return [_image(meta["path"]), meta]


@server.tool()
def render_vertebra(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    candidate: dict | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    zoom: float = 3.0,
    grid_step: float = 25.0,
    show_existing: bool = True,
    denoise: bool = True,
    temporal_window: int | None = None,
    focus_endplate: bool = False,
) -> Any:
    """Render a single-vertebra visual workbench (template preview + zoomed local crop with candidate/centroid/direction/grid/params and existing status). candidate accepts standard params or bbox+endplate_angle_deg; returns image + metadata (path, view_bbox, resolved candidate, template info)."""
    meta = mcp_ops.render_vertebra(
        subject,
        series,
        frame,
        vertebra,
        candidate=candidate,
        template_version=template_version,
        template_source=template_source,
        zoom=zoom,
        grid_step=grid_step,
        show_existing=show_existing,
        denoise=denoise,
        temporal_window=temporal_window,
        focus_endplate=focus_endplate,
    )
    return [_image(meta["path"]), meta]


@server.tool()
def save_draft(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    cx: float | None = None,
    cy: float | None = None,
    lam: float | None = None,
    phi_deg: float | None = None,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    bbox: list[float] | None = None,
    endplate_angle_deg: float | None = None,
    overwrite_confirmed: bool = False,
) -> dict:
    """Save one candidate as an LLM draft (source=llm, review_state=draft); confirmed records are protected. Accepts either cx/cy/lam/phi_deg or bbox (+ optional endplate_angle_deg)."""
    return mcp_ops.save_draft(
        subject,
        series,
        frame,
        vertebra,
        cx,
        cy,
        lam,
        phi_deg,
        sign=sign,
        template_version=template_version,
        template_source=template_source,
        bbox=bbox,
        endplate_angle_deg=endplate_angle_deg,
        source="llm",
        overwrite_confirmed=overwrite_confirmed,
    )


@server.tool()
def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: list[dict],
    overwrite_confirmed: bool = False,
) -> dict:
    """Save several candidates to a frame as LLM drafts atomically; each candidate accepts standard params or bbox+endplate_angle_deg; duplicate vertebrae/confirmed conflicts are rejected."""
    return mcp_ops.save_drafts(
        subject,
        series,
        frame,
        candidates,
        source="llm",
        overwrite_confirmed=overwrite_confirmed,
    )


@server.tool()
def mark_missing(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    reason: str = "occluded",
    note: str = "",
    overwrite_confirmed: bool = False,
) -> dict:
    """Mark a vertebra as missing/not visible (draft, source=llm). Reasons: out_of_view, occluded, blurred, endplate_not_visible, template_fail, other."""
    return mcp_ops.mark_missing(
        subject,
        series,
        frame,
        vertebra,
        reason=reason,
        note=note,
        overwrite_confirmed=overwrite_confirmed,
        source="llm",
    )


@server.tool()
def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    vertebrae: list[str] | None = None,
    max_lookback: int = 30,
) -> dict:
    """Track per-vertebra candidates from nearest annotated anchor frames (prefers confirmed); returns proposals + confidence, no write."""
    return mcp_ops.track_from_previous(
        subject,
        series,
        frame,
        vertebrae=vertebrae,
        max_lookback=max_lookback,
    )


@server.tool()
def get_qc_issues(subject: str, limit: int = 100) -> dict:
    """Scan a subject for suspicious annotations (angle/centroid/lambda/sign/edge)."""
    return mcp_ops.get_qc_issues(subject, limit=limit)


def main() -> None:
    server.run()


if __name__ == "__main__":
    main()
