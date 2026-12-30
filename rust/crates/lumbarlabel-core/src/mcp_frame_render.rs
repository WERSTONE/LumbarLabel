//! Whole-frame and single-vertebra overlay rendering operations.
//!
//! Faithful Rust port of `lumbarlabel/core/mcp_frame_render.py`.

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::geometry;
use crate::imaging::{
    render_annotation_png_with_options, render_vertebra_workspace, AnnotationRenderOptions,
    OverlayShape, WorkspaceOptions, OVERLAY_CANDIDATE_COLORS, OVERLAY_EXISTING_COLOR,
};
use crate::json_util::{
    get_field, json_f64, json_i64, py_float, py_i32, py_str, round4, round6, round_n,
};
use crate::mcp_candidates::{finite_number, resolve_candidate};
use crate::mcp_data::{
    measurement_summary, pick_template, resolve_frame, resolve_series, resolve_subject,
    resolve_temporal_window, template_details,
};
use crate::models::{frame_status, FrameAnnotation, MissingRecord, Template, VERTEBRAE};
use crate::session::Session;
use crate::store::normalize_repeat_id;

// ---------------------------------------------------------------------------
// Option structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RenderFrameOptions<'a> {
    pub candidates: Option<Value>,
    pub data_root: Option<&'a Path>,
    pub show_existing: bool,
    pub grid: bool,
    pub enhance: bool,
    pub denoise: bool,
    pub temporal_window: Option<i64>,
    pub invert: Option<bool>,
    pub crop_bbox: Option<Value>,
    pub zoom: Option<f64>,
    pub max_size: u32,
    pub grid_step: Option<f64>,
    pub output_path: Option<&'a Path>,
    pub title: &'a str,
    pub auto_crop: bool,
    pub repeat: Option<&'a str>,
}

impl<'a> Default for RenderFrameOptions<'a> {
    fn default() -> Self {
        Self {
            candidates: None,
            data_root: None,
            show_existing: true,
            grid: true,
            enhance: true,
            denoise: true,
            temporal_window: None,
            invert: None,
            crop_bbox: None,
            zoom: None,
            max_size: 1200,
            grid_step: None,
            output_path: None,
            title: "",
            auto_crop: false,
            repeat: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderVertebraOptions<'a> {
    pub candidate: Option<Value>,
    pub template_version: Option<i32>,
    pub template_source: Option<&'a str>,
    pub zoom: f64,
    pub grid_step: f64,
    pub show_existing: bool,
    pub focus_endplate: bool,
    pub max_size: u32,
    pub grid: bool,
    pub enhance: bool,
    pub denoise: bool,
    pub temporal_window: Option<i64>,
    pub invert: Option<bool>,
    pub output_path: Option<&'a Path>,
    pub data_root: Option<&'a Path>,
    pub repeat: Option<&'a str>,
}

impl<'a> Default for RenderVertebraOptions<'a> {
    fn default() -> Self {
        Self {
            candidate: None,
            template_version: None,
            template_source: None,
            zoom: 3.0,
            grid_step: 25.0,
            show_existing: true,
            focus_endplate: false,
            max_size: 768,
            grid: true,
            enhance: true,
            denoise: true,
            temporal_window: None,
            invert: None,
            output_path: None,
            data_root: None,
            repeat: None,
        }
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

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

fn stem_of(path: &Path) -> String {
    path.file_stem()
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

fn python_float_repr(value: f64) -> String {
    if !value.is_finite() {
        if value.is_nan() {
            return "nan".to_string();
        }
        return if value.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn parse_optional_bbox(value: Option<&Value>, name: &str) -> Result<Option<[f64; 4]>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let error = || format!("{name} must contain four finite numbers [x0,y0,x1,y1]");
    let items = raw.as_array().ok_or_else(error)?;
    if items.len() != 4 {
        return Err(error());
    }
    let mut values = [0.0f64; 4];
    for (index, item) in items.iter().enumerate() {
        let parsed = py_float(item).map_err(|_| error())?;
        if !parsed.is_finite() {
            return Err(error());
        }
        values[index] = parsed;
    }
    Ok(Some(values))
}

fn opt_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match get_field(value, key) {
        Some(Value::Null) | None => None,
        Some(item) => Some(item),
    }
}

fn resolved_f64(resolved: &Value, key: &str) -> f64 {
    resolved
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn endplate_json(points: &Option<Vec<[f64; 2]>>) -> Value {
    match points {
        Some(items) => Value::Array(
            items
                .iter()
                .map(|p| Value::Array(vec![json_f64(p[0]), json_f64(p[1])]))
                .collect(),
        ),
        None => Value::Null,
    }
}

fn object_map_from_missing(annotation: &FrameAnnotation) -> Value {
    let mut map = Map::new();
    for (level, record) in &annotation.missing {
        map.insert(level.clone(), record.to_value());
    }
    Value::Object(map)
}

fn bbox_contour(contour: &[[f64; 2]]) -> (f64, f64, f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in contour {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    (min_x, min_y, max_x, max_y)
}

// ---------------------------------------------------------------------------
// _transformed_endplate_points
// ---------------------------------------------------------------------------

pub fn transformed_endplate_points(
    template: &Template,
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
) -> Option<Vec<[f64; 2]>> {
    let arc = &template.endplate.arc_points;
    if arc.len() < 2 {
        return None;
    }
    let pts = geometry::similarity_apply(
        arc,
        template.centroid_array(),
        [cx, cy],
        lam,
        phi,
    );
    Some(pts.into_iter().map(|p| [p[0], p[1]]).collect())
}

/// Python-name alias retained for direct port call sites.
pub fn _transformed_endplate_points(
    template: &Template,
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
) -> Option<Vec<[f64; 2]>> {
    transformed_endplate_points(template, cx, cy, lam, phi)
}

// ---------------------------------------------------------------------------
// render_frame
// ---------------------------------------------------------------------------

pub fn render_frame(
    subject: &str,
    series: &str,
    frame: &str,
    options: &RenderFrameOptions<'_>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let repeat_id = normalize_repeat_id(options.repeat).map_err(|err| err.to_string())?;
    let mut session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let (width_i, height_i) = (width as i32, height as i32);
    let (width_f, height_f) = (width as f64, height as f64);

    let annotation: Option<FrameAnnotation> = if options.show_existing {
        if let Some(rid) = &repeat_id {
            Some(
                session
                    .open_repeat(&image_path, rid, width_i, height_i)
                    .map_err(|err| err.to_string())?,
            )
        } else {
            Some(session.open_image(&image_path, width_i, height_i))
        }
    } else {
        None
    };

    let mut overlays: Vec<OverlayShape> = Vec::new();
    if let (true, Some(annotation)) = (options.show_existing, annotation.as_ref()) {
        for (level, measurement) in &annotation.vertebrae {
            let is_draft = measurement.review_state != "confirmed";
            let is_ai = measurement.source.to_lowercase().starts_with("llm");
            let mut detail = match measurement.transform.as_ref() {
                Some(transform) => format!("lam={:.3}", transform.lam),
                None => String::new(),
            };
            let direction_missing = measurement.direction_status != "measured";
            if direction_missing {
                detail = format!("{} dir-missing", detail).trim().to_string();
            }
            if is_draft {
                detail = format!("{} draft", detail).trim().to_string();
            }
            if is_ai {
                detail = format!("{} ai", detail).trim().to_string();
            }
            overlays.push(OverlayShape {
                label: level.clone(),
                contour: measurement.contour.clone(),
                centroid: measurement.centroid,
                angle_deg: measurement.angle_deg,
                sign: measurement.sign,
                color: if is_draft {
                    "#eab308".to_string()
                } else {
                    OVERLAY_EXISTING_COLOR.to_string()
                },
                detail,
                width: 2.0,
                dashed: is_draft,
                draw_arrow: !direction_missing,
                review_state: measurement.review_state.clone(),
                source: measurement.source.clone(),
                template_version: Some(measurement.template_version as i64),
                endplate_points: None,
            });
        }
    }

    let candidate_list: Vec<Value> = match options.candidates.as_ref() {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(_)) => vec![options.candidates.clone().unwrap()],
        Some(Value::Array(items)) => items.clone(),
        Some(_) => {
            return Err("candidates must be an object or list of objects".to_string());
        }
    };
    let mut candidate_overlays: Vec<OverlayShape> = Vec::new();
    let mut candidate_meta: Vec<Value> = Vec::new();
    for (index, candidate) in candidate_list.iter().enumerate() {
        if !candidate.is_object() {
            return Err(format!("candidate {index} must be an object"));
        }
        let vertebra = match get_field(candidate, "vertebra") {
            Some(value) => py_str(value),
            None => String::new(),
        };
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!(
                "candidate {index} has invalid vertebra: {}",
                py_repr_string(&vertebra)
            ));
        }
        let template_version = match opt_field(candidate, "template_version") {
            None => None,
            Some(value) => Some(py_i32(value)?),
        };
        let template_source = opt_field(candidate, "template_source").map(py_str);
        let template = pick_template(
            &session,
            &vertebra,
            template_version,
            template_source.as_deref(),
        )?;
        let ctx = format!("candidate {index} ({vertebra})");
        let resolved = resolve_candidate(candidate, &template, &ctx)?;
        let cx = resolved_f64(&resolved, "cx");
        let cy = resolved_f64(&resolved, "cy");
        let lam = resolved_f64(&resolved, "lam");
        let phi = resolved_f64(&resolved, "phi_deg");
        let sign = resolved
            .get("sign")
            .and_then(Value::as_i64)
            .unwrap_or(1) as i32;
        let contour = geometry::similarity_apply(
            template.contour_array(),
            template.centroid_array(),
            [cx, cy],
            lam,
            phi,
        );
        let angle = geometry::wrap_deg(template.endplate.angle_deg + phi);
        let color = match get_field(candidate, "color") {
            Some(value) => py_str(value),
            None => OVERLAY_CANDIDATE_COLORS[index % OVERLAY_CANDIDATE_COLORS.len()].to_string(),
        };
        let detail = match get_field(candidate, "detail") {
            Some(Value::Null) | None => format!("lam={lam:.3} phi={phi:+.1}"),
            Some(value) => py_str(value),
        };
        let width = match get_field(candidate, "width") {
            Some(value) => py_float(value)?,
            None => 2.6,
        };
        let label = match get_field(candidate, "label") {
            Some(value) => py_str(value),
            None => vertebra.clone(),
        };
        let endplate_pts = transformed_endplate_points(&template, cx, cy, lam, phi);
        candidate_overlays.push(OverlayShape {
            label: label.clone(),
            contour: contour.clone(),
            centroid: [cx, cy],
            angle_deg: angle,
            sign,
            color: color.clone(),
            detail: detail.clone(),
            width,
            dashed: false,
            draw_arrow: true,
            review_state: "candidate".to_string(),
            source: String::new(),
            template_version: Some(template.version as i64),
            endplate_points: endplate_pts.clone(),
        });
        let (min_x, min_y, max_x, max_y) = bbox_contour(&contour);
        let active = session
            .template(&vertebra)
            .map(|active_template| {
                active_template.source_image == template.source_image
                    && active_template.version == template.version
            })
            .unwrap_or(false);
        let lam_clamped = resolved
            .get("lam_clamped")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        candidate_meta.push(object_with(vec![
            ("vertebra", Value::String(vertebra.clone())),
            ("label", Value::String(label)),
            ("cx", json_f64(round4(cx))),
            ("cy", json_f64(round4(cy))),
            ("lam", json_f64(round6(lam))),
            ("phi_deg", json_f64(round4(phi))),
            ("angle_deg", json_f64(round4(angle))),
            ("sign", json_i64(sign as i64)),
            (
                "bbox",
                resolved.get("bbox").cloned().unwrap_or(Value::Null),
            ),
            (
                "contour_bbox",
                Value::Array(vec![
                    json_f64(round_n(min_x, 3)),
                    json_f64(round_n(min_y, 3)),
                    json_f64(round_n(max_x, 3)),
                    json_f64(round_n(max_y, 3)),
                ]),
            ),
            (
                "input_mode",
                resolved
                    .get("input_mode")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            ("lam_clamped", Value::Bool(lam_clamped)),
            (
                "template_version",
                json_i64(template.version as i64),
            ),
            (
                "template_source",
                Value::String(template.source_image.clone()),
            ),
            ("endplate_angle_deg", json_f64(round4(angle))),
            ("endplate_points", endplate_json(&endplate_pts)),
            ("color", Value::String(color)),
            (
                "resolution",
                object_with(vec![
                    ("cx", json_f64(round4(cx))),
                    ("cy", json_f64(round4(cy))),
                    ("lam", json_f64(round6(lam))),
                    ("phi_deg", json_f64(round4(phi))),
                    ("sign", json_i64(sign as i64)),
                ]),
            ),
            (
                "template",
                template_details(&root, &template, active),
            ),
            (
                "warnings",
                if lam_clamped {
                    Value::Array(vec![Value::String(format!(
                        "lam clamped to {lam:.4}"
                    ))])
                } else {
                    Value::Array(Vec::new())
                },
            ),
        ]));
    }
    overlays.extend(candidate_overlays.iter().cloned());

    let mut crop_bbox_f = parse_optional_bbox(options.crop_bbox.as_ref(), "crop_bbox")?;
    let mut crop_source: Option<String> = None;
    if crop_bbox_f.is_none() && options.auto_crop {
        let crop_overlays = if !candidate_overlays.is_empty() {
            &candidate_overlays
        } else {
            &overlays
        };
        if !crop_overlays.is_empty() {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for item in crop_overlays {
                for p in &item.contour {
                    min_x = min_x.min(p[0]);
                    max_x = max_x.max(p[0]);
                    min_y = min_y.min(p[1]);
                    max_y = max_y.max(p[1]);
                }
            }
            let pad = 8.0f64.max(0.22 * (max_x - min_x).max(max_y - min_y));
            crop_bbox_f = Some([
                0.0f64.max(min_x - pad),
                0.0f64.max(min_y - pad),
                width_f.min(max_x + pad),
                height_f.min(max_y + pad),
            ]);
            crop_source = Some(if !candidate_overlays.is_empty() {
                "candidates".to_string()
            } else {
                "existing".to_string()
            });
        }
    }

    let mut missing_notes: Vec<String> = Vec::new();
    if let (true, Some(annotation)) = (options.show_existing, annotation.as_ref()) {
        for (level, record) in &annotation.missing {
            let mut state = record.review_state.clone();
            if record.source.to_lowercase().starts_with("llm") {
                state.push_str(" ai");
            }
            missing_notes.push(format!(
                "missing {level}: {} [{state}]",
                record.reason
            ));
        }
    }
    let temporal = resolve_temporal_window(&entry, options.temporal_window);
    let image_index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let render_options = AnnotationRenderOptions {
        grid: options.grid,
        grid_step: options.grid_step,
        crop_bbox: crop_bbox_f,
        zoom: options.zoom,
        max_size: options.max_size,
        enhance: options.enhance,
        denoise: options.denoise,
        invert: options.invert,
        output_path: options.output_path.map(Path::to_path_buf),
        title: options.title.to_string(),
        notes: missing_notes,
        markers: Vec::new(),
        temporal_paths: Some(entry.images.clone()),
        temporal_index: image_index as i32,
        temporal_window: temporal as usize,
    };
    let mut meta = render_annotation_png_with_options(&image_path, &overlays, &render_options)?;
    let frame_status_value = if options.show_existing {
        annotation
            .as_ref()
            .map(frame_status)
            .unwrap_or("hidden")
    } else {
        "hidden"
    };
    let missing_value = if options.show_existing {
        annotation
            .as_ref()
            .map(object_map_from_missing)
            .unwrap_or_else(|| Value::Object(Map::new()))
    } else {
        Value::Object(Map::new())
    };
    merge_into(
        &mut meta,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("series", Value::String(entry.name.clone())),
            ("frame", Value::String(file_name_of(&image_path))),
            ("frame_stem", Value::String(stem_of(&image_path))),
            (
                "repeat",
                match &repeat_id {
                    Some(id) => Value::String(id.clone()),
                    None => Value::Null,
                },
            ),
            (
                "frame_status",
                Value::String(frame_status_value.to_string()),
            ),
            (
                "crop_source",
                match crop_source {
                    Some(value) => Value::String(value),
                    None => Value::Null,
                },
            ),
            ("temporal_window", json_i64(temporal)),
            ("candidates", Value::Array(candidate_meta)),
            ("missing", missing_value),
        ],
    );
    Ok(meta)
}

// ---------------------------------------------------------------------------
// render_vertebra
// ---------------------------------------------------------------------------

pub fn render_vertebra(
    subject: &str,
    series: &str,
    frame: &str,
    vertebra: &str,
    options: &RenderVertebraOptions<'_>,
) -> Result<Value, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    let zoom_f = finite_number(options.zoom, "zoom", "")?;
    if zoom_f <= 0.0 {
        return Err("zoom must be > 0".to_string());
    }
    let step_f = finite_number(options.grid_step, "grid_step", "")?;
    if step_f <= 0.0 {
        return Err("grid_step must be > 0".to_string());
    }
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let repeat_id = normalize_repeat_id(options.repeat).map_err(|err| err.to_string())?;
    let mut session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let (width_i, height_i) = (width as i32, height as i32);
    let (width_f, height_f) = (width as f64, height as f64);
    let annotation: Option<FrameAnnotation> = if options.show_existing {
        if let Some(rid) = &repeat_id {
            Some(
                session
                    .open_repeat(&image_path, rid, width_i, height_i)
                    .map_err(|err| err.to_string())?,
            )
        } else {
            Some(session.open_image(&image_path, width_i, height_i))
        }
    } else {
        None
    };
    let existing_measurement = if options.show_existing {
        annotation
            .as_ref()
            .and_then(|frame| frame.vertebrae.get(vertebra).cloned())
    } else {
        None
    };
    let existing_missing: Option<MissingRecord> = if options.show_existing {
        annotation
            .as_ref()
            .and_then(|frame| frame.missing.get(vertebra).cloned())
    } else {
        None
    };

    let candidate_option = options
        .candidate
        .as_ref()
        .filter(|value| !value.is_null());
    if let Some(value) = candidate_option {
        if !value.is_object() {
            return Err("candidate must be an object".to_string());
        }
    }
    let mut template_version = options.template_version;
    let mut template_source_owned = options.template_source.map(str::to_string);
    let cand: Value;
    if let Some(candidate) = candidate_option {
        let mut cand_map = candidate.clone();
        let cand_vertebra = match get_field(&cand_map, "vertebra") {
            Some(value) => py_str(value),
            None => vertebra.to_string(),
        };
        if cand_vertebra != vertebra {
            return Err(format!(
                "candidate vertebra {} does not match requested {}",
                py_repr_string(&cand_vertebra),
                py_repr_string(vertebra)
            ));
        }
        if let Some(map) = cand_map.as_object_mut() {
            map.insert(
                "vertebra".to_string(),
                Value::String(vertebra.to_string()),
            );
        }
        if template_version.is_none() {
            if let Some(value) = opt_field(&cand_map, "template_version") {
                template_version = Some(py_i32(value)?);
            }
        }
        if template_source_owned.is_none() {
            if let Some(value) = opt_field(&cand_map, "template_source") {
                template_source_owned = Some(py_str(value));
            }
        }
        cand = cand_map;
    } else if let Some(existing) = &existing_measurement {
        let transform = existing.transform.as_ref().ok_or_else(|| {
            format!("{vertebra}: existing annotation has no transform; provide a candidate")
        })?;
        if template_version.is_none() {
            template_version = Some(existing.template_version);
        }
        if template_source_owned.is_none() {
            if !existing.template_source.is_empty() {
                template_source_owned = Some(existing.template_source.clone());
            }
        }
        cand = json!({
            "vertebra": vertebra,
            "cx": transform.cx,
            "cy": transform.cy,
            "lam": transform.lam,
            "phi_deg": transform.phi_deg,
            "sign": existing.sign,
        });
    } else {
        return Err(format!(
            "{vertebra}: no candidate provided and no existing annotation; pass candidate with bbox or cx/cy/lam/phi_deg"
        ));
    }

    let template = pick_template(
        &session,
        vertebra,
        template_version,
        template_source_owned.as_deref(),
    )?;
    let resolved = resolve_candidate(&cand, &template, &format!("candidate ({vertebra})"))?;
    let cx = resolved_f64(&resolved, "cx");
    let cy = resolved_f64(&resolved, "cy");
    let lam = resolved_f64(&resolved, "lam");
    let phi = resolved_f64(&resolved, "phi_deg");
    let sign = resolved
        .get("sign")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32;
    let contour = geometry::similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        [cx, cy],
        lam,
        phi,
    );
    let angle = geometry::wrap_deg(template.endplate.angle_deg + phi);
    let area = template.area_px2 * lam * lam;

    let mut overlays: Vec<OverlayShape> = Vec::new();
    if let (true, Some(annotation)) = (options.show_existing, annotation.as_ref()) {
        for (level, measurement) in &annotation.vertebrae {
            let is_draft = measurement.review_state != "confirmed";
            let direction_missing = measurement.direction_status != "measured";
            overlays.push(OverlayShape {
                label: String::new(),
                contour: measurement.contour.clone(),
                centroid: measurement.centroid,
                angle_deg: measurement.angle_deg,
                sign: measurement.sign,
                color: if is_draft {
                    "#eab308".to_string()
                } else {
                    OVERLAY_EXISTING_COLOR.to_string()
                },
                detail: String::new(),
                width: 1.8,
                dashed: is_draft,
                draw_arrow: if level != vertebra {
                    false
                } else {
                    !direction_missing
                },
                review_state: measurement.review_state.clone(),
                source: measurement.source.clone(),
                template_version: Some(measurement.template_version as i64),
                endplate_points: None,
            });
        }
    }

    let candidate_detail = match get_field(&cand, "detail") {
        Some(Value::Null) | None => String::new(),
        Some(value) => py_str(value),
    };
    let endplate_pts = transformed_endplate_points(&template, cx, cy, lam, phi);
    let candidate_color = match get_field(&cand, "color") {
        Some(value) => py_str(value),
        None => OVERLAY_CANDIDATE_COLORS[0].to_string(),
    };
    let candidate_width = match get_field(&cand, "width") {
        Some(value) => py_float(value)?,
        None => 2.8,
    };
    overlays.push(OverlayShape {
        label: String::new(),
        contour: contour.clone(),
        centroid: [cx, cy],
        angle_deg: angle,
        sign,
        color: candidate_color,
        detail: candidate_detail,
        width: candidate_width,
        dashed: false,
        draw_arrow: true,
        review_state: "candidate".to_string(),
        source: String::new(),
        template_version: Some(template.version as i64),
        endplate_points: endplate_pts.clone(),
    });

    let (mut low_x, mut low_y, mut high_x, mut high_y) = bbox_contour(&contour);
    if options.focus_endplate {
        if let Some(points) = endplate_pts.as_ref() {
            if !points.is_empty() {
                let mut min_x = cx;
                let mut min_y = cy;
                let mut max_x = cx;
                let mut max_y = cy;
                for p in points {
                    min_x = min_x.min(p[0]);
                    max_x = max_x.max(p[0]);
                    min_y = min_y.min(p[1]);
                    max_y = max_y.max(p[1]);
                }
                low_x = min_x;
                low_y = min_y;
                high_x = max_x;
                high_y = max_y;
                let pad_x = 8.0f64.max(0.35 * (high_x - low_x));
                let pad_y = 8.0f64.max(0.35 * (high_y - low_y));
                let view_bbox = [
                    0.0f64.max(low_x - pad_x),
                    0.0f64.max(low_y - pad_y),
                    width_f.min(high_x + pad_x),
                    height_f.min(high_y + pad_y),
                ];
                return finish_render_vertebra(
                    subject,
                    &root,
                    &entry,
                    &image_path,
                    vertebra,
                    options,
                    &template,
                    &resolved,
                    cx,
                    cy,
                    lam,
                    phi,
                    sign,
                    angle,
                    area,
                    endplate_pts,
                    &overlays,
                    low_x,
                    low_y,
                    high_x,
                    high_y,
                    view_bbox,
                    zoom_f,
                    step_f,
                    &annotation,
                    existing_measurement.as_ref(),
                    existing_missing.as_ref(),
                    &session,
                );
            }
        }
    }
    let pad_x = 0.25 * (high_x - low_x).max(8.0);
    let pad_y = 0.25 * (high_y - low_y).max(8.0);
    let view_bbox = [
        0.0f64.max(low_x - pad_x),
        0.0f64.max(low_y - pad_y),
        width_f.min(high_x + pad_x),
        height_f.min(high_y + pad_y),
    ];
    finish_render_vertebra(
        subject,
        &root,
        &entry,
        &image_path,
        vertebra,
        options,
        &template,
        &resolved,
        cx,
        cy,
        lam,
        phi,
        sign,
        angle,
        area,
        endplate_pts,
        &overlays,
        low_x,
        low_y,
        high_x,
        high_y,
        view_bbox,
        zoom_f,
        step_f,
        &annotation,
        existing_measurement.as_ref(),
        existing_missing.as_ref(),
        &session,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_render_vertebra(
    _subject: &str,
    root: &Path,
    entry: &crate::series::Series,
    image_path: &Path,
    vertebra: &str,
    options: &RenderVertebraOptions<'_>,
    template: &Template,
    resolved: &Value,
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
    sign: i32,
    angle: f64,
    area: f64,
    endplate_pts: Option<Vec<[f64; 2]>>,
    overlays: &[OverlayShape],
    low_x: f64,
    low_y: f64,
    high_x: f64,
    high_y: f64,
    view_bbox: [f64; 4],
    zoom_f: f64,
    step_f: f64,
    annotation: &Option<FrameAnnotation>,
    existing_measurement: Option<&crate::models::Measurement>,
    existing_missing: Option<&MissingRecord>,
    session: &Session,
) -> Result<Value, String> {
    if view_bbox[2] - view_bbox[0] < 4.0 || view_bbox[3] - view_bbox[1] < 4.0 {
        return Err(format!(
            "{vertebra}: candidate contour lies outside image bounds; cannot build a local workspace view"
        ));
    }
    let existing_text = if !options.show_existing {
        "existing=hidden".to_string()
    } else if let Some(existing) = existing_measurement {
        format!(
            "existing={} source={} area={:.0} angle={:+.1}deg",
            existing.review_state, existing.source, existing.area_px2, existing.angle_deg
        )
    } else if let Some(existing) = existing_missing {
        format!(
            "existing=missing({}) reason={}",
            existing.review_state, existing.reason
        )
    } else {
        "existing=none".to_string()
    };
    let mut header_lines = vec![
        format!(
            "{vertebra} workspace | frame {} | {existing_text}",
            file_name_of(image_path)
        ),
        format!(
            "candidate: cx={cx:.1} cy={cy:.1} lam={lam:.4} phi={phi:+.2}deg sign={sign} | angle={angle:+.2}deg area={area:.0}px2"
        ),
        format!(
            "template: v{} src={} angle={:+.2}deg area={:.0}px2 sign={}",
            template.version,
            template.source_image,
            template.endplate.angle_deg,
            template.area_px2,
            template.endplate.sign
        ),
        "legend: red=candidate; green=confirmed; yellow dashed=draft; arrow=endplate direction; grid=original px"
            .to_string(),
    ];
    let bbox_value = resolved.get("bbox").cloned().unwrap_or(Value::Null);
    if !bbox_value.is_null() {
        if let Some(items) = bbox_value.as_array() {
            let bbox_text = items
                .iter()
                .map(|item| {
                    format!("{:.1}", item.as_f64().unwrap_or(0.0))
                })
                .collect::<Vec<_>>()
                .join(",");
            let endplate_angle_display = match resolved.get("endplate_angle_deg") {
                Some(Value::Null) | None => "None".to_string(),
                Some(Value::Number(number)) => {
                    python_float_repr(number.as_f64().unwrap_or(0.0))
                }
                Some(other) => py_str(other),
            };
            header_lines.push(format!(
                "bbox=[{bbox_text}] endplate_angle_deg={endplate_angle_display}"
            ));
        }
    }
    let temporal = resolve_temporal_window(entry, options.temporal_window);
    let image_index = entry
        .images
        .iter()
        .position(|candidate| candidate == image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let workspace_options = WorkspaceOptions {
        template_contour: template.contour.clone(),
        template_centroid: template.centroid,
        template_angle_deg: template.endplate.angle_deg,
        template_sign: template.endplate.sign,
        template_label: vertebra.to_string(),
        template_detail: format!(
            "v{} area={:.0} angle={:+.1}",
            template.version, template.area_px2, template.endplate.angle_deg
        ),
        crop_bbox: Some(view_bbox),
        zoom: Some(zoom_f),
        grid: options.grid,
        grid_step: Some(step_f),
        max_size: options.max_size,
        enhance: options.enhance,
        denoise: options.denoise,
        invert: options.invert,
        output_path: options.output_path.map(Path::to_path_buf),
        header_lines,
        temporal_paths: Some(entry.images.clone()),
        temporal_index: image_index as i32,
        temporal_window: temporal as usize,
    };
    let mut workspace = render_vertebra_workspace(image_path, overlays, &workspace_options)?;
    let frame_status_value = if options.show_existing {
        annotation
            .as_ref()
            .map(frame_status)
            .unwrap_or("hidden")
    } else {
        "hidden"
    };
    let active = session
        .template(vertebra)
        .map(|active_template| {
            active_template.source_image == template.source_image
                && active_template.version == template.version
        })
        .unwrap_or(false);
    let existing_value = if let Some(existing) = existing_measurement {
        measurement_summary(existing)
    } else if let Some(missing) = existing_missing {
        object_with(vec![("missing", missing.to_value())])
    } else {
        Value::Null
    };
    let missing_value = if options.show_existing {
        annotation
            .as_ref()
            .map(object_map_from_missing)
            .unwrap_or_else(|| Value::Object(Map::new()))
    } else {
        Value::Object(Map::new())
    };
    let lam_clamped = resolved
        .get("lam_clamped")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let candidate_value = object_with(vec![
        ("vertebra", Value::String(vertebra.to_string())),
        ("cx", json_f64(round4(cx))),
        ("cy", json_f64(round4(cy))),
        ("lam", json_f64(round6(lam))),
        ("phi_deg", json_f64(round4(phi))),
        ("angle_deg", json_f64(round4(angle))),
        ("sign", json_i64(sign as i64)),
        ("area_px2", json_f64(round_n(area, 3))),
        ("bbox", bbox_value),
        ("endplate_angle_deg", json_f64(round4(angle))),
        ("endplate_points", endplate_json(&endplate_pts)),
        (
            "contour_bbox",
            Value::Array(vec![
                json_f64(round_n(low_x, 3)),
                json_f64(round_n(low_y, 3)),
                json_f64(round_n(high_x, 3)),
                json_f64(round_n(high_y, 3)),
            ]),
        ),
        (
            "input_mode",
            resolved
                .get("input_mode")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        ("lam_clamped", Value::Bool(lam_clamped)),
        (
            "template_version",
            json_i64(template.version as i64),
        ),
        (
            "template_source",
            Value::String(template.source_image.clone()),
        ),
    ]);
    merge_into(
        &mut workspace,
        vec![
            ("subject", Value::String(file_name_of(root))),
            ("series", Value::String(entry.name.clone())),
            ("frame", Value::String(file_name_of(image_path))),
            ("frame_stem", Value::String(stem_of(image_path))),
            (
                "repeat",
                match options.repeat {
                    Some(raw) if !raw.trim().is_empty() => {
                        Value::String(raw.trim().to_string())
                    }
                    _ => Value::Null,
                },
            ),
            (
                "frame_status",
                Value::String(frame_status_value.to_string()),
            ),
            ("vertebra", Value::String(vertebra.to_string())),
            ("zoom", json_f64(zoom_f)),
            ("grid_step", json_f64(step_f)),
            ("temporal_window", json_i64(temporal)),
            ("candidate", candidate_value),
            ("template", template_details(root, template, active)),
            ("existing", existing_value),
            ("missing", missing_value),
            ("existing_hidden", Value::Bool(!options.show_existing)),
        ],
    );
    Ok(workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_drafts::{save_draft, MarkMissingOptions, SaveDraftOptions};
    use crate::series::scan_subject;
    use crate::session::Session;

    fn write_subject_image(path: &Path, width: u32, height: u32, fill: u8) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut img = image::GrayImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let v = fill as f32
                    + 25.0
                        * ((x as f32) / 9.0).sin()
                        * ((y as f32) / 7.0).cos();
                img.put_pixel(x, y, image::Luma([v.clamp(0.0, 255.0) as u8]));
            }
        }
        img.save(path).unwrap();
    }

    fn make_subject() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        write_subject_image(&root.join("高剂量X线").join("R01.jpg"), 240, 200, 25);
        for index in 1..=2 {
            write_subject_image(
                &root.join("低剂量X线序列").join(format!("f{index:04}.jpg")),
                240,
                200,
                120,
            );
        }
        (dir, root)
    }

    fn save_template(root: &Path) {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            "L3",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "高剂量X线/R01.jpg",
            -1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }

    fn assert_png(path: &str) {
        let path = Path::new(path);
        assert!(path.exists());
        assert!(std::fs::metadata(path).unwrap().len() > 0);
        let img = image::open(path).unwrap();
        assert!(img.width() > 0 && img.height() > 0);
    }

    #[test]
    fn render_frame_overlays_existing_candidates_auto_crop_and_blind_mode() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root);
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"cx": 120.0, "cy": 110.0, "lam": 2.0, "phi_deg": 0.0, "template_version": 1}),
            &opts,
        )
        .unwrap();
        crate::mcp_drafts::mark_missing(
            &subject,
            "low_dose",
            "f0001",
            "L4",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                reason: "occluded",
                ..Default::default()
            },
        )
        .unwrap();

        let out = dir.path().join("frame.png");
        let candidate = json!({
            "vertebra": "L3",
            "bbox": [70, 50, 170, 170],
            "endplate_angle_deg": 0.0,
            "template_version": 1,
        });
        let meta = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                candidates: Some(json!([candidate])),
                show_existing: true,
                auto_crop: true,
                grid: false,
                output_path: Some(&out),
                ..Default::default()
            },
        )
        .unwrap();
        assert_png(meta["path"].as_str().unwrap());
        assert_eq!(meta["crop_source"], json!("candidates"));
        assert_eq!(meta["frame"], json!("f0001.jpg"));
        assert_eq!(meta["subject"], json!("S01"));
        assert_eq!(meta["frame_status"], json!("draft"));
        assert_eq!(meta["missing"]["L4"]["reason"], json!("occluded"));
        assert_eq!(meta["missing"]["L4"]["review_state"], json!("draft"));
        let overlays = meta["overlays"].as_array().unwrap();
        let existing = overlays
            .iter()
            .find(|item| item["label"] == json!("L3") && item["review_state"] == json!("draft"))
            .unwrap();
        assert_eq!(existing["source"], json!("llm"));
        assert!(existing["detail"].as_str().unwrap().contains("draft"));
        assert!(existing["detail"].as_str().unwrap().contains("ai"));
        let cm = &meta["candidates"][0];
        assert_eq!(cm["input_mode"], json!("bbox"));
        assert_eq!(cm["cx"], json!(120.0));
        assert_eq!(cm["cy"], json!(110.0));
        assert_eq!(cm["lam"], json!(2.0));
        assert_eq!(cm["endplate_angle_deg"], json!(0.0));
        assert_eq!(cm["template"]["version"], json!(1));
        assert_eq!(cm["contour_bbox"].as_array().unwrap().len(), 4);
        let notes = meta["notes"].as_array().unwrap();
        assert!(notes
            .iter()
            .any(|line| line.as_str().unwrap().contains("missing L4")));
        let view_bbox = meta["view_bbox"].as_array().unwrap();
        assert!(view_bbox[0].as_f64().unwrap() > 0.0);
        assert!(view_bbox[2].as_f64().unwrap() < 240.0);

        // show_existing=False is blind: no annotation metadata/notes and
        // identical image output to a clean call.
        let hidden_out = dir.path().join("hidden.png");
        let hidden = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                candidates: Some(json!([{
                    "vertebra":"L3","quad":[[60,40],[140,40],[140,110],[60,110]]
                }])),
                show_existing: false,
                grid: false,
                crop_bbox: Some(json!([0, 0, 240, 200])),
                output_path: Some(&hidden_out),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(hidden["frame_status"], json!("hidden"));
        assert_eq!(hidden["missing"], json!({}));
        assert_eq!(hidden["notes"], json!([]));
        let serialized = serde_json::to_string(&hidden).unwrap();
        assert!(!serialized.contains("confirmed"));
        assert!(!serialized.contains("missing L4"));
        assert_eq!(hidden["overlays"].as_array().unwrap().len(), 1);
        assert_eq!(hidden["overlays"][0]["review_state"], json!("candidate"));
        assert_png(hidden["path"].as_str().unwrap());

        // max_size applies even with large zoom.
        let capped = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                show_existing: false,
                crop_bbox: Some(json!([0, 0, 240, 200])),
                zoom: Some(500.0),
                max_size: 64,
                grid: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(capped["render_size"][0].as_u64().unwrap() <= 64);
        assert!(capped["render_size"][1].as_u64().unwrap() <= 64);
    }

    #[test]
    fn render_frame_errors_and_repeat_scope() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root);
        let err = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                candidates: Some(json!([{"vertebra":"XX","cx":1,"cy":2,"lam":1,"phi_deg":0}])),
                show_existing: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("invalid vertebra"));
        assert!(err.contains("'XX'"));
        let missing_field = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                candidates: Some(json!([{"vertebra":"L3","cx":1,"cy":2,"lam":1,"phi_deg":0,"version":1}])),
                show_existing: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(missing_field.contains("unknown candidate field"));

        // Repeat primary isolation on render.
        let images = scan_subject(&root)
            .into_iter()
            .find(|s| s.kind == "low_dose")
            .unwrap()
            .images;
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[0], 240, 200);
        session
            .add_measurement(crate::models::Measurement::from_template(
                session.template("L3").unwrap(),
                &crate::models::Transform::new(20.0, 20.0, 0.5, 0.0),
            ))
            .unwrap();
        let rep = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                repeat: Some("R2"),
                show_existing: true,
                grid: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(rep["repeat"], json!("R2"));
        assert_eq!(rep["frame_status"], json!("none"));
        assert_eq!(rep["overlays"], json!([]));
    }

    #[test]
    fn render_vertebra_workspace_and_metadata_match_python_contract() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root);
        let out = dir.path().join("workspace.png");
        let meta = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"bbox": [70, 50, 170, 170]})),
                zoom: 3.0,
                grid_step: 25.0,
                show_existing: true,
                output_path: Some(&out),
                ..Default::default()
            },
        )
        .unwrap();
        assert_png(meta["path"].as_str().unwrap());
        assert_eq!(meta["vertebra"], json!("L3"));
        assert_eq!(meta["frame"], json!("f0001.jpg"));
        assert!(meta["render_size"][0].as_u64().unwrap() <= 1200);
        let view_bbox = meta["view_bbox"].as_array().unwrap();
        let x0: f64 = view_bbox[0].as_f64().unwrap();
        let y0: f64 = view_bbox[1].as_f64().unwrap();
        let x1: f64 = view_bbox[2].as_f64().unwrap();
        let y1: f64 = view_bbox[3].as_f64().unwrap();
        assert!((x0 - 45.0).abs() < 1e-6);
        assert!((y0 - 20.0).abs() < 1e-6);
        assert!((x1 - 195.0).abs() < 1e-6);
        assert!((y1 - 200.0).abs() < 1e-6);
        assert!((x1 - x0 - 150.0).abs() < 1e-6);
        assert_eq!(meta["candidate"]["cx"], json!(120.0));
        assert_eq!(meta["candidate"]["cy"], json!(110.0));
        assert_eq!(meta["candidate"]["lam"], json!(2.0));
        assert_eq!(meta["candidate"]["bbox"], json!([70.0, 50.0, 170.0, 170.0]));
        assert_eq!(meta["candidate"]["input_mode"], json!("bbox"));
        assert_eq!(meta["template"]["version"], json!(1));
        assert_eq!(meta["template"]["angle_deg"], json!(0.0));
        assert_eq!(meta["grid_step"], json!(25.0));
        assert_eq!(meta["existing"], Value::Null);
        assert_eq!(meta["existing_hidden"], json!(false));
        let header = meta["header_lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(header.contains("candidate:"));
        assert!(header.contains("legend:"));
        assert!(header.contains("existing=none"));

        // Existing annotation can seed the workspace when candidate omitted.
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"cx": 120.0, "cy": 110.0, "lam": 2.0, "phi_deg": 0.0, "template_version": 1}),
            &opts,
        )
        .unwrap();
        let existing_meta = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(existing_meta["candidate"]["cx"], json!(120.0));
        assert_eq!(existing_meta["existing"]["review_state"], json!("draft"));
        let header = existing_meta["header_lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(header.contains("existing=draft"));

        // Blind mode hides existing annotation completely.
        let hidden_meta = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"bbox": [70, 50, 170, 170]})),
                show_existing: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(hidden_meta["existing"], Value::Null);
        assert_eq!(hidden_meta["existing_hidden"], json!(true));
        assert_eq!(hidden_meta["frame_status"], json!("hidden"));
        let header = hidden_meta["header_lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(header.contains("existing=hidden"));
        assert!(!header.contains("source=llm"));

        // Errors.
        let no_candidate = render_vertebra(
            &subject,
            "low_dose",
            "f0002",
            "L4",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(no_candidate.contains("no candidate provided and no existing annotation"));
        let zoom_err = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"bbox": [70, 50, 170, 170]})),
                zoom: 0.0,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(zoom_err, "zoom must be > 0");
        let step_err = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"bbox": [70, 50, 170, 170]})),
                grid_step: 0.0,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(step_err, "grid_step must be > 0");
        let mismatch = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"vertebra":"L4","cx":1,"cy":2,"lam":1,"phi_deg":0})),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(mismatch.contains("does not match requested"));
    }

    #[test]
    fn render_vertebra_endplate_points_focus_and_out_of_bounds() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root);
        let candidate = json!({
            "vertebra": "L3",
            "endplate_points": [[80, 70], [160, 70]],
            "template_version": 1,
        });
        let frame_meta = render_frame(
            &subject,
            "low_dose",
            "f0001",
            &RenderFrameOptions {
                data_root: Some(dir.path()),
                candidates: Some(json!([candidate.clone()])),
                show_existing: false,
                auto_crop: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(frame_meta["candidates"][0]["input_mode"], json!("endplate_points"));
        assert!(frame_meta["candidates"][0]["endplate_points"]
            .as_array()
            .unwrap()
            .len()
            >= 2);
        assert!(frame_meta["overlays"][0]["endplate_points"].is_array());

        let workspace = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(candidate),
                temporal_window: Some(0),
                show_existing: false,
                focus_endplate: true,
                grid_step: 10.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(workspace["candidate"]["input_mode"], json!("endplate_points"));
        assert!(workspace["candidate"]["endplate_points"].is_array());
        let header = workspace["header_lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(header.contains("candidate:"));
        assert_eq!(
            workspace["candidate"]["endplate_angle_deg"],
            json!(0.0)
        );

        let outside = render_vertebra(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &RenderVertebraOptions {
                data_root: Some(dir.path()),
                candidate: Some(json!({"cx": 9999, "cy": 9999, "lam": 0.2, "phi_deg": 0})),
                show_existing: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(outside.contains("outside image bounds"));
    }
}
