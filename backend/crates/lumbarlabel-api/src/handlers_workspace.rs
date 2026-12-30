//! Read-only workspace endpoints: health, listings, context, image and atlas.
//!
//! Mirrors `src/lumbarlabel/api/handlers_workspace.py`.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use lumbarlabel_core::imaging::{
    self, AnnotationRenderOptions, ContactSheetOptions, OverlayShape,
};
use lumbarlabel_core::mcp_data;
use lumbarlabel_core::models::{frame_status, Template, VERTEBRAE};
use lumbarlabel_core::paths::{expand_user, resolve_path, resolve_subject};
use lumbarlabel_core::series::{self, Series};
use lumbarlabel_core::session::Session;
use lumbarlabel_core::store::normalize_repeat_id_label;
use serde_json::{json, Map, Value};

use crate::common::{
    body_required_str, content_type_for_image, file_signature, map_path_error, map_store_error,
    query_bool, query_int, query_value, ApiError, ApiResult, BinaryResponse, Body, Query,
};
use crate::frame_store::{
    frame_detail_payload, repeat_payload_fields, templates_payload,
};
use crate::state::ApiState;

const MAX_SCAN_SUBJECTS: usize = 50;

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

/// Map core lookup errors with the same status classes as the Python server:
/// missing subject/frame/empty series are 404 (FileNotFoundError), while a
/// non-existent series name or bad query value is 400 (ValueError).
fn map_lookup_error(err: String) -> ApiError {
    let lower = err.to_lowercase();
    if err.starts_with("subject not found")
        || err.starts_with("no image series found")
        || err.starts_with("frame not found")
    {
        ApiError::not_found(err.clone(), err)
    } else if err.starts_with("series not found")
        || err.contains("ambiguous frame stem")
        || err.starts_with("invalid status")
        || err.starts_with("limit must be")
        || err.starts_with("offset must be")
        || err.starts_with("invalid repeat")
    {
        ApiError::bad_request(err.clone(), err)
    } else if lower.contains("已被外部修改") || lower.contains("external") {
        ApiError::conflict(err.clone(), err)
    } else if lower.contains("not found") || lower.contains("未找到") {
        ApiError::not_found(err.clone(), err)
    } else {
        ApiError::bad_request(err.clone(), err)
    }
}

fn resolve_subject_api(root: &Path, subject: &str) -> ApiResult<PathBuf> {
    resolve_subject(subject, Some(root)).map_err(map_path_error)
}

fn resolve_series_api(root: &Path, series_name: &str) -> ApiResult<Series> {
    series::resolve_series(root, series_name).map_err(map_lookup_error)
}

fn resolve_frame_api(entry: &Series, frame: &str) -> ApiResult<PathBuf> {
    series::resolve_frame(entry, frame).map_err(map_lookup_error)
}

fn parse_repeat_query(query: &Query, name: &str, label: &str) -> ApiResult<Option<String>> {
    let raw = query_value(query, name, false, None)?;
    match raw {
        None => Ok(None),
        Some(value) => normalize_repeat_id_label(Some(value.as_str()), label).map_err(|err| {
            let message = err.to_string();
            ApiError::bad_request(message.clone(), message)
        }),
    }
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

fn path_writable(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) => !meta.permissions().readonly(),
        Err(_) => false,
    }
}

fn scan_payload_base(path: &Path) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert(
        "path".to_string(),
        Value::String(path.to_string_lossy().into_owned()),
    );
    payload.insert("exists".to_string(), Value::Bool(false));
    payload.insert("is_dir".to_string(), Value::Bool(false));
    payload.insert("readable".to_string(), Value::Bool(false));
    payload.insert("writable".to_string(), Value::Bool(false));
    payload.insert("subject_count".to_string(), Value::from(0));
    payload.insert("series_count".to_string(), Value::from(0));
    payload.insert("total_images".to_string(), Value::from(0));
    payload.insert("subjects".to_string(), Value::Array(Vec::new()));
    payload.insert("error".to_string(), Value::Null);
    payload
}

fn scan_payload_error(mut payload: Map<String, Value>, message: String) -> Value {
    payload.insert("error".to_string(), Value::String(message));
    Value::Object(payload)
}

pub fn data_root_scan_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let raw_path = query_value(query, "path", false, None)?;
    let path = match raw_path {
        Some(raw) if !raw.trim().is_empty() => {
            let raw_target = expand_user(Path::new(raw.trim()));
            resolve_path(&raw_target)
        }
        _ => state.data_root(),
    };
    let mut payload = scan_payload_base(&path);

    let exists = match fs::metadata(&path) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            return Ok(scan_payload_error(
                payload,
                format!("无法访问路径，请检查路径或权限：{}", path.display()),
            ))
        }
    };
    payload.insert("exists".to_string(), Value::Bool(exists));
    if !exists {
        return Ok(scan_payload_error(
            payload,
            format!("路径不存在：{}", path.display()),
        ));
    }
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(_) => {
            return Ok(scan_payload_error(
                payload,
                format!("无法访问路径，请检查路径或权限：{}", path.display()),
            ))
        }
    };
    let is_dir = metadata.is_dir();
    payload.insert("is_dir".to_string(), Value::Bool(is_dir));
    if !is_dir {
        return Ok(scan_payload_error(
            payload,
            format!("路径不是目录：{}", path.display()),
        ));
    }
    payload.insert("writable".to_string(), Value::Bool(path_writable(&path)));

    // Pure read-only listing; no mkdir/write happens anywhere in this scan.
    let read_dir = match fs::read_dir(&path) {
        Ok(iterator) => iterator,
        Err(_) => {
            payload.insert("readable".to_string(), Value::Bool(false));
            return Ok(scan_payload_error(
                payload,
                format!("无法读取目录，请检查路径或权限：{}", path.display()),
            ));
        }
    };
    let mut entries: Vec<(String, PathBuf)> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let path = entry.path();
            let name = file_name_of(&path);
            (name, path)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    payload.insert("readable".to_string(), Value::Bool(true));

    let resolved_root = resolve_path(&path);
    let mut subjects: Vec<Value> = Vec::new();
    let mut subject_count = 0usize;
    let mut series_count = 0usize;
    let mut total_images = 0usize;
    for (name, child) in entries {
        if name.starts_with('.') {
            continue;
        }
        let Ok(child_meta) = fs::metadata(&child) else {
            continue;
        };
        if !child_meta.is_dir() {
            continue;
        }
        let resolved_child = resolve_path(&child);
        // Never count symlinks/junctions that point outside this root.
        if resolved_child.parent() != Some(resolved_root.as_path()) {
            continue;
        }
        let series_entries = series::scan_subject(&child);
        if series_entries.is_empty() {
            continue;
        }
        let subject_series: Vec<Value> = series_entries
            .iter()
            .map(|item| {
                json!({
                    "name": item.name,
                    "kind": item.kind,
                    "count": item.count() as u64,
                })
            })
            .collect();
        let image_count: usize = series_entries.iter().map(|item| item.count()).sum();
        subject_count += 1;
        series_count += subject_series.len();
        total_images += image_count;
        if subjects.len() < MAX_SCAN_SUBJECTS {
            subjects.push(json!({
                "name": name,
                "series_count": subject_series.len(),
                "image_count": image_count,
                "series": subject_series,
            }));
        }
    }
    payload.insert(
        "subject_count".to_string(),
        Value::from(subject_count as u64),
    );
    payload.insert(
        "series_count".to_string(),
        Value::from(series_count as u64),
    );
    payload.insert(
        "total_images".to_string(),
        Value::from(total_images as u64),
    );
    payload.insert("subjects".to_string(), Value::Array(subjects));
    Ok(Value::Object(payload))
}

pub fn health_payload(state: &ApiState) -> ApiResult<Value> {
    let error = state.data_root_error();
    Ok(json!({
        "ok": error.is_none(),
        "version": lumbarlabel_core::version(),
        "data_root": state.data_root().to_string_lossy(),
        "data_root_error": match error {
            Some(message) => Value::String(message),
            None => Value::Null,
        },
    }))
}

pub fn subjects_payload(state: &ApiState) -> ApiResult<Value> {
    let root = state.data_root();
    if state.data_root_error().is_some() || !root.is_dir() {
        let detail = state
            .data_root_error()
            .unwrap_or_else(|| format!("数据目录不可用：{}", root.display()));
        return Err(ApiError::new(400, "数据目录不可用", detail));
    }
    let subjects = mcp_data::list_subjects(Some(&root)).map_err(map_lookup_error)?;
    Ok(json!({
        "subjects": subjects,
        "data_root": root.to_string_lossy(),
    }))
}

pub fn data_root_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let raw = body_required_str(body, "data_root")?;
    match state.set_data_root(&raw) {
        Ok(root) => Ok(json!({
            "ok": true,
            "data_root": root.to_string_lossy(),
        })),
        Err(error) => {
            let mut detail = error.trim().to_string();
            if detail.is_empty() || detail.contains("[WinError") || detail.contains("[Errno") {
                detail = format!("无法使用该数据目录，请检查路径或权限：{raw}");
            }
            Err(ApiError::new(400, "无法使用该数据目录", detail))
        }
    }
}

pub fn series_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_api(&state.data_root(), &subject)?;
    let rows: Vec<Value> = series::scan_subject(&root)
        .into_iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "kind": entry.kind,
                "count": entry.count() as u64,
                "first": entry.images.first().map(|p| file_name_of(p)).unwrap_or_default(),
                "last": entry.images.last().map(|p| file_name_of(p)).unwrap_or_default(),
            })
        })
        .collect();
    Ok(json!({
        "subject": file_name_of(&root),
        "series": rows,
    }))
}

pub fn frames_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series_name = query_value(query, "series", true, None)?.expect("required series");
    let offset = query_int(query, "offset", Some(0))?.unwrap_or(0);
    let limit = query_int(query, "limit", Some(5000))?.unwrap_or(5000);
    let status_raw = query_value(query, "status", false, None)?;
    let status = status_raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    });
    let repeat = parse_repeat_query(query, "repeat", "repeat")?;
    let data_root = state.data_root();
    mcp_data::list_frames(
        &subject,
        &series_name,
        Some(&data_root),
        status.as_deref(),
        repeat.as_deref(),
        limit,
        offset,
    )
    .map_err(map_lookup_error)
}

struct ContextFrame {
    root: PathBuf,
    entry: Series,
    image_path: PathBuf,
    session: Session,
    annotation: lumbarlabel_core::models::FrameAnnotation,
    width: i32,
    height: i32,
}

fn load_context_frame(
    state: &ApiState,
    subject: &str,
    series_name: &str,
    frame: &str,
    repeat: Option<&str>,
) -> ApiResult<ContextFrame> {
    let root = resolve_subject_api(&state.data_root(), subject)?;
    let entry = resolve_series_api(&root, series_name)?;
    let image_path = resolve_frame_api(&entry, frame)?;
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
    Ok(ContextFrame {
        root,
        entry,
        image_path,
        session,
        annotation,
        width,
        height,
    })
}

fn branch_payload(branch: &lumbarlabel_core::series::Branch) -> Value {
    let mut value = branch.to_value();
    if let Value::Object(map) = &mut value {
        map.insert("label".to_string(), Value::String(branch.label()));
    }
    value
}

pub fn context_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series_name = query_value(query, "series", true, None)?.expect("required series");
    let frame = query_value(query, "frame", true, None)?.expect("required frame");
    let repeat = parse_repeat_query(query, "repeat", "repeat")?;
    let loaded = load_context_frame(
        state,
        &subject,
        &series_name,
        &frame,
        repeat.as_deref(),
    )?;
    let ContextFrame {
        root,
        entry,
        image_path,
        mut session,
        annotation,
        width,
        height,
    } = loaded;
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| {
            ApiError::not_found(
                format!("frame not found in {}", entry.name),
                format!("frame not found in {}", entry.name),
            )
        })?;
    let mut recorded: HashSet<&str> = HashSet::new();
    for key in annotation.vertebrae.keys() {
        recorded.insert(key.as_str());
    }
    for key in annotation.missing.keys() {
        recorded.insert(key.as_str());
    }
    let unrecorded: Vec<Value> = VERTEBRAE
        .iter()
        .filter(|level| !recorded.contains(**level))
        .map(|level| Value::String((*level).to_string()))
        .collect();

    let meta = session.series_meta_for(&entry.name).clone();
    let mut order: BTreeMap<String, i64> = BTreeMap::new();
    for (idx, image) in entry.images.iter().enumerate() {
        order.insert(stem_of(image), idx as i64);
    }
    let frame_stem = stem_of(&image_path);
    let active_branches = meta.branches_for_ordered(&frame_stem, &order);

    let mut previous_frame: Option<String> = None;
    let mut previous_annotations = Map::new();
    if index > 0 {
        let previous_image = &entry.images[index - 1];
        previous_frame = Some(file_name_of(previous_image));
        let previous = match repeat.as_deref() {
            Some(repeat_id) => session
                .store
                .load_repeat(previous_image, repeat_id, width, height)
                .map_err(map_store_error)?,
            None => session
                .store
                .load_frame(previous_image, width, height),
        };
        for (level, measurement) in &previous.vertebrae {
            let mut value = measurement.to_value();
            if let Value::Object(map) = &mut value {
                map.insert("vertebra".to_string(), Value::String(level.clone()));
            }
            previous_annotations.insert(level.clone(), value);
        }
    }

    let annotations: Map<String, Value> = annotation
        .vertebrae
        .iter()
        .map(|(level, measurement)| {
            (
                level.clone(),
                mcp_data::measurement_summary(measurement),
            )
        })
        .collect();
    let missing: Map<String, Value> = annotation
        .missing
        .iter()
        .map(|(level, record)| (level.clone(), record.to_value()))
        .collect();

    let mut payload = Map::new();
    payload.insert(
        "subject".to_string(),
        Value::String(file_name_of(&root)),
    );
    for (key, value) in repeat_payload_fields(&session) {
        payload.insert(key, value);
    }
    payload.insert(
        "subject_path".to_string(),
        Value::String(root.to_string_lossy().into_owned()),
    );
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("kind".to_string(), Value::String(entry.kind.clone()));
    payload.insert(
        "frame".to_string(),
        Value::String(file_name_of(&image_path)),
    );
    payload.insert("frame_stem".to_string(), Value::String(frame_stem));
    payload.insert("frame_index".to_string(), Value::from((index + 1) as u64));
    payload.insert(
        "frame_count".to_string(),
        Value::from(entry.count() as u64),
    );
    payload.insert(
        "image_size".to_string(),
        json!([width as i64, height as i64]),
    );
    payload.insert(
        "frame_status".to_string(),
        Value::String(frame_status(&annotation).to_string()),
    );
    payload.insert(
        "required_vertebrae".to_string(),
        Value::Array(
            VERTEBRAE
                .iter()
                .map(|level| Value::String((*level).to_string()))
                .collect(),
        ),
    );
    payload.insert("unrecorded".to_string(), Value::Array(unrecorded));
    payload.insert("annotations".to_string(), Value::Object(annotations));
    payload.insert("missing".to_string(), Value::Object(missing));
    payload.insert("templates".to_string(), templates_payload(&session));
    payload.insert(
        "frame_detail".to_string(),
        frame_detail_payload(&annotation, &session, &image_path),
    );
    payload.insert(
        "previous_frame".to_string(),
        previous_frame
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    payload.insert(
        "previous_annotations".to_string(),
        Value::Object(previous_annotations),
    );
    payload.insert(
        "branches".to_string(),
        Value::Array(meta.branches.iter().map(branch_payload).collect()),
    );
    payload.insert(
        "active_branches".to_string(),
        Value::Array(active_branches.iter().map(branch_payload).collect()),
    );
    payload.insert("history".to_string(), state.history_summary(&root));
    Ok(Value::Object(payload))
}

fn signature_key(path: &Path) -> Value {
    let (mtime, size) = file_signature(path);
    json!([mtime.to_string(), size])
}

pub fn image_response(state: &ApiState, query: &Query) -> ApiResult<BinaryResponse> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series_name = query_value(query, "series", true, None)?.expect("required series");
    let frame = query_value(query, "frame", true, None)?.expect("required frame");
    let mode = query_value(query, "mode", false, Some("display"))?
        .unwrap_or_else(|| "display".to_string());
    if mode != "display" && mode != "raw" {
        return Err(ApiError::bad_request(
            format!("invalid mode: {}", py_repr_string(&mode)),
            "available: display, raw",
        ));
    }
    let max_size = query_int(query, "max_size", None)?;
    if let Some(size) = max_size {
        if !(32..=512).contains(&size) {
            return Err(ApiError::bad_request(
                "query parameter 'max_size' must be between 32 and 512",
                format!("got max_size={size}"),
            ));
        }
    }
    // Repeat selection does not change the source image; accept/validate the
    // parameter so clients can use one shared query builder.
    parse_repeat_query(query, "repeat", "repeat")?;

    let data_root = state.data_root();
    let root = resolve_subject_api(&data_root, &subject)?;
    let entry = resolve_series_api(&root, &series_name)?;
    let image_path = resolve_frame_api(&entry, &frame)?;

    if mode == "raw" {
        let data = fs::read(&image_path).map_err(|err| {
            ApiError::internal(
                "无法读取图像",
                format!("{}: {err}", image_path.display()),
            )
        })?;
        return Ok(BinaryResponse::new(
            data,
            content_type_for_image(&image_path),
        )
        .with_header("Cache-Control", "no-cache"));
    }

    let invert = query_bool(query, "invert", None)?;
    let enhance = query_bool(query, "enhance", Some(true))?.unwrap_or(true);
    let denoise = query_bool(query, "denoise", Some(false))?.unwrap_or(false);
    let temporal_window = query_int(query, "temporal_window", Some(0))?
        .unwrap_or(0)
        .clamp(0, 30);
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| {
            ApiError::not_found(
                format!("frame not found in {}", entry.name),
                format!("frame not found in {}", entry.name),
            )
        })?;

    let mut key_parts: Vec<Value> = vec![
        Value::String(image_path.to_string_lossy().into_owned()),
        signature_key(&image_path),
        match invert {
            Some(value) => Value::Bool(value),
            None => Value::Null,
        },
        Value::Bool(enhance),
        Value::Bool(denoise),
        Value::from(temporal_window),
        match max_size {
            Some(size) => Value::from(size),
            None => Value::Null,
        },
    ];
    if temporal_window > 0 {
        let window = temporal_window as usize;
        let start = index.saturating_sub(window);
        let end = (index + window + 1).min(entry.images.len());
        let neighbor_sigs: Vec<Value> = entry.images[start..end]
            .iter()
            .map(|path| {
                json!([
                    path.to_string_lossy().into_owned(),
                    signature_key(path),
                ])
            })
            .collect();
        key_parts.push(Value::Array(neighbor_sigs));
    }
    let cache_key = serde_json::to_string(&Value::Array(key_parts)).unwrap_or_default();
    let cache_kind = if max_size.is_some() {
        "thumbnail"
    } else {
        "image"
    };
    if let Some(cached) = state.cache_get(cache_kind, &cache_key) {
        return Ok(BinaryResponse::new(cached, "image/png")
            .with_header("Cache-Control", "no-cache"));
    }

    let data = imaging::render_display_png(
        &image_path,
        Some(&entry.images),
        index as i32,
        temporal_window as usize,
        invert,
        enhance,
        denoise,
        max_size.map(|value| value as u32),
    )
    .map_err(|err| ApiError::internal("无法渲染图像", err))?;
    state.cache_put(cache_kind, &cache_key, data.clone());
    Ok(
        BinaryResponse::new(data, "image/png")
            .with_header("Cache-Control", "no-cache"),
    )
}

fn select_atlas_templates(
    session: &Session,
    template_version: Option<i64>,
    template_source: Option<&str>,
) -> Vec<(String, Template)> {
    let mut selected: Vec<(String, Template)> = Vec::new();
    for level in VERTEBRAE {
        let active = session.template(level).cloned();
        let mut variants = session.template_variants_for(level);
        if variants.is_empty() {
            if let Some(ref template) = active {
                variants.push(template.clone());
            } else {
                continue;
            }
        }
        let mut matches = variants;
        if let Some(version) = template_version {
            matches.retain(|item| item.version as i64 == version);
        }
        if let Some(source) = template_source.filter(|value| !value.is_empty()) {
            let key = mcp_data::norm_source(source);
            let exact: Vec<Template> = matches
                .iter()
                .filter(|item| mcp_data::norm_source(&item.source_image) == key)
                .cloned()
                .collect();
            if !exact.is_empty() {
                matches = exact;
            } else {
                matches.retain(|item| mcp_data::template_matches_source(item, &key));
            }
        }
        if matches.is_empty() {
            continue;
        }
        let use_active = template_version.is_none()
            && template_source.map(|value| value.is_empty()).unwrap_or(true);
        let chosen = if use_active {
            match &active {
                Some(active_template) => matches
                    .iter()
                    .find(|item| {
                        item.source_image == active_template.source_image
                            && item.version == active_template.version
                    })
                    .cloned()
                    .unwrap_or_else(|| matches[0].clone()),
                None => matches[0].clone(),
            }
        } else {
            matches[0].clone()
        };
        selected.push((level.to_string(), chosen));
    }
    selected
}

pub fn template_atlas_response(state: &ApiState, query: &Query) -> ApiResult<BinaryResponse> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let template_version = query_int(query, "template_version", None)?;
    let template_source = query_value(query, "template_source", false, None)?;
    let max_size_raw = query_int(query, "max_size", Some(1100))?.unwrap_or(1100);
    let max_size_raw = if max_size_raw == 0 { 1100 } else { max_size_raw };
    let max_size = max_size_raw.clamp(64, 4096) as u32;

    let data_root = state.data_root();
    let root = resolve_subject_api(&data_root, &subject)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    let selected = select_atlas_templates(
        &session,
        template_version,
        template_source.as_deref(),
    );
    if selected.is_empty() {
        return Err(ApiError::bad_request(
            "no templates available for atlas",
            "invalid request",
        ));
    }

    let temp = tempfile::Builder::new()
        .prefix("lumbarlabel_atlas_")
        .tempdir()
        .map_err(|err| ApiError::internal("无法创建临时目录", err.to_string()))?;
    let output_path = temp.path().join("atlas.png");

    let mut unique_sources: HashSet<&str> = HashSet::new();
    for (_, template) in &selected {
        unique_sources.insert(template.source_image.as_str());
    }
    if unique_sources.len() == 1 {
        let source_rel = unique_sources
            .into_iter()
            .next()
            .unwrap_or_default()
            .to_string();
        let source_path = lumbarlabel_core::paths::ensure_within(&root, &root.join(&source_rel)).ok();
        if let Some(source_path) = source_path.filter(|path| path.is_file()) {
            let palette = [
                "#f87171", "#fb923c", "#facc15", "#4ade80", "#22d3ee", "#a78bfa",
            ];
            let mut overlays: Vec<OverlayShape> = Vec::new();
            let mut low = [f64::INFINITY, f64::INFINITY];
            let mut high = [f64::NEG_INFINITY, f64::NEG_INFINITY];
            let mut all_points: Vec<[f64; 2]> = Vec::new();
            for (index, (level, template)) in selected.iter().enumerate() {
                for point in &template.contour {
                    low[0] = low[0].min(point[0]);
                    low[1] = low[1].min(point[1]);
                    high[0] = high[0].max(point[0]);
                    high[1] = high[1].max(point[1]);
                    all_points.push(*point);
                }
                let mut shape = OverlayShape::new(
                    level.clone(),
                    template.contour.clone(),
                    template.centroid,
                    template.endplate.angle_deg,
                    template.endplate.sign,
                );
                shape.color = palette[index % palette.len()].to_string();
                shape.detail = format!(
                    "v{} angle={:+.1}",
                    template.version, template.endplate.angle_deg
                );
                shape.width = 2.2;
                overlays.push(shape);
            }
            if all_points.is_empty() {
                low = [0.0, 0.0];
                high = [0.0, 0.0];
            }
            let pad = 0.08 * (high[0] - low[0]).max(high[1] - low[1]);
            let crop = [
                (low[0] - pad).max(0.0),
                (low[1] - pad).max(0.0),
                high[0] + pad,
                high[1] + pad,
            ];
            let source_name = Path::new(&source_rel)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let options = AnnotationRenderOptions {
                grid: false,
                crop_bbox: Some(crop),
                max_size,
                denoise: true,
                enhance: true,
                invert: None,
                output_path: Some(output_path.clone()),
                title: format!(
                    "template atlas: {} templates on {}",
                    selected.len(),
                    source_name
                ),
                notes: vec![
                    "ANTERIOR (vertebral bodies) on left; POSTERIOR elements/foramina on right (default orientation)".to_string(),
                    "START AT S1/SACRUM at the bottom and count UP: L5, L4, L3, L2, L1. T12 above L1 (often with ribs) is NOT L1.".to_string(),
                    "Use this atlas for shape/angle/level order reference only; do not copy coordinates/lam to other frames".to_string(),
                ],
                ..Default::default()
            };
            imaging::render_annotation_png_with_options(&source_path, &overlays, &options)
                .map_err(|err| ApiError::internal("无法渲染模板图集", err))?;
            let data = fs::read(&output_path).map_err(|err| {
                ApiError::internal(
                    "无法读取模板图集",
                    format!("{}: {err}", output_path.display()),
                )
            })?;
            return Ok(BinaryResponse::new(data, "image/png")
                .with_header("Cache-Control", "no-store"));
        }
    }

    // Fallback: contact sheet of individual template previews.
    let mut cards: Vec<(PathBuf, String)> = Vec::new();
    for (index, (level, template)) in selected.iter().enumerate() {
        let card_path = temp.path().join(format!("card_{index}.png"));
        let source_name = Path::new(&template.source_image)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let detail = format!(
            "v{} {} area={:.0} angle={:+.1}",
            template.version,
            source_name,
            template.area_px2,
            template.endplate.angle_deg
        );
        imaging::render_template_png(
            &template.contour,
            template.centroid,
            template.endplate.angle_deg,
            template.endplate.sign,
            Some(&card_path),
            level,
            &detail,
            420,
        )
        .map_err(|err| ApiError::internal("无法渲染模板预览", err))?;
        cards.push((
            card_path,
            format!("{} v{} {}", level, template.version, source_name),
        ));
    }
    let options = ContactSheetOptions {
        columns: 3,
        tile_size: 340,
        max_size,
        output_path: Some(output_path.clone()),
        title: "template atlas preview sheet".to_string(),
    };
    imaging::render_contact_sheet(&cards, &options)
        .map_err(|err| ApiError::internal("无法渲染模板图集", err))?;
    let data = fs::read(&output_path).map_err(|err| {
        ApiError::internal(
            "无法读取模板图集",
            format!("{}: {err}", output_path.display()),
        )
    })?;
    Ok(BinaryResponse::new(data, "image/png").with_header("Cache-Control", "no-store"))
}


#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    use std::fs;

    fn make_image(path: &Path, width: u32, height: u32) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let image = image::GrayImage::from_pixel(width, height, image::Luma([120]));
        image.save(path).unwrap();
    }

    fn state_for(root: &Path) -> ApiState {
        ApiState::new(Some(root.to_str().unwrap()), None)
    }

    fn query(pairs: &[(&str, &str)]) -> Query {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), vec![value.to_string()]))
            .collect()
    }

    #[test]
    fn health_and_data_root_scan_are_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject = data_root.join("0001");
        make_image(&subject.join("high_dose").join("h1.jpg"), 40, 30);
        make_image(&subject.join("low_dose").join("f1.png"), 40, 30);
        make_image(&subject.join("low_dose").join("f2.png"), 40, 30);
        make_image(&data_root.join(".hidden").join("secret").join("s1.jpg"), 20, 20);
        fs::create_dir_all(data_root.join("ignored")).unwrap();

        let state = state_for(&data_root);
        let health = health_payload(&state).unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["version"], lumbarlabel_core::version());
        assert_eq!(
            health["data_root"],
            state.data_root().to_string_lossy().as_ref()
        );
        assert!(health["data_root_error"].is_null());

        let payload = data_root_scan_payload(&state, &Query::new()).unwrap();
        assert_eq!(payload["exists"], true);
        assert_eq!(payload["is_dir"], true);
        assert_eq!(payload["readable"], true);
        assert_eq!(payload["writable"], true);
        assert!(payload["error"].is_null());
        assert_eq!(payload["subject_count"], 1);
        assert_eq!(payload["series_count"], 2);
        assert_eq!(payload["total_images"], 3);
        let subjects = payload["subjects"].as_array().unwrap();
        assert_eq!(subjects.len(), 1);
        assert_eq!(subjects[0]["name"], "0001");
        assert_eq!(subjects[0]["series_count"], 2);
        assert_eq!(subjects[0]["image_count"], 3);
        assert!(!subject.join(".anno").exists());

        let missing = temp.path().join("does-not-exist");
        let missing_payload = data_root_scan_payload(
            &state,
            &query(&[("path", missing.to_str().unwrap())]),
        )
        .unwrap();
        assert_eq!(missing_payload["exists"], false);
        assert!(missing_payload["error"]
            .as_str()
            .unwrap()
            .contains("不存在"));
        assert!(!missing.exists());

        let not_dir = temp.path().join("not-a-dir.txt");
        fs::write(&not_dir, "x").unwrap();
        let not_dir_payload = data_root_scan_payload(
            &state,
            &query(&[("path", not_dir.to_str().unwrap())]),
        )
        .unwrap();
        assert_eq!(not_dir_payload["exists"], true);
        assert_eq!(not_dir_payload["is_dir"], false);
        assert!(not_dir_payload["error"]
            .as_str()
            .unwrap()
            .contains("不是目录"));
    }

    #[test]
    fn subjects_series_frames_and_context_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject = data_root.join("0001");
        make_image(&subject.join("high").join("h1.jpg"), 40, 30);
        make_image(&subject.join("low").join("f1.jpg"), 40, 30);
        make_image(&subject.join("low").join("f2.jpg"), 40, 30);
        let state = state_for(&data_root);

        let subjects = subjects_payload(&state).unwrap();
        let rows = subjects["subjects"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "0001");
        assert_eq!(rows[0]["total_images"], 3);

        let series =
            series_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(series["subject"], "0001");
        assert_eq!(series["series"].as_array().unwrap().len(), 2);

        let frames = frames_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "low"),
                ("limit", "5000"),
            ]),
        )
        .unwrap();
        assert_eq!(frames["series"], "low");
        assert_eq!(frames["count"], 2);
        assert_eq!(frames["frames"].as_array().unwrap().len(), 2);

        let context = context_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "low"),
                ("frame", "f2.jpg"),
            ]),
        )
        .unwrap();
        assert_eq!(context["subject"], "0001");
        assert_eq!(context["frame"], "f2.jpg");
        assert_eq!(context["frame_index"], 2);
        assert_eq!(context["frame_count"], 2);
        assert_eq!(context["image_size"], json!([40, 30]));
        assert_eq!(context["frame_status"], "none");
        assert_eq!(context["annotations"], json!({}));
        assert_eq!(context["missing"], json!({}));
        assert_eq!(context["previous_frame"], "f1.jpg");
        assert_eq!(context["previous_annotations"], json!({}));
        assert_eq!(context["frame_detail"]["width"], 40);
        assert_eq!(context["frame_detail"]["height"], 30);
        assert_eq!(context["active_repeat"], Value::Null);
        assert!(context["templates"].get("L1").is_some());
        assert_eq!(context["branches"], json!([]));
        assert_eq!(context["active_branches"], json!([]));
    }

    #[test]
    fn image_raw_display_cache_and_validation() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let image_path = data_root.join("0100").join("high_dose").join("f1.jpg");
        make_image(&image_path, 160, 120);
        let state = state_for(&data_root);

        let raw = image_response(
            &state,
            &query(&[
                ("subject", "0100"),
                ("series", "high_dose"),
                ("frame", "f1.jpg"),
                ("mode", "raw"),
            ]),
        )
        .unwrap();
        assert_eq!(raw.content_type, "image/jpeg");
        assert_eq!(raw.bytes, fs::read(&image_path).unwrap());
        assert!(raw
            .headers
            .iter()
            .any(|(name, value)| name == "Cache-Control" && value == "no-cache"));

        let base = [
            ("subject", "0100"),
            ("series", "high_dose"),
            ("frame", "f1.jpg"),
            ("mode", "display"),
            ("invert", "0"),
            ("enhance", "1"),
            ("denoise", "0"),
        ];
        let full = image_response(&state, &query(&base)).unwrap();
        assert_eq!(full.content_type, "image/png");
        assert!(full.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&full.bytes).unwrap();
        assert_eq!(decoded.dimensions(), (160, 120));

        let cached = image_response(&state, &query(&base)).unwrap();
        assert_eq!(cached.bytes, full.bytes);

        let mut with_max = base.to_vec();
        with_max.push(("max_size", "64"));
        let thumb = image_response(&state, &query(&with_max)).unwrap();
        let img = image::load_from_memory(&thumb.bytes).unwrap();
        assert_eq!(img.dimensions(), (64, 48));

        let mut bad_size = base.to_vec();
        bad_size.push(("max_size", "8"));
        let err = image_response(&state, &query(&bad_size)).unwrap_err();
        assert_eq!(err.status, 400);

        let mut bad_mode = base.to_vec();
        bad_mode[3] = ("mode", "bogus");
        let err = image_response(&state, &query(&bad_mode)).unwrap_err();
        assert_eq!(err.status, 400);
    }

    #[test]
    fn template_atlas_renders_png() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let root = data_root.join("0001");
        let image_path = root.join("high").join("f1.jpg");
        make_image(&image_path, 160, 120);
        let mut session = Session::new(&root).unwrap();
        let template = Template::build(
            "L2",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "high/f1.jpg",
            1,
            2.0,
        )
        .unwrap();
        session.save_template_owned(template).unwrap();
        let state = state_for(&data_root);
        let response = template_atlas_response(
            &state,
            &query(&[("subject", "0001"), ("max_size", "400")]),
        )
        .unwrap();
        assert_eq!(response.content_type, "image/png");
        assert!(response.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(response
            .headers
            .iter()
            .any(|(name, value)| name == "Cache-Control" && value == "no-store"));
    }
}
