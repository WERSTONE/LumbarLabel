//! Guidance, candidate resolution and measurement/missing mutation endpoints.
//!
//! Faithful Rust port of `lumbarlabel/api/handlers_measurements.py`.

use std::path::{Path, PathBuf};

use lumbarlabel_core::geometry;
use lumbarlabel_core::guidance;
use lumbarlabel_core::imaging;
use lumbarlabel_core::json_util::{json_f64, json_i64, py_float, py_str, round4, round6, round_n};
use lumbarlabel_core::mcp_candidates::{normalize_sign, normalize_transform, resolve_candidate};
use lumbarlabel_core::mcp_data::pick_template;
use lumbarlabel_core::models::{
    MissingRecord, Measurement, Transform, VERTEBRAE,
};
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::series::{resolve_frame, resolve_series};
use lumbarlabel_core::session::Session;
use serde_json::{Map, Value};

use crate::common::{
    body_alias_str, body_anchor, body_bool, body_optional_int, body_optional_str,
    body_required_str, map_core_error, map_path_error, map_store_error, parse_repeat,
    require_vertebra, ApiError, ApiResult, Body,
};
use crate::frame_store::{
    frame_detail_payload, load_frame_session, repeat_payload_fields, templates_payload,
    LoadedFrame,
};
use crate::history::{capture_history_files, FileSnapshot};
use crate::state::ApiState;

const MISSING_REASONS: [&str; 6] = [
    "blurred",
    "endplate_not_visible",
    "occluded",
    "other",
    "out_of_view",
    "template_fail",
];

const MISSING_POSITIONS: [&str; 3] = ["measured", "missing", "not_attempted"];

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn subject_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn py_repr_str(value: &str) -> String {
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

fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_repr_str(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{}: {}", py_repr_str(key), py_repr(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn invalid_value(err: String) -> ApiError {
    ApiError::bad_request(err, "invalid request")
}

fn template_version_i32(value: Option<i64>) -> ApiResult<Option<i32>> {
    match value {
        None => Ok(None),
        Some(number) => i32::try_from(number).map(Some).map_err(|_| {
            ApiError::bad_request(
                format!("template_version out of range: {number}"),
                "invalid request",
            )
        }),
    }
}

fn optional_int_from_value(value: Option<&Value>, name: &str) -> ApiResult<Option<i64>> {
    let mut tmp = Map::new();
    if let Some(value) = value {
        tmp.insert(name.to_string(), value.clone());
    }
    body_optional_int(&tmp, name)
}

fn optional_str_from_value(value: Option<&Value>, name: &str) -> ApiResult<Option<String>> {
    let mut tmp = Map::new();
    if let Some(value) = value {
        tmp.insert(name.to_string(), value.clone());
    }
    body_optional_str(&tmp, name, None)
}

fn require_transform_object(body: &Body) -> ApiResult<&Map<String, Value>> {
    let Some(value) = body.get("transform") else {
        return Err(ApiError::bad_request(
            "field 'transform' must be an object",
            "got NoneType",
        ));
    };
    let Some(transform) = value.as_object() else {
        return Err(ApiError::bad_request(
            "field 'transform' must be an object",
            format!("got {}", py_type_name(value)),
        ));
    };
    for key in ["cx", "cy", "lam", "phi_deg"] {
        if !transform.contains_key(key)
            || transform.get(key).map(|value| value.is_null()).unwrap_or(true)
        {
            return Err(ApiError::bad_request(
                format!("transform missing field {}", py_repr_str(key)),
                "transform requires {cx, cy, lam, phi_deg}",
            ));
        }
    }
    Ok(transform)
}

fn conflict_for(frame: &lumbarlabel_core::models::FrameAnnotation, vertebra: &str) -> Option<String> {
    if let Some(measurement) = frame.vertebrae.get(vertebra) {
        if measurement.review_state == "confirmed" {
            return Some(format!("{vertebra}: confirmed measurement"));
        }
    }
    if let Some(record) = frame.missing.get(vertebra) {
        if record.review_state == "confirmed" {
            return Some(format!("{vertebra}: confirmed missing record"));
        }
    }
    None
}

fn frame_history_paths(
    session: &Session,
    image_path: &Path,
    repeat: Option<&str>,
) -> ApiResult<Vec<PathBuf>> {
    match repeat {
        Some(repeat_id) => Ok(vec![session
            .store
            .repeat_path(image_path, repeat_id)
            .map_err(map_store_error)?]),
        None => Ok(vec![session.store.frame_path(image_path)]),
    }
}

fn capture_frame_history(
    session: &Session,
    image_path: &Path,
    repeat: Option<&str>,
) -> ApiResult<Vec<FileSnapshot>> {
    let paths = frame_history_paths(session, image_path, repeat)?;
    capture_history_files(&paths)
}

fn record_frame_history(
    state: &ApiState,
    root: &Path,
    label: &str,
    before: Vec<FileSnapshot>,
    series: &str,
    image_path: &Path,
) -> ApiResult<()> {
    state.record_history(
        root,
        label,
        before,
        Some(series.to_string()),
        Some(file_name_of(image_path)),
    )?;
    Ok(())
}

fn with_measurement_vertebra(measurement: &Measurement, vertebra: &str) -> Value {
    let mut value = measurement.to_value();
    if let Value::Object(ref mut map) = value {
        map.insert("vertebra".to_string(), Value::String(vertebra.to_string()));
    }
    value
}

fn with_missing_vertebra(record: &MissingRecord, vertebra: &str) -> Value {
    let mut value = record.to_value();
    if let Value::Object(ref mut map) = value {
        map.insert("vertebra".to_string(), Value::String(vertebra.to_string()));
    }
    value
}

fn points_value(points: &[[f64; 2]]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|point| {
                Value::Array(vec![json_f64(point[0]), json_f64(point[1])])
            })
            .collect(),
    )
}

fn finish_frame_payload(
    mut payload: Map<String, Value>,
    session: &Session,
    image_path: &Path,
) -> Value {
    let detail = frame_detail_payload(&session.frame, session, image_path);
    payload.insert("frame".to_string(), detail);
    payload.insert(
        "frame_status".to_string(),
        Value::String(session.frame_status().to_string()),
    );
    for (key, value) in repeat_payload_fields(session) {
        payload.insert(key, value);
    }
    Value::Object(payload)
}

fn load_frame(
    state: &ApiState,
    subject: &str,
    series: &str,
    frame: &str,
    repeat: Option<&str>,
) -> ApiResult<LoadedFrame> {
    let data_root = state.data_root();
    load_frame_session(&data_root, subject, series, frame, repeat)
}

// ---------------------------------------------------------------------------
// guidance / resolve (read-only)
// ---------------------------------------------------------------------------

pub fn guidance_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let transform = require_transform_object(body)?;
    let template_version = template_version_i32(body_optional_int(body, "template_version")?)?;
    let template_source = match body_optional_str(body, "template_source", None)? {
        Some(text) if text.is_empty() => None,
        other => other,
    };
    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_core_error)?;
    let image_path = resolve_frame(&entry, &frame).map_err(map_core_error)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    let template = pick_template(
        &session,
        &vertebra,
        template_version,
        template_source.as_deref(),
    )
    .map_err(invalid_value)?;
    let (cx, cy, lam, phi) = normalize_transform(
        transform.get("cx").expect("validated cx"),
        transform.get("cy").expect("validated cy"),
        transform.get("lam").expect("validated lam"),
        transform.get("phi_deg").expect("validated phi_deg"),
        &vertebra,
    )
    .map_err(invalid_value)?;
    let contour = geometry::similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        [cx, cy],
        lam,
        phi,
    );
    let gray = imaging::load_gray(&image_path)
        .map_err(|err| ApiError::internal("无法加载图像", err))?;
    let suggestion = guidance::suggest_translation(&gray, &contour, 8);

    let mut current = Map::new();
    current.insert("cx".to_string(), json_f64(round4(cx)));
    current.insert("cy".to_string(), json_f64(round4(cy)));
    current.insert("lam".to_string(), json_f64(round6(lam)));
    current.insert("phi_deg".to_string(), json_f64(round4(phi)));

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert(
        "frame".to_string(),
        Value::String(file_name_of(&image_path)),
    );
    payload.insert("vertebra".to_string(), Value::String(vertebra.clone()));
    payload.insert("applied".to_string(), Value::Bool(false));
    payload.insert("read_only".to_string(), Value::Bool(true));
    match suggestion {
        None => {
            payload.insert("suggestion".to_string(), Value::Null);
            payload.insert(
                "current_transform".to_string(),
                Value::Object(current),
            );
        }
        Some(suggestion) => {
            let mut suggestion_map = Map::new();
            suggestion_map.insert("dx".to_string(), json_i64(suggestion.dx as i64));
            suggestion_map.insert("dy".to_string(), json_i64(suggestion.dy as i64));
            suggestion_map.insert(
                "baseline_score".to_string(),
                json_f64(round_n(suggestion.baseline_score, 5)),
            );
            suggestion_map.insert(
                "best_score".to_string(),
                json_f64(round_n(suggestion.best_score, 5)),
            );
            suggestion_map.insert(
                "gain".to_string(),
                json_f64(round_n(suggestion.gain, 5)),
            );
            payload.insert(
                "suggestion".to_string(),
                Value::Object(suggestion_map),
            );
            payload.insert(
                "current_transform".to_string(),
                Value::Object(current.clone()),
            );
            let mut suggested = current;
            suggested.insert(
                "cx".to_string(),
                json_f64(round4(cx + suggestion.dx as f64)),
            );
            suggested.insert(
                "cy".to_string(),
                json_f64(round4(cy + suggestion.dy as f64)),
            );
            payload.insert(
                "suggested_transform".to_string(),
                Value::Object(suggested),
            );
        }
    }
    Ok(Value::Object(payload))
}

pub fn resolve_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let Some(candidate_value) = body.get("candidate") else {
        return Err(ApiError::bad_request(
            "field 'candidate' must be an object",
            "got NoneType",
        ));
    };
    let Some(candidate_obj) = candidate_value.as_object() else {
        return Err(ApiError::bad_request(
            "field 'candidate' must be an object",
            format!("got {}", py_type_name(candidate_value)),
        ));
    };
    let mut candidate = candidate_obj.clone();
    if let Some(candidate_vertebra) = candidate.get("vertebra") {
        if !candidate_vertebra.is_null() && py_str(candidate_vertebra) != vertebra {
            return Err(ApiError::bad_request(
                format!(
                    "candidate vertebra {} does not match {}",
                    py_repr(candidate_vertebra),
                    py_repr_str(&vertebra)
                ),
                "remove candidate.vertebra or make it match the request vertebra",
            ));
        }
    }
    candidate.insert("vertebra".to_string(), Value::String(vertebra.clone()));

    let raw_version = match body.get("template_version") {
        Some(value) if !value.is_null() => Some(value),
        _ => match candidate.get("template_version") {
            Some(value) if !value.is_null() => Some(value),
            _ => None,
        },
    };
    let raw_source = match body.get("template_source") {
        Some(value) if !value.is_null() => Some(value),
        _ => match candidate.get("template_source") {
            Some(value) if !value.is_null() => Some(value),
            _ => None,
        },
    };
    let template_version = optional_int_from_value(raw_version, "template_version")?;
    let template_source = optional_str_from_value(raw_source, "template_source")?;
    if let Some(version) = template_version {
        candidate.insert("template_version".to_string(), json_i64(version));
    }
    if let Some(source) = template_source {
        candidate.insert("template_source".to_string(), Value::String(source));
    }

    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_core_error)?;
    resolve_frame(&entry, &frame).map_err(map_core_error)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    let version_i32 = template_version_i32(template_version)?;
    let source_ref = candidate
        .get("template_source")
        .and_then(Value::as_str)
        .map(str::to_string);
    let template = pick_template(
        &session,
        &vertebra,
        version_i32,
        source_ref.as_deref(),
    )
    .map_err(invalid_value)?;
    let candidate_value = Value::Object(candidate);
    let resolved = resolve_candidate(
        &candidate_value,
        &template,
        &format!("{vertebra} candidate"),
    )
    .map_err(invalid_value)?;
    let Some(resolved_map) = resolved.as_object() else {
        return Err(ApiError::internal(
            "invalid resolved candidate",
            "resolved candidate must be an object",
        ));
    };
    let resolved_number = |key: &str| -> ApiResult<f64> {
        match resolved_map.get(key) {
            Some(value) => py_float(value).map_err(invalid_value),
            None => Err(ApiError::internal(
                "invalid resolved candidate",
                format!("missing field {key}"),
            )),
        }
    };
    let cx = resolved_number("cx")?;
    let cy = resolved_number("cy")?;
    let lam = resolved_number("lam")?;
    let phi = resolved_number("phi_deg")?;
    let sign = resolved_map
        .get("sign")
        .and_then(Value::as_i64)
        .unwrap_or(template.endplate.sign as i64) as i32;
    let contour = geometry::similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        [cx, cy],
        lam,
        phi,
    );
    let angle = geometry::wrap_deg(template.endplate.angle_deg + phi);
    let area = template.area_px2 * lam * lam;
    let contour_bbox = if contour.is_empty() {
        Value::Null
    } else {
        let mut low_x = f64::INFINITY;
        let mut low_y = f64::INFINITY;
        let mut high_x = f64::NEG_INFINITY;
        let mut high_y = f64::NEG_INFINITY;
        for point in &contour {
            low_x = low_x.min(point[0]);
            low_y = low_y.min(point[1]);
            high_x = high_x.max(point[0]);
            high_y = high_y.max(point[1]);
        }
        Value::Array(vec![
            json_f64(round4(low_x)),
            json_f64(round4(low_y)),
            json_f64(round4(high_x)),
            json_f64(round4(high_y)),
        ])
    };
    let bbox = match resolved_map.get("bbox") {
        Some(Value::Array(items)) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                let number = py_float(item).map_err(invalid_value)?;
                values.push(json_f64(round4(number)));
            }
            Value::Array(values)
        }
        _ => contour_bbox.clone(),
    };
    let endplate_points = if template.endplate.arc_points.is_empty() {
        Value::Null
    } else {
        let transformed = geometry::similarity_apply(
            &template.endplate.arc_points,
            template.centroid_array(),
            [cx, cy],
            lam,
            phi,
        );
        points_value(&transformed)
    };
    let lam_raw = match resolved_map.get("lam_raw") {
        Some(value) => py_float(value).map_err(invalid_value)?,
        None => lam,
    };
    let mut cand = Map::new();
    cand.insert(
        "vertebra".to_string(),
        Value::String(template.vertebra.clone()),
    );
    cand.insert("cx".to_string(), json_f64(round4(cx)));
    cand.insert("cy".to_string(), json_f64(round4(cy)));
    cand.insert("lam".to_string(), json_f64(round6(lam)));
    cand.insert("phi_deg".to_string(), json_f64(round4(phi)));
    cand.insert("angle_deg".to_string(), json_f64(round4(angle)));
    cand.insert("sign".to_string(), json_i64(sign as i64));
    cand.insert("area_px2".to_string(), json_f64(round4(area)));
    cand.insert("contour".to_string(), points_value(&contour));
    cand.insert(
        "centroid".to_string(),
        Value::Array(vec![json_f64(round4(cx)), json_f64(round4(cy))]),
    );
    cand.insert("bbox".to_string(), bbox);
    cand.insert("contour_bbox".to_string(), contour_bbox);
    cand.insert("endplate_points".to_string(), endplate_points);
    cand.insert(
        "endplate_angle_deg".to_string(),
        json_f64(round4(angle)),
    );
    cand.insert(
        "input_mode".to_string(),
        Value::String(
            resolved_map
                .get("input_mode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ),
    );
    cand.insert(
        "lam_clamped".to_string(),
        Value::Bool(
            resolved_map
                .get("lam_clamped")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
    );
    cand.insert("lam_raw".to_string(), json_f64(round6(lam_raw)));
    cand.insert(
        "template_version".to_string(),
        json_i64(template.version as i64),
    );
    cand.insert(
        "template_source".to_string(),
        Value::String(template.source_image.clone()),
    );
    let mut payload = Map::new();
    payload.insert("candidate".to_string(), Value::Object(cand));
    Ok(Value::Object(payload))
}

// ---------------------------------------------------------------------------
// measurement mutations
// ---------------------------------------------------------------------------

pub fn save_measurement_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let transform = require_transform_object(body)?;
    let review_state = match body.get("review_state") {
        None | Some(Value::Null) => "draft".to_string(),
        Some(Value::String(text)) if text == "draft" || text == "confirmed" => text.clone(),
        Some(value) => {
            return Err(ApiError::bad_request(
                format!("invalid review_state: {}", py_repr(value)),
                "available: draft, confirmed",
            ))
        }
    };
    let source = body_optional_str(body, "source", Some("web"))?
        .unwrap_or_else(|| "web".to_string());
    let template_version = template_version_i32(body_optional_int(body, "template_version")?)?;
    let template_source = match body_optional_str(body, "template_source", None)? {
        Some(text) if text.is_empty() => None,
        other => other,
    };
    let overwrite_confirmed = body_bool(body, "overwrite_confirmed", false)?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let sign_raw = match body.get("sign") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value),
    };

    let _guard = state.mutation_lock.lock().unwrap();
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        ..
    } = load_frame(
        state,
        &subject,
        &series,
        &frame,
        repeat.as_deref(),
    )?;
    let history_before = capture_frame_history(&session, &image_path, repeat.as_deref())?;
    if !overwrite_confirmed {
        if let Some(conflict) = conflict_for(&session.frame, &vertebra) {
            return Err(ApiError::conflict(
                format!("refusing to overwrite confirmed annotation: {conflict}"),
                "pass overwrite_confirmed=true to override explicitly",
            ));
        }
    }
    let template = pick_template(
        &session,
        &vertebra,
        template_version,
        template_source.as_deref(),
    )
    .map_err(invalid_value)?;
    let (cx, cy, lam, phi) = normalize_transform(
        transform.get("cx").expect("validated cx"),
        transform.get("cy").expect("validated cy"),
        transform.get("lam").expect("validated lam"),
        transform.get("phi_deg").expect("validated phi_deg"),
        &vertebra,
    )
    .map_err(invalid_value)?;
    let sign = normalize_sign(sign_raw, template.endplate.sign, &vertebra)
        .map_err(invalid_value)?;
    let mut measurement = Measurement::from_template(&template, &Transform::new(cx, cy, lam, phi));
    measurement.sign = sign;
    measurement.review_state = review_state;
    measurement.source = source;
    let gray = imaging::load_gray(&image_path)
        .map_err(|err| ApiError::internal("无法加载图像", err))?;
    measurement.edge_score = Some(guidance::edge_score(&gray, &measurement.contour));
    session
        .add_measurement(measurement.clone())
        .map_err(map_store_error)?;
    record_frame_history(
        state,
        &root,
        &format!("保存 {vertebra}"),
        history_before,
        &entry.name,
        &image_path,
    )?;

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert(
        "measurement".to_string(),
        with_measurement_vertebra(&measurement, &vertebra),
    );
    Ok(finish_frame_payload(payload, &session, &image_path))
}

pub fn confirm_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let targets: Option<Vec<String>> = match body.get("vertebrae") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            if items.iter().any(|item| !item.is_string()) {
                let raw = body.get("vertebrae").unwrap();
                return Err(ApiError::bad_request(
                    "field 'vertebrae' must be a list of strings",
                    format!("got {}", py_repr(raw)),
                ));
            }
            let mut list: Vec<String> = Vec::new();
            for item in items {
                let level = item.as_str().unwrap_or("").to_string();
                if !VERTEBRAE.contains(&level.as_str()) {
                    return Err(ApiError::bad_request(
                        format!("unknown vertebra: {}", py_repr_str(&level)),
                        format!("available: {}", VERTEBRAE.join(", ")),
                    ));
                }
                if !list.contains(&level) {
                    list.push(level);
                }
            }
            Some(list)
        }
        Some(value) => {
            return Err(ApiError::bad_request(
                "field 'vertebrae' must be a list of strings",
                format!("got {}", py_repr(value)),
            ))
        }
    };

    let _guard = state.mutation_lock.lock().unwrap();
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        ..
    } = load_frame(
        state,
        &subject,
        &series,
        &frame,
        repeat.as_deref(),
    )?;
    let history_before = capture_frame_history(&session, &image_path, repeat.as_deref())?;
    let confirmed_targets: Vec<String> = match targets {
        None => {
            let mut levels: Vec<String> = session.frame.vertebrae.keys().cloned().collect();
            for level in session.frame.missing.keys() {
                if !session.frame.vertebrae.contains_key(level) && !levels.contains(level) {
                    levels.push(level.clone());
                }
            }
            levels
        }
        Some(targets) => targets
            .into_iter()
            .filter(|level| {
                session.frame.vertebrae.contains_key(level)
                    || session.frame.missing.contains_key(level)
            })
            .collect(),
    };
    if !confirmed_targets.is_empty() {
        let gray = imaging::load_gray(&image_path)
            .map_err(|err| ApiError::internal("无法加载图像", err))?;
        session
            .save_frame_transactionally(|frame| {
                for level in &confirmed_targets {
                    if let Some(measurement) = frame.vertebrae.get_mut(level) {
                        measurement.review_state = "confirmed".to_string();
                        if measurement.edge_score.is_none() {
                            measurement.edge_score =
                                Some(guidance::edge_score(&gray, &measurement.contour));
                        }
                    }
                    if let Some(record) = frame.missing.get_mut(level) {
                        record.review_state = "confirmed".to_string();
                    }
                }
                Ok(())
            })
            .map_err(map_store_error)?;
        record_frame_history(
            state,
            &root,
            "确认标注",
            history_before,
            &entry.name,
            &image_path,
        )?;
    }

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert(
        "confirmed".to_string(),
        Value::Array(
            confirmed_targets
                .iter()
                .map(|level| Value::String(level.clone()))
                .collect(),
        ),
    );
    Ok(finish_frame_payload(payload, &session, &image_path))
}

pub fn delete_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let overwrite_confirmed = body_bool(body, "overwrite_confirmed", false)?;

    let _guard = state.mutation_lock.lock().unwrap();
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        ..
    } = load_frame(
        state,
        &subject,
        &series,
        &frame,
        repeat.as_deref(),
    )?;
    let measurement = session.frame.vertebrae.get(&vertebra).cloned();
    let record = session.frame.missing.get(&vertebra).cloned();
    let mut confirmed_kinds: Vec<&str> = Vec::new();
    if measurement
        .as_ref()
        .map(|item| item.review_state == "confirmed")
        .unwrap_or(false)
    {
        confirmed_kinds.push("measurement");
    }
    if record
        .as_ref()
        .map(|item| item.review_state == "confirmed")
        .unwrap_or(false)
    {
        confirmed_kinds.push("missing");
    }
    if !confirmed_kinds.is_empty() && !overwrite_confirmed {
        return Err(ApiError::conflict(
            format!(
                "refusing to delete confirmed annotation: {vertebra} {}",
                confirmed_kinds[0]
            ),
            "pass overwrite_confirmed=true to delete explicitly",
        ));
    }
    let history_before = capture_frame_history(&session, &image_path, repeat.as_deref())?;
    let existed = measurement.is_some() || record.is_some();
    if existed {
        session
            .save_frame_transactionally(|frame_annotation| {
                frame_annotation.vertebrae.remove(vertebra.as_str());
                frame_annotation.missing.remove(vertebra.as_str());
                Ok(())
            })
            .map_err(map_store_error)?;
        record_frame_history(
            state,
            &root,
            &format!("删除 {vertebra}"),
            history_before,
            &entry.name,
            &image_path,
        )?;
    }

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("vertebra".to_string(), Value::String(vertebra));
    payload.insert("deleted".to_string(), Value::Bool(existed));
    Ok(finish_frame_payload(payload, &session, &image_path))
}

pub fn select_template_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let template_source = body_required_str(body, "template_source")?;
    let template_version = body_optional_int(body, "template_version")?;
    let series = body_optional_str(body, "series", None)?;
    let frame = body_optional_str(body, "frame", None)?;
    let data_root = state.data_root();

    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let mut history_series: Option<String> = None;
    let mut history_frame: Option<String> = None;
    if let Some(series_name) = series.filter(|value| !value.is_empty()) {
        let entry = resolve_series(&root, &series_name).map_err(map_core_error)?;
        history_series = Some(entry.name.clone());
        if let Some(frame_name) = frame.filter(|value| !value.is_empty()) {
            let resolved = resolve_frame(&entry, &frame_name).map_err(map_core_error)?;
            history_frame = Some(file_name_of(&resolved));
        }
    }
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let variants = session.template_variants_for(&vertebra);
    let matched = variants
        .iter()
        .find(|variant| {
            variant.source_image == template_source
                && template_version
                    .map(|version| variant.version as i64 == version)
                    .unwrap_or(true)
        })
        .cloned();
    let Some(matched) = matched else {
        let available = variants
            .iter()
            .map(|variant| {
                format!(
                    "{{'version': {}, 'source_image': {}}}",
                    variant.version,
                    py_repr_str(&variant.source_image)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let version_repr = template_version
            .map(|value| value.to_string())
            .unwrap_or_else(|| "None".to_string());
        return Err(ApiError::not_found(
            format!("{vertebra}: template variant not found"),
            format!(
                "source={} version={}; available=[{}]",
                py_repr_str(&template_source),
                version_repr,
                available
            ),
        ));
    };
    let history_before = capture_history_files(&[session.store.templates_path()])?;
    let selected = session
        .select_template(
            &vertebra,
            &template_source,
            Some(matched.version),
        )
        .map_err(map_store_error)?;
    if !selected {
        return Err(ApiError::new(
            500,
            "failed to select template variant",
            "failed to select template variant",
        ));
    }
    state.record_history(
        &root,
        &format!("切换 {vertebra} 模板"),
        history_before,
        history_series,
        history_frame,
    )?;

    let mut selected_payload = Map::new();
    selected_payload.insert(
        "version".to_string(),
        json_i64(matched.version as i64),
    );
    selected_payload.insert(
        "source_image".to_string(),
        Value::String(matched.source_image.clone()),
    );
    selected_payload.insert(
        "angle_deg".to_string(),
        json_f64(round4(matched.endplate.angle_deg)),
    );
    selected_payload.insert(
        "sign".to_string(),
        json_i64(matched.endplate.sign as i64),
    );
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("vertebra".to_string(), Value::String(vertebra));
    payload.insert(
        "selected".to_string(),
        Value::Object(selected_payload),
    );
    payload.insert("templates".to_string(), templates_payload(&session));
    Ok(Value::Object(payload))
}

pub fn mark_missing_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let mut reason = body_optional_str(body, "reason", Some("occluded"))?
        .unwrap_or_else(|| "occluded".to_string());
    if reason.is_empty() {
        reason = "occluded".to_string();
    }
    if !MISSING_REASONS.contains(&reason.as_str()) {
        let mut available = MISSING_REASONS.to_vec();
        available.sort_unstable();
        return Err(ApiError::bad_request(
            format!("unknown reason: {}", py_repr_str(&reason)),
            format!("available: {}", available.join(", ")),
        ));
    }
    let mut note = body_optional_str(body, "note", Some(""))?
        .unwrap_or_default();
    if note.is_empty() {
        note = String::new();
    }
    let review_state_raw = body.get("review_state");
    let review_state_provided = review_state_raw
        .map(|value| !value.is_null())
        .unwrap_or(false);
    let review_state = match review_state_raw {
        None | Some(Value::Null) => "confirmed".to_string(),
        Some(Value::String(text)) if text == "draft" || text == "confirmed" => text.clone(),
        Some(value) => {
            return Err(ApiError::bad_request(
                format!("invalid review_state: {}", py_repr(value)),
                "available: draft, confirmed",
            ))
        }
    };
    let mut source = body_optional_str(body, "source", Some("human"))?
        .unwrap_or_else(|| "human".to_string());
    if source.is_empty() {
        source = "human".to_string();
    }
    let anchor = body_anchor(body)?;
    let overwrite_confirmed = body_bool(body, "overwrite_confirmed", false)?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let position_raw = body_alias_str(body, &["position", "position_status"], None)?;
    let direction_raw = body_alias_str(body, &["direction", "direction_status"], None)?;

    let _guard = state.mutation_lock.lock().unwrap();
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        ..
    } = load_frame(
        state,
        &subject,
        &series,
        &frame,
        repeat.as_deref(),
    )?;
    let history_before = capture_frame_history(&session, &image_path, repeat.as_deref())?;
    let existing_measurement = session.frame.vertebrae.get(&vertebra).cloned();
    let position = match position_raw.as_deref() {
        None | Some("") => {
            if matches!(direction_raw.as_deref(), Some("missing") | Some("not_attempted"))
                && existing_measurement.is_some()
            {
                "measured".to_string()
            } else {
                "missing".to_string()
            }
        }
        Some(value) => value.to_string(),
    };
    if !MISSING_POSITIONS.contains(&position.as_str()) {
        return Err(ApiError::bad_request(
            format!("invalid position: {}", py_repr_str(&position)),
            format!("available: {}", MISSING_POSITIONS.join(", ")),
        ));
    }
    let direction = match direction_raw.as_deref() {
        None | Some("") => {
            if position == "not_attempted" {
                "not_attempted".to_string()
            } else {
                "missing".to_string()
            }
        }
        Some(value) => value.to_string(),
    };
    if !MISSING_POSITIONS.contains(&direction.as_str()) {
        return Err(ApiError::bad_request(
            format!("invalid direction: {}", py_repr_str(&direction)),
            format!("available: {}", MISSING_POSITIONS.join(", ")),
        ));
    }
    if !overwrite_confirmed {
        if let Some(conflict) = conflict_for(&session.frame, &vertebra) {
            return Err(ApiError::conflict(
                format!("refusing to overwrite confirmed annotation: {conflict}"),
                "pass overwrite_confirmed=true to override explicitly",
            ));
        }
    }

    if position == "measured" {
        let Some(_) = existing_measurement else {
            return Err(ApiError::bad_request(
                format!("{vertebra} has no measurement on this frame"),
                "apply a template measurement before setting direction-only missing",
            ));
        };
        session
            .save_frame_transactionally(|frame_annotation| {
                let direction_is_measured = direction == "measured";
                if let Some(measurement) = frame_annotation.vertebrae.get_mut(&vertebra) {
                    measurement.position_status = "measured".to_string();
                    measurement.direction_status = direction.clone();
                    if direction_is_measured {
                        measurement.missing_reason = None;
                        measurement.missing_note.clear();
                    } else {
                        measurement.missing_reason = Some(reason.clone());
                        measurement.missing_note = note.clone();
                    }
                    if review_state_provided {
                        measurement.review_state = review_state.clone();
                    }
                }
                frame_annotation.missing.remove(vertebra.as_str());
                Ok(())
            })
            .map_err(map_store_error)?;
        record_frame_history(
            state,
            &root,
            &format!("设置 {vertebra} 可见性"),
            history_before,
            &entry.name,
            &image_path,
        )?;
        let measurement = session
            .frame
            .vertebrae
            .get(&vertebra)
            .cloned()
            .ok_or_else(|| ApiError::internal("measurement missing after save", ""))?;
        let synthetic = MissingRecord {
            vertebra: vertebra.clone(),
            reason: reason.clone(),
            position: "measured".to_string(),
            direction: direction.clone(),
            note: note.clone(),
            anchor,
            review_state: measurement.review_state.clone(),
            source: source.clone(),
        };
        let mut payload = Map::new();
        payload.insert("ok".to_string(), Value::Bool(true));
        payload.insert(
            "subject".to_string(),
            Value::String(subject_name(&root)),
        );
        payload.insert("series".to_string(), Value::String(entry.name.clone()));
        payload.insert("vertebra".to_string(), Value::String(vertebra.clone()));
        payload.insert(
            "kind".to_string(),
            Value::String("direction_only".to_string()),
        );
        payload.insert(
            "measurement".to_string(),
            with_measurement_vertebra(&measurement, &vertebra),
        );
        payload.insert(
            "missing".to_string(),
            with_missing_vertebra(&synthetic, &vertebra),
        );
        return Ok(finish_frame_payload(payload, &session, &image_path));
    }

    let record = MissingRecord {
        vertebra: vertebra.clone(),
        reason: reason.clone(),
        position: position.clone(),
        direction: direction.clone(),
        note: note.clone(),
        anchor,
        review_state: review_state.clone(),
        source: source.clone(),
    };
    session
        .mark_missing(record.clone())
        .map_err(map_store_error)?;
    record_frame_history(
        state,
        &root,
        &format!("标记 {vertebra} 缺失"),
        history_before,
        &entry.name,
        &image_path,
    )?;

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("vertebra".to_string(), Value::String(vertebra.clone()));
    payload.insert("kind".to_string(), Value::String("missing".to_string()));
    payload.insert(
        "missing".to_string(),
        with_missing_vertebra(&record, &vertebra),
    );
    Ok(finish_frame_payload(payload, &session, &image_path))
}

pub fn clear_missing_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let overwrite_confirmed = body_bool(body, "overwrite_confirmed", false)?;

    let _guard = state.mutation_lock.lock().unwrap();
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        ..
    } = load_frame(
        state,
        &subject,
        &series,
        &frame,
        repeat.as_deref(),
    )?;
    let history_before = capture_frame_history(&session, &image_path, repeat.as_deref())?;
    let measurement = session.frame.vertebrae.get(&vertebra).cloned();
    let record = session.frame.missing.get(&vertebra).cloned();
    let needs_measurement_clear = measurement
        .as_ref()
        .map(|item| {
            item.position_status != "measured"
                || item.direction_status != "measured"
                || item.missing_reason.is_some()
                || !item.missing_note.is_empty()
        })
        .unwrap_or(false);
    let cleared = record.is_some() || needs_measurement_clear;
    if cleared && !overwrite_confirmed {
        let mut confirmed_kinds: Vec<&str> = Vec::new();
        if record
            .as_ref()
            .map(|item| item.review_state == "confirmed")
            .unwrap_or(false)
        {
            confirmed_kinds.push("missing");
        }
        if needs_measurement_clear
            && measurement
                .as_ref()
                .map(|item| item.review_state == "confirmed")
                .unwrap_or(false)
        {
            confirmed_kinds.push("measurement");
        }
        if let Some(first) = confirmed_kinds.first() {
            return Err(ApiError::conflict(
                format!("refusing to clear confirmed annotation: {vertebra} {first}"),
                "pass overwrite_confirmed=true to clear explicitly",
            ));
        }
    }

    if cleared {
        session
            .save_frame_transactionally(|frame_annotation| {
                frame_annotation.missing.remove(vertebra.as_str());
                if let Some(measurement) = frame_annotation.vertebrae.get_mut(&vertebra) {
                    measurement.position_status = "measured".to_string();
                    measurement.direction_status = "measured".to_string();
                    measurement.missing_reason = None;
                    measurement.missing_note.clear();
                }
                Ok(())
            })
            .map_err(map_store_error)?;
        record_frame_history(
            state,
            &root,
            &format!("清除 {vertebra} 缺失"),
            history_before,
            &entry.name,
            &image_path,
        )?;
    }

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(subject_name(&root)),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("vertebra".to_string(), Value::String(vertebra));
    payload.insert("cleared".to_string(), Value::Bool(cleared));
    Ok(finish_frame_payload(payload, &session, &image_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumbarlabel_core::models::Template;
    use serde_json::json;
    use std::fs;

    fn make_state_with_templates() -> (tempfile::TempDir, ApiState) {
        let dir = tempfile::tempdir().unwrap();
        let state = ApiState::new(Some(dir.path().to_str().unwrap()), None);
        let root = state.data_root();
        let subject = root.join("SUBJ");
        let low = subject.join("low");
        fs::create_dir_all(&low).unwrap();
        let mut img = image::GrayImage::new(100, 100);
        for y in 30..70 {
            for x in 30..70 {
                img.put_pixel(x, y, image::Luma([220]));
            }
        }
        img.save(low.join("f0001.png")).unwrap();
        img.save(low.join("f0002.png")).unwrap();

        let mut session = Session::new(&subject).unwrap();
        let contour = [[30.0, 30.0], [70.0, 30.0], [70.0, 70.0], [30.0, 70.0]];
        let template =
            Template::build("L2", &contour, &[0, 1], "low/f0001.png", 1, 2.0).unwrap();
        session.save_template_owned(template).unwrap();
        let mut l3a =
            Template::build("L3", &contour, &[0, 1], "low/f0001.png", 1, 2.0).unwrap();
        l3a.vertebra = "L3".to_string();
        session.save_template_owned(l3a).unwrap();
        let mut l3b =
            Template::build("L3", &contour, &[0, 1], "low/f0002.png", 1, 2.0).unwrap();
        l3b.vertebra = "L3".to_string();
        session.save_template_owned(l3b).unwrap();
        session
            .select_template("L3", "low/f0001.png", Some(1))
            .unwrap();
        (dir, state)
    }

    fn body(value: Value) -> Body {
        value.as_object().unwrap().clone()
    }

    fn base() -> Value {
        json!({"subject": "SUBJ", "series": "low", "frame": "f0001.png"})
    }

    fn with_base(extra: Value) -> Body {
        let mut map = base().as_object().unwrap().clone();
        if let Value::Object(extra_map) = extra {
            for (key, item) in extra_map {
                map.insert(key, item);
            }
        }
        map
    }

    fn save_payload(vertebra: &str, extra: Value) -> Body {
        let mut value = base();
        let map = value.as_object_mut().unwrap();
        map.insert("vertebra".to_string(), json!(vertebra));
        map.insert(
            "transform".to_string(),
            json!({"cx": 50.0, "cy": 50.0, "lam": 1.0, "phi_deg": 0.0}),
        );
        if let Value::Object(extra_map) = extra {
            for (key, item) in extra_map {
                map.insert(key, item);
            }
        }
        body(value)
    }

    #[test]
    fn resolve_guidance_and_variant_requirement() {
        let (_dir, state) = make_state_with_templates();
        let resolved = resolve_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "candidate": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 5.0, "sign": -1}
            })),
        )
        .unwrap();
        let cand = &resolved["candidate"];
        assert_eq!(cand["vertebra"], json!("L2"));
        assert_eq!(cand["cx"], json!(80.0));
        assert_eq!(cand["sign"], json!(-1));
        assert_eq!(cand["area_px2"], json!(400.0));
        assert_eq!(cand["input_mode"], json!("transform"));
        assert_eq!(cand["template_version"], json!(1));
        assert_eq!(cand["template_source"], json!("low/f0001.png"));
        assert_eq!(cand["contour"].as_array().unwrap().len(), 4);
        assert!(cand["endplate_points"].is_array());
        assert!(cand["bbox"].is_array());

        let bbox = resolve_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "candidate": {"bbox": [40, 30, 90, 90]}
            })),
        )
        .unwrap();
        assert_eq!(bbox["candidate"]["input_mode"], json!("bbox"));
        assert_eq!(bbox["candidate"]["cx"], json!(65.0));
        assert_eq!(bbox["candidate"]["bbox"], json!([40.0, 30.0, 90.0, 90.0]));

        let ambiguous = resolve_payload(
            &state,
            &with_base(json!({
                "vertebra": "L3",
                "candidate": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0}
            })),
        )
        .unwrap_err();
        assert_eq!(ambiguous.status, 400);
        assert!(ambiguous.message.contains("multiple template variants"));

        let bad_version = resolve_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "template_version": 99,
                "candidate": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0}
            })),
        )
        .unwrap_err();
        assert_eq!(bad_version.status, 400);

        let missing_frame = resolve_payload(
            &state,
            &body(json!({
                "subject": "SUBJ", "series": "low", "frame": "missing.png",
                "vertebra": "L2",
                "candidate": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0}
            })),
        )
        .unwrap_err();
        assert_eq!(missing_frame.status, 404);

        let guidance = guidance_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "transform": {"cx": 54.0, "cy": 54.0, "lam": 1.0, "phi_deg": 0.0}
            })),
        )
        .unwrap();
        assert_eq!(guidance["ok"], json!(true));
        assert_eq!(guidance["applied"], json!(false));
        assert_eq!(guidance["read_only"], json!(true));
        let suggestion = &guidance["suggestion"];
        assert!(suggestion.is_object());
        let dx = suggestion["dx"].as_i64().unwrap();
        let dy = suggestion["dy"].as_i64().unwrap();
        assert!(dx <= 0 && dy <= 0);
        assert!(suggestion["gain"].as_f64().unwrap() > 0.0);
        assert_eq!(
            guidance["suggested_transform"]["cx"].as_f64().unwrap(),
            54.0 + dx as f64
        );
        assert_eq!(
            guidance["suggested_transform"]["cy"].as_f64().unwrap(),
            54.0 + dy as f64
        );
        let root = state.data_root().join("SUBJ");
        assert_eq!(state.history_summary(&root)["can_undo"], json!(false));

        let bad_guidance = guidance_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "transform": {"cx": 54.0, "cy": 54.0}
            })),
        )
        .unwrap_err();
        assert_eq!(bad_guidance.status, 400);
    }

    #[test]
    fn save_confirm_delete_and_conflict_history() {
        let (_dir, state) = make_state_with_templates();
        let saved = save_measurement_payload(
            &state,
            &save_payload("L2", json!({"sign": -1})),
        )
        .unwrap();
        assert_eq!(saved["ok"], json!(true));
        assert_eq!(saved["frame_status"], json!("draft"));
        assert_eq!(saved["measurement"]["vertebra"], json!("L2"));
        assert_eq!(saved["measurement"]["review_state"], json!("draft"));
        assert_eq!(saved["measurement"]["source"], json!("web"));
        assert_eq!(saved["measurement"]["sign"], json!(-1));
        assert_eq!(saved["frame"]["width"], json!(100));
        assert_eq!(saved["frame"]["height"], json!(100));
        assert_eq!(saved["frame"]["vertebrae"]["L2"]["vertebra"], json!("L2"));
        assert!(saved.get("active_repeat").is_some());
        assert!(saved.get("repeat_ids").is_some());

        let confirmed = confirm_payload(
            &state,
            &body(json!({"subject": "SUBJ", "series": "low", "frame": "f0001.png"})),
        )
        .unwrap();
        assert_eq!(confirmed["confirmed"], json!(["L2"]));
        assert_eq!(
            confirmed["frame"]["vertebrae"]["L2"]["review_state"],
            json!("confirmed")
        );
        assert_eq!(confirmed["frame_status"], json!("partial"));

        let conflict = save_measurement_payload(&state, &save_payload("L2", json!({})))
            .unwrap_err();
        assert_eq!(conflict.status, 409);
        assert!(conflict.message.contains("confirmed"));

        let overwrite = save_measurement_payload(
            &state,
            &save_payload(
                "L2",
                json!({"review_state": "confirmed", "overwrite_confirmed": true,
                       "transform": {"cx": 52.0, "cy": 50.0, "lam": 1.0, "phi_deg": 0.0}}),
            ),
        )
        .unwrap();
        assert_eq!(overwrite["measurement"]["review_state"], json!("confirmed"));
        assert_eq!(overwrite["measurement"]["centroid"][0], json!(52.0));

        // Confirm only the listed vertebra; non-listed targets are ignored.
        let confirm_one = confirm_payload(
            &state,
            &body(json!({
                "subject": "SUBJ", "series": "low", "frame": "f0001.png",
                "vertebrae": ["L3"]
            })),
        )
        .unwrap();
        assert_eq!(confirm_one["confirmed"], json!([]));

        let delete_conflict = delete_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2"
            })),
        )
        .unwrap_err();
        assert_eq!(delete_conflict.status, 409);

        let deleted = delete_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "overwrite_confirmed": true
            })),
        )
        .unwrap();
        assert_eq!(deleted["deleted"], json!(true));
        assert_eq!(deleted["frame_status"], json!("none"));
        assert_eq!(deleted["frame"]["vertebrae"], json!({}));

        let root = state.data_root().join("SUBJ");
        let summary = state.history_summary(&root);
        assert_eq!(summary["undo_count"], json!(4));
        assert_eq!(summary["undo_label"], json!("删除 L2"));
    }

    #[test]
    fn missing_direction_only_clear_and_validation() {
        let (_dir, state) = make_state_with_templates();
        save_measurement_payload(
            &state,
            &save_payload("L2", json!({"review_state": "draft"})),
        )
        .unwrap();

        let direction_only = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "position": "measured",
                "direction": "missing",
                "reason": "endplate_not_visible",
                "note": "plate hidden"
            })),
        )
        .unwrap();
        assert_eq!(direction_only["kind"], json!("direction_only"));
        assert_eq!(
            direction_only["frame"]["vertebrae"]["L2"]["direction_status"],
            json!("missing")
        );
        assert_eq!(
            direction_only["frame"]["vertebrae"]["L2"]["missing_reason"],
            json!("endplate_not_visible")
        );
        assert_eq!(
            direction_only["frame"]["vertebrae"]["L2"]["review_state"],
            json!("draft")
        );
        assert_eq!(direction_only["missing"]["position"], json!("measured"));

        let no_measurement = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L3",
                "position": "measured",
                "direction": "missing"
            })),
        )
        .unwrap_err();
        assert_eq!(no_measurement.status, 400);

        let alias = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "position_status": "measured",
                "direction_status": "not_attempted",
                "reason": "blurred",
                "note": "alias"
            })),
        )
        .unwrap();
        assert_eq!(
            alias["frame"]["vertebrae"]["L2"]["direction_status"],
            json!("not_attempted")
        );
        assert_eq!(alias["measurement"]["review_state"], json!("draft"));

        // Human missing record defaults to confirmed and is protected.
        let missing = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L4",
                "reason": "occluded",
                "note": "overlapped"
            })),
        )
        .unwrap();
        assert_eq!(missing["kind"], json!("missing"));
        assert_eq!(missing["frame"]["missing"]["L4"]["review_state"], json!("confirmed"));

        let missing_conflict = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L4"
            })),
        )
        .unwrap_err();
        assert_eq!(missing_conflict.status, 409);

        let clear_conflict = clear_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L4"
            })),
        )
        .unwrap_err();
        assert_eq!(clear_conflict.status, 409);

        let cleared = clear_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L4",
                "overwrite_confirmed": true
            })),
        )
        .unwrap();
        assert_eq!(cleared["cleared"], json!(true));
        assert!(cleared["frame"]["missing"].as_object().unwrap().is_empty());

        let cleared_again = clear_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L4"
            })),
        )
        .unwrap();
        assert_eq!(cleared_again["cleared"], json!(false));

        // Clear the direction-only measurement fields as well.
        let reset = clear_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2"
            })),
        )
        .unwrap();
        assert_eq!(reset["cleared"], json!(true));
        assert_eq!(
            reset["frame"]["vertebrae"]["L2"]["direction_status"],
            json!("measured")
        );
        assert_eq!(
            reset["frame"]["vertebrae"]["L2"]["missing_reason"],
            Value::Null
        );

        let invalid = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "position": "bogus"
            })),
        )
        .unwrap_err();
        assert_eq!(invalid.status, 400);

        let invalid_reason = mark_missing_payload(
            &state,
            &with_base(json!({
                "vertebra": "L2",
                "reason": "bogus"
            })),
        )
        .unwrap_err();
        assert_eq!(invalid_reason.status, 400);
    }

    #[test]
    fn select_template_repeat_and_external_modification_conflict() {
        let (_dir, state) = make_state_with_templates();
        let selected = select_template_payload(
            &state,
            &body(json!({
                "subject": "SUBJ",
                "series": "low",
                "frame": "f0001.png",
                "vertebra": "L3",
                "template_version": 2,
                "template_source": "low/f0002.png"
            })),
        )
        .unwrap();
        assert_eq!(selected["selected"]["version"], json!(2));
        assert_eq!(selected["selected"]["source_image"], json!("low/f0002.png"));
        let l3 = selected["templates"]["L3"].as_array().unwrap();
        assert!(l3.iter().any(|item| item["version"] == json!(2) && item["active"] == json!(true)));

        let root = state.data_root().join("SUBJ");
        let session = Session::new(&root).unwrap();
        assert_eq!(session.template("L3").unwrap().version, 2);
        let summary = state.history_summary(&root);
        assert_eq!(summary["undo_label"], json!("切换 L3 模板"));
        assert_eq!(summary["undo_count"], json!(1));

        let not_found = select_template_payload(
            &state,
            &body(json!({
                "subject": "SUBJ",
                "vertebra": "L3",
                "template_version": 99,
                "template_source": "low/f0002.png"
            })),
        )
        .unwrap_err();
        assert_eq!(not_found.status, 404);
        assert!(not_found.message.contains("template variant not found"));

        // Blind repeat saving does not touch the primary annotation.
        let saved_repeat = save_measurement_payload(
            &state,
            &save_payload("L2", json!({"review_state": "draft", "repeat": "R1"})),
        )
        .unwrap();
        assert_eq!(saved_repeat["active_repeat"], json!("R1"));
        assert_eq!(saved_repeat["repeat_ids"], json!(["R1"]));
        let primary = session.current_frame_detail(&root.join("low").join("f0001.png"));
        assert_eq!(primary["vertebrae"], json!({}));

        // External modification errors from Session map to 409.
        let mapped = map_store_error(lumbarlabel_core::store::StoreError::ExternalModified(
            "标注文件已被外部修改；请重新载入当前帧（F5）后再保存".to_string(),
        ));
        assert_eq!(mapped.status, 409);
        assert!(mapped.message.contains("外部修改"));
    }
}
