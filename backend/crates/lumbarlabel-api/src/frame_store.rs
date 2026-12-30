use std::path::{Path, PathBuf};

use lumbarlabel_core::models::{FrameAnnotation, Template, VERTEBRAE};
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::series::{resolve_frame, resolve_series, Series};
use lumbarlabel_core::session::{self, Session};
use serde_json::{json, Map, Value};

use crate::common::{map_core_error, map_path_error, map_store_error, ApiError, ApiResult};

pub struct LoadedFrame {
    pub root: PathBuf,
    pub series: Series,
    pub image_path: PathBuf,
    pub session: Session,
    pub annotation: FrameAnnotation,
    pub width: i32,
    pub height: i32,
}

pub fn round_to(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    (value * factor).round() / factor
}

pub fn template_summary_payload(template: &Template, active: bool) -> Value {
    let mut payload = template.to_value();
    let map = payload.as_object_mut().expect("template object");
    map.insert("active".to_string(), Value::Bool(active));
    if template.contour.is_empty() {
        map.insert("bbox".to_string(), Value::Null);
    } else {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for point in &template.contour {
            min_x = min_x.min(point[0]);
            min_y = min_y.min(point[1]);
            max_x = max_x.max(point[0]);
            max_y = max_y.max(point[1]);
        }
        map.insert(
            "bbox".to_string(),
            json!([
                round_to(min_x, 3),
                round_to(min_y, 3),
                round_to(max_x, 3),
                round_to(max_y, 3)
            ]),
        );
    }
    map.insert(
        "endplate_rms_px".to_string(),
        json!(round_to(template.endplate.rms_px, 3)),
    );
    map.insert(
        "endplate_span_px".to_string(),
        json!(round_to(template.endplate.span_px, 3)),
    );
    payload
}

pub fn templates_payload(session: &Session) -> Value {
    let mut result = Map::new();
    for level in VERTEBRAE {
        let active = session.template(level);
        let mut variants = session.template_variants_for(level);
        if variants.is_empty() {
            if let Some(active_template) = active {
                variants.push(active_template.clone());
            }
        }
        let items: Vec<Value> = variants
            .iter()
            .map(|item| {
                let is_active = active
                    .map(|act| {
                        item.source_image == act.source_image && item.version == act.version
                    })
                    .unwrap_or(false);
                template_summary_payload(item, is_active)
            })
            .collect();
        result.insert(level.to_string(), Value::Array(items));
    }
    Value::Object(result)
}

pub fn frame_detail_payload(
    frame: &FrameAnnotation,
    session: &Session,
    image_path: &Path,
) -> Value {
    session::frame_detail(frame, &session.store, image_path)
}

pub fn load_frame_session(
    data_root: &Path,
    subject: &str,
    series: &str,
    frame: &str,
    repeat: Option<&str>,
) -> ApiResult<LoadedFrame> {
    let root = resolve_subject(subject, Some(data_root)).map_err(map_path_error)?;
    let series_entry = resolve_series(&root, series).map_err(map_core_error)?;
    let image_path = resolve_frame(&series_entry, frame).map_err(map_core_error)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let (width_u, height_u) = image::image_dimensions(&image_path).map_err(|err| {
        ApiError::internal(
            "无法读取图像尺寸",
            format!("{}: {err}", image_path.display()),
        )
    })?;
    let width = width_u as i32;
    let height = height_u as i32;
    let annotation = match repeat {
        Some(repeat_id) => session
            .open_repeat(&image_path, repeat_id, width, height)
            .map_err(map_store_error)?,
        None => session.open_image(&image_path, width, height),
    };
    Ok(LoadedFrame {
        root,
        series: series_entry,
        image_path,
        session,
        annotation,
        width,
        height,
    })
}

pub fn repeat_payload_fields(session: &Session) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(
        "active_repeat".to_string(),
        session
            .active_repeat
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "repeat_ids".to_string(),
        Value::Array(
            session
                .store
                .list_subject_repeats()
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    map
}
