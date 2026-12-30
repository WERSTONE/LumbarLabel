//! Headless operations exposed through MCP for LLM-assisted annotation.
//!
//! Stable public facade mirroring `lumbarlabel/core/mcp_ops.py`.  All
//! state-changing functions go through [`crate::session::Session`]; LLM writes
//! are always draft (`review_state="draft"`) and never auto-confirm.

pub use crate::tracking::track_similarity;

pub use crate::mcp_data::{
    default_data_root, resolve_subject, resolve_series, resolve_frame, resolve_temporal_window,
    _resolve_temporal_window, list_subjects, list_series, list_frames, template_details,
    _template_details, summary_template, _summary_template, list_templates,
    list_templates_with_frame, enrich_template_hints, norm_source,
    _norm_source, template_matches_source, _template_matches_source, pick_template,
    _pick_template, measurement_summary, _measurement_summary, get_frame_context,
    get_qc_issues,
};

/// Python-name alias for `mcp_data._resolve_series` (delegates to `resolve_series`).
pub fn _resolve_series(
    root: &std::path::Path,
    series: &str,
) -> Result<crate::series::Series, String> {
    resolve_series(root, series)
}

/// Python-name alias for `mcp_data._resolve_frame` (delegates to `resolve_frame`).
pub fn _resolve_frame(
    series_entry: &crate::series::Series,
    frame: &str,
) -> Result<std::path::PathBuf, String> {
    resolve_frame(series_entry, frame)
}

pub use crate::mcp_candidates::{
    finite_number, _finite_number, normalize_transform, _normalize_transform, normalize_sign,
    _normalize_sign, candidate_from_bbox, candidate_from_bbox_with_context, candidate_from_quad,
    candidate_from_quad_with_context, candidate_from_endplate_points,
    candidate_from_endplate_points_with_context, resolve_candidate, _resolve_candidate,
    adjust_candidate,
};

pub use crate::template_fit::{fit_template, FitOptions};

pub use crate::mcp_chain::{
    propose_chain_from_seed, propose_chain_from_seeds, propose_chain_from_seeds_value,
};

pub use crate::mcp_render::{
    render_template_atlas, render_landmarks, render_grid, render_template,
    render_candidate_sweep, CandidateSweepOptions, GridOptions, LandmarksOptions,
    TemplateAtlasOptions, TemplateRenderOptions,
};

pub use crate::mcp_frame_render::{
    transformed_endplate_points, _transformed_endplate_points, render_frame, render_vertebra,
    RenderFrameOptions, RenderVertebraOptions,
};

pub use crate::mcp_drafts::{
    conflict_for, _conflict_for, raise_on_conflicts, _raise_on_conflicts, draft_measurement,
    _draft_measurement, draft_result, _draft_result, save_draft, save_drafts, mark_missing,
    MarkMissingOptions, SaveDraftOptions, MISSING_REASONS,
};

#[allow(non_upper_case_globals)]
pub use crate::mcp_drafts::_MISSING_REASONS;

pub use crate::mcp_tracking::track_from_previous;

pub use crate::mcp_guide::{get_annotation_guide, ANNOTATION_GUIDE};
