"""Read-only pending-level inspection and cross-frame tracking preview."""
from __future__ import annotations

from pathlib import Path
from typing import Any

from .. import mcp_ops
from ..models import VERTEBRAE
from .config import (
    DEFAULT_TRACK_FRAMES,
    MAX_TRACK_FRAMES,
    _clamp_int,
)

def _pending_levels_for_frame(
    subject: str,
    series: str,
    frame: str,
    data_root: str | Path | None = None,
) -> tuple[list[str], str]:
    context = mcp_ops.get_frame_context(
        subject,
        series,
        frame,
        data_root=str(data_root) if data_root is not None else None,
        include_annotations=True,
    )
    raw_unrecorded = context.get("unrecorded") or []
    if isinstance(raw_unrecorded, (list, tuple, set)):
        unrecorded = {str(level) for level in raw_unrecorded}
    else:
        unrecorded = set()
    raw_templates = context.get("templates") or {}
    if isinstance(raw_templates, dict):
        template_levels = {
            str(level)
            for level, variants in raw_templates.items()
            if variants
        }
    elif isinstance(raw_templates, (list, tuple)):
        template_levels = {
            str(item.get("vertebra"))
            for item in raw_templates
            if isinstance(item, dict) and item.get("vertebra")
        }
    else:
        template_levels = set()
    pending = [
        level
        for level in VERTEBRAE
        if level in unrecorded and level in template_levels
    ]
    if pending:
        return pending, ""
    reason = "already_recorded" if not unrecorded else "no_template"
    return [], reason


def preview_track_frames(
    subject: str,
    series: str,
    frame: str,
    frame_count: int | None = DEFAULT_TRACK_FRAMES,
    *,
    data_root: str | Path | None = None,
) -> dict[str, Any]:
    requested = _clamp_int(
        frame_count, 1, MAX_TRACK_FRAMES, DEFAULT_TRACK_FRAMES
    )
    root = mcp_ops.resolve_subject(subject, data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    index = entry.images.index(image_path)
    target_images = entry.images[index + 1 : index + 1 + requested]
    frames: list[dict[str, Any]] = []
    total_pending = 0
    skipped_frames = 0
    for target in target_images:
        pending, reason = _pending_levels_for_frame(
            root.name, entry.name, target.name, root.parent
        )
        skipped = not pending
        if skipped:
            skipped_frames += 1
        total_pending += len(pending)
        frames.append(
            {
                "frame": target.name,
                "pending": pending,
                "skipped": skipped,
                "reason": reason,
            }
        )
    return {
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "requested_frame_count": requested,
        "frame_count": len(target_images),
        "total_pending": total_pending,
        "skipped_frames": skipped_frames,
        "frames": frames,
    }
