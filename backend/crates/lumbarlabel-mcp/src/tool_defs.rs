//! MCP tool definitions (names, descriptions and JSON Schemas).
//!
//! Mirrors the original Python MCP tool set plus the Rust-side fitting helper.

use serde_json::{json, Value};

fn opt_string(desc: &str) -> Value {
    json!({
        "anyOf": [{"type": "string"}, {"type": "null"}],
        "default": null,
        "description": desc
    })
}

fn opt_int(desc: &str) -> Value {
    json!({
        "anyOf": [{"type": "integer"}, {"type": "null"}],
        "default": null,
        "description": desc
    })
}

fn opt_number(desc: &str) -> Value {
    json!({
        "anyOf": [{"type": "number"}, {"type": "null"}],
        "default": null,
        "description": desc
    })
}

fn opt_bool(desc: &str) -> Value {
    json!({
        "anyOf": [{"type": "boolean"}, {"type": "null"}],
        "default": null,
        "description": desc
    })
}

fn opt_object(desc: &str) -> Value {
    json!({
        "anyOf": [{"type": "object"}, {"type": "null"}],
        "default": null,
        "description": desc
    })
}

fn number_list(desc: &str, nullable: bool) -> Value {
    let items = json!({"type": "array", "items": {"type": "number"}, "description": desc});
    if nullable {
        json!({
            "anyOf": [items, {"type": "null"}],
            "default": null,
            "description": desc
        })
    } else {
        items
    }
}

fn bbox_prop(desc: &str) -> Value {
    json!({
        "anyOf": [
            {
                "type": "array",
                "items": {"type": "number"},
                "minItems": 4,
                "maxItems": 4
            },
            {"type": "null"}
        ],
        "default": null,
        "description": desc
    })
}

fn points_prop(desc: &str) -> Value {
    json!({
        "anyOf": [
            {
                "type": "array",
                "items": {
                    "type": "array",
                    "items": {"type": "number"}
                }
            },
            {"type": "null"}
        ],
        "default": null,
        "description": desc
    })
}

fn string_array_prop(desc: &str, nullable: bool) -> Value {
    let items = json!({"type": "array", "items": {"type": "string"}, "description": desc});
    if nullable {
        json!({
            "anyOf": [items, {"type": "null"}],
            "default": null,
            "description": desc
        })
    } else {
        items
    }
}

fn candidates_list_prop(desc: &str) -> Value {
    json!({
        "type": "array",
        "items": {"type": "object"},
        "description": desc
    })
}

fn candidates_opt_prop(desc: &str) -> Value {
    json!({
        "anyOf": [
            {"type": "array", "items": {"type": "object"}},
            {"type": "object"},
            {"type": "null"}
        ],
        "default": null,
        "description": desc
    })
}

fn landmarks_prop(desc: &str) -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "label": {"type": "string"},
                "x": {"type": "number"},
                "y": {"type": "number"}
            }
        },
        "description": desc
    })
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required
        }
    })
}

fn subject_prop() -> Value {
    json!({"type": "string", "description": "Subject folder name under LUMBARLABEL_DATA_ROOT (or an allowed absolute path)."})
}

fn series_prop() -> Value {
    json!({"type": "string", "description": "Series folder name (e.g. 高剂量X线, 低剂量X线序列, low_dose, high_dose)."})
}

fn frame_prop() -> Value {
    json!({"type": "string", "description": "Frame file name or stem (e.g. f0001.jpg / f0001)."})
}

fn vertebra_prop(desc: &str) -> Value {
    json!({
        "type": "string",
        "enum": ["S1", "L5", "L4", "L3", "L2", "L1"],
        "description": desc
    })
}

fn repeat_prop() -> Value {
    opt_string("Optional blind repeat id; scopes reads/writes strictly to that repeat file and hides primary annotations.")
}

/// Build the ordered list of 22 MCP tools.
pub fn tool_definitions() -> Vec<Value> {
    let list_subjects = tool(
        "list_subjects",
        "List subject folders under LUMBARLABEL_DATA_ROOT.",
        json!({}),
        &[],
    );

    let list_series = tool(
        "list_series",
        "List image series (folders) of a subject.",
        json!({"subject": subject_prop()}),
        &["subject"],
    );

    let list_frames = tool(
        "list_frames",
        "List frames with annotation status (none/partial/draft/confirmed); optional repeat scopes reads to that blind repeat only.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "status": opt_string("Optional status filter: none / partial / draft / confirmed."),
            "limit": {"type": "integer", "default": 40, "description": "Maximum number of frames to return."},
            "offset": {"type": "integer", "default": 0, "description": "Pagination offset (must be >= 0)."},
            "repeat": repeat_prop()
        }),
        &["subject", "series"],
    );

    let list_templates = tool(
        "list_templates",
        "List template variants (version, source image, angle, area, centroid, bbox, active flag). Optionally pass series+frame to also get source_image_size, matches_current_frame_size and initial_lam_hint for the current frame.",
        json!({
            "subject": subject_prop(),
            "vertebra": opt_string("Optional vertebra filter (S1/L5/L4/L3/L2/L1); omit to list all."),
            "series": opt_string("Optional current series (with frame) to add current-frame scale hints."),
            "frame": opt_string("Optional current frame filename (with series) to add current-frame scale hints.")
        }),
        &["subject"],
    );

    let get_annotation_guide = tool(
        "get_annotation_guide",
        "Return the full visual annotation guide/checklist (plain text) for any MCP client/model.",
        json!({}),
        &[],
    );

    let propose_chain_from_seed = tool(
        "propose_chain_from_seed",
        "Propose rough placements for all vertebrae from one confident seed vertebra using template atlas geometry (blind-safe, no frame annotation read). Always render and refine each proposal visually.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Seed vertebra."),
            "candidate": opt_object("Optional seed candidate dict (standard/bbox/quad/endplate_points); may also carry template_version/template_source."),
            "cx": opt_number("Seed centroid x in original image pixels."),
            "cy": opt_number("Seed centroid y in original image pixels."),
            "lam": opt_number("Seed linear scale relative to the template."),
            "phi_deg": opt_number("Seed rotation relative to the template, in degrees."),
            "sign": opt_int("Optional direction sign (+1/-1)."),
            "template_version": opt_int("Explicit template variant version (required when multiple variants exist)."),
            "template_source": opt_string("Explicit template source image reference (required when multiple variants exist).")
        }),
        &["subject", "series", "frame", "vertebra"],
    );

    let adjust_candidate = tool(
        "adjust_candidate",
        "Relatively adjust a standard candidate without writing: cx+=dx, cy+=dy, lam*=scale_factor (clamped 0.15..8), phi_deg+=rotate_deg (wrapped). Returns adjusted candidate + deltas.",
        json!({
            "candidate": {"type": "object", "description": "Standard candidate dict with vertebra, cx, cy, lam, phi_deg and optional sign/template fields."},
            "dx": {"type": "number", "default": 0.0, "description": "Horizontal centroid delta in pixels."},
            "dy": {"type": "number", "default": 0.0, "description": "Vertical centroid delta in pixels."},
            "scale_factor": {"type": "number", "default": 1.0, "description": "Multiplicative scale factor for lam."},
            "rotate_deg": {"type": "number", "default": 0.0, "description": "Additional rotation in degrees."}
        }),
        &["candidate"],
    );

    let fit_template = tool(
        "fit_template",
        "Refine a rough candidate by aligning the template contour/endplate to image edges (read-only). Provide vertebra plus candidate (cx/cy/lam/phi_deg or bbox/quad/endplate_points) or explicit cx/cy/lam/phi_deg. Returns best fitted candidate, score, improvement and top alternatives; inspect with render_vertebra before saving.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Vertebra level to fit."),
            "candidate": opt_object("Rough candidate object: cx/cy/lam/phi_deg or bbox/quad/endplate_points with optional template_version/template_source/sign."),
            "cx": opt_number("Explicit initial centroid x (when candidate is omitted)."),
            "cy": opt_number("Explicit initial centroid y (when candidate is omitted)."),
            "lam": opt_number("Explicit initial linear scale (when candidate is omitted)."),
            "phi_deg": opt_number("Explicit initial rotation in degrees (when candidate is omitted)."),
            "sign": opt_int("Optional direction sign (+1/-1)."),
            "template_version": opt_int("Optional explicit template variant version."),
            "template_source": opt_string("Optional explicit template source image reference."),
            "search_radius": {"type": "number", "minimum": 0, "maximum": 200, "default": 24.0, "description": "Translation search radius in pixels."},
            "scale_range": {"type": "number", "minimum": 0, "maximum": 0.5, "default": 0.12, "description": "Relative lam search range."},
            "angle_range_deg": {"type": "number", "minimum": 0, "maximum": 45, "default": 10.0, "description": "Rotation search range in degrees."},
            "max_candidates": {"type": "integer", "minimum": 1, "maximum": 5, "default": 3, "description": "Number of refined candidates to return."},
            "temporal_window": opt_int("Optional temporal averaging window (0..30, default 0)."),
            "denoise": {"type": "boolean", "default": true, "description": "Apply display denoise before edge scoring."},
            "invert": opt_bool("Override automatic inversion.")
        }),
        &["subject", "series", "frame", "vertebra"],
    );

    let get_frame_context = tool(
        "get_frame_context",
        "Get image size, existing annotations/missing records, templates, and nearby annotated frames.\n\nSet include_annotations=False for blind visual annotation/evaluation: current\nannotations, missing records, status and nearby annotated frames are hidden.\nPass repeat=<id> to read only that blind repeat (primary annotations never leak).",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "previous_lookback": {"type": "integer", "default": 20, "description": "Number of previous/next frames to scan for annotated neighbours."},
            "include_annotations": {"type": "boolean", "default": true, "description": "Set false for blind annotation/evaluation (hides existing annotations, missing records and status)."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame"],
    );

    let render_template = tool(
        "render_template",
        "Render one vertebral template contour preview (returns image + metadata).",
        json!({
            "subject": subject_prop(),
            "vertebra": vertebra_prop("Vertebra level whose template should be previewed."),
            "version": opt_int("Optional template variant version."),
            "source": opt_string("Optional template source image reference.")
        }),
        &["subject", "vertebra"],
    );

    let propose_chain_from_seeds = tool(
        "propose_chain_from_seeds",
        "Propose rough placements from >=2 seed candidate dicts using similarity fit + linear angle trend (blind-safe, no write).",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "seeds": candidates_list_prop("Two or more seed candidate dicts (each with vertebra and standard/visual geometry).")
        }),
        &["subject", "series", "frame", "seeds"],
    );

    let render_candidate_sweep = tool(
        "render_candidate_sweep",
        "Render a same-crop contact sheet of angle/scale variants for a candidate; returns image + tiles/candidates metadata.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Vertebra level being rendered."),
            "candidate": {"type": "object", "description": "Base candidate dict (standard/bbox/quad/endplate_points)."},
            "angle_offsets": number_list("Optional list of angle offsets in degrees; default (-25, 0, 25).", true),
            "scale_factors": number_list("Optional list of scale factors; default (0.92, 1.0, 1.08).", true),
            "temporal_window": opt_int("Optional temporal averaging window override (0 disables averaging)."),
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."},
            "grid": {"type": "boolean", "default": false, "description": "Draw coordinate grid on tiles."},
            "tile_size": {"type": "integer", "default": 300, "description": "Tile size in pixels."}
        }),
        &["subject", "series", "frame", "vertebra", "candidate"],
    );

    let render_frame = tool(
        "render_frame",
        "Render enhanced frame with optional grid, existing annotations, and candidate template placements.\n\nEach candidate is a dict using one style: standard {vertebra, cx, cy, lam, phi_deg},\nbbox {vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?}, quad {vertebra, quad:[[x,y]x4]},\nor superior-endplate {vertebra, endplate_points:[[x1,y1],[x2,y2]]}, plus optional\nsign/template_version/template_source/color/detail. Visual candidates are resolved to\ncx/cy/lam/phi_deg automatically and echoed in metadata[\"candidates\"].\nUse crop_bbox=[x0,y0,x1,y1] in original pixels or auto_crop=True (crops around candidates only)\nfor a zoomed inspection. Output is capped by max_size. Existence/draft/confirmed states are\ndistinguished in the rendered image and returned metadata. Prefer render_vertebra for single-vertebra\nhigh-magnification visual workbench inspection.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "candidates": candidates_opt_prop("Optional candidate dict or list of candidate dicts (standard/bbox/quad/endplate_points)."),
            "show_existing": {"type": "boolean", "default": true, "description": "Overlay existing annotations/missing records; false for blind mode."},
            "grid": {"type": "boolean", "default": true, "description": "Draw coordinate grid."},
            "enhance": {"type": "boolean", "default": true, "description": "Apply contrast enhancement."},
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."},
            "temporal_window": opt_int("Optional temporal averaging window override (0 disables averaging)."),
            "invert": opt_bool("Optional invert toggle; null uses default."),
            "crop_bbox": bbox_prop("Optional crop box [x0,y0,x1,y1] in original pixels."),
            "zoom": opt_number("Optional zoom factor for the crop."),
            "max_size": {"type": "integer", "default": 640, "description": "Maximum output image dimension in pixels (default 640)."},
            "grid_step": opt_number("Optional grid spacing in original pixels; null uses default."),
            "title": {"type": "string", "default": "", "description": "Optional title drawn on the output."},
            "auto_crop": {"type": "boolean", "default": false, "description": "Crop around candidate contours when true."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame"],
    );

    let render_template_atlas = tool(
        "render_template_atlas",
        "Render all selected templates on their source image (or a preview contact sheet).\n\nSafe in blind mode (reads templates only, never frame annotations). Useful\nto learn expected vertebral shapes, angles, relative sizes and level order.",
        json!({
            "subject": subject_prop(),
            "template_version": opt_int("Optional template variant version filter."),
            "template_source": opt_string("Optional template source image filter."),
            "max_size": {"type": "integer", "default": 1100, "description": "Maximum output image dimension in pixels."},
            "grid": {"type": "boolean", "default": false, "description": "Draw coordinate grid."},
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."}
        }),
        &["subject"],
    );

    let render_landmarks = tool(
        "render_landmarks",
        "Render labeled point markers (e.g. S1/L5/L4/L3/L2/L1 centers) on the enhanced frame to verify level order before template placement. Blind-safe, no write.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "landmarks": landmarks_prop("Landmark objects {label?, x, y} in original image pixels."),
            "bbox": bbox_prop("Optional crop box [x0,y0,x1,y1] in original pixels."),
            "zoom": opt_number("Optional zoom factor for the crop."),
            "grid": {"type": "boolean", "default": true, "description": "Draw coordinate grid."},
            "max_size": {"type": "integer", "default": 640, "description": "Maximum output image dimension in pixels."},
            "temporal_window": opt_int("Optional temporal averaging window override (0 disables averaging)."),
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."}
        }),
        &["subject", "series", "frame", "landmarks"],
    );

    let render_grid = tool(
        "render_grid",
        "Render a coarse-to-fine labeled grid over the frame or a sub-region.\n\nCells are labeled A1.. and returned in metadata with original-image bboxes.\nRecursively call render_grid(bbox=chosen_cell.bbox) to zoom in until a\nsingle vertebral body or corner occupies a small grid area, then read\ncoordinates from the cell labels and propose quad/bbox/transform candidates.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "bbox": bbox_prop("Optional sub-region [x0,y0,x1,y1] in original pixels."),
            "rows": {"type": "integer", "default": 4, "description": "Number of grid rows."},
            "cols": {"type": "integer", "default": 4, "description": "Number of grid columns."},
            "max_size": {"type": "integer", "default": 640, "description": "Maximum output image dimension in pixels."},
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."},
            "temporal_window": opt_int("Optional temporal averaging window override (0 disables averaging)."),
            "title": {"type": "string", "default": "", "description": "Optional title drawn on the output."}
        }),
        &["subject", "series", "frame"],
    );

    let render_vertebra = tool(
        "render_vertebra",
        "Render a single-vertebra visual workbench (template preview + zoomed local crop with candidate/centroid/direction/grid/params and existing status). candidate accepts standard params, bbox, quad, or endplate_points; returns image + metadata (path, view_bbox, resolved candidate, template info). Pass repeat=<id> for blind repeat-only existing overlays.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Target vertebra to inspect."),
            "candidate": opt_object("Optional candidate dict (standard/bbox/quad/endplate_points); when omitted the existing annotation transform is used."),
            "template_version": opt_int("Optional explicit template version."),
            "template_source": opt_string("Optional explicit template source image."),
            "zoom": {"type": "number", "default": 3.0, "description": "Local crop zoom factor (> 0)."},
            "grid_step": {"type": "number", "default": 25.0, "description": "Grid spacing in original pixels (> 0)."},
            "show_existing": {"type": "boolean", "default": true, "description": "Overlay existing annotations/missing records; false for blind mode."},
            "denoise": {"type": "boolean", "default": true, "description": "Apply denoising."},
            "temporal_window": opt_int("Optional temporal averaging window override (0 disables averaging)."),
            "focus_endplate": {"type": "boolean", "default": false, "description": "Zoom/focus the superior endplate and mark fitted endpoints."},
            "max_size": {"type": "integer", "default": 512, "minimum": 300, "maximum": 1200, "description": "Maximum output image dimension in pixels (default 512)."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame", "vertebra"],
    );

    let save_draft = tool(
        "save_draft",
        "Save one candidate as an LLM draft (source=llm, review_state=draft); confirmed records are protected. Accepts one of: cx/cy/lam/phi_deg (or endplate_angle_deg), bbox, quad, or superior-endplate endplate_points; never mix styles. Pass repeat=<id> to write only that blind repeat.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Vertebra level to save."),
            "cx": opt_number("Standard mode: centroid x in original image pixels."),
            "cy": opt_number("Standard mode: centroid y in original image pixels."),
            "lam": opt_number("Standard mode: linear scale relative to the template (clamped 0.15..8)."),
            "phi_deg": opt_number("Standard mode: rotation relative to the template, in degrees."),
            "sign": opt_int("Optional direction sign (+1/-1)."),
            "template_version": opt_int("Explicit template variant version."),
            "template_source": opt_string("Explicit template source image reference."),
            "bbox": bbox_prop("Visual bbox mode: target body outer box [x0,y0,x1,y1]."),
            "quad": points_prop("Visual quad mode: [[x,y] x4] ordered [superior-anterior, superior-posterior, inferior-posterior, inferior-anterior]."),
            "endplate_points": points_prop("Superior-endplate mode: [[x1,y1],[x2,y2]] visible ends of the target superior endplate (order reversible)."),
            "endplate_angle_deg": opt_number("Absolute endplate angle in degrees (alternative to phi_deg)."),
            "overwrite_confirmed": {"type": "boolean", "default": false, "description": "Allow overwriting a confirmed record; defaults to false (protected)."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame", "vertebra"],
    );

    let save_drafts = tool(
        "save_drafts",
        "Save several candidates to a frame as LLM drafts atomically; each candidate accepts standard params, bbox, quad, or endplate_points (one style per candidate, never mix); duplicate vertebrae/confirmed conflicts are rejected. Pass repeat=<id> to write only that blind repeat.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "candidates": candidates_list_prop("List of candidate dicts (standard/bbox/quad/endplate_points), each with vertebra."),
            "overwrite_confirmed": {"type": "boolean", "default": false, "description": "Allow overwriting confirmed records; defaults to false (protected)."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame", "candidates"],
    );

    let mark_missing = tool(
        "mark_missing",
        "Mark a vertebra as missing/not visible (draft, source=llm). Reasons: out_of_view, occluded, blurred, endplate_not_visible, template_fail, other. Pass repeat=<id> to write only that blind repeat.",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebra": vertebra_prop("Vertebra level to mark missing."),
            "reason": {
                "type": "string",
                "default": "occluded",
                "enum": ["out_of_view", "occluded", "blurred", "endplate_not_visible", "template_fail", "other"],
                "description": "Reason the vertebra cannot be annotated."
            },
            "note": {"type": "string", "default": "", "description": "Optional free-form note."},
            "overwrite_confirmed": {"type": "boolean", "default": false, "description": "Allow overwriting a confirmed missing record; defaults to false."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame", "vertebra"],
    );

    let track_from_previous = tool(
        "track_from_previous",
        "Track per-vertebra candidates from nearest annotated anchor frames (prefers confirmed); returns proposals + confidence, no write. Rejected when repeat is provided (blind scope cannot read primary anchors).",
        json!({
            "subject": subject_prop(),
            "series": series_prop(),
            "frame": frame_prop(),
            "vertebrae": string_array_prop("Optional list of vertebrae to track; omit for all S1..L1.", true),
            "max_lookback": {"type": "integer", "default": 30, "description": "Maximum number of frames to search in each direction."},
            "repeat": repeat_prop()
        }),
        &["subject", "series", "frame"],
    );

    let get_qc_issues = tool(
        "get_qc_issues",
        "Scan a subject for suspicious annotations (angle/centroid/lambda/sign/edge). Pass repeat=<id> to scan only that blind repeat file.",
        json!({
            "subject": subject_prop(),
            "limit": {"type": "integer", "default": 100, "description": "Maximum number of issues to return."},
            "repeat": repeat_prop()
        }),
        &["subject"],
    );

    vec![
        list_subjects,
        list_series,
        list_frames,
        list_templates,
        get_annotation_guide,
        propose_chain_from_seed,
        adjust_candidate,
        fit_template,
        get_frame_context,
        render_template,
        propose_chain_from_seeds,
        render_candidate_sweep,
        render_frame,
        render_template_atlas,
        render_landmarks,
        render_grid,
        render_vertebra,
        save_draft,
        save_drafts,
        mark_missing,
        track_from_previous,
        get_qc_issues,
    ]
}

pub fn tool_names() -> Vec<&'static str> {
    vec![
        "list_subjects",
        "list_series",
        "list_frames",
        "list_templates",
        "get_annotation_guide",
        "propose_chain_from_seed",
        "adjust_candidate",
        "fit_template",
        "get_frame_context",
        "render_template",
        "propose_chain_from_seeds",
        "render_candidate_sweep",
        "render_frame",
        "render_template_atlas",
        "render_landmarks",
        "render_grid",
        "render_vertebra",
        "save_draft",
        "save_drafts",
        "mark_missing",
        "track_from_previous",
        "get_qc_issues",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_matches_expected_order_and_names() {
        let defs = tool_definitions();
        assert_eq!(defs.len(), 22);
        let names: Vec<&str> = defs
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, tool_names());
    }
}
