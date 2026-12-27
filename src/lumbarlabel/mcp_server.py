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


instructions = """LumbarLabel annotation tools.

Subjects are resolved inside LUMBARLABEL_DATA_ROOT; pass a subject folder name or a path inside that root.

Workflow A (recommended when nearby annotations exist):
1. get_frame_context(message) to inspect image size, existing annotations, missing records, templates.
2. track_from_previous(subject, series, frame) returns per-vertebra candidates plus confidence/min_confidence/trusted/untracked/warnings (no write). Prefer confirmed anchors; long motion spans should be re-anchored every 20-30 frames or at posture changes.
3. render_frame(candidates=..., auto_crop=True, grid=True) to inspect the proposals visually.
4. Adjust low_confidence/trusted=false or visually misplaced vertebrae; any vertebra reported in untracked must be annotated visually (or re-anchored from another frame).
5. save_drafts(...) to write all accepted candidates as drafts in one transaction.
6. mark_missing(...) for vertebrae that are truly not visible.
7. A human must confirm drafts in the desktop app (F5 reloads external MCP writes).

Workflow B (no nearby annotation / tracking failed):
1. list_templates / render_template to learn template shape and variants (template_version + template_source).
2. render_frame(grid=True, show_existing=False) for an enhanced overview.
3. Propose (cx, cy, lam, phi_deg, optional sign) for each vertebra; render_frame with candidates and crop_bbox/zoom or auto_crop=True.
4. Iterate visual feedback until the contour matches the vertebra, then save_draft/save_drafts.
5. mark_missing for vertebrae outside view/not visible.

Rules:
- Coordinates are original image pixels: x right, y down. lam is linear scale relative to the template; phi_deg is rotation relative to template.
- Existing confirmed annotations are never overwritten by default; pass overwrite_confirmed=True only when explicitly intended.
- Missing records written through MCP are drafts too (source=llm); they need confirmation in the desktop app.
- All existing annotations are rendered green (confirmed) or dashed yellow (draft); missing records are listed in the image notes and metadata.
- Do not guess template versions: use list_templates / get_frame_context to see (version, source_image, area, angle).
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
def get_frame_context(
    subject: str,
    series: str,
    frame: str,
    previous_lookback: int = 20,
) -> dict:
    """Get image size, existing annotations/missing records, templates, and nearby annotated frames."""
    return mcp_ops.get_frame_context(
        subject, series, frame, previous_lookback=previous_lookback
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
def render_frame(
    subject: str,
    series: str,
    frame: str,
    candidates: list[dict] | dict | None = None,
    show_existing: bool = True,
    grid: bool = True,
    enhance: bool = True,
    invert: bool | None = None,
    crop_bbox: list[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    grid_step: float | None = None,
    title: str = "",
    auto_crop: bool = False,
) -> Any:
    """Render enhanced frame with optional grid, existing annotations, and candidate template placements.

    Each candidate is a dict: {vertebra, cx, cy, lam, phi_deg, optional sign/template_version/template_source/color/detail}.
    Use crop_bbox=[x0,y0,x1,y1] in original pixels or auto_crop=True (crops around candidates only)
    for a zoomed inspection. Output is capped by max_size. Existence/draft/confirmed states are
    distinguished in the rendered image and returned metadata.
    """
    meta = mcp_ops.render_frame(
        subject,
        series,
        frame,
        candidates=candidates,
        show_existing=show_existing,
        grid=grid,
        enhance=enhance,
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
def save_draft(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    cx: float,
    cy: float,
    lam: float,
    phi_deg: float,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    overwrite_confirmed: bool = False,
) -> dict:
    """Save one candidate as an LLM draft (source=llm, review_state=draft); confirmed records are protected."""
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
    """Save several candidates to a frame as LLM drafts atomically; duplicate vertebrae/confirmed conflicts are rejected."""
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
