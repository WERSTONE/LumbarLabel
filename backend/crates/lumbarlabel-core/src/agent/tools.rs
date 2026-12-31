//! Tool schemas, policy sets and compact result formatting for agent tool calls.
//!
//! Mirrors ``src/lumbarlabel/core/agent/tools.py``.

use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::json_util::{py_str, py_truthy};
use crate::models::VERTEBRAE;

/// Build an OpenAI-compatible function tool definition.
pub fn tool(
    name: &str,
    description: &str,
    properties: Option<Value>,
    required: Option<&[&str]>,
) -> Value {
    let mut schema = Map::new();
    schema.insert(
        "type".to_string(),
        Value::String("object".to_string()),
    );
    schema.insert(
        "properties".to_string(),
        properties.unwrap_or_else(|| Value::Object(Map::new())),
    );
    schema.insert(
        "additionalProperties".to_string(),
        Value::Bool(false),
    );
    if let Some(required) = required {
        if !required.is_empty() {
            schema.insert(
                "required".to_string(),
                Value::Array(
                    required
                        .iter()
                        .map(|item| Value::String((*item).to_string()))
                        .collect(),
                ),
            );
        }
    }
    let mut function = Map::new();
    function.insert(
        "name".to_string(),
        Value::String(name.to_string()),
    );
    function.insert(
        "description".to_string(),
        Value::String(description.to_string()),
    );
    function.insert("parameters".to_string(), Value::Object(schema));
    let mut outer = Map::new();
    outer.insert(
        "type".to_string(),
        Value::String("function".to_string()),
    );
    outer.insert("function".to_string(), Value::Object(function));
    Value::Object(outer)
}

fn vertebra_prop() -> Value {
    json!({"type": "string", "enum": VERTEBRAE})
}

fn bbox_prop() -> Value {
    json!({
        "type": "array",
        "items": {"type": "number"},
        "minItems": 4,
        "maxItems": 4,
    })
}

/// Candidate object schema shared by render/chain/save tools (Python
/// ``_CANDIDATE_PROPS``).
pub fn candidate_props() -> Value {
    json!({
        "vertebra": {"type": "string", "enum": VERTEBRAE},
        "cx": {"type": "number", "description": "standard mode only: target centroid x"},
        "cy": {"type": "number", "description": "standard mode only: target centroid y"},
        "lam": {"type": "number", "description": "standard mode only: linear scale vs template"},
        "phi_deg": {
            "type": "number",
            "description": "standard mode only: rotation relative to template; never pass together with endplate_angle_deg"
        },
        "endplate_angle_deg": {
            "type": "number",
            "description": "alternative to phi_deg for bbox/quad; never pass together with phi_deg"
        },
        "sign": {"type": "integer", "enum": [1, -1]},
        "template_version": {"type": "integer"},
        "template_source": {"type": "string"},
        "bbox": {
            "type": "array",
            "items": {"type": "number"},
            "minItems": 4,
            "maxItems": 4,
            "description": "bbox mode only [x0,y0,x1,y1]; do not mix with quad/endplate_points/cx/cy"
        },
        "quad": {
            "type": "array",
            "items": {"type": "array", "items": {"type": "number"}},
            "description": "quad mode only; do not mix with bbox/endplate_points/cx/cy"
        },
        "endplate_points": {
            "type": "array",
            "items": {"type": "array", "items": {"type": "number"}},
            "description": "endplate_points mode only; do not mix with cx/cy/lam/phi_deg or bbox"
        },
    })
}

fn candidate_array_item() -> Value {
    json!({
        "type": "object",
        "properties": candidate_props(),
        "required": ["vertebra"],
    })
}

fn build_tool_defs() -> Vec<(&'static str, Value)> {
    let mut defs: Vec<(&'static str, Value)> = Vec::new();
    let mut push = |name: &'static str, value: Value| {
        defs.push((name, value));
    };

    push(
        "get_annotation_guide",
        tool(
            "get_annotation_guide",
            "Read the full anatomy, coordinate and visual annotation checklist before annotating.",
            None,
            None,
        ),
    );
    push(
        "get_frame_context",
        tool(
            "get_frame_context",
            "Read current frame size, status, existing annotations/missing, templates and nearby annotated frames.",
            None,
            None,
        ),
    );
    push(
        "list_templates",
        tool(
            "list_templates",
            "List template variants for this subject, optionally filtered to one vertebra.",
            Some(json!({"vertebra": vertebra_prop()})),
            None,
        ),
    );
    push(
        "get_qc_issues",
        tool(
            "get_qc_issues",
            "Read QC suspicious-annotation issues for the subject (read-only).",
            Some(json!({
                "limit": {"type": "integer", "minimum": 1, "maximum": 100}
            })),
            None,
        ),
    );
    push(
        "locate_vertebrae",
        tool(
            "locate_vertebrae",
            "Deterministic global template localization with chain constraints; returns high-accuracy candidates and an overlay preview. Call once early (before manual guessing) and pass returned candidates directly to render_vertebra / save_draft(s); do not repeat calls or rewrite cx/cy/lam/phi_deg by eye. Read-only. Optional vertebrae filters returned levels; include_alternatives adds per-level alternatives.",
            Some(json!({
                "vertebrae": {
                    "type": "array",
                    "items": {"type": "string", "enum": VERTEBRAE},
                    "description": "optional subset of levels; omit to return all detected levels"
                },
                "include_alternatives": {"type": "boolean", "default": false},
            })),
            None,
        ),
    );
    push(
        "render_template",
        tool(
            "render_template",
            "Render one template contour preview as an image.",
            Some(json!({
                "vertebra": vertebra_prop(),
                "version": {"type": "integer"},
                "source": {"type": "string"},
            })),
            Some(&["vertebra"]),
        ),
    );
    push(
        "render_frame",
        tool(
            "render_frame",
            "Render enhanced whole frame (fallback overview) with optional grid and candidate overlays. Prefer locate_vertebrae first and render_vertebra / render_bone_enhanced for local checks; call render_frame once only when you truly need a whole-frame overview (prefer with grid/candidates). Repeating the same or bare no-arg render yields no new information and is rejected by the runtime. After the overview use render_vertebra for local checks. Returns image + metadata.",
            Some(json!({
                "candidates": {
                    "type": "array",
                    "items": candidate_array_item(),
                    "description": "candidate objects; each item must include vertebra and one complete candidate mode",
                },
                "show_existing": {"type": "boolean"},
                "grid": {"type": "boolean"},
                "enhance": {"type": "boolean"},
                "denoise": {"type": "boolean"},
                "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
                "invert": {"type": "boolean"},
                "crop_bbox": bbox_prop(),
                "zoom": {"type": "number"},
                "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
                "grid_step": {"type": "number"},
                "title": {"type": "string"},
                "auto_crop": {"type": "boolean"},
            })),
            None,
        ),
    );
    push(
        "render_bone_enhanced",
        tool(
            "render_bone_enhanced",
            "Render a bone-enhanced + spine-mask view (suppresses soft tissue/background, highlights vertebral bodies and endplates) for low-contrast visual verification. Coordinates are 1:1 with the original image. Call at most once; do not loop renders. Read-only. Returns image + metadata.",
            Some(json!({
                "spine_mask": {"type": "boolean", "default": true},
                "grid": {"type": "boolean", "default": false},
                "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            })),
            None,
        ),
    );
    push(
        "render_vertebra",
        tool(
            "render_vertebra",
            "Render single-vertebra visual workbench (template + zoomed crop + candidate contour/grid); preferred tool for local inspection of a rough/fitted candidate. Do not use render_frame repeatedly instead. Returns image + metadata.",
            Some(json!({
                "vertebra": vertebra_prop(),
                "candidate": {"type": "object", "properties": candidate_props()},
                "template_version": {"type": "integer"},
                "template_source": {"type": "string"},
                "zoom": {"type": "number"},
                "grid_step": {"type": "number"},
                "show_existing": {"type": "boolean"},
                "denoise": {"type": "boolean"},
                "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
                "focus_endplate": {"type": "boolean"},
                "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            })),
            Some(&["vertebra"]),
        ),
    );
    push(
        "render_grid",
        tool(
            "render_grid",
            "Render labeled coarse-to-fine coordinate grid over the frame or bbox. Returns image + cells.",
            Some(json!({
                "bbox": bbox_prop(),
                "rows": {"type": "integer", "minimum": 1, "maximum": 12},
                "cols": {"type": "integer", "minimum": 1, "maximum": 12},
                "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
                "denoise": {"type": "boolean"},
                "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
                "title": {"type": "string"},
            })),
            None,
        ),
    );
    push(
        "render_landmarks",
        tool(
            "render_landmarks",
            "Render labeled point markers (e.g. S1..L1 centers) to verify level order. Blind-safe, no writes.",
            Some(json!({
                "landmarks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string"},
                            "x": {"type": "number"},
                            "y": {"type": "number"},
                        },
                        "required": ["x", "y"],
                    },
                },
                "bbox": bbox_prop(),
                "zoom": {"type": "number"},
                "grid": {"type": "boolean"},
                "grid_step": {"type": "number"},
                "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
                "denoise": {"type": "boolean"},
                "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            })),
            Some(&["landmarks"]),
        ),
    );
    push(
        "adjust_candidate",
        tool(
            "adjust_candidate",
            "Relatively adjust a standard candidate to simulate fine drag/scale/rotate: cx+=dx, cy+=dy, lam*=scale_factor, phi_deg+=rotate_deg. No write. For small manual corrections after fit_template; do not use it as a substitute for fit_template's large search corrections.",
            Some(json!({
                "candidate": {"type": "object", "properties": candidate_props()},
                "dx": {"type": "number"},
                "dy": {"type": "number"},
                "scale_factor": {"type": "number"},
                "rotate_deg": {"type": "number"},
            })),
            Some(&["candidate"]),
        ),
    );
    push(
        "fit_template",
        tool(
            "fit_template",
            "Refine a rough candidate by aligning the template contour/endplate to image edges (read-only). Place a rough candidate first (prefer locate_vertebrae candidates; fallback track_from_previous/propose_chain or estimate), then fit only when the preview is visibly off; provide vertebra plus candidate (cx/cy/lam/phi_deg or bbox/quad/endplate_points) or explicit cx/cy/lam/phi_deg. Returns best fitted candidate, score, improvement and top alternatives; check score/alternatives and conflicts, inspect locally with render_vertebra before saving. Prefer this over guessing precise cx/cy/lam/phi_deg by eye.",
            Some(json!({
                "vertebra": vertebra_prop(),
                "candidate": {"type": "object", "properties": candidate_props()},
                "cx": {"type": "number"},
                "cy": {"type": "number"},
                "lam": {"type": "number"},
                "phi_deg": {"type": "number"},
                "sign": {"type": "integer", "enum": [1, -1]},
                "template_version": {"type": "integer"},
                "template_source": {"type": "string"},
                "search_radius": {"type": "number", "minimum": 0, "maximum": 200, "description": "Translation search radius in pixels (default 24)."},
                "scale_range": {"type": "number", "minimum": 0, "maximum": 0.5, "description": "Relative lam search range (default 0.12)."},
                "angle_range_deg": {"type": "number", "minimum": 0, "maximum": 45, "description": "Rotation search range in degrees (default 10)."},
                "max_candidates": {"type": "integer", "minimum": 1, "maximum": 5, "description": "Number of refined alternatives to return (default 3)."},
                "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30, "description": "Optional temporal averaging window (default 0 for speed)."},
                "denoise": {"type": "boolean", "description": "Apply display denoise before edge scoring (default true)."},
                "invert": {"type": "boolean", "description": "Override automatic inversion."}
            })),
            Some(&["vertebra"]),
        ),
    );
    push(
        "propose_chain_from_seed",
        tool(
            "propose_chain_from_seed",
            "Propose rough initial placements for all levels from one seed vertebra using template atlas geometry. No write.",
            Some(json!({
                "vertebra": vertebra_prop(),
                "candidate": {"type": "object", "properties": candidate_props()},
                "cx": {"type": "number"},
                "cy": {"type": "number"},
                "lam": {"type": "number"},
                "phi_deg": {"type": "number"},
                "sign": {"type": "integer", "enum": [1, -1]},
                "template_version": {"type": "integer"},
                "template_source": {"type": "string"},
            })),
            Some(&["vertebra"]),
        ),
    );
    push(
        "propose_chain_from_seeds",
        tool(
            "propose_chain_from_seeds",
            "Propose rough placements from >=2 seed candidate objects using similarity fit. Read-only, blind-safe; always verify visually.",
            Some(json!({
                "seeds": {
                    "type": "array",
                    "items": {"type": "object"},
                    "minItems": 2,
                    "maxItems": 6,
                },
                "template_version": {"type": "integer"},
                "template_source": {"type": "string"},
            })),
            Some(&["seeds"]),
        ),
    );
    push(
        "track_from_previous",
        tool(
            "track_from_previous",
            "Fallback initializer when locate_vertebrae misses levels or fails: propose initial candidates for this frame by local similarity tracking from the nearest annotated neighbor frames. Read-only, never writes; unavailable in blind/repeat scope. Results may include trusted/low_confidence/untracked/conflict/warnings; conflict=existing_measurement_overlap (with conflict_vertebra) warns that a candidate significantly overlaps an existing measurement such as a confirmed other vertebra — do NOT save such a candidate directly; verify locally and place independently + fit, or mark_missing with a reason. Re-render/verify before saving.",
            Some(json!({
                "vertebrae": {
                    "type": "array",
                    "items": {"type": "string", "enum": VERTEBRAE},
                },
                "max_lookback": {"type": "integer", "minimum": 1, "maximum": 60},
            })),
            None,
        ),
    );
    push(
        "save_draft",
        tool(
            "save_draft",
            "Save ONE candidate as a draft (review_state=draft, source=llm). Confirmed records are protected. Candidate modes: standard cx/cy/lam/phi_deg; bbox(+endplate_angle_deg); quad; endplate_points. Never mix modes. Call at most once per vertebra per run; after success reply with a short final message.",
            Some(candidate_props()),
            Some(&["vertebra"]),
        ),
    );
    push(
        "save_drafts",
        tool(
            "save_drafts",
            "Save several candidates as drafts in one atomic frame write. Each candidate uses one of standard/bbox/quad/endplate_points; confirmed records are protected.",
            Some(json!({
                "candidates": {
                    "type": "array",
                    "items": candidate_array_item(),
                    "minItems": 1,
                    "maxItems": 6,
                }
            })),
            Some(&["candidates"]),
        ),
    );
    push(
        "mark_missing",
        tool(
            "mark_missing",
            "Mark one vertebra as missing/not visible as a draft. Use for out_of_view, occluded, blurred, endplate_not_visible, template_fail, other. Call at most once per vertebra; after success reply with a short final message.",
            Some(json!({
                "vertebra": vertebra_prop(),
                "reason": {
                    "type": "string",
                    "enum": [
                        "out_of_view",
                        "occluded",
                        "blurred",
                        "endplate_not_visible",
                        "template_fail",
                        "other",
                    ],
                },
                "note": {"type": "string"},
            })),
            Some(&["vertebra"]),
        ),
    );

    defs
}

/// All agent tool definitions in the Python ``_TOOL_DEFS`` order.
pub fn tool_defs() -> &'static [(&'static str, Value)] {
    static DEFS: OnceLock<Vec<(&'static str, Value)>> = OnceLock::new();
    DEFS.get_or_init(build_tool_defs).as_slice()
}

/// Look up a single tool definition by name.
pub fn tool_def(name: &str) -> Option<&'static Value> {
    tool_defs()
        .iter()
        .find(|(tool_name, _)| *tool_name == name)
        .map(|(_, value)| value)
}

/// All tool definitions cloned as JSON values (for provider registration).
pub fn all_tool_schemas() -> Vec<Value> {
    tool_defs()
        .iter()
        .map(|(_, value)| value.clone())
        .collect()
}

/// Ordered tool names.
pub fn tool_names() -> Vec<&'static str> {
    tool_defs().iter().map(|(name, _)| *name).collect()
}

pub const REVIEW_TOOLS: &[&str] = &[
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
];

pub const READ_ONLY_TOOLS: &[&str] = &[
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
    "locate_vertebrae",
    "render_template",
    "render_frame",
    "render_bone_enhanced",
    "render_vertebra",
    "render_grid",
    "render_landmarks",
    "adjust_candidate",
    "fit_template",
    "propose_chain_from_seed",
    "propose_chain_from_seeds",
    "track_from_previous",
];

pub const WRITE_TOOLS: &[&str] = &["save_draft", "save_drafts", "mark_missing"];

pub const TOOL_TITLES: &[(&str, &str)] = &[
    ("get_annotation_guide", "读取标注指南"),
    ("get_frame_context", "读取当前帧"),
    ("list_templates", "查看模板"),
    ("get_qc_issues", "读取质控提示"),
    ("locate_vertebrae", "确定性定位"),
    ("render_template", "渲染模板"),
    ("render_frame", "渲染帧"),
    ("render_bone_enhanced", "骨增强视图"),
    ("render_vertebra", "渲染候选"),
    ("render_grid", "渲染网格"),
    ("render_landmarks", "校验层级点位"),
    ("adjust_candidate", "调整候选"),
    ("fit_template", "拟合模板"),
    ("propose_chain_from_seed", "生成链式初值"),
    ("propose_chain_from_seeds", "生成链式初值"),
    ("track_from_previous", "跟踪上一帧初值"),
    ("save_draft", "保存草稿"),
    ("save_drafts", "保存草稿"),
    ("mark_missing", "标记缺失"),
];

pub const STRIP_META_KEYS: &[&str] = &["path", "contour", "subject_path"];

pub fn tool_title(name: &str) -> Option<&'static str> {
    TOOL_TITLES
        .iter()
        .find(|(tool_name, _)| *tool_name == name)
        .map(|(_, title)| *title)
}

pub fn is_review_tool(name: &str) -> bool {
    REVIEW_TOOLS.contains(&name)
}

pub fn is_read_only_tool(name: &str) -> bool {
    READ_ONLY_TOOLS.contains(&name)
}

pub fn is_write_tool(name: &str) -> bool {
    WRITE_TOOLS.contains(&name)
}

/// Recursively remove bulky metadata keys (``path``, ``contour``,
/// ``subject_path``) from tool results before they are sent to the model.
pub fn compact_meta(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                if STRIP_META_KEYS.contains(&key.as_str()) {
                    continue;
                }
                out.insert(key.clone(), compact_meta(item));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(compact_meta).collect())
        }
        other => other.clone(),
    }
}

fn truthy_str(value: Option<&Value>) -> String {
    match value {
        Some(item) if py_truthy(item) => py_str(item),
        _ => String::new(),
    }
}

/// Build the short human-readable detail shown in the job event log.
pub fn tool_event_detail(name: &str, args: &Value) -> String {
    match name {
        "render_vertebra" | "fit_template" => truthy_str(args.get("vertebra")),
        "mark_missing" => {
            let parts = [
                truthy_str(args.get("vertebra")),
                truthy_str(args.get("reason")),
            ];
            parts
                .iter()
                .filter(|part| !part.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ")
        }
        "save_draft" => truthy_str(args.get("vertebra")),
        "save_drafts" => {
            let Some(Value::Array(items)) = args.get("candidates") else {
                return String::new();
            };
            let labels: Vec<String> = items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(map) => map.get("vertebra").and_then(|vertebra| {
                        if py_truthy(vertebra) {
                            Some(py_str(vertebra))
                        } else {
                            None
                        }
                    }),
                    _ => None,
                })
                .collect();
            labels.join("、")
        }
        "list_templates" => truthy_str(args.get("vertebra")),
        "render_frame" | "render_grid" | "get_frame_context" | "get_qc_issues" => {
            String::new()
        }
        "adjust_candidate" => match args.get("candidate") {
            Some(Value::Object(candidate)) => {
                truthy_str(candidate.get("vertebra"))
            }
            _ => String::new(),
        },
        "propose_chain_from_seed" => truthy_str(args.get("vertebra")),
        "track_from_previous" | "locate_vertebrae" => match args.get("vertebrae") {
            Some(Value::Array(levels)) => {
                levels.iter().map(py_str).collect::<Vec<_>>().join("、")
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPECTED_TOOLS: [&str; 19] = [
        "get_annotation_guide",
        "get_frame_context",
        "list_templates",
        "get_qc_issues",
        "locate_vertebrae",
        "render_template",
        "render_frame",
        "render_bone_enhanced",
        "render_vertebra",
        "render_grid",
        "render_landmarks",
        "adjust_candidate",
        "fit_template",
        "propose_chain_from_seed",
        "propose_chain_from_seeds",
        "track_from_previous",
        "save_draft",
        "save_drafts",
        "mark_missing",
    ];

    #[test]
    fn all_tool_names_and_schema_envelope() {
        let names = tool_names();
        assert_eq!(names, EXPECTED_TOOLS.to_vec());
        assert_eq!(all_tool_schemas().len(), EXPECTED_TOOLS.len());
        for (name, schema) in tool_defs() {
            assert_eq!(schema["type"], "function", "{name}");
            let function = &schema["function"];
            assert_eq!(function["name"], *name);
            assert!(function["description"].as_str().unwrap().len() > 10);
            let params = &function["parameters"];
            assert_eq!(params["type"], "object");
            assert_eq!(params["additionalProperties"], false);
            assert!(params["properties"].is_object());
            assert_eq!(tool_def(name).unwrap(), schema);
        }
        assert!(tool_def("unknown").is_none());
    }

    #[test]
    fn required_fields_match_python() {
        let required = |name: &str| -> Vec<String> {
            tool_def(name).unwrap()["function"]["parameters"]
                .get("required")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item.as_str().unwrap().to_string())
                        .collect()
                })
                .unwrap_or_default()
        };
        assert!(required("get_annotation_guide").is_empty());
        assert!(required("get_frame_context").is_empty());
        assert!(required("list_templates").is_empty());
        assert!(required("get_qc_issues").is_empty());
        assert!(required("locate_vertebrae").is_empty());
        assert_eq!(required("render_template"), vec!["vertebra"]);
        assert!(required("render_frame").is_empty());
        assert!(required("render_bone_enhanced").is_empty());
        assert_eq!(required("render_vertebra"), vec!["vertebra"]);
        assert!(required("render_grid").is_empty());
        assert_eq!(required("render_landmarks"), vec!["landmarks"]);
        assert_eq!(required("adjust_candidate"), vec!["candidate"]);
        assert_eq!(required("fit_template"), vec!["vertebra"]);
        assert_eq!(required("propose_chain_from_seed"), vec!["vertebra"]);
        assert_eq!(required("propose_chain_from_seeds"), vec!["seeds"]);
        assert!(required("track_from_previous").is_empty());
        assert_eq!(required("save_draft"), vec!["vertebra"]);
        assert_eq!(required("save_drafts"), vec!["candidates"]);
        assert_eq!(required("mark_missing"), vec!["vertebra"]);
    }

    #[test]
    fn candidate_modes_and_key_fields_are_present() {
        let expected = [
            "vertebra",
            "cx",
            "cy",
            "lam",
            "phi_deg",
            "endplate_angle_deg",
            "sign",
            "template_version",
            "template_source",
            "bbox",
            "quad",
            "endplate_points",
        ];
        let save_props = &tool_def("save_draft").unwrap()["function"]["parameters"]
            ["properties"];
        for key in expected {
            assert!(save_props.get(key).is_some(), "save_draft missing {key}");
        }
        assert_eq!(save_props["vertebra"]["enum"], json!(VERTEBRAE));
        assert_eq!(save_props["bbox"]["minItems"], 4);
        assert_eq!(save_props["bbox"]["maxItems"], 4);
        assert_eq!(save_props["sign"]["enum"], json!([1, -1]));
        assert!(save_props["quad"]["description"]
            .as_str()
            .unwrap()
            .contains("quad"));
        assert!(save_props["endplate_points"]["description"]
            .as_str()
            .unwrap()
            .contains("endplate_points"));

        // render_frame candidates items carry the candidate schema.
        let render_frame = tool_def("render_frame").unwrap();
        let candidate_props = &render_frame["function"]["parameters"]["properties"]
            ["candidates"]["items"]["properties"];
        for key in expected {
            assert!(candidate_props.get(key).is_some(), "render_frame missing {key}");
        }
        assert_eq!(
            render_frame["function"]["parameters"]["properties"]["candidates"]
                ["items"]["required"],
            json!(["vertebra"])
        );
        let desc = render_frame["function"]["description"].as_str().unwrap();
        assert!(desc.contains("Render enhanced whole frame"));
        assert!(desc.contains("candidate overlays"));

        // render_vertebra candidate object carries the candidate schema.
        let render_vertebra = tool_def("render_vertebra").unwrap();
        let candidate_props = &render_vertebra["function"]["parameters"]
            ["properties"]["candidate"]["properties"];
        for key in expected {
            assert!(
                candidate_props.get(key).is_some(),
                "render_vertebra missing {key}"
            );
        }
        let desc = render_vertebra["function"]["description"]
            .as_str()
            .unwrap();
        assert!(desc.contains("Render single-vertebra visual workbench"));

        // save_drafts uses the same item schema and bounds.
        let save_drafts = tool_def("save_drafts").unwrap();
        let items =
            &save_drafts["function"]["parameters"]["properties"]["candidates"];
        assert_eq!(items["minItems"], 1);
        assert_eq!(items["maxItems"], 6);
        assert_eq!(items["items"]["required"], json!(["vertebra"]));
        for key in expected {
            assert!(
                items["items"]["properties"].get(key).is_some(),
                "save_drafts missing {key}"
            );
        }
    }

    #[test]
    fn tool_descriptions_guide_local_workflow_and_conflicts() {
        let desc = |name: &str| -> String {
            tool_def(name).unwrap()["function"]["description"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let locate = desc("locate_vertebrae");
        assert!(locate.contains("Deterministic global template localization"));
        assert!(locate.contains("chain constraints"));
        assert!(locate.contains("render_vertebra"));
        assert!(locate.contains("save_draft"));
        assert!(locate.contains("do not repeat calls"));

        let bone = desc("render_bone_enhanced");
        assert!(bone.contains("bone-enhanced"));
        assert!(bone.contains("spine-mask"));
        assert!(bone.contains("1:1"));
        assert!(bone.contains("do not loop renders"));

        let render_frame = desc("render_frame");
        assert!(render_frame.contains("fallback overview"));
        assert!(render_frame.contains("Prefer locate_vertebrae"));
        assert!(render_frame.contains("call render_frame once"));
        assert!(render_frame.contains("no new information"));
        assert!(render_frame.contains("use render_vertebra"));

        let render_vertebra = desc("render_vertebra");
        assert!(render_vertebra.contains("preferred tool for local inspection"));
        assert!(render_vertebra.contains("Do not use render_frame repeatedly"));

        let fit_template = desc("fit_template");
        assert!(fit_template.contains("rough candidate first"));
        assert!(fit_template.contains("locate_vertebrae"));
        assert!(fit_template.contains("score"));
        assert!(fit_template.contains("alternatives"));
        assert!(fit_template.contains("conflicts"));

        let track = desc("track_from_previous");
        assert!(track.contains("Fallback initializer"));
        assert!(track.contains("locate_vertebrae"));
        for needle in [
            "trusted",
            "low_confidence",
            "conflict",
            "warnings",
            "existing_measurement_overlap",
            "conflict_vertebra",
            "do NOT save such a candidate directly",
            "mark_missing",
        ] {
            assert!(track.contains(needle), "track_from_previous missing {needle:?}");
        }

        let adjust = desc("adjust_candidate");
        assert!(adjust.contains("drag/scale/rotate"));
        assert!(adjust.contains("not use it as a substitute for fit_template"));
    }

    #[test]
    fn enums_and_bounds_match_python() {
        let render_vertebra =
            &tool_def("render_vertebra").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(render_vertebra["vertebra"]["enum"], json!(VERTEBRAE));
        assert_eq!(render_vertebra["temporal_window"]["minimum"], 0);
        assert_eq!(render_vertebra["temporal_window"]["maximum"], 30);

        let render_grid =
            &tool_def("render_grid").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(render_grid["rows"]["minimum"], 1);
        assert_eq!(render_grid["rows"]["maximum"], 12);
        assert_eq!(render_grid["cols"]["minimum"], 1);
        assert_eq!(render_grid["cols"]["maximum"], 12);
        assert_eq!(render_grid["max_size"]["minimum"], 300);
        assert_eq!(render_grid["max_size"]["maximum"], 1200);

        let landmarks =
            &tool_def("render_landmarks").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(
            landmarks["landmarks"]["items"]["required"],
            json!(["x", "y"])
        );

        let seeds = &tool_def("propose_chain_from_seeds").unwrap()["function"]
            ["parameters"]["properties"];
        assert_eq!(seeds["seeds"]["minItems"], 2);
        assert_eq!(seeds["seeds"]["maxItems"], 6);

        let track =
            &tool_def("track_from_previous").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(track["max_lookback"]["minimum"], 1);
        assert_eq!(track["max_lookback"]["maximum"], 60);
        assert_eq!(track["vertebrae"]["items"]["enum"], json!(VERTEBRAE));

        let locate =
            &tool_def("locate_vertebrae").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(locate["vertebrae"]["items"]["enum"], json!(VERTEBRAE));
        assert_eq!(locate["include_alternatives"]["type"], "boolean");
        assert_eq!(locate["include_alternatives"]["default"], false);
        assert_eq!(locate.as_object().unwrap().len(), 2);

        let bone =
            &tool_def("render_bone_enhanced").unwrap()["function"]["parameters"]
                ["properties"];
        assert_eq!(bone["spine_mask"]["type"], "boolean");
        assert_eq!(bone["spine_mask"]["default"], true);
        assert_eq!(bone["grid"]["type"], "boolean");
        assert_eq!(bone["grid"]["default"], false);
        assert_eq!(bone["max_size"]["type"], "integer");
        assert_eq!(bone["max_size"]["minimum"], 300);
        assert_eq!(bone["max_size"]["maximum"], 1200);

        let mark_missing =
            &tool_def("mark_missing").unwrap()["function"]["parameters"]["properties"];
        assert_eq!(
            mark_missing["reason"]["enum"],
            json!([
                "out_of_view",
                "occluded",
                "blurred",
                "endplate_not_visible",
                "template_fail",
                "other"
            ])
        );
    }

    #[test]
    fn policy_sets_and_titles_match_python() {
        assert_eq!(
            REVIEW_TOOLS,
            &[
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "get_qc_issues"
            ]
        );
        assert_eq!(READ_ONLY_TOOLS.len(), 16);
        assert!(is_read_only_tool("locate_vertebrae"));
        assert!(is_read_only_tool("render_bone_enhanced"));
        assert_eq!(WRITE_TOOLS, &["save_draft", "save_drafts", "mark_missing"]);
        for name in READ_ONLY_TOOLS {
            assert!(!WRITE_TOOLS.contains(name), "{name} in both sets");
            assert!(tool_def(name).is_some(), "{name} missing definition");
        }
        for name in WRITE_TOOLS {
            assert!(tool_def(name).is_some(), "{name} missing definition");
            assert!(is_write_tool(name));
        }
        for name in REVIEW_TOOLS {
            assert!(is_review_tool(name));
            assert!(is_read_only_tool(name));
        }
        assert_eq!(tool_title("render_vertebra"), Some("渲染候选"));
        assert_eq!(tool_title("locate_vertebrae"), Some("确定性定位"));
        assert_eq!(tool_title("render_bone_enhanced"), Some("骨增强视图"));
        assert_eq!(tool_title("mark_missing"), Some("标记缺失"));
        assert_eq!(tool_title("unknown"), None);
        assert_eq!(TOOL_TITLES.len(), READ_ONLY_TOOLS.len() + WRITE_TOOLS.len());
    }

    #[test]
    fn compact_meta_strips_metadata_recursively() {
        let raw = json!({
            "ok": true,
            "path": "/tmp/secret.png",
            "contour": [[1, 2], [3, 4]],
            "subject_path": "/data/S1",
            "nested": {
                "path": "/nested",
                "keep": 1,
                "items": [
                    {"path": "/a", "contour": [[0, 0]], "name": "L1"},
                    {"subject_path": "/b", "value": 2}
                ]
            },
            "bbox": [1, 2, 3, 4],
        });
        let compact = compact_meta(&raw);
        assert_eq!(compact["ok"], true);
        assert!(compact.get("path").is_none());
        assert!(compact.get("contour").is_none());
        assert!(compact.get("subject_path").is_none());
        assert_eq!(compact["nested"]["keep"], 1);
        assert!(compact["nested"].get("path").is_none());
        assert_eq!(compact["nested"]["items"][0]["name"], "L1");
        assert!(compact["nested"]["items"][0].get("path").is_none());
        assert!(compact["nested"]["items"][0].get("contour").is_none());
        assert!(compact["nested"]["items"][1].get("subject_path").is_none());
        assert_eq!(compact["bbox"], json!([1, 2, 3, 4]));
        assert_eq!(STRIP_META_KEYS, &["path", "contour", "subject_path"]);
    }

    #[test]
    fn tool_event_details_match_python() {
        assert_eq!(
            tool_event_detail("render_vertebra", &json!({"vertebra": "L1"})),
            "L1"
        );
        assert_eq!(
            tool_event_detail("fit_template", &json!({"vertebra": "L4"})),
            "L4"
        );
        assert_eq!(
            tool_event_detail(
                "mark_missing",
                &json!({"vertebra": "L2", "reason": "occluded"})
            ),
            "L2 · occluded"
        );
        assert_eq!(
            tool_event_detail("mark_missing", &json!({"vertebra": "L2"})),
            "L2"
        );
        assert_eq!(
            tool_event_detail("save_draft", &json!({"vertebra": "L3"})),
            "L3"
        );
        assert_eq!(
            tool_event_detail(
                "save_drafts",
                &json!({"candidates": [
                    {"vertebra": "L1"},
                    {"vertebra": "L2"},
                    {"frame": "x"}
                ]})
            ),
            "L1、L2"
        );
        assert_eq!(tool_event_detail("save_drafts", &json!({})), "");
        assert_eq!(
            tool_event_detail("list_templates", &json!({"vertebra": "L5"})),
            "L5"
        );
        for name in [
            "render_frame",
            "render_grid",
            "get_frame_context",
            "get_qc_issues",
            "get_annotation_guide",
            "render_template",
            "render_landmarks",
            "propose_chain_from_seeds",
        ] {
            assert_eq!(
                tool_event_detail(name, &json!({"vertebra": "L1"})),
                "",
                "{name}"
            );
        }
        assert_eq!(
            tool_event_detail(
                "adjust_candidate",
                &json!({"candidate": {"vertebra": "S1"}})
            ),
            "S1"
        );
        assert_eq!(
            tool_event_detail("adjust_candidate", &json!({"candidate": "x"})),
            ""
        );
        assert_eq!(
            tool_event_detail(
                "propose_chain_from_seed",
                &json!({"vertebra": "L4"})
            ),
            "L4"
        );
        assert_eq!(
            tool_event_detail(
                "track_from_previous",
                &json!({"vertebrae": ["L1", "L2"]})
            ),
            "L1、L2"
        );
        assert_eq!(
            tool_event_detail("track_from_previous", &json!({"vertebrae": "L1"})),
            ""
        );
        assert_eq!(
            tool_event_detail("locate_vertebrae", &json!({"vertebrae": ["L1", "L2"]})),
            "L1、L2"
        );
        assert_eq!(tool_event_detail("locate_vertebrae", &json!({})), "");
        assert_eq!(tool_event_detail("render_bone_enhanced", &json!({})), "");
    }
}
