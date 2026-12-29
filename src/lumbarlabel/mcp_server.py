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


instructions = """LumbarLabel multimodal visual annotation tools (draft only; human confirms).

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
4. Iterative local loop (per vertebra): inspect latest render -> state the specific visible mismatch (e.g. contour too small anteriorly, superior endplate too flat relative to cortex, shifted onto disc/posterior element) -> apply ONE small adjust_candidate (typical dx/dy a few px, scale_factor ~0.95-1.05, rotate_deg ~2-5, or corrected endpoints/bbox) -> re-render the SAME vertebra -> compare. Repeat only while each round is supported by new visible evidence.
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
    repeat: str | None = None,
) -> dict:
    """List frames with annotation status (none/partial/draft/confirmed); optional repeat scopes reads to that blind repeat only."""
    return mcp_ops.list_frames(
        subject,
        series,
        status=status,
        limit=limit,
        offset=offset,
        repeat=repeat,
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
    repeat: str | None = None,
) -> dict:
    """Get image size, existing annotations/missing records, templates, and nearby annotated frames.

    Set include_annotations=False for blind visual annotation/evaluation: current
    annotations, missing records, status and nearby annotated frames are hidden.
    Pass repeat=<id> to read only that blind repeat (primary annotations never leak).
    """
    return mcp_ops.get_frame_context(
        subject,
        series,
        frame,
        previous_lookback=previous_lookback,
        include_annotations=include_annotations,
        repeat=repeat,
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
    repeat: str | None = None,
) -> Any:
    """Render enhanced frame with optional grid, existing annotations, and candidate template placements.

    Each candidate is a dict using one style: standard {vertebra, cx, cy, lam, phi_deg},
    bbox {vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?}, quad {vertebra, quad:[[x,y]x4]},
    or superior-endplate {vertebra, endplate_points:[[x1,y1],[x2,y2]]}, plus optional
    sign/template_version/template_source/color/detail. Visual candidates are resolved to
    cx/cy/lam/phi_deg automatically and echoed in metadata["candidates"].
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
        repeat=repeat,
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
    repeat: str | None = None,
) -> Any:
    """Render a single-vertebra visual workbench (template preview + zoomed local crop with candidate/centroid/direction/grid/params and existing status). candidate accepts standard params, bbox, quad, or endplate_points; returns image + metadata (path, view_bbox, resolved candidate, template info). Pass repeat=<id> for blind repeat-only existing overlays."""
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
        repeat=repeat,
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
    quad: list[list[float]] | None = None,
    endplate_points: list[list[float]] | None = None,
    endplate_angle_deg: float | None = None,
    overwrite_confirmed: bool = False,
    repeat: str | None = None,
) -> dict:
    """Save one candidate as an LLM draft (source=llm, review_state=draft); confirmed records are protected. Accepts one of: cx/cy/lam/phi_deg (or endplate_angle_deg), bbox, quad, or superior-endplate endplate_points; never mix styles. Pass repeat=<id> to write only that blind repeat."""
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
        quad=quad,
        endplate_points=endplate_points,
        endplate_angle_deg=endplate_angle_deg,
        source="llm",
        overwrite_confirmed=overwrite_confirmed,
        repeat=repeat,
    )


@server.tool()
def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: list[dict],
    overwrite_confirmed: bool = False,
    repeat: str | None = None,
) -> dict:
    """Save several candidates to a frame as LLM drafts atomically; each candidate accepts standard params, bbox, quad, or endplate_points (one style per candidate, never mix); duplicate vertebrae/confirmed conflicts are rejected. Pass repeat=<id> to write only that blind repeat."""
    return mcp_ops.save_drafts(
        subject,
        series,
        frame,
        candidates,
        source="llm",
        overwrite_confirmed=overwrite_confirmed,
        repeat=repeat,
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
    repeat: str | None = None,
) -> dict:
    """Mark a vertebra as missing/not visible (draft, source=llm). Reasons: out_of_view, occluded, blurred, endplate_not_visible, template_fail, other. Pass repeat=<id> to write only that blind repeat."""
    return mcp_ops.mark_missing(
        subject,
        series,
        frame,
        vertebra,
        reason=reason,
        note=note,
        overwrite_confirmed=overwrite_confirmed,
        source="llm",
        repeat=repeat,
    )


@server.tool()
def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    vertebrae: list[str] | None = None,
    max_lookback: int = 30,
    repeat: str | None = None,
) -> dict:
    """Track per-vertebra candidates from nearest annotated anchor frames (prefers confirmed); returns proposals + confidence, no write. Rejected when repeat is provided (blind scope cannot read primary anchors)."""
    return mcp_ops.track_from_previous(
        subject,
        series,
        frame,
        vertebrae=vertebrae,
        max_lookback=max_lookback,
        repeat=repeat,
    )


@server.tool()
def get_qc_issues(
    subject: str, limit: int = 100, repeat: str | None = None
) -> dict:
    """Scan a subject for suspicious annotations (angle/centroid/lambda/sign/edge). Pass repeat=<id> to scan only that blind repeat file."""
    return mcp_ops.get_qc_issues(
        subject, limit=limit, repeat=repeat
    )


def main() -> None:
    server.run()


if __name__ == "__main__":
    main()
