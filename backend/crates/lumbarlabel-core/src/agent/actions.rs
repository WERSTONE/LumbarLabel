//! Normalized structured action payloads attached to agent tool events.
//!
//! The frontend uses these payloads to draw the live process timeline and
//! non-destructive canvas ghost overlays (template selection, placement,
//! transform, fit, save draft, missing, conflicts). Payloads are deliberately
//! compact: no dense contours or endplate point arrays.

use serde_json::{json, Map, Value};

use crate::json_util::{py_truthy};

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn number_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64).filter(|v| v.is_finite())
}

/// Extract a compact standard-transform candidate object from either a
/// resolved result row or a candidate input/nested candidate.
fn extract_candidate(value: &Value) -> Option<Value> {
    let value = value.get("candidate").unwrap_or(value);
    let map = value.as_object()?;
    let cx = number_field(value, "cx")?;
    let cy = number_field(value, "cy")?;
    let lam = number_field(value, "lam")?;
    let phi_deg = number_field(value, "phi_deg").unwrap_or(0.0);
    let mut out = Map::new();
    if let Some(vertebra) = str_field(value, "vertebra") {
        out.insert("vertebra".to_string(), Value::String(vertebra.to_string()));
    }
    out.insert("cx".to_string(), json!(cx));
    out.insert("cy".to_string(), json!(cy));
    out.insert("lam".to_string(), json!(lam));
    out.insert("phi_deg".to_string(), json!(phi_deg));
    for key in [
        "angle_deg",
        "sign",
        "template_version",
        "template_source",
        "input_mode",
        "trusted",
        "low_confidence",
        "confidence",
        "score",
        "source",
    ] {
        if let Some(item) = map.get(key) {
            if !item.is_null() {
                out.insert(key.to_string(), item.clone());
            }
        }
    }
    Some(Value::Object(out))
}

fn extract_candidates(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(extract_candidate).collect())
        .unwrap_or_default()
}

fn detect_conflict(message: &str) -> Option<&'static str> {
    let lowered = message.to_lowercase();
    if lowered.contains("confirmed") || message.contains("已确认") {
        Some("confirmed")
    } else if lowered.contains("manual draft") || message.contains("人工草稿") {
        Some("manual_draft")
    } else if message.contains("already saved or marked missing") {
        Some("duplicate")
    } else if lowered.contains("already exists") || message.contains("已存在") {
        Some("existing")
    } else {
        None
    }
}

fn insert_opt(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        if !value.is_null() {
            map.insert(key.to_string(), value);
        }
    }
}

fn result_vertebra(args: &Value, result: Option<&Value>) -> Option<String> {
    if let Some(value) = args.get("vertebra").filter(|v| py_truthy(v)) {
        return Some(value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()));
    }
    if let Some(candidate) = args.get("candidate").filter(|v| v.is_object()) {
        if let Some(value) = candidate.get("vertebra").filter(|v| py_truthy(v)) {
            return Some(value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()));
        }
    }
    let result = result?;
    if let Some(value) = result.get("vertebra").filter(|v| py_truthy(v)) {
        return Some(value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()));
    }
    if let Some(value) = result
        .get("result")
        .and_then(|row| row.get("vertebra"))
        .filter(|v| py_truthy(v))
    {
        return Some(value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()));
    }
    if let Some(first) = result
        .get("results")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("vertebra"))
        .filter(|v| py_truthy(v))
    {
        return Some(first.as_str().map(str::to_string).unwrap_or_else(|| first.to_string()));
    }
    None
}

fn result_candidates(tool: &str, result: &Value) -> Vec<Value> {
    match tool {
        "render_frame" | "propose_chain_from_seed" | "propose_chain_from_seeds"
        | "track_from_previous" | "locate_vertebrae" => {
            extract_candidates(result, "candidates")
        }
        "render_vertebra" => extract_candidate(result).into_iter().collect(),
        "adjust_candidate" | "fit_template" => extract_candidate(result).into_iter().collect(),
        "save_draft" => extract_candidate(result.get("result").unwrap_or(result))
            .into_iter()
            .collect(),
        "save_drafts" => extract_candidates(result, "results"),
        _ => Vec::new(),
    }
}

fn action_name(tool: &str) -> &'static str {
    match tool {
        "render_template" => "select_template",
        "locate_vertebrae" => "locate",
        "render_frame" => "observe_frame",
        "render_bone_enhanced" => "observe_bone",
        "render_vertebra" => "observe_vertebra",
        "render_grid" => "observe_grid",
        "render_landmarks" => "observe_landmarks",
        "adjust_candidate" => "transform",
        "propose_chain_from_seed" | "propose_chain_from_seeds" => "propose",
        "track_from_previous" => "track",
        "fit_template" => "fit",
        "save_draft" | "save_drafts" => "save_draft",
        "mark_missing" => "mark_missing",
        "get_frame_context" | "list_templates" | "get_annotation_guide" | "get_qc_issues" => "read",
        _ => "tool",
    }
}

/// Attach optional runtime timing fields to an action payload while keeping
/// all existing `round` / preview / tool fields untouched.
pub fn attach_action_timing(
    mut data: Value,
    model_ms: Option<u64>,
    tool_ms: Option<u64>,
) -> Value {
    if let Some(map) = data.as_object_mut() {
        if let Some(model_ms) = model_ms {
            map.insert("model_ms".to_string(), json!(model_ms));
        }
        if let Some(tool_ms) = tool_ms {
            map.insert("tool_ms".to_string(), json!(tool_ms));
        }
    }
    data
}

/// Build the structured `data` payload for an agent tool event.
pub fn build_action_data(
    tool: &str,
    args: &Value,
    result: Option<&Value>,
    error: Option<&str>,
    frame: &str,
    series: &str,
    preview_version: Option<u64>,
    round: i32,
) -> Value {
    let mut map = Map::new();
    map.insert("tool".to_string(), Value::String(tool.to_string()));
    map.insert(
        "action".to_string(),
        Value::String(action_name(tool).to_string()),
    );
    map.insert("frame".to_string(), Value::String(frame.to_string()));
    map.insert("series".to_string(), Value::String(series.to_string()));
    map.insert("round".to_string(), json!(round));
    insert_opt(
        &mut map,
        "preview_version",
        preview_version.map(|v| json!(v)),
    );
    let vertebra = result_vertebra(args, result);
    insert_opt(
        &mut map,
        "vertebra",
        vertebra.clone().map(Value::String),
    );

    if let Some(error) = error {
        map.insert("status".to_string(), Value::String("error".to_string()));
        map.insert("message".to_string(), Value::String(error.to_string()));
        if let Some(conflict) = detect_conflict(error) {
            map.insert(
                "conflict".to_string(),
                Value::String(conflict.to_string()),
            );
        }
        if let Some(candidate) = args.get("candidate").and_then(extract_candidate) {
            map.insert("transform".to_string(), candidate);
        }
        return Value::Object(map);
    }

    let Some(result) = result else {
        map.insert("status".to_string(), Value::String("done".to_string()));
        return Value::Object(map);
    };

    let candidates = result_candidates(tool, result);
    if tool == "render_template" {
        if let Some(version) = args.get("version").filter(|v| !v.is_null()) {
            map.insert("template_version".to_string(), version.clone());
        } else if let Some(version) = result
            .get("template")
            .and_then(|t| t.get("version"))
            .filter(|v| !v.is_null())
        {
            map.insert("template_version".to_string(), version.clone());
        }
        if let Some(source) = args
            .get("source")
            .and_then(Value::as_str)
            .or_else(|| {
                result
                    .get("template")
                    .and_then(|t| t.get("source_image"))
                    .and_then(Value::as_str)
            })
        {
            map.insert(
                "template_source".to_string(),
                Value::String(source.to_string()),
            );
        }
    }

    if !candidates.is_empty() {
        if candidates.len() == 1 {
            map.insert("transform".to_string(), candidates[0].clone());
        }
        map.insert("candidates".to_string(), Value::Array(candidates));
    }

    match tool {
        "adjust_candidate" => {
            if let Some(before) = args.get("candidate").and_then(extract_candidate) {
                map.insert("before".to_string(), before);
            }
            if let Some(deltas) = result.get("deltas").and_then(Value::as_object) {
                let mut delta = Map::new();
                for key in ["dx", "dy", "scale_factor", "rotate_deg"] {
                    if let Some(value) = deltas.get(key) {
                        delta.insert(key.to_string(), value.clone());
                    }
                }
                if !delta.is_empty() {
                    map.insert("delta".to_string(), Value::Object(delta));
                }
            }
        }
        "fit_template" => {
            if let Some(before) = result.get("initial").and_then(extract_candidate) {
                map.insert("before".to_string(), before);
            }
            let mut fit = Map::new();
            for key in ["score", "initial_score", "improvement"] {
                if let Some(value) = result.get(key).filter(|v| !v.is_null()) {
                    fit.insert(key.to_string(), value.clone());
                }
            }
            let alternatives: Vec<Value> = result
                .get("alternatives")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let candidate = extract_candidate(item)?;
                            Some(json!({
                                "candidate": candidate,
                                "score": item.get("score").cloned().unwrap_or(Value::Null),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !alternatives.is_empty() {
                fit.insert("alternatives".to_string(), Value::Array(alternatives));
            }
            if let Some(score) = result.get("score").cloned() {
                map.insert("score".to_string(), score);
            }
            if !fit.is_empty() {
                map.insert("fit".to_string(), Value::Object(fit));
            }
        }
        "propose_chain_from_seed" | "propose_chain_from_seeds" | "track_from_previous" => {
            if let Some(skipped) = result.get("skipped").and_then(Value::as_array) {
                if !skipped.is_empty() {
                    map.insert("skipped_levels".to_string(), Value::Array(skipped.clone()));
                }
            }
            if let Some(untracked) = result.get("untracked").and_then(Value::as_array) {
                if !untracked.is_empty() {
                    map.insert("untracked".to_string(), Value::Array(untracked.clone()));
                }
            }
        }
        "save_draft" | "save_drafts" => {
            if let Some(skipped) = result.get("skipped").and_then(Value::as_array) {
                map.insert("skipped".to_string(), Value::Array(skipped.clone()));
                if !skipped.is_empty() {
                    map.insert("status".to_string(), Value::String("partial".to_string()));
                    let message = skipped
                        .iter()
                        .filter_map(|item| {
                            let level = item.get("vertebra").and_then(Value::as_str)?;
                            let reason = item.get("reason").and_then(Value::as_str)?;
                            Some(format!("{level}: {reason}"))
                        })
                        .collect::<Vec<_>>()
                        .join("; ");
                    if !message.is_empty() {
                        map.insert("message".to_string(), Value::String(message));
                    }
                }
            }
        }
        "locate_vertebrae" => {
            if let Some(warnings) = result
                .get("warnings")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
            {
                map.insert("warnings".to_string(), Value::Array(warnings.clone()));
            }
            if let Some(elapsed) = result.get("elapsed_ms").filter(|v| !v.is_null()) {
                map.insert("elapsed_ms".to_string(), elapsed.clone());
            }
        }
        "mark_missing" => {
            map.insert(
                "reason".to_string(),
                result
                    .get("reason")
                    .cloned()
                    .unwrap_or_else(|| args.get("reason").cloned().unwrap_or(Value::Null)),
            );
            if let Some(note) = result.get("note").cloned() {
                map.insert("note".to_string(), note);
            }
        }
        "render_grid" => {
            for key in ["rows", "cols", "bbox"] {
                if let Some(value) = result.get(key).filter(|v| !v.is_null()) {
                    map.insert(key.to_string(), value.clone());
                }
            }
        }
        "render_landmarks" => {
            if let Some(landmarks) = result.get("landmarks").and_then(Value::as_array) {
                map.insert(
                    "landmarks_count".to_string(),
                    json!(landmarks.len() as u64),
                );
            } else if let Some(landmarks) = args.get("landmarks").and_then(Value::as_array) {
                map.insert(
                    "landmarks_count".to_string(),
                    json!(landmarks.len() as u64),
                );
            }
        }
        _ => {}
    }

    if !map.contains_key("status") {
        map.insert("status".to_string(), Value::String("done".to_string()));
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fit_and_transform_actions_carry_compact_transforms() {
        let args = json!({"vertebra": "L3", "candidate": {"vertebra": "L3", "cx": 10, "cy": 20, "lam": 0.5, "phi_deg": 5}});
        let result = json!({
            "ok": true,
            "initial": {"cx": 10, "cy": 20, "lam": 0.5, "phi_deg": 5},
            "candidate": {
                "vertebra": "L3", "cx": 12.5, "cy": 22.5, "lam": 0.52, "phi_deg": 7.5,
                "angle_deg": 20, "sign": 1, "template_version": 2,
                "template_source": "低剂量/f0001.jpg", "input_mode": "fit"
            },
            "score": 0.62, "initial_score": 0.31, "improvement": 0.31,
            "alternatives": [{"candidate": {"vertebra": "L3", "cx": 14, "cy": 21, "lam": 0.5, "phi_deg": 6}, "score": 0.55}]
        });
        let data = build_action_data(
            "fit_template",
            &args,
            Some(&result),
            None,
            "f0233.jpg",
            "low",
            Some(4),
            2,
        );
        assert_eq!(data["action"], "fit");
        assert_eq!(data["round"], 2);
        assert_eq!(data["preview_version"], 4);
        assert_eq!(data["candidate"], Value::Null); // only transform, not raw nested
        assert_eq!(data["transform"]["cx"], 12.5);
        assert_eq!(data["before"]["cx"], 10.0);
        assert_eq!(data["fit"]["score"], 0.62);
        assert_eq!(data["fit"]["alternatives"][0]["candidate"]["cx"], 14.0);
        assert_eq!(data["status"], "done");

        let adjusted = build_action_data(
            "adjust_candidate",
            &json!({"candidate": {"vertebra": "L3", "cx": 10, "cy": 20, "lam": 0.5, "phi_deg": 5}, "dx": 2, "dy": 3}),
            Some(&json!({
                "vertebra": "L3", "cx": 12, "cy": 23, "lam": 0.5, "phi_deg": 5,
                "deltas": {"dx": 2, "dy": 3, "scale_factor": 1, "rotate_deg": 0}
            })),
            None,
            "f0233.jpg",
            "low",
            None,
            1,
        );
        assert_eq!(adjusted["action"], "transform");
        assert_eq!(adjusted["round"], 1);
        assert_eq!(adjusted["before"]["cy"], 20.0);
        assert_eq!(adjusted["transform"]["cy"], 23.0);
        assert_eq!(adjusted["delta"]["dy"], 3.0);
    }

    #[test]
    fn save_draft_batch_missing_and_conflicts_are_reported() {
        let save = build_action_data(
            "save_drafts",
            &json!({"candidates": [{"vertebra": "L1", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0}]}),
            Some(&json!({
                "ok": true,
                "results": [{
                    "vertebra": "L1", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0,
                    "angle_deg": 3, "template_version": 1, "template_source": "高剂量/R01.jpg"
                }],
                "skipped": [{"vertebra": "L2", "reason": "existing non-LLM measurement draft (source=human)"}]
            })),
            None,
            "f0233.jpg",
            "low",
            None,
            2,
        );
        assert_eq!(save["action"], "save_draft");
        assert_eq!(save["round"], 2);
        assert_eq!(save["candidates"][0]["vertebra"], "L1");
        assert_eq!(save["transform"]["vertebra"], "L1");
        assert_eq!(save["skipped"][0]["vertebra"], "L2");
        assert_eq!(save["status"], "partial");

        let missing = build_action_data(
            "mark_missing",
            &json!({"vertebra": "S1", "reason": "endplate_not_visible"}),
            Some(&json!({"vertebra": "S1", "reason": "endplate_not_visible", "note": ""})),
            None,
            "f0233.jpg",
            "low",
            None,
            3,
        );
        assert_eq!(missing["action"], "mark_missing");
        assert_eq!(missing["round"], 3);
        assert_eq!(missing["reason"], "endplate_not_visible");

        let conflict = build_action_data(
            "save_draft",
            &json!({"vertebra": "L1", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0}),
            None,
            Some("refusing to overwrite confirmed annotation(s): L1"),
            "f0233.jpg",
            "low",
            None,
            1,
        );
        assert_eq!(conflict["status"], "error");
        assert_eq!(conflict["round"], 1);
        assert_eq!(conflict["conflict"], "confirmed");
        assert_eq!(conflict["vertebra"], "L1");

        let manual = build_action_data(
            "save_draft",
            &json!({"vertebra": "L1"}),
            None,
            Some("refusing to overwrite manual draft: L1: existing non-LLM measurement draft (source=human)"),
            "f0233.jpg",
            "low",
            None,
            1,
        );
        assert_eq!(manual["conflict"], "manual_draft");
        assert_eq!(manual["round"], 1);
    }

    #[test]
    fn render_and_chain_actions_extract_candidate_lists() {
        let render = build_action_data(
            "render_frame",
            &json!({"grid": true}),
            Some(&json!({
                "candidates": [
                    {"vertebra": "L1", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0},
                    {"vertebra": "L2", "cx": 3, "cy": 4, "lam": 0.5, "phi_deg": 1}
                ]
            })),
            None,
            "R01.jpg",
            "high",
            Some(1),
            1,
        );
        assert_eq!(render["action"], "observe_frame");
        assert_eq!(render["round"], 1);
        assert_eq!(render["candidates"].as_array().unwrap().len(), 2);
        assert_eq!(render["preview_version"], 1);
        assert!(render.get("transform").is_none());

        let chain = build_action_data(
            "propose_chain_from_seed",
            &json!({"vertebra": "L1"}),
            Some(&json!({
                "candidates": [{"vertebra": "L1", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0}],
                "skipped": ["S1"]
            })),
            None,
            "R01.jpg",
            "high",
            None,
            2,
        );
        assert_eq!(chain["action"], "propose");
        assert_eq!(chain["round"], 2);
        assert_eq!(chain["skipped_levels"], json!(["S1"]));
    }

    #[test]
    fn locate_and_bone_actions_carry_candidates_preview_and_timing() {
        let locate_result = json!({
            "ok": true,
            "candidates": [{
                "vertebra": "L1", "cx": 120.5, "cy": 88.25, "lam": 0.3333,
                "phi_deg": 2.5, "angle_deg": 4.0, "sign": -1,
                "template_version": 2, "template_source": "高剂量/R01.png",
                "score": 0.712345, "confidence": 0.9, "source": "global_localizer"
            }, {
                "vertebra": "L2", "cx": 121.0, "cy": 160.0, "lam": 0.33,
                "phi_deg": 1.0, "angle_deg": 2.0, "sign": -1,
                "template_version": 2, "template_source": "高剂量/R01.png",
                "score": 0.65, "confidence": 0.8, "source": "global_localizer"
            }],
            "alternatives": {},
            "warnings": ["S1: 存在候选但链式约束未选中该层（可能视野外或证据不足）"]
        });
        let data = attach_action_timing(
            build_action_data(
                "locate_vertebrae",
                &json!({"include_alternatives": false}),
                Some(&locate_result),
                None,
                "f0001.png",
                "低剂量X线序列",
                Some(5),
                2,
            ),
            Some(120),
            Some(340),
        );
        assert_eq!(data["action"], "locate");
        assert_eq!(data["round"], 2);
        assert_eq!(data["preview_version"], 5);
        assert_eq!(data["model_ms"], 120);
        assert_eq!(data["tool_ms"], 340);
        assert_eq!(data["status"], "done");
        assert_eq!(
            data["warnings"][0],
            "S1: 存在候选但链式约束未选中该层（可能视野外或证据不足）"
        );
        let candidates = data["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0]["vertebra"], "L1");
        assert_eq!(candidates[0]["cx"], 120.5);
        assert_eq!(candidates[0]["angle_deg"], 4.0);
        assert_eq!(candidates[0]["sign"], -1);
        assert_eq!(candidates[0]["score"], 0.712345);
        assert_eq!(candidates[0]["confidence"], 0.9);
        assert_eq!(candidates[0]["source"], "global_localizer");

        let bone = attach_action_timing(
            build_action_data(
                "render_bone_enhanced",
                &json!({"spine_mask": true, "grid": false}),
                Some(&json!({
                    "ok": true, "width": 400, "height": 600, "polarity": -1,
                    "elapsed_ms": 42,
                    "spine_band": {"center_x": 192.0, "half_width": 60.0},
                    "options": {"spine_mask": true, "grid": false, "max_size": null}
                })),
                None,
                "f0001.png",
                "低剂量X线序列",
                Some(6),
                3,
            ),
            Some(80),
            Some(42),
        );
        assert_eq!(bone["action"], "observe_bone");
        assert_eq!(bone["round"], 3);
        assert_eq!(bone["preview_version"], 6);
        assert_eq!(bone["model_ms"], 80);
        assert_eq!(bone["tool_ms"], 42);
        assert_eq!(bone["status"], "done");
        assert!(bone.get("candidates").is_none());
        assert!(bone.get("transform").is_none());
    }
}
