"""Headless operations exposed through MCP for LLM-assisted annotation.

All state-changing functions go through :class:`Session` so they share the
desktop app's persistence, backup, and rollback behaviour.  LLM writes are
always draft (``review_state="draft"``) and never auto-confirm.

This module is the stable public facade; implementations are organised by
responsibility in the neighboring ``mcp_*`` modules.
"""
from __future__ import annotations

from typing import Any, Sequence

from .tracking import track_similarity

from .mcp_data import (
    default_data_root,
    resolve_subject,
    _resolve_temporal_window,
    _resolve_series,
    _resolve_frame,
    list_subjects,
    list_series,
    list_frames,
    _template_details,
    _summary_template,
    list_templates,
    _norm_source,
    _template_matches_source,
    _pick_template,
    _measurement_summary,
    get_frame_context,
    get_qc_issues,
)
from .mcp_candidates import (
    _finite_number,
    _normalize_transform,
    _normalize_sign,
    candidate_from_bbox,
    candidate_from_quad,
    candidate_from_endplate_points,
    _resolve_candidate,
    adjust_candidate,
)
from .mcp_chain import (
    propose_chain_from_seed,
    propose_chain_from_seeds,
)
from .mcp_render import (
    render_template_atlas,
    render_landmarks,
    render_grid,
    render_template,
    render_candidate_sweep,
)
from .mcp_frame_render import (
    _transformed_endplate_points,
    render_frame,
    render_vertebra,
)
from .mcp_drafts import (
    _conflict_for,
    _raise_on_conflicts,
    _draft_measurement,
    _draft_result,
    save_draft,
    save_drafts,
    _MISSING_REASONS,
    mark_missing,
)
from .mcp_tracking import track_from_previous as _track_from_previous
from .mcp_guide import ANNOTATION_GUIDE, get_annotation_guide


def track_from_previous(
    subject: str,
    series: str,
    frame: str,
    *,
    vertebrae: Sequence[str] | None = None,
    data_root: str | None = None,
    max_lookback: int = 30,
    repeat: str | None = None,
) -> dict:
    """Track template placements from the nearest annotated anchor frame.

    Each requested vertebra is resolved independently: prefer the nearest
    confirmed annotation anchor within ``max_lookback`` frames; if none exists
    fall back to a draft anchor and mark ``anchor_is_draft``. Returns candidate
    transforms plus per-anchor confidence statistics (does not write).
    """
    return _track_from_previous(
        subject,
        series,
        frame,
        vertebrae=vertebrae,
        data_root=data_root,
        max_lookback=max_lookback,
        similarity=track_similarity,
        repeat=repeat,
    )
