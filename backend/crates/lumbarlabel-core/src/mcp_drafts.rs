//! Draft and missing-record writes with confirmed-record protection.
//!
//! Faithful Rust port of `lumbarlabel/core/mcp_drafts.py`.  All writes go
//! through [`Session`] so persistence, backup and rollback behaviour matches
//! the desktop app; LLM writes are always `review_state="draft"`.

use std::collections::HashSet;
use std::path::Path;

use ndarray::Array2;
use serde_json::{Map, Value};

use crate::guidance::edge_score;
use crate::imaging::load_gray;
use crate::json_util::{get_field, json_f64, json_i64, py_i32, py_str, round4, round6, round_n};
use crate::mcp_candidates::{normalize_sign, normalize_transform, resolve_candidate};
use crate::mcp_data::{pick_template, resolve_frame, resolve_series, resolve_subject};
use crate::models::{frame_status, FrameAnnotation, Measurement, MissingRecord, Template, VERTEBRAE};
use crate::series::Series;
use crate::session::Session;
use crate::store::normalize_repeat_id;

/// Allowed `mark_missing` reasons (same set as Python `_MISSING_REASONS`).
pub const MISSING_REASONS: [&str; 6] = [
    "out_of_view",
    "occluded",
    "blurred",
    "endplate_not_visible",
    "template_fail",
    "other",
];

/// Python-name alias retained for direct port call sites.
#[allow(non_upper_case_globals)]
pub const _MISSING_REASONS: [&str; 6] = MISSING_REASONS;

/// Options shared by `save_draft` / `save_drafts`.
#[derive(Debug, Clone)]
pub struct SaveDraftOptions<'a> {
    pub source: &'a str,
    pub overwrite_confirmed: bool,
    pub data_root: Option<&'a Path>,
    pub repeat: Option<&'a str>,
}

impl<'a> Default for SaveDraftOptions<'a> {
    fn default() -> Self {
        Self {
            source: "llm",
            overwrite_confirmed: false,
            data_root: None,
            repeat: None,
        }
    }
}

/// Options for `mark_missing`.
#[derive(Debug, Clone)]
pub struct MarkMissingOptions<'a> {
    pub reason: &'a str,
    pub note: &'a str,
    pub overwrite_confirmed: bool,
    pub source: &'a str,
    pub data_root: Option<&'a Path>,
    pub repeat: Option<&'a str>,
}

impl<'a> Default for MarkMissingOptions<'a> {
    fn default() -> Self {
        Self {
            reason: "occluded",
            note: "",
            overwrite_confirmed: false,
            source: "llm",
            data_root: None,
            repeat: None,
        }
    }
}

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn merge_into(target: &mut Value, pairs: Vec<(&str, Value)>) {
    if let Some(map) = target.as_object_mut() {
        for (key, value) in pairs {
            map.insert(key.to_string(), value);
        }
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn py_repr_string(value: &str) -> String {
    let has_single = value.contains('\'');
    let has_double = value.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn opt_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match get_field(value, key) {
        Some(Value::Null) | None => None,
        Some(item) => Some(item),
    }
}

fn opt_i32_field(value: &Value, key: &str) -> Result<Option<i32>, String> {
    match opt_field(value, key) {
        None => Ok(None),
        Some(item) => py_i32(item).map(Some),
    }
}

fn opt_source_field(value: &Value, key: &str) -> Option<String> {
    opt_field(value, key).map(py_str)
}

fn resolved_f64(resolved: &Value, key: &str) -> f64 {
    resolved
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn resolved_i32(resolved: &Value, key: &str) -> i32 {
    resolved
        .get(key)
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32
}

// ---------------------------------------------------------------------------
// conflict helpers
// ---------------------------------------------------------------------------

/// Return a conflict description if `vertebra` is confirmed in `annotation`.
pub fn conflict_for(annotation: &FrameAnnotation, vertebra: &str) -> Option<String> {
    if let Some(measurement) = annotation.vertebrae.get(vertebra) {
        if measurement.review_state == "confirmed" {
            return Some(format!("{vertebra}: confirmed measurement"));
        }
    }
    if let Some(record) = annotation.missing.get(vertebra) {
        if record.review_state == "confirmed" {
            return Some(format!("{vertebra}: confirmed missing record"));
        }
    }
    None
}

/// Python-name alias retained for direct port call sites.
pub fn _conflict_for(annotation: &FrameAnnotation, vertebra: &str) -> Option<String> {
    conflict_for(annotation, vertebra)
}

/// Reject writes over confirmed records unless `overwrite_confirmed` is set.
pub fn raise_on_conflicts<S: AsRef<str>>(
    annotation: &FrameAnnotation,
    vertebrae: &[S],
    overwrite_confirmed: bool,
) -> Result<(), String> {
    if overwrite_confirmed {
        return Ok(());
    }
    let conflicts: Vec<String> = vertebrae
        .iter()
        .filter_map(|level| conflict_for(annotation, level.as_ref()))
        .collect();
    if !conflicts.is_empty() {
        return Err(format!(
            "refusing to overwrite confirmed annotation(s): {}; pass overwrite_confirmed=True to override explicitly",
            conflicts.join(", ")
        ));
    }
    Ok(())
}

/// Python-name alias retained for direct port call sites.
pub fn _raise_on_conflicts<S: AsRef<str>>(
    annotation: &FrameAnnotation,
    vertebrae: &[S],
    overwrite_confirmed: bool,
) -> Result<(), String> {
    raise_on_conflicts(annotation, vertebrae, overwrite_confirmed)
}

// ---------------------------------------------------------------------------
// draft measurement / result
// ---------------------------------------------------------------------------

/// Build a draft [`Measurement`] from resolved transform parameters.
#[allow(clippy::too_many_arguments)]
pub fn draft_measurement(
    session: &Session,
    vertebra: &str,
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    sign: Option<i32>,
    template_version: Option<i32>,
    template_source: Option<&str>,
    source: &str,
    gray: &Array2<f32>,
    context: &str,
    template: Option<&Template>,
) -> Result<Measurement, String> {
    let template = match template {
        Some(item) => item.clone(),
        None => pick_template(session, vertebra, template_version, template_source)?,
    };
    let ctx = if context.is_empty() {
        vertebra
    } else {
        context
    };
    let (cx_f, cy_f, lam_f, phi_f) = normalize_transform(cx, cy, lam, phi_deg, ctx)?;
    let sign_i = normalize_sign(sign, template.endplate.sign, ctx)?;
    let mut measurement = Measurement::from_template(
        &template,
        &crate::models::Transform::new(cx_f, cy_f, lam_f, phi_f),
    );
    measurement.sign = sign_i;
    measurement.review_state = "draft".to_string();
    measurement.source = source.to_string();
    measurement.edge_score = Some(edge_score(gray, &measurement.contour));
    Ok(measurement)
}

/// Python-name alias retained for direct port call sites.
#[allow(clippy::too_many_arguments)]
pub fn _draft_measurement(
    session: &Session,
    vertebra: &str,
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    sign: Option<i32>,
    template_version: Option<i32>,
    template_source: Option<&str>,
    source: &str,
    gray: &Array2<f32>,
    context: &str,
    template: Option<&Template>,
) -> Result<Measurement, String> {
    draft_measurement(
        session,
        vertebra,
        cx,
        cy,
        lam,
        phi_deg,
        sign,
        template_version,
        template_source,
        source,
        gray,
        context,
        template,
    )
}

/// Format the metadata row returned for a saved draft measurement.
pub fn draft_result(
    root: &Path,
    entry: &Series,
    image_path: &Path,
    vertebra: &str,
    measurement: &Measurement,
    status: &str,
) -> Value {
    let transform = measurement.transform.as_ref();
    let cx = transform
        .map(|t| t.cx)
        .unwrap_or(measurement.centroid[0]);
    let cy = transform
        .map(|t| t.cy)
        .unwrap_or(measurement.centroid[1]);
    let lam = transform.map(|t| t.lam).unwrap_or(1.0);
    let phi = transform.map(|t| t.phi_deg).unwrap_or(0.0);
    object_with(vec![
        ("ok", Value::Bool(true)),
        ("subject", Value::String(file_name_of(root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(image_path))),
        ("vertebra", Value::String(vertebra.to_string())),
        (
            "review_state",
            Value::String(measurement.review_state.clone()),
        ),
        ("source", Value::String(measurement.source.clone())),
        (
            "template_version",
            json_i64(measurement.template_version as i64),
        ),
        (
            "template_source",
            Value::String(measurement.template_source.clone()),
        ),
        ("cx", json_f64(round4(cx))),
        ("cy", json_f64(round4(cy))),
        ("lam", json_f64(round6(lam))),
        ("phi_deg", json_f64(round4(phi))),
        (
            "centroid",
            Value::Array(vec![
                json_f64(round_n(measurement.centroid[0], 3)),
                json_f64(round_n(measurement.centroid[1], 3)),
            ]),
        ),
        ("angle_deg", json_f64(round4(measurement.angle_deg))),
        ("sign", json_i64(measurement.sign as i64)),
        ("area_px2", json_f64(round_n(measurement.area_px2, 3))),
        (
            "edge_score",
            match measurement.edge_score {
                Some(value) => json_f64(round_n(value, 5)),
                None => Value::Null,
            },
        ),
        ("frame_status", Value::String(status.to_string())),
    ])
}

/// Python-name alias retained for direct port call sites.
pub fn _draft_result(
    root: &Path,
    entry: &Series,
    image_path: &Path,
    vertebra: &str,
    measurement: &Measurement,
    status: &str,
) -> Value {
    draft_result(root, entry, image_path, vertebra, measurement, status)
}

// ---------------------------------------------------------------------------
// save_draft / save_drafts
// ---------------------------------------------------------------------------

/// Save several draft measurements to one frame atomically (one JSON write).
///
/// `candidates` is a list of JSON candidate objects using any supported input
/// style (`cx/cy/lam/phi_deg`, `bbox`, `quad`, or `endplate_points`).
pub fn save_drafts(
    subject: &str,
    series: &str,
    frame: &str,
    candidates: &[Value],
    options: &SaveDraftOptions<'_>,
) -> Result<Value, String> {
    if candidates.is_empty() {
        return Err("candidates must not be empty".to_string());
    }
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let repeat_id = normalize_repeat_id(options.repeat).map_err(|err| err.to_string())?;
    let mut session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let (width_i, height_i) = (width as i32, height as i32);
    if let Some(rid) = &repeat_id {
        session
            .open_repeat(&image_path, rid, width_i, height_i)
            .map_err(|err| err.to_string())?;
    } else {
        session.open_image(&image_path, width_i, height_i);
    }

    let mut seen: Vec<String> = Vec::new();
    let mut seen_set: HashSet<String> = HashSet::new();
    let mut normalized: Vec<&Value> = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if !candidate.is_object() {
            return Err(format!("candidate {index} must be an object"));
        }
        let vertebra = candidate
            .get("vertebra")
            .map(py_str)
            .unwrap_or_default();
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!(
                "candidate {index} has invalid vertebra: {}",
                py_repr_string(&vertebra)
            ));
        }
        if !seen_set.insert(vertebra.clone()) {
            return Err(format!("duplicate candidate for vertebra {vertebra}"));
        }
        seen.push(vertebra);
        normalized.push(candidate);
    }
    raise_on_conflicts(&session.frame, &seen, options.overwrite_confirmed)?;

    // Resolve and validate every candidate before any write happens.
    let mut resolved_candidates: Vec<(String, Template, Value)> = Vec::new();
    for (index, candidate) in normalized.iter().enumerate() {
        let vertebra = candidate
            .get("vertebra")
            .map(py_str)
            .unwrap_or_default();
        let template_version = opt_i32_field(candidate, "template_version")?;
        let template_source = opt_source_field(candidate, "template_source");
        let template = pick_template(
            &session,
            &vertebra,
            template_version,
            template_source.as_deref(),
        )?;
        let resolved = resolve_candidate(
            candidate,
            &template,
            &format!("candidate {index} ({vertebra})"),
        )?;
        resolved_candidates.push((vertebra, template, resolved));
    }
    let gray = load_gray(&image_path)?;

    let mut prepared: Vec<(String, Measurement, Value)> = Vec::new();
    for (index, (vertebra, template, resolved)) in resolved_candidates.iter().enumerate() {
        let measurement = draft_measurement(
            &session,
            vertebra,
            resolved_f64(resolved, "cx"),
            resolved_f64(resolved, "cy"),
            resolved_f64(resolved, "lam"),
            resolved_f64(resolved, "phi_deg"),
            Some(resolved_i32(resolved, "sign")),
            Some(resolved_i32(resolved, "template_version")),
            resolved
                .get("template_source")
                .and_then(Value::as_str),
            options.source,
            &gray,
            &format!("candidate {index} ({vertebra})"),
            Some(template),
        )?;
        prepared.push((vertebra.clone(), measurement, resolved.clone()));
    }

    let snapshot = session.frame.to_value();
    let save_result: Result<(), String> = (|| {
        for (vertebra, measurement, _resolved) in &prepared {
            session.frame.missing.remove(vertebra);
            session
                .frame
                .vertebrae
                .insert(vertebra.clone(), measurement.clone());
        }
        session.save_frame().map_err(|err| err.to_string())
    })();
    if let Err(err) = save_result {
        if let Ok(restored) = FrameAnnotation::from_value(&snapshot) {
            session.frame = restored;
        }
        return Err(err);
    }
    let status = frame_status(&session.frame).to_string();
    let mut results = Vec::new();
    for (vertebra, measurement, resolved) in &prepared {
        let mut row = draft_result(
            &root,
            &entry,
            &image_path,
            vertebra,
            measurement,
            &status,
        );
        merge_into(
            &mut row,
            vec![
                (
                    "bbox",
                    resolved.get("bbox").cloned().unwrap_or(Value::Null),
                ),
                (
                    "endplate_angle_deg",
                    resolved
                        .get("endplate_angle_deg")
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
                (
                    "input_mode",
                    resolved
                        .get("input_mode")
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
                (
                    "lam_clamped",
                    Value::Bool(
                        resolved
                            .get("lam_clamped")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    ),
                ),
            ],
        );
        results.push(row);
    }
    Ok(object_with(vec![
        ("ok", Value::Bool(true)),
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        (
            "repeat",
            match &repeat_id {
                Some(id) => Value::String(id.clone()),
                None => Value::Null,
            },
        ),
        ("saved", json_i64(results.len() as i64)),
        ("frame_status", Value::String(status)),
        ("results", Value::Array(results)),
    ]))
}

/// Save one candidate (given as a JSON params object) as an LLM draft.
///
/// `params` mirrors the keyword parameters of Python `save_draft`: optional
/// `cx`, `cy`, `lam`, `phi_deg`, `sign`, `template_version`, `template_source`,
/// `bbox`, `quad`, `endplate_points`, `endplate_angle_deg`.
pub fn save_draft(
    subject: &str,
    series: &str,
    frame: &str,
    vertebra: &str,
    params: &Value,
    options: &SaveDraftOptions<'_>,
) -> Result<Value, String> {
    let empty = Value::Object(Map::new());
    let source_params = if params.is_null() { &empty } else { params };
    if !source_params.is_object() {
        return Err("candidate must be an object".to_string());
    }
    let phi_deg = opt_field(source_params, "phi_deg");
    let endplate_angle_deg = opt_field(source_params, "endplate_angle_deg");
    if phi_deg.is_some() && endplate_angle_deg.is_some() {
        return Err("provide either phi_deg or endplate_angle_deg, not both".to_string());
    }
    let mut candidate = Map::new();
    candidate.insert(
        "vertebra".to_string(),
        Value::String(vertebra.to_string()),
    );
    for key in ["sign", "template_version", "template_source"] {
        if let Some(value) = opt_field(source_params, key) {
            candidate.insert(key.to_string(), value.clone());
        }
    }
    let bbox = opt_field(source_params, "bbox");
    let quad = opt_field(source_params, "quad");
    let endplate_points = opt_field(source_params, "endplate_points");
    let has_visual_mode = bbox.is_some() || quad.is_some() || endplate_points.is_some();
    if has_visual_mode {
        for (key, value) in [
            ("bbox", bbox),
            ("quad", quad),
            ("endplate_points", endplate_points),
        ] {
            if let Some(item) = value {
                candidate.insert(key.to_string(), item.clone());
            }
        }
        if let Some(item) = endplate_angle_deg {
            candidate.insert("endplate_angle_deg".to_string(), item.clone());
        }
        // Keep conflicting explicit fields so the shared resolver rejects
        // mixed visual-geometry + transform input instead of ignoring them.
        for key in ["cx", "cy", "lam", "phi_deg"] {
            if let Some(item) = opt_field(source_params, key) {
                candidate.insert(key.to_string(), item.clone());
            }
        }
    } else {
        for key in ["cx", "cy", "lam", "phi_deg"] {
            if let Some(item) = opt_field(source_params, key) {
                candidate.insert(key.to_string(), item.clone());
            }
        }
        if let Some(item) = endplate_angle_deg {
            candidate.insert("endplate_angle_deg".to_string(), item.clone());
            candidate.remove("phi_deg");
        }
    }
    let result = save_drafts(
        subject,
        series,
        frame,
        &[Value::Object(candidate)],
        options,
    )?;
    let mut row = result
        .get("results")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .cloned()
        .ok_or_else(|| "save_draft produced no result row".to_string())?;
    let repeat_value = result.get("repeat").cloned().unwrap_or(Value::Null);
    merge_into(&mut row, vec![("repeat", repeat_value)]);
    Ok(row)
}

// ---------------------------------------------------------------------------
// mark_missing
// ---------------------------------------------------------------------------

/// Mark a vertebra as missing/not visible on this frame (draft by default).
pub fn mark_missing(
    subject: &str,
    series: &str,
    frame: &str,
    vertebra: &str,
    options: &MarkMissingOptions<'_>,
) -> Result<Value, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    if !MISSING_REASONS.contains(&options.reason) {
        return Err(format!(
            "unknown reason: {}; available: ['blurred', 'endplate_not_visible', 'occluded', 'other', 'out_of_view', 'template_fail']",
            options.reason
        ));
    }
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let repeat_id = normalize_repeat_id(options.repeat).map_err(|err| err.to_string())?;
    let mut session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let (width_i, height_i) = (width as i32, height as i32);
    if let Some(rid) = &repeat_id {
        session
            .open_repeat(&image_path, rid, width_i, height_i)
            .map_err(|err| err.to_string())?;
    } else {
        session.open_image(&image_path, width_i, height_i);
    }
    raise_on_conflicts(
        &session.frame,
        &[vertebra],
        options.overwrite_confirmed,
    )?;
    let record = MissingRecord {
        vertebra: vertebra.to_string(),
        reason: options.reason.to_string(),
        position: "missing".to_string(),
        direction: "missing".to_string(),
        note: options.note.to_string(),
        anchor: None,
        review_state: "draft".to_string(),
        source: options.source.to_string(),
    };
    let review_state = record.review_state.clone();
    let source = record.source.clone();
    session
        .mark_missing(record)
        .map_err(|err| err.to_string())?;
    let status = frame_status(&session.frame).to_string();
    Ok(object_with(vec![
        ("ok", Value::Bool(true)),
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        (
            "repeat",
            match &repeat_id {
                Some(id) => Value::String(id.clone()),
                None => Value::Null,
            },
        ),
        ("vertebra", Value::String(vertebra.to_string())),
        ("reason", Value::String(options.reason.to_string())),
        ("note", Value::String(options.note.to_string())),
        ("review_state", Value::String(review_state)),
        ("source", Value::String(source)),
        ("frame_status", Value::String(status)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Transform, VERTEBRAE};
    use crate::series::scan_subject;
    use serde_json::json;

    fn write_image(path: &Path, width: u32, height: u32, fill: u8) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let img = image::GrayImage::from_pixel(width, height, image::Luma([fill]));
        img.save(path).unwrap();
    }

    fn make_subject() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        let high = root.join("高剂量X线");
        let low = root.join("低剂量X线序列");
        write_image(&high.join("R01.jpg"), 160, 120, 25);
        for index in 1..=3 {
            write_image(&low.join(format!("f{index:04}.jpg")), 160, 120, 220);
        }
        (dir, root)
    }

    fn save_template(root: &Path, vertebra: &str, source: &str, version: i32) {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            source,
            -1,
            2.0,
        )
        .unwrap();
        // Use save_template so version starts at 1; caller may pass custom
        // source/version through repeated saves when needed.
        let _ = version;
        session.save_template(&mut template).unwrap();
    }

    fn low_images(root: &Path) -> Vec<std::path::PathBuf> {
        scan_subject(root)
            .into_iter()
            .find(|s| s.kind == "low_dose")
            .unwrap()
            .images
    }

    #[test]
    fn save_draft_is_draft_only_and_respects_confirmed_protection() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let images = low_images(&root);
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        let params = json!({
            "cx": 80.0,
            "cy": 60.0,
            "lam": 0.5,
            "phi_deg": 5.0,
            "sign": -1,
            "template_version": 1,
        });
        let saved = save_draft(
            &root.to_string_lossy(),
            "low_dose",
            &images[1].file_name().unwrap().to_string_lossy(),
            "L3",
            &params,
            &opts,
        )
        .unwrap();
        assert_eq!(saved["ok"], json!(true));
        assert_eq!(saved["review_state"], json!("draft"));
        assert_eq!(saved["source"], json!("llm"));
        assert_eq!(saved["template_version"], json!(1));
        assert_eq!(saved["input_mode"], json!("transform"));
        assert_eq!(saved["repeat"], Value::Null);
        assert!(saved["edge_score"].as_f64().is_some());

        let frame = Session::new(&root)
            .unwrap()
            .store
            .load_frame(&images[1], 160, 120);
        let measurement = &frame.vertebrae["L3"];
        assert_eq!(measurement.review_state, "draft");
        assert_eq!(measurement.source, "llm");
        assert_eq!(measurement.transform.as_ref().unwrap().cx, 80.0);

        // Confirm and verify protection.
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[1], 160, 120);
        session.frame.vertebrae.get_mut("L3").unwrap().review_state = "confirmed".to_string();
        session.save_frame().unwrap();
        let err = save_draft(
            &root.to_string_lossy(),
            "low_dose",
            &images[1].file_name().unwrap().to_string_lossy(),
            "L3",
            &params,
            &opts,
        )
        .unwrap_err();
        assert!(err.contains("refusing to overwrite confirmed annotation(s): L3: confirmed measurement"));
        assert!(err.contains("pass overwrite_confirmed=True to override explicitly"));
        let missing_err = mark_missing(
            &root.to_string_lossy(),
            "low_dose",
            &images[1].file_name().unwrap().to_string_lossy(),
            "L3",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(missing_err.contains("confirmed"));

        // Explicit overwrite demotes back to draft.
        let override_opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            overwrite_confirmed: true,
            ..Default::default()
        };
        let saved2 = save_draft(
            &root.to_string_lossy(),
            "low_dose",
            &images[1].file_name().unwrap().to_string_lossy(),
            "L3",
            &params,
            &override_opts,
        )
        .unwrap();
        assert_eq!(saved2["review_state"], json!("draft"));
    }

    #[test]
    fn save_draft_overwrites_human_draft_like_python_core() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let images = low_images(&root);
        let session = Session::new(&root).unwrap();
        let template = session.template("L3").unwrap().clone();
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[0], 160, 120);
        let mut human = Measurement::from_template(
            &template,
            &Transform::new(10.0, 10.0, 0.5, 0.0),
        );
        human.review_state = "draft".to_string();
        human.source = "human".to_string();
        session.add_measurement(human).unwrap();

        let saved = save_draft(
            &root.to_string_lossy(),
            "low_dose",
            &images[0].file_name().unwrap().to_string_lossy(),
            "L3",
            &json!({"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0, "template_version": 1}),
            &SaveDraftOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(saved["source"], json!("llm"));
        let frame = Session::new(&root)
            .unwrap()
            .store
            .load_frame(&images[0], 160, 120);
        assert_eq!(frame.vertebrae["L3"].source, "llm");
        assert_eq!(frame.vertebrae["L3"].review_state, "draft");
    }

    #[test]
    fn save_drafts_batch_validation_conflicts_and_partial_failure_semantics() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        save_template(&root, "L1", "高剂量X线/R01.jpg", 1);
        let images = low_images(&root);
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        let base = json!({
            "vertebra": "L3",
            "cx": 80.0,
            "cy": 60.0,
            "lam": 0.5,
            "phi_deg": 0.0,
            "template_version": 1,
        });
        // Empty candidate list.
        assert_eq!(
            save_drafts(&root.to_string_lossy(), "low_dose", "f0001", &[], &opts).unwrap_err(),
            "candidates must not be empty"
        );
        // Duplicate candidate.
        let dup_err = save_drafts(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            &[base.clone(), base.clone()],
            &opts,
        )
        .unwrap_err();
        assert!(dup_err.contains("duplicate candidate for vertebra L3"));
        assert!(!Path::new(&root)
            .join(".anno")
            .join("frames")
            .exists());
        // Invalid candidate fields; no file written.
        for bad in [
            json!({"vertebra":"L3","cx":80.0,"cy":60.0,"lam":0.0,"phi_deg":0.0,"template_version":1}),
            json!({"vertebra":"L3","cx":80.0,"cy":60.0,"lam":0.5,"phi_deg":0.0,"sign":0,"template_version":1}),
        ] {
            assert!(save_drafts(&root.to_string_lossy(), "low_dose", "f0001", &[bad], &opts).is_err());
        }
        // Candidate source is ignored; function-level source wins.
        let batch = save_drafts(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            &[
                {
                    let mut item = base.clone();
                    item.as_object_mut()
                        .unwrap()
                        .insert("source".to_string(), json!("human"));
                    item
                },
                json!({
                    "vertebra":"L1","cx":60.0,"cy":40.0,"lam":0.5,"phi_deg":0.0,
                    "template_version":1
                }),
            ],
            &opts,
        )
        .unwrap();
        assert_eq!(batch["saved"], json!(2));
        assert_eq!(batch["frame_status"], json!("draft"));
        assert_eq!(batch["results"][0]["source"], json!("llm"));
        assert_eq!(batch["results"][1]["source"], json!("llm"));

        // Batch conflict against confirmed L3 leaves L1 untouched (all-or-none).
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[0], 160, 120);
        session.frame.vertebrae.get_mut("L3").unwrap().review_state = "confirmed".to_string();
        session.save_frame().unwrap();
        let err = save_drafts(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            &[
                json!({"vertebra":"L3","cx":80.0,"cy":60.0,"lam":0.5,"phi_deg":0.0,"template_version":1}),
                json!({"vertebra":"L1","cx":61.0,"cy":41.0,"lam":0.5,"phi_deg":0.0,"template_version":1}),
            ],
            &opts,
        )
        .unwrap_err();
        assert!(err.contains("L3: confirmed measurement"));
        let frame = Session::new(&root).unwrap().store.load_frame(&images[0], 160, 120);
        assert_eq!(frame.vertebrae["L1"].transform.as_ref().unwrap().cx, 60.0);
    }

    #[test]
    fn save_draft_input_modes_and_validation_errors() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        let subject = root.to_string_lossy();
        let both = save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"phi_deg": 5.0, "endplate_angle_deg": 30.0, "template_version": 1}),
            &opts,
        )
        .unwrap_err();
        assert_eq!(both, "provide either phi_deg or endplate_angle_deg, not both");
        let mixed = save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"bbox": [70, 50, 170, 170], "phi_deg": 10.0, "template_version": 1}),
            &opts,
        )
        .unwrap_err();
        assert!(mixed.contains("not both"));
        // bbox mode
        let saved = save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"bbox": [70, 50, 170, 170], "template_version": 1}),
            &opts,
        )
        .unwrap();
        assert_eq!(saved["input_mode"], json!("bbox"));
        assert_eq!(saved["cx"], json!(120.0));
        assert_eq!(saved["lam"], json!(2.0));
        assert_eq!(saved["bbox"], json!([70.0, 50.0, 170.0, 170.0]));
        // endplate_points mode
        let ep = save_draft(
            &subject,
            "low_dose",
            "f0002",
            "L3",
            &json!({"endplate_points": [[80, 70], [160, 70]], "template_version": 1}),
            &opts,
        )
        .unwrap();
        assert_eq!(ep["input_mode"], json!("endplate_points"));
        assert!(ep["lam"].as_f64().unwrap() > 0.0);
        // quad mode
        let quad = save_draft(
            &subject,
            "low_dose",
            "f0003",
            "L3",
            &json!({"quad": [[60,40],[160,40],[160,160],[60,160]], "template_version": 1}),
            &opts,
        )
        .unwrap();
        assert_eq!(quad["input_mode"], json!("quad"));
        assert_eq!(quad["cx"], json!(110.0));
        assert_eq!(quad["cy"], json!(100.0));
    }

    #[test]
    fn mark_missing_validates_reasons_and_does_not_overwrite_confirmed() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let opts = MarkMissingOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        let subject = root.to_string_lossy();
        let unknown_vert = mark_missing(
            &subject,
            "low_dose",
            "f0001",
            "XX",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(unknown_vert, "unknown vertebra: XX");
        let bad_reason = mark_missing(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                reason: "bogus",
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(
            bad_reason,
            "unknown reason: bogus; available: ['blurred', 'endplate_not_visible', 'occluded', 'other', 'out_of_view', 'template_fail']"
        );

        // All missing records are drafts and do not confirm the frame.
        for vertebra in VERTEBRAE {
            let result = mark_missing(
                &subject,
                "low_dose",
                "f0001",
                vertebra,
                &MarkMissingOptions {
                    data_root: Some(dir.path()),
                    reason: "out_of_view",
                    note: "n",
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result["review_state"], json!("draft"));
            assert_eq!(result["source"], json!("llm"));
        }
        let frame = Session::new(&root).unwrap().store.load_frame(&low_images(&root)[0], 160, 120);
        assert_eq!(frame_status(&frame), "draft");
        assert_eq!(frame.missing.len(), 6);

        // Confirm L3 missing record and verify refusal; then explicit overwrite.
        let mut session = Session::new(&root).unwrap();
        session.open_image(&low_images(&root)[0], 160, 120);
        session.frame.missing.get_mut("L3").unwrap().review_state = "confirmed".to_string();
        session.save_frame().unwrap();
        let err = mark_missing(&subject, "low_dose", "f0001", "L3", &opts).unwrap_err();
        assert!(err.contains("L3: confirmed missing record"));
        let overwrite = mark_missing(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                overwrite_confirmed: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(overwrite["review_state"], json!("draft"));
    }

    #[test]
    fn repeat_scope_isolates_draft_and_missing_writes_and_rejects_bad_repeat() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let images = low_images(&root);
        let subject = root.to_string_lossy();
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            repeat: Some("R2"),
            ..Default::default()
        };
        let saved = save_draft(
            &subject,
            "low_dose",
            &images[0].file_name().unwrap().to_string_lossy(),
            "L3",
            &json!({"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0, "template_version": 1}),
            &opts,
        )
        .unwrap();
        assert_eq!(saved["repeat"], json!("R2"));
        let missing = mark_missing(
            &subject,
            "low_dose",
            &images[0].file_name().unwrap().to_string_lossy(),
            "L1",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                repeat: Some("R2"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(missing["repeat"], json!("R2"));
        let store = Session::new(&root).unwrap().store;
        assert!(!store.frame_path(&images[0]).exists());
        let repeat_frame = store.load_repeat(&images[0], "R2", 160, 120).unwrap();
        assert!(repeat_frame.vertebrae.contains_key("L3"));
        assert!(repeat_frame.missing.contains_key("L1"));

        let bad_repeat = save_draft(
            &subject,
            "low_dose",
            &images[0].file_name().unwrap().to_string_lossy(),
            "L3",
            &json!({"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0, "template_version": 1}),
            &SaveDraftOptions {
                data_root: Some(dir.path()),
                repeat: Some("R[2]"),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(bad_repeat.contains("invalid repeat"));
    }

    #[test]
    fn save_failure_rolls_back_in_memory_and_disk() {
        let (dir, root) = make_subject();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let images = low_images(&root);
        let subject = root.to_string_lossy();

        // Validation failure in a batch writes nothing at all.
        let result = save_drafts(
            &subject,
            "low_dose",
            "f0001",
            &[
                json!({"vertebra":"L3","cx":80.0,"cy":60.0,"lam":0.5,"phi_deg":0.0,"template_version":1}),
                json!({"vertebra":"L1","cx":60.0,"cy":40.0,"lam":0.5,"phi_deg":0.0,"template_version":1}),
            ],
            &SaveDraftOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(result.contains("L1 has no template"));
        assert!(!Session::new(&root).unwrap().store.frame_path(&images[0]).exists());

        // Force the actual disk write to fail by occupying the target JSON path
        // with a directory; the Session must restore its in-memory snapshot and
        // leave no partial/temp annotation behind.
        let store = Session::new(&root).unwrap().store;
        let frame_path = store.frame_path(&images[0]);
        if let Some(parent) = frame_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::create_dir(&frame_path).unwrap();
        let write_err = save_drafts(
            &subject,
            "low_dose",
            "f0001",
            &[json!({"vertebra":"L3","cx":80.0,"cy":60.0,"lam":0.5,"phi_deg":0.0,"template_version":1})],
            &SaveDraftOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(!write_err.is_empty());
        assert!(frame_path.is_dir());
        if let Some(parent) = frame_path.parent() {
            let leftovers: Vec<_> = std::fs::read_dir(parent)
                .unwrap()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".tmp")
                })
                .collect();
            assert!(leftovers.is_empty());
        }
        std::fs::remove_dir(&frame_path).unwrap();
        assert!(!Session::new(&root).unwrap().store.frame_path(&images[0]).exists());
    }
}
