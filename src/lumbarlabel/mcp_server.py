"""MCP server exposing LumbarLabel tools to LLM hosts.

Run:
    python -m lumbarlabel.mcp_server

The server speaks over stdio and wraps the same pure-Python core used by the
desktop application.  Writes are drafts only (``review_state="draft"``) and are
subject to the same transactional persistence and backup logic.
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

Workflow for direct visual annotation:
1. Call list_templates / get_frame_context to learn image size and template variants.
2. Call render_frame (often with grid=True) to see the enhanced frame.
3. Propose candidate transforms (cx, cy, lam, phi_deg, optional sign) via render_frame(candidates=[...]).
4. Inspect the returned overlay image; for a vertebra, use a zoomed crop (crop_bbox + zoom) if needed.
5. Iterate: adjust cx/cy/lam/phi_deg until the template outline matches the vertebra.
6. Call save_draft for each accepted candidate. Drafts require human confirmation in the desktop app.
Coordinates are original image pixels: x right, y down. lam is linear scale relative to the template.
"""
server = MCPServer("lumbarlabel", instructions=instructions)


@server.tool()
def list_subjects(data_root: str | None = None) -> list[dict]:
    """List subject folders under the data root (defaults to LUMBARLABEL_DATA_ROOT)."""
    return mcp_ops.list_subjects(data_root)


@server.tool()
def list_series(subject: str, data_root: str | None = None) -> list[dict]:
    """List image series (folders) of a subject."""
    return mcp_ops.list_series(subject, data_root)


@server.tool()
def list_frames(
    subject: str,
    series: str,
    status: str | None = None,
    limit: int = 40,
    offset: int = 0,
    data_root: str | None = None,
) -> dict:
    """List frames with annotation status; supports status filter and paging."""
    return mcp_ops.list_frames(
        subject,
        series,
        data_root=data_root,
        status=status,
        limit=limit,
        offset=offset,
    )


@server.tool()
def list_templates(
    subject: str,
    vertebra: str | None = None,
    data_root: str | None = None,
) -> dict:
    """List template variants (version, source image, angle, area, centroid, bbox)."""
    return mcp_ops.list_templates(subject, vertebra, data_root=data_root)


@server.tool()
def get_frame_context(
    subject: str,
    series: str,
    frame: str,
    data_root: str | None = None,
    previous_lookback: int = 20,
) -> dict:
    """Get image size, current annotations/missing records, templates and previous annotated frames."""
    return mcp_ops.get_frame_context(
        subject,
        series,
        frame,
        data_root=data_root,
        previous_lookback=previous_lookback,
    )


@server.tool()
def render_template(
    subject: str,
    vertebra: str,
    version: int | None = None,
    source: str | None = None,
    data_root: str | None = None,
) -> Any:
    """Render one vertebral template contour preview (returns image + metadata)."""
    meta = mcp_ops.render_template(
        subject, vertebra, version=version, source=source, data_root=data_root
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
    invert: bool | None = None,
    crop_bbox: list[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    grid_step: float | None = None,
    title: str = "",
    auto_crop: bool = False,
    data_root: str | None = None,
) -> Any:
    """Render enhanced frame with optional grid, existing annotations, and candidate template placements.

    Each candidate is a dict: {vertebra, cx, cy, lam, phi_deg, optional sign/template_version/template_source/color/detail}.
    For a zoomed inspection pass crop_bbox=[x0,y0,x1,y1] in original image pixels, or auto_crop=True
    to automatically crop around the rendered overlays (especially useful with one candidate).
    Returns the rendered image plus metadata (path, view_bbox, scale, grid_step).
    """
    meta = mcp_ops.render_frame(
        subject,
        series,
        frame,
        candidates=candidates,
        data_root=data_root,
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
    source: str = "llm",
    data_root: str | None = None,
) -> dict:
    """Save one candidate as a draft measurement in the frame JSON (never confirmed)."""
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
        source=source,
        data_root=data_root,
    )


@server.tool()
def save_drafts(
    subject: str,
    series: str,
    frame: str,
    candidates: list[dict],
    source: str = "llm",
    data_root: str | None = None,
) -> dict:
    """Save several candidates to a frame as drafts in one transaction (one JSON write)."""
    return mcp_ops.save_drafts(
        subject, series, frame, candidates, source=source, data_root=data_root
    )


@server.tool()
def mark_missing(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    reason: str = "occluded",
    note: str = "",
    data_root: str | None = None,
) -> dict:
    """Mark a vertebra as missing/not visible (reasons: out_of_view, occluded, blurred, endplate_not_visible, template_fail, other)."""
    return mcp_ops.mark_missing(
        subject, series, frame, vertebra, reason=reason, note=note, data_root=data_root
    )


@server.tool()
def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    vertebrae: list[str] | None = None,
    data_root: str | None = None,
    max_lookback: int = 30,
) -> dict:
    """Track candidates from the nearest previous annotated frame; returns proposals + NCC confidence (does not write)."""
    return mcp_ops.track_from_previous(
        subject,
        series,
        frame,
        vertebrae=vertebrae,
        data_root=data_root,
        max_lookback=max_lookback,
    )


@server.tool()
def get_qc_issues(
    subject: str,
    limit: int = 100,
    data_root: str | None = None,
) -> dict:
    """Scan a subject for suspicious annotations (angle/centroid/lambda/sign/edge)."""
    return mcp_ops.get_qc_issues(subject, data_root=data_root, limit=limit)


def main() -> None:
    server.run()


if __name__ == "__main__":
    main()
